//! Exercise the actual desktop transport while an independent MCP client connects.
use super::*;
use std::io::Write;

struct Pipe {
    process: Child,
    read: BufReader<std::process::ChildStdout>,
}

impl Pipe {
    fn start(host: &mut Host) -> Self {
        host.stop();
        let mut process = Command::new(BIN)
            .args(["serve", "--config"])
            .arg(host.config())
            .arg("--desktop-pipe")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut read = BufReader::new(process.stdout.take().unwrap());
        let mut hello = String::new();
        read.read_line(&mut hello).unwrap();
        host.url = hello.trim().strip_prefix("listening on ").unwrap().into();
        Self { process, read }
    }

    fn call(&mut self, name: &str, arguments: Value) -> Value {
        let frame = json!({"name":name,"arguments":arguments});
        writeln!(self.process.stdin.as_mut().unwrap(), "{frame}").unwrap();
        let mut line = String::new();
        self.read.read_line(&mut line).unwrap();
        assert!(!line.contains("CANARY"));
        serde_json::from_str(&line).unwrap()
    }
}
impl Drop for Pipe {
    fn drop(&mut self) {
        drop(self.process.stdin.take());
        let _ = self.process.wait();
    }
}

#[tokio::test]
async fn desktop_pipe_and_headless_mcp_can_trade_control_without_replaying() {
    let mut host = Host::configured(|cfg| cfg["allow_followups"] = json!(true));
    let mut pipe = Pipe::start(&mut host);
    let state = pipe.call("state", json!({}));
    assert!(state["sessions"].as_array().unwrap().is_empty());
    assert!(
        pipe.call("state", json!({"revision":state["revision"]}))
            .is_null()
    );
    assert_eq!(pipe.call("run_shell", json!({}))["error"], "unknown_tool");
    let sid = pipe.call("session_open", json!({"request_id":"desktop"}))["session_id"].clone();
    let first = pipe.call(
        "turn_start",
        json!({"session_id":sid,"request_id":"run","prompt":"wait"}),
    );
    host.pids().await;
    let client = host.client(false).await;
    assert_eq!(
        call(&client, "session_list", json!({})).await["sessions"][0]["latest_turn"]["turn_id"],
        first["turn_id"]
    );
    // Closing the desktop-owned listener must leave the original supervisor intact.
    drop(pipe);
    host.start();
    let client = host.client(true).await;
    let replay = start(&client, &sid, "run", "wait").await;
    assert_eq!(replay["turn_id"], first["turn_id"]);
    assert_eq!(replay["status"], "running");
    fs::write(host.work("release"), "ok").unwrap();
    assert_eq!(finish(&client, &sid, "run").await["status"], "succeeded");
    let mut pipe = Pipe::start(&mut host);
    assert_eq!(
        pipe.call("state", json!({}))["sessions"][0]["turns"][0]["output"]["answer"],
        "wait"
    );
    assert_eq!(host.launches(), 1);
    host.token = Uuid::new_v4().to_string();
    host.issue(2, now() + 120);
    assert_eq!(pipe.call("state", json!({}))["error"], "lease_changed");
    assert_eq!(
        pipe.call("session_open", json!({"request_id":"stale"}))["error"],
        "lease_changed"
    );
}

#[test]
fn operator_identity_survives_a_restart_but_not_a_handoff() {
    let mut host = Host::new();
    let mut first = Pipe::start(&mut host);
    let identity = first.call("identity", json!({}));
    assert_eq!(identity.as_object().unwrap().len(), 2);
    for field in ["tree", "scope"] {
        let opaque = identity[field].as_str().unwrap();
        assert_eq!(opaque.len(), 64);
        assert!(opaque.bytes().all(|b| b.is_ascii_hexdigit()));
    }
    for private in [&host.token, host.root.path().to_str().unwrap()] {
        assert!(!identity.to_string().contains(private));
    }
    drop(first);
    let mut second = Pipe::start(&mut host);
    assert_eq!(second.call("identity", json!({})), identity);
    host.token = Uuid::new_v4().to_string();
    host.issue(2, now() + 120);
    assert_eq!(second.call("identity", json!({}))["error"], "lease_changed");
    drop(second);
    let new = Pipe::start(&mut host).call("identity", json!({}));
    assert_eq!(identity["tree"], new["tree"]);
    assert_ne!(identity["scope"], new["scope"]);
}

