//! Read a single committed snapshot. Compact pages include both MCP representations.
use super::{Db, STORAGE, quarantined, reference, session};
use crate::{
    Result,
    command::{Discovery, EVENT_PAGE as PAGE, List, Read, TurnData, View, position},
    config::{Config, Grant, Role, digest},
};

use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};

/// Read slot and journal checkpoint in the same snapshot. A client may start
/// waiting at this cursor without missing a change following its inspection.
pub(super) fn capabilities(
    db: &Connection,
    cfg: &Config,
    grant: &Grant,
    a: Discovery,
) -> Result<Value> {
    let allowed = |name| grant.authorize_tool(cfg, name).is_ok();
    let mut slot = slot(db)?;
    let mut result = cfg.capabilities(slot["state"] == "quarantined", a.status_only);
    result["assignment_id"] = json!(digest(format!("assignment-v1:{}", cfg.binding()?)));
    result["caller"] = json!({
        "role":grant.role_name(),
        "can_start":allowed("turn_start"),
        "can_manage":grant.can_manage(),
        "can_review":grant.can_review(),
        "turn_read_views":match grant.role {
            Role::Settings=>vec![],
            Role::Reviewer if cfg.local()=>vec!["status"],
            _=>vec!["status","events","answer"],
        },
    });
    result["approval_views"] = json!(
        ["approval_list", "approval_read"]
            .into_iter()
            .filter(|name| allowed(name))
            .collect::<Vec<_>>()
    );
    result["resources"] = json!(grant.resources(cfg));
    let mut pending = false;
    if allowed("workspace_events") {
        let head = super::events::read(db, cfg, grant, Default::default())?.body;
        result["workspace_events"]["resources"] = result["resources"].clone();
        result["workspace_events"]["next_cursor"] = head["next_cursor"].clone();
        if let Some(count) = head["pending_approvals"].as_u64() {
            pending = count != 0;
            result["workspace_events"]["pending_approvals"] = json!(count);
        }
    } else if allowed("approval_list") && slot["status"] == "running" {
        // Approval-only observers have no journal. Use the same pending
        // decision as turn_read without granting or reading the event feed.
        let turn = slot["turn_id"].as_str().ok_or(STORAGE)?;
        pending = super::approval::pending(db, turn)?.is_some();
    }
    if pending {
        slot["phase"] = json!("waiting_for_approval");
    }
    if allowed("turn_read") {
        result["execution_slot"] = slot;
    }
    if !allowed("turn_start") {
        result["input_modes"] = json!([]);
    }
    for (name, key) in [
        ("workspace_events", "workspace_events"),
        ("session_history", "session_history"),
        ("approval_read", "approval_recovery"),
        ("check_start", "check_targets"),
        ("check_start", "check_timeout_seconds"),
    ] {
        if !allowed(name) {
            result
                .as_object_mut()
                .expect("capabilities object")
                .remove(key);
        }
    }
    if allowed("exec_command")
        && let Some(commands) = &cfg.commands
    {
        result["exec_command"] = json!({
            "shell":"sh","workspace":"read_only","network":false,"interactive":false,
            "cmd_bytes":crate::config::MAX_COMMAND,"output_bytes":crate::checks::OUTPUT_LIMIT,
            "timeout_seconds":commands.timeout_seconds,
        });
    }
    if grant.role == Role::Worker {
        result["evidence"]["mcp_artifacts"] = json!(cfg.mcp_artifacts);
        if cfg.mcp_workspace_files {
            result["workspace_files"] = json!({"idle_only":true, "count":cfg.evidence_files.len()});
        }
    }
    if let Some(choice) = a.preview {
        result["preview"] = cfg.preview(choice.profile.as_deref(), &choice.options);
    }
    Ok(result)
}

/// The unique partial index also covers a quarantined assignment. A controller
/// can find the blocking turn without walking every session or seeing prompts.
fn slot(db: &Connection) -> Result<Value> {
    let row = db
        .query_row(
            "SELECT session_id,id,status FROM turns
         WHERE status IN ('queued','running','cancelling','unknown')",
            [],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                ))
            },
        )
        .optional()
        .db()?;
    let Some((session, turn, status)) = row else {
        return Ok(json!({"state":"idle"}));
    };
    Ok(json!({
        "state":if status=="unknown" {"quarantined"} else {"busy"},
        "session_id":session,"turn_id":turn,"status":status
    }))
}

