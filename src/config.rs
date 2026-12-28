//! Fixed workspace and a replaceable, epoch-fenced capability. No caller-supplied paths.
use crate::Result;
use nix::{libc, unistd::Uid};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs::{self, OpenOptions},
    io::Read,
    net::SocketAddr,
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

pub const MAX_COMMAND: usize = 16 * 1024;
pub const MAX_PROMPT: usize = 64 * 1024;
pub const SETUP_TOKEN: &str = "CLAUDE_CODE_OAUTH_TOKEN";
const MAX_CONFIG: u64 = 32 * 1024;

pub fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(i64::MAX, |d| d.as_secs() as i64)
}

pub fn digest(input: impl AsRef<[u8]>) -> String {
    hex::encode(Sha256::digest(input.as_ref()))
}

pub fn valid_label(label: &str) -> bool {
    !label.trim().is_empty()
        && label.chars().count() <= 80
        && label
            .chars()
            .all(|c| c.is_alphanumeric() || " ._()-".contains(c))
}

pub fn valid_id(id: &str) -> bool {
    (1..=128).contains(&id.len()) && id.bytes().all(|v| v.is_ascii_graphic())
}

fn private_json<T: DeserializeOwned>(path: &Path) -> Result<T> {
    private_json_bounded(path, MAX_CONFIG)
}

pub fn private_json_bounded<T: DeserializeOwned>(path: &Path, limit: u64) -> Result<T> {
    serde_json::from_slice(&private_bytes(path, limit)?)
        .map_err(|_| crate::Error::InvalidPrivateJson)
}

fn private_bytes(path: &Path, limit: u64) -> Result<Vec<u8>> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
        .map_err(|_| crate::Error::CannotOpenPrivateFile)?;
    let meta = file
        .metadata()
        .map_err(|_| crate::Error::InvalidPrivateFile)?;
    if !meta.is_file()
        || meta.uid() != Uid::effective().as_raw()
        || meta.mode() & 0o077 != 0
        || meta.nlink() != 1
    {
        return Err(crate::Error::PrivateFileNeedsOwnerOnlyAccess);
    }
    let mut bytes = Vec::new();
    file.take(limit + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| crate::Error::PrivateFileReadFailed)?;
    if bytes.len() as u64 > limit {
        return Err(crate::Error::PrivateFileTooLarge);
    }
    Ok(bytes)
}

fn directory(path: &Path, private: bool) -> Result<PathBuf> {
    if !path.is_absolute() || path.parent().is_none() {
        return Err(crate::Error::ExpectedAbsoluteDirectory);
    }
    let real = path
        .canonicalize()
        .map_err(|_| crate::Error::DirectoryMissing)?;
    let meta = fs::metadata(&real).map_err(|_| crate::Error::DirectoryMissing)?;
    if !meta.is_dir() || real.parent().is_none() {
        return Err(crate::Error::InvalidDirectory);
    }
    if private && (meta.uid() != Uid::effective().as_raw() || meta.mode() & 0o077 != 0) {
        return Err(crate::Error::PrivateDirectoryNeedsOwnerOnlyAccess);
    }
    Ok(real)
}

