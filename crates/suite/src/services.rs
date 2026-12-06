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
}

impl Services {
    pub async fn start(data_dir: &Path, token: Option<String>) -> anyhow::Result<Self> {
        // ---- Strata (database client) -------------------------------------------------
        let strata_state = strata_server::build_state(&strata_server::ServerOptions {
            data_dir: None, // share connection profiles with the standalone Strata app
            token: token.clone(),
            save_dialog: None,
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
        };
        // ---- Relay (API client) ----------------------------------------------------------
        match start_relay(data_dir).await {
            Ok((port, child)) => {
                *s.relay_port.lock().unwrap() = Some(port);
                *s.relay_child.lock().unwrap() = Some(child);
                tracing::info!("api client on http://127.0.0.1:{port}");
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

    pub fn relay_error(&self) -> Option<String> {
        self.relay_error.lock().unwrap().clone()
    }

    /// Stops the child process (also happens automatically when this process dies, via a job object).
    pub fn shutdown(&self) {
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
