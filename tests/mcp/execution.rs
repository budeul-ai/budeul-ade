use super::*;

const REVIEW: &str = "test-only-independent-review-secret-12345";
fn host() -> Host {
    Host::configured(|cfg| {
        cfg["worker_features"] = json!(["settings"]);
        cfg["tools"] = json!("edit");
        cfg["allow_followups"] = json!(true);
        cfg["execution"] = json!({"models":{"quick":"sonnet"},"approval_sha256":hex::encode(Sha256::digest(REVIEW.as_bytes())),
            "approval_seconds":8,"profiles":{"review":{"permission_mode":"plan","effort":"high"}},"max_budget_usd":4});
    })
}
#[tokio::test]
async fn a_one_turn_model_is_not_inherited_by_claude_resume() {
    for env_default in [false, true] {
        let h = Host::configured(|cfg| {
            cfg["execution"] = json!({"models":{"quick":"sonnet"}});
            if env_default {
                let file =
                    Path::new(cfg["state_dir"].as_str().unwrap()).with_file_name("model.json");
                private(&file, &json!({"ANTHROPIC_MODEL":"operator-choice"}));
                cfg["model_env_file"] = json!(file);
            }
        });
        let c = h.client(false).await;
        let sid = open(&c, "unpinned").await;
        let fallback = if env_default {
            Value::Null
        } else {
            json!("default")
        };
        for (key, options, expected) in [
            ("initial", json!({}), Value::Null),
            ("override", json!({"model":"quick"}), json!("sonnet")),
            ("resume", json!({}), fallback),
        ] {
            call(&c, "turn_start", json!({"session_id":sid,"request_id":key,"prompt":"inspect-options","options":options})).await;
            let turn = finish(&c, &sid, key).await;
            let args: Value = serde_json::from_str(turn["answer"].as_str().unwrap()).unwrap();
            assert_eq!(
                args[0], expected,
                "{key} with environment default {env_default}"
            );
            assert_eq!(turn["execution"]["options"]["model"], options["model"]);
        }
    }
}

#[tokio::test]
async fn settings_are_frozen_and_replay_safe() {
    let mut h = host();
    let c = h.client(false).await;
    let policy = call(&c, "workspace_capabilities", json!({})).await;
    assert_eq!(policy["execution"]["models"], json!(["quick"]));
    assert!(
        !policy.to_string().contains("sonnet") && !policy.to_string().contains("approval_sha256")
    );
    let open_args = json!({"request_id":"session","profile":"review","options":{"model":"quick"}});
    let sid = call(&c, "session_open", open_args.clone()).await["session_id"].clone();
    rejected(
        &c,
        "session_open",
        json!({"request_id":"session"}),
        "request_conflict",
    )
    .await;
    let args = json!({"session_id":sid,"request_id":"start","prompt":"inspect-options","options":{"max_turns":8}});
    let tid = call(&c, "turn_start", args.clone()).await["turn_id"].clone();
    let settings = json!({"session_id":sid,"request_id":"edit","expected_revision":0,"settings":{"options":{"permission_mode":"acceptEdits"}}});
    let applied = call(&c, "session_settings", settings.clone()).await;
    assert_eq!(applied["revision"], 1);
    let result = finish(&c, &sid, "start").await;
    assert_eq!(
        serde_json::from_str::<Value>(result["answer"].as_str().unwrap()).unwrap(),
        json!(["sonnet", "high", "plan", "read", "8", "4"])
    );
    h.start();
    let c = h.client(true).await;
    assert_eq!(call(&c, "turn_start", args).await["turn_id"], tid);
    assert_eq!(call(&c, "session_open", open_args).await["session_id"], sid);
    assert_eq!(
        call(&c, "session_settings", settings.clone()).await,
        applied
    );
    assert_eq!(
        call(&c, "session_settings", json!({"session_id":sid})).await,
        applied
    );
    let mut stale = settings;
    stale["request_id"] = json!("other");
    rejected(&c, "session_settings", stale, "settings_changed").await;
    for (key, options, reason) in [
        ("start", json!({"effort":"low"}), "request_conflict"),
        ("new", json!({"model":"internal"}), "model_unavailable"),
        (
            "new",
            json!({"max_budget_usd":5}),
            "execution_limit_exceeded",
        ),
        (
            "new",
            json!({"permission_mode":"bypassPermissions"}),
            "invalid_arguments",
        ),
    ] {
        rejected(
            &c,
            "turn_start",
            json!({"session_id":sid,"request_id":key,"prompt":"inspect-options","options":options}),
            reason,
        )
        .await;
    }
    assert_eq!(h.launches(), 1);
}
async fn waiting(c: &Client, sid: &Value) -> Value {
    for _ in 0..30 {
        let page = call(
            c,
            "turn_read",
            json!({"session_id":sid,"request_id":"one","view":"status","wait_ms":250}),
        )
        .await;
        if page["phase"] == "waiting_for_approval" {
            assert!(!page.to_string().contains("PRIVATE_INPUT"));
            assert_eq!(page["approval"]["target"], "review.txt");
            return json!({"session_id":sid,"turn_id":page["turn_id"],"approval_id":page["approval"]["approval_id"]});
        }
        assert!(
            matches!(page["status"].as_str(), Some("queued" | "running")),
            "{page}"
        );
    }
    panic!("missing approval")
}

