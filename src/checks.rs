//! Linux-only isolation for named checks and separately authorized commands.
//! The image and mount policy never come from an MCP request.
use crate::{Result, config::Config, launcher::Launcher};
use serde::{Deserialize, Serialize};
use std::{
    path::{Path, PathBuf},
    process::{Command, Stdio},
};
const BWRAP: &str = "/usr/bin/bwrap";
pub const OUTPUT_LIMIT: usize = 24 * 1024;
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
        validate_root(cfg, config, &self.root, DISABLED)?;
        for name in &self.targets {
            if !crate::config::valid_test_name(name) {
                return Err(crate::Error::InvalidTestCommand);
            }
            Launcher::pin(&self.root.join("usr/local/bin").join(name))?;
        }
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
        sandbox(&self.root)
    }
}

/// Unlike a named check, a shell can read every file and Git object in the
/// workspace. A separate image and an explicit grant of that scope are required.
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Commands {
    pub root: PathBuf,
    pub timeout_seconds: u64,
}

const UNAVAILABLE: crate::Error = crate::Error::CommandIsolationUnavailable;

impl Commands {
    pub fn validate(&self, cfg: &Config, config: &Path) -> Result<()> {
        if !cfg!(target_os = "linux") {
            return Err(UNAVAILABLE);
        }
        if !(1..=3600).contains(&self.timeout_seconds)
            || !self.root.is_absolute()
            || !self.root.canonicalize().is_ok_and(|v| v == self.root)
        {
            return Err(crate::Error::InvalidCommandConfiguration);
        }
        validate_root(cfg, config, &self.root, UNAVAILABLE)?;
        #[cfg(target_os = "linux")]
        validate_image_shell(&self.root)?;
        // Probe the actual mount layout and script transport. A missing
        // namespace feature or an unusable image rejects the entire policy.
        let ok = self
            .command(&cfg.workspace, "exit 0")?
            .stdout(Stdio::null())
            .status();
        if !ok.is_ok_and(|s| s.success()) {
            return Err(UNAVAILABLE);
        }
        Ok(())
    }

    pub fn command(&self, workspace: &Path, script: &str) -> Result<Command> {
        let mut cmd = sandbox(&self.root);
        // Shell diagnostics include the script name. Use a fixed name in
        // the sandbox's private /dev so ordinary errors never carry a host
        // or temporary path. Keep the normal output filter fully enabled.
        cmd.stdin(script_input(script)?)
            .args([
                "--new-session",
                "--ro-bind-data",
                "0",
                "/dev/ade-command",
                "--ro-bind",
            ])
            .arg(workspace)
            .args([
                "/workspace",
                "--chdir",
                "/workspace",
                "--",
                "/bin/sh",
                "-c",
                r#"printf 'ade-command-ready\n'; exec /bin/sh /dev/ade-command </dev/null 2>&1"#,
            ]);
        Ok(cmd)
    }
}

// A shell symlink can be absolute inside the image. Resolve it with the
// same root as the guest, then check the actual executable and ancestors.
#[cfg(target_os = "linux")]
fn validate_image_shell(root: &Path) -> Result<()> {
    use nix::fcntl::{OFlag, OpenHow, ResolveFlag, openat2};
    use std::{fs, os::fd::AsRawFd};
    let dir = fs::File::open(root).map_err(|_| UNAVAILABLE)?;
    let how = OpenHow::default()
        .flags(OFlag::O_CLOEXEC | OFlag::O_PATH)
        .resolve(ResolveFlag::RESOLVE_IN_ROOT | ResolveFlag::RESOLVE_NO_MAGICLINKS);
    let fd = openat2(dir, "bin/sh", how).map_err(|_| UNAVAILABLE)?;
    let path =
        fs::read_link(format!("/proc/self/fd/{}", fd.as_raw_fd())).map_err(|_| UNAVAILABLE)?;
    if !path.starts_with(root) {
        return Err(UNAVAILABLE);
    }
    Launcher::pin(&path)?;
    Ok(())
}

// Bubblewrap consumes the complete script before the sandbox starts. No
// caller bytes in argv, the environment, on-disk script files or ADE logs.
#[cfg(target_os = "linux")]
fn script_input(script: &str) -> Result<Stdio> {
    use nix::sys::memfd::{MFdFlags, memfd_create};
    use std::io::{Seek, Write};
    let fd = memfd_create("ade-command", MFdFlags::MFD_CLOEXEC).map_err(|_| UNAVAILABLE)?;
    let mut input = std::fs::File::from(fd);
    input
        .write_all(script.as_bytes())
        .and_then(|_| input.rewind())
        .map_err(|_| UNAVAILABLE)?;
    Ok(Stdio::from(input))
}

#[cfg(not(target_os = "linux"))]
fn script_input(_: &str) -> Result<Stdio> {
    Err(UNAVAILABLE)
}

fn validate_root(
    cfg: &Config,
    config: &Path,
    root: &Path,
    unavailable: crate::Error,
) -> Result<()> {
    for path in [
        cfg.workspace.as_path(),
        &cfg.state_dir,
        &cfg.runner_home,
        config,
        &cfg.claude_path,
    ]
    .into_iter()
    .chain(cfg.model_env_file.as_deref())
    .chain(cfg.claude_settings_file.as_deref())
    .chain(cfg.lease_file.as_deref())
    {
        let path = path.canonicalize().map_err(|_| unavailable)?;
        if path.starts_with(root) || root.starts_with(path) {
            return Err(crate::Error::OverlappingDirectories);
        }
    }

    Launcher::pin(Path::new(BWRAP))?;
    Ok(())
}

fn sandbox(root: &Path) -> Command {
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
        .arg(root)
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
