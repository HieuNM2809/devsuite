//! The DevSuite backend running inside this process. Tools call its routes as function calls
//! (axum Router + tower oneshot): no TCP socket, no HTTP client, no JavaScript.
//! Calls run on a small tokio runtime; results come back through `Pending` without blocking a frame.

use eframe::egui;
use serde_json::Value;
use std::cell::Cell;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, TryRecvError};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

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

/// The longest a tool waits for the backend to start before it is told so (startup keeps going).
const START_TIMEOUT: Duration = Duration::from_secs(90);
/// The longest a call keeps its tool waiting. The work itself is not cut off (a half-done write is
/// worse than a late one): the tool gets an error and the late result is dropped.
const CALL_TIMEOUT: Duration = Duration::from_secs(15 * 60);
/// Error texts longer than this are cut (a failing route can echo a whole body).
const MAX_ERROR_CHARS: usize = 2000;

/// Waits for a backend to be up, at most `START_TIMEOUT`. Startup runs in its own task, so giving
/// up on it here never cancels it halfway (it may have spawned services); the next call waits again.
async fn ready<F>(init: F) -> Result<axum::Router, String>
where
    F: std::future::Future<Output = Result<axum::Router, String>> + Send + 'static,
{
    match tokio::time::timeout(START_TIMEOUT, inner().rt.spawn(init)).await {
        Ok(Ok(r)) => r.map_err(|e| scrub(&e)),
        Ok(Err(_)) => Err(crate::i18n::t("Backend gặp lỗi khi khởi động").to_string()),
        Err(_) => Err(crate::i18n::t("Backend khởi động quá lâu, hãy thử lại").to_string()),
    }
}

/// Like `call_async` but returns the body as bytes (file exports).
pub async fn call_raw(method: &str, path: &str, body: Option<Value>) -> Result<Vec<u8>, String> {
    let (status, bytes) = send(method, path, body).await?;
    if status.is_success() {
        Ok(bytes)
    } else {
        Err(error_of(status, &bytes))
    }
}

async fn send(method: &str, path: &str, body: Option<Value>) -> Result<(axum::http::StatusCode, Vec<u8>), String> {
    use tower::ServiceExt;
    let (r, path) = match path.strip_prefix("strata:") {
        Some(p) => (ready(strata_router()).await?, p),
        None => (ready(router()).await?, path),
    };
    let mut req = axum::http::Request::builder().method(method).uri(format!("/api{path}"));
    let body = match body {
        Some(v) => {
            req = req.header("content-type", "application/json");
            axum::body::Body::from(serde_json::to_vec(&v).unwrap_or_default())
        }
        None => axum::body::Body::empty(),
    };
    let resp = r.oneshot(req.body(body).map_err(|e| scrub(&e.to_string()))?).await.unwrap_or_else(|e| match e {});
    let status = resp.status();
    let bytes = axum::body::to_bytes(resp.into_body(), usize::MAX).await.map_err(|e| scrub(&e.to_string()))?;
    Ok((status, bytes.to_vec()))
}

/// The message of a failed response: its `error` field, else the status and body; secrets masked.
fn error_of(status: axum::http::StatusCode, bytes: &[u8]) -> String {
    let v: Value = serde_json::from_slice(bytes).unwrap_or_else(|_| Value::String(String::from_utf8_lossy(bytes).into_owned()));
    let msg = match v.get("error").and_then(Value::as_str) {
        Some(e) => e.to_string(),
        None => match &v {
            Value::String(s) if s.trim().is_empty() => status.to_string(),
            Value::String(s) => format!("{status}: {s}"),
            _ => format!("{status}: {v}"),
        },
    };
    scrub(&msg)
}

