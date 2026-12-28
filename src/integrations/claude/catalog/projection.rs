//! Map validated Claude Code choices to the operator's public model names.
use super::{Catalog, Config, Preferences, public_id};

pub(super) fn project(cfg: &mut Config, mut catalog: Catalog, prefs: Preferences) {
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