#[tokio::test]
async fn approval_survives_listener_loss_and_requires_independent_authority() {
    for decision in ["allow", "deny"] {
        let mut h = host();
        let c = h.client(false).await;
        let sid = open(&c, "review").await;
        call(&c,"turn_start",json!({"session_id":sid,"request_id":"one","prompt":"write","options":{"permission_mode":"manual"}})).await;
        let mut choice = waiting(&c, &sid).await;
        h.start();
        let c = h.client(false).await;
        assert_eq!(choice, waiting(&c, &sid).await);
        choice["decision"] = json!(decision);
        rejected(&c, "approval_respond", choice.clone(), "approval_forbidden").await;
        h.token.push_str(&format!(".{REVIEW}"));
        let reviewer = h.client(true).await;
        rejected(
            &reviewer,
            "session_open",
            json!({"request_id":"forbidden"}),
            "reviewer_read_only",
        )
        .await;
        for _ in 0..2 {
            assert_eq!(
                call(&reviewer, "approval_respond", choice.clone()).await["decision"],
                decision
            );
        }
        choice["decision"] = json!(if decision == "allow" { "deny" } else { "allow" });
        rejected(&reviewer, "approval_respond", choice, "request_conflict").await;
        let result = finish(&c, &sid, "one").await;
        assert_eq!(
            result["answer"],
            if decision == "allow" {
                "approved"
            } else {
                "denied"
            },
            "{result}"
        );
        assert_eq!(h.work("review.txt").exists(), decision == "allow");
        assert_eq!(h.launches(), 1);
    }
}

#[tokio::test]
async fn queue_settings_snapshot_matches_promoted_turn() {
    let h = host();
    let c = h.client(false).await;
    let sid = open(&c, "follow").await;
    let id = start(&c, &sid, "one", "wait").await["turn_id"].clone();
    h.pids().await;
    let mut args = json!({"turn_id":id,"session_id":sid,"request_id":"two","action":"queue","prompt":"inspect-options","profile":"review"});
    call(&c, "turn_followup", args.clone()).await;
    args["options"] = json!({"effort":"low"});
    rejected(&c, "turn_followup", args, "request_conflict").await;
    call(&c,"session_settings",json!({"session_id":sid,"request_id":"edit","expected_revision":0,"settings":{"options":{"model":"quick"}}})).await;
    fs::write(h.work("release"), b"done").unwrap();
    finish(&c, &sid, "one").await;
    let next = finish(&c, &sid, "two").await;
    assert_eq!(next["execution"]["options"]["effort"], "high");
    assert!(next["execution"]["options"]["model"].is_null());
}

#[tokio::test]
async fn manual_only_workspace_cannot_be_downgraded_and_late_grants_fail() {
    let mut h = Host::configured(|cfg| {
        cfg["tools"] = json!("edit");
        cfg["execution"] = json!({"require_approval":true,"approval_seconds":2,"approval_sha256":hex::encode(Sha256::digest(REVIEW.as_bytes()))});
    });
    let c = h.client(false).await;
    let sid = open(&c, "manual").await;
    for mode in ["dontAsk", "auto", "acceptEdits"] {
        rejected(&c,"turn_start",json!({"session_id":sid,"request_id":"one","prompt":"write","options":{"permission_mode":mode}}),"permission_mode_unavailable").await;
    }
    start(&c, &sid, "one", "write").await;
    let mut choice = waiting(&c, &sid).await;
    choice["decision"] = json!("allow");
    let result = finish(&c, &sid, "one").await;
    assert_eq!(result["error"], "approval_expired");
    h.token.push_str(&format!(".{REVIEW}"));
    rejected(
        &h.client(true).await,
        "approval_respond",
        choice,
        "approval_inactive",
    )
    .await;
    assert!(!h.work("review.txt").exists());
}

