//! Optional per-turn evidence. An operator chooses the files, never a caller.
//! MCP exposes opaque references. Only the local operator can export bytes.
use crate::{
    Result,
    config::{Config, digest},
};
use nix::{
    errno::Errno,
    fcntl::{OFlag, openat},
    sys::stat::Mode,
};
use serde_json::{Value, json};
use similar::TextDiff;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{DirBuilder, File, OpenOptions},
    io::{Read, Write},
    os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
    path::Path,
    time::Duration,
};

const FILE_LIMIT: u64 = 64 * 1024;
const TOTAL: usize = 512 * 1024;
const LOG_LIMIT: usize = 24 * 1024;
const UNSAFE: &str = "evidence_withheld";
const OUTPUT: &str = "cannot_create_private_export";

pub fn validate(cfg: &Config) -> Result<()> {
    if let Some(expected) = &cfg.expected_snapshot_sha256
        && (cfg.evidence_files.is_empty() || !valid_digest(expected))
    {
        return Err("invalid_snapshot_config");
    }
    if cfg.evidence_files.len() > 32
        || cfg.evidence_files.iter().collect::<BTreeSet<_>>().len() != cfg.evidence_files.len()
        || cfg.evidence_files.iter().any(|p| !allowed_path(p))
    {
        return Err("invalid_evidence_paths");
    }
    if cfg
        .base_revision
        .as_ref()
        .is_some_and(|v| !matches!(v.len(), 40 | 64) || !v.bytes().all(|b| b.is_ascii_hexdigit()))
    {
        return Err("invalid_base_revision");
    }
    Ok(())
}

fn allowed_path(path: &str) -> bool {
    let name = path.to_ascii_lowercase();
    !path.is_empty()
        && path.len() <= 240
        && path.split('/').all(|part| {
            !part.is_empty()
                && !part.starts_with('.')
                && !part.starts_with('-')
                && part
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
        })
        && ![
            "credential",
            "passwd",
            "password",
            "private",
            "secret",
            "id_rsa",
            "id_ed25519",
            "token",
            ".pem",
            ".key",
            ".p12",
            ".pfx",
            ".env",
            "kubeconfig",
            "keystore",
        ]
        .iter()
        .any(|v| name.contains(v))
}

/// A last line of defense for obvious accidental disclosures. No string matcher
/// can establish that an arbitrary file is public. Only approve non-secret files.
pub struct Filter(Vec<String>);
impl Filter {
    pub fn new(cfg: &Config, model_env: &BTreeMap<String, String>) -> Self {
        let mut hidden = [
            &cfg.workspace,
            &cfg.state_dir,
            &cfg.runner_home,
            &cfg.lease_file,
            &cfg.claude_path,
        ]
        .into_iter()
        .map(|s| s.to_string_lossy().to_string())
        .collect::<Vec<_>>();
        if let Some(path) = &cfg.model_env_file {
            hidden.push(path.to_string_lossy().into_owned());
        }
        for (key, value) in model_env {
            if key == "ANTHROPIC_MODEL" {
                continue;
            }
            if key == "ANTHROPIC_CUSTOM_HEADERS" {
                hidden.extend(
                    value
                        .lines()
                        .filter_map(|s| s.split_once(':'))
                        .map(|(_, v)| v.trim().to_string()),
                );
            }
            hidden.push(value.clone());
        }
        hidden.retain(|s| !s.is_empty());
        Self(hidden)
    }
    pub fn safe(&self, text: &str) -> bool {
        if text
            .chars()
            .any(|c| c.is_control() && !matches!(c, '\t' | '\r' | '\n'))
            || self.0.iter().any(|v| text.contains(v))
        {
            return false;
        }
        let lower = text.to_ascii_lowercase();
        ![
            "-----begin ",
            "authorization:",
            "bearer ",
            "x-api-key:",
            "api_key=",
            "access_token=",
            "claude_code_oauth_token",
            "password=",
            "ghp_",
            "ghs_",
            "github_pat_",
            "sk-ant-",
            "ssh-rsa ",
            "akia",
            "://root:",
            "/users/",
            "/home/",
            "/root/",
            "/private/",
            "/etc/",
            "/var/lib/",
            "/tmp/",
            "/run/secrets/",
        ]
        .iter()
        .any(|v| lower.contains(v))
    }
}

