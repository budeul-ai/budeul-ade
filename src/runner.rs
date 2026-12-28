//! A supervisor is a short-lived, independent process. It owns a process group,
//! monitors a cancellation record, and stores the result even if HTTP disappears.
pub mod check;
use crate::integrations;

use crate::{
    Result,
    config::{Config, Grant},
    evidence::{Capture, Evidence},
    operation::{Conversation, Job, Kind, Outcome, ProcessEvent, ProcessIo},
    store::{self, Store},
};
use nix::{
    errno::Errno,
    sys::signal::{Signal, killpg},
    unistd::Pid,
};
use rustix::process::{WaitId, WaitIdOptions, waitid};

use std::{
    env,
    io::{self, Read},
    os::unix::process::CommandExt,
    process::{Child, Command, ExitStatus, Stdio},
    thread,
    time::{Duration, Instant},
};

pub fn launch(cfg: Config, grant: Grant, id: String, prompt: String) -> Result<()> {
    let job = Job {
        launcher: cfg
            .launcher
            .clone()
            .ok_or(crate::Error::LauncherUnavailable)?,
        grant,
        id,
        discovery_revision: cfg.discovery_revision.clone(),
        cfg,
        prompt,
    };
    let mut child =
        Command::new(env::current_exe().map_err(|_| crate::Error::SupervisorUnavailable)?)
            .arg("__supervise")
            .env_clear()
            .current_dir(&job.cfg.state_dir)
            .process_group(0)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|_| crate::Error::SupervisorUnavailable)?;
    // Close the private pipe at EOF. No prompt in argv, environment or SQLite.
    thread::Builder::new()
        .name("supervisor-reaper".into())
        .spawn(move || {
            if let Some(mut pipe) = child.stdin.take() {
                let _ = serde_json::to_writer(&mut pipe, &job);
            }
            let _ = child.wait();
        })
        .map_err(|_| crate::Error::SupervisorUnavailable)?;
    Ok(())
}

