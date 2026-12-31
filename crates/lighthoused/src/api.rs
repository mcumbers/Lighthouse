//! The local HTTP API, and the settings UI served from the same origin.
//!
//! | Route | |
//! |---|---|
//! | `GET /api/status` | device, visible column offset and count, power, skipped bindings, config path |
//! | `GET /api/actions` | every module's manifest (the action catalogue) |
//! | `GET /api/config` | the bindings config |
//! | `PUT /api/config` | save and apply a new config; returns `{ "problems": [...] }` |
//! | `PUT /api/view` | scroll the device: `{ "offset": 4 }` (how far to scroll, counting only columns that aren't pinned) |
//! | `GET /api/plugins` | each plugin: settings form, saved values, which secrets are set, state |
//! | `PUT /api/plugins/{id}/settings` | save a plugin's settings and restart it: `{ "values": {...} }` |
//! | `POST /api/open-folder` | show one of the user's folders in the system's file manager: `{ "folder": "plugins" }` or `"themes"` |
//! | `GET /api/catalog` | the plugin catalog (signature checked), with what's installed: [`crate::catalog`] |
//! | `POST /api/plugins/{id}/install` | download a plugin from the catalog (or its update) and start it |
//! | `DELETE /api/plugins/{id}` | remove a plugin installed from the catalog |
//! | `POST /api/options` | a dynamic select's choices: `{ module, action, field, settings }` |
//! | `GET /api/themes` | the screen themes (shipped and the user's), which is in use, and whether `--theme` fixed one |
//! | `POST /api/update` | the app's updater: `{ "action": "check" }` or `{ "action": "install" }` (its state is in the status) |
//! | `GET /api/frame.jpg` | the latest rendered screen, for the live preview |
//! | everything else | the settings UI (`ui/settings`) |
//!
//! **Only this user's own settings page may use it.** The config can bind "launch program",
//! so:
//! - every `/api/` request (but `show-window`, which only brings up the app's window) must
//!   carry the session key in an `X-Lighthouse-Key` header. The key is random and new each
//!   time Lighthouse starts; only the app's settings window and the link `lighthoused` prints
//!   have it. This keeps out other programs, including other users' on the same computer,
//!   which can reach 127.0.0.1 too;
//! - its `Host` must be `127.0.0.1:<port>` or `localhost:<port>` (blocks DNS rebinding, where a
//!   web page's own domain is pointed at 127.0.0.1);
//! - a request that changes something must have no `Origin`, or this one (blocks other web
//!   pages), and be `application/json` (forces a CORS preflight, which this server never
//!   approves);
//! - no other page may show this one in a frame (blocks clickjacking).

use crate::app::{Command, Shared};
use axum::Router;
use axum::body::Body;
use axum::extract::{Path, Request, State};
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
    let url = shared.settings_url(port);
    let api = Api { shared, commands, port };
    let app = Router::new()
        .route("/api/status", get(status))
        .route("/api/actions", get(actions))
        .route("/api/cards", get(cards))
        .route("/api/midi-ports", get(midi_ports))
        .route("/api/config", get(get_config).put(put_config))
        .route("/api/view", axum::routing::put(put_view))
        .route("/api/themes", get(themes))
        .route("/api/show-window", axum::routing::post(show_window))
        .route("/api/plugins", get(plugins))
        .route("/api/plugins/{id}/settings", axum::routing::put(put_plugin_settings))
        .route("/api/plugins/{id}/install", axum::routing::post(install_plugin))
        .route("/api/plugins/{id}", axum::routing::delete(remove_plugin))
        .route("/api/open-folder", axum::routing::post(open_folder))
        .route("/api/catalog", get(catalog))
        .route("/api/options", axum::routing::post(options))
        .route("/api/update", axum::routing::post(update))
        .route("/api/frame.jpg", get(frame))
        .fallback_service(ServeDir::new(ui_dir))
        .layer(middleware::from_fn_with_state(api.clone(), guard))
        .with_state(api);

    let addr = SocketAddr::from(([127, 0, 0, 1], port));
    let listener = tokio::net::TcpListener::bind(addr).await?;
    info!("settings UI: {}", url);
    axum::serve(listener, app).await?;
    Ok(())
}

fn forbidden(why: &str) -> Response {
    (StatusCode::FORBIDDEN, Json(json!({ "error": why }))).into_response()
}

/// The header the settings page sends the session key in.
const KEY_HEADER: &str = "x-lighthouse-key";

