//! A second StoneTread runtime, separate credential and narrow gate.
//! Only use on the disposable, single-session retry.json trial.
use super::*;

pub async fn run(port: u16, token: String) -> Result<()> {
    let original = env::var("ADE_TRIAL_ORIGINAL")?.parse::<u64>()?;
    let marker = env::var("ADE_TRIAL_MARKER")?;
    if !(10000..100000).contains(&original) || marker.is_empty() {
        return Err("missing disposable review policy".into());
    }
    let mut document = json!({"attempts":1, "timeoutMs":original, "marker":marker});
    let tools = McpToolset::http("ade", format!("http://127.0.0.1:{port}/mcp"))
        .account("reviewer")
        .credentials(move |_| {
            let token = token.trim().to_owned();
            async move { Ok(Some(token)) }
        })
        .tools([
            "session_list",
            "turn_read",
            "approval_list",
            "approval_read",
            "approval_respond",
        ])
        .gate(|_, _, _| PermissionDecision::Open)
        .idempotent([
            "session_list",
            "turn_read",
            "approval_list",
            "approval_read",
        ])
        .build()?;
    let host = Host::scripted(tools).await?;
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
        if status["status"] == "succeeded"
            && count > 0
            && document == json!({"attempts":3,"timeoutMs":2500,"marker":marker})
        {
            break;
        }
        if !matches!(status["status"].as_str(), Some("queued" | "running")) {
            return Err("unexpected review outcome".into());
        }
        let approval = &status["approval"];
        if !approval.is_object() {
            continue;
        }
        let pending = host.call("approval_list", json!({})).await?;
        let item = &pending["pending"][0];
        if pending["count"] != 1
            || pending["can_review"] != true
            || item["session_id"] != *sid
            || item["turn_id"] != status["turn_id"]
            || item["approval_id"] != approval["approval_id"]
        {
            return Err("pending decision does not belong to this trial".into());
        }
        let mut request = json!({"session_id":sid, "turn_id":status["turn_id"],
            "approval_id":approval["approval_id"]});
        let review = host.call("approval_read", request.clone()).await?;
        let next = approved_change(&document, &review);
        let allow = next.is_some()
            && review["approval_id"] == approval["approval_id"]
            && count < 2
            && status["execution"]["options"]["permission_mode"] == "manual";
        if !review["review_id"].is_string() {
            return Err("missing immutable review identifier".into());
        }
        request["review_id"] = review["review_id"].clone();
        request["decision"] = json!(if allow { "allow" } else { "deny" });
        let response = host.call("approval_respond", request.clone()).await?;
        if !allow || response["decision"] != "allow" {
            return Err("operation outside the disposable review scope".into());
        }
        if host.call("approval_respond", request).await? != response {
            return Err("decision replay mismatch".into());
        }
        document = next.ok_or("missing proposed change")?;
        count += 1;
        eprintln!(
            "StoneTread reviewer checked approval_list, approval_read, exact retry.json diff and decision replay"
        );
    }
    host.runtime.shutdown().await;
    eprintln!("Verified {count} independent review decisions");
    Ok(())
}

/// Only a single replacement of our one-line, newline-terminated JSON document
/// is eligible. Each accepted Edit must move one or both fields toward the goal.
/// Keep the marker and all other fields unchanged. Unknown diff shapes fail closed.
fn approved_change(before: &Value, review: &Value) -> Option<Value> {
    if review["preview"] != "available"
        || review["stale"] != false
        || review["tool"] != "Edit"
        || review["target"] != "retry.json"
    {
        return None;
    }
    let mut lines = review["diff"].as_str()?.lines();
    if lines.next()? != "--- a/retry.json"
        || lines.next()? != "+++ b/retry.json"
        || lines.next()? != "@@ -1 +1 @@"
    {
        return None;
    }
    let old: Value = serde_json::from_str(lines.next()?.strip_prefix('-')?).ok()?;
    let new: Value = serde_json::from_str(lines.next()?.strip_prefix('+')?).ok()?;
    if lines.next().is_some() || &old != before || old == new {
        return None;
    }
    let mut expected = old.clone();
    for (key, goal) in [("attempts", 3), ("timeoutMs", 2500)] {
        if new[key] == goal {
            expected[key] = json!(goal);
        }
    }
    (expected == new).then_some(new)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn changes_are_bound_to_the_exact_previous_document_and_target() {
        let old = json!({"marker":"known","attempts":1,"timeoutMs":56001});
        let mut first = old.clone();
        first["attempts"] = json!(3);
        let mut done = first.clone();
        done["timeoutMs"] = json!(2500);
        let patch = |from: &Value, to: &Value| {
            json!({
                "tool":"Edit", "target":"retry.json", "preview":"available", "stale":false,
                "diff":format!("--- a/retry.json\n+++ b/retry.json\n@@ -1 +1 @@\n-{from}\n+{to}\n")
            })
        };
        assert_eq!(
            approved_change(&old, &patch(&old, &first)),
            Some(first.clone())
        );
        assert_eq!(
            approved_change(&first, &patch(&first, &done)),
            Some(done.clone())
        );
        assert_eq!(
            approved_change(&old, &patch(&old, &done)),
            Some(done.clone())
        );
        assert!(approved_change(&old, &patch(&first, &done)).is_none());
        assert!(approved_change(&first, &patch(&first, &old)).is_none());
        assert!(approved_change(&old, &patch(&old, &old)).is_none());
        for (key, value) in [
            ("marker", json!("changed")),
            ("extra", json!(true)),
            ("timeoutMs", json!(999)),
        ] {
            let mut bad = done.clone();
            bad[key] = value;
            assert!(approved_change(&old, &patch(&old, &bad)).is_none());
        }
        for (key, value) in [
            ("target", json!("other")),
            ("tool", json!("Write")),
            ("stale", json!(true)),
            ("preview", json!("withheld")),
            ("diff", json!("")),
        ] {
            let mut bad = patch(&old, &done);
            bad[key] = value;
            assert!(approved_change(&old, &bad).is_none());
        }
        let mut second = patch(&old, &done);
        second["diff"] = json!(format!("{}+extra\n", second["diff"].as_str().unwrap()));
        assert!(approved_change(&old, &second).is_none());
    }
}
