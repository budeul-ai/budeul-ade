use super::*;

async fn manager(h: &mut Host) -> (Client, String) {
    let path = h.root.path().join(format!("settings-{}", Uuid::new_v4()));
    h.start_options(None, Some(&path));
    assert_eq!(
        fs::metadata(&path).unwrap().permissions().mode() & 0o777,
        0o600
    );
    let token = fs::read_to_string(path).unwrap().trim().to_owned();
    (h.client_with_token(false, token.clone()).await, token)
}
fn update(key: &str, revision: u64, settings: Value) -> Value {
    json!({"request_id":key,"expected_revision":revision,"settings":settings})
}

#[tokio::test]
async fn settings_require_operator_authority_and_keep_existing_sessions() {
    let mut h = Host::features(&["settings"]);
    let sid = open(&h.client(true).await, "existing").await;
    let cfg = fs::read(h.config()).unwrap();
    let (editor, secret) = manager(&mut h).await;
    let worker = h.client(true).await;
    let settings = json!({"models":["sonnet","haiku"],"defaults":{"model":"sonnet"},
         "profiles":{"research":{"model":"haiku","permission_mode":"plan","effort":"low"}}});
    let save = update("setup", 0, settings.clone());
    rejected(
        &worker,
        "workspace_settings",
        save.clone(),
        "workspace_settings_forbidden",
    )
    .await;
    rejected(
        &editor,
        "session_open",
        json!({"request_id":"no"}),
        "settings_only",
    )
    .await;
    assert_eq!(
        call(&worker, "workspace_settings", json!({})).await["can_manage"],
        false
    );
    let applied = call(&editor, "workspace_settings", save.clone()).await;
    assert_eq!(applied["revision"], 1);
    assert_eq!(
        call(&editor, "workspace_settings", save.clone()).await,
        applied
    );
    rejected(
        &editor,
        "workspace_settings",
        update("setup", 0, json!({})),
        "request_conflict",
    )
    .await;
    rejected(
        &editor,
        "workspace_settings",
        update("stale", 0, json!({})),
        "settings_changed",
    )
    .await;
    let preview = call(
        &worker,
        "workspace_capabilities",
        json!({"preview":{"profile":"research"}}),
    )
    .await;
    assert_eq!(preview["preview"]["effective"]["model"], "haiku");
    assert_eq!(
        call(&worker, "session_settings", json!({"session_id":sid})).await["effective"]["model"],
        "sonnet"
    );
    let args = json!({"session_id":sid,"request_id":"inspect","profile":"research","prompt":"inspect-options"});
    let started = call(&worker, "turn_start", args.clone()).await;
    let done = finish(&worker, &sid, "inspect").await;
    assert_eq!(
        done["execution"]["options"],
        preview["preview"]["effective"]
    );
    assert_eq!(
        serde_json::from_str::<Value>(done["answer"].as_str().unwrap()).unwrap()[0],
        "haiku"
    );
    let (editor, second_secret) = manager(&mut h).await;
    assert_eq!(post(&h.url, &secret).send().await.unwrap().status(), 401);
    assert_eq!(call(&editor, "workspace_settings", save).await, applied);
    let worker = h.client(false).await;
    assert_eq!(
        call(&worker, "turn_start", args).await["turn_id"],
        started["turn_id"]
    );
    assert_eq!(h.launches(), 1);
    assert_eq!(fs::read(h.config()).unwrap(), cfg);
    h.token = Uuid::new_v4().to_string();
    h.issue(2, now() + 180);
    assert_eq!(
        post(&h.url, &second_secret).send().await.unwrap().status(),
        401
    );
}

