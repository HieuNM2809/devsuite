//! File system API used by Code (VS Code-like editor) and Notepad.
//!
//! The editor may open any folder on the user's disks, so there is no root to confine paths to.
//! Every path from a client still goes through [`safe_path`]: it must be an absolute local path,
//! never a network (UNC) or device path (`\\server\share`, `\\?\`, `\\.\`), which could make the
//! machine authenticate to a remote server or open a device, and never a reserved DOS device name
//! or an NTFS alternate data stream. All file system work runs on the blocking thread pool.

use crate::{err, AppState};
use axum::{
    extract::Query,
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
use serde::Deserialize;
use serde_json::json;
use std::{
    io::Read,
    path::{Path, PathBuf},
    time::UNIX_EPOCH,
};

const MAX_READ: u64 = 50 * 1024 * 1024;
/// Files bigger than this are skipped by "search in folder".
const MAX_SEARCH_FILE: u64 = 4 * 1024 * 1024;
/// Most entries one folder listing returns.
const MAX_LIST: usize = 50_000;
/// Most files "/fs/files" returns, whatever the client asks for.
const MAX_FILES: usize = 200_000;
/// Most matches one "search in folder" returns.
const MAX_MATCHES: usize = 5000;
/// Longest search pattern and the compiled regex size limit.
const MAX_PATTERN: usize = 4096;
const REGEX_SIZE_LIMIT: usize = 8 * 1024 * 1024;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/fs/list", get(list))
        .route("/fs/read", get(read))
        .route("/fs/stat", get(stat))
        .route("/fs/write", post(write))
        .route("/fs/create", post(create))
        .route("/fs/rename", post(rename))
        .route("/fs/delete", post(delete))
        .route("/fs/files", get(files))
        .route("/fs/search", get(search))
        .route("/fs/roots", get(roots))
        .route("/fs/raw", get(raw))
        .route("/fs/replace", post(replace))
}

// ---------- path checks ----------

const RESERVED: &[&str] = &[
    "CON", "PRN", "AUX", "NUL", "CONIN$", "CONOUT$", "COM0", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8", "COM9",
    "LPT0", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
];

/// Windows rules on a path string (platform independent so it can be tested anywhere).
fn windows_problem(p: &str) -> Option<&'static str> {
    let b = p.as_bytes();
    let sep = |c: u8| c == b'\\' || c == b'/';
    if b.len() >= 2 && sep(b[0]) && sep(b[1]) {
        return Some("network and device paths are not allowed");
    }
    if p.starts_with("\\??\\") {
        return Some("network and device paths are not allowed");
    }
    if !(b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && sep(b[2])) {
        return Some("path must be absolute (C:\\…)");
    }
    for comp in p[3..].split(['\\', '/']) {
        if comp.contains(':') {
            return Some("alternate data streams are not allowed");
        }
        if comp.contains(['<', '>', '"', '|', '?', '*']) || comp.chars().any(|c| (c as u32) < 32) {
            return Some("invalid character in path");
        }
        // "CON", "con.txt", "NUL .log" all open the device, whatever the folder.
        let stem = comp.split('.').next().unwrap_or("").trim_end_matches(' ');
        if RESERVED.iter().any(|r| r.eq_ignore_ascii_case(stem)) {
            return Some("reserved device name in path");
        }
    }
    None
}

/// Checks a path sent by a client before any file system call. See the module docs.
pub(crate) fn safe_path(p: &str) -> Result<PathBuf, String> {
    if p.is_empty() {
        return Err("empty path".into());
    }
    if p.len() > 32_767 || p.contains('\0') {
        return Err("bad path".into());
    }
    if cfg!(windows) {
        if let Some(why) = windows_problem(p) {
            return Err(why.into());
        }
    } else if !Path::new(p).is_absolute() {
        return Err("path must be absolute".into());
    }
    Ok(PathBuf::from(p))
}

/// Runs file system work on the blocking pool so a slow disk or network drive never stalls the
/// async workers.
async fn blocking<F>(f: F) -> Response
where
    F: FnOnce() -> Response + Send + 'static,
{
    tokio::task::spawn_blocking(f).await.unwrap_or_else(|_| err(StatusCode::INTERNAL_SERVER_ERROR, "file task failed"))
}

/// Reads at most `max` bytes of a regular file. Err(None) = too large.
fn read_capped(path: &Path, max: u64) -> Result<Vec<u8>, Option<std::io::Error>> {
    let f = std::fs::File::open(path).map_err(Some)?;
    let mut buf = Vec::new();
    // +1 so a file that grew past the limit since `metadata` is noticed.
    f.take(max + 1).read_to_end(&mut buf).map_err(Some)?;
    if buf.len() as u64 > max {
        return Err(None);
    }
    Ok(buf)
}

