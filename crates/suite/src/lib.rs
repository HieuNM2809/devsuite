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
    // Test switch: a screenshot or test run keeps its settings away from the user's own.
    if let Some(d) = std::env::var_os("DEVSUITE_NATIVE_DATA_DIR").filter(|d| !d.is_empty()) {
        return PathBuf::from(d);
    }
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
        .layer(axum::extract::DefaultBodyLimit::max(MAX_BODY))
        .layer(middleware::from_fn(guard))
        .with_state(state)
}

/// Largest request body (file saves arrive as JSON, so this is well above fsapi's 50 MB read cap).
pub const MAX_BODY: usize = 256 * 1024 * 1024;

/// Is `host` (a Host header or URL authority, with or without a port) this machine's loopback?
fn is_loopback_host(host: &str) -> bool {
    let host = host.trim();
    // Split off the port: "[::1]:5180", "127.0.0.1:5180", "localhost".
    let name = if let Some(rest) = host.strip_prefix('[') {
        match rest.split_once(']') {
            Some((ip, "")) => ip,
            Some((ip, tail)) if tail.len() > 1 && tail.starts_with(':') && tail[1..].chars().all(|c| c.is_ascii_digit()) => ip,
            _ => return false,
        }
    } else {
        match host.rsplit_once(':') {
            Some((n, port)) if !port.is_empty() && port.chars().all(|c| c.is_ascii_digit()) => n,
            Some(_) => return false,
            None => host,
        }
    };
    if name.eq_ignore_ascii_case("localhost") {
        return true;
    }
    name.parse::<std::net::IpAddr>().map(|ip| ip.is_loopback()).unwrap_or(false)
}

/// Is `origin` (an Origin header) a page served from this machine's loopback?
fn is_loopback_origin(origin: &str) -> bool {
    let Some(rest) = origin.strip_prefix("http://").or_else(|| origin.strip_prefix("https://")) else { return false };
    !rest.contains('/') && !rest.contains('@') && is_loopback_host(rest)
}

/// Decides whether a request may reach the server at all. Requests made in-process by the native
/// app carry no Host and no Origin, so they pass; anything from a browser must name a loopback
/// host (defeats DNS rebinding) and, for /api, must not come from another site's page (CSRF,
/// cross-site WebSockets to the terminal).
fn check_request(path: &str, headers: &axum::http::HeaderMap, authority: Option<&str>) -> Result<(), &'static str> {
    use axum::http::header;
    let host = match headers.get(header::HOST) {
        Some(h) => Some(h.to_str().map_err(|_| "bad host")?),
        None => authority,
    };
    if let Some(h) = host {
        if !is_loopback_host(h) {
            return Err("host not allowed");
        }
    }
    if path == "/api" || path.starts_with("/api/") {
        if let Some(o) = headers.get(header::ORIGIN) {
            let o = o.to_str().map_err(|_| "bad origin")?;
            if !is_loopback_origin(o) {
                return Err("cross-origin request refused");
            }
        }
        if let Some(s) = headers.get("sec-fetch-site") {
            if s.as_bytes().eq_ignore_ascii_case(b"cross-site") {
                return Err("cross-site request refused");
            }
        }
    }
    Ok(())
}

/// Outermost layer: host / origin check, then security headers on every response.
async fn guard(req: Request, next: Next) -> Response {
    if let Err(why) = check_request(req.uri().path(), req.headers(), req.uri().authority().map(|a| a.as_str())) {
        tracing::warn!("refused {} {}: {why}", req.method(), req.uri().path());
        return (StatusCode::FORBIDDEN, Json(json!({ "error": why }))).into_response();
    }
    let mut res = next.run(req).await;
    let h = res.headers_mut();
    // The token travels in the first URL (?token=); never pass it on to linked sites.
    h.insert("referrer-policy", axum::http::HeaderValue::from_static("no-referrer"));
    h.insert("x-content-type-options", axum::http::HeaderValue::from_static("nosniff"));
    res
}

