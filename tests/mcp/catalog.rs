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
    let manager = h
        .client_with_token(false, access::issue(&h, "admin", "settings", None))
        .await;
    call(
        &manager,
        "workspace_settings",
        json!({
            "expected_revision":0,"request_id":"save-fallback",
            "settings":{"profiles":{"fallback":{"model":"sonnet"}}}
        }),
    )
    .await;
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
    // The missing personal variant still rejects an implicit selection.
    // A saved profile selecting a listed model can run without a reset.
    call(
        &worker,
        "turn_start",
        json!({
            "session_id":sid,"request_id":"fallback","profile":"fallback","prompt":"inspect-options"
        }),
    )
    .await;
    let done = finish(&worker, &sid, "fallback").await;
    let args: Value = serde_json::from_str(done["answer"].as_str().unwrap()).unwrap();
    assert_eq!(args[0], "sonnet");
    assert_eq!(h.launches(), 5);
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

#[tokio::test]
async fn private_routing_never_inherits_an_unrelated_personal_model() {
    let h = Host::configured(|cfg| {
        cfg.as_object_mut().unwrap().remove("lease_file");
        cfg["access"] = json!("local");
        cfg["model_discovery"] = json!(true);
        cfg["claude_settings"] = json!(true);
        let state = PathBuf::from(cfg["state_dir"].as_str().unwrap());
        let env = state.with_file_name("provider.json");
        private(
            &env,
            &json!({"ANTHROPIC_BASE_URL":"https://private.invalid","ANTHROPIC_MODEL":"private-route-CANARY"}),
        );
        cfg["model_env_file"] = json!(env);
        let prefs = state.with_file_name("settings.json");
        private(
            &prefs,
            &json!({"model":"claude-fable-5-2[1m]","effortLevel":"xhigh","permissions":{"defaultMode":"plan"}}),
        );
        cfg["claude_settings_file"] = json!(prefs);
    });
    let worker = h
        .client_with_token(true, access::issue(&h, "worker", "worker", None))
        .await;
    let caps = call(&worker, "workspace_capabilities", json!({})).await;
    let catalog = &caps["execution"]["model_catalog"];
    assert_eq!(catalog["available"], false);
    assert_eq!(catalog["preference_unavailable"], false);
    let defaults = &caps["execution"]["defaults"];
    assert!(defaults["model"].is_null() && defaults["effort"].is_null());
    assert_eq!(defaults["permission_mode"], "dontAsk");
    assert!(!caps.to_string().contains("private"));
    assert!(!h.root.path().join("data/probe-count").exists());
    let sid = open(&worker, "s").await;
    start(&worker, &sid, "opts", "inspect-options").await;
    let done = finish(&worker, &sid, "opts").await;
    let args: Value = serde_json::from_str(done["answer"].as_str().unwrap()).unwrap();
    assert!(args[0].is_null() && args[1].is_null());
}

#[tokio::test]
async fn pinned_model_ids_and_aliases_share_discovered_limits_without_exposing_routes() {
    let h = Host::configured(|cfg| {
        cfg["model_discovery"] = json!(true);
        cfg["execution"] = json!({"models":{
            "current":"claude-sonnet-5-6","family":"sonnet","same":"claude-sonnet-5-6",
            "old":"claude-sonnet-4-5","long":"claude-fable-5-2[1m]","plain":"claude-fable-5-2",
            "sibling":"sonnet","private":"private-route-CANARY"
        }});
    });
    let c = h.client(false).await;
    let caps = call(&c, "workspace_capabilities", json!({})).await;
    let catalog = &caps["execution"]["model_catalog"];
    assert_eq!(catalog["available"], true);
    let rows = catalog["models"].as_array().unwrap();
    let mut keys: Vec<_> = rows
        .iter()
        .map(|row| row["value"].as_str().unwrap())
        .collect();
    keys.sort_unstable();
    assert_eq!(keys, ["current", "family", "long", "same", "sibling"]);
    for row in rows {
        assert_eq!(row["display_name"], row["value"]);
        assert_eq!(row["resolved_model"], row["value"]);
        if row["value"] != "long" {
            assert_eq!(row["efforts"], json!(["low", "medium"]));
        }
    }
    assert!(!catalog.to_string().contains("sonnet"));
    assert!(!catalog.to_string().contains("fable"));
    let sid = open(&c, "pinned").await;
    for model in ["current", "same", "family", "sibling"] {
        rejected(
            &c,
            "turn_start",
            json!({"session_id":sid,"request_id":"test","prompt":"inspect-options",
            "options":{"model":model,"effort":"high"}}),
            "effort_unavailable",
        )
        .await;
    }
    assert!(!h.work("launches").exists());
    call(
        &c,
        "turn_start",
        json!({"session_id":sid,"request_id":"test","prompt":"inspect-options",
        "options":{"model":"current","effort":"medium"}}),
    )
    .await;
    let turn = finish(&c, &sid, "test").await;
    let args: Value = serde_json::from_str(turn["answer"].as_str().unwrap()).unwrap();
    assert_eq!(args[0], "claude-sonnet-5-6");
    assert_eq!(args[1], "medium");
    assert_eq!(h.launches(), 1);

    // The operator can still route an unlisted version. Never guess its limits from the family.
    call(
        &c,
        "turn_start",
        json!({
            "session_id":sid,"request_id":"unlisted","prompt":"inspect-options",
            "options":{"model":"old","effort":"high"}
        }),
    )
    .await;
    let other = finish(&c, &sid, "unlisted").await;
    let args: Value = serde_json::from_str(other["answer"].as_str().unwrap()).unwrap();
    assert_eq!(args[0], "claude-sonnet-4-5");
    assert_eq!(args[1], "high");
    assert_eq!(h.launches(), 2);
}

