//! Claude Code wire protocol, command options, session homes and provider evidence.
//! The supervisor owns timeouts, cancellation, leases and the process group.
pub const ID: &str = "claude_code";

pub mod catalog;
pub mod extensions;
mod observations;
mod permissions;
mod profile;
mod stream;

use crate::{
    Result,
    config::{Config, SETUP_TOKEN, Tools},
    evidence::Capture,
    execution::{Effort, Mode, ResolvedExecution},
    operation::{Conversation, Job, Outcome, ProcessEvent, ProcessIo},
    store::Store,
};
use serde_json::Value;
use std::{
    fs,
    io::{self, Write},
    os::unix::{
        fs::{DirBuilderExt, MetadataExt},
        process::CommandExt,
    },
    path::PathBuf,
    process::{Child, Command, ExitStatus, Stdio},
    sync::mpsc,
    thread,
};

impl ResolvedExecution {
    pub fn apply(&self, cfg: &Config, cmd: &mut Command) -> Result<()> {
        let readonly = self.read_only;
        let mut tools = vec!["Read", "Grep", "Glob"];
        if !readonly {
            tools.extend(["Edit", "Write"]);
        }
        let mut allowed: Vec<String> = tools[..3].iter().map(|v| v.to_string()).collect();
        // Mode-specific auto approval must never turn a named test rule into a shell.
        let mode = self.permission_mode;
        if mode == Mode::DontAsk {
            allowed.extend(tools[3..].iter().map(|v| v.to_string()));
        }
        if mode == Mode::DontAsk
            && !cfg.test_commands.is_empty()
            && (!readonly || cfg.tools == Tools::Read)
        {
            tools.push("Bash");
            allowed.extend(cfg.test_commands.iter().map(|name| format!("Bash({name})")));
        }
        if mode == Mode::Manual {
            cmd.args([
                "--input-format",
                "stream-json",
                "--permission-prompt-tool",
                "stdio",
            ]);
        }
        cmd.env("BUDEUL_ADE_ACCESS", if readonly { "read" } else { "edit" });
        cmd.arg("--permission-mode")
            .arg(match mode {
                Mode::DontAsk => "dontAsk",
                Mode::Plan => "plan",
                Mode::AcceptEdits => "acceptEdits",
                Mode::Auto => "auto",
                Mode::Manual => "manual",
            })
            .arg("--max-turns")
            .arg(self.max_turns.to_string());
        if let Some(model) = &self.model {
            cmd.arg("--model").arg(
                cfg.execution
                    .models
                    .get(model)
                    .ok_or(crate::Error::ModelUnavailable)?,
            );
        }
        if let Some(e) = self.effort {
            cmd.arg("--effort").arg(match e {
                Effort::Low => "low",
                Effort::Medium => "medium",
                Effort::High => "high",
                Effort::Xhigh => "xhigh",
                Effort::Max => "max",
            });
        }
        if let Some(amount) = self.max_budget_usd {
            cmd.arg("--max-budget-usd").arg(amount.to_string());
        }
        let skills = self.skill_rules(cfg)?;
        if skills.is_empty() {
            cmd.arg("--disable-slash-commands");
        } else {
            cmd.env("ENABLE_TOOL_SEARCH", "false");
            tools.push("Skill");
            allowed.extend(skills);
        }
        allowed.extend(self.mcp_tools(cfg)?);
        cmd.arg("--tools")
            .arg(tools.join(","))
            .arg("--allowedTools")
            .args(allowed);
        Ok(())
    }
}

fn home(cfg: &Config, session: &str, resume: bool) -> Result<PathBuf> {
    let path = cfg.runner_home.join(session);
    if !resume {
        fs::DirBuilder::new()
            .mode(0o700)
            .create(&path)
            .map_err(|_| crate::Error::HomeCreateFailed)?;
    }
    let meta = fs::symlink_metadata(&path).map_err(|_| crate::Error::SessionHomeMissing)?;
    if !meta.is_dir()
        || meta.mode() & 0o077 != 0
        || meta.uid() != nix::unistd::Uid::effective().as_raw()
    {
        return Err(crate::Error::InvalidSessionHome);
    }
    Ok(path)
}

