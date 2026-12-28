use super::*;

#[tokio::test]
async fn compact_reads_fit_serialized_mcp_results_and_replay_after_restart() {
    let mut host = Host::new();
    let c = host.client(false).await;
    let sid = open(&c, "large").await;
    start(&c, &sid, "review", "large-review").await;
    let legacy = finish(&c, &sid, "review").await;
    assert_eq!(legacy["answer"], "한글\"\\🙂\n".repeat(8000));
    let mut args = json!({"session_id":sid,"request_id":"review","view":"status","max_bytes":2048});
    let summary = call(&c, "turn_read", args.clone()).await;
    assert_eq!(summary["artifacts"], legacy["artifacts"]);
    assert!(summary.get("answer").is_none() && summary.get("events").is_none());
    args["max_bytes"] = json!(1);
    rejected(&c, "turn_read", args.clone(), "budget_too_small").await;
    args["max_bytes"] = json!(4096);
    args["view"] = json!("events");
    let mut n = 0;
    loop {
        let page = call(&c, "turn_read", args.clone()).await;
        for e in page["events"].as_array().unwrap() {
            n += 1;
            assert_eq!(e["seq"], n);
        }
        args["page_token"] = page["next_page_token"].clone();
        if page["has_more"] == false {
            break;
        }
    }
    assert_eq!(n, 73);
    assert_eq!(
        call(&c, "turn_read", args.clone()).await["events"],
        json!([])
    );
    args["view"] = json!("answer");
    rejected(&c, "turn_read", args.clone(), "invalid_cursor").await;
    args["page_token"] = Value::Null;
    args["max_bytes"] = json!(61440);
    let first = call(&c, "turn_read", args.clone()).await;
    args["page_token"] = first["next_page_token"].clone();
    let second = call(&c, "turn_read", args.clone()).await;
    host.start();
    let c = host.client(false).await;
    assert_eq!(second, call(&c, "turn_read", args.clone()).await);
    // The legacy HTTP reader below resumes at the same byte offset. Its
    // smaller envelope can fit more characters in each subsequent page.
    let mut answer = first["answer_chunk"].as_str().unwrap().to_owned();
    loop {
        let response = post(&host.url, &host.token)
            .json(&json!({"jsonrpc":"2.0","id":2,
            "method":"tools/call","params":{"name":"turn_read","arguments":args}}))
            .send()
            .await
            .unwrap()
            .bytes()
            .await
            .unwrap();
        assert!(response.len() <= 65536);
        let reply: Value = serde_json::from_slice(&response).unwrap();
        assert!(serde_json::to_vec(&reply["result"]).unwrap().len() <= 61440);
        let page = &reply["result"]["structuredContent"];
        assert!(page.get("answer").is_none());
        answer.push_str(page["answer_chunk"].as_str().unwrap());
        args["page_token"] = page["next_page_token"].clone();
        if page["has_more"] == false {
            break;
        }
    }
    assert_eq!(legacy["answer"], answer);
    assert_eq!(
        call(&c, "turn_read", args.clone()).await["answer_chunk"],
        ""
    );
    assert_eq!(host.launches(), 1);
    start(&c, &sid, "other", "private").await;
    finish(&c, &sid, "other").await;
    args["request_id"] = json!("other");
    rejected(&c, "turn_read", args.clone(), "invalid_cursor").await;
    args["page_token"] = Value::Null;
    let withheld = call(&c, "turn_read", args).await;
    assert_eq!(withheld["error"], "sensitive_output_withheld");
    assert!(withheld.get("answer_chunk").is_none());
}

#[tokio::test]
async fn replacement_discovers_active_session_and_cancels_without_checkpoint() {
    let mut host = Host::new();
    let c = host.client(false).await;
    let caps = call(&c, "workspace_capabilities", json!({})).await;
    assert_eq!(caps["access"], "read");
    assert_eq!(caps["named_test_commands"], false);
    assert_eq!(
        call(&c, "session_list", json!({})).await["sessions"],
        json!([])
    );
    let idle = open(&c, "idle-canary").await;
    let active = open(&c, "active-canary").await;
    let turn = start(&c, &active, "req-canary", "wait").await;
    host.pids().await;
    let first = call(&c, "session_list", json!({"limit":1})).await;
    assert_eq!(
        first["sessions"],
        json!([{"session_id":idle,"status":"open"}])
    );
    let old = host.token.clone();
    host.token = Uuid::new_v4().to_string();
    host.issue(2, now() + 300);
    host.start();
    assert_eq!(post(&host.url, &old).send().await.unwrap().status(), 401);
    let next = host.client(true).await;
    assert_eq!(first, call(&next, "session_list", json!({"limit":1})).await);
    let args = json!({"cursor":first["next_cursor"]});
    let page = call(&next, "session_list", args.clone()).await;
    assert!(!page.to_string().contains("canary"));
    let row = &page["sessions"][0];
    assert_eq!(row["latest_turn"]["status"], "running");
    let key = json!({"session_id":row["session_id"],"turn_id":row["latest_turn"]["turn_id"]});
    assert_eq!(
        call(&next, "turn_read", key.clone()).await["turn_id"],
        turn["turn_id"]
    );
    call(&next, "turn_cancel", key).await;
    assert_eq!(
        finish(&next, &active, "req-canary").await["status"],
        "cancelled"
    );
    assert_eq!(host.launches(), 1);
    let other = Host::new();
    rejected(
        &other.client(true).await,
        "session_list",
        args,
        "invalid_cursor",
    )
    .await;
}

