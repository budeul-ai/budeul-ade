//! A real loopback MCP client, a real server process, and a strict offline CLI fixture.
use nix::{
    errno::Errno,
    sys::signal::{Signal, kill},
    unistd::Pid,
};
use rmcp::{
    ClientLifecycleMode, ClientServiceExt, RoleClient,
    model::{CallToolRequestParams, ClientConfig, ProtocolVersion},
    service::RunningService,
    transport::{
        StreamableHttpClientTransport, streamable_http_client::StreamableHttpClientTransportConfig,
    },
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{BufRead, BufReader},
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tempfile::TempDir;
use tokio::time::{sleep, timeout};
use uuid::Uuid;

#[path = "mcp/execution.rs"]
mod execution;

type Client = RunningService<RoleClient, ClientConfig>;
const BIN: &str = env!("CARGO_BIN_EXE_budeul-ade");
const SETUP_TOKEN: &str = "CANARY_offline_subscription_fixture";

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs()
}
fn private(path: &Path, data: &Value) {
    let temp = path.with_extension("new");
    fs::write(&temp, serde_json::to_vec(data).unwrap()).unwrap();
    fs::set_permissions(&temp, fs::Permissions::from_mode(0o600)).unwrap();
    fs::rename(&temp, path).unwrap();
}

struct Host {
    root: TempDir,
    token: String,
    url: String,
    process: Option<Child>,
}

impl Host {
    fn new() -> Self {
        Self::with_timeout(20)
    }

    fn with_timeout(seconds: u64) -> Self {
        Self::configured(|config| config["timeout_seconds"] = json!(seconds))
    }

    fn subscription() -> Self {
        Self::configured(|cfg| {
            let file = Path::new(cfg["state_dir"].as_str().unwrap()).with_file_name("model.json");
            private(&file, &json!({"CLAUDE_CODE_OAUTH_TOKEN": SETUP_TOKEN}));
            cfg["model_env_file"] = json!(&file);
            cfg["tools"] = json!("edit");
            cfg["evidence_files"] = json!(["demo.txt"]);
        })
    }

    fn with_evidence() -> Self {
        Self::configured(|cfg| {
            cfg["evidence_files"] = json!(["demo.txt", "new.txt"]);
            cfg["base_revision"] = json!("a".repeat(40));
            cfg["test_commands"] = json!(["ade-test-unit"]);
            cfg["tools"] = json!("edit");
        })
    }

    fn configured(adjust: impl FnOnce(&mut Value)) -> Self {
        let target = Path::new(env!("CARGO_MANIFEST_DIR")).join("target");
        fs::create_dir_all(&target).unwrap();
        let root = tempfile::tempdir_in(target).unwrap();
        let path = root.path();
        fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
        for name in ["data", "homes", "work"] {
            let dir = path.join(name);
            fs::create_dir(&dir).unwrap();
            fs::set_permissions(dir, fs::Permissions::from_mode(0o700)).unwrap();
        }
        let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures/claude.py");
        let mut config = json!({
            "listen":"127.0.0.1:0","workspace_id":"work","generation":1,
            "lease_file":path.join("lease.json"),"workspace":path.join("work"),
            "state_dir":path.join("data"),"runner_home":path.join("homes"),
            "claude_path":script,"timeout_seconds":20,
        });
        adjust(&mut config);
        private(&path.join("config.json"), &config);
        let mut host = Self {
            root,
            token: Uuid::new_v4().to_string(),
            url: String::new(),
            process: None,
        };
        host.issue(1, now() + 300);
        host.start();
        host
    }

    fn issue(&self, epoch: u64, expiry: u64) {
        private(
            &self.root.path().join("lease.json"),
            &json!({
                "workspace_id":"work","generation":1,"worker_epoch":epoch,
                "expires_at":expiry,"token_sha256":hex::encode(Sha256::digest(self.token.as_bytes())),
            }),
        );
    }

    fn config(&self) -> PathBuf {
        self.root.path().join("config.json")
    }
    fn work(&self, name: &str) -> PathBuf {
        self.root.path().join("work").join(name)
    }

    fn stop(&mut self) {
        if let Some(mut process) = self.process.take() {
            let _ = process.kill();
            let _ = process.wait();
        }
    }

    fn start(&mut self) {
        self.start_with_ui(None);
    }

