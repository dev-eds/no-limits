use std::net::{IpAddr, SocketAddr, ToSocketAddrs};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use axum::body::Body;
use axum::extract::{ConnectInfo, Path as PathParam, Query, State};
use axum::http::{header, HeaderMap, HeaderValue, Method, StatusCode, Uri};
use axum::response::{IntoResponse, Redirect, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::config::{self, AppConfig};
use crate::dns::DnsController;
use crate::domains;
use crate::net;
use crate::payloads;
use crate::wobkot;

// Per-file payload actions (download/send) live under /api/payloads.
// The desktop UI uses the PS5-style dark/aurora theme from the site assets,
// including the console-home view mode.
const INDEX_HTML: &str = include_str!("../../site/index.html");
// (rebuild marker: served UI snapshot v33)
const APPS_JS: &str = include_str!("../../site/apps.js");
const LOCAL_JS: &str = include_str!("../../site/local.js");
const LOCAL_CSS: &str = include_str!("../../site/local.css");
const FAVICON_SVG: &str = include_str!("../../site/favicon.svg");

pub struct AppState {
    pub config_path: PathBuf,
    pub config: Mutex<AppConfig>,
    pub dns: Arc<DnsController>,
    pub http_port: u16,
    pub http_desired_port: u16,
    pub http_bind: String,
    pub https_port: u16,
    pub https_desired_port: u16,
    pub https_enabled: bool,
    pub https_note: Option<String>,
    pub firewall_dns: AtomicBool,
    pub wobkot_dir: PathBuf,
    pub payloads: Arc<payloads::Payloads>,
    pub started_at: u64,
    pub warnings: Mutex<Vec<String>>,
}

pub fn router(state: Arc<AppState>) -> Router {
    Router::new()
        .route("/", get(index))
        .route("/index.html", get(index))
        .route("/apps.js", get(apps_js))
        .route("/local.js", get(local_js))
        .route("/local.css", get(local_css))
        .route("/favicon.svg", get(favicon))
        .route("/wobkot", get(wobkot_index))
        .route("/wobkot/", get(wobkot_index))
        .route("/wobkot/{*path}", get(wobkot_file))
        .route("/api/status", get(api_status))
        .route("/api/elfldr", get(api_elfldr))
        .route("/api/wobkot/status", get(api_wobkot_status))
        .route("/api/payloads", get(api_payloads))
        .route("/api/payloads/refresh", post(api_payloads_refresh))
        .route("/api/payloads/launch", post(api_payloads_launch))
        .route("/api/payloads/settings", post(api_payloads_settings))
        .route(
            "/api/apps/install",
            get(api_apps_install_plan).post(api_apps_install),
        )
        .route("/api/apps/manager", get(api_apps_manager))
        .route("/api/apps/run", post(api_apps_run))
        .route("/api/apps/catalog", get(api_apps_catalog))
        .route("/api/apps/install-payload", post(api_apps_install_payload))
        .route("/api/apps/icons", get(api_apps_icons))
        .route("/api/dns/toggle", post(api_dns_toggle))
        .route("/api/dns/log", get(api_dns_log))
        .route("/api/dns/log/clear", post(api_dns_log_clear))
        .route("/api/dns/test", post(api_dns_test))
        .fallback(spa_fallback)
        .with_state(state)
}

async fn index(headers: HeaderMap, uri: Uri) -> Response {
    let ua = headers
        .get(header::USER_AGENT)
        .and_then(|value| value.to_str().ok())
        .unwrap_or("");

    let query = uri.query().unwrap_or("");
    let mut force_ps = false;
    let mut force_wobkot = false;

    for pair in query.split('&') {
        match pair {
            "ps5=1" => force_ps = true,
            "wobkot=force" => force_wobkot = true,
            _ => {}
        }
    }

    let is_ps5 = force_ps || is_playstation_ua(ua);
    eprintln!(
        "[hub] GET / ps5={} force={} ua={:?}",
        is_ps5,
        force_wobkot,
        ua.chars().take(180).collect::<String>()
    );

    if is_ps5 {
        // A PlayStation browser never sees the desktop app menu. It always
        // lands on the exploit page, which checks the jailbreak state and
        // stays there with a success or error screen. This is intentional even
        // for ?wobkot=done or ?wobkot=off requests.
        let target = match (force_wobkot, force_ps) {
            (true, true) => "/wobkot/?force=1&ps5=1",
            (true, false) => "/wobkot/?force=1",
            (false, true) => "/wobkot/?ps5=1",
            (false, false) => "/wobkot/",
        };
        let mut response = Redirect::to(target).into_response();
        response.headers_mut().insert(
            header::CACHE_CONTROL,
            HeaderValue::from_static("no-store, no-cache, must-revalidate, max-age=0"),
        );
        response
            .headers_mut()
            .insert(header::PRAGMA, HeaderValue::from_static("no-cache"));
        response
    } else {
        asset(INDEX_HTML, "text/html; charset=utf-8")
    }
}

fn is_playstation_ua(ua: &str) -> bool {
    ua.to_ascii_lowercase().contains("playstation")
}

async fn apps_js() -> Response {
    asset(APPS_JS, "application/javascript; charset=utf-8")
}

async fn local_js() -> Response {
    asset(LOCAL_JS, "application/javascript; charset=utf-8")
}

async fn local_css() -> Response {
    asset(LOCAL_CSS, "text/css; charset=utf-8")
}

async fn favicon() -> Response {
    asset(FAVICON_SVG, "image/svg+xml")
}

async fn wobkot_index(State(state): State<Arc<AppState>>) -> Response {
    wobkot_response(&state, "index.html")
}

async fn wobkot_file(
    State(state): State<Arc<AppState>>,
    PathParam(path): PathParam<String>,
) -> Response {
    wobkot_response(&state, &path)
}

fn wobkot_response(state: &AppState, rel: &str) -> Response {
    match wobkot::read_asset(&state.wobkot_dir, rel) {
        Some(bytes) => binary_response(bytes, wobkot::content_type(rel)),
        None => (
            StatusCode::NOT_FOUND,
            [(header::CONTENT_TYPE, "text/plain; charset=utf-8")],
            format!(
                "Missing wobkot asset: {rel}\n\
                 Payload folder: {}\n\
                 PS5: src/ps5/pldmgr.elf, src/ps5/elfldr.elf\n\
                 PS4: src/ps4/payload.bin\n",
                state.wobkot_dir.display()
            ),
        )
            .into_response(),
    }
}

fn binary_response(bytes: Vec<u8>, content_type: &'static str) -> Response {
    Response::builder()
        .header(header::CONTENT_TYPE, content_type)
        .header(
            header::CACHE_CONTROL,
            "no-store, no-cache, must-revalidate, max-age=0",
        )
        .header(header::PRAGMA, "no-cache")
        .header(header::EXPIRES, "0")
        .body(Body::from(bytes))
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
}

async fn api_wobkot_status(State(state): State<Arc<AppState>>) -> Json<Value> {
    Json(json!(wobkot::status(&state.wobkot_dir)))
}

/// Probe only elfldr's payload port (9021) on the requesting console. This is
/// the persistent cross-session jailbreak signal: a successful jailbreak leaves
/// elfldr listening there even when a new browser process starts.
async fn api_elfldr(ConnectInfo(client): ConnectInfo<SocketAddr>) -> Json<Value> {
    let ip = client.ip();
    let allowed = match ip {
        IpAddr::V4(v4) => v4.is_loopback() || v4.is_private() || v4.is_link_local(),
        IpAddr::V6(v6) => v6.is_loopback(),
    };

    if !allowed {
        return Json(json!({
            "listening": false,
            "port": 9021,
            "client": ip.to_string(),
            "error": "only private/loopback clients are probed",
        }));
    }

    let addr = SocketAddr::new(ip, 9021);
    let listening = tokio::time::timeout(
        Duration::from_millis(600),
        tokio::net::TcpStream::connect(addr),
    )
    .await
    .ok()
    .and_then(|result| result.ok())
    .is_some();

    Json(json!({
        "listening": listening,
        "port": 9021,
        "client": ip.to_string(),
    }))
}

async fn api_payloads(State(state): State<Arc<AppState>>) -> Json<Value> {
    let cfg = state
        .config
        .lock()
        .map(|cfg| cfg.payloads.clone())
        .unwrap_or_default();
    let payloads = Arc::clone(&state.payloads);

    match tokio::task::spawn_blocking(move || payloads.status(&cfg)).await {
        Ok(status) => Json(json!(status)),
        Err(err) => Json(json!({
            "error": format!("payload status task failed: {err}"),
        })),
    }
}

#[derive(Deserialize)]
struct PayloadLaunchRequest {
    #[serde(default)]
    file: Option<String>,
    #[serde(default)]
    console: Option<String>,
    #[serde(default)]
    send_shortcut: Option<bool>,
}

async fn api_payloads_launch(
    State(state): State<Arc<AppState>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    Json(request): Json<PayloadLaunchRequest>,
) -> Json<Value> {
    // A named file sends exactly that payload. Without one the legacy
    // behaviour is kept: the shortcut installer, then Payload Manager.
    let requested = match request
        .file
        .as_deref()
        .map(str::trim)
        .filter(|file| !file.is_empty())
    {
        Some(file) => match payloads::Kind::from_file_name(file) {
            Some(kind) => Some(kind),
            None => {
                return Json(json!({
                    "ok": false,
                    "error": format!("only ELF payloads can be sent (got {file})"),
                }));
            }
        },
        None => None,
    };

    // The console browser uses its own peer address. Requests from the Tauri
    // window arrive over loopback and must name the console explicitly.
    let console = match request_console(peer, request.console.as_deref()) {
        Ok(console) => console,
        Err(err) => {
            return Json(json!({
                "ok": false,
                "error": err,
            }));
        }
    };

    if let Some(kind) = requested {
        return match state.payloads.request_send(console, kind) {
            Ok(message) => Json(json!({
                "ok": true,
                "console": console.to_string(),
                "file": kind.file_name(),
                "message": message,
            })),
            Err(err) => Json(json!({
                "ok": false,
                "error": err,
            })),
        };
    }

    let send_shortcut = request.send_shortcut.unwrap_or_else(|| {
        state
            .config
            .lock()
            .map(|cfg| cfg.payloads.send_shortcut)
            .unwrap_or(true)
    });

    match state.payloads.request_launch(console, send_shortcut) {
        Ok(message) => Json(json!({
            "ok": true,
            "console": console.to_string(),
            "message": message,
            "sendShortcut": send_shortcut,
        })),
        Err(err) => Json(json!({
            "ok": false,
            "error": err,
        })),
    }
}

#[derive(Deserialize)]
struct PayloadSettingsRequest {
    #[serde(default)]
    send_shortcut: Option<bool>,
}

async fn api_payloads_settings(
    State(state): State<Arc<AppState>>,
    Json(request): Json<PayloadSettingsRequest>,
) -> Json<Value> {
    let cfg = {
        let mut guard = match state.config.lock() {
            Ok(guard) => guard,
            Err(_) => {
                return Json(json!({
                    "ok": false,
                    "error": "internal configuration lock failed",
                }));
            }
        };
        if let Some(value) = request.send_shortcut {
            guard.payloads.send_shortcut = value;
        }
        guard.clone()
    };

    if let Err(err) = config::save(&state.config_path, &cfg) {
        if let Ok(mut warnings) = state.warnings.lock() {
            warnings.push(format!("could not save payload settings: {err}"));
        }
    }

    Json(json!({
        "ok": true,
        "sendShortcut": cfg.payloads.send_shortcut,
    }))
}

/// Resolve the console address: the peer for console-browser requests, or the
/// explicit host for loopback (desktop) requests.
fn request_console(peer: SocketAddr, requested: Option<&str>) -> Result<IpAddr, String> {
    if peer.ip().is_loopback() {
        requested
            .map(str::trim)
            .and_then(|value| {
                value.parse::<IpAddr>().ok().or_else(|| {
                    (value, 0)
                        .to_socket_addrs()
                        .ok()
                        .and_then(|mut addresses| addresses.next().map(|address| address.ip()))
                })
            })
            .ok_or_else(|| "loopback requests must include the console address".to_string())
    } else {
        Ok(peer.ip())
    }
}

#[derive(Deserialize)]
struct AppPlanQuery {
    port: u16,
}

async fn api_apps_install_plan(
    State(state): State<Arc<AppState>>,
    Query(query): Query<AppPlanQuery>,
) -> Json<Value> {
    match state.payloads.app_source(query.port) {
        Some(source) => Json(json!({
            "ok": true,
            "configured": !source.repo.trim().is_empty(),
            "repo": source.repo,
            "asset": source.asset,
            "tag": source.tag,
            "elf": source.elf,
            "name": source.name,
        })),
        None => Json(json!({
            "ok": true,
            "configured": false,
            "repo": null,
            "asset": null,
            "elf": null,
            "name": null,
        })),
    }
}

#[derive(Deserialize)]
struct AppInstallRequest {
    port: u16,
    #[serde(default)]
    manager_port: Option<u16>,
    #[serde(default)]
    console: Option<String>,
}async fn api_apps_install(
    State(state): State<Arc<AppState>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    Json(request): Json<AppInstallRequest>,
) -> Json<Value> {
    let console = match request_console(peer, request.console.as_deref()) {
        Ok(console) => console,
        Err(err) => {
            return Json(json!({
                "ok": false,
                "error": err,
            }));
        }
    };
    let manager_port = request.manager_port.unwrap_or(8084);
    let payloads = Arc::clone(&state.payloads);
    let outcome = tokio::task::spawn_blocking(move || {
        payloads.install_app(console, request.port, manager_port)
    })
    .await;

    match outcome {
        Ok(Ok(message)) => Json(json!({ "ok": true, "message": message })),
        Ok(Err(err)) => Json(json!({ "ok": false, "error": err })),
        Err(err) => Json(json!({
            "ok": false,
            "error": format!("app install task failed: {err}"),
        })),
    }
}

#[derive(Deserialize)]
struct ManagerQuery {
    #[serde(default)]
    console: Option<String>,
    #[serde(default)]
    port: Option<u16>,
}async fn api_apps_manager(
    State(state): State<Arc<AppState>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    Query(query): Query<ManagerQuery>,
) -> Json<Value> {
    let console = match request_console(peer, query.console.as_deref()) {
        Ok(console) => console,
        Err(err) => {
            return Json(json!({ "ok": false, "error": err, "items": [] }));
        }
    };
    let manager_port = query.port.unwrap_or(8084);
    let payloads = Arc::clone(&state.payloads);
    let outcome = tokio::task::spawn_blocking(move || {
        payloads.list_manager_payloads(console, manager_port)
    })
    .await;

    match outcome {
        Ok(Ok(items)) => Json(json!({ "ok": true, "items": items })),
        Ok(Err(err)) => Json(json!({ "ok": false, "error": err, "items": [] })),
        Err(err) => Json(json!({
            "ok": false,
            "error": format!("payload list task failed: {err}"),
            "items": [],
        })),
    }
}

async fn api_apps_icons(State(state): State<Arc<AppState>>) -> Json<Value> {
    let icons = state.payloads.icons();
    Json(json!({
        "ok": true,
        "apps": icons.get("apps").cloned().unwrap_or_else(|| json!({})),
    }))
}

async fn api_apps_catalog(State(state): State<Arc<AppState>>) -> Json<Value> {    let payloads = Arc::clone(&state.payloads);
    let outcome = tokio::task::spawn_blocking(move || payloads.catalog()).await;
    match outcome {
        Ok(Ok(items)) => Json(json!({ "ok": true, "items": items })),
        Ok(Err(err)) => Json(json!({ "ok": false, "error": err, "items": [] })),
        Err(err) => Json(json!({
            "ok": false,
            "error": format!("payload catalog task failed: {err}"),
            "items": [],
        })),
    }
}

#[derive(Deserialize)]
struct CatalogInstallRequest {
    id: String,
    #[serde(default)]
    manager_port: Option<u16>,
    #[serde(default)]
    console: Option<String>,
}

async fn api_apps_install_payload(
    State(state): State<Arc<AppState>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    Json(request): Json<CatalogInstallRequest>,
) -> Json<Value> {
    let console = match request_console(peer, request.console.as_deref()) {
        Ok(console) => console,
        Err(err) => {
            return Json(json!({ "ok": false, "error": err }));
        }
    };
    let manager_port = request.manager_port.unwrap_or(8084);
    let payloads = Arc::clone(&state.payloads);
    let id = request.id;
    let outcome = tokio::task::spawn_blocking(move || {
        payloads.install_catalog_payload(console, manager_port, &id)
    })
    .await;

    match outcome {
        Ok(Ok(message)) => Json(json!({ "ok": true, "message": message })),
        Ok(Err(err)) => Json(json!({ "ok": false, "error": err })),
        Err(err) => Json(json!({
            "ok": false,
            "error": format!("payload install task failed: {err}"),
        })),
    }
}

#[derive(Deserialize)]
struct AppRunRequest {
    slot: String,
    #[serde(default)]
    manager_port: Option<u16>,
    #[serde(default)]
    console: Option<String>,
}

async fn api_apps_run(
    State(state): State<Arc<AppState>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    Json(request): Json<AppRunRequest>,
) -> Json<Value> {
    let console = match request_console(peer, request.console.as_deref()) {
        Ok(console) => console,
        Err(err) => {
            return Json(json!({ "ok": false, "error": err }));
        }
    };
    let manager_port = request.manager_port.unwrap_or(8084);
    let payloads = Arc::clone(&state.payloads);
    let slot = request.slot;
    let outcome = tokio::task::spawn_blocking(move || {
        payloads.run_manager_payload(console, manager_port, &slot)
    })
    .await;

    match outcome {
        Ok(Ok(message)) => Json(json!({ "ok": true, "message": message })),
        Ok(Err(err)) => Json(json!({ "ok": false, "error": err })),
        Err(err) => Json(json!({
            "ok": false,
            "error": format!("payload run task failed: {err}"),
        })),
    }
}

#[derive(Deserialize)]
struct PayloadRefreshRequest {
    #[serde(default)]
    pldmgr: Option<String>,
    #[serde(default)]
    elfldr: Option<String>,
    #[serde(default)]
    file: Option<String>,
    #[serde(default)]
    version: Option<String>,
}

async fn api_payloads_refresh(
    State(state): State<Arc<AppState>>,
    Json(request): Json<PayloadRefreshRequest>,
) -> Json<Value> {
    let single = match request
        .file
        .as_deref()
        .map(str::trim)
        .filter(|file| !file.is_empty())
    {
        Some(file) => match payloads::Kind::from_file_name(file) {
            Some(kind) => Some(kind),
            None => {
                return Json(json!({
                    "ok": false,
                    "error": format!("unknown payload file: {file}"),
                }));
            }
        },
        None => None,
    };

    let cfg = {
        let guard = match state.config.lock() {
            Ok(guard) => guard,
            Err(_) => {
                return Json(json!({
                    "ok": false,
                    "error": "internal configuration lock failed",
                }));
            }
        };
        let mut cfg = guard.clone();
        if single.is_some() {
            if let Some(value) = request.version.as_deref() {
                match single {
                    Some(payloads::Kind::Pldmgr) => {
                        cfg.payloads.pldmgr = payloads::normalize_selection(value)
                    }
                    Some(payloads::Kind::Elfldr) => {
                        cfg.payloads.elfldr = payloads::normalize_selection(value)
                    }
                    _ => {}
                }
            }
        } else {
            if let Some(value) = request.pldmgr {
                cfg.payloads.pldmgr = payloads::normalize_selection(&value);
            }
            if let Some(value) = request.elfldr {
                cfg.payloads.elfldr = payloads::normalize_selection(&value);
            }
        }
        cfg
    };

    let payloads = Arc::clone(&state.payloads);
    let payload_cfg = cfg.payloads.clone();
    let outcome = tokio::task::spawn_blocking(move || {
        let result = match single {
            Some(kind) => payloads.refresh_one(&payload_cfg, kind),
            None => payloads.refresh(&payload_cfg),
        };
        let status = payloads.status(&payload_cfg);
        (result, status)
    })
    .await;

    match outcome {
        Ok((Ok(()), status)) => {
            if let Ok(mut guard) = state.config.lock() {
                guard.payloads = cfg.payloads.clone();
            }
            if let Err(err) = config::save(&state.config_path, &cfg) {
                if let Ok(mut warnings) = state.warnings.lock() {
                    warnings.push(format!("could not save payload selection: {err}"));
                }
            }
            Json(json!({
                "ok": true,
                "error": null,
                "payloads": status,
            }))
        }
        Ok((Err(err), status)) => Json(json!({
            "ok": false,
            "error": err,
            "payloads": status,
        })),
        Err(err) => Json(json!({
            "ok": false,
            "error": format!("payload download task failed: {err}"),
        })),
    }
}

fn asset(body: &'static str, content_type: &'static str) -> Response {
    let mut response = body.into_response();
    let headers = response.headers_mut();
    headers.insert(header::CONTENT_TYPE, HeaderValue::from_static(content_type));
    headers.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("no-store, no-cache, must-revalidate, max-age=0"),
    );
    headers.insert(header::PRAGMA, HeaderValue::from_static("no-cache"));
    headers.insert(header::EXPIRES, HeaderValue::from_static("0"));
    response
}