#[test]
fn desktop_pipe_rejects_partial_or_oversized_input_before_dispatch() {
    for frame in [
        b"{\"name\":\"session_open\",\"arguments\":{\"request_id\":\"cut\"}}".to_vec(),
        vec![b' '; 512 * 1024 + 1],
    ] {
        let mut host = Host::new();
        let mut pipe = Pipe::start(&mut host);
        pipe.process
            .stdin
            .take()
            .unwrap()
            .write_all(&frame)
            .unwrap();
        assert!(!pipe.process.wait().unwrap().success());
        let mut next = Pipe::start(&mut host);
        assert_eq!(next.call("state", json!({}))["sessions"], json!([]));
    }
}

#[tokio::test]
async fn desktop_can_review_a_manual_turn_from_an_mcp_controller() {
    let mut host = Host::configured(|cfg| cfg["tools"] = json!("edit"));
    let mut pipe = Pipe::start(&mut host);
    let client = host.client(false).await;
    let sid = open(&client, "trial").await;
    let tid=call(&client,"turn_start",json!({"session_id":sid,"request_id":"manual","prompt":"please write","options":{"permission_mode":"manual"}})).await["turn_id"].clone();
    for _ in 0..80 {
        let state = pipe.call("state", json!({}));
        assert!(!state.to_string().contains("PRIVATE_INPUT"));
        let turn = &state["sessions"][0]["turns"][0];
        if let Some(id) = turn["approval"]["approval_id"].as_str() {
            assert_eq!(turn["execution"]["options"]["permission_mode"], "manual");
            assert_eq!(turn["approval"]["target"], "review.txt");
            let reply = pipe.call(
                "approval_respond",
                json!({"session_id":sid,"turn_id":tid,"approval_id":id,"decision":"allow"}),
            );
            assert_eq!(reply["decision"], "allow");
            assert_eq!(finish(&client, &sid, "manual").await["answer"], "approved");
            return;
        }
        sleep(Duration::from_millis(40)).await;
    }
    panic!("approval not displayed");
}

#[tokio::test]
async fn focused_pages_reconstruct_history_revalidate_outputs_and_stream_new_events() {
    let mut h = Host::new();
    let mut pipe = Pipe::start(&mut h);
    let c = h.client(false).await;
    let a = open(&c, "one").await;
    let b = open(&c, "two").await;
    for (sid, key, prompt) in [
        (&a, "one", "first"),
        (&a, "two", "second"),
        (&b, "three", "other"),
    ] {
        start(&c, sid, key, prompt).await;
        assert_eq!(finish(&c, sid, key).await["status"], "succeeded");
    }
    let full = pipe.call("state", json!({"session_id":a}));
    let focused = pipe.call("state", json!({"format":"selection","session_id":a}));
    let latest = &focused["sessions"][0]["turns"][0];
    assert_eq!(latest["output"], full["sessions"][0]["turns"][0]["output"]);
    assert_eq!(
        focused["sessions"][0]["configuration"],
        full["sessions"][0]["configuration"]
    );
    assert!(focused["sessions"][0]["turns"][1].get("output").is_none());
    assert!(focused["sessions"][1]["turns"][0].get("output").is_none());
    assert_eq!(focused["sessions"][0]["turnCount"], 2);
    let historical = pipe.call(
        "state",
        json!({"format":"selection","session_id":a,"history":true}),
    );
    assert_eq!(
        historical["sessions"][0]["turns"],
        full["sessions"][0]["turns"]
    );
    let mut bulk_request = json!({"format":"histories","session_ids":[b,a]});
    let batch = pipe.call("state", bulk_request.clone());
    assert_eq!(batch["sessions"].as_array().unwrap().len(), 2);
    assert_eq!(batch["sessions"][0]["id"], b);
    assert_eq!(batch["sessions"][1], historical["sessions"][0]);
    assert_eq!(batch["output_truncated"], false);
    bulk_request["revision"] = batch["revision"].clone();
    assert!(pipe.call("state", bulk_request.clone()).is_null());
    bulk_request["session_ids"] = json!([a]);
    assert_eq!(
        pipe.call("state", bulk_request.clone())["sessions"],
        json!([historical["sessions"][0]])
    );
    bulk_request["session_ids"] = json!([a, a]);
    assert_eq!(
        pipe.call("state", bulk_request.clone())["error"],
        "invalid_arguments"
    );
    bulk_request["session_ids"] = json!([a, "other"]);
    assert_eq!(
        pipe.call("state", bulk_request)["error"],
        "session_not_found"
    );
    let mut args =
        json!({"format":"selection","session_id":a,"revision":focused["revision"],"history":null});
    assert!(pipe.call("state", args.clone()).is_null());
    args["turn_id"] = focused["sessions"][0]["turns"][1]["id"].clone();
    let previous = pipe.call("state", args);
    assert_eq!(
        previous["sessions"][0]["turns"][1]["output"]["answer"],
        "first"
    );
    let cached = json!({"format":"selection","session_id":a,"known_turn_id":latest["id"],"output_digest":latest["outputDigest"]});
    let reuse = pipe.call("state", cached.clone());
    assert_eq!(reuse["sessions"][0]["turns"][0]["outputUnchanged"], true);
    let db = rusqlite::Connection::open(h.root.path().join("data/sessions.sqlite3")).unwrap();
    db.execute(
        "UPDATE turns SET answer='altered' WHERE id=?1",
        [latest["id"].as_str().unwrap()],
    )
    .unwrap();
    let corrupt = pipe.call("state", cached);
    assert_eq!(
        corrupt["sessions"][0]["turns"][0]["output"]["unverified"],
        true
    );
    let turn = start(&c, &b, "wait", "dashboard-live").await;
    h.pids().await;
    let mut request = json!({"format":"selection","session_id":b,"known_turn_id":turn["turn_id"]});
    // The fixture can write its PID file before the supervisor stores "Read".
    // Save the sequence from the first snapshot that shows the event.
    let read = json!({"kind":"tool","text":"Read"});
    let mut prior = None;
    for _ in 0..100 {
        let state = pipe.call("state", request.clone());
        let progress = &state["sessions"][0]["turns"][0]["output"]["progress"];
        if progress.as_array().is_some_and(|p| p.contains(&read)) {
            prior = Some(state);
            break;
        }
        sleep(Duration::from_millis(40)).await;
    }
    let prior = prior.expect("Read event was not stored");
    let prev = &prior["sessions"][0]["turns"][0];
    assert_eq!(prev["id"], turn["turn_id"]);
    assert_eq!(prev["status"], "running");
    request["after_seq"] = prev["events"].clone();
    db.execute(
        "INSERT INTO events SELECT ?1,max(seq)+1,'assistant','next' FROM events WHERE turn_id=?1",
        [turn["turn_id"].as_str().unwrap()],
    )
    .unwrap();
    let delta = pipe.call("state", request.clone());
    let out = &delta["sessions"][0]["turns"][0]["output"];
    assert_eq!(out["afterSeq"], prev["events"]);
    assert_eq!(out["progress"], json!([{"kind":"assistant","text":"next"}]));
    fs::write(h.work("release"), "ok").unwrap();
    let done = finish(&c, &b, "wait").await;
    let terminal = pipe.call("state", request);
    assert_eq!(
        terminal["sessions"][0]["turns"][0]["output"]["answer"],
        done["answer"]
    );
}

