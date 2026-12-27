//! One local human review per invocation. The trusted host owns stdin and the
//! reviewer credential. Never expose either to the planning model. After a
//! disconnect, ADE's pending record is the authority for a fresh interruption.
use super::*;
use serde::Deserialize;
use std::{
    io::{self, BufRead, IsTerminal, Read, Write},
    os::unix::fs::MetadataExt,
    sync::{Arc, OnceLock},
    time::{SystemTime, UNIX_EPOCH},
};
use stonetread::Ask;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Decision {
    review_id: String,
    decision: String,
}

fn read_line() -> io::Result<String> {
    let mut text = String::new();
    io::stdin().lock().take(32769).read_line(&mut text)?;
    if text.len() > 32768 || !text.ends_with('\n') {
        return Err(io::Error::other("no complete reviewer response"));
    }
    Ok(text)
}

fn print_json(value: &Value) -> Result<()> {
    let mut out = io::stdout().lock();
    writeln!(out, "{value}")?;
    out.flush()?;
    Ok(())
}

fn ids(item: &Value) -> Value {
    json!({"session_id":item["session_id"],"turn_id":item["turn_id"],"approval_id":item["approval_id"]})
}

fn remaining(review: &Value) -> Result<Duration> {
    let expiry = review["expires_at"]
        .as_u64()
        .ok_or("missing approval deadline")?;
    let ttl =
        Duration::from_secs(expiry).saturating_sub(SystemTime::now().duration_since(UNIX_EPOCH)?);
    if ttl.is_zero() {
        return Err("approval_expired".into());
    }
    Ok(ttl)
}

async fn status(host: &Host, item: &Value) -> Result<Value> {
    let mut key = ids(item);
    key["status_only"] = json!(true);
    let result = host.call("approval_read", key).await?;
    if !item["review_id"].is_string()
        || result["review_id"] != item["review_id"]
        || result["approval_id"] != item["approval_id"]
    {
        return Err("review_mismatch".into());
    }
    Ok(result)
}

async fn ask_user(review: &Value) -> Result<bool> {
    let interactive = io::stdin().is_terminal();
    if interactive {
        eprintln!(
            "Review {} on {} for turn {}",
            review["tool"], review["target"], review["turn_id"]
        );
        if let Some(diff) = review["diff"].as_str() {
            // Treat all proposed text as untrusted terminal content.
            for line in diff.lines() {
                eprintln!("  {}", line.escape_debug());
            }
        } else {
            eprintln!("Preview unavailable. Only deny is supported.");
        }
        eprintln!("Type allow or deny, then press Return. Ctrl-D leaves it pending.");
    }
    // A detached stdin reader avoids keeping the async runtime alive when the
    // ADE decision expires while the terminal or parent application is idle.
    let (send, recv) = tokio::sync::oneshot::channel();
    std::thread::spawn(move || {
        let _ = send.send(read_line());
    });
    let line = tokio::time::timeout(remaining(review)?, recv)
        .await
        .map_err(|_| "approval_expired")???;
    let decision = if interactive {
        line.trim().to_owned()
    } else {
        let answer: Decision = serde_json::from_str(&line)?;
        if review["review_id"] != answer.review_id {
            return Err("review_mismatch".into());
        }
        answer.decision
    };
    match decision.as_str() {
        "allow" if review["can_allow"] == true => Ok(true),
        "allow" => Err("a current, complete preview is required".into()),
        "deny" => Ok(false),
        _ => Err("expected allow or deny".into()),
    }
}

struct Policy {
    proposed: OnceLock<(Value, Duration)>,
    rejected: OnceLock<Value>,
}

impl Policy {
    fn gate(&self, name: &str, args: &Value) -> PermissionDecision {
        match name {
            "approval_read" | "approval_list" => return PermissionDecision::Open,
            "approval_respond" => {
                if let Some((expected, ttl)) = self.proposed.get()
                    && args == expected
                {
                    return PermissionDecision::Approval(
                        Ask::new("Allow this exact ADE edit once?").expires_in(*ttl),
                    );
                }
                if self.rejected.get() == Some(args) {
                    return PermissionDecision::Open;
                }
            }
            _ => (),
        }
        PermissionDecision::deny("outside the current review")
    }
}

pub(super) fn private_input(path: &str) -> Result<String> {
    let meta = fs::symlink_metadata(path)?;
    if !meta.is_file() || meta.mode() & 0o077 != 0 || meta.nlink() != 1 || meta.len() > 32768 {
        return Err("use a private input file".into());
    }
    Ok(fs::read_to_string(path)?)
}

