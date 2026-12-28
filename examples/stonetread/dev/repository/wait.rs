//! Wait for a status change inside a single model-selected
//! observation. No start, edit, check or approval is ever retried here.
use super::*;
use futures_util::future::BoxFuture;
use std::time::Instant;
use stonetread::{
    Toolset, ToolsetCall, ToolsetCallError, ToolsetListing, ToolsetOutput, ToolsetTool,
};

pub(super) const SIGNAL: &str = "ade://workspace/turn-status";

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) enum Mode {
    #[default]
    Auto,
    Events,
    Poll,
}

impl Mode {
    pub(super) fn configured() -> Result<Self> {
        Self::parse(std::env::var_os("ADE_OBSERVATION").as_deref())
    }

    fn parse(value: Option<&std::ffi::OsStr>) -> Result<Self> {
        match value
            .unwrap_or_else(|| std::ffi::OsStr::new("auto"))
            .to_str()
        {
            Some("auto") => Ok(Self::Auto),
            Some("events") => Ok(Self::Events),
            Some("poll") => Ok(Self::Poll),
            _ => Err("use ADE_OBSERVATION=auto, events or poll".into()),
        }
    }
}

#[test]
fn only_an_unset_or_explicit_auto_setting_selects_automatic_observation() {
    use std::os::unix::ffi::OsStrExt;
    assert_eq!(Mode::parse(None).unwrap(), Mode::Auto);
    for (setting, expected) in [
        ("auto", Mode::Auto),
        ("events", Mode::Events),
        ("poll", Mode::Poll),
    ] {
        assert_eq!(Mode::parse(Some(setting.as_ref())).unwrap(), expected);
    }
    for invalid in ["", "Events", "events ", "subscribe"] {
        assert!(Mode::parse(Some(invalid.as_ref())).is_err());
    }
    assert!(Mode::parse(Some(std::ffi::OsStr::from_bytes(&[0xff]))).is_err());
}

#[derive(Default)]
struct Counts {
    reads: u32,
    notifications: u32,
    probes: u32,
    connections: u32,
    fallback: bool,
    active: bool,
}

type Reply = std::result::Result<ToolsetOutput, ToolsetCallError>;

// The only operation eligible for a transport retry is the pinned status
// read. A tool rejection, revoked grant or changed tool must surface at once.
fn interrupted(error: &ToolsetCallError) -> bool {
    matches!(
        error,
        ToolsetCallError::NotSent(_) | ToolsetCallError::Unknown(_)
    )
}

pub(super) struct Watching {
    tools: McpToolset,
    last_approval: Mutex<Option<String>>,
    port: u16,
    token: Arc<String>,
    ledger: Arc<Mutex<Ledger>>,
}

impl Watching {
    pub(super) fn new(
        tools: McpToolset,
        port: u16,
        token: Arc<String>,
        ledger: Arc<Mutex<Ledger>>,
    ) -> Self {
        Self {
            tools,
            last_approval: Mutex::new(None),
            port,
            token,
            ledger,
        }
    }

    // The original policy is retained for older servers and for paired trials.
    async fn poll(&self, call: &ToolsetCall, cx: &ToolContext, counts: &mut Counts) -> Reply {
        let deadline = Instant::now() + Duration::from_secs(60);
        for count in 1..=12 {
            let start = Instant::now();
            counts.reads += 1;
            let reply = match self.tools.call(call.clone(), cx).await {
                Ok(reply) => reply,
                Err(error) if counts.fallback && interrupted(&error) && count < 12 => {
                    let remaining = deadline.saturating_duration_since(Instant::now());
                    if remaining.is_zero() {
                        return Err(error);
                    }
                    tokio::select! {
                        _ = cx.cancelled() => return Err(error),
                        _ = tokio::time::sleep(remaining.min(Duration::from_secs(5))) => (),
                    }
                    if Instant::now() >= deadline {
                        return Err(error);
                    }
                    continue;
                }
                Err(error) => return Err(error),
            };
            let wait = delay(call, &reply, &self.last_approval);
            counts.active |= wait.is_some();
            if count == 12 || Instant::now() >= deadline || wait.is_none() || cx.is_cancelled() {
                return Ok(reply);
            }
            // A saturated server or an unchanged approval can return immediately.
            let pause = wait.unwrap_or_default().saturating_sub(start.elapsed());
            tokio::select! {
                _=cx.cancelled()=>return Ok(reply),
                _=tokio::time::sleep(pause)=>(),
            }
        }
        unreachable!("last request always returns")
    }

