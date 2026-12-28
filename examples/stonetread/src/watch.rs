//! The native MCP client owns subscription ACKs and cancellation. StoneTread
//! handles scoped, resumable workspace_events reads using its real McpToolset.
//! Each workspace has a separate agent runtime, credential and cursor.
use super::*;
use rmcp::{
    ClientLifecycleMode, ClientServiceExt,
    model::{ClientConfig, ProtocolVersion, ServerNotification, SubscriptionFilter},
    transport::{
        StreamableHttpClientTransport, streamable_http_client::StreamableHttpClientTransportConfig,
    },
};
use serde::Deserialize;
use std::io::{self, Write};

const SIGNALS: [&str; 2] = ["ade://workspace/events", "ade://workspace/approvals"];

/// Keep the MCP client alive for exactly the lifetime of its subscription.
/// Drop the stream first so rmcp can unregister the request.
pub(super) struct Feed {
    pub(super) stream: rmcp::service::Subscription,
    _client: rmcp::service::RunningService<rmcp::RoleClient, ClientConfig>,
}

pub(super) async fn listen(
    port: u16,
    token: &str,
    signals: &[&str],
) -> std::result::Result<Feed, Box<dyn std::error::Error + Send + Sync>> {
    let transport = StreamableHttpClientTransport::with_client(
        reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .build()?,
        StreamableHttpClientTransportConfig::with_uri(format!("http://127.0.0.1:{port}/mcp"))
            .auth_header(token.to_owned()),
    );
    let client = tokio::time::timeout(
        Duration::from_secs(10),
        ClientConfig::default().serve_with_lifecycle(
            transport,
            ClientLifecycleMode::Discover {
                preferred_versions: vec![ProtocolVersion::V_2026_07_28],
            },
        ),
    )
    .await??;
    let feed = tokio::time::timeout(
        Duration::from_secs(10),
        client.listen(
            SubscriptionFilter::builder()
                .resource_subscriptions(signals.iter().copied())
                .build(),
        ),
    )
    .await??;
    let accepted = feed
        .acknowledged()
        .resource_subscriptions
        .as_deref()
        .unwrap_or_default();
    if !signals.iter().all(|s| accepted.iter().any(|v| v == s)) {
        return Err("ADE workspace subscriptions unavailable".into());
    }
    Ok(Feed {
        stream: feed,
        _client: client,
    })
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Source {
    name: String,
    token_file: String,
    endpoint_file: String,
    cursor: Option<String>,
}

fn emit(name: &str, kind: &str, page: &Value) -> Result<()> {
    let mut out = io::stdout().lock();
    writeln!(
        out,
        "{}",
        json!({"workspace":name,"event":kind,"page":page})
    )?;
    out.flush()?;
    Ok(())
}

impl Source {
    fn endpoint(&self) -> Result<(u16, std::time::SystemTime)> {
        let input = human::private_input(&self.endpoint_file)?;
        let port: u16 = input
            .trim()
            .strip_prefix("http://127.0.0.1:")
            .and_then(|s| s.strip_suffix("/mcp"))
            .ok_or("expected local ADE endpoint")?
            .parse()?;
        if port == 0 {
            return Err("no endpoint".into());
        }
        Ok((port, fs::metadata(&self.endpoint_file)?.modified()?))
    }

    async fn stream(&mut self, port: u16, token: &str) -> Result<()> {
        let mut feed = listen(port, token, &SIGNALS)
            .await
            .map_err(|_| "ADE workspace subscriptions unavailable")?;
        let mut previous = None;
        let mut first = true;
        loop {
            // Limit the transcript retained by the example's in-memory provider.
            let host = observe::reader(port, token.to_owned(), "workspace_events").await?;
            let mut pages = 0;
            loop {
                // Start with a checkpoint after ACK. Resume from the last page
                // on reconnect, including every change during disconnection.
                let page = host
                    .call(
                        "workspace_events",
                        json!({"cursor":self.cursor,"max_bytes":16000}),
                    )
                    .await?;
                let cursor = page["next_cursor"].as_str().ok_or("no cursor")?.to_owned();
                let count = page["pending_approvals"]
                    .as_u64()
                    .ok_or("missing pending count")?;
                if first || self.cursor.as_ref() != Some(&cursor) || previous != Some(count) {
                    emit(
                        &self.name,
                        if first { "connected" } else { "activity" },
                        &page,
                    )?;
                    previous = Some(count);
                    self.cursor = Some(cursor);
                    first = false;
                }
                if page["has_more"] != true {
                    match feed.stream.next().await? {
                        Some(ServerNotification::ResourceUpdatedNotification(frame))
                            if SIGNALS.contains(&frame.params.uri.as_str()) => {}
                        _ => {
                            host.runtime.shutdown().await;
                            return Ok(());
                        }
                    }
                }
                pages += 1;
                if pages == 32 {
                    break;
                }
            }
            host.runtime.shutdown().await;
        }
    }

    async fn watch(mut self, token: String) -> Result<()> {
        let mut endpoint = self.endpoint()?;
        loop {
            let result = self.stream(endpoint.0, &token).await;
            let state = if result
                .as_ref()
                .is_err_and(|e| e.to_string() == "invalid_cursor")
            {
                "reset_required"
            } else {
                "disconnected"
            };
            emit(&self.name, state, &json!({"next_cursor":self.cursor}))?;
            if state == "reset_required" {
                return Err("the host must select the current assignment".into());
            }
            // Retry only after the trusted operator replaces the endpoint.
            // No replay of instructions or silent credential changes.
            let mut replaced = None;
            for _ in 0..60 {
                tokio::time::sleep(Duration::from_millis(500)).await;
                if let Ok(next) = self.endpoint()
                    && next != endpoint
                {
                    replaced = Some(next);
                    break;
                }
            }
            endpoint = replaced.ok_or("connection ended, reconnect with the saved cursor")?;
        }
    }
}

pub async fn run(path: String) -> Result<()> {
    let sources: Vec<Source> = serde_json::from_str(&human::private_input(&path)?)?;
    if !(1..=16).contains(&sources.len()) {
        return Err("select 1 to 16 workspaces".into());
    }
    let mut names = std::collections::BTreeSet::new();
    let mut watches = Vec::new();
    for source in sources {
        if source.name.trim().is_empty()
            || source.name.len() > 80
            || !names.insert(source.name.clone())
        {
            return Err("supply distinct workspace names".into());
        }
        source.endpoint()?;
        let token = human::private_input(&source.token_file)?;
        watches.push(source.watch(token.trim().to_owned()));
    }
    let results = futures_util::future::join_all(watches).await;
    if results.iter().any(|result| result.is_err()) {
        return Err("one or more workspace monitors stopped".into());
    }
    Ok(())
}
