//! SQLite is the authority for request replay, cancellation and terminal races.
//! Every command and its state transition share one IMMEDIATE transaction.
use crate::{
    Result,
    config::{Config, Grant, digest, now},
    evidence::Evidence,
    protocol::{Action, Read, Start},
    runner,
};
use nix::libc;
use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior, params};
use serde_json::{Value, json};
use std::{
    fs::{File, OpenOptions, TryLockError},
    os::unix::fs::OpenOptionsExt,
    time::Duration,
};
use uuid::Uuid;

const STORAGE: &str = "storage_unavailable";
const PAGE: i64 = 32;

trait Db<T> {
    fn db(self) -> Result<T>;
}
impl<T> Db<T> for rusqlite::Result<T> {
    fn db(self) -> Result<T> {
        self.map_err(|_| STORAGE)
    }
}

pub struct Store(Connection);

pub struct Outcome {
    pub status: &'static str,
    pub error: Option<&'static str>,
    pub answer: Option<String>,
    pub claude_id: Option<String>,
    pub exit_code: Option<i32>,
    pub cost_usd: Option<f64>,
}

impl Outcome {
    pub fn error(status: &'static str, error: &'static str) -> Self {
        Self {
            status,
            error: Some(error),
            answer: None,
            claude_id: None,
            exit_code: None,
            cost_usd: None,
        }
    }
}

pub fn lock(cfg: &Config, name: &str) -> Result<Option<File>> {
    let file = OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(cfg.state_dir.join(name))
        .map_err(|_| STORAGE)?;
    match file.try_lock() {
        Ok(()) => Ok(Some(file)),
        Err(TryLockError::WouldBlock) => Ok(None),
        Err(_) => Err(STORAGE),
    }
}

fn event(db: &Connection, turn: &str, kind: &str, text: &str) -> Result<()> {
    db.execute(
        "INSERT INTO events(turn_id,seq,kind,text)
         SELECT ?1, coalesce(max(seq),0)+1, ?2, ?3 FROM events WHERE turn_id=?1",
        params![turn, kind, text],
    )
    .db()?;
    Ok(())
}

