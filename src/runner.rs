//! A supervisor is a short-lived, independent process. It owns a process group,
//! monitors a cancellation record, and stores the result even if HTTP disappears.
pub mod check;
mod permissions;
mod stream;

use crate::{
    Result,
    config::{Config, Grant, SETUP_TOKEN},
    evidence::{Capture, Evidence},
    launcher::Launcher,
    store::{self, Outcome, Store},
};
use nix::{
    errno::Errno,
    sys::signal::{Signal, killpg},
    unistd::Pid,
};
use rustix::process::{WaitId, WaitIdOptions, waitid};
use serde::{Deserialize, Serialize};
use std::{
    env, fs,
    io::{self, Read, Write},
    os::unix::{
        fs::{DirBuilderExt, MetadataExt},
        process::CommandExt,
    },
    path::PathBuf,
    process::{Child, Command, ExitStatus, Stdio},
    sync::mpsc::{self, RecvTimeoutError},
    thread,
    time::{Duration, Instant},
};

#[derive(Serialize, Deserialize)]
struct Job {
    cfg: Config,
    launcher: Launcher,
    grant: Grant,
    id: String,
    prompt: String,
}

pub fn launch(cfg: &Config, grant: Grant, id: &str, prompt: String) -> Result<()> {
    let job = Job {
        cfg: cfg.clone(),
        launcher: cfg.launcher.clone().ok_or("launcher_unavailable")?,
        grant,
        id: id.into(),
        prompt,
    };
    let mut child = Command::new(env::current_exe().map_err(|_| "supervisor_unavailable")?)
        .arg("__supervise")
        .env_clear()
        .current_dir(&cfg.state_dir)
        .process_group(0)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| "supervisor_unavailable")?;
    // Close the private pipe at EOF. No prompt in argv, environment or SQLite.
    thread::Builder::new()
        .name("supervisor-reaper".into())
        .spawn(move || {
            if let Some(mut pipe) = child.stdin.take() {
                let _ = serde_json::to_writer(&mut pipe, &job);
            }
            let _ = child.wait();
        })
        .map_err(|_| "supervisor_unavailable")?;
    Ok(())
}

pub fn supervise() -> Result<()> {
    let input = io::stdin().lock().take(1024 * 1024);
    let mut job: Job = serde_json::from_reader(input).map_err(|_| "invalid_job")?;
    // Config omits the launcher for ordinary config files. Restore the
    // pinned identity delivered separately through the private job pipe.
    job.cfg.launcher = Some(job.launcher.clone());
    // A previous supervisor can retain the lock briefly after its last commit.
    let start = Instant::now();
    let _exclusive = loop {
        if let Some(guard) = store::lock(&job.cfg, "execution.lock")? {
            break guard;
        }
        if start.elapsed() > Duration::from_secs(2) {
            return Err("workspace_busy");
        }
        thread::sleep(Duration::from_millis(10));
    };
    let mut db = Store::connect(&job.cfg)?;
    loop {
        let (session, resume) = db.claim(&job.cfg, &job.grant, &job.id, &job.prompt)?;
        let id = &job.id;
        let cfg = &job.cfg;
        let mut capture = match Capture::begin(cfg) {
            Ok(capture) => capture,
            Err(code) => {
                return db
                    .finish(cfg, id, Outcome::error("failed", code), Evidence::default())
                    .map(|_| ());
            }
        };
        if let Err(code) = db.verify_start(cfg, &capture) {
            return db
                .finish(cfg, id, Outcome::error("failed", code), Evidence::default())
                .map(|_| ());
        }
        let prompt = std::mem::take(&mut job.prompt);
        let check = db.prepare_check(id, &capture)?;
        let mut outcome = if let Some(target) = check.as_deref() {
            check::run(&job, target, &db, &mut capture)
        } else {
            run(&job, prompt, &db, &session, resume.as_deref(), &mut capture)
        };
        if outcome
            .answer
            .as_deref()
            .is_some_and(|a| !capture.filter.safe(a))
        {
            outcome = Outcome::error("failed", "sensitive_output_withheld");
        }
        let mut evidence = capture.finish(cfg, outcome.status != "unknown");
        // Isolated checks cannot edit the source. A concurrent outside edit
        // must never be exported as a change made by the test runner.
        if check.is_some() && evidence.before != evidence.after {
            evidence = Evidence {
                withheld: true,
                ..Evidence::default()
            };
        }
        let Some((grant, next)) = db.finish(cfg, id, outcome, evidence)? else {
            return Ok(());
        };
        job.grant = grant;
        job.id = next.id;
        job.prompt = next.prompt;
    }
}

fn home(cfg: &Config, session: &str, resume: bool) -> Result<PathBuf> {
    let path = cfg.runner_home.join(session);
    if !resume {
        fs::DirBuilder::new()
            .mode(0o700)
            .create(&path)
            .map_err(|_| "home_create_failed")?;
    }
    let meta = fs::symlink_metadata(&path).map_err(|_| "session_home_missing")?;
    if !meta.is_dir()
        || meta.mode() & 0o077 != 0
        || meta.uid() != nix::unistd::Uid::effective().as_raw()
    {
        return Err("invalid_session_home");
    }
    Ok(path)
}