async fn local_catalog(policy: Value) -> (Host, Client, Client) {
    let h = Host::configured(|cfg| {
        cfg.as_object_mut().unwrap().remove("lease_file");
        cfg["access"] = json!("local");
        cfg["model_discovery"] = json!(true);
        cfg["execution"] = policy;
    });
    let manager = h
        .client_with_token(true, access::issue(&h, "admin", "settings", None))
        .await;
    let worker = h
        .client_with_token(false, access::issue(&h, "worker", "worker", None))
        .await;
    (h, manager, worker)
}

#[tokio::test]
async fn a_refreshed_effort_limit_only_blocks_the_unsupported_profile() {
    let (h, manager, worker) = local_catalog(json!({
        "models":{"current":"claude-sonnet-5-6"},
        "defaults":{"effort":"high"}
    }))
    .await;
    // Save when the CLI cannot supply limits, then restore its low/medium list.
    let offline = h.root.path().join("data/unsupported");
    fs::write(&offline, "").unwrap();
    let profiles =
        json!({"inherited":{"model":"current"},"usable":{"model":"current","effort":"medium"}});
    let save =
        json!({"expected_revision":0,"request_id":"before","settings":{"profiles":profiles}});
    assert_eq!(
        call(&manager, "workspace_settings", save).await["revision"],
        1
    );
    fs::remove_file(offline).unwrap();
    call(
        &manager,
        "workspace_capabilities",
        json!({"refresh_models":true}),
    )
    .await;
    let caps = call(
        &worker,
        "workspace_capabilities",
        json!({"preview":{"profile":"inherited"}}),
    )
    .await;
    assert_eq!(caps["preview"]["unavailable"], "effort_unavailable");
    let sid = open(&worker, "post-refresh").await;
    let mut turn = json!({"session_id":sid,"request_id":"run","prompt":"inspect-options","profile":"inherited"});
    rejected(&worker, "turn_start", turn.clone(), "effort_unavailable").await;
    assert!(!h.work("launches").exists());
    turn["profile"] = json!("usable");
    call(&worker, "turn_start", turn).await;
    let done = finish(&worker, &sid, "run").await;
    assert_eq!(done["status"], "succeeded");
    let args: Value = serde_json::from_str(done["answer"].as_str().unwrap()).unwrap();
    assert_eq!(args[1], "medium");
    assert_eq!(h.launches(), 1);
    // A newly saved profile must still satisfy the currently known limits.
    let invalid = json!({"expected_revision":1,"request_id":"invalid","settings":{"profiles":{"bad":{"model":"current"}}}});
    rejected(
        &manager,
        "workspace_settings",
        invalid,
        "effort_unavailable",
    )
    .await;
}

#[tokio::test]
async fn inherited_auto_is_checked_at_selection_and_when_saving_new_settings() {
    let (h, manager, worker) = local_catalog(json!({
        "auto":true,"models":{"long":"claude-fable-5-2[1m]","current":"claude-sonnet-5-6"},
        "defaults":{"permission_mode":"auto"},
        "profiles":{"operatorAuto":{"model":"long"},"stable":{"model":"current","permission_mode":"plan"}}
    }))
    .await;
    let good = json!({"expected_revision":0,"request_id":"valid","settings":{
        "profiles":{"plan":{"model":"long","permission_mode":"plan"}}
    }});
    assert_eq!(
        call(&manager, "workspace_settings", good).await["revision"],
        1
    );
    let caps = call(
        &worker,
        "workspace_capabilities",
        json!({"preview":{"profile":"operatorAuto"}}),
    )
    .await;
    assert_eq!(
        caps["preview"]["unavailable"],
        "permission_mode_unavailable"
    );
    let sid = open(&worker, "choose").await;
    let mut turn = json!({"session_id":sid,"request_id":"run","prompt":"inspect-options","profile":"operatorAuto"});
    rejected(
        &worker,
        "turn_start",
        turn.clone(),
        "permission_mode_unavailable",
    )
    .await;
    assert!(!h.work("launches").exists());
    turn["profile"] = json!("plan");
    call(&worker, "turn_start", turn).await;
    let done = finish(&worker, &sid, "run").await;
    let args: Value = serde_json::from_str(done["answer"].as_str().unwrap()).unwrap();
    assert_eq!(args[2], "plan");
    let bad = json!({"expected_revision":1,"request_id":"new-default","settings":{"defaults":{"model":"long"}}});
    rejected(
        &manager,
        "workspace_settings",
        bad,
        "permission_mode_unavailable",
    )
    .await;
    // A new default must not disable a previously usable operator profile.
    let incompatible = json!({"expected_revision":1,"request_id":"bad-effort","settings":{"defaults":{"effort":"high"}}});
    rejected(
        &manager,
        "workspace_settings",
        incompatible,
        "effort_unavailable",
    )
    .await;
    assert_eq!(
        call(&manager, "workspace_settings", json!({})).await["revision"],
        1
    );
}

