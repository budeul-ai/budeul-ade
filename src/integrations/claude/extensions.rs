//! Only private operator configuration contains extension bodies. Clients
//! select public IDs. Running third-party code needs an isolated launcher.
use crate::{
    Result,
    config::{Config, Tools},
    execution::{Mode, ResolvedExecution, label},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, OpenOptions},
    io::Write,
    os::unix::fs::OpenOptionsExt,
    path::PathBuf,
    process::Command,
};

#[derive(Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Extension {
    SystemPrompt {
        text: String,
    },
    Context {
        text: String,
    },
    Skill {
        text: String,
    },
    Agent {
        description: String,
        prompt: String,
    },
    Mcp {
        server: Value,
        tools: Vec<String>,
    },
    Hook {
        event: String,
        command: String,
    },
    Plugin {
        directory: PathBuf,
        #[serde(default)]
        skills: Vec<String>,
    },
}

impl Extension {
    fn native(&self) -> bool {
        !matches!(
            self,
            Self::SystemPrompt { .. } | Self::Context { .. } | Self::Skill { .. }
        )
    }
    fn validate(&self, cfg: &Config) -> Result<()> {
        if self.native()
            && (!cfg.execution.isolated_extensions
                || cfg.model_env_file.is_some()
                || cfg.tools != Tools::Edit
                || cfg.execution.require_approval
                || !cfg.test_commands.is_empty())
        {
            return Err(crate::Error::IsolatedLauncherRequired);
        }
        let text = |s: &str| !s.trim().is_empty() && !s.contains('\0') && s.len() <= 16384;
        let ok = match self {
            Self::SystemPrompt { text: s }
            | Self::Context { text: s }
            | Self::Skill { text: s } => text(s),
            Self::Agent {
                description,
                prompt,
            } => text(description) && text(prompt),
            Self::Hook { event, command } => {
                text(command)
                    && matches!(
                        event.as_str(),
                        "SessionStart" | "PreToolUse" | "PostToolUse" | "Stop"
                    )
            }
            Self::Mcp { server, tools } => {
                server.is_object()
                    && (server["url"].is_string() || server["command"].is_string())
                    && (1..=24).contains(&tools.len())
                    && tools.iter().all(|t| label(t) && !t.contains("__"))
            }
            Self::Plugin { directory, skills } => {
                skills.len() <= 16
                    && skills.iter().all(|name| {
                        name.split_once(':')
                            .is_some_and(|(plugin, skill)| label(plugin) && label(skill))
                    })
                    && directory.is_absolute()
                    && directory.is_dir()
                    && directory.canonicalize().is_ok_and(|path| {
                        path == *directory
                            && [&cfg.workspace, &cfg.state_dir, &cfg.runner_home]
                                .iter()
                                .all(|base| !path.starts_with(base) && !base.starts_with(&path))
                    })
            }
        };
        ok.then_some(()).ok_or(crate::Error::InvalidExtension)
    }
}

impl Config {
    pub fn validate_extensions(&self) -> Result<()> {
        if self.execution.extensions.len() > 32 {
            return Err(crate::Error::InvalidExtension);
        }
        for (name, ext) in &self.execution.extensions {
            if !label(name) || name.contains("__") {
                return Err(crate::Error::InvalidExtension);
            }
            ext.validate(self)?;
        }
        Ok(())
    }
    pub fn extension_catalog(&self) -> Value {
        let mut entries = Vec::new();
        for (id, ext) in &self.execution.extensions {
            let kind = match ext {
                Extension::SystemPrompt { .. } => "system_prompt",
                Extension::Context { .. } => "context",
                Extension::Skill { .. } => "skill",
                Extension::Agent { .. } => "agent",
                Extension::Mcp { .. } => "mcp",
                Extension::Hook { .. } => "hook",
                Extension::Plugin { .. } => "plugin",
            };
            entries.push(json!({"id":id,"kind":kind,"isolated":ext.native()}));
        }
        json!(entries)
    }
    pub fn selected<'a>(
        &'a self,
        options: &'a ResolvedExecution,
    ) -> Result<Vec<(&'a str, &'a Extension)>> {
        let mut seen = BTreeSet::new();
        let mut agent = false;
        let mut chosen = Vec::new();
        for name in &options.extensions {
            let ext = self
                .execution
                .extensions
                .get(name)
                .ok_or(crate::Error::ExtensionUnavailable)?;
            if !seen.insert(name)
                || (matches!(ext, Extension::Agent { .. }) && std::mem::replace(&mut agent, true))
                || (ext.native() && (options.read_only || options.permission_mode != Mode::DontAsk))
            {
                return Err(crate::Error::ExtensionConflict);
            }
            chosen.push((name.as_str(), ext));
        }
        Ok(chosen)
    }
}