pub(crate) fn spawn_cli(
    job: &Job,
    conversation: &Conversation,
    capture: &mut Capture,
    options: &crate::execution::ResolvedExecution,
) -> Result<(Child, Connection)> {
    let cfg = &job.cfg;
    let resume = conversation.resume.as_deref();
    let home = home(cfg, &conversation.session, resume.is_some())?;
    let (file, program) = job.launcher.verified(&cfg.claude_path)?;
    // Bare mode ignores setup tokens. Only the private operator file selects
    // subscription auth. All tool, session and permission controls stay fixed.
    let mode = if cfg.claude_login || capture.model_env.contains_key(SETUP_TOKEN) {
        "--safe-mode"
    } else {
        "--bare"
    };
    let mut cmd = Command::new(program);
    cmd.current_dir(&cfg.workspace)
        .env_clear()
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
    cfg.claude_home(&mut cmd, &home)?;
    if options.native(cfg)? {
        cmd.args(["--setting-sources", ""]);
    } else {
        cmd.arg(mode);
    }
    let mut inputs = extensions::Inputs::default();
    inputs.configure(cfg, options, &mut cmd)?;
    options.apply(cfg, &mut cmd)?;
    capture.model.requested = options.model.clone().or_else(|| {
        capture
            .model_env
            .get("ANTHROPIC_MODEL")
            .and_then(|m| cfg.public_models.get(m))
            .filter(|label| capture.filter.safe(label))
            .cloned()
    });
    capture.model.cli_selection = if options.model.is_some() {
        Some("alias")
    } else if capture.model_env.contains_key("ANTHROPIC_MODEL") {
        Some("environment")
    } else {
        Some("provider_default")
    };
    if let Some(id) = resume {
        // Claude Code remembers the previous turn's model on --resume. Clear a
        // one-turn choice without overriding the operator's model environment.
        if options.model.is_none()
            && (conversation.previous_model_selected || !cfg.execution.models.is_empty())
            && !capture.model_env.contains_key("ANTHROPIC_MODEL")
        {
            cmd.args(["--model", "default"]);
            capture.model.cli_selection = Some("reset_default");
        }
        cmd.args(["--resume", id]);
    }
    cmd.process_group(0)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let child = cmd.spawn().map_err(|_| crate::Error::CliUnavailable);
    drop(file);
    Ok((
        child?,
        Connection {
            inputs,
            output: stream::Transcript::new(resume),
            manual: options.permission_mode == Mode::Manual,
        },
    ))
}

/// The supervisor guards the child before any I/O threads are started.
pub(crate) struct Connection {
    inputs: extensions::Inputs,
    output: stream::Transcript,
    manual: bool,
}

struct SessionIo {
    _inputs: extensions::Inputs,
    events: mpsc::Receiver<Result<Value>>,
    pipe: Option<mpsc::SyncSender<Value>>,
    output: stream::Transcript,
    channel: permissions::Channel,
    observations: observations::Observations,
    submitted: thread::JoinHandle<io::Result<()>>,
}
impl Connection {
    pub(crate) fn attach(self, child: &mut Child, prompt: String) -> impl ProcessIo + use<> {
        let mut stdin = child.stdin.take().expect("piped stdin");
        let stdout = child.stdout.take().expect("piped stdout");
        let (send, recv) = mpsc::sync_channel(8);
        thread::spawn(move || stream::read(stdout, send));
        let manual = self.manual;
        let channel = permissions::Channel::default();
        let (writer, inputs) = mpsc::sync_channel::<serde_json::Value>(16);
        let pipe = manual.then_some(writer);
        let submitted = thread::spawn(move || -> io::Result<()> {
            if !manual {
                return stdin.write_all(prompt.as_bytes());
            }
            let user =
                serde_json::json!({"type":"user","message":{"role":"user","content":prompt}});
            for frame in std::iter::once(user).chain(inputs) {
                serde_json::to_writer(&mut stdin, &frame)?;
                stdin.write_all(b"\n")?;
                stdin.flush()?;
            }
            Ok(())
        });

        SessionIo {
            _inputs: self.inputs,
            events: recv,
            pipe,
            submitted,
            output: self.output,
            channel,
            observations: Default::default(),
        }
    }
}

impl ProcessIo for SessionIo {
    fn service(&mut self, job: &Job, db: &Store) -> Result<()> {
        if let Some(writer) = &self.pipe {
            self.channel.flush(job, db, writer)?;
        }
        Ok(())
    }
    fn poll(
        &mut self,
        job: &Job,
        db: &Store,
        capture: &mut Capture,
        wait: std::time::Duration,
    ) -> Result<ProcessEvent> {
        let frame = match self.events.recv_timeout(wait) {
            Ok(record) => record?,
            Err(mpsc::RecvTimeoutError::Timeout) => return Ok(ProcessEvent::Idle),
            Err(mpsc::RecvTimeoutError::Disconnected) => return Ok(ProcessEvent::Closed),
        };
        if let Some(writer) = &self.pipe
            && matches!(
                frame["type"].as_str(),
                Some("control_request" | "control_cancel_request")
            )
        {
            self.channel
                .accept(job, db, &capture.filter, &frame, writer)?;
            return Ok(ProcessEvent::Consumed);
        }
        if frame["type"] == "result" {
            self.pipe.take();
        }
        self.observations.observe(&job.cfg, &frame, capture);
        Ok(match self.output.accept(frame, &capture.filter)? {
            Some((kind, text)) => ProcessEvent::Progress(kind, text),
            None => ProcessEvent::Consumed,
        })
    }
    fn finish(mut self, status: ExitStatus, _capture: &mut Capture) -> Outcome {
        self.pipe.take();
        if !matches!(self.submitted.join(), Ok(Ok(()))) {
            return Outcome::error("unknown", crate::Error::InputInterrupted);
        }
        self.output.finish(status)
    }
}
