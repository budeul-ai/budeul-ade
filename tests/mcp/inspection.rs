use super::*;

fn workspace(local: bool, enabled: bool) -> Host {
    Host::configured(|cfg| {
        if local {
            cfg.as_object_mut().unwrap().remove("lease_file");
            cfg["access"] = json!("local");
        }
        cfg["evidence_files"] = json!(["b.txt", "missing.txt", "a.txt"]);
        cfg["mcp_workspace_files"] = json!(enabled);
        cfg["base_revision"] = json!("a".repeat(40));
    })
}

fn selector(file: &Value) -> Value {
    json!({"file_id":file["file_id"],"sha256":file["sha256"],"max_bytes":1200})
}

#[tokio::test]
async fn approved_files_are_pinned_to_the_assignment_and_version_across_restarts() {
    let mut h = workspace(false, true);
    let text = "한글🙂\t\n\"".repeat(280);
    for file in ["a.txt", "b.txt"] {
        fs::write(h.work(file), &text).unwrap();
    }
    fs::write(h.work("other.txt"), "not shared").unwrap();
    let mut c = h.client(false).await;
    let caps = call(&c, "workspace_capabilities", json!({"status_only":true})).await;
    assert_eq!(caps["workspace_files"]["count"], 3);
    for name in ["workspace_files", "workspace_read"] {
        let specs = c.list_all_tools().await.unwrap();
        let spec = specs.iter().find(|t| t.name == name).unwrap();
        assert_eq!(
            spec.annotations.as_ref().unwrap().read_only_hint,
            Some(true)
        );
    }
    let listing = call(&c, "workspace_files", json!({})).await;
    let files = &listing["files"];
    assert_eq!(files.as_array().unwrap().len(), 3);
    assert_eq!(files[0]["path"], "a.txt");
    assert_eq!(files[1]["path"], "b.txt");
    assert_ne!(files[0]["file_id"], files[1]["file_id"]);
    assert_eq!(files[2]["path"], "missing.txt");
    assert!(files[2]["sha256"].is_null());
    assert_eq!(files[0]["bytes"], text.len());
    assert_eq!(listing["base_revision"], "a".repeat(40));
    let digest = hex::encode(Sha256::digest(text.as_bytes()));
    assert_eq!(files[0]["sha256"], digest);
    let inventory = json!({"a.txt":digest,"b.txt":digest,"missing.txt":null});
    assert_eq!(
        listing["snapshot_sha256"],
        hex::encode(Sha256::digest(inventory.to_string()))
    );
    let mut args = selector(&files[0]);
    let mut output = String::new();
    let mut next = None;
    loop {
        let page = call(&c, "workspace_read", args.clone()).await;

        assert_eq!(page["total_bytes"], text.len());
        assert_eq!(page["file_id"], files[0]["file_id"]);
        assert_eq!(page["sha256"], digest);
        let body = page["file_chunk"].as_str().unwrap();
        assert!(!body.is_empty());
        output.push_str(body);
        assert!(output.len() <= text.len());
        if page["has_more"] == false {
            break;
        }
        args["page_token"] = page["next_page_token"].clone();
        if next.is_none() {
            next = Some(args.clone());
            h.start();
            c = h.client(true).await;
        }
    }
    assert_eq!(output, text);
    assert_eq!(listing, call(&c, "workspace_files", json!({})).await);
    let next = next.unwrap();
    let mut different = next.clone();
    different["file_id"] = files[1]["file_id"].clone();
    rejected(&c, "workspace_read", different, "invalid_cursor").await;
    let another = workspace(false, true);
    fs::write(another.work("a.txt"), &text).unwrap();
    rejected(
        &another.client(false).await,
        "workspace_read",
        next.clone(),
        "workspace_file_unavailable",
    )
    .await;
    fs::write(h.work("a.txt"), "different").unwrap();
    rejected(&c, "workspace_read", next.clone(), "workspace_file_changed").await;
    let changed = call(&c, "workspace_files", json!({})).await;
    let mut stale = selector(&changed["files"][0]);
    stale["page_token"] = next["page_token"].clone();
    rejected(&c, "workspace_read", stale, "invalid_cursor").await;
    fs::remove_file(h.work("a.txt")).unwrap();
    rejected(&c, "workspace_read", next, "workspace_file_changed").await;
    assert!(!h.work("launches").exists());
}

