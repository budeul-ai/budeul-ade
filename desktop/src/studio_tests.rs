//! Real bundled transport with disposable files. Kept out of default cargo test.
use super::*;
use crate::profile::write;
use std::{fs, path::PathBuf, process::Command, time::Duration};

fn binary() -> PathBuf {
    std::env::var_os("ADE_TEST_BINARY").unwrap().into()
}

fn setup(dir: &Path, name: &str) -> Profile {
    prepare_workspace(dir, name, "init")
}

fn prepare_workspace(dir: &Path, name: &str, kind: &str) -> Profile {
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let root = dir.join(name);
    assert!(
        Command::new("python3")
            .arg(repo.join("scripts/workspace.py"))
            .arg(kind)
            .arg(&root)
            .arg(repo.join("fixtures/claude.py"))
            .arg("--ephemeral-port")
            .status()
            .unwrap()
            .success()
    );
    let config = root.join("config.json");
    let mut cfg: Value = serde_json::from_slice(&fs::read(&config).unwrap()).unwrap();
    cfg["allow_followups"] = json!(true);
    cfg["worker_features"] = json!(["sessions", "approval_status"]);
    cfg["workspace_label"] = json!("Same name");
    fs::write(&config, serde_json::to_vec(&cfg).unwrap()).unwrap();
    Profile::new(config, false).unwrap()
}

fn call(url: &str, token: &str, tool: &str, arguments: Value) -> Value {
    let body = json!({"jsonrpc":"2.0","id":12,"method":"tools/call","params":{"name":tool,"arguments":arguments}});
    let reply: Value = reqwest::blocking::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(7))
        .build()
        .unwrap()
        .post(url)
        .bearer_auth(token.trim())
        .header("accept", "application/json, text/event-stream")
        .header("mcp-protocol-version", "2025-11-25")
        .json(&body)
        .send()
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .unwrap();
    assert_eq!(reply["result"]["isError"], false, "{reply}");
    reply["result"]["structuredContent"].clone()
}

fn text<'a>(view: &'a Value, field: &str) -> &'a str {
    view[field].as_str().unwrap()
}

#[test]
#[ignore = "requires the offline daemon binary"]
fn session_folder_is_bound_to_one_view_and_launches_only_in_the_selected_tree() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let dir = root.join("bookmarks");
    profile::ensure_dir(&dir).unwrap();
    let studio = Studio::default();
    let a = setup(&root, "playground");
    let b = setup(&root, "review");
    let mut config: Value = serde_json::from_slice(&fs::read(&b.path).unwrap()).unwrap();
    config["execution"] = json!({"models":{"quick":"sonnet"}});
    fs::write(&b.path, serde_json::to_vec(&config).unwrap()).unwrap();
    let b = Profile::new(b.path, false).unwrap();
    let work = root.join("review/work");
    let original = studio.connect(&dir, &binary(), |_| Ok(b.clone())).unwrap();
    assert_eq!(original["folder"], json!(work));
    let abandoned = studio
        .stage_folder(&dir, text(&original, "id"), &work, None)
        .unwrap();
    let current = studio.connect(&dir, &binary(), |_| Ok(a.clone())).unwrap();
    assert!(studio.take_folder(text(&abandoned, "key")).is_err());
    assert_eq!(
        studio.stage_folder(&dir, text(&original, "id"), &work, None),
        Err("stale_connection")
    );
    let choice = studio
        .stage_folder(&dir, text(&current, "id"), &work, None)
        .unwrap();
    assert_eq!(choice["folder"], json!(work));
    assert!(
        choice.get("models").is_none(),
        "do not inject the new-folder defaults"
    );
    assert!(studio.take_folder(work.to_str().unwrap()).is_err());
    let key = text(&choice, "key");
    let next = studio
        .connect(&dir, &binary(), |list| {
            let selected = studio.take_folder(key)?;
            Ok(list.for_folder(selected.path()?)?.unwrap().clone())
        })
        .unwrap();
    assert_eq!(next["key"], original["key"]);
    assert!(studio.take_folder(key).is_err());
    let view = text(&next, "id");
    let session = studio
        .operation(
            view,
            "session_open",
            json!({
                "request_id":"new","label":"Analyze","options":{"model":"quick"}
            }),
        )
        .unwrap();
    studio
        .operation(
            view,
            "turn_start",
            json!({
                "request_id":"inspect","session_id":session["session_id"],"prompt":"inspect-options"
            }),
        )
        .unwrap();
    for _ in 0..150 {
        let state = studio.operation(view, "state", json!({})).unwrap();
        if state["sessions"][0]["turns"][0]["status"] == "succeeded" {
            break;
        }
        std::thread::sleep(Duration::from_millis(30));
    }
    let state = studio.operation(view, "state", json!({})).unwrap();
    let answer: Value =
        serde_json::from_str(text(&state["sessions"][0]["turns"][0]["output"], "answer")).unwrap();
    assert_eq!(answer[0], "sonnet");
    assert_eq!(answer[2], "dontAsk");
    assert_eq!(
        fs::read_to_string(work.join("launches")).unwrap(),
        "launch\n"
    );
    assert!(!root.join("playground/work/launches").exists());
    let previous = studio.connect(&dir, &binary(), |_| Ok(a)).unwrap();
    assert_eq!(previous["initial"]["sessions"], json!([]));
}

