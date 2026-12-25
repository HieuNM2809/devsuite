//! The two integrated apps.
//!
//! * Strata DB Studio is linked as a library and served in-process on a random loopback port.
//! * Relay API client runs as the `relay-server` child process (built by this workspace from
//!   the fakepostman sources). Its UI files are embedded in this binary and extracted to the data
//!   folder, so the suite does not depend on the source folders at run time. Its `seed` folder is
//!   NOT embedded: it holds the developer's own collections, which must not ship to others.

use rust_embed::RustEmbed;
use std::{
    path::{Path, PathBuf},
    process::Stdio,
    sync::Mutex,
};

#[derive(RustEmbed)]
#[folder = "../../../fakepostman/public"]
#[allow_missing = true]
struct RelayPublic;

pub struct Services {
    strata_port: u16,
    strata_token: Option<String>,
    relay_port: Mutex<Option<u16>>,
    relay_error: Mutex<Option<String>>,
    relay_child: Mutex<Option<tokio::process::Child>>,
    /// Session cookie value of DevSuite's built-in Relay account (no login screen).
    relay_sid: Mutex<Option<String>>,
}

impl Services {
    pub async fn start(data_dir: &Path, token: Option<String>, dialog: Option<crate::DialogFn>) -> anyhow::Result<Self> {
        // Desktop: Strata's exports use the native "Save as" dialog, as in the standalone app.
        let save_dialog: Option<strata_server::SaveDialog> =
            dialog.map(|d| std::sync::Arc::new(move |name: String| d("save", &name)) as strata_server::SaveDialog);
        // ---- Strata (database client) -------------------------------------------------
        // Strata listens on a real loopback port even when the suite itself runs without a token
        // (the native app calls the suite in-process). A tokenless database server on a port any
        // web page can scan for would expose saved connections, so it always gets one; the UI
        // reaches it through strata_url(), which carries the token.
        let token = strata_token(token);
        let strata_state = strata_server::build_state(&strata_server::ServerOptions {
            // Shares connection profiles with the standalone Strata app, except in a test run.
            data_dir: std::env::var_os("DEVSUITE_NATIVE_STRATA_DIR").filter(|d| !d.is_empty()).map(std::path::PathBuf::from),
            token: token.clone(),
            save_dialog,
        })?;
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let strata_port = l.local_addr()?.port();
        tokio::spawn(async move {
            if let Err(e) = strata_server::serve_listener(l, strata_state, std::future::pending()).await {
                tracing::error!("strata server stopped: {e:#}");
            }
        });
        tracing::info!("database studio on http://127.0.0.1:{strata_port}");

        let s = Services {
            strata_port,
            strata_token: token,
            relay_port: Mutex::new(None),
            relay_error: Mutex::new(None),
            relay_child: Mutex::new(None),
            relay_sid: Mutex::new(None),
        };
        // ---- Relay (API client) ----------------------------------------------------------
        match start_relay(data_dir).await {
            Ok((port, child)) => {
                *s.relay_port.lock().unwrap() = Some(port);
                *s.relay_child.lock().unwrap() = Some(child);
                tracing::info!("api client on http://127.0.0.1:{port}");
                match relay_autologin(port, &data_dir.join("relay")).await {
                    Ok(sid) => *s.relay_sid.lock().unwrap() = sid,
                    Err(e) => tracing::warn!("api client auto sign-in failed: {e:#}"),
                }
            }
            Err(e) => {
                tracing::error!("api client not started: {e:#}");
                *s.relay_error.lock().unwrap() = Some(format!("{e:#}"));
            }
        }
        Ok(s)
    }

    pub fn strata_url(&self) -> String {
        match &self.strata_token {
            Some(t) => format!("http://127.0.0.1:{}/?token={t}", self.strata_port),
            None => format!("http://127.0.0.1:{}/", self.strata_port),
        }
    }

    pub fn relay_url(&self) -> Option<String> {
        self.relay_port.lock().unwrap().map(|p| format!("http://127.0.0.1:{p}/"))
    }

    pub fn relay_sid(&self) -> Option<String> {
        self.relay_sid.lock().unwrap().clone()
    }

    pub fn relay_error(&self) -> Option<String> {
        self.relay_error.lock().unwrap().clone()
    }

