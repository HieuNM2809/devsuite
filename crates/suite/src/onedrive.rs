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
        if p.is_dir() && !out.iter().any(|(_, x)| same_dir(x, &p)) {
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

/// Same folder spelled differently: case, a trailing separator (`OneDrive=C:\Users\me\OneDrive\`
/// used to list the folder twice) or `/` for `\`.
fn same_dir(a: &Path, b: &Path) -> bool {
    let key = |p: &Path| -> Vec<String> { p.components().map(|c| c.as_os_str().to_string_lossy().to_lowercase()).collect() };
    key(a) == key(b)
}

async fn roots() -> Json<Value> {
    let r: Vec<Value> = tokio::task::spawn_blocking(|| onedrive_roots().into_iter().map(|(name, path)| json!({ "name": name, "path": path })).collect())
        .await
        .unwrap_or_default();
    Json(json!({ "roots": r }))
}

/// Files On-Demand state from the Windows file attributes.
fn state(attrs: u32) -> &'static str {
    const OFFLINE: u32 = 0x1000;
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
    let path = match crate::fsapi::safe_path(&r.path) {
        Ok(p) => p,
        Err(e) => return err(StatusCode::BAD_REQUEST, e),
    };
    match tokio::task::spawn_blocking(move || list_dir(&path)).await {
        Ok(Ok(items)) => Json(json!({ "path": r.path, "items": items })).into_response(),
        Ok(Err(e)) => err(StatusCode::BAD_REQUEST, e),
        Err(_) => err(StatusCode::INTERNAL_SERVER_ERROR, "list task failed"),
    }
}

#[derive(Deserialize)]
struct PinReq {
    paths: Vec<String>,
    /// true = always keep on this device, false = free up space (online-only)
    keep: bool,
}

/// Is `p` inside one of `roots`? Compares whole path components (so "OneDrive - Evil" is not
/// inside "OneDrive"), case-insensitively on Windows, after resolving "..", links and junctions
/// (`canonicalize`), so "OneDrive\..\Windows" or a junction pointing out of OneDrive are refused.
/// A path that does not exist is refused.
fn inside_roots(p: &Path, roots: &[PathBuf]) -> bool {
    let Ok(cp) = std::fs::canonicalize(p) else { return false };
    let norm = |x: &Path| -> Vec<String> {
        x.components()
            .map(|c| {
                let s = c.as_os_str().to_string_lossy().into_owned();
                if cfg!(windows) { s.to_lowercase() } else { s }
            })
            .collect()
    };
    let pc = norm(&cp);
    roots.iter().filter_map(|r| std::fs::canonicalize(r).ok()).any(|r| {
        let rc = norm(&r);
        pc.len() >= rc.len() && pc[..rc.len()] == rc[..]
    })
}

fn inside_onedrive(p: &Path) -> bool {
    let roots: Vec<PathBuf> = onedrive_roots().into_iter().map(|(_, r)| r).collect();
    inside_roots(p, &roots)
}

async fn pin(Json(r): Json<PinReq>) -> Response {
    let mut errors = Vec::new();
    let mut paths: Vec<PathBuf> = Vec::new();
    for p in &r.paths {
        match crate::fsapi::safe_path(p) {
            Ok(pb) => paths.push(pb),
            Err(e) => errors.push(format!("{p}: {e}")),
        }
    }
    let keep = r.keep;
    errors.extend(tokio::task::spawn_blocking(move || set_pinned(&paths, keep)).await.unwrap_or_default());
    Json(json!({ "errors": errors })).into_response()
}

/// File types that run code when "opened": the HTTP route only reveals these, never runs them.
const PROGRAM_EXT: &[&str] = &[
    "exe", "com", "bat", "cmd", "ps1", "psm1", "psd1", "vbs", "vbe", "js", "jse", "wsf", "wsh", "msi", "msp", "mst", "scr", "hta", "cpl", "lnk", "url",
    "reg", "jar", "msc", "pif", "application", "appref-ms", "gadget", "inf", "scf", "settingcontent-ms", "library-ms", "search-ms", "diagcab", "appx",
    "msix", "appxbundle", "msixbundle", "chm", "xll", "sys", "dll", "ocx",
];

