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

pub(super) fn inspect(db: &Connection, cfg: &Config, grant: &Grant, a: Review) -> Result<Value> {
    if !grant.can_review() {
        return Err(crate::Error::ApprovalForbidden);
    }
    let (tool,target,expires,hash):(String,String,i64,Option<String>)=db.query_row(
        "SELECT a.tool,a.target,a.expires_at,p.sha256 FROM approvals a JOIN turns t ON t.id=a.turn_id
         LEFT JOIN preview_digests p ON p.approval_id=a.id
         WHERE a.id=?1 AND a.turn_id=?2 AND t.session_id=?3 AND a.epoch=?4 AND t.status='running'
         AND a.decision IS NULL AND a.expires_at>?5",
         params![a.approval_id,a.turn_id,a.session_id,grant.epoch,now()],
         |r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?))).optional().db()?.ok_or(crate::Error::ApprovalInactive)?;
    let mut result = json!({"approval_id":a.approval_id,"tool":tool,"target":target,"expires_at":expires,
        "preview":"withheld","stale":false});
    if let Some(hash) = hash {
        let content = Preview::load(cfg, &a.approval_id, &hash)?;
        if content.unchanged(cfg, &target) {
            result["preview"] = json!("available");
            result["diff"] = json!(content.diff);
        } else {
            result["stale"] = json!(true);
        }
    }
    Ok(result)
}

pub(super) fn decide(db: &Connection, cfg: &Config, grant: &Grant, a: Decide) -> Result<Value> {
    if !grant.can_review() {
        return Err(crate::Error::ApprovalForbidden);
    }
    let decision = match a.decision {
        Decision::Allow => "allow",
        Decision::Deny => "deny",
    };
    let (prior,expires,running):(Option<String>,i64,bool)=db.query_row(
        "SELECT a.decision,a.expires_at,t.status='running' FROM approvals a JOIN turns t ON t.id=a.turn_id
         WHERE a.id=?1 AND a.turn_id=?2 AND t.session_id=?3 AND a.epoch=?4",
        params![a.approval_id,a.turn_id,a.session_id,grant.epoch],
        |r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).optional().db()?.ok_or(crate::Error::ApprovalNotFound)?;
    if let Some(old) = prior {
        if old != decision {
            return Err(if old == "expired" || old == "cancelled" {
                crate::Error::ApprovalInactive
            } else {
                crate::Error::RequestConflict
            });
        }
    } else {
        if !running || expires <= now() {
            return Err(crate::Error::ApprovalInactive);
        }
        if a.decision == Decision::Allow {
            let review = inspect(
                db,
                cfg,
                grant,
                Review {
                    session_id: a.session_id,
                    turn_id: a.turn_id.clone(),
                    approval_id: a.approval_id.clone(),
                },
            )?;
            if review["stale"] == true {
                return Err(crate::Error::ApprovalStale);
            }
        }
        db.execute(
            "UPDATE approvals SET decision=?1 WHERE id=?2",
            params![decision, a.approval_id],
        )
        .db()?;
        event(db, &a.turn_id, "approval", decision)?;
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
            return Err(crate::Error::ApprovalUnavailable);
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
