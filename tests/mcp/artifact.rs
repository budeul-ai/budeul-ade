use super::*;

fn share(h: &mut Host, kinds: &[&str]) {
    h.stop();
    let mut cfg: Value = serde_json::from_slice(&fs::read(h.config()).unwrap()).unwrap();
    cfg["mcp_artifacts"] = json!(kinds);
    private(&h.config(), &cfg);
    h.start();
}

fn request(turn: &Value, kind: &str) -> Value {
    let reference = turn["artifacts"]
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["kind"] == kind)
        .unwrap();
    json!({"session_id":turn["session_id"],"turn_id":turn["turn_id"],
        "kind":kind,"sha256":reference["sha256"],"max_bytes":2100})
}

#[tokio::test]
async fn artifact_pages_resume_after_restart_and_verify_exact_captured_bytes() {
    let mut h = Host::with_evidence();
    share(&mut h, &["turn_receipt", "patch", "tests"]);
    let mut client = h.client(false).await;
    let tools = client.list_all_tools().await.unwrap();
    let read = tools.iter().find(|t| t.name == "artifact_read").unwrap();
    assert_eq!(
        read.annotations.as_ref().unwrap().read_only_hint,
        Some(true)
    );
    let sid = open(&client, "remote").await;
    let base = "한글 🎋 \"abc\" \\n\n".repeat(300);
    fs::write(h.work("demo.txt"), &base).unwrap();
    start(&client, &sid, "change", "patch").await;
    let turn = finish(&client, &sid, "change").await;
    assert_eq!(turn["status"], "succeeded");
    assert!(
        turn["artifacts"]
            .as_array()
            .unwrap()
            .iter()
            .all(|a| a["readable"] == true)
    );
    fs::write(h.work("demo.txt"), "out-of-band CANARY\n").unwrap();
    let mut saved = None;
    for kind in ["patch", "turn_receipt", "tests"] {
        let mut args = request(&turn, kind);
        let mut text = String::new();
        let mut pages = 0;
        loop {
            let page = call(&client, "artifact_read", args.clone()).await;

            assert_eq!(page["sha256"], args["sha256"]);
            assert_eq!(page["turn_id"], turn["turn_id"]);
            assert_eq!(page["kind"], kind);
            text.push_str(page["artifact_chunk"].as_str().unwrap());
            pages += 1;
            if page["has_more"] == false {
                assert_eq!(page["total_bytes"], text.len());
                break;
            }
            args["page_token"] = page["next_page_token"].clone();
            if saved.is_none() {
                saved = Some(args.clone());
                h.start();
                client = h.client(true).await;
            }
            assert!(pages < 100);
        }
        assert_eq!(hex::encode(Sha256::digest(text.as_bytes())), args["sha256"]);
        match kind {
            "patch" => {
                assert!(pages > 2 && text.contains("한글") && text.contains("+after"));
                let clean = tempfile::tempdir().unwrap();
                fs::write(clean.path().join("demo.txt"), &base).unwrap();
                fs::write(clean.path().join("review.patch"), text).unwrap();
                assert!(
                    Command::new("git")
                        .args(["apply", "--no-index", "review.patch"])
                        .current_dir(clean.path())
                        .env("GIT_CEILING_DIRECTORIES", clean.path())
                        .status()
                        .unwrap()
                        .success()
                );
                assert_eq!(
                    fs::read_to_string(clean.path().join("demo.txt")).unwrap(),
                    "after\n"
                );
            }
            "tests" => assert!(text.contains("2 tests passed")),
            _ => {
                let receipt: Value = serde_json::from_str(&text).unwrap();
                assert_eq!(receipt["session_id"], sid);
                assert_eq!(
                    receipt["answer_sha256"],
                    hex::encode(Sha256::digest(turn["answer"].as_str().unwrap()))
                );
            }
        }
    }
    let saved = saved.unwrap();
    for (key, value, code) in [
        ("session_id", json!("other"), "turn_not_found"),
        ("sha256", json!("0".repeat(64)), "artifact_mismatch"),
        ("sha256", json!("short"), "invalid_arguments"),
        ("max_bytes", json!(128), "budget_too_small"),
        ("max_bytes", json!(65537), "invalid_arguments"),
        ("path", json!("demo.txt"), "invalid_arguments"),
        ("kind", json!("file"), "invalid_arguments"),
        ("page_token", json!("other"), "invalid_cursor"),
    ] {
        let mut bad = request(&turn, "patch");
        bad[key] = value;
        rejected(&client, "artifact_read", bad, code).await;
    }
    let mut other = request(&turn, "tests");
    other["page_token"] = saved["page_token"].clone();
    rejected(&client, "artifact_read", other, "invalid_cursor").await;
    let old = h.token.clone();
    h.token = Uuid::new_v4().to_string();
    h.issue(2, now() + 200);
    assert_eq!(post(&h.url, &old).send().await.unwrap().status(), 401);
    let current = h.client(false).await;
    rejected(&current, "artifact_read", saved, "invalid_cursor").await;
    let db = rusqlite::Connection::open(h.root.path().join("data/sessions.sqlite3")).unwrap();
    db.execute(
        "UPDATE artifacts SET body='DAMAGED_CANARY' WHERE kind='tests'",
        [],
    )
    .unwrap();
    rejected(
        &current,
        "artifact_read",
        request(&turn, "patch"),
        "artifact_mismatch",
    )
    .await;
    assert_eq!(h.launches(), 1);
}

