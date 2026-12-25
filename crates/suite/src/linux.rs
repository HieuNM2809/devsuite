//! Linux System Administration over SSH (pure Rust, russh).
//!
//! * Hosts live in `<data>/linux/hosts.json`. Passwords and key passphrases are encrypted with
//!   Windows DPAPI (only this Windows user can decrypt them).
//! * Host keys are trusted on first use and pinned in `<data>/linux/known_hosts.json`; a changed
//!   key is refused.
//! * One SSH connection per host is kept and reused by every request.
//! * `/linux/overview` runs one script and parses CPU, memory, disks, processes, services,
//!   network and users in Rust. `/linux/shell` is an interactive PTY over WebSocket (same
//!   protocol as the local terminal).

use crate::{err, AppState};
use axum::{
    extract::{ws::Message, Query, State, WebSocketUpgrade},
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
use futures_util::{SinkExt, StreamExt};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{Arc, OnceLock},
    time::Duration,
};
use tokio::sync::Mutex;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/linux/hosts", get(list_hosts).post(save_host))
        .route("/linux/hosts/delete", post(delete_host))
        .route("/linux/test", post(test_host))
        .route("/linux/exec", post(exec))
        .route("/linux/overview", post(overview))
        .route("/linux/shell", get(shell))
}

// ================================================================== host store

#[derive(Serialize, Deserialize, Clone, Default)]
#[serde(rename_all = "camelCase")]
struct Host {
    id: String,
    name: String,
    host: String,
    #[serde(default = "default_port")]
    port: u16,
    user: String,
    /// "password" | "key"
    #[serde(default)]
    auth: String,
    /// DPAPI-encrypted, hex. Never sent to the UI.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    secret: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    key_path: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    group: String,
}
fn default_port() -> u16 {
    22
}

fn store_dir(st: &AppState) -> PathBuf {
    st.data_dir.join("linux")
}

/// The saved hosts; an unreadable or damaged file is an error, so a save never replaces every
/// host with just the one being saved.
fn load_hosts_strict(st: &AppState) -> Result<Vec<Host>, String> {
    let p = store_dir(st).join("hosts.json");
    match std::fs::read_to_string(&p) {
        Ok(s) if s.trim().is_empty() => Ok(Vec::new()),
        Ok(s) => serde_json::from_str(&s).map_err(|e| format!("File {} bị hỏng ({e}): sửa hoặc xoá file rồi thử lại", p.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(e) => Err(format!("Không đọc được {}: {e}", p.display())),
    }
}

/// Writes through a temporary file and a rename, so a crash never leaves a half-written file.
fn write_atomic(path: &std::path::Path, data: &str) -> std::io::Result<()> {
    if let Some(d) = path.parent() {
        std::fs::create_dir_all(d)?;
    }
    let tmp = path.with_extension("json.tmp");
    let write = || {
        use std::io::Write;
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(data.as_bytes())?;
        // On disk before the rename: a power cut could otherwise leave an empty file, which
        // reads as "no hosts" / "no pinned keys".
        f.sync_all()
    };
    let res = write().and_then(|()| std::fs::rename(&tmp, path));
    if res.is_err() {
        // A full disk must not leave a half-written temp file behind.
        let _ = std::fs::remove_file(&tmp);
    }
    res
}

fn save_hosts(st: &AppState, hosts: &[Host]) -> std::io::Result<()> {
    let json = serde_json::to_string_pretty(hosts).map_err(std::io::Error::other)?;
    write_atomic(&store_dir(st).join("hosts.json"), &json)
}

/// Serialises read-modify-write of hosts.json and known_hosts.json (two saves at once used to
/// drop one of them).
fn store_lock() -> &'static Mutex<()> {
    static L: OnceLock<Mutex<()>> = OnceLock::new();
    L.get_or_init(|| Mutex::new(()))
}
fn known_lock() -> &'static std::sync::Mutex<()> {
    static L: OnceLock<std::sync::Mutex<()>> = OnceLock::new();
    L.get_or_init(|| std::sync::Mutex::new(()))
}

fn public(h: &Host) -> Value {
    json!({ "id": h.id, "name": h.name, "host": h.host, "port": h.port, "user": h.user, "auth": h.auth,
            "keyPath": h.key_path, "group": h.group, "hasSecret": !h.secret.is_empty() })
}

