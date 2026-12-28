use super::*;

fn lease_command(host: &Host, action: &str, args: &[&str]) -> Command {
    let mut cmd = Command::new(BIN);
    cmd.args(["lease", action, "--config"])
        .arg(host.config())
        .args(args);
    cmd
}
fn lease_status(host: &Host) -> Value {
    let out = lease_command(host, "status", &[]).output().unwrap();
    assert!(out.status.success(), "{:?}", out.stderr);
    assert!(!String::from_utf8_lossy(&out.stdout).contains("token"));
    serde_json::from_slice(&out.stdout).unwrap()
}

#[tokio::test]
async fn operator_updates_are_fenced_and_revoke_is_distinct_from_termination() {
    let mut host = Host::features(&["sessions"]);
    let exp = lease_status(&host)["expires_at"].to_string();
    let until = (now() + 1000).to_string();
    let mut children = (0..2)
        .map(|_| {
            lease_command(
                &host,
                "renew",
                &["--expect", "work", "1", "1", &exp, "--until", &until],
            )
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap()
        })
        .collect::<Vec<_>>();
    assert_eq!(
        children
            .iter_mut()
            .filter_map(|c| c.wait().ok())
            .filter(|s| s.success())
            .count(),
        1
    );
    let c = host.client(false).await;
    let sid = open(&c, "s").await;
    start(&c, &sid, "cmd", "wait").await;
    let [_, pid, _] = host.pids().await;
    let handoff = [
        "--expect",
        "work",
        "1",
        "1",
        &until,
        "--until",
        &until,
        "--token-out",
    ];
    let fail = lease_command(&host, "handoff", &handoff)
        .arg(host.config())
        .output()
        .unwrap();
    assert!(!fail.status.success());
    assert_eq!(lease_status(&host)["worker_epoch"], 1);
    let file = host.root.path().join("protected");
    let out = lease_command(&host, "handoff", &handoff)
        .arg(&file)
        .output()
        .unwrap();
    assert!(out.status.success(), "{:?}", out.stderr);
    assert_eq!(
        fs::metadata(&file).unwrap().permissions().mode() & 0o777,
        0o600
    );
    assert_eq!(
        post(&host.url, &host.token).send().await.unwrap().status(),
        401
    );
    host.token = fs::read_to_string(file).unwrap().trim().to_owned();
    assert!(!String::from_utf8_lossy(&out.stdout).contains(&host.token));
    host.start();
    let new = host.client(true).await;
    assert_eq!(
        call(&new, "session_list", json!({})).await["sessions"][0]["latest_turn"]["status"],
        "running"
    );
    let revoked = lease_command(&host, "revoke", &["--expect", "work", "1", "2", &until])
        .output()
        .unwrap();
    assert!(revoked.status.success());
    assert_eq!(lease_status(&host)["state"], "revoked");
    let stale = lease_command(
        &host,
        "renew",
        &[
            "--expect",
            "work",
            "1",
            "2",
            &until,
            "--until",
            &(now() + 3000).to_string(),
        ],
    )
    .output()
    .unwrap();
    assert!(!stale.status.success());
    assert_eq!(
        post(&host.url, &host.token).send().await.unwrap().status(),
        401
    );
    for _ in 0..80 {
        if lease_status(&host)["last_turn"]["status"] == "failed" {
            break;
        }
        sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(
        lease_status(&host)["last_turn"]["error"],
        "lease_or_storage_lost"
    );
    assert_eq!(kill(Pid::from_raw(pid), None), Err(Errno::ESRCH));
    assert_eq!(host.launches(), 1);
}

#[tokio::test]
async fn operator_dashboard_has_no_prompts_answers_credentials_or_provider_identity() {
    let host = Host::subscription();
    let c = host.client(true).await;
    let sid = open(&c, "hidden-request-id").await;
    let instruction = "</script><p>prompt-private</p>";
    start(&c, &sid, "hidden-id", instruction).await;
    let turn = finish(&c, &sid, "hidden-id").await;
    assert_eq!(turn["answer"], instruction);
    let folder = host.root.path().join("view");
    let run = |dir: &Path| {
        Command::new(BIN)
            .args(["dashboard", "--config"])
            .arg(host.config())
            .arg("--out")
            .arg(dir)
            .arg("--metadata-only")
            .output()
            .unwrap()
    };
    assert!(!run(&host.work("view")).status.success());
    assert!(run(&folder).status.success());
    assert!(!run(&folder).status.success());
    let html = fs::read_to_string(folder.join("index.html")).unwrap();
    assert!(html.contains(turn["turn_id"].as_str().unwrap()));
    let db = rusqlite::Connection::open(host.root.path().join("data/sessions.sqlite3")).unwrap();
    let provider: String = db
        .query_row("SELECT claude_id FROM sessions", [], |r| r.get(0))
        .unwrap();
    for hidden in [
        "hidden-request-id",
        "hidden-id",
        "prompt-private",
        SETUP_TOKEN,
        &host.token,
        &provider,
        host.root.path().to_str().unwrap(),
    ] {
        assert!(!html.contains(hidden));
    }
}

#[tokio::test]
async fn upgrade_preserves_v1_session_replay_and_receipt_bytes() {
    let mut host = Host::new();
    let c = host.client(true).await;
    let sid = open(&c, "before").await;
    start(&c, &sid, "first", "initial").await;
    let first = finish(&c, &sid, "first").await;
    let id = first["turn_id"].as_str().unwrap();
    host.stop();
    {
        // Restore the prior schema and original receipt shape for this assignment.
        let db =
            rusqlite::Connection::open(host.root.path().join("data/sessions.sqlite3")).unwrap();
        db.execute_batch(
            "DROP TABLE checks; DROP TABLE preparation; DROP TABLE followups;
            DROP INDEX session_turns; DROP INDEX turn_status; PRAGMA user_version=1;",
        )
        .unwrap();
        let mut receipt: Value = serde_json::from_str(
            &db.query_row(
                "SELECT body FROM artifacts WHERE turn_id=?1 AND kind='turn_receipt'",
                [id],
                |r| r.get::<_, String>(0),
            )
            .unwrap(),
        )
        .unwrap();
        for field in [
            "capture",
            "before_sha256",
            "after_sha256",
            "initial_sha256",
            "check",
            "model",
        ] {
            receipt.as_object_mut().unwrap().remove(field);
        }
        let body = format!("{receipt}\n");
        let hash = hex::encode(Sha256::digest(body.as_bytes()));
        db.execute(
            "UPDATE artifacts SET body=?2,sha256=?3 WHERE turn_id=?1 AND kind='turn_receipt'",
            rusqlite::params![id, body, hash],
        )
        .unwrap();
    }
    let old = receipt(&host, &first);
    host.start();
    let c = host.client(false).await;
    assert_eq!(open(&c, "before").await, sid);
    assert_eq!(start(&c, &sid, "first", "initial").await["turn_id"], id);
    assert_eq!(finish(&c, &sid, "first").await["answer"], "initial");
    assert_eq!(receipt(&host, &first), old);
    assert_eq!(host.launches(), 1);
    start(&c, &sid, "second", "follow").await;
    assert_eq!(
        finish(&c, &sid, "second").await["answer"],
        "initial -> follow"
    );
}

#[test]
fn slow_discovery_body_cannot_outlive_its_lease() {
    use std::{
        io::{Read, Write},
        net::TcpStream,
    };
    let mut host = Host::new();
    let address = host
        .url
        .strip_prefix("http://")
        .unwrap()
        .strip_suffix("/mcp")
        .unwrap();
    let mut connection = TcpStream::connect(address).unwrap();
    connection
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let request = r#"{"jsonrpc":"2.0","id":1,"method":"tools/list","params":{}}"#;
    write!(connection, "POST /mcp HTTP/1.1\r\nHost: {address}\r\nAuthorization: Bearer {}\r\nExpect: 100-continue\r\nContent-Type: application/json\r\nAccept: application/json, text/event-stream\r\nMCP-Protocol-Version: 2025-11-25\r\nContent-Length: {}\r\n\r\n",host.token,request.len()).unwrap();
    let mut header = [0; 25];
    connection.read_exact(&mut header).unwrap();
    assert_eq!(&header, b"HTTP/1.1 100 Continue\r\n\r\n");
    host.token = Uuid::new_v4().to_string();
    host.issue(2, now() + 300);
    connection.write_all(request.as_bytes()).unwrap();
    let mut status = [0; 12];
    connection.read_exact(&mut status).unwrap();
    assert_eq!(&status, b"HTTP/1.1 401");
}

fn dashboard(host: &Host, name: &str) -> (String, Value) {
    let dir = host.root.path().join(name);
    let out = Command::new(BIN)
        .args(["dashboard", "--config"])
        .arg(host.config())
        .arg("--out")
        .arg(&dir)
        .output()
        .unwrap();
    assert!(out.status.success());
    let html = fs::read_to_string(dir.join("index.html")).unwrap();
    let body = html
        .split_once("id=\"state\" type=\"application/json\">")
        .unwrap()
        .1
        .split_once("</script>")
        .unwrap()
        .0;
    let state: Value = serde_json::from_str(body).unwrap();
    (html, state)
}

#[tokio::test]
async fn local_output_escapes_markup_and_verifies_evidence_before_showing_it() {
    let host = Host::with_evidence();
    let client = host.client(false).await;
    let session = call(
        &client,
        "session_open",
        json!({"request_id":"private-ref","label":"Retry review"}),
    )
    .await;
    let sid = &session["session_id"];
    let script = "</script><script>window.untrusted=true</script>";
    start(&client, sid, "original", script).await;
    finish(&client, sid, "original").await;
    start(&client, sid, "run", "patch").await;
    let turn = finish(&client, sid, "run").await;
    let (html, state) = dashboard(&host, "screen");
    let session = &state["sessions"][0];
    assert_eq!(session["label"], "Retry review");
    let output = &session["turns"][0]["output"];
    assert!(output["patch"].as_str().unwrap().contains("new file mode"));
    assert_eq!(output["tests"][0]["text"], "2 tests passed");
    assert_eq!(output["answer"], turn["answer"]);
    for secret in [script, "private-ref", "CANARY", &host.token] {
        assert!(!html.contains(secret));
    }
    let db = rusqlite::Connection::open(host.root.path().join("data/sessions.sqlite3")).unwrap();
    db.execute(
        "UPDATE artifacts SET body='tampered' WHERE kind='patch'",
        [],
    )
    .unwrap();
    let (_, state) = dashboard(&host, "tamper");
    assert_eq!(
        state["sessions"][0]["turns"][0]["output"],
        json!({"unverified":true})
    );
}

#[tokio::test]
async fn live_operator_view_separates_assistant_text_tool_requests_and_final_output() {
    let host = Host::new();
    let c = host.client(true).await;
    let sid = open(&c, "ui").await;
    start(&c, &sid, "r", "dashboard-live").await;
    host.pids().await;
    for _ in 0..60 {
        let page = call(&c, "turn_read", json!({"session_id":sid,"request_id":"r"})).await;
        if page["events"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["kind"] == "tool")
        {
            break;
        }
        sleep(Duration::from_millis(50)).await;
    }
    let (html, state) = dashboard(&host, "running");
    let output = &state["sessions"][0]["turns"][0]["output"];
    assert_eq!(
        output["progress"][0]["text"],
        "Checking the execution lock."
    );
    assert_eq!(output["progress"][1], json!({"kind":"tool","text":"Read"}));
    assert!(output.get("answer").is_none());
    assert!(!html.contains("CANARY"));
    fs::write(host.work("release"), "go").unwrap();
    finish(&c, &sid, "r").await;
    let (_, state) = dashboard(&host, "finished");
    assert_eq!(
        state["sessions"][0]["turns"][0]["output"]["answer"],
        "The execution lock is held by the supervisor."
    );
}

#[tokio::test]
async fn an_expired_managed_caller_cannot_reopen_itself_or_erase_conversation_history() {
    let mut host = Host::new();
    let worker = host.client(false).await;
    let sid = open(&worker, "persistent-conversation").await;
    start(&worker, &sid, "original", "first").await;
    let done = finish(&worker, &sid, "original").await;
    let bytes = receipt(&host, &done);
    let old = host.token.clone();
    let expired = now() - 1;
    host.issue(1, expired);
    assert_eq!(post(&host.url, &old).send().await.unwrap().status(), 401);
    let until = (now() + 600).to_string();
    let expected = [
        "--expect",
        "work",
        "1",
        "1",
        &expired.to_string(),
        "--until",
        &until,
    ];
    assert!(
        !lease_command(&host, "renew", &expected)
            .output()
            .unwrap()
            .status
            .success()
    );
    let file = host.root.path().join("next.token");
    assert!(
        lease_command(&host, "handoff", &expected)
            .arg("--token-out")
            .arg(&file)
            .output()
            .unwrap()
            .status
            .success()
    );
    host.token = fs::read_to_string(file).unwrap().trim().to_string();
    host.start();
    assert_eq!(post(&host.url, &old).send().await.unwrap().status(), 401);
    let next = host.client(true).await;
    assert_eq!(open(&next, "persistent-conversation").await, sid);
    assert_eq!(
        receipt(&host, &finish(&next, &sid, "original").await),
        bytes
    );
    start(&next, &sid, "next", "second").await;
    assert_eq!(
        finish(&next, &sid, "next").await["answer"],
        "first -> second"
    );
    assert_eq!(host.launches(), 2);
}