async fn not_found() -> Response {
    (
        StatusCode::NOT_FOUND,
        [(header::CONTENT_TYPE, "text/plain; charset=utf-8")],
        "Not found",
    )
        .into_response()
}

/// PlayStation manuals and other PSN paths are resolved to this machine by the
/// DNS server. Those paths do not exist in the hub, so document requests are
/// sent back to the root as if the URL had no path.
async fn spa_fallback(method: Method, headers: HeaderMap, uri: Uri) -> Response {
    if method != Method::GET && method != Method::HEAD {
        return not_found().await;
    }

    let path = uri.path();
    if path.starts_with("/api/") {
        return not_found().await;
    }

    let accept = headers
        .get(header::ACCEPT)
        .and_then(|value| value.to_str().ok())
        .unwrap_or("");
    let dest = headers
        .get("sec-fetch-dest")
        .and_then(|value| value.to_str().ok())
        .unwrap_or("");

    let is_document =
        accept.to_ascii_lowercase().contains("text/html") || dest.eq_ignore_ascii_case("document");
    let extension = path
        .rsplit('/')
        .next()
        .unwrap_or("")
        .rsplit_once('.')
        .map(|(_, extension)| extension.to_ascii_lowercase());
    let is_asset = matches!(
        extension.as_deref(),
        Some(
            "js" | "css"
                | "png"
                | "jpg"
                | "jpeg"
                | "webp"
                | "gif"
                | "svg"
                | "ico"
                | "woff"
                | "woff2"
                | "ttf"
                | "map"
                | "bin"
                | "elf"
                | "pem"
                | "json"
                | "wasm"
        )
    );

    if is_document || !is_asset {
        return Redirect::to("/").into_response();
    }

    not_found().await
}