#[test]
#[ignore = "requires the offline daemon binary"]
fn background_mcp_survives_switch_and_stale_views_are_fenced() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let studio = Studio::default();
    let a = setup(dir, "a");
    let b = setup(dir, "b");
    let first = studio.connect(dir, &binary(), |_| Ok(a.clone())).unwrap();
    let url = text(&first, "mcp");
    let token = fs::read_to_string(dir.join("a/client.token")).unwrap();
    let api = |tool: &str, args: Value| call(url, &token, tool, args);
    let open = api("session_open", json!({"request_id":"open"}));
    let sid = &open["session_id"];
    let aid = text(&first, "id");
    studio
        .remember(dir, aid, sid.as_str().unwrap().into(), 2)
        .unwrap();
    studio
        .remember(dir, aid, Uuid::new_v4().to_string(), 1)
        .unwrap();
    let args = json!({"session_id":sid,"request_id":"one","prompt":"wait"});
    let started = api("turn_start", args.clone());
    let work = dir.join("a/work");
    for _ in 0..200 {
        if work.join("pids").exists() {
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(work.join("pids").exists());
    let other = studio.connect(dir, &binary(), |_| Ok(b.clone())).unwrap();
    assert_ne!(first["mcp"], other["mcp"]);
    assert_eq!(other["initial"]["sessions"], json!([]));
    assert_eq!(
        studio.operation(aid, "session_close", json!({"session_id":sid})),
        Err("stale_connection")
    );
    let read = |key: &str| {
        api(
            "turn_read",
            json!({"session_id":sid,"request_id":key,"view":"status","wait_ms":50}),
        )
    };
    assert_eq!(read("one")["status"], "running");
    assert_eq!(api("turn_start", args)["turn_id"], started["turn_id"]);
    let follow = api(
        "turn_followup",
        json!({"session_id":sid,"request_id":"follow","turn_id":started["turn_id"],"action":"queue","prompt":"next"}),
    );
    assert_eq!(follow["delivery"], "pending");
    write(&work.join("release"), b"").unwrap();
    for _ in 0..140 {
        if read("one")["status"] == "succeeded" {
            break;
        }
    }
    for _ in 0..140 {
        if read("follow")["status"] == "succeeded" {
            break;
        }
    }
    assert_eq!(read("follow")["status"], "succeeded");
    assert_eq!(
        fs::read_to_string(work.join("launches"))
            .unwrap()
            .lines()
            .count(),
        2
    );
    let returned = studio.connect(dir, &binary(), |_| Ok(a.clone())).unwrap();
    assert_eq!(first["instance"], returned["instance"]);
    assert_ne!(first["id"], returned["id"]);
    assert_eq!(first["mcp"], returned["mcp"]);
    assert_eq!(returned["initial"]["sessions"][0]["id"], *sid);
    assert_eq!(
        returned["initial"]["sessions"][0]["turns"][0]["output"]["answer"],
        "wait -> next"
    );
    assert_eq!(
        studio.remember(dir, aid, sid.as_str().unwrap().into(), 3),
        Err("stale_connection")
    );
    assert_eq!(
        studio.operation(aid, "state", json!({})),
        Err("stale_connection")
    );
    assert_eq!(studio.list(dir).unwrap().len(), 2);
    assert_eq!(
        studio.disconnect(dir, text(&other, "key"), "obsolete"),
        Err("stale_connection")
    );
    studio
        .disconnect(dir, text(&other, "key"), text(&other, "instance"))
        .unwrap();
    assert_eq!(
        api("session_list", json!({}))["sessions"][0]["session_id"],
        *sid
    );
    studio.edit(dir, text(&other, "key"), None).unwrap();
    assert!(dir.join("b/data/sessions.sqlite3").is_file());
    studio
        .disconnect(dir, text(&first, "key"), text(&first, "instance"))
        .unwrap();
    assert!(Registry::load(dir).unwrap().get(None).is_err());
    assert!(studio.state().unwrap().links.is_empty());
}

#[test]
#[ignore = "requires the offline daemon binary"]
fn failed_switch_preserves_active_view_and_rejects_duplicate_tree() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let studio = Studio::default();
    let a = setup(dir, "a");
    let first = studio.connect(dir, &binary(), |_| Ok(a.clone())).unwrap();
    let b = setup(dir, "b");
    let mut cfg: Value = serde_json::from_slice(&fs::read(&b.path).unwrap()).unwrap();
    cfg["workspace"] = json!(dir.join("a/work"));
    fs::write(&b.path, serde_json::to_vec(&cfg).unwrap()).unwrap();
    assert_eq!(
        studio.connect(dir, &binary(), |_| Ok(b.clone())),
        Err("profile_changed")
    );
    let b = Profile::new(b.path, false).unwrap();
    assert_eq!(
        studio.connect(dir, &binary(), |_| Ok(b)),
        Err("workspace_connected")
    );
    assert!(
        studio
            .operation(text(&first, "id"), "state", json!({}))
            .is_ok()
    );
    assert_eq!(studio.list(dir).unwrap().len(), 1);
    studio.shutdown();
    assert!(studio.state().unwrap().links.is_empty());
}

