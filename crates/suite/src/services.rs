//! The two integrated apps.
//!
//! * Strata DB Studio is linked as a library and served in-process on a random loopback port.
//! * Relay API client runs as the `relay-server` child process (built by this workspace from
//!   the fakepostman sources). Its UI and seed files are embedded in this binary and extracted
//!   to the data folder, so the suite does not depend on the source folders at run time.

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

#[derive(RustEmbed)]
#[folder = "../../../fakepostman/seed"]
#[allow_missing = true]
struct RelaySeed;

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
        let strata_state = strata_server::build_state(&strata_server::ServerOptions {
            data_dir: None, // share connection profiles with the standalone Strata app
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

/// Minimal HTTP/1.1 POST to the local Relay server. Returns (status, set-cookie relay_sid, body).
async fn relay_post(port: u16, path: &str, body: &str) -> anyhow::Result<(u16, Option<String>, String)> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let mut s = tokio::net::TcpStream::connect(("127.0.0.1", port)).await?;
    let req = format!(
        "POST {path} HTTP/1.1
Host: 127.0.0.1:{port}
Content-Type: application/json
X-Relay: 1
Content-Length: {}
Connection: close

{body}",
        body.len()
    );
    s.write_all(req.as_bytes()).await?;
    let mut buf = Vec::new();
    s.read_to_end(&mut buf).await?;
    let text = String::from_utf8_lossy(&buf);
    let (head, rest) = text.split_once("

").unwrap_or((&text, ""));
    let status = head.split_whitespace().nth(1).and_then(|x| x.parse().ok()).unwrap_or(0);
    let sid = head.lines().filter(|l| l.to_ascii_lowercase().starts_with("set-cookie:")).find_map(|l| {
        let v = l.split_once(':')?.1.trim();
        v.strip_prefix("relay_sid=").map(|t| t.split(';').next().unwrap_or("").to_string()).filter(|t| !t.is_empty())
    });
    Ok((status, sid, rest.to_string()))
}

/// Signs DevSuite in to Relay with its own built-in account, creating it on first run, so the
/// API client opens without a login screen. The account's random password stays in the data
/// folder (devsuite-account.json). Returns None if Relay already has other accounts that
/// DevSuite does not know (e.g. DEVSUITE_RELAY_DATA points at an existing Relay database).
async fn relay_autologin(port: u16, root: &Path) -> anyhow::Result<Option<String>> {
    let file = root.join("devsuite-account.json");
    let saved: Option<serde_json::Value> = std::fs::read_to_string(&file).ok().and_then(|s| serde_json::from_str(&s).ok());
    if let Some(v) = &saved {
        let body = serde_json::json!({ "username": v["username"], "password": v["password"] }).to_string();
        let (st, sid, _) = relay_post(port, "/api/login", &body).await?;
        if st == 200 && sid.is_some() {
            return Ok(sid);
        }
    }
    // First run: create the admin account (only possible while Relay has no users).
    let password = crate::random_token();
    let body = serde_json::json!({ "username": "devsuite", "name": "DevSuite", "password": password }).to_string();
    let (st, sid, resp) = relay_post(port, "/api/setup", &body).await?;
    if st == 200 && sid.is_some() {
        std::fs::write(&file, serde_json::json!({ "username": "devsuite", "password": password }).to_string())?;
        return Ok(sid);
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
    extract::<RelayPublic>(&public)?;
    extract::<RelaySeed>(&seed)?;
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
    let child = cmd.spawn()?;
    #[cfg(windows)]
    if let Some(pid) = child.id() {
        job::attach(pid);
    }
    // Wait until it accepts connections (max ~10 s).
    for _ in 0..100 {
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