fn runs_code(p: &Path) -> bool {
    p.extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).is_some_and(|e| PROGRAM_EXT.contains(&e.as_str()))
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
    let path = match crate::fsapi::safe_path(&r.path) {
        Ok(p) => p,
        Err(e) => return err(StatusCode::BAD_REQUEST, e),
    };
    let reveal = r.reveal;
    let res = tokio::task::spawn_blocking(move || {
        if !reveal && !path.is_dir() && runs_code(&path) {
            return Err(std::io::Error::new(std::io::ErrorKind::PermissionDenied, "programs and scripts are only shown in Explorer, not run"));
        }
        open_in_shell(&path, reveal)
    })
    .await;
    match res {
        Ok(Ok(())) => Json(json!({ "ok": true })).into_response(),
        Ok(Err(e)) if e.kind() == std::io::ErrorKind::NotFound => err(StatusCode::NOT_FOUND, e),
        Ok(Err(e)) if e.kind() == std::io::ErrorKind::PermissionDenied => err(StatusCode::FORBIDDEN, e),
        Ok(Err(e)) => err(StatusCode::INTERNAL_SERVER_ERROR, e),
        Err(_) => err(StatusCode::INTERNAL_SERVER_ERROR, "open task failed"),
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
        // An empty folder has nothing for `folder\*` to match ("File not found"): pin just the folder.
        let has_children = path.is_dir() && std::fs::read_dir(path).is_ok_and(|mut rd| rd.next().is_some());
        let before = attributes(path);
        for (i, args) in attrib_calls(path, has_children, keep, before).into_iter().enumerate() {
            // The contents (second call) are not looked at one by one here.
            if let Err(e) = run_attrib(&args, || i > 0 || pin_applied(attributes(path), keep)) {
                errors.push(format!("{p}: {e}"));
                break;
            }
            if i > 0 {
                pin_hidden(path, keep, &mut errors);
            }
        }
    }
    errors
}

/// Runs `attrib`. It ends with 0 even when it changed nothing ("Not resetting system file",
/// "Access denied"), so `applied` looks at the result.
fn run_attrib(args: &[std::ffi::OsString], applied: impl FnOnce() -> bool) -> Result<(), String> {
    let mut cmd = std::process::Command::new("attrib");
    cmd.args(args);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    let o = cmd.output().map_err(|e| e.to_string())?;
    if o.status.success() && applied() {
        return Ok(());
    }
    let out = String::from_utf8_lossy(&o.stdout).trim().to_string();
    let msg = if out.is_empty() { String::from_utf8_lossy(&o.stderr).trim().to_string() } else { out };
    Err(if msg.is_empty() { format!("attrib changed nothing ({})", o.status) } else { msg })
}

/// Pins or frees the hidden and system items anywhere inside `dir`: `attrib dir\* /S /D` changes
/// everything else but skips these and still reports success. Each one takes its own call, which
/// repeats its flags. Links and junctions are not followed.
fn pin_hidden(dir: &Path, keep: bool, errors: &mut Vec<String>) {
    let mut dirs = vec![dir.to_path_buf()];
    while let Some(d) = dirs.pop() {
        let rd = match std::fs::read_dir(&d) {
            Ok(rd) => rd,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => {
                errors.push(format!("{}: {e}", d.display()));
                continue;
            }
        };
        for e in rd.flatten() {
            let path = e.path();
            let attrs = attributes(&path);
            if attrs & (HIDDEN | SYSTEM) != 0 && !pin_applied(attrs, keep) {
                for args in attrib_calls(&path, false, keep, attrs) {
                    let res = run_attrib(&args, || pin_applied(attributes(&path), keep));
                    // Gone meanwhile (a temporary file): nothing left to pin.
                    if let (Err(m), true) = (res, path.symlink_metadata().is_ok()) {
                        errors.push(format!("{}: {m}", path.display()));
                    }
                }
            }
            if e.file_type().is_ok_and(|t| t.is_dir()) {
                dirs.push(path);
            }
        }
    }
}

const HIDDEN: u32 = 0x2;
const SYSTEM: u32 = 0x4;
const PINNED: u32 = 0x80000;

/// Windows file attributes of `p` itself (0 when unreadable or not on Windows).
fn attributes(p: &Path) -> u32 {
    #[cfg(windows)]
    return p.symlink_metadata().map(|m| std::os::windows::fs::MetadataExt::file_attributes(&m)).unwrap_or(0);
    #[cfg(not(windows))]
    {
        let _ = p;
        0
    }
}

/// Do the attributes show what was asked: pinned (`keep`), or no longer pinned?
fn pin_applied(attrs: u32, keep: bool) -> bool {
    if keep { attrs & PINNED != 0 } else { attrs & PINNED == 0 && state(attrs) == "cloud" }
}

