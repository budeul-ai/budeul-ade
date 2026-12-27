//! Opt-in projection of a trusted local Claude Code profile. The CLI handles
//! its own sign-in. ADE never reads keychain data or imports executable settings.
use super::catalog::public_id;
use crate::{
    Error, Result,
    config::{Config, Tools},
    execution::{Effort, Mode},
};
use nix::{
    libc,
    unistd::{Uid, User},
};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    fs,
    io::Read,
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
    process::Command,
};

const INVALID: Error = Error::InvalidClaudeProfile;
fn user() -> Result<User> {
    User::from_uid(Uid::effective())
        .map_err(|_| INVALID)?
        .ok_or(INVALID)
}

#[derive(Default, Clone, serde::Serialize)]
pub(super) struct Preferences {
    pub model: Option<String>,
    /// A private setting that does not match the public CLI grammar is
    /// never sent on a probe or silently substituted with a different Model.
    pub unsupported_model: bool,
    pub effort: Option<Effort>,
    pub per_model: BTreeMap<String, Effort>,
    pub mode: Option<Mode>,
}

fn effort(v: &Value) -> Option<Effort> {
    serde_json::from_value(v.clone()).ok()
}
fn clean(v: &Value) -> Preferences {
    let model = v["model"]
        .as_str()
        .filter(|s| {
            public_id(s)
                || matches!(
                    *s,
                    "default"
                        | "opus"
                        | "sonnet"
                        | "haiku"
                        | "fable"
                        | "opus[1m]"
                        | "sonnet[1m]"
                        | "fable[1m]"
                )
        })
        .map(str::to_owned);
    let unsupported_model = model.is_none() && v["model"].as_str().is_some_and(|s| !s.is_empty());
    let mut per_model = BTreeMap::new();
    if let Some(rows) = v["modelSettings"].as_object() {
        for (id, row) in rows {
            if public_id(id)
                && let Some(level) = effort(&row["effortLevel"])
            {
                per_model.insert(id.clone(), level);
            }
        }
    }
    let mode = match v["permissions"]["defaultMode"].as_str() {
        Some("default" | "manual") => Some(Mode::Manual),
        Some("plan") => Some(Mode::Plan),
        Some("acceptEdits") => Some(Mode::AcceptEdits),
        Some("dontAsk") => Some(Mode::DontAsk),
        Some("auto") => Some(Mode::Auto),
        _ => None,
    };
    Preferences {
        model,
        unsupported_model,
        effort: effort(&v["effortLevel"]),
        per_model,
        mode,
    }
}

impl Preferences {
    pub fn cli_settings(&self) -> Value {
        let mut json = json!({});
        if let Some(model) = &self.model {
            json["model"] = json!(model);
        }
        if let Some(level) = self.effort {
            json["effortLevel"] = json!(level);
        }
        // Only project the chosen model's effort into the no-turn probe.
        if let Some(id) = self.model.as_deref().map(|v| v.trim_end_matches("[1m]"))
            && let Some(level) = self.per_model.get(id)
        {
            json["modelSettings"] = json!({id:{"effortLevel":level}});
        }
        json
    }
}

fn settings(path: &Path) -> Result<Preferences> {
    let file = match fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
    {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Preferences::default()),
        Err(_) => return Err(INVALID),
    };
    let m = file.metadata().map_err(|_| INVALID)?;
    if !m.is_file()
        || m.nlink() != 1
        || m.uid() != Uid::effective().as_raw()
        || m.mode() & 0o022 != 0
        || m.len() > 262144
    {
        return Err(INVALID);
    }
    let mut body = Vec::new();
    file.take(262145)
        .read_to_end(&mut body)
        .map_err(|_| INVALID)?;
    if body.len() > 262144 {
        return Err(INVALID);
    }
    let value: Value = serde_json::from_slice(&body).map_err(|_| INVALID)?;
    if !value.is_object() {
        return Err(INVALID);
    }
    Ok(clean(&value))
}

impl Config {
    pub fn validate_claude_profile(&self) -> Result<()> {
        let enabled = self.claude_settings || self.claude_login;
        if enabled
            && (!self.local()
                || !self.model_discovery
                || self.execution.isolated_extensions
                || !self.test_commands.is_empty()
                || (self.claude_login && self.model_env_file.is_some()))
        {
            return Err(INVALID);
        }
        if enabled {
            let home = user()?.dir;
            let profile = home.join(".claude");
            if [&self.workspace, &self.runner_home, &self.state_dir]
                .iter()
                .any(|p| home.starts_with(p) || p.starts_with(&profile))
            {
                return Err(INVALID);
            }
        }
        if let Some(path) = &self.claude_settings_file
            && (!self.claude_settings || !path.is_absolute())
        {
            return Err(INVALID);
        }
        Ok(())
    }
    pub(super) fn preferences(&self) -> Result<Preferences> {
        if !self.claude_settings {
            return Ok(Preferences::default());
        }
        let path = self
            .claude_settings_file
            .clone()
            .unwrap_or(user()?.dir.join(".claude/settings.json"));
        match path.canonicalize() {
            Ok(real)
                if real.starts_with(&self.workspace) || real.starts_with(&self.runner_home) =>
            {
                return Err(INVALID);
            }
            Err(_) if self.claude_settings_file.is_some() => return Err(INVALID),
            _ => (),
        }
        let mut prefs = settings(&path)?;
        if let Some(mode) = prefs.mode
            && (!self.modes().contains(&mode)
                || ((self.tools == Tools::Read || self.execution.defaults.read_only == Some(true))
                    && matches!(mode, Mode::Manual | Mode::AcceptEdits)))
        {
            prefs.mode = None;
        }
        Ok(prefs)
    }
    pub(super) fn claude_home(&self, cmd: &mut Command, isolated: &Path) -> Result<()> {
        if self.claude_login {
            // The official CLI selects its native OS login by home and user.
            // Never forward the parent's environment or credential files.
            let owner = user()?;
            cmd.env("HOME", owner.dir)
                .env("USER", owner.name)
                .env("CLAUDE_CODE_SAFE_MODE", "1");
        } else {
            cmd.env("HOME", isolated)
                .env("CLAUDE_CONFIG_DIR", isolated.join(".claude"));
        }
        Ok(())
    }
    pub(super) fn account_stamp(&self) -> Result<Vec<(u64, i64, i64)>> {
        if !self.claude_login {
            return Ok(vec![]);
        }
        let home = user()?.dir;
        Ok([
            home.join(".claude.json"),
            home.join(".claude/.credentials.json"),
        ]
        .into_iter()
        .map(|p: PathBuf| {
            fs::symlink_metadata(p)
                .map(|m| (m.ino(), m.mtime(), m.mtime_nsec()))
                .unwrap_or_default()
        })
        .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn projection_omits_unsafe_or_unrelated_settings() {
        let safe = clean(
            &json!({"model":"claude-fable-5-2[1m]","modelSettings":{"claude-fable-5-2":{"effortLevel":"xhigh","unsafe":"CANARY"}},
        "env":{"ANTHROPIC_API_KEY":"CANARY"},"hooks":"CANARY","mcpServers":"CANARY","permissions":{"defaultMode":"bypassPermissions","allow":["CANARY"]}}),
        );
        assert_eq!(safe.mode, None);
        assert_eq!(
            safe.cli_settings(),
            json!({"model":"claude-fable-5-2[1m]","modelSettings":{"claude-fable-5-2":{"effortLevel":"xhigh"}}})
        );
    }
}
