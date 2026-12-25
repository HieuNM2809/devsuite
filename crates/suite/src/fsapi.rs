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
        // Windows drops these, so "foo." (made by WSL or an archive tool) would reach "foo".
        if comp.ends_with(['.', ' ']) && comp != "." && comp != ".." {
            return Some("names ending in a dot or a space are not supported");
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

/// Can a file found by walking a folder be sent back by the client? A name [`safe_path`] refuses
/// ("foo." next to "foo") would be read from another file, so it is not listed.
fn reachable(p: &Path) -> bool {
    safe_path(&p.to_string_lossy()).is_ok()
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
/// refused rather than replaced; the old file's permissions are kept (see [`replace_keeping`]).
/// When the folder refuses new files (the user may only write existing ones), it falls back to
/// writing in place. Any other failure is an error: on a full disk, writing in place would empty
/// the file first and then have no room for the new text.
fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let other = |m: &str| std::io::Error::other(m.to_string());
    if path.is_dir() {
        return Err(other("is a folder"));
    }
    let link = std::fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink());
    let target = if link { std::fs::canonicalize(path)? } else { path.to_path_buf() };
    if target.file_name().is_none() {
        return Err(other("not a file path"));
    }
    if let Some(dir) = target.parent().filter(|d| !d.as_os_str().is_empty()) {
        std::fs::create_dir_all(dir)?;
    }
    let existing = std::fs::metadata(&target).ok();
    if existing.as_ref().is_some_and(|m| m.permissions().readonly()) {
        return Err(std::io::Error::from(std::io::ErrorKind::PermissionDenied));
    }
    let mut tries = 0;
    let (tmp, mut f) = loop {
        let seq = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        // Not built from the target's name: a name near the 255 character limit has no room left.
        let tmp = target.with_file_name(format!(".devsuite.tmp-{}-{seq}", std::process::id()));
        match std::fs::OpenOptions::new().write(true).create_new(true).open(&tmp) {
            Ok(f) => break (tmp, f),
            // Left by a killed process that had the same id.
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists && tries < 100 => tries += 1,
            Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => return std::fs::write(&target, bytes),
            Err(e) => return Err(e),
        }
    };
    let res = (|| {
        f.write_all(bytes)?;
        f.sync_all()?;
        drop(f);
        match &existing {
            Some(m) => replace_keeping(&tmp, &target, m),
            None => rename_retry(&tmp, &target),
        }
    })();
    // ReplaceFileW can fail after taking the old file away; if the rename after it failed too, the
    // temporary file is the only copy left and stays.
    if res.is_err() && (existing.is_none() || std::fs::symlink_metadata(&target).is_ok()) {
        let _ = std::fs::remove_file(&tmp);
    }
    res
}

/// Access denied (5), sharing (32) or lock (33) violation: another program, often a virus
/// scanner, briefly holds the file.
#[cfg(windows)]
fn busy(e: &std::io::Error) -> bool {
    matches!(e.raw_os_error(), Some(5 | 32 | 33))
}

#[cfg(not(windows))]
fn busy(_: &std::io::Error) -> bool {
    false
}

/// Runs `f` again, for up to ~0.3 s, while the file is busy.
fn retry_busy(mut f: impl FnMut() -> std::io::Result<()>) -> std::io::Result<()> {
    let mut wait = 10;
    loop {
        match f() {
            Err(e) if busy(&e) && wait <= 160 => {
                std::thread::sleep(std::time::Duration::from_millis(wait));
                wait *= 2;
            }
            r => return r,
        }
    }
}

fn rename_retry(from: &Path, to: &Path) -> std::io::Result<()> {
    retry_busy(|| std::fs::rename(from, to))
}