async fn api_status(State(state): State<Arc<AppState>>) -> Json<Value> {
    let cfg = state
        .config
        .lock()
        .map(|cfg| cfg.clone())
        .unwrap_or_default();

    let dns_status = state.dns.status();
    let resolved_target = net::resolve_target(&cfg.dns.target);
    let target = if dns_status.running {
        dns_status.target.clone()
    } else {
        resolved_target.to_string()
    };
    let lan_ip = net::detect_lan_ipv4();
    let lan_url = match state.http_bind.as_str() {
        "0.0.0.0" | "auto" | "::" | "" => {
            lan_ip.map(|ip| url_for(&ip.to_string(), state.http_port))
        }
        bind => lan_ip
            .filter(|ip| ip.to_string() == bind)
            .map(|ip| url_for(&ip.to_string(), state.http_port)),
    };
    let https_url = if state.https_enabled {
        Some(https_url(&state.http_bind, state.https_port))
    } else {
        None
    };
    let https_lan_url = if state.https_enabled {
        match state.http_bind.as_str() {
            "0.0.0.0" | "auto" | "::" | "" => {
                lan_ip.map(|ip| https_url_for(&ip.to_string(), state.https_port))
            }
            bind => lan_ip
                .filter(|ip| ip.to_string() == bind)
                .map(|ip| https_url_for(&ip.to_string(), state.https_port)),
        }
    } else {
        None
    };

    let rules: Vec<Value> = domains::OVERRIDE_MASKS
        .iter()
        .map(|mask| json!({ "mask": mask, "target": target }))
        .collect();

    let warnings = state
        .warnings
        .lock()
        .map(|warnings| warnings.clone())
        .unwrap_or_default();

    Json(json!({
        "app": {
            "version": env!("CARGO_PKG_VERSION"),
            "name": "PS5 Payload Hub",
            "startedAt": state.started_at,
            "warnings": warnings,
        },
        "http": {
            "port": state.http_port,
            "desiredPort": state.http_desired_port,
            "bind": state.http_bind,
            "url": http_url(&state.http_bind, state.http_port),
            "lanUrl": lan_url,
            "httpsEnabled": state.https_enabled,
            "httpsPort": state.https_port,
            "httpsDesiredPort": state.https_desired_port,
            "httpsUrl": https_url,
            "httpsLanUrl": https_lan_url,
            "httpsNote": state.https_note,
        },
        "dns": dns_status,
        "wobkot": wobkot::status(&state.wobkot_dir),
        "firewall": {
            "dnsRulesPresent": state.firewall_dns.load(Ordering::Relaxed),
        },
        "config": {
            "path": state.config_path.display().to_string(),
            "httpPort": cfg.http.port,
            "httpBind": cfg.http.bind,
            "dnsPort": cfg.dns.port,
            "dnsBind": cfg.dns.bind,
            "dnsTarget": cfg.dns.target,
            "resolvedTarget": resolved_target.to_string(),
        },
        "rules": rules,
        "exceptions": domains::EXCEPTIONS,
        "redirectTarget": target,
    }))
}