/// Compare without stopping at the first difference, so the time taken says nothing about
/// how much of a guess was right.
fn same_key(given: &[u8], key: &[u8]) -> bool {
    given.len() == key.len() && given.iter().zip(key).fold(0u8, |acc, (a, b)| acc | (a ^ b)) == 0
}

/// See the module docs: only this machine's own settings page may use the API.
async fn guard(State(api): State<Api>, req: Request, next: Next) -> Response {
    let headers = req.headers();
    let host = headers.get(header::HOST).and_then(|h| h.to_str().ok()).unwrap_or("");
    let allowed_hosts = [format!("127.0.0.1:{}", api.port), format!("localhost:{}", api.port)];
    if !allowed_hosts.iter().any(|h| h == host) {
        return forbidden("unexpected Host header");
    }
    let path = req.uri().path();
    if path.starts_with("/api/") && path != "/api/show-window" {
        let given = headers.get(KEY_HEADER).map(|v| v.as_bytes()).unwrap_or_default();
        if !same_key(given, api.shared.key.as_bytes()) {
            return (
                StatusCode::UNAUTHORIZED,
                Json(json!({ "error": "open the settings from Lighthouse (its tray menu, or the link it printed)", "locked": true })),
            )
                .into_response();
        }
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
    let mut response = next.run(req).await;
    let h = response.headers_mut();
    // Never cached: a page kept from another version may not work with this one.
    h.insert(header::CACHE_CONTROL, header::HeaderValue::from_static("no-store"));
    h.insert(header::X_FRAME_OPTIONS, header::HeaderValue::from_static("DENY"));
    h.insert(header::CONTENT_SECURITY_POLICY, header::HeaderValue::from_static("frame-ancestors 'none'"));
    h.insert(header::REFERRER_POLICY, header::HeaderValue::from_static("no-referrer"));
    response
}

async fn status(State(api): State<Api>) -> Response {
    let mut status = api.shared.status.read().unwrap().clone();
    status.modules = api.shared.plugins.read().unwrap().handles.iter().map(|h| (h.id().to_string(), h.state())).collect();
    Json(status).into_response()
}

fn unavailable() -> Response {
    (StatusCode::SERVICE_UNAVAILABLE, Json(json!({ "error": "daemon is shutting down" }))).into_response()
}

/// Every plugin with its settings form and current values. Secrets are never sent back, only
/// whether one is stored.
async fn plugins(State(api): State<Api>) -> Response {
    let saved = api.shared.config.read().unwrap().as_ref().map(|c| c.modules.clone()).unwrap_or_default();
    let p = api.shared.plugins.read().unwrap();
    // Plugins in the install folder can be removed; the shipped ones can only be switched off.
    let removable = |dir: Option<&std::path::Path>| match (&p.install_dir, dir) {
        (Some(install), Some(dir)) => dir.parent() == Some(install.as_path()),
        _ => false,
    };
    let mut list: Vec<_> = p
        .handles
        .iter()
        .map(|h| {
            let m = h.manifest();
            let secrets: serde_json::Map<String, serde_json::Value> = m
                .settings
                .iter()
                .filter(|f| f.get("type").and_then(|t| t.as_str()) == Some("secret"))
                .filter_map(|f| f.get("key").and_then(|k| k.as_str()))
                .map(|k| (k.to_string(), json!(p.secrets_set.get(h.id()).is_some_and(|s| s.contains(k)))))
                .collect();
            json!({
                "id": m.id,
                "name": m.name,
                "version": m.version,
                "folder": h.dir().map(|d| d.display().to_string()),
                "settings": m.settings,
                "values": saved.get(h.id()).cloned().unwrap_or_else(|| json!({})),
                "secrets": secrets,
                "state": h.state(),
                "enabled": true,
                "removable": removable(h.dir()),
            })
        })
        .collect();
    list.extend(p.disabled.iter().map(|spec| {
        json!({
            "id": spec.manifest.id,
            "name": spec.manifest.name,
            "version": spec.manifest.version,
            "folder": spec.dir.display().to_string(),
            "settings": [],
            "values": {},
            "secrets": {},
            "state": null,
            "enabled": false,
            "removable": removable(Some(&spec.dir)),
        })
    }));
    list.sort_by(|a, b| a["name"].as_str().cmp(&b["name"].as_str()));
    let folder = p.install_dir.as_ref().map(|f| f.display().to_string());
    Json(json!({ "plugins": list, "problems": p.problems, "folder": folder })).into_response()
}

/// The folders the settings page can open (never a path of its choosing).
#[derive(serde::Deserialize)]
#[serde(rename_all = "lowercase")]
enum UserFolder {
    Plugins,
    Themes,
}

#[derive(serde::Deserialize)]
struct OpenFolder {
    folder: UserFolder,
}

/// Show the user's plugins or themes folder in the system's file manager.
async fn open_folder(State(api): State<Api>, Json(body): Json<OpenFolder>) -> Response {
    let dir = match body.folder {
        UserFolder::Plugins => api.shared.plugins.read().unwrap().install_dir.clone(),
        UserFolder::Themes => api.shared.themes.lock().unwrap().user_folder().cloned(),
    };
    let Some(dir) = dir else {
        return (StatusCode::NOT_FOUND, Json(json!({ "error": "there's no such folder here" }))).into_response();
    };
    let opened = tokio::task::spawn_blocking(move || {
        std::fs::create_dir_all(&dir)?; // it may have been deleted since the start
        // Windows can't open a path with mixed slashes, as `--config C:/…` gives.
        open::that_detached(std::path::absolute(&dir)?)
    });
    match opened.await {
        Ok(Ok(())) => Json(json!({ "ok": true })).into_response(),
        Ok(Err(e)) => (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({ "error": e.to_string() }))).into_response(),
        Err(_) => unavailable(),
    }
}

