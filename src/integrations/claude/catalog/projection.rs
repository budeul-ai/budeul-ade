//! Map validated Claude Code choices to the operator's public model names.
use super::{Catalog, Config, Model, Preferences, public_id};

/// The CLI can report a bare ID for a long-context selector. The reverse
/// would attach a long-context model's limits to a standard selection.
fn pinned_row(rows: &[Model], id: &str) -> Option<usize> {
    if !public_id(id) {
        return None;
    }
    let long = id.strip_suffix("[1m]");
    rows.iter().position(|row| {
        row.value != "default"
            && row.value.ends_with("[1m]") == long.is_some()
            && (row.resolved_model == id || long == Some(row.resolved_model.as_str()))
    })
}

/// Give every operator alias the capabilities of one CLI row, preferring an
/// exact selector. The allowlist remains the public surface. A private routing
/// name never becomes either a choice or an observation.
fn aliases(cfg: &Config, rows: &[Model]) -> Vec<Model> {
    let mut found = vec![];
    for (alias, id) in &cfg.execution.models {
        let exact = rows
            .iter()
            .position(|row| row.value != "default" && row.value == *id);
        if let Some(at) = exact.or_else(|| pinned_row(rows, id)) {
            found.push((at, alias));
        }
    }
    // CLI order first, then alias order for names that share a row.
    found.sort();
    found
        .into_iter()
        .map(|(at, alias)| Model {
            value: alias.clone(),
            display_name: alias.clone(),
            resolved_model: cfg
                .public_models
                .get(&rows[at].resolved_model)
                .unwrap_or(alias)
                .clone(),
            efforts: rows[at].efforts.clone(),
            supports_auto: rows[at].supports_auto,
        })
        .collect()
}

