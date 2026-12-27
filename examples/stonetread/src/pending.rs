//! Recovery trial for a new worker client after listener replacement.
//! No start or reviewer tools. Only the pinned synthetic turn may be cancelled.
use super::*;

pub async fn run(port: u16, token: String, cancel: bool) -> Result<()> {
    let turn = env::var("ADE_TRIAL_TURN")?;
    let expected = turn.clone();
    let tools = McpToolset::http("ade", format!("http://127.0.0.1:{port}/mcp"))
        .account("replacement")
        .credentials(move |_| {
            let token = token.trim().to_owned();
            async move { Ok(Some(token)) }
        })
        .tools(["approval_list", "turn_read", "turn_cancel"])
        .gate(move |tool, args, _| match tool.name() {
            "approval_list" => PermissionDecision::Open,
            "turn_read" if args["turn_id"] == expected => PermissionDecision::Open,
            "turn_cancel" if cancel && args["turn_id"] == expected => PermissionDecision::Open,
            _ => PermissionDecision::deny("outside the disposable trial"),
        })
        .idempotent(["approval_list", "turn_read"])
        .build()?;
    let host = Host::scripted(tools).await?;
    let list = host.call("approval_list", json!({})).await?;
    let item = &list["pending"][0];
    if list["count"] != 1
        || list["can_review"] != false
        || item["turn_id"] != turn
        || item["tool"] != "Write"
        || item["target"] != "trial.txt"
    {
        return Err("expected one pending test turn".into());
    }
    let target = json!({"session_id":item["session_id"],"turn_id":turn});
    let mut status = target.clone();
    status["view"] = json!("status");
    let before = host.call("turn_read", status.clone()).await?;
    if before["phase"] != "waiting_for_approval"
        || before["approval"]["approval_id"] != item["approval_id"]
    {
        return Err("pending request changed".into());
    }
    if cancel {
        host.call("turn_cancel", target).await?;
    }
    let deadline = tokio::time::Instant::now() + Duration::from_secs(35);
    status["wait_ms"] = json!(2000);
    loop {
        if tokio::time::Instant::now() >= deadline {
            return Err("missing final status".into());
        }
        let row = host.call("turn_read", status.clone()).await?;
        match row["status"].as_str() {
            Some("running" | "cancelling") => tokio::time::sleep(Duration::from_millis(300)).await,
            Some("cancelled") if cancel && row["error"] == "cancelled" => break,
            Some("failed") if !cancel && row["error"] == "approval_expired" => break,
            _ => return Err("unexpected terminal outcome".into()),
        }
    }
    if host.call("approval_list", json!({})).await?["count"] != 0 {
        return Err("approval still pending after termination".into());
    }
    host.runtime.shutdown().await;
    println!(
        "PASS StoneTread rediscovered the waiting turn and verified {}",
        if cancel { "cancellation" } else { "expiry" }
    );
    Ok(())
}
