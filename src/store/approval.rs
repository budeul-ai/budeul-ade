//! The supervisor keeps provider IDs and inputs in memory. The listener
//! sees a limited description and a fresh, one-use ADE decision ID.
use super::{Db, Store, event};
use crate::{
    Result,
    command::{Decide, Decision, Review},
    config::{Config, Grant, now},
    review::{self, Preview, PrivateCopy},
};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};
use uuid::Uuid;

pub(super) fn pending(db: &Connection, turn: &str) -> Result<Option<Value>> {
    db.query_row("SELECT a.id,a.tool,a.target,a.expires_at FROM approvals a JOIN turns t ON a.turn_id=t.id
      WHERE t.id=?1 AND t.status='running' AND decision IS NULL AND a.expires_at>?2 AND a.epoch=(SELECT epoch FROM assignment) ORDER BY a.rowid LIMIT 1",
      params![turn,now()],|r| Ok(json!({"approval_id":r.get::<_,String>(0)?,"tool":r.get::<_,String>(1)?,
        "target":r.get::<_,String>(2)?,"expires_at":r.get::<_,i64>(3)?}))).optional().db()
}
pub(super) fn list(db: &Connection, grant: &Grant) -> Result<Value> {
    let mut stmt = db
        .prepare_cached(
            "SELECT t.session_id,t.id,a.id,a.tool,a.target,a.expires_at
        FROM turns t JOIN approvals a ON a.turn_id=t.id WHERE t.status='running'
        AND a.epoch=?1 AND a.decision IS NULL AND a.expires_at>?2 ORDER BY a.rowid LIMIT 16",
        )
        .db()?;
    let pending=stmt.query_map(params![grant.epoch,now()],|r|Ok(json!({
        "session_id":r.get::<_,String>(0)?,"turn_id":r.get::<_,String>(1)?,"approval_id":r.get::<_,String>(2)?,
        "tool":r.get::<_,String>(3)?,"target":r.get::<_,String>(4)?,"expires_at":r.get::<_,i64>(5)?
    }))).db()?.collect::<rusqlite::Result<Vec<_>>>().db()?;
    Ok(json!({"count":pending.len(),"pending":pending,"can_review":grant.can_review()}))
}

struct Record {
    tool: String,
    target: String,
    expires: i64,
    preview: Option<String>,
    decision: Option<String>,
    running: bool,
}

impl Record {
    fn load(
        db: &Connection,
        grant: &Grant,
        sid: &str,
        tid: &str,
        aid: &str,
    ) -> Result<Option<Self>> {
        if !grant.can_review() {
            return Err(crate::Error::ApprovalForbidden);
        }
        db.query_row(
            "SELECT a.tool,a.target,a.expires_at,p.sha256,a.decision,t.status='running'
             FROM approvals a JOIN turns t ON t.id=a.turn_id
             LEFT JOIN preview_digests p ON p.approval_id=a.id
             WHERE a.id=?1 AND a.turn_id=?2 AND t.session_id=?3 AND a.epoch=?4",
            params![aid, tid, sid, grant.epoch],
            |r| {
                Ok(Self {
                    tool: r.get(0)?,
                    target: r.get(1)?,
                    expires: r.get(2)?,
                    preview: r.get(3)?,
                    decision: r.get(4)?,
                    running: r.get(5)?,
                })
            },
        )
        .optional()
        .db()
    }

    fn state(&self) -> &str {
        if let Some(decision) = &self.decision {
            decision
        } else if !self.running {
            "cancelled"
        } else if self.expires <= now() {
            "expired"
        } else {
            "pending"
        }
    }

    // An equality guard for one immutable proposal, never an authorization.
    // Remains reconstructible after the temporary preview file is removed.
    fn review_id(
        &self,
        cfg: &Config,
        grant: &Grant,
        sid: &str,
        tid: &str,
        aid: &str,
    ) -> Result<String> {
        Ok(crate::config::digest(
            json!([
                "review-v1",
                grant.view_scope(cfg)?,
                sid,
                tid,
                aid,
                self.tool,
                self.target,
                self.expires,
                self.preview
            ])
            .to_string(),
        ))
    }

    fn content(&self, cfg: &Config, aid: &str) -> Result<Option<Preview>> {
        self.preview
            .as_deref()
            .map(|hash| Preview::load(cfg, aid, hash))
            .transpose()
    }
}

pub(super) fn inspect(db: &Connection, cfg: &Config, grant: &Grant, a: Review) -> Result<Value> {
    let record = Record::load(db, grant, &a.session_id, &a.turn_id, &a.approval_id)?
        .ok_or(crate::Error::ApprovalInactive)?;
    let state = record.state();
    let id = record.review_id(cfg, grant, &a.session_id, &a.turn_id, &a.approval_id)?;
    let mut result = json!({"approval_id":a.approval_id,"review_id":id,"state":state,"expires_at":record.expires});
    if a.status_only {
        return Ok(result);
    }
    if state != "pending" {
        return Err(crate::Error::ApprovalInactive);
    }
    result["tool"] = json!(record.tool);
    result["target"] = json!(record.target);
    result["preview"] = json!("withheld");
    result["stale"] = json!(false);
    if let Some(content) = record.content(cfg, &a.approval_id)? {
        if content.unchanged(cfg, &record.target) {
            result["preview"] = json!("available");
            result["diff"] = json!(content.diff);
        } else {
            result["stale"] = json!(true);
        }
    }
    Ok(result)
}

