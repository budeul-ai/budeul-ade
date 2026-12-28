use super::*;

#[tokio::test]
async fn bounded_history_preserves_order_and_recovers_without_mixing_sessions() {
    let mut h = Host::features(&["sessions"]);
    let c = h.client(false).await;
    let a = open(&c, "a").await;
    let b = open(&c, "b").await;
    let other = open(&c, "other").await;
    let mut request = json!({"session_ids":[a,b],"include_answers":true,"max_bytes":1450});
    assert_eq!(
        call(&c, "session_history", request.clone()).await["turns"],
        json!([])
    );
    let mut expected = Vec::new();
    for (sid, key, text) in [
        (&a, "1", "첫 답변"),
        (&b, "2", "line \"two\"\n"),
        (&other, "3", "unrelated"),
        (&a, "4", "last"),
    ] {
        start(&c, sid, key, text).await;
        let done = finish(&c, sid, key).await;
        if sid != &other {
            expected.push((done["turn_id"].clone(), done["answer"].clone()));
        }
    }
    let first = call(&c, "session_history", request.clone()).await;
    assert_eq!(first["has_more"], true);
    assert_eq!(first["turns"].as_array().unwrap().len(), 1);
    let cursor = first["next_cursor"].clone();
    request["cursor"] = cursor.clone();
    let second = call(&c, "session_history", request.clone()).await;
    h.start();
    let c = h.client(true).await;
    assert_eq!(call(&c, "session_history", request.clone()).await, second);
    start(&c, &b, "5", "new").await;
    finish(&c, &b, "5").await;
    let mut page = first;
    while let Some((id, text)) = expected.pop() {
        let item = &page["turns"][0];
        assert_eq!(item["turn_id"], id);
        assert_eq!(item["answer"], text);
        assert!(item.get("request_id").is_none() && item.get("prompt").is_none());
        assert!(!item.to_string().contains("unrelated"));
        assert!(
            serde_json::to_vec(&rmcp::model::CallToolResult::structured(page.clone()))
                .unwrap()
                .len()
                <= 1450
        );
        assert_eq!(page["has_more"], !expected.is_empty());
        request["cursor"] = page["next_cursor"].clone();
        page = call(&c, "session_history", request.clone()).await;
    }
    assert_eq!(page["turns"], json!([]));
    request["cursor"] = cursor.clone();
    for change in [
        json!({"session_ids":[b,a]}),
        json!({"include_answers":false}),
        json!({"cursor":"stale"}),
    ] {
        let mut changed = request.clone();
        changed
            .as_object_mut()
            .unwrap()
            .extend(change.as_object().unwrap().clone());
        rejected(&c, "session_history", changed, "invalid_cursor").await;
    }
    assert_eq!(h.launches(), 5);
    h.token = Uuid::new_v4().to_string();
    h.issue(2, now() + 200);
    rejected(
        &h.client(false).await,
        "session_history",
        request,
        "invalid_cursor",
    )
    .await;
}

#[tokio::test]
async fn history_rejects_unbounded_inputs_and_never_returns_a_partial_or_changed_answer() {
    let h = Host::features(&["sessions"]);
    let c = h.client(false).await;
    let sid = open(&c, "test").await;
    for req in [
        json!({"session_ids":[]}),
        json!({"session_ids":[sid,sid]}),
        json!({"session_ids":(0..51).map(|i|i.to_string()).collect::<Vec<_>>()}),
        json!({"session_ids":[sid],"limit":129}),
        json!({"session_ids":[sid],"max_bytes":65537}),
        json!({"session_ids":[sid],"path":"/tmp"}),
    ] {
        rejected(&c, "session_history", req, "invalid_arguments").await;
    }
    rejected(
        &c,
        "session_history",
        json!({"session_ids":[sid,"absent"]}),
        "session_not_found",
    )
    .await;
    let req = json!({"session_ids":[sid],"include_answers":true});
    start(&c, &sid, "first", "large-review").await;
    finish(&c, &sid, "first").await;
    let large = call(&c, "session_history", req.clone()).await;
    assert_eq!(large["turns"][0]["answer_omitted"], true);
    assert!(large["turns"][0].get("answer").is_none());
    start(&c, &sid, "short", "hello").await;
    let done = finish(&c, &sid, "short").await;
    rejected(
        &c,
        "session_history",
        json!({"session_ids":[sid],"max_bytes":1}),
        "budget_too_small",
    )
    .await;
    let meta = call(&c, "session_history", json!({"session_ids":[sid]})).await;
    assert_eq!(meta["turns"].as_array().unwrap().len(), 2);
    assert!(meta["turns"][0].get("answer").is_none());
    let db = rusqlite::Connection::open(h.root.path().join("data/sessions.sqlite3")).unwrap();
    db.execute(
        "UPDATE turns SET answer='edited' WHERE id=?1",
        [done["turn_id"].as_str().unwrap()],
    )
    .unwrap();
    let changed = call(&c, "session_history", req).await;
    assert_eq!(changed["turns"][0]["unverified"], true);
    assert!(changed["turns"][0].get("answer").is_none());
}

#[tokio::test]
async fn a_short_answer_that_expands_on_the_wire_falls_back_to_turn_read() {
    let host = Host::features(&["sessions"]);
    let c = host.client(false).await;
    let sid = open(&c, "escapes").await;
    let text = "quote\"\\\n".repeat(240);
    start(&c, &sid, "one", &text).await;
    let full = finish(&c, &sid, "one").await;
    let page = call(
        &c,
        "session_history",
        json!({"session_ids":[sid],"include_answers":true,"max_bytes":1300}),
    )
    .await;
    assert_eq!(page["turns"][0]["answer_omitted"], true);
    assert_eq!(page["turns"][0]["turn_id"], full["turn_id"]);
    assert!(page["turns"][0].get("answer").is_none());
    let larger = call(
        &c,
        "session_history",
        json!({"session_ids":[sid],"include_answers":true}),
    )
    .await;
    assert_eq!(larger["turns"][0]["answer"], full["answer"]);
}
