//! Public MCP surface. Inputs have no path, credential, CLI argument or model selector.
use crate::{
    Result,
    config::{MAX_PROMPT, valid_id},
};
use rmcp::model::Tool;
use schemars::JsonSchema;
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::Value;

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Open {
    #[schemars(length(min = 1, max = 128))]
    pub request_id: String,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Start {
    pub session_id: String,
    #[schemars(length(min = 1, max = 128))]
    pub request_id: String,
    /// UTF-8 instruction, at most 65536 bytes. Sent over stdin.
    #[schemars(length(min = 1, max = 65536))]
    pub prompt: String,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Read {
    pub session_id: String,
    pub turn_id: Option<String>,
    pub request_id: Option<String>,
    /// Last sequence received. Omit on the first page.
    #[serde(default)]
    pub cursor: u64,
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

pub enum Action {
    Open(Open),
    Start(Start),
    Read(Read),
    Cancel(Cancel),
    Close(Close),
}

const INVALID: &str = "invalid_arguments";

fn parse<T: DeserializeOwned>(args: Value) -> Result<T> {
    serde_json::from_value(args).map_err(|_| INVALID)
}

impl Action {
    pub fn parse(name: &str, args: Value) -> Result<Self> {
        let action = match name {
            "session_open" => Self::Open(parse(args)?),
            "turn_start" => Self::Start(parse(args)?),
            "turn_read" => Self::Read(parse(args)?),
            "turn_cancel" => Self::Cancel(parse(args)?),
            "session_close" => Self::Close(parse(args)?),
            _ => return Err("unknown_tool"),
        };
        let valid = match &action {
            Self::Open(a) => valid_id(&a.request_id),
            Self::Start(a) => {
                valid_id(&a.session_id)
                    && valid_id(&a.request_id)
                    && !a.prompt.trim().is_empty()
                    && !a.prompt.contains('\0')
                    && a.prompt.len() <= MAX_PROMPT
            }
            Self::Read(a) => {
                valid_id(&a.session_id)
                    && a.cursor <= i64::MAX as u64
                    && a.turn_id.is_some() != a.request_id.is_some()
                    && a.turn_id
                        .as_deref()
                        .or(a.request_id.as_deref())
                        .is_some_and(valid_id)
            }
            Self::Cancel(a) => valid_id(&a.session_id) && valid_id(&a.turn_id),
            Self::Close(a) => valid_id(&a.session_id),
        };
        valid.then_some(action).ok_or(INVALID)
    }
}

pub fn tools() -> Vec<Tool> {
    fn spec<T: JsonSchema>(name: &'static str, description: &'static str) -> Tool {
        let mut schema = schemars::schema_for!(T).to_value();
        let mut schema = schema
            .as_object_mut()
            .map(std::mem::take)
            .expect("object schema");
        schema.remove("$schema");
        Tool::new(name, description, schema)
    }
    vec![
        spec::<Open>(
            "session_open",
            "Open a conversation in this workspace. Reuse its request_id on retry.",
        ),
        spec::<Start>(
            "turn_start",
            "Queue one prompt. Reuse its request_id for the same prompt. Only one turn can run here.",
        ),
        spec::<Read>(
            "turn_read",
            "Read progress and result by session_id and exactly one of turn_id or request_id. Continue with next_cursor.",
        ),
        spec::<Cancel>(
            "turn_cancel",
            "Request termination. Check turn_read for the final state. File changes remain.",
        ),
        spec::<Close>(
            "session_close",
            "Close an idle conversation. Recorded results remain readable.",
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
