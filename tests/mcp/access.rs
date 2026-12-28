use super::*;
use rmcp::model::SubscriptionFilter;

fn admin(h: &Host, op: &str, options: &[&str]) -> Command {
    let mut c = Command::new(BIN);
    c.args(["access", op, "--config"])
        .arg(h.config())
        .args(options);
    c
}
fn ok(c: &mut Command) -> Value {
    let res = c.output().unwrap();
    assert!(
        res.status.success(),
        "{}",
        String::from_utf8_lossy(&res.stderr)
    );
    let text = String::from_utf8(res.stdout).unwrap();
    assert!(!text.contains("token") && !text.contains("hash"));
    serde_json::from_str(&text).unwrap()
}
pub(super) fn issue(h: &Host, id: &str, role: &str, until: Option<u64>) -> String {
    let path = h.root.path().join(format!("{id}.token"));
    let mut c = admin(h, "issue", &["--client", id, "--role", role, "--token-out"]);
    c.arg(&path);
    if let Some(value) = until {
        c.arg("--until").arg(value.to_string());
    }
    let record = ok(&mut c);
    assert_eq!(record["role"], role);
    assert_eq!(record["expires_at"], json!(until));
    assert_eq!(
        fs::metadata(&path).unwrap().permissions().mode() & 0o777,
        0o600
    );
    let token = fs::read_to_string(path).unwrap().trim().to_string();
    assert!(!record.to_string().contains(&token));
    token
}

#[tokio::test]
async fn scoped_roles_rotation_and_independent_revocation_survive_restart() {
    let mut h = Host::local_features(&["events", "approval_status"]);
    let a = issue(&h, "alpha", "worker", None);
    let b = issue(&h, "beta", "worker", None);
    let settings = issue(&h, "config", "settings", None);
    let s = h.client_with_token(false, settings).await;
    let first = h.client_with_token(false, a.clone()).await;
    let sid = open(&first, "first").await;
    let cursor = call(&first, "workspace_events", json!({})).await["next_cursor"].clone();
    rejected(
        &s,
        "session_open",
        json!({"request_id":"x"}),
        "settings_only",
    )
    .await;
    assert_eq!(
        call(&s, "workspace_settings", json!({})).await["can_manage"],
        true
    );
    rejected(
        &first,
        "workspace_settings",
        json!({"request_id":"x","settings":{},"expected_revision":0}),
        "workspace_settings_forbidden",
    )
    .await;
    let other = Host::local();
    assert_eq!(post(&other.url, &a).send().await.unwrap().status(), 401);
    let invalid = admin(
        &h,
        "issue",
        &["--client", "unpublished", "--role", "worker", "--token-out"],
    )
    .arg(h.work("invalid.token"))
    .output()
    .unwrap();
    assert!(!invalid.status.success());
    assert!(String::from_utf8_lossy(&invalid.stderr).contains("invalid_credential_destination"));
    assert!(!h.work("invalid.token").exists());
    let block = h.root.path().join("beta.token");
    let mut rotate = admin(
        &h,
        "rotate",
        &["--client", "alpha", "--expect", "1", "--token-out"],
    );
    assert!(!rotate.arg(block).output().unwrap().status.success());
    assert_eq!(open(&first, "first").await, sid);
    let next = h.root.path().join("next.token");
    let mut stream = first
        .listen(
            SubscriptionFilter::builder()
                .resource_subscription("ade://workspace/approvals")
                .build(),
        )
        .await
        .unwrap();
    assert_eq!(
        ok(admin(
            &h,
            "rotate",
            &["--client", "alpha", "--expect", "1", "--token-out"]
        )
        .arg(&next))["version"],
        2
    );
    assert_eq!(post(&h.url, &a).send().await.unwrap().status(), 401);
    assert!(matches!(
        timeout(Duration::from_secs(4), stream.next())
            .await
            .unwrap(),
        Ok(None) | Err(_)
    ));
    assert!(
        !admin(&h, "revoke", &["--client", "alpha", "--expect", "1"])
            .output()
            .unwrap()
            .status
            .success()
    );
    let active = fs::read_to_string(next).unwrap().trim().to_string();
    let current = h.client_with_token(true, active.clone()).await;
    rejected(
        &current,
        "workspace_events",
        json!({"cursor":cursor}),
        "invalid_cursor",
    )
    .await;
    assert_eq!(open(&current, "first").await, sid);
    ok(&mut admin(
        &h,
        "revoke",
        &["--client", "alpha", "--expect", "2"],
    ));
    h.start();
    assert_eq!(post(&h.url, &active).send().await.unwrap().status(), 401);
    let second = h.client_with_token(false, b).await;
    assert_eq!(open(&second, "first").await, sid);
    let rows = ok(&mut admin(&h, "list", &[]));
    assert_eq!(rows["clients"][0]["state"], "revoked");
    assert_eq!(rows["clients"][1]["state"], "active");
    assert!(
        !admin(
            &h,
            "issue",
            &["--client", "alpha", "--role", "worker", "--token-out"]
        )
        .arg(h.root.path().join("reissue"))
        .output()
        .unwrap()
        .status
        .success()
    );
    assert!(!h.root.path().join("lease.json").exists());
}

