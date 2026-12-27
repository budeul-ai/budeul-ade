//! Local-only export. Verify the complete receipt inventory before writing files.
use super::{Db, ensure_binding};
use crate::{
    Result,
    config::{Config, digest},
    evidence,
};
use rusqlite::{Connection, OpenFlags, params};
use serde_json::{Value, json};
use std::path::Path;
use uuid::Uuid;

const MISMATCH: crate::Error = crate::Error::ArtifactMismatch;

pub(super) struct Bundle {
    pub(super) files: Vec<(String, String, String)>,
    pub(super) receipt: Value,
    hash: String,
}

pub(super) fn open(cfg: &Config) -> Result<Connection> {
    let db = Connection::open_with_flags(
        cfg.state_dir.join("sessions.sqlite3"),
        OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .db()?;
    db.execute_batch("PRAGMA trusted_schema=OFF; BEGIN").db()?;
    ensure_binding(&db, cfg)?;
    Ok(db)
}

pub(super) fn load(db: &Connection, id: &str) -> Result<Bundle> {
    if Uuid::parse_str(id).is_err() {
        return Err(crate::Error::InvalidTurn);
    }
    let mut stmt = db
        .prepare("SELECT kind,body,sha256 FROM artifacts WHERE turn_id=?1 ORDER BY kind")
        .db()?;
    let files = stmt
        .query_map([id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
        .db()?
        .collect::<rusqlite::Result<Vec<(String, String, String)>>>()
        .db()?;
    verified(id, files)
}

pub(super) fn verified(id: &str, files: Vec<(String, String, String)>) -> Result<Bundle> {
    if Uuid::parse_str(id).is_err() {
        return Err(crate::Error::InvalidTurn);
    }
    let (_, body, hash) = files
        .iter()
        .find(|(kind, _, _)| kind == "turn_receipt")
        .ok_or(crate::Error::ReceiptUnavailable)?;
    if files
        .iter()
        .any(|(_, data, expected)| &digest(data) != expected)
    {
        return Err(MISMATCH);
    }
    let receipt: Value = serde_json::from_str(body).map_err(|_| MISMATCH)?;
    let refs = files
        .iter()
        .filter(|(k, _, _)| k != "turn_receipt")
        .map(|(k, _, h)| json!({"id":id,"kind":k,"sha256":h}))
        .collect();
    if receipt["turn_id"] != id || receipt["artifacts"] != Value::Array(refs) {
        return Err(MISMATCH);
    }
    Ok(Bundle {
        receipt,
        hash: hash.clone(),
        files,
    })
}

pub fn single(cfg: &Config, id: &str, out: Option<&Path>) -> Result<()> {
    let db = open(cfg)?;
    let bundle = load(&db, id)?;
    if let Some(dir) = out {
        evidence::write_export(cfg, dir, &bundle.files)
    } else {
        // Preserve the exact captured bytes, including their digest and newline.
        let (_, receipt, _) = bundle
            .files
            .iter()
            .find(|(kind, _, _)| kind == "turn_receipt")
            .ok_or(MISMATCH)?;
        print!("{receipt}");
        Ok(())
    }
}

/// Endpoints are inclusive. Explicitly reject any interleaving, even if that
/// session appears to have made no changes. Neither clocks nor prompts order work.
pub fn range(cfg: &Config, first: &str, last: &str, base: &str, out: &Path) -> Result<()> {
    if !evidence::valid_digest(base) {
        return Err(crate::Error::InvalidDigest);
    }
    let db = open(cfg)?;
    let mut stmt=db.prepare("SELECT id,session_id,status FROM turns
        WHERE rowid BETWEEN (SELECT rowid FROM turns WHERE id=?1) AND (SELECT rowid FROM turns WHERE id=?2)
        ORDER BY rowid LIMIT 33").db()?;
    let rows = stmt
        .query_map(params![first, last], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?))
        })
        .db()?
        .collect::<rusqlite::Result<Vec<(String, String, String)>>>()
        .db()?;
    let Some((_, session, _)) = rows.first() else {
        return Err(crate::Error::InvalidRange);
    };
    if rows.len() > 32 {
        return Err(crate::Error::RangeLimit);
    }
    if rows.iter().any(|(_, sid, _)| sid != session) {
        return Err(crate::Error::InterleavedSession);
    }
    let mut previous = Some(base.to_owned());
    let mut complete = true;
    let mut turns = Vec::new();
    let mut bundles = Vec::new();
    for (id, _, status) in &rows {
        let bundle = load(&db, id)?;
        let receipt = &bundle.receipt;
        if receipt["session_id"] != *session
            || receipt["status"] != *status
            || receipt["base_revision"] != json!(cfg.base_revision)
        {
            return Err(MISMATCH);
        }
        let before = receipt["before_sha256"].as_str();
        let after = receipt["after_sha256"].as_str();
        let capture = receipt["capture"].as_str().unwrap_or("unavailable");
        let patch = bundle.files.iter().any(|(kind, _, _)| kind == "patch");
        if matches!(capture, "patch" | "empty")
            && (patch != (capture == "patch")
                || patch == (before == after)
                || after.is_none()
                || before.is_none())
        {
            return Err(MISMATCH);
        }
        let continuous = previous.is_some() && previous.as_deref() == before;
        if id == first && before.is_some() && !continuous {
            return Err(crate::Error::BaseSnapshotMismatch);
        }
        let partial = status != "succeeded";
        complete &= continuous && !partial && matches!(capture, "empty" | "patch");
        previous = after.map(str::to_owned);
        turns.push(json!({"turn_id":id,"receipt_sha256":bundle.hash,"status":status,
            "capture":capture,"partial":partial,"continuous":continuous,"artifacts":receipt["artifacts"]}));
        bundles.push(bundle);
    }
    let dir = evidence::export_directory(cfg, out)?;
    for ((id, _, _), bundle) in rows.iter().zip(bundles) {
        evidence::write_export(cfg, &dir.join(id), &bundle.files)?;
    }
    // Publish the manifest last. A directory alone never indicates success.
    let manifest = json!({"version":1,"scope":"approved_text_files_v1","session_id":session,
        "base_revision":cfg.base_revision,"expected_base_sha256":base,"final_sha256":previous,
        "complete":complete,"turns":turns});
    evidence::write_file(&dir.join("manifest.json"), &format!("{manifest}\n"))
}
