//! The browser adapter and the private desktop pipe have the same command policy.
use super::Ade;
use crate::{Result, command::Action, config::Grant};
use serde::Deserialize;
use serde_json::{Value, json};
use std::io::{self, BufRead, Read, Write};

pub(super) const LIMIT: usize = 512 * 1024;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Call {
    name: String,
    arguments: Value,
}

pub(super) fn dispatch(ade: &Ade, grant: &Grant, bytes: &[u8]) -> Result<Option<String>> {
    let call: Call = serde_json::from_slice(bytes).map_err(|_| crate::Error::InvalidArguments)?;
    let cfg = &ade.cfg;
    #[cfg(feature = "query-metrics")]
    let _metrics = (call.name == "state").then(crate::metrics::begin);
    let mut db = ade
        .db
        .lock()
        .map_err(|_| crate::Error::StorageUnavailable)?;
    if !cfg.permits(grant)? {
        return Err(crate::Error::LeaseChanged);
    }
    db.admit(cfg, grant)?;
    let payload = match call.name.as_str() {
        // Authenticate before the desktop sends a saved pin. A label and generation
        // alone cannot distinguish two assignments or a controller handoff.
        "identity" if call.arguments == json!({}) => {
            use std::os::unix::fs::MetadataExt;
            let root = std::fs::metadata(&cfg.workspace)
                .map_err(|_| crate::Error::WorkspaceUnavailable)?;
            let tree = crate::config::digest(format!("tree:{}:{}", root.dev(), root.ino()));
            Some(json!({"scope":grant.view_scope(cfg)?,"tree":tree}).to_string())
        }
        "state" => {
            db.recover_if_needed(cfg)?;
            drop(db);
            let runtime = ade.models.current(&ade.cfg, false)?;
            let reader = ade
                .snapshots
                .as_ref()
                .ok_or(crate::Error::OperatorDisabled)?;
            reader
                .lock()
                .map_err(|_| crate::Error::StorageUnavailable)?
                .control_snapshot(&runtime, &call.arguments)?
        }
        "withdraw" => {
            let args = &call.arguments;
            let parent = args["turn_id"]
                .as_str()
                .ok_or(crate::Error::InvalidArguments)?;
            let tag = args["pendingTag"]
                .as_str()
                .ok_or(crate::Error::InvalidArguments)?;
            let key = db.pending_key(parent, tag)?;
            let action = Action::parse(
                "turn_followup",
                json!({"session_id":args["session_id"],
                  "turn_id":parent,"request_id":key,"action":"withdraw"}),
            )?;
            drop(db);
            let result = ade.execute(grant, action)?;
            Some(json!({"delivery":result["delivery"]}).to_string())
        }
        name if crate::channels::operator(name) => {
            let action = Action::parse(&call.name, call.arguments)?;
            drop(db);
            Some(ade.execute(grant, action)?.to_string())
        }
        _ => return Err(crate::Error::UnknownTool),
    };
    if !cfg.permits(grant)? {
        return Err(crate::Error::LeaseChanged);
    }
    Ok(payload)
}

fn stream(ade: Ade, grant: Grant) -> Result<()> {
    let mut input = io::stdin().lock();
    let mut output = io::stdout().lock();
    loop {
        let mut line = Vec::new();
        let n = input
            .by_ref()
            .take((LIMIT + 1) as u64)
            .read_until(b'\n', &mut line)
            .map_err(|_| crate::Error::DesktopReadFailure)?;
        if n == 0 {
            return Ok(());
        }
        if n > LIMIT || !line.ends_with(b"\n") {
            return Err(crate::Error::InvalidDesktopFrame);
        }
        let reply = match dispatch(&ade, &grant, &line) {
            Ok(Some(body)) => body,
            Ok(None) => "null".to_owned(),
            Err(code) => json!({"error":code}).to_string(),
        };
        writeln!(output, "{reply}")
            .and_then(|_| output.flush())
            .map_err(|_| crate::Error::DesktopWriteFailure)?;
    }
}

// Use a dedicated reader so a blocked pipe cannot delay a signal-driven shutdown.
// Closing this pipe releases the listener. The supervisor has its own stdin.
pub(super) async fn serve(ade: Ade, grant: Option<Grant>) -> Result<()> {
    let Some(grant) = grant else {
        return std::future::pending().await;
    };
    let (tx, rx) = tokio::sync::oneshot::channel();
    std::thread::Builder::new()
        .name("ade-desktop".into())
        .spawn(move || {
            let _ = tx.send(stream(ade, grant));
        })
        .map_err(|_| crate::Error::DesktopPipeUnavailable)?;
    rx.await.map_err(|_| crate::Error::DesktopPipeUnavailable)?
}
