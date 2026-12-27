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
    let mut h = Host::local();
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
    let h = Host::local();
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
