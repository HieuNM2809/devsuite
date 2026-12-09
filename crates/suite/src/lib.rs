//! DevSuite server: one loopback HTTP server that hosts the suite UI (shell, Code, Git,
//! Notepad) and starts the two integrated apps:
//!
//! * **Database** — Strata DB Studio (`navicat_fake`), linked in as a library and served
//!   in-process on its own port.
//! * **API client** — Relay (`fakepostman`), run as the `relay-server` child process built
//!   from the same workspace.

pub mod arke;
pub mod arke_dock;
mod assets;
mod fsapi;
pub mod git;
mod linux;
pub mod onedrive;
mod gitx;
mod services;
mod term;

use axum::{
    extract::{Request, State},
    http::StatusCode,
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
use serde_json::json;
use std::{path::PathBuf, sync::Arc};

pub use services::Services;
/// Gives a docked Arke window back (call before the DevSuite window closes).
pub use arke_dock::shutdown as undock_arke;

/// Native dialog callback supplied by the desktop app: (kind, suggested name) -> path.
/// kind is "folder", "open" or "save".
pub type DialogFn = Arc<dyn Fn(&str, &str) -> Option<PathBuf> + Send + Sync>;

/// Opens a web page in its own app window (desktop): (label, url, title). Used for web apps that
/// refuse to be framed, such as Google Calendar. Sign-ins persist in the app's WebView2 profile.
pub type WindowFn = Arc<dyn Fn(&str, &str, &str) -> Result<(), String> + Send + Sync>;

/// A web page shown inside the main window over part of the UI (desktop only): Google Calendar,
/// Tasks and Keep refuse iframes, so the desktop app places a real child webview there.
pub type EmbedFn = Arc<dyn Fn(EmbedReq) -> Result<(), String> + Send + Sync>;

#[derive(serde::Deserialize, Debug, Clone)]
pub struct EmbedReq {
    /// show | bounds | hide | hide-all | reload | navigate
    pub action: String,
    /// Which embedded page: calendar, tasks, keep…
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub url: Option<String>,
    /// Area in the main window, in CSS (logical) pixels.
    #[serde(default)]
    pub x: f64,
    #[serde(default)]
    pub y: f64,
    #[serde(default)]
    pub w: f64,
    #[serde(default)]
    pub h: f64,
}

pub struct Options {
    /// Where DevSuite keeps its own data (relay database, settings). Default: %APPDATA%/DevSuite.
    pub data_dir: Option<PathBuf>,
    /// Token every /api call must carry. None = no auth (only for local development).
    pub token: Option<String>,
    pub dialog: Option<DialogFn>,
    pub window: Option<WindowFn>,
    pub embed: Option<EmbedFn>,
}

#[derive(Clone)]
pub struct AppState {
    pub token: Option<Arc<str>>,
    pub services: Arc<Services>,
    pub dialog: Option<DialogFn>,
    pub window: Option<WindowFn>,
    pub embed: Option<EmbedFn>,
    pub data_dir: PathBuf,
}

pub fn random_token() -> String {
    let mut b = [0u8; 24];
    getrandom::fill(&mut b).expect("os random");
    hex::encode(b)
}

pub fn default_data_dir() -> PathBuf {
    dirs::data_dir().unwrap_or_else(|| PathBuf::from(".")).join("DevSuite")
}

/// Starts the integrated services (database studio + API client) and builds the state.
pub async fn start(opts: Options) -> anyhow::Result<AppState> {
    let data_dir = opts.data_dir.unwrap_or_else(default_data_dir);
    std::fs::create_dir_all(&data_dir)?;
    let token = opts.token.filter(|t| !t.is_empty());
    let services = Services::start(&data_dir, token.clone(), opts.dialog.clone()).await?;
    Ok(AppState { token: token.map(Arc::from), services: Arc::new(services), dialog: opts.dialog, window: opts.window, embed: opts.embed, data_dir })
}

pub fn router(state: AppState) -> Router {
    let api = Router::new()
        .route("/config", get(config))
        .route("/dialog", post(dialog))
        .route("/open-url", post(open_url))
        .route("/embed", post(embed))
        .route("/relay-login", get(relay_login))
        .merge(arke::routes())
        .merge(fsapi::routes())
        .merge(git::routes())
        .merge(gitx::routes())
        .merge(linux::routes())
        .merge(onedrive::routes())
        .merge(term::routes())
        .layer(middleware::from_fn_with_state(state.clone(), auth));
    Router::new()
        .nest("/api", api)
        .fallback(assets::static_handler)
        .layer(axum::extract::DefaultBodyLimit::max(256 * 1024 * 1024))
        .with_state(state)
}

pub async fn serve(listener: tokio::net::TcpListener, state: AppState) -> anyhow::Result<()> {
    axum::serve(listener, router(state)).await?;
    Ok(())
}

async fn auth(State(st): State<AppState>, req: Request, next: Next) -> Response {
    if let Some(t) = &st.token {
        let header = req.headers().get("x-suite-token").and_then(|v| v.to_str().ok());
        let query_ok = req
            .uri()
            .query()
            .map(|q| q.split('&').any(|kv| kv.strip_prefix("token=") == Some(t.as_ref())))
            .unwrap_or(false);
        if header != Some(t.as_ref()) && !query_ok {
            return (StatusCode::UNAUTHORIZED, Json(json!({ "error": "invalid token" }))).into_response();
        }
    }
    next.run(req).await
}

async fn config(State(st): State<AppState>) -> Json<serde_json::Value> {
    let s = &st.services;
    Json(json!({
        "strataUrl": s.strata_url(),
        "relayUrl": s.relay_url(),
        "relayError": s.relay_error(),
        "home": dirs::home_dir(),
        "dataDir": st.data_dir,
        "nativeDialogs": st.dialog.is_some(),
        "appWindows": st.window.is_some(),
        "embed": st.embed.is_some(),
        "platform": std::env::consts::OS,
        "version": env!("CARGO_PKG_VERSION"),
    }))
}

#[derive(serde::Deserialize)]
struct DialogReq {
    kind: String,
    #[serde(default)]
    name: String,
}

async fn dialog(State(st): State<AppState>, Json(r): Json<DialogReq>) -> Response {
    let Some(d) = st.dialog.clone() else {
        return (StatusCode::NOT_IMPLEMENTED, Json(json!({ "error": "no native dialogs" }))).into_response();
    };
    let path = tokio::task::spawn_blocking(move || d(&r.kind, &r.name)).await.ok().flatten();
    Json(json!({ "path": path })).into_response()
}

/// Gives the browser the session cookie of DevSuite's Relay account and continues to Relay,
/// so the API client opens already signed in. Cookies are per host (not per port), so a cookie
/// set here for 127.0.0.1 is also sent to the Relay server on its own 127.0.0.1 port.
async fn relay_login(State(st): State<AppState>) -> Response {
    let Some(url) = st.services.relay_url() else {
        return err(StatusCode::SERVICE_UNAVAILABLE, "api client not running");
    };
    let mut r = axum::response::Redirect::temporary(&url).into_response();
    if let Some(sid) = st.services.relay_sid() {
        if let Ok(v) = format!("relay_sid={sid}; HttpOnly; SameSite=Strict; Path=/; Max-Age=1209600").parse() {
            r.headers_mut().append(axum::http::header::SET_COOKIE, v);
        }
    }
    r
}

#[derive(serde::Deserialize)]
struct OpenReq {
    url: String,
    #[serde(default)]
    title: String,
    /// Open in an app window (desktop) instead of the default browser.
    #[serde(default)]
    window: bool,
}

/// Opens an http(s) URL in an app window (desktop) or in the system's default browser.
async fn open_url(State(st): State<AppState>, Json(r): Json<OpenReq>) -> Response {
    if !(r.url.starts_with("https://") || r.url.starts_with("http://")) {
        return err(StatusCode::BAD_REQUEST, "only http(s) URLs");
    }
    if r.window {
        if let Some(w) = st.window.clone() {
            let label: String = r.title.chars().filter(|c| c.is_ascii_alphanumeric()).collect::<String>().to_lowercase();
            let label = if label.is_empty() { "web".to_string() } else { label };
            return match w(&label, &r.url, &r.title) {
                Ok(()) => Json(json!({ "ok": true, "window": true })).into_response(),
                Err(e) => err(StatusCode::INTERNAL_SERVER_ERROR, e),
            };
        }
    }
    #[cfg(windows)]
    let res = {
        use std::os::windows::process::CommandExt;
        std::process::Command::new("rundll32").args(["url.dll,FileProtocolHandler", &r.url]).creation_flags(0x0800_0000).spawn()
    };
    #[cfg(not(windows))]
    let res = std::process::Command::new("xdg-open").arg(&r.url).spawn();
    match res {
        Ok(_) => Json(json!({ "ok": true, "window": false })).into_response(),
        Err(e) => err(StatusCode::INTERNAL_SERVER_ERROR, e),
    }
}

/// Shows, moves or hides an embedded web page (desktop app). Only http(s) URLs.
async fn embed(State(st): State<AppState>, Json(r): Json<EmbedReq>) -> Response {
    let Some(f) = st.embed.clone() else { return err(StatusCode::NOT_IMPLEMENTED, "embedded pages need the desktop app") };
    if let Some(u) = &r.url {
        if !(u.starts_with("https://") || u.starts_with("http://")) {
            return err(StatusCode::BAD_REQUEST, "only http(s) URLs");
        }
    }
    if !r.id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
        return err(StatusCode::BAD_REQUEST, "bad id");
    }
    // Creating a webview waits for the UI thread, so keep it off the async workers.
    match tokio::task::spawn_blocking(move || f(r)).await {
        Ok(Ok(())) => Json(json!({ "ok": true })).into_response(),
        Ok(Err(e)) => err(StatusCode::INTERNAL_SERVER_ERROR, e),
        Err(e) => err(StatusCode::INTERNAL_SERVER_ERROR, e),
    }
}

/// JSON error helper shared by the API modules.
pub(crate) fn err(code: StatusCode, msg: impl std::fmt::Display) -> Response {
    (code, Json(json!({ "error": msg.to_string() }))).into_response()
}
