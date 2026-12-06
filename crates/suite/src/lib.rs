//! DevSuite server: one loopback HTTP server that hosts the suite UI (shell, Code, Git,
//! Notepad) and starts the two integrated apps:
//!
//! * **Database** — Strata DB Studio (`navicat_fake`), linked in as a library and served
//!   in-process on its own port.
//! * **API client** — Relay (`fakepostman`), run as the `relay-server` child process built
//!   from the same workspace.

mod assets;
mod fsapi;
mod git;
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

/// Native dialog callback supplied by the desktop app: (kind, suggested name) -> path.
/// kind is "folder", "open" or "save".
pub type DialogFn = Arc<dyn Fn(&str, &str) -> Option<PathBuf> + Send + Sync>;

pub struct Options {
    /// Where DevSuite keeps its own data (relay database, settings). Default: %APPDATA%/DevSuite.
    pub data_dir: Option<PathBuf>,
    /// Token every /api call must carry. None = no auth (only for local development).
    pub token: Option<String>,
    pub dialog: Option<DialogFn>,
}

#[derive(Clone)]
pub struct AppState {
    pub token: Option<Arc<str>>,
    pub services: Arc<Services>,
    pub dialog: Option<DialogFn>,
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
    let services = Services::start(&data_dir, token.clone()).await?;
    Ok(AppState { token: token.map(Arc::from), services: Arc::new(services), dialog: opts.dialog, data_dir })
}

pub fn router(state: AppState) -> Router {
    let api = Router::new()
        .route("/config", get(config))
        .route("/dialog", post(dialog))
        .merge(fsapi::routes())
        .merge(git::routes())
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

/// JSON error helper shared by the API modules.
pub(crate) fn err(code: StatusCode, msg: impl std::fmt::Display) -> Response {
    (code, Json(json!({ "error": msg.to_string() }))).into_response()
}