/// Writes `bytes` to `path` without ever leaving it half written: a temporary file in the same
/// folder is written and synced, then renamed over the target, so a crash, a full disk or a
/// killed process leaves either the old file or the new one (the model is `save_file` in the
/// native Code tool). A symbolic link is followed so the link itself stays; a read-only target is
/// refused rather than replaced; the old file's permissions are kept. When no temporary file can
/// be created next to the target (a folder the user may only write existing files in), it falls
/// back to writing the file in place.
fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let other = |m: &str| std::io::Error::other(m.to_string());
    if path.is_dir() {
        return Err(other("is a folder"));
    }
    let link = std::fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink());
    let target = if link { std::fs::canonicalize(path)? } else { path.to_path_buf() };
    let Some(name) = target.file_name().map(|n| n.to_string_lossy().into_owned()) else { return Err(other("not a file path")) };
    if let Some(dir) = target.parent().filter(|d| !d.as_os_str().is_empty()) {
        std::fs::create_dir_all(dir)?;
    }
    let existing = std::fs::metadata(&target).ok();
    if existing.as_ref().is_some_and(|m| m.permissions().readonly()) {
        return Err(std::io::Error::from(std::io::ErrorKind::PermissionDenied));
    }
    let seq = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let tmp = target.with_file_name(format!(".{name}.tmp-{}-{seq}", std::process::id()));
    let mut f = match std::fs::OpenOptions::new().write(true).create_new(true).open(&tmp) {
        Ok(f) => f,
        Err(_) => return std::fs::write(&target, bytes),
    };
    let res = (|| {
        f.write_all(bytes)?;
        f.sync_all()?;
        drop(f);
        if let Some(m) = &existing {
            std::fs::set_permissions(&tmp, m.permissions())?;
        }
        std::fs::rename(&tmp, &target)
    })();
    if res.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    res
}

#[derive(Deserialize)]
struct PathQ {
    path: String,
}

fn mtime(m: &std::fs::Metadata) -> u64 {
    m.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map(|d| d.as_millis() as u64).unwrap_or(0)
}

async fn roots() -> Response {
    blocking(|| {
        let mut drives = vec![];
        if cfg!(windows) {
            for c in b'A'..=b'Z' {
                let d = format!("{}:\\", c as char);
                if Path::new(&d).exists() {
                    drives.push(d);
                }
            }
        } else {
            drives.push("/".to_string());
        }
        Json(json!({ "home": dirs::home_dir(), "drives": drives, "sep": std::path::MAIN_SEPARATOR.to_string() })).into_response()
    })
    .await
}

async fn list(Query(q): Query<PathQ>) -> Response {
    let path = match safe_path(&q.path) {
        Ok(p) => p,
        Err(e) => return err(StatusCode::BAD_REQUEST, e),
    };
    blocking(move || {
        let rd = match std::fs::read_dir(&path) {
            Ok(r) => r,
            Err(e) => return err(StatusCode::BAD_REQUEST, e),
        };
        let mut out = vec![];
        let mut truncated = false;
        for e in rd.flatten() {
            if out.len() >= MAX_LIST {
                truncated = true;
                break;
            }
            let Ok(ft) = e.file_type() else { continue };
            let meta = e.metadata().ok();
            let dir = ft.is_dir() || (ft.is_symlink() && e.path().is_dir());
            out.push((
                dir,
                e.file_name().to_string_lossy().into_owned(),
                json!({
                    "name": e.file_name().to_string_lossy(),
                    "path": e.path(),
                    "dir": dir,
                    "size": meta.as_ref().map(|m| m.len()).unwrap_or(0),
                    "mtime": meta.as_ref().map(mtime).unwrap_or(0),
                }),
            ));
        }
        out.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.to_lowercase().cmp(&b.1.to_lowercase())));
        let entries: Vec<_> = out.into_iter().map(|(_, _, v)| v).collect();
        let mut body = json!({ "path": q.path, "entries": entries });
        if truncated {
            body["truncated"] = json!(true);
        }
        Json(body).into_response()
    })
    .await
}

async fn stat(Query(q): Query<PathQ>) -> Response {
    // A refused path reads as "does not exist", keeping the response shape the UI expects.
    let Ok(path) = safe_path(&q.path) else { return Json(json!({ "exists": false })).into_response() };
    blocking(move || match std::fs::metadata(&path) {
        Ok(m) => Json(json!({ "exists": true, "dir": m.is_dir(), "size": m.len(), "mtime": mtime(&m) })).into_response(),
        Err(_) => Json(json!({ "exists": false })).into_response(),
    })
    .await
}

/// Decodes text, remembering the encoding so it can be written back the same way.
fn decode(bytes: &[u8]) -> Option<(String, &'static str)> {
    if let Some(rest) = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
        return Some((String::from_utf8_lossy(rest).into_owned(), "utf-8-bom"));
    }
    if bytes.starts_with(&[0xFF, 0xFE]) {
        let (s, _) = encoding_rs::UTF_16LE.decode_with_bom_removal(bytes);
        return Some((s.into_owned(), "utf-16le"));
    }
    if bytes.starts_with(&[0xFE, 0xFF]) {
        let (s, _) = encoding_rs::UTF_16BE.decode_with_bom_removal(bytes);
        return Some((s.into_owned(), "utf-16be"));
    }
    let probe = &bytes[..bytes.len().min(8192)];
    if probe.contains(&0) {
        return None; // binary
    }
    match std::str::from_utf8(bytes) {
        Ok(s) => Some((s.to_string(), "utf-8")),
        Err(_) => {
            let (s, _, _) = encoding_rs::WINDOWS_1252.decode(bytes);
            Some((s.into_owned(), "windows-1252"))
        }
    }
}

