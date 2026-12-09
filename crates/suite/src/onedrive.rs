//! OneDrive: the local OneDrive sync folders (personal and work/school).
//! Lists files with their Files On-Demand state, pins files ("Always keep on this device") or
//! frees space ("online-only") with `attrib`, and opens / reveals paths in Explorer.

use crate::{err, AppState};
use axum::{http::StatusCode, response::IntoResponse, response::Response, routing::{get, post}, Json, Router};
use serde::Deserialize;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/onedrive/roots", get(roots))
        .route("/onedrive/list", post(list))
        .route("/onedrive/pin", post(pin))
        .route("/open-path", post(open_path))
}

/// OneDrive folders of this Windows user: env vars set by the OneDrive client, plus the
/// default folder names under the profile.
fn onedrive_roots() -> Vec<(String, PathBuf)> {
    let mut out: Vec<(String, PathBuf)> = Vec::new();
    let mut add = |label: String, p: PathBuf| {
        if p.is_dir() && !out.iter().any(|(_, x)| x.as_os_str().eq_ignore_ascii_case(p.as_os_str())) {
            out.push((label, p));
        }
    };
    for (var, label) in [("OneDriveConsumer", "OneDrive - Personal"), ("OneDriveCommercial", "OneDrive - Work/School"), ("OneDrive", "OneDrive")] {
        if let Some(p) = std::env::var_os(var) {
            let p = PathBuf::from(p);
            let name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| label.to_string());
            add(name, p);
        }
    }
    if let Some(home) = dirs::home_dir() {
        if let Ok(rd) = std::fs::read_dir(&home) {
            for e in rd.flatten() {
                let n = e.file_name().to_string_lossy().into_owned();
                if n == "OneDrive" || n.starts_with("OneDrive - ") {
                    add(n, e.path());
                }
            }
        }
    }
    out
}

async fn roots() -> Json<Value> {
    let r: Vec<Value> = onedrive_roots().into_iter().map(|(name, path)| json!({ "name": name, "path": path })).collect();
    Json(json!({ "roots": r }))
}

/// Files On-Demand state from the Windows file attributes.
fn state(attrs: u32) -> &'static str {
    const OFFLINE: u32 = 0x1000;
    const PINNED: u32 = 0x80000;
    const UNPINNED: u32 = 0x100000;
    const RECALL_ON_OPEN: u32 = 0x40000;
    const RECALL_ON_DATA_ACCESS: u32 = 0x400000;
    if attrs & PINNED != 0 {
        "pinned" // always keep on this device
    } else if attrs & (RECALL_ON_DATA_ACCESS | RECALL_ON_OPEN | OFFLINE) != 0 || attrs & UNPINNED != 0 {
        "cloud" // online-only
    } else {
        "local" // available on this device
    }
}

#[derive(Deserialize)]
struct PathReq {
    path: String,
}

async fn list(Json(r): Json<PathReq>) -> Response {
    let path = r.path.clone();
    match tokio::task::spawn_blocking(move || list_dir(Path::new(&path))).await {
        Ok(Ok(items)) => Json(json!({ "path": r.path, "items": items })).into_response(),
        Ok(Err(e)) => err(StatusCode::BAD_REQUEST, e),
        Err(e) => err(StatusCode::INTERNAL_SERVER_ERROR, e),
    }
}

#[derive(Deserialize)]
struct PinReq {
    paths: Vec<String>,
    /// true = always keep on this device, false = free up space (online-only)
    keep: bool,
}

fn inside_onedrive(p: &Path) -> bool {
    let lp = p.to_string_lossy().to_lowercase();
    onedrive_roots().iter().any(|(_, r)| lp.starts_with(&r.to_string_lossy().to_lowercase()))
}

async fn pin(Json(r): Json<PinReq>) -> Response {
    let paths: Vec<PathBuf> = r.paths.iter().map(PathBuf::from).collect();
    let errors = tokio::task::spawn_blocking(move || set_pinned(&paths, r.keep)).await.unwrap_or_default();
    Json(json!({ "errors": errors })).into_response()
}