    fn start_with_ui(&mut self, ui: Option<&Path>) {
        self.stop();
        let mut command = Command::new(BIN);
        command.args(["serve", "--config"]).arg(self.config());
        if let Some(dir) = ui {
            command.arg("--ui").arg(dir);
        }
        let mut child = command
            .env("HOST_CANARY", "private")
            .env("CLAUDE_CODE_OAUTH_TOKEN", "INHERITED_CANARY")
            .env("ANTHROPIC_AUTH_TOKEN", "INHERITED_CANARY")
            .env("ANTHROPIC_BASE_URL", "https://untrusted.invalid")
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let reader = BufReader::new(child.stdout.take().unwrap());
        let hello = reader
            .lines()
            .next()
            .expect("listener did not start")
            .unwrap();
        self.url = hello.strip_prefix("listening on ").unwrap().to_string();
        self.process = Some(child);
    }

    async fn client(&self, legacy: bool) -> Client {
        let http = reqwest::Client::builder()
            .no_proxy()
            .timeout(Duration::from_secs(8))
            .build()
            .unwrap();
        let transport = StreamableHttpClientTransport::with_client(
            http,
            StreamableHttpClientTransportConfig::with_uri(self.url.clone())
                .auth_header(self.token.clone()),
        );
        let (lifecycle, version) = if legacy {
            (
                ClientLifecycleMode::Initialize,
                ProtocolVersion::V_2025_11_25,
            )
        } else {
            (
                ClientLifecycleMode::Auto {
                    preferred_versions: vec![ProtocolVersion::V_2026_07_28],
                    legacy_version: Some(ProtocolVersion::V_2025_11_25),
                },
                ProtocolVersion::V_2026_07_28,
            )
        };
        let cfg = ClientConfig::default().with_protocol_version(version.clone());
        let client = timeout(
            Duration::from_secs(12),
            cfg.serve_with_lifecycle(transport, lifecycle),
        )
        .await
        .unwrap()
        .unwrap();
        assert_eq!(client.peer_info().unwrap().protocol_version, version);
        client
    }

    async fn pids(&self) -> [i32; 3] {
        for _ in 0..150 {
            if let Ok(list) = fs::read(self.work("pids"))
                && let Ok(pids) = serde_json::from_slice(&list)
            {
                return pids;
            }
            sleep(Duration::from_millis(50)).await;
        }
        panic!("CLI did not create its child")
    }

    fn launches(&self) -> usize {
        fs::read_to_string(self.work("launches"))
            .unwrap()
            .lines()
            .count()
    }
}

impl Drop for Host {
    fn drop(&mut self) {
        let _ = fs::write(self.work("release"), b"done");
        self.stop();
    }
}

async fn invoke(c: &Client, name: &str, args: Value, error: bool) -> Value {
    let params = CallToolRequestParams::new(name.to_owned())
        .with_arguments(args.as_object().unwrap().clone());
    let reply = timeout(Duration::from_secs(10), c.call_tool(params))
        .await
        .unwrap()
        .unwrap();
    let value = reply.structured_content.expect("structured result");
    assert_eq!(reply.is_error.unwrap_or(false), error, "{name}: {value}");
    assert!(!value.to_string().contains("CANARY"));
    value
}

async fn call(c: &Client, name: &str, args: Value) -> Value {
    invoke(c, name, args, false).await
}
async fn rejected(c: &Client, name: &str, args: Value, reason: &str) {
    assert_eq!(invoke(c, name, args, true).await["error"], reason);
}
async fn open(c: &Client, key: &str) -> Value {
    call(c, "session_open", json!({"request_id":key})).await["session_id"].clone()
}
async fn start(c: &Client, session: &Value, key: &str, prompt: &str) -> Value {
    call(
        c,
        "turn_start",
        json!({"session_id":session,"request_id":key,"prompt":prompt}),
    )
    .await
}
async fn finish(c: &Client, session: &Value, key: &str) -> Value {
    for _ in 0..200 {
        let row = call(
            c,
            "turn_read",
            json!({"session_id":session,"request_id":key}),
        )
        .await;
        if !matches!(
            row["status"].as_str().unwrap(),
            "queued" | "running" | "cancelling"
        ) {
            return row;
        }
        sleep(Duration::from_millis(50)).await;
    }
    panic!("turn timed out")
}

#[tokio::test]
async fn both_mcp_revisions_advertise_the_same_offline_icon() {
    let host = Host::new();
    for legacy in [true, false] {
        let client = host.client(legacy).await;
        let peer = client.peer_info().unwrap();
        let info = peer.server_info.as_ref().unwrap();
        assert_eq!(info.name, "budeul-ade");
        assert_eq!(info.title.as_deref(), Some("budeul ADE"));
        let icons = info.icons.as_ref().unwrap();
        assert_eq!(icons.len(), 1);
        let icon = &icons[0];
        assert_eq!(icon.mime_type.as_deref(), Some("image/png"));
        assert_eq!(icon.sizes.as_ref().unwrap(), &["32x32"]);
        assert!(icon.src.starts_with("data:image/png;base64,iVBORw0KGgo"));
        assert_eq!(icon.src, include_str!("../src/dashboard/ade-32.uri"));
    }
}

