//! A deterministic StoneTread host. Submit only an explicit host request.
//! Recovery and collection use a separate, read-only toolset. Each invocation
//! can run in a new process and requires only a route and a worker credential.
use super::*;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::io::Read;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    assignment_id: String,
    session_id: Option<String>,
    session_request_id: Option<String>,
    request_id: String,
    prompt: Option<String>,
    target: Option<String>,
    #[serde(default)]
    read_only: bool,
}

pub(super) fn digest(text: &str) -> String {
    hex::encode(Sha256::digest(text.as_bytes()))
}

pub(super) async fn run(port: u16, path: &str, mode: &str) -> Result<()> {
    let token = human::private_input(path)?;
    let mut allowed = vec!["workspace_capabilities"];
    let mut reads = allowed.clone();
    match mode {
        "--submit" => allowed.extend(["session_open", "turn_start"]),
        "--check" => allowed.push("check_start"),
        "--collect" => {
            allowed.extend(["turn_read", "artifact_read"]);
            reads = allowed.clone();
        }
        "--status" => (),
        _ => return Err("unsupported host operation".into()),
    }
    let tools = McpToolset::http("ade", format!("http://127.0.0.1:{port}/mcp"))
        .account("headless-worker")
        .credentials(move |_| {
            let token = token.trim().to_owned();
            async move { Ok(Some(token)) }
        })
        .tools(allowed.clone())
        .gate(move |spec, _, _| {
            if allowed.contains(&spec.name()) {
                PermissionDecision::Open
            } else {
                PermissionDecision::deny("outside this host operation")
            }
        })
        .idempotent(reads)
        .build()?;
    let host = Host::scripted(tools).await?;
    let result = execute(&host, mode).await;
    host.runtime.shutdown().await;
    println!("{}", result?);
    Ok(())
}

async fn execute(host: &Host, mode: &str) -> Result<Value> {
    let caps = host
        .call("workspace_capabilities", json!({"status_only":true}))
        .await?;
    if mode == "--status" {
        return Ok(caps);
    }
    let mut input = Vec::new();
    std::io::stdin()
        .lock()
        .take(512 * 1024 + 1)
        .read_to_end(&mut input)?;
    if input.len() > 512 * 1024 {
        return Err("request too large".into());
    }
    let request: Request = serde_json::from_slice(&input)?;
    if caps["assignment_id"] != request.assignment_id || caps["caller"]["role"] != "worker" {
        return Err("assignment or worker role changed".into());
    }
    let mut result = match mode {
        "--submit" if request.target.is_none() => {
            let prompt = request.prompt.ok_or("missing prompt")?;
            let sid = match (request.session_id, request.session_request_id) {
                (Some(id), None) => id,
                (None, Some(key)) => {
                    let session = host.call("session_open", json!({"request_id":key})).await?;
                    session["session_id"]
                        .as_str()
                        .ok_or("missing session")?
                        .to_owned()
                }
                _ => return Err("use one session_id or session_request_id".into()),
            };
            // An explicit retry uses the original prompt and both original keys.
            // ADE returns the saved turn and never dispatches a duplicate.
            let mut args =
                json!({"session_id":sid,"request_id":request.request_id,"prompt":prompt});
            if request.read_only {
                args["options"] = json!({"read_only":true});
            }
            host.call("turn_start", args).await?
        }
        "--check"
            if !request.read_only
                && request.prompt.is_none()
                && request.session_request_id.is_none() =>
        {
            let target = request.target.ok_or("missing check target")?;
            if !caps["check_targets"]
                .as_array()
                .is_some_and(|targets| targets.iter().any(|id| id == &target))
            {
                return Err("check not offered by this assignment".into());
            }
            let sid = request.session_id.ok_or("missing session_id")?;
            host.call(
                "check_start",
                json!({"session_id":sid,"request_id":request.request_id,"target":target}),
            )
            .await?
        }
        "--collect"
            if request.target.is_none()
                && !request.read_only
                && request.prompt.is_none()
                && request.session_request_id.is_none() =>
        {
            collect(
                host,
                &request.session_id.ok_or("missing session_id")?,
                &request.request_id,
            )
            .await?
        }
        _ => return Err("invalid operation or arguments".into()),
    };
    result["assignment_id"] = caps["assignment_id"].clone();
    Ok(result)
}