    async fn events(
        &self,
        call: &ToolsetCall,
        cx: &ToolContext,
        mode: Mode,
        counts: &mut Counts,
    ) -> Reply {
        let mut read = call.clone();
        read.arguments["wait_ms"] = json!(0);
        let deadline = Instant::now() + Duration::from_secs(900);
        // Reconnect once, always using the same endpoint, token and identifiers.
        // A new subscription needs a new checkpoint even if no hint arrives.
        for attempt in 0..2 {
            if attempt > 0 {
                // The old listener may be gone before its replacement binds.
                tokio::time::sleep(Duration::from_secs(1)).await;
            }
            let Ok(mut feed) =
                ade_stonetread::watch::listen(self.port, &self.token, &[SIGNAL]).await
            else {
                continue;
            };
            counts.connections += 1;
            loop {
                counts.reads += 1;
                let reply = match self.tools.call(read.clone(), cx).await {
                    Ok(reply) => reply,
                    Err(error) if interrupted(&error) => break,
                    Err(error) => return Err(error),
                };
                if delay(call, &reply, &self.last_approval).is_none() || Instant::now() >= deadline
                {
                    return Ok(reply);
                }
                counts.active = true;
                // A notification carries no outcome. A sparse probe also
                // covers a silent half-open stream without waking the model.
                let remaining = deadline.saturating_duration_since(Instant::now());
                let probe = remaining.min(Duration::from_secs(120));
                match tokio::time::timeout(probe, feed.stream.next()).await {
                    Ok(Ok(Some(rmcp::model::ServerNotification::ResourceUpdatedNotification(
                        frame,
                    )))) if frame.params.uri == SIGNAL => counts.notifications += 1,
                    Err(_) => counts.probes += 1,
                    _ => break,
                }
            }
        }
        if mode == Mode::Events {
            return Err(ToolsetCallError::Unknown(
                "status stream unavailable, recover by request ID".into(),
            ));
        }
        counts.fallback = true;
        self.poll(call, cx, counts).await
    }

    async fn observe(&self, call: ToolsetCall, cx: &ToolContext) -> Reply {
        if call.tool != "turn_read" || call.arguments["view"] != "status" {
            return self.tools.call(call, cx).await;
        }
        let (mode, available) = {
            let state = self
                .ledger
                .lock()
                .map_err(|_| ToolsetCallError::NotSent("ledger unavailable".into()))?;
            (state.observation, state.notifications)
        };
        let wait = call.arguments["wait_ms"].as_u64() == Some(5000);
        let mut counts = Counts {
            fallback: wait && mode == Mode::Auto && !available,
            ..Counts::default()
        };
        let start = Instant::now();
        let events = wait && available && mode != Mode::Poll;
        let style = if !wait {
            "single"
        } else if events {
            "events"
        } else {
            "poll"
        };
        let result = if events {
            tokio::select! {
                biased;
                _ = cx.cancelled() => Err(ToolsetCallError::Unknown("observation cancelled".into())),
                result = self.events(&call,cx,mode,&mut counts) => result,
            }
        } else {
            self.poll(&call, cx, &mut counts).await
        };
        let trace = json!({"mode":style,"status_requests":counts.reads,"notifications":counts.notifications,
                "active":counts.active,"connections":counts.connections,"probes":counts.probes,"fallback":counts.fallback,
                "elapsed_ms":start.elapsed().as_millis()});
        eprintln!("{trace}");
        if let Ok(mut state) = self.ledger.lock() {
            state.observations.push(trace);
        }
        result
    }
}

fn delay(
    call: &ToolsetCall,
    out: &ToolsetOutput,
    last: &Mutex<Option<String>>,
) -> Option<Duration> {
    if out.is_error
        || call.tool != "turn_read"
        || call.arguments["view"] != "status"
        || call.arguments["wait_ms"].as_u64() != Some(5000)
    {
        return None;
    }
    let Ok(result) = serde_json::from_str::<Value>(&out.content) else {
        return None;
    };
    let args = &call.arguments;
    let active = result["session_id"].is_string()
        && result["session_id"] == args["session_id"]
        && result["turn_id"].is_string()
        && result["request_id"].is_string()
        && (args["turn_id"].is_null() || args["turn_id"] == result["turn_id"])
        && (args["request_id"].is_null() || args["request_id"] == result["request_id"])
        && (args["request_id"].is_string() != args["turn_id"].is_string())
        && matches!(
            result["status"].as_str(),
            Some("queued" | "running" | "cancelling")
        )
        && result["error"].is_null();
    if !active {
        return None;
    }
    let mut seen = last.lock().ok()?;
    if result["phase"] == "waiting_for_approval" {
        let id = result["approval"]["approval_id"].as_str()?;
        // Surface each new decision immediately. If the model chooses to
        // wait again, avoid spending a model call on an unchanged prompt.
        let same = seen.as_deref() == Some(id);
        *seen = Some(id.to_owned());
        return same.then_some(Duration::from_secs(2));
    }
    *seen = None;
    (result["phase"].is_null() && result["approval"].is_null())
        .then_some(Duration::from_millis(250))
}