/// Puts `tmp` in place of the existing `target`, keeping its access rights, attributes, creation
/// time and alternate streams, which a plain rename would drop.
#[cfg(windows)]
fn replace_keeping(tmp: &Path, target: &Path, old: &std::fs::Metadata) -> std::io::Result<()> {
    use std::{ffi::c_void, os::windows::ffi::OsStrExt};
    // Declared here because the crate's windows-sys features do not include file storage.
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn ReplaceFileW(replaced: *const u16, replacement: *const u16, backup: *const u16, flags: u32, exclude: *mut c_void, reserved: *mut c_void) -> i32;
    }
    const IGNORE_MERGE_AND_ACL_ERRORS: u32 = 0x2 | 0x4;
    let wide = |p: &Path| p.as_os_str().encode_wide().chain([0]).collect::<Vec<u16>>();
    let (to, from) = (wide(target), wide(tmp));
    let done = retry_busy(|| {
        // SAFETY: both paths are NUL-terminated and outlive the call; the other pointers may be null.
        let ok = unsafe { ReplaceFileW(to.as_ptr(), from.as_ptr(), std::ptr::null(), IGNORE_MERGE_AND_ACL_ERRORS, std::ptr::null_mut(), std::ptr::null_mut()) };
        if ok != 0 { Ok(()) } else { Err(std::io::Error::last_os_error()) }
    });
    if done.is_ok() {
        return Ok(());
    }
    // A file system without ReplaceFile, or a path too long for it: a rename is still atomic.
    std::fs::set_permissions(tmp, old.permissions())?;
    rename_retry(tmp, target)
}

