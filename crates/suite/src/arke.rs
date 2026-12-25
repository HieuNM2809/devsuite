//! Arke (github.com/Koimsurai/Arke): a native, GPU-rendered file explorer for Windows (AGPL-3.0).
//! Arke draws its own native window; the desktop app docks that window in the Arke tab (arke_dock.rs).
//! DevSuite finds an installed Arke (installer,
//! Scoop, PATH, or a portable copy), can download the official portable exe from GitHub Releases
//! (checked against the release's SHA-256 file), and opens folders in it (`arke.exe <folder>`).
//! Arke is a separate program; DevSuite only starts it.

use crate::{err, AppState};
use axum::{extract::State, http::StatusCode, response::IntoResponse, response::Response, routing::{get, post}, Json, Router};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    path::{Path, PathBuf},
    sync::Mutex,
};

const REPO: &str = "Koimsurai/Arke";
const UA: &str = "DevSuite";

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/arke/status", get(status))
        .route("/arke/latest", get(latest))
        .route("/arke/install", post(install))
        .route("/arke/progress", get(progress))
        .route("/arke/config", post(set_config))
        .route("/arke/open", post(open))
        .route("/arke/dock", post(dock))
}

#[derive(Serialize, Deserialize, Default, Clone)]
struct Config {
    /// Arke exe chosen by the user or downloaded by DevSuite.
    #[serde(default)]
    exe: Option<PathBuf>,
    /// Folder the portable exe is downloaded into.
    #[serde(default)]
    dir: Option<PathBuf>,
    /// Version DevSuite downloaded (portable copies have no installer record).
    #[serde(default)]
    version: Option<String>,
}

/// The Arke exe DevSuite would use (chosen, downloaded, installed, Scoop or PATH), for the native UI.
pub fn find_arke(data_dir: &Path) -> Option<PathBuf> {
    let c: Config = std::fs::read_to_string(data_dir.join("arke.json")).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
    find(&c).map(|(p, _)| p)
}

fn cfg_path(st: &AppState) -> PathBuf {
    st.data_dir.join("arke.json")
}
fn load_cfg(st: &AppState) -> Config {
    std::fs::read_to_string(cfg_path(st)).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
}
fn save_cfg(st: &AppState, c: &Config) -> std::io::Result<()> {
    std::fs::create_dir_all(&st.data_dir)?;
    write_atomic(&cfg_path(st), serde_json::to_string_pretty(c).unwrap_or_default().as_bytes())
}
/// Writes `path` through a temp file and a rename, so a crash or full disk mid-write leaves the
/// old file instead of a truncated one (which would silently forget the chosen Arke).
fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let tmp = path.with_extension("json.tmp");
    let res = std::fs::write(&tmp, bytes).and_then(|()| std::fs::rename(&tmp, path));
    if res.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    res
}
/// Trims a user-typed path and, on Windows, turns forward slashes into backslashes.
fn native_path(s: &str) -> PathBuf {
    let s = s.trim();
    if cfg!(windows) { PathBuf::from(s.replace('/', "\\")) } else { PathBuf::from(s) }
}
fn default_dir() -> PathBuf {
    dirs::data_local_dir().unwrap_or_else(|| PathBuf::from(".")).join("DevSuite").join("tools").join("arke")
}

#[cfg(windows)]
fn no_window(cmd: &mut std::process::Command) {
    use std::os::windows::process::CommandExt;
    cmd.creation_flags(0x0800_0000);
}
#[cfg(not(windows))]
fn no_window(_: &mut std::process::Command) {}