    /// Stops the child process (also happens automatically when this process dies, via a job object).
    pub fn shutdown(&self) {
        crate::arke_dock::shutdown();
        if let Some(mut c) = self.relay_child.lock().unwrap().take() {
            let _ = c.start_kill();
        }
    }
}

impl Drop for Services {
    fn drop(&mut self) {
        self.shutdown();
    }
}

/// The token Strata's loopback server is started with: the suite's, or a fresh random one.
fn strata_token(token: Option<String>) -> Option<String> {
    Some(token.filter(|t| !t.is_empty()).unwrap_or_else(crate::random_token))
}

/// Most bytes read back from the local Relay server for one sign-in request.
const MAX_RELAY_RESPONSE: u64 = 1024 * 1024;

/// The raw HTTP/1.1 request `relay_post` sends. Line ends are explicit CRLF (as HTTP requires),
/// not whatever line ends the source file was checked out with.
fn relay_request(port: u16, path: &str, body: &str) -> String {
    format!(
        "POST {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nContent-Type: application/json\r\nX-Relay: 1\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
}

/// Status, relay_sid cookie and body of a raw HTTP response (CRLF or bare LF line ends).
fn parse_relay_response(text: &str) -> (u16, Option<String>, String) {
    let (head, rest) = text.split_once("\r\n\r\n").or_else(|| text.split_once("\n\n")).unwrap_or((text, ""));
    let status = head.split_whitespace().nth(1).and_then(|x| x.parse().ok()).unwrap_or(0);
    let sid = head.lines().filter(|l| l.to_ascii_lowercase().starts_with("set-cookie:")).find_map(|l| {
        let v = l.split_once(':')?.1.trim();
        v.strip_prefix("relay_sid=").map(|t| t.split(';').next().unwrap_or("").trim().to_string()).filter(|t| !t.is_empty())
    });
    (status, sid, rest.to_string())
}

/// Minimal HTTP/1.1 POST to the local Relay server. Returns (status, set-cookie relay_sid, body).
async fn relay_post(port: u16, path: &str, body: &str) -> anyhow::Result<(u16, Option<String>, String)> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let fut = async {
        let mut s = tokio::net::TcpStream::connect(("127.0.0.1", port)).await?;
        s.write_all(relay_request(port, path, body).as_bytes()).await?;
        let mut buf = Vec::new();
        s.take(MAX_RELAY_RESPONSE).read_to_end(&mut buf).await?;
        anyhow::Ok(parse_relay_response(&String::from_utf8_lossy(&buf)))
    };
    // A Relay that accepts but never answers must not hold up DevSuite's start.
    tokio::time::timeout(std::time::Duration::from_secs(15), fut).await.map_err(|_| anyhow::anyhow!("api client did not answer"))?
}

/// User name and password of DevSuite's Relay account: from its file, or from the pending copy a
/// first run left when it was cut off before Relay's answer.
fn saved_account(file: &Path, pending: &Path) -> Option<(String, String)> {
    [file, pending].into_iter().find_map(|f| {
        let v: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(f).ok()?).ok()?;
        Some((v["username"].as_str()?.to_string(), v["password"].as_str().filter(|p| !p.is_empty())?.to_string()))
    })
}