/// Masks credentials an error text may echo (connection URLs, `password=…`, tokens) and cuts it
/// to `MAX_ERROR_CHARS`, so it can be shown in the UI and copied safely.
pub(crate) fn scrub(msg: &str) -> String {
    static RES: OnceLock<[regex::Regex; 3]> = OnceLock::new();
    let [url, kv, bearer] = RES.get_or_init(|| {
        [
            regex::Regex::new(r"(?i)\b([a-z][a-z0-9+.\-]*://[^\s/:@]*):[^\s@/]+@").expect("url regex"),
            regex::Regex::new(r#"(?i)\b(password|passwd|pwd|secret|client_secret|api[_-]?key|access[_-]?key|access_token|refresh_token|auth_token|private_key|sid)("?\s*[=:]\s*"?)([^\s"';,&]+)"#).expect("kv regex"),
            regex::Regex::new(r"(?i)\b(bearer|basic)\s+[A-Za-z0-9._~+/=\-]{8,}").expect("bearer regex"),
        ]
    });
    let s = url.replace_all(msg, "${1}:***@");
    let s = kv.replace_all(&s, "${1}${2}***");
    let s = bearer.replace_all(&s, "${1} ***");
    match s.char_indices().nth(MAX_ERROR_CHARS) {
        Some((i, _)) => format!("{}…", &s[..i]),
        None => s.into_owned(),
    }
}

pub async fn call_async(method: &str, path: &str, body: Option<Value>) -> Result<Value, String> {
    let (status, bytes) = send(method, path, body).await?;
    if status.is_success() {
        Ok(serde_json::from_slice(&bytes).unwrap_or_else(|_| Value::String(String::from_utf8_lossy(&bytes).into_owned())))
    } else {
        Err(error_of(status, &bytes))
    }
}

/// A call in flight. `poll` returns the result once, when it arrives.
///
/// Dropping it (the tool closed, or the call was replaced) skips a read (`GET`) that has not
/// reached its route yet; anything else still runs to the end, since callers fire writes and drop
/// the `Pending` on purpose. A result nobody waits for any more is dropped without a repaint.
pub struct Pending {
    rx: Receiver<Result<Value, String>>,
    dropped: Arc<AtomicBool>,
    done: Cell<bool>,
}

impl Pending {
    pub fn poll(&self) -> Option<Result<Value, String>> {
        if self.done.get() {
            return None;
        }
        let r = match self.rx.try_recv() {
            Ok(r) => r,
            Err(TryRecvError::Empty) => return None,
            // The worker is gone without an answer: say so instead of loading forever.
            Err(TryRecvError::Disconnected) => Err(crate::i18n::t("Tác vụ dừng mà không có kết quả").to_string()),
        };
        self.done.set(true);
        Some(r)
    }
}

impl Drop for Pending {
    fn drop(&mut self) {
        self.dropped.store(true, Ordering::Relaxed);
    }
}

/// Runs the job `make` builds in its own task and hands its result to a new `Pending`, whatever
/// happens: a panic or a job slower than `limit` becomes an error, and the UI repaints once the
/// answer is in. `make` gets the flag `Pending` sets when it is dropped.
fn run<F>(ctx: &egui::Context, limit: Duration, make: impl FnOnce(Arc<AtomicBool>) -> F) -> Pending
where
    F: std::future::Future<Output = Result<Value, String>> + Send + 'static,
{
    let (tx, rx) = channel();
    let dropped = Arc::new(AtomicBool::new(false));
    let job = inner().rt.spawn(make(dropped.clone()));
    let (ctx, watch) = (ctx.clone(), dropped.clone());
    inner().rt.spawn(async move {
        let r = match tokio::time::timeout(limit, job).await {
            Ok(Ok(r)) => r,
            Ok(Err(e)) if e.is_cancelled() => Err(crate::i18n::t("Tác vụ đã bị huỷ").to_string()),
            Ok(Err(_)) => Err(crate::i18n::t("Backend gặp lỗi nội bộ khi xử lý yêu cầu").to_string()),
            // The job keeps running detached; its late result is dropped.
            Err(_) => Err(crate::i18n::tf(format!("Không có phản hồi sau {} giây", limit.as_secs()))),
        };
        if tx.send(r).is_ok() && !watch.load(Ordering::Relaxed) {
            ctx.request_repaint();
        }
    });
    Pending { rx, dropped, done: Cell::new(false) }
}

/// Starts a call; the UI repaints when the result is in.
pub fn call(ctx: &egui::Context, method: &str, path: &str, body: Option<Value>) -> Pending {
    let (method, path) = (method.to_string(), path.to_string());
    let read = method.eq_ignore_ascii_case("GET");
    run(ctx, CALL_TIMEOUT, move |dropped| async move {
        // A read whose tool is gone (e.g. queued behind a slow startup) is skipped. Once it has
        // reached its route it finishes: cutting a driver mid-query can spoil a shared connection.
        if read && dropped.load(Ordering::Relaxed) {
            return Err(crate::i18n::t("Tác vụ đã bị huỷ").to_string());
        }
        call_async(&method, &path, body).await
    })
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
    let _ = ready(router()).await?;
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

/// Runs any async job on the backend runtime; the UI repaints when it is done. A panic in the job,
/// or a job slower than the call time limit, comes back as an error instead of a stuck `Pending`.
pub fn spawn<F>(ctx: &egui::Context, fut: F) -> Pending
where
    F: std::future::Future<Output = Result<Value, String>> + Send + 'static,
{
    run(ctx, CALL_TIMEOUT, move |_| fut)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    /// Polls until a result arrives (at most 5 s).
    fn wait(p: &Pending) -> Option<Result<Value, String>> {
        let end = Instant::now() + Duration::from_secs(5);
        while Instant::now() < end {
            if let Some(r) = p.poll() {
                return Some(r);
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        None
    }

    #[test]
    fn spawn_delivers_the_result_once() {
        let ctx = egui::Context::default();
        let p = spawn(&ctx, async { Ok(serde_json::json!({ "n": 1 })) });
        assert_eq!(wait(&p), Some(Ok(serde_json::json!({ "n": 1 }))));
        assert_eq!(p.poll(), None);
        assert_eq!(p.poll(), None);
    }

    #[test]
    fn a_panicking_job_resolves_with_an_error() {
        let ctx = egui::Context::default();
        let p = spawn(&ctx, async {
            if Instant::now().elapsed() < Duration::from_secs(3600) {
                panic!("boom");
            }
            Ok(Value::Null)
        });
        let r = wait(&p).expect("a panic must not leave the call loading");
        assert!(r.is_err());
        assert_eq!(p.poll(), None);
    }

    #[test]
    fn a_slow_job_times_out_instead_of_loading_forever() {
        let ctx = egui::Context::default();
        let p = run(&ctx, Duration::from_millis(50), |_| async {
            tokio::time::sleep(Duration::from_secs(60)).await;
            Ok(Value::Null)
        });
        let r = wait(&p).expect("timeout must resolve the call");
        assert!(r.is_err());
    }

    #[test]
    fn a_lost_worker_resolves_with_an_error() {
        let (tx, rx) = channel::<Result<Value, String>>();
        drop(tx);
        let p = Pending { rx, dropped: Arc::new(AtomicBool::new(false)), done: Cell::new(false) };
        assert!(matches!(p.poll(), Some(Err(_))));
        assert_eq!(p.poll(), None);
    }

    #[test]
    fn dropping_a_pending_raises_its_flag() {
        let ctx = egui::Context::default();
        let (seen_tx, seen_rx) = channel();
        let gate = Arc::new(tokio::sync::Notify::new());
        let g = gate.clone();
        let p = run(&ctx, CALL_TIMEOUT, move |dropped| async move {
            g.notified().await;
            let _ = seen_tx.send(dropped.load(Ordering::Relaxed));
            Ok(Value::Null)
        });
        drop(p);
        gate.notify_one();
        assert_eq!(seen_rx.recv_timeout(Duration::from_secs(5)), Ok(true));
    }

    #[test]
    fn scrub_masks_credentials() {
        assert_eq!(scrub("cannot connect to mysql://root:s3cr3t@db:3306/app"), "cannot connect to mysql://root:***@db:3306/app");
        assert_eq!(scrub("Server=x;User Id=sa;Password=hunter2;Database=y"), "Server=x;User Id=sa;Password=***;Database=y");
        assert_eq!(scrub("pwd = abc def"), "pwd = *** def");
        assert_eq!(scrub(r#"{"password":"p@ss","user":"u"}"#), r#"{"password":"***","user":"u"}"#);
        assert_eq!(scrub("Authorization: Bearer abcdefghijklmnop"), "Authorization: Bearer ***");
        assert_eq!(scrub("?api_key=XYZ123&q=1"), "?api_key=***&q=1");
        assert_eq!(scrub("table not found: users"), "table not found: users");
        assert_eq!(scrub("see https://example.com/a@b"), "see https://example.com/a@b");
    }

    #[test]
    fn scrub_cuts_long_texts_on_a_char_boundary() {
        let long = "é".repeat(MAX_ERROR_CHARS + 10);
        let s = scrub(&long);
        assert_eq!(s.chars().count(), MAX_ERROR_CHARS + 1);
        assert!(s.ends_with('…'));
        assert_eq!(scrub("ngắn"), "ngắn");
    }

    #[test]
    fn error_of_prefers_the_error_field() {
        let st = axum::http::StatusCode::BAD_REQUEST;
        assert_eq!(error_of(st, br#"{"error":"bad pwd=x1"}"#), "bad pwd=***");
        assert_eq!(error_of(st, br#"{"code":7}"#), r#"400 Bad Request: {"code":7}"#);
        assert_eq!(error_of(st, b"plain text"), "400 Bad Request: plain text");
        assert_eq!(error_of(st, b""), "400 Bad Request");
    }
}