#[derive(Deserialize)]
struct ToggleRequest {
    enabled: bool,
}

async fn api_dns_toggle(
    State(state): State<Arc<AppState>>,
    Json(request): Json<ToggleRequest>,
) -> Json<Value> {
    let (cfg, saved) = {
        let mut guard = match state.config.lock() {
            Ok(guard) => guard,
            Err(_) => {
                return Json(json!({
                    "ok": false,
                    "error": "internal configuration lock failed",
                    "dns": state.dns.status(),
                }));
            }
        };
        guard.dns.enabled = request.enabled;
        (guard.dns.clone(), guard.clone())
    };

    if let Err(err) = config::save(&state.config_path, &saved) {
        if let Ok(mut warnings) = state.warnings.lock() {
            warnings.push(format!("could not save configuration: {err}"));
        }
    }

    let controller = Arc::clone(&state.dns);
    let outcome = tokio::task::spawn_blocking(move || {
        if request.enabled {
            controller.start(&cfg).map(|_| ())
        } else {
            controller.stop();
            Ok(())
        }
    })
    .await;

    let mut error = None;
    match outcome {
        Ok(Ok(())) => {}
        Ok(Err(err)) => error = Some(err),
        Err(err) => error = Some(format!("DNS worker failed: {err}")),
    }

    if error.is_some() {
        if let Ok(mut guard) = state.config.lock() {
            guard.dns.enabled = false;
        }
        let current = state
            .config
            .lock()
            .map(|cfg| cfg.clone())
            .unwrap_or_default();
        let _ = config::save(&state.config_path, &current);
    }

    Json(json!({
        "ok": error.is_none(),
        "error": error,
        "dns": state.dns.status(),
    }))
}