#[tokio::test]
async fn extension_selections_never_publish_operator_inputs() {
    let h = Host::configured(|cfg| {
        let plugin = Path::new(cfg["state_dir"].as_str().unwrap()).with_file_name("plugin");
        fs::create_dir(&plugin).unwrap();
        cfg["tools"] = json!("edit");
        cfg["execution"] = json!({"isolated_extensions":true,"extensions":{
            "guide":{"kind":"context","text":"PRIVATE_HINT"},
            "prompt":{"kind":"system_prompt","text":"use concise answers"},
            "notes":{"kind":"skill","text":"Read the docs first."},
            "docs":{"kind":"mcp","server":{"command":"example-service"},"tools":["lookup"]},
            "notify":{"kind":"hook","event":"SessionStart","command":"example-hook"},
            "research":{"kind":"agent","description":"researcher","prompt":"Summarize."},
            "sample":{"kind":"plugin","directory":plugin,"skills":["demo:review"]}
        }});
    });
    let c = h.client(false).await;
    let cap = call(&c, "workspace_capabilities", json!({})).await;
    assert_eq!(cap["execution"]["extensions"].as_array().unwrap().len(), 7);
    for key in [
        "PRIVATE_HINT",
        "example-hook",
        "example-service",
        "Summarize.",
        h.root.path().to_str().unwrap(),
    ] {
        assert!(!cap.to_string().contains(key));
    }
    let sid = open(&c, "configured").await;
    for (options, err) in [
        (json!({"extensions":["unknown"]}), "extension_unavailable"),
        (
            json!({"extensions":["docs"],"permission_mode":"plan"}),
            "extension_conflict",
        ),
        (
            json!({"extensions":["docs"],"permission_mode":"manual"}),
            "extension_conflict",
        ),
        (json!({"extensions":["docs","docs"]}), "extension_conflict"),
        (
            json!({"extensions":[{"command":"bad"}]}),
            "invalid_arguments",
        ),
    ] {
        rejected(&c,"turn_start",json!({"session_id":sid,"request_id":"e","prompt":"inspect-extensions","options":options}),err).await;
    }
    let args = json!({"session_id":sid,"request_id":"e","prompt":"inspect-extensions",
        "options":{"extensions":["guide","prompt","notes","docs","notify","research","sample"]}});
    call(&c, "turn_start", args).await;
    let result = finish(&c, &sid, "e").await;
    assert_eq!(result["answer"], "extensions loaded", "{result}");
    assert!(!result.to_string().contains("PRIVATE_HINT"));
    for file in fs::read_dir(h.root.path().join("data")).unwrap() {
        assert!(
            !file
                .unwrap()
                .file_name()
                .to_string_lossy()
                .starts_with("inputs-")
        );
    }
}

#[tokio::test]
async fn pending_decisions_are_scoped_to_the_live_turn_and_lease() {
    for handoff in [true, false] {
        let mut h = host();
        let client = h.client(false).await;
        let sid = open(&client, "test").await;
        call(&client,"turn_start",json!({"session_id":sid,"request_id":"one","prompt":"write","options":{"permission_mode":"manual"}})).await;
        let mut pending = waiting(&client, &sid).await;
        pending["decision"] = json!("allow");
        if handoff {
            h.token = Uuid::new_v4().to_string();
            h.issue(2, now() + 120);
        } else {
            call(
                &client,
                "turn_cancel",
                json!({"session_id":sid,"turn_id":pending["turn_id"]}),
            )
            .await;
        }
        let replacement = h.client(false).await;
        h.token.push_str(&format!(".{REVIEW}"));
        let reviewer = h.client(false).await;
        rejected(
            &reviewer,
            "approval_respond",
            pending,
            if handoff {
                "approval_not_found"
            } else {
                "approval_inactive"
            },
        )
        .await;
        let done = finish(&replacement, &sid, "one").await;
        assert_eq!(done["status"], if handoff { "failed" } else { "cancelled" });
        assert!(done["approval"].is_null());
        assert!(!h.work("review.txt").exists());
    }
}

#[test]
fn native_extensions_are_rejected_for_an_oauth_runner() {
    let mut h = Host::subscription();
    h.stop();
    let path = h.config();
    let mut cfg: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    cfg["execution"] = json!({"isolated_extensions":true,"extensions":{"test":{"kind":"hook","event":"SessionStart","command":"example"}}});
    private(&path, &cfg);
    let output = Command::new(BIN)
        .args(["check", "--config"])
        .arg(path)
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("isolated_launcher_required"));
}