#[derive(serde::Deserialize)]
struct PluginSettings {
    values: serde_json::Map<String, serde_json::Value>,
}

async fn put_plugin_settings(State(api): State<Api>, Path(id): Path<String>, Json(body): Json<PluginSettings>) -> Response {
    let (reply, rx) = oneshot::channel();
    if api.commands.send(Command::SetModuleSettings { module: id, values: body.values, reply }).await.is_err() {
        return unavailable();
    }
    match rx.await {
        Ok(Ok(())) => Json(json!({ "ok": true })).into_response(),
        Ok(Err(e)) => (StatusCode::BAD_REQUEST, Json(json!({ "error": e }))).into_response(),
        Err(_) => unavailable(),
    }
}

/// The catalog, each entry with what's installed of it: `installed` (version, or null),
/// `update` (a newer version is out), `compatible`, and `available` (there's a download for
/// this platform).
async fn catalog(State(api): State<Api>) -> Response {
    let catalog = match crate::catalog::fetch().await {
        Ok(c) => c,
        Err(e) => return (StatusCode::BAD_GATEWAY, Json(json!({ "error": format!("{e:#}") }))).into_response(),
    };
    let installed: std::collections::BTreeMap<String, String> = {
        let p = api.shared.plugins.read().unwrap();
        p.handles
            .iter()
            .map(|h| (h.id().to_string(), h.manifest().version.clone()))
            .chain(p.disabled.iter().map(|s| (s.manifest.id.clone(), s.manifest.version.clone())))
            .collect()
    };
    let list: Vec<_> = catalog
        .plugins
        .iter()
        .map(|e| {
            let have = installed.get(&e.id);
            let mut v = json!(e);
            v["installed"] = json!(have);
            v["update"] = json!(have.is_some_and(|h| crate::catalog::newer(&e.version, h)));
            v["compatible"] = json!(e.compatible());
            v["available"] = json!(e.download().is_some());
            v
        })
        .collect();
    Json(json!({ "plugins": list, "platform": crate::catalog::platform() })).into_response()
}

/// Download a plugin from the catalog (checked against it), then have the main loop install
/// and start it.
async fn install_plugin(State(api): State<Api>, Path(id): Path<String>) -> Response {
    let bad = |e: String| (StatusCode::BAD_REQUEST, Json(json!({ "error": e }))).into_response();
    let archive = async {
        let catalog = crate::catalog::fetch().await?;
        let entry = catalog.plugins.iter().find(|e| e.id == id).ok_or_else(|| anyhow::anyhow!("{id} isn't in the catalog"))?;
        anyhow::ensure!(entry.compatible(), "{} needs a newer Lighthouse", entry.name);
        crate::catalog::download(entry).await
    }
    .await;
    let archive = match archive {
        Ok(a) => a,
        Err(e) => return bad(format!("{e:#}")),
    };
    let (reply, rx) = oneshot::channel();
    if api.commands.send(Command::InstallPlugin { id, archive, reply }).await.is_err() {
        return unavailable();
    }
    match rx.await {
        Ok(Ok(())) => Json(json!({ "ok": true })).into_response(),
        Ok(Err(e)) => bad(e),
        Err(_) => unavailable(),
    }
}