async fn collect(host: &Host, sid: &str, key: &str) -> Result<Value> {
    let mut status = host
        .call(
            "turn_read",
            json!({
                "session_id":sid,"request_id":key,"view":"status","wait_ms":4000,"max_bytes":16000
            }),
        )
        .await?;
    if status["session_id"] != sid || status["request_id"] != key {
        return Err("turn identity changed".into());
    }
    let tid = status["turn_id"]
        .as_str()
        .ok_or("missing turn ID")?
        .to_owned();
    if !matches!(
        status["status"].as_str(),
        Some("succeeded" | "cancelled" | "failed" | "unknown")
    ) {
        return Ok(status);
    }
    let selector = json!({"session_id":sid,"turn_id":tid,"max_bytes":16000});
    if status["status"] == "succeeded" && status["check"].is_null() {
        let mut args = selector.clone();
        args["view"] = json!("answer");
        status["answer"] = Value::String(pages(host, "turn_read", args, "answer_chunk").await?);
    }
    let mut evidence = json!({});
    for item in status["artifacts"].as_array().ok_or("missing inventory")? {
        if item["readable"] != true {
            continue;
        }
        let kind = item["kind"].as_str().ok_or("missing artifact kind")?;
        let mut args = selector.clone();
        args["kind"] = item["kind"].clone();
        args["sha256"] = item["sha256"].clone();
        let text = pages(host, "artifact_read", args, "artifact_chunk").await?;
        if item["id"] != tid || item["sha256"] != digest(&text) {
            return Err("artifact identity or digest mismatch".into());
        }
        if kind == "turn_receipt" {
            verify_receipt(&status, &text)?;
        }
        evidence[kind] = Value::String(text);
    }
    status["evidence"] = evidence;
    Ok(status)
}

async fn pages(host: &Host, tool: &str, mut args: Value, field: &str) -> Result<String> {
    let mut text = String::new();
    loop {
        let row = host.call(tool, args.clone()).await?;
        if row["turn_id"] != args["turn_id"]
            || row["session_id"] != args["session_id"]
            || (tool == "artifact_read"
                && (row["kind"] != args["kind"] || row["sha256"] != args["sha256"]))
        {
            return Err("unexpected page identity".into());
        }
        let chunk = row[field].as_str().ok_or("missing page content")?;
        if text.len() + chunk.len() > 512 * 1024 || chunk.is_empty() {
            return Err("invalid or oversized page".into());
        }
        text.push_str(chunk);
        if row["has_more"] == false {
            if tool == "artifact_read" && row["total_bytes"] != text.len() {
                return Err("artifact length mismatch".into());
            }
            return Ok(text);
        }
        if row["has_more"] != true
            || !row["next_page_token"].is_string()
            || row["next_page_token"] == args["page_token"]
        {
            return Err("invalid continuation".into());
        }
        args["page_token"] = row["next_page_token"].clone();
    }
}

pub(super) fn verify_receipt(status: &Value, text: &str) -> Result<()> {
    let receipt: Value = serde_json::from_str(text)?;
    let inventory: Vec<_> = status["artifacts"]
        .as_array()
        .ok_or("missing references")?
        .iter()
        .filter(|item| item["kind"] != "turn_receipt")
        .map(|item| json!({"id":item["id"],"kind":item["kind"],"sha256":item["sha256"]}))
        .collect();
    if receipt["session_id"] != status["session_id"]
        || receipt["turn_id"] != status["turn_id"]
        || receipt["status"] != status["status"]
        || receipt["artifacts"] != Value::Array(inventory)
        || receipt["answer_sha256"] != json!(status["answer"].as_str().map(digest))
    {
        return Err("receipt does not match the turn".into());
    }
    Ok(())
}

#[test]
fn receipts_bind_the_verified_answer_and_inventory_to_this_turn() {
    let status = json!({"session_id":"s","turn_id":"t","status":"succeeded","answer":"완료\n",
        "artifacts":[{"id":"t","kind":"patch","sha256":digest("patch"),"readable":true}]});
    let receipt = json!({"session_id":"s","turn_id":"t","status":"succeeded","answer_sha256":digest("완료\n"),
        "artifacts":[{"id":"t","kind":"patch","sha256":digest("patch")}]});
    verify_receipt(&status, &receipt.to_string()).unwrap();
    for field in [
        "turn_id",
        "session_id",
        "answer_sha256",
        "artifacts",
        "status",
    ] {
        let mut damaged = receipt.clone();
        damaged[field] = Value::Null;
        assert!(verify_receipt(&status, &damaged.to_string()).is_err());
    }
}