/// The `attrib` argument lists that pin (`keep`) or free up `path`. A folder with contents
/// (`recurse`) takes two calls: the folder itself, then everything inside it (`folder\*` with
/// /S /D). Passing the folder itself with /S would make attrib look for items *named* like the
/// folder in its parent and all subfolders, changing same-named folders elsewhere and missing the
/// folder's own contents. attrib refuses hidden and system items (a folder with its own icon may
/// be one) unless those flags are named too, so the ones in `attrs` are repeated for `path`.
fn attrib_calls(path: &Path, recurse: bool, keep: bool, attrs: u32) -> Vec<Vec<std::ffi::OsString>> {
    let flags: [&str; 2] = if keep { ["+P", "-U"] } else { ["-P", "+U"] };
    let call = |target: &Path, recurse: bool| {
        let mut a: Vec<std::ffi::OsString> = flags.iter().map(|f| (*f).into()).collect();
        if !recurse {
            a.extend([(HIDDEN, "+H"), (SYSTEM, "+S")].into_iter().filter(|(bit, _)| attrs & bit != 0).map(|(_, f)| f.into()));
        }
        a.push(target.as_os_str().to_owned());
        if recurse {
            a.push("/S".into());
            a.push("/D".into());
        }
        a
    };
    if recurse {
        vec![call(path, false), call(&path.join("*"), true)]
    } else {
        vec![call(path, false)]
    }
}

