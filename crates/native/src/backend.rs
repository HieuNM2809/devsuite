//! The DevSuite backend running inside this process. Tools call its routes as function calls
//! (axum Router + tower oneshot): no TCP socket, no HTTP client, no JavaScript.
//! Calls run on a small tokio runtime; results come back through `Pending` without blocking a frame.

use eframe::egui;
use serde_json::Value;
use std::sync::mpsc::{channel, Receiver};
use std::sync::OnceLock;

struct Inner {
    rt: tokio::runtime::Runtime,
    router: tokio::sync::OnceCell<axum::Router>,
    strata: tokio::sync::OnceCell<axum::Router>,
}

fn inner() -> &'static Inner {
    static I: OnceLock<Inner> = OnceLock::new();
    I.get_or_init(|| Inner {
        rt: tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().thread_name("backend").build().expect("tokio runtime"),
        router: tokio::sync::OnceCell::new(),
        strata: tokio::sync::OnceCell::new(),
    })
}

async fn router() -> Result<axum::Router, String> {
    inner()
        .router
        .get_or_try_init(|| async {
            let st = devsuite_server::start(devsuite_server::Options { data_dir: None, token: None, dialog: None, window: None, embed: None })
                .await
                .map_err(|e| e.to_string())?;
            let _ = STATE.set(st.clone());
            Ok::<_, String>(devsuite_server::router(st))
        })
        .await
        .cloned()
}

/// The database engine (Strata), with the same connection profiles as the standalone app.
async fn strata_router() -> Result<axum::Router, String> {
    inner()
        .strata
        .get_or_try_init(|| async {
            let st = strata_server::build_state(&strata_server::ServerOptions { data_dir: std::env::var_os("DEVSUITE_NATIVE_STRATA_DIR").map(std::path::PathBuf::from), token: None, save_dialog: None }).map_err(|e| e.to_string())?;
            Ok::<_, String>(strata_server::router(st))
        })
        .await
        .cloned()
}

/// Like `call_async` but returns the body as bytes (file exports).
pub async fn call_raw(method: &str, path: &str, body: Option<Value>) -> Result<Vec<u8>, String> {
    let (ok, bytes) = send(method, path, body).await?;
    if ok {
        Ok(bytes)
    } else {
        let v: Value = serde_json::from_slice(&bytes).unwrap_or_else(|_| Value::String(String::from_utf8_lossy(&bytes).into_owned()));
        Err(v.get("error").and_then(Value::as_str).map(str::to_string).unwrap_or_else(|| v.to_string()))
    }
}

async fn send(method: &str, path: &str, body: Option<Value>) -> Result<(bool, Vec<u8>), String> {
    use tower::ServiceExt;
    let (r, path) = match path.strip_prefix("strata:") {
        Some(p) => (strata_router().await?, p),
        None => (router().await?, path),
    };
    let mut req = axum::http::Request::builder().method(method).uri(format!("/api{path}"));
    let body = match body {
        Some(v) => {
            req = req.header("content-type", "application/json");
            axum::body::Body::from(serde_json::to_vec(&v).unwrap_or_default())
        }
        None => axum::body::Body::empty(),
    };
    let resp = r.oneshot(req.body(body).map_err(|e| e.to_string())?).await.unwrap_or_else(|e| match e {});
    let ok = resp.status().is_success();
    let bytes = axum::body::to_bytes(resp.into_body(), usize::MAX).await.map_err(|e| e.to_string())?;
    Ok((ok, bytes.to_vec()))
}

pub async fn call_async(method: &str, path: &str, body: Option<Value>) -> Result<Value, String> {
    use tower::ServiceExt;
    let (r, path) = match path.strip_prefix("strata:") {
        Some(p) => (strata_router().await?, p),
        None => (router().await?, path),
    };
    let mut req = axum::http::Request::builder().method(method).uri(format!("/api{path}"));
    let body = match body {
        Some(v) => {
            req = req.header("content-type", "application/json");
            axum::body::Body::from(serde_json::to_vec(&v).unwrap_or_default())
        }
        None => axum::body::Body::empty(),
    };
    let resp = r.oneshot(req.body(body).map_err(|e| e.to_string())?).await.unwrap_or_else(|e| match e {});
    let status = resp.status();
    let bytes = axum::body::to_bytes(resp.into_body(), usize::MAX).await.map_err(|e| e.to_string())?;
    let v: Value = serde_json::from_slice(&bytes).unwrap_or_else(|_| Value::String(String::from_utf8_lossy(&bytes).into_owned()));
    if status.is_success() {
        Ok(v)
    } else {
        Err(v.get("error").and_then(Value::as_str).map(str::to_string).unwrap_or_else(|| format!("{status}: {v}")))
    }
}

/// A call in flight. `poll` returns the result once, when it arrives.
pub struct Pending(Receiver<Result<Value, String>>);

impl Pending {
    pub fn poll(&self) -> Option<Result<Value, String>> {
        self.0.try_recv().ok()
    }
}

/// Starts a call; the UI repaints when the result is in.
pub fn call(ctx: &egui::Context, method: &str, path: &str, body: Option<Value>) -> Pending {
    let (tx, rx) = channel();
    let (ctx, method, path) = (ctx.clone(), method.to_string(), path.to_string());
    inner().rt.spawn(async move {
        let _ = tx.send(call_async(&method, &path, body).await);
        ctx.request_repaint();
    });
    Pending(rx)
}

pub fn get(ctx: &egui::Context, path: &str) -> Pending {
    call(ctx, "GET", path, None)
}

pub fn post(ctx: &egui::Context, path: &str, body: Value) -> Pending {
    call(ctx, "POST", path, Some(body))
}

static STATE: OnceLock<devsuite_server::AppState> = OnceLock::new();

/// Relay (the API client server DevSuite starts): its URL and the session of DevSuite's built-in
/// account, once the backend is up.
pub async fn relay_session() -> Result<(String, String), String> {
    let _ = router().await?;
    let st = STATE.get().ok_or("backend not started")?;
    let url = st.services.relay_url().ok_or_else(|| st.services.relay_error().unwrap_or_else(|| "Relay did not start".into()))?;
    let sid = st.services.relay_sid().ok_or("Relay sign-in failed")?;
    Ok((url, sid))
}

/// Runs a long-lived task (a live connection) on the backend runtime.
pub fn spawn_task<F>(fut: F) -> tokio::task::JoinHandle<()>
where
    F: std::future::Future<Output = ()> + Send + 'static,
{
    inner().rt.spawn(fut)
}

/// Runs any async job on the backend runtime; the UI repaints when it is done.
pub fn spawn<F>(ctx: &egui::Context, fut: F) -> Pending
where
    F: std::future::Future<Output = Result<Value, String>> + Send + 'static,
{
    let (tx, rx) = channel();
    let ctx = ctx.clone();
    inner().rt.spawn(async move {
        let _ = tx.send(fut.await);
        ctx.request_repaint();
    });
    Pending(rx)
}
