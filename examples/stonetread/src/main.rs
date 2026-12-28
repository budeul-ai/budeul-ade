//! A StoneTread host for a disposable ADE assignment.
#[cfg(feature = "terra")]
mod terra;
use ade_stonetread::{Host, Result, demo_tools, headless, human, observe, pending, review, watch};
use serde_json::json;
use std::{env, fs};

#[tokio::main]
async fn main() -> Result<()> {
    if env::args().any(|arg| matches!(arg.as_str(), "--claude-planner" | "--repository")) {
        return Err(
            "Claude CLI planning is development-only. Use the ade-stonetread-dev example".into(),
        );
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
    let tools = demo_tools(port, token, use_terra, None)?;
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
    host.shutdown().await;
    println!("StoneTread verified session discovery, replay, two-turn recall and closure.");
    Ok(())
}
