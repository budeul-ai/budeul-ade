//! Operator-selected Linux checks. Copy only previously inspected bytes. The
//! sandbox sees neither the live workspace nor a path into the daemon's state.
use super::{Group, Job};
use crate::{
    Result,
    config::Config,
    evidence::Capture,
    launcher::Launcher,
    store::{Outcome, Store},
};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::Read,
    os::unix::process::CommandExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

const BWRAP: &str = "/usr/bin/bwrap";
const DISABLED: &str = "check_isolation_unavailable";
const STAGE: &str = "check_snapshot_unavailable";
const LIMIT: u64 = 24 * 1024;
const READY: &[u8] = b"ade-check-ready\n";

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Checks {
    pub root: PathBuf,
    pub targets: Vec<String>,
    pub timeout_seconds: u64,
}

impl Checks {
    pub fn validate(&self, cfg: &Config, config: &Path) -> Result<()> {
        if !cfg!(target_os = "linux") {
            return Err(DISABLED);
        }
        if cfg.evidence_files.is_empty()
            || self.targets.is_empty()
            || self.targets.len() > 8
            || !(1..=86400).contains(&self.timeout_seconds)
            || !self.root.is_absolute()
            || !self.root.canonicalize().is_ok_and(|v| v == self.root)
        {
            return Err("invalid_check_configuration");
        }
        for path in [
            cfg.workspace.as_path(),
            &cfg.state_dir,
            &cfg.runner_home,
            config,
            &cfg.lease_file,
            &cfg.claude_path,
        ]
        .into_iter()
        .chain(cfg.model_env_file.as_deref())
        {
            let path = path.canonicalize().map_err(|_| DISABLED)?;
            if path.starts_with(&self.root) || self.root.starts_with(path) {
                return Err("overlapping_directories");
            }
        }
        for name in &self.targets {
            if !crate::config::valid_test_name(name) {
                return Err("invalid_test_command");
            }
            Launcher::pin(&self.root.join("usr/local/bin").join(name))?;
        }
        Launcher::pin(Path::new(BWRAP))?;
        let ok = self
            .sandbox()
            .args(["/bin/sh", "-c", "exit 0"])
            .stdout(Stdio::null())
            .status();
        if !ok.is_ok_and(|s| s.success()) {
            return Err(DISABLED);
        }
        Ok(())
    }

    fn sandbox(&self) -> Command {
        let mut cmd = Command::new(BWRAP);
        cmd.env_clear()
            .current_dir("/")
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .args([
                "--die-with-parent",
                "--unshare-all",
                "--unshare-user",
                "--disable-userns",
                "--cap-drop",
                "ALL",
                "--clearenv",
                "--ro-bind",
            ])
            .arg(&self.root)
            .args([
                "/",
                "--dev",
                "/dev",
                "--proc",
                "/proc",
                "--size",
                "67108864",
                "--tmpfs",
                "/tmp",
                "--setenv",
                "HOME",
                "/tmp",
                "--setenv",
                "PATH",
                "/usr/local/bin:/usr/bin:/bin",
            ]);
        cmd
    }
}

struct Stage(PathBuf);
impl Drop for Stage {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn stage(cfg: &Config, capture: &Capture, id: &str) -> Result<Stage> {
    let path = cfg.state_dir.join(format!("check-{id}"));
    fs::create_dir(&path).map_err(|_| STAGE)?;
    let folder = Stage(path);
    for (name, text) in capture.files()? {
        let Some(text) = text else { continue };
        let path = folder.0.join(name);
        fs::create_dir_all(path.parent().ok_or(STAGE)?).map_err(|_| STAGE)?;
        fs::write(path, text).map_err(|_| STAGE)?;
    }
    Ok(folder)
}

pub(super) fn run(job: &Job, target: &str, db: &Store, capture: &mut Capture) -> Outcome {
    let Some(checks) = job
        .cfg
        .checks
        .as_ref()
        .filter(|c| c.targets.iter().any(|t| t == target))
    else {
        return Outcome::error("failed", "checks_disabled");
    };
    let Ok(folder) = stage(&job.cfg, capture, &job.id) else {
        return Outcome::error("failed", STAGE);
    };
    if db.should_stop(&job.cfg, &job.id) != Ok(false)
        || !job.cfg.lease().is_ok_and(|l| l.permits(&job.grant))
    {
        return Outcome::error("failed", "lease_changed");
    }
    // The shell program is constant. An exact operator allowlist picks argv[1].
    let child = checks
        .sandbox()
        .arg("--ro-bind")
        .arg(&folder.0)
        .args([
            "/workspace",
            "--chdir",
            "/workspace",
            "/bin/sh",
            "-c",
            r#"printf 'ade-check-ready\n'; exec "$1" 2>&1"#,
            "check",
        ])
        .arg(format!("/usr/local/bin/{target}"))
        .stdout(Stdio::piped())
        .process_group(0)
        .spawn();
    let Ok(child) = child else {
        return Outcome::error("failed", DISABLED);
    };
    let mut group = Group::new(child);
    let stdout = group.child.stdout.take().expect("piped stdout");
    let (send, recv) = mpsc::channel();
    thread::spawn(move || {
        let mut log = Vec::new();
        let result = stdout
            .take(LIMIT + READY.len() as u64 + 1)
            .read_to_end(&mut log)
            .map(|_| log);
        let _ = send.send(result);
    });
    let deadline = Instant::now() + Duration::from_secs(checks.timeout_seconds);
    let mut log = None;
    loop {
        if Instant::now() >= deadline {
            return group.stop("failed", "time_limit");
        }
        match db.should_stop(&job.cfg, &job.id) {
            Ok(false) => (),
            Ok(true) => return group.stop("cancelled", "cancelled"),
            Err(_) => return group.stop("failed", "lease_or_storage_lost"),
        }
        if log.is_none() {
            match recv.recv_timeout(Duration::from_millis(80)) {
                Ok(Ok(bytes)) if bytes.len() > LIMIT as usize + READY.len() => {
                    return group.stop("failed", "check_log_limit");
                }
                Ok(Ok(bytes)) => log = Some(bytes),
                Err(mpsc::RecvTimeoutError::Timeout) => continue,
                _ => return group.stop("failed", "check_log_failed"),
            }
        }
        match group.exited() {
            Ok(Some(status)) => {
                let Some(bytes) = log.as_deref().and_then(|b| b.strip_prefix(READY)) else {
                    return Outcome::error("failed", "check_runner_failed");
                };
                let mut outcome = match status.code() {
                    Some(0) => Outcome::success(),
                    Some(126..=255) | None => Outcome::error("failed", "check_runner_failed"),
                    _ => Outcome::error("failed", "test_failed"),
                };
                outcome.exit_code = status.code();
                capture.check_log(target, bytes);
                return outcome;
            }
            Ok(None) => thread::sleep(Duration::from_millis(40)),
            Err(_) => return Outcome::error("unknown", "process_group_unconfirmed"),
        }
    }
}
