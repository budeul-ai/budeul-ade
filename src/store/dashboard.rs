//! Private local operator view. The browser gets a bounded read-only projection,
//! never a capability, a raw CLI stream, prompt storage or database access.
use super::{Db, Store, ensure_binding, export, quarantined, references};
use crate::{
    Result,
    config::{Config, digest, now},
    evidence,
};
use rusqlite::{Connection, OpenFlags};
use serde_json::{Value, json};
use std::{fs, path::Path, thread, time::Duration};
use uuid::Uuid;

const OUTPUT_LIMIT: usize = 8 * 1024 * 1024;

fn output(db: &Connection, id: &str, finished: bool) -> Result<Value> {
    let mut content = json!({});
    if finished {
        let bundle = export::load(db, id)?;
        let answer: Option<String> = db
            .query_row(
                "SELECT CASE WHEN status='succeeded' THEN answer END FROM turns WHERE id=?1",
                [id],
                |r| r.get(0),
            )
            .db()?;
        if json!(answer.as_ref().map(digest)) != bundle.receipt["answer_sha256"] {
            return Err("artifact_mismatch");
        }
        content["answer"] = json!(answer);
        content["model"] = bundle.receipt["model"].clone();
        if bundle.receipt["evidence_withheld"] == false {
            for (kind, body, _) in bundle.files {
                match kind.as_str() {
                    "patch" => content["patch"] = Value::String(body),
                    "tests" => {
                        content["tests"] = Value::Array(
                            body.lines()
                                .filter_map(|line| serde_json::from_str(line).ok())
                                .collect(),
                        )
                    }
                    _ => (),
                }
            }
        }
    }
    let mut stmt = db
        .prepare_cached(
            "SELECT kind,text FROM events WHERE turn_id=?1 AND kind IN ('assistant','tool') ORDER BY seq LIMIT 128",
        )
        .db()?;
    let mut progress = stmt
        .query_map([id], |r| {
            Ok(json!({"kind":r.get::<_,String>(0)?,"text":r.get::<_,String>(1)?}))
        })
        .db()?
        .collect::<rusqlite::Result<Vec<_>>>()
        .db()?;
    // Claude often repeats the last assistant frame as its result.
    if let (Some(last), Some(answer)) = (progress.last(), content["answer"].as_str())
        && last["kind"] == "assistant"
        && last["text"]
            .as_str()
            .is_some_and(|text| answer == text || (text.len() >= 4093 && answer.starts_with(text)))
    {
        progress.pop();
    }
    content["progress"] = json!(progress);
    Ok(content)
}

fn turns(
    db: &Connection,
    session: &str,
    remaining: &mut usize,
    control: bool,
) -> Result<Vec<Value>> {
    let mut stmt=db.prepare_cached(
        "SELECT t.id,t.status,t.created_at,t.finished_at,t.error,t.exit_code,t.cost_usd,
                c.target,(SELECT max(seq) FROM events WHERE turn_id=t.id),
                (SELECT status FROM followups WHERE parent_id=t.id ORDER BY rowid DESC LIMIT 1),
                (SELECT json_extract(body,'$.capture') FROM artifacts WHERE turn_id=t.id AND kind='turn_receipt')
         FROM turns t LEFT JOIN checks c ON c.turn_id=t.id
         WHERE t.session_id=?1 ORDER BY t.rowid DESC LIMIT 20"
    ).db()?;
    let mut turns=stmt.query_map([session],|r|Ok(json!({
        "id":r.get::<_,String>(0)?,"status":r.get::<_,String>(1)?,"start":r.get::<_,i64>(2)?,
        "end":r.get::<_,Option<i64>>(3)?,"error":r.get::<_,Option<String>>(4)?,
        "exit":r.get::<_,Option<i32>>(5)?,"cost":r.get::<_,Option<f64>>(6)?,
        "target":r.get::<_,Option<String>>(7)?,"events":r.get::<_,i64>(8)?,
        "followup":r.get::<_,Option<String>>(9)?,"capture":r.get::<_,Option<String>>(10)?,
    }))).db()?.collect::<rusqlite::Result<Vec<_>>>().db()?;
    let mut states = db
        .prepare_cached(
            "SELECT text FROM events WHERE turn_id=?1 AND kind='state' ORDER BY seq LIMIT 8",
        )
        .db()?;
    let count: i64 = db
        .query_row(
            "SELECT count(*) FROM turns WHERE session_id=?1",
            [session],
            |row| row.get(0),
        )
        .db()?;
    for (offset, turn) in turns.iter_mut().enumerate() {
        turn["number"] = json!(count - offset as i64);
        let id = turn["id"].as_str().ok_or("invalid_turn")?;
        let events = states
            .query_map([id], |r| r.get::<_, String>(0))
            .db()?
            .collect::<rusqlite::Result<Vec<_>>>()
            .db()?;
        if *remaining > 0 {
            let result = output(db, id, !turn["end"].is_null());
            let payload = match result {
                Ok(value) => value,
                Err("artifact_mismatch" | "receipt_unavailable") => json!({"unverified":true}),
                Err(e) => return Err(e),
            };
            let bytes = payload.to_string().len();
            if bytes <= *remaining {
                *remaining -= bytes;
                turn["output"] = payload;
            } else {
                *remaining = 0;
            }
        }
        let id = turn["id"].as_str().ok_or("invalid_turn")?;
        turn["artifacts"] = Value::Array(references(db, id)?);
        turn["states"] = json!(events);
        if control {
            let id = turn["id"].as_str().ok_or("invalid_turn")?;
            let (request,pending):(String,Option<String>)=db.query_row(
                "SELECT t.request_id,f.request_id FROM turns t LEFT JOIN followups f ON f.parent_id=t.id AND f.status='pending' WHERE t.id=?1",
                [id],|r|Ok((r.get(0)?,r.get(1)?))).db()?;
            let approval = if turn["status"] == "running" {
                super::approval::pending(db, id)?
            } else {
                None
            };
            let execution = super::settings::turn(db, id)?;
            if let Some(value) = approval {
                turn["approval"] = value;
            }
            if let Some(value) = execution {
                turn["execution"] = value;
            }
            turn["requestTag"] = json!(digest(request));
            turn["pendingTag"] = json!(pending.map(digest));
        }
    }
    Ok(turns)
}