pub(super) fn project(cfg: &mut Config, mut catalog: Catalog, prefs: Preferences) {
    let explicit = !cfg.execution.models.is_empty();
    if explicit || !cfg.local() {
        catalog.models = aliases(cfg, &catalog.models);
        catalog.default_model = None;
        catalog.applied_model = None;
        catalog.applied_effort = None;
    } else {
        // A profile can pin the whole canonical ID even when the CLI lists
        // the same model by family. Preserve both choices and their semantics.
        if let Some(id) = prefs.model.as_deref()
            && catalog.models.len() < 32
            && !catalog.models.iter().any(|m| m.value == id)
            && let Some(at) = pinned_row(&catalog.models, id)
        {
            let mut row = catalog.models[at].clone();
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
        catalog.discovered_names = !cfg.execution.models.is_empty();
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        Error, Result,
        execution::{Effort, ResolvedExecution},
    };
    use serde_json::{Value, json};

    fn config(models: Value) -> Config {
        serde_json::from_value(json!({
            "listen":"127.0.0.1:0","workspace_id":"demo","generation":1,"access":"local",
            "workspace":"/work","runner_home":"/home","state_dir":"/state",
            "claude_path":"/tool","execution":{"auto":true,"models":models}
        }))
        .unwrap()
    }

    // Every selector resolves to the same bare ID, including a long one.
    fn row(value: &str, efforts: &[Effort], auto: bool) -> Model {
        Model {
            value: value.into(),
            display_name: "CLI label".into(),
            resolved_model: "claude-opus-5-6".into(),
            efforts: Some(efforts.to_vec()),
            supports_auto: Some(auto),
        }
    }

    fn listed(models: Vec<Model>) -> Catalog {
        Catalog {
            models,
            ..Default::default()
        }
    }

    fn names(cfg: &Config) -> Vec<&str> {
        let catalog = cfg.model_catalog.as_ref().unwrap();
        catalog.models.iter().map(|m| m.value.as_str()).collect()
    }

    fn resolve(cfg: &Config, options: Value) -> Result<ResolvedExecution> {
        cfg.resolve(None, &serde_json::from_value(options).unwrap())
    }

    #[test]
    fn every_alias_enforces_the_capabilities_of_its_own_row() {
        let mut cfg = config(json!({
            "current":"claude-opus-5-6","family":"opus","long":"claude-opus-5-6[1m]",
            "old":"claude-opus-5-5","plain":"default","same":"claude-opus-5-6"
        }));
        let routes = cfg.execution.models.clone();
        let rows = vec![
            row("default", &[Effort::Max], true),
            row("opus[1m]", &[Effort::Max], true),
            row("opus", &[Effort::High], false),
        ];
        project(&mut cfg, listed(rows), Preferences::default());
        // CLI order, then alias order. "old" and "plain" match no selector.
        assert_eq!(names(&cfg), ["long", "current", "family", "same"]);
        assert_eq!(cfg.execution.models, routes);
        assert!(!json!(cfg.model_catalog).to_string().contains("claude-"));
        for alias in ["current", "family", "same"] {
            resolve(&cfg, json!({"model":alias,"effort":"high"})).unwrap();
            assert!(matches!(
                resolve(&cfg, json!({"model":alias,"effort":"max"})),
                Err(Error::EffortUnavailable)
            ));
            assert!(matches!(
                resolve(&cfg, json!({"model":alias,"permission_mode":"auto"})),
                Err(Error::PermissionModeUnavailable)
            ));
        }
        resolve(&cfg, json!({"model":"long","effort":"max"})).unwrap();
        resolve(&cfg, json!({"model":"long","permission_mode":"auto"})).unwrap();
    }

    #[test]
    fn exact_selector_beats_a_canonical_match_and_keeps_the_public_label() {
        let mut cfg = config(json!({"family":"opus","pinned":"claude-opus-5-6"}));
        cfg.public_models
            .insert("claude-opus-5-6".into(), "Opus".into());
        let rows = vec![
            row("opus", &[Effort::High], true),
            row("claude-opus-5-6", &[Effort::Low], true),
        ];
        project(&mut cfg, listed(rows), Preferences::default());
        assert_eq!(names(&cfg), ["family", "pinned"]);
        assert!(matches!(
            resolve(&cfg, json!({"model":"pinned","effort":"high"})),
            Err(Error::EffortUnavailable)
        ));
        let catalog = cfg.model_catalog.as_ref().unwrap();
        assert!(catalog.models.iter().all(|m| m.resolved_model == "Opus"));
    }

    #[test]
    fn a_conflicting_context_cannot_supply_limits_for_either_pinned_version() {
        let mut cfg = config(json!({
            "base":"claude-opus-5-6","long":"claude-opus-5-6[1m]"
        }));
        let mut ambiguous = row("opus", &[Effort::High], true);
        ambiguous.resolved_model.push_str("[1m]");
        project(&mut cfg, listed(vec![ambiguous]), Preferences::default());
        assert!(names(&cfg).is_empty());
    }

    #[test]
    fn a_standard_personal_pin_cannot_silently_select_a_long_resolution() {
        let mut cfg = config(json!({}));
        let mut ambiguous = row("opus", &[Effort::High], true);
        ambiguous.resolved_model.push_str("[1m]");
        let prefs = Preferences {
            model: Some("claude-opus-5-6".into()),
            ..Default::default()
        };
        project(&mut cfg, listed(vec![ambiguous]), prefs);
        assert!(cfg.model_catalog.as_ref().unwrap().preference_unavailable);
        assert!(matches!(
            resolve(&cfg, json!({})),
            Err(Error::ModelUnavailable)
        ));
        // A deliberate selector choice remains available to the caller.
        resolve(&cfg, json!({"model":"opus"})).unwrap();
    }

    #[test]
    fn personal_pin_never_borrows_the_long_context_row() {
        let mut cfg = config(json!({}));
        let rows = vec![
            row("opus[1m]", &[Effort::Max], true),
            row("opus", &[Effort::High], false),
        ];
        let prefs = Preferences {
            model: Some("claude-opus-5-6".into()),
            ..Default::default()
        };
        project(&mut cfg, listed(rows), prefs);
        assert_eq!(names(&cfg), ["opus[1m]", "opus", "claude-opus-5-6"]);
        assert!(matches!(
            resolve(&cfg, json!({"effort":"max"})),
            Err(Error::EffortUnavailable)
        ));
    }
}
