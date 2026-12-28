//! Shared MCP operations for the standalone StoneTread examples.
pub mod headless;
pub mod human;
pub mod observe;
pub mod pending;
pub mod review;
pub mod watch;

use serde_json::{Value, json};
use std::{env, fs, time::Duration};
use stonetread::{
    mcp::McpToolset,
    model::ChatMessage,
    prelude::*,
    testing::{Reply, ScriptedProvider},
};

pub type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

pub struct Host {
    runtime: Runtime,
    model: ScriptedProvider,
}

// A successful turn_read can carry the execution's failure. Losing that
// record would also hide its terminal state, artifact references and receipt.
fn decode(tool: &str, text: &str) -> Result<Value> {
    let result: Value = serde_json::from_str(text)?;
    let terminal = tool == "turn_read"
        && result["turn_id"].is_string()
        && result["session_id"].is_string()
        && matches!(
            result["status"].as_str(),
            Some("failed" | "cancelled" | "unknown")
        );
    if !terminal && let Some(error) = result["error"].as_str() {
        return Err(error.to_owned().into());
    }
    Ok(result)
}

#[test]
fn reading_a_failed_turn_succeeds_while_a_tool_rejection_fails() {
    for (status, error) in [
        ("failed", "approval_expired"),
        ("cancelled", "cancelled"),
        ("unknown", "supervisor_lost"),
    ] {
        let row =
            json!({"session_id":"s","turn_id":"t","status":status,"error":error,"artifacts":[]});
        assert_eq!(decode("turn_read", &row.to_string()).unwrap(), row);
        assert!(decode("turn_start", &row.to_string()).is_err());
    }
    assert!(decode("turn_read", r#"{"error":"turn_not_found"}"#).is_err());
}

impl Host {
    pub async fn shutdown(&self) {
        self.runtime.shutdown().await;
    }

    pub async fn scripted(tools: impl stonetread::Toolset) -> Result<Self> {
        let model = ScriptedProvider::new();
        let runtime = Runtime::builder()
            .store(MemoryStore::new())
            .model_provider(model.clone())
            .agent(
                Agent::builder("controller")
                    .model("scripted")
                    .toolset(tools)
                    .build()?,
            )
            .flush_interval(Duration::from_millis(1))
            .build()
            .await?;
        Ok(Self { runtime, model })
    }

    pub async fn call(&self, tool: &str, args: Value) -> Result<Value> {
        self.model.queue(Reply::call(format!("ade__{tool}"), args));
        self.model.queue(Reply::text("done"));
        let request = RunRequest::new(ThreadId::generate(), "controller")
            .message(Message::user("Run the scheduled ADE operation.").author("user:demo"));
        self.runtime.run(request).await?.wait().await?;
        let requests = self.model.requests();
        let text = requests
            .last()
            .and_then(|r| {
                r.messages().iter().find_map(|m| match m {
                    ChatMessage::Tool { content, .. } => Some(content),
                    _ => None,
                })
            })
            .ok_or("missing tool response")?;
        decode(tool, text)
    }

    pub async fn turn(&self, sid: &Value, key: &str, prompt: &str) -> Result<String> {
        let args = json!({"session_id":sid,"request_id":key,"prompt":prompt});
        let original = self.call("turn_start", args.clone()).await?;
        let replay = self.call("turn_start", args).await?;
        assert_eq!(original["turn_id"], replay["turn_id"]);
        let until = tokio::time::Instant::now() + Duration::from_secs(120);
        loop {
            let status = self
                .call(
                    "turn_read",
                    json!({"session_id":sid,"request_id":key,"view":"status","wait_ms":3000}),
                )
                .await?;
            assert_eq!(original["turn_id"], status["turn_id"]);
            match status["status"].as_str() {
                Some("succeeded") => break,
                Some("running" | "queued") if tokio::time::Instant::now() < until => {
                    tokio::time::sleep(Duration::from_millis(100)).await
                }
                _ => return Err("turn did not succeed".into()),
            }
        }
        let mut answer = String::new();
        let mut token = Value::Null;
        loop {
            let page = self
                .call(
                    "turn_read",
                    json!({"session_id":sid,"request_id":key,"view":"answer","page_token":token}),
                )
                .await?;
            answer.push_str(page["answer_chunk"].as_str().ok_or("no answer")?);
            if page["has_more"] == false {
                return Ok(answer);
            }
            token = page["next_page_token"].clone();
        }
    }
}

/// Scope model-selected actions to the two requests in the disposable trial.
pub fn demo_tools(
    port: u16,
    token: String,
    live: bool,
    peer: Option<String>,
) -> Result<McpToolset> {
    let mut allowed = vec![
        "workspace_capabilities",
        "session_open",
        "session_list",
        "turn_start",
        "turn_read",
        "session_close",
    ];
    if peer.is_some() {
        allowed.extend(["session_history", "workspace_events"]);
    }
    let tools = McpToolset::http("ade", format!("http://127.0.0.1:{port}/mcp"))
        .account("demo")
        .credentials(move |_| {
            let token = token.trim().to_owned();
            async move { Ok(Some(token)) }
        })
        .tools(allowed)
        // Only preauthorize a disposable workspace and these two request IDs.
        .gate(move |tool, args, _| {
            if live {
                let key = args["request_id"].as_str();
                let allowed = match tool.name() {
                    "session_open" => key == Some("trial"),
                    "turn_start" | "turn_read" | "session_close" => {
                        let isolated = peer.as_ref().is_none_or(|id| args["session_id"] != *id);
                        isolated
                            && (tool.name() != "turn_start"
                                || matches!(key, Some("fix" | "recall")))
                    }
                    "session_history" => peer.as_ref().is_some_and(|id| {
                        args["session_ids"]
                            .as_array()
                            .is_some_and(|ids| ids.len() == 2 && ids.iter().any(|v| v == id))
                            && args["include_answers"] != true
                    }),
                    "workspace_events" => peer.is_some() && args["from_start"] == true,
                    "session_list" | "workspace_capabilities" => true,
                    _ => false,
                };
                eprintln!("MCP {} allowed={allowed}", tool.name());
                if !allowed {
                    return PermissionDecision::deny("outside the disposable trial");
                }
            }
            PermissionDecision::Open
        })
        .idempotent(["workspace_capabilities", "session_list", "turn_read"])
        .build()?;
    Ok(tools)
}
