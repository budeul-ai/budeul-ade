//! Current, approved working tree text. File IDs select from the operator's
//! list only. The caller must pin the expected bytes on every page.
use super::ensure_idle;
use crate::{
    Error, Result,
    command::{ReadFile, TextPage, position},
    config::{Config, Grant, Role, digest},
    evidence::{self, Filter},
};
use rusqlite::Connection;
use serde_json::{Value, json};

fn access(db: &Connection, cfg: &Config, grant: &Grant) -> Result<Filter> {
    if !cfg.mcp_workspace_files || grant.role != Role::Worker {
        return Err(Error::WorkspaceFileUnavailable);
    }
    ensure_idle(db)?;
    Ok(Filter::new(cfg, &cfg.model_env()?))
}

fn file_id(binding: &str, path: &str) -> String {
    digest(format!("workspace-file-v1:{binding}:{path}"))
}

pub(super) fn list(db: &Connection, cfg: &Config, grant: &Grant) -> Result<Value> {
    let filter = access(db, cfg, grant)?;
    let binding = cfg.binding()?;
    let snapshot = evidence::snapshot(cfg, &filter)?;
    let manifest = evidence::manifest(&snapshot);
    let mut files = Vec::with_capacity(snapshot.len());
    for (path, content) in snapshot {
        if !filter.safe(&path) {
            return Err(Error::EvidenceWithheld);
        }
        files.push(json!({
            "file_id": file_id(&binding, &path), "path": path,
            "sha256": manifest["files"][&path], "bytes": content.as_ref().map(String::len)
        }));
    }
    Ok(json!({"files": files, "scope": manifest["scope"],
        "snapshot_sha256": manifest["sha256"], "base_revision": cfg.base_revision}))
}

pub(super) fn read(db: &Connection, cfg: &Config, grant: &Grant, a: ReadFile) -> Result<TextPage> {
    let filter = access(db, cfg, grant)?;
    let binding = cfg.binding()?;
    let path = cfg
        .evidence_files
        .iter()
        .find(|path| file_id(&binding, path) == a.file_id && filter.safe(path))
        .ok_or(Error::WorkspaceFileUnavailable)?;
    let text = evidence::read_one(&cfg.workspace, path, &filter)?
        .filter(|text| digest(text) == a.sha256)
        .ok_or(Error::WorkspaceFileChanged)?;
    let version = digest(format!("{}:{}", a.file_id, a.sha256));
    let prefix = format!("f:{version}:");
    let start = position(a.page_token.as_deref(), &prefix, 0)?;
    Ok(TextPage {
        body: json!({"file_id": a.file_id, "sha256": a.sha256, "total_bytes": text.len()}),
        key: "file_chunk",
        text,
        start,
        prefix,
        max_bytes: a.max_bytes.unwrap_or(60 * 1024) as usize,
    })
}