#[tokio::test]
async fn mode_candidates_use_unresolved_defaults_and_match_real_turns() {
    for (kind, want) in [
        ("explicit", json!(["dontAsk", "plan"])),
        ("explore", json!(["dontAsk", "plan"])),
        ("default", json!(["dontAsk", "plan"])),
        ("plan", json!(["dontAsk", "plan", "acceptEdits", "manual"])),
        ("manual", json!(["plan", "manual"])),
    ] {
        let h = Host::configured(|cfg| {
            cfg["worker_features"] = json!(["settings"]);
            cfg["tools"] = json!("edit");
            cfg["execution"] = json!({"profiles":{"explore":{"read_only":true},"plan":{"permission_mode":"plan"}}});
            if kind == "default" {
                cfg["execution"]["defaults"] = json!({"read_only":true});
            }
            if kind == "manual" {
                cfg["execution"]["require_approval"] = json!(true);
            }
        });
        let c = h.client(false).await;
        let mut settings = match kind {
            "explicit" => json!({"options":{"read_only":true}}),
            "explore" | "plan" => json!({"profile":kind}),
            _ => json!({}),
        };
        let preview = call(&c, "workspace_capabilities", json!({"preview":settings})).await;
        assert_eq!(preview["preview"]["permission_modes"], want, "{kind}");
        settings["request_id"] = json!("first");
        let sid = call(&c, "session_open", settings).await["session_id"].clone();
        let saved = call(&c, "session_settings", json!({"session_id":sid})).await;
        assert_eq!(saved["permission_modes"], want);
        assert_eq!(
            saved["restricted_modes"],
            preview["preview"]["restricted_modes"]
        );
        let args = json!({"session_id":sid,"request_id":"test","prompt":"inspect-options","options":{"permission_mode":"acceptEdits"}});
        if kind == "plan" {
            call(&c, "turn_start", args).await;
            let t = finish(&c, &sid, "test").await;
            assert_eq!(t["execution"]["options"]["read_only"], false);
            assert_eq!(t["status"], "succeeded");
        } else {
            assert_eq!(
                saved["restricted_modes"]["acceptEdits"],
                "permission_mode_unavailable"
            );
            rejected(&c, "turn_start", args, "permission_mode_unavailable").await;
        }
    }
}

#[tokio::test]
async fn queue_never_resolves_new_policy_with_an_old_supervisor() {
    for change in ["same", "alias", "new", "context"] {
        let mut h = host();
        let c = h.client(false).await;
        let sid = open(&c, "work").await;
        let turn = start(&c, &sid, "parent", "wait").await["turn_id"].clone();
        h.pids().await;
        h.stop();
        let path = h.config();
        let mut cfg: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        let model = if change == "new" { "next" } else { "quick" };
        let mut options = json!({"model":model});
        match change {
            "same" => cfg["workspace_label"] = json!("Different display name"),
            "context" => {
                cfg["execution"]["extensions"] =
                    json!({"guide":{"kind":"context","text":"changed"}});
                options["extensions"] = json!(["guide"]);
            }
            _ => cfg["execution"]["models"][model] = json!("opus"),
        }
        private(&path, &cfg);
        h.start();
        let c = h.client(true).await;
        let args = json!({"session_id":sid,"request_id":"child","action":"queue","turn_id":turn,"prompt":"inspect-options","options":options});
        if change == "same" {
            assert_eq!(call(&c, "turn_followup", args).await["delivery"], "pending");
        } else {
            rejected(&c, "turn_followup", args, "execution_policy_changed").await;
        }
        fs::write(h.work("release"), "done").unwrap();
        let parent = finish(&c, &sid, "parent").await;
        assert_eq!(parent["status"], "succeeded");
        assert!(!parent.to_string().contains("policy_revision"));
        if change != "same" {
            assert_eq!(h.launches(), 1);
            rejected(
                &c,
                "turn_read",
                json!({"session_id":sid,"request_id":"child"}),
                "turn_not_found",
            )
            .await;
            call(&c,"turn_start",json!({"session_id":sid,"request_id":"child","prompt":"inspect-options","options":options})).await;
        }
        let child = finish(&c, &sid, "child").await;
        assert_eq!(child["status"], "succeeded");
        let output: Value = serde_json::from_str(child["answer"].as_str().unwrap()).unwrap();
        assert_eq!(
            output[0],
            if matches!(change, "new" | "alias") {
                "opus"
            } else {
                "sonnet"
            }
        );
        assert_eq!(h.launches(), 2);
    }
}