#[derive(Deserialize)]
struct OpenReq {
    path: String,
    /// true = show the file selected in Explorer; false = open with its default app
    #[serde(default)]
    reveal: bool,
}

/// Opens a local file/folder with its default app, or reveals it in Explorer.
async fn open_path(Json(r): Json<OpenReq>) -> Response {
    match open_in_shell(Path::new(&r.path), r.reveal) {
        Ok(()) => Json(json!({ "ok": true })).into_response(),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => err(StatusCode::NOT_FOUND, e),
        Err(e) => err(StatusCode::INTERNAL_SERVER_ERROR, e),
    }
}

// ---------- Plain Rust API (used by the HTTP routes above and by the native UI) ----------

/// One file or folder in a OneDrive folder.
#[derive(Debug, Clone, serde::Serialize)]
pub struct Entry {
    pub name: String,
    pub path: PathBuf,
    pub dir: bool,
    pub size: u64,
    /// Seconds since 1970.
    pub mtime: u64,
    /// cloud | local | pinned
    pub state: &'static str,
}

/// The OneDrive folders of this Windows user: (label, path).
pub fn list_roots() -> Vec<(String, PathBuf)> {
    onedrive_roots()
}

/// Lists a folder (folders first, then by name). Never downloads online-only files.
pub fn list_dir(path: &Path) -> std::io::Result<Vec<Entry>> {
    let mut items = Vec::new();
    for e in std::fs::read_dir(path)? {
        let Ok(e) = e else { continue };
        let Ok(m) = e.path().symlink_metadata() else { continue };
        #[cfg(windows)]
        let attrs = std::os::windows::fs::MetadataExt::file_attributes(&m);
        #[cfg(not(windows))]
        let attrs = 0u32;
        const HIDDEN: u32 = 0x2;
        const SYSTEM: u32 = 0x4;
        let name = e.file_name().to_string_lossy().into_owned();
        if attrs & (HIDDEN | SYSTEM) != 0 || name == "desktop.ini" {
            continue;
        }
        let mtime = m.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_secs()).unwrap_or(0);
        items.push(Entry { name, path: e.path(), dir: m.is_dir(), size: if m.is_dir() { 0 } else { m.len() }, mtime, state: state(attrs) });
    }
    items.sort_by(|a, b| b.dir.cmp(&a.dir).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase())));
    Ok(items)
}

/// Always keep on this device (`keep`) or free up space; returns one message per failure.
pub fn set_pinned(paths: &[PathBuf], keep: bool) -> Vec<String> {
    let mut errors = Vec::new();
    for path in paths {
        let p = path.to_string_lossy();
        if !inside_onedrive(path) {
            errors.push(format!("{p}: not inside a OneDrive folder"));
            continue;
        }
        let mut cmd = std::process::Command::new("attrib");
        cmd.args(if keep { ["+P", "-U"] } else { ["-P", "+U"] }).arg(path);
        if path.is_dir() {
            cmd.args(["/S", "/D"]);
        }
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x0800_0000);
        }
        match cmd.output() {
            Ok(o) if o.status.success() => {}
            Ok(o) => errors.push(format!("{p}: {}", String::from_utf8_lossy(&o.stdout).trim())),
            Err(e) => errors.push(format!("{p}: {e}")),
        }
    }
    errors
}

/// Opens a file or folder with its default app, or shows it selected in Explorer.
pub fn open_in_shell(path: &Path, reveal: bool) -> std::io::Result<()> {
    if !path.exists() {
        return Err(std::io::Error::new(std::io::ErrorKind::NotFound, "path not found"));
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        if reveal {
            std::process::Command::new("explorer.exe").raw_arg(format!("/select,\"{}\"", path.display())).spawn()?;
        } else {
            std::process::Command::new("explorer.exe").arg(path).spawn()?;
        }
    }
    #[cfg(not(windows))]
    std::process::Command::new("xdg-open").arg(if reveal { path.parent().unwrap_or(path) } else { path }).spawn()?;
    Ok(())
}