fn encode(text: &str, encoding: &str) -> Vec<u8> {
    match encoding {
        "utf-8-bom" => {
            let mut v = vec![0xEF, 0xBB, 0xBF];
            v.extend_from_slice(text.as_bytes());
            v
        }
        "utf-16le" => {
            let mut v = vec![0xFF, 0xFE];
            for u in text.encode_utf16() {
                v.extend_from_slice(&u.to_le_bytes());
            }
            v
        }
        "utf-16be" => {
            let mut v = vec![0xFE, 0xFF];
            for u in text.encode_utf16() {
                v.extend_from_slice(&u.to_be_bytes());
            }
            v
        }
        "windows-1252" => encoding_rs::WINDOWS_1252.encode(text).0.into_owned(),
        // binary content sent by the UI (e.g. exported PNG images)
        "base64" => base64_decode(text),
        _ => text.as_bytes().to_vec(),
    }
}

/// `new_text` encoded as `enc`, only if that is lossless: `old_text` (decoded from `old_bytes`)
/// must encode back to exactly `old_bytes`, and every character of `new_text` must exist in `enc`.
/// None means a rewrite would change the file beyond the edit (replace in files skips it).
fn encode_exact(old_bytes: &[u8], old_text: &str, new_text: &str, enc: &str) -> Option<Vec<u8>> {
    if encode(old_text, enc) != old_bytes {
        return None;
    }
    if enc == "windows-1252" {
        let (bytes, _, unmappable) = encoding_rs::WINDOWS_1252.encode(new_text);
        return (!unmappable).then(|| bytes.into_owned());
    }
    Some(encode(new_text, enc))
}

