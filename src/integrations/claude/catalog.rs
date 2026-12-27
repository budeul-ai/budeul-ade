//! Only a trusted, pinned launcher is queried. No user message is sent.
//! Project files, CLI diagnostics, account details and provider routes never
//! enter the public projection or a persisted cache.
use super::profile::Preferences;
use crate::{
    Error, Result,
    config::{Config, SETUP_TOKEN, digest},
    execution::{Effort, Mode, ResolvedExecution},
};
use nix::{
    sys::signal::{Signal, killpg},
    unistd::Pid,
};
use serde::Serialize;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    io::{Read, Write},
    os::unix::process::CommandExt,
    process::{Command, Stdio},
    sync::{Arc, Mutex, mpsc},
    thread,
    time::{Duration, Instant},
};

const MAX_OUTPUT: usize = 2 * 1024 * 1024;
const DEADLINE: Duration = Duration::from_secs(7);

#[derive(Clone, Serialize)]
pub struct Model {
    pub value: String,
    pub display_name: String,
    pub resolved_model: String,
    pub efforts: Option<Vec<Effort>>,
    pub supports_auto: Option<bool>,
}
#[derive(Clone, Serialize, Default)]
pub struct Catalog {
    pub available: bool,
    pub models: Vec<Model>,
    pub default_model: Option<String>,
    pub applied_model: Option<String>,
    pub applied_effort: Option<Effort>,
    pub cli_version: Option<String>,
    pub model_efforts: BTreeMap<String, Effort>,
    pub preference_unavailable: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<Error>,
}

impl Catalog {
    pub fn validate(&self, plan: &ResolvedExecution) -> Result<()> {
        let Some(model) = self
            .models
            .iter()
            .find(|row| row.value == plan.model.as_deref().unwrap_or("default"))
        else {
            return Ok(());
        };
        if let (Some(chosen), Some(efforts)) = (plan.effort, &model.efforts)
            && !efforts.contains(&chosen)
        {
            return Err(Error::EffortUnavailable);
        }
        if plan.permission_mode == Mode::Auto && model.supports_auto == Some(false) {
            return Err(Error::PermissionModeUnavailable);
        }
        Ok(())
    }
}

// Accept canonical first-party names. A gateway model or arbitrary CLI label
// is never converted into a public identifier by this heuristic.
pub fn public_id(id: &str) -> bool {
    let base = id.strip_suffix("[1m]").unwrap_or(id);
    if id.len() > 64 {
        return false;
    }
    let Some(rest) = base.strip_prefix("claude-") else {
        return false;
    };
    let mut parts = rest.split('-');
    let Some(family) = parts.next() else {
        return false;
    };
    if !(2..=20).contains(&family.len()) || !family.bytes().all(|b| b.is_ascii_lowercase()) {
        return false;
    }
    let versions = parts.collect::<Vec<_>>();
    (1..=3).contains(&versions.len())
        && versions
            .iter()
            .all(|s| !s.is_empty() && s.len() <= 8 && s.bytes().all(|b| b.is_ascii_digit()))
}

fn model(row: &Value) -> Option<Model> {
    let value = row["value"].as_str()?;
    let resolved = row["resolvedModel"].as_str().filter(|id| public_id(id))?;
    let family = resolved.split('-').nth(1)?;
    let selector = value.strip_suffix("[1m]").unwrap_or(value);
    if row["disabled"] == true
        || !(value == "default"
            || selector == family
            || (public_id(value) && selector == resolved.trim_end_matches("[1m]")))
    {
        return None;
    }
    let mut title = resolved
        .trim_start_matches("claude-")
        .trim_end_matches("[1m]")
        .split('-');
    let mut name = title.next()?.to_string();
    name[0..1].make_ascii_uppercase();
    let version = title.take(2).collect::<Vec<_>>().join(".");
    let context = if value.ends_with("[1m]") { " [1m]" } else { "" };
    let efforts = match row["supportsEffort"].as_bool() {
        Some(false) => Some(vec![]),
        _ => row["supportedEffortLevels"].as_array().map(|entries| {
            let mut values = vec![];
            for entry in entries.iter().take(16) {
                if let Ok(level) = serde_json::from_value::<Effort>(entry.clone())
                    && !values.contains(&level)
                {
                    values.push(level);
                }
            }
            values
        }),
    };
    Some(Model {
        value: value.into(),
        display_name: format!("{name} {version}{context}"),
        resolved_model: resolved.into(),
        efforts,
        supports_auto: row["supportsAutoMode"].as_bool(),
    })
}