// Resolve every component relative to an already-open directory. No symlink,
// device, FIFO, hardlink, binary, executable, or excessively large input.
fn read_one(root: &Path, path: &str, filter: &Filter) -> Result<Option<String>> {
    if !allowed_path(path) {
        return Err(UNSAFE);
    }
    let base = OFlag::O_RDONLY | OFlag::O_CLOEXEC | OFlag::O_NOFOLLOW | OFlag::O_NONBLOCK;
    let mut file = OpenOptions::new()
        .read(true)
        .custom_flags((base | OFlag::O_DIRECTORY).bits())
        .open(root)
        .map_err(|_| UNSAFE)?;
    let mut parts = path.split('/').peekable();
    while let Some(part) = parts.next() {
        let flags = if parts.peek().is_some() {
            base | OFlag::O_DIRECTORY
        } else {
            base
        };
        file = match openat(&file, part, flags, Mode::empty()) {
            Ok(fd) => File::from(fd),
            Err(Errno::ENOENT) => return Ok(None),
            Err(_) => return Err(UNSAFE),
        };
    }
    let meta = file.metadata().map_err(|_| UNSAFE)?;
    if !meta.is_file() || meta.nlink() != 1 || meta.len() > FILE_LIMIT || meta.mode() & 0o111 != 0 {
        return Err(UNSAFE);
    }
    let mut text = String::new();
    file.take(FILE_LIMIT + 1)
        .read_to_string(&mut text)
        .map_err(|_| UNSAFE)?;
    if text.len() as u64 > FILE_LIMIT || !filter.safe(&text) {
        return Err(UNSAFE);
    }
    Ok(Some(text))
}

pub type Snapshot = BTreeMap<String, Option<String>>;

pub fn valid_digest(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}

// Name, presence and content only. A partial inventory cannot attest to a repository.
fn manifest(files: &Snapshot) -> Value {
    let entries: BTreeMap<_, _> = files
        .iter()
        .map(|(name, text)| (name, text.as_ref().map(digest)))
        .collect();
    let hash = digest(serde_json::to_vec(&entries).expect("string map"));
    json!({"scope":"approved_text_files_v1","files":entries,"sha256":hash})
}

pub fn inspect_snapshot(cfg: &Config) -> Result<Value> {
    if cfg.evidence_files.is_empty() {
        return Err("snapshot_unconfigured");
    }
    Ok(manifest(&snapshot(
        cfg,
        &Filter::new(cfg, &cfg.model_env()?),
    )?))
}

fn identity(files: &Snapshot) -> Option<String> {
    if files.is_empty() {
        return None;
    }
    manifest(files)["sha256"].as_str().map(str::to_owned)
}
fn snapshot(cfg: &Config, filter: &Filter) -> Result<Snapshot> {
    let mut files = Snapshot::new();
    let mut bytes = 0;
    for path in &cfg.evidence_files {
        let content = read_one(&cfg.workspace, path, filter)?;
        bytes += content.as_ref().map_or(0, String::len);
        if bytes > TOTAL {
            return Err(UNSAFE);
        }
        files.insert(path.clone(), content);
    }
    Ok(files)
}