fn base64_decode(s: &str) -> Vec<u8> {
    let val = |c: u8| match c {
        b'A'..=b'Z' => Some(c - b'A'),
        b'a'..=b'z' => Some(c - b'a' + 26),
        b'0'..=b'9' => Some(c - b'0' + 52),
        b'+' | b'-' => Some(62),
        b'/' | b'_' => Some(63),
        _ => None,
    };
    let mut out = Vec::with_capacity(s.len() * 3 / 4);
    let (mut acc, mut bits) = (0u32, 0u32);
    for v in s.bytes().filter_map(val) {
        acc = (acc << 6) | v as u32;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    out
}

/// Metadata of a path that must be a regular file no bigger than MAX_READ.
fn readable_file(path: &Path) -> Result<std::fs::Metadata, Response> {
    let meta = std::fs::metadata(path).map_err(|e| err(StatusCode::NOT_FOUND, e))?;
    if !meta.is_file() {
        return Err(err(StatusCode::BAD_REQUEST, "not a file"));
    }
    if meta.len() > MAX_READ {
        return Err(err(StatusCode::PAYLOAD_TOO_LARGE, format!("file is larger than {} MB", MAX_READ / 1024 / 1024)));
    }
    Ok(meta)
}

async fn read(Query(q): Query<PathQ>) -> Response {
    let path = match safe_path(&q.path) {
        Ok(p) => p,
        Err(e) => return err(StatusCode::BAD_REQUEST, e),
    };
    blocking(move || {
        let meta = match readable_file(&path) {
            Ok(m) => m,
            Err(r) => return r,
        };
        let bytes = match read_capped(&path, MAX_READ) {
            Ok(b) => b,
            Err(None) => return err(StatusCode::PAYLOAD_TOO_LARGE, format!("file is larger than {} MB", MAX_READ / 1024 / 1024)),
            Err(Some(e)) => return err(StatusCode::BAD_REQUEST, e),
        };
        let size = bytes.len() as u64;
        let Some((content, encoding)) = decode(&bytes) else {
            return Json(json!({ "binary": true, "size": size })).into_response();
        };
        let eol = if content.contains("\r\n") { "CRLF" } else { "LF" };
        Json(json!({ "content": content, "encoding": encoding, "eol": eol, "size": size, "mtime": mtime(&meta) })).into_response()
    })
    .await
}

#[derive(Deserialize)]
struct WriteReq {
    path: String,
    content: String,
    #[serde(default)]
    encoding: Option<String>,
    /// The `mtime` the client read the file with: the write is refused (409) when the file
    /// changed on disk since, so an edit made in another program is not silently overwritten.
    #[serde(default, rename = "expectMtime")]
    expect_mtime: Option<u64>,
}

/// Bytes for `/fs/write` and the encoding they are in. Text Windows-1252 cannot store (e.g.
/// Vietnamese typed into a legacy file) is written as UTF-8 instead of being turned into
/// "&#7871;" entities, which would lose the user's text.
fn encode_for_write(text: &str, encoding: &str) -> (Vec<u8>, &'static str) {
    if encoding == "windows-1252" {
        let (bytes, _, unmappable) = encoding_rs::WINDOWS_1252.encode(text);
        return if unmappable { (text.as_bytes().to_vec(), "utf-8") } else { (bytes.into_owned(), "windows-1252") };
    }
    let enc = match encoding {
        "utf-8-bom" => "utf-8-bom",
        "utf-16le" => "utf-16le",
        "utf-16be" => "utf-16be",
        "base64" => "base64",
        _ => "utf-8",
    };
    (encode(text, enc), enc)
}

/// Whether a file last read at `expected` may be overwritten now (`current` = its mtime, None
/// when it no longer exists: writing creates it again).
fn unchanged_since(expected: Option<u64>, current: Option<u64>) -> bool {
    match (expected, current) {
        (Some(e), Some(c)) => e == c,
        _ => true,
    }
}

async fn write(Json(r): Json<WriteReq>) -> Response {
    let path = match safe_path(&r.path) {
        Ok(p) => p,
        Err(e) => return err(StatusCode::BAD_REQUEST, e),
    };
    blocking(move || {
        let asked = r.encoding.as_deref().unwrap_or("utf-8");
        let (bytes, enc) = encode_for_write(&r.content, asked);
        if path.is_dir() {
            return err(StatusCode::BAD_REQUEST, "is a folder");
        }
        if !unchanged_since(r.expect_mtime, std::fs::metadata(&path).ok().as_ref().map(mtime)) {
            return err(StatusCode::CONFLICT, "the file was changed on disk since it was opened");
        }
        match write_atomic(&path, &bytes) {
            Ok(()) => {
                let m = std::fs::metadata(&path).ok();
                let mut body = json!({ "ok": true, "mtime": m.as_ref().map(mtime), "encoding": enc });
                if enc != asked && asked == "windows-1252" {
                    body["converted"] = json!(true);
                }
                Json(body).into_response()
            }
            Err(e) => err(StatusCode::BAD_REQUEST, e),
        }
    })
    .await
}

#[derive(Deserialize)]
struct CreateReq {
    path: String,
    #[serde(default)]
    dir: bool,
}

async fn create(Json(r): Json<CreateReq>) -> Response {
    let p = match safe_path(&r.path) {
        Ok(p) => p,
        Err(e) => return err(StatusCode::BAD_REQUEST, e),
    };
    blocking(move || {
        if p.exists() {
            return err(StatusCode::CONFLICT, "already exists");
        }
        let res = if r.dir {
            std::fs::create_dir_all(&p)
        } else {
            p.parent().map(std::fs::create_dir_all).transpose().and_then(|_| {
                // create_new: never truncate a file that appeared since the check above.
                std::fs::OpenOptions::new().write(true).create_new(true).open(&p).map(|_| ())
            })
        };
        match res {
            Ok(()) => Json(json!({ "ok": true })).into_response(),
            Err(e) => err(StatusCode::BAD_REQUEST, e),
        }
    })
    .await
}

#[derive(Deserialize)]
struct RenameReq {
    from: String,
    to: String,
}

async fn rename(Json(r): Json<RenameReq>) -> Response {
    let (from, to) = match (safe_path(&r.from), safe_path(&r.to)) {
        (Ok(f), Ok(t)) => (f, t),
        (Err(e), _) | (_, Err(e)) => return err(StatusCode::BAD_REQUEST, e),
    };
    if is_protected(&from) {
        return err(StatusCode::BAD_REQUEST, "cannot move a drive root or the home folder");
    }
    blocking(move || {
        // On Windows "a.txt" -> "A.txt" names the same file, which already "exists".
        if to.exists() && !case_only_rename(&from, &to, cfg!(windows)) {
            return err(StatusCode::CONFLICT, "target already exists");
        }
        match std::fs::rename(&from, &to) {
            Ok(()) => Json(json!({ "ok": true })).into_response(),
            Err(e) => err(StatusCode::BAD_REQUEST, e),
        }
    })
    .await
}

/// Is renaming `from` to `to` only a change of letter case, on a file system that ignores case
/// (`insensitive`, i.e. Windows)? Then `to` "exists" because it is `from` itself.
fn case_only_rename(from: &Path, to: &Path, insensitive: bool) -> bool {
    let norm = |p: &Path| lexical(p).to_string_lossy().replace('/', "\\");
    let (a, b) = (norm(from), norm(to));
    insensitive && a != b && a.to_lowercase() == b.to_lowercase()
}

/// Drive roots ("C:\", "/") and the user's home folder are never deleted or moved.
fn is_protected(p: &Path) -> bool {
    let p = lexical(p);
    if p.parent().is_none() {
        return true;
    }
    let same = |a: &Path, b: &Path| {
        let (a, b) = (a.to_string_lossy().replace('/', "\\"), b.to_string_lossy().replace('/', "\\"));
        if cfg!(windows) { a.eq_ignore_ascii_case(&b) } else { a == b }
    };
    dirs::home_dir().is_some_and(|h| same(&lexical(&h), &p))
}

/// Resolves "." and ".." without touching the disk ("C:\x\.." is "C:\").
fn lexical(p: &Path) -> PathBuf {
    use std::path::Component;
    let mut out = PathBuf::new();
    for c in p.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

async fn delete(Json(r): Json<PathQ>) -> Response {
    let p = match safe_path(&r.path) {
        Ok(p) => p,
        Err(e) => return err(StatusCode::BAD_REQUEST, e),
    };
    if is_protected(&p) {
        return err(StatusCode::BAD_REQUEST, "cannot delete a drive root or the home folder");
    }
    blocking(move || {
        // symlink_metadata: a link to a folder is removed as a link, its target is left alone.
        let res = match std::fs::symlink_metadata(&p) {
            Ok(m) if m.is_dir() => std::fs::remove_dir_all(&p),
            Ok(_) => std::fs::remove_file(&p).or_else(|e| if p.is_dir() { std::fs::remove_dir(&p) } else { Err(e) }),
            Err(e) => Err(e),
        };
        match res {
            Ok(()) => Json(json!({ "ok": true })).into_response(),
            Err(e) => err(StatusCode::BAD_REQUEST, e),
        }
    })
    .await
}

fn walker(root: &Path) -> ignore::Walk {
    ignore::WalkBuilder::new(root)
        .hidden(false)
        .git_ignore(true)
        .git_global(false)
        .require_git(false)
        .follow_links(false)
        .filter_entry(|e| {
            let n = e.file_name().to_string_lossy();
            !(n == ".git" || n == "node_modules" || n == "target")
        })
        .build()
}

#[derive(Deserialize)]
struct FilesQ {
    root: String,
    #[serde(default)]
    limit: Option<usize>,
}

async fn files(Query(q): Query<FilesQ>) -> Response {
    let limit = q.limit.unwrap_or(30000).clamp(1, MAX_FILES);
    let root = match safe_path(&q.root) {
        Ok(p) => p,
        Err(e) => return err(StatusCode::BAD_REQUEST, e),
    };
    let res = tokio::task::spawn_blocking(move || {
        let mut out = vec![];
        for e in walker(&root).flatten() {
            if e.file_type().map(|t| t.is_file()).unwrap_or(false) {
                if let Ok(rel) = e.path().strip_prefix(&root) {
                    out.push(rel.to_string_lossy().replace('\\', "/"));
                }
                if out.len() >= limit {
                    break;
                }
            }
        }
        out
    })
    .await
    .unwrap_or_default();
    Json(json!({ "files": res })).into_response()
}

/// Raw bytes with a guessed content type (image preview in Code).
///
/// These are the user's files, served from the suite's own origin: an HTML or SVG file opened here
/// must not run scripts there (it could read the session token), hence the sandbox CSP.
async fn raw(Query(q): Query<PathQ>) -> Response {
    let path = match safe_path(&q.path) {
        Ok(p) => p,
        Err(e) => return err(StatusCode::BAD_REQUEST, e),
    };
    blocking(move || {
        if let Err(r) = readable_file(&path) {
            return r;
        }
        match read_capped(&path, MAX_READ) {
            Ok(b) => {
                let mime = mime_guess::from_path(&path).first_or_octet_stream();
                (
                    [
                        (axum::http::header::CONTENT_TYPE, mime.as_ref().to_string()),
                        (axum::http::header::CONTENT_SECURITY_POLICY, RAW_CSP.to_string()),
                        (axum::http::header::X_CONTENT_TYPE_OPTIONS, "nosniff".to_string()),
                    ],
                    b,
                )
                    .into_response()
            }
            Err(None) => err(StatusCode::PAYLOAD_TOO_LARGE, "file too large"),
            Err(Some(e)) => err(StatusCode::BAD_REQUEST, e),
        }
    })
    .await
}

const RAW_CSP: &str = "default-src 'none'; img-src data:; style-src 'unsafe-inline'; sandbox";

fn build_regex(q: &str, regex: bool, case: bool, word: bool) -> Result<regex::Regex, String> {
    if q.len() > MAX_PATTERN {
        return Err("search text is too long".into());
    }
    let mut pat = if regex { q.to_string() } else { regex::escape(q) };
    if word {
        pat = format!(r"\b(?:{pat})\b");
    }
    regex::RegexBuilder::new(&pat).case_insensitive(!case).size_limit(REGEX_SIZE_LIMIT).build().map_err(|e| e.to_string())
}

#[derive(Deserialize)]
struct ReplaceReq {
    q: String,
    replacement: String,
    /// Files to change (from a previous search).
    paths: Vec<String>,
    #[serde(default)]
    regex: bool,
    #[serde(default)]
    case: bool,
    #[serde(default)]
    word: bool,
}

/// Replace in files: rewrites each listed text file, keeping its encoding. Returns the count.
async fn replace(Json(r): Json<ReplaceReq>) -> Response {
    if r.q.is_empty() {
        return err(StatusCode::BAD_REQUEST, "empty search text");
    }
    let re = match build_regex(&r.q, r.regex, r.case, r.word) {
        Ok(re) => re,
        Err(e) => return err(StatusCode::BAD_REQUEST, e),
    };
    let res = tokio::task::spawn_blocking(move || {
        let (mut files, mut count, mut errors) = (0usize, 0usize, vec![]);
        for p in &r.paths {
            let Ok(path) = safe_path(p) else { errors.push(p.clone()); continue };
            if !std::fs::metadata(&path).map(|m| m.is_file()).unwrap_or(false) {
                errors.push(p.clone());
                continue;
            }
            let Ok(bytes) = read_capped(&path, MAX_READ) else { errors.push(p.clone()); continue };
            let Some((text, enc)) = decode(&bytes) else { continue };
            let n = re.find_iter(&text).count();
            if n == 0 {
                continue;
            }
            // Literal replacement unless regex mode (where $1 group references are allowed).
            let out = if r.regex { re.replace_all(&text, r.replacement.as_str()) } else { re.replace_all(&text, regex::NoExpand(&r.replacement)) };
            // Never rewrite a file whose bytes would change outside the replaced text: invalid
            // UTF-8 after a BOM, a broken UTF-16 pair, or a replacement Windows-1252 cannot store.
            let Some(new_bytes) = encode_exact(&bytes, &text, &out, enc) else { errors.push(p.clone()); continue };
            if write_atomic(&path, &new_bytes).is_ok() {
                files += 1;
                count += n;
            } else {
                errors.push(p.clone());
            }
        }
        json!({ "files": files, "count": count, "errors": errors })
    })
    .await
    .unwrap_or_else(|_| json!({ "error": "replace task failed" }));
    Json(res).into_response()
}

#[derive(Deserialize)]
struct SearchQ {
    root: String,
    q: String,
    #[serde(default)]
    regex: bool,
    #[serde(default)]
    case: bool,
    #[serde(default)]
    word: bool,
}

async fn search(Query(q): Query<SearchQ>) -> Response {
    // An empty pattern matches every line of every file.
    if q.q.is_empty() {
        return err(StatusCode::BAD_REQUEST, "empty search text");
    }
    let re = match build_regex(&q.q, q.regex, q.case, q.word) {
        Ok(r) => r,
        Err(e) => return err(StatusCode::BAD_REQUEST, e),
    };
    let root = match safe_path(&q.root) {
        Ok(p) => p,
        Err(e) => return err(StatusCode::BAD_REQUEST, e),
    };
    let res = tokio::task::spawn_blocking(move || {
        let mut out = vec![];
        let mut total = 0usize;
        'outer: for e in walker(&root).flatten() {
            if !e.file_type().map(|t| t.is_file()).unwrap_or(false) {
                continue;
            }
            if e.metadata().map(|m| m.len() > MAX_SEARCH_FILE).unwrap_or(true) {
                continue;
            }
            let Ok(bytes) = read_capped(e.path(), MAX_SEARCH_FILE) else { continue };
            if bytes[..bytes.len().min(8192)].contains(&0) {
                continue;
            }
            let text = String::from_utf8_lossy(&bytes);
            let mut matches = vec![];
            for (i, line) in text.lines().enumerate() {
                if let Some(m) = re.find(line) {
                    let col = line[..m.start()].chars().count();
                    let len = line[m.start()..m.end()].chars().count();
                    let preview: String = line.chars().take(300).collect();
                    matches.push(json!({ "line": i + 1, "col": col + 1, "len": len, "text": preview }));
                    total += 1;
                    if total >= MAX_MATCHES {
                        out.push(json!({ "path": e.path(), "matches": matches }));
                        break 'outer;
                    }
                }
            }
            if !matches.is_empty() {
                out.push(json!({ "path": e.path(), "matches": matches }));
            }
        }
        (out, total)
    })
    .await
    .unwrap_or_default();
    // The scan stops at MAX_MATCHES: tell the UI the list is not complete.
    Json(json!({ "results": res.0, "total": res.1, "truncated": res.1 >= MAX_MATCHES })).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_paths_refused() {
        for bad in [
            r"\\server\share\x.txt",
            r"//server/share/x.txt",
            r"\\?\C:\Windows\win.ini",
            r"\\.\PhysicalDrive0",
            r"\\?\UNC\server\share",
            r"\??\C:\x",
            r"\/server/share",
            r"relative\file.txt",
            r"C:file.txt",
            r"\Windows\win.ini",
            r"C:\x\file.txt:secret",
            r"C:\x\file.txt::$DATA",
            r"C:\x\CON",
            r"C:\x\con.txt",
            r"C:\x\NUL .log",
            r"C:\x\com1",
            r"C:\x\LPT9.c",
            r"C:\x\CONIN$",
            r"C:\x\a*b",
            r"C:\x\a?b",
            "C:\\x\\a\u{1}b",
        ] {
            assert!(windows_problem(bad).is_some(), "{bad}");
        }
    }

    #[test]
    fn windows_paths_allowed() {
        for ok in [r"C:\Users\me\project\main.rs", "D:/src/app/index.ts", r"C:\", r"C:\x\console.log", r"C:\x\..\y\a.txt", r"C:\x\com10", r"C:\x\nulled.rs", r"C:\Users\me\Tài liệu\ghi chú.md"] {
            assert_eq!(windows_problem(ok), None, "{ok}");
        }
    }

    #[test]
    fn safe_path_basics() {
        assert!(safe_path("").is_err());
        assert!(safe_path("a\0b").is_err());
        assert!(safe_path(&"a".repeat(40_000)).is_err());
        let abs = if cfg!(windows) { r"C:\x\y.txt" } else { "/x/y.txt" };
        assert_eq!(safe_path(abs).unwrap(), PathBuf::from(abs));
        assert!(safe_path("y.txt").is_err());
    }

    #[test]
    fn protected_paths() {
        if cfg!(windows) {
            assert!(is_protected(Path::new(r"C:\")));
            assert!(is_protected(Path::new("C:/")));
            assert!(is_protected(Path::new(r"C:\x\..")));
            assert!(is_protected(Path::new(r"C:\x\y\..\..\.")));
            assert!(!is_protected(Path::new(r"C:\x")));
        } else {
            assert!(is_protected(Path::new("/")));
            assert!(is_protected(Path::new("/tmp/..")));
            assert!(!is_protected(Path::new("/tmp/x")));
        }
        if let Some(h) = dirs::home_dir() {
            assert!(is_protected(&h));
            assert!(!is_protected(&h.join("project")));
        }
    }

    #[test]
    fn capped_reads() {
        let dir = std::env::temp_dir().join(format!("devsuite-fsapi-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("a.txt");
        std::fs::write(&f, b"0123456789").unwrap();
        assert_eq!(read_capped(&f, 10).unwrap(), b"0123456789");
        assert!(matches!(read_capped(&f, 9), Err(None)));
        assert!(matches!(read_capped(&dir.join("missing"), 9), Err(Some(_))));
        assert!(readable_file(&dir).is_err(), "a folder is not a readable file");
        assert!(readable_file(&f).is_ok());
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("devsuite-fsapi-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// Files in `dir` other than `keep`: a leftover temporary file would show up here.
    fn others(dir: &Path, keep: &[&str]) -> Vec<String> {
        std::fs::read_dir(dir).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).filter(|n| !keep.contains(&n.as_str())).collect()
    }

    fn set_read_only(f: &Path, on: bool) {
        let mut perm = std::fs::metadata(f).unwrap().permissions();
        #[allow(clippy::permissions_set_readonly_false)]
        perm.set_readonly(on);
        std::fs::set_permissions(f, perm).unwrap();
    }

    #[test]
    fn atomic_write_replaces_and_creates() {
        let dir = temp_dir("atomic");
        let f = dir.join("a.txt");
        std::fs::write(&f, b"old content that is longer").unwrap();
        write_atomic(&f, b"new").unwrap();
        assert_eq!(std::fs::read(&f).unwrap(), b"new");
        // A new file in a folder that does not exist yet.
        let g = dir.join("sub").join("b.txt");
        write_atomic(&g, "xin chào".as_bytes()).unwrap();
        assert_eq!(std::fs::read_to_string(&g).unwrap(), "xin chào");
        assert!(others(&dir, &["a.txt", "sub"]).is_empty(), "no temporary file left");
        // A folder is refused and left alone.
        assert!(write_atomic(&dir.join("sub"), b"x").is_err());
        assert!(dir.join("sub").is_dir());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn atomic_write_refuses_read_only() {
        let dir = temp_dir("readonly");
        let f = dir.join("ro.txt");
        std::fs::write(&f, b"keep me").unwrap();
        set_read_only(&f, true);
        let e = write_atomic(&f, b"changed").unwrap_err();
        assert_eq!(e.kind(), std::io::ErrorKind::PermissionDenied);
        assert_eq!(std::fs::read(&f).unwrap(), b"keep me");
        assert!(others(&dir, &["ro.txt"]).is_empty(), "no temporary file left");
        set_read_only(&f, false);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn atomic_write_follows_links() {
        let dir = temp_dir("link");
        let real = dir.join("real.txt");
        std::fs::write(&real, b"old").unwrap();
        let link = dir.join("link.txt");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        write_atomic(&link, b"new").unwrap();
        assert!(std::fs::symlink_metadata(&link).unwrap().file_type().is_symlink(), "the link stays a link");
        assert_eq!(std::fs::read(&real).unwrap(), b"new");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn write_and_replace_handlers_are_atomic() {
        let dir = temp_dir("handlers");
        let f = dir.join("c.txt");
        std::fs::write(&f, encode("alpha beta alpha", "utf-16le")).unwrap();
        let path = f.to_string_lossy().into_owned();
        let req = |q: &str, to: &str, p: &str| ReplaceReq { q: q.into(), replacement: to.into(), paths: vec![p.to_string()], regex: false, case: true, word: false };
        let res = replace(Json(req("alpha", "gamma", &path))).await;
        assert!(res.status().is_success());
        assert_eq!(decode(&std::fs::read(&f).unwrap()), Some(("gamma beta gamma".to_string(), "utf-16le")), "encoding kept");
        let res = write(Json(WriteReq { path: path.clone(), content: "done".into(), encoding: None, expect_mtime: None })).await;
        assert!(res.status().is_success());
        assert_eq!(std::fs::read(&f).unwrap(), b"done");
        assert!(others(&dir, &["c.txt"]).is_empty(), "no temporary file left");
        // A read-only file is refused by both and keeps its content.
        set_read_only(&f, true);
        let res = write(Json(WriteReq { path: path.clone(), content: "lost".into(), encoding: None, expect_mtime: None })).await;
        assert_eq!(res.status(), StatusCode::BAD_REQUEST);
        let res = replace(Json(req("done", "lost", &path))).await;
        assert!(res.status().is_success());
        assert_eq!(std::fs::read(&f).unwrap(), b"done");
        set_read_only(&f, false);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn regex_limits() {
        assert!(build_regex(&"a".repeat(MAX_PATTERN + 1), false, false, false).is_err());
        assert!(build_regex("a{1000}{1000}", true, false, false).is_err(), "huge regex is refused, not compiled");
        assert!(build_regex("(", true, false, false).is_err());
        // Whole-word wraps alternations as a group.
        let re = build_regex("ab|cd", true, true, true).unwrap();
        assert!(re.is_match("x cd y"));
        assert!(!re.is_match("abc"));
    }

    #[test]
    fn decode_roundtrip() {
        for enc in ["utf-8", "utf-8-bom", "utf-16le", "utf-16be"] {
            let bytes = encode("xin chào\r\n", enc);
            assert_eq!(decode(&bytes), Some(("xin chào\r\n".to_string(), enc)));
        }
        assert_eq!(decode(b"a\0b"), None);
        assert_eq!(base64_decode("aGk="), b"hi");
        assert_eq!(base64_decode("!!"), b"");
    }

    #[test]
    fn case_only_renames() {
        let (a, b) = if cfg!(windows) { (r"C:\x\a.txt", r"C:\x\A.txt") } else { ("/x/a.txt", "/x/A.txt") };
        assert!(case_only_rename(Path::new(a), Path::new(b), true));
        assert!(case_only_rename(Path::new("C:/x/ghi chú.md"), Path::new(r"C:\x\Ghi Chú.md"), true));
        assert!(!case_only_rename(Path::new(a), Path::new(b), false), "case-sensitive file systems keep the check");
        assert!(!case_only_rename(Path::new(a), Path::new(a), true), "same name is not a rename");
        assert!(!case_only_rename(Path::new(a), Path::new(if cfg!(windows) { r"C:\x\b.txt" } else { "/x/b.txt" }), true));
    }

    #[test]
    fn exact_encoding_for_replace() {
        // Lossless files are re-encoded.
        let old = encode("alpha", "utf-16le");
        assert_eq!(encode_exact(&old, "alpha", "gamma", "utf-16le"), Some(encode("gamma", "utf-16le")));
        let old = encode("café", "windows-1252");
        assert_eq!(encode_exact(&old, "café", "thé €", "windows-1252"), Some(vec![b't', b'h', 0xE9, b' ', 0x80]));
        // A character Windows-1252 lacks is not turned into "&#417;".
        assert_eq!(encode_exact(&old, "café", "cơm", "windows-1252"), None);
        // Invalid UTF-8 after a BOM was decoded lossily: writing it back would destroy bytes.
        let bad = [0xEF, 0xBB, 0xBF, b'a', 0xFF, b'b'];
        let (text, enc) = decode(&bad).unwrap();
        assert_eq!(enc, "utf-8-bom");
        assert_eq!(encode_exact(&bad, &text, "x", enc), None);
        // A lone UTF-16 surrogate, likewise.
        let lone = [0xFF, 0xFE, 0x00, 0xD8, b'a', 0];
        let (text, enc) = decode(&lone).unwrap();
        assert_eq!(encode_exact(&lone, &text, "x", enc), None);
    }

    #[tokio::test]
    async fn replace_skips_files_it_cannot_write_back_exactly() {
        let dir = temp_dir("replace-exact");
        let f = dir.join("w.txt");
        let original = encode("café au lait", "windows-1252");
        std::fs::write(&f, &original).unwrap();
        let path = f.to_string_lossy().into_owned();
        let req = ReplaceReq { q: "café".into(), replacement: "cà phê sữa".into(), paths: vec![path.clone()], regex: false, case: true, word: false };
        let res = replace(Json(req)).await;
        let v: serde_json::Value = serde_json::from_slice(&axum::body::to_bytes(res.into_body(), usize::MAX).await.unwrap()).unwrap();
        assert_eq!(v["files"], 0);
        assert_eq!(v["errors"][0], path.as_str());
        assert_eq!(std::fs::read(&f).unwrap(), original, "file left untouched");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn write_keeps_text_windows_1252_cannot_store() {
        assert_eq!(encode_for_write("café", "windows-1252"), (vec![b'c', b'a', b'f', 0xE9], "windows-1252"));
        // "ơ" is not in Windows-1252 ("à" is).
        assert_eq!(encode_for_write("cơm", "windows-1252"), ("cơm".as_bytes().to_vec(), "utf-8"));
        assert_eq!(encode_for_write("a", "utf-16le"), (vec![0xFF, 0xFE, b'a', 0], "utf-16le"));
        assert_eq!(encode_for_write("a", "latin-9?"), (b"a".to_vec(), "utf-8"));
        assert!(unchanged_since(None, Some(5)));
        assert!(unchanged_since(Some(5), None));
        assert!(unchanged_since(Some(5), Some(5)));
        assert!(!unchanged_since(Some(5), Some(6)));
    }

    #[tokio::test]
    async fn write_refuses_a_file_changed_on_disk() {
        let dir = temp_dir("stale");
        let f = dir.join("s.txt");
        std::fs::write(&f, b"theirs").unwrap();
        let now = mtime(&std::fs::metadata(&f).unwrap());
        let path = f.to_string_lossy().into_owned();
        let req = |m: u64| WriteReq { path: path.clone(), content: "mine".into(), encoding: None, expect_mtime: Some(m) };
        let res = write(Json(req(now.wrapping_sub(1)))).await;
        assert_eq!(res.status(), StatusCode::CONFLICT);
        assert_eq!(std::fs::read(&f).unwrap(), b"theirs");
        let res = write(Json(req(now))).await;
        assert!(res.status().is_success());
        assert_eq!(std::fs::read(&f).unwrap(), b"mine");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn empty_search_is_refused() {
        let root = if cfg!(windows) { r"C:\" } else { "/" };
        let res = search(Query(SearchQ { root: root.into(), q: String::new(), regex: false, case: false, word: false })).await;
        assert_eq!(res.status(), StatusCode::BAD_REQUEST);
    }

    #[test]
    fn raw_csp_sandboxes_scripts() {
        assert!(RAW_CSP.contains("sandbox"));
        assert!(RAW_CSP.contains("default-src 'none'"));
    }
}