/// Constant-time comparison, so the token cannot be guessed byte by byte from response times.
fn token_eq(a: &str, b: &str) -> bool {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// Only absolute http(s) URLs with a host, no credentials, no whitespace or control characters.
pub(crate) fn valid_web_url(u: &str) -> bool {
    if u.len() > 8192 || u.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return false;
    }
    match reqwest::Url::parse(u) {
        Ok(url) => {
            matches!(url.scheme(), "http" | "https")
                && url.host_str().is_some_and(|h| !h.is_empty())
                && url.username().is_empty()
                && url.password().is_none()
        }
        Err(_) => false,
    }
}

pub async fn serve(listener: tokio::net::TcpListener, state: AppState) -> anyhow::Result<()> {
    axum::serve(listener, router(state)).await?;
    Ok(())
}

async fn auth(State(st): State<AppState>, req: Request, next: Next) -> Response {
    if let Some(t) = &st.token {
        let header_ok = req.headers().get("x-suite-token").and_then(|v| v.to_str().ok()).is_some_and(|h| token_eq(h, t));
        let query_ok = req
            .uri()
            .query()
            .map(|q| q.split('&').any(|kv| kv.strip_prefix("token=").is_some_and(|v| token_eq(v, t))))
            .unwrap_or(false);
        if !header_ok && !query_ok {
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
    if !valid_web_url(&r.url) {
        return err(StatusCode::BAD_REQUEST, "only http(s) URLs");
    }
    if r.window {
        if let Some(w) = st.window.clone() {
            let label: String = r.title.chars().filter(|c| c.is_ascii_alphanumeric()).take(64).collect::<String>().to_lowercase();
            let label = if label.is_empty() { "web".to_string() } else { label };
            let (url, title) = (r.url.clone(), r.title.clone());
            return match tokio::task::spawn_blocking(move || w(&label, &url, &title)).await {
                Ok(Ok(())) => Json(json!({ "ok": true, "window": true })).into_response(),
                Ok(Err(e)) => err(StatusCode::INTERNAL_SERVER_ERROR, e),
                Err(_) => err(StatusCode::INTERNAL_SERVER_ERROR, "window task failed"),
            };
        }
    }
    // The parsed form has quotes and backslashes escaped, so the command line below stays one argument.
    let url = reqwest::Url::parse(&r.url).map(String::from).unwrap_or(r.url);
    let res = tokio::task::spawn_blocking(move || {
        #[cfg(windows)]
        let res = {
            use std::os::windows::process::CommandExt;
            std::process::Command::new("rundll32").args(["url.dll,FileProtocolHandler", &url]).creation_flags(0x0800_0000).spawn()
        };
        #[cfg(not(windows))]
        let res = std::process::Command::new("xdg-open").arg(&url).spawn();
        res
    })
    .await;
    match res {
        Ok(Ok(_)) => Json(json!({ "ok": true, "window": false })).into_response(),
        Ok(Err(e)) => err(StatusCode::INTERNAL_SERVER_ERROR, e),
        Err(_) => err(StatusCode::INTERNAL_SERVER_ERROR, "browser task failed"),
    }
}

/// Shows, moves or hides an embedded web page (desktop app). Only http(s) URLs.
async fn embed(State(st): State<AppState>, Json(r): Json<EmbedReq>) -> Response {
    let Some(f) = st.embed.clone() else { return err(StatusCode::NOT_IMPLEMENTED, "embedded pages need the desktop app") };
    if let Some(u) = &r.url {
        if !valid_web_url(u) {
            return err(StatusCode::BAD_REQUEST, "only http(s) URLs");
        }
    }
    if r.id.len() > 64 || !r.id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
        return err(StatusCode::BAD_REQUEST, "bad id");
    }
    if ![r.x, r.y, r.w, r.h].iter().all(|v| v.is_finite() && v.abs() <= 100_000.0) {
        return err(StatusCode::BAD_REQUEST, "bad bounds");
    }
    // Creating a webview waits for the UI thread, so keep it off the async workers.
    match tokio::task::spawn_blocking(move || f(r)).await {
        Ok(Ok(())) => Json(json!({ "ok": true })).into_response(),
        Ok(Err(e)) => err(StatusCode::INTERNAL_SERVER_ERROR, e),
        Err(_) => err(StatusCode::INTERNAL_SERVER_ERROR, "embed task failed"),
    }
}

/// JSON error helper shared by the API modules.
pub(crate) fn err(code: StatusCode, msg: impl std::fmt::Display) -> Response {
    (code, Json(json!({ "error": msg.to_string() }))).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::{header, HeaderMap, HeaderValue};

    fn hm(pairs: &[(&'static str, &'static str)]) -> HeaderMap {
        let mut h = HeaderMap::new();
        for (k, v) in pairs {
            h.insert(*k, HeaderValue::from_static(v));
        }
        h
    }

    #[test]
    fn loopback_hosts() {
        for ok in ["127.0.0.1", "127.0.0.1:5180", "localhost", "LOCALHOST:80", "[::1]", "[::1]:5180", "127.1.2.3:9"] {
            assert!(is_loopback_host(ok), "{ok}");
        }
        for bad in ["evil.com", "evil.com:5180", "127.0.0.1.evil.com", "localhost.evil.com", "0.0.0.0", "192.168.1.5:5180", "[::1]x", "[::1]:", "127.0.0.1:", "127.0.0.1:80a", "", "[fe80::1]"] {
            assert!(!is_loopback_host(bad), "{bad}");
        }
    }

    #[test]
    fn loopback_origins() {
        assert!(is_loopback_origin("http://127.0.0.1:5180"));
        assert!(is_loopback_origin("http://localhost:3000"));
        assert!(is_loopback_origin("https://[::1]:8443"));
        for bad in ["null", "https://evil.com", "http://127.0.0.1.nip.io", "http://user@127.0.0.1", "file://", "tauri://localhost", "http://127.0.0.1/x"] {
            assert!(!is_loopback_origin(bad), "{bad}");
        }
    }

    #[test]
    fn in_process_calls_pass() {
        // The native app calls the router without Host or Origin.
        assert!(check_request("/api/fs/read", &HeaderMap::new(), None).is_ok());
    }

    #[test]
    fn dns_rebinding_is_refused() {
        let h = hm(&[("host", "attacker.example:5180")]);
        assert!(check_request("/api/fs/read", &h, None).is_err());
        assert!(check_request("/index.html", &h, None).is_err());
        assert!(check_request("/api/fs/read", &HeaderMap::new(), Some("attacker.example")).is_err());
        assert!(check_request("/api/fs/read", &hm(&[("host", "127.0.0.1:5180")]), None).is_ok());
    }

    #[test]
    fn cross_origin_api_calls_are_refused() {
        let h = hm(&[("host", "127.0.0.1:5180"), ("origin", "https://evil.example")]);
        assert!(check_request("/api/term", &h, None).is_err());
        let h = hm(&[("host", "127.0.0.1:5180"), ("origin", "null")]);
        assert!(check_request("/api/fs/write", &h, None).is_err());
        let h = hm(&[("host", "127.0.0.1:5180"), ("sec-fetch-site", "cross-site")]);
        assert!(check_request("/api/fs/raw", &h, None).is_err());
        // Same origin (the suite's own page) and the other local DevSuite servers are fine.
        let h = hm(&[("host", "127.0.0.1:5180"), ("origin", "http://127.0.0.1:5180"), ("sec-fetch-site", "same-origin")]);
        assert!(check_request("/api/fs/write", &h, None).is_ok());
        // Static pages may be linked from anywhere; they carry no data.
        let h = hm(&[("host", "127.0.0.1:5180"), ("origin", "https://evil.example")]);
        assert!(check_request("/index.html", &h, None).is_ok());
        let mut h = hm(&[("host", "127.0.0.1")]);
        h.insert(header::ORIGIN, HeaderValue::from_bytes(b"http://\xff").unwrap());
        assert!(check_request("/api/x", &h, None).is_err());
    }

    #[test]
    fn token_comparison() {
        assert!(token_eq("abc", "abc"));
        assert!(!token_eq("abc", "abd"));
        assert!(!token_eq("abc", "abcd"));
        assert!(!token_eq("", "a"));
    }

    #[test]
    fn web_urls() {
        assert!(valid_web_url("https://calendar.google.com/calendar/r"));
        assert!(valid_web_url("http://127.0.0.1:5180/"));
        for bad in ["file:///C:/Windows/System32/calc.exe", "javascript:alert(1)", "https://", "https://a b", "https://x\n", "ms-settings:", "https://user:pw@host/", "\\\\server\\share"] {
            assert!(!valid_web_url(bad), "{bad}");
        }
    }
}