impl Toolset for Watching {
    fn name(&self) -> &str {
        self.tools.name()
    }
    fn account(&self) -> Option<&str> {
        self.tools.account()
    }
    fn account_owner(&self) -> Option<&Author> {
        self.tools.account_owner()
    }
    fn list_tools<'a>(
        &'a self,
        start: &'a RunStart,
    ) -> BoxFuture<'a, std::result::Result<ToolsetListing, ToolsetCallError>> {
        self.tools.list_tools(start)
    }
    fn declared_policy(&self) -> Option<&ToolsetPolicy> {
        self.tools.declared_policy()
    }
    fn check_policy(&self) -> stonetread::Result<()> {
        self.tools.check_policy()
    }
    fn policy_fingerprint(&self) -> stonetread::Result<String> {
        self.tools.policy_fingerprint()
    }
    fn check_listing(&self, tools: &[ToolsetTool]) -> stonetread::Result<()> {
        self.tools.check_listing(tools)
    }
    fn requires_approval(&self) -> bool {
        self.tools.requires_approval()
    }
    fn allows_unknown_retry(&self) -> bool {
        self.tools.allows_unknown_retry()
    }
    fn gate(&self, tool: &ToolsetTool, args: &Value, cx: &ToolContext) -> PermissionDecision {
        self.tools.gate(tool, args, cx)
    }
    fn call<'a>(
        &'a self,
        call: ToolsetCall,
        cx: &'a ToolContext,
    ) -> BoxFuture<'a, std::result::Result<ToolsetOutput, ToolsetCallError>> {
        Box::pin(self.observe(call, cx))
    }
}

#[test]
fn access_and_tool_errors_never_trigger_transport_retries() {
    assert!(interrupted(&ToolsetCallError::NotSent("offline".into())));
    assert!(interrupted(&ToolsetCallError::Unknown(
        "disconnected".into()
    )));
    assert!(!interrupted(&ToolsetCallError::Unauthorized(
        "expired".into()
    )));
    assert!(!interrupted(&ToolsetCallError::ToolChanged(
        "removed".into()
    )));
}

#[test]
fn only_wait_for_the_pinned_active_turn() {
    let last = Mutex::new(None);
    let waiting = |c: &ToolsetCall, r: &ToolsetOutput| delay(c, r, &last).is_some();
    let mut call = ToolsetCall {
        tool: "turn_read".into(),
        arguments: json!({"view":"status","wait_ms":5000,"session_id":"s","request_id":"r"}),
    };
    let active = json!({"session_id":"s","turn_id":"t","request_id":"r","status":"running"});
    let output = ToolsetOutput::new(active.to_string());
    assert!(waiting(&call, &output));
    for (name, value) in [
        ("phase", json!("waiting_for_approval")),
        ("approval", json!({})),
        ("session_id", json!("foreign")),
        ("request_id", json!("other")),
        ("status", json!("unknown")),
        ("status", json!("failed")),
        ("status", json!("succeeded")),
    ] {
        let mut row = active.clone();
        row[name] = value;
        assert!(!waiting(&call, &ToolsetOutput::new(row.to_string())));
    }
    let mut approval = active.clone();
    approval["phase"] = json!("waiting_for_approval");
    let signal = |id: &str| {
        let mut row = approval.clone();
        row["approval"] = json!({"approval_id":id});
        ToolsetOutput::new(row.to_string())
    };
    assert!(!waiting(&call, &signal("first")));
    assert!(waiting(&call, &signal("first")));
    assert!(!waiting(&call, &signal("second")));
    assert!(!waiting(&call, &output.clone().is_error(true)));
    for name in ["turn_start", "check_start", "approval_respond"] {
        call.tool = name.into();
        assert!(!waiting(&call, &output));
    }
}

#[cfg(test)]
mod integration;
