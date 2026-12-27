//! Stateless MCP transport. Session ownership lives in the workspace, not HTTP.
mod operator;
mod ui;

use crate::{
    Result,
    command::Action,
    config::{Config, Grant},
    protocol,
    store::{self, Store},
};
use axum::{
    Router,
    body::{Body, to_bytes},
    extract::{Request, State},
    http::{StatusCode, header, request::Parts},
    middleware::{self, Next},
    response::{IntoResponse, Response},
};
use rmcp::{
    ErrorData, RoleServer, ServerHandler,
    model::{
        CallToolRequestParams, CallToolResponse, CallToolResult, Icon, Implementation,
        ListToolsResult, PaginatedRequestParams, ServerCapabilities, ServerConfig, Tool,
    },
    service::RequestContext,
    transport::streamable_http_server::{
        StreamableHttpServerConfig, StreamableHttpService, session::local::LocalSessionManager,
    },
};
use serde_json::{Value, json};
use std::{
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::{
    net::TcpListener,
    signal::unix::{SignalKind, signal},
    sync::Semaphore,
    time::timeout,
};

#[derive(Clone)]
struct Ade {
    cfg: Arc<Config>,
    settings_key: Option<Arc<crate::lease::SettingsKey>>,
    db: Arc<Mutex<Store>>,
    snapshots: Option<Arc<Mutex<store::dashboard::Reader>>>,
    slots: Arc<Semaphore>,
    readers: Arc<Semaphore>,
}

impl Ade {
    fn execute(&self, grant: &Grant, action: Action) -> Result<Value> {
        let result = crate::application::execute(&self.db, &self.cfg, grant, action)?;
        let response = protocol::render(result)?;
        if !self.cfg.lease()?.permits(grant) {
            return Err(crate::Error::LeaseChanged);
        }
        Ok(response)
    }

    async fn dispatch(
        &self,
        request: CallToolRequestParams,
        grant: Option<Grant>,
    ) -> Result<Value> {
        let grant = grant.ok_or(crate::Error::LeaseChanged)?;
        let args = Value::Object(request.arguments.unwrap_or_default());
        let mut action = Action::parse(request.name.as_ref(), args)?;
        // Only read operations can wait. Never put a mutation in a retry loop.
        let wait = match &action {
            Action::Read(a) if a.wait_ms > 0 => Some((
                Action::Read(a.clone()),
                tokio::time::Instant::now() + Duration::from_millis(u64::from(a.wait_ms)),
            )),
            Action::Approvals(a) if a.wait_ms > 0 => Some((
                Action::Approvals(a.clone()),
                tokio::time::Instant::now() + Duration::from_millis(u64::from(a.wait_ms)),
            )),
            _ => None,
        };
        // Reserve room for cancellations. Excess readers get a normal immediate page.
        let permit = wait.as_ref().and_then(|_| self.readers.try_acquire().ok());
        loop {
            let ade = self.clone();
            let current = grant.clone();
            let page = tokio::task::spawn_blocking(move || ade.execute(&current, action))
                .await
                .map_err(|_| crate::Error::InternalFailure)??;
            let Some((read, deadline)) = &wait else {
                return Ok(page);
            };
            let now = tokio::time::Instant::now();
            if page["approval"].is_object()
                || permit.is_none()
                || now >= *deadline
                || match read {
                    Action::Approvals(_) => page["count"] != 0,
                    _ => !matches!(
                        page["status"].as_str(),
                        Some("running" | "queued" | "cancelling")
                    ),
                }
                || page["events"]
                    .as_array()
                    .is_some_and(|events| !events.is_empty())
            {
                return Ok(page);
            }
            tokio::time::sleep_until((*deadline).min(now + Duration::from_millis(200))).await;
            action = match read {
                Action::Approvals(a) => Action::Approvals(a.clone()),
                Action::Read(a) => Action::Read(a.clone()),
                _ => return Err(crate::Error::InvalidArguments),
            };
        }
    }
}

impl ServerHandler for Ade {
    fn get_info(&self) -> ServerConfig {
        let icon = Icon::new(include_str!("dashboard/ade-32.uri"))
            .with_mime_type("image/png")
            .with_sizes(vec!["32x32".into()]);
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build()).with_server_info(
            Implementation::new("budeul-ade", env!("CARGO_PKG_VERSION"))
                .with_title("budeul ADE")
                .with_icons(vec![icon]),
        )
    }

    fn get_tool(&self, name: &str) -> Option<Tool> {
        protocol::tools()
            .iter()
            .find(|tool| tool.name == name)
            .cloned()
    }

    async fn list_tools(
        &self,
        _: Option<PaginatedRequestParams>,
        _: RequestContext<RoleServer>,
    ) -> std::result::Result<ListToolsResult, ErrorData> {
        Ok(ListToolsResult::with_all_items(protocol::tools().to_vec()))
    }

    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        ctx: RequestContext<RoleServer>,
    ) -> std::result::Result<CallToolResponse, ErrorData> {
        let grant = ctx
            .extensions
            .get::<Parts>()
            .and_then(|p| p.extensions.get::<Grant>())
            .cloned();
        let outcome = self.dispatch(request, grant).await;
        Ok(CallToolResponse::Complete(match outcome {
            Ok(value) => CallToolResult::structured(value),
            Err(code) => CallToolResult::structured_error(json!({"error":code})),
        }))
    }
}

