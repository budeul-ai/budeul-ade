//! Worker discovery and dispatch on both negotiated MCP revisions.
use super::*;

const CORE: [&str; 5] = [
    "workspace_capabilities",
    "session_open",
    "turn_start",
    "turn_read",
    "turn_cancel",
];

#[tokio::test]
async fn default_worker_tools_are_exact_and_cannot_close_sessions() {
    let mut expected = CORE;
    expected.sort_unstable();
    for managed in [true, false] {
        for legacy in [false, true] {
            let case = format!("managed={managed} legacy={legacy}");
            let h = if managed { Host::new() } else { Host::local() };
            let client = if managed {
                h.client(legacy).await
            } else {
                let token = access::issue(&h, "test-client", "worker", None);
                h.client_with_token(legacy, token).await
            };

            let tools = client.list_all_tools().await.unwrap();
            let mut names: Vec<&str> = tools.iter().map(|t| t.name.as_ref()).collect();
            names.sort_unstable();
            assert_eq!(names, expected, "{case}");

            let sid = open(&client, "once").await;
            let args = json!({"session_id": sid});
            rejected(&client, "session_close", args, "tool_disabled").await;
            let args = json!({"session_id": sid});
            rejected(&client, "session_settings", args, "tool_disabled").await;
            rejected(&client, "workspace_settings", json!({}), "tool_disabled").await;
            // A closed session keeps its ID on repeat opens, so check the status too.
            let after = call(&client, "session_open", json!({"request_id": "once"})).await;
            assert_eq!(after["session_id"], sid, "{case}");
            assert_eq!(after["status"], "open", "{case}");
        }
    }
}