#[tokio::test]
async fn sharing_is_opt_in_per_kind_and_never_retroactive() {
    let mut h = Host::with_evidence();
    let client = h.client(false).await;
    assert!(
        !client
            .list_all_tools()
            .await
            .unwrap()
            .iter()
            .any(|t| t.name == "artifact_read")
    );
    let sid = open(&client, "s").await;
    start(&client, &sid, "first", "patch").await;
    let first = finish(&client, &sid, "first").await;
    let original = request(&first, "patch");
    rejected(
        &client,
        "artifact_read",
        original.clone(),
        "artifact_unavailable",
    )
    .await;
    share(&mut h, &["patch"]);
    let next = h.client(true).await;
    rejected(&next, "artifact_read", original, "artifact_unavailable").await;
    assert_eq!(
        finish(&next, &sid, "first").await["artifacts"],
        first["artifacts"]
    );
    start(&next, &sid, "second", "patch-two").await;
    let second = finish(&next, &sid, "second").await;
    let readable = request(&second, "patch");
    let page = call(&next, "artifact_read", readable.clone()).await;
    assert!(
        page["artifact_chunk"]
            .as_str()
            .unwrap()
            .contains("corrected")
    );
    for kind in ["turn_receipt", "tests"] {
        rejected(
            &next,
            "artifact_read",
            request(&second, kind),
            "artifact_unavailable",
        )
        .await;
    }
    share(&mut h, &["tests"]);
    let client = h.client(false).await;
    rejected(&client, "artifact_read", readable, "artifact_unavailable").await;
    rejected(
        &client,
        "artifact_read",
        request(&second, "tests"),
        "artifact_unavailable",
    )
    .await;
    assert!(
        !finish(&client, &sid, "second").await["artifacts"]
            .to_string()
            .contains("readable")
    );
    assert_eq!(h.launches(), 2);
}

#[tokio::test]
async fn sharing_cannot_expand_reviewer_or_settings_access() {
    let mut h = Host::local();
    share(&mut h, &["turn_receipt"]);
    let worker = h
        .client_with_token(false, access::issue(&h, "worker", "worker", None))
        .await;
    let sid = open(&worker, "s").await;
    start(&worker, &sid, "one", "read").await;
    let turn = finish(&worker, &sid, "one").await;
    let args = request(&turn, "turn_receipt");
    call(&worker, "artifact_read", args.clone()).await;
    for (role, code) in [
        ("reviewer", "reviewer_read_only"),
        ("settings", "settings_only"),
    ] {
        let client = h
            .client_with_token(true, access::issue(&h, role, role, None))
            .await;
        assert!(
            !client
                .list_all_tools()
                .await
                .unwrap()
                .iter()
                .any(|t| t.name == "artifact_read")
        );
        rejected(&client, "artifact_read", args.clone(), code).await;
        if role == "reviewer" {
            let summary = call(
                &client,
                "turn_read",
                json!({"session_id":sid,"request_id":"one","view":"status"}),
            )
            .await;
            assert!(!summary["artifacts"].to_string().contains("readable"));
        }
    }
}

#[tokio::test]
async fn a_withheld_capture_never_becomes_a_remote_patch_or_test_log() {
    let mut h = Host::with_evidence();
    share(&mut h, &["turn_receipt", "patch", "tests"]);
    let c = h.client(true).await;
    let sid = open(&c, "withheld").await;
    start(&c, &sid, "r", "patch-secret").await;
    let row = finish(&c, &sid, "r").await;
    assert_eq!(row["artifacts"].as_array().unwrap().len(), 1);
    let mut args = request(&row, "turn_receipt");
    args["max_bytes"] = json!(16_000);
    let receipt = call(&c, "artifact_read", args.clone()).await;
    let captured: Value =
        serde_json::from_str(receipt["artifact_chunk"].as_str().unwrap()).unwrap();
    assert_eq!(captured["evidence_withheld"], true);
    assert_eq!(captured["capture"], "withheld");
    for kind in ["patch", "tests"] {
        args["kind"] = json!(kind);
        rejected(&c, "artifact_read", args.clone(), "artifact_unavailable").await;
    }
    assert_eq!(h.launches(), 1);
}

#[tokio::test]
async fn exact_first_character_budget_works_for_answers_and_captured_text() {
    let h = Host::configured(|cfg| cfg["mcp_artifacts"] = json!(["turn_receipt"]));
    let client = h.client(false).await;
    let sid = open(&client, "exact-fit").await;
    start(&client, &sid, "one", "버들🙂1234567890").await;
    let turn = finish(&client, &sid, "one").await;
    let answer = json!({"session_id":sid,"turn_id":turn["turn_id"],"view":"answer"});
    for (name, key, mut args) in [
        ("turn_read", "answer_chunk", answer),
        (
            "artifact_read",
            "artifact_chunk",
            request(&turn, "turn_receipt"),
        ),
    ] {
        // Derive the exact envelope from a full response. Measure both
        // representations using the same serializer as the MCP client.
        args["max_bytes"] = json!(65536);
        let mut expected = call(&client, name, args.clone()).await;
        let first = expected[key].as_str().unwrap().chars().next().unwrap();
        let (prefix, _) = expected["next_page_token"]
            .as_str()
            .unwrap()
            .rsplit_once(':')
            .unwrap();
        let next = format!("{prefix}:{}", first.len_utf8());
        expected["next_page_token"] = json!(next);
        expected[key] = json!(first.to_string());
        expected["has_more"] = json!(true);
        let budget = serde_json::to_vec(&rmcp::model::CallToolResult::structured(expected.clone()))
            .unwrap()
            .len();
        args["max_bytes"] = json!(budget - 1);
        rejected(&client, name, args.clone(), "budget_too_small").await;
        args["max_bytes"] = json!(budget);
        assert_eq!(call(&client, name, args).await, expected);
    }
    assert_eq!(h.launches(), 1);
}
