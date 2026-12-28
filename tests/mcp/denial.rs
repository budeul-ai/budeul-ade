use super::*;

#[tokio::test]
async fn a_confirmed_denial_never_replays_and_preserves_the_conversation() {
    for first in [true, false] {
        let mut h = Host::features(&["sessions"]);
        let c = h.client(false).await;
        let sid = open(&c, "s").await;
        if !first {
            start(&c, &sid, "earlier", "before").await;
            finish(&c, &sid, "earlier").await;
        }
        let id = start(&c, &sid, "blocked", "denied").await["turn_id"].clone();
        let denied = finish(&c, &sid, "blocked").await;
        assert_eq!(denied["status"], "failed");
        assert_eq!(denied["error"], "permission_denied");
        assert_eq!(denied["session_open"], true);
        assert!(denied["answer"].is_null());
        h.start();
        let c = h.client(true).await;
        assert_eq!(start(&c, &sid, "blocked", "denied").await["turn_id"], id);
        assert_eq!(
            call(&c, "session_list", json!({})).await["sessions"][0]["status"],
            "open"
        );
        start(&c, &sid, "follow", "allowed").await;
        assert_eq!(
            finish(&c, &sid, "follow").await["answer"],
            "denied -> allowed"
        );
        assert_eq!(h.launches(), if first { 2 } else { 3 });
    }
}

#[tokio::test]
async fn an_inconsistent_denial_is_never_resumable() {
    for prompt in ["denied-bad-exit", "denied-mismatch"] {
        let h = Host::features(&["legacy_resume"]);
        let c = h.client(false).await;
        let sid = open(&c, "s").await;
        start(&c, &sid, "deny", prompt).await;
        let t = finish(&c, &sid, "deny").await;
        assert_eq!(t["status"], "unknown", "{t}");
        assert_eq!(
            call(&c, "session_list", json!({})).await["quarantined"],
            true
        );
        rejected(
            &c,
            "session_resume",
            json!({"session_id":sid,"turn_id":t["turn_id"]}),
            "session_not_resumable",
        )
        .await;
    }
}

#[tokio::test]
async fn a_legacy_auto_close_requires_the_exact_denied_turn_and_explicit_intent() {
    let mut h = Host::features(&["sessions", "legacy_resume"]);
    let c = h.client(false).await;
    let sid = open(&c, "legacy").await;
    start(&c, &sid, "ready", "hello").await;
    finish(&c, &sid, "ready").await;
    let denied = start(&c, &sid, "blocked", "denied").await;
    let old = finish(&c, &sid, "blocked").await;
    let receipt_before = receipt(&h, &old);
    h.stop();
    {
        let db = rusqlite::Connection::open(h.root.path().join("data/sessions.sqlite3")).unwrap();
        db.execute_batch(
            "UPDATE sessions SET closed=1; DROP TABLE denied_sessions; PRAGMA user_version=2;",
        )
        .unwrap();
    }
    h.start();
    let c = h.client(true).await;
    let row = call(&c, "session_list", json!({})).await["sessions"][0].clone();
    assert_eq!(row["status"], "closed");
    assert_eq!(row["resume_turn_id"], denied["turn_id"]);
    rejected(
        &c,
        "session_resume",
        json!({"session_id":sid,"turn_id":"wrong"}),
        "session_not_resumable",
    )
    .await;
    let args = json!({"session_id":sid,"turn_id":row["resume_turn_id"]});
    for _ in 0..2 {
        assert_eq!(
            call(&c, "session_resume", args.clone()).await["status"],
            "open"
        );
    }
    assert_eq!(receipt(&h, &old), receipt_before);
    assert_eq!(h.launches(), 2);
    start(&c, &sid, "next", "hello again").await;
    assert_eq!(
        finish(&c, &sid, "next").await["answer"],
        "denied -> hello again"
    );
    call(&c, "session_close", json!({"session_id":sid})).await;
    assert_eq!(call(&c, "session_resume", args).await["status"], "closed");
    assert_eq!(h.launches(), 3);
}

#[tokio::test]
async fn receipts_distinguish_requested_label_cli_routing_and_observed_model() {
    let h = Host::configured(|cfg| {
        cfg["execution"] = json!({"models":{"cheap":"operator-private-name"}});
        cfg["public_models"] = json!({"canonical-provider-name":"actual"});
    });
    let c = h.client(false).await;
    let sid = open(&c, "s").await;
    call(&c,"turn_start",json!({"session_id":sid,"request_id":"first","prompt":"model-alias","options":{"model":"cheap","permission_mode":"plan"}})).await;
    let r = receipt(&h, &finish(&c, &sid, "first").await);
    assert_eq!(r["model"]["requested"], "cheap");
    assert_eq!(r["model"]["cli_selection"], "alias");
    assert_eq!(r["model"]["observed"], "actual");
    assert!(!r.to_string().contains("operator-private-name"));
    start(&c, &sid, "second", "model-alias").await;
    let r = receipt(&h, &finish(&c, &sid, "second").await);
    assert!(r["model"]["requested"].is_null());
    assert_eq!(r["model"]["cli_selection"], "reset_default");
}