pub fn valid_test_name(name: &str) -> bool {
    name.starts_with("ade-test-")
        && name.len() > "ade-test-".len()
        && name.len() <= 64
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

fn timeout() -> u64 {
    900
}

#[derive(Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Tools {
    #[default]
    Read,
    Edit,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    pub listen: SocketAddr,
    pub workspace_id: String,
    pub workspace_label: Option<String>,
    pub generation: i64,
    pub workspace: PathBuf,
    pub state_dir: PathBuf,
    pub runner_home: PathBuf,
    #[serde(default)]
    pub access: crate::authorization::Access,
    pub lease_file: Option<PathBuf>,
    /// An absolute, operator-controlled executable. May be a sandbox launcher.
    pub claude_path: PathBuf,
    #[serde(skip)]
    pub launcher: Option<crate::launcher::Launcher>,
    pub model_env_file: Option<PathBuf>,
    #[serde(default)]
    pub model_discovery: bool,
    #[serde(default)]
    pub claude_login: bool,
    #[serde(default)]
    pub claude_settings: bool,
    pub claude_settings_file: Option<PathBuf>,
    #[serde(skip)]
    pub model_catalog: Option<crate::integrations::claude::catalog::Catalog>,
    /// Private snapshot of the credential source and selected CLI capabilities.
    /// This is restored on the supervisor pipe, never an operator-supplied field.
    #[serde(skip)]
    pub discovery_revision: Option<String>,
    #[serde(default)]
    pub tools: Tools,
    #[serde(default)]
    pub execution: crate::execution::Policy,
    /// Only a legacy workspace with no execution block may opt in to built-in aliases.
    #[serde(skip)]
    pub legacy_catalog: bool,
    #[serde(skip)]
    pub preferences_invalid: bool,
    #[serde(default = "timeout")]
    pub timeout_seconds: u64,
    /// Exact, operator-installed test entry points. No shell expansion here.
    #[serde(default)]
    pub test_commands: Vec<String>,
    /// At most 32 non-sensitive text paths, fixed by the workspace operator.
    #[serde(default)]
    pub evidence_files: Vec<String>,
    /// Let workers list and read approved current text while the assignment is idle.
    #[serde(default)]
    pub mcp_workspace_files: bool,
    #[serde(default)]
    pub worker_features: std::collections::BTreeSet<crate::authorization::WorkerFeature>,
    /// Opt-in sharing of captured artifacts with authenticated MCP workers.
    #[serde(default)]
    pub mcp_artifacts: std::collections::BTreeSet<crate::command::ArtifactKind>,
    pub base_revision: Option<String>,
    pub expected_snapshot_sha256: Option<String>,
    /// Exact operator-approved mappings. Only labels can appear on receipts.
    #[serde(default)]
    pub public_models: BTreeMap<String, String>,
    #[serde(default)]
    pub allow_followups: bool,
    /// Grants workers read-only shell access to the entire prepared tree.
    pub commands: Option<crate::checks::Commands>,
    pub checks: Option<crate::checks::Checks>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Lease {
    workspace_id: String,
    generation: i64,
    pub worker_epoch: i64,
    pub expires_at: i64,
    pub token_sha256: String,
}

pub use crate::authorization::{Grant, Role};

impl Config {
    /// Evidence must remain available to the operator after capability revocation.
    /// This path has no credential, network, or launcher dependency.
    pub fn inspect(path: &Path) -> Result<Self> {
        Self::inspect_bytes(path, &private_bytes(path, MAX_CONFIG)?)
    }

    fn inspect_bytes(path: &Path, bytes: &[u8]) -> Result<Self> {
        let mut cfg: Self =
            serde_json::from_slice(bytes).map_err(|_| crate::Error::InvalidPrivateJson)?;
        if Uid::effective().is_root() {
            return Err(crate::Error::RunAsAnUnprivilegedUser);
        }
        if cfg.local() == cfg.lease_file.is_some()
            || (cfg.local() && cfg.execution.approval_sha256.is_some())
        {
            return Err(crate::Error::InvalidAccessPolicy);
        }
        if !cfg.listen.ip().is_loopback() {
            return Err(crate::Error::LoopbackListenerRequired);
        }
        if !valid_id(&cfg.workspace_id)
            || cfg.generation < 1
            || !(1..=86400).contains(&cfg.timeout_seconds)
        {
            return Err(crate::Error::InvalidWorkspaceOrTimeout);
        }

        cfg.workspace = directory(&cfg.workspace, false)?;
        cfg.state_dir = directory(&cfg.state_dir, true)?;
        cfg.runner_home = directory(&cfg.runner_home, true)?;
        let roots = [&cfg.workspace, &cfg.state_dir, &cfg.runner_home];
        for (i, a) in roots.iter().enumerate() {
            if roots
                .iter()
                .enumerate()
                .any(|(j, b)| i != j && a.starts_with(b))
            {
                return Err(crate::Error::OverlappingDirectories);
            }
        }
        if path
            .canonicalize()
            .is_ok_and(|p| p.starts_with(&cfg.workspace) || p.starts_with(&cfg.runner_home))
        {
            return Err(crate::Error::UntrustedConfigurationLocation);
        }
        if let Some(name) = &cfg.workspace_label
            && (!valid_label(name)
                || !crate::evidence::Filter::new(&cfg, &BTreeMap::new()).safe(name))
        {
            return Err(crate::Error::InvalidWorkspaceLabel);
        }
        if cfg.public_models.len() > 32
            || cfg.public_models.iter().any(|(key, label)| {
                key.is_empty()
                    || key.len() > 256
                    || label.is_empty()
                    || label.len() > 64
                    || !label
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
                    || !crate::evidence::Filter::new(&cfg, &BTreeMap::new()).safe(label)
            })
        {
            return Err(crate::Error::InvalidModelLabel);
        }
        cfg.legacy_catalog = serde_json::from_slice::<serde_json::Value>(bytes)
            .map_err(|_| crate::Error::InvalidPrivateJson)?
            .get("execution")
            .is_none();
        cfg.validate_claude_profile()?;
        cfg.validate_policy()?;
        crate::evidence::validate(&cfg)?;
        Ok(cfg)
    }

    pub fn load(path: &Path) -> Result<Self> {
        Self::load_approved(path, None)
    }

    pub fn load_approved(path: &Path, approval: Option<&str>) -> Result<Self> {
        let bytes = private_bytes(path, MAX_CONFIG)?;
        let mut cfg = Self::inspect_bytes(path, &bytes)?;
        let mut fixed = vec![&cfg.claude_path];
        fixed.extend(cfg.lease_file.as_ref());
        fixed.extend(cfg.model_env_file.as_ref());
        for name in fixed {
            if !name.is_absolute() {
                return Err(crate::Error::ExpectedAbsoluteFile);
            }
            let real = name
                .canonicalize()
                .map_err(|_| crate::Error::ConfiguredFileMissing)?;
            if real.starts_with(&cfg.workspace) || real.starts_with(&cfg.runner_home) {
                return Err(crate::Error::UntrustedConfigurationLocation);
            }
        }
        cfg.claude_path = cfg
            .claude_path
            .canonicalize()
            .map_err(|_| crate::Error::LauncherMissing)?;
        let launcher = crate::launcher::Launcher::pin(&cfg.claude_path)?;
        if let Some(expected) = approval {
            let launch = crate::desktop_approval::Launch::inspect(&cfg.workspace, &cfg.claude_path)
                .map_err(crate::Error::from_launch)?;
            if launch
                .approval(&digest(&bytes))
                .map_err(crate::Error::from_launch)?
                != expected
            {
                return Err(crate::Error::ProfileChanged);
            }
            launcher.verified(&cfg.claude_path)?;
        }
        cfg.launcher = Some(launcher);
        // Only permit simple named commands without wildcard rules or arguments.
        if cfg.test_commands.len() > 8 || cfg.test_commands.iter().any(|cmd| !valid_test_name(cmd))
        {
            return Err(crate::Error::InvalidTestCommand);
        }
        if let Some(commands) = &cfg.commands {
            commands.validate(&cfg, path)?;
        }
        if let Some(checks) = &cfg.checks {
            checks.validate(&cfg, path)?;
        }
        cfg.model_env()?;
        Ok(cfg)
    }

    pub fn model_env(&self) -> Result<BTreeMap<String, String>> {
        let Some(path) = &self.model_env_file else {
            return Ok(BTreeMap::new());
        };
        let vars: BTreeMap<String, String> = private_json(path)?;
        for (name, value) in &vars {
            if !matches!(
                name.as_str(),
                "ANTHROPIC_BASE_URL"
                    | "ANTHROPIC_API_KEY"
                    | "ANTHROPIC_AUTH_TOKEN"
                    | "ANTHROPIC_MODEL"
                    | "ANTHROPIC_CUSTOM_HEADERS"
                    | "NODE_EXTRA_CA_CERTS"
                    | SETUP_TOKEN
            ) || value.is_empty()
                || value.contains('\0')
            {
                return Err(crate::Error::InvalidModelEnvironment);
            }
        }
        // Never mix subscription auth with provider routing, credentials or custom trust.
        // Revalidate on every turn so a file replacement cannot bypass the startup check.
        if let Some(token) = vars.get(SETUP_TOKEN)
            && (vars.len() != 1 || !token.bytes().all(|b| b.is_ascii_graphic()))
        {
            return Err(crate::Error::InvalidSetupTokenEnvironment);
        }
        if !self.test_commands.is_empty() && !vars.is_empty() {
            return Err(crate::Error::TestCommandsRequireAnIsolatedLauncherWithOutOfBandAuth);
        }
        Ok(vars)
    }

    pub fn lease(&self) -> Result<Lease> {
        self.inspect_lease()?.valid_at(now())
    }

    pub fn inspect_lease(&self) -> Result<Lease> {
        let lease: Lease = private_json(self.managed_file()?)?;
        if lease.workspace_id != self.workspace_id
            || lease.generation != self.generation
            || lease.worker_epoch < 1
            || lease.expires_at < 0
            || lease.token_sha256.len() != 64
            || !lease
                .token_sha256
                .bytes()
                .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
        {
            return Err(crate::Error::LeaseInvalidOrExpired);
        }
        Ok(lease)
    }

    pub fn binding(&self) -> Result<String> {
        // Replacement of a directory under the same name must not inherit old sessions.
        let mut key = format!("{}:{}", self.workspace_id, self.generation);
        for path in [&self.workspace, &self.runner_home] {
            let m = fs::symlink_metadata(path).map_err(|_| crate::Error::WorkspaceUnavailable)?;
            if !m.is_dir() {
                return Err(crate::Error::WorkspaceReplaced);
            }
            key.push_str(&format!(":{}:{}", m.dev(), m.ino()));
        }
        key.push_str(
            &serde_json::to_string(&(
                &self.base_revision,
                &self.evidence_files,
                &self.test_commands,
                self.tools,
            ))
            .map_err(|_| crate::Error::InvalidBinding)?,
        );
        // Preserve the original binding for assignments without optional features.
        if self.allow_followups {
            key.push_str(":followups");
        }
        if let Some(expected) = &self.expected_snapshot_sha256 {
            key.push_str(":snapshot:");
            key.push_str(expected);
        }
        if let Some(checks) = &self.checks {
            key.push_str(&serde_json::to_string(checks).map_err(|_| crate::Error::InvalidBinding)?);
        }
        // Enabling a shell must never silently upgrade an existing grant.
        if let Some(commands) = &self.commands {
            key.push_str(":commands-v1:");
            key.push_str(
                &serde_json::to_string(commands).map_err(|_| crate::Error::InvalidBinding)?,
            );
        }
        // Legacy assignments keep their exact binding. Removing a lease file
        // or switching a managed config to local never unlocks its old DB.
        if self.local() {
            key.push_str(":local-owner-v1");
        }
        Ok(digest(key))
    }

    pub fn capabilities(&self, quarantined: bool, status_only: bool) -> serde_json::Value {
        let mut caps = serde_json::json!({
            "authorization":self.access,
            "access":self.tools,"coding_agent":crate::integrations::capabilities(),
            "check_targets":self.checks.as_ref().map_or(&[][..], |c| c.targets.as_slice()),
            "check_timeout_seconds":self.checks.as_ref().map(|c|c.timeout_seconds),
            "named_test_commands": !self.test_commands.is_empty(),
            "input_modes": if self.allow_followups {vec!["turn_start","queue"]} else {vec!["turn_start"]},
            "live_input":false,
            "workspace_events":{"max_wait_ms":5000,"max_events":128,
                "resources":["ade://workspace/events","ade://workspace/approvals"]},
            "session_history":{"max_sessions":50,"max_turns":128,"max_answer_bytes":8192},
            "approval_recovery":{"status_only":true,"review_id":true},
            "evidence": {"patch":!self.evidence_files.is_empty(), "test_excerpts":!self.test_commands.is_empty() || self.checks.is_some()},
            "limits":{"active_turns":1,"timeout_seconds":self.timeout_seconds,
                "prompt_bytes":MAX_PROMPT,"compact_result_bytes":65536},
            "strict_snapshot":self.expected_snapshot_sha256.is_some(),
            "quarantined":quarantined,
        });
        if !status_only {
            caps["execution"] = self.catalog();
        }
        caps
    }
}
