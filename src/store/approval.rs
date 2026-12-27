//! The supervisor keeps provider IDs and inputs in memory. The listener
//! sees a limited description and a fresh, one-use ADE decision ID.
use super::{Db, Store, event};
use crate::{
    Result,
    config::{Grant, now},
    protocol::{Decide, Decision},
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
pub(super) fn decide(db: &Connection, grant: &Grant, a: Decide) -> Result<Value> {
    if !grant.can_review() {
        return Err("approval_forbidden");
    }
    let decision = match a.decision {
        Decision::Allow => "allow",
        Decision::Deny => "deny",
    };
    let (prior,expires,running):(Option<String>,i64,bool)=db.query_row(
        "SELECT a.decision,a.expires_at,t.status='running' FROM approvals a JOIN turns t ON t.id=a.turn_id
         WHERE a.id=?1 AND a.turn_id=?2 AND t.session_id=?3 AND a.epoch=?4",
        params![a.approval_id,a.turn_id,a.session_id,grant.epoch],
        |r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).optional().db()?.ok_or("approval_not_found")?;
    if let Some(old) = prior {
        if old != decision {
            return Err(if old == "expired" || old == "cancelled" {
                "approval_inactive"
            } else {
                "request_conflict"
            });
        }
    } else {
        if !running || expires <= now() {
            return Err("approval_inactive");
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

pub(super) fn close(db: &Connection, turn: &str) -> Result<()> {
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
    ) -> Result<String> {
        let id = Uuid::new_v4().to_string();
        let count = self
            .0
            .execute(
                "INSERT INTO approvals SELECT ?1,?2,?3,?4,?5,?6,NULL
          WHERE EXISTS(SELECT 1 FROM turns WHERE id=?2 AND status='running')
          AND (SELECT count(*) FROM approvals WHERE turn_id=?2)<128",
                params![id, turn, grant.epoch, tool, target, expires],
            )
            .db()?;
        if count != 1 {
            return Err("approval_unavailable");
        }
        event(&self.0, turn, "approval", "pending")?;
        Ok(id)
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
