//! Operator-only management of per-client bearer fingerprints. Client records
//! share the authorization transaction with the operation they authorize.
use super::{Db, Store, ensure_binding};
use crate::{
    Error, Result,
    config::{Config, Grant, Role, digest, now},
    lease::{create, destination},
};
use rusqlite::{Connection, OpenFlags, OptionalExtension, params};
use serde_json::{Value, json};
use std::{ffi::OsString, fs, os::unix::fs::MetadataExt, path::Path, sync::Mutex, time::Duration};
use uuid::Uuid;

const USAGE: Error = Error::InvalidAccessArguments;

fn state(present: bool, expiry: Option<i64>, at: i64) -> &'static str {
    if !present {
        "revoked"
    } else if expiry.is_some_and(|e| e <= at) {
        "expired"
    } else {
        "active"
    }
}

fn proof(cfg: &Config, token: &str) -> Result<String> {
    Ok(digest(format!(
        "client-v1:{}:{}",
        cfg.binding()?,
        digest(token)
    )))
}

fn resolve(db: &Connection, hash: &str, at: i64) -> Result<Option<Role>> {
    let mut query=db.prepare_cached(
        "SELECT role FROM client_access WHERE token_hash=?1 AND (expires_at IS NULL OR expires_at>?2)"
    ).db()?;
    let role: Option<String> = query
        .query_row(params![hash, at], |r| r.get(0))
        .optional()
        .db()?;
    Ok(match role.as_deref() {
        Some("worker") => Some(Role::Worker),
        Some("reviewer") => Some(Role::Reviewer),
        Some("settings") => Some(Role::Settings),
        _ => None,
    })
}

/// Reuse one read-only handle, never a grant or a read transaction. A fresh
/// snapshot for each check observes committed revocations from the CLI even
/// when the writer is busy. Never follow an unexpected database replacement.
pub(crate) struct Verifier {
    reader: Mutex<Connection>,
    identity: (u64, u64),
}

fn identity(path: &Path) -> Result<(u64, u64)> {
    let meta = fs::symlink_metadata(path).map_err(|_| Error::StorageUnavailable)?;
    if !meta.is_file() {
        return Err(Error::WorkspaceReplaced);
    }
    Ok((meta.dev(), meta.ino()))
}

impl Verifier {
    pub(crate) fn open(cfg: &Config) -> Result<Self> {
        let path = cfg.state_dir.join("sessions.sqlite3");
        let expected = identity(&path)?;
        let db = Connection::open_with_flags(&path, OpenFlags::SQLITE_OPEN_READ_ONLY).db()?;
        db.busy_timeout(Duration::from_millis(500)).db()?;
        db.execute_batch("PRAGMA trusted_schema=OFF; PRAGMA query_only=ON;")
            .db()?;
        ensure_binding(&db, cfg)?;
        if identity(&path)? != expected {
            return Err(Error::WorkspaceReplaced);
        }
        Ok(Self {
            reader: Mutex::new(db),
            identity: expected,
        })
    }

    fn read<T>(&self, cfg: &Config, inspect: impl FnOnce(&Connection) -> Result<T>) -> Result<T> {
        let mut db = self.reader.lock().map_err(|_| Error::StorageUnavailable)?;
        let tx = db.transaction().db()?;
        ensure_binding(&tx, cfg)?;
        let result = inspect(&tx)?;
        tx.commit().db()?;
        if identity(&cfg.state_dir.join("sessions.sqlite3"))? != self.identity {
            return Err(Error::WorkspaceReplaced);
        }
        Ok(result)
    }

    pub(crate) fn authenticate(&self, cfg: &Config, token: &str) -> Option<Grant> {
        if token.len() != 64 || !token.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        let hash = proof(cfg, token).ok()?;
        let role = self.read(cfg, |db| resolve(db, &hash, now())).ok()??;
        Some(Grant::client(role, hash))
    }

    pub(crate) fn permits(&self, cfg: &Config, grant: &Grant) -> Result<bool> {
        self.read(cfg, |db| cfg.permits_in(Some(db), grant))
    }
}

pub(crate) fn permits(cfg: &Config, db: Option<&Connection>, grant: &Grant) -> Result<bool> {
    let connection;
    let db = match db {
        Some(db) => db,
        None => {
            connection = super::export::open(cfg)?;
            &connection
        }
    };
    Ok(grant.epoch == 1 && resolve(db, grant.fingerprint(), now())? == Some(grant.role))
}

fn list(db: &Connection) -> Result<Value> {
    let mut stmt=db.prepare("SELECT name,version,role,token_hash IS NOT NULL,expires_at FROM client_access ORDER BY name").db()?;
    let at = now();
    let rows=stmt.query_map([],|r|{
        let expiry:Option<i64>=r.get(4)?;
        Ok(json!({"client":r.get::<_,String>(0)?,"version":r.get::<_,i64>(1)?,"role":r.get::<_,String>(2)?,
            "expires_at":expiry,"state":state(r.get(3)?,expiry,at)}))
    }).db()?.collect::<rusqlite::Result<Vec<_>>>().db()?;
    Ok(json!({"clients":rows}))
}

