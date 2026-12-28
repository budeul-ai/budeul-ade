//! Public MCP surface. Inputs have no path, credential, CLI argument or private model ID.
use crate::{
    Result,
    config::{MAX_PROMPT, valid_id},
};
use rmcp::model::{Tool, ToolAnnotations};
use schemars::JsonSchema;
use serde::de::DeserializeOwned;
use serde_json::Value;

use crate::command::*;
use crate::execution::ExecutionOverrides;
mod page;
pub use page::{ToolFormat, render};

fn valid_prompt(prompt: &str) -> bool {
    !prompt.trim().is_empty() && !prompt.contains('\0') && prompt.len() <= MAX_PROMPT
}

const INVALID: crate::Error = crate::Error::InvalidArguments;

fn parse<T: DeserializeOwned>(args: Value) -> Result<T> {
    serde_json::from_value(args).map_err(|_| INVALID)
}

impl Action {
    pub fn parse(name: &str, args: Value) -> Result<Self> {
        let action = match name {
            "approval_list" => Self::Approvals(parse(args)?),
            "approval_read" => Self::Review(parse(args)?),
            "workspace_settings" => Self::Workspace(parse(args)?),
            "session_settings" => Self::Settings(parse(args)?),
            "approval_respond" => Self::Decide(parse(args)?),
            "turn_followup" => Self::Followup(parse(args)?),
            "workspace_events" => Self::Events(parse(args)?),
            "session_history" => Self::History(parse(args)?),
            "session_list" => Self::List(parse(args)?),
            "workspace_capabilities" => Self::Capabilities(parse(args)?),
            "session_open" => Self::Open(parse(args)?),
            "check_start" => Self::Check(parse(args)?),
            "turn_start" => Self::Start(parse(args)?),
            "turn_read" => Self::Read(parse(args)?),
            "turn_cancel" => Self::Cancel(parse(args)?),
            "session_resume" => Self::Resume(parse(args)?),
            "session_close" => Self::Close(parse(args)?),
            _ => return Err(crate::Error::UnknownTool),
        };
        let valid = match &action {
            Self::Capabilities(_) => true,
            Self::Approvals(a) => a.wait_ms <= 5000,
            Self::Review(a) => {
                valid_id(&a.session_id) && valid_id(&a.turn_id) && valid_id(&a.approval_id)
            }
            Self::Workspace(a) => match (&a.request_id, a.expected_revision, &a.settings) {
                (None, None, None) => true,
                (Some(key), Some(rev), Some(_)) => valid_id(key) && rev >= 0,
                _ => false,
            },
            Self::Settings(a) => {
                valid_id(&a.session_id)
                    && match (&a.request_id, a.expected_revision, &a.settings) {
                        (None, None, None) => true,
                        (Some(id), Some(rev), Some(_)) => valid_id(id) && rev >= 0,
                        _ => false,
                    }
            }
            Self::Decide(a) => {
                a.review_id
                    .as_deref()
                    .is_none_or(crate::evidence::valid_digest)
                    && valid_id(&a.session_id)
                    && valid_id(&a.turn_id)
                    && valid_id(&a.approval_id)
            }
            Self::Followup(a) => {
                valid_id(&a.session_id)
                    && valid_id(&a.turn_id)
                    && valid_id(&a.request_id)
                    && match a.action {
                        Delivery::Queue | Delivery::Immediate => {
                            a.prompt.as_deref().is_some_and(valid_prompt)
                        }
                        _ => {
                            a.prompt.is_none()
                                && a.profile.is_none()
                                && a.options == ExecutionOverrides::default()
                        }
                    }
            }
            Self::Events(a) => {
                !(a.from_start && a.cursor.is_some())
                    && a.cursor.as_deref().is_none_or(valid_id)
                    && a.wait_ms <= 5000
                    && (a.wait_ms == 0 || a.cursor.is_some() || a.from_start)
                    && a.max_bytes.is_none_or(|v| v <= 65536)
                    && (1..=128).contains(&a.limit.unwrap_or(64))
            }
            Self::History(a) => {
                valid_sessions(&a.session_ids)
                    && (1..=128).contains(&a.limit.unwrap_or(64))
                    && a.max_bytes.is_none_or(|n| n <= 65536)
                    && a.cursor.as_deref().is_none_or(valid_id)
            }
            Self::List(a) => {
                (1..=64).contains(&a.limit.unwrap_or(32))
                    && a.cursor.as_deref().is_none_or(valid_id)
            }
            Self::Open(a) => {
                valid_id(&a.request_id) && a.label.as_deref().is_none_or(crate::config::valid_label)
            }
            Self::Check(a) => {
                valid_id(&a.session_id) && valid_id(&a.request_id) && valid_id(&a.target)
            }
            Self::Start(a) => {
                valid_id(&a.session_id) && valid_id(&a.request_id) && valid_prompt(&a.prompt)
            }
            Self::Read(a) => {
                valid_id(&a.session_id)
                    && a.cursor <= i64::MAX as u64
                    && (a.wait_ms == 0
                        || (a.wait_ms <= 5000
                            && matches!(a.view, Some(View::Status | View::Events))))
                    && a.max_bytes.is_none_or(|b| a.view.is_some() && b <= 65536)
                    && (a.view.is_none() || a.cursor == 0)
                    && a.page_token.as_deref().is_none_or(|p| {
                        valid_id(p) && matches!(a.view, Some(View::Events | View::Answer))
                    })
                    && a.turn_id.is_some() != a.request_id.is_some()
                    && a.turn_id
                        .as_deref()
                        .or(a.request_id.as_deref())
                        .is_some_and(valid_id)
            }
            Self::Cancel(a) | Self::Resume(a) => valid_id(&a.session_id) && valid_id(&a.turn_id),
            Self::Close(a) => valid_id(&a.session_id),
        };
        valid.then_some(action).ok_or(INVALID)
    }
}

