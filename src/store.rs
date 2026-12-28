//! SQLite is the authority for request replay, cancellation and terminal races.
//! Mutations use IMMEDIATE transactions. Read-only views share a WAL snapshot.
pub mod access;
mod approval;
mod artifact;
mod commands;
pub mod dashboard;
mod denial;
pub mod events;
pub mod export;
mod followup;
mod history;
mod inspection;
mod migrations;
mod read;
mod settings;
mod workspace;

use crate::{
    Result,
    command::{Action, Choice, Reply, Start},
    config::{Config, Grant, digest, now},
    evidence::Evidence,
    operation::{Conversation, Kind, Outcome, PendingTurn},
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

const STORAGE: crate::Error = crate::Error::StorageUnavailable;

trait Db<T> {
    fn db(self) -> Result<T>;
}
impl<T> Db<T> for rusqlite::Result<T> {
    fn db(self) -> Result<T> {
        self.map_err(|_| STORAGE)
    }
}

pub struct Store(Connection);

/// Constructed only after a successful transaction. Consuming this value
/// transfers the single launch instruction to the application.
pub struct Committed {
    pub reply: Reply,
    pub launch: Option<(Config, PendingTurn)>,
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
        return Err(crate::Error::WorkspaceReplaced);
    }
    Ok(epoch)
}

