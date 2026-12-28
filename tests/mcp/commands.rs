//! The portable suite never needs a shell grant or a provider credential.
use super::*;

#[tokio::test]
async fn command_access_is_opt_in_and_does_not_accept_execution_policy() {
    let host = Host::local();
    for (role, error) in [
        ("worker", "commands_disabled"),
        ("reviewer", "reviewer_read_only"),
        ("settings", "settings_only"),
    ] {
        let client = host
            .client_with_token(false, access::issue(&host, role, role, None))
            .await;
        assert!(
            !client
                .list_all_tools()
                .await
                .unwrap()
                .iter()
                .any(|t| t.name == "exec_command")
        );
        assert!(
            call(
                &client,
                "workspace_capabilities",
                json!({"status_only":true})
            )
            .await
            .get("exec_command")
            .is_none()
        );
        let args = json!({"session_id":"s","request_id":"r","cmd":"pwd"});
        rejected(&client, "exec_command", args.clone(), error).await;
        if role == "worker" {
            for key in [
                "cwd",
                "env",
                "root",
                "timeout_seconds",
                "tty",
                "shell",
                "profile",
                "options",
            ] {
                let mut bad = args.clone();
                bad[key] = json!("x");
                rejected(&client, "exec_command", bad, "invalid_arguments").await;
            }
            for cmd in [" ".to_string(), "a\0b".into(), "한".repeat(5462)] {
                let mut bad = args.clone();
                bad["cmd"] = json!(cmd);
                rejected(&client, "exec_command", bad, "invalid_arguments").await;
            }
        }
    }
    assert!(!host.work("launches").exists());
}

#[cfg(target_os = "linux")]
fn prepared(seconds: u64) -> Host {
    let root = std::env::var("ADE_TEST_CHECK_ROOT").unwrap();
    Host::configured(|cfg| {
        cfg["commands"] = json!({"root":root,"timeout_seconds":seconds});
        cfg["checks"] = json!({"root":root,"timeout_seconds":3,"targets":["ade-test-unit"]});
        cfg["allow_followups"] = json!(true);
        cfg["worker_features"] = json!(["sessions"]);
        cfg["evidence_files"] = json!(["demo.txt"]);
        let file = Path::new(cfg["state_dir"].as_str().unwrap()).join("model.json");
        private(&file, &json!({"ANTHROPIC_API_KEY":"MODEL_CANARY"}));
        cfg["model_env_file"] = json!(&file);
    })
}