// Private files keep operator instructions and server parameters out of argv.
// Hold them until the CLI exits, including cancellation and launch errors.
#[derive(Default)]
pub struct Inputs(Vec<PathBuf>);
impl Inputs {
    fn write(&mut self, cfg: &Config, content: &str) -> Result<PathBuf> {
        let path = cfg
            .state_dir
            .join(format!("inputs-{}.json", uuid::Uuid::new_v4()));
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path)
            .map_err(|_| crate::Error::ExtensionIo)?;
        self.0.push(path.clone());
        file.write_all(content.as_bytes())
            .map_err(|_| crate::Error::ExtensionIo)?;
        Ok(path)
    }

    pub fn configure(
        &mut self,
        cfg: &Config,
        options: &ResolvedExecution,
        cmd: &mut Command,
    ) -> Result<()> {
        let mut instructions = Vec::new();
        let mut servers = BTreeMap::new();
        let mut hooks: BTreeMap<&str, Vec<Value>> = BTreeMap::new();
        if !cfg.execution.extensions.is_empty() {
            cmd.args(["--system-prompt-snapshot", "off"]);
        }
        for (name, ext) in cfg.selected(options)? {
            ext.validate(cfg)?;
            match ext {
                Extension::SystemPrompt { text } => instructions.push(text.clone()),
                Extension::Context { text } => {
                    instructions.push(format!("Workspace context ({name})\n{text}"))
                }
                Extension::Skill { text } => {
                    instructions.push(format!("Selected skill ({name})\n{text}"))
                }
                Extension::Agent {
                    description,
                    prompt,
                } => {
                    let mut tools = vec!["Read", "Glob", "Grep", "Edit", "Write"];
                    if !options.skill_rules(cfg)?.is_empty() {
                        tools.push("Skill");
                    }
                    let servers = options.mcp_tools(cfg)?;
                    tools.extend(servers.iter().map(String::as_str));
                    let data =
                        json!({(name):{"description":description,"prompt":prompt,"tools":tools}});
                    cmd.arg("--agents")
                        .arg(self.write(cfg, &data.to_string())?)
                        .args(["--agent", name]);
                }
                Extension::Hook { event, command } => hooks
                    .entry(event)
                    .or_default()
                    .push(json!({"hooks":[{"type":"command","command":command}]})),
                Extension::Mcp { server, .. } => {
                    servers.insert(name, server);
                }
                Extension::Plugin { directory, .. } => {
                    cmd.arg("--plugin-dir").arg(directory);
                }
            }
        }
        if !servers.is_empty() {
            // Tool search is outside the fixed built-in tool set. Supply the
            // selected server tools eagerly, including in custom agents.
            cmd.env("ENABLE_TOOL_SEARCH", "false");
            let data = json!({"mcpServers":servers});
            cmd.arg("--mcp-config")
                .arg(self.write(cfg, &data.to_string())?);
        }
        if !hooks.is_empty() {
            let data = json!({"hooks":hooks});
            cmd.arg("--settings")
                .arg(self.write(cfg, &data.to_string())?);
        }
        if !instructions.is_empty() {
            cmd.arg("--append-system-prompt-file")
                .arg(self.write(cfg, &instructions.join("\n\n"))?);
        }
        Ok(())
    }
}

impl Drop for Inputs {
    fn drop(&mut self) {
        for p in &self.0 {
            let _ = fs::remove_file(p);
        }
    }
}
impl ResolvedExecution {
    pub fn native(&self, cfg: &Config) -> Result<bool> {
        Ok(cfg.selected(self)?.iter().any(|(_, ext)| ext.native()))
    }
    pub fn skill_rules(&self, cfg: &Config) -> Result<Vec<String>> {
        let mut rules = Vec::new();
        for (_, ext) in cfg.selected(self)? {
            if let Extension::Plugin { skills, .. } = ext {
                rules.extend(skills.iter().map(|name| format!("Skill({name})")));
            }
        }
        Ok(rules)
    }
    pub fn mcp_tools(&self, cfg: &Config) -> Result<Vec<String>> {
        let mut result = Vec::new();
        for (name, ext) in cfg.selected(self)? {
            if let Extension::Mcp { tools, .. } = ext {
                result.extend(tools.iter().map(|tool| format!("mcp__{name}__{tool}")));
            }
        }
        Ok(result)
    }
}