async fn api_dns_log(State(state): State<Arc<AppState>>) -> Json<Value> {
    Json(json!({
        "entries": state.dns.log(),
        "queries": state.dns.status().queries,
    }))
}

async fn api_dns_log_clear(State(state): State<Arc<AppState>>) -> Json<Value> {
    state.dns.clear_log();
    Json(json!({ "ok": true }))
}

#[derive(Deserialize)]
struct TestRequest {
    domain: String,
}

async fn api_dns_test(
    State(state): State<Arc<AppState>>,
    Json(request): Json<TestRequest>,
) -> Json<Value> {
    let domain = request.domain.trim();
    let resolution = domains::resolve(domain);
    let cfg = state
        .config
        .lock()
        .map(|cfg| cfg.clone())
        .unwrap_or_default();
    let dns_status = state.dns.status();
    let resolved_target = if dns_status.running {
        dns_status.target.clone()
    } else {
        net::resolve_target(&cfg.dns.target).to_string()
    };

    let target = if resolution.action == "redirect" {
        Some(resolved_target.clone())
    } else {
        None
    };

    let summary = match resolution.action {
        "redirect" => format!(
            "redirected to {} via {}",
            resolved_target,
            resolution.rule.unwrap_or("*")
        ),
        "exception" => format!(
            "bypasses the local rules via {} and is forwarded upstream",
            resolution.rule.unwrap_or("*")
        ),
        _ => "not in the redirect list; forwarded upstream".to_string(),
    };

    Json(json!({
        "domain": if resolution.domain.is_empty() { domain } else { &resolution.domain },
        "action": resolution.action,
        "rule": resolution.rule,
        "target": target,
        "summary": summary,
    }))
}