#[cfg(target_os = "linux")]
#[tokio::test]
#[ignore = "requires Linux namespaces and Bubblewrap, run scripts/test-linux-checks.sh"]
async fn isolated_command_outputs_are_distinct_from_checks_and_chat() {
    let mut host = prepared(10);
    fs::write(host.work("demo.txt"), "after\n").unwrap();
    fs::write(host.work("public.txt"), "버들\n").unwrap();
    let c = host.client(false).await;
    let sid = open(&c, "inspect").await;
    let args = |r: &str, cmd: &str| json!({"session_id":sid,"request_id":r,"cmd":cmd});
    let caps = call(&c, "workspace_capabilities", json!({})).await;
    assert_eq!(caps["exec_command"]["workspace"], "read_only");
    assert_eq!(caps["exec_command"]["network"], false);
    assert_eq!(caps["exec_command"]["output_bytes"], 24576);
    assert!(
        c.list_all_tools()
            .await
            .unwrap()
            .iter()
            .any(|t| t.name == "exec_command")
    );
    start(&c, &sid, "chat", "first").await;
    assert_eq!(finish(&c, &sid, "chat").await["answer"], "first");
    // Check both accidental sibling mounts and paths at their real host
    // locations. The fixture directory may contain spaces or quotes.
    let root = host.root.path().canonicalize().unwrap();
    let quoted = root.to_str().unwrap().replace('\'', "'\\''");
    let script = r#"set -eu
test "$PWD" = /workspace
test -z "${HOST_CANARY-}${CLAUDE_CODE_OAUTH_TOKEN-}${ANTHROPIC_API_KEY-}"
for name in data homes lease.json config.json; do
    test ! -e "../$name" && test ! -e '@ROOT@'/"$name" || exit 30
done
if (echo x > demo.txt) 2>/dev/null; then exit 31; fi
printf scratch > "$HOME/tmpfile"
read -r line < public.txt
printf '%s\n' "$line"
printf 'diagnostic\n' >&2
exit 7"#
        .replace("@ROOT@", &quoted);
    let script = script.as_str();
    let first = call(&c, "exec_command", args("cmd", script)).await;
    let row = finish(&c, &sid, "cmd").await;
    let output = "버들\ndiagnostic\n";
    assert_eq!(row["answer"], output, "{row}");
    assert_eq!(row["error"], "command_failed");
    assert_eq!(row["exit_code"], 7);
    assert_eq!(
        row["command"]["output_sha256"],
        hex::encode(Sha256::digest(output))
    );
    assert!(row.get("execution").is_none() && row.get("check").is_none());
    assert_eq!(
        fs::read_to_string(host.work("demo.txt")).unwrap(),
        "after\n"
    );
    let proof = receipt(&host, &row);
    assert_eq!(proof["command"], row["command"]);
    assert!(proof["answer_sha256"].is_null());
    assert!(!proof.to_string().contains("diagnostic"));
    assert!(!proof.to_string().contains("tmpfile"));
    host.start();
    let c = host.client(true).await;
    let replay = call(&c, "exec_command", args("cmd", script)).await;
    assert_eq!(replay["turn_id"], first["turn_id"]);
    let page = call(
        &c,
        "turn_read",
        json!({"session_id":sid,"request_id":"cmd","view":"answer"}),
    )
    .await;
    assert_eq!(page["answer_chunk"], output);
    rejected(&c, "exec_command", args("cmd", "pwd"), "request_conflict").await;
    rejected(
        &c,
        "turn_start",
        json!({"session_id":sid,"request_id":"cmd","prompt":script}),
        "request_conflict",
    )
    .await;
    rejected(
        &c,
        "exec_command",
        args("chat", "first"),
        "request_conflict",
    )
    .await;
    let check = json!({"session_id":sid,"request_id":"test","target":"ade-test-unit"});
    call(&c, "check_start", check).await;
    assert_eq!(finish(&c, &sid, "test").await["status"], "succeeded");
    rejected(
        &c,
        "exec_command",
        args("test", "ade-test-unit"),
        "request_conflict",
    )
    .await;
    call(
        &c,
        "exec_command",
        args("clean", "test ! -f \"$HOME/tmpfile\" && printf clean"),
    )
    .await;
    assert_eq!(finish(&c, &sid, "clean").await["answer"], "clean");
    let history = call(
        &c,
        "session_history",
        json!({"session_ids":[sid],"include_answers":true}),
    )
    .await;
    for turn in history["turns"].as_array().unwrap().iter().take(3) {
        assert!(turn.get("answer").is_none() && turn.get("unverified").is_none());
    }
    start(&c, &sid, "next", "second").await;
    assert_eq!(finish(&c, &sid, "next").await["answer"], "first -> second");
    assert_eq!(host.launches(), 2);
}

#[cfg(target_os = "linux")]
#[tokio::test]
#[ignore = "requires Linux namespaces and Bubblewrap, run scripts/test-linux-checks.sh"]
async fn isolated_command_owns_the_slot_and_supports_cancel_after_handoff() {
    let mut host = prepared(30);
    let c = host.client(false).await;
    let sid = open(&c, "s").await;
    let args = |r: &str, cmd: &str| json!({"session_id":sid,"request_id":r,"cmd":cmd});
    let slow = args("slow", "sleep 90");
    let first = call(&c, "exec_command", slow.clone()).await;
    let tid = &first["turn_id"];
    let current = json!({"session_id":sid,"request_id":"slow","view":"status","wait_ms":200});
    assert_eq!(call(&c, "turn_read", current).await["status"], "running");
    rejected(&c, "exec_command", args("busy", "pwd"), "workspace_busy").await;
    rejected(
        &c,
        "turn_start",
        json!({"session_id":sid,"request_id":"other","prompt":"wait"}),
        "workspace_busy",
    )
    .await;
    rejected(
        &c,
        "turn_followup",
        json!({"session_id":sid,"turn_id":tid,"request_id":"q","action":"queue","prompt":"later"}),
        "followup_not_supported",
    )
    .await;
    host.token = Uuid::new_v4().to_string();
    host.issue(2, now() + 90);
    host.start();
    let c = host.client(true).await;
    assert_eq!(&call(&c, "exec_command", slow).await["turn_id"], tid);
    call(&c, "turn_cancel", json!({"session_id":sid,"turn_id":tid})).await;
    assert_eq!(finish(&c, &sid, "slow").await["status"], "cancelled");
    assert!(!host.work("launches").exists());
}

