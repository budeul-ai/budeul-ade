//! Stateless MCP transport. Session ownership lives in the workspace, not HTTP.
mod operator;
mod subscriptions;
mod ui;

use crate::{
    Result,
    authorization::{APPROVALS, EVENTS, TURN_STATUS},
    command::{Action, Discovery, PendingApprovals},
    config::{Config, Grant},
    protocol,
    store::{self, Store},
};
use axum::{
    Router,
    body::{Body, to_bytes},
    extract::{Request, State},
    http::{StatusCode, header},
    response::{IntoResponse, Response},
    routing::any,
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
    models: Arc<crate::integrations::ModelCatalog>,
}

impl Ade {
    fn execute(&self, grant: &Grant, action: Action) -> Result<Value> {
        let result = crate::application::execute(&self.db, &self.cfg, &self.models, grant, action)?;
        let response = protocol::render(result)?;
        if !self.authority.permits(&self.cfg, grant)? {
            return Err(crate::Error::LeaseChanged);
        }
        Ok(response)
    }

    async fn dispatch(&self, request: CallToolRequestParams, grant: Grant) -> Result<Value> {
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

// rmcp asks for a subscription filter before it supplies a request context.
// Bind only this authenticated HTTP request to the stateless handler so the
// acknowledgement, discovery and dispatch all use the same caller.
#[derive(Clone)]
struct Endpoint {
    ade: Ade,
    grant: Grant,
}

impl ServerHandler for Endpoint {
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
        let items = self
            .grant
            .resources(&self.ade.cfg)
            .into_iter()
            .map(|uri| {
                let name = match uri {
                    EVENTS => "Workspace events",
                    TURN_STATUS => "Turn status",
                    _ => "Pending approvals",
                };
                Resource::new(uri, name).with_mime_type("application/json")
            })
            .collect();
        Ok(ListResourcesResult::with_all_items(items))
    }

    async fn read_resource(
        &self,
        request: ReadResourceRequestParams,
        _: RequestContext<RoleServer>,
    ) -> std::result::Result<ReadResourceResponse, ErrorData> {
        let action = match request.uri.as_str() {
            EVENTS => Action::Events(Default::default()),
            TURN_STATUS => {
                self.grant
                    .authorize_tool(&self.ade.cfg, "workspace_events")
                    .map_err(|e| ErrorData::invalid_request(e.code(), None))?;
                Action::Capabilities(Discovery {
                    status_only: true,
                    refresh_models: false,
                    preview: None,
                })
            }
            APPROVALS => Action::Approvals(PendingApprovals { wait_ms: 0 }),
            _ => return Err(ErrorData::resource_not_found("unknown_resource", None)),
        };
        let endpoint = self.clone();
        let head =
            tokio::task::spawn_blocking(move || endpoint.ade.execute(&endpoint.grant, action))
                .await
                .map_err(|_| ErrorData::internal_error("internal_error", None))?
                .map_err(|e| ErrorData::invalid_request(e.code(), None))?;
        let body = match request.uri.as_str() {
            EVENTS => json!({"cursor":head["next_cursor"]}),
            TURN_STATUS => {
                // No identifiers, event text or approval details. Clients
                // retrieve the authoritative outcome with a pinned turn_read.
                let mut status = json!({"state":head["execution_slot"]["state"]});
                for key in ["status", "phase"] {
                    if let Some(value) = head["execution_slot"].get(key) {
                        status[key] = value.clone();
                    }
                }
                status
            }
            _ => json!({"pending_approvals":head["count"]}),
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
        Some(subscriptions::accepted(
            requested,
            self.grant.resources(&self.ade.cfg),
        ))
    }
    async fn listen(&self, context: SubscriptionContext) -> std::result::Result<(), ErrorData> {
        self.ade.observe(context, self.grant.clone()).await
    }

    fn get_tool(&self, name: &str) -> Option<Tool> {
        protocol::tools()
            .iter()
            .find(|tool| tool.name == name)
            .and_then(|spec| protocol::project(spec, &self.ade.cfg, &self.grant))
    }

    async fn list_tools(
        &self,
        _: Option<PaginatedRequestParams>,
        _: RequestContext<RoleServer>,
    ) -> std::result::Result<ListToolsResult, ErrorData> {
        Ok(ListToolsResult::with_all_items(protocol::tools_for(
            &self.ade.cfg,
            &self.grant,
        )))
    }

    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        _: RequestContext<RoleServer>,
    ) -> std::result::Result<CallToolResponse, ErrorData> {
        let outcome = self.ade.dispatch(request, self.grant.clone()).await;
        Ok(CallToolResponse::Complete(match outcome {
            Ok(value) => CallToolResult::structured(value),
            Err(code) => CallToolResult::structured_error(json!({"error":code})),
        }))
    }
}

async fn serve_mcp(State(ade): State<Ade>, mut request: Request) -> Response {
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
    let (parts, body) = request.into_parts();
    let bytes = match timeout(Duration::from_secs(10), to_bytes(body, 512 * 1024)).await {
        Ok(Ok(bytes)) => bytes,
        Ok(Err(_)) => return StatusCode::PAYLOAD_TOO_LARGE.into_response(),
        Err(_) => return StatusCode::REQUEST_TIMEOUT.into_response(),
    };
    // A slow body can straddle a controller handoff, even on tools/list.
    let ade = ade.clone();
    let admitted = tokio::task::spawn_blocking(move || {
        if !ade.authority.permits(&ade.cfg, &grant).ok()? {
            return None;
        }
        ade.db.lock().ok()?.admit(&ade.cfg, &grant).ok()?;
        Some(Endpoint { ade, grant })
    })
    .await;
    let Ok(Some(endpoint)) = admitted else {
        return denied();
    };
    let mcp: StreamableHttpService<Endpoint, LocalSessionManager> = StreamableHttpService::new(
        move || Ok(endpoint.clone()),
        Default::default(),
        StreamableHttpServerConfig::default()
            .with_legacy_session_mode(false)
            .with_json_response(true)
            .with_sse_keep_alive(None),
    );
    let mut response = mcp
        .handle(Request::from_parts(parts, Body::from(bytes)))
        .await
        .into_response();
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
    let router = Router::new()
        .route("/mcp", any(serve_mcp))
        .with_state(service.clone());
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
