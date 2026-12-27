//! Public choices are typed and bounded. Only operator configuration maps
//! a public model label to the actual Claude Code argument.
use crate::{
    Result,
    config::{Config, Tools},
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, process::Command};

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum Mode {
    #[default]
    DontAsk,
    Plan,
    AcceptEdits,
    Auto,
    Manual,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum Effort {
    Low,
    Medium,
    High,
    Xhigh,
    Max,
}

#[derive(Clone, Default, Debug, Deserialize, Serialize, JsonSchema, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct ExecutionOverrides {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub effort: Option<Effort>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub permission_mode: Option<Mode>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_turns: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_budget_usd: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub timeout_seconds: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub read_only: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub extensions: Option<Vec<String>>,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct Policy {
    pub models: BTreeMap<String, String>,
    pub auto: bool,
    pub isolated_extensions: bool,
    pub extensions: BTreeMap<String, crate::extensions::Extension>,
    pub approval_sha256: Option<String>,
    pub approval_seconds: u32,
    pub require_approval: bool,
    pub max_turns: u32,
    pub max_budget_usd: Option<f64>,
    pub defaults: ExecutionOverrides,
    pub profiles: BTreeMap<String, ExecutionOverrides>,
}
impl Default for Policy {
    fn default() -> Self {
        Self {
            models: BTreeMap::new(),
            auto: false,
            isolated_extensions: false,
            extensions: BTreeMap::new(),
            approval_sha256: None,
            approval_seconds: 120,
            require_approval: false,
            max_turns: 24,
            max_budget_usd: None,
            defaults: ExecutionOverrides::default(),
            profiles: BTreeMap::new(),
        }
    }
}

pub fn label(s: &str) -> bool {
    (1..=40).contains(&s.len())
        && s.as_bytes()[0].is_ascii_alphanumeric()
        && s.bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))
}

impl ExecutionOverrides {
    pub fn overlay(mut self, other: &Self) -> Self {
        self.extensions = other.extensions.clone().or(self.extensions);
        self.model = other.model.clone().or(self.model);
        self.effort = other.effort.or(self.effort);
        self.permission_mode = other.permission_mode.or(self.permission_mode);
        self.max_turns = other.max_turns.or(self.max_turns);
        self.max_budget_usd = other.max_budget_usd.or(self.max_budget_usd);
        self.timeout_seconds = other.timeout_seconds.or(self.timeout_seconds);
        self.read_only = other.read_only.or(self.read_only);
        self
    }
}

/// A complete, provider-independent plan. Only validated public labels are
/// serialized to history. There are no implicit permission or limit defaults.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct ResolvedExecution {
    pub read_only: bool,
    pub permission_mode: Mode,
    pub timeout_seconds: u64,
    pub max_turns: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_budget_usd: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub effort: Option<Effort>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub extensions: Vec<String>,
}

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
            cmd.arg("--model")
                .arg(cfg.execution.models.get(model).ok_or("model_unavailable")?);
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

impl Config {
    /// A running supervisor owns its launch policy. Never mix its aliases,
    /// plugin definitions or pinned executable with a replacement listener.
    /// This fingerprint is private and independent of the assignment binding.
    pub fn policy_revision(&self) -> Result<String> {
        serde_json::to_vec(&(
            "execution-v1",
            &self.execution,
            self.timeout_seconds,
            self.tools,
            &self.test_commands,
            &self.claude_path,
            &self.launcher,
            &self.model_env_file,
        ))
        .map(crate::config::digest)
        .map_err(|_| "invalid_execution_policy")
    }

    /// Evaluate each candidate against the same unresolved options as a real
    /// turn. Plan temporarily removes write tools without changing inheritance.
    pub fn preview(
        &self,
        profile: Option<&str>,
        options: &ExecutionOverrides,
    ) -> serde_json::Value {
        let effective = self.resolve(profile, options);
        let mut allowed = Vec::new();
        let mut restricted = serde_json::Map::new();
        let mut candidate = options.clone();
        for mode in [
            Mode::DontAsk,
            Mode::Plan,
            Mode::AcceptEdits,
            Mode::Manual,
            Mode::Auto,
        ] {
            candidate.permission_mode = Some(mode);
            match self.resolve(profile, &candidate) {
                Ok(_) => allowed.push(mode),
                Err(reason) => {
                    let key = serde_json::json!(mode);
                    restricted.insert(
                        key.as_str().expect("mode string").to_string(),
                        serde_json::json!(reason),
                    );
                }
            }
        }
        serde_json::json!({"effective":effective.as_ref().ok(),"unavailable":effective.err(),
            "permission_modes":allowed,"restricted_modes":restricted})
    }

    pub fn catalog(&self) -> serde_json::Value {
        let p = &self.execution;
        serde_json::json!({"extensions":self.extension_catalog(),"models":p.models.keys().collect::<Vec<_>>(),"profiles":p.profiles,
            "defaults":self.resolve(None,&ExecutionOverrides::default()).ok(),
            "default_settings":self.preview(None,&ExecutionOverrides::default()),
            "default_read_only":self.tools==Tools::Read || p.defaults.read_only==Some(true),
            "permission_modes":self.modes(),"efforts":["low","medium","high","xhigh","max"],
            "max_turns":p.max_turns,"max_budget_usd":p.max_budget_usd,"timeout_seconds":self.timeout_seconds,
            "approval_seconds":p.approval_seconds,"mcp_review":p.approval_sha256.is_some()})
    }

