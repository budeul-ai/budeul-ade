//! Settings snapshots share the reservation transaction. Only validated public
//! labels go to disk. A later session update cannot change an accepted turn.
use super::{Db, STORAGE};
use crate::{
    Result,
    command::{Choice, Settings},
    config::{Config, digest},
    execution::ResolvedExecution,
};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};

fn encode<T: serde::Serialize>(value: &T) -> Result<String> {
    serde_json::to_string(value).map_err(|_| STORAGE)
}
impl Choice {
    pub fn fingerprint(&self) -> Result<String> {
        Ok(digest(encode(self)?))
    }
}

pub(super) fn current(db: &Connection, sid: &str) -> Result<(i64, Choice)> {
    let row: Option<(i64, String)> = db
        .query_row(
            "SELECT revision,choice FROM session_settings WHERE session_id=?1",
            [sid],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .db()?;
    match row {
        None => Ok((0, Choice::default())),
        Some((rev, record)) => Ok((rev, serde_json::from_str(&record).map_err(|_| STORAGE)?)),
    }
}

pub(super) fn open(
    db: &Connection,
    cfg: &Config,
    sid: &str,
    choice: &Choice,
    replay: bool,
) -> Result<()> {
    if replay {
        let original: Option<String> = db
            .query_row(
                "SELECT original FROM session_settings WHERE session_id=?1",
                [sid],
                |r| r.get(0),
            )
            .optional()
            .db()?;
        if original.unwrap_or(Choice::default().fingerprint()?) != choice.fingerprint()? {
            return Err(crate::Error::RequestConflict);
        }
    } else {
        cfg.resolve(choice.profile.as_deref(), &choice.options)?;
        db.execute(
            "INSERT INTO session_settings VALUES(?1,?2,0,?3)",
            params![sid, choice.fingerprint()?, encode(choice)?],
        )
        .db()?;
    }
    Ok(())
}

pub(super) fn info(db: &Connection, cfg: &Config, sid: &str) -> Result<Value> {
    let (revision, choice) = current(db, sid)?;
    Ok(describe(cfg, sid, revision, choice))
}
pub(super) fn describe(cfg: &Config, sid: &str, revision: i64, choice: Choice) -> Value {
    let mut summary = cfg.preview(choice.profile.as_deref(), &choice.options);
    summary["session_id"] = json!(sid);
    summary["revision"] = json!(revision);
    summary["settings"] = json!(choice);
    summary
}

pub(super) fn configure(db: &Connection, cfg: &Config, a: Settings) -> Result<Value> {
    let sid = &a.session_id;
    let closed: bool = db
        .query_row("SELECT closed FROM sessions WHERE id=?1", [sid], |r| {
            r.get(0)
        })
        .optional()
        .db()?
        .ok_or(crate::Error::SessionNotFound)?;
    if let (Some(choice), Some(expected), Some(key)) =
        (a.settings, a.expected_revision, a.request_id)
    {
        let hash = digest(encode(&(expected, &choice))?);
        let old: Option<(String, String)> = db
            .query_row(
                "SELECT hash,result FROM settings_updates WHERE session_id=?1 AND request_id=?2",
                params![sid, key],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .db()?;
        if let Some((prior, result)) = old {
            if prior != hash {
                return Err(crate::Error::RequestConflict);
            }
            return serde_json::from_str(&result).map_err(|_| STORAGE);
        }
        if closed {
            return Err(crate::Error::SessionClosed);
        }
        if super::quarantined(db)? {
            return Err(crate::Error::WorkspaceQuarantined);
        }
        if current(db, sid)?.0 != expected {
            return Err(crate::Error::SettingsChanged);
        }
        cfg.resolve(choice.profile.as_deref(), &choice.options)?;
        db.execute("INSERT INTO session_settings VALUES(?1,?2,1,?3) ON CONFLICT(session_id) DO UPDATE SET revision=revision+1,choice=excluded.choice",
            params![sid,Choice::default().fingerprint()?,encode(&choice)?]).db()?;
        let result = info(db, cfg, sid)?;
        db.execute(
            "INSERT INTO settings_updates VALUES(?1,?2,?3,?4)",
            params![sid, key, hash, encode(&result)?],
        )
        .db()?;
        return Ok(result);
    }
    info(db, cfg, sid)
}

pub(super) fn resolve(db: &Connection, cfg: &Config, sid: &str, choice: &Choice) -> Result<String> {
    let (_, saved) = current(db, sid)?;
    let (profile, options) = if choice.profile.is_some() {
        (choice.profile.clone(), choice.options.clone())
    } else {
        (saved.profile, saved.options.overlay(&choice.options))
    };
    let effective = cfg.resolve(profile.as_deref(), &options)?;
    encode(&json!({"profile":profile,"options":effective,"policy_revision":cfg.policy_revision()?}))
}

pub(super) fn reserve(db: &Connection, turn: &str, hash: &str, record: &str) -> Result<()> {
    db.execute(
        "INSERT INTO turn_settings VALUES(?1,?2,?3)",
        params![turn, hash, record],
    )
    .db()?;
    Ok(())
}
pub(super) fn replay(db: &Connection, turn: &str, choice: &Choice) -> Result<()> {
    let prior: Option<String> = db
        .query_row(
            "SELECT hash FROM turn_settings WHERE turn_id=?1",
            [turn],
            |r| r.get(0),
        )
        .optional()
        .db()?;
    if prior.unwrap_or(Choice::default().fingerprint()?) != choice.fingerprint()? {
        return Err(crate::Error::RequestConflict);
    }
    Ok(())
}
pub(super) fn matches_policy(db: &Connection, cfg: &Config, id: &str) -> Result<bool> {
    let revision = cfg.policy_revision()?;
    db.query_row("SELECT EXISTS(SELECT 1 FROM turn_settings WHERE turn_id=?1 AND json_extract(effective,'$.policy_revision')=?2)",params![id,revision],|r|r.get(0)).db()
}

pub(super) fn turn(db: &Connection, id: &str) -> Result<Option<Value>> {
    let record: Option<String> = db
        .query_row(
            "SELECT effective FROM turn_settings WHERE turn_id=?1",
            [id],
            |r| r.get(0),
        )
        .optional()
        .db()?;
    record.as_deref().map(public_turn).transpose()
}
pub(super) fn public_turn(record: &str) -> Result<Value> {
    let mut result: Value = serde_json::from_str(record).map_err(|_| STORAGE)?;
    result
        .as_object_mut()
        .ok_or(STORAGE)?
        .remove("policy_revision");
    Ok(result)
}

impl super::Store {
    pub fn options(&self, id: &str, cfg: &Config) -> Result<ResolvedExecution> {
        if !matches_policy(&self.0, cfg, id)? {
            return Err(crate::Error::ExecutionPolicyChanged);
        }
        let value = turn(&self.0, id)?.ok_or(STORAGE)?;
        serde_json::from_value(value["options"].clone()).map_err(|_| STORAGE)
    }
}
