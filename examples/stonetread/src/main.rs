//! A StoneTread host. Run only against a disposable ADE assignment.
//! The controller is scripted by default. Terra is opt-in and has a bounded scope.
mod headless;
mod human;
mod observe;
mod pending;
#[cfg(feature = "claude-planner")]
mod planner;
#[cfg(feature = "claude-planner")]
mod repository;
mod review;
#[cfg(feature = "terra")]
mod terra;
mod watch;
use serde_json::{Value, json};
use std::{env, fs, time::Duration};
use stonetread::{
    mcp::McpToolset,
    model::ChatMessage,
    prelude::*,
    testing::{Reply, ScriptedProvider},
};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

struct Host {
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
    async fn scripted(tools: impl stonetread::Toolset) -> Result<Self> {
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

    async fn call(&self, tool: &str, args: Value) -> Result<Value> {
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

    async fn turn(&self, sid: &Value, key: &str, prompt: &str) -> Result<String> {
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

#[tokio::main]
async fn main() -> Result<()> {
    let use_claude = env::args().any(|arg| arg == "--claude-planner");
    #[cfg(not(feature = "claude-planner"))]
    if use_claude {
        return Err("rebuild with --features claude-planner".into());
    }
    let use_terra =
        env::args().any(|arg| matches!(arg.as_str(), "--terra" | "--responses-fixture"));
    #[cfg(not(feature = "terra"))]
    if use_terra {
        return Err("rebuild with --features terra".into());
    }
    if env::args().nth(1).as_deref() == Some("--watch") {
        return watch::run(
            env::args()
                .nth(2)
                .ok_or("supply a private workspace list")?,
        )
        .await;
    }
    let port: u16 = env::var("ADE_PORT")?.parse()?;
    let token_file = env::var("ADE_TOKEN_FILE")?;
    if env::args().nth(1).as_deref() == Some("--repository") {
        #[cfg(feature = "claude-planner")]
        return repository::run(port, &token_file).await;
        #[cfg(not(feature = "claude-planner"))]
        return Err("rebuild with --features claude-planner".into());
    }
    if let Some(mode @ ("--status" | "--submit" | "--collect" | "--check")) =
        env::args().nth(1).as_deref()
    {
        return headless::run(port, &token_file, mode).await;
    }
    if let Some(mode @ ("--review" | "--review-status")) = env::args().nth(1).as_deref() {
        return human::run(port, &token_file, mode == "--review-status").await;
    }
    let token = fs::read_to_string(token_file)?;
    if env::args().nth(1).as_deref() == Some("--history") {
        return observe::history(port, token).await;
    }
    if env::args().any(|arg| arg == "--review-only") {
        return review::run(port, token).await;
    }
    if let Some(mode @ ("--cancel-pending" | "--expire-pending")) = env::args().nth(1).as_deref() {
        return pending::run(port, token, mode == "--cancel-pending").await;
    }
    let peer = env::var("ADE_TEST_PEER").ok().filter(|_| use_claude);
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
            if use_terra || use_claude {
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
    #[cfg(feature = "claude-planner")]
    if use_claude {
        return planner::run(tools).await;
    }
    #[cfg(feature = "terra")]
    if use_terra {
        return terra::run(tools).await;
    }
    let host = Host::scripted(tools).await?;
    let caps = host.call("workspace_capabilities", json!({})).await?;
    assert_eq!(caps["access"], "read");
    let session = host
        .call(
            "session_open",
            json!({"request_id":"demo-session","label":"StoneTread session recall"}),
        )
        .await?;
    let sid = &session["session_id"];
    let first =
        "Remember the marker cobalt-7294 for this conversation. Reply only ACK. Do not use tools.";
    let second =
        "What marker did I ask you to remember? Reply only with the marker. Do not use tools.";
    let live = env::args().nth(1).as_deref() == Some("--live");
    let a = host.turn(sid, "one", first).await?;
    let list = host.call("session_list", json!({})).await?;
    assert_eq!(list["sessions"][0]["session_id"], *sid);
    let b = host.turn(sid, "two", second).await?;
    if live {
        assert!(a.trim() == "ACK" && b.trim() == "cobalt-7294");
    } else {
        assert!(a == first && b == format!("{first} -> {second}"));
    }
    let close = host
        .call("session_close", json!({"session_id":sid}))
        .await?;
    assert_eq!(close["status"], "closed");
    host.runtime.shutdown().await;
    println!("StoneTread verified session discovery, replay, two-turn recall and closure.");
    Ok(())
}