fn authorize(db: &Connection, cfg: &Config, grant: &Grant) -> Result<()> {
    let epoch = ensure_binding(db, cfg)?;
    if grant.epoch < epoch || !cfg.permits_in(Some(db), grant)? {
        return Err(crate::Error::LeaseChanged);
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
        #[cfg(feature = "query-metrics")]
        crate::metrics::attach(&db);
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
            return Err(crate::Error::LeaseChanged);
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

    // Token management must not perform listener recovery. It may run
    // between another listener's reservation and supervisor dispatch.
    fn prepare(cfg: &Config) -> Result<Self> {
        let mut store = Self::connect(cfg)?;
        let previous = migrations::version(&store.0)?;
        store.0.execute_batch("PRAGMA journal_mode=WAL;").db()?;
        let tx = store.tx()?;
        migrations::run(&tx, previous)?;
        tx.execute(
            "INSERT OR IGNORE INTO assignment VALUES(1,?1,0)",
            [cfg.binding()?],
        )
        .db()?;
        ensure_binding(&tx, cfg)?;
        tx.commit().db()?;
        Ok(store)
    }

    pub fn initialize(cfg: &Config) -> Result<Self> {
        let mut store = Self::prepare(cfg)?;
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
            approval::close(&tx, cfg, &id)?;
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

    pub fn commit(&mut self, cfg: &Config, grant: &Grant, action: Action) -> Result<Committed> {
        self.reconcile(cfg, false)?;
        // Admission has already persisted any epoch advance. A read should not
        // block the independent supervisor while sizing a large result page.
        let tx = if matches!(
            action,
            Action::List(_)
                | Action::Files(_)
                | Action::ReadFile(_)
                | Action::Artifact(_)
                | Action::History(_)
                | Action::Events(_)
                | Action::Read(_)
                | Action::Capabilities(_)
                | Action::Approvals(_)
                | Action::Review(_)
        ) {
            self.0.transaction().db()?
        } else {
            self.tx()?
        };
        authorize(&tx, cfg, grant)?;
        let runtime = match &action {
            Action::Capabilities(a) if a.status_only => std::borrow::Cow::Borrowed(cfg),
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
            Action::Workspace(a) => workspace::configure(&tx, cfg, grant, a)?,
            Action::Settings(a) => settings::configure(&tx, cfg, a)?,
            Action::Approvals(_) => approval::list(&tx, grant)?,
            Action::Review(a) => approval::inspect(&tx, cfg, grant, a)?,
            Action::Decide(a) => approval::decide(&tx, cfg, grant, a)?,
            Action::Followup(a) => followup::call(&tx, cfg, grant, a)?,
            Action::Events(a) => {
                let page = events::read(&tx, cfg, grant, a)?;
                tx.commit().db()?;
                return Ok(Committed {
                    reply: Reply::Page(Box::new(page)),
                    launch: None,
                });
            }
            Action::History(a) => {
                let page = history::read(&tx, cfg, grant, a)?;
                tx.commit().db()?;
                return Ok(Committed {
                    reply: Reply::Page(Box::new(page)),
                    launch: None,
                });
            }
            Action::List(a) => {
                read::sessions(&tx, a, grant.authorize_tool(cfg, "session_resume").is_ok())?
            }
            Action::Capabilities(a) => read::capabilities(&tx, cfg, grant, a)?,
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
                        return Err(crate::Error::WorkspaceQuarantined);
                    }
                    let id = Uuid::new_v4().to_string();
                    tx.execute(
                        "INSERT INTO sessions (id, request_id) VALUES(?1,?2)",
                        params![id, a.request_id],
                    )
                    .db()?;
                    if let Some(label) = a.label {
                        if !crate::evidence::Filter::new(cfg, &cfg.model_env()?).safe(&label) {
                            return Err(crate::Error::InvalidArguments);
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
                    return Err(crate::Error::SessionBusy);
                }
                if tx
                    .execute("UPDATE sessions SET closed=1 WHERE id=?1", [&a.session_id])
                    .db()?
                    == 0
                {
                    return Err(crate::Error::SessionNotFound);
                }
                session(&a.session_id, true)
            }
            Action::Start(a) => {
                let (reply, pending) = reserve_turn(&tx, cfg, a, Kind::Coding)?;
                start = pending;
                reply
            }
            Action::Exec(a) => {
                grant.authorize_tool(cfg, "exec_command")?;
                let (reply, pending) = reserve_turn(
                    &tx,
                    cfg,
                    Start {
                        profile: None,
                        options: Default::default(),
                        session_id: a.session_id,
                        request_id: a.request_id,
                        prompt: a.cmd,
                    },
                    Kind::Command,
                )?;
                start = pending;
                reply
            }
            Action::Check(a) => {
                let checks = cfg.checks.as_ref().ok_or(crate::Error::ChecksDisabled)?;
                if !checks.targets.contains(&a.target) {
                    return Err(crate::Error::UnknownTarget);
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
                    Kind::Check,
                )?;
                start = pending;
                reply
            }
            Action::Files(_) => inspection::list(&tx, cfg, grant)?,
            Action::ReadFile(a) => {
                let page = inspection::read(&tx, cfg, grant, a)?;
                tx.commit().db()?;
                return Ok(Committed {
                    reply: Reply::Text(Box::new(page)),
                    launch: None,
                });
            }
            Action::Artifact(a) => {
                let page = artifact::read(&tx, cfg, grant, a)?;
                tx.commit().db()?;
                return Ok(Committed {
                    reply: Reply::Text(Box::new(page)),
                    launch: None,
                });
            }
            Action::Read(a) => {
                let page = read::turn(&tx, cfg, grant, a)?;
                tx.commit().db()?;
                return Ok(Committed {
                    reply: Reply::Turn(Box::new(page)),
                    launch: None,
                });
            }
            Action::Cancel(a) => {
                let (request, status): (String, String) = tx
                    .query_row(
                        "SELECT request_id,status FROM turns WHERE id=?1 AND session_id=?2",
                        params![a.turn_id, a.session_id],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )
                    .optional()
                    .db()?
                    .ok_or(crate::Error::TurnNotFound)?;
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
        Ok(Committed {
            reply: Reply::Value(reply),
            launch: start.map(|pending| (runtime.into_owned(), pending)),
        })
    }

    pub fn claim(
        &mut self,
        cfg: &Config,
        grant: &Grant,
        id: &str,
        prompt: &str,
    ) -> Result<Conversation> {
        let tx = self.tx()?;
        // The current catalog may have been reset between turns. Inspect only
        // the last confirmed coding turn, skipping checks and pre-launch failures.
        let (conversation, hash) = tx
            .query_row(
                "SELECT s.id,s.claude_id,t.prompt_hash,
                (SELECT json_type(c.effective,'$.options.model')='text'
                 FROM turns p JOIN turn_settings c ON c.turn_id=p.id
                 WHERE p.session_id=s.id AND (p.status='succeeded' OR
                       (p.status='failed' AND p.error='permission_denied' AND p.exit_code=0))
                 ORDER BY p.rowid DESC LIMIT 1)
             FROM turns t JOIN sessions s ON s.id=t.session_id
             WHERE t.id=?1 AND t.status='queued' AND s.closed=0",
                [id],
                |r| {
                    Ok((
                        Conversation {
                            session: r.get(0)?,
                            resume: r.get(1)?,
                            previous_model_selected: r.get::<_, Option<bool>>(3)?.unwrap_or(false),
                        },
                        r.get::<_, String>(2)?,
                    ))
                },
            )
            .optional()
            .db()?
            .ok_or(crate::Error::TurnNotQueued)?;
        if digest(prompt) != hash {
            return Err(crate::Error::RequestConflict);
        }
        if authorize(&tx, cfg, grant).is_err()
            || (commands::kind(&tx, id)? == Kind::Command
                && grant.authorize_tool(cfg, "exec_command").is_err())
        {
            tx.execute(
                "UPDATE turns SET status='failed',error='lease_changed',finished_at=?2 WHERE id=?1",
                params![id, now()],
            )
            .db()?;
            event(&tx, id, "state", "failed")?;
            record(&tx, cfg, id, Evidence::default())?;
            tx.commit().db()?;
            return Err(crate::Error::LeaseChanged);
        }
        tx.execute("UPDATE turns SET status='running' WHERE id=?1", [id])
            .db()?;
        event(&tx, id, "state", "running")?;
        tx.commit().db()?;
        Ok(conversation)
    }

    pub fn verify_start(&self, cfg: &Config, capture: &crate::evidence::Capture) -> Result<()> {
        if let Some(expected) = &cfg.expected_snapshot_sha256
            && !prepared(&self.0, expected)?
        {
            if capture.before().as_ref() != Some(expected) {
                return Err(crate::Error::SnapshotMismatch);
            }
            self.0
                .execute("INSERT INTO preparation VALUES(1,?1)", [expected])
                .db()?;
        }
        Ok(())
    }

    pub fn should_stop(&self, cfg: &Config, id: &str) -> Result<bool> {
        if cfg.runtime_epoch()? < ensure_binding(&self.0, cfg)? {
            return Err(crate::Error::LeaseChanged);
        }
        self.0
            .query_row(
                "SELECT status!='running' FROM turns WHERE id=?1",
                [id],
                |r| r.get(0),
            )
            .db()
    }

    pub fn prepare_operation(&self, id: &str, capture: &crate::evidence::Capture) -> Result<Kind> {
        let kind = commands::kind(&self.0, id)?;
        if kind == Kind::Check {
            self.0
                .execute(
                    "UPDATE checks SET snapshot_sha256=?2 WHERE turn_id=?1",
                    params![id, capture.before()],
                )
                .db()?;
        }
        Ok(kind)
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
            outcome = Outcome::error("cancelled", crate::Error::Cancelled);
        }
        // Only a clean success or a verified refusal preserves an exact conversation.
        let kind = commands::kind(&tx, id)?;
        if kind == Kind::Command {
            commands::save(&tx, id, outcome.answer.take())?;
        }
        if kind == Kind::Coding {
            if outcome.status == "succeeded"
                || (outcome.error == Some(crate::Error::PermissionDenied)
                    && outcome.provider_session_id.is_some())
            {
                tx.execute(
                    "UPDATE sessions SET claude_id=?2 WHERE id=?1",
                    params![session, outcome.provider_session_id],
                )
                .db()?;
            } else {
                tx.execute("UPDATE sessions SET closed=1 WHERE id=?1", [session])
                    .db()?;
            }
        }
        tx.execute(
            "UPDATE turns SET status=?2,answer=?3,error=?4,exit_code=?5,cost_usd=?6,finished_at=?7 WHERE id=?1",
            params![id,outcome.status,outcome.answer,outcome.error.map(crate::Error::code),outcome.exit_code,outcome.cost_usd,now()]
        ).db()?;
        approval::close(&tx, cfg, id)?;
        event(&tx, id, "state", outcome.status)?;
        record(&tx, cfg, id, evidence)?;
        let next = followup::complete(&tx, cfg, id, outcome.status == "succeeded")?;
        tx.commit().db()?;
        Ok(next)
    }
}

fn reserve_turn(
    db: &Connection,
    cfg: &Config,
    args: Start,
    kind: Kind,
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
        if original != digest(&prompt) || kind != commands::kind(db, &id)? {
            return Err(crate::Error::RequestConflict);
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
        return Err(crate::Error::RequestConflict);
    }

    let closed: bool = db
        .query_row(
            "SELECT closed FROM sessions WHERE id=?1",
            [&session_id],
            |r| r.get(0),
        )
        .optional()
        .db()?
        .ok_or(crate::Error::SessionNotFound)?;
    if closed {
        return Err(crate::Error::SessionClosed);
    }
    ensure_idle(db)?;

    let pending = insert_turn(db, &session_id, &request_id, prompt)?;
    match kind {
        Kind::Coding => {
            let resolved = settings::resolve(db, cfg, &session_id, &choice)?;
            settings::reserve(db, &pending.id, &choice.fingerprint()?, &resolved)?;
        }
        Kind::Check => {
            db.execute(
                "INSERT INTO checks(turn_id,target) VALUES(?1,?2)",
                params![pending.id, pending.prompt],
            )
            .db()?;
        }
        Kind::Command => {
            db.execute(
                "INSERT INTO command_runs(turn_id) VALUES(?1)",
                [&pending.id],
            )
            .db()?;
        }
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

fn ensure_idle(db: &Connection) -> Result<()> {
    if quarantined(db)? {
        return Err(crate::Error::WorkspaceQuarantined);
    }
    let busy: bool = db
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM turns WHERE status IN ('queued','running','cancelling'))",
            [],
            |r| r.get(0),
        )
        .db()?;
    if busy {
        return Err(crate::Error::WorkspaceBusy);
    }
    Ok(())
}

fn quarantined(db: &Connection) -> Result<bool> {
    db.query_row(
        "SELECT EXISTS(SELECT 1 FROM turns WHERE status='unknown')",
        [],
        |r| r.get(0),
    )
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
    let mut receipt = db.query_row(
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
    if let Some(command) = commands::read(db, id, false)? {
        receipt["command"] = command.metadata;
    }
    if !cfg.mcp_artifacts.is_empty() {
        receipt["mcp_artifacts"] = json!(cfg.mcp_artifacts);
    }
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
        _ => Err(crate::Error::SnapshotMismatch),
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
        return Err(crate::Error::SnapshotMismatch);
    }
    Ok(())
}
