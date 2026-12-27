//! Private local operator view. The browser gets a bounded read-only projection,
//! never a capability, a raw CLI stream, prompt storage or database access.
use super::{Db, Store, ensure_binding, export, quarantined};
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

mod batch;

fn snapshot(
    conn: &mut Connection,
    cfg: &Config,
    metadata_only: bool,
    revision: Option<&str>,
    args: &Value,
) -> Result<String> {
    let db = conn.transaction().db()?;
    ensure_binding(&db, cfg)?;
    let runtime = if revision.is_some() {
        super::workspace::active(&db, cfg)?
    } else {
        std::borrow::Cow::Borrowed(cfg)
    };
    let cfg = runtime.as_ref();
    let sessions = batch::load(&db, cfg, revision.is_some(), metadata_only, args)?;
    let mut data = json!({"sessions":sessions,"at":now(),"generation":cfg.generation,
        "revision":revision,"workspace":cfg.workspace_label,"metadataOnly":metadata_only,
        "access":cfg.tools,"quarantined":quarantined(&db)?,"allowFollowups":cfg.allow_followups});
    if revision.is_some() {
        if args["format"] == "selection" {
            data["format"] = json!("selection");
            data["history"] = json!(args["history"] == true);
        }
        if args["format"] == "histories" {
            data["format"] = json!("histories");
            data["output_truncated"] = json!(sessions.iter().any(|s| {
                s["turns"]
                    .as_array()
                    .is_some_and(|turns| turns.iter().any(|turn| turn.get("output").is_none()))
            }));
        }
        data["execution"] = cfg.catalog();
    }
    Ok(data.to_string().replace('<', "\\u003c"))
}

fn shell(state: &str, entry: &str) -> String {
    include_str!("../dashboard/index.html")
        .replace("<!--ADE-ICON-->", include_str!("../dashboard/ade-32.uri"))
        .replace("<!--ADE-MARK-->", include_str!("../dashboard/ade.svg"))
        .replace("/*STYLE*/", include_str!("../dashboard/style.css"))
        .replace("<!--APP-ENTRY-->", entry)
        .replace("<!--STATE-->", state)
}

pub fn page(state: &str) -> String {
    // Keep exported files self contained and free of operator commands.
    shell(
        state,
        concat!(
            r#"<script type="module">"#,
            include_str!("../dashboard/app.js"),
            "\ncreateView();</script>"
        ),
    )
}

pub fn control_page() -> String {
    shell(
        r#"{"control":true}"#,
        r#"<script type="module" src="/ui/browser.js"></script>"#,
    )
    .replace("/*COMPOSER*/", include_str!("../dashboard/control.css"))
    .replace(
        "<!--COMPOSER-->",
        include_str!("../dashboard/composer.html"),
    )
    .replace(
        "script-src 'unsafe-inline' file:",
        "script-src 'self'; connect-src 'self'",
    )
}

/// A separate WAL reader lets approvals and cancellation commit during a
/// large view refresh. A fresh listener starts a new revision namespace.
pub struct Reader {
    db: Connection,
    scope: Uuid,
}
impl Reader {
    pub fn open(cfg: &Config) -> Result<Self> {
        let db = Connection::open_with_flags(
            cfg.state_dir.join("sessions.sqlite3"),
            OpenFlags::SQLITE_OPEN_READ_ONLY,
        )
        .db()?;
        #[cfg(feature = "query-metrics")]
        crate::metrics::attach(&db);
        db.execute_batch("PRAGMA trusted_schema=OFF; PRAGMA query_only=ON;")
            .db()?;
        db.busy_timeout(Duration::from_secs(3)).db()?;
        Ok(Self {
            db,
            scope: Uuid::new_v4(),
        })
    }
    pub fn control_snapshot(&mut self, cfg: &Config, args: &Value) -> Result<Option<String>> {
        let version: i64 = self
            .db
            .query_row("PRAGMA data_version", [], |r| r.get(0))
            .db()?;
        let query = digest(
            json!([
                cfg.model_catalog,
                cfg.model_catalog.as_ref().map(|_| &cfg.execution.defaults),
                args["format"],
                args["session_id"],
                args["session_ids"],
                args["turn_id"],
                args["history"],
                args["search_index"]
            ])
            .to_string(),
        );
        let revision = format!("{}-{version}-{}", self.scope, &query[..16]);
        if args["revision"] == revision {
            return Ok(None);
        }
        let payload = snapshot(&mut self.db, cfg, false, Some(&revision), args)?;
        ensure_binding(&self.db, cfg)?;
        Ok(Some(payload))
    }
}
impl Store {
    pub fn recover_if_needed(&mut self, cfg: &Config) -> Result<()> {
        self.reconcile(cfg, false)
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
            .ok_or(crate::Error::FollowupNotFound)
    }
}

fn replace(dir: &Path, name: &str, body: &str) -> Result<()> {
    let tmp = dir.join(Uuid::new_v4().to_string());
    evidence::write_file(&tmp, body)?;
    fs::rename(tmp, dir.join(name)).map_err(|_| crate::Error::DashboardWriteFailed)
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
    let data = snapshot(&mut conn, cfg, metadata_only, None, &Value::Null)?;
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
            let data = snapshot(&mut conn, cfg, metadata_only, None, &Value::Null)?;
            replace(&dir, "state.js", &format!("receive({data})"))?;
            last = current;
        }
        replace(&dir, "watch.js", &format!("pulse({last},{})", now()))?;
        thread::sleep(Duration::from_secs(1));
    }
}
