//! Version 2 was shipped both with and without per-turn settings. Rebuild
//! only missing baseline objects. The caller checks the binding and commits
//! the entire upgrade in one immediate transaction.
use super::{Db, denial};
use crate::{Error, Result};
use rusqlite::{Connection, Transaction};

const CURRENT: i64 = 4;

pub(super) fn version(db: &Connection) -> Result<i64> {
    let version: i64 = db
        .pragma_query_value(None, "user_version", |r| r.get(0))
        .db()?;
    if !(0..=CURRENT).contains(&version) {
        return Err(Error::UnsupportedDatabaseVersion);
    }
    Ok(version)
}

pub(super) fn run(tx: &Transaction<'_>, previous: i64) -> Result<()> {
    if previous < 3 {
        tx.execute_batch(include_str!("../schema.sql")).db()?;
        tx.execute_batch(include_str!("preferences.sql")).db()?;
        denial::upgrade(tx)?;
    } else {
        // Allow installations of an earlier development build of schema 3
        // to acquire any missing auxiliary tables without rewriting data.
        tx.execute_batch(include_str!("preferences.sql")).db()?;
    }
    if previous < 4 {
        // Local client grants are provisioned explicitly. A historical lease
        // must never turn into a non-expiring client during an upgrade.
        tx.execute_batch(include_str!("clients.sql")).db()?;
        tx.pragma_update(None, "user_version", CURRENT).db()?;
    }
    Ok(())
}
