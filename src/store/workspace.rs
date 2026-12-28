//! Only public aliases and typed overrides can be saved. The private operator
//! policy is always applied first, including on resumption after a restart.
use super::{Db, STORAGE};
use crate::{
    Result,
    command::{Preferences, WorkspaceSettings},
    config::{Config, Grant, digest},
    execution::{ExecutionOverrides, label},
};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};
use std::borrow::Cow;

#[derive(Default)]
struct Saved {
    revision: i64,
    settings: Preferences,
    discovered: bool,
}

fn saved(db: &Connection) -> Result<Saved> {
    let row: Option<(i64, String, bool)> = db
        .query_row(
            "SELECT w.revision,w.body,coalesce(s.discovered,0)
             FROM workspace_settings w LEFT JOIN workspace_model_source s
             ON s.singleton=w.singleton AND s.revision=w.revision WHERE w.singleton=1",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()
        .db()?;
    let Some((revision, text, discovered)) = row else {
        return Ok(Saved::default());
    };
    Ok(Saved {
        revision,
        settings: serde_json::from_str(&text).map_err(|_| STORAGE)?,
        discovered,
    })
}

const BUILTINS: [&str; 3] = ["haiku", "sonnet", "opus"];

fn apply<'a>(cfg: &'a Config, settings: Preferences, discovered: bool) -> Result<Cow<'a, Config>> {
    if settings == Preferences::default() {
        return Ok(Cow::Borrowed(cfg));
    }
    let mut runtime = cfg.clone();
    let policy = &mut runtime.execution;
    for name in settings.models {
        if !cfg.legacy_catalog
            || !BUILTINS.contains(&name.as_str())
            || policy.models.insert(name.clone(), name).is_some()
        {
            return Err(crate::Error::ModelUnavailable);
        }
    }
    policy.defaults = policy.defaults.clone().overlay(&settings.defaults);
    for (name, options) in settings.profiles {
        if !label(&name) || policy.profiles.insert(name, options).is_some() {
            return Err(crate::Error::InvalidProfile);
        }
    }
    runtime.validate_saved_policy(discovered)?;
    Ok(Cow::Owned(runtime))
}

pub(super) fn active<'a>(db: &Connection, cfg: &'a Config) -> Result<Cow<'a, Config>> {
    // The operator may have removed an alias from the configuration. Keep
    // history and cancellation available, but require an explicit repair.
    let current = saved(db)?;
    Ok(
        apply(cfg, current.settings, current.discovered).unwrap_or_else(|_| {
            let mut frozen = cfg.clone();
            frozen.preferences_invalid = true;
            Cow::Owned(frozen)
        }),
    )
}

fn summary(
    cfg: &Config,
    revision: i64,
    settings: &Preferences,
    grant: &Grant,
    validation: Result<Cow<'_, Config>>,
) -> Value {
    json!({"revision":revision,"settings":settings,"can_manage":grant.can_manage(),
        "builtin_models":if cfg.legacy_catalog{&BUILTINS[..]}else{&[][..]},
        "operator_models":cfg.execution.models.keys().collect::<Vec<_>>(),
        "operator_profiles":cfg.execution.profiles.keys().collect::<Vec<_>>(),
        "operator_defaults":cfg.resolve(None,&ExecutionOverrides::default()).ok(),
        "effective":validation.as_ref().ok().map(|v|v.catalog()),"unavailable":validation.err()})
}

/// Validate the submitted selections. New defaults also affect operator
/// profiles that inherit them. Preserve every currently usable profile.
fn validate_submitted_choices(
    cfg: &Config,
    applied: &Config,
    settings: &Preferences,
) -> Result<()> {
    let inherit = ExecutionOverrides::default();
    if settings.defaults != inherit {
        applied.resolve(None, &inherit)?;
        for name in cfg.execution.profiles.keys() {
            if cfg.resolve(Some(name), &inherit).is_ok() {
                applied.resolve(Some(name), &inherit)?;
            }
        }
    }
    for name in settings.profiles.keys() {
        applied.resolve(Some(name), &inherit)?;
    }
    Ok(())
}

pub(super) fn configure(
    db: &Connection,
    cfg: &Config,
    grant: &Grant,
    a: WorkspaceSettings,
) -> Result<Value> {
    let Saved {
        revision,
        settings: current,
        discovered,
    } = saved(db)?;
    let (Some(expected), Some(request), Some(settings)) =
        (a.expected_revision, a.request_id, a.settings)
    else {
        return Ok(summary(
            cfg,
            revision,
            &current,
            grant,
            apply(cfg, current.clone(), discovered),
        ));
    };
    if !grant.can_manage() {
        return Err(crate::Error::WorkspaceSettingsForbidden);
    }
    let body = serde_json::to_string(&settings).map_err(|_| STORAGE)?;
    if body.len() > 16384 {
        return Err(crate::Error::SettingsTooLarge);
    }
    let hash = digest(format!("{expected}:{body}"));
    let prior: Option<(String, String)> = db
        .query_row(
            "SELECT hash,result FROM workspace_updates WHERE request_id=?1",
            [&request],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .db()?;
    if let Some((old, result)) = prior {
        if old != hash {
            return Err(crate::Error::RequestConflict);
        }
        return serde_json::from_str(&result).map_err(|_| STORAGE);
    }
    if expected != revision {
        return Err(crate::Error::SettingsChanged);
    }
    if super::quarantined(db)? {
        return Err(crate::Error::WorkspaceQuarantined);
    }
    if db
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM turns WHERE status IN ('queued','running','cancelling'))",
            [],
            |r| r.get::<_, bool>(0),
        )
        .db()?
    {
        return Err(crate::Error::WorkspaceBusy);
    }
    let applied = apply(cfg, settings.clone(), false)?;
    validate_submitted_choices(cfg, &applied, &settings)?;
    let result = summary(cfg, revision + 1, &settings, grant, Ok(applied));
    db.execute("INSERT INTO workspace_settings VALUES(1,?1,?2) ON CONFLICT(singleton) DO UPDATE SET revision=excluded.revision,body=excluded.body",params![revision+1,body]).db()?;
    db.execute(
        "INSERT OR REPLACE INTO workspace_model_source VALUES(1,?1,?2)",
        params![revision + 1, cfg.discovers_names()],
    )
    .db()?;
    db.execute(
        "INSERT INTO workspace_updates VALUES(?1,?2,?3)",
        params![request, hash, result.to_string()],
    )
    .db()?;
    Ok(result)
}
