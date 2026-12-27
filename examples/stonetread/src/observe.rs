//! Run a read-only operation through StoneTread without passing credentials
//! to a model. Restrict this runtime to one explicitly selected ADE tool.
use super::*;

pub(super) async fn reader(port: u16, token: String, tool: &'static str) -> Result<Host> {
    let tools = McpToolset::http("ade", format!("http://127.0.0.1:{port}/mcp"))
        .account("reader")
        .credentials(move |_| {
            let token = token.trim().to_owned();
            async move { Ok(Some(token)) }
        })
        .tools([tool])
        .gate(move |spec, _, _| {
            if spec.name() == tool {
                PermissionDecision::Open
            } else {
                PermissionDecision::deny("read only")
            }
        })
        .idempotent([tool])
        .build()?;
    Host::scripted(tools).await
}

pub async fn history(port: u16, token: String) -> Result<()> {
    let ids: Vec<String> = env::args().skip(2).collect();
    let host = reader(port, token, "session_history").await?;
    let request = json!({"session_ids":ids,"max_bytes":16000,
        "include_answers":env::var("ADE_INCLUDE_ANSWERS").as_deref()==Ok("1"),
        "cursor":env::var("ADE_HISTORY_CURSOR").ok()});
    let result = host.call("session_history", request).await;
    host.runtime.shutdown().await;
    println!("{}", result?);
    Ok(())
}