fn http_url(bind: &str, port: u16) -> String {
    let host = match bind {
        "0.0.0.0" | "::" | "" | "auto" => "127.0.0.1",
        other => other,
    };
    url_for(host, port)
}

fn url_for(host: &str, port: u16) -> String {
    if port == 80 {
        format!("http://{host}/")
    } else {
        format!("http://{host}:{port}/")
    }
}

fn https_url_for(host: &str, port: u16) -> String {
    if port == 443 {
        format!("https://{host}/")
    } else {
        format!("https://{host}:{port}/")
    }
}

fn https_url(bind: &str, port: u16) -> String {
    let host = match bind {
        "0.0.0.0" | "::" | "" | "auto" => "127.0.0.1",
        other => other,
    };
    https_url_for(host, port)
}

pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::is_playstation_ua;

    #[test]
    fn detects_playstation_user_agents() {
        assert!(is_playstation_ua(
            "Mozilla/5.0 (PlayStation 5/4.03) AppleWebKit/605.1.15"
        ));
        assert!(is_playstation_ua(
            "Mozilla/5.0 (PlayStation 4 9.00) AppleWebKit/605.1.15"
        ));
        assert!(!is_playstation_ua("Mozilla/5.0 (Windows NT 10.0; Win64; x64)"));
        assert!(is_playstation_ua("PlayStation Vita"));
    }
}