#[test]
#[ignore = "requires the offline daemon binary"]
fn explicit_reconnect_replaces_a_dead_owned_listener_without_replaying() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let studio = Studio::default();
    let profile = setup(dir, "owned");
    let previous = studio
        .connect(dir, &binary(), |_| Ok(profile.clone()))
        .unwrap();
    let id = text(&previous, "id");
    let original = studio
        .operation(id, "session_open", json!({"request_id":"once"}))
        .unwrap();
    let link = studio.state().unwrap().active(id).unwrap();
    link.link.lock().unwrap().stop_test_child();
    let current = studio.connect(dir, &binary(), |_| Ok(profile)).unwrap();
    assert_eq!(previous["key"], current["key"]);
    assert_eq!(previous["instance"], current["replaced"]);
    assert_ne!(previous["instance"], current["instance"]);
    assert_eq!(
        current["initial"]["sessions"][0]["id"],
        original["session_id"]
    );
    assert!(!dir.join("owned/work/launches").exists());
    assert_eq!(
        studio.operation(id, "state", json!({})),
        Err("stale_connection")
    );
    studio.shutdown();
}

#[test]
#[ignore = "requires the offline daemon binary"]
fn cancelling_a_hidden_workspace_does_not_touch_the_visible_one() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let studio = Studio::default();
    let a = setup(dir, "a");
    let b = setup(dir, "b");
    let first = studio.connect(dir, &binary(), |_| Ok(a)).unwrap();
    let token = fs::read_to_string(dir.join("a/client.token")).unwrap();
    let api = |tool: &str, args: Value| call(text(&first, "mcp"), &token, tool, args);
    let sid = api("session_open", json!({"request_id":"open"}))["session_id"].clone();
    let job = api(
        "turn_start",
        json!({"request_id":"cancel-this","session_id":sid,"prompt":"wait"}),
    );
    for _ in 0..200 {
        if dir.join("a/work/pids").exists() {
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(dir.join("a/work/pids").exists());
    let visible = studio.connect(dir, &binary(), |_| Ok(b)).unwrap();
    let args = json!({"session_id":sid,"turn_id":job["turn_id"]});
    api("turn_cancel", args);
    let mut cancelled = false;
    for _ in 0..140 {
        let data = api(
            "turn_read",
            json!({"session_id":sid,"turn_id":job["turn_id"],"view":"status","wait_ms":75}),
        );
        if data["status"] == "cancelled" {
            cancelled = true;
            break;
        }
    }
    assert!(cancelled);
    let state = studio
        .operation(text(&visible, "id"), "state", json!({}))
        .unwrap();
    assert_eq!(state["sessions"], json!([]));
    assert!(!dir.join("b/work/launches").exists());
    studio.shutdown();
}

/// Uses an isolated working tree and the same native connection manager as Tauri.
/// Requires an explicit opt-in, even when running cargo test --all-features.
#[cfg(feature = "live-qa")]
#[test]
#[ignore = "paid model and Claude Code calls. See examples/stonetread/README.md"]
fn live_stonetread_switch() {
    use std::{env, process::Stdio, time::Instant};
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let studio = Studio::default();
    let config = prepare_workspace(dir, "a", "local").path;
    let b = prepare_workspace(dir, "b", "local");
    let mut cfg: Value = serde_json::from_slice(&fs::read(&config).unwrap()).unwrap();
    let review = env::var_os("ADE_LIVE_APPROVAL").is_some();
    let reviewer = dir.join("a/review.token");
    if review {
        cfg["execution"] = json!({
            "require_approval":true, "approval_seconds":75,
            "models":{"quick":"sonnet"},
            "profiles":{"development":{"model":"quick","permission_mode":"manual","effort":"low"}}
        });
    }
    cfg["tools"] = json!("edit");
    cfg["evidence_files"] = json!(["retry.json"]);
    cfg["timeout_seconds"] = json!(100);
    cfg["claude_path"] = json!(env::var("ADE_LIVE_CLAUDE").expect("path to Claude Code"));
    cfg["model_env_file"] =
        json!(env::var("ADE_LIVE_MODEL_FILE").expect("private model environment file"));
    fs::write(&config, serde_json::to_vec(&cfg).unwrap()).unwrap();
    assert!(!dir.join("a/lease.json").exists());
    let issue = |role: &str, path: &Path| {
        let result = Command::new(binary())
            .env_clear()
            .args(["access", "issue", "--config"])
            .arg(&config)
            .args(["--client", role, "--role", role, "--token-out"])
            .arg(path)
            .status()
            .unwrap();
        assert!(result.success());
    };
    issue("worker", &dir.join("a/client.token"));
    if review {
        issue("reviewer", &reviewer);
    }
    let a = Profile::new(config, false).unwrap();
    let original = (Uuid::new_v4().as_u128() % 90_000 + 10_000) as u64;
    let marker = Uuid::new_v4().to_string();
    let settings = dir.join("a/work/retry.json");
    write(
        &settings,
        format!(
            "{}\n",
            json!({"attempts":1,"timeoutMs":original,"marker":marker})
        )
        .as_bytes(),
    )
    .unwrap();
    let first = studio.connect(dir, &binary(), |_| Ok(a.clone())).unwrap();
    let url = text(&first, "mcp");
    let address = url
        .strip_prefix("http://127.0.0.1:")
        .unwrap()
        .strip_suffix("/mcp")
        .unwrap();
    let token = dir.join("a/client.token");
    let backend = env::var("ADE_LIVE_PLANNER").expect("explicit planner");
    let mut command =
        Command::new(env::var_os("ADE_LIVE_CONTROLLER").expect("StoneTread example binary"));
    command.env_clear();
    match backend.as_str() {
        "terra" => {
            command.arg("--terra").env(
                "OPENAI_API_KEY",
                env::var_os("OPENAI_API_KEY").expect("OpenAI API key"),
            );
        }
        "claude-planner" => {
            let model = env::var_os("ADE_LIVE_MODEL_FILE").unwrap();
            let settings: Value =
                serde_json::from_slice(&crate::profile::private_file(Path::new(&model)).unwrap())
                    .unwrap();
            let setup = settings["CLAUDE_CODE_OAUTH_TOKEN"]
                .as_str()
                .expect("Claude Code setup token");
            command
                .arg("--claude-planner")
                .env("CLAUDE_CODE_OAUTH_TOKEN", setup)
                .env("ADE_LIVE_CLAUDE", env::var_os("ADE_LIVE_CLAUDE").unwrap());
        }
        _ => panic!("unsupported planner"),
    }
    if review {
        command.env("ADE_EXECUTION_TRIAL", "1");
    }
    let mut controller = command
        .env("ADE_PORT", address)
        .env("ADE_TOKEN_FILE", &token)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let start = Instant::now();
    let (sid, turn) = loop {
        if let Some(status) = controller.try_wait().unwrap() {
            panic!("controller exited before the switch: {status}")
        }
        if start.elapsed() > Duration::from_secs(120) {
            let _ = controller.kill();
            let _ = controller.wait();
            panic!("no active turn")
        }
        let state = studio
            .operation(text(&first, "id"), "state", json!({}))
            .unwrap();
        let session = &state["sessions"][0];
        if session["turns"][0]["status"] == "running" {
            break (session["id"].clone(), session["turns"][0]["id"].clone());
        }
        std::thread::sleep(Duration::from_millis(80));
    };
    // The controller already has A's address. Never provide a second one.
    let mut visible = studio.connect(dir, &binary(), |_| Ok(b.clone())).unwrap();
    let token = fs::read_to_string(token).unwrap();
    let status = call(
        url,
        &token,
        "turn_read",
        json!({"session_id":sid,"turn_id":turn,"view":"status"}),
    );
    eprintln!(
        "Foreground B, original endpoint A reports {} after switch",
        status["status"]
    );
    if review {
        // Switch away while Claude runs. Discover the decision through A's
        // original endpoint, without passing the review key to the planner.
        let pending = loop {
            assert!(start.elapsed() < Duration::from_secs(120));
            assert!(controller.try_wait().unwrap().is_none());
            let list = call(url, &token, "approval_list", json!({"wait_ms":3000}));
            assert_eq!(list["can_review"], false);
            if list["count"] == 1 {
                break list["pending"][0].clone();
            }
        };
        assert_eq!(pending["session_id"], sid);
        assert_eq!(pending["turn_id"], turn);
        let notices = studio.pending_reviews(dir, text(&visible, "id")).unwrap();
        assert_eq!(notices.len(), 1);
        assert_eq!(notices[0]["instance"], first["instance"]);
        assert_eq!(notices[0]["count"], 1);
        assert!(!notices[0].to_string().contains("retry.json"));
        assert_eq!(
            studio.operation(text(&first, "id"), "approval_respond", json!({})),
            Err("stale_connection")
        );
        let restored = studio.connect(dir, &binary(), |_| Ok(a.clone())).unwrap();
        assert_eq!(restored["mcp"], first["mcp"]);
        assert_eq!(
            restored["initial"]["sessions"][0]["turns"][0]["approval"]["approval_id"],
            pending["approval_id"]
        );
        visible = studio.connect(dir, &binary(), |_| Ok(b)).unwrap();
        let paused = call(
            url,
            &token,
            "turn_read",
            json!({"session_id":sid,"turn_id":turn,"view":"status"}),
        );
        assert_eq!(paused["phase"], "waiting_for_approval");
        assert_eq!(paused["approval"]["approval_id"], pending["approval_id"]);
        assert_eq!(paused["execution"]["profile"], "development");
        assert_eq!(paused["execution"]["options"]["permission_mode"], "manual");
        assert_eq!(paused["execution"]["options"]["model"], "quick");
        eprintln!(
            "PASS pending decision across A/B/A/B, background count, stale view blocked, same endpoint"
        );
        let reviewed = Command::new(env::var_os("ADE_LIVE_CONTROLLER").unwrap())
            .env_clear()
            .arg("--review-only")
            .env("ADE_PORT", address)
            .env("ADE_TOKEN_FILE", reviewer)
            .env("ADE_TRIAL_ORIGINAL", original.to_string())
            .env("ADE_TRIAL_MARKER", &marker)
            .stdin(Stdio::null())
            .status()
            .unwrap();
        assert!(reviewed.success());
        assert!(
            studio
                .pending_reviews(dir, text(&visible, "id"))
                .unwrap()
                .is_empty()
        );
    }
    let result = controller.wait_with_output().unwrap();
    assert!(result.status.success());
    assert_eq!(status["status"], "running");
    assert_eq!(
        String::from_utf8(result.stdout)
            .unwrap()
            .trim()
            .parse::<u64>()
            .unwrap(),
        original
    );
    assert_eq!(
        serde_json::from_slice::<Value>(&fs::read(settings).unwrap()).unwrap(),
        json!({"attempts":3,"timeoutMs":2500,"marker":marker})
    );
    assert_eq!(
        studio
            .operation(text(&visible, "id"), "state", json!({}))
            .unwrap()["sessions"],
        json!([])
    );
    let back = studio.connect(dir, &binary(), |_| Ok(a)).unwrap();
    assert_eq!(first["instance"], back["instance"]);
    assert_eq!(first["mcp"], back["mcp"]);
    let history = studio
        .operation(
            text(&back, "id"),
            "state",
            json!({"format":"selection","session_id":sid,"history":true}),
        )
        .unwrap();
    let session = &history["sessions"][0];
    assert_eq!(session["id"], sid);
    assert_eq!(session["closed"], true);
    let turns = session["turns"].as_array().unwrap();
    assert_eq!(turns.len(), 2);
    assert!(turns.iter().all(|t| t["status"] == "succeeded"));
    assert_eq!(turns[1]["id"], turn);
    assert!(turns[1]["output"]["patch"].is_string());
    if review {
        let recall = call(
            url,
            &token,
            "turn_read",
            json!({"session_id":sid,"request_id":"recall","view":"status"}),
        );
        assert_eq!(recall["execution"]["options"]["permission_mode"], "plan");
        assert_eq!(recall["execution"]["options"]["effort"], "low");
        assert_eq!(recall["turn_id"], turns[0]["id"]);
    }
    assert_eq!(
        text(&turns[0]["output"], "answer").trim(),
        original.to_string()
    );
    eprintln!(
        "PASS {backend} + StoneTread + Claude Code: original MCP, edit, patch, recall, close, B isolation"
    );
    studio.shutdown();
}

#[test]
#[ignore = "requires the offline daemon binary"]
fn changed_configuration_cannot_launch_under_a_previous_approval() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let profile = setup(dir, "a");
    let expected = profile.approval().unwrap();
    let mut cfg: Value = serde_json::from_slice(&fs::read(&profile.path).unwrap()).unwrap();
    cfg["tools"] = json!("edit");
    fs::write(&profile.path, serde_json::to_vec(&cfg).unwrap()).unwrap();
    assert_eq!(profile.verify(), Err("profile_changed"));
    let rejected = Command::new(binary())
        .arg("serve")
        .arg("--config")
        .arg(&profile.path)
        .args(["--desktop-pipe", "--approved-profile", &expected])
        .output()
        .unwrap();
    assert!(!rejected.status.success());
    assert!(String::from_utf8_lossy(&rejected.stderr).contains("profile_changed"));
    assert!(!dir.join("a/data/sessions.sqlite3").exists());
}