#[tokio::test]
async fn persistent_owner_reopens_without_a_clock_or_an_implicit_http_identity() {
    let mut host = Host::local();
    assert!(!host.root.path().join("lease.json").exists());
    assert_eq!(
        post(&host.url, &host.token).send().await.unwrap().status(),
        401
    );
    let (scope, sid, turn);
    {
        let mut pipe = Pipe::start(&mut host);
        scope = pipe.call("identity", json!({}));
        assert!(scope["scope"].is_string());
        assert_eq!(
            pipe.call("workspace_capabilities", json!({}))["authorization"],
            "local"
        );
        sid = pipe.call("session_open", json!({"request_id":"a"}))["session_id"].clone();
        turn = pipe.call(
            "turn_start",
            json!({"session_id":sid,"request_id":"t","prompt":"first"}),
        )["turn_id"]
            .clone();
        assert!(turn.is_string());
        for _ in 0..150 {
            if pipe.call("turn_read", json!({"session_id":sid,"turn_id":turn}))["status"]
                == "succeeded"
            {
                break;
            }
            sleep(Duration::from_millis(20)).await;
        }
        assert_eq!(
            pipe.call("turn_read", json!({"session_id":sid,"turn_id":turn}))["answer"],
            "first"
        );
    }
    // An unrelated managed lease has no effect on this owner.
    host.issue(42, 0);
    let mut pipe = Pipe::start(&mut host);
    assert_eq!(pipe.call("identity", json!({})), scope);
    assert_eq!(
        pipe.call("session_open", json!({"request_id":"a"}))["session_id"],
        sid
    );
    assert_eq!(
        pipe.call(
            "turn_start",
            json!({"session_id":sid,"request_id":"t","prompt":"first"})
        )["turn_id"],
        turn
    );
    assert_eq!(host.launches(), 1);
    assert_eq!(
        post(&host.url, &host.token).send().await.unwrap().status(),
        401
    );
}