pub fn tools() -> &'static [Tool] {
    static TOOLS: std::sync::OnceLock<Vec<Tool>> = std::sync::OnceLock::new();
    TOOLS.get_or_init(build_tools)
}

fn build_tools() -> Vec<Tool> {
    fn spec<T: JsonSchema>(name: &'static str, description: &'static str) -> Tool {
        let mut schema = schemars::schema_for!(T).to_value();
        let mut schema = schema
            .as_object_mut()
            .map(std::mem::take)
            .expect("object schema");
        schema.remove("$schema");
        let reads = matches!(
            name,
            "workspace_capabilities"
                | "session_list"
                | "session_history"
                | "workspace_events"
                | "turn_read"
                | "approval_list"
                | "approval_read"
        );
        let coding = matches!(name, "turn_start" | "turn_followup" | "approval_respond");
        let hints = ToolAnnotations::default()
            .read_only(reads)
            .idempotent(true)
            .destructive(coding || matches!(name, "turn_cancel" | "session_close"))
            .open_world(coding);
        Tool::new(name, description, schema).with_annotations(hints)
    }
    vec![
        spec::<Discovery>(
            "workspace_capabilities",
            "Inspect access, input modes, limits and evidence before starting a turn.",
        ),
        spec::<List>(
            "session_list",
            "Discover conversations and their latest turns. Pass next_cursor as cursor to continue.",
        ),
        spec::<Open>(
            "session_open",
            "Open a conversation in this workspace. Reuse its request_id on retry.",
        ),
        spec::<Start>(
            "turn_start",
            "Start one instruction. On a lost reply use turn_read with the same session_id and request_id. Check workspace_capabilities for profile and options. Retries must keep the same prompt and options. Never replay an unknown outcome.",
        ),
        spec::<Check>(
            "check_start",
            "Run one approved isolated check without calling a model. Read or cancel by turn ID. Check workspace_capabilities first.",
        ),
        spec::<Read>(
            "turn_read",
            "Supply session_id and exactly one of turn_id or request_id. Use view=status with wait_ms=4000 while active. On success read view=answer and join answer_chunk pages. Continue events or answer with page_token=next_page_token while has_more.",
        ),
        spec::<Followup>(
            "turn_followup",
            "While a coding turn is running, use action=queue with a prompt, original turn_id and a fresh request_id. The next turn runs only after success. Use status or withdraw without a prompt. Immediate delivery is unsupported.",
        ),
        spec::<Cancel>(
            "turn_cancel",
            "Request termination. Check turn_read for the final state. File changes remain.",
        ),
        spec::<Close>(
            "session_close",
            "Close an idle conversation. Recorded results remain readable.",
        ),
        spec::<Settings>(
            "session_settings",
            "Get the current settings with session_id. To replace them for future turns, include settings, expected_revision and a fresh request_id. Use workspace_capabilities for allowed options.",
        ),
        spec::<Decide>(
            "approval_respond",
            "Only an authorized reviewer may allow or deny this pending tool call once. Use the original approval_id, session_id, turn_id and review_id from approval_read. Never infer approval.",
        ),
        spec::<WorkspaceSettings>(
            "workspace_settings",
            "Read the workspace model catalog and profiles with {}. A settings operator may replace preferences for future turns with settings, expected_revision and a new request_id.",
        ),
        spec::<Cancel>(
            "session_resume",
            "Reopen a legacy denial only when session_list advertises resume_turn_id. Supply that exact turn_id and session_id. Never starts a CLI or replays the turn.",
        ),
        spec::<PendingApprovals>(
            "approval_list",
            "List pending file approvals in this workspace. Optionally wait up to 5000 ms for a request. No diff, raw arguments or prompts.",
        ),
        spec::<Events>(
            "workspace_events",
            "Read workspace turn and approval change signals. Omit cursor for current position, use from_start for replay, or resume with next_cursor and optional wait_ms up to 5000. No prompt, path or output is returned. Check approval_list for pending decisions.",
        ),
        spec::<History>(
            "session_history",
            "Read newest turns across 1 to 50 session_ids in this workspace. Use next_cursor with the same ordered IDs and include_answers policy. Use turn_read for large answers, evidence or progress.",
        ),
        spec::<Review>(
            "approval_read",
            "Reviewers only. Read the proposed file diff for a pending session_id, turn_id and approval_id. Check preview and stale before deciding. With status_only=true recover a decision without reading the diff.",
        ),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn rejects_oversized_utf8_routing_fields_and_extra_capabilities() {
        for prompt in [" ".into(), "\u{0}".into(), "가".repeat(MAX_PROMPT / 3 + 1)] {
            assert!(
                Action::parse(
                    "turn_start",
                    json!({"session_id":"s","request_id":"r","prompt":prompt})
                )
                .is_err()
            );
        }
        for key in [
            "owner",
            "epoch",
            "workspace",
            "model",
            "command",
            "runner",
            "cwd",
            "token",
            "CLAUDE_CODE_OAUTH_TOKEN",
            "model_env_file",
            "auth_mode",
        ] {
            assert!(Action::parse("session_open", json!({"request_id":"r",key:true})).is_err());
            assert!(
                Action::parse(
                    "turn_start",
                    json!({
                        "session_id":"s", "request_id":"r", "prompt":"test", key:true
                    })
                )
                .is_err()
            );
        }
        assert!(Action::parse("run_shell", json!({})).is_err());
    }

    #[test]
    fn read_requires_exactly_one_lookup_key() {
        let base = json!({"session_id":"s"});
        for extra in [
            json!({}),
            json!({"turn_id":"a","request_id":"b"}),
            json!({"cursor":-1,"turn_id":"a"}),
        ] {
            let mut args = base.clone();
            args.as_object_mut()
                .unwrap()
                .extend(extra.as_object().unwrap().clone());
            assert!(Action::parse("turn_read", args).is_err());
        }
        assert!(
            Action::parse(
                "turn_read",
                json!({"session_id":"s","turn_id":"t","cursor":0})
            )
            .is_ok()
        );
    }
}

#[cfg(test)]
mod contract {
    use super::*;
    use std::collections::HashSet;
    #[test]
    fn discovery_and_channel_allowlists_agree() {
        let mut names = HashSet::new();
        for tool in tools() {
            let name = tool.name.as_ref();
            assert!(names.insert(name), "duplicate {name}");
            assert!(!matches!(
                Action::parse(name, serde_json::json!({})),
                Err(crate::Error::UnknownTool)
            ));
            assert_eq!(
                crate::channels::operator(name),
                !matches!(
                    name,
                    "check_start" | "session_list" | "session_history" | "workspace_events"
                ),
                "{name}"
            );
        }
        let allowed: HashSet<_> = crate::channels::OPERATOR.iter().copied().collect();
        assert_eq!(allowed.len(), crate::channels::OPERATOR.len());
        for name in allowed {
            assert!(
                names.contains(name) || matches!(name, "state" | "withdraw"),
                "{name}"
            );
        }
        for private in [
            "identity",
            "state",
            "withdraw",
            "serve",
            "lease",
            "__supervise",
        ] {
            assert!(matches!(
                Action::parse(private, serde_json::json!({})),
                Err(crate::Error::UnknownTool)
            ));
            assert!(!names.contains(private));
            assert_eq!(
                crate::channels::operator(private),
                matches!(private, "state" | "withdraw")
            );
        }
    }
}
