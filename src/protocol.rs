//! Public MCP surface. Inputs have no path, credential, CLI argument or private model ID.
use crate::{
    Result,
    config::{MAX_PROMPT, valid_id},
};
use rmcp::model::{Tool, ToolAnnotations};
use schemars::JsonSchema;
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::Value;

use crate::execution::ExecutionOverrides;
#[derive(Default, Clone, PartialEq, serde::Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct Preferences {
    /// Optional built-in aliases for a legacy workspace. No model IDs or paths.
    pub models: Vec<String>,
    pub defaults: ExecutionOverrides,
    pub profiles: std::collections::BTreeMap<String, ExecutionOverrides>,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct WorkspaceSettings {
    pub request_id: Option<String>,
    pub expected_revision: Option<i64>,
    pub settings: Option<Preferences>,
}

#[derive(Default, Clone, serde::Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct Choice {
    pub profile: Option<String>,
    pub options: ExecutionOverrides,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Settings {
    pub session_id: String,
    pub request_id: Option<String>,
    pub expected_revision: Option<i64>,
    pub settings: Option<Choice>,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Decide {
    pub session_id: String,
    pub turn_id: String,
    pub approval_id: String,
    pub decision: Decision,
}
#[derive(Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum Decision {
    Allow,
    Deny,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Open {
    pub profile: Option<String>,
    #[serde(default)]
    pub options: ExecutionOverrides,
    /// Optional public title for the operator view. Never put an instruction or credential here.
    #[schemars(length(min = 1, max = 80))]
    pub label: Option<String>,
    #[schemars(length(min = 1, max = 128))]
    pub request_id: String,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Start {
    pub profile: Option<String>,
    #[serde(default)]
    pub options: ExecutionOverrides,
    pub session_id: String,
    #[schemars(length(min = 1, max = 128))]
    pub request_id: String,
    /// UTF-8 instruction, at most 65536 bytes. Sent over stdin.
    #[schemars(length(min = 1, max = 65536))]
    pub prompt: String,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Check {
    pub session_id: String,
    pub request_id: String,
    /// Exact ID from workspace_capabilities.check_targets.
    pub target: String,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct List {
    /// Pass next_cursor from a previous session_list response.
    pub cursor: Option<String>,
    #[schemars(range(min = 1, max = 64))]
    pub limit: Option<u8>,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Discovery {
    /// Preview the effective settings and allowed modes without saving or launching.
    pub preview: Option<Choice>,
}

#[derive(Clone, Copy, PartialEq, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum View {
    Status,
    Events,
    Answer,
}

#[derive(Clone, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Read {
    pub session_id: String,
    pub turn_id: Option<String>,
    pub request_id: Option<String>,
    /// Last sequence received. Omit on the first page.
    #[serde(default)]
    pub cursor: u64,
    /// Omit for legacy results. Select status, events or answer for compact reads.
    pub view: Option<View>,
    /// Opaque continuation from next_page_token. Use with the same turn and view.
    pub page_token: Option<String>,
    /// Serialized MCP tool result budget for compact reads. Defaults to 61440.
    #[schemars(range(max = 65536))]
    pub max_bytes: Option<u32>,
    /// Wait for completion (status) or new records (events), at most 5000 ms.
    #[serde(default)]
    #[schemars(range(max = 5000))]
    pub wait_ms: u16,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Cancel {
    pub session_id: String,
    pub turn_id: String,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Close {
    pub session_id: String,
}

#[derive(Deserialize, JsonSchema, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum Delivery {
    Immediate,
    Queue,
    Status,
    Withdraw,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Followup {
    pub profile: Option<String>,
    #[serde(default)]
    pub options: ExecutionOverrides,
    pub session_id: String,
    /// Original running turn. Never redirected to a later turn.
    pub turn_id: String,
    pub request_id: String,
    pub action: Delivery,
    /// Required only for queue or immediate.
    pub prompt: Option<String>,
}

fn valid_prompt(prompt: &str) -> bool {
    !prompt.trim().is_empty() && !prompt.contains('\0') && prompt.len() <= MAX_PROMPT
}

pub enum Action {
    Workspace(WorkspaceSettings),
    Settings(Settings),
    Decide(Decide),
    Followup(Followup),
    List(List),
    Capabilities(Discovery),
    Open(Open),
    Start(Start),
    Check(Check),
    Read(Read),
    Cancel(Cancel),
    Resume(Cancel),
    Close(Close),
}

const INVALID: &str = "invalid_arguments";

fn parse<T: DeserializeOwned>(args: Value) -> Result<T> {
    serde_json::from_value(args).map_err(|_| INVALID)
}

impl Action {
    pub fn parse(name: &str, args: Value) -> Result<Self> {
        let action = match name {
            "workspace_settings" => Self::Workspace(parse(args)?),
            "session_settings" => Self::Settings(parse(args)?),
            "approval_respond" => Self::Decide(parse(args)?),
            "turn_followup" => Self::Followup(parse(args)?),
            "session_list" => Self::List(parse(args)?),
            "workspace_capabilities" => Self::Capabilities(parse(args)?),
            "session_open" => Self::Open(parse(args)?),
            "check_start" => Self::Check(parse(args)?),
            "turn_start" => Self::Start(parse(args)?),
            "turn_read" => Self::Read(parse(args)?),
            "turn_cancel" => Self::Cancel(parse(args)?),
            "session_resume" => Self::Resume(parse(args)?),
            "session_close" => Self::Close(parse(args)?),
            _ => return Err("unknown_tool"),
        };
        let valid = match &action {
            Self::Capabilities(_) => true,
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
                valid_id(&a.session_id) && valid_id(&a.turn_id) && valid_id(&a.approval_id)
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
            "workspace_capabilities" | "session_list" | "turn_read"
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
            "Only an authorized reviewer may allow or deny this pending tool call once. Use the original approval_id, session_id and turn_id.",
        ),
        spec::<WorkspaceSettings>(
            "workspace_settings",
            "Read the workspace model catalog and profiles with {}. A settings operator may replace preferences for future turns with settings, expected_revision and a new request_id.",
        ),
        spec::<Cancel>(
            "session_resume",
            "Reopen a legacy denial only when session_list advertises resume_turn_id. Supply that exact turn_id and session_id. Never starts a CLI or replays the turn.",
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