#[tokio::test]
async fn only_public_model_labels_are_reported_and_rejections_do_not_retry() {
    let host = Host::configured(|cfg| {
        let path = Path::new(cfg["state_dir"].as_str().unwrap()).join("model.json");
        private(&path, &json!({"ANTHROPIC_MODEL":"private-route-CANARY"}));
        cfg["model_env_file"] = json!(path);
        cfg["public_models"] =
            json!({"private-route-CANARY":"requested","canonical-provider-name":"observed"});
        cfg["tools"] = json!("edit");
    });
    let c = host.client(true).await;
    let caps = call(&c, "workspace_capabilities", json!({})).await;
    assert_eq!(caps["access"], "edit");
    assert!(!host.work("launches").exists());
    let sid = open(&c, "s").await;
    for key in ["model-alias", "model-unavailable"] {
        start(&c, &sid, key, key).await;
        let turn = finish(&c, &sid, key).await;
        let r = receipt(&host, &turn);
        assert!(!r.to_string().contains("CANARY"));
        assert_eq!(r["model"]["requested"], "requested");
        assert!(r["model"]["observed_effort"].is_null());
        if key == "model-alias" {
            assert_eq!(r["model"]["observed"], "observed");
        } else {
            assert!(r["model"]["observed"].is_null());
            assert_eq!(turn["error"], "cli_error");
        }
    }
    assert_eq!(host.launches(), 2);
}

#[tokio::test]
async fn waiting_reads_release_storage_for_cancellation_and_reauthorize() {
    let mut host = Host::new();
    let c = host.client(true).await;
    let sid = open(&c, "waiting").await;
    let turn = start(&c, &sid, "r", "wait").await;
    host.pids().await;
    let wait = json!({"session_id":sid,"request_id":"r","view":"status","wait_ms":3000});
    let (_, ()) = tokio::join!(
        rejected(&c, "turn_read", wait.clone(), "lease_changed"),
        async {
            sleep(Duration::from_millis(250)).await;
            host.token = Uuid::new_v4().to_string();
            host.issue(2, now() + 60);
        }
    );
    let c = host.client(true).await;
    let page = call(
        &c,
        "turn_read",
        json!({"session_id":sid,"request_id":"r","view":"events"}),
    )
    .await;
    let follow = json!({"session_id":sid,"request_id":"r","view":"events","page_token":page["next_page_token"],"wait_ms":3000});
    let (result, events, _) = tokio::join!(
        call(&c, "turn_read", wait),
        call(&c, "turn_read", follow),
        async {
            sleep(Duration::from_millis(150)).await;
            call(
                &c,
                "turn_cancel",
                json!({"session_id":sid,"turn_id":turn["turn_id"]}),
            )
            .await
        }
    );
    assert_eq!(events["events"][0]["text"], "cancelling");
    assert_eq!(result["status"], "cancelled");
    assert_eq!(host.launches(), 1);
}

