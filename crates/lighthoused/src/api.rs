//! The local HTTP API, and the settings UI served from the same origin.
//!
//! | Route | |
//! |---|---|
//! | `GET /api/status` | device, visible column offset and count, power, skipped bindings, config path |
//! | `GET /api/actions` | every module's manifest (the action catalogue) |
//! | `GET /api/config` | the bindings config |
//! | `PUT /api/config` | save and apply a new config; returns `{ "problems": [...] }` |
//! | `PUT /api/view` | scroll the device: `{ "offset": 4 }` (leftmost visible column, 0-based) |
//! | `GET /api/frame.jpg` | the latest rendered screen, for the live preview |
//! | everything else | the settings UI (`ui/settings`) |
//!
//! **Only this machine's own settings page may use it.** The config can bind "launch program",
//! so a request that changes it is accepted only if:
//! - its `Host` is `127.0.0.1:<port>` or `localhost:<port>` (blocks DNS rebinding, where a
//!   web page's own domain is pointed at 127.0.0.1);
//! - any `Origin` matches that host (blocks other web pages);
//! - it is `application/json` (forces a CORS preflight, which this server never approves).

use crate::app::{Command, Shared};
use axum::Router;
use axum::body::Body;
use axum::extract::{Request, State};
use axum::http::{HeaderMap, Method, StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Json, Response};
use axum::routing::get;
use lighthouse_actions::config::Config;
use serde_json::json;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use tokio::sync::{mpsc, oneshot};
use tower_http::services::ServeDir;
use tracing::info;

#[derive(Clone)]
struct Api {
    shared: Arc<Shared>,
    commands: mpsc::Sender<Command>,
    port: u16,
}

pub async fn serve(port: u16, ui_dir: PathBuf, shared: Arc<Shared>, commands: mpsc::Sender<Command>) -> anyhow::Result<()> {
    let api = Api { shared, commands, port };
    let app = Router::new()
        .route("/api/status", get(status))
        .route("/api/actions", get(actions))
        .route("/api/config", get(get_config).put(put_config))
        .route("/api/view", axum::routing::put(put_view))
        .route("/api/frame.jpg", get(frame))
        .fallback_service(ServeDir::new(ui_dir))
        .layer(middleware::from_fn_with_state(api.clone(), guard))
        .with_state(api);

    let addr = SocketAddr::from(([127, 0, 0, 1], port));
    let listener = tokio::net::TcpListener::bind(addr).await?;
    info!("settings UI: http://127.0.0.1:{port}/");
    axum::serve(listener, app).await?;
    Ok(())
}

fn forbidden(why: &str) -> Response {
    (StatusCode::FORBIDDEN, Json(json!({ "error": why }))).into_response()
}

/// See the module docs: only this machine's own settings page may use the API.
async fn guard(State(api): State<Api>, req: Request, next: Next) -> Response {
    let headers = req.headers();
    let host = headers.get(header::HOST).and_then(|h| h.to_str().ok()).unwrap_or("");
    let allowed_hosts = [format!("127.0.0.1:{}", api.port), format!("localhost:{}", api.port)];
    if !allowed_hosts.iter().any(|h| h == host) {
        return forbidden("unexpected Host header");
    }
    if req.method() != Method::GET && req.method() != Method::HEAD {
        if let Some(origin) = headers.get(header::ORIGIN).and_then(|o| o.to_str().ok())
            && origin != format!("http://{host}")
        {
            return forbidden("cross-origin request");
        }
        let json = headers
            .get(header::CONTENT_TYPE)
            .and_then(|c| c.to_str().ok())
            .is_some_and(|c| c.starts_with("application/json"));
        if !json {
            return forbidden("changes must be sent as application/json");
        }
    }
    next.run(req).await
}

async fn status(State(api): State<Api>) -> Response {
    Json(api.shared.status.read().unwrap().clone()).into_response()
}

async fn actions(State(api): State<Api>) -> Response {
    Json(api.shared.manifests.read().unwrap().clone()).into_response()
}

async fn get_config(State(api): State<Api>) -> Response {
    Json(api.shared.config.read().unwrap().clone()).into_response()
}

async fn put_config(State(api): State<Api>, Json(value): Json<serde_json::Value>) -> Response {
    // Accepts older config versions too; they're upgraded and saved as the current one.
    let config = match Config::from_value(value) {
        Ok(c) => c,
        Err(e) => return (StatusCode::BAD_REQUEST, Json(json!({ "error": format!("{e:#}") }))).into_response(),
    };
    let (reply, rx) = oneshot::channel();
    if api.commands.send(Command::SetConfig { config, reply }).await.is_err() {
        return (StatusCode::SERVICE_UNAVAILABLE, Json(json!({ "error": "daemon is shutting down" }))).into_response();
    }
    match rx.await {
        Ok(Ok(problems)) => Json(json!({ "problems": problems })).into_response(),
        Ok(Err(e)) => (StatusCode::BAD_REQUEST, Json(json!({ "error": e }))).into_response(),
        Err(_) => (StatusCode::SERVICE_UNAVAILABLE, Json(json!({ "error": "daemon is shutting down" }))).into_response(),
    }
}

#[derive(serde::Deserialize)]
struct View {
    offset: usize,
}

async fn put_view(State(api): State<Api>, Json(view): Json<View>) -> Response {
    match api.commands.send(Command::SetView { offset: view.offset }).await {
        Ok(()) => Json(json!({ "ok": true })).into_response(),
        Err(_) => (StatusCode::SERVICE_UNAVAILABLE, Json(json!({ "error": "daemon is shutting down" }))).into_response(),
    }
}

async fn frame(State(api): State<Api>, _headers: HeaderMap) -> Response {
    let Some(frame) = api.shared.frame.lock().unwrap().clone() else {
        return (StatusCode::NOT_FOUND, "no frame rendered yet").into_response();
    };
    let jpeg = tokio::task::spawn_blocking(move || frame.encode_jpeg(frame.full_rect(), 85)).await;
    match jpeg {
        Ok(Ok(bytes)) => Response::builder()
            .header(header::CONTENT_TYPE, "image/jpeg")
            .header(header::CACHE_CONTROL, "no-store")
            .body(Body::from(bytes))
            .expect("valid response"),
        _ => (StatusCode::INTERNAL_SERVER_ERROR, "couldn't encode frame").into_response(),
    }
}
