//! Run the same StoneTread toolset against the actual daemon and offline CLI.
//! The observer is deliberately incapable of sending a start or cancellation.
use super::*;
use crate::Host;
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::{fs, path::Path, process::Stdio};
use tokio::{
    io::{AsyncBufReadExt, BufReader},
    process::Command,
};

fn tools(port: u16, token: Arc<String>, names: &[&'static str]) -> McpToolset {
    McpToolset::http("ade", format!("http://127.0.0.1:{port}/mcp"))
        .account("offline-test")
        .credentials(move |_| {
            let token = token.as_ref().clone();
            async move { Ok(Some(token)) }
        })
        .tools(names.to_owned())
        .gate(|_, _, _| PermissionDecision::Open)
        .build()
        .unwrap()
}

async fn serve(binary: &std::ffi::OsStr, config: &Path) -> (tokio::process::Child, u16) {
    let mut server = Command::new(binary)
        .args(["serve", "--config"])
        .arg(config)
        .stdout(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let line = BufReader::new(server.stdout.take().unwrap())
        .lines()
        .next_line()
        .await
        .unwrap()
        .unwrap();
    let port = line
        .strip_prefix("listening on http://127.0.0.1:")
        .unwrap()
        .split('/')
        .next()
        .unwrap()
        .parse()
        .unwrap();
    (server, port)
}

#[tokio::test]
#[ignore = "scripts/check-stonetread.sh supplies the local ADE binary"]
async fn observe_over_mcp() {
    let binary = std::env::var_os("ADE_TEST_BINARY").unwrap();
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    fs::set_permissions(&root, fs::Permissions::from_mode(0o700)).unwrap();
    let config = root.join("config.json");
    for subdir in ["work", "data", "homes"] {
        fs::DirBuilder::new()
            .mode(0o700)
            .create(root.join(subdir))
            .unwrap();
    }
    let cli = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/claude.py")
        .canonicalize()
        .unwrap();
    fs::write(&config,json!({
        "listen":"127.0.0.1:0","workspace_id":"watch","generation":1,"access":"local",
        "workspace":root.join("work"),"state_dir":root.join("data"),"runner_home":root.join("homes"),
        "claude_path":cli,"tools":"edit","worker_features":["events"],"execution":{"approval_seconds":45}
    }).to_string()).unwrap();
    fs::set_permissions(&config, fs::Permissions::from_mode(0o600)).unwrap();
    let path = root.join("worker.token");
    let issued = Command::new(&binary)
        .args(["access", "issue", "--config"])
        .arg(&config)
        .args(["--client", "test", "--role", "worker", "--token-out"])
        .arg(&path)
        .status()
        .await
        .unwrap();
    assert!(issued.success());
    let token = Arc::new(fs::read_to_string(path).unwrap().trim().to_owned());
    let (mut server, port) = serve(&binary, &config).await;
    let mut cfg: Value = serde_json::from_slice(&fs::read(&config).unwrap()).unwrap();
    cfg["listen"] = json!(format!("127.0.0.1:{port}"));
    fs::write(&config, cfg.to_string()).unwrap();
    let owner = Host::scripted(tools(
        port,
        token.clone(),
        &["session_open", "turn_start", "turn_cancel"],
    ))
    .await
    .unwrap();
    let ledger = Arc::new(Mutex::new(Ledger {
        observation: Mode::Events,
        notifications: true,
        ..Default::default()
    }));
    let observer = Host::scripted(Watching::new(
        tools(port, token.clone(), &["turn_read"]),
        port,
        token,
        ledger.clone(),
    ))
    .await
    .unwrap();
    let sid = owner
        .call("session_open", json!({"request_id":"one"}))
        .await
        .unwrap()["session_id"]
        .clone();
    let read = |request: &str| {
        observer.call(
            "turn_read",
            json!({"session_id":sid,"request_id":request,"view":"status","wait_ms":5000}),
        )
    };
    let turn=owner.call("turn_start",json!({"session_id":sid,"request_id":"progress","prompt":"steady-progress","options":{"read_only":true}})).await.unwrap();
    let (done, ()) = tokio::join!(read("progress"), async {
        tokio::time::sleep(Duration::from_millis(1400)).await;
        fs::write(root.join("work/release"), "done").unwrap();
    });
    let done = done.unwrap();
    assert_eq!(done["turn_id"], turn["turn_id"]);
    assert_eq!(done["status"], "succeeded");
    assert_eq!(read("progress").await.unwrap(), done);
    {
        let ledger = ledger.lock().unwrap();
        let [live, finished] = ledger.observations.as_slice() else {
            panic!("unexpected observations")
        };
        assert_eq!(live["mode"], "events");
        assert_eq!(live["connections"], 1);
        assert!((2..=5).contains(&live["status_requests"].as_u64().unwrap()));
        assert_eq!(live["probes"], 0);
        assert_eq!(finished["status_requests"], 1);
    }
    let edit=owner.call("turn_start",json!({"session_id":sid,"request_id":"edit","prompt":"write","options":{"permission_mode":"manual"}})).await.unwrap();
    assert_eq!(read("edit").await.unwrap()["phase"], "waiting_for_approval");
    let (outcome, ()) = tokio::join!(read("edit"), async {
        // Lose the stream after the first decision. Reconnect on the
        // trusted route while the original supervisor still owns the edit.
        tokio::time::sleep(Duration::from_millis(500)).await;
        server.kill().await.unwrap();
        tokio::time::sleep(Duration::from_millis(200)).await;
        let (new_server, new_port) = serve(&binary, &config).await;
        assert_eq!(port, new_port);
        server = new_server;
        tokio::time::sleep(Duration::from_millis(1200)).await;
        owner
            .call(
                "turn_cancel",
                json!({"session_id":sid,"turn_id":edit["turn_id"]}),
            )
            .await
            .unwrap();
    });
    assert_eq!(outcome.unwrap()["status"], "cancelled");
    assert_eq!(
        ledger.lock().unwrap().observations.last().unwrap()["connections"],
        2
    );
    assert_eq!(
        fs::read_to_string(root.join("work/launches"))
            .unwrap()
            .lines()
            .count(),
        2
    );
    assert!(!root.join("work/review.txt").exists());
    {
        let mut state = ledger.lock().unwrap();
        state.observation = Mode::Auto;
        state.notifications = false;
    }
    assert_eq!(read("progress").await.unwrap(), done);
    assert_eq!(
        ledger.lock().unwrap().observations.last().unwrap()["mode"],
        "poll"
    );
    // A longer interruption also spans the first reconnect. Auto mode
    // must keep waiting inside the same model step on the pinned read.
    ledger.lock().unwrap().notifications = true;
    fs::remove_file(root.join("work/release")).unwrap();
    let sid = owner
        .call("session_open", json!({"request_id":"after-cancel"}))
        .await
        .unwrap()["session_id"]
        .clone();
    let job = owner.call("turn_start",json!({
        "session_id":sid, "request_id":"fallback", "prompt":"wait","options":{"read_only":true}
    })).await.unwrap();
    let fallback = observer.call(
        "turn_read",
        json!({"session_id":sid,"request_id":"fallback","view":"status","wait_ms":5000}),
    );
    let (outcome, ()) = tokio::join!(fallback, async {
        tokio::time::sleep(Duration::from_millis(550)).await;
        server.kill().await.unwrap();
        tokio::time::sleep(Duration::from_millis(2400)).await;
        let (new_server, new_port) = serve(&binary, &config).await;
        assert_eq!(port, new_port);
        server = new_server;
        fs::write(root.join("work/release"), "done").unwrap();
    });
    let outcome = outcome.unwrap();
    assert_eq!(outcome["turn_id"], job["turn_id"]);
    assert_eq!(outcome["status"], "succeeded");
    {
        let state = ledger.lock().unwrap();
        let observed = state.observations.last().unwrap();
        assert_eq!(observed["fallback"], true);
        assert_eq!(observed["connections"], 1);
        assert!(observed["status_requests"].as_u64().unwrap() >= 3);
    }
    assert_eq!(
        fs::read_to_string(root.join("work/launches"))
            .unwrap()
            .lines()
            .count(),
        3
    );
    observer.runtime.shutdown().await;
    owner.runtime.shutdown().await;
    server.kill().await.unwrap();
}