fn snapshot(
    conn: &mut Connection,
    cfg: &Config,
    metadata_only: bool,
    revision: Option<&str>,
    pinned: Option<&str>,
) -> Result<String> {
    #[cfg(feature = "query-metrics")]
    let _measurement = metrics::begin(conn);
    let db = conn.transaction().db()?;
    ensure_binding(&db, cfg)?;
    let runtime = if revision.is_some() {
        super::workspace::active(&db, cfg)?
    } else {
        std::borrow::Cow::Borrowed(cfg)
    };
    let cfg = runtime.as_ref();
    let mut remaining = if metadata_only { 0 } else { OUTPUT_LIMIT };
    let resume = if revision.is_some() {
        "(SELECT turn_id FROM denied_sessions WHERE session_id=s.id AND consumed=0)"
    } else {
        "NULL"
    };
    let mut stmt = db
        .prepare(&format!(
            "SELECT s.id,s.closed,s.rowid,l.label,{resume},
        (SELECT max(rowid) FROM turns WHERE session_id=s.id) AS latest
        FROM sessions s LEFT JOIN session_labels l ON s.id=l.session_id
        ORDER BY (s.id=?1) DESC,latest DESC,s.rowid DESC LIMIT 50"
        ))
        .db()?;
    let mut sessions = Vec::new();
    let mut rows = stmt.query([pinned]).db()?;
    while let Some(row) = rows.next().db()? {
        let id: String = row.get(0).db()?;
        let settings = if revision.is_some() {
            Some(super::settings::info(&db, cfg, &id)?)
        } else {
            None
        };
        sessions.push(
            json!({"id":id,"configuration":settings,"closed":row.get::<_,bool>(1).db()?,
            "resumeTurnId":row.get::<_,Option<String>>(4).db()?,
            "number":row.get::<_,i64>(2).db()?,"label":row.get::<_,Option<String>>(3).db()?,
            "turns":turns(&db,&id,&mut remaining,revision.is_some())?}),
        );
    }
    let mut data = json!({"sessions":sessions,"at":now(),"generation":cfg.generation,
        "revision":revision,"workspace":cfg.workspace_label,"metadataOnly":metadata_only,
        "access":cfg.tools,"quarantined":quarantined(&db)?,"allowFollowups":cfg.allow_followups});
    if revision.is_some() {
        data["execution"] = cfg.catalog();
    }
    Ok(data.to_string().replace('<', "\\u003c"))
}