pub(super) fn decide(db: &Connection, cfg: &Config, grant: &Grant, a: Decide) -> Result<Value> {
    if cfg.local() && grant.role == crate::config::Role::Reviewer && a.review_id.is_none() {
        return Err(crate::Error::ReviewMismatch);
    }
    let decision = match a.decision {
        Decision::Allow => "allow",
        Decision::Deny => "deny",
    };
    let record = Record::load(db, grant, &a.session_id, &a.turn_id, &a.approval_id)?
        .ok_or(crate::Error::ApprovalNotFound)?;
    if let Some(expected) = &a.review_id
        && *expected != record.review_id(cfg, grant, &a.session_id, &a.turn_id, &a.approval_id)?
    {
        return Err(crate::Error::ReviewMismatch);
    }
    match record.state() {
        "pending" => {
            if a.decision == Decision::Allow {
                match record.content(cfg, &a.approval_id)? {
                    Some(content) if !content.unchanged(cfg, &record.target) => {
                        return Err(crate::Error::ApprovalStale);
                    }
                    None if a.review_id.is_some() => return Err(crate::Error::PreviewUnavailable),
                    _ => (),
                }
            }
            // The review check can read files. Recheck expiry and current
            // authorization just before publishing a decision.
            if !cfg.permits_in(Some(db), grant)? {
                return Err(crate::Error::LeaseChanged);
            }
            if db.execute(
                "UPDATE approvals SET decision=?1 WHERE id=?2 AND decision IS NULL AND expires_at>?3",
                params![decision, a.approval_id, now()],
            ).db()?!=1 {return Err(crate::Error::ApprovalInactive);}
            event(db, &a.turn_id, "approval", decision)?;
        }
        "allow" | "deny" if record.decision.as_deref() == Some(decision) => (),
        "allow" | "deny" => return Err(crate::Error::RequestConflict),
        _ => return Err(crate::Error::ApprovalInactive),
    }
    Ok(json!({"approval_id":a.approval_id,"decision":decision}))
}

pub(super) fn close(db: &Connection, cfg: &Config, turn: &str) -> Result<()> {
    let mut stmt=db.prepare_cached("SELECT a.id FROM approvals a JOIN preview_digests p ON p.approval_id=a.id WHERE a.turn_id=?1").db()?;
    for id in stmt.query_map([turn], |r| r.get::<_, String>(0)).db()? {
        review::remove(cfg, &id.db()?);
    }
    db.execute(
        "UPDATE approvals SET decision='cancelled' WHERE turn_id=?1 AND decision IS NULL",
        [turn],
    )
    .db()?;
    Ok(())
}

impl Store {
    pub fn request_permission(
        &self,
        turn: &str,
        grant: &Grant,
        tool: &str,
        target: &str,
        expires: i64,
        preview: Option<(&Config, &Preview)>,
    ) -> Result<(String, Option<PrivateCopy>)> {
        let id = Uuid::new_v4().to_string();
        let file = preview
            .map(|(cfg, content)| content.store(cfg, &id))
            .transpose()?;
        let tx = self.0.unchecked_transaction().db()?;
        let count = tx
            .execute(
                "INSERT INTO approvals SELECT ?1,?2,?3,?4,?5,?6,NULL
          WHERE EXISTS(SELECT 1 FROM turns WHERE id=?2 AND status='running')
          AND (SELECT count(*) FROM approvals WHERE turn_id=?2)<128",
                params![id, turn, grant.epoch, tool, target, expires],
            )
            .db()?;
        if count != 1 {
            // Cancellation may have committed after the last supervisor poll
            // but before this approval arrived. Only a confirmed cancellation
            // request can take the normal process termination path.
            let cancelling: bool = tx
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM turns WHERE id=?1 AND status='cancelling')",
                    [turn],
                    |r| r.get(0),
                )
                .db()?;
            return Err(if cancelling {
                crate::Error::Cancelled
            } else {
                crate::Error::ApprovalUnavailable
            });
        }
        if let Some(saved) = &file {
            tx.execute(
                "INSERT INTO preview_digests VALUES(?1,?2)",
                params![id, saved.hash],
            )
            .db()?;
        }
        event(&tx, turn, "approval", "pending")?;
        tx.commit().db()?;
        Ok((id, file))
    }
    pub fn decision(&self, id: &str) -> Result<Option<String>> {
        self.0.execute("UPDATE approvals SET decision='expired' WHERE id=?1 AND decision IS NULL AND expires_at<=?2",params![id,now()]).db()?;
        self.0
            .query_row("SELECT decision FROM approvals WHERE id=?1", [id], |r| {
                r.get(0)
            })
            .db()
    }
    pub fn cancel_permission(&self, id: &str) -> Result<()> {
        self.0
            .execute(
                "UPDATE approvals SET decision='cancelled' WHERE id=?1 AND decision IS NULL",
                [id],
            )
            .db()?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Error, config::Role};
    use rusqlite::Connection;

    #[test]
    fn cancellation_committed_before_an_approval_cannot_open_a_decision() {
        let db = Store(Connection::open_in_memory().unwrap());
        db.0.execute_batch(include_str!("../schema.sql")).unwrap();
        db.0.execute_batch(
            "INSERT INTO sessions (id,request_id) VALUES ('s','open');
             INSERT INTO turns(id,session_id,request_id,prompt_hash,status,created_at)
             VALUES ('t','s','edit','hash','cancelling',0);",
        )
        .unwrap();
        let worker = Grant::client(Role::Worker, String::new());
        let request = || db.request_permission("t", &worker, "Edit", "a.rs", now() + 120, None);
        assert!(matches!(request(), Err(Error::Cancelled)));
        assert_eq!(list(&db.0, &worker).unwrap()["count"], 0);
        db.0.execute("UPDATE turns SET status='unknown'", [])
            .unwrap();
        assert!(matches!(request(), Err(Error::ApprovalUnavailable)));
    }
}
