//! Changes recorded by the detached supervisor live in the existing turn
//! journal. A new listener can replay it without keeping per-client sessions.
use super::{Db, ensure_binding};
use crate::{
    Error, Result,
    command::{Events, Page},
    config::{Config, Grant, digest, now},
};
use rusqlite::{Connection, OpenFlags, OptionalExtension, params};
use serde_json::json;
use std::time::Duration;

fn pending(db: &Connection, epoch: i64) -> Result<Vec<String>> {
    let mut query = db
        .prepare_cached(
            "SELECT a.id FROM turns t JOIN approvals a ON a.turn_id=t.id
         WHERE t.status='running' AND a.epoch=?1 AND a.decision IS NULL AND a.expires_at>?2
         ORDER BY a.rowid LIMIT 128",
        )
        .db()?;
    query
        .query_map(params![epoch, now()], |r| r.get(0))
        .db()?
        .collect::<rusqlite::Result<_>>()
        .db()
}

#[derive(Default, Clone, PartialEq, Eq)]
pub struct Head {
    pub last: i64,
    // The single execution slot makes the newest row the last transition,
    // even if a whole turn starts and finishes between samples.
    pub turn: Option<(i64, String)>,
    pub pending: Vec<String>,
    pub epoch: i64,
}

pub struct Monitor(Connection);
impl Monitor {
    pub fn open(cfg: &Config) -> Result<Self> {
        let db = Connection::open_with_flags(
            cfg.state_dir.join("sessions.sqlite3"),
            OpenFlags::SQLITE_OPEN_READ_ONLY,
        )
        .db()?;
        db.execute_batch("PRAGMA trusted_schema=OFF; PRAGMA query_only=ON;")
            .db()?;
        db.busy_timeout(Duration::from_millis(500)).db()?;
        Ok(Self(db))
    }

    pub fn sample(&mut self, cfg: &Config) -> Result<Head> {
        let tx = self.0.transaction().db()?;
        let epoch = cfg.runtime_epoch()?;
        if epoch < ensure_binding(&tx, cfg)? {
            return Err(Error::LeaseChanged);
        }
        Ok(Head {
            last: tx
                .query_row("SELECT coalesce(max(rowid),0) FROM events", [], |r| {
                    r.get(0)
                })
                .db()?,
            turn: tx
                .prepare_cached("SELECT rowid,status FROM turns ORDER BY rowid DESC LIMIT 1")
                .db()?
                .query_row([], |r| Ok((r.get(0)?, r.get(1)?)))
                .optional()
                .db()?,
            pending: pending(&tx, epoch)?,
            epoch,
        })
    }
}

pub(super) fn read(db: &Connection, cfg: &Config, grant: &Grant, args: Events) -> Result<Page> {
    let scope = grant.view_scope(cfg)?;
    let token = |turn: &str, seq: i64| {
        format!(
            "e:{turn}:{seq}:{}",
            digest(format!("feed-v1:{scope}:{turn}:{seq}"))
        )
    };
    // Use a stable turn/sequence pair at the boundary. rowid is only the
    // local traversal order, never an authorization or an external checkpoint.
    let start = token("-", 0);
    let (after, checkpoint) = match args.cursor {
        Some(cursor) if cursor != start => {
            let mut fields = cursor.split(':');
            let tid = fields.nth(1).ok_or(Error::InvalidCursor)?;
            let seq = fields
                .next()
                .and_then(|n| n.parse::<i64>().ok())
                .ok_or(Error::InvalidCursor)?;
            if token(tid, seq) != cursor {
                return Err(Error::InvalidCursor);
            }
            let offset: i64 = db
                .query_row(
                    "SELECT rowid FROM events WHERE turn_id=?1 AND seq=?2",
                    params![tid, seq],
                    |r| r.get(0),
                )
                .optional()
                .db()?
                .ok_or(Error::InvalidCursor)?;
            (offset, cursor)
        }
        Some(_) => (0, start),
        None if args.from_start => (0, start),
        None => {
            let current = db
                .query_row(
                    "SELECT turn_id,seq FROM events ORDER BY rowid DESC LIMIT 1",
                    [],
                    |r| Ok(token(&r.get::<_, String>(0)?, r.get(1)?)),
                )
                .optional()
                .db()?;
            (i64::MAX, current.unwrap_or(start))
        }
    };
    let limit = args.limit.unwrap_or(64) as usize;
    let mut rows = Vec::new();
    let mut more = false;
    if after != i64::MAX {
        let mut statement=db.prepare_cached(
            "SELECT t.session_id,e.turn_id,e.seq,e.kind,
              CASE WHEN e.kind='state' AND e.text IN ('queued','running','cancelling','cancelled','succeeded','failed','unknown')
                     OR e.kind='approval' AND e.text IN ('pending','allow','deny','expired','cancelled')
                   THEN e.text END
             FROM events e CROSS JOIN turns t ON t.id=e.turn_id
             WHERE e.rowid>?1 ORDER BY e.rowid LIMIT ?2").db()?;
        let mut result = statement.query(params![after, limit as i64 + 1]).db()?;
        while let Some(row) = result.next().db()? {
            if rows.len() == limit {
                more = true;
                break;
            }
            let tid: String = row.get(1).db()?;
            let seq: i64 = row.get(2).db()?;
            let kind: String = row.get(3).db()?;
            let signal = match kind.as_str() {
                "approval" => "approval",
                "state" => "state",
                _ => "progress",
            };
            let mut item = json!({"session_id":row.get::<_,String>(0).db()?,"turn_id":tid,"seq":seq,"kind":signal});
            if let Some(state) = row.get::<_, Option<String>>(4).db()? {
                item["state"] = json!(state);
            }
            rows.push((item, token(&tid, seq)));
        }
    }
    let mut body = json!({"next_cursor":checkpoint});
    if grant.authorize_tool(cfg, "approval_list").is_ok() {
        body["pending_approvals"] = json!(pending(db, grant.epoch)?.len());
    }
    Ok(Page {
        key: "events",
        body,
        rows,
        more,
        max_bytes: args.max_bytes.unwrap_or(61440) as usize,
    })
}