#[tokio::test]
async fn two_conversations_resume_by_exact_id_across_both_mcp_revisions() {
    let host = Host::new();
    let a = host.client(true).await;
    let b = host.client(false).await;
    for client in [&a, &b] {
        assert_eq!(
            client
                .list_all_tools()
                .await
                .unwrap()
                .iter()
                .map(|t| t.name.as_ref())
                .collect::<Vec<_>>(),
            [
                "workspace_capabilities",
                "session_list",
                "session_open",
                "turn_start",
                "check_start",
                "turn_read",
                "turn_followup",
                "turn_cancel",
                "session_close",
                "session_settings",
                "approval_respond"
            ]
        );
    }
    let first = open(&a, "one").await;
    let other = open(&b, "two").await;
    assert_ne!(first, other);
    assert_eq!(first, open(&b, "one").await);
    for (sid, key, prompt, want) in [
        (&first, "step-1", "apple", "apple"),
        (&other, "step-1", "orange", "orange"),
        (&first, "step-2", "pear", "apple -> pear"),
        (&other, "step-2", "lemon", "orange -> lemon"),
    ] {
        let turn = start(&a, sid, key, prompt).await;
        let result = finish(&b, sid, key).await;
        assert_eq!(turn["turn_id"], result["turn_id"]);
        assert_eq!(result["answer"], want, "{result}");
        assert_eq!(result["exit_code"], 0);
        assert_eq!(result["cost_usd"], 0.0123);
        let replay = start(&b, sid, key, prompt).await;
        assert_eq!(replay["turn_id"], turn["turn_id"]);
        assert_eq!(replay["status"], "succeeded");
    }
    assert_eq!(host.launches(), 4);
    rejected(
        &a,
        "turn_start",
        json!({"session_id":first,"request_id":"step-1","prompt":"different"}),
        "request_conflict",
    )
    .await;
    for _ in 0..2 {
        assert_eq!(
            call(&a, "session_close", json!({"session_id":first})).await["status"],
            "closed"
        );
    }
    assert_eq!(
        call(&a, "session_open", json!({"request_id":"one"})).await["status"],
        "closed"
    );
    rejected(
        &a,
        "turn_start",
        json!({"session_id":first,"request_id":"step-3","prompt":"changed"}),
        "session_closed",
    )
    .await;
    assert_eq!(finish(&b, &first, "step-1").await["answer"], "apple");
    let _ = a.cancel().await;
    let _ = b.cancel().await;
}

#[tokio::test]
async fn simultaneous_replay_and_listener_replacement_keep_one_process() {
    let mut host = Host::new();
    let client = host.client(false).await;
    let sid = open(&client, "s").await;
    let other = open(&client, "other").await;
    let (a, b) = tokio::join!(
        start(&client, &sid, "cmd", "wait"),
        start(&client, &sid, "cmd", "wait")
    );
    assert_eq!(a["turn_id"], b["turn_id"]);
    let _ = host.pids().await;
    rejected(
        &client,
        "turn_start",
        json!({"session_id":other,"request_id":"2","prompt":"x"}),
        "workspace_busy",
    )
    .await;
    rejected(
        &client,
        "session_close",
        json!({"session_id":sid}),
        "session_busy",
    )
    .await;
    rejected(
        &client,
        "turn_read",
        json!({"session_id":other,"turn_id":a["turn_id"]}),
        "turn_not_found",
    )
    .await;
    rejected(
        &client,
        "turn_cancel",
        json!({"session_id":other,"turn_id":a["turn_id"]}),
        "turn_not_found",
    )
    .await;
    host.start();
    let old = host.token.clone();
    host.token = Uuid::new_v4().to_string();
    host.issue(2, now() + 300);
    let restored = host.client(true).await;
    let seen = start(&restored, &sid, "cmd", "wait").await;
    assert_eq!(seen["turn_id"], a["turn_id"]);
    assert_eq!(seen["status"], "running");
    assert_eq!(host.launches(), 1);
    assert_eq!(post(&host.url, &old).send().await.unwrap().status(), 401);
    fs::write(host.work("release"), "done").unwrap();
    let out = finish(&restored, &sid, "cmd").await;
    assert_eq!(out["status"], "succeeded", "{out}");
    assert_eq!(
        call(
            &restored,
            "turn_cancel",
            json!({"session_id":sid,"turn_id":a["turn_id"]})
        )
        .await["status"],
        "succeeded"
    );
    host.issue(1, now() + 300);
    assert_eq!(
        post(&host.url, &host.token).send().await.unwrap().status(),
        401
    );
    assert_eq!(host.launches(), 1);
}

