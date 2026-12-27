//! Opt-in operator console. Separate loopback origin, no browser access to /mcp.
//! The private launch file carries a UI-only capability in a URL fragment.
use super::Ade;
use crate::{
    Result,
    config::{Grant, digest},
    evidence,
    store::dashboard,
};
use axum::{
    Router,
    body::to_bytes,
    extract::{Request, State},
    http::{StatusCode, header},
    middleware::{self, Next},
    response::{Html, IntoResponse, Response},
    routing::{get, post},
};
use serde_json::json;
use std::{path::Path, sync::Arc, time::Duration};
use subtle::ConstantTimeEq;
use tokio::{net::TcpListener, time::timeout};
use uuid::Uuid;

#[derive(Clone)]
struct Console {
    ade: Ade,
    host: String,
    grant: Grant,
    ticket_hash: String,
}

pub(super) struct Listener(TcpListener, Router);

pub(super) async fn prepare(ade: Ade, dir: &Path) -> Result<Listener> {
    let grant = ade.cfg.lease()?.operator_grant();
    ade.db
        .lock()
        .map_err(|_| crate::Error::StorageUnavailable)?
        .admit(&ade.cfg, &grant)?;
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .map_err(|_| crate::Error::UiListenFailed)?;
    let host = listener
        .local_addr()
        .map_err(|_| crate::Error::UiListenFailed)?
        .to_string();
    let ticket = format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple());
    if let Some(checks) = &ade.cfg.checks
        && dir
            .parent()
            .and_then(|p| p.canonicalize().ok())
            .is_some_and(|parent| parent.starts_with(&checks.root))
    {
        return Err(crate::Error::InvalidUiDirectory);
    }
    let folder = evidence::export_directory(&ade.cfg, dir)?;
    let launch = format!(
        r#"<!doctype html><meta charset="utf-8"><meta name="referrer" content="no-referrer">
<title>Open budeul ADE</title><script>location.replace("http://{host}/#{ticket}")</script>"#
    );
    evidence::write_file(&folder.join("open.html"), &launch)?;
    let console = Console {
        ade,
        host,
        grant,
        ticket_hash: digest(ticket),
    };
    let page = Arc::new(dashboard::control_page());
    let router = Router::new()
        .route("/", get(move || async move { Html((*page).clone()) }))
        .route("/api", post(call))
        .route("/ui/{module}", get(module))
        .layer(middleware::from_fn_with_state(console.clone(), guard))
        .with_state(console);
    Ok(Listener(listener, router))
}

pub(super) async fn serve(listener: Option<Listener>) -> Result<()> {
    let Some(Listener(listener, router)) = listener else {
        return std::future::pending().await;
    };
    axum::serve(listener, router)
        .await
        .map_err(|_| crate::Error::UiServeFailed)
}

async fn module(axum::extract::Path(name): axum::extract::Path<String>) -> Response {
    let js = match name.as_str() {
        "browser.js" => include_str!("../dashboard/browser.js"),
        "app.js" => include_str!("../dashboard/app.js"),
        "control.js" => include_str!("../dashboard/control.js"),
        "api.js" => include_str!("../dashboard/api.js"),
        "options.js" => include_str!("../dashboard/options.js"),
        "session.js" => include_str!("../dashboard/session.js"),
        "settings.js" => include_str!("../dashboard/settings.js"),
        "workspace.js" => include_str!("../dashboard/workspace.js"),
        "state.js" => include_str!("../dashboard/state.js"),
        _ => return StatusCode::NOT_FOUND.into_response(),
    };
    (
        [(header::CONTENT_TYPE, "text/javascript; charset=utf-8")],
        js,
    )
        .into_response()
}

async fn guard(State(ui): State<Console>, request: Request, next: Next) -> Response {
    let headers = request.headers();
    if request.uri().query().is_some()
        || headers.get(header::HOST).and_then(|v| v.to_str().ok()) != Some(&ui.host)
        || headers.get_all(header::HOST).iter().count() != 1
    {
        return StatusCode::FORBIDDEN.into_response();
    }
    if request.uri().path() == "/api" {
        let origin = format!("http://{}", ui.host);
        if headers.get_all(header::ORIGIN).iter().count() != 1
            || headers.get(header::ORIGIN).and_then(|v| v.to_str().ok()) != Some(&origin)
            || headers
                .get("sec-fetch-site")
                .is_some_and(|value| value != "same-origin")
            || headers
                .get(header::CONTENT_TYPE)
                .is_none_or(|v| v != "application/json")
        {
            return StatusCode::FORBIDDEN.into_response();
        }
        let token = headers
            .get("x-ade-console")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("");
        if headers.get_all("x-ade-console").iter().count() != 1
            || token.len() != 64
            || !bool::from(digest(token).as_bytes().ct_eq(ui.ticket_hash.as_bytes()))
        {
            return StatusCode::UNAUTHORIZED.into_response();
        }
    }
    let mut response = next.run(request).await;
    let headers = response.headers_mut();
    for (key, value) in [
        ("cache-control", "no-store"),
        ("referrer-policy", "no-referrer"),
        ("x-frame-options", "DENY"),
        ("x-content-type-options", "nosniff"),
        ("cross-origin-resource-policy", "same-origin"),
        (
            "content-security-policy",
            "default-src 'none'; script-src 'self'; style-src 'unsafe-inline'; img-src data:; connect-src 'self'; base-uri 'none'; frame-ancestors 'none'; form-action 'none'",
        ),
    ] {
        headers.insert(key, value.parse().unwrap());
    }
    response
}

async fn call(State(ui): State<Console>, request: Request) -> Response {
    let Ok(_permit) = ui.ade.slots.clone().try_acquire_owned() else {
        return StatusCode::TOO_MANY_REQUESTS.into_response();
    };
    let bytes = match timeout(
        Duration::from_secs(10),
        to_bytes(request.into_body(), super::operator::LIMIT),
    )
    .await
    {
        Ok(Ok(bytes)) => bytes,
        Ok(Err(_)) => return StatusCode::PAYLOAD_TOO_LARGE.into_response(),
        Err(_) => return StatusCode::REQUEST_TIMEOUT.into_response(),
    };
    let outcome =
        tokio::task::spawn_blocking(move || super::operator::dispatch(&ui.ade, &ui.grant, &bytes))
            .await
            .unwrap_or(Err(crate::Error::InternalFailure));
    let (status, body) = match outcome {
        Ok(Some(data)) => (StatusCode::OK, data),
        Ok(None) => return StatusCode::NO_CONTENT.into_response(),
        Err(
            crate::Error::LeaseChanged
            | crate::Error::LeaseInvalidOrExpired
            | crate::Error::WorkspaceReplaced
            | crate::Error::CannotOpenPrivateFile,
        ) => (
            StatusCode::UNAUTHORIZED,
            json!({"error":"lease_changed"}).to_string(),
        ),
        Err(code) => (StatusCode::BAD_REQUEST, json!({"error":code}).to_string()),
    };
    (status, [(header::CONTENT_TYPE, "application/json")], body).into_response()
}