pub fn page(state: &str) -> String {
    include_str!("../dashboard/index.html")
        .replace("<!--ADE-ICON-->", include_str!("../dashboard/ade-32.uri"))
        .replace("<!--ADE-MARK-->", include_str!("../dashboard/ade.svg"))
        .replace("/*STYLE*/", include_str!("../dashboard/style.css"))
        .replace("/*APP*/", include_str!("../dashboard/app.js"))
        .replace("<!--STATE-->", state)
}

pub fn control_page() -> String {
    page(r#"{"control":true}"#)
        .replace(
            "/*CONTROLS*/",
            concat!(
                include_str!("../dashboard/options.js"),
                "\n",
                include_str!("../dashboard/session.js"),
                "\n",
                include_str!("../dashboard/control.js"),
                "\n",
                include_str!("../dashboard/settings.js")
            ),
        )
        .replace("/*COMPOSER*/", include_str!("../dashboard/control.css"))
        .replace(
            "<!--COMPOSER-->",
            include_str!("../dashboard/composer.html"),
        )
        .replace(
            "script-src 'unsafe-inline' file:",
            "script-src 'unsafe-inline'; connect-src 'self'",
        )
}

impl Store {
    pub fn control_snapshot(&mut self, cfg: &Config, args: &Value) -> Result<Option<String>> {
        self.reconcile(cfg, false)?;
        // External supervisor writes advance data_version. This connection's
        // own commits only advance total_changes.
        let version: i64 = self
            .0
            .query_row("PRAGMA data_version", [], |r| r.get(0))
            .db()?;
        let revision = format!("{version}-{}", self.0.total_changes());
        if args["revision"] == revision {
            return Ok(None);
        }
        let pinned = args["session_id"].as_str();
        snapshot(&mut self.0, cfg, false, Some(&revision), pinned).map(Some)
    }

    pub fn pending_key(&self, parent: &str, tag: &str) -> Result<String> {
        use rusqlite::OptionalExtension;
        self.0
            .query_row(
                "SELECT request_id FROM followups WHERE parent_id=?1 AND status='pending'",
                [parent],
                |r| r.get::<_, String>(0),
            )
            .optional()
            .db()?
            .filter(|v| digest(v) == tag)
            .ok_or("followup_not_found")
    }
}

fn replace(dir: &Path, name: &str, body: &str) -> Result<()> {
    let tmp = dir.join(Uuid::new_v4().to_string());
    evidence::write_file(&tmp, body)?;
    fs::rename(tmp, dir.join(name)).map_err(|_| "dashboard_write_failed")
}

pub fn write(cfg: &Config, out: &Path, watch: bool, metadata_only: bool) -> Result<()> {
    let mut conn = Connection::open_with_flags(
        cfg.state_dir.join("sessions.sqlite3"),
        OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .db()?;
    conn.execute_batch("PRAGMA trusted_schema=OFF;").db()?;
    let version = |db: &Connection| {
        db.query_row("PRAGMA data_version", [], |r| r.get::<_, i64>(0))
            .db()
    };
    let mut last = version(&conn)?;
    let data = snapshot(&mut conn, cfg, metadata_only, None, None)?;
    let dir = evidence::export_directory(cfg, out)?;
    let html = page(if watch { "null" } else { &data });
    if watch {
        replace(&dir, "state.js", &format!("receive({data})"))?;
    }
    replace(&dir, "index.html", &html)?;
    if !watch {
        return Ok(());
    }
    // Keep the application and its scroll position mounted. Refresh the large
    // projection only after a database write. The heartbeat detects a stopped writer.
    loop {
        let current = version(&conn)?;
        ensure_binding(&conn, cfg)?;
        if current != last {
            let data = snapshot(&mut conn, cfg, metadata_only, None, None)?;
            replace(&dir, "state.js", &format!("receive({data})"))?;
            last = current;
        }
        replace(&dir, "watch.js", &format!("pulse({last},{})", now()))?;
        thread::sleep(Duration::from_secs(1));
    }
}

#[cfg(feature = "query-metrics")]
mod metrics {
    use rusqlite::{Connection, trace::TraceEventCodes};
    use std::cell::Cell;
    thread_local! {static COUNT:Cell<usize>=const {Cell::new(0)};}

    pub struct Measurement;
    pub fn begin(conn: &Connection) -> Measurement {
        COUNT.set(0);
        conn.trace_v2(
            TraceEventCodes::SQLITE_TRACE_STMT,
            Some(|_| COUNT.set(COUNT.get() + 1)),
        );
        Measurement
    }
    impl Drop for Measurement {
        fn drop(&mut self) {
            eprintln!("snapshot_statements {}", COUNT.get());
        }
    }
}