fn ensure_binding(db: &Connection, cfg: &Config) -> Result<i64> {
    let (binding, epoch): (String, i64) = db
        .query_row(
            "SELECT binding,epoch FROM assignment WHERE singleton=1",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .db()?;
    if cfg.binding()? != binding {
        return Err("workspace_replaced");
    }
    Ok(epoch)
}

fn authorize(db: &Connection, cfg: &Config, grant: &Grant) -> Result<()> {
    let epoch = ensure_binding(db, cfg)?;
    if grant.epoch < epoch || !cfg.lease()?.permits(grant) {
        return Err("lease_changed");
    }
    if grant.epoch > epoch {
        db.execute(
            "UPDATE assignment SET epoch=?1 WHERE singleton=1",
            [grant.epoch],
        )
        .db()?;
    }
    Ok(())
}

impl Store {
    pub fn connect(cfg: &Config) -> Result<Self> {
        let db = Connection::open(cfg.state_dir.join("sessions.sqlite3")).db()?;
        db.busy_timeout(Duration::from_secs(3)).db()?;
        db.execute_batch(
            "PRAGMA foreign_keys=ON; PRAGMA synchronous=FULL; PRAGMA trusted_schema=OFF;",
        )
        .db()?;
        Ok(Self(db))
    }

    /// Persist a handoff even when the first operation is only discovery.
    pub fn admit(&mut self, cfg: &Config, grant: &Grant) -> Result<()> {
        let current = ensure_binding(&self.0, cfg)?;
        if grant.epoch < current {
            return Err("lease_changed");
        }
        if grant.epoch > current {
            let tx = self.tx()?;
            authorize(&tx, cfg, grant)?;
            tx.commit().db()?;
        }
        Ok(())
    }

    fn tx(&mut self) -> Result<Transaction<'_>> {
        self.0
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .db()
    }

    pub fn initialize(cfg: &Config) -> Result<Self> {
        let mut store = Self::connect(cfg)?;
        let version: i64 = store
            .0
            .query_row("PRAGMA user_version", [], |r| r.get(0))
            .db()?;
        if version > 1 {
            return Err("unsupported_database_version");
        }
        store.0.execute_batch("PRAGMA journal_mode=WAL;").db()?;
        let tx = store.tx()?;
        tx.execute_batch(include_str!("schema.sql")).db()?;
        tx.execute(
            "INSERT OR IGNORE INTO assignment VALUES(1,?1,0)",
            [cfg.binding()?],
        )
        .db()?;
        ensure_binding(&tx, cfg)?;
        tx.commit().db()?;
        store.reconcile(cfg, true)?;
        Ok(store)
    }

    fn reconcile(&mut self, cfg: &Config, startup: bool) -> Result<()> {
        // Only a live supervisor holds this lock. Do not signal a PID read from disk:
        // a new process may have reused it. Quarantine until operator inspection.
        let Some(_guard) = lock(cfg, "execution.lock")? else {
            return Ok(());
        };
        let tx = self.tx()?;
        let lost: Option<String> = tx
            .query_row(
                "SELECT id FROM turns WHERE status IN ('running','cancelling')
             OR (status='queued' AND (?1 OR created_at<=?2))",
                params![startup, now() - 10],
                |r| r.get(0),
            )
            .optional()
            .db()?;
        if let Some(id) = lost {
            tx.execute("UPDATE turns SET status='unknown', error='supervisor_lost',finished_at=?2 WHERE id=?1",
                params![id, now()]).db()?;
            event(&tx, &id, "state", "unknown")?;
            record(
                &tx,
                cfg,
                &id,
                Evidence {
                    withheld: true,
                    ..Evidence::default()
                },
            )?;
        }
        tx.commit().db()
    }

    pub fn call(&mut self, cfg: &Config, grant: Grant, action: Action) -> Result<Value> {
        self.reconcile(cfg, false)?;
        let tx = self.tx()?;
        authorize(&tx, cfg, &grant)?;
        let mut start = None;
        let reply = match action {
            Action::Open(a) => {
                if let Some(value) = tx
                    .query_row(
                        "SELECT id,closed FROM sessions WHERE request_id=?1",
                        [&a.request_id],
                        |r| Ok(session(&r.get::<_, String>(0)?, r.get(1)?)),
                    )
                    .optional()
                    .db()?
                {
                    value
                } else {
                    if quarantined(&tx)? {
                        return Err("workspace_quarantined");
                    }
                    let id = Uuid::new_v4().to_string();
                    tx.execute(
                        "INSERT INTO sessions (id, request_id) VALUES(?1,?2)",
                        params![id, a.request_id],
                    )
                    .db()?;
                    session(&id, false)
                }
            }
            Action::Close(a) => {
                let busy: bool = tx.query_row(
                    "SELECT EXISTS(SELECT 1 FROM turns WHERE session_id=?1 AND status IN ('queued','running','cancelling','unknown'))",
                    [&a.session_id], |r| r.get(0)
                ).db()?;
                if busy {
                    return Err("session_busy");
                }
                if tx
                    .execute("UPDATE sessions SET closed=1 WHERE id=?1", [&a.session_id])
                    .db()?
                    == 0
                {
                    return Err("session_not_found");
                }
                session(&a.session_id, true)
            }
            Action::Start(a) => {
                let (reply, pending) = reserve_turn(&tx, a)?;
                start = pending;
                reply
            }
            Action::Read(a) => read(&tx, a)?,
            Action::Cancel(a) => {
                let (request, status): (String, String) = tx
                    .query_row(
                        "SELECT request_id,status FROM turns WHERE id=?1 AND session_id=?2",
                        params![a.turn_id, a.session_id],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )
                    .optional()
                    .db()?
                    .ok_or("turn_not_found")?;
                let next = match status.as_str() {
                    "queued" => "cancelled",
                    "running" => "cancelling",
                    other => other,
                };
                if next != status {
                    tx.execute(
                        "UPDATE turns SET status=?2,finished_at=?3 WHERE id=?1",
                        params![a.turn_id, next, (next == "cancelled").then(now)],
                    )
                    .db()?;
                    event(&tx, &a.turn_id, "state", next)?;
                    if next == "cancelled" {
                        record(&tx, cfg, &a.turn_id, Evidence::default())?;
                    }
                }
                reference(&a.session_id, &a.turn_id, &request, next)
            }
        };
        tx.commit().db()?;
        if let Some(PendingTurn { id, prompt }) = start {
            // The committed request is the only thing that may cause a spawn.
            // A retry after a lost reply only reads the captured identity.
            runner::launch(cfg, grant.clone(), &id, prompt)?;
        }
        // Never disclose a result to a worker replaced during the operation.
        if !cfg.lease()?.permits(&grant) {
            return Err("lease_changed");
        }
        Ok(reply)
    }

    pub fn claim(
        &mut self,
        cfg: &Config,
        grant: &Grant,
        id: &str,
        prompt: &str,
    ) -> Result<(String, Option<String>)> {
        let tx = self.tx()?;
        let (session, resume, hash): (String, Option<String>, String) = tx.query_row(
            "SELECT s.id,s.claude_id,t.prompt_hash FROM turns t JOIN sessions s ON s.id=t.session_id
             WHERE t.id=?1 AND t.status='queued' AND s.closed=0", [id], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?))
        ).optional().db()?.ok_or("turn_not_queued")?;
        if digest(prompt) != hash {
            return Err("request_conflict");
        }
        if authorize(&tx, cfg, grant).is_err() {
            tx.execute(
                "UPDATE turns SET status='failed',error='lease_changed',finished_at=?2 WHERE id=?1",
                params![id, now()],
            )
            .db()?;
            event(&tx, id, "state", "failed")?;
            record(&tx, cfg, id, Evidence::default())?;
            tx.commit().db()?;
            return Err("lease_changed");
        }
        tx.execute("UPDATE turns SET status='running' WHERE id=?1", [id])
            .db()?;
        event(&tx, id, "state", "running")?;
        tx.commit().db()?;
        Ok((session, resume))
    }

    pub fn should_stop(&self, cfg: &Config, id: &str) -> Result<bool> {
        if cfg.lease()?.worker_epoch < ensure_binding(&self.0, cfg)? {
            return Err("lease_changed");
        }
        self.0
            .query_row(
                "SELECT status!='running' FROM turns WHERE id=?1",
                [id],
                |r| r.get(0),
            )
            .db()
    }

    pub fn progress(&self, id: &str, kind: &str, text: &str) -> Result<()> {
        event(&self.0, id, kind, text)
    }

    pub fn finish(
        &mut self,
        cfg: &Config,
        id: &str,
        mut outcome: Outcome,
        evidence: Evidence,
    ) -> Result<()> {
        let tx = self.tx()?;
        let (session, status): (String, String) = tx
            .query_row(
                "SELECT session_id,status FROM turns WHERE id=?1",
                [id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .db()?;
        if !matches!(status.as_str(), "running" | "cancelling") {
            return Ok(());
        }
        if status == "cancelling" && outcome.status != "unknown" {
            outcome = Outcome::error("cancelled", "cancelled");
        }
        // Never silently start a fresh conversation under a failed or cancelled ID.
        if outcome.status == "succeeded" {
            tx.execute(
                "UPDATE sessions SET claude_id=?2 WHERE id=?1",
                params![session, outcome.claude_id],
            )
            .db()?;
        } else {
            tx.execute("UPDATE sessions SET closed=1 WHERE id=?1", [session])
                .db()?;
        }
        tx.execute(
            "UPDATE turns SET status=?2,answer=?3,error=?4,exit_code=?5,cost_usd=?6,finished_at=?7 WHERE id=?1",
            params![id,outcome.status,outcome.answer,outcome.error,outcome.exit_code,outcome.cost_usd,now()]
        ).db()?;
        event(&tx, id, "state", outcome.status)?;
        record(&tx, cfg, id, evidence)?;
        tx.commit().db()
    }
}

struct PendingTurn {
    id: String,
    prompt: String,
}

fn reserve_turn(db: &Connection, args: Start) -> Result<(Value, Option<PendingTurn>)> {
    let Start {
        session_id,
        request_id,
        prompt,
    } = args;
    let hash = digest(&prompt);
    let prior: Option<(String, String, String)> = db
        .query_row(
            "SELECT id,prompt_hash,status FROM turns WHERE session_id=?1 AND request_id=?2",
            params![session_id, request_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()
        .db()?;
    if let Some((id, original, status)) = prior {
        if original != hash {
            return Err("request_conflict");
        }
        return Ok((reference(&session_id, &id, &request_id, &status), None));
    }

    let closed: bool = db
        .query_row(
            "SELECT closed FROM sessions WHERE id=?1",
            [&session_id],
            |r| r.get(0),
        )
        .optional()
        .db()?
        .ok_or("session_not_found")?;
    if closed {
        return Err("session_closed");
    }
    if quarantined(db)? {
        return Err("workspace_quarantined");
    }
    let busy: bool = db
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM turns WHERE status IN ('queued','running','cancelling'))",
            [],
            |r| r.get(0),
        )
        .db()?;
    if busy {
        return Err("workspace_busy");
    }

    let id = Uuid::new_v4().to_string();
    db.execute(
        "INSERT INTO turns(id,session_id,request_id,prompt_hash,status,created_at)
         VALUES(?1,?2,?3,?4,'queued',?5)",
        params![id, session_id, request_id, hash, now()],
    )
    .db()?;
    event(db, &id, "state", "queued")?;
    let reply = reference(&session_id, &id, &request_id, "queued");
    Ok((reply, Some(PendingTurn { id, prompt })))
}

fn session(id: &str, closed: bool) -> Value {
    json!({"session_id":id,"status":if closed {"closed"} else {"open"}})
}

fn reference(session: &str, id: &str, request: &str, status: &str) -> Value {
    json!({"session_id":session,"turn_id":id,"request_id":request,"status":status})
}

fn quarantined(db: &Connection) -> Result<bool> {
    db.query_row(
        "SELECT EXISTS(SELECT 1 FROM turns WHERE status='unknown')",
        [],
        |r| r.get(0),
    )
    .db()
}

fn read(db: &Connection, a: Read) -> Result<Value> {
    let mut result = db
        .query_row(
            "SELECT id,request_id,status,answer,error,exit_code,cost_usd FROM turns
         WHERE session_id=?1 AND (id=?2 OR request_id=?3)",
            params![a.session_id, a.turn_id, a.request_id],
            |r| {
                let mut result = reference(
                    &a.session_id,
                    &r.get::<_, String>(0)?,
                    &r.get::<_, String>(1)?,
                    &r.get::<_, String>(2)?,
                );
                for (i, name) in [(3, "answer"), (4, "error")] {
                    if let Some(text) = r.get::<_, Option<String>>(i)? {
                        result[name] = json!(text);
                    }
                }
                if let Some(code) = r.get::<_, Option<i32>>(5)? {
                    result["exit_code"] = json!(code);
                }
                if let Some(cost) = r.get::<_, Option<f64>>(6)? {
                    result["cost_usd"] = json!(cost);
                }
                Ok(result)
            },
        )
        .optional()
        .db()?
        .ok_or("turn_not_found")?;
    let id = result["turn_id"].as_str().ok_or(STORAGE)?;
    let artifacts = references(db, id)?;
    let mut stmt = db
        .prepare(
            "SELECT seq,kind,text FROM events WHERE turn_id=?1 AND seq>?2 ORDER BY seq LIMIT ?3",
        )
        .db()?;
    let mut events = stmt.query_map(params![id, a.cursor as i64, PAGE+1], |r| {
        Ok(json!({"seq":r.get::<_,i64>(0)?,"kind":r.get::<_,String>(1)?,"text":r.get::<_,String>(2)?}))
    }).db()?.collect::<rusqlite::Result<Vec<_>>>().db()?;
    if events.is_empty() {
        let last: i64 = db
            .query_row("SELECT max(seq) FROM events WHERE turn_id=?1", [id], |r| {
                r.get(0)
            })
            .db()?;
        if a.cursor as i64 > last {
            return Err("invalid_cursor");
        }
    }
    result["has_more"] = json!(events.len() > PAGE as usize);
    events.truncate(PAGE as usize);
    result["next_cursor"] = events
        .last()
        .map_or_else(|| json!(a.cursor), |e| e["seq"].clone());
    result["events"] = Value::Array(events);
    result["artifacts"] = Value::Array(artifacts);
    Ok(result)
}

fn references(db: &Connection, id: &str) -> Result<Vec<Value>> {
    let mut stmt = db
        .prepare("SELECT kind,sha256 FROM artifacts WHERE turn_id=?1 ORDER BY kind")
        .db()?;
    stmt.query_map([id], |r| {
        Ok(json!({"id":id,"kind":r.get::<_,String>(0)?,"sha256":r.get::<_,String>(1)?}))
    })
    .db()?
    .collect::<rusqlite::Result<_>>()
    .db()
}

fn record(db: &Connection, cfg: &Config, id: &str, evidence: Evidence) -> Result<()> {
    let save = |kind: &str, body: &str| -> Result<()> {
        db.execute(
            "INSERT INTO artifacts(turn_id,kind,sha256,body) VALUES(?1,?2,?3,?4)",
            params![id, kind, digest(body), body],
        )
        .db()?;
        Ok(())
    };
    if !evidence.patch.is_empty() {
        save("patch", &evidence.patch)?;
    }
    if !evidence.tests.is_empty() {
        save("tests", &evidence.tests)?;
    }
    let artifacts = references(db, id)?;
    let receipt = db.query_row(
        "SELECT session_id,status,created_at,finished_at,error,exit_code,answer FROM turns WHERE id=?1",[id],
        |r| Ok(json!({
            "version":1,"turn_id":id,"session_id":r.get::<_,String>(0)?,"status":r.get::<_,String>(1)?,
            "created_at":r.get::<_,i64>(2)?,"finished_at":r.get::<_,i64>(3)?,"error":r.get::<_,Option<String>>(4)?,
            "cli_exit_code":r.get::<_,Option<i32>>(5)?,"answer_sha256":r.get::<_,Option<String>>(6)?.map(digest),
            "base_revision":cfg.base_revision,"artifacts":artifacts,"evidence_withheld":evidence.withheld
        }))
    ).db()?;
    save("turn_receipt", &format!("{receipt}\n"))
}

pub fn export(cfg: &Config, id: &str, out: Option<&std::path::Path>) -> Result<()> {
    if Uuid::parse_str(id).is_err() {
        return Err("invalid_turn");
    }
    let db = Connection::open_with_flags(
        cfg.state_dir.join("sessions.sqlite3"),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .db()?;
    ensure_binding(&db, cfg)?;
    let mut stmt = db
        .prepare("SELECT kind,body,sha256 FROM artifacts WHERE turn_id=?1 ORDER BY kind")
        .db()?;
    let files = stmt
        .query_map([id], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
            ))
        })
        .db()?
        .collect::<rusqlite::Result<Vec<_>>>()
        .db()?;
    let (_, receipt, expected) = files
        .iter()
        .find(|(k, _, _)| k == "turn_receipt")
        .ok_or("receipt_unavailable")?;
    if &digest(receipt) != expected {
        return Err("artifact_mismatch");
    }
    if let Some(dir) = out {
        crate::evidence::write_export(cfg, dir, &files)?;
    } else {
        print!("{receipt}");
    }
    Ok(())
}
