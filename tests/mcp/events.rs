use super::*;
use rmcp::{
    model::{ReadResourceRequestParams, ServerNotification, SubscriptionFilter},
    service::Subscription,
};

const EVENTS: &str = "ade://workspace/events";
const TURN_STATUS: &str = "ade://workspace/turn-status";
const APPROVALS: &str = "ade://workspace/approvals";
async fn update(subscription: &mut Subscription, uri: &str) {
    let frame = timeout(Duration::from_secs(4), subscription.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    let text = serde_json::to_string(&frame).unwrap();
    assert!(!text.contains("review.txt") && !text.contains("PRIVATE_INPUT"));
    let ServerNotification::ResourceUpdatedNotification(update) = frame else {
        panic!("unexpected frame")
    };
    assert_eq!(update.params.uri, uri);
}

#[tokio::test]
async fn modern_mcp_pushes_exact_resource_updates_and_closes_on_handoff() {
    let mut h = Host::configured(|cfg| {
        cfg["worker_features"] = json!(["events", "approval_status"]);
        cfg["tools"] = json!("edit");
    });
    let c = h.client(false).await;
    let legacy = h.client(true).await;
    let advertised = c.list_all_resources().await.unwrap();
    assert_eq!(
        advertised
            .iter()
            .map(|r| r.uri.as_str())
            .collect::<Vec<_>>(),
        [EVENTS, TURN_STATUS, APPROVALS]
    );
    assert_eq!(
        c.peer_info()
            .unwrap()
            .capabilities
            .resources
            .as_ref()
            .unwrap()
            .subscribe,
        Some(true)
    );
    assert_ne!(
        legacy
            .peer_info()
            .unwrap()
            .capabilities
            .resources
            .as_ref()
            .unwrap()
            .subscribe,
        Some(true)
    );
    let mut approvals = c
        .listen(
            SubscriptionFilter::builder()
                .resource_subscriptions([APPROVALS, "ade://unknown"])
                .build(),
        )
        .await
        .unwrap();
    assert_eq!(
        approvals
            .acknowledged()
            .resource_subscriptions
            .as_deref()
            .unwrap(),
        [APPROVALS]
    );
    let mut events = c
        .listen(
            SubscriptionFilter::builder()
                .resource_subscription(EVENTS)
                .build(),
        )
        .await
        .unwrap();
    let sid = open(&legacy, "s").await;
    start(&legacy, &sid, "first", "hello").await;
    finish(&legacy, &sid, "first").await;
    update(&mut events, EVENTS).await;
    events.cancel().await.unwrap();
    assert!(
        timeout(Duration::from_millis(240), approvals.next())
            .await
            .is_err()
    );
    let active=call(&legacy,"turn_start",json!({"session_id":sid,"request_id":"write","prompt":"write","options":{"permission_mode":"manual"}})).await;
    update(&mut approvals, APPROVALS).await;
    let res = c
        .read_resource(ReadResourceRequestParams::new(APPROVALS))
        .await
        .unwrap();
    let body = serde_json::to_value(res).unwrap();
    let public: Value =
        serde_json::from_str(body["contents"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(public, json!({"pending_approvals":1}));
    call(
        &legacy,
        "turn_cancel",
        json!({"session_id":sid,"turn_id":active["turn_id"]}),
    )
    .await;
    update(&mut approvals, APPROVALS).await;
    assert_eq!(finish(&legacy, &sid, "write").await["status"], "cancelled");
    assert!(!h.work("review.txt").exists());
    h.token = Uuid::new_v4().to_string();
    h.issue(2, now() + 100);
    let ended = timeout(Duration::from_secs(3), approvals.next())
        .await
        .unwrap();
    assert!(matches!(ended, Ok(None) | Err(_)));
}

#[tokio::test]
async fn event_cursor_resumes_across_disconnect_and_never_carries_content() {
    let mut h = Host::features(&["events"]);
    let c = h.client(false).await;
    let initial = call(&c, "workspace_events", json!({})).await;
    assert_eq!(initial["events"], json!([]));
    let sid = open(&c, "example").await;
    let mut req =
        json!({"cursor":initial["next_cursor"],"wait_ms":4000,"limit":1,"max_bytes":1024});
    let other = h.client(true).await;
    let job = async {
        sleep(Duration::from_millis(170)).await;
        start(&other, &sid, "private-key", "private instruction").await
    };
    let (first, turn) = tokio::join!(call(&c, "workspace_events", req.clone()), job);
    assert_eq!(first["events"][0]["turn_id"], turn["turn_id"]);
    assert_eq!(first["events"][0]["state"], "queued");
    let done = finish(&c, &sid, "private-key").await;
    assert_eq!(done["status"], "succeeded");
    req["cursor"] = first["next_cursor"].clone();
    req["wait_ms"] = json!(0);
    let next = call(&c, "workspace_events", req.clone()).await;
    h.start();
    let c = h.client(true).await;
    assert_eq!(call(&c, "workspace_events", req.clone()).await, next);
    let mut seq = 1;
    loop {
        let page = call(&c, "workspace_events", req.clone()).await;
        assert!(
            serde_json::to_vec(&rmcp::model::CallToolResult::structured(page.clone()))
                .unwrap()
                .len()
                <= 1024
        );
        assert!(!page.to_string().contains("private"));
        let event = &page["events"][0];
        seq += 1;
        assert_eq!(event["seq"], seq);
        req["cursor"] = page["next_cursor"].clone();
        if !page["has_more"].as_bool().unwrap() {
            assert_eq!(event["state"], "succeeded");
            break;
        }
    }
    let head = call(&c, "workspace_events", json!({})).await;
    assert_eq!(head["next_cursor"], req["cursor"]);
    assert_eq!(
        call(&c, "workspace_events", req.clone()).await["events"],
        json!([])
    );
    assert_eq!(
        call(&c, "workspace_events", json!({"from_start":true})).await["events"]
            .as_array()
            .unwrap()
            .len(),
        seq as usize
    );
    for args in [
        json!({"wait_ms":5}),
        json!({"cursor":req["cursor"],"from_start":true}),
        json!({"limit":129}),
        json!({"wait_ms":5001,"cursor":"x"}),
        json!({"max_bytes":65537}),
    ] {
        rejected(&c, "workspace_events", args, "invalid_arguments").await;
    }
    rejected(
        &c,
        "workspace_events",
        json!({"cursor":"x"}),
        "invalid_cursor",
    )
    .await;
    rejected(
        &c,
        "workspace_events",
        json!({"from_start":true,"max_bytes":20}),
        "budget_too_small",
    )
    .await;
    h.token = Uuid::new_v4().to_string();
    h.issue(2, now() + 120);
    rejected(
        &h.client(false).await,
        "workspace_events",
        req,
        "invalid_cursor",
    )
    .await;
    assert_eq!(h.launches(), 1);
}

#[tokio::test]
async fn a_push_only_observer_learns_of_a_lost_supervisor_without_polling() {
    let host = Host::features(&["events"]);
    let client = host.client(false).await;
    let mut sub = client
        .listen(
            SubscriptionFilter::builder()
                .resource_subscription(EVENTS)
                .build(),
        )
        .await
        .unwrap();
    let sid = open(&client, "survive").await;
    let turn = start(&client, &sid, "crash", "crash").await;
    let [pid, ..] = host.pids().await;
    update(&mut sub, EVENTS).await;
    // Drain the queued/running burst. No ADE reads between killing the
    // supervisor and receiving the invalidation for unknown.
    while timeout(Duration::from_millis(220), sub.next())
        .await
        .is_ok_and(|r| matches!(r, Ok(Some(_))))
    {}
    kill(Pid::from_raw(pid), Signal::SIGKILL).unwrap();
    fs::write(host.work("release"), "done").unwrap();
    update(&mut sub, EVENTS).await;
    let db = rusqlite::Connection::open(host.root.path().join("data/sessions.sqlite3")).unwrap();
    let state: String = db
        .query_row(
            "SELECT status FROM turns WHERE id=?1",
            [turn["turn_id"].as_str().unwrap()],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(state, "unknown");
    assert_eq!(host.launches(), 1);
    assert_eq!(
        call(&client, "workspace_capabilities", json!({})).await["quarantined"],
        true
    );
    sub.cancel().await.unwrap();
}

#[tokio::test]
async fn resource_reads_and_subscriptions_require_event_access() {
    let h = Host::new();
    let c = h.client(false).await;
    assert!(c.list_all_resources().await.unwrap().is_empty());
    for uri in [EVENTS, TURN_STATUS, APPROVALS] {
        let error = c
            .read_resource(ReadResourceRequestParams::new(uri))
            .await
            .unwrap_err();
        assert!(error.to_string().contains("tool_disabled"), "{error:?}");
    }
    let subscription = c
        .listen(
            SubscriptionFilter::builder()
                .resource_subscriptions([EVENTS, TURN_STATUS, APPROVALS])
                .build(),
        )
        .await;
    // Some clients acknowledge the transport handshake before running
    // the listener. No unauthorized stream may deliver an update.
    if let Ok(mut stream) = subscription {
        let sid = open(&c, "s").await;
        start(&c, &sid, "one", "hello").await;
        finish(&c, &sid, "one").await;
        let closed = timeout(Duration::from_secs(3), stream.next()).await;
        assert!(matches!(closed, Ok(Ok(None) | Err(_))), "{closed:?}");
    }
}

#[tokio::test]
async fn resource_discovery_reads_and_acknowledgements_match_independent_grants() {
    for (feature, allowed, hidden) in [
        ("events", EVENTS, APPROVALS),
        ("approval_status", APPROVALS, EVENTS),
    ] {
        let h = Host::configured(|cfg| {
            cfg["worker_features"] = json!([feature]);
            cfg["tools"] = json!("edit");
        });
        let c = h.client(false).await;
        let inventory = c.list_all_resources().await.unwrap();
        let resources = if allowed == EVENTS {
            vec![EVENTS, TURN_STATUS]
        } else {
            vec![APPROVALS]
        };
        assert_eq!(
            inventory
                .iter()
                .map(|item| item.uri.as_str())
                .collect::<Vec<_>>(),
            resources
        );
        let caps = call(&c, "workspace_capabilities", json!({"status_only":true})).await;
        assert_eq!(caps["resources"], json!(resources));
        if allowed == APPROVALS {
            assert!(
                c.read_resource(ReadResourceRequestParams::new(TURN_STATUS))
                    .await
                    .is_err()
            );
        }
        assert!(!caps.to_string().contains(hidden));
        let denied = c
            .read_resource(ReadResourceRequestParams::new(hidden))
            .await
            .unwrap_err();
        assert!(denied.to_string().contains("tool_disabled"), "{denied}");
        let mut stream = c
            .listen(
                SubscriptionFilter::builder()
                    .resource_subscriptions([EVENTS, TURN_STATUS, APPROVALS])
                    .build(),
            )
            .await
            .unwrap();
        assert_eq!(
            stream
                .acknowledged()
                .resource_subscriptions
                .as_deref()
                .unwrap(),
            resources
        );
        let sid = open(&c, "s").await;
        let active=call(&c,"turn_start",json!({"session_id":sid,"request_id":"edit","prompt":"write","options":{"permission_mode":"manual"}})).await;
        update(&mut stream, allowed).await;
        let res = c
            .read_resource(ReadResourceRequestParams::new(allowed))
            .await
            .unwrap();
        let body = serde_json::to_value(res).unwrap();
        let actual: Value =
            serde_json::from_str(body["contents"][0]["text"].as_str().unwrap()).unwrap();
        if allowed == APPROVALS {
            assert_eq!(actual, json!({"pending_approvals":1}));
            assert!(caps.get("workspace_events").is_none());
            let pending = call(&c, "workspace_capabilities", json!({"status_only":true})).await;
            assert_eq!(pending["execution_slot"]["phase"], "waiting_for_approval");
            assert!(pending.get("workspace_events").is_none());
        } else {
            assert!(actual["cursor"].is_string());
            assert!(
                call(&c, "workspace_events", json!({}))
                    .await
                    .get("pending_approvals")
                    .is_none()
            );
        }
        call(
            &c,
            "turn_cancel",
            json!({"session_id":sid,"turn_id":active["turn_id"]}),
        )
        .await;
        let final_state = finish(&c, &sid, "edit").await;
        assert_eq!(
            final_state["status"], "cancelled",
            "{feature}: {final_state}"
        );
    }
}

#[tokio::test]
async fn turn_status_ignores_progress_and_wakes_at_completion() {
    let host = Host::features(&["events"]);
    let c = host.client(false).await;
    let status = || async {
        let result = c
            .read_resource(ReadResourceRequestParams::new(TURN_STATUS))
            .await
            .unwrap();
        let body = serde_json::to_value(result).unwrap();
        serde_json::from_str::<Value>(body["contents"][0]["text"].as_str().unwrap()).unwrap()
    };
    assert_eq!(status().await, json!({"state":"idle"}));
    let mut changes = c
        .listen(
            SubscriptionFilter::builder()
                .resource_subscription(TURN_STATUS)
                .build(),
        )
        .await
        .unwrap();
    let session = open(&c, "progress-session").await;
    start(&c, &session, "work", "steady-progress").await;
    update(&mut changes, TURN_STATUS).await;
    // Drain a possible queued -> running change, then show that progress
    // is still advancing on the original journal without status invalidations.
    while timeout(Duration::from_millis(300), changes.next())
        .await
        .is_ok_and(|r| matches!(r, Ok(Some(_))))
    {}
    assert_eq!(status().await, json!({"state":"busy","status":"running"}));
    let before = call(&c, "workspace_events", json!({})).await;
    assert!(
        timeout(Duration::from_millis(500), changes.next())
            .await
            .is_err()
    );
    let more = call(
        &c,
        "workspace_events",
        json!({"cursor":before["next_cursor"]}),
    )
    .await;
    assert!(
        more["events"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["kind"] == "progress")
    );
    fs::write(host.work("release"), "done").unwrap();
    update(&mut changes, TURN_STATUS).await;
    assert_eq!(status().await, json!({"state":"idle"}));
    assert_eq!(finish(&c, &session, "work").await["status"], "succeeded");
    // No later commit can wake this second stream. The current sampled
    // state must cover the gap between the ACK and receiver registration.
    let mut later = c
        .listen(
            SubscriptionFilter::builder()
                .resource_subscription(TURN_STATUS)
                .build(),
        )
        .await
        .unwrap();
    update(&mut later, TURN_STATUS).await;
    let legacy = host.client(true).await;
    let resource = legacy
        .read_resource(ReadResourceRequestParams::new(TURN_STATUS))
        .await
        .unwrap();
    let body = serde_json::to_value(resource).unwrap();
    assert_eq!(body["contents"][0]["text"], r#"{"state":"idle"}"#);
    assert_eq!(host.launches(), 1);
}

#[tokio::test]
async fn turn_status_reports_approval_and_cancellation_without_disclosing_a_proposal() {
    let host = Host::configured(|cfg| {
        cfg["worker_features"] = json!(["events", "approval_status"]);
        cfg["tools"] = json!("edit");
    });
    let c = host.client(false).await;
    let mut changes = c
        .listen(
            SubscriptionFilter::builder()
                .resource_subscription(TURN_STATUS)
                .build(),
        )
        .await
        .unwrap();
    let session = open(&c, "approvals").await;
    let turn=call(&c,"turn_start",json!({"session_id":session, "request_id":"manual","prompt":"write","options":{"permission_mode":"manual"}})).await;
    loop {
        update(&mut changes, TURN_STATUS).await;
        let result = c
            .read_resource(ReadResourceRequestParams::new(TURN_STATUS))
            .await
            .unwrap();
        let body = serde_json::to_value(result).unwrap();
        let status: Value =
            serde_json::from_str(body["contents"][0]["text"].as_str().unwrap()).unwrap();
        if status["phase"] == "waiting_for_approval" {
            assert_eq!(
                status,
                json!({"state":"busy","status":"running","phase":"waiting_for_approval"})
            );
            break;
        }
    }
    call(
        &c,
        "turn_cancel",
        json!({"session_id":session,"turn_id":turn["turn_id"]}),
    )
    .await;
    update(&mut changes, TURN_STATUS).await;
    assert_eq!(finish(&c, &session, "manual").await["status"], "cancelled");
    assert!(!host.work("review.txt").exists());
}

#[tokio::test]
async fn a_new_status_observer_survives_a_cached_head_from_the_previous_epoch() {
    let mut host = Host::features(&["events"]);
    let client = host.client(false).await;
    let filter = || {
        SubscriptionFilter::builder()
            .resource_subscription(TURN_STATUS)
            .build()
    };
    let mut initial = client.listen(filter()).await.unwrap();
    let sid = open(&client, "first-owner").await;
    start(&client, &sid, "one", "hello").await;
    finish(&client, &sid, "one").await;
    update(&mut initial, TURN_STATUS).await;
    initial.cancel().await.unwrap();
    // With no subscribers the monitor stops sampling. The cached state still
    // belongs to the previous epoch when the next owner opens a stream.
    sleep(Duration::from_millis(350)).await;
    host.token = Uuid::new_v4().to_string();
    host.issue(2, now() + 120);
    let next = host.client(false).await;
    let mut stream = next.listen(filter()).await.unwrap();
    update(&mut stream, TURN_STATUS).await;
    start(&next, &sid, "two", "hello").await;
    update(&mut stream, TURN_STATUS).await;
    assert_eq!(finish(&next, &sid, "two").await["status"], "succeeded");
}
