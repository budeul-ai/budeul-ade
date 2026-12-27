use super::*;

#[tokio::test]
async fn catalog_discovery_is_scoped_cached_and_never_sends_a_prompt() {
    let h = Host::configured(|cfg| {
        cfg.as_object_mut().unwrap().remove("lease_file");
        cfg["access"] = json!("local");
        cfg["model_discovery"] = json!(true);
    });
    let worker = h
        .client_with_token(false, access::issue(&h, "planner", "worker", None))
        .await;
    let operator = h
        .client_with_token(true, access::issue(&h, "admin", "settings", None))
        .await;
    let query = || call(&worker, "workspace_capabilities", json!({}));
    let (a, b) = tokio::join!(query(), query());
    assert_eq!(a, b);
    let execution = &a["execution"];
    assert_eq!(
        execution["models"],
        json!(["claude-fable-5-2[1m]", "future", "sonnet"])
    );
    let catalog = &execution["model_catalog"];
    assert_eq!(catalog["models"][2]["display_name"], "Fable 5.2 [1m]");
    assert_eq!(catalog["applied_effort"], "medium");
    assert_eq!(catalog["default_model"], "claude-sonnet-5-6");
    assert!(!catalog.to_string().contains("/private/"));
    let count = || {
        fs::read_to_string(h.root.path().join("data/probe-count"))
            .unwrap()
            .lines()
            .count()
    };
    assert_eq!(count(), 1);
    let force = json!({"refresh_models":true});
    rejected(
        &worker,
        "workspace_capabilities",
        force.clone(),
        "workspace_settings_forbidden",
    )
    .await;
    assert_eq!(count(), 1);
    let key = "claude-fable-5-2[1m]";
    let sid = open(&worker, "s").await;
    rejected(&worker,"turn_start",json!({"session_id":sid,"request_id":"r","prompt":"inspect-options","options":{"model":"future","effort":"high"}}),"effort_unavailable").await;
    assert!(!h.work("launches").exists());
    call(&worker,"turn_start",json!({"session_id":sid,"request_id":"r","prompt":"inspect-options","options":{"model":key,"effort":"xhigh"}})).await;
    let done = finish(&worker, &sid, "r").await;
    let args: Value = serde_json::from_str(done["answer"].as_str().unwrap()).unwrap();
    assert_eq!(args[0], key);
    assert_eq!(args[1], "xhigh");
    let old = h.root.path().join("data/unsupported");
    fs::write(&old, "").unwrap();
    let unavailable = call(&operator, "workspace_capabilities", force.clone()).await;
    assert_eq!(
        unavailable["execution"]["model_catalog"]["available"],
        false
    );
    assert_eq!(unavailable["execution"]["models"], json!([]));
    assert_eq!(count(), 2);
    fs::remove_file(old).unwrap();
    let current = call(&operator, "workspace_capabilities", force).await;
    assert_eq!(current["execution"], a["execution"]);
    assert_eq!(count(), 3);
    assert_eq!(h.launches(), 1);
}

#[tokio::test]
async fn explicit_aliases_and_private_provider_details_stay_private() {
    let h = Host::configured(|cfg| {
        cfg["model_discovery"] = json!(true);
        cfg["execution"] =
            json!({"models":{"approved":"sonnet","secondary":"private-route-CANARY"}});
        let input = Path::new(cfg["state_dir"].as_str().unwrap()).with_file_name("provider.json");
        private(&input, &json!({"CLAUDE_CODE_OAUTH_TOKEN":"fixture-CANARY"}));
        cfg["model_env_file"] = json!(input);
    });
    let c = h.client(true).await;
    let info = call(&c, "workspace_capabilities", json!({})).await;
    let catalog = &info["execution"]["model_catalog"];
    assert_eq!(catalog["models"].as_array().unwrap().len(), 1);
    assert_eq!(catalog["models"][0]["value"], "approved");
    assert!(!catalog.to_string().contains("sonnet"));
    assert!(catalog["applied_model"].is_null());
    private(
        &h.root.path().join("provider.json"),
        &json!({"ANTHROPIC_BASE_URL":"https://private.invalid"}),
    );
    let info = call(&c, "workspace_capabilities", json!({})).await;
    assert_eq!(info["execution"]["model_catalog"]["available"], false);
    assert!(!h.work("launches").exists());
}