pub async fn run(port: u16, path: &str, status_only: bool) -> Result<()> {
    let token = private_input(path)?;
    let policy = Arc::new(Policy {
        proposed: OnceLock::new(),
        rejected: OnceLock::new(),
    });
    let gate = policy.clone();
    let owner = Author::user("local-reviewer");
    let tools = McpToolset::http("ade", format!("http://127.0.0.1:{port}/mcp"))
        .account("operator-review")
        .account_owner(owner.clone())
        .credentials(move |_| {
            let token = token.trim().to_owned();
            async move { Ok(Some(token)) }
        })
        .tools(["approval_list", "approval_read", "approval_respond"])
        .gate(move |tool, args, _| gate.gate(tool.name(), args))
        .idempotent(["approval_list", "approval_read"])
        .build()?;
    let host = Host::scripted(tools).await?;
    let result = if status_only {
        let item = serde_json::from_str(&read_line()?)?;
        status(&host, &item).await
    } else {
        review(&host, &policy, &owner).await
    };
    host.runtime.shutdown().await;
    print_json(&result?)
}

async fn review(host: &Host, policy: &Policy, owner: &Author) -> Result<Value> {
    let list = host.call("approval_list", json!({"wait_ms":5000})).await?;
    if list["can_review"] != true {
        return Err("reviewer authority required".into());
    }
    if list["count"] == 0 {
        return Ok(json!({"event":"idle"}));
    }
    let item = list["pending"]
        .as_array()
        .ok_or("invalid pending list")?
        .iter()
        .find(|item| env::var("ADE_REVIEW_TURN").map_or(true, |tid| item["turn_id"] == tid))
        .ok_or("expected turn is no longer waiting")?;
    let mut view = host.call("approval_read", ids(item)).await?;
    if view["state"] != "pending"
        || !view["review_id"].is_string()
        || ["approval_id", "target", "tool", "expires_at"]
            .iter()
            .any(|key| view[*key] != item[*key])
    {
        return Err("review_mismatch".into());
    }
    view["turn_id"] = item["turn_id"].clone();
    view["session_id"] = item["session_id"].clone();
    view["can_allow"] =
        json!(view["preview"] == "available" && view["diff"].is_string() && view["stale"] == false);
    let mut args = ids(item);
    args["decision"] = json!("allow");
    args["review_id"] = view["review_id"].clone();
    policy
        .proposed
        .set((args.clone(), remaining(&view)?))
        .map_err(|_| "already submitted")?;

    // Use a deterministic provider only to stage the exact proposed call.
    // StoneTread must interrupt before the MCP transport can send it.
    let thread = ThreadId::generate();
    host.model
        .queue(Reply::call("ade__approval_respond", args.clone()));
    let interrupted = host
        .runtime
        .run(
            RunRequest::new(&thread, "controller")
                .message(Message::user("Review the pending ADE change.").author("user:worker")),
        )
        .await?
        .wait()
        .await?;
    let Outcome::Interrupted(questions) = interrupted.outcome else {
        return Err("missing user approval gate".into());
    };
    let [question] = questions.as_slice() else {
        return Err("ambiguous approval".into());
    };
    if question.kind != QuestionKind::Approval
        || question.toolset.as_deref() != Some("ade")
        || question.remember.is_some()
    {
        return Err("unexpected approval scope".into());
    }
    view["event"] = json!("approval_required");
    print_json(&view)?;
    let allow = ask_user(&view).await?;
    // Only the trusted interactive adapter can act as the account owner.
    let answer = if allow {
        Answer::approve(&question.id)
    } else {
        Answer::reject(&question.id)
    };
    host.model.queue(Reply::text("done"));
    let completed = host
        .runtime
        .answer(&thread, [answer], owner)
        .await?
        .wait()
        .await?;
    if !matches!(completed.outcome, Outcome::Succeeded) {
        return Err("check the decision with --review-status".into());
    }
    if !allow {
        // Rejecting the tool blocks the allow RPC. Send a separate explicit
        // denial so Claude can stop waiting. It cannot authorize an edit.
        args["decision"] = json!("deny");
        policy
            .rejected
            .set(args.clone())
            .map_err(|_| "already rejected")?;
        host.call("approval_respond", args.clone()).await?;
    }
    let result = status(host, &view).await?;
    if result["state"] != args["decision"] {
        return Err("decision did not commit, check --review-status".into());
    }
    Ok(result)
}
