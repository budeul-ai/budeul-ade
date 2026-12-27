//! Only public turn identity, status and optional short final answers cross
//! this boundary. Prompts, provider IDs, patches and test logs stay private.
use super::Db;
use crate::{
    Error, Result,
    command::{History, Page},
    config::{Config, Grant, digest},
};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};

pub(super) fn read(db: &Connection, cfg: &Config, grant: &Grant, args: History) -> Result<Page> {
    let ids = json!(args.session_ids).to_string();
    let count: i64 = db
        .query_row(
            "SELECT count(*) FROM sessions WHERE id IN (SELECT value FROM json_each(?1))",
            [&ids],
            |r| r.get(0),
        )
        .db()?;
    if count as usize != args.session_ids.len() {
        return Err(Error::SessionNotFound);
    }
    let scope = digest(
        json!([
            "history-v1",
            grant.view_scope(cfg)?,
            args.session_ids,
            args.include_answers
        ])
        .to_string(),
    );
    let prefix = format!("h:{scope}:");
    let before = match args.cursor {
        None => i64::MAX,
        Some(cursor) => {
            let tid = cursor.strip_prefix(&prefix).ok_or(Error::InvalidCursor)?;
            db.query_row("SELECT rowid FROM turns WHERE id=?1 AND session_id IN (SELECT value FROM json_each(?2))",
                params![tid,ids],|r|r.get(0)).optional().db()?.ok_or(Error::InvalidCursor)?
        }
    };
    // Immutable insertion order keeps a continuation stable under new starts.
    let limit = usize::from(args.limit.unwrap_or(64));
    let mut stmt=db.prepare_cached(
        "WITH recent AS MATERIALIZED (
            SELECT p.rowid AS pos FROM json_each(?1) j CROSS JOIN turns p ON p.rowid IN (
                SELECT rowid FROM turns WHERE session_id=j.value AND rowid<?2
                ORDER BY rowid DESC LIMIT ?3)
            ORDER BY p.rowid DESC LIMIT ?3)
         SELECT t.session_id,t.id,t.status,t.created_at,t.finished_at,t.error,
         (SELECT max(seq) FROM events WHERE turn_id=t.id),r.sha256,
         CASE WHEN ?4 THEN r.body END,
         CASE WHEN ?4 AND t.status='succeeded' AND length(CAST(t.answer AS BLOB))<=8192 THEN t.answer END,
         t.answer IS NOT NULL
         FROM recent CROSS JOIN turns t ON t.rowid=recent.pos
         LEFT JOIN artifacts r ON r.turn_id=t.id AND r.kind='turn_receipt'
         ORDER BY recent.pos DESC").db()?;
    let mut result = stmt
        .query(params![ids, before, limit as i64 + 1, args.include_answers])
        .db()?;
    let mut rows = Vec::with_capacity(limit);
    let mut more = false;
    while let Some(r) = result.next().db()? {
        if rows.len() == limit {
            more = true;
            break;
        }
        let sid: String = r.get(0).db()?;
        let id: String = r.get(1).db()?;
        let status: String = r.get(2).db()?;
        let finished: Option<i64> = r.get(4).db()?;
        let mut value = json!({"session_id":sid,"turn_id":id,"status":status,"created_at":r.get::<_,i64>(3).db()?,
          "finished_at":finished,"last_seq":r.get::<_,i64>(6).db()?});
        if let Some(error) = r.get::<_, Option<String>>(5).db()? {
            value["error"] = json!(error);
        }
        let hash: Option<String> = r.get(7).db()?;
        if let Some(hash) = &hash {
            value["receipt_sha256"] = json!(hash);
        }
        if args.include_answers && finished.is_some() {
            let receipt = r
                .get::<_, Option<String>>(8)
                .db()?
                .filter(|body| Some(digest(body)) == hash)
                .and_then(|body| serde_json::from_str::<Value>(&body).ok());
            let text: Option<String> = r.get(9).db()?;
            let omitted = status == "succeeded" && r.get::<_, bool>(10).db()? && text.is_none();
            if receipt.is_none_or(|doc| {
                doc["turn_id"] != id
                    || doc["session_id"] != sid
                    || doc["status"] != status
                    || (!omitted && doc["answer_sha256"] != json!(text.as_ref().map(digest)))
            }) {
                value["unverified"] = json!(true);
            } else if omitted {
                value["answer_omitted"] = json!(true);
            } else if let Some(answer) = text {
                value["answer"] = Value::String(answer);
            }
        }
        rows.push((value, format!("{prefix}{id}")));
    }
    Ok(Page {
        key: "turns",
        body: json!({"next_cursor":null}),
        rows,
        more,
        max_bytes: args.max_bytes.unwrap_or(61440) as usize,
    })
}