#[tokio::test]
async fn personal_profile_projects_safe_preferences_and_resets_one_turn() {
    let h = Host::configured(|cfg| {
        cfg.as_object_mut().unwrap().remove("lease_file");
        cfg["access"] = json!("local");
        cfg["model_discovery"] = json!(true);
        cfg["claude_settings"] = json!(true);
        let file = Path::new(cfg["state_dir"].as_str().unwrap()).with_file_name("settings.json");
        private(
            &file,
            &json!({"model":"claude-fable-5-2[1m]","effortLevel":"low",
            "permissions":{"defaultMode":"plan","allow":["Bash(CANARY)"]},
            "env":{"ANTHROPIC_API_KEY":"CANARY"},"hooks":"CANARY","plugins":"CANARY",
            "modelSettings":{"claude-fable-5-2":{"effortLevel":"xhigh"},"claude-sonnet-5-6":{"effortLevel":"medium"}}}),
        );
        cfg["claude_settings_file"] = json!(file);
    });
    let worker = h
        .client_with_token(true, access::issue(&h, "planner", "worker", None))
        .await;
    let info = call(&worker, "workspace_capabilities", json!({})).await;
    assert!(!info.to_string().contains("CANARY"));
    assert!(!info.to_string().contains("settings.json"));
    let key = "claude-fable-5-2[1m]";
    let base = &info["execution"]["defaults"];
    assert_eq!(base["model"], key);
    assert_eq!(base["effort"], "xhigh");
    assert_eq!(base["permission_mode"], "plan");
    let sid = open(&worker, "s").await;
    let settings = call(&worker, "session_settings", json!({"session_id":sid})).await;
    assert_eq!(settings["effective"], *base);
    for (request, options, model, effort) in [
        ("first", json!({}), key, "xhigh"),
        ("different", json!({"model":"sonnet"}), "sonnet", "medium"),
        (
            "once",
            json!({"model":"sonnet","effort":"low"}),
            "sonnet",
            "low",
        ),
        ("again", json!({}), key, "xhigh"),
    ] {
        call(&worker,"turn_start",json!({"session_id":sid,"request_id":request,"prompt":"inspect-options","options":options})).await;
        let turn = finish(&worker, &sid, request).await;
        let args: Value = serde_json::from_str(turn["answer"].as_str().unwrap()).unwrap();
        assert_eq!(args[0], model);
        assert_eq!(args[1], effort);
        assert_eq!(args[2], "plan");
    }
    let path = h.root.path().join("settings.json");
    private(
        &path,
        &json!({"model":"claude-sonnet-5-6","effortLevel":"low","permissions":{"defaultMode":"acceptEdits"}}),
    );
    let updated = call(&worker, "session_settings", json!({"session_id":sid})).await;
    assert_eq!(updated["effective"]["model"], "claude-sonnet-5-6");
    assert_eq!(updated["effective"]["effort"], "low");
    assert_eq!(updated["effective"]["permission_mode"], "dontAsk");
    private(&path, &json!({"model":"claude-sonnet-5-6[1m]"}));
    let info = call(&worker, "workspace_capabilities", json!({})).await;
    assert_eq!(
        info["execution"]["model_catalog"]["preference_unavailable"],
        true
    );
    rejected(
        &worker,
        "turn_start",
        json!({"session_id":sid,"request_id":"unavailable","prompt":"inspect-options"}),
        "model_unavailable",
    )
    .await;
    assert_eq!(h.launches(), 4);
    assert_eq!(
        fs::read_to_string(h.root.path().join("data/probe-count"))
            .unwrap()
            .lines()
            .count(),
        3
    );
}

#[tokio::test]
async fn profile_must_be_trusted_and_client_revocation_still_works_after_removal() {
    let h = Host::configured(|cfg| {
        cfg.as_object_mut().unwrap().remove("lease_file");
        cfg["access"] = json!("local");
        cfg["model_discovery"] = json!(true);
        cfg["claude_settings"] = json!(true);
        let file = Path::new(cfg["state_dir"].as_str().unwrap()).with_file_name("settings.json");
        private(&file, &json!({"model":"sonnet"}));
        cfg["claude_settings_file"] = json!(file);
    });
    let worker = h
        .client_with_token(true, access::issue(&h, "planner", "worker", None))
        .await;
    let sid = open(&worker, "s").await;
    let prefs = h.root.path().join("settings.json");
    fs::remove_file(&prefs).unwrap();
    let target = h.work("unsafe-settings");
    private(&target, &json!({"model":"sonnet"}));
    std::os::unix::fs::symlink(&target, &prefs).unwrap();
    rejected(
        &worker,
        "workspace_capabilities",
        json!({}),
        "invalid_claude_profile",
    )
    .await;
    let sessions = call(&worker, "session_list", json!({})).await;
    assert_eq!(sessions["sessions"][0]["session_id"], sid);
    fs::remove_file(prefs).unwrap();
    assert!(
        Command::new(BIN)
            .args(["access", "revoke", "--config"])
            .arg(h.config())
            .args(["--client", "planner", "--expect", "1"])
            .status()
            .unwrap()
            .success()
    );
    assert!(!h.work("launches").exists());
}