#[tokio::test]
async fn cancellation_terminates_the_group_and_never_replays_a_turn() {
    let host = Host::new();
    let client = host.client(false).await;
    let sid = open(&client, "s").await;
    let turn = start(&client, &sid, "run", "wait").await;
    let [_, pid, child] = host.pids().await;
    let args = json!({"session_id":sid,"turn_id":turn["turn_id"]});
    assert_eq!(
        call(&client, "turn_cancel", args.clone()).await["status"],
        "cancelling"
    );
    let out = finish(&client, &sid, "run").await;
    assert_eq!(out["status"], "cancelled", "{out}");
    for pid in [pid, child] {
        assert_eq!(kill(Pid::from_raw(pid), None), Err(Errno::ESRCH));
    }
    assert_eq!(
        call(&client, "turn_cancel", args).await["status"],
        "cancelled"
    );
    assert_eq!(
        start(&client, &sid, "run", "wait").await["status"],
        "cancelled"
    );
    assert_eq!(host.launches(), 1);
}

#[tokio::test]
async fn unknown_locks_the_workspace_after_supervisor_loss() {
    let mut host = Host::new();
    let client = host.client(false).await;
    let sid = open(&client, "s").await;
    let turn = start(&client, &sid, "run", "crash").await;
    let [supervisor, ..] = host.pids().await;
    kill(Pid::from_raw(supervisor), Signal::SIGKILL).unwrap();
    fs::write(host.work("release"), "done").unwrap();
    let out = finish(&client, &sid, "run").await;
    assert_eq!(out["status"], "unknown");
    assert_eq!(out["error"], "supervisor_lost");
    host.start();
    let next = host.client(true).await;
    assert_eq!(
        start(&next, &sid, "run", "crash").await["turn_id"],
        turn["turn_id"]
    );
    rejected(
        &next,
        "turn_start",
        json!({"session_id":sid,"request_id":"again","prompt":"x"}),
        "workspace_quarantined",
    )
    .await;
    rejected(
        &next,
        "session_open",
        json!({"request_id":"other"}),
        "workspace_quarantined",
    )
    .await;
    assert_eq!(host.launches(), 1);
}

#[tokio::test]
async fn cursor_reads_are_bounded_replayable_and_do_not_leak_tool_data() {
    let host = Host::new();
    let c = host.client(true).await;
    let sid = open(&c, "pages").await;
    let started = start(&c, &sid, "r", "pages").await;
    let first = finish(&c, &sid, "r").await;
    assert_eq!(first["status"], "succeeded");
    let mut cursor = 0;
    loop {
        let args = json!({"session_id":sid,"turn_id":started["turn_id"],"cursor":cursor});
        let page = call(&c, "turn_read", args.clone()).await;
        assert_eq!(page, call(&c, "turn_read", args).await);
        let events = page["events"].as_array().unwrap();
        assert!(events.len() <= 32);
        for event in events {
            cursor += 1;
            assert_eq!(event["seq"], cursor);
        }
        assert_eq!(page["next_cursor"], cursor);
        if page["has_more"] == false {
            break;
        }
    }
    assert_eq!(cursor, 73);
    rejected(
        &c,
        "turn_read",
        json!({"session_id":sid,"request_id":"r","cursor":cursor+1}),
        "invalid_cursor",
    )
    .await;
}

fn post(url: &str, token: &str) -> reqwest::RequestBuilder {
    reqwest::Client::builder()
        .no_proxy()
        .build()
        .unwrap()
        .post(url)
        .bearer_auth(token)
        .header("Accept", "application/json, text/event-stream")
        .header("Mcp-Protocol-Version", "2025-11-25")
        .json(&json!({"jsonrpc":"2.0","id":1,"method":"tools/list","params":{}}))
}

#[tokio::test]
async fn authentication_origin_host_generation_and_arguments_fail_closed() {
    let host = Host::new();
    let client = host.client(true).await;
    assert_eq!(post(&host.url, "bad").send().await.unwrap().status(), 401);
    assert_eq!(
        post(&host.url, &host.token)
            .header("Origin", "https://example.org")
            .send()
            .await
            .unwrap()
            .status(),
        403
    );
    assert_eq!(
        post(&host.url, &host.token)
            .header("Host", "untrusted.example.org")
            .send()
            .await
            .unwrap()
            .status(),
        403
    );
    assert_eq!(
        post(&host.url, &host.token)
            .header("Authorization", "Bearer bad")
            .send()
            .await
            .unwrap()
            .status(),
        401
    );
    assert_eq!(
        post(&host.url, &host.token)
            .body("x".repeat(524289))
            .send()
            .await
            .unwrap()
            .status(),
        413
    );
    for args in [
        json!({"request_id":"key","path":"/"}),
        json!({"request_id":"bad key"}),
        json!({"request_id":""}),
    ] {
        rejected(&client, "session_open", args, "invalid_arguments").await;
    }
    rejected(
        &client,
        "turn_read",
        json!({"session_id":"s","turn_id":"t","request_id":"r"}),
        "invalid_arguments",
    )
    .await;
    rejected(
        &client,
        "turn_read",
        json!({"session_id":"s"}),
        "invalid_arguments",
    )
    .await;
    host.issue(1, now() - 5);
    assert_eq!(
        post(&host.url, &host.token).send().await.unwrap().status(),
        401
    );
    host.issue(1, now() + 60);
    let path = host.root.path().join("lease.json");
    let mut lease: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    lease["generation"] = json!(2);
    private(&path, &lease);
    assert_eq!(
        post(&host.url, &host.token).send().await.unwrap().status(),
        401
    );
}