async fn remove_plugin(State(api): State<Api>, Path(id): Path<String>) -> Response {
    let (reply, rx) = oneshot::channel();
    if api.commands.send(Command::RemovePlugin { id, reply }).await.is_err() {
        return unavailable();
    }
    match rx.await {
        Ok(Ok(())) => Json(json!({ "ok": true })).into_response(),
        Ok(Err(e)) => (StatusCode::BAD_REQUEST, Json(json!({ "error": e }))).into_response(),
        Err(_) => unavailable(),
    }
}

#[derive(serde::Deserialize)]
struct OptionsRequest {
    module: String,
    action: String,
    field: String,
    #[serde(default)]
    settings: serde_json::Value,
}

/// Ask a plugin for a `"options": "dynamic"` field's choices.
async fn options(State(api): State<Api>, Json(req): Json<OptionsRequest>) -> Response {
    let handle = api.shared.plugins.read().unwrap().handles.iter().find(|h| h.id() == req.module).cloned();
    let Some(handle) = handle else {
        return (StatusCode::NOT_FOUND, Json(json!({ "error": format!("no plugin {:?}", req.module) }))).into_response();
    };
    match handle.options(&req.action, &req.field, req.settings).await {
        Ok(items) => Json(items).into_response(),
        Err(e) => (StatusCode::BAD_GATEWAY, Json(json!({ "error": e }))).into_response(),
    }
}

/// The MIDI ports there are now, for Mackie Control mode's settings.
async fn midi_ports() -> Response {
    let (inputs, outputs) = tokio::task::spawn_blocking(lighthouse_mackie::port_names).await.unwrap_or_default();
    Json(json!({ "inputs": inputs, "outputs": outputs, "virtual": cfg!(unix).then_some(lighthouse_mackie::VIRTUAL_PORT) }))
        .into_response()
}

/// The card types the screen can show (Lighthouse's own, then plugins'), with their sizes and settings forms.
async fn cards(State(api): State<Api>) -> Response {
    use lighthouse_actions::cards::{card_types, plugin_card_types};
    let mut types = card_types();
    types.extend(api.shared.manifests.read().unwrap().iter().flat_map(plugin_card_types));
    Json(types).into_response()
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

/// The screen themes, looked for afresh each time (so a theme dropped into the user's
/// folder shows up without a restart).
async fn themes(State(api): State<Api>) -> Response {
    let picker = api.shared.themes.lock().unwrap();
    let list = crate::themes::discover(&picker.folders);
    let user_folder = picker.user_folder().map(|p| p.display().to_string());
    Json(json!({
        "themes": list,
        "current": picker.current(),
        "fixed": picker.fixed.is_some(),
        "user_folder": user_folder,
    }))
    .into_response()
}

/// Bring up the Lighthouse app's settings window (when the daemon runs inside the app).
async fn show_window(State(api): State<Api>) -> Response {
    match &*api.shared.show_window.lock().unwrap() {
        Some(show) => {
            show();
            Json(json!({ "ok": true })).into_response()
        }
        None => (StatusCode::NOT_FOUND, Json(json!({ "error": "no settings window here" }))).into_response(),
    }
}

#[derive(serde::Deserialize)]
struct UpdateBody {
    action: String,
}

/// Ask the Lighthouse app's updater to check for, or install, a new version.
async fn update(State(api): State<Api>, Json(body): Json<UpdateBody>) -> Response {
    let request = match body.action.as_str() {
        "check" => crate::app::UpdateRequest::Check,
        "install" => crate::app::UpdateRequest::Install,
        _ => return (StatusCode::BAD_REQUEST, Json(json!({ "error": "action must be check or install" }))).into_response(),
    };
    match &*api.shared.updater.lock().unwrap() {
        Some(send) => {
            send(request);
            Json(json!({ "ok": true })).into_response()
        }
        None => (StatusCode::NOT_FOUND, Json(json!({ "error": "this copy of Lighthouse doesn't update itself" }))).into_response(),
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
            .body(Body::from(bytes))
            .expect("valid response"),
        _ => (StatusCode::INTERNAL_SERVER_ERROR, "couldn't encode frame").into_response(),
    }
}