#[tokio::test]
async fn expiring_one_client_does_not_cancel_a_running_turn_but_discards_its_queue() {
    let h = Host::configured(|cfg| {
        cfg.as_object_mut().unwrap().remove("lease_file");
        cfg["access"] = json!("local");
        cfg["allow_followups"] = json!(true);
    });
    let other = issue(&h, "long", "worker", None);
    let b = h.client_with_token(false, other).await;
    let key = issue(&h, "short", "worker", Some(now() + 3));
    let a = h.client_with_token(false, key.clone()).await;
    let sid = open(&a, "same").await;
    let tid = start(&a, &sid, "job", "wait").await["turn_id"].clone();
    h.pids().await;
    let args = json!({"turn_id":tid,"session_id":sid,"request_id":"child","prompt":"never","action":"queue"});
    assert_eq!(call(&a, "turn_followup", args).await["delivery"], "pending");
    for _ in 0..90 {
        if post(&h.url, &key).send().await.unwrap().status() == 401 {
            break;
        }
        sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(post(&h.url, &key).send().await.unwrap().status(), 401);
    assert_eq!(
        call(&b, "turn_read", json!({"session_id":sid,"turn_id":tid})).await["status"],
        "running"
    );
    fs::write(h.work("release"), "continue").unwrap();
    assert_eq!(finish(&b, &sid, "job").await["status"], "succeeded");
    assert_eq!(
        call(
            &b,
            "turn_followup",
            json!({"turn_id":tid,"session_id":sid,"request_id":"child","action":"status"})
        )
        .await["delivery"],
        "discarded"
    );
    start(&b, &sid, "next", "continue").await;
    assert_eq!(finish(&b, &sid, "next").await["answer"], "wait -> continue");
    assert_eq!(h.launches(), 2);
}

#[tokio::test]
async fn only_a_current_reviewer_may_answer_a_local_approval() {
    let h = Host::configured(|cfg| {
        cfg.as_object_mut().unwrap().remove("lease_file");
        cfg["access"] = json!("local");
        cfg["tools"] = json!("edit");
        cfg["execution"] = json!({"require_approval":true,"approval_seconds":20});
    });
    let w = h
        .client_with_token(false, issue(&h, "w", "worker", None))
        .await;
    let old = issue(&h, "old", "reviewer", None);
    let r = h.client_with_token(false, old.clone()).await;
    let next = h
        .client_with_token(false, issue(&h, "new", "reviewer", None))
        .await;
    let sid = open(&w, "one").await;
    let tid = start(&w, &sid, "one", "write").await["turn_id"].clone();
    let item = call(&r, "approval_list", json!({"wait_ms":5000})).await["pending"][0].clone();
    let mut request = json!({"session_id":sid,"turn_id":tid,"approval_id":item["approval_id"]});
    let original = call(&r, "approval_read", request.clone()).await;
    let fresh = call(&next, "approval_read", request.clone()).await;
    assert_ne!(original["review_id"], fresh["review_id"]);
    rejected(
        &r,
        "turn_cancel",
        json!({"session_id":sid,"turn_id":tid}),
        "reviewer_read_only",
    )
    .await;
    rejected(
        &r,
        "turn_read",
        json!({"session_id":sid,"turn_id":tid,"view":"answer"}),
        "reviewer_read_only",
    )
    .await;
    ok(&mut admin(
        &h,
        "revoke",
        &["--client", "old", "--expect", "1"],
    ));
    assert_eq!(post(&h.url, &old).send().await.unwrap().status(), 401);
    let mut missing = request.clone();
    missing["decision"] = json!("allow");
    rejected(&next, "approval_respond", missing, "review_mismatch").await;
    request["review_id"] = original["review_id"].clone();
    request["decision"] = json!("deny");
    rejected(
        &next,
        "approval_respond",
        request.clone(),
        "review_mismatch",
    )
    .await;
    request["review_id"] = fresh["review_id"].clone();
    call(&next, "approval_respond", request).await;
    assert_eq!(finish(&w, &sid, "one").await["answer"], "denied");
}

#[tokio::test]
async fn progress_cannot_delay_revocation_of_an_approval_only_subscriber() {
    let h = Host::local_features(&["sessions"]);
    let worker = h
        .client_with_token(false, issue(&h, "agent", "worker", None))
        .await;
    let reviewer = h
        .client_with_token(false, issue(&h, "observer", "reviewer", None))
        .await;
    let mut stream = reviewer
        .listen(
            SubscriptionFilter::builder()
                .resource_subscription("ade://workspace/approvals")
                .build(),
        )
        .await
        .unwrap();
    let sid = open(&worker, "active").await;
    start(&worker, &sid, "work", "steady-progress").await;
    for _ in 0..100 {
        let state = call(&worker, "session_list", json!({})).await;
        if state["sessions"][0]["latest_turn"]["last_seq"]
            .as_u64()
            .unwrap_or_default()
            >= 4
        {
            break;
        }
        sleep(Duration::from_millis(30)).await;
    }
    ok(&mut admin(
        &h,
        "revoke",
        &["--client", "observer", "--expect", "1"],
    ));
    let closed = timeout(Duration::from_secs(3), stream.next()).await;
    fs::write(h.work("release"), "done").unwrap();
    let result = finish(&worker, &sid, "work").await;
    assert_eq!(result["status"], "succeeded");
    let list = call(&worker, "session_list", json!({})).await;
    assert!(
        list["sessions"][0]["latest_turn"]["last_seq"]
            .as_u64()
            .unwrap()
            > 4
    );
    assert!(matches!(closed, Ok(Ok(None) | Err(_))));
}

#[tokio::test]
async fn a_listener_cannot_reuse_its_reader_after_the_database_is_replaced() {
    let mut h = Host::local();
    let key = issue(&h, "agent", "worker", None);
    assert_eq!(post(&h.url, &key).send().await.unwrap().status(), 200);
    let db = h.root.path().join("data/sessions.sqlite3");
    let original = h.root.path().join("data/original.sqlite3");
    fs::rename(&db, &original).unwrap();
    fs::write(&db, []).unwrap();
    let status = post(&h.url, &key).send().await.unwrap().status();
    fs::rename(original, db).unwrap();
    h.stop();
    assert_eq!(status, 401);
}

#[tokio::test]
async fn discovery_is_scoped_to_each_client_on_the_same_endpoint() {
    let h = Host::local_features(&["events", "settings", "approval_status"]);
    let mut assignment = None;
    for (name, role, legacy) in [
        ("agent", "worker", true),
        ("review", "reviewer", false),
        ("prefs", "settings", true),
        ("replacement", "worker", false),
    ] {
        let client = h
            .client_with_token(legacy, issue(&h, name, role, None))
            .await;
        let tools = client.list_all_tools().await.unwrap();
        let has = |key: &str| tools.iter().any(|t| t.name == key);
        assert!(has("workspace_capabilities"));
        assert_eq!(has("turn_start"), role == "worker");
        assert_eq!(has("turn_cancel"), role == "worker");
        assert_eq!(has("turn_read"), role != "settings");
        assert_eq!(has("workspace_settings"), role != "reviewer");
        assert_eq!(has("approval_respond"), role == "reviewer");
        assert_eq!(has("approval_read"), role == "reviewer");
        assert!(!has("check_start") && !has("turn_followup"));
        let schema = |key: &str| &tools.iter().find(|t| t.name == key).unwrap().input_schema;
        if role == "worker" {
            assert_eq!(schema("workspace_settings")["properties"], json!({}));
            assert!(
                schema("turn_read")["properties"]
                    .get("page_token")
                    .is_some()
            );
        } else if role == "reviewer" {
            assert_eq!(
                schema("turn_read")["properties"]["view"]["enum"],
                json!(["status"])
            );
            assert!(
                schema("turn_read")["properties"]
                    .get("page_token")
                    .is_none()
            );
            assert_eq!(
                schema("session_history")["properties"]["include_answers"]["enum"],
                json!([false])
            );
        } else {
            assert!(schema("workspace_settings")["properties"]["settings"].is_object());
        }
        let resources = client.list_all_resources().await.unwrap();
        let expected = if role == "settings" {
            vec![]
        } else {
            vec![
                "ade://workspace/events",
                "ade://workspace/turn-status",
                "ade://workspace/approvals",
            ]
        };
        assert_eq!(
            resources
                .iter()
                .map(|item| item.uri.as_str())
                .collect::<Vec<_>>(),
            expected
        );
        let caps = call(&client, "workspace_capabilities", json!({})).await;
        assert_eq!(caps["caller"]["role"], role);
        assert_eq!(caps["caller"]["can_review"], role == "reviewer");
        assert_eq!(caps["caller"]["can_manage"], role == "settings");
        assert_eq!(caps["caller"]["can_start"], role == "worker");
        assert_eq!(
            caps["caller"]["turn_read_views"],
            match role {
                "reviewer" => json!(["status"]),
                "settings" => json!([]),
                _ => json!(["status", "events", "answer"]),
            }
        );
        assert_eq!(
            caps["approval_views"],
            match role {
                "reviewer" => json!(["approval_list", "approval_read"]),
                "settings" => json!([]),
                _ => json!(["approval_list"]),
            }
        );
        assert_eq!(caps.get("execution_slot").is_none(), role == "settings");
        assert!(
            caps["assignment_id"]
                .as_str()
                .is_some_and(|s| s.len() == 64)
        );
        assert_eq!(
            *assignment.get_or_insert(caps["assignment_id"].clone()),
            caps["assignment_id"]
        );
        assert!(!caps.to_string().contains(h.root.path().to_str().unwrap()));
    }
    let other = Host::new();
    let different = call(
        &other.client(false).await,
        "workspace_capabilities",
        json!({}),
    )
    .await;
    assert_ne!(different["assignment_id"], assignment.unwrap());
    assert!(!h.work("launches").exists());
}

#[tokio::test]
async fn changing_worker_features_preserves_sessions_and_resets_discovery() {
    let mut host = Host::features(&[
        "sessions",
        "settings",
        "events",
        "approval_status",
        "legacy_resume",
    ]);
    let worker = host.client(true).await;
    let sid = open(&worker, "persist").await;
    let names = worker
        .list_all_tools()
        .await
        .unwrap()
        .into_iter()
        .map(|t| t.name.to_string())
        .collect::<Vec<_>>();
    assert_eq!(names.len(), 13);
    for name in [
        "session_list",
        "session_close",
        "session_history",
        "session_resume",
        "session_settings",
        "workspace_settings",
        "workspace_events",
        "approval_list",
    ] {
        assert!(names.iter().any(|n| n == name), "{name}");
    }
    let caps = call(
        &worker,
        "workspace_capabilities",
        json!({"status_only":true}),
    )
    .await;
    assert!(caps.get("execution").is_none() && caps["workspace_events"]["next_cursor"].is_string());
    let path = host.config();
    host.stop();
    let mut config: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    config["worker_features"] = json!(["settings"]);
    private(&path, &config);
    host.start();
    let w = host.client(false).await;
    let next = call(&w, "workspace_capabilities", json!({"status_only":true})).await;
    assert_eq!(next["assignment_id"], caps["assignment_id"]);
    assert!(next.get("session_history").is_none() && next.get("workspace_events").is_none());
    assert_eq!(next["approval_views"], json!([]));
    assert_eq!(w.list_all_tools().await.unwrap().len(), 7);
    assert_eq!(open(&w, "persist").await, sid);
    for (name, args) in [
        ("session_list", json!({})),
        ("session_history", json!({"session_ids":[sid]})),
        ("session_resume", json!({"session_id":sid,"turn_id":"gone"})),
        ("workspace_events", json!({})),
        ("approval_list", json!({})),
    ] {
        rejected(&w, name, args, "tool_disabled").await;
    }
    assert_eq!(
        call(&w, "workspace_settings", json!({})).await["can_manage"],
        false
    );
    rejected(
        &w,
        "workspace_settings",
        json!({"settings":{},"expected_revision":0,"request_id":"blocked"}),
        "workspace_settings_forbidden",
    )
    .await;
    assert!(!host.work("launches").exists());
}