    pub fn validate_policy(&self) -> Result<()> {
        let p = &self.execution;
        if (p.require_approval && self.tools != Tools::Edit)
            || !(1..=3600).contains(&p.approval_seconds)
            || p.approval_sha256.as_ref().is_some_and(|v| {
                v.len() != 64
                    || !v
                        .bytes()
                        .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
            })
            || p.models.len() > 32
            || p.profiles.len() > 32
            || !(1..=512).contains(&p.max_turns)
            || p.max_budget_usd.is_some_and(|x| !valid_budget(x))
            || p.models.iter().any(|(name, id)| {
                !label(name)
                    || id.is_empty()
                    || id.len() > 200
                    || id.starts_with('-')
                    || !id
                        .bytes()
                        .all(|c| c.is_ascii_alphanumeric() || b"-._:/[]".contains(&c))
            })
        {
            return Err("invalid_execution_policy");
        }
        self.validate_extensions()?;
        self.resolve(None, &ExecutionOverrides::default())?;
        for key in p.profiles.keys() {
            if !label(key) {
                return Err("invalid_profile");
            }
            self.resolve(Some(key), &ExecutionOverrides::default())?;
        }
        Ok(())
    }

    pub fn modes(&self) -> Vec<Mode> {
        if self.execution.require_approval {
            return vec![Mode::Plan, Mode::Manual];
        }
        let mut modes = vec![Mode::DontAsk, Mode::Plan];
        if self.tools == Tools::Edit {
            modes.extend([Mode::AcceptEdits, Mode::Manual]);
        }
        if self.execution.auto {
            modes.push(Mode::Auto);
        }
        modes
    }

    pub fn resolve(
        &self,
        profile: Option<&str>,
        requested: &ExecutionOverrides,
    ) -> Result<ResolvedExecution> {
        let p = &self.execution;
        if self.preferences_invalid {
            return Err("workspace_settings_invalid");
        }
        let mut base = p.defaults.clone();
        if let Some(name) = profile {
            base = base.overlay(p.profiles.get(name).ok_or("profile_unavailable")?);
        }
        let mut o = base.overlay(requested);
        if o.model
            .as_ref()
            .is_some_and(|name| !p.models.contains_key(name))
        {
            return Err("model_unavailable");
        }
        let mode =
            *o.permission_mode
                .get_or_insert(if p.require_approval && o.read_only == Some(true) {
                    Mode::Plan
                } else if p.require_approval {
                    Mode::Manual
                } else {
                    Mode::DontAsk
                });
        let read = self.tools == Tools::Read || mode == Mode::Plan || o.read_only == Some(true);
        if !self.modes().contains(&mode)
            || (read
                && (o.read_only == Some(false) || matches!(mode, Mode::AcceptEdits | Mode::Manual)))
        {
            return Err("permission_mode_unavailable");
        }
        let max = *o.max_turns.get_or_insert(p.max_turns);
        let timeout = *o.timeout_seconds.get_or_insert(self.timeout_seconds);
        o.max_budget_usd = o.max_budget_usd.or(p.max_budget_usd);
        if !(1..=p.max_turns).contains(&max)
            || !(1..=self.timeout_seconds).contains(&timeout)
            || o.max_budget_usd
                .is_some_and(|x| !valid_budget(x) || p.max_budget_usd.is_some_and(|cap| x > cap))
        {
            return Err("execution_limit_exceeded");
        }
        let plan = ResolvedExecution {
            permission_mode: mode,
            read_only: read,
            model: o.model,
            effort: o.effort,
            max_turns: max,
            timeout_seconds: timeout,
            max_budget_usd: o.max_budget_usd,
            extensions: o.extensions.unwrap_or_default(),
        };
        self.selected(&plan)?;
        Ok(plan)
    }
}
fn valid_budget(x: f64) -> bool {
    x.is_finite() && (0.000001..=1_000_000.0).contains(&x)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    fn workspace() -> Config {
        serde_json::from_value(
            json!({"listen":"127.0.0.1:0","workspace_id":"demo","generation":1,
            "workspace":"/work","runner_home":"/home","state_dir":"/state","lease_file":"/lease",
            "claude_path":"/tool","execution":{"models":{"fast":"sonnet"},"max_budget_usd":4,
            "profiles":{"review":{"permission_mode":"plan","effort":"high"}}}}),
        )
        .unwrap()
    }
    #[test]
    fn clamp_tools_and_check_limits_before_launch() {
        let cfg = workspace();
        cfg.validate_policy().unwrap();
        let o = cfg
            .resolve(
                Some("review"),
                &ExecutionOverrides {
                    model: Some("fast".into()),
                    ..Default::default()
                },
            )
            .unwrap();
        let mut cmd = Command::new("claude");
        o.apply(&cfg, &mut cmd).unwrap();
        let args: Vec<_> = cmd.get_args().map(|s| s.to_str().unwrap()).collect();
        assert!(
            args.contains(&"Read,Grep,Glob")
                && args.contains(&"sonnet")
                && args.contains(&"high")
                && args.contains(&"plan")
        );
        for bad in [
            json!({"max_turns":25}),
            json!({"model":"sonnet"}),
            json!({"max_budget_usd":4.1}),
            json!({"read_only":false}),
            json!({"permission_mode":"acceptEdits"}),
            json!({"timeout_seconds":901}),
        ] {
            assert!(
                cfg.resolve(None, &serde_json::from_value(bad).unwrap())
                    .is_err()
            );
        }
        for bad in [
            json!({"permission_mode":"bypassPermissions"}),
            json!({"args":["--tools"]}),
        ] {
            assert!(serde_json::from_value::<ExecutionOverrides>(bad).is_err());
        }
    }
}
