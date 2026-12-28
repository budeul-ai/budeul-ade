//! The host CLI is used only to choose the next action in development trials.
//! No workspace, worker credential or model API key is passed to the child.
use ade_stonetread::Result;
use serde_json::Value;
use std::{env, path::Path, process::Stdio, time::Duration};
use tokio::{io::AsyncWriteExt, process::Command};

pub(super) enum Profile {
    Repository,
    DesktopTrial,
}

pub(super) const MODEL: &str = "claude-opus-5-6";

impl Profile {
    pub(super) async fn decide(self, prompt: String) -> Result<Value> {
        let cli = env::var_os("ADE_LIVE_CLAUDE").ok_or("Claude CLI required")?;
        if !Path::new(&cli).is_absolute() {
            return Err("use an absolute Claude CLI path".into());
        }
        let dir = tempfile::tempdir()?;
        let mut cmd = Command::new(cli);
        cmd.env_clear()
            .current_dir(dir.path())
            .env("PATH", "/usr/local/bin:/usr/bin:/bin")
            .env("LANG", "en_US.UTF-8")
            .env("CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC", "1")
            .args([
                "-p",
                "--safe-mode",
                "--restricted",
                "--strict-mcp-config",
                "--disable-slash-commands",
                "--no-session-persistence",
                "--permission-mode",
                "dontAsk",
                "--tools",
                "",
                "--max-turns",
                "1",
                "--output-format",
                "json",
            ]);
        let timeout = match self {
            Self::Repository => {
                cmd.env(
                    "HOME",
                    env::var_os("HOME").ok_or("native account home required")?,
                )
                .env("USER", env::var_os("USER").unwrap_or_default())
                .args(["--model", MODEL, "--effort", "max"]);
                Duration::from_secs(420)
            }
            Self::DesktopTrial => {
                cmd.env("HOME", dir.path())
                    .env("CLAUDE_CONFIG_DIR", dir.path().join(".claude"))
                    .env(
                        "CLAUDE_CODE_OAUTH_TOKEN",
                        env::var_os("CLAUDE_CODE_OAUTH_TOKEN").ok_or("missing setup token")?,
                    )
                    .args(["--model", "sonnet"]);
                Duration::from_secs(55)
            }
        };
        let mut child = cmd
            .kill_on_drop(true)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        child
            .stdin
            .take()
            .ok_or("no planner input")?
            .write_all(prompt.as_bytes())
            .await?;
        let result = tokio::time::timeout(timeout, child.wait_with_output()).await??;
        if !result.status.success() {
            return Err("planner process failed".into());
        }
        let frame: Value = serde_json::from_slice(&result.stdout)?;
        if matches!(self, Self::Repository)
            && (frame["is_error"] != false
                || frame["subtype"] != "success"
                || !frame["modelUsage"]
                    .as_object()
                    .is_some_and(|models| models.len() == 1 && models.contains_key(MODEL)))
        {
            return Err("native model unavailable or different from the requested model".into());
        }
        Ok(frame)
    }
}