/// Signs DevSuite in to Relay with its own built-in account, creating it on first run, so the
/// API client opens without a login screen. The account's random password stays in the data
/// folder (devsuite-account.json). Returns None if Relay already has other accounts that
/// DevSuite does not know (e.g. DEVSUITE_RELAY_DATA points at an existing Relay database).
async fn relay_autologin(port: u16, root: &Path) -> anyhow::Result<Option<String>> {
    let file = root.join("devsuite-account.json");
    let pending = root.join("devsuite-account.json.tmp");
    let keep_pending = || {
        // Never over a readable account file: that one holds the password in use.
        if pending.is_file() && saved_account(&file, &file).is_none() {
            if let Err(e) = std::fs::rename(&pending, &file) {
                tracing::warn!("api client account file not renamed: {e}");
            }
        }
    };
    let saved = saved_account(&file, &pending);
    if let Some((username, password)) = &saved {
        let body = serde_json::json!({ "username": username, "password": password }).to_string();
        let (st, sid, _) = relay_post(port, "/api/login", &body).await?;
        if st == 200 && sid.is_some() {
            keep_pending();
            return Ok(sid);
        }
    }
    // First run: create the admin account (only possible while Relay has no users).
    // A password already on file is used again, so trying another Relay database
    // (DEVSUITE_RELAY_DATA) cannot replace the only copy of the first one's password. A new one is
    // written down before the account exists: failing to save it afterwards would lock the account.
    let first = saved.is_none();
    let password = saved.map(|(_, p)| p).unwrap_or_else(crate::random_token);
    if first {
        std::fs::write(&pending, serde_json::json!({ "username": "devsuite", "password": password }).to_string())?;
    }
    let body = serde_json::json!({ "username": "devsuite", "name": "DevSuite", "password": password }).to_string();
    let (st, sid, resp) = relay_post(port, "/api/setup", &body).await?;
    if st == 200 && sid.is_some() {
        keep_pending();
        return Ok(sid);
    }
    if first && (400..500).contains(&st) {
        // Refused: Relay has its own accounts, this password belongs to none.
        let _ = std::fs::remove_file(&pending);
    }
    tracing::info!("api client keeps its own sign-in (setup: {st} {})", resp.trim());
    Ok(None)
}

fn relay_exe() -> Option<PathBuf> {
    if let Ok(p) = std::env::var("DEVSUITE_RELAY_EXE") {
        return Some(PathBuf::from(p));
    }
    let name = if cfg!(windows) { "relay-server.exe" } else { "relay-server" };
    let exe = std::env::current_exe().ok()?;
    let dir = exe.parent()?;
    [dir.join(name), dir.join("bin").join(name)].into_iter().find(|p| p.is_file())
}

fn extract<E: RustEmbed>(dest: &Path) -> anyhow::Result<()> {
    for file in E::iter() {
        let data = E::get(&file).expect("listed file");
        let path = dest.join(file.as_ref());
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        // Rewrite only when changed, so the folder stays stable between runs.
        if std::fs::read(&path).map(|old| old != *data.data).unwrap_or(true) {
            std::fs::write(&path, &data.data)?;
        }
    }
    Ok(())
}