#[tokio::test]
async fn a_missing_discovered_model_rejects_only_its_own_selection() {
    let (h, manager, worker) = local_catalog(json!({})).await;
    let selection = json!({"profiles":{"old":{"model":"sonnet"},"available":{"model":"future"}}});
    let save = json!({"expected_revision":0,"request_id":"setup","settings":selection});
    call(&manager, "workspace_settings", save).await;
    fs::write(h.root.path().join("data/omit-sonnet"), "").unwrap();
    let refreshed = call(
        &manager,
        "workspace_capabilities",
        json!({"refresh_models":true}),
    )
    .await;
    let names = refreshed["execution"]["models"].as_array().unwrap();
    assert!(names.iter().any(|name| name == "future"));
    assert!(!names.iter().any(|name| name == "sonnet"));
    let sid = open(&worker, "stable").await;
    let mut turn =
        json!({"session_id":sid,"request_id":"r","prompt":"inspect-options","profile":"old"});
    rejected(&worker, "turn_start", turn.clone(), "model_unavailable").await;
    assert!(!h.work("launches").exists());
    turn["profile"] = json!("available");
    call(&worker, "turn_start", turn).await;
    let done = finish(&worker, &sid, "r").await;
    let args: Value = serde_json::from_str(done["answer"].as_str().unwrap()).unwrap();
    assert_eq!(args[0], "future");
    let invalid = json!({"expected_revision":1,"request_id":"again","settings":selection});
    rejected(&manager, "workspace_settings", invalid, "model_unavailable").await;
}

#[tokio::test]
async fn removing_an_operator_alias_requires_repair_even_after_enabling_discovery() {
    for switch in [false, true] {
        let (mut h, manager, worker) =
            local_catalog(json!({"models":{"old":"sonnet","available":"future"}})).await;
        let saved = json!({"expected_revision":0,"request_id":"settings",
            "settings":{"profiles":{"old":{"model":"old"}}}});
        call(&manager, "workspace_settings", saved).await;
        drop((manager, worker));
        h.stop();
        let mut cfg: Value = serde_json::from_slice(&fs::read(h.config()).unwrap()).unwrap();
        let models = cfg["execution"]["models"].as_object_mut().unwrap();
        models.remove("old");
        if switch {
            models.clear();
        }
        private(&h.config(), &cfg);
        h.start();
        let next = h
            .client_with_token(false, access::issue(&h, "next", "worker", None))
            .await;
        let available = if switch { "future" } else { "available" };
        rejected(
            &next,
            "session_open",
            json!({"request_id":"blocked","options":{"model":available}}),
            "workspace_settings_invalid",
        )
        .await;
    }
}

#[tokio::test]
async fn a_disappeared_name_requires_matching_saved_discovery_metadata_after_restart() {
    for change in [
        None,
        Some("DROP TABLE workspace_model_source"),
        Some("UPDATE workspace_model_source SET revision=0"),
    ] {
        let (mut h, manager, worker) = local_catalog(json!({})).await;
        let save = json!({"expected_revision":0,"request_id":"save",
            "settings":{"profiles":{"old":{"model":"sonnet"}}}});
        call(&manager, "workspace_settings", save).await;
        drop((manager, worker));
        h.stop();
        if let Some(sql) = change {
            let db =
                rusqlite::Connection::open(h.root.path().join("data/sessions.sqlite3")).unwrap();
            db.execute_batch(sql).unwrap();
        }
        fs::write(h.root.path().join("data/omit-sonnet"), "").unwrap();
        h.start();
        let worker = h
            .client_with_token(true, access::issue(&h, "next", "worker", None))
            .await;
        let choose = json!({"request_id":"new","options":{"model":"future"}});
        if change.is_none() {
            assert_eq!(
                call(&worker, "session_open", choose).await["status"],
                "open"
            );
        } else {
            rejected(
                &worker,
                "session_open",
                choose,
                "workspace_settings_invalid",
            )
            .await;
            let editor = h
                .client_with_token(false, access::issue(&h, "repair", "settings", None))
                .await;
            let reset = json!({"expected_revision":1,"request_id":"reset","settings":{}});
            assert_eq!(
                call(&editor, "workspace_settings", reset).await["revision"],
                2
            );
            open(&worker, "repaired").await;
        }
    }
}