async fn guard(State(ade): State<Ade>, mut request: Request, next: Next) -> Response {
    let Ok(_permit) = ade.slots.try_acquire() else {
        return StatusCode::TOO_MANY_REQUESTS.into_response();
    };
    // This endpoint only serves native clients. Reject every browser origin,
    // including null, before reading a credential or a body.
    if request.headers().contains_key(header::ORIGIN) {
        return StatusCode::FORBIDDEN.into_response();
    }
    if request.uri().query().is_some() {
        return StatusCode::BAD_REQUEST.into_response();
    }
    let denied = || {
        (
            StatusCode::UNAUTHORIZED,
            [(header::WWW_AUTHENTICATE, "Bearer")],
        )
            .into_response()
    };
    if request
        .headers()
        .get_all(header::AUTHORIZATION)
        .iter()
        .count()
        != 1
    {
        return denied();
    }
    let raw = request.headers_mut().remove(header::AUTHORIZATION);
    let cfg = ade.cfg.clone();
    let settings_key = ade.settings_key.clone();
    let grant = tokio::task::spawn_blocking(move || {
        let raw = raw?;
        let bearer = raw.to_str().ok()?.strip_prefix("Bearer ")?;
        let lease = cfg.lease().ok()?;
        if let Some(primary) = lease.authenticate(bearer) {
            return Some(primary);
        }
        if let Some(key) = settings_key
            && let Some(grant) = key.authenticate(bearer, &lease)
        {
            return Some(grant);
        }
        let (token, secret) = bearer.rsplit_once('.')?;
        let expected = cfg.execution.approval_sha256.as_ref()?;
        use subtle::ConstantTimeEq;
        if !(32..=256).contains(&secret.len())
            || !bool::from(
                expected
                    .as_bytes()
                    .ct_eq(crate::config::digest(secret).as_bytes()),
            )
        {
            return None;
        }
        let mut grant = lease.authenticate(token)?;
        grant.role = crate::config::Role::Reviewer;
        Some(grant)
    })
    .await;
    let Ok(Some(grant)) = grant else {
        return denied();
    };
    let (mut parts, body) = request.into_parts();
    let bytes = match timeout(Duration::from_secs(10), to_bytes(body, 512 * 1024)).await {
        Ok(Ok(bytes)) => bytes,
        Ok(Err(_)) => return StatusCode::PAYLOAD_TOO_LARGE.into_response(),
        Err(_) => return StatusCode::REQUEST_TIMEOUT.into_response(),
    };
    // A slow body can straddle a controller handoff, even on tools/list.
    let admitted = tokio::task::spawn_blocking(move || {
        if !ade.cfg.lease().ok()?.permits(&grant) {
            return None;
        }
        ade.db.lock().ok()?.admit(&ade.cfg, &grant).ok()?;
        Some(grant)
    })
    .await;
    let Ok(Some(grant)) = admitted else {
        return denied();
    };
    parts.extensions.insert(grant);
    let mut response = next
        .run(Request::from_parts(parts, Body::from(bytes)))
        .await;
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, "no-store".parse().unwrap());
    response
}

pub enum Interface<'a> {
    Headless(Option<&'a std::path::Path>),
    Browser(&'a std::path::Path),
    Desktop,
}
pub async fn serve(cfg: Config, interface: Interface<'_>) -> Result<()> {
    let _exclusive =
        store::lock(&cfg, "listener.lock")?.ok_or(crate::Error::ListenerAlreadyRunning)?;
    let db = Store::initialize(&cfg)?;
    let listener = TcpListener::bind(cfg.listen)
        .await
        .map_err(|_| crate::Error::ListenFailed)?;
    let address = listener
        .local_addr()
        .map_err(|_| crate::Error::ListenFailed)?;
    let settings_key = match &interface {
        Interface::Headless(Some(path)) => {
            Some(Arc::new(crate::lease::SettingsKey::issue(&cfg, path)?))
        }
        _ => None,
    };
    let snapshots = if matches!(interface, Interface::Headless(_)) {
        None
    } else {
        Some(Arc::new(Mutex::new(store::dashboard::Reader::open(&cfg)?)))
    };
    let service = Ade {
        snapshots,
        settings_key,
        cfg: Arc::new(cfg),
        db: Arc::new(Mutex::new(db)),
        slots: Arc::new(Semaphore::new(16)),
        readers: Arc::new(Semaphore::new(6)),
    };
    let (ui, grant) = match interface {
        Interface::Headless(_) => (None, None),
        Interface::Browser(dir) => (Some(ui::prepare(service.clone(), dir).await?), None),
        Interface::Desktop => {
            let grant = service.cfg.lease()?.operator_grant();
            service
                .db
                .lock()
                .map_err(|_| crate::Error::StorageUnavailable)?
                .admit(&service.cfg, &grant)?;
            (None, Some(grant))
        }
    };
    let factory = service.clone();
    let mcp: StreamableHttpService<Ade, LocalSessionManager> = StreamableHttpService::new(
        move || Ok(factory.clone()),
        Default::default(),
        StreamableHttpServerConfig::default()
            .with_legacy_session_mode(false)
            .with_json_response(true)
            .with_sse_keep_alive(None),
    );
    let router = Router::new()
        .route_service("/mcp", mcp)
        .layer(middleware::from_fn_with_state(service.clone(), guard));
    let mut stop = signal(SignalKind::terminate()).map_err(|_| crate::Error::SignalInitFailed)?;
    println!("listening on http://{address}/mcp");
    let mcp = async {
        axum::serve(listener, router)
            .with_graceful_shutdown(async move {
                tokio::select! {
                    _ = tokio::signal::ctrl_c() => (),
                    _ = stop.recv() => (),
                }
            })
            .await
            .map_err(|_| crate::Error::ServeFailed)
    };
    tokio::select! {
        result=mcp=>result,
        result=ui::serve(ui)=>result,
        result=operator::serve(service,grant)=>result,
    }
}
