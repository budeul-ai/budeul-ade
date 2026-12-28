//! Stateless MCP transport. Session ownership lives in the workspace, not HTTP.
mod operator;
mod subscriptions;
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
        InitializeRequestParams, InitializeResult, ListResourcesResult, ListToolsResult,
        PaginatedRequestParams, ReadResourceRequestParams, ReadResourceResponse,
        ReadResourceResult, Resource, ResourceContents, ServerCapabilities, ServerConfig,
        SubscriptionFilter, Tool,
    },
    service::{RequestContext, SubscriptionContext},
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
    authority: Arc<crate::authorization::ListenerAccess>,
    db: Arc<Mutex<Store>>,
    snapshots: Option<Arc<Mutex<store::dashboard::Reader>>>,
    slots: Arc<Semaphore>,
    readers: Arc<Semaphore>,
    hub: Arc<subscriptions::Hub>,
    models: Arc<crate::integrations::claude::catalog::Cache>,
}

impl Ade {
    fn execute(&self, grant: &Grant, action: Action) -> Result<Value> {
        self.execute_for(grant, action, protocol::ToolFormat::Typed)
    }

    fn execute_for(
        &self,
        grant: &Grant,
        action: Action,
        format: protocol::ToolFormat,
    ) -> Result<Value> {
        let refresh = matches!(&action,Action::Capabilities(a) if a.refresh_models);
        if refresh && !grant.can_manage() {
            return Err(crate::Error::WorkspaceSettingsForbidden);
        }
        // Discovery may start a short-lived trusted CLI. It never holds the
        // writer lock or delays cancellation, review or result reads.
        let cfg = match &action {
            Action::Open(_)
            | Action::Start(_)
            | Action::Capabilities(_)
            | Action::Settings(_)
            | Action::Workspace(_) => self.models.current(&self.cfg, refresh)?,
            Action::Followup(f) if f.prompt.is_some() => self.models.current(&self.cfg, false)?,
            _ => self.cfg.clone(),
        };
        let result = crate::application::execute(&self.db, &cfg, grant, action)?;
        let response = protocol::render(result, format)?;
        if !self.authority.permits(&self.cfg, grant)? {
            return Err(crate::Error::LeaseChanged);
        }
        Ok(response)
    }

