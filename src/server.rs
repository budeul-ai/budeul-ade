//! Stateless MCP transport. Session ownership lives in the workspace, not HTTP.
use crate::{
    Result,
    config::{Config, Grant},
    protocol::{self, Action},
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
        CallToolRequestParams, CallToolResponse, CallToolResult, Implementation, ListToolsResult,
        PaginatedRequestParams, ServerCapabilities, ServerConfig, Tool,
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
    db: Arc<Mutex<Store>>,
    slots: Arc<Semaphore>,
}

impl ServerHandler for Ade {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(Implementation::new("budeul-ade", env!("CARGO_PKG_VERSION")))
    }

    fn get_tool(&self, name: &str) -> Option<Tool> {
        protocol::tools().into_iter().find(|tool| tool.name == name)
    }

    async fn list_tools(
        &self,
        _: Option<PaginatedRequestParams>,
        _: RequestContext<RoleServer>,
    ) -> std::result::Result<ListToolsResult, ErrorData> {
        Ok(ListToolsResult::with_all_items(protocol::tools()))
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
        let ade = self.clone();
        let outcome = tokio::task::spawn_blocking(move || {
            let grant = grant.ok_or("lease_changed")?;
            let args = Value::Object(request.arguments.unwrap_or_default());
            let action = Action::parse(request.name.as_ref(), args)?;
            ade.db
                .lock()
                .map_err(|_| "storage_unavailable")?
                .call(&ade.cfg, grant, action)
        })
        .await
        .unwrap_or(Err("internal_error"));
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
    let cfg = ade.cfg;
    let db = ade.db;
    let grant = tokio::task::spawn_blocking(move || {
        let raw = raw?;
        let bearer = raw.to_str().ok()?.strip_prefix("Bearer ")?;
        let grant = cfg.lease().ok()?.authenticate(bearer)?;
        db.lock().ok()?.admit(&cfg, &grant).ok()?;
        Some(grant)
    })
    .await;
    let Ok(Some(grant)) = grant else {
        return denied();
    };
    request.extensions_mut().insert(grant);
    let (parts, body) = request.into_parts();
    let bytes = match timeout(Duration::from_secs(10), to_bytes(body, 512 * 1024)).await {
        Ok(Ok(bytes)) => bytes,
        Ok(Err(_)) => return StatusCode::PAYLOAD_TOO_LARGE.into_response(),
        Err(_) => return StatusCode::REQUEST_TIMEOUT.into_response(),
    };
    let mut response = next
        .run(Request::from_parts(parts, Body::from(bytes)))
        .await;
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, "no-store".parse().unwrap());
    response
}

pub async fn serve(cfg: Config) -> Result<()> {
    let _exclusive = store::lock(&cfg, "listener.lock")?.ok_or("listener_already_running")?;
    let db = Store::initialize(&cfg)?;
    let listener = TcpListener::bind(cfg.listen)
        .await
        .map_err(|_| "listen_failed")?;
    let address = listener.local_addr().map_err(|_| "listen_failed")?;
    let service = Ade {
        cfg: Arc::new(cfg),
        db: Arc::new(Mutex::new(db)),
        slots: Arc::new(Semaphore::new(16)),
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
        .layer(middleware::from_fn_with_state(service, guard));
    let mut stop = signal(SignalKind::terminate()).map_err(|_| "signal_init_failed")?;
    println!("listening on http://{address}/mcp");
    axum::serve(listener, router)
        .with_graceful_shutdown(async move {
            tokio::select! {
                _ = tokio::signal::ctrl_c() => (),
                _ = stop.recv() => (),
            }
        })
        .await
        .map_err(|_| "serve_failed")
}