pub(super) fn sessions(db: &Connection, args: List, resume: bool) -> Result<Value> {
    // Anchor by immutable public ID. No offset scan or private row ID on the wire.
    let after: i64 = match args.cursor {
        Some(cursor) => db
            .query_row("SELECT rowid FROM sessions WHERE id=?1", [cursor], |r| {
                r.get(0)
            })
            .optional()
            .db()?
            .ok_or(crate::Error::InvalidCursor)?,
        None => 0,
    };
    let limit = args.limit.unwrap_or(32) as usize;
    let mut stmt = db
        .prepare(
            "SELECT s.id,s.closed,t.id,t.status,(SELECT max(seq) FROM events WHERE turn_id=t.id),
         (SELECT turn_id FROM denied_sessions WHERE session_id=s.id AND consumed=0)
         FROM sessions s LEFT JOIN turns t ON t.rowid=(
             SELECT rowid FROM turns WHERE session_id=s.id ORDER BY rowid DESC LIMIT 1)
         WHERE s.rowid>?1 ORDER BY s.rowid LIMIT ?2",
        )
        .db()?;
    let mut rows = stmt.query_map(params![after, (limit + 1) as i64], |r| {
        let mut row = session(&r.get::<_,String>(0)?, r.get(1)?);
        if let Some(turn) = r.get::<_,Option<String>>(2)? {
            row["latest_turn"] = json!({"turn_id":turn,"status":r.get::<_,String>(3)?,"last_seq":r.get::<_,i64>(4)?});
        }
        if resume && let Some(id)=r.get::<_,Option<String>>(5)?{row["resume_turn_id"]=json!(id);}
        Ok(row)
    }).db()?.collect::<rusqlite::Result<Vec<_>>>().db()?;
    let next = (rows.len() > limit).then(|| rows[limit - 1]["session_id"].clone());
    rows.truncate(limit);
    Ok(json!({"sessions": rows, "next_cursor":next, "quarantined":quarantined(db)?}))
}

pub(super) fn turn(db: &Connection, cfg: &Config, grant: &Grant, a: Read) -> Result<TurnData> {
    let (selector, key) = match (&a.turn_id, &a.request_id) {
        (Some(id), None) => ("id", id),
        (None, Some(id)) => ("request_id", id),
        _ => return Err(crate::Error::InvalidArguments),
    };
    // Choose an indexed lookup. Only the two column literals above enter SQL.
    let sql = format!(
        "SELECT id,request_id,status,CASE WHEN ?3 THEN answer END,error,exit_code,cost_usd
        FROM turns WHERE session_id=?1 AND {selector}=?2"
    );
    let (mut result, mut answer) = db
        .query_row(
            &sql,
            params![
                a.session_id,
                key,
                matches!(a.view, None | Some(View::Answer))
            ],
            |r| {
                let mut result = reference(
                    &a.session_id,
                    &r.get::<_, String>(0)?,
                    &r.get::<_, String>(1)?,
                    &r.get::<_, String>(2)?,
                );
                if let Some(error) = r.get::<_, Option<String>>(4)? {
                    result["error"] = json!(error);
                }
                if let Some(code) = r.get::<_, Option<i32>>(5)? {
                    result["exit_code"] = json!(code);
                }
                if let Some(cost) = r.get::<_, Option<f64>>(6)? {
                    result["cost_usd"] = json!(cost);
                }
                Ok((result, r.get::<_, Option<String>>(3)?))
            },
        )
        .optional()
        .db()?
        .ok_or(crate::Error::TurnNotFound)?;
    let id = result["turn_id"].as_str().ok_or(STORAGE)?.to_owned();
    if matches!(a.view, Some(View::Status) | None) {
        if let Some(execution) = super::settings::turn(db, &id)? {
            result["execution"] = execution;
        }
        if let Some(approval) = super::approval::pending(db, &id)? {
            result["approval"] = approval;
            result["phase"] = json!("waiting_for_approval");
        }
    }
    if result["error"] == "permission_denied" {
        result["session_open"] = json!(
            db.query_row(
                "SELECT NOT closed FROM sessions WHERE id=?1",
                [&a.session_id],
                |r| r.get::<_, bool>(0)
            )
            .db()?
        );
    }
    if let Some(check) = super::check_info(db, &id)? {
        result["check"] = check;
    }
    let with_output = matches!(a.view, None | Some(View::Answer))
        && grant.authorize_tool(cfg, "exec_command").is_ok();
    if let Some(command) = super::commands::read(db, &id, with_output)? {
        result["command"] = command.metadata;
        answer = command.output;
    }
    result["artifacts"] = Value::Array(super::artifact::references(db, cfg, grant, &id)?);
    let prefix = format!(
        "{}:{id}:",
        if a.view == Some(View::Answer) {
            "a"
        } else {
            "e"
        }
    );
    let start = position(a.page_token.as_deref(), &prefix, a.cursor as usize)?;
    let events = if matches!(a.view, Some(View::Events) | None) {
        let mut stmt = db
        .prepare(
            "SELECT seq,kind,text FROM events WHERE turn_id=?1 AND seq>?2 ORDER BY seq LIMIT ?3",
        )
        .db()?;
        let events = stmt.query_map(params![id, start as i64, PAGE+1], |r| {
        Ok(json!({"seq":r.get::<_,i64>(0)?,"kind":r.get::<_,String>(1)?,"text":r.get::<_,String>(2)?}))
    }).db()?.collect::<rusqlite::Result<Vec<_>>>().db()?;
        if events.is_empty() {
            let last: i64 = db
                .query_row("SELECT max(seq) FROM events WHERE turn_id=?1", [id], |r| {
                    r.get(0)
                })
                .db()?;
            if start as i64 > last {
                return Err(crate::Error::InvalidCursor);
            }
        }
        events
    } else {
        Vec::new()
    };
    Ok(TurnData {
        request: a,
        result,
        answer,
        events,
        start,
        prefix,
    })
}
