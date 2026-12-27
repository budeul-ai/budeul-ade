//! Operator-defined isolation policy for an independent Linux check.
use crate::{Result, config::Config, launcher::Launcher};
use serde::{Deserialize, Serialize};
use std::{
    path::{Path, PathBuf},
    process::{Command, Stdio},
};
const BWRAP: &str = "/usr/bin/bwrap";
pub const DISABLED: crate::Error = crate::Error::CheckIsolationUnavailable;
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
            return Err(crate::Error::InvalidCheckConfiguration);
        }
        for path in [
            cfg.workspace.as_path(),
            &cfg.state_dir,
            &cfg.runner_home,
            config,
            &cfg.claude_path,
        ]
        .into_iter()
        .chain(cfg.model_env_file.as_deref())
        .chain(cfg.lease_file.as_deref())
        {
            let path = path.canonicalize().map_err(|_| DISABLED)?;
            if path.starts_with(&self.root) || self.root.starts_with(path) {
                return Err(crate::Error::OverlappingDirectories);
            }
        }
        for name in &self.targets {
            if !crate::config::valid_test_name(name) {
                return Err(crate::Error::InvalidTestCommand);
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

    pub fn sandbox(&self) -> Command {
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
