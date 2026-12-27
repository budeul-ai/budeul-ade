//! Explicitly opt into a previously confirmed conversation after upgrading.
//! An old denial on the first turn has no trusted provider ID to resume.
use super::{Db, export, quarantined, session};
use crate::{Result, command::Cancel};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};
use uuid::Uuid;

pub(super) fn upgrade(db: &Connection) -> Result<()> {
    db.execute("INSERT OR IGNORE INTO denied_sessions(session_id,turn_id)
        SELECT s.id,t.id FROM sessions s JOIN turns t ON t.rowid=(SELECT max(rowid) FROM turns WHERE session_id=s.id)
        WHERE s.closed=1 AND s.claude_id IS NOT NULL AND t.error='permission_denied'
        AND t.status='failed' AND t.exit_code=0
        AND EXISTS(SELECT 1 FROM turns p LEFT JOIN checks c ON c.turn_id=p.id
            WHERE p.session_id=s.id AND p.status='succeeded' AND c.turn_id IS NULL)",[]).db()?;
    Ok(())
}
pub(super) fn resume(db: &Connection, args: Cancel) -> Result<Value> {
    let key = params![args.session_id, args.turn_id];
    let (consumed,closed,provider):(bool,bool,String)=db.query_row(
        "SELECT d.consumed,s.closed,s.claude_id FROM denied_sessions d JOIN sessions s ON d.session_id=s.id
         WHERE d.session_id=?1 AND d.turn_id=?2",key,
        |r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).optional().db()?.ok_or(crate::Error::SessionNotResumable)?;
    if consumed {
        return Ok(session(&args.session_id, closed));
    }
    if quarantined(db)? {
        return Err(crate::Error::WorkspaceQuarantined);
    }
    if !closed || Uuid::parse_str(&provider).is_err() {
        return Err(crate::Error::SessionNotResumable);
    }
    let receipt = export::load(db, &args.turn_id)?.receipt;
    if receipt["session_id"] != args.session_id
        || receipt["error"] != "permission_denied"
        || receipt["status"] != "failed"
        || receipt["cli_exit_code"] != 0
    {
        return Err(crate::Error::SessionNotResumable);
    }
    let n = db
        .execute(
            "UPDATE sessions SET closed=0 WHERE id=?1 AND closed=1 AND
        (SELECT id FROM turns WHERE session_id=?1 ORDER BY rowid DESC LIMIT 1)=?2",
            key,
        )
        .db()?;
    if n != 1 {
        return Err(crate::Error::SessionNotResumable);
    }
    db.execute(
        "UPDATE denied_sessions SET consumed=1 WHERE session_id=?1 AND turn_id=?2",
        key,
    )
    .db()?;
    Ok(json!({"session_id":args.session_id,"status":"open"}))
}