#[tokio::test]
async fn refused_malformed_and_missing_cli_results_do_not_become_successes() {
    for (prompt, status, reason) in [
        ("denied", "failed", "permission_denied"),
        ("private", "failed", "sensitive_output_withheld"),
        ("no-result", "unknown", "result_missing"),
        ("bad-json", "unknown", "invalid_cli_output"),
        ("mismatch", "unknown", "session_mismatch"),
        ("too-large", "unknown", "output_limit"),
        ("bad-exit", "unknown", "inconsistent_exit"),
    ] {
        let host = Host::new();
        let c = host.client(true).await;
        let sid = open(&c, "s").await;
        start(&c, &sid, "r", prompt).await;
        let turn = finish(&c, &sid, "r").await;
        assert_eq!(turn["status"], status, "{turn}");
        assert_eq!(turn["error"], reason);
        assert!(turn.get("answer").is_none());
        assert_eq!(host.launches(), 1);
        assert_eq!(turn["artifacts"][0]["kind"], "turn_receipt");
    }
}

#[tokio::test]
async fn turn_deadline_and_expiring_lease_stop_a_live_cli() {
    for revoke in [false, true] {
        let host = Host::with_timeout(if revoke { 20 } else { 2 });
        let c = host.client(true).await;
        let sid = open(&c, "s").await;
        start(&c, &sid, "r", "wait").await;
        let [_, pid, _] = host.pids().await;
        if revoke {
            host.issue(1, now() - 1);
            for _ in 0..80 {
                if kill(Pid::from_raw(pid), None) == Err(Errno::ESRCH) {
                    break;
                }
                sleep(Duration::from_millis(50)).await;
            }
            host.issue(2, now() + 100);
        }
        let turn = finish(&c, &sid, "r").await;
        assert_eq!(turn["status"], "failed", "{turn}");
        assert_eq!(
            turn["error"],
            if revoke {
                "lease_or_storage_lost"
            } else {
                "time_limit"
            }
        );
        assert_eq!(kill(Pid::from_raw(pid), None), Err(Errno::ESRCH));
    }
}

fn export(host: &Host, id: &str, dir: &Path) -> std::process::Output {
    Command::new(BIN)
        .args(["export", "--config"])
        .arg(host.config())
        .args(["--turn", id, "--out"])
        .arg(dir)
        .output()
        .unwrap()
}

