//! Consume Claude Code stream-json. Tool arguments, tool outputs, thinking,
//! environment, and stderr are deliberately excluded from the public record.
use crate::{Result, evidence::Filter, operation::Outcome};
use serde_json::Value;
use std::{
    io::{BufRead, BufReader, Read},
    process::ExitStatus,
    sync::mpsc::SyncSender,
};
use uuid::Uuid;

const LINE: u64 = 2 * 1024 * 1024;
const TOTAL: u64 = 16 * 1024 * 1024;
const ANSWER: usize = 128 * 1024;
const PROGRESS: usize = 4096;

pub fn read(reader: impl Read, send: SyncSender<Result<Value>>) {
    let mut reader = BufReader::new(reader);
    let mut total = 0;
    loop {
        let mut line = Vec::new();
        let length = match reader.by_ref().take(LINE + 1).read_until(b'\n', &mut line) {
            Ok(0) => return,
            Ok(len) => len as u64,
            Err(_) => {
                let _ = send.send(Err(crate::Error::OutputInterrupted));
                return;
            }
        };
        total += length;
        if length > LINE || total > TOTAL {
            let _ = send.send(Err(crate::Error::OutputLimit));
            return;
        }
        if line.iter().all(u8::is_ascii_whitespace) {
            continue;
        }
        let parsed = serde_json::from_slice(&line).map_err(|_| crate::Error::InvalidCliOutput);
        if send.send(parsed).is_err() {
            return;
        }
    }
}

pub struct Transcript {
    expected: Option<String>,
    result: Option<Value>,
    emitted: usize,
}

impl Transcript {
    pub fn new(resume: Option<&str>) -> Self {
        Self {
            expected: resume.map(str::to_owned),
            result: None,
            emitted: 0,
        }
    }

    pub fn accept(
        &mut self,
        record: Value,
        filter: &Filter,
    ) -> Result<Option<(&'static str, String)>> {
        let kind = record["type"]
            .as_str()
            .ok_or(crate::Error::InvalidCliOutput)?;
        if kind == "result" || (kind == "system" && record["subtype"] == "init") {
            let id = record["session_id"]
                .as_str()
                .ok_or(crate::Error::SessionUnconfirmed)?;
            if Uuid::parse_str(id).is_err() || self.expected.as_deref().is_some_and(|old| old != id)
            {
                return Err(crate::Error::SessionMismatch);
            }
            self.expected = Some(id.to_owned());
        }
        match kind {
            "result" => {
                if self.result.is_some() {
                    return Err(crate::Error::AmbiguousResult);
                }
                self.result = Some(record);
            }
            "assistant" if self.emitted < 128 && self.result.is_none() => {
                if let Some(parts) = record["message"]["content"].as_array() {
                    let mut text = String::new();
                    for part in parts.iter().filter(|p| p["type"] == "text") {
                        let Some(piece) = part["text"].as_str() else {
                            continue;
                        };
                        text.push_str(piece);
                    }
                    // A fixed label indicates a request, never approval or successful execution.
                    // Never persist an arbitrary provider name, target, argument or tool result.
                    if text.is_empty()
                        && let Some(name) = parts
                            .iter()
                            .filter(|p| p["type"] == "tool_use")
                            .filter_map(|p| p["name"].as_str())
                            .find(|name| {
                                matches!(
                                    *name,
                                    "Read" | "Glob" | "Grep" | "Edit" | "Write" | "Bash"
                                )
                            })
                    {
                        self.emitted += 1;
                        return Ok(Some(("tool", name.into())));
                    }
                    // Scan the complete bounded frame before clipping. A value
                    // crossing the display limit must not leak its prefix.
                    if !text.is_empty() && filter.safe(&text) {
                        text.truncate(text.floor_char_boundary(PROGRESS.min(text.len())));
                        self.emitted += 1;
                        return Ok(Some(("assistant", text)));
                    }
                }
            }
            _ => (),
        }
        Ok(None)
    }

    pub fn finish(self, status: ExitStatus) -> Outcome {
        let Some(result) = self.result else {
            return Outcome::error("unknown", crate::Error::ResultMissing);
        };
        let denied = result["permission_denials"]
            .as_array()
            .is_some_and(|items| !items.is_empty());
        let mut outcome = if result["is_error"] == true
            || result["subtype"]
                .as_str()
                .is_some_and(|s| s.starts_with("error"))
        {
            Outcome::error("failed", crate::Error::CliFailure)
        } else if !status.success() || result["subtype"] != "success" || result["is_error"] != false
        {
            Outcome::error("unknown", crate::Error::InconsistentExit)
        } else if denied {
            // The CLI emitted a consistent terminal record with the exact
            // conversation ID. Keep the failure visible. No answer or replay.
            Outcome {
                provider_session_id: self.expected,
                ..Outcome::error("failed", crate::Error::PermissionDenied)
            }
        } else if let Some(text) = result["result"]
            .as_str()
            .filter(|s| !s.trim().is_empty() && s.len() <= ANSWER)
        {
            Outcome {
                answer: Some(text.to_owned()),
                provider_session_id: self.expected,
                ..Outcome::success()
            }
        } else {
            Outcome::error("unknown", crate::Error::InvalidAnswer)
        };
        outcome.exit_code = status.code();
        outcome.cost_usd = result["total_cost_usd"]
            .as_f64()
            .filter(|v| v.is_finite() && *v >= 0.0);
        outcome
    }
}
