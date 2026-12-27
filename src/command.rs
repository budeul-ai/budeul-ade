//! Shared application commands. Only transports parse untrusted input.
use crate::{Result, execution::ExecutionOverrides};
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::Value;
pub const EVENT_PAGE: i64 = 32;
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

#[derive(Clone, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PendingApprovals {
    #[serde(default)]
    #[schemars(range(max = 5000))]
    pub wait_ms: u16,
}
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Review {
    /// Recover a pending or recorded decision without fetching file contents.
    #[serde(default)]
    pub status_only: bool,
    pub session_id: String,
    pub turn_id: String,
    pub approval_id: String,
}
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Decide {
    /// Bind a one-use decision to the review returned by approval_read.
    pub review_id: Option<String>,
    pub session_id: String,
    pub turn_id: String,
    pub approval_id: String,
    pub decision: Decision,
}
#[derive(PartialEq, Deserialize, JsonSchema)]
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
    /// Only a trusted operator or settings client can force a CLI refresh.
    #[serde(default)]
    pub refresh_models: bool,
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

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct History {
    /// One to fifty distinct session IDs in the current assignment.
    #[schemars(length(min = 1, max = 50))]
    pub session_ids: Vec<String>,
    /// Include complete, verified answers up to 8192 bytes. Never includes prompts.
    #[serde(default)]
    pub include_answers: bool,
    #[schemars(range(min = 1, max = 128))]
    pub limit: Option<u16>,
    pub cursor: Option<String>,
    #[schemars(range(max = 65536))]
    pub max_bytes: Option<u32>,
}

pub fn valid_sessions(ids: &[String]) -> bool {
    (1..=50).contains(&ids.len())
        && ids.iter().all(|id| crate::config::valid_id(id))
        && ids.iter().collect::<std::collections::BTreeSet<_>>().len() == ids.len()
}

#[derive(Clone, Default, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct Events {
    /// Last delivered event. With no cursor, return the current position.
    pub cursor: Option<String>,
    /// Start at the first recorded turn event. Mutually exclusive with cursor.
    pub from_start: bool,
    #[schemars(range(min = 1, max = 128))]
    pub limit: Option<u16>,
    #[schemars(range(max = 5000))]
    pub wait_ms: u16,
    #[schemars(range(max = 65536))]
    pub max_bytes: Option<u32>,
}

pub enum Action {
    Events(Events),
    History(History),
    Approvals(PendingApprovals),
    Review(Review),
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

pub enum Reply {
    Page(Box<Page>),
    Value(Value),
    Turn(Box<TurnData>),
}
/// A bounded set of candidate rows, each paired with its continuation.
/// The transport chooses the prefix that fits its serialized budget.
pub struct Page {
    pub key: &'static str,
    pub body: Value,
    pub rows: Vec<(Value, String)>,
    pub more: bool,
    pub max_bytes: usize,
}

pub struct TurnData {
    pub request: Read,
    pub result: Value,
    pub answer: Option<String>,
    pub events: Vec<Value>,
    pub start: usize,
    pub prefix: String,
}
pub fn position(a: &Read, prefix: &str) -> Result<usize> {
    match &a.page_token {
        None => Ok(a.cursor as usize),
        Some(token) => token
            .strip_prefix(prefix)
            .and_then(|s| s.parse::<usize>().ok())
            .filter(|v| *v <= i64::MAX as usize)
            .ok_or(crate::Error::InvalidCursor),
    }
}
