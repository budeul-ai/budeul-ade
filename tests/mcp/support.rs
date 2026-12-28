//! Shared loopback fixture. The same host works with both MCP protocol revisions.
use super::*;

pub(super) type Client = RunningService<RoleClient, ClientConfig>;
pub(super) const BIN: &str = env!("CARGO_BIN_EXE_budeul-ade");
pub(super) const SETUP_TOKEN: &str = "CANARY_offline_subscription_fixture";

pub(super) fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs()
}
pub(super) fn private(path: &Path, data: &Value) {
    let temp = path.with_extension("new");
    fs::write(&temp, serde_json::to_vec(data).unwrap()).unwrap();
    fs::set_permissions(&temp, fs::Permissions::from_mode(0o600)).unwrap();
    fs::rename(&temp, path).unwrap();
}

pub(super) struct Host {
    pub(super) root: TempDir,
    pub(super) token: String,
    pub(super) url: String,
    pub(super) process: Option<Child>,
}

impl Host {
    pub(super) fn new() -> Self {
        Self::with_timeout(20)
    }

    pub(super) fn features(features: &[&str]) -> Self {
        Self::configured(|cfg| cfg["worker_features"] = json!(features))
    }

    pub(super) fn local() -> Self {
        Self::local_features(&[])
    }

    pub(super) fn local_features(features: &[&str]) -> Self {
        Self::configured(|cfg| {
            if !features.is_empty() {
                cfg["worker_features"] = json!(features);
            }
            cfg.as_object_mut().unwrap().remove("lease_file");
            cfg["access"] = json!("local");
        })
    }

    pub(super) fn with_timeout(seconds: u64) -> Self {
        Self::configured(|config| config["timeout_seconds"] = json!(seconds))
    }

    pub(super) fn subscription() -> Self {
        Self::configured(|cfg| {
            let file = Path::new(cfg["state_dir"].as_str().unwrap()).with_file_name("model.json");
            private(&file, &json!({"CLAUDE_CODE_OAUTH_TOKEN": SETUP_TOKEN}));
            cfg["model_env_file"] = json!(&file);
            cfg["tools"] = json!("edit");
            cfg["evidence_files"] = json!(["demo.txt"]);
        })
    }

    pub(super) fn with_evidence() -> Self {
        Self::configured(|cfg| {
            cfg["evidence_files"] = json!(["demo.txt", "new.txt"]);
            cfg["base_revision"] = json!("a".repeat(40));
            cfg["test_commands"] = json!(["ade-test-unit"]);
            cfg["tools"] = json!("edit");
        })
    }

    pub(super) fn configured(adjust: impl FnOnce(&mut Value)) -> Self {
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
        if config["access"] != "local" {
            host.issue(1, now() + 300);
        }
        host.start();
        host
    }

    pub(super) fn issue(&self, epoch: u64, expiry: u64) {
        private(
            &self.root.path().join("lease.json"),
            &json!({
                "workspace_id":"work","generation":1,"worker_epoch":epoch,
                "expires_at":expiry,"token_sha256":hex::encode(Sha256::digest(self.token.as_bytes())),
            }),
        );
    }

    pub(super) fn config(&self) -> PathBuf {
        self.root.path().join("config.json")
    }
    pub(super) fn work(&self, name: &str) -> PathBuf {
        self.root.path().join("work").join(name)
    }

    pub(super) fn stop(&mut self) {
        if let Some(mut process) = self.process.take() {
            let _ = process.kill();
            let _ = process.wait();
        }
    }

    pub(super) fn start(&mut self) {
        self.start_with_ui(None);
    }

    pub(super) fn start_with_ui(&mut self, ui: Option<&Path>) {
        self.start_options(ui, None);
    }
    pub(super) fn start_options(&mut self, ui: Option<&Path>, settings: Option<&Path>) {
        self.stop();
        let mut command = Command::new(BIN);
        command.args(["serve", "--config"]).arg(self.config());
        if let Some(dir) = ui {
            command.arg("--ui").arg(dir);
        }
        if let Some(path) = settings {
            command.arg("--settings-token-out").arg(path);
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

    pub(super) async fn client(&self, legacy: bool) -> Client {
        self.client_with_token(legacy, self.token.clone()).await
    }
    pub(super) async fn client_with_token(&self, legacy: bool, token: String) -> Client {
        let http = reqwest::Client::builder()
            .no_proxy()
            .timeout(Duration::from_secs(8))
            .build()
            .unwrap();
        let transport = StreamableHttpClientTransport::with_client(
            http,
            StreamableHttpClientTransportConfig::with_uri(self.url.clone()).auth_header(token),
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

    pub(super) async fn pids(&self) -> [i32; 3] {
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

    pub(super) fn launches(&self) -> usize {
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

pub(super) async fn invoke(c: &Client, name: &str, args: Value, error: bool) -> Value {
    let params = CallToolRequestParams::new(name.to_owned())
        .with_arguments(args.as_object().unwrap().clone());
    let reply = timeout(Duration::from_secs(10), c.call_tool(params))
        .await
        .unwrap()
        .unwrap();
    if !error && let Some(limit) = args["max_bytes"].as_u64() {
        // Serialize the actual negotiated result. Reconstructing a fresh
        // CallToolResult would add resultType even on a legacy connection.
        let size = serde_json::to_vec(&reply).unwrap().len();
        assert!(size <= limit as usize, "{name}: {size} > {limit}");
    }
    let value = reply.structured_content.expect("structured result");
    assert_eq!(reply.is_error.unwrap_or(false), error, "{name}: {value}");
    assert!(!value.to_string().contains("CANARY"));
    value
}

pub(super) async fn call(c: &Client, name: &str, args: Value) -> Value {
    invoke(c, name, args, false).await
}
pub(super) async fn rejected(c: &Client, name: &str, args: Value, reason: &str) {
    assert_eq!(invoke(c, name, args, true).await["error"], reason);
}
pub(super) async fn open(c: &Client, key: &str) -> Value {
    call(c, "session_open", json!({"request_id":key})).await["session_id"].clone()
}
pub(super) async fn start(c: &Client, session: &Value, key: &str, prompt: &str) -> Value {
    call(
        c,
        "turn_start",
        json!({"session_id":session,"request_id":key,"prompt":prompt}),
    )
    .await
}
pub(super) async fn finish(c: &Client, session: &Value, key: &str) -> Value {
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

pub(super) fn post(url: &str, token: &str) -> reqwest::RequestBuilder {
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

pub(super) fn export(host: &Host, id: &str, dir: &Path) -> std::process::Output {
    Command::new(BIN)
        .args(["export", "--config"])
        .arg(host.config())
        .args(["--turn", id, "--out"])
        .arg(dir)
        .output()
        .unwrap()
}

pub(super) fn receipt(host: &Host, turn: &Value) -> Value {
    let out = Command::new(BIN)
        .args(["receipt", "--config"])
        .arg(host.config())
        .args(["--turn", turn["turn_id"].as_str().unwrap()])
        .output()
        .unwrap();
    assert!(out.status.success());
    serde_json::from_slice(&out.stdout).unwrap()
}

pub(super) fn snapshot(host: &Host) -> String {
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