#[tokio::test]
async fn inspection_requires_an_explicit_policy_and_worker_role() {
    let h = workspace(false, false);
    let c = h.client(false).await;
    let args = json!({"file_id":"a".repeat(64),"sha256":"b".repeat(64)});
    assert!(
        !c.list_all_tools()
            .await
            .unwrap()
            .iter()
            .any(|t| matches!(t.name.as_ref(), "workspace_files" | "workspace_read"))
    );
    rejected(
        &c,
        "workspace_files",
        json!({}),
        "workspace_file_unavailable",
    )
    .await;
    rejected(
        &c,
        "workspace_read",
        args.clone(),
        "workspace_file_unavailable",
    )
    .await;
    let h = workspace(true, true);
    fs::write(h.work("a.txt"), "one").unwrap();
    for (role, error) in [
        ("reviewer", "reviewer_read_only"),
        ("settings", "settings_only"),
    ] {
        let client = h
            .client_with_token(false, access::issue(&h, role, role, None))
            .await;
        let caps = call(
            &client,
            "workspace_capabilities",
            json!({"status_only":true}),
        )
        .await;
        assert!(caps.get("workspace_files").is_none());
        assert!(
            !client
                .list_all_tools()
                .await
                .unwrap()
                .iter()
                .any(|t| matches!(t.name.as_ref(), "workspace_files" | "workspace_read"))
        );
        rejected(&client, "workspace_files", json!({}), error).await;
        rejected(&client, "workspace_read", args.clone(), error).await;
    }
    let c = h
        .client_with_token(false, access::issue(&h, "worker", "worker", None))
        .await;
    let listing = call(&c, "workspace_files", json!({})).await;
    let mut request = selector(&listing["files"][0]);
    assert_eq!(
        call(&c, "workspace_read", request.clone()).await["file_chunk"],
        "one"
    );
    request["path"] = json!("other.txt");
    rejected(&c, "workspace_read", request, "invalid_arguments").await;
    rejected(
        &c,
        "workspace_files",
        json!({"path":"other.txt"}),
        "invalid_arguments",
    )
    .await;
}

#[tokio::test]
async fn active_or_withheld_files_do_not_produce_a_partial_listing() {
    let h = workspace(false, true);
    fs::write(h.work("a.txt"), "ok").unwrap();
    let c = h.client(false).await;
    let selected = selector(&call(&c, "workspace_files", json!({})).await["files"][0]);
    let sid = open(&c, "hold").await;
    let turn = start(&c, &sid, "run", "wait").await;
    rejected(&c, "workspace_files", json!({}), "workspace_busy").await;
    rejected(&c, "workspace_read", selected.clone(), "workspace_busy").await;
    call(
        &c,
        "turn_cancel",
        json!({"session_id":sid,"turn_id":turn["turn_id"]}),
    )
    .await;
    assert_eq!(finish(&c, &sid, "run").await["status"], "cancelled");
    fs::write(h.work("a.txt"), "Authorization: Bearer fixture-only").unwrap();
    rejected(&c, "workspace_files", json!({}), "evidence_withheld").await;
    rejected(&c, "workspace_read", selected.clone(), "evidence_withheld").await;
    fs::remove_file(h.work("a.txt")).unwrap();
    std::os::unix::fs::symlink(h.work("b.txt"), h.work("a.txt")).unwrap();
    rejected(&c, "workspace_files", json!({}), "evidence_withheld").await;
    rejected(&c, "workspace_read", selected, "evidence_withheld").await;
}