#[cfg(not(windows))]
fn replace_keeping(tmp: &Path, target: &Path, old: &std::fs::Metadata) -> std::io::Result<()> {
    std::fs::set_permissions(tmp, old.permissions())?;
    rename_retry(tmp, target)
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
        Json(json!({ "home": dirs::home_dir().map(|h| h.to_string_lossy().into_owned()), "drives": drives, "sep": std::path::MAIN_SEPARATOR.to_string() })).into_response()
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
                    // Lossy: json! panics on a path that is not Unicode, failing the whole listing.
                    "path": e.path().to_string_lossy(),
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

/// `decode` for a file the client may save back. A UTF-8 file with a BOM but broken bytes is read
/// as Windows-1252, like one without a BOM: decoded lossily, saving it would destroy those bytes.
/// UTF-16 with a lone surrogate or an odd last byte is shown as binary for the same reason.
fn decode_for_edit(bytes: &[u8]) -> Option<(String, &'static str)> {
    let (text, enc) = decode(bytes)?;
    if enc == "utf-8-bom" && std::str::from_utf8(bytes).is_err() {
        return Some((encoding_rs::WINDOWS_1252.decode_without_bom_handling(bytes).0.into_owned(), "windows-1252"));
    }
    if enc.starts_with("utf-16") && encode(&text, enc) != bytes {
        return None;
    }
    Some((text, enc))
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

/// Is `s` whole base64 (either alphabet, spaces and line breaks allowed)? `base64_decode` skips
/// what it does not know, which would save a damaged file.
fn is_base64(s: &str) -> bool {
    let s = s.trim_ascii_end().trim_end_matches('=');
    let known = |c: &u8| c.is_ascii_alphanumeric() || matches!(c, b'+' | b'-' | b'/' | b'_');
    let n = s.bytes().filter(known).count();
    s.bytes().all(|c| known(&c) || c.is_ascii_whitespace()) && n % 4 != 1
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
        let Some((content, encoding)) = decode_for_edit(&bytes) else {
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
        if asked == "base64" && !is_base64(&r.content) {
            return err(StatusCode::BAD_REQUEST, "bad base64 content");
        }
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
    blocking(move || {
        if is_protected_on_disk(&from) {
            return err(StatusCode::BAD_REQUEST, "cannot move a drive root or the home folder");
        }
        // On Windows "a.txt" -> "A.txt" names the same file, which already "exists". A link whose
        // target is gone exists too: the rename would replace it.
        if std::fs::symlink_metadata(&to).is_ok() && !case_only_rename(&from, &to, cfg!(windows)) {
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

/// Drive roots ("C:\", "/"), the user's home folder and the folders it is in ("C:\Users") are never
/// deleted or moved.
fn is_protected(p: &Path) -> bool {
    let p = lexical(p);
    p.parent().is_none() || dirs::home_dir().is_some_and(|h| contains_path(&p, &lexical(&h)))
}

/// Is `inner` the folder `outer` or somewhere in it? Letter case is ignored on Windows.
fn contains_path(outer: &Path, inner: &Path) -> bool {
    let norm = |c: std::path::Component| {
        let s = c.as_os_str().to_string_lossy().into_owned();
        if cfg!(windows) { s.to_lowercase() } else { s }
    };
    let mut inner = inner.components().map(norm);
    outer.components().map(norm).all(|c| inner.next() == Some(c))
}

/// `is_protected`, also for other names of the same folder, which only the disk can tell: Windows
/// drops dots and spaces at the end ("C:\Users\me."), and has short names ("C:\Users\LONGNA~1")
/// and links on the way. A link itself is not its target: deleting it is fine.
fn is_protected_on_disk(p: &Path) -> bool {
    if is_protected(p) {
        return true;
    }
    if std::fs::symlink_metadata(p).is_ok_and(|m| m.file_type().is_symlink()) {
        return false;
    }
    let Ok(real) = std::fs::canonicalize(p) else { return false };
    real.parent().is_none() || dirs::home_dir().and_then(|h| std::fs::canonicalize(h).ok()).is_some_and(|h| contains_path(&real, &h))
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
    blocking(move || {
        if is_protected_on_disk(&p) {
            return err(StatusCode::BAD_REQUEST, "cannot delete a drive root or the home folder");
        }
        // symlink_metadata: a link to a folder is removed as a link, its target is left alone.
        let res = match std::fs::symlink_metadata(&p) {
            Ok(m) if m.is_dir() => std::fs::remove_dir_all(&p),
            // A link to a folder needs remove_dir on Windows, also when its target is gone.
            Ok(_) => std::fs::remove_file(&p).or_else(|e| std::fs::remove_dir(&p).map_err(|_| e)),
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
    blocking(move || {
        let mut out = vec![];
        for e in walker(&root).flatten() {
            if e.file_type().map(|t| t.is_file()).unwrap_or(false) && reachable(e.path()) {
                if let Ok(rel) = e.path().strip_prefix(&root) {
                    out.push(rel.to_string_lossy().replace('\\', "/"));
                }
                if out.len() >= limit {
                    break;
                }
            }
        }
        Json(json!({ "files": out })).into_response()
    })
    .await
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
    /// "mtime" of each path as the search gave it (0 or missing: not known). A file written since
    /// is left alone: what was previewed is no longer what would be changed.
    #[serde(default)]
    mtimes: Vec<u64>,
    #[serde(default)]
    regex: bool,
    #[serde(default)]
    case: bool,
    #[serde(default)]
    word: bool,
}

/// Replaces every match in `text`, line by line as "/fs/search" (and the preview made from it)
/// finds them: on the whole text `^` and `$` would only match at its ends, and `\s+` or `[^x]*`
/// would swallow line breaks and join lines. Returns the new text and the number of matches.
fn replace_lines(text: &str, re: &regex::Regex, replacement: &str, expand: bool) -> (String, usize) {
    let mut out = String::with_capacity(text.len());
    let mut count = 0;
    for full in text.split_inclusive('\n') {
        // The same line ends as str::lines.
        let line = full.strip_suffix('\n').map_or(full, |l| l.strip_suffix('\r').unwrap_or(l));
        let n = re.find_iter(line).count();
        if n == 0 {
            out.push_str(full);
            continue;
        }
        count += n;
        // Literal replacement unless regex mode (where $1 group references are allowed).
        out.push_str(&if expand { re.replace_all(line, replacement) } else { re.replace_all(line, regex::NoExpand(replacement)) });
        out.push_str(&full[line.len()..]);
    }
    (out, count)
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
    blocking(move || {
        let (mut files, mut count, mut errors) = (0usize, 0usize, vec![]);
        let mut changed = vec![];
        let mut seen = std::collections::HashSet::new();
        for (i, p) in r.paths.iter().enumerate() {
            // Listed twice, "a" -> "aa" would be applied twice.
            if !seen.insert(p) {
                continue;
            }
            let Ok(path) = safe_path(p) else { errors.push(p.clone()); continue };
            let Some(meta) = std::fs::metadata(&path).ok().filter(|m| m.is_file()) else { errors.push(p.clone()); continue };
            if r.mtimes.get(i).is_some_and(|t| *t != 0 && *t != mtime(&meta)) {
                changed.push(p.clone());
                continue;
            }
            let Ok(bytes) = read_capped(&path, MAX_READ) else { errors.push(p.clone()); continue };
            let Some((text, enc)) = decode(&bytes) else { continue };
            let (out, n) = replace_lines(&text, &re, &r.replacement, r.regex);
            if n == 0 {
                continue;
            }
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
        Json(json!({ "files": files, "count": count, "errors": errors, "changed": changed })).into_response()
    })
    .await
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
    blocking(move || {
        if !root.is_dir() {
            return err(StatusCode::BAD_REQUEST, "folder not found");
        }
        let mut out = vec![];
        let mut total = 0usize;
        'outer: for e in walker(&root).flatten() {
            if !e.file_type().map(|t| t.is_file()).unwrap_or(false) || !reachable(e.path()) {
                continue;
            }
            // Asked of the file, as "/fs/replace" does: a folder's listing may lag behind. Before
            // reading, so a write in between counts as a change.
            let Ok(meta) = std::fs::metadata(e.path()) else { continue };
            if meta.len() > MAX_SEARCH_FILE {
                continue;
            }
            let at = mtime(&meta);
            let Ok(bytes) = read_capped(e.path(), MAX_SEARCH_FILE) else { continue };
            // Decoded like "/fs/read" and "/fs/replace" do: UTF-16 and Windows-1252 files are
            // found too, and a BOM does not count as a column.
            let Some((text, _)) = decode(&bytes) else { continue };
            let mut matches = vec![];
            for (i, line) in text.lines().enumerate() {
                if let Some(m) = re.find(line) {
                    let col = line[..m.start()].chars().count();
                    let len = line[m.start()..m.end()].chars().count();
                    let preview: String = line.chars().take(300).collect();
                    matches.push(json!({ "line": i + 1, "col": col + 1, "len": len, "text": preview }));
                    total += 1;
                    if total >= MAX_MATCHES {
                        out.push(json!({ "path": e.path().to_string_lossy(), "mtime": at, "matches": matches }));
                        break 'outer;
                    }
                }
            }
            if !matches.is_empty() {
                out.push(json!({ "path": e.path().to_string_lossy(), "mtime": at, "matches": matches }));
            }
        }
        // The scan stops at MAX_MATCHES: tell the UI the list is not complete.
        Json(json!({ "results": out, "total": total, "truncated": total >= MAX_MATCHES })).into_response()
    })
    .await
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
            r"C:\x\foo.",
            r"C:\x\foo ",
            r"C:\x\dir.\a.txt",
            r"C:\x\...\a.txt",
            r"C:\x\.. \a.txt",
        ] {
            assert!(windows_problem(bad).is_some(), "{bad}");
        }
    }

    #[test]
    fn windows_paths_allowed() {
        for ok in [r"C:\Users\me\project\main.rs", "D:/src/app/index.ts", r"C:\", r"C:\x\console.log", r"C:\x\..\y\a.txt", r"C:\x\.\a.txt", r"C:\x\..", r"C:\x\.gitignore", r"C:\x\a b\", r"C:\x\com10", r"C:\x\nulled.rs", r"C:\Users\me\Tài liệu\ghi chú.md"] {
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
        let req = |q: &str, to: &str, p: &str| ReplaceReq { mtimes: vec![], q: q.into(), replacement: to.into(), paths: vec![p.to_string()], regex: false, case: true, word: false };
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
        let req = ReplaceReq { mtimes: vec![], q: "café".into(), replacement: "cà phê sữa".into(), paths: vec![path.clone()], regex: false, case: true, word: false };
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
    fn replaces_line_by_line() {
        let re = |p: &str| build_regex(p, true, true, false).unwrap();
        assert_eq!(replace_lines("a\r\nb\n\nc", &re("^"), "> ", true), ("> a\r\n> b\n> \n> c".into(), 4));
        assert_eq!(replace_lines("a;\r\nb;\r\n", &re(";$"), "", true), ("a\r\nb\r\n".into(), 2));
        assert_eq!(replace_lines("a  \nb", &re(r"\s+"), "", true), ("a\nb".into(), 1), "lines are not joined");
        assert_eq!(replace_lines("x=1", &re(r"(\w)=(\d)"), "$2=$1", true), ("1=x".into(), 1));
        assert_eq!(replace_lines("x x", &re("x"), "$0$1", false), ("$0$1 $0$1".into(), 2), "literal");
        assert_eq!(replace_lines("", &re("x"), "y", true), (String::new(), 0));
    }

    /// What the user saw in the search is what "/fs/replace" changes, byte for byte.
    #[tokio::test]
    async fn regex_replace_changes_what_search_showed() {
        let dir = temp_dir("replace-lines");
        let f = dir.join("a.txt");
        let path = f.to_string_lossy().into_owned();
        let body = |res: Response| async move {
            assert!(res.status().is_success());
            serde_json::from_slice::<serde_json::Value>(&axum::body::to_bytes(res.into_body(), usize::MAX).await.unwrap()).unwrap()
        };
        // At most one match on a line, so the search total (lines) is also the number of matches.
        for (q, to, before, after, lines) in [
            ("^foo", "X", "foo 1\nfoo 2\r\n foo\nfoo", "X 1\nX 2\r\n foo\nX", vec![1, 2, 4]),
            ("foo$", "X", "a foo\r\nfoo b\r\nfoo\r\n", "a X\r\nfoo b\r\nX\r\n", vec![1, 3]),
            (r"foo\s*", "X", "foo  \r\n\r\n  bar\nfoo\n\nbaz", "X\r\n\r\n  bar\nX\n\nbaz", vec![1, 4]),
            (r"foo\nbar", "X", "foo\nbar\n", "foo\nbar\n", vec![]),
        ] {
            std::fs::write(&f, before).unwrap();
            let found = body(search(Query(SearchQ { root: dir.to_string_lossy().into_owned(), q: q.into(), regex: true, case: true, word: false })).await).await;
            let shown: Vec<u64> = found["results"].as_array().unwrap().iter().flat_map(|r| r["matches"].as_array().unwrap()).map(|m| m["line"].as_u64().unwrap()).collect();
            assert_eq!(shown, lines, "{q}");
            let done = body(replace(Json(ReplaceReq { mtimes: vec![], q: q.into(), replacement: to.into(), paths: vec![path.clone()], regex: true, case: true, word: false })).await).await;
            assert_eq!(done["count"], found["total"], "{q}");
            assert_eq!(std::fs::read_to_string(&f).unwrap(), after, "{q}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn search_reads_other_encodings_and_replace_takes_a_file_once() {
        let dir = temp_dir("search-enc");
        std::fs::write(dir.join("a.txt"), encode("tên: chào", "utf-16le")).unwrap();
        std::fs::write(dir.join("b.txt"), encode("chào", "utf-8-bom")).unwrap();
        let res = search(Query(SearchQ { root: dir.to_string_lossy().into_owned(), q: "chào".into(), regex: false, case: true, word: false })).await;
        let v: serde_json::Value = serde_json::from_slice(&axum::body::to_bytes(res.into_body(), usize::MAX).await.unwrap()).unwrap();
        let mut cols: Vec<_> = v["results"].as_array().unwrap().iter().map(|f| f["matches"][0]["col"].as_u64().unwrap()).collect();
        cols.sort();
        assert_eq!(cols, [1, 6]);
        let b = dir.join("b.txt").to_string_lossy().into_owned();
        let req = ReplaceReq { mtimes: vec![], q: "chào".into(), replacement: "chào chào".into(), paths: vec![b.clone(), b], regex: false, case: true, word: false };
        assert!(replace(Json(req)).await.status().is_success());
        assert_eq!(std::fs::read(dir.join("b.txt")).unwrap(), encode("chào chào", "utf-8-bom"));
        let _ = std::fs::remove_dir_all(&dir);
        let res = search(Query(SearchQ { root: dir.to_string_lossy().into_owned(), q: "x".into(), regex: false, case: true, word: false })).await;
        assert_eq!(res.status(), StatusCode::BAD_REQUEST, "a missing folder is not 'no results'");
    }

    #[tokio::test]
    async fn replace_leaves_a_file_written_after_the_search() {
        let dir = temp_dir("replace-changed");
        let (a, b) = (dir.join("a.txt"), dir.join("b.txt"));
        std::fs::write(&a, "old").unwrap();
        std::fs::write(&b, "old").unwrap();
        let body = |r: Response| async { serde_json::from_slice::<serde_json::Value>(&axum::body::to_bytes(r.into_body(), usize::MAX).await.unwrap()).unwrap() };
        let v = body(search(Query(SearchQ { root: dir.to_string_lossy().into_owned(), q: "old".into(), regex: false, case: true, word: false })).await).await;
        let found: Vec<(String, u64)> = v["results"].as_array().unwrap().iter().map(|f| (f["path"].as_str().unwrap().into(), f["mtime"].as_u64().unwrap())).collect();
        assert_eq!(found.len(), 2);
        // Another program writes b while the preview is open.
        let file = std::fs::File::options().write(true).open(&b).unwrap();
        file.set_modified(std::time::SystemTime::now() + std::time::Duration::from_secs(5)).unwrap();
        drop(file);
        let (paths, mtimes): (Vec<_>, Vec<_>) = found.into_iter().unzip();
        let v = body(replace(Json(ReplaceReq { q: "old".into(), replacement: "new".into(), paths, mtimes, regex: false, case: true, word: false })).await).await;
        assert_eq!((v["files"].as_u64(), v["errors"].as_array().unwrap().len(), v["changed"].as_array().unwrap().len()), (Some(1), 0, 1));
        assert_eq!((std::fs::read_to_string(&a).unwrap(), std::fs::read_to_string(&b).unwrap()), ("new".into(), "old".into()));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn home_is_protected_under_any_name() {
        let Some(h) = dirs::home_dir() else { return };
        if let Some(up) = h.parent() {
            assert!(is_protected(up), "deleting its parent would delete home");
        }
        assert!(!is_protected_on_disk(&h.join("devsuite-no-such-folder")));
        if cfg!(windows) && h.is_dir() {
            assert!(is_protected_on_disk(Path::new(&format!("{}.", h.display()))));
            assert!(is_protected(Path::new(&h.to_string_lossy().to_uppercase())));
        }
        let (a, b) = if cfg!(windows) { (r"C:\Users\me", r"C:\Users\me2") } else { ("/home/me", "/home/me2") };
        assert!(!contains_path(Path::new(a), Path::new(b)), "whole names are compared");
    }

    #[test]
    fn broken_utf8_with_bom_survives_a_save() {
        let bad = [0xEF, 0xBB, 0xBF, b'a', 0xFF, 0x81, b'b'];
        let (text, enc) = decode_for_edit(&bad).unwrap();
        assert_eq!(encode_for_write(&text, enc), (bad.to_vec(), "windows-1252"));
        assert_eq!(decode_for_edit(&encode("ơ", "utf-8-bom")), Some(("ơ".to_string(), "utf-8-bom")));
    }

    #[test]
    fn broken_utf16_is_not_editable() {
        // A lone surrogate and an odd last byte; then each alone, in both byte orders.
        assert_eq!(decode_for_edit(&[0xFF, 0xFE, 0x41, 0x00, 0x00, 0xD8, 0x42, 0x00, 0x7A]), None);
        assert_eq!(decode_for_edit(&[0xFF, 0xFE, 0x00, 0xD8, 0x42, 0x00]), None);
        assert_eq!(decode_for_edit(&[0xFE, 0xFF, 0x00, 0x41, 0x7A]), None);
        // Whole files stay editable, a U+FFFD of their own and a surrogate pair included.
        for enc in ["utf-16le", "utf-16be"] {
            for text in ["", "xin chào\r\n", "a\u{FFFD}b", "😀"] {
                assert_eq!(decode_for_edit(&encode(text, enc)), Some((text.to_string(), enc)));
            }
        }
    }

    /// "foo." next to "foo": Windows would open "foo" for both.
    #[cfg(windows)]
    #[tokio::test]
    async fn a_name_ending_in_a_dot_never_reaches_its_neighbour() {
        let dir = temp_dir("dot-name");
        let foo = dir.join("foo");
        // Only a verbatim path can name it.
        let dotted = PathBuf::from(format!(r"\\?\{}\foo.", dir.display()));
        std::fs::write(&foo, "a").unwrap();
        std::fs::write(&dotted, "a").unwrap();
        assert_eq!(others(&dir, &["foo"]), ["foo."], "two files");
        let body = |res: Response| async move {
            assert!(res.status().is_success());
            serde_json::from_slice::<serde_json::Value>(&axum::body::to_bytes(res.into_body(), usize::MAX).await.unwrap()).unwrap()
        };
        let root = dir.to_string_lossy().into_owned();
        let listed = body(files(Query(FilesQ { root: root.clone(), limit: None })).await).await;
        assert_eq!(listed["files"], json!(["foo"]));
        let found = body(search(Query(SearchQ { root, q: "a".into(), regex: false, case: true, word: false })).await).await;
        assert_eq!(found["total"], 1);
        let path = foo.to_string_lossy().into_owned();
        let bad = format!("{path}.");
        let done = body(replace(Json(ReplaceReq { mtimes: vec![], q: "a".into(), replacement: "aa".into(), paths: vec![path, bad.clone()], regex: false, case: true, word: false })).await).await;
        assert_eq!((&done["files"], &done["errors"]), (&json!(1), &json!([bad.clone()])));
        assert_eq!(std::fs::read(&foo).unwrap(), b"aa", "changed once");
        assert_eq!(delete(Json(PathQ { path: bad })).await.status(), StatusCode::BAD_REQUEST);
        assert!(foo.is_file());
        assert_eq!(std::fs::read(&dotted).unwrap(), b"a");
        let _ = std::fs::remove_file(&dotted);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn base64_is_checked() {
        for ok in ["", "aGk=", "aGk", "aG\r\nk=\n", "-_-_"] {
            assert!(is_base64(ok), "{ok}");
        }
        for bad in ["data:image/png;base64,aGk=", "a", "aG=k", "aGk*"] {
            assert!(!is_base64(bad), "{bad}");
        }
    }

    #[test]
    fn raw_csp_sandboxes_scripts() {
        assert!(RAW_CSP.contains("sandbox"));
        assert!(RAW_CSP.contains("default-src 'none'"));
    }
}
