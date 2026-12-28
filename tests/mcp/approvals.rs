use super::*;

const REVIEWER: &str = "test-reviewer-authority-1234567890-01234";
fn trial() -> Host {
    Host::configured(|cfg| {
        cfg["worker_features"] = json!(["approval_status"]);
        cfg["tools"] = json!("edit");
        cfg["execution"] = json!({"require_approval":true,"approval_sha256":hex::encode(Sha256::digest(REVIEWER.as_bytes()))});
    })
}

async fn reviewers(h: &Host) -> Client {
    h.client_with_token(false, format!("{}.{REVIEWER}", h.token))
        .await
}
async fn wait(c: &Client, sid: &Value, tid: &Value) -> Value {
    let requests = call(c, "approval_list", json!({"wait_ms":3500})).await;
    assert_eq!(requests["count"], 1, "{requests}");
    let item = &requests["pending"][0];
    assert_eq!(item["session_id"], *sid);
    assert_eq!(item["turn_id"], *tid);
    json!({"session_id":sid,"turn_id":tid,"approval_id":item["approval_id"]})
}

#[tokio::test]
async fn only_the_reviewer_sees_the_pending_diff_across_listener_restart() {
    let mut h = trial();
    let c = h.client(true).await;
    assert_eq!(call(&c, "approval_list", json!({})).await["count"], 0);
    let sid = open(&c, "project").await;
    fs::write(h.work("review.txt"), "context line\nbefore\nbefore\n").unwrap();
    let tid = start(&c, &sid, "one", "review-all").await["turn_id"].clone();
    let key = wait(&c, &sid, &tid).await;
    rejected(&c, "approval_read", key.clone(), "approval_forbidden").await;
    let r = reviewers(&h).await;
    let original = call(&r, "approval_read", key.clone()).await;
    let diff = original["diff"].as_str().unwrap();
    assert_eq!(diff.matches("-before").count(), 2);
    assert_eq!(diff.matches("+after").count(), 2);
    assert!(!diff.contains("context line"));
    h.start();
    let r = reviewers(&h).await;
    assert_eq!(call(&r, "approval_read", key.clone()).await, original);
    let mut decide = key.clone();
    decide["decision"] = json!("allow");
    call(&r, "approval_respond", decide).await;
    rejected(&r, "approval_read", key, "approval_inactive").await;
    assert_eq!(finish(&r, &sid, "one").await["status"], "succeeded");
    assert_eq!(
        fs::read_to_string(h.work("review.txt")).unwrap(),
        "context line\nafter\nafter\n"
    );
    assert_eq!(call(&r, "approval_list", json!({})).await["count"], 0);
    assert!(fs::read_dir(h.root.path().join("data")).unwrap().all(|p| {
        !p.unwrap()
            .file_name()
            .to_string_lossy()
            .starts_with("preview-")
    }));
}

#[tokio::test]
async fn stale_or_damaged_previews_do_not_authorize_a_different_edit() {
    for tamper in [true, false] {
        let h = trial();
        let c = h.client(false).await;
        let r = reviewers(&h).await;
        let sid = open(&c, "s").await;
        let tid = start(&c, &sid, "one", "write").await["turn_id"].clone();
        let mut key = wait(&r, &sid, &tid).await;
        let pending = call(&r, "approval_read", key.clone()).await;
        assert!(pending["diff"].as_str().unwrap().contains("+PRIVATE_INPUT"));
        assert!(
            !call(&c, "turn_read", json!({"session_id":sid,"turn_id":tid}))
                .await
                .to_string()
                .contains("PRIVATE_INPUT")
        );
        let code = if tamper {
            let copy = fs::read_dir(h.root.path().join("data"))
                .unwrap()
                .flatten()
                .find(|p| p.file_name().to_string_lossy().starts_with("preview-"))
                .unwrap();
            fs::write(copy.path(), b"{}").unwrap();
            "preview_unavailable"
        } else {
            fs::write(h.work("review.txt"), "changed outside").unwrap();
            let info = call(&r, "approval_read", key.clone()).await;
            assert_eq!(info["stale"], true);
            assert!(info["diff"].is_null());
            "approval_stale"
        };
        key["decision"] = json!("allow");
        rejected(&r, "approval_respond", key.clone(), code).await;
        key["decision"] = json!("deny");
        call(&r, "approval_respond", key).await;
        assert_eq!(finish(&c, &sid, "one").await["answer"], "denied");
        assert_eq!(h.work("review.txt").exists(), !tamper);
    }
}

#[tokio::test]
async fn oversize_and_sensitive_inputs_have_no_preview_or_history_copy() {
    for prompt in ["review-redacted", "review-large", "review-edit"] {
        let h = trial();
        let c = h.client(true).await;
        let r = reviewers(&h).await;
        let sid = open(&c, "s").await;
        let tid = start(&c, &sid, "one", prompt).await["turn_id"].clone();
        let mut key = wait(&r, &sid, &tid).await;
        let view = call(&r, "approval_read", key.clone()).await;
        assert!(view["diff"].is_null());
        assert_eq!(view["preview"], "withheld");
        key["review_id"] = view["review_id"].clone();
        key["decision"] = json!("allow");
        rejected(&r, "approval_respond", key.clone(), "preview_unavailable").await;
        key["decision"] = json!("deny");
        call(&r, "approval_respond", key).await;
        assert_eq!(finish(&c, &sid, "one").await["answer"], "denied");
    }
}

#[tokio::test]
async fn reviewer_can_recover_a_decision_after_lost_ack_without_reauthorizing() {
    for decision in ["allow", "deny"] {
        let mut h = trial();
        let c = h.client(false).await;
        let r = reviewers(&h).await;
        let sid = open(&c, "review").await;
        let tid = start(&c, &sid, "one", "write").await["turn_id"].clone();
        let key = wait(&c, &sid, &tid).await;
        let view = call(&r, "approval_read", key.clone()).await;
        let mut query = key.clone();
        query["status_only"] = json!(true);
        rejected(&c, "approval_read", query.clone(), "approval_forbidden").await;
        let pending = call(&r, "approval_read", query.clone()).await;
        assert_eq!(pending["state"], "pending");
        assert_eq!(pending["review_id"], view["review_id"]);
        assert!(pending.get("diff").is_none() && pending.get("target").is_none());
        let mut sent = key.clone();
        sent["decision"] = json!(decision);
        sent["review_id"] = json!("0".repeat(64));
        rejected(&r, "approval_respond", sent.clone(), "review_mismatch").await;
        assert!(!h.work("review.txt").exists());
        sent["review_id"] = view["review_id"].clone();
        call(&r, "approval_respond", sent.clone()).await;
        finish(&c, &sid, "one").await;
        h.start();
        let next = reviewers(&h).await;
        let result = call(&next, "approval_read", query.clone()).await;
        assert_eq!(result["review_id"], view["review_id"]);
        assert_eq!(result["state"], decision);
        assert!(result.get("diff").is_none() && result.get("target").is_none());
        assert_eq!(
            call(&next, "approval_respond", sent.clone()).await["decision"],
            decision
        );
        sent["decision"] = json!(if decision == "deny" { "allow" } else { "deny" });
        rejected(&next, "approval_respond", sent, "request_conflict").await;
        assert_eq!(h.work("review.txt").exists(), decision == "allow");
        assert_eq!(h.launches(), 1);
        h.token = Uuid::new_v4().to_string();
        h.issue(2, now() + 180);
        rejected(
            &reviewers(&h).await,
            "approval_read",
            query,
            "approval_inactive",
        )
        .await;
    }
}
