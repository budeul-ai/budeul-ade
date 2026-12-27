//! Read a single committed snapshot. Compact pages include both MCP representations.
use super::{Db, STORAGE, quarantined, reference, references, session};
use crate::{
    Result,
    protocol::{List, Read, View},
};
use rmcp::model::CallToolResult;
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};

const PAGE: i64 = 32;
const SMALL: &str = "budget_too_small";

pub(super) fn sessions(db: &Connection, args: List) -> Result<Value> {
    // Anchor by immutable public ID. No offset scan or private row ID on the wire.
    let after: i64 = match args.cursor {
        Some(cursor) => db
            .query_row("SELECT rowid FROM sessions WHERE id=?1", [cursor], |r| {
                r.get(0)
            })
            .optional()
            .db()?
            .ok_or("invalid_cursor")?,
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
        if let Some(id)=r.get::<_,Option<String>>(5)?{row["resume_turn_id"]=json!(id);}
        Ok(row)
    }).db()?.collect::<rusqlite::Result<Vec<_>>>().db()?;
    let next = (rows.len() > limit).then(|| rows[limit - 1]["session_id"].clone());
    rows.truncate(limit);
    Ok(json!({"sessions": rows, "next_cursor":next, "quarantined":quarantined(db)?}))
}

fn encoded_size(value: &Value) -> usize {
    serde_json::to_vec(&CallToolResult::structured(value.clone())).map_or(usize::MAX, |v| v.len())
}

fn position(a: &Read, prefix: &str) -> Result<usize> {
    match &a.page_token {
        None => Ok(a.cursor as usize),
        Some(token) => token
            .strip_prefix(prefix)
            .and_then(|s| s.parse::<usize>().ok())
            .filter(|v| *v <= i64::MAX as usize)
            .ok_or("invalid_cursor"),
    }
}

fn answer_page(
    mut result: Value,
    answer: Option<String>,
    prefix: &str,
    start: usize,
    budget: usize,
) -> Result<Value> {
    let Some(text) = answer else {
        if start != 0 {
            return Err("invalid_cursor");
        }
        result["has_more"] = json!(false);
        return Ok(result);
    };
    if !text.is_char_boundary(start) {
        return Err("invalid_cursor");
    }
    // Reserve the largest possible cursor. Each input byte occurs in structured
    // JSON and in an escaped JSON string. Count both in one pass, then verify
    // the complete serialized result in the caller.
    result["answer_chunk"] = json!("");
    result["has_more"] = json!(false);
    result["next_page_token"] = json!(format!("{prefix}{}", text.len()));
    let mut left = budget.saturating_sub(encoded_size(&result));
    let mut end = start;
    for byte in text[start..].bytes() {
        let size = match byte {
            b'"' | b'\\' => 6,
            b'\n' | b'\t' | b'\r' | 8 | 12 => 5,
            0..=31 => 13,
            _ => 2,
        };
        if size > left {
            break;
        }
        left -= size;
        end += 1;
    }
    let end = text.floor_char_boundary(end);
    if start == end && end != text.len() {
        return Err(SMALL);
    }
    result["answer_chunk"] = json!(&text[start..end]);
    result["has_more"] = json!(end < text.len());
    result["next_page_token"] = json!(format!("{prefix}{end}"));
    Ok(result)
}

pub(super) fn turn(db: &Connection, a: Read) -> Result<Value> {
    let (selector, key) = match (&a.turn_id, &a.request_id) {
        (Some(id), None) => ("id", id),
        (None, Some(id)) => ("request_id", id),
        _ => return Err("invalid_arguments"),
    };
    // Choose an indexed lookup. Only the two column literals above enter SQL.
    let sql = format!(
        "SELECT id,request_id,status,CASE WHEN ?3 THEN answer END,error,exit_code,cost_usd
        FROM turns WHERE session_id=?1 AND {selector}=?2"
    );
    let (mut result, answer) = db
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
        .ok_or("turn_not_found")?;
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
    result["artifacts"] = Value::Array(references(db, &id)?);
    let budget = a.max_bytes.unwrap_or(60 * 1024) as usize;
    let prefix = format!(
        "{}:{id}:",
        if a.view == Some(View::Answer) {
            "a"
        } else {
            "e"
        }
    );
    let start = position(&a, &prefix)?;
    match a.view {
        Some(View::Status) => {
            return (encoded_size(&result) <= budget)
                .then_some(result)
                .ok_or(SMALL);
        }
        Some(View::Answer) => {
            let page = answer_page(result, answer, &prefix, start, budget)?;
            return (encoded_size(&page) <= budget).then_some(page).ok_or(SMALL);
        }
        None => {
            if let Some(answer) = answer {
                result["answer"] = json!(answer);
            }
        }
        Some(View::Events) => (),
    }
    let mut stmt = db
        .prepare(
            "SELECT seq,kind,text FROM events WHERE turn_id=?1 AND seq>?2 ORDER BY seq LIMIT ?3",
        )
        .db()?;
    let mut events = stmt.query_map(params![id, start as i64, PAGE+1], |r| {
        Ok(json!({"seq":r.get::<_,i64>(0)?,"kind":r.get::<_,String>(1)?,"text":r.get::<_,String>(2)?}))
    }).db()?.collect::<rusqlite::Result<Vec<_>>>().db()?;
    if events.is_empty() {
        let last: i64 = db
            .query_row("SELECT max(seq) FROM events WHERE turn_id=?1", [id], |r| {
                r.get(0)
            })
            .db()?;
        if start as i64 > last {
            return Err("invalid_cursor");
        }
    }
    let count = events.len();
    if a.view == Some(View::Events) {
        // A single event is atomic. Return an explicit error if it cannot fit.
        let mut n = count.min(PAGE as usize);
        loop {
            let seq = start + n;
            result["next_page_token"] = json!(format!("{prefix}{seq}"));
            result["has_more"] = json!(n < count);
            result["events"] = json!(&events[..n]);
            if encoded_size(&result) <= budget {
                return Ok(result);
            }
            if n <= 1 {
                return Err(SMALL);
            }
            n /= 2;
        }
    }
    result["has_more"] = json!(count > PAGE as usize);
    events.truncate(PAGE as usize);
    result["next_cursor"] = events
        .last()
        .map_or_else(|| json!(a.cursor), |e| e["seq"].clone());
    result["events"] = Value::Array(events);
    Ok(result)
}
