//! A second StoneTread runtime, separate credential and narrow gate.
//! Only use on the disposable, single-session retry.json trial.
use super::*;

pub async fn run(port: u16, token: String) -> Result<()> {
    let model = ScriptedProvider::new();
    let tools = McpToolset::http("ade", format!("http://127.0.0.1:{port}/mcp"))
        .account("reviewer")
        .credentials(move |_| {
            let token = token.trim().to_owned();
            async move { Ok(Some(token)) }
        })
        .tools(["session_list", "turn_read", "approval_respond"])
        .gate(|_, _, _| PermissionDecision::Open)
        .idempotent(["session_list", "turn_read"])
        .build()?;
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
    let host = Host { runtime, model };
    let mut count = 0;
    let mut target = None;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(260);
    loop {
        if tokio::time::Instant::now() > deadline {
            return Err("review timed out".into());
        }
        tokio::time::sleep(Duration::from_millis(400)).await;
        if target.is_none() {
            let list = host.call("session_list", json!({})).await?;
            let sessions = list["sessions"].as_array().ok_or("invalid session list")?;
            if sessions.len() > 1 {
                return Err("unexpected sessions".into());
            }
            if sessions.is_empty() || sessions[0]["latest_turn"].is_null() {
                continue;
            }
            target = Some(sessions[0]["session_id"].clone());
        }
        let sid = target.as_ref().unwrap();
        let status = host
            .call(
                "turn_read",
                json!({"session_id":sid,"request_id":"fix","view":"status","wait_ms":3000}),
            )
            .await?;
        if status["status"] == "succeeded" && count > 0 {
            break;
        }
        if !matches!(status["status"].as_str(), Some("queued" | "running")) {
            return Err("unexpected review outcome".into());
        }
        let approval = &status["approval"];
        if !approval.is_object() {
            continue;
        }
        // This disposable test preauthorizes exactly this target and operation.
        let allow = approval["target"] == "retry.json"
            && approval["tool"] == "Edit"
            && count < 3
            && status["execution"]["options"]["permission_mode"] == "manual";
        let decision = if allow { "allow" } else { "deny" };
        let response = host
            .call(
                "approval_respond",
                json!({"session_id":sid,"turn_id":status["turn_id"],
            "approval_id":approval["approval_id"],"decision":decision}),
            )
            .await?;
        if !allow || response["decision"] != "allow" {
            return Err("operation outside the disposable review scope".into());
        }
        count += 1;
        eprintln!("StoneTread reviewer approved Edit on disposable retry.json once");
    }
    host.runtime.shutdown().await;
    eprintln!("Verified {count} independent review decisions");
    Ok(())
}