async fn list_hosts(State(st): State<AppState>) -> Response {
    // A damaged file is reported, not shown as an empty list.
    match load_hosts_strict(&st) {
        Ok(hosts) => Json(json!({ "hosts": hosts.iter().map(public).collect::<Vec<_>>() })).into_response(),
        Err(e) => err(StatusCode::INTERNAL_SERVER_ERROR, e),
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SaveReq {
    #[serde(default)]
    id: String,
    name: String,
    host: String,
    #[serde(default = "default_port")]
    port: u16,
    user: String,
    #[serde(default)]
    auth: String,
    /// New password / passphrase; None keeps the stored one.
    #[serde(default)]
    secret: Option<String>,
    #[serde(default)]
    key_path: String,
    #[serde(default)]
    group: String,
}

/// Sets the login kind. The stored secret belongs to the old kind and is dropped when that
/// changes: a key's passphrase must never go to the server as the login password.
fn set_auth(h: &mut Host, auth: &str) {
    // Like `connect`, anything but "key" (an old file without the field) is a password login.
    let kind = |a: &str| if a == "key" { "key" } else { "password" };
    if kind(&h.auth) != kind(auth) {
        h.secret.clear();
    }
    h.auth = kind(auth).into();
}

async fn save_host(State(st): State<AppState>, Json(r): Json<SaveReq>) -> Response {
    if r.host.trim().is_empty() || r.user.trim().is_empty() {
        return err(StatusCode::BAD_REQUEST, "host and user are required");
    }
    if r.port == 0 {
        // Saved as is, it would only fail later as a confusing connection error.
        return err(StatusCode::BAD_REQUEST, "Cổng SSH phải từ 1 đến 65535");
    }
    let _guard = store_lock().lock().await;
    let mut hosts = match load_hosts_strict(&st) {
        Ok(h) => h,
        Err(e) => return err(StatusCode::INTERNAL_SERVER_ERROR, e),
    };
    let id = if r.id.is_empty() { crate::random_token()[..12].to_string() } else { r.id.clone() };
    let mut h = hosts.iter().find(|h| h.id == id).cloned().unwrap_or_default();
    h.id = id.clone();
    h.name = if r.name.trim().is_empty() { format!("{}@{}", r.user.trim(), r.host.trim()) } else { r.name.trim().into() };
    h.host = r.host.trim().into();
    h.port = r.port;
    h.user = r.user.trim().into();
    set_auth(&mut h, &r.auth);
    h.key_path = r.key_path.trim().into();
    h.group = r.group.trim().into();
    if let Some(s) = r.secret {
        h.secret = if s.is_empty() {
            String::new()
        } else {
            let enc = dpapi::protect(s.as_bytes());
            if enc.is_empty() {
                // Saving the host without it would look like success and fail at the next login.
                return err(StatusCode::INTERNAL_SERVER_ERROR, "Không mã hoá được mật khẩu (DPAPI)");
            }
            hex::encode(enc)
        };
    }
    hosts.retain(|x| x.id != id);
    hosts.push(h.clone());
    hosts.sort_by(|a, b| a.group.cmp(&b.group).then(a.name.to_lowercase().cmp(&b.name.to_lowercase())));
    if let Err(e) = save_hosts(&st, &hosts) {
        return err(StatusCode::INTERNAL_SERVER_ERROR, e);
    }
    pool().lock().await.remove(&id); // settings changed: reconnect next time
    Json(json!({ "host": public(&h) })).into_response()
}

#[derive(Deserialize)]
struct IdReq {
    id: String,
}

async fn delete_host(State(st): State<AppState>, Json(r): Json<IdReq>) -> Response {
    let _guard = store_lock().lock().await;
    let mut hosts = match load_hosts_strict(&st) {
        Ok(h) => h,
        Err(e) => return err(StatusCode::INTERNAL_SERVER_ERROR, e),
    };
    hosts.retain(|h| h.id != r.id);
    if let Err(e) = save_hosts(&st, &hosts) {
        return err(StatusCode::INTERNAL_SERVER_ERROR, e);
    }
    pool().lock().await.remove(&r.id);
    Json(json!({ "ok": true })).into_response()
}

fn secret_of(h: &Host) -> Option<String> {
    if h.secret.is_empty() {
        return None;
    }
    let raw = hex::decode(&h.secret).ok()?;
    String::from_utf8(dpapi::unprotect(&raw)?).ok()
}

// ================================================================== ssh client

struct Client {
    known: PathBuf,
    key_id: String,
    /// Fingerprint seen during the handshake, for error messages.
    seen: Arc<std::sync::Mutex<Option<String>>>,
    /// Why the key was refused when it is not a changed key (the pin file cannot be read).
    refused: Arc<std::sync::Mutex<Option<String>>>,
}

/// Outcome of checking a host key against the pinned fingerprints.
#[derive(Debug, PartialEq)]
enum Pin {
    /// Same key as pinned.
    Match,
    /// A different key is pinned for this host.
    Changed,
    /// First connection: trust it and save this file content.
    New(String),
    /// The pin file exists but cannot be read; trusting the key would also drop every pin.
    Unreadable(String),
}

/// `file`: the pin file's text, `None` when there is none yet.
fn pin_check(file: Option<&str>, key_id: &str, fp: &str) -> Pin {
    let mut known: HashMap<String, String> = match file {
        None => HashMap::new(),
        Some(t) if t.trim().is_empty() => HashMap::new(),
        Some(t) => match serde_json::from_str(t) {
            Ok(m) => m,
            Err(e) => return Pin::Unreadable(e.to_string()),
        },
    };
    match known.get(key_id) {
        Some(k) if k == fp => Pin::Match,
        Some(_) => Pin::Changed,
        None => {
            known.insert(key_id.to_string(), fp.to_string());
            Pin::New(serde_json::to_string_pretty(&known).unwrap_or_default())
        }
    }
}

impl russh::client::Handler for Client {
    type Error = russh::Error;

    async fn check_server_key(&mut self, key: &russh::keys::PublicKeyOrCertificate) -> Result<bool, Self::Error> {
        use russh::keys::{ssh_key::HashAlg, PublicKeyOrCertificate as K};
        let fp = match key {
            K::PublicKey { key, .. } => key.fingerprint(HashAlg::Sha256).to_string(),
            K::Certificate(c) => c.public_key().fingerprint(HashAlg::Sha256).to_string(),
        };
        *self.seen.lock().unwrap_or_else(|e| e.into_inner()) = Some(fp.clone());
        let _g = known_lock().lock().unwrap_or_else(|e| e.into_inner());
        let file = match std::fs::read_to_string(&self.known) {
            Ok(t) => Some(t),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(e) => {
                *self.refused.lock().unwrap_or_else(|e| e.into_inner()) = Some(format!("Không đọc được {}: {e}", self.known.display()));
                return Ok(false);
            }
        };
        match pin_check(file.as_deref(), &self.key_id, &fp) {
            Pin::Match => Ok(true),
            Pin::Changed => Ok(false),
            Pin::New(text) => {
                // Trust on first use. A pin that cannot be saved would be trusted again blindly
                // next time, so the connection is refused instead.
                if let Err(e) = write_atomic(&self.known, &text) {
                    *self.refused.lock().unwrap_or_else(|e| e.into_inner()) = Some(format!("Không lưu được host key vào {}: {e}", self.known.display()));
                    return Ok(false);
                }
                Ok(true)
            }
            Pin::Unreadable(e) => {
                *self.refused.lock().unwrap_or_else(|e| e.into_inner()) =
                    Some(format!("File {} bị hỏng ({e}): sửa hoặc xoá file rồi thử lại", self.known.display()));
                Ok(false)
            }
        }
    }
}

type Handle = Arc<russh::client::Handle<Client>>;

/// Open connections by host id, each with the settings it was opened with.
fn pool() -> &'static Mutex<HashMap<String, (Host, Handle)>> {
    static P: OnceLock<Mutex<HashMap<String, (Host, Handle)>>> = OnceLock::new();
    P.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Whether a connection opened for `a` may serve `b`: without this check a command could run on
/// the server's OLD address after it was edited.
fn same_login(a: &Host, b: &Host) -> bool {
    (&a.host, a.port, &a.user, &a.auth, &a.secret, &a.key_path) == (&b.host, b.port, &b.user, &b.auth, &b.secret, &b.key_path)
}

const NO_PASSWORD: &str = "Chưa lưu mật khẩu cho host này";

/// The password or passphrase to log in with; `None` only for a key without a passphrase.
/// The page tells a login problem (never retried by itself) by the words "Chưa lưu mật khẩu".
fn usable_secret(h: &Host) -> Result<Option<String>, String> {
    match secret_of(h) {
        // hosts.json copied from another PC or Windows user.
        None if !h.secret.is_empty() => Err("Chưa lưu mật khẩu dùng được trên máy này (không giải mã được bản đã lưu): hãy nhập lại".into()),
        None if h.auth != "key" => Err(NO_PASSWORD.into()),
        s => Ok(s),
    }
}

async fn connect(st: &AppState, h: &Host) -> Result<Handle, String> {
    // Checked before the server is contacted: connections that never log in get this PC banned.
    let secret = usable_secret(h)?;
    let config = Arc::new(russh::client::Config {
        inactivity_timeout: Some(Duration::from_secs(600)),
        keepalive_interval: Some(Duration::from_secs(30)),
        ..Default::default()
    });
    let seen = Arc::new(std::sync::Mutex::new(None));
    let refused = Arc::new(std::sync::Mutex::new(None));
    let handler = Client {
        known: store_dir(st).join("known_hosts.json"),
        key_id: format!("{}:{}", h.host, h.port),
        seen: seen.clone(),
        refused: refused.clone(),
    };
    let addr = (h.host.as_str(), h.port);
    let mut session = tokio::time::timeout(Duration::from_secs(15), russh::client::connect(config, addr, handler))
        .await
        .map_err(|_| format!("Hết thời gian kết nối tới {}:{}", h.host, h.port))?
        .map_err(|e| match e {
            russh::Error::UnknownKey if refused.lock().map(|r| r.is_some()).unwrap_or(false) => {
                refused.lock().ok().and_then(|mut r| r.take()).unwrap_or_default()
            }
            russh::Error::UnknownKey => format!(
                "Host key của {}:{} đã THAY ĐỔI (hiện tại {}). Có thể bị tấn công MITM hoặc server được cài lại. Xoá dòng của host trong {} nếu bạn chắc chắn.",
                h.host,
                h.port,
                seen.lock().map(|s| s.clone()).unwrap_or_default().unwrap_or_default(),
                store_dir(st).join("known_hosts.json").display()
            ),
            e => format!("Không kết nối được {}:{}: {e}", h.host, h.port),
        })?;
    let ok = if h.auth == "key" {
        let path = if h.key_path.is_empty() {
            dirs::home_dir().map(|d| d.join(".ssh").join("id_ed25519")).filter(|p| p.is_file()).or_else(|| dirs::home_dir().map(|d| d.join(".ssh").join("id_rsa")))
        } else {
            Some(expand_home(&h.key_path))
        }
        .ok_or("Không tìm thấy private key")?;
        let key = russh::keys::load_secret_key(&path, secret.as_deref()).map_err(|e| format!("Không đọc được key {}: {e}", path.display()))?;
        let hash = session.best_supported_rsa_hash().await.ok().flatten().flatten();
        session
            .authenticate_publickey(&h.user, russh::keys::PrivateKeyWithHashAlg::new(Arc::new(key), hash))
            .await
            .map_err(|e| e.to_string())?
            .success()
    } else {
        let pw = secret.ok_or(NO_PASSWORD)?;
        session.authenticate_password(&h.user, pw).await.map_err(|e| e.to_string())?.success()
    };
    if !ok {
        return Err(format!("Đăng nhập SSH thất bại cho {}@{}", h.user, h.host));
    }
    Ok(Arc::new(session))
}

/// A key path as users type it: `~/.ssh/id_ed25519` (or `~\.ssh\…`, or `%USERPROFILE%\.ssh\…` as
/// the form suggests) is under the home folder.
fn expand_home(p: &str) -> PathBuf {
    let p = p.trim().trim_matches('"');
    const PROFILE: &str = "%USERPROFILE%";
    let after = match p.get(..PROFILE.len()) {
        Some(v) if v.eq_ignore_ascii_case(PROFILE) => Some(&p[PROFILE.len()..]),
        _ => p.strip_prefix('~'),
    };
    // Only a whole first component: "~user/k" is another folder.
    let rest = after.and_then(|r| if r.is_empty() { Some(r) } else { r.strip_prefix(['/', '\\']) });
    match (rest, dirs::home_dir()) {
        (Some(r), Some(h)) if r.is_empty() => h,
        (Some(r), Some(h)) => h.join(r),
        _ => PathBuf::from(p),
    }
}

async fn handle_for(st: &AppState, id: &str) -> Result<(Host, Handle), String> {
    let find = || -> Result<Host, String> { load_hosts_strict(st)?.into_iter().find(|h| h.id == id).ok_or_else(|| "Không tìm thấy host".to_string()) };
    // The saved host is always read under the pool lock: a save writes the file first and then
    // takes this lock, so the settings compared here are never older than the pool.
    let h = {
        let mut p = pool().lock().await;
        let h = find()?;
        if let Some((with, c)) = p.get(id) {
            if !c.is_closed() && same_login(with, &h) {
                return Ok((h, c.clone()));
            }
            p.remove(id);
        }
        h
    };
    // The pool lock is not held while connecting: one slow or dead host used to block every
    // request to every other host. The whole login (not only the TCP connect) has a deadline.
    let c = tokio::time::timeout(CONNECT_DEADLINE, connect(st, &h))
        .await
        .map_err(|_| format!("Hết thời gian đăng nhập SSH vào {}:{}", h.host, h.port))??;
    let mut p = pool().lock().await;
    let now = find()?; // deleted meanwhile: an error, and our connection is dropped
    if !same_login(&h, &now) {
        // Not retried on the new address: the command was meant for the server shown before
        // the edit, and a kill or restart must not hit another machine.
        return Err(EDITED.into());
    }
    if let Some((with, other)) = p.get(id) {
        // Another request connected meanwhile: share its connection, drop ours.
        if !other.is_closed() && same_login(with, &now) {
            return Ok((now, other.clone()));
        }
    }
    p.insert(id.to_string(), (now.clone(), c.clone()));
    Ok((now, c))
}

/// Opens a session channel on host `id`; retries once on a fresh connection if the pooled one
/// is dead. Nothing has been sent to run yet, so the retry never runs a command twice.
async fn open_channel(st: &AppState, id: &str) -> Result<(Host, Handle, russh::Channel<russh::client::Msg>), String> {
    let mut last = String::new();
    let mut first: Option<Host> = None;
    for _ in 0..2 {
        let (h, handle) = handle_for(st, id).await?;
        if first.as_ref().is_some_and(|f| !same_login(f, &h)) {
            return Err(EDITED.into());
        }
        first = Some(h.clone());
        // After sleep or a network change a dead connection only fails once its keepalives run
        // out (about two minutes): do not wait for that.
        last = match tokio::time::timeout(OPEN_DEADLINE, handle.channel_open_session()).await {
            Ok(Ok(ch)) => return Ok((h, handle, ch)),
            Ok(Err(e)) => e.to_string(),
            Err(_) => format!("Hết thời gian kết nối tới {}:{}", h.host, h.port),
        };
        tracing::debug!("ssh reconnect after: {last}");
        // Drop only the connection that failed, not a new one another request just opened.
        let mut p = pool().lock().await;
        if p.get(id).is_some_and(|(_, c)| Arc::ptr_eq(c, &handle)) {
            p.remove(id);
        }
    }
    Err(last)
}

const CONNECT_DEADLINE: Duration = Duration::from_secs(40);
const EDITED: &str = "Thông tin server vừa được sửa trong lúc đăng nhập: hãy thử lại";
const OPEN_DEADLINE: Duration = Duration::from_secs(12);
/// Output kept from one command; past it the command's channel is closed.
const MAX_STDOUT: usize = 16 << 20;
const MAX_STDERR: usize = 1 << 20;

pub struct ExecOut {
    code: Option<u32>,
    stdout: String,
    stderr: String,
    /// The output is not complete: it passed [`MAX_STDOUT`], or was still coming
    /// [`AFTER_EXIT_TOTAL`] after the command exited.
    truncated: bool,
}

/// Appends `data` to `buf` up to `max` bytes; false when something did not fit.
fn push_capped(buf: &mut Vec<u8>, data: &[u8], max: usize) -> bool {
    let room = max.saturating_sub(buf.len());
    buf.extend_from_slice(&data[..data.len().min(room)]);
    data.len() <= room
}

async fn run(mut ch: russh::Channel<russh::client::Msg>, cmd: &str, stdin: Option<String>, timeout: Duration) -> Result<ExecOut, String> {
    ch.exec(true, cmd.as_bytes()).await.map_err(|e| e.to_string())?;
    if let Some(input) = stdin {
        ch.data(input.as_bytes()).await.map_err(|e| e.to_string())?;
    }
    // Always end stdin: a command that reads it (`cat`, a prompt) gets EOF instead of hanging
    // until the timeout.
    ch.eof().await.map_err(|e| e.to_string())?;
    let got = collect(&mut ch, timeout, AFTER_EXIT_IDLE, AFTER_EXIT_TOTAL).await;
    if got.end != End::Closed {
        // The command may still be running and writing: close its channel instead of leaving it
        // open (and stalled) on the shared connection.
        let _ = ch.close().await;
    }
    match got.end {
        End::TimedOut => return Err(format!("Lệnh chạy quá {} giây", timeout.as_secs())),
        End::Rejected => return Err("Server từ chối chạy lệnh".into()),
        // The connection dropped: partial output must not pass for the command's full result.
        End::Closed if !got.ended => return Err("Mất kết nối SSH khi lệnh đang chạy: không rõ lệnh đã chạy xong hay chưa".into()),
        _ => {}
    }
    Ok(ExecOut {
        code: got.code,
        stdout: String::from_utf8_lossy(&got.out).into_owned(),
        stderr: String::from_utf8_lossy(&got.err).into_owned(),
        truncated: got.truncated,
    })
}

/// Once the command has exited, its channel is read on until it stays quiet this long…
const AFTER_EXIT_IDLE: Duration = Duration::from_secs(2);
/// …and at most this long: a background job may hold the output open, or write to it, for ever.
const AFTER_EXIT_TOTAL: Duration = Duration::from_secs(10);

/// Where [`collect`] reads from: an SSH channel, or a queue in the tests.
trait Messages: Send {
    fn next(&mut self) -> impl std::future::Future<Output = Option<russh::ChannelMsg>> + Send;
}
impl Messages for russh::Channel<russh::client::Msg> {
    fn next(&mut self) -> impl std::future::Future<Output = Option<russh::ChannelMsg>> + Send {
        self.wait()
    }
}

#[derive(Debug, PartialEq)]
enum End {
    /// The channel has no more messages.
    Closed,
    /// The command exited, but something it started still holds the channel open.
    LeftOpen,
    /// The output passed [`MAX_STDOUT`].
    Full,
    /// The command did not exit in time.
    TimedOut,
    /// The server refuses to run commands.
    Rejected,
}

struct Collected {
    out: Vec<u8>,
    err: Vec<u8>,
    code: Option<u32>,
    /// Some sign that the command ended was seen (exit status or signal, EOF, close).
    ended: bool,
    truncated: bool,
    end: End,
}

/// Reads a command's output until its channel closes. `timeout` is for the command itself: after
/// its exit only a background job (`nohup ./app &`) can still hold the channel open, and waiting
/// for that job used to end as "timed out", without the exit code and the output.
async fn collect<M: Messages>(src: &mut M, timeout: Duration, idle: Duration, total: Duration) -> Collected {
    use tokio::time::Instant;
    let mut c = Collected { out: Vec::new(), err: Vec::new(), code: None, ended: false, truncated: false, end: End::Closed };
    let mut limit = Instant::now() + timeout;
    // When reading ends for good, once the command has exited.
    let mut last_call: Option<Instant> = None;
    loop {
        let msg = match tokio::time::timeout_at(limit, src.next()).await {
            Ok(Some(m)) => m,
            Ok(None) => break,
            Err(_) => {
                c.end = if last_call.is_some() { End::LeftOpen } else { End::TimedOut };
                // Output was still coming when reading stopped: say that it is not all.
                c.truncated |= last_call.is_some_and(|t| limit >= t);
                break;
            }
        };
        match msg {
            russh::ChannelMsg::Data { data } => {
                if !push_capped(&mut c.out, &data, MAX_STDOUT) {
                    c.truncated = true;
                    c.end = End::Full;
                    break;
                }
            }
            russh::ChannelMsg::ExtendedData { data, .. } => {
                push_capped(&mut c.err, &data, MAX_STDERR);
            }
            russh::ChannelMsg::ExitStatus { exit_status } => {
                c.code = Some(exit_status);
                c.ended = true;
                last_call.get_or_insert(Instant::now() + total);
            }
            russh::ChannelMsg::ExitSignal { .. } => {
                c.ended = true;
                last_call.get_or_insert(Instant::now() + total);
            }
            russh::ChannelMsg::Eof | russh::ChannelMsg::Close => c.ended = true,
            // The server refuses to run commands (SFTP-only account…) and may keep the
            // channel open: waiting would only end at the timeout.
            russh::ChannelMsg::Failure => {
                c.end = End::Rejected;
                break;
            }
            _ => {}
        }
        if let Some(t) = last_call {
            limit = t.min(Instant::now() + idle);
        }
    }
    c
}

/// The command line run for `/linux/exec`. With sudo the command runs in `sh -c`, its stdin
/// set to /dev/null first: when sudo does not ask for the password (cached, NOPASSWD) the
/// password sent on stdin is never read by the command itself.
fn sudo_command(cmd: &str, password: bool) -> String {
    let quoted = format!("exec </dev/null; {cmd}").replace('\'', r"'\''");
    if password {
        format!("sudo -S -p '' sh -c '{quoted}'")
    } else {
        format!("sudo -n sh -c '{quoted}'")
    }
}

/// Runs `cmd` on host `id`. A dead pooled connection is replaced before the command is sent
/// (see [`open_channel`]). A command that may have started is never sent twice (a lost connection
/// after `systemctl restart` or `rm` must not run it again).
async fn exec_on(st: &AppState, id: &str, cmd: &str, sudo: bool, timeout: Duration) -> Result<ExecOut, String> {
    // `_handle` keeps the connection open until the command ends, even if the pool drops it.
    let (h, _handle, ch) = open_channel(st, id).await?;
    let (cmd, input) = if sudo && h.user != "root" {
        match (h.auth.as_str(), secret_of(&h)) {
            ("password", Some(pw)) => (sudo_command(cmd, true), Some(format!("{pw}\n"))),
            _ => (sudo_command(cmd, false), None),
        }
    } else {
        (cmd.to_string(), None)
    };
    run(ch, &cmd, input, timeout).await
}

#[derive(Deserialize)]
struct ExecReq {
    id: String,
    cmd: String,
    #[serde(default)]
    sudo: bool,
    #[serde(default)]
    timeout: Option<u64>,
}

async fn exec(State(st): State<AppState>, Json(r): Json<ExecReq>) -> Response {
    let t = Duration::from_secs(r.timeout.unwrap_or(120).clamp(1, 3600));
    match exec_on(&st, &r.id, &r.cmd, r.sudo, t).await {
        Ok(o) => Json(json!({ "code": o.code, "stdout": o.stdout, "stderr": o.stderr, "truncated": o.truncated })).into_response(),
        Err(e) => err(StatusCode::BAD_GATEWAY, e),
    }
}

async fn test_host(State(st): State<AppState>, Json(r): Json<IdReq>) -> Response {
    pool().lock().await.remove(&r.id);
    match exec_on(&st, &r.id, "uname -a", false, Duration::from_secs(20)).await {
        Ok(o) => Json(json!({ "ok": true, "uname": o.stdout.trim() })).into_response(),
        Err(e) => err(StatusCode::BAD_GATEWAY, e),
    }
}

// ================================================================== overview

/// One round trip: every section is printed between markers and parsed here.
/// df: tried again without -x (BusyBox) only when it printed nothing. It also exits 1 after a full
/// table when a single mount cannot be read, and a second table would list every disk twice.
const OVERVIEW_SCRIPT: &str = r#"export LC_ALL=C
s() { echo "@@@$1"; }
s host; hostname
s os; (. /etc/os-release 2>/dev/null && echo "$PRETTY_NAME") || uname -s
s kernel; uname -r
s arch; uname -m
s uptime; cat /proc/uptime
s load; cat /proc/loadavg
s ncpu; nproc 2>/dev/null || grep -c ^processor /proc/cpuinfo
s stat1; head -1 /proc/stat
sleep 0.4
s stat2; head -1 /proc/stat
s mem; cat /proc/meminfo
s df; d=$(df -PTk -x tmpfs -x devtmpfs -x squashfs 2>/dev/null); [ -n "$d" ] || d=$(df -PTk 2>/dev/null); printf '%s\n' "$d" | awk 'NR==1 || ($2!="tmpfs" && $2!="devtmpfs" && $2!="squashfs" && $7 !~ /^\/etc\//)'
s ps; { ps -eo pid,user,pcpu,pmem,rss,etime,comm --sort=-pcpu 2>/dev/null || ps 2>/dev/null; } | head -n 31
s svc; systemctl list-units --type=service --all --no-pager --no-legend --plain 2>/dev/null
s net; ip -brief addr 2>/dev/null || ip -o -4 addr 2>/dev/null | awk '{print $2, "UP", $4}'
s who; who 2>/dev/null
s ports; (ss -Htuln 2>/dev/null || netstat -tuln 2>/dev/null | tail -n +3) | head -n 60
s docker; command -v docker >/dev/null 2>&1 && { docker ps -a --format '{{.ID}}|{{.Names}}|{{.Image}}|{{.State}}|{{.Status}}' 2>/dev/null || docker ps -a --format '{{.ID}}|{{.Names}}|{{.Image}}||{{.Status}}' 2>/dev/null || { e=$(docker ps 2>&1 >/dev/null | grep -v ^WARNING | head -n 1); echo "!$e"; }; }
s end
"#;

fn sections(out: &str) -> HashMap<&str, &str> {
    let mut m = HashMap::new();
    let mut rest = out;
    while let Some(i) = rest.find("@@@") {
        let after = &rest[i + 3..];
        let name_end = after.find('\n').unwrap_or(after.len());
        let name = after[..name_end].trim();
        let body_start = (name_end + 1).min(after.len());
        let body = &after[body_start..];
        let end = body.find("@@@").unwrap_or(body.len());
        m.insert(name, body[..end].trim_end());
        rest = &body[end..];
    }
    m
}

fn cpu_percent(a: &str, b: &str) -> Option<f64> {
    // The first 8 counters only: guest time (9th, 10th) is already part of user and nice.
    let nums = |s: &str| -> Vec<u64> { s.split_whitespace().skip(1).take(8).filter_map(|x| x.parse().ok()).collect() };
    let (x, y) = (nums(a), nums(b));
    if x.len() < 4 || y.len() < 4 {
        return None;
    }
    let idle = |v: &[u64]| v[3].saturating_add(v.get(4).copied().unwrap_or(0));
    let total = |v: &[u64]| v.iter().fold(0u64, |a, x| a.saturating_add(*x));
    let dt = total(&y).saturating_sub(total(&x)) as f64;
    let di = idle(&y).saturating_sub(idle(&x)) as f64;
    (dt > 0.0).then(|| ((dt - di) / dt * 100.0).clamp(0.0, 100.0))
}

pub fn parse_overview(out: &str) -> Value {
    let s = sections(out);
    let g = |k: &str| s.get(k).copied().unwrap_or("");
    let mem: HashMap<&str, u64> = g("mem")
        .lines()
        .filter_map(|l| {
            let (k, v) = l.split_once(':')?;
            Some((k.trim(), v.split_whitespace().next()?.parse::<u64>().ok()?.saturating_mul(1024)))
        })
        .collect();
    let m = |k: &str| mem.get(k).copied().unwrap_or(0);
    // Kernels before 3.14 have no MemAvailable; taking it as 0 showed the memory 100% used.
    let available = mem.get("MemAvailable").copied().unwrap_or_else(|| m("MemFree").saturating_add(m("Buffers")).saturating_add(m("Cached")));
    let kib = |s: &str| s.parse::<u64>().unwrap_or(0).saturating_mul(1024);
    let disks: Vec<Value> = g("df")
        .lines()
        .skip(1)
        .filter_map(|l| {
            let f: Vec<&str> = l.split_whitespace().collect();
            (f.len() >= 7).then(|| {
                json!({ "fs": f[0], "type": f[1], "size": kib(f[2]), "used": kib(f[3]),
                        "avail": kib(f[4]), "pct": f[5].trim_end_matches('%').parse::<u32>().unwrap_or(0), "mount": f[6..].join(" ") })
            })
        })
        .collect();
    let procs = parse_ps_table(g("ps"));
    let services: Vec<Value> = g("svc")
        .lines()
        .filter_map(|l| {
            let f: Vec<&str> = l.split_whitespace().collect();
            (f.len() >= 4 && f[0].ends_with(".service")).then(|| {
                json!({ "name": f[0].trim_end_matches(".service"), "load": f[1], "active": f[2], "sub": f[3], "desc": f[4..].join(" ") })
            })
        })
        .collect();
    let net: Vec<Value> = g("net")
        .lines()
        .filter_map(|l| {
            let f: Vec<&str> = l.split_whitespace().collect();
            (f.len() >= 2).then(|| json!({ "iface": f[0], "state": f[1], "addrs": f[2..] }))
        })
        .collect();
    let ports: Vec<Value> = g("ports")
        .lines()
        .filter_map(|l| {
            let f: Vec<&str> = l.split_whitespace().collect();
            // ss: netid state recv send local peer ; netstat: proto recv send local foreign state
            if f.len() >= 5 && (f[0] == "tcp" || f[0] == "udp" || f[0].starts_with("tcp") || f[0].starts_with("udp")) {
                let local = if f[1].chars().all(|c| c.is_ascii_digit()) { f[3] } else { f[4] };
                Some(json!({ "proto": f[0], "local": local }))
            } else {
                None
            }
        })
        .collect();
    let docker = parse_docker(g("docker"));
    let load: Vec<f64> = g("load").split_whitespace().take(3).filter_map(|x| x.parse().ok()).collect();
    json!({
        "hostname": g("host").trim(), "os": g("os").trim(), "kernel": g("kernel").trim(), "arch": g("arch").trim(),
        "uptime": g("uptime").split_whitespace().next().and_then(|x| x.parse::<f64>().ok()).unwrap_or(0.0),
        "load": load, "ncpu": g("ncpu").trim().parse::<u32>().unwrap_or(1),
        "cpu": cpu_percent(g("stat1"), g("stat2")),
        "mem": { "total": m("MemTotal"), "available": available, "used": m("MemTotal").saturating_sub(available),
                 "buffers": m("Buffers"), "cached": m("Cached"), "swapTotal": m("SwapTotal"), "swapUsed": m("SwapTotal").saturating_sub(m("SwapFree")) },
        "disks": disks, "processes": procs, "services": services, "net": net, "ports": ports, "docker": docker, "dockerError": docker_error(g("docker")),
        "users": g("who").lines().filter(|l| !l.trim().is_empty()).collect::<Vec<_>>(),
        "systemd": !g("svc").is_empty(),
    })
}

/// A `ps` table with a header line: GNU `ps -eo pid,user,pcpu,pmem,rss,etime,comm`, or BusyBox's
/// plain `ps` ("PID USER TIME COMMAND" / "PID USER VSZ STAT COMMAND") when the GNU flags fail.
/// The columns are found by their header; the last one (the command) keeps its spaces. Values a
/// table does not have (BusyBox has no %CPU) are null.
pub fn parse_ps_table(text: &str) -> Vec<Value> {
    let mut lines = text.lines().filter(|l| !l.trim().is_empty());
    let Some(head) = lines.next() else { return vec![] };
    let cols: Vec<String> = head.split_whitespace().map(str::to_ascii_uppercase).collect();
    if cols.len() < 2 || cols[0] != "PID" {
        return vec![];
    }
    let at = |names: &[&str]| cols.iter().position(|c| names.contains(&c.as_str()));
    let (user, cpu, mem, rss, time) = (at(&["USER", "UID"]), at(&["%CPU"]), at(&["%MEM"]), at(&["RSS"]), at(&["ELAPSED", "TIME"]));
    lines
        .filter_map(|l| {
            let mut f: Vec<&str> = l.split_whitespace().collect();
            if f.len() < cols.len() {
                return None;
            }
            let cmd = f.split_off(cols.len() - 1).join(" ");
            let pid = f[0].parse::<u32>().ok()?;
            let get = |i: Option<usize>| i.and_then(|i| f.get(i).copied());
            let num = |i: Option<usize>| get(i).and_then(|x| x.parse::<f64>().ok());
            Some(json!({ "pid": pid, "user": get(user).unwrap_or(""), "cpu": num(cpu), "mem": num(mem),
                         "rss": get(rss).and_then(|x| x.parse::<u64>().ok()).map(|k| k.saturating_mul(1024)), "time": get(time).unwrap_or(""), "cmd": cmd }))
        })
        .collect()
}

/// `docker ps -a` lines "id|name|image|state|status"; an empty state (Docker before 1.13 has no
/// {{.State}}) is read from the status ("Up 2 hours" is running). Old "name|image|status" lines
/// are read too.
pub fn parse_docker(text: &str) -> Vec<Value> {
    text.lines()
        .filter(|l| !l.starts_with('!'))
        .filter_map(|l| {
            let l = l.trim_end_matches('\r');
            let f: Vec<&str> = l.splitn(5, '|').collect();
            let (id, name, image, state, status) = match f.len() {
                5 => (f[0], f[1], f[2], f[3], f[4]),
                3 => ("", f[0], f[1], "", f[2]),
                _ => return None,
            };
            if name.trim().is_empty() {
                return None;
            }
            let state = if state.trim().is_empty() { docker_state_of(status) } else { state.trim().to_ascii_lowercase() };
            Some(json!({ "id": id.trim(), "name": name.trim(), "image": image.trim(), "state": state, "status": status.trim() }))
        })
        .collect()
}

/// Why `docker ps` failed (the script's "!…" line): the login may not read Docker, or its daemon
/// is off. None when it worked or there is no Docker.
fn docker_error(text: &str) -> Option<&str> {
    text.lines().find_map(|l| l.strip_prefix('!')).map(|e| if e.trim().is_empty() { "docker ps" } else { e.trim() })
}

/// The state word of a `docker ps` status: "Up 3 hours (Paused)" is paused, "Exited (0) …" exited.
fn docker_state_of(status: &str) -> String {
    let s = status.trim().to_ascii_lowercase();
    let st = if s.starts_with("up") {
        if s.contains("(paused)") { "paused" } else { "running" }
    } else if s.starts_with("exited") {
        "exited"
    } else if s.starts_with("created") {
        "created"
    } else if s.starts_with("restarting") {
        "restarting"
    } else if s.starts_with("removal") {
        "removing"
    } else if s.starts_with("dead") {
        "dead"
    } else {
        ""
    };
    st.to_string()
}

async fn overview(State(st): State<AppState>, Json(r): Json<IdReq>) -> Response {
    match exec_on(&st, &r.id, OVERVIEW_SCRIPT, false, Duration::from_secs(30)).await {
        Ok(o) => Json(parse_overview(&o.stdout)).into_response(),
        Err(e) => err(StatusCode::BAD_GATEWAY, e),
    }
}

// ================================================================== interactive shell

#[derive(Deserialize)]
struct ShellQ {
    id: String,
    #[serde(default = "d_cols")]
    cols: u32,
    #[serde(default = "d_rows")]
    rows: u32,
}
fn d_cols() -> u32 {
    120
}
fn d_rows() -> u32 {
    32
}
/// A terminal size from the client, kept in the range the local terminal accepts.
fn pty_dim(v: u64) -> u32 {
    v.clamp(2, 1000) as u32
}

/// WebSocket ↔ remote PTY. Binary frames carry terminal data; text frames carry
/// `{"resize":[cols,rows]}` (same protocol as /api/term).
async fn shell(State(st): State<AppState>, ws: WebSocketUpgrade, Query(q): Query<ShellQ>) -> Response {
    ws.on_upgrade(move |mut sock| async move {
        let fail = |e: String| Message::Binary(format!("\r\n\x1b[31m{e}\x1b[0m\r\n").into_bytes().into());
        let ch = async {
            let (_, handle, ch) = open_channel(&st, &q.id).await?;
            ch.request_pty(false, "xterm-256color", pty_dim(q.cols as u64), pty_dim(q.rows as u64), 0, 0, &[]).await.map_err(|e| e.to_string())?;
            ch.request_shell(false).await.map_err(|e| e.to_string())?;
            Ok::<_, String>((handle, ch))
        }
        .await;
        // `_handle` keeps the connection open as long as this shell.
        let (_handle, ch) = match ch {
            Ok(c) => c,
            Err(e) => {
                let _ = sock.send(fail(e)).await;
                return;
            }
        };
        // Input and output run side by side: sending waits while the remote program does not read,
        // and if the output were not read meanwhile (a big paste being echoed) it would fill up
        // and block the whole connection for good, with every other request to this host.
        let (mut rx, tx) = ch.split();
        let (mut sink, mut stream) = sock.split();
        let output = async {
            let mut deadline = None;
            loop {
                let msg = match deadline {
                    None => rx.wait().await,
                    Some(t) => tokio::time::timeout_at(t, rx.wait()).await.unwrap_or(None),
                };
                match msg {
                    Some(russh::ChannelMsg::Data { data }) | Some(russh::ChannelMsg::ExtendedData { data, .. }) => {
                        if sink.send(Message::Binary(data.to_vec().into())).await.is_err() {
                            break;
                        }
                    }
                    // The last output may come after the exit status; a background job holding
                    // the terminal must not keep the closed shell open though.
                    Some(russh::ChannelMsg::ExitStatus { .. }) | Some(russh::ChannelMsg::ExitSignal { .. }) => {
                        deadline.get_or_insert(tokio::time::Instant::now() + Duration::from_secs(2));
                    }
                    Some(russh::ChannelMsg::Eof) | Some(russh::ChannelMsg::Close) | None => break,
                    _ => {}
                }
            }
        };
        let input = async {
            while let Some(Ok(m)) = stream.next().await {
                match m {
                    Message::Binary(b) => {
                        if tx.data(&b[..]).await.is_err() {
                            break;
                        }
                    }
                    Message::Text(t) => {
                        let Ok(v) = serde_json::from_str::<Value>(&t) else { continue };
                        if let Some(r) = v.get("resize").and_then(|r| r.as_array()) {
                            let c = r.first().and_then(|x| x.as_u64()).unwrap_or(80);
                            let rws = r.get(1).and_then(|x| x.as_u64()).unwrap_or(24);
                            let _ = tx.window_change(pty_dim(c), pty_dim(rws), 0, 0).await;
                        } else if let Some(d) = v.get("data").and_then(|d| d.as_str()) {
                            if tx.data(d.as_bytes()).await.is_err() {
                                break;
                            }
                        }
                    }
                    Message::Close(_) => break,
                    _ => {}
                }
            }
        };
        tokio::select! {
            _ = output => {}
            _ = input => {}
        }
        // Unread output would keep the connection waiting for this shell.
        drop(rx);
        let _ = tx.close().await;
        let _ = sink.send(Message::Binary(b"\r\n[SSH session closed]\r\n".to_vec().into())).await;
    })
}

// ================================================================== DPAPI

#[cfg(windows)]
mod dpapi {
    use windows_sys::Win32::{
        Foundation::LocalFree,
        Security::Cryptography::{CryptProtectData, CryptUnprotectData, CRYPT_INTEGER_BLOB},
    };

    fn call(data: &[u8], protect: bool) -> Option<Vec<u8>> {
        unsafe {
            let input = CRYPT_INTEGER_BLOB { cbData: data.len() as u32, pbData: data.as_ptr() as *mut u8 };
            let mut out = CRYPT_INTEGER_BLOB { cbData: 0, pbData: std::ptr::null_mut() };
            let ok = if protect {
                CryptProtectData(&input, std::ptr::null(), std::ptr::null(), std::ptr::null(), std::ptr::null(), 0, &mut out)
            } else {
                CryptUnprotectData(&input, std::ptr::null_mut(), std::ptr::null(), std::ptr::null(), std::ptr::null(), 0, &mut out)
            };
            if ok == 0 {
                return None;
            }
            let v = std::slice::from_raw_parts(out.pbData, out.cbData as usize).to_vec();
            LocalFree(out.pbData as _);
            Some(v)
        }
    }
    pub fn protect(data: &[u8]) -> Vec<u8> {
        call(data, true).unwrap_or_default()
    }
    pub fn unprotect(data: &[u8]) -> Option<Vec<u8>> {
        call(data, false)
    }
}

#[cfg(not(windows))]
mod dpapi {
    // Non-Windows builds keep the secret as-is (the data folder is private to the user).
    pub fn protect(data: &[u8]) -> Vec<u8> {
        data.to_vec()
    }
    pub fn unprotect(data: &[u8]) -> Option<Vec<u8>> {
        Some(data.to_vec())
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn overview_parse() {
        let out = "@@@host\nweb1\n@@@os\nUbuntu 24.04 LTS\n@@@uptime\n3600.5 100\n@@@load\n0.10 0.20 0.30 1/100 42\n@@@ncpu\n4\n@@@stat1\ncpu  100 0 100 800 0 0 0 0\n@@@stat2\ncpu  150 0 150 900 0 0 0 0\n@@@mem\nMemTotal: 1000 kB\nMemAvailable: 400 kB\n@@@df\nFilesystem Type 1024-blocks Used Available Capacity Mounted on\n/dev/sda1 ext4 100 50 50 50% /\n@@@svc\nnginx.service loaded active running A high performance web server\n@@@end\n";
        let v = super::parse_overview(out);
        assert_eq!(v["hostname"], "web1");
        assert_eq!(v["ncpu"], 4);
        assert_eq!(v["cpu"].as_f64().unwrap().round(), 50.0);
        assert_eq!(v["mem"]["used"], 600 * 1024);
        assert_eq!(v["disks"][0]["mount"], "/");
        assert_eq!(v["services"][0]["name"], "nginx");
    }

    #[test]
    fn overview_old_kernel_and_absurd_numbers() {
        // No MemAvailable (kernel before 3.14): free + buffers + cached.
        let v = super::parse_overview("@@@mem\nMemTotal: 1000 kB\nMemFree: 100 kB\nBuffers: 50 kB\nCached: 250 kB\n@@@end\n");
        assert_eq!(v["mem"]["available"], 400 * 1024);
        assert_eq!(v["mem"]["used"], 600 * 1024);
        // Numbers that do not fit once turned into bytes must not panic.
        let max = u64::MAX;
        let v = super::parse_overview(&format!("@@@mem\nMemTotal: {max} kB\n@@@df\nhead\n/dev/a ext4 {max} 1 1 1% /\n@@@end\n"));
        assert_eq!(v["disks"][0]["size"], max);
        // Guest time is already counted in user time: 100 busy of 200.
        assert_eq!(super::cpu_percent("cpu 0 0 0 0 0 0 0 0 0 0", "cpu 100 0 0 100 0 0 0 0 100 0"), Some(50.0));
    }

    #[test]
    fn pooled_connection_only_serves_the_same_login() {
        let a = super::Host { id: "x".into(), name: "a".into(), host: "h1".into(), port: 22, user: "u".into(), ..Default::default() };
        // A new name or group needs no new login.
        assert!(super::same_login(&a, &super::Host { name: "b".into(), group: "g".into(), ..a.clone() }));
        assert!(!super::same_login(&a, &super::Host { host: "h2".into(), ..a.clone() }));
        assert!(!super::same_login(&a, &super::Host { port: 23, ..a.clone() }));
        assert!(!super::same_login(&a, &super::Host { user: "root".into(), ..a.clone() }));
        assert!(!super::same_login(&a, &super::Host { secret: "00".into(), ..a.clone() }));
        assert!(!super::same_login(&a, &super::Host { auth: "key".into(), ..a.clone() }));
        assert!(!super::same_login(&a, &super::Host { key_path: "~/.ssh/other".into(), ..a.clone() }));
    }

    #[test]
    fn missing_or_unreadable_secret_is_a_login_problem() {
        let pw = super::Host { auth: "password".into(), ..Default::default() };
        assert_eq!(super::usable_secret(&pw), Err(super::NO_PASSWORD.to_string()));
        // A key without a passphrase needs no secret.
        assert_eq!(super::usable_secret(&super::Host { auth: "key".into(), ..Default::default() }), Ok(None));
        // Not hex, so it can never be decrypted.
        for auth in ["password", "key"] {
            let e = super::usable_secret(&super::Host { auth: auth.into(), secret: "zz".into(), ..Default::default() }).unwrap_err();
            assert!(e.contains("Chưa lưu mật khẩu"), "{e}");
        }
    }

    #[test]
    fn ps_tables_gnu_and_busybox() {
        let gnu = "  PID USER     %CPU %MEM   RSS     ELAPSED COMMAND\n    1 root      0.0  0.1 11920 10-02:03:04 systemd\n  523 www-data 12.5  3.2 204800 05:06 nginx: worker\n";
        let v = super::parse_ps_table(gnu);
        assert_eq!(v.len(), 2);
        assert_eq!(v[1]["user"], "www-data");
        assert_eq!(v[1]["cpu"], 12.5);
        assert_eq!(v[1]["rss"], 204800 * 1024);
        assert_eq!(v[1]["time"], "05:06");
        assert_eq!(v[1]["cmd"], "nginx: worker");
        // BusyBox 1.3x (Alpine): no %CPU / %MEM / RSS.
        let bb = "PID   USER     TIME  COMMAND\n    1 root      0:00 /sbin/init\n   12 nginx     0:01 nginx: master process /usr/sbin/nginx -g daemon off;\n";
        let v = super::parse_ps_table(bb);
        assert_eq!(v.len(), 2);
        assert_eq!(v[1]["pid"], 12);
        assert_eq!(v[1]["user"], "nginx");
        assert!(v[1]["cpu"].is_null());
        assert!(v[1]["rss"].is_null());
        assert_eq!(v[1]["time"], "0:01");
        assert_eq!(v[1]["cmd"], "nginx: master process /usr/sbin/nginx -g daemon off;");
        // Older BusyBox: VSZ and STAT.
        let old = "  PID USER       VSZ STAT COMMAND\n    1 root      1508 S    init\n    2 root         0 SW<  [kthreadd]\n";
        let v = super::parse_ps_table(old);
        assert_eq!(v[1]["cmd"], "[kthreadd]");
        assert!(super::parse_ps_table("").is_empty());
        assert!(super::parse_ps_table("ps: bad -o argument 'pcpu'\n").is_empty());
    }

    #[test]
    fn docker_lines() {
        let out = "3f2a|web|nginx:1.27|running|Up 2 hours\nb7c1|db|postgres:16|exited|Exited (137) 3 days ago\n9e00|old|busybox||Created\nzz|cache|redis:7||Up 5 minutes (Paused)\nlegacy|alpine|Exited (0) 1 hour ago\n\ngarbage\n";
        let v = super::parse_docker(out);
        assert_eq!(v.len(), 5);
        assert_eq!(v[0]["id"], "3f2a");
        assert_eq!(v[0]["state"], "running");
        assert_eq!(v[1]["state"], "exited");
        assert_eq!(v[1]["status"], "Exited (137) 3 days ago");
        assert_eq!(v[2]["name"], "old");
        assert_eq!(v[2]["state"], "created");
        assert_eq!(v[3]["state"], "paused");
        assert_eq!(v[4]["name"], "legacy");
        assert_eq!(v[4]["image"], "alpine");
        assert_eq!(v[4]["state"], "exited");
        assert_eq!(super::docker_state_of("Restarting (1) 5 seconds ago"), "restarting");
        assert_eq!(super::docker_state_of("Removal In Progress"), "removing");
        assert_eq!(super::docker_state_of("Dead"), "dead");
        assert_eq!(super::docker_state_of("??"), "");
        // Refused: said so, and never a container.
        let no = "!permission denied while trying to connect: a|b|c\n";
        assert!(super::parse_docker(no).is_empty());
        assert_eq!(super::docker_error(no), Some("permission denied while trying to connect: a|b|c"));
        assert_eq!(super::docker_error("!\n"), Some("docker ps"));
        assert_eq!(super::docker_error(out), None);
    }

    #[test]
    fn host_key_pins() {
        use super::{pin_check, Pin};
        let Pin::New(text) = pin_check(None, "h:22", "SHA256:a") else { panic!("first use should pin") };
        assert_eq!(pin_check(Some(&text), "h:22", "SHA256:a"), Pin::Match);
        assert_eq!(pin_check(Some(&text), "h:22", "SHA256:b"), Pin::Changed);
        // A second host is added next to the first, which stays pinned.
        let Pin::New(two) = pin_check(Some(&text), "g:2222", "SHA256:c") else { panic!() };
        assert_eq!(pin_check(Some(&two), "h:22", "SHA256:b"), Pin::Changed);
        assert!(matches!(pin_check(Some("  \n"), "h:22", "x"), Pin::New(_)));
        // A damaged file is never replaced by a new one holding only this host.
        assert!(matches!(pin_check(Some("{\"h:22\": \"SHA256:a\""), "h:22", "SHA256:b"), Pin::Unreadable(_)));
    }

    #[test]
    fn sudo_never_feeds_the_password_to_the_command() {
        let c = super::sudo_command("cat /etc/it's", true);
        assert_eq!(c, r"sudo -S -p '' sh -c 'exec </dev/null; cat /etc/it'\''s'");
        assert!(super::sudo_command("id", false).starts_with("sudo -n sh -c 'exec </dev/null; id'"));
    }

    #[test]
    fn output_caps() {
        let mut b = Vec::new();
        assert!(super::push_capped(&mut b, b"abc", 5));
        assert!(!super::push_capped(&mut b, b"def", 5));
        assert_eq!(b, b"abcde");
        assert_eq!(super::pty_dim(0), 2);
        assert_eq!(super::pty_dim(u64::MAX), 1000);
    }

    #[test]
    fn key_paths_expand_home() {
        let home = dirs::home_dir().unwrap();
        assert_eq!(super::expand_home("~/.ssh/id_rsa"), home.join(".ssh/id_rsa"));
        assert_eq!(super::expand_home("~\\.ssh\\id_rsa"), home.join(".ssh\\id_rsa"));
        assert_eq!(super::expand_home(" ~ "), home);
        assert_eq!(super::expand_home("\"C:\\keys\\a b\""), std::path::PathBuf::from("C:\\keys\\a b"));
        // Only a leading "~/" is the home folder.
        assert_eq!(super::expand_home("/opt/~/k"), std::path::PathBuf::from("/opt/~/k"));
        assert_eq!(super::expand_home("~user/k"), std::path::PathBuf::from("~user/k"));
        // The path the form suggests.
        assert_eq!(super::expand_home("%USERPROFILE%\\.ssh\\id_ed25519"), home.join(".ssh\\id_ed25519"));
        assert_eq!(super::expand_home("%UserProfile%/.ssh/k"), home.join(".ssh/k"));
        assert_eq!(super::expand_home("%userprofile%"), home);
        assert_eq!(super::expand_home("%USERPROFILE%x\\k"), std::path::PathBuf::from("%USERPROFILE%x\\k"));
        // Not cut inside a character.
        assert_eq!(super::expand_home("%USERPROFILEế"), std::path::PathBuf::from("%USERPROFILEế"));
    }

    #[test]
    fn a_secret_is_never_kept_for_another_login_kind() {
        let host = |auth: &str| super::Host { auth: auth.into(), secret: "00".into(), ..Default::default() };
        let after = |from: &str, to: &str| {
            let mut h = host(from);
            super::set_auth(&mut h, to);
            (h.auth, h.secret)
        };
        // A passphrase would be sent to the server as the password.
        assert_eq!(after("key", "password"), ("password".into(), String::new()));
        assert_eq!(after("key", ""), ("password".into(), String::new()));
        assert_eq!(after("password", "key"), ("key".into(), String::new()));
        assert_eq!(after("", "key"), ("key".into(), String::new()));
        // Same kind: an empty secret field means "keep".
        assert_eq!(after("key", "key"), ("key".into(), "00".into()));
        assert_eq!(after("password", "password"), ("password".into(), "00".into()));
        assert_eq!(after("", "password"), ("password".into(), "00".into()));
    }

    type Queue = tokio::sync::mpsc::UnboundedReceiver<russh::ChannelMsg>;
    impl super::Messages for Queue {
        fn next(&mut self) -> impl std::future::Future<Output = Option<russh::ChannelMsg>> + Send {
            self.recv()
        }
    }

    #[tokio::test]
    async fn a_background_job_does_not_hide_the_result() {
        use super::{collect, End};
        use russh::ChannelMsg as M;
        use std::time::Duration;
        let ms = Duration::from_millis;
        let data = |t: &str| M::Data { data: t.as_bytes().to_vec().into() };

        // `nohup ./app & echo started`: exit status, late output, and the channel stays open.
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        for m in [data("star"), M::ExitStatus { exit_status: 3 }, data("ted\n")] {
            tx.send(m).unwrap();
        }
        let c = collect(&mut rx, Duration::from_secs(600), ms(50), Duration::from_secs(60)).await;
        assert_eq!((c.end, c.code, c.out.as_slice(), c.truncated), (End::LeftOpen, Some(3), &b"started\n"[..], false));

        // The job goes on writing: reading stops at the total limit and the output is marked cut.
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        tx.send(M::ExitStatus { exit_status: 0 }).unwrap();
        let job = tokio::spawn(async move {
            while tx.send(M::Data { data: b"x".to_vec().into() }).is_ok() {
                tokio::time::sleep(ms(5)).await;
            }
        });
        let c = collect(&mut rx, Duration::from_secs(600), Duration::from_secs(30), ms(100)).await;
        assert_eq!((c.end, c.code, c.truncated), (End::LeftOpen, Some(0), true));
        assert!(!c.out.is_empty());
        drop(rx);
        job.await.unwrap();

        // No exit: the command itself is too slow.
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        tx.send(data("a")).unwrap();
        assert_eq!(collect(&mut rx, ms(50), ms(10), ms(20)).await.end, End::TimedOut);

        // An ordinary end, and a connection lost half way.
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        for m in [data("a"), M::Eof, M::ExitStatus { exit_status: 0 }, M::Close] {
            tx.send(m).unwrap();
        }
        drop(tx);
        let c = collect(&mut rx, Duration::from_secs(60), Duration::from_secs(60), Duration::from_secs(60)).await;
        assert_eq!((c.end, c.ended, c.code, c.truncated), (End::Closed, true, Some(0), false));
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        tx.send(data("a")).unwrap();
        drop(tx);
        let c = collect(&mut rx, Duration::from_secs(60), Duration::from_secs(60), Duration::from_secs(60)).await;
        assert_eq!((c.end, c.ended), (End::Closed, false));
    }

    #[test]
    fn dpapi_roundtrip() {
        let e = super::dpapi::protect(b"secret");
        assert_eq!(super::dpapi::unprotect(&e).unwrap(), b"secret");
    }
}