#[test]
fn replacing_a_launcher_invalidates_the_review_even_with_the_same_config() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let path = dir.join("config.json");
    let cli = dir.join("launcher");
    write(&cli, b"first").unwrap();
    write(
        &path,
        json!({"workspace":dir,"claude_path":cli})
            .to_string()
            .as_bytes(),
    )
    .unwrap();
    let original = Profile::new(path.clone(), false).unwrap();
    write(&dir.join("other"), b"other").unwrap();
    fs::rename(dir.join("other"), cli).unwrap();
    assert_eq!(original.verify(), Err("launcher_changed"));
    assert_ne!(
        original.approval().unwrap(),
        Profile::new(path, false).unwrap().approval().unwrap()
    );
}

struct Console(std::process::Child);

impl Console {
    fn start(config: &Profile, dir: &Path, out: &str) -> (Self, Profile) {
        use std::io::{BufRead, BufReader};
        let folder = dir.join(out);
        let mut server = Self(
            Command::new(binary())
                .args(["serve", "--config"])
                .arg(&config.path)
                .arg("--ui")
                .arg(&folder)
                .stdout(std::process::Stdio::piped())
                .spawn()
                .unwrap(),
        );
        let mut hello = String::new();
        BufReader::new(server.0.stdout.take().unwrap())
            .read_line(&mut hello)
            .unwrap();
        assert!(hello.starts_with("listening on http://127.0.0.1:"));
        // The operator publishes one known file, even with fresh export directories.
        let launcher = dir.join("public-link.html");
        fs::rename(folder.join("open.html"), &launcher).unwrap();
        let profile = Profile::new(launcher, true).unwrap();
        assert_ne!(crate::connection::console_port(&profile).unwrap(), 0);
        (server, profile)
    }
}
impl Drop for Console {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
#[ignore = "requires the offline daemon binary"]
fn external_restart_keeps_the_pin_only_for_the_same_scope() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let studio = Studio::default();
    let a = setup(dir, "a");
    let b = setup(dir, "b");
    let (server, profile) = Console::start(&a, dir, "first");
    let first = studio
        .connect(dir, &binary(), |_| Ok(profile.clone()))
        .unwrap();
    let id = text(&first, "id");
    let one = studio
        .operation(id, "session_open", json!({"request_id":"one"}))
        .unwrap()["session_id"]
        .clone();
    studio
        .remember(dir, id, one.as_str().unwrap().to_string(), 1)
        .unwrap();
    studio
        .operation(id, "session_open", json!({"request_id":"two"}))
        .unwrap();
    drop(server);
    assert_eq!(studio.operation(id, "state", json!({})), Err("offline"));
    let (server, second) = Console::start(&a, dir, "second");
    assert_ne!(second.fingerprint, profile.fingerprint);
    assert_eq!(
        studio.operation(id, "session_open", json!({"request_id":"stale"})),
        Err("profile_changed")
    );
    assert_eq!(
        studio.connect(dir, &binary(), |_| Ok(profile)),
        Err("profile_changed")
    );
    let restored = studio
        .connect(dir, &binary(), |_| Ok(second.clone()))
        .unwrap();
    assert_eq!(first["key"], restored["key"]);
    assert_eq!(first["instance"], restored["replaced"]);
    assert_ne!(first["instance"], restored["instance"]);
    assert_eq!(restored["initial"]["sessions"].as_array().unwrap().len(), 2);
    assert_eq!(restored["initial"]["sessions"][0]["id"], one);
    assert_eq!(
        studio.operation(id, "state", json!({})),
        Err("stale_connection")
    );
    let mut saved = Registry::load(dir).unwrap();
    let known = saved.get(None).unwrap();
    assert_eq!(
        saved.verify_scope(&second, None),
        Err("unverified_workspace")
    );
    assert_eq!(saved.pin(&second, known.identity.as_ref()), one.as_str());
    saved.rename(text(&first, "key"), "Original").unwrap();
    saved.save(dir).unwrap();