#[cfg(target_os = "linux")]
#[tokio::test]
#[ignore = "requires Linux namespaces and Bubblewrap, run scripts/test-linux-checks.sh"]
async fn isolated_command_bounds_and_filters_output_and_enforces_the_deadline() {
    let host = prepared(3);
    let c = host.client(false).await;
    let sid = open(&c, "limits").await;
    let args = |r: &str, cmd: &str| json!({"session_id":sid,"request_id":r,"cmd":cmd});
    for (r, cmd, error, code) in [
        (
            "sensitive",
            "printf 'MODEL_CANARY' >&2; exit 9",
            "sensitive_output_withheld",
            Some(9),
        ),
        ("bytes", r"printf '\377'", "command_output_failed", Some(0)),
        (
            "bad-exit",
            r"printf '\377'; exit 3",
            "command_output_failed",
            Some(3),
        ),
        (
            "limit",
            "while :; do printf 'too much output'; done",
            "command_output_limit",
            None,
        ),
        ("timeout", "sleep 30", "time_limit", None),
    ] {
        call(&c, "exec_command", args(r, cmd)).await;
        let result = finish(&c, &sid, r).await;
        assert_eq!(result["error"], error, "{result}");
        assert_eq!(result["exit_code"], json!(code), "{result}");
        assert_eq!(receipt(&host, &result)["cli_exit_code"], json!(code));
        assert!(result.get("answer").is_none());
        assert!(result["command"]["output_sha256"].is_null());
    }
    assert!(!host.work("launches").exists());
}

#[test]
fn unusable_command_policy_never_falls_back_to_a_host_shell() {
    let mut h = Host::new();
    h.stop();
    let mut cfg: Value = serde_json::from_slice(&fs::read(h.config()).unwrap()).unwrap();
    cfg["commands"] = json!({"root":h.root.path().join("work"),"timeout_seconds":30});
    private(&h.config(), &cfg);
    let out = Command::new(BIN)
        .args(["check", "--config"])
        .arg(h.config())
        .output()
        .unwrap();
    assert!(!out.status.success());
    let error = String::from_utf8_lossy(&out.stderr);
    let expected = if cfg!(target_os = "linux") {
        "overlapping_directories"
    } else {
        "command_isolation_unavailable"
    };
    assert!(error.contains(expected), "{error}");
    assert!(!h.work("launches").exists());
}

#[cfg(target_os = "linux")]
#[tokio::test]
#[ignore = "requires Linux namespaces and Bubblewrap, run scripts/test-linux-checks.sh"]
async fn isolated_command_preserves_shell_diagnostics_and_screens_private_paths() {
    let h = prepared(10);
    let c = h.client(false).await;
    let sid = open(&c, "errors").await;
    for (key, cmd) in [
        ("missing", "ade-no-such-program"),
        ("private", "printf '/tmp/private-input' >&2; exit 1"),
    ] {
        call(
            &c,
            "exec_command",
            json!({"session_id":sid,"request_id":key,"cmd":cmd}),
        )
        .await;
        let r = finish(&c, &sid, key).await;
        if key == "missing" {
            assert_eq!(r["error"], "command_failed", "{r}");
            assert_eq!(r["exit_code"], 127);
            assert!(
                r["answer"]
                    .as_str()
                    .unwrap()
                    .contains("ade-no-such-program")
            );
        } else {
            assert_eq!(r["error"], "sensitive_output_withheld");
            assert!(r.get("answer").is_none());
        }
    }
}