fn number(s: &OsString) -> Result<i64> {
    s.to_str()
        .and_then(|n| n.parse().ok())
        .filter(|n| *n > 0)
        .ok_or(USAGE)
}

fn mutate(cfg: &Config, db: &Connection, op: &str, args: &[OsString]) -> Result<Value> {
    let [key, name, flag, value, rest @ ..] = args else {
        return Err(USAGE);
    };
    let id = name
        .to_str()
        .filter(|s| crate::execution::label(s))
        .ok_or(USAGE)?;
    if key != "--client" {
        return Err(USAGE);
    }
    let prior:Option<(i64,String,bool,Option<i64>)>=db.query_row(
        "SELECT version,role,token_hash IS NOT NULL,expires_at FROM client_access WHERE name=?1",
        [id],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?))).optional().db()?;
    let (version, role, old_expiry) = match op {
        "issue" if flag == "--role" => {
            if prior.is_some() {
                return Err(Error::ClientExists);
            }
            let role = match value.to_str() {
                Some(r @ ("worker" | "settings" | "reviewer")) => r,
                _ => return Err(USAGE),
            };
            (1, role.to_owned(), None)
        }
        "rotate" | "revoke" if flag == "--expect" => {
            let (previous, role, active, expiry) = prior.ok_or(Error::ClientNotFound)?;
            if number(value)? != previous {
                return Err(Error::StaleClient);
            }
            if !active {
                return Err(Error::ClientRevoked);
            }
            let version = previous.checked_add(1).ok_or(Error::EpochExhausted)?;
            if op == "revoke" {
                if !rest.is_empty() {
                    return Err(USAGE);
                }
                db.execute(
                    "UPDATE client_access SET token_hash=NULL,version=?1 WHERE name=?2",
                    params![version, id],
                )
                .db()?;
                return Ok(json!({"client":id,"version":version,"state":"revoked"}));
            }
            if state(active, expiry, now()) != "active" {
                return Err(Error::ClientExpired);
            }
            (version, role, expiry)
        }
        _ => return Err(USAGE),
    };
    let [output, path, tail @ ..] = rest else {
        return Err(USAGE);
    };
    if output != "--token-out" {
        return Err(USAGE);
    }
    let expiry = match tail {
        [] => old_expiry,
        [flag, value] if flag == "--until" => Some(number(value)?),
        _ => return Err(USAGE),
    };
    if state(true, expiry, now()) != "active" {
        return Err(Error::InvalidExpiry);
    }
    let token = format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple());
    let hash = proof(cfg, &token)?;
    let target =
        destination(cfg, Path::new(path), true).map_err(|_| Error::InvalidCredentialDestination)?;
    db.execute("INSERT INTO client_access(name,version,role,token_hash,expires_at) VALUES(?1,?2,?3,?4,?5)
        ON CONFLICT(name) DO UPDATE SET version=excluded.version,token_hash=excluded.token_hash,expires_at=excluded.expires_at",
        params![id,version,role,hash,expiry]).db()?;
    // Never publish a live credential unless its owner-only file was synced.
    create(&target, format!("{token}\n").as_bytes())
        .map_err(|_| Error::CredentialDeliveryFailed)?;
    Ok(json!({"client":id,"version":version,"state":"active","role":role,"expires_at":expiry}))
}

pub fn command(args: &[OsString]) -> Result<()> {
    let [operation, flag, config, rest @ ..] = args else {
        return Err(USAGE);
    };
    if flag != "--config" {
        return Err(USAGE);
    }
    let cfg = Config::inspect(Path::new(config))?;
    if !cfg.local() {
        return Err(Error::LocalOnly);
    }
    let mut store = Store::prepare(&cfg)?;
    let tx = store.tx()?;
    ensure_binding(&tx, &cfg)?;
    let result = match operation.to_str() {
        Some("list") if rest.is_empty() => list(&tx)?,
        Some(op) => mutate(&cfg, &tx, op, rest)?,
        _ => return Err(USAGE),
    };
    tx.commit().db()?;
    println!("{result}");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn client_lifetimes_are_independent_and_never_revive_revocations() {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(include_str!("clients.sql")).unwrap();
        db.execute_batch("INSERT INTO client_access VALUES('a',1,'worker','aa',11),('b',1,'reviewer','bb',NULL),('c',3,'settings',NULL,40);").unwrap();
        for at in [0, 10, 11, 86400, 9_999_999_999] {
            assert_eq!(resolve(&db, "aa", at).unwrap().is_some(), at < 11);
            assert!(resolve(&db, "bb", at).unwrap() == Some(Role::Reviewer));
            assert!(resolve(&db, "cc", at).unwrap().is_none());
            assert_eq!(state(false, Some(40), at), "revoked");
        }
    }
}
