//! SQLite is the authority for request replay, cancellation and terminal races.
//! Mutations use IMMEDIATE transactions. Read-only views share a WAL snapshot.
mod approval;
pub mod dashboard;
mod denial;
pub mod export;
mod followup;
mod read;
mod settings;
mod workspace;

use crate::{
    Result,
    config::{Config, Grant, digest, now},
    evidence::Evidence,
    protocol::{Action, Choice, Start},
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
    pub fn success() -> Self {
        Self {
            status: "succeeded",
            error: None,
            answer: None,
            claude_id: None,
            exit_code: None,
            cost_usd: None,
        }
    }
    pub fn error(status: &'static str, error: &'static str) -> Self {
        Self {
            status,
            error: Some(error),
            ..Self::success()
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
        const VERSION: i64 = 3;
        if !(0..=VERSION).contains(&version) {
            return Err("unsupported_database_version");
        }
        store.0.execute_batch("PRAGMA journal_mode=WAL;").db()?;
        let tx = store.tx()?;
        tx.execute_batch(include_str!("schema.sql")).db()?;
        tx.execute_batch(include_str!("store/preferences.sql"))
            .db()?;
        if version < 3 {
            denial::upgrade(&tx)?;
        }
        tx.pragma_update(None, "user_version", VERSION).db()?;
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
        if !startup
            && !self
                .0
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM turns WHERE status IN ('running','cancelling')
             OR (status='queued' AND created_at<=?1))",
                    [now() - 10],
                    |r| r.get::<_, bool>(0),
                )
                .db()?
        {
            return Ok(());
        }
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
            approval::close(&tx, &id)?;
            event(&tx, &id, "state", "unknown")?;
            followup::complete(&tx, cfg, &id, false)?;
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
        // Admission has already persisted any epoch advance. A read should not
        // block the independent supervisor while sizing a large result page.
        let tx = if matches!(
            action,
            Action::List(_) | Action::Read(_) | Action::Capabilities(_)
        ) {
            self.0.transaction().db()?
        } else {
            self.tx()?
        };
        authorize(&tx, cfg, &grant)?;
        let runtime = match &action {
            Action::Open(_)
            | Action::Settings(_)
            | Action::Start(_)
            | Action::Capabilities(_)
            | Action::Followup(_) => workspace::active(&tx, cfg)?,
            _ => std::borrow::Cow::Borrowed(cfg),
        };
        let cfg = runtime.as_ref();
        let mut start = None;
        let reply = match action {
            Action::Workspace(a) => workspace::configure(&tx, cfg, &grant, a)?,
            Action::Settings(a) => settings::configure(&tx, cfg, a)?,
            Action::Decide(a) => approval::decide(&tx, &grant, a)?,
            Action::Followup(a) => followup::call(&tx, cfg, &grant, a)?,
            Action::List(a) => read::sessions(&tx, a)?,
            Action::Capabilities(a) => {
                let mut result = cfg.capabilities(quarantined(&tx)?);
                if let Some(choice) = a.preview {
                    result["preview"] = cfg.preview(choice.profile.as_deref(), &choice.options);
                }
                result
            }
            Action::Open(a) => {
                let choice = Choice {
                    profile: a.profile,
                    options: a.options,
                };
                if let Some(value) = tx
                    .query_row(
                        "SELECT id,closed FROM sessions WHERE request_id=?1",
                        [&a.request_id],
                        |r| Ok(session(&r.get::<_, String>(0)?, r.get(1)?)),
                    )
                    .optional()
                    .db()?
                {
                    settings::open(
                        &tx,
                        cfg,
                        value["session_id"].as_str().ok_or(STORAGE)?,
                        &choice,
                        true,
                    )?;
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
                    if let Some(label) = a.label {
                        if !crate::evidence::Filter::new(cfg, &cfg.model_env()?).safe(&label) {
                            return Err("invalid_arguments");
                        }
                        tx.execute(
                            "INSERT INTO session_labels (session_id,label) VALUES(?1,?2)",
                            params![id, label],
                        )
                        .db()?;
                    }
                    settings::open(&tx, cfg, &id, &choice, false)?;
                    session(&id, false)
                }
            }
            Action::Resume(a) => denial::resume(&tx, a)?,
            Action::Close(a) => {
                tx.execute(
                    "DELETE FROM denied_sessions WHERE session_id=?1 AND consumed=0",
                    [&a.session_id],
                )
                .db()?;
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
                let (reply, pending) = reserve_turn(&tx, cfg, a, false)?;
                start = pending;
                reply
            }
            Action::Check(a) => {
                let checks = cfg.checks.as_ref().ok_or("checks_disabled")?;
                if !checks.targets.contains(&a.target) {
                    return Err("unknown_target");
                }
                let (reply, pending) = reserve_turn(
                    &tx,
                    cfg,
                    Start {
                        profile: None,
                        options: Default::default(),
                        session_id: a.session_id,
                        request_id: a.request_id,
                        prompt: a.target,
                    },
                    true,
                )?;
                if let Some(t) = &pending {
                    tx.execute(
                        "INSERT INTO checks(turn_id,target) VALUES(?1,?2)",
                        params![t.id, t.prompt],
                    )
                    .db()?;
                }
                start = pending;
                reply
            }
            Action::Read(a) => read::turn(&tx, a)?,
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

    pub fn verify_start(&self, cfg: &Config, capture: &crate::evidence::Capture) -> Result<()> {
        if let Some(expected) = &cfg.expected_snapshot_sha256
            && !prepared(&self.0, expected)?
        {
            if capture.before().as_ref() != Some(expected) {
                return Err("snapshot_mismatch");
            }
            self.0
                .execute("INSERT INTO preparation VALUES(1,?1)", [expected])
                .db()?;
        }
        Ok(())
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

    pub fn prepare_check(
        &self,
        id: &str,
        capture: &crate::evidence::Capture,
    ) -> Result<Option<String>> {
        let target = check_target(&self.0, id)?;
        if target.is_some() {
            self.0
                .execute(
                    "UPDATE checks SET snapshot_sha256=?2 WHERE turn_id=?1",
                    params![id, capture.before()],
                )
                .db()?;
        }
        Ok(target)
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
    ) -> Result<Option<(Grant, PendingTurn)>> {
        let tx = self.tx()?;
        let (session, status): (String, String) = tx
            .query_row(
                "SELECT session_id,status FROM turns WHERE id=?1",
                [id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .db()?;
        if !matches!(status.as_str(), "running" | "cancelling") {
            return Ok(None);
        }
        if status == "cancelling" && outcome.status != "unknown" {
            outcome = Outcome::error("cancelled", "cancelled");
        }
        // Only a clean success or a verified refusal preserves an exact conversation.
        if check_target(&tx, id)?.is_none() {
            if outcome.status == "succeeded"
                || (outcome.error == Some("permission_denied") && outcome.claude_id.is_some())
            {
                tx.execute(
                    "UPDATE sessions SET claude_id=?2 WHERE id=?1",
                    params![session, outcome.claude_id],
                )
                .db()?;
            } else {
                tx.execute("UPDATE sessions SET closed=1 WHERE id=?1", [session])
                    .db()?;
            }
        }
        tx.execute(
            "UPDATE turns SET status=?2,answer=?3,error=?4,exit_code=?5,cost_usd=?6,finished_at=?7 WHERE id=?1",
            params![id,outcome.status,outcome.answer,outcome.error,outcome.exit_code,outcome.cost_usd,now()]
        ).db()?;
        approval::close(&tx, id)?;
        event(&tx, id, "state", outcome.status)?;
        record(&tx, cfg, id, evidence)?;
        let next = followup::complete(&tx, cfg, id, outcome.status == "succeeded")?;
        tx.commit().db()?;
        Ok(next)
    }
}

pub struct PendingTurn {
    pub id: String,
    pub prompt: String,
}

fn reserve_turn(
    db: &Connection,
    cfg: &Config,
    args: Start,
    check: bool,
) -> Result<(Value, Option<PendingTurn>)> {
    let Start {
        profile,
        options,
        session_id,
        request_id,
        prompt,
    } = args;
    let choice = Choice { profile, options };
    let prior: Option<(String, String, String)> = db
        .query_row(
            "SELECT id,prompt_hash,status FROM turns WHERE session_id=?1 AND request_id=?2",
            params![session_id, request_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()
        .db()?;
    if let Some((id, original, status)) = prior {
        if original != digest(&prompt) || check != check_target(db, &id)?.is_some() {
            return Err("request_conflict");
        }
        settings::replay(db, &id, &choice)?;
        return Ok((reference(&session_id, &id, &request_id, &status), None));
    }

    if db
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM followups WHERE session_id=?1 AND request_id=?2)",
            params![session_id, request_id],
            |r| r.get::<_, bool>(0),
        )
        .db()?
    {
        return Err("request_conflict");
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

    let pending = insert_turn(db, &session_id, &request_id, prompt)?;
    if !check {
        let resolved = settings::resolve(db, cfg, &session_id, &choice)?;
        settings::reserve(db, &pending.id, &choice.fingerprint()?, &resolved)?;
    }
    let reply = reference(&session_id, &pending.id, &request_id, "queued");
    Ok((reply, Some(pending)))
}

fn insert_turn(
    db: &Connection,
    session_id: &str,
    request_id: &str,
    prompt: String,
) -> Result<PendingTurn> {
    let id = Uuid::new_v4().to_string();
    let hash = digest(&prompt);
    db.execute(
        "INSERT INTO turns(id,session_id,request_id,prompt_hash,status,created_at)
         VALUES(?1,?2,?3,?4,'queued',?5)",
        params![id, session_id, request_id, hash, now()],
    )
    .db()?;
    event(db, &id, "state", "queued")?;
    Ok(PendingTurn { id, prompt })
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

fn check_target(db: &Connection, id: &str) -> Result<Option<String>> {
    db.query_row("SELECT target FROM checks WHERE turn_id=?1", [id], |r| {
        r.get(0)
    })
    .optional()
    .db()
}

fn check_info(db: &Connection, id: &str) -> Result<Option<Value>> {
    db.query_row("SELECT target,snapshot_sha256 FROM checks WHERE turn_id=?1",[id],|r|
        Ok(json!({"target":r.get::<_,String>(0)?,"snapshot_sha256":r.get::<_,Option<String>>(1)?}))).optional().db()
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
    let verified = match &cfg.expected_snapshot_sha256 {
        Some(expected) => prepared(db, expected)?,
        None => false,
    };
    let capture = if evidence.withheld {
        "withheld"
    } else if cfg.evidence_files.is_empty() {
        "disabled"
    } else if evidence.before.is_none() {
        "unavailable"
    } else if evidence.patch.is_empty() {
        "empty"
    } else {
        "patch"
    };
    let check = check_info(db, id)?;
    let execution = settings::turn(db, id)?;
    let receipt = db.query_row(
        "SELECT session_id,status,created_at,finished_at,error,exit_code,answer FROM turns WHERE id=?1",[id],
        |r| Ok(json!({
            "version":1,"turn_id":id,"session_id":r.get::<_,String>(0)?,"status":r.get::<_,String>(1)?,
            "created_at":r.get::<_,i64>(2)?,"finished_at":r.get::<_,i64>(3)?,"error":r.get::<_,Option<String>>(4)?,
            "cli_exit_code":r.get::<_,Option<i32>>(5)?,"answer_sha256":r.get::<_,Option<String>>(6)?.map(digest),
            "check":check,"capture":capture,"before_sha256":evidence.before,"after_sha256":evidence.after,
            "initial_sha256":cfg.expected_snapshot_sha256.as_ref().filter(|_|verified),
            "model":{"requested":evidence.model.requested,"cli_selection":evidence.model.cli_selection, "observed":evidence.model.observed,
                "requested_effort":execution.as_ref().map(|v|&v["options"]["effort"]),"observed_effort":null},
            "execution":execution,
            "base_revision":cfg.base_revision,"artifacts":artifacts,"evidence_withheld":evidence.withheld
        }))
    ).db()?;
    save("turn_receipt", &format!("{receipt}\n"))
}

/// A local operator can inspect the last committed state even after lease loss.
pub fn execution_status(cfg: &Config) -> Result<Value> {
    let path = cfg.state_dir.join("sessions.sqlite3");
    if !path.try_exists().map_err(|_| STORAGE)? {
        return Ok(Value::Null);
    }
    let db = Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY).db()?;
    ensure_binding(&db, cfg)?;
    Ok(db.query_row("SELECT id,status,error FROM turns ORDER BY rowid DESC LIMIT 1",[],|r|
        Ok(json!({"turn_id":r.get::<_,String>(0)?,"status":r.get::<_,String>(1)?,"error":r.get::<_,Option<String>>(2)?}))
    ).optional().db()?.unwrap_or(Value::Null))
}

fn prepared(db: &Connection, expected: &str) -> Result<bool> {
    let hash: Option<String> = db
        .query_row(
            "SELECT snapshot_sha256 FROM preparation WHERE singleton=1",
            [],
            |r| r.get(0),
        )
        .optional()
        .db()?;
    match hash {
        None => Ok(false),
        Some(hash) if hash == expected => Ok(true),
        _ => Err("snapshot_mismatch"),
    }
}

pub fn check_start(cfg: &Config) -> Result<()> {
    let Some(expected) = &cfg.expected_snapshot_sha256 else {
        return Ok(());
    };
    let path = cfg.state_dir.join("sessions.sqlite3");
    if path.try_exists().map_err(|_| STORAGE)? {
        let db =
            Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY).db()?;
        ensure_binding(&db, cfg)?;
        if prepared(&db, expected)? {
            return Ok(());
        }
    }
    if crate::evidence::inspect_snapshot(cfg)?["sha256"] != *expected {
        return Err("snapshot_mismatch");
    }
    Ok(())
}