fn spawn_cli(
    job: &Job,
    session: &str,
    resume: Option<&str>,
    capture: &Capture,
    options: &crate::execution::Options,
) -> Result<(Child, crate::extensions::Inputs)> {
    let cfg = &job.cfg;
    let home = home(cfg, session, resume.is_some())?;
    let (file, program) = job.launcher.verified(&cfg.claude_path)?;
    // Bare mode ignores setup tokens. Only the private operator file selects
    // subscription auth. All tool, session and permission controls stay fixed.
    let mode = if capture.model_env.contains_key(SETUP_TOKEN) {
        "--safe-mode"
    } else {
        "--bare"
    };
    let mut cmd = Command::new(program);
    cmd.current_dir(&cfg.workspace)
        .env_clear()
        .env("HOME", &home)
        .env("CLAUDE_CONFIG_DIR", home.join(".claude"))
        .env("PATH", "/usr/local/bin:/usr/bin:/bin")
        .env("LANG", "en_US.UTF-8")
        .env("SHELL", "/bin/bash")
        .env("CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC", "1")
        .envs(&capture.model_env)
        .args([
            "-p",
            "--output-format",
            "stream-json",
            "--verbose",
            "--restricted",
            "--strict-mcp-config",
        ]);
    if options.native(cfg)? {
        cmd.args(["--setting-sources", ""]);
    } else {
        cmd.arg(mode);
    }
    let mut inputs = crate::extensions::Inputs::default();
    inputs.configure(cfg, options, &mut cmd)?;
    options.apply(cfg, &mut cmd)?;
    if let Some(id) = resume {
        // Claude Code remembers the previous turn's model on --resume. Clear a
        // one-turn choice without overriding the operator's model environment.
        if options.model.is_none()
            && !cfg.execution.models.is_empty()
            && !capture.model_env.contains_key("ANTHROPIC_MODEL")
        {
            cmd.args(["--model", "default"]);
        }
        cmd.args(["--resume", id]);
    }
    cmd.process_group(0)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let child = cmd.spawn().map_err(|_| "cli_unavailable");
    drop(file);
    Ok((child?, inputs))
}

fn run(
    job: &Job,
    prompt: String,
    db: &Store,
    session: &str,
    resume: Option<&str>,
    capture: &mut Capture,
) -> Outcome {
    if db.should_stop(&job.cfg, &job.id) != Ok(false)
        || !job.cfg.lease().is_ok_and(|lease| lease.permits(&job.grant))
    {
        return Outcome::error("failed", "lease_changed");
    }
    let options = match db.options(&job.id) {
        Ok(o) => o,
        Err(e) => return Outcome::error("failed", e),
    };
    let (child, _inputs) = match spawn_cli(job, session, resume, capture, &options) {
        Ok(child) => child,
        Err(code) => return Outcome::error("failed", code),
    };
    let mut group = Group::new(child);
    let mut stdin = group.child.stdin.take().expect("piped stdin");
    let stdout = group.child.stdout.take().expect("piped stdout");
    let (send, recv) = mpsc::sync_channel(8);
    thread::spawn(move || stream::read(stdout, send));
    let manual = options.permission_mode == Some(crate::execution::Mode::Manual);
    let mut channel = permissions::Channel::default();
    let (writer, inputs) = mpsc::sync_channel::<serde_json::Value>(16);
    let mut pipe = manual.then_some(writer);
    let submitted = thread::spawn(move || -> io::Result<()> {
        if !manual {
            return stdin.write_all(prompt.as_bytes());
        }
        let user = serde_json::json!({"type":"user","message":{"role":"user","content":prompt}});
        for frame in std::iter::once(user).chain(inputs) {
            serde_json::to_writer(&mut stdin, &frame)?;
            stdin.write_all(b"\n")?;
            stdin.flush()?;
        }
        Ok(())
    });
    let deadline = Instant::now()
        + Duration::from_secs(options.timeout_seconds.unwrap_or(job.cfg.timeout_seconds));
    let mut next_check = Instant::now();
    let mut output = stream::Transcript::new(resume);
    let mut eof = false;
    let mut quiet_after_exit = None;
    loop {
        if Instant::now() >= deadline {
            return group.stop("failed", "time_limit");
        }
        if Instant::now() >= next_check {
            match db.should_stop(&job.cfg, &job.id) {
                Ok(false) => (),
                Ok(true) => return group.stop("cancelled", "cancelled"),
                Err(_) => return group.stop("failed", "lease_or_storage_lost"),
            }
            if let Some(writer) = &pipe
                && let Err(error) = channel.flush(job, db, writer)
            {
                return group.stop("failed", error);
            }
            next_check = Instant::now() + Duration::from_millis(150);
        }
        if !eof {
            // A grandchild can inherit stdout indefinitely. Observe the leader
            // even before EOF and remove remaining members of its process group.
            if group.sweep_on_exit().is_err() {
                return group.stop("unknown", "process_group_unconfirmed");
            }
            match recv.recv_timeout(Duration::from_millis(40)) {
                Ok(Ok(frame)) => {
                    quiet_after_exit = None;
                    if let Some(writer) = &pipe
                        && matches!(
                            frame["type"].as_str(),
                            Some("control_request" | "control_cancel_request")
                        )
                    {
                        if let Err(e) = channel.accept(job, db, &capture.filter, &frame, writer) {
                            return group.stop("failed", e);
                        }
                        continue;
                    }
                    if frame["type"] == "result" {
                        pipe.take();
                    }
                    capture.observe(&job.cfg, &frame);
                    match output.accept(frame, &capture.filter) {
                        Ok(Some((kind, text))) => {
                            if db.progress(&job.id, kind, &text).is_err() {
                                return group.stop("unknown", "progress_storage_failed");
                            }
                        }
                        Ok(None) => (),
                        Err(error) => return group.stop("unknown", error),
                    }
                }
                Ok(Err(error)) => return group.stop("unknown", error),
                Err(RecvTimeoutError::Timeout) => {
                    if group.swept
                        && quiet_after_exit.get_or_insert_with(Instant::now).elapsed()
                            > Duration::from_secs(2)
                    {
                        return group.stop("unknown", "unclosed_output");
                    }
                }
                Err(RecvTimeoutError::Disconnected) => eof = true,
            }
            continue;
        }
        match group.exited() {
            Ok(Some(status)) => {
                pipe.take();
                if !matches!(submitted.join(), Ok(Ok(()))) {
                    return Outcome::error("unknown", "input_interrupted");
                }
                return output.finish(status);
            }
            Ok(None) => thread::sleep(Duration::from_millis(20)),
            Err(_) => return Outcome::error("unknown", "process_group_unconfirmed"),
        }
    }
}