    let leasefile = dir.join("a/lease.json");
    let mut lease: Value = serde_json::from_slice(&fs::read(&leasefile).unwrap()).unwrap();
    lease["worker_epoch"] = json!(2);
    lease["token_sha256"] = json!(crate::profile::hash("replacement controller"));
    fs::write(leasefile, serde_json::to_vec(&lease).unwrap()).unwrap();
    assert_eq!(
        studio.operation(text(&restored, "id"), "state", json!({})),
        Err("lease_changed")
    );
    drop(server);
    let (server, third) = Console::start(&a, dir, "third");
    assert_eq!(
        studio.connect(dir, &binary(), |_| Ok(third.clone())),
        Err("scope_changed")
    );
    assert_eq!(studio.list(dir).unwrap()[0]["name"], "Original");
    let fresh = studio
        .connect_checked(
            dir,
            &binary(),
            |_| Ok(third),
            |reason| {
                assert_eq!(reason, "scope_changed");
                Ok(())
            },
        )
        .unwrap();
    assert_ne!(fresh["initial"]["sessions"][0]["id"], one);
    assert_ne!(studio.list(dir).unwrap()[0]["name"], "Original");
    drop(server);
    let (_other, foreign) = Console::start(&b, dir, "fourth");
    assert_eq!(
        studio.connect(dir, &binary(), |_| Ok(foreign)),
        Err("workspace_replaced")
    );
    assert_eq!(studio.list(dir).unwrap().len(), 1);
    assert_eq!(studio.list(dir).unwrap()[0]["instance"], fresh["instance"]);
    studio.shutdown();
}