/// The spelling Explorer understands: backslashes only (for "D:/repo", as git prints paths, it
/// opens Documents instead) and no `\\?\` prefix.
#[cfg(windows)]
fn explorer_path(path: &Path) -> String {
    let s = path.to_string_lossy().replace('/', "\\");
    if let Some(unc) = s.strip_prefix(r"\\?\UNC\") {
        return format!(r"\\{unc}");
    }
    s.strip_prefix(r"\\?\").map(String::from).unwrap_or(s)
}

/// Opens a file or folder with its default app, or shows it selected in Explorer.
pub fn open_in_shell(path: &Path, reveal: bool) -> std::io::Result<()> {
    // A quote would end the /select,"…" argument and let the rest be read as more switches.
    if path.as_os_str().to_string_lossy().contains('"') {
        return Err(std::io::Error::new(std::io::ErrorKind::InvalidInput, "bad path"));
    }
    if !path.exists() {
        return Err(std::io::Error::new(std::io::ErrorKind::NotFound, "path not found"));
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // Always quoted: Explorer splits an unquoted "a,b.txt" at the comma.
        let p = explorer_path(path);
        std::process::Command::new("explorer.exe").raw_arg(if reveal { format!("/select,\"{p}\"") } else { format!("\"{p}\"") }).spawn()?;
    }
    #[cfg(not(windows))]
    std::process::Command::new("xdg-open").arg(if reveal { path.parent().unwrap_or(path) } else { path }).spawn()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inside_roots_compares_components_after_resolving() {
        let base = std::env::temp_dir().join(format!("devsuite-od-test-{}", std::process::id()));
        let root = base.join("OneDrive");
        let evil = base.join("OneDrive - Evil");
        std::fs::create_dir_all(root.join("docs")).unwrap();
        std::fs::create_dir_all(&evil).unwrap();
        std::fs::write(root.join("docs").join("a.txt"), b"x").unwrap();
        let roots = vec![root.clone()];
        assert!(inside_roots(&root.join("docs").join("a.txt"), &roots));
        assert!(inside_roots(&root, &roots));
        // Same string prefix, different folder.
        assert!(!inside_roots(&evil, &roots));
        // ".." walks out of the root.
        assert!(!inside_roots(&root.join("..").join("OneDrive - Evil"), &roots));
        assert!(!inside_roots(&root.join("docs").join("..").join(".."), &roots));
        // Missing paths are refused (nothing to pin).
        assert!(!inside_roots(&root.join("missing.txt"), &roots));
        if cfg!(windows) {
            let upper = PathBuf::from(root.to_string_lossy().to_uppercase()).join("DOCS");
            assert!(inside_roots(&upper, &roots), "case-insensitive on Windows");
        }
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn programs_are_not_run_by_open_path() {
        for p in ["C:\\x\\setup.EXE", "C:\\x\\a.bat", "C:\\x\\a.ps1", "C:\\x\\link.lnk", "C:\\x\\a.hta", "/x/a.js"] {
            assert!(runs_code(Path::new(p)), "{p}");
        }
        for p in ["C:\\x\\a.txt", "C:\\x\\photo.jpg", "C:\\x\\report.docx", "C:\\x\\folder", "/x/a.rs"] {
            assert!(!runs_code(Path::new(p)), "{p}");
        }
    }

    #[test]
    fn open_in_shell_refuses_quotes_and_missing_paths() {
        // Both fail before any process is started.
        let e = open_in_shell(Path::new("C:\\x\" /root,C:\\Windows"), true).unwrap_err();
        assert_eq!(e.kind(), std::io::ErrorKind::InvalidInput);
        let e = open_in_shell(&std::env::temp_dir().join("devsuite-definitely-missing-xyz"), false).unwrap_err();
        assert_eq!(e.kind(), std::io::ErrorKind::NotFound);
    }

    #[test]
    fn attrib_recurses_into_folder_not_by_name() {
        let s = |v: Vec<Vec<std::ffi::OsString>>| -> Vec<Vec<String>> { v.into_iter().map(|a| a.into_iter().map(|x| x.to_string_lossy().into_owned()).collect()).collect() };
        let dir = Path::new("C:\\OneDrive\\Docs");
        let calls = s(attrib_calls(dir, true, true, 0x10));
        assert_eq!(calls.len(), 2);
        assert_eq!(calls[0], ["+P", "-U", "C:\\OneDrive\\Docs"]);
        assert_eq!(calls[1][..2], ["+P", "-U"]);
        assert_eq!(Path::new(&calls[1][2]), dir.join("*"));
        assert_eq!(calls[1][3..], ["/S", "/D"]);
        // A file (or empty folder) is one call, never /S (which would match the name in subfolders).
        let calls = s(attrib_calls(Path::new("C:\\OneDrive\\a.txt"), false, false, 0x20));
        assert_eq!(calls, [["-P", "+U", "C:\\OneDrive\\a.txt"]]);
        // Hidden + system folder: named again for the folder, not forced onto its contents.
        let calls = s(attrib_calls(dir, true, true, 0x16));
        assert_eq!(calls[0], ["+P", "-U", "+H", "+S", "C:\\OneDrive\\Docs"]);
        assert_eq!(calls[1].len(), 5);
    }

    #[test]
    fn pin_result_is_read_from_the_attributes() {
        assert!(pin_applied(0x80020, true));
        assert!(!pin_applied(0x20, true));
        assert!(pin_applied(0x100020, false));
        assert!(pin_applied(0x400020, false));
        assert!(!pin_applied(0x80020, false));
        assert!(!pin_applied(0x20, false));
    }

    /// Runs the real `attrib` on made-up files in the temp folder.
    #[cfg(windows)]
    #[test]
    fn hidden_items_inside_a_folder_are_pinned_too() {
        let base = std::env::temp_dir().join(format!("devsuite-od-hidden-{}", std::process::id()));
        let git = base.join(".git");
        std::fs::create_dir_all(&git).unwrap();
        let (plain, hid, sys) = (base.join("a.txt"), base.join("hid.txt"), git.join("sys.txt"));
        for f in [&plain, &hid, &sys] {
            std::fs::write(f, b"x").unwrap();
        }
        let set = |flags: &[&str], p: &Path| assert!(std::process::Command::new("attrib").args(flags).arg(p).status().unwrap().success());
        set(&["+H"], &hid);
        set(&["+H", "+S"], &sys);
        set(&["+H"], &git);
        for keep in [true, false] {
            let mut errors = Vec::new();
            pin_hidden(&base, keep, &mut errors);
            assert!(errors.is_empty(), "{errors:?}");
            for (p, flags) in [(&hid, HIDDEN), (&sys, HIDDEN | SYSTEM), (&git, HIDDEN)] {
                let a = attributes(p);
                assert!(pin_applied(a, keep), "{} {a:x}", p.display());
                assert_eq!(a & (HIDDEN | SYSTEM), flags, "{}", p.display());
            }
            // Ordinary items are left to the call for the whole folder.
            assert_eq!(attributes(&plain) & PINNED, 0);
        }
        let _ = std::fs::remove_dir_all(&base);
    }

    #[cfg(windows)]
    #[test]
    fn explorer_gets_backslashes() {
        assert_eq!(explorer_path(Path::new("D:/work/repo")), r"D:\work\repo");
        assert_eq!(explorer_path(Path::new(r"\\?\C:\a,b.txt")), r"C:\a,b.txt");
        assert_eq!(explorer_path(Path::new(r"\\?\UNC\srv\share\x")), r"\\srv\share\x");
        assert_eq!(explorer_path(Path::new(r"\\srv\share")), r"\\srv\share");
    }

    #[test]
    fn same_dir_ignores_case_and_trailing_separator() {
        if cfg!(windows) {
            assert!(same_dir(Path::new("C:\\Users\\me\\OneDrive\\"), Path::new("C:\\Users\\me\\onedrive")));
        }
        assert!(same_dir(Path::new("/home/me/OneDrive/"), Path::new("/home/me/OneDrive")));
        assert!(!same_dir(Path::new("C:\\Users\\me\\OneDrive - Work"), Path::new("C:\\Users\\me\\OneDrive")));
    }

    #[test]
    fn on_demand_states() {
        assert_eq!(state(0x80000), "pinned");
        assert_eq!(state(0x400000), "cloud");
        assert_eq!(state(0x100000), "cloud");
        assert_eq!(state(0x20), "local");
    }
}