// Only signal the process group of the unreaped child we just created. Once
// reaped, a PID is never a durable capability. Detached processes require an
// OS sandbox or cgroup owned by the deployment, outside this process group.
struct Group {
    child: Child,
    pid: Pid,
    reaped: bool,
    swept: bool,
}
impl Group {
    fn new(child: Child) -> Self {
        let pid = Pid::from_raw(child.id() as i32);
        Self {
            child,
            pid,
            reaped: false,
            swept: false,
        }
    }

    /// WNOWAIT pins the leader's PID until all group signals have been sent.
    fn sweep_on_exit(&mut self) -> Result<bool> {
        if self.reaped {
            return Err("child_already_reaped");
        }
        if self.swept {
            return Ok(true);
        }
        let options = WaitIdOptions::EXITED | WaitIdOptions::NOHANG | WaitIdOptions::NOWAIT;
        let child = WaitId::Pid(rustix::process::Pid::from_child(&self.child));
        match waitid(child, options) {
            Ok(None) | Err(rustix::io::Errno::INTR) => return Ok(false),
            Err(rustix::io::Errno::CHILD) => {
                self.reaped = true;
                return Err("child_not_owned");
            }
            Err(_) => return Err("wait_failed"),
            Ok(Some(_)) => (),
        }
        match killpg(self.pid, Signal::SIGKILL) {
            // Darwin reports EPERM if only the zombie leader remains.
            // Completion still requires a vanished group after reaping.
            Ok(()) | Err(Errno::ESRCH | Errno::EPERM) => {
                self.swept = true;
                Ok(true)
            }
            Err(_) => Err("group_stop_failed"),
        }
    }

    fn exited(&mut self) -> Result<Option<ExitStatus>> {
        if !self.sweep_on_exit()? {
            return Ok(None);
        }
        let status = self.child.wait().map_err(|_| "wait_failed")?;
        self.reaped = true;
        // A zero-signal existence probe is conservative if an unrelated PID
        // happens to reuse the number. Never send a terminating signal now.
        for _ in 0..20 {
            if killpg(self.pid, None) == Err(Errno::ESRCH) {
                return Ok(Some(status));
            }
            thread::sleep(Duration::from_millis(25));
        }
        Err("descendants_unconfirmed")
    }

    fn stop(&mut self, status: &'static str, reason: &'static str) -> Outcome {
        if self.reaped {
            return Outcome::error("unknown", "child_not_owned");
        }
        let _ = killpg(self.pid, Signal::SIGTERM);
        thread::sleep(Duration::from_millis(250));
        let _ = killpg(self.pid, Signal::SIGKILL);
        for _ in 0..40 {
            match self.exited() {
                Ok(Some(_)) => return Outcome::error(status, reason),
                Ok(None) => thread::sleep(Duration::from_millis(25)),
                Err(_) => break,
            }
        }
        Outcome::error("unknown", "process_group_unconfirmed")
    }
}
impl Drop for Group {
    fn drop(&mut self) {
        if !self.reaped {
            let _ = killpg(self.pid, Signal::SIGKILL);
            let _ = self.child.try_wait();
        }
    }
}
