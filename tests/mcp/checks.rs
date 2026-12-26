use super::*;

#[tokio::test]
async fn general_shell_and_unconfigured_checks_are_unavailable() {
    let host = Host::new();
    let c = host.client(false).await;
    let sid = open(&c, "s").await;
    let args = json!({"session_id":sid,"request_id":"one","target":"ade-test-unit"});
    rejected(&c, "check_start", args.clone(), "checks_disabled").await;
    for extra in ["args", "command", "cwd", "env", "path", "timeout_seconds"] {
        let mut arg = args.clone();
        arg[extra] = json!("x");
        rejected(&c, "check_start", arg, "invalid_arguments").await;
    }
    assert!(!host.work("launches").exists());
}

#[cfg(target_os = "linux")]
#[tokio::test]
#[ignore = "requires unprivileged user namespaces, run scripts/test-linux-checks.sh"]
async fn isolated_check_failure_edit_pass_replay_revocation_cancel_and_timeout() {
    let root = std::env::var("ADE_TEST_CHECK_ROOT").unwrap();
    let mut host = Host::configured(|cfg| {
        cfg["tools"] = json!("edit");
        cfg["evidence_files"] = json!(["demo.txt"]);
        cfg["checks"] = json!({"root":root,"targets":["ade-test-unit","ade-test-wait","ade-test-log"],"timeout_seconds":3});
        let path = Path::new(cfg["state_dir"].as_str().unwrap()).join("model.json");
        private(&path, &json!({"ANTHROPIC_API_KEY":"MODEL_CANARY"}));
        cfg["model_env_file"] = json!(&path);
    });
    fs::write(host.work("demo.txt"), "before\n").unwrap();
    let c = host.client(false).await;
    let sid = open(&c, "isolation").await;
    let args = |request: &str, target: &str| json!({"session_id":sid,"request_id":request,"target":target});
    rejected(
        &c,
        "check_start",
        args("one", "ade-test-other"),
        "unknown_target",
    )
    .await;
    call(&c, "check_start", args("one", "ade-test-unit")).await;
    let first = finish(&c, &sid, "one").await;
    assert_eq!(first["error"], "test_failed", "{first}");
    assert_eq!(first["check"]["snapshot_sha256"], snapshot(&host));
    assert_eq!(first["exit_code"], 1);
    rejected(
        &c,
        "turn_start",
        json!({"session_id":sid,"request_id":"one","prompt":"ade-test-unit"}),
        "request_conflict",
    )
    .await;
    start(&c, &sid, "fix", "fix-check").await;
    assert_eq!(finish(&c, &sid, "fix").await["status"], "succeeded");
    call(&c, "check_start", args("two", "ade-test-unit")).await;
    let second = finish(&c, &sid, "two").await;
    assert_eq!(second["status"], "succeeded", "{second}");
    assert_ne!(
        first["check"]["snapshot_sha256"],
        second["check"]["snapshot_sha256"]
    );
    let dir = host.root.path().join("log");
    assert!(
        export(&host, second["turn_id"].as_str().unwrap(), &dir)
            .status
            .success()
    );
    assert!(
        fs::read_to_string(dir.join("tests.jsonl"))
            .unwrap()
            .contains("isolated check")
    );
    call(&c, "check_start", args("redact", "ade-test-log")).await;
    let redacted = finish(&c, &sid, "redact").await;
    assert_eq!(receipt(&host, &redacted)["evidence_withheld"], true);
    let original = call(&c, "check_start", args("slow", "ade-test-wait")).await;
    for _ in 0..40 {
        let row = call(
            &c,
            "turn_read",
            json!({"session_id":sid,"request_id":"slow"}),
        )
        .await;
        if row["status"] == "running" && row["check"]["snapshot_sha256"].is_string() {
            break;
        }
        sleep(Duration::from_millis(50)).await;
    }
    let old = host.token.clone();
    host.token = Uuid::new_v4().to_string();
    host.issue(2, now() + 60);
    host.start();
    assert_eq!(post(&host.url, &old).send().await.unwrap().status(), 401);
    let c = host.client(true).await;
    let replay = call(&c, "check_start", args("slow", "ade-test-wait")).await;
    assert_eq!(original["turn_id"], replay["turn_id"]);
    assert_eq!(replay["status"], "running");
    call(
        &c,
        "turn_cancel",
        json!({"session_id":sid,"turn_id":original["turn_id"]}),
    )
    .await;
    let cancelled = finish(&c, &sid, "slow").await;
    assert_eq!(cancelled["status"], "cancelled", "{cancelled}");
    call(&c, "check_start", args("timeout", "ade-test-wait")).await;
    assert_eq!(finish(&c, &sid, "timeout").await["error"], "time_limit");
    start(&c, &sid, "after", "next").await;
    assert_eq!(
        finish(&c, &sid, "after").await["answer"],
        "fix-check -> next"
    );
    assert_eq!(host.launches(), 2);
}