#[test]
#[ignore = "requires the standalone daemon binary"]
fn background_reviews_expose_only_counts_until_the_operator_switches() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let studio = Studio::default();
    let cfg = setup(dir, "first").path;
    let mut data: Value = serde_json::from_slice(&fs::read(&cfg).unwrap()).unwrap();
    data["tools"] = json!("edit");
    fs::write(&cfg, serde_json::to_vec(&data).unwrap()).unwrap();
    let a = Profile::new(cfg, false).unwrap();
    let b = setup(dir, "other");
    let first = studio.connect(dir, &binary(), |_| Ok(a.clone())).unwrap();
    let url = text(&first, "mcp");
    let token = fs::read_to_string(dir.join("first/client.token")).unwrap();
    let sid = call(url, &token, "session_open", json!({"request_id":"s"}))["session_id"].clone();
    let tid=call(url,&token,"turn_start",json!({"session_id":sid,"request_id":"r","prompt":"write","options":{"permission_mode":"manual"}}))["turn_id"].clone();
    let pending = call(url, &token, "approval_list", json!({"wait_ms":3000}));
    assert_eq!(pending["count"], 1);
    let other = studio.connect(dir, &binary(), |_| Ok(b.clone())).unwrap();
    let notices = studio.pending_reviews(dir, text(&other, "id")).unwrap();
    assert_eq!(notices.len(), 1);
    assert_eq!(notices[0]["instance"], first["instance"]);
    assert_eq!(notices[0]["count"], 1);
    assert!(!notices[0].to_string().contains("review.txt"));
    assert_eq!(
        studio.pending_reviews(dir, text(&first, "id")),
        Err("stale_connection")
    );
    let back = studio.connect(dir, &binary(), |_| Ok(a)).unwrap();
    let mut args =
        json!({"turn_id":tid,"session_id":sid,"approval_id":pending["pending"][0]["approval_id"]});
    let preview = studio
        .operation(text(&back, "id"), "approval_read", args.clone())
        .unwrap();
    assert_eq!(preview["preview"], "available");
    args["decision"] = json!("deny");
    studio
        .operation(text(&back, "id"), "approval_respond", args)
        .unwrap();
    let last = studio.connect(dir, &binary(), |_| Ok(b)).unwrap();
    assert!(
        studio
            .pending_reviews(dir, text(&last, "id"))
            .unwrap()
            .is_empty()
    );
    let result = call(
        url,
        &token,
        "turn_read",
        json!({"session_id":sid,"turn_id":tid,"view":"status","wait_ms":3000}),
    );
    assert_eq!(result["status"], "succeeded");
    assert!(!dir.join("first/work/review.txt").exists());
    studio.shutdown();
}