async fn start_relay(data_dir: &Path) -> anyhow::Result<(u16, tokio::process::Child)> {
    let exe = relay_exe().ok_or_else(|| anyhow::anyhow!("relay-server executable not found next to DevSuite"))?;
    let root = data_dir.join("relay");
    let public = root.join("public");
    let seed = root.join("seed");
    {
        let (public, seed) = (public.clone(), seed.clone());
        tokio::task::spawn_blocking(move || {
            std::fs::create_dir_all(&seed)?;
            extract::<RelayPublic>(&public)
        })
        .await??;
    }
    if !public.join("index.html").is_file() {
        anyhow::bail!("relay UI was not embedded at build time");
    }
    let port = {
        let l = std::net::TcpListener::bind("127.0.0.1:0")?;
        l.local_addr()?.port()
    };
    let log = std::fs::File::create(root.join("relay-server.log"))?;
    let mut cmd = tokio::process::Command::new(&exe);
    cmd.env("PORT", port.to_string())
        .env("HOST", "127.0.0.1")
        .env("RELAY_PUBLIC", &public)
        // DEVSUITE_RELAY_DATA can point at an existing Relay data folder (e.g. fakepostman\data)
        // to reuse its accounts and collections.
        .env("RELAY_DATA", std::env::var_os("DEVSUITE_RELAY_DATA").map(PathBuf::from).unwrap_or_else(|| root.join("data")))
        .env("RELAY_SEED", &seed)
        .current_dir(&root)
        .stdin(Stdio::null())
        .stdout(log.try_clone()?)
        .stderr(log)
        .kill_on_drop(true);
    #[cfg(windows)]
    cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    let mut child = cmd.spawn()?;
    #[cfg(windows)]
    if let Some(pid) = child.id() {
        job::attach(pid);
    }
    // Wait until it accepts connections (max ~10 s).
    for _ in 0..100 {
        // Already gone (bad database, port taken meanwhile): say so now, and never talk to a
        // stranger that happens to listen on that port.
        if let Some(code) = child.try_wait()? {
            anyhow::bail!("relay-server stopped at start ({code}); see {}", root.join("relay-server.log").display());
        }
        if tokio::net::TcpStream::connect(("127.0.0.1", port)).await.is_ok() {
            return Ok((port, child));
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    anyhow::bail!("relay-server did not start; see {}", root.join("relay-server.log").display())
}

/// Windows: put child processes in a job object that is killed when DevSuite exits,
/// even if DevSuite crashes or is killed from Task Manager.
#[cfg(windows)]
mod job {
    use std::sync::OnceLock;
    use windows_sys::Win32::{
        Foundation::{CloseHandle, HANDLE},
        System::{
            JobObjects::{
                AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation,
                SetInformationJobObject, JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
            },
            Threading::{OpenProcess, PROCESS_SET_QUOTA, PROCESS_TERMINATE},
        },
    };

    struct Job(HANDLE);
    unsafe impl Send for Job {}
    unsafe impl Sync for Job {}

    fn job() -> Option<&'static Job> {
        static JOB: OnceLock<Option<Job>> = OnceLock::new();
        JOB.get_or_init(|| unsafe {
            let h = CreateJobObjectW(std::ptr::null(), std::ptr::null());
            if h.is_null() {
                return None;
            }
            let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
            info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            SetInformationJobObject(
                h,
                JobObjectExtendedLimitInformation,
                &info as *const _ as *const _,
                std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            );
            Some(Job(h))
        })
        .as_ref()
    }

    pub fn attach(pid: u32) {
        let Some(j) = job() else { return };
        unsafe {
            let p = OpenProcess(PROCESS_SET_QUOTA | PROCESS_TERMINATE, 0, pid);
            if !p.is_null() {
                AssignProcessToJobObject(j.0, p);
                CloseHandle(p);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strata_always_gets_a_token() {
        assert_eq!(strata_token(Some("abc".into())).as_deref(), Some("abc"));
        let t = strata_token(None).unwrap();
        assert_eq!(t.len(), 48);
        assert_ne!(strata_token(None).unwrap(), t);
        assert!(!strata_token(Some(String::new())).unwrap().is_empty());
    }

    #[test]
    fn saved_account_falls_back_to_the_pending_file() {
        let dir = std::env::temp_dir().join(format!("devsuite-relay-acc-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (file, pending) = (dir.join("a.json"), dir.join("a.json.tmp"));
        assert_eq!(saved_account(&file, &pending), None);
        std::fs::write(&pending, r#"{"username":"devsuite","password":"two"}"#).unwrap();
        std::fs::write(&file, "{\"username\":\"dev").unwrap(); // cut off
        assert_eq!(saved_account(&file, &pending), Some(("devsuite".into(), "two".into())));
        std::fs::write(&file, r#"{"username":"devsuite","password":"one"}"#).unwrap();
        assert_eq!(saved_account(&file, &pending), Some(("devsuite".into(), "one".into())));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn relay_request_uses_crlf() {
        let r = relay_request(5000, "/api/login", "{}");
        assert!(r.starts_with("POST /api/login HTTP/1.1\r\nHost: 127.0.0.1:5000\r\n"));
        assert!(r.ends_with("Connection: close\r\n\r\n{}"));
        assert!(!r.replace("\r\n", "").contains('\n'));
    }

    #[test]
    fn relay_response_parsing() {
        let crlf = "HTTP/1.1 200 OK\r\nSet-Cookie: relay_sid=abc123; HttpOnly; Path=/\r\nContent-Type: application/json\r\n\r\n{\"ok\":true}";
        assert_eq!(parse_relay_response(crlf), (200, Some("abc123".into()), "{\"ok\":true}".into()));
        let lf = "HTTP/1.1 401 Unauthorized\nset-cookie: other=1\n\n{}";
        assert_eq!(parse_relay_response(lf), (401, None, "{}".into()));
        assert_eq!(parse_relay_response(""), (0, None, String::new()));
        assert_eq!(parse_relay_response("garbage"), (0, None, String::new()));
        assert_eq!(parse_relay_response("HTTP/1.1 200 OK\r\nSet-Cookie: relay_sid=; Path=/\r\n\r\n").1, None);
    }
}