#[tokio::test]
async fn settings_reject_private_values_collisions_and_changes_during_execution() {
    let mut h = Host::configured(|cfg| {
        cfg["execution"] =
            json!({"models":{"quick":"private-route"},"profiles":{"fixed":{"model":"quick"}}})
    });
    let (admin, _) = manager(&mut h).await;
    let worker = h.client(false).await;
    for (body, reason) in [
        (json!({"models":["opus"]}), "model_unavailable"),
        (json!({"profiles":{"fixed":{}}}), "invalid_profile"),
        (
            json!({"defaults":{"model":"private-route"}}),
            "model_unavailable",
        ),
        (
            json!({"models":{"untrusted":"custom"}}),
            "invalid_arguments",
        ),
        (
            json!({"defaults":{"max_turns":300}}),
            "execution_limit_exceeded",
        ),
        (
            json!({"defaults":{"extensions":["shell"]}}),
            "extension_unavailable",
        ),
        (json!({"tools":"edit"}), "invalid_arguments"),
    ] {
        rejected(
            &admin,
            "workspace_settings",
            update("invalid", 0, body),
            reason,
        )
        .await;
    }
    let base = call(&admin, "workspace_settings", json!({})).await;
    assert!(!base.to_string().contains("private-route"));
    let sid = open(&worker, "s").await;
    start(&worker, &sid, "busy", "wait").await;
    h.pids().await;
    let change = update("save", 0, json!({"defaults":{"model":"quick"}}));
    rejected(
        &admin,
        "workspace_settings",
        change.clone(),
        "workspace_busy",
    )
    .await;
    fs::write(h.work("release"), "go").unwrap();
    assert_eq!(finish(&worker, &sid, "busy").await["status"], "succeeded");
    assert_eq!(
        call(&admin, "workspace_settings", change).await["revision"],
        1
    );
    h.stop();
    let mut cfg: Value = serde_json::from_slice(&fs::read(h.config()).unwrap()).unwrap();
    cfg["execution"] = json!({"models":{}});
    private(&h.config(), &cfg);
    let (admin, _) = manager(&mut h).await;
    let c = h.client(true).await;
    assert_eq!(finish(&c, &sid, "busy").await["status"], "succeeded");
    rejected(
        &c,
        "turn_start",
        json!({"session_id":sid,"request_id":"stop","prompt":"xyz"}),
        "workspace_settings_invalid",
    )
    .await;
    assert_eq!(
        call(&admin, "workspace_settings", update("reset", 1, json!({}))).await["revision"],
        2
    );
    start(&c, &sid, "stop", "xyz").await;
    assert_eq!(finish(&c, &sid, "stop").await["answer"], "wait -> xyz");
}

#[tokio::test]
async fn resetting_the_catalog_does_not_pin_a_removed_one_turn_model_on_resume() {
    for env_default in [false, true] {
        let mut h = Host::configured(|cfg| {
            if env_default {
                let file =
                    Path::new(cfg["state_dir"].as_str().unwrap()).with_file_name("model.json");
                private(&file, &json!({"ANTHROPIC_MODEL":"operator-choice"}));
                cfg["model_env_file"] = json!(file);
            }
        });
        let (admin, _) = manager(&mut h).await;
        let client = h.client(false).await;
        let sid = open(&client, "unpinned").await;
        let inspect = |key: &str, options: Value| {
            json!({
                "session_id":sid, "request_id":key, "prompt":"inspect-options", "options":options
            })
        };
        let selected = |turn: &Value| {
            let args: Value = serde_json::from_str(turn["answer"].as_str().unwrap()).unwrap();
            args[0].clone()
        };
        // A workspace that never selected an alias retains its original launcher defaults.
        for key in ["first", "ordinary-resume"] {
            call(&client, "turn_start", inspect(key, json!({}))).await;
            assert!(selected(&finish(&client, &sid, key).await).is_null());
        }
        call(
            &admin,
            "workspace_settings",
            update("enable", 0, json!({"models":["haiku"]})),
        )
        .await;
        call(
            &client,
            "turn_start",
            inspect("once", json!({"model":"haiku"})),
        )
        .await;
        assert_eq!(selected(&finish(&client, &sid, "once").await), "haiku");
        call(&admin, "workspace_settings", update("reset", 1, json!({}))).await;
        h.stop();
        h.start();
        let client = h.client(true).await;
        let args = inspect("return", json!({}));
        let started = call(&client, "turn_start", args.clone()).await;
        let done = finish(&client, &sid, "return").await;
        assert_eq!(
            call(&client, "turn_start", args).await["turn_id"],
            started["turn_id"]
        );
        assert!(done["execution"]["options"]["model"].is_null());
        let receipt = receipt(&h, &done);
        assert!(receipt["model"]["requested"].is_null());
        if env_default {
            assert!(selected(&done).is_null());
            assert_eq!(receipt["model"]["cli_selection"], "environment");
        } else {
            assert_eq!(selected(&done), "default");
            assert_eq!(receipt["model"]["cli_selection"], "reset_default");
        }
        assert_eq!(h.launches(), 4);
    }
}
