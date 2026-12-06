//! File system API used by Code (VS Code-like editor) and Notepad.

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
    path::{Path, PathBuf},
    time::UNIX_EPOCH,
};

const MAX_READ: u64 = 50 * 1024 * 1024;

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

#[derive(Deserialize)]
struct PathQ {
    path: String,
}

fn mtime(m: &std::fs::Metadata) -> u64 {
    m.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map(|d| d.as_millis() as u64).unwrap_or(0)
}

async fn roots() -> Json<serde_json::Value> {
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
    Json(json!({ "home": dirs::home_dir(), "drives": drives, "sep": std::path::MAIN_SEPARATOR.to_string() }))
}

async fn list(Query(q): Query<PathQ>) -> Response {
    let rd = match std::fs::read_dir(&q.path) {
        Ok(r) => r,
        Err(e) => return err(StatusCode::BAD_REQUEST, e),
    };
    let mut out = vec![];
    for e in rd.flatten() {
        let Ok(ft) = e.file_type() else { continue };
        let meta = e.metadata().ok();
        let dir = ft.is_dir() || (ft.is_symlink() && e.path().is_dir());
        out.push(json!({
            "name": e.file_name().to_string_lossy(),
            "path": e.path(),
            "dir": dir,
            "size": meta.as_ref().map(|m| m.len()).unwrap_or(0),
            "mtime": meta.as_ref().map(mtime).unwrap_or(0),
        }));
    }
    out.sort_by(|a, b| {
        let (ad, bd) = (a["dir"].as_bool().unwrap(), b["dir"].as_bool().unwrap());
        bd.cmp(&ad).then_with(|| {
            a["name"].as_str().unwrap().to_lowercase().cmp(&b["name"].as_str().unwrap().to_lowercase())
        })
    });
    Json(json!({ "path": q.path, "entries": out })).into_response()
}