fn patch(before: &Snapshot, after: &Snapshot) -> Result<String> {
    let mut patch = String::new();
    for (path, old) in before {
        let new = after.get(path).ok_or(UNSAFE)?;
        if old == new {
            continue;
        }
        let (left, right) = (format!("a/{path}"), format!("b/{path}"));
        patch.push_str(&format!("diff --git {left} {right}\n"));
        if old.is_none() {
            patch.push_str("new file mode 100644\n");
        }
        if new.is_none() {
            patch.push_str("deleted file mode 100644\n");
        }
        let diff = TextDiff::configure()
            .timeout(Duration::from_millis(50))
            .diff_lines(old.as_deref().unwrap_or(""), new.as_deref().unwrap_or(""));
        patch.push_str(
            &diff
                .unified_diff()
                .context_radius(3)
                .header(
                    if old.is_some() { &left } else { "/dev/null" },
                    if new.is_some() { &right } else { "/dev/null" },
                )
                .to_string(),
        );
        if patch.len() > TOTAL {
            return Err(UNSAFE);
        }
    }
    Ok(patch)
}

pub struct Capture {
    binding: String,
    pub model_env: BTreeMap<String, String>,
    pub filter: Filter,
    baseline: Result<Snapshot>,
    calls: BTreeMap<String, String>,
    tests: String,
    blocked: bool,
    observed_model: Option<String>,
    ambiguous_model: bool,
}

#[derive(Default)]
pub struct Evidence {
    pub patch: String,
    pub tests: String,
    pub withheld: bool,
    pub requested_model: Option<String>,
    pub observed_model: Option<String>,
    pub before: Option<String>,
    pub after: Option<String>,
}

impl Capture {
    pub fn begin(cfg: &Config) -> Result<Self> {
        let model_env = cfg.model_env()?;
        let filter = Filter::new(cfg, &model_env);
        Ok(Self {
            binding: cfg.binding()?,
            model_env,
            baseline: snapshot(cfg, &filter),
            filter,
            calls: BTreeMap::new(),
            tests: String::new(),
            blocked: false,
            observed_model: None,
            ambiguous_model: false,
        })
    }

    pub fn before(&self) -> Option<String> {
        self.baseline.as_ref().ok().and_then(identity)
    }

    pub fn files(&self) -> Result<&Snapshot> {
        self.baseline
            .as_ref()
            .map_err(|_| "check_snapshot_unavailable")
    }

    pub fn check_log(&mut self, target: &str, bytes: &[u8]) {
        let Ok(text) = std::str::from_utf8(bytes) else {
            self.blocked = true;
            return;
        };
        if bytes.len() > LOG_LIMIT || !self.filter.safe(text) {
            self.blocked = true;
            return;
        }
        let line = json!({"target":target,"text":text});
        self.tests = format!("{line}\n");
        if self.tests.len() > LOG_LIMIT {
            self.blocked = true;
        }
    }

    pub fn observe(&mut self, cfg: &Config, frame: &Value) {
        // An init frame can echo an alias before the provider has replied.
        if frame["type"] == "assistant"
            && let Some(model) = frame["message"]["model"].as_str()
        {
            if let Some(label) = cfg.public_models.get(model)
                && self.observed_model.as_ref().is_none_or(|m| m == label)
                && self.filter.safe(label)
            {
                self.observed_model = Some(label.clone());
            } else {
                self.ambiguous_model = true;
            }
        }
        if self.blocked || cfg.test_commands.is_empty() {
            return;
        }
        let Some(parts) = frame["message"]["content"].as_array() else {
            return;
        };
        for part in parts {
            if frame["type"] == "assistant"
                && part["type"] == "tool_use"
                && part["name"] == "Bash"
                && let (Some(id), Some(cmd)) =
                    (part["id"].as_str(), part["input"]["command"].as_str())
                && cfg.test_commands.iter().any(|item| item == cmd)
                && id.len() <= 128
                && self.calls.len() < 64
            {
                self.calls.insert(id.into(), cmd.into());
            }
            if frame["type"] == "user"
                && part["type"] == "tool_result"
                && let Some(id) = part["tool_use_id"].as_str()
                && let Some(cmd) = self.calls.remove(id)
                && let Some(text) = part["content"].as_str()
            {
                if !self.filter.safe(text) {
                    self.blocked = true;
                    return;
                }
                let end = text.floor_char_boundary(4096);
                let row = json!({"command":cmd,"reported_error":part["is_error"].as_bool(),
                    "text":&text[..end],"truncated":end<text.len()});
                self.tests.push_str(&row.to_string());
                self.tests.push('\n');
                if self.tests.len() > LOG_LIMIT {
                    self.blocked = true;
                    return;
                }
            }
        }
    }

