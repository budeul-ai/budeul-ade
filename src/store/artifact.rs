//! Share only the intersection of the operator's policy at capture and now.
//! A read never consults the working tree, the filesystem export or the CLI.
use super::{Db, export};
use crate::{
    Error, Result,
    command::{Artifact, ArtifactKind, TextPage, position},
    config::{Config, Grant, Role, digest},
};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};

fn shared(receipt: &Value, kind: ArtifactKind) -> bool {
    receipt["mcp_artifacts"]
        .as_array()
        .is_some_and(|kinds| kinds.iter().any(|k| k == kind.name()))
}

pub(super) fn references(
    db: &Connection,
    cfg: &Config,
    grant: &Grant,
    id: &str,
) -> Result<Vec<Value>> {
    let mut refs = super::references(db, id)?;
    if refs.is_empty() || cfg.mcp_artifacts.is_empty() || grant.role != Role::Worker {
        return Ok(refs);
    }
    // A damaged receipt must not block recovery of the turn itself.
    let receipt = db
        .query_row(
            "SELECT body,sha256 FROM artifacts WHERE turn_id=?1 AND kind='turn_receipt'",
            [id],
            |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
        )
        .optional()
        .db()?
        .filter(|(text, hash)| digest(text) == *hash)
        .and_then(|(text, _)| serde_json::from_str::<Value>(&text).ok());
    if let Some(receipt) = receipt.filter(|r| r["turn_id"] == id) {
        for item in &mut refs {
            if cfg
                .mcp_artifacts
                .iter()
                .any(|k| item["kind"] == k.name() && shared(&receipt, *k))
            {
                item["readable"] = json!(true);
            }
        }
    }
    Ok(refs)
}

pub(super) fn read(db: &Connection, cfg: &Config, grant: &Grant, a: Artifact) -> Result<TextPage> {
    if grant.role != Role::Worker || !cfg.mcp_artifacts.contains(&a.kind) {
        return Err(Error::ArtifactUnavailable);
    }
    let status: String = db
        .query_row(
            "SELECT status FROM turns WHERE id=?1 AND session_id=?2",
            params![a.turn_id, a.session_id],
            |r| r.get(0),
        )
        .optional()
        .db()?
        .ok_or(Error::TurnNotFound)?;
    if matches!(status.as_str(), "queued" | "running" | "cancelling") {
        return Err(Error::ArtifactUnavailable);
    }
    // Verify the full inventory, including the receipt, before every page.
    let bundle = export::load(db, &a.turn_id)?;
    if bundle.receipt["session_id"] != a.session_id || bundle.receipt["status"] != status {
        return Err(Error::ArtifactMismatch);
    }
    if !shared(&bundle.receipt, a.kind) {
        return Err(Error::ArtifactUnavailable);
    }
    let (_, text, hash) = bundle
        .files
        .into_iter()
        .find(|(kind, _, _)| kind == a.kind.name())
        .ok_or(Error::ArtifactUnavailable)?;
    if hash != a.sha256 {
        return Err(Error::ArtifactMismatch);
    }
    let scope = digest(
        json!([
            "artifact-v1",
            grant.view_scope(cfg)?,
            a.session_id,
            a.turn_id,
            a.kind,
            a.sha256
        ])
        .to_string(),
    );
    let prefix = format!("b:{scope}:");
    let start = position(a.page_token.as_deref(), &prefix, 0)?;
    Ok(TextPage {
        body: json!({"session_id":a.session_id,"turn_id":a.turn_id,"kind":a.kind,"sha256":hash,
            "total_bytes":text.len()}),
        key: "artifact_chunk",
        text,
        start,
        prefix,
        max_bytes: a.max_bytes.unwrap_or(60 * 1024) as usize,
    })
}
