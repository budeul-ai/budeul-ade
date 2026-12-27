//! Claude's stream-json control channel stays in the supervisor. The database
//! never stores CLI request IDs, edits, or arbitrary tool arguments.
use super::Job;
use crate::review::{Preview, PrivateCopy};
use crate::{Result, config::now, evidence::Filter, store::Store};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    path::{Component, Path},
    sync::mpsc::SyncSender,
};

struct Pending {
    id: String,
    input: Value,
    target: String,
    preview: Option<Preview>,
    _file: Option<PrivateCopy>,
}

#[derive(Default)]
pub(super) struct Channel {
    pending: BTreeMap<String, Pending>,
}
fn target<'a>(root: &Path, input: &'a Value, filter: &Filter) -> Option<&'a str> {
    let raw = Path::new(input["file_path"].as_str()?);
    let path = if raw.is_absolute() {
        raw.strip_prefix(root).ok()?
    } else {
        raw
    };
    let name = path.to_str()?;
    if name.is_empty()
        || name.len() > 240
        || !filter.safe(name)
        || name.chars().any(char::is_control)
    {
        return None;
    }
    let mut current = root.to_path_buf();
    for c in path.components() {
        let Component::Normal(part) = c else {
            return None;
        };
        if part.to_str()?.starts_with('.') {
            return None;
        }
        current.push(part);
        if current.is_symlink() {
            return None;
        }
    }
    Some(name)
}

fn proposed(input: &Value, tool: &str, old: &str) -> Option<String> {
    if tool == "Write" {
        return input["content"]
            .as_str()
            .filter(|text| text.len() <= 65536)
            .map(str::to_owned);
    }
    let from = input["old_string"].as_str()?;
    let to = input["new_string"].as_str()?;
    let all = match input.get("replace_all") {
        None => false,
        Some(v) => v.as_bool()?,
    };
    if from.is_empty() {
        return None;
    }
    let count = old.matches(from).count();
    if count == 0 || (!all && count != 1) {
        return None;
    }
    let size = old.len() - count * from.len();
    if size.checked_add(count.checked_mul(to.len())?)? > 65536 {
        return None;
    }
    Some(old.replace(from, to))
}

fn reply(pipe: &SyncSender<Value>, request: &str, input: Option<Value>) -> Result<()> {
    let result = match input {
        Some(input) => json!({"behavior":"allow","updatedInput":input}),
        None => json!({"behavior":"deny","message":"This operation was not approved."}),
    };
    pipe.try_send(json!({"type":"control_response","response":{
        "subtype":"success","request_id":request,"response":result
    }}))
    .map_err(|_| crate::Error::ApprovalChannelFailed)
}

impl Channel {
    pub fn accept(
        &mut self,
        job: &Job,
        db: &Store,
        filter: &Filter,
        frame: &Value,
        pipe: &SyncSender<Value>,
    ) -> Result<()> {
        let request = frame["request_id"]
            .as_str()
            .filter(|s| !s.is_empty() && s.len() <= 256)
            .ok_or(crate::Error::InvalidControl)?;
        if frame["type"] == "control_cancel_request" {
            if let Some(old) = self.pending.remove(request) {
                db.cancel_permission(&old.id)?;
            }
            return Ok(());
        }
        if self.pending.contains_key(request) || self.pending.len() >= 16 {
            return Err(crate::Error::InvalidControl);
        }
        let control = &frame["request"];
        let tool = control["tool_name"].as_str().unwrap_or_default();
        let input = &control["input"];
        if control["subtype"] != "can_use_tool"
            || !matches!(tool, "Write" | "Edit")
            || job.cfg.tools != crate::config::Tools::Edit
        {
            return reply(pipe, request, None);
        }
        let Some(path) = target(&job.cfg.workspace, input, filter) else {
            return reply(pipe, request, None);
        };
        let expires = job
            .cfg
            .approval_deadline(now() + i64::from(job.cfg.execution.approval_seconds))?;
        let preview = Preview::build(&job.cfg, filter, path, |old| proposed(input, tool, old));
        let (id, file) = db.request_permission(
            &job.id,
            &job.grant,
            tool,
            path,
            expires,
            preview.as_ref().map(|v| (&job.cfg, v)),
        )?;
        self.pending.insert(
            request.into(),
            Pending {
                id,
                target: path.to_string(),
                preview,
                _file: file,
                input: input.clone(),
            },
        );
        Ok(())
    }
    pub fn flush(&mut self, job: &Job, db: &Store, pipe: &SyncSender<Value>) -> Result<()> {
        let mut completed = Vec::new();
        for (request, p) in &self.pending {
            if let Some(answer) = db.decision(&p.id)? {
                if answer == "expired" {
                    return Err(crate::Error::ApprovalExpired);
                }
                if db.should_stop(&job.cfg, &job.id)? || !job.cfg.running_grant(&job.grant)? {
                    return Err(crate::Error::LeaseChanged);
                }
                let allow = answer == "allow"
                    && p.preview
                        .as_ref()
                        .is_none_or(|v| v.unchanged(&job.cfg, &p.target));
                reply(pipe, request, allow.then(|| p.input.clone()))?;
                completed.push(request.clone());
            }
        }
        for key in completed {
            self.pending.remove(&key);
        }
        Ok(())
    }
}