/// exe paths recorded in the Windows uninstall entries (installer copies of Arke).
fn registry_candidates() -> Vec<PathBuf> {
    let mut out = Vec::new();
    for hive in ["HKCU", "HKLM"] {
        let mut cmd = std::process::Command::new("reg");
        cmd.args(["query", &format!(r"{hive}\Software\Microsoft\Windows\CurrentVersion\Uninstall"), "/s", "/f", "arke", "/d"]);
        no_window(&mut cmd);
        let Ok(o) = cmd.output() else { continue };
        for line in String::from_utf8_lossy(&o.stdout).lines() {
            let l = line.trim();
            let Some((name, rest)) = l.split_once("REG_") else { continue };
            let name = name.trim();
            let val = rest.split_once(char::is_whitespace).map(|x| x.1.trim()).unwrap_or("");
            let val = val.trim_matches('"').split(",").next().unwrap_or("").trim_matches('"');
            if name.eq_ignore_ascii_case("DisplayIcon") && val.to_lowercase().ends_with("arke.exe") {
                out.push(PathBuf::from(val));
            } else if name.eq_ignore_ascii_case("InstallLocation") && !val.is_empty() {
                out.push(Path::new(val).join("arke.exe"));
            }
        }
    }
    out
}

/// Finds Arke: the configured exe, DevSuite's download folder, installer locations, Scoop, PATH.
fn find(c: &Config) -> Option<(PathBuf, &'static str)> {
    let mut cands: Vec<(PathBuf, &'static str)> = Vec::new();
    if let Some(e) = &c.exe {
        cands.push((e.clone(), "devsuite"));
    }
    cands.push((c.dir.clone().unwrap_or_else(default_dir).join("arke.exe"), "devsuite"));
    if let Some(l) = dirs::data_local_dir() {
        cands.push((l.join("Programs").join("Arke").join("arke.exe"), "installer"));
    }
    // The registry search below starts two processes; skip it when a known place already has Arke.
    if let Some(hit) = cands.drain(..).find(|(p, _)| p.is_file()) {
        return Some(hit);
    }
    for p in registry_candidates() {
        cands.push((p, "installer"));
    }
    if let Some(h) = dirs::home_dir() {
        cands.push((h.join("scoop").join("apps").join("arke").join("current").join("arke.exe"), "scoop"));
    }
    if let Some(path) = std::env::var_os("PATH") {
        // An empty or relative PATH entry would mean "the current folder", whatever that holds.
        for d in std::env::split_paths(&path).filter(|d| d.is_absolute()) {
            cands.push((d.join("arke.exe"), "path"));
        }
    }
    cands.into_iter().find(|(p, _)| p.is_file())
}

/// Product version from the exe's version resource.
fn file_version(p: &Path) -> Option<String> {
    let mut cmd = std::process::Command::new("powershell");
    cmd.args(["-NoProfile", "-NonInteractive", "-Command", "(Get-Item -LiteralPath $env:ARKE_EXE).VersionInfo.ProductVersion"]).env("ARKE_EXE", p);
    no_window(&mut cmd);
    let o = cmd.output().ok()?;
    let v = String::from_utf8_lossy(&o.stdout).trim().to_string();
    (!v.is_empty()).then_some(v)
}

async fn status(State(st): State<AppState>) -> Json<Value> {
    let st2 = st.clone();
    let v = tokio::task::spawn_blocking(move || {
        let c = load_cfg(&st2);
        let found = find(&c);
        let version = found.as_ref().and_then(|(p, src)| {
            if *src == "devsuite" && c.exe.as_deref() == Some(p.as_path()) { c.version.clone().or_else(|| file_version(p)) } else { file_version(p) }
        });
        json!({
            "exe": found.as_ref().map(|x| &x.0), "source": found.as_ref().map(|x| x.1), "version": version,
            "dir": c.dir.clone().unwrap_or_else(default_dir), "defaultDir": default_dir(),
            "arch": if cfg!(target_arch = "aarch64") { "arm64" } else { "x64" },
        })
    })
    .await
    .unwrap_or_else(|e| json!({ "error": e.to_string() }));
    Json(v)
}

/// The Arke to start. Off the async workers: finding it may query the registry.
async fn find_exe(st: &AppState) -> Option<PathBuf> {
    let c = load_cfg(st);
    tokio::task::spawn_blocking(move || find(&c)).await.ok().flatten().map(|(p, _)| p)
}

fn client() -> reqwest::Result<reqwest::Client> {
    reqwest::Client::builder().user_agent(UA).timeout(std::time::Duration::from_secs(600)).connect_timeout(std::time::Duration::from_secs(20)).build()
}

#[derive(Serialize, Clone)]
struct Release {
    version: String,
    url: String,
    name: String,
    size: u64,
    sha_url: Option<String>,
    page: String,
    published: String,
}

/// The newest release and its portable exe for this CPU (`arke-<v>.exe` / `arke-<v>-arm64.exe`).
async fn latest_release() -> Result<Release, String> {
    let r: Value = client()
        .map_err(|e| e.to_string())?
        .get(format!("https://api.github.com/repos/{REPO}/releases/latest"))
        .header("Accept", "application/vnd.github+json")
        .send()
        .await
        .map_err(|e| format!("Không kết nối được GitHub: {e}"))?
        .error_for_status()
        .map_err(|e| format!("GitHub trả lỗi: {e}"))?
        .json()
        .await
        .map_err(|e| e.to_string())?;
    let tag = r["tag_name"].as_str().unwrap_or_default();
    let version = tag.trim_start_matches('v').to_string();
    let want = if cfg!(target_arch = "aarch64") { format!("arke-{version}-arm64.exe") } else { format!("arke-{version}.exe") };
    let assets = r["assets"].as_array().cloned().unwrap_or_default();
    let asset = assets.iter().find(|a| a["name"].as_str() == Some(want.as_str())).ok_or_else(|| format!("Bản {tag} không có file {want}"))?;
    let sha = assets.iter().find(|a| a["name"].as_str() == Some(format!("{want}.sha256").as_str()));
    Ok(Release {
        version,
        url: asset["browser_download_url"].as_str().unwrap_or_default().to_string(),
        name: want,
        size: asset["size"].as_u64().unwrap_or(0),
        sha_url: sha.and_then(|a| a["browser_download_url"].as_str()).map(String::from),
        page: r["html_url"].as_str().unwrap_or_default().to_string(),
        published: r["published_at"].as_str().unwrap_or_default().to_string(),
    })
}

async fn latest() -> Response {
    match latest_release().await {
        Ok(r) => Json(r).into_response(),
        Err(e) => err(StatusCode::BAD_GATEWAY, e),
    }
}

#[derive(Serialize, Clone, Default)]
struct Progress {
    /// idle | downloading | verifying | done | error
    state: String,
    done: u64,
    total: u64,
    version: String,
    message: String,
}
static PROGRESS: Mutex<Option<Progress>> = Mutex::new(None);
fn set_progress(f: impl FnOnce(&mut Progress)) {
    let mut g = PROGRESS.lock().unwrap_or_else(|e| e.into_inner());
    f(g.get_or_insert_with(Progress::default));
}

async fn progress() -> Json<Value> {
    let p = PROGRESS.lock().unwrap_or_else(|e| e.into_inner()).clone().unwrap_or(Progress { state: "idle".into(), ..Default::default() });
    Json(json!(p))
}

#[derive(Deserialize)]
struct InstallReq {
    /// Folder to put arke.exe in (created if missing).
    dir: String,
}

/// Downloads the portable exe in the background; poll /arke/progress.
async fn install(State(st): State<AppState>, Json(r): Json<InstallReq>) -> Response {
    let dir = native_path(&r.dir);
    if !dir.is_absolute() {
        return err(StatusCode::BAD_REQUEST, "Thư mục phải là đường dẫn đầy đủ, ví dụ D:\\tools\\Arke");
    }
    // Check and claim under one lock, so two quick clicks cannot start two downloads into the same .part file.
    {
        let mut g = PROGRESS.lock().unwrap_or_else(|e| e.into_inner());
        if matches!(g.as_ref().map(|p| p.state.as_str()), Some("downloading" | "verifying")) {
            return err(StatusCode::CONFLICT, "Đang tải Arke");
        }
        *g = Some(Progress { state: "downloading".into(), message: "Đang hỏi GitHub bản mới nhất…".into(), ..Default::default() });
    }
    tokio::spawn(async move {
        let res = download(&st, &dir).await;
        set_progress(|p| match res {
            Ok(v) => { p.state = "done".into(); p.message = format!("Đã cài Arke {v}"); }
            Err(e) => { p.state = "error".into(); p.message = e; }
        });
    });
    Json(json!({ "ok": true })).into_response()
}

async fn download(st: &AppState, dir: &Path) -> Result<String, String> {
    let rel = latest_release().await?;
    let http = client().map_err(|e| e.to_string())?;
    // Expected hash from the release's .sha256 file ("<hex>  <name>").
    let expected = match &rel.sha_url {
        Some(u) => {
            let t = http.get(u).send().await.and_then(|r| r.error_for_status()).map_err(|e| e.to_string())?.text().await.map_err(|e| e.to_string())?;
            let h = t.split_whitespace().next().unwrap_or_default().to_lowercase();
            if h.len() != 64 || !h.chars().all(|c| c.is_ascii_hexdigit()) {
                return Err("File .sha256 của bản phát hành không hợp lệ".into());
            }
            h
        }
        None => return Err("Bản phát hành không có file .sha256 — không tải để tránh file không kiểm chứng được".into()),
    };
    std::fs::create_dir_all(dir).map_err(|e| format!("Không tạo được thư mục {}: {e}", dir.display()))?;
    let part = dir.join("arke.exe.part");
    set_progress(|p| { p.version = rel.version.clone(); p.total = rel.size; p.done = 0; p.message = format!("Đang tải {}…", rel.name); });
    let mut resp = http.get(&rel.url).send().await.and_then(|r| r.error_for_status()).map_err(|e| format!("Tải thất bại: {e}"))?;
    if let Some(len) = resp.content_length() {
        set_progress(|p| p.total = len);
    }
    let mut file = std::fs::File::create(&part).map_err(|e| format!("Không ghi được {}: {e}", part.display()))?;
    let mut hasher = Sha256::new();
    let mut done = 0u64;
    loop {
        let chunk = match resp.chunk().await {
            Ok(Some(c)) => c,
            Ok(None) => break,
            Err(e) => {
                drop(file);
                let _ = std::fs::remove_file(&part);
                return Err(format!("Tải bị gián đoạn: {e}"));
            }
        };
        use std::io::Write;
        if let Err(e) = file.write_all(&chunk) {
            // Disk full or the folder went away: do not leave a half-written .part behind.
            drop(file);
            let _ = std::fs::remove_file(&part);
            return Err(format!("Không ghi được {}: {e}", part.display()));
        }
        hasher.update(&chunk);
        done += chunk.len() as u64;
        set_progress(|p| p.done = done);
    }
    if let Err(e) = file.sync_all() {
        drop(file);
        let _ = std::fs::remove_file(&part);
        return Err(format!("Không ghi được {}: {e}", part.display()));
    }
    drop(file);
    set_progress(|p| { p.state = "verifying".into(); p.message = "Đang kiểm tra SHA-256…".into(); });
    let got = hex::encode(hasher.finalize());
    if got != expected {
        let _ = std::fs::remove_file(&part);
        return Err(format!("SHA-256 không khớp (mong đợi {expected}, nhận {got}) — đã xoá file tải về"));
    }
    let exe = dir.join("arke.exe");
    // rename replaces an existing arke.exe in one step, so a failure (Arke running) keeps the old copy
    // instead of deleting it first and leaving no Arke at all.
    if let Err(e) = std::fs::rename(&part, &exe) {
        let _ = std::fs::remove_file(&part);
        return Err(if exe.exists() { format!("Không thay được arke.exe cũ (Arke đang chạy?): {e}") } else { format!("Không đặt được {}: {e}", exe.display()) });
    }
    let mut c = load_cfg(st);
    c.exe = Some(exe);
    c.dir = Some(dir.to_path_buf());
    c.version = Some(rel.version.clone());
    save_cfg(st, &c).map_err(|e| e.to_string())?;
    Ok(rel.version)
}

#[derive(Deserialize)]
struct ConfigReq {
    /// Use this arke.exe ("" = forget the choice and detect again).
    #[serde(default)]
    exe: Option<String>,
    /// Download folder.
    #[serde(default)]
    dir: Option<String>,
}

async fn set_config(State(st): State<AppState>, Json(r): Json<ConfigReq>) -> Response {
    let mut c = load_cfg(&st);
    if let Some(e) = r.exe {
        let e = e.trim();
        if e.is_empty() {
            c.exe = None;
            c.version = None;
        } else {
            let p = native_path(e);
            if !p.is_file() || !e.to_lowercase().ends_with(".exe") {
                return err(StatusCode::BAD_REQUEST, "Không tìm thấy file .exe đó");
            }
            c.exe = Some(p);
            c.version = None;
        }
    }
    if let Some(d) = r.dir {
        let d = d.trim();
        c.dir = if d.is_empty() { None } else { Some(native_path(d)) };
    }
    match save_cfg(&st, &c) {
        Ok(()) => Json(json!({ "ok": true })).into_response(),
        Err(e) => err(StatusCode::INTERNAL_SERVER_ERROR, e),
    }
}

/// Docks Arke inside the DevSuite window (desktop app on Windows; see arke_dock.rs).
async fn dock(State(st): State<AppState>, Json(r): Json<crate::arke_dock::DockReq>) -> Response {
    if st.embed.is_none() {
        return err(StatusCode::BAD_REQUEST, "Arke can only be docked in the DevSuite desktop app");
    }
    let exe = if r.action == "show" {
        match find_exe(&st).await {
            Some(e) => e,
            None => return err(StatusCode::NOT_FOUND, "Arke is not installed yet"),
        }
    } else {
        PathBuf::new()
    };
    match tokio::task::spawn_blocking(move || crate::arke_dock::dock(&exe, &r)).await {
        Ok(Ok(v)) => Json(v).into_response(),
        Ok(Err(e)) => err(StatusCode::INTERNAL_SERVER_ERROR, e),
        Err(e) => err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

#[derive(Deserialize)]
struct OpenReq {
    /// Folder (or file: its folder is opened) to show; none = Arke's start page.
    #[serde(default)]
    path: Option<String>,
}

async fn open(State(st): State<AppState>, Json(r): Json<OpenReq>) -> Response {
    let Some(exe) = find_exe(&st).await else {
        return err(StatusCode::NOT_FOUND, "Chưa có Arke trên máy này. Mở tab Arke để tải về.");
    };
    let mut cmd = std::process::Command::new(&exe);
    if let Some(p) = r.path.as_deref().map(str::trim).filter(|p| !p.is_empty()) {
        let p = native_path(p);
        if !p.exists() {
            return err(StatusCode::NOT_FOUND, format!("Không tìm thấy {}", p.display()));
        }
        let folder = if p.is_dir() { p } else { p.parent().map(Path::to_path_buf).unwrap_or(p) };
        cmd.arg(folder);
    }
    if let Some(d) = exe.parent() {
        cmd.current_dir(d);
    }
    match cmd.spawn() {
        Ok(_) => Json(json!({ "ok": true, "exe": exe })).into_response(),
        Err(e) => err(StatusCode::INTERNAL_SERVER_ERROR, format!("Không chạy được Arke: {e}")),
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn default_dir_is_absolute() {
        assert!(super::default_dir().is_absolute());
    }

    #[test]
    fn write_atomic_replaces_and_leaves_no_temp() {
        let dir = std::env::temp_dir().join(format!("devsuite-arke-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("arke.json");
        super::write_atomic(&f, b"{\"a\":1}").unwrap();
        super::write_atomic(&f, b"{}").unwrap();
        assert_eq!(std::fs::read(&f).unwrap(), b"{}");
        assert!(!dir.join("arke.json.tmp").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