pub fn supervise() -> Result<()> {
    let input = io::stdin().lock().take(1024 * 1024);
    let mut job: Job = serde_json::from_reader(input).map_err(|_| crate::Error::InvalidJob)?;
    // Config omits the launcher for ordinary config files. Restore the
    // pinned identity delivered separately through the private job pipe.
    job.cfg.launcher = Some(job.launcher.clone());
    job.cfg.discovery_revision = job.discovery_revision.take();
    // A previous supervisor can retain the lock briefly after its last commit.
    let start = Instant::now();
    let _exclusive = loop {
        if let Some(guard) = store::lock(&job.cfg, "execution.lock")? {
            break guard;
        }
        if start.elapsed() > Duration::from_secs(2) {
            return Err(crate::Error::WorkspaceBusy);
        }
        thread::sleep(Duration::from_millis(10));
    };
    let mut db = Store::connect(&job.cfg)?;
    loop {
        let conversation = db.claim(&job.cfg, &job.grant, &job.id, &job.prompt)?;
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
        let kind = db.prepare_operation(id, &capture)?;
        let mut outcome = match kind {
            Kind::Coding => run(&job, prompt, &db, &conversation, &mut capture),
            Kind::Check => check::run(&job, &prompt, &db, &mut capture),
            Kind::Command => check::command(&job, &prompt, &db, &mut capture),
        };
        if outcome
            .answer
            .as_deref()
            .is_some_and(|a| !capture.filter.safe(a))
        {
            let exit_code = outcome.exit_code;
            outcome = Outcome::error("failed", crate::Error::SensitiveOutputWithheld);
            if kind == Kind::Command {
                // Output policy cannot erase a confirmed command exit.
                outcome.exit_code = exit_code;
            }
        }
        let mut evidence = capture.finish(cfg, outcome.status != "unknown");
        // Isolated checks and commands cannot edit the source. A concurrent outside edit
        // must never be exported as a change made by the test runner.
        if kind != Kind::Coding && evidence.before != evidence.after {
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

fn run(
    job: &Job,
    prompt: String,
    db: &Store,
    conversation: &Conversation,
    capture: &mut Capture,
) -> Outcome {
    if db.should_stop(&job.cfg, &job.id) != Ok(false)
        || !job.cfg.permits(&job.grant).unwrap_or(false)
    {
        return Outcome::error("failed", crate::Error::LeaseChanged);
    }
    let options = match db.options(&job.id, &job.cfg) {
        Ok(o) => o,
        Err(e) => return Outcome::error("failed", e),
    };
    let (child, connection) = match integrations::launch(job, conversation, capture, &options) {
        Ok(child) => child,
        Err(code) => return Outcome::error("failed", code),
    };
    let mut group = Group::new(child);
    let io = connection.attach(&mut group.child, prompt);
    monitor(job, db, capture, group, io, options.timeout_seconds)
}

fn monitor(
    job: &Job,
    db: &Store,
    capture: &mut Capture,
    mut group: Group,
    mut io: impl ProcessIo,
    seconds: u64,
) -> Outcome {
    let deadline = Instant::now() + Duration::from_secs(seconds);
    let mut next_check = Instant::now();

    let mut eof = false;
    let mut quiet_after_exit = None;
    loop {
        if Instant::now() >= deadline {
            return group.stop("failed", crate::Error::TimeLimit);
        }
        if Instant::now() >= next_check {
            match db.should_stop(&job.cfg, &job.id) {
                Ok(false) => (),
                Ok(true) => return group.stop("cancelled", crate::Error::Cancelled),
                Err(_) => return group.stop("failed", crate::Error::LeaseOrStorageLost),
            }
            if let Err(error) = io.service(job, db) {
                return group.stop("failed", error);
            }
            next_check = Instant::now() + Duration::from_millis(150);
        }
        if !eof {
            // A grandchild can inherit stdout indefinitely. Observe the leader
            // even before EOF and remove remaining members of its process group.
            if group.sweep_on_exit().is_err() {
                return group.stop("unknown", crate::Error::ProcessGroupUnconfirmed);
            }
            match io.poll(job, db, capture, Duration::from_millis(40)) {
                Ok(ProcessEvent::Progress(kind, text)) => {
                    quiet_after_exit = None;
                    if db.progress(&job.id, kind, &text).is_err() {
                        return group.stop("unknown", crate::Error::ProgressStorageFailed);
                    }
                }
                Ok(ProcessEvent::Consumed) => quiet_after_exit = None,
                Ok(ProcessEvent::Closed) => eof = true,
                Ok(ProcessEvent::Failed(error)) => return group.stop("failed", error),
                Ok(ProcessEvent::Idle) => {
                    if group.swept
                        && quiet_after_exit.get_or_insert_with(Instant::now).elapsed()
                            > Duration::from_secs(2)
                    {
                        return group.stop("unknown", crate::Error::UnclosedOutput);
                    }
                }
                Err(crate::Error::Cancelled) => {
                    return group.stop("cancelled", crate::Error::Cancelled);
                }
                Err(error) => return group.stop("unknown", error),
            }
            continue;
        }
        match group.exited() {
            Ok(Some(status)) => {
                return io.finish(status, capture);
            }
            Ok(None) => thread::sleep(Duration::from_millis(20)),
            Err(_) => return Outcome::error("unknown", crate::Error::ProcessGroupUnconfirmed),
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
            return Err(crate::Error::ChildAlreadyReaped);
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
                return Err(crate::Error::ChildNotOwned);
            }
            Err(_) => return Err(crate::Error::WaitFailed),
            Ok(Some(_)) => (),
        }
        match killpg(self.pid, Signal::SIGKILL) {
            // Darwin reports EPERM if only the zombie leader remains.
            // Completion still requires a vanished group after reaping.
            Ok(()) | Err(Errno::ESRCH | Errno::EPERM) => {
                self.swept = true;
                Ok(true)
            }
            Err(_) => Err(crate::Error::GroupStopFailed),
        }
    }

    fn exited(&mut self) -> Result<Option<ExitStatus>> {
        if !self.sweep_on_exit()? {
            return Ok(None);
        }
        let status = self.child.wait().map_err(|_| crate::Error::WaitFailed)?;
        self.reaped = true;
        // A zero-signal existence probe is conservative if an unrelated PID
        // happens to reuse the number. Never send a terminating signal now.
        for _ in 0..20 {
            if killpg(self.pid, None) == Err(Errno::ESRCH) {
                return Ok(Some(status));
            }
            thread::sleep(Duration::from_millis(25));
        }
        Err(crate::Error::DescendantsUnconfirmed)
    }

    fn stop(&mut self, status: &'static str, reason: crate::Error) -> Outcome {
        if self.reaped {
            return Outcome::error("unknown", crate::Error::ChildNotOwned);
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
        Outcome::error("unknown", crate::Error::ProcessGroupUnconfirmed)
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