#[tokio::test]
async fn lost_start_reply_and_repeated_handoffs_resume_once() {
    use std::{
        io::{Read, Write},
        net::TcpStream,
    };
    let mut host = Host::new();
    let c = host.client(false).await;
    let sid = open(&c, "original").await;
    // See the first response byte, then drop the TCP connection without reading any IDs.
    let address = host
        .url
        .strip_prefix("http://")
        .unwrap()
        .strip_suffix("/mcp")
        .unwrap();
    let mut socket = TcpStream::connect(address).unwrap();
    socket
        .set_read_timeout(Some(Duration::from_secs(4)))
        .unwrap();
    let payload =
        json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"turn_start",
        "arguments":{"session_id":sid,"request_id":"lost","prompt":"wait"}}})
        .to_string();
    write!(socket,"POST /mcp HTTP/1.1\r\nHost: {address}\r\nAuthorization: Bearer {}\r\nContent-Type: application/json\r\nAccept: application/json, text/event-stream\r\nMCP-Protocol-Version: 2025-11-25\r\nContent-Length: {}\r\n\r\n{payload}",host.token,payload.len()).unwrap();
    socket.read_exact(&mut [0; 1]).unwrap();
    drop(socket);
    let pids = host.pids().await;
    let mut cursor = Value::Null;
    let mut seq = 0;
    for epoch in 2..=4 {
        let old = host.token.clone();
        host.token = Uuid::new_v4().to_string();
        host.issue(epoch, now() + 60);
        host.start();
        assert_eq!(post(&host.url, &old).send().await.unwrap().status(), 401);
        let client = host.client(epoch % 2 == 0).await;
        let page = call(
            &client,
            "turn_read",
            json!({"session_id":sid,"request_id":"lost","view":"events","page_token":cursor}),
        )
        .await;
        for event in page["events"].as_array().unwrap() {
            seq += 1;
            assert_eq!(event["seq"], seq);
        }
        cursor = page["next_page_token"].clone();
        let replay = start(&client, &sid, "lost", "wait").await;
        assert_eq!(replay["turn_id"], page["turn_id"]);
        assert_eq!(replay["status"], "running");
        assert_eq!(host.pids().await, pids);
        assert_eq!(host.launches(), 1);
    }
    fs::write(host.work("release"), "done").unwrap();
    let c = host.client(true).await;
    assert_eq!(finish(&c, &sid, "lost").await["status"], "succeeded");
    let page = call(
        &c,
        "turn_read",
        json!({"session_id":sid,"request_id":"lost","view":"events","page_token":cursor}),
    )
    .await;
    assert_eq!(page["events"][0]["seq"], seq + 1);
    assert_eq!(
        page["events"].as_array().unwrap().last().unwrap()["text"],
        "succeeded"
    );
    start(&c, &sid, "continue", "resumed").await;
    assert_eq!(
        finish(&c, &sid, "continue").await["answer"],
        "wait -> resumed"
    );
    assert_eq!(host.launches(), 2);
}

async fn wire_result(client: &Client, tool: &'static str, args: &Value) -> Value {
    let request =
        CallToolRequestParams::new(tool).with_arguments(args.as_object().unwrap().clone());
    serde_json::to_value(client.call_tool(request).await.unwrap()).unwrap()
}

#[tokio::test]
async fn exact_page_budgets_follow_the_negotiated_mcp_version() {
    let host = Host::new();
    let modern = host.client(false).await;
    let legacy = host.client(true).await;
    let sid = open(&modern, "wire").await;
    start(&modern, &sid, "r", "한글 0123456789").await;
    let turn = finish(&modern, &sid, "r").await;
    let tid = turn["turn_id"].as_str().unwrap();
    let answer = json!({"session_id":sid,"request_id":"r","view":"answer"});
    let complete = call(&modern, "turn_read", answer.clone()).await;
    assert_eq!(complete["has_more"], false);
    let mut end = answer.clone();
    end["page_token"] = complete["next_page_token"].clone();
    let last = turn["next_cursor"].as_u64().unwrap();
    let before_last = format!("e:{tid}:{}", last - 1);
    for (client, typed) in [(&legacy, false), (&modern, true)] {
        for (tool, mut args) in [
            (
                "turn_read",
                json!({"session_id":sid,"request_id":"r","view":"status"}),
            ),
            ("turn_read", answer.clone()),
            ("turn_read", end.clone()),
            (
                "turn_read",
                json!({"session_id":sid,"request_id":"r","view":"events","page_token":before_last}),
            ),
            ("workspace_events", json!({"from_start":true,"limit":1})),
            ("session_history", json!({"session_ids":[sid],"limit":1})),
        ] {
            // Keep the client's actual result envelope, including the legacy omission.
            let mut expected = wire_result(client, tool, &args).await;
            assert_eq!(expected["isError"], false, "{tool} {args}");
            assert_eq!(expected.get("resultType").is_some(), typed);
            if args == answer {
                let body = &mut expected["structuredContent"];
                body["answer_chunk"] = json!("한");
                body["next_page_token"] = json!(format!("a:{tid}:{}", "한".len()));
                body["has_more"] = json!(true);
                expected["content"][0]["text"] = json!(body.to_string());
            } else if args == end {
                assert_eq!(expected["structuredContent"]["answer_chunk"], "");
                assert_eq!(expected["structuredContent"]["has_more"], false);
            } else if args["view"] == "events" {
                let events = expected["structuredContent"]["events"].as_array().unwrap();
                assert_eq!(events.len(), 1);
                assert_eq!(events[0]["seq"], last);
            }
            let size = serde_json::to_vec(&expected).unwrap().len();
            args["max_bytes"] = json!(size - 1);
            rejected(client, tool, args.clone(), "budget_too_small").await;
            args["max_bytes"] = json!(size);
            assert_eq!(
                wire_result(client, tool, &args).await,
                expected,
                "{tool}, typed={typed}"
            );
        }
    }
    assert_eq!(host.launches(), 1);
}