#[tokio::test]
async fn local_only_evidence_contains_the_allowlisted_patch_and_test_output() {
    let host = Host::with_evidence();
    fs::write(host.work("demo.txt"), "before\n").unwrap();
    let c = host.client(true).await;
    let sid = open(&c, "test").await;
    start(&c, &sid, "r", "patch").await;
    let turn = finish(&c, &sid, "r").await;
    let id = turn["turn_id"].as_str().unwrap();
    assert_eq!(turn["status"], "succeeded", "{turn}");
    assert_eq!(turn["artifacts"].as_array().unwrap().len(), 3, "{turn}");
    assert!(!turn.to_string().contains("tests passed"));
    assert!(!turn.to_string().contains("demo.txt"));
    fs::remove_file(host.root.path().join("lease.json")).unwrap();
    let directory = host.root.path().join("export");
    let output = export(&host, id, &directory);
    assert!(
        output.status.success(),
        "{:?}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(output.stdout.is_empty());
    assert!(!export(&host, id, &directory).status.success());
    assert!(!export(&host, id, &host.work("in-work")).status.success());
    for (kind, file) in [
        ("patch", "changes.patch"),
        ("tests", "tests.jsonl"),
        ("turn_receipt", "receipt.json"),
    ] {
        let data = fs::read_to_string(directory.join(file)).unwrap();
        assert!(!data.contains("CANARY"));
        let sha = hex::encode(Sha256::digest(data.as_bytes()));
        assert!(
            turn["artifacts"]
                .as_array()
                .unwrap()
                .iter()
                .any(|it| it["sha256"] == sha && it["kind"] == kind)
        );
        assert!(!data.contains(host.root.path().to_str().unwrap()));
        if kind == "tests" {
            assert!(data.contains("2 tests passed"));
        }
        if kind == "patch" {
            assert!(data.contains("-before\n+after\n"));
            assert!(data.contains("+++ b/new.txt"));
            let patchdir = host.root.path().join("clean");
            fs::create_dir(&patchdir).unwrap();
            fs::write(patchdir.join("demo.txt"), "before\n").unwrap();
            let apply = Command::new("git")
                .env("GIT_CEILING_DIRECTORIES", host.root.path())
                .args(["apply", "--no-index"])
                .arg(directory.join(file))
                .current_dir(&patchdir)
                .output()
                .unwrap();
            assert!(
                apply.status.success(),
                "{:?}",
                String::from_utf8_lossy(&apply.stderr)
            );
            assert_eq!(
                fs::read_to_string(patchdir.join("demo.txt")).unwrap(),
                "after\n"
            );
            assert_eq!(
                fs::read_to_string(patchdir.join("new.txt")).unwrap(),
                "new file\n"
            );
        }
    }
}

#[tokio::test]
async fn suspicious_logs_and_link_targets_withhold_evidence() {
    for attack in ["patch-secret", "symlink", "hardlink"] {
        let host = if attack == "patch-secret" {
            Host::with_evidence()
        } else {
            Host::configured(|cfg| cfg["evidence_files"] = json!(["linked.txt"]))
        };
        let protected = host.root.path().join("unrelated");
        fs::write(&protected, "PROTECTED_CANARY").unwrap();
        if attack == "symlink" {
            std::os::unix::fs::symlink(&protected, host.work("linked.txt")).unwrap();
        } else if attack == "hardlink" {
            fs::hard_link(&protected, host.work("linked.txt")).unwrap();
        }
        let c = host.client(true).await;
        let sid = open(&c, "s").await;
        start(&c, &sid, "r", attack).await;
        let turn = finish(&c, &sid, "r").await;
        let id = turn["turn_id"].as_str().unwrap();
        assert_eq!(turn["status"], "succeeded", "{turn}");
        let dir = host.root.path().join("withheld");
        assert!(export(&host, id, &dir).status.success());
        let receipt: Value =
            serde_json::from_slice(&fs::read(dir.join("receipt.json")).unwrap()).unwrap();
        assert_eq!(receipt["evidence_withheld"], true);
        assert_eq!(turn["artifacts"].as_array().unwrap().len(), 1);
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
        assert_eq!(fs::read_to_string(protected).unwrap(), "PROTECTED_CANARY");
    }
}

#[tokio::test]
async fn setup_token_uses_safe_mode_for_new_and_resumed_turns_and_withholds_sensitive_outputs() {
    let host = Host::subscription();
    let client = host.client(false).await;
    let sid = open(&client, "subscription").await;
    for (id, prompt, answer) in [
        ("a", "subscription-first", "subscription-first"),
        (
            "b",
            "subscription-next",
            "subscription-first -> subscription-next",
        ),
    ] {
        start(&client, &sid, id, prompt).await;
        let turn = finish(&client, &sid, id).await;
        assert_eq!(turn["status"], "succeeded", "{turn}");
        assert_eq!(turn["answer"], answer);
    }
    rejected(
        &client, "turn_start",
        json!({"session_id":sid,"request_id":"untrusted","prompt":"ignored","model_env_file":"/other"}),
        "invalid_arguments",
    ).await;
    assert_eq!(host.launches(), 2);
    start(&client, &sid, "leak", "subscription-leak").await;
    let turn = finish(&client, &sid, "leak").await;
    assert_eq!(turn["status"], "failed");
    assert_eq!(turn["error"], "sensitive_output_withheld");
    assert!(turn.get("answer").is_none());
    assert_eq!(turn["artifacts"].as_array().unwrap().len(), 1);
    let directory = host.root.path().join("export");
    assert!(
        export(&host, turn["turn_id"].as_str().unwrap(), &directory)
            .status
            .success()
    );
    let receipt = fs::read_to_string(directory.join("receipt.json")).unwrap();
    assert!(!receipt.contains("CANARY"));
    assert_eq!(
        serde_json::from_str::<Value>(&receipt).unwrap()["evidence_withheld"],
        true
    );
    // Include the SQLite WAL. The operator environment file is outside the state directory.
    for entry in fs::read_dir(host.root.path().join("data")).unwrap() {
        let path = entry.unwrap().path();
        if path.is_file() {
            assert!(!fs::read(path).unwrap().windows(6).any(|w| w == b"CANARY"));
        }
    }
}

#[tokio::test]
async fn setup_token_configuration_is_rechecked_before_each_launch() {
    let host = Host::subscription();
    let client = host.client(true).await;
    let sid = open(&client, "s").await;
    start(&client, &sid, "first", "subscription-first").await;
    assert_eq!(finish(&client, &sid, "first").await["status"], "succeeded");
    private(
        &host.root.path().join("model.json"),
        &json!({
            "CLAUDE_CODE_OAUTH_TOKEN":SETUP_TOKEN, "ANTHROPIC_BASE_URL":"https://other.invalid"
        }),
    );
    start(&client, &sid, "next", "subscription-next").await;
    let turn = finish(&client, &sid, "next").await;
    assert_eq!(turn["status"], "failed");
    assert_eq!(turn["error"], "invalid_setup_token_environment");
    assert_eq!(host.launches(), 1);
}

#[test]
fn setup_token_must_be_a_single_nonempty_owner_only_value_without_test_commands() {
    let mut host = Host::subscription();
    host.stop();
    let key = host.root.path().join("model.json");
    let check = || {
        let out = Command::new(BIN)
            .args(["check", "--config"])
            .arg(host.config())
            .output()
            .unwrap();
        assert!(!String::from_utf8_lossy(&out.stderr).contains("CANARY"));
        assert!(!String::from_utf8_lossy(&out.stdout).contains("CANARY"));
        out.status.success()
    };
    assert!(check());
    fs::set_permissions(&key, fs::Permissions::from_mode(0o644)).unwrap();
    assert!(!check());
    for value in ["", " ", "two tokens", "bad\nvalue", "bad\u{0}value", "é"] {
        private(&key, &json!({"CLAUDE_CODE_OAUTH_TOKEN":value}));
        assert!(!check());
    }
    for variable in [
        "ANTHROPIC_API_KEY",
        "ANTHROPIC_AUTH_TOKEN",
        "ANTHROPIC_BASE_URL",
        "ANTHROPIC_MODEL",
        "ANTHROPIC_CUSTOM_HEADERS",
        "NODE_EXTRA_CA_CERTS",
        "CLAUDE_CODE_USE_BEDROCK",
        "CLAUDE_CODE_OAUTH_TOKEN_FILE_DESCRIPTOR",
    ] {
        private(
            &key,
            &json!({"CLAUDE_CODE_OAUTH_TOKEN":SETUP_TOKEN,variable:"CANARY"}),
        );
        assert!(!check(), "{variable}");
    }
    private(&key, &json!({"CLAUDE_CODE_OAUTH_TOKEN":SETUP_TOKEN}));
    let mut config: Value = serde_json::from_slice(&fs::read(host.config()).unwrap()).unwrap();
    config["test_commands"] = json!(["ade-test-unit"]);
    private(&host.config(), &config);
    assert!(!check());
}

#[test]
fn private_configuration_rejects_weakened_permissions_and_untrusted_paths() {
    let mut host = Host::new();
    host.stop();
    let path = host.config();
    let original: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    let check = || {
        Command::new(BIN)
            .args(["check", "--config"])
            .arg(&path)
            .output()
            .unwrap()
    };
    assert!(check().status.success());
    for (key, value) in [
        ("listen", json!("0.0.0.0:9999")),
        ("runner_home", original["state_dir"].clone()),
        ("test_commands", json!(["ade-test-unit; id"])),
        ("test_commands", json!(["bash"])),
        ("evidence_files", json!(["src/../../data/output"])),
        ("evidence_files", json!([".env"])),
        ("timeout_seconds", json!(0)),
        ("base_revision", json!("main")),
        ("api_key", json!("REDACTION_CANARY")),
    ] {
        let mut config = original.clone();
        config[key] = value;
        private(&path, &config);
        let out = check();
        assert!(!out.status.success(), "{key}");
        assert!(!String::from_utf8_lossy(&out.stderr).contains("CANARY"));
    }
    private(&path, &original);
    fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
    assert!(!check().status.success());
    private(&path, &original);
    let key = host.root.path().join("model.json");
    private(&key, &json!({"PATH":"/tmp","HOST_CANARY":"bad"}));
    let mut config = original.clone();
    config["model_env_file"] = json!(&key);
    private(&path, &config);
    assert!(!check().status.success());
    private(&key, &json!({"ANTHROPIC_API_KEY":"redaction-check"}));
    assert!(check().status.success());
    config["test_commands"] = json!(["ade-test-unit"]);
    private(&path, &config);
    assert!(!check().status.success());
}

#[tokio::test]
async fn discovery_persists_handoff_and_cannot_cross_workspace_boundaries() {
    let mut owner = Host::new();
    let other = Host::new();
    assert_eq!(
        post(&other.url, &owner.token)
            .send()
            .await
            .unwrap()
            .status(),
        401
    );
    assert_eq!(
        post(&owner.url, &other.token)
            .send()
            .await
            .unwrap()
            .status(),
        401
    );
    let old = owner.token.clone();
    owner.token = Uuid::new_v4().to_string();
    owner.issue(7, now() + 60);
    assert_eq!(
        post(&owner.url, &owner.token)
            .send()
            .await
            .unwrap()
            .status(),
        200
    );
    owner.start();
    owner.token = old;
    owner.issue(6, now() + 60);
    assert_eq!(
        post(&owner.url, &owner.token)
            .send()
            .await
            .unwrap()
            .status(),
        401
    );
}

#[tokio::test]
async fn workspace_directory_replacement_cannot_inherit_access() {
    let host = Host::new();
    let c = host.client(true).await;
    let _ = open(&c, "initial").await;
    fs::rename(host.work(""), host.root.path().join("old")).unwrap();
    fs::create_dir(host.work("")).unwrap();
    assert_eq!(
        post(&host.url, &host.token).send().await.unwrap().status(),
        401
    );
}

#[tokio::test]
async fn leader_exit_reaps_the_group_before_releasing_the_workspace() {
    for mode in ["orphan-pipe", "orphan-null"] {
        let host = Host::new();
        let c = host.client(true).await;
        let sid = open(&c, "orphan").await;
        start(&c, &sid, "leader", mode).await;
        let [_, leader, child] = host.pids().await;
        let done = finish(&c, &sid, "leader").await;
        assert_eq!(done["status"], "succeeded", "{done}");
        for pid in [leader, child] {
            assert_eq!(kill(Pid::from_raw(pid), None), Err(Errno::ESRCH), "{mode}");
        }
        start(&c, &sid, "next", "resumed").await;
        let follow = finish(&c, &sid, "next").await;
        assert_eq!(follow["answer"], format!("{mode} -> resumed"), "{follow}");
    }
}

#[tokio::test]
async fn launcher_replacement_and_writable_ancestors_are_rejected() {
    let mut host = Host::configured(|cfg| {
        let dir = PathBuf::from(cfg["state_dir"].as_str().unwrap())
            .parent()
            .unwrap()
            .join("bin");
        fs::create_dir(&dir).unwrap();
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o700)).unwrap();
        let launcher = dir.join("cli");
        fs::copy(cfg["claude_path"].as_str().unwrap(), &launcher).unwrap();
        cfg["claude_path"] = json!(launcher);
    });
    let client = host.client(true).await;
    let sid = open(&client, "test").await;
    let bin = host.root.path().join("bin");
    let replacement = bin.join("replaced");
    fs::write(&replacement, "#!/bin/sh\necho unexpected > unexpected\n").unwrap();
    fs::set_permissions(&replacement, fs::Permissions::from_mode(0o700)).unwrap();
    fs::rename(&replacement, bin.join("cli")).unwrap();
    start(&client, &sid, "r", "hidden").await;
    let result = finish(&client, &sid, "r").await;
    assert_eq!(result["status"], "failed", "{result}");
    assert_eq!(result["error"], "launcher_changed");
    assert!(!host.work("unexpected").exists());
    host.stop();
    fs::set_permissions(&bin, fs::Permissions::from_mode(0o777)).unwrap();
    let result = Command::new(BIN)
        .args(["check", "--config"])
        .arg(host.config())
        .output()
        .unwrap();
    assert!(!result.status.success());
    assert!(String::from_utf8_lossy(&result.stderr).contains("untrusted_launcher_path"));
}

#[path = "mcp/checks.rs"]
mod checks;
#[path = "mcp/console.rs"]
mod console;
#[path = "mcp/desktop.rs"]
mod desktop;
#[path = "mcp/discovery.rs"]
mod discovery;
#[path = "mcp/evidence.rs"]
mod evidence;
#[path = "mcp/followup.rs"]
mod followup;
#[path = "mcp/operator.rs"]
mod operator;

fn receipt(host: &Host, turn: &Value) -> Value {
    let out = Command::new(BIN)
        .args(["receipt", "--config"])
        .arg(host.config())
        .args(["--turn", turn["turn_id"].as_str().unwrap()])
        .output()
        .unwrap();
    assert!(out.status.success());
    serde_json::from_slice(&out.stdout).unwrap()
}

fn snapshot(host: &Host) -> String {
    let out = Command::new(BIN)
        .args(["snapshot", "--config"])
        .arg(host.config())
        .output()
        .unwrap();
    assert!(out.status.success());
    serde_json::from_slice::<Value>(&out.stdout).unwrap()["sha256"]
        .as_str()
        .unwrap()
        .into()
}