fn decode(bytes: &[u8]) -> Option<Catalog> {
    let mut frames = BTreeMap::new();
    for line in bytes.split(|c| *c == b'\n') {
        let Ok(frame) = serde_json::from_slice::<Value>(line) else {
            continue;
        };
        let response = &frame["response"];
        if frame["type"] != "control_response" || response["subtype"] != "success" {
            continue;
        }
        let Some(key @ ("list_models" | "get_settings" | "initialize")) =
            response["request_id"].as_str()
        else {
            continue;
        };
        if frames
            .insert(key.to_owned(), response["response"].clone())
            .is_some()
        {
            return None;
        }
    }
    let init = frames.remove("initialize").unwrap_or_default();
    let saved = frames.remove("get_settings").unwrap_or_default();
    let list = frames.remove("list_models").unwrap_or_default();
    if saved["applied"]["apiProvider"]
        .as_str()
        .is_some_and(|value| !matches!(value, "firstParty" | "anthropic"))
    {
        return None;
    }
    let mut seen = BTreeSet::new();
    // Only use initialize for versions without list_models. A narrower
    // authoritative list must not regain choices from the fallback.
    let models: Vec<_> = list["models"]
        .as_array()
        .or_else(|| init["models"].as_array())?
        .iter()
        .take(128)
        .filter_map(model)
        .filter(|item| seen.insert(item.value.clone()))
        .take(32)
        .collect();
    if models.is_empty() {
        return None;
    }
    let version = init["claude_code_version"]
        .as_str()
        .filter(|v| {
            !v.is_empty() && v.len() < 40 && v.bytes().all(|b| b == b'.' || b.is_ascii_digit())
        })
        .map(str::to_owned);
    let applied = saved["applied"]["model"]
        .as_str()
        .filter(|v| models.iter().any(|row| row.resolved_model == *v))
        .map(str::to_owned);
    Some(Catalog {
        available: true,
        default_model: models
            .iter()
            .find(|m| m.value == "default")
            .map(|m| m.resolved_model.clone()),
        applied_model: applied,
        applied_effort: serde_json::from_value(saved["applied"]["effort"].clone()).ok(),
        cli_version: version,
        models,
        ..Catalog::default()
    })
}

fn run(mut cmd: Command) -> Option<Catalog> {
    let mut child = cmd
        .process_group(0)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let group = Pid::from_raw(child.id() as i32);
    let mut input = child.stdin.take()?;
    let mut output = child.stdout.take()?.take(MAX_OUTPUT as u64 + 1);
    let (tx, rx) = mpsc::sync_channel(1);
    thread::spawn(move || {
        let mut raw = Vec::new();
        let result = output.read_to_end(&mut raw);
        let _ = tx.send(result.map(|_| raw));
    });
    let due = Instant::now() + DEADLINE;
    let completed = (|| {
        for name in ["list_models", "get_settings", "initialize"] {
            writeln!(
                input,
                "{}",
                json!({"type":"control_request","request_id":name,"request":{"subtype":name}})
            )
            .ok()?;
        }
        drop(input);
        let raw = rx
            .recv_timeout(due.saturating_duration_since(Instant::now()))
            .ok()?
            .ok()?;
        if raw.len() > MAX_OUTPUT {
            return None;
        }
        while Instant::now() < due {
            if let Ok(Some(exit)) = child.try_wait() {
                return Some(if exit.success() { decode(&raw) } else { None });
            }
            thread::sleep(Duration::from_millis(10));
        }
        None
    })();
    if completed.is_none() {
        let _ = killpg(group, Signal::SIGKILL);
        let _ = child.kill();
        let _ = child.wait();
    }
    completed.flatten()
}

fn query(
    cfg: &Config,
    env: &BTreeMap<String, String>,
    prefs: &Preferences,
) -> Result<Option<Catalog>> {
    let (guard, program) = cfg
        .launcher
        .as_ref()
        .ok_or(Error::LauncherMissing)?
        .verified(&cfg.claude_path)?;
    let tmp = tempfile::Builder::new()
        .prefix("catalog-")
        .tempdir_in(&cfg.state_dir)
        .map_err(|_| Error::StorageUnavailable)?;
    let mut cmd = Command::new(program);
    cmd.current_dir(tmp.path())
        .env_clear()
        .env("PATH", "/usr/local/bin:/usr/bin:/bin")
        .env("SHELL", "/bin/bash")
        .env("LANG", "en_US.UTF-8")
        .env("CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC", "1")
        .envs(env)
        .args([
            "-p",
            "--input-format",
            "stream-json",
            "--output-format",
            "stream-json",
            "--verbose",
            "--no-session-persistence",
            "--restricted",
            "--safe-mode",
            "--strict-mcp-config",
            "--disable-slash-commands",
            "--tools",
            "",
            "--permission-mode",
            "dontAsk",
        ]);
    cfg.claude_home(&mut cmd, tmp.path())?;
    let settings = prefs.cli_settings();
    if settings != json!({}) && cfg.execution.models.is_empty() {
        cmd.arg("--settings").arg(settings.to_string());
    }
    let catalog = run(cmd);
    drop(guard);
    Ok(catalog)
}

