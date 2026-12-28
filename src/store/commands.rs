//! Commands share the execution slot and retry keys with coding turns and
//! checks. Their output is never a provider answer or part of chat history.
use super::{Db, STORAGE};
use crate::{Result, config::digest, operation::Kind};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};

pub(super) fn kind(db: &Connection, turn: &str) -> Result<Kind> {
    let flags = db
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM checks WHERE turn_id=?1),
                EXISTS(SELECT 1 FROM command_runs WHERE turn_id=?1)",
            [turn],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .db()?;
    match flags {
        (false, false) => Ok(Kind::Coding),
        (true, false) => Ok(Kind::Check),
        (false, true) => Ok(Kind::Command),
        (true, true) => Err(STORAGE),
    }
}

pub(super) fn save(db: &Connection, id: &str, output: Option<String>) -> Result<()> {
    let hash = output.as_ref().map(digest);
    db.execute(
        "UPDATE command_runs SET output=?2,sha256=?3 WHERE turn_id=?1",
        params![id, output, hash],
    )
    .db()?;
    Ok(())
}

pub(super) struct Recorded {
    pub metadata: Value,
    pub output: Option<String>,
}

pub(super) fn read(db: &Connection, id: &str, include: bool) -> Result<Option<Recorded>> {
    let row = db
        .query_row(
            "SELECT length(CAST(output AS BLOB)),sha256,CASE WHEN ?2 THEN output END
         FROM command_runs WHERE turn_id=?1",
            params![id, include],
            |r| {
                Ok((
                    r.get::<_, Option<i64>>(0)?,
                    r.get::<_, Option<String>>(1)?,
                    r.get::<_, Option<String>>(2)?,
                ))
            },
        )
        .optional()
        .db()?;
    let Some((size, hash, output)) = row else {
        return Ok(None);
    };
    if include && output.as_ref().map(digest) != hash {
        return Err(crate::Error::ArtifactMismatch);
    }
    Ok(Some(Recorded {
        metadata: json!({"workspace":"read_only","output_bytes":size,"output_sha256":hash}),
        output,
    }))
}