async fn stat(Query(q): Query<PathQ>) -> Response {
    match std::fs::metadata(&q.path) {
        Ok(m) => Json(json!({ "exists": true, "dir": m.is_dir(), "size": m.len(), "mtime": mtime(&m) })).into_response(),
        Err(_) => Json(json!({ "exists": false })).into_response(),
    }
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

async fn read(Query(q): Query<PathQ>) -> Response {
    let meta = match std::fs::metadata(&q.path) {
        Ok(m) => m,
        Err(e) => return err(StatusCode::NOT_FOUND, e),
    };
    if meta.len() > MAX_READ {
        return err(StatusCode::PAYLOAD_TOO_LARGE, format!("file is larger than {} MB", MAX_READ / 1024 / 1024));
    }
    let bytes = match std::fs::read(&q.path) {
        Ok(b) => b,
        Err(e) => return err(StatusCode::BAD_REQUEST, e),
    };
    let Some((content, encoding)) = decode(&bytes) else {
        return Json(json!({ "binary": true, "size": meta.len() })).into_response();
    };
    let eol = if content.contains("\r\n") { "CRLF" } else { "LF" };
    Json(json!({ "content": content, "encoding": encoding, "eol": eol, "size": meta.len(), "mtime": mtime(&meta) }))
        .into_response()
}

#[derive(Deserialize)]
struct WriteReq {
    path: String,
    content: String,
    #[serde(default)]
    encoding: Option<String>,
}

async fn write(Json(r): Json<WriteReq>) -> Response {
    let bytes = encode(&r.content, r.encoding.as_deref().unwrap_or("utf-8"));
    if let Some(parent) = Path::new(&r.path).parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    match std::fs::write(&r.path, bytes) {
        Ok(()) => {
            let m = std::fs::metadata(&r.path).ok();
            Json(json!({ "ok": true, "mtime": m.as_ref().map(mtime) })).into_response()
        }
        Err(e) => err(StatusCode::BAD_REQUEST, e),
    }
}

#[derive(Deserialize)]
struct CreateReq {
    path: String,
    #[serde(default)]
    dir: bool,
}

async fn create(Json(r): Json<CreateReq>) -> Response {
    let p = Path::new(&r.path);
    if p.exists() {
        return err(StatusCode::CONFLICT, "already exists");
    }
    let res = if r.dir {
        std::fs::create_dir_all(p)
    } else {
        p.parent().map(std::fs::create_dir_all).transpose().and_then(|_| std::fs::write(p, b""))
    };
    match res {
        Ok(()) => Json(json!({ "ok": true })).into_response(),
        Err(e) => err(StatusCode::BAD_REQUEST, e),
    }
}

#[derive(Deserialize)]
struct RenameReq {
    from: String,
    to: String,
}

async fn rename(Json(r): Json<RenameReq>) -> Response {
    if Path::new(&r.to).exists() {
        return err(StatusCode::CONFLICT, "target already exists");
    }
    match std::fs::rename(&r.from, &r.to) {
        Ok(()) => Json(json!({ "ok": true })).into_response(),
        Err(e) => err(StatusCode::BAD_REQUEST, e),
    }
}

async fn delete(Json(r): Json<PathQ>) -> Response {
    let p = Path::new(&r.path);
    let res = if p.is_dir() { std::fs::remove_dir_all(p) } else { std::fs::remove_file(p) };
    match res {
        Ok(()) => Json(json!({ "ok": true })).into_response(),
        Err(e) => err(StatusCode::BAD_REQUEST, e),
    }
}

fn walker(root: &Path) -> ignore::Walk {
    ignore::WalkBuilder::new(root)
        .hidden(false)
        .git_ignore(true)
        .git_global(false)
        .require_git(false)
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
    let limit = q.limit.unwrap_or(30000);
    let root = PathBuf::from(&q.root);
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
async fn raw(Query(q): Query<PathQ>) -> Response {
    match std::fs::metadata(&q.path) {
        Ok(m) if m.len() > MAX_READ => return err(StatusCode::PAYLOAD_TOO_LARGE, "file too large"),
        Err(e) => return err(StatusCode::NOT_FOUND, e),
        _ => {}
    }
    match std::fs::read(&q.path) {
        Ok(b) => {
            let mime = mime_guess::from_path(&q.path).first_or_octet_stream();
            ([(axum::http::header::CONTENT_TYPE, mime.as_ref().to_string())], b).into_response()
        }
        Err(e) => err(StatusCode::BAD_REQUEST, e),
    }
}

fn build_regex(q: &str, regex: bool, case: bool, word: bool) -> Result<regex::Regex, regex::Error> {
    let mut pat = if regex { q.to_string() } else { regex::escape(q) };
    if word {
        pat = format!(r"\b{pat}\b");
    }
    regex::RegexBuilder::new(&pat).case_insensitive(!case).build()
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
    let re = match build_regex(&r.q, r.regex, r.case, r.word) {
        Ok(re) => re,
        Err(e) => return err(StatusCode::BAD_REQUEST, e),
    };
    let res = tokio::task::spawn_blocking(move || {
        let (mut files, mut count, mut errors) = (0usize, 0usize, vec![]);
        for p in &r.paths {
            let Ok(bytes) = std::fs::read(p) else { errors.push(p.clone()); continue };
            let Some((text, enc)) = decode(&bytes) else { continue };
            let n = re.find_iter(&text).count();
            if n == 0 {
                continue;
            }
            // Literal replacement unless regex mode (where $1 group references are allowed).
            let out = if r.regex { re.replace_all(&text, r.replacement.as_str()) } else { re.replace_all(&text, regex::NoExpand(&r.replacement)) };
            if std::fs::write(p, encode(&out, enc)).is_ok() {
                files += 1;
                count += n;
            } else {
                errors.push(p.clone());
            }
        }
        json!({ "files": files, "count": count, "errors": errors })
    })
    .await
    .unwrap_or_else(|e| json!({ "error": e.to_string() }));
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
    let re = match build_regex(&q.q, q.regex, q.case, q.word) {
        Ok(r) => r,
        Err(e) => return err(StatusCode::BAD_REQUEST, e),
    };
    let root = PathBuf::from(&q.root);
    let res = tokio::task::spawn_blocking(move || {
        let mut out = vec![];
        let mut total = 0usize;
        'outer: for e in walker(&root).flatten() {
            if !e.file_type().map(|t| t.is_file()).unwrap_or(false) {
                continue;
            }
            if e.metadata().map(|m| m.len() > 4 * 1024 * 1024).unwrap_or(true) {
                continue;
            }
            let Ok(bytes) = std::fs::read(e.path()) else { continue };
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
                    if total >= 5000 {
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
    Json(json!({ "results": res.0, "total": res.1 })).into_response()
}