fn project(cfg: &mut Config, mut catalog: Catalog, prefs: Preferences) {
    let explicit = !cfg.execution.models.is_empty();
    catalog.models.retain_mut(|row| {
        if !explicit && cfg.local() {
            return true;
        }
        if row.value == "default" {
            return false;
        }
        // The operator's allowlist remains the public surface. A private
        // routing name never becomes either a choice or an observation.
        if let Some((key, _)) = cfg
            .execution
            .models
            .iter()
            .find(|(_, id)| **id == row.value)
        {
            row.value = key.clone();
            row.resolved_model = cfg
                .public_models
                .get(&row.resolved_model)
                .cloned()
                .unwrap_or_else(|| key.clone());
            row.display_name = key.clone();
            true
        } else {
            false
        }
    });
    if explicit || !cfg.local() {
        catalog.default_model = None;
        catalog.applied_model = None;
        catalog.applied_effort = None;
    }
    if !explicit && cfg.local() {
        // A profile can pin the whole canonical ID even when the CLI lists
        // the same model by family. Preserve both choices and their semantics.
        if let Some(id) = prefs.model.as_deref().filter(|s| public_id(s))
            && catalog.models.len() < 32
            && !catalog.models.iter().any(|m| m.value == id)
            && let Some(mut row) = catalog
                .models
                .iter()
                .find(|m| {
                    m.value != "default"
                        && m.resolved_model.trim_end_matches("[1m]") == id.trim_end_matches("[1m]")
                        && m.value.ends_with("[1m]") == id.ends_with("[1m]")
                })
                .cloned()
        {
            row.value = id.into();
            row.display_name = id.into();
            catalog.models.push(row);
        }
        for item in &catalog.models {
            if item.value != "default" {
                cfg.execution
                    .models
                    .insert(item.value.clone(), item.value.clone());
                cfg.public_models
                    .entry(item.resolved_model.clone())
                    .or_insert(item.resolved_model.clone());
            }
        }
    }
    if cfg.local() && !explicit {
        let defaults = &mut cfg.execution.defaults;
        catalog.preference_unavailable = prefs.unsupported_model;
        if defaults.model.is_none()
            && let Some(id) = prefs.model.as_deref().filter(|v| *v != "default")
        {
            // Keep a selected long-context variant exact. Never silently
            // downgrade a named [1m] selection to the base alias.
            let row = catalog.models.iter().find(|r| r.value == id);
            if let Some(model) = row {
                defaults.model = Some(model.value.clone());
            } else {
                catalog.preference_unavailable = true;
            }
        }
        for model in &catalog.models {
            let selected = prefs
                .per_model
                .get(&model.value)
                .or_else(|| prefs.per_model.get(&model.resolved_model))
                .or_else(|| {
                    prefs
                        .per_model
                        .get(model.resolved_model.trim_end_matches("[1m]"))
                });
            if let Some(level) = selected.copied().or(prefs.effort)
                && model
                    .efforts
                    .as_ref()
                    .is_none_or(|levels| levels.contains(&level))
            {
                catalog.model_efforts.insert(model.value.clone(), level);
            }
        }
        defaults.permission_mode = defaults.permission_mode.or(prefs.mode);
    }
    cfg.legacy_catalog = false;
    catalog.available = !catalog.models.is_empty();
    cfg.model_catalog = Some(catalog);
}

struct Entry {
    key: String,
    loaded: Instant,
    runtime: Arc<Config>,
}
impl Entry {
    fn fresh(&self, key: &str, at: Instant) -> bool {
        let available = self
            .runtime
            .model_catalog
            .as_ref()
            .is_some_and(|c| c.available);
        self.key == key
            && at.saturating_duration_since(self.loaded)
                < Duration::from_secs(if available { 300 } else { 15 })
    }
}

