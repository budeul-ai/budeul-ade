//! Operator-selected Linux checks. Copy only previously inspected bytes. The
//! sandbox sees neither the live workspace nor a path into the daemon's state.
use super::{Group, Job};
use crate::{
    Result,
    checks::DISABLED,
    config::Config,
    evidence::Capture,
    operation::{Outcome, ProcessEvent, ProcessIo},
    store::Store,
};

use std::{
    fs, io::Read, os::unix::process::CommandExt, path::PathBuf, process::Stdio, sync::mpsc, thread,
    time::Duration,
};

const STAGE: crate::Error = crate::Error::CheckSnapshotUnavailable;
const LIMIT: u64 = 24 * 1024;
const READY: &[u8] = b"ade-check-ready\n";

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
        return Outcome::error("failed", crate::Error::ChecksDisabled);
    };
    let Ok(folder) = stage(&job.cfg, capture, &job.id) else {
        return Outcome::error("failed", STAGE);
    };
    if db.should_stop(&job.cfg, &job.id) != Ok(false)
        || !job.cfg.permits(&job.grant).unwrap_or(false)
    {
        return Outcome::error("failed", crate::Error::LeaseChanged);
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
    let io = CheckOutput {
        target,
        recv,
        log: None,
    };
    super::monitor(job, db, capture, group, io, checks.timeout_seconds)
}

struct CheckOutput<'a> {
    target: &'a str,
    recv: mpsc::Receiver<std::io::Result<Vec<u8>>>,
    log: Option<Vec<u8>>,
}

impl ProcessIo for CheckOutput<'_> {
    fn poll(
        &mut self,
        _job: &Job,
        _db: &Store,
        _capture: &mut Capture,
        wait: Duration,
    ) -> Result<ProcessEvent> {
        Ok(match self.recv.recv_timeout(wait) {
            Ok(Ok(bytes)) if bytes.len() > LIMIT as usize + READY.len() => {
                ProcessEvent::Failed(crate::Error::CheckLogLimit)
            }
            Ok(Ok(bytes)) => {
                self.log = Some(bytes);
                ProcessEvent::Closed
            }
            Err(mpsc::RecvTimeoutError::Timeout) => ProcessEvent::Idle,
            _ => ProcessEvent::Failed(crate::Error::CheckLogFailed),
        })
    }
    fn finish(self, status: std::process::ExitStatus, capture: &mut Capture) -> Outcome {
        let Some(bytes) = self.log.as_deref().and_then(|b| b.strip_prefix(READY)) else {
            return Outcome::error("failed", crate::Error::CheckRunnerFailed);
        };
        let mut outcome = match status.code() {
            Some(0) => Outcome::success(),
            Some(126..=255) | None => Outcome::error("failed", crate::Error::CheckRunnerFailed),
            _ => Outcome::error("failed", crate::Error::TestFailed),
        };
        outcome.exit_code = status.code();
        capture.check_log(self.target, bytes);
        outcome
    }
}
