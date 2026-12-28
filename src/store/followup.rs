//! An explicit queue, never an implicit retry. The original supervisor owns promotion.
use super::{Db, PendingTurn, STORAGE, authorize, insert_turn};
use crate::{
    Result,
    command::{Delivery, Followup},
    config::{Config, Grant, digest, private_json_bounded},
};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};
use std::{
    fs::{self, OpenOptions},
    os::unix::fs::OpenOptionsExt,
    path::PathBuf,
};

fn spool(cfg: &Config, parent: &str) -> PathBuf {
    // Only called for IDs already matched against the server's turn table.
    cfg.state_dir
        .join(format!("pending-{}.json", digest(parent)))
}

pub(super) fn call(db: &Connection, cfg: &Config, grant: &Grant, a: Followup) -> Result<Value> {
    if a.action == Delivery::Immediate {
        return Err(crate::Error::LiveInputUnsupported);
    }
    if !cfg.allow_followups {
        return Err(crate::Error::QueueDisabled);
    }
    let choice = crate::command::Choice {
        profile: a.profile,
        options: a.options,
    };
    let key = params![a.session_id, a.request_id];
    let prior: Option<(String,String,String,Option<String>)>=db.query_row(
        "SELECT parent_id,prompt_hash,status,next_id FROM followups WHERE session_id=?1 AND request_id=?2",
        key,|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?))).optional().db()?;
    let reply = |status: &str, next: Option<String>| {
        json!({"session_id":a.session_id,"turn_id":a.turn_id,
        "request_id":a.request_id,"delivery":status,"next_turn_id":next})
    };
    if let Some((parent, hash, status, next)) = prior {
        if parent != a.turn_id || a.prompt.as_ref().is_some_and(|v| digest(v) != hash) {
            return Err(crate::Error::RequestConflict);
        }
        if a.action == Delivery::Queue {
            let prior: Option<String> = db
                .query_row(
                    "SELECT hash FROM followup_settings WHERE session_id=?1 AND request_id=?2",
                    key,
                    |r| r.get(0),
                )
                .optional()
                .db()?;
            if prior.unwrap_or(crate::command::Choice::default().fingerprint()?)
                != choice.fingerprint()?
            {
                return Err(crate::Error::RequestConflict);
            }
        }
        if a.action != Delivery::Withdraw || status != "pending" {
            return Ok(reply(&status, next));
        }
        db.execute(
            "UPDATE followups SET status='withdrawn' WHERE session_id=?1 AND request_id=?2",
            key,
        )
        .db()?;
        let _ = fs::remove_file(spool(cfg, &parent));
        return Ok(reply("withdrawn", None));
    }
    let prompt = a.prompt.ok_or(crate::Error::FollowupNotFound)?;
    let running: bool = db
        .query_row(
            "SELECT status='running' FROM turns WHERE id=?1 AND session_id=?2",
            params![a.turn_id, a.session_id],
            |r| r.get(0),
        )
        .optional()
        .db()?
        .ok_or(crate::Error::TurnNotFound)?;
    if super::commands::kind(db, &a.turn_id)? != crate::operation::Kind::Coding {
        return Err(crate::Error::FollowupNotSupported);
    }
    if !running {
        return Err(crate::Error::TurnNotRunning);
    }
    if db
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM turns WHERE session_id=?1 AND request_id=?2)",
            key,
            |r| r.get::<_, bool>(0),
        )
        .db()?
    {
        return Err(crate::Error::RequestConflict);
    }
    if db
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM followups WHERE parent_id=?1 AND status='pending')",
            [&a.turn_id],
            |r| r.get::<_, bool>(0),
        )
        .db()?
    {
        return Err(crate::Error::FollowupPending);
    }
    // Replays, status and withdrawal above stay available after a policy change.
    if !super::settings::matches_policy(db, cfg, &a.turn_id)? {
        return Err(crate::Error::ExecutionPolicyChanged);
    }
    db.execute(
        "INSERT INTO followups(session_id,parent_id,request_id,prompt_hash,status)
        VALUES(?1,?2,?3,?4,'pending')",
        params![a.session_id, a.turn_id, a.request_id, digest(&prompt)],
    )
    .db()?;
    let settings = super::settings::resolve(db, cfg, &a.session_id, &choice)?;
    db.execute(
        "INSERT INTO followup_settings VALUES(?1,?2,?3,?4)",
        params![a.session_id, a.request_id, choice.fingerprint()?, settings],
    )
    .db()?;
    // Keep private input out of SQLite, receipts, arguments and logs.
    let path = spool(cfg, &a.turn_id);
    let _ = fs::remove_file(&path);
    let file = OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(&path)
        .map_err(|_| STORAGE)?;
    serde_json::to_writer(&file, &(grant, prompt)).map_err(|_| STORAGE)?;
    file.sync_all().map_err(|_| STORAGE)?;
    Ok(reply("pending", None))
}

/// Complete both records under the same write transaction. Losing the supervisor
/// before or after commit cannot give any listener permission to replay a prompt.
pub(super) fn complete(
    db: &Connection,
    cfg: &Config,
    parent: &str,
    success: bool,
) -> Result<Option<(Grant, PendingTurn)>> {
    let row:Option<(String,String,String)>=db.query_row(
        "SELECT session_id,request_id,prompt_hash FROM followups WHERE parent_id=?1 AND status='pending'",
        [parent],|r| Ok((r.get(0)?,r.get(1)?,r.get(2)?))).optional().db()?;
    let Some((session, request, hash)) = row else {
        return Ok(None);
    };
    let path = spool(cfg, parent);
    let saved = private_json_bounded::<(Grant, String)>(&path, 512 * 1024);
    let _ = fs::remove_file(path);
    let queued: Option<(String, String)> = db
        .query_row(
            "SELECT hash,effective FROM followup_settings WHERE session_id=?1 AND request_id=?2
            AND json_extract(effective,'$.policy_revision')=?3",
            params![session, request, cfg.policy_revision()?],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .db()?;
    let next = if success
        && let Some((key, settings)) = queued
        && let Ok((grant, prompt)) = saved
        && digest(&prompt) == hash
        && authorize(db, cfg, &grant).is_ok()
    {
        let pending = insert_turn(db, &session, &request, prompt)?;
        super::settings::reserve(db, &pending.id, &key, &settings)?;
        Some((grant, pending))
    } else {
        None
    };
    let state = if next.is_some() {
        "scheduled"
    } else {
        "discarded"
    };
    db.execute(
        "UPDATE followups SET status=?2,next_id=?3 WHERE parent_id=?1 AND status='pending'",
        params![parent, state, next.as_ref().map(|(_, t)| &t.id)],
    )
    .db()?;
    Ok(next)
}
