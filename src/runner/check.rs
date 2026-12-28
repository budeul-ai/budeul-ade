//! Two distinct Linux sandbox inputs share the same bounded process monitor.
//! Checks receive a staged snapshot. Commands get a read-only workspace.
use super::{Group, Job};
use crate::{
    Result,
    checks::{DISABLED, OUTPUT_LIMIT},
    config::Config,
    evidence::Capture,
    operation::{Outcome, ProcessEvent, ProcessIo},
    store::Store,
};

use std::{
    fs,
    io::Read,
    os::unix::process::CommandExt,
    path::PathBuf,
    process::{Command, Stdio},
    sync::mpsc,
    thread,
    time::Duration,
};

const STAGE: crate::Error = crate::Error::CheckSnapshotUnavailable;
#[derive(Clone, Copy)]
enum Task<'a> {
    Check(&'a str),
    Command,
}

impl Task<'_> {
    fn marker(self) -> &'static [u8] {
        match self {
            Self::Check(_) => b"ade-check-ready\n",
            Self::Command => b"ade-command-ready\n",
        }
    }
    fn unavailable(self) -> crate::Error {
        match self {
            Self::Check(_) => DISABLED,
            Self::Command => crate::Error::CommandIsolationUnavailable,
        }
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
        return Outcome::error("failed", crate::Error::ChecksDisabled);
    };
    let Ok(folder) = stage(&job.cfg, capture, &job.id) else {
        return Outcome::error("failed", STAGE);
    };
    // The shell program is constant. An exact operator allowlist picks argv[1].
    let mut cmd = checks.sandbox();
    cmd.arg("--ro-bind")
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
        .arg(format!("/usr/local/bin/{target}"));
    run_isolated(
        job,
        db,
        capture,
        cmd,
        Task::Check(target),
        checks.timeout_seconds,
    )
}

pub(super) fn command(job: &Job, script: &str, db: &Store, capture: &mut Capture) -> Outcome {
    let Some(policy) = job.cfg.commands.as_ref() else {
        return Outcome::error("failed", crate::Error::CommandsDisabled);
    };
    let cmd = match policy.command(&job.cfg.workspace, script) {
        Ok(cmd) => cmd,
        Err(e) => return Outcome::error("failed", e),
    };
    run_isolated(job, db, capture, cmd, Task::Command, policy.timeout_seconds)
}

fn run_isolated(
    job: &Job,
    db: &Store,
    capture: &mut Capture,
    mut cmd: Command,
    task: Task<'_>,
    timeout: u64,
) -> Outcome {
    if db.should_stop(&job.cfg, &job.id) != Ok(false)
        || !job.cfg.permits(&job.grant).unwrap_or(false)
    {
        return Outcome::error("failed", crate::Error::LeaseChanged);
    }
    let child = cmd.stdout(Stdio::piped()).process_group(0).spawn();
    let Ok(child) = child else {
        return Outcome::error("failed", task.unavailable());
    };
    let mut group = Group::new(child);
    let stdout = group.child.stdout.take().expect("piped stdout");
    let (send, recv) = mpsc::channel();
    let limit = OUTPUT_LIMIT + task.marker().len();
    thread::spawn(move || {
        let mut log = Vec::new();
        let result = stdout
            .take(limit as u64 + 1)
            .read_to_end(&mut log)
            .map(|_| log);
        let _ = send.send(result);
    });
    let io = Output {
        task,
        recv,
        log: None,
    };
    super::monitor(job, db, capture, group, io, timeout)
}

struct Output<'a> {
    task: Task<'a>,
    recv: mpsc::Receiver<std::io::Result<Vec<u8>>>,
    log: Option<Vec<u8>>,
}

impl ProcessIo for Output<'_> {
    fn poll(
        &mut self,
        _job: &Job,
        _db: &Store,
        _capture: &mut Capture,
        wait: Duration,
    ) -> Result<ProcessEvent> {
        Ok(match self.recv.recv_timeout(wait) {
            Ok(Ok(bytes)) if bytes.len() > OUTPUT_LIMIT + self.task.marker().len() => {
                ProcessEvent::Failed(match self.task {
                    Task::Check(_) => crate::Error::CheckLogLimit,
                    Task::Command => crate::Error::CommandOutputLimit,
                })
            }
            Ok(Ok(bytes)) => {
                self.log = Some(bytes);
                ProcessEvent::Closed
            }
            Err(mpsc::RecvTimeoutError::Timeout) => ProcessEvent::Idle,
            _ => ProcessEvent::Failed(match self.task {
                Task::Check(_) => crate::Error::CheckLogFailed,
                Task::Command => crate::Error::CommandOutputFailed,
            }),
        })
    }
    fn finish(self, status: std::process::ExitStatus, capture: &mut Capture) -> Outcome {
        let Some(bytes) = self
            .log
            .as_deref()
            .and_then(|b| b.strip_prefix(self.task.marker()))
        else {
            return Outcome::error(
                "failed",
                match self.task {
                    Task::Command => self.task.unavailable(),
                    Task::Check(_) => crate::Error::CheckRunnerFailed,
                },
            );
        };
        let Task::Check(target) = self.task else {
            // The common supervisor checks the entire output for sensitive
            // data before storing it, including text from non-zero exits.
            let Ok(text) = std::str::from_utf8(bytes) else {
                let mut result = Outcome::error("failed", crate::Error::CommandOutputFailed);
                result.exit_code = status.code();
                return result;
            };
            let mut result = if status.success() {
                Outcome::success()
            } else {
                Outcome::error("failed", crate::Error::CommandFailed)
            };
            result.exit_code = status.code();
            result.answer = Some(text.to_owned());
            return result;
        };
        let mut outcome = match status.code() {
            Some(0) => Outcome::success(),
            Some(126..=255) | None => Outcome::error("failed", crate::Error::CheckRunnerFailed),
            _ => Outcome::error("failed", crate::Error::TestFailed),
        };
        outcome.exit_code = status.code();
        capture.check_log(target, bytes);
        outcome
    }
}