fn persistent_test_profile(dir: &Path, work: &Path) -> Profile {
    let id = Uuid::new_v4().to_string();
    let root = dir.join("assignments").join(&id);
    for name in ["homes", "data"] {
        profile::ensure_dir(&root.join(name)).unwrap();
    }
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .join("fixtures/claude.py");
    let path = root.join("config.json");
    write(
        &path,
        json!({"workspace_id":id,"workspace":work,"state_dir":root.join("data"),
        "runner_home":root.join("homes"),"access":"local","listen":"127.0.0.1:0",
        "generation":1,"claude_path":fixture,"tools":"read"})
        .to_string()
        .as_bytes(),
    )
    .unwrap();
    Profile::new(path, false).unwrap()
}

#[test]
#[ignore = "requires the offline daemon binary"]
fn local_workspace_restores_pins_and_recovers_only_on_read_after_sleep() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let dir = root.join("desktop");
    let work = root.join("project");
    fs::create_dir(&work).unwrap();
    let profile = persistent_test_profile(&dir, &work);
    assert!(profile.owned_by(&dir));
    assert!(!profile.path.with_file_name("lease.json").exists());
    assert!(!profile.path.with_file_name("client.token").exists());
    let studio = Studio::default();
    let first = studio
        .connect(&dir, &binary(), |_| Ok(profile.clone()))
        .unwrap();
    let id = text(&first, "id");
    let sid = studio
        .operation(id, "session_open", json!({"request_id":"saved"}))
        .unwrap()["session_id"]
        .clone();
    studio
        .remember(&dir, id, sid.as_str().unwrap().to_owned(), 1)
        .unwrap();
    for i in 0..52 {
        studio
            .operation(
                id,
                "session_open",
                json!({"request_id":format!("later-{i}")}),
            )
            .unwrap();
    }
    let link = studio.state().unwrap().active(id).unwrap();
    link.link.lock().unwrap().stop_test_child();
    let attempted = studio.operation(
        id,
        "turn_start",
        json!({"session_id":sid,"request_id":"unsent","prompt":"do not replay"}),
    );
    assert_eq!(attempted, Err("offline"));
    let state = studio
        .operation(id, "state", json!({"format":"selection","session_id":sid}))
        .unwrap();
    assert_eq!(state["sessions"][0]["id"], sid);
    assert_eq!(state["sessions"][0]["turns"], json!([]));
    assert_eq!(studio.list(&dir).unwrap()[0]["mcp"], state["mcp"]);
    assert!(state["mcp"].is_string());
    assert!(!work.join("launches").exists());
    drop(link);
    studio.shutdown();
    let fresh = Studio::default();
    let next = fresh
        .connect(&dir, &binary(), |_| Ok(profile.clone()))
        .unwrap();
    assert_eq!(next["initial"]["sessions"][0]["id"], sid);
    assert_eq!(first["key"], next["key"]);
    let id = text(&next, "id");
    fresh
        .state()
        .unwrap()
        .active(id)
        .unwrap()
        .link
        .lock()
        .unwrap()
        .stop_test_child();
    let mut cfg: Value = serde_json::from_slice(&fs::read(&profile.path).unwrap()).unwrap();
    cfg["tools"] = json!("edit");
    fs::write(&profile.path, serde_json::to_vec(&cfg).unwrap()).unwrap();
    assert_eq!(
        fresh.operation(id, "state", json!({})),
        Err("profile_changed")
    );
    fresh.shutdown();
}