    pub fn finish(self, cfg: &Config, confirmed: bool) -> Evidence {
        let withheld = || Evidence {
            withheld: true,
            ..Evidence::default()
        };
        if !confirmed || self.blocked || cfg.binding().as_ref() != Ok(&self.binding) {
            return withheld();
        }
        let Ok(before) = self.baseline else {
            return withheld();
        };
        let Ok(after) = snapshot(cfg, &self.filter) else {
            return withheld();
        };
        let Ok(patch) = patch(&before, &after) else {
            return withheld();
        };
        if cfg.binding().as_ref() != Ok(&self.binding) {
            return withheld();
        }
        Evidence {
            before: identity(&before),
            after: identity(&after),
            patch,
            tests: self.tests,
            withheld: false,
            requested_model: self
                .model_env
                .get("ANTHROPIC_MODEL")
                .and_then(|alias| cfg.public_models.get(alias))
                .filter(|label| self.filter.safe(label))
                .cloned(),
            observed_model: self.observed_model.filter(|_| !self.ambiguous_model),
        }
    }
}

pub fn export_directory(cfg: &Config, destination: &Path) -> Result<std::path::PathBuf> {
    let parent = destination
        .parent()
        .ok_or(OUTPUT)?
        .canonicalize()
        .map_err(|_| OUTPUT)?;
    if !destination.is_absolute()
        || [&cfg.workspace, &cfg.runner_home, &cfg.state_dir]
            .iter()
            .any(|p| parent.starts_with(p))
    {
        return Err(OUTPUT);
    }
    let directory = parent.join(destination.file_name().ok_or(OUTPUT)?);
    DirBuilder::new()
        .mode(0o700)
        .create(&directory)
        .map_err(|_| OUTPUT)?;
    Ok(directory)
}

pub fn write_file(path: &Path, data: &str) -> Result<()> {
    let mut out = OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(path)
        .map_err(|_| OUTPUT)?;
    out.write_all(data.as_bytes())
        .and_then(|()| out.sync_all())
        .map_err(|_| OUTPUT)
}

pub fn write_export(
    cfg: &Config,
    destination: &Path,
    files: &[(String, String, String)],
) -> Result<()> {
    let directory = export_directory(cfg, destination)?;
    for (kind, data, _) in files {
        let name = match kind.as_str() {
            "turn_receipt" => "receipt.json",
            "patch" => "changes.patch",
            "tests" => "tests.jsonl",
            _ => return Err("invalid_artifact"),
        };
        write_file(&directory.join(name), data)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_explicit_safe_file_names_are_accepted() {
        for name in [
            "",
            ".",
            "../x",
            "/etc/hosts",
            ".git/config",
            "src//x",
            "dir/./x",
            "dir/.env",
            "dir/.keys",
            "secrets.txt",
            "id_rsa",
            "passwords.ini",
            "x.pem",
            "bin/command -x",
            "src/line\nbreak",
            "cert.pfx",
            "-target",
            "a\\b",
        ] {
            assert!(!allowed_path(name), "{name}");
        }
        assert!(allowed_path("src/feature-2_case.rs"));
    }

    #[test]
    fn output_filter_withholds_keys_paths_and_control_bytes() {
        let filter = Filter(vec!["configured-value".into()]);
        for value in [
            "Authorization: Bearer value",
            "configured-value",
            "x\u{0}",
            "-----BEGIN PRIVATE KEY-----",
            "/home/test/project",
            ".env API_KEY=hidden",
            "CLAUDE_CODE_OAUTH_TOKEN=hidden",
        ] {
            assert!(!filter.safe(value));
        }
        assert!(filter.safe("2 tests passed\n"));
    }
}