#[derive(Default)]
pub struct Cache(Mutex<Option<Entry>>);
impl Cache {
    /// Invalid personal preferences must not hide history or prevent an
    /// operator from cancelling a job. Mutations always use current().
    pub fn for_display(&self, base: &Arc<Config>) -> Result<Arc<Config>> {
        match self.current(base, false) {
            Err(Error::InvalidClaudeProfile) => {
                let mut runtime = (**base).clone();
                runtime.preferences_invalid = true;
                runtime.model_catalog = Some(Catalog {
                    error: Some(Error::InvalidClaudeProfile),
                    ..Default::default()
                });
                Ok(Arc::new(runtime))
            }
            other => other,
        }
    }
    pub fn current(&self, base: &Arc<Config>, refresh: bool) -> Result<Arc<Config>> {
        if !base.model_discovery {
            return if refresh {
                Err(Error::ModelDiscoveryDisabled)
            } else {
                Ok(base.clone())
            };
        }
        let requested = Instant::now();
        let env = base.model_env()?;
        let launcher = base.launcher.as_ref().ok_or(Error::LauncherMissing)?;
        drop(launcher.verified(&base.claude_path)?);
        let first_party = env.is_empty() || (env.len() == 1 && env.contains_key(SETUP_TOKEN));
        // Never let the OS user's preferences constrain an unrelated route or
        // a fixed operator catalog. These can have their own Model and Effort.
        let prefs = if first_party && base.execution.models.is_empty() {
            base.preferences()?
        } else {
            Preferences::default()
        };
        let key = digest(
            serde_json::to_vec(&(
                &env,
                launcher,
                &base.execution,
                &prefs,
                base.account_stamp()?,
                base.claude_login,
            ))
            .map_err(|_| Error::InvalidExecutionPolicy)?,
        );
        let mut cache = self.0.lock().map_err(|_| Error::StorageUnavailable)?;
        if let Some(entry) = cache.as_ref()
            && (!refresh || entry.loaded >= requested)
            && entry.fresh(&key, requested)
        {
            return Ok(entry.runtime.clone());
        }
        let mut runtime = (**base).clone();
        let catalog = if first_party {
            query(base, &env, &prefs)?
        } else {
            None
        };
        project(&mut runtime, catalog.unwrap_or_default(), prefs);
        // Persist only a one-way policy fingerprint. Native profile metadata
        // can change on every launch and only invalidates the probe cache.
        runtime.discovery_revision = Some(digest(
            serde_json::to_vec(&(
                base.claude_login,
                base.claude_settings,
                &base.claude_settings_file,
                &env,
                &runtime.model_catalog,
            ))
            .map_err(|_| Error::InvalidExecutionPolicy)?,
        ));
        let runtime = Arc::new(runtime);
        *cache = Some(Entry {
            key,
            loaded: Instant::now(),
            runtime: runtime.clone(),
        });
        Ok(runtime)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn old_cli_can_return_initialize_only_and_untrusted_fields_never_escape() {
        let init = json!({"type":"control_response","response":{"request_id":"initialize","subtype":"success",
            "response":{"account":{"id":"private"},"models":[{"value":"future","resolvedModel":"claude-future-9-2","displayName":"private@example.com","description":"/private/route"},{"value":"hidden","resolvedModel":"private/gateway"}]}}});
        let result = decode(init.to_string().as_bytes()).unwrap();
        assert_eq!(result.models.len(), 1);
        assert_eq!(result.models[0].display_name, "Future 9.2");
        assert!(!json!(result).to_string().contains("private"));
        assert!(decode(b"unsupported").is_none());
        assert!(decode(format!("{init}\n{init}").as_bytes()).is_none());
    }

    #[test]
    fn refresh_window_is_shorter_for_failure_and_changes_invalidate_immediately() {
        let mut cfg:Config=serde_json::from_value(json!({"listen":"127.0.0.1:0","workspace_id":"demo","generation":1,
            "workspace":"/work","runner_home":"/home","state_dir":"/state","access":"local","claude_path":"/tool"})).unwrap();
        cfg.model_catalog = Some(Catalog {
            available: true,
            ..Default::default()
        });
        let at = Instant::now();
        let mut cached = Entry {
            key: "a".into(),
            loaded: at,
            runtime: Arc::new(cfg),
        };
        assert!(cached.fresh("a", at + Duration::from_secs(299)));
        assert!(!cached.fresh("b", at));
        assert!(!cached.fresh("a", at + Duration::from_secs(300)));
        Arc::make_mut(&mut cached.runtime).model_catalog = None;
        assert!(!cached.fresh("a", at + Duration::from_secs(15)));
    }
}