#[test]
#[ignore = "requires the offline daemon binary"]
fn previous_bookmarks_preserve_pins_and_profiles_when_the_daemon_upgrades() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let old = std::env::var_os("ADE_TEST_015_BINARY")
        .map(PathBuf::from)
        .unwrap_or_else(binary);
    let a = setup(dir, "first");
    let b = setup(dir, "second");
    let original = Studio::default();
    let mut expected = vec![];
    for profile in [&a, &b] {
        let view = original
            .connect(dir, &old, |_| Ok(profile.clone()))
            .unwrap();
        let id = text(&view, "id");
        let first = original
            .operation(id, "session_open", json!({"request_id":"selected"}))
            .unwrap();
        original
            .operation(id, "session_open", json!({"request_id":"later"}))
            .unwrap();
        original
            .remember(dir, id, text(&first, "session_id").into(), 1)
            .unwrap();
        expected.push((text(&view, "key").to_owned(), first["session_id"].clone()));
    }
    original.shutdown();
    let path = dir.join("workspaces.json");
    let prior: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    assert_eq!(prior["entries"].as_array().unwrap().len(), 2);
    for entry in prior["entries"].as_array().unwrap() {
        assert!(entry["profile"]["review"].get("claude_login").is_none());
        assert!(entry["profile"]["review"].get("claude_settings").is_none());
    }
    let current = Studio::default();
    for (key, sid) in &expected {
        let view = current
            .connect(dir, &binary(), |saved| {
                Ok(saved.get(Some(key))?.profile.clone())
            })
            .unwrap();
        assert_eq!(text(&view, "key"), key);
        assert_eq!(view["initial"]["sessions"][0]["id"], *sid);
        assert_eq!(view["initial"]["sessions"].as_array().unwrap().len(), 2);
    }
    current.shutdown();
    assert_eq!(
        serde_json::from_slice::<Value>(&fs::read(&path).unwrap()).unwrap(),
        prior
    );
}

#[test]
#[ignore = "requires the offline daemon binary"]
fn automatic_reconnect_does_not_run_a_replaced_bundled_daemon() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let work = root.join("project");
    fs::create_dir(&work).unwrap();
    let dir = root.join("desktop");
    let profile = persistent_test_profile(&dir, &work);
    let program = root.join("sidecar");
    fs::copy(binary(), &program).unwrap();
    let studio = Studio::default();
    let view = studio.connect(&dir, &program, |_| Ok(profile)).unwrap();
    let id = text(&view, "id");
    studio
        .state()
        .unwrap()
        .active(id)
        .unwrap()
        .link
        .lock()
        .unwrap()
        .stop_test_child();
    let next = root.join("new-sidecar");
    fs::copy(binary(), &next).unwrap();
    fs::rename(&next, &program).unwrap();
    assert_eq!(
        studio.operation(id, "state", json!({})),
        Err("launcher_changed")
    );
    studio.shutdown();
}