    async fn dispatch(
        &self,
        request: CallToolRequestParams,
        grant: Option<Grant>,
        format: protocol::ToolFormat,
    ) -> Result<Value> {
        let grant = grant.ok_or(crate::Error::LeaseChanged)?;
        let args = Value::Object(request.arguments.unwrap_or_default());
        let mut action = Action::parse(request.name.as_ref(), args)?;
        // Only read operations can wait. Never put a mutation in a retry loop.
        let wait = match &action {
            Action::Events(a) if a.wait_ms > 0 => Some((
                Action::Events(a.clone()),
                tokio::time::Instant::now() + Duration::from_millis(u64::from(a.wait_ms)),
            )),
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
        // Register before taking the snapshot so commits in the gap wake us.
        let mut changes = permit.as_ref().map(|_| self.hub.subscribe());
        loop {
            let ade = self.clone();
            let current = grant.clone();
            let page =
                tokio::task::spawn_blocking(move || ade.execute_for(&current, action, format))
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
                    Action::Events(_) => false,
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
            let Some(rx) = changes.as_mut() else {
                return Ok(page);
            };
            if self.hub.stopping() {
                return Ok(page);
            }
            tokio::select! {
                _=rx.changed()=>(),
                _=tokio::time::sleep_until((*deadline).min(now+Duration::from_secs(1)))=>(),
            }
            action = match read {
                Action::Events(a) => Action::Events(a.clone()),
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
        ServerConfig::new(
            ServerCapabilities::builder()
                .enable_tools()
                .enable_resources()
                .enable_resources_subscribe()
                .build(),
        )
        .with_server_info(
            Implementation::new("budeul-ade", env!("CARGO_PKG_VERSION"))
                .with_title("budeul ADE")
                .with_icons(vec![icon]),
        )
    }

    async fn initialize(
        &self,
        request: InitializeRequestParams,
        context: RequestContext<RoleServer>,
    ) -> std::result::Result<InitializeResult, ErrorData> {
        context.peer.set_peer_info(request.clone());
        let mut info = self.negotiate_initialize(&request)?;
        // Legacy initialize clients use workspace_events. Only modern
        // discovery advertises the POST subscriptions/listen transport.
        if let Some(resources) = &mut info.capabilities.resources {
            resources.subscribe = None;
        }
        Ok(info)
    }

    async fn list_resources(
        &self,
        _: Option<PaginatedRequestParams>,
        _: RequestContext<RoleServer>,
    ) -> std::result::Result<ListResourcesResult, ErrorData> {
        Ok(ListResourcesResult::with_all_items(vec![
            Resource::new(subscriptions::EVENTS, "Workspace events")
                .with_mime_type("application/json"),
            Resource::new(subscriptions::APPROVALS, "Pending approvals")
                .with_mime_type("application/json"),
        ]))
    }

    async fn read_resource(
        &self,
        request: ReadResourceRequestParams,
        context: RequestContext<RoleServer>,
    ) -> std::result::Result<ReadResourceResponse, ErrorData> {
        if !matches!(
            request.uri.as_str(),
            subscriptions::EVENTS | subscriptions::APPROVALS
        ) {
            return Err(ErrorData::resource_not_found("unknown_resource", None));
        }
        let grant = extract_grant(&context)
            .ok_or_else(|| ErrorData::invalid_request("lease_changed", None))?;
        let ade = self.clone();
        let head = tokio::task::spawn_blocking(move || {
            ade.execute(&grant, Action::Events(Default::default()))
        })
        .await
        .map_err(|_| ErrorData::internal_error("internal_error", None))?
        .map_err(|e| ErrorData::invalid_request(e.code(), None))?;
        let body = if request.uri == subscriptions::EVENTS {
            json!({"cursor":head["next_cursor"]})
        } else {
            json!({"pending_approvals":head["pending_approvals"]})
        };
        Ok(ReadResourceResponse::Complete(ReadResourceResult::new(
            vec![
                ResourceContents::text(body.to_string(), request.uri)
                    .with_mime_type("application/json"),
            ],
        )))
    }

    fn accepted_subscription_filter(
        &self,
        requested: &SubscriptionFilter,
    ) -> Option<SubscriptionFilter> {
        Some(subscriptions::accepted(requested))
    }
    async fn listen(&self, context: SubscriptionContext) -> std::result::Result<(), ErrorData> {
        let grant = extract_grant(context.request_context())
            .ok_or_else(|| ErrorData::invalid_request("lease_changed", None))?;
        self.observe(context, grant).await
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
        let grant = extract_grant(&ctx);
        let format = protocol::ToolFormat::for_version(ctx.protocol_version().as_ref());
        let outcome = self.dispatch(request, grant, format).await;
        Ok(CallToolResponse::Complete(match outcome {
            Ok(value) => CallToolResult::structured(value),
            Err(code) => CallToolResult::structured_error(json!({"error":code})),
        }))
    }
}

fn extract_grant(ctx: &RequestContext<RoleServer>) -> Option<Grant> {
    ctx.extensions
        .get::<Parts>()
        .and_then(|parts| parts.extensions.get::<Grant>())
        .cloned()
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
    let authority = ade.authority.clone();
    let grant = tokio::task::spawn_blocking(move || {
        let raw = raw?;
        let bearer = raw.to_str().ok()?.strip_prefix("Bearer ")?;
        authority.authenticate(&cfg, bearer)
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
        if !ade.authority.permits(&ade.cfg, &grant).ok()? {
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
    let settings = match &interface {
        Interface::Headless(path) => *path,
        _ => None,
    };
    let authority = Arc::new(crate::authorization::ListenerAccess::open(&cfg, settings)?);
    let snapshots = if matches!(interface, Interface::Headless(_)) {
        None
    } else {
        Some(Arc::new(Mutex::new(store::dashboard::Reader::open(&cfg)?)))
    };
    let cfg = Arc::new(cfg);
    let db = Arc::new(Mutex::new(db));
    let service = Ade {
        hub: subscriptions::Hub::start(cfg.clone(), db.clone())?,
        models: Default::default(),
        snapshots,
        authority,
        cfg,
        db,
        slots: Arc::new(Semaphore::new(16)),
        readers: Arc::new(Semaphore::new(6)),
    };
    let (ui, grant) = match interface {
        Interface::Headless(_) => (None, None),
        Interface::Browser(dir) => (Some(ui::prepare(service.clone(), dir).await?), None),
        Interface::Desktop => {
            let grant = service.cfg.owner_grant()?;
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
    let closing = service.hub.clone();
    let mcp = async {
        axum::serve(listener, router)
            .with_graceful_shutdown(async move {
                tokio::select! {
                    _ = tokio::signal::ctrl_c() => (),
                    _ = stop.recv() => (),
                }
                closing.stop();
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
