//! Database extras, as in DataGrip / TablePlus / Navicat:
//! - connection environments (dev / staging / prod) with colours and a confirmation before a
//!   statement that changes data runs on prod;
//! - statements of a script (run the one at the cursor), risky ones (UPDATE / DELETE without
//!   WHERE, DROP, TRUNCATE) and where an engine error points;
//! - copying grid cells as TSV / CSV / JSON / INSERT / Markdown, and sorting rows in the grid;
//! - a SQL formatter and keyword / table / column completion in the query editor;
//! - EXPLAIN plans drawn as a tree (MySQL, PostgreSQL, SQLite);
//! - ER diagrams as Mermaid `erDiagram` text, from Strata's `/er` model;
//! - schema comparison of two databases, with the SQL to add what is missing;
//! - reading CSV / TSV / JSON / Excel files for import.

use crate::theme::Palette;
use eframe::egui::{self, Color32, RichText};
use serde_json::Value;
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

// ---------- environments ----------

pub const ENVS: [(&str, &str); 4] = [("", "Không"), ("dev", "Dev"), ("staging", "Staging"), ("prod", "Production")];

fn env_path() -> std::path::PathBuf {
    devsuite_server::default_data_dir().join("native-db-env.json")
}

/// A JSON settings file read at start, and what went wrong reading it. While `error` is set the
/// file is never written: a broken or unreadable file is kept as it is (and copied aside), so the
/// data in it can still be recovered.
pub(crate) struct Guarded<T> {
    pub data: T,
    pub error: Option<String>,
}

/// Copies a broken file to `<name>.bad-<ms>` next to it; returns the copy's path.
fn keep_aside(path: &std::path::Path) -> Result<std::path::PathBuf, String> {
    let ms = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0);
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let bak = path.with_file_name(format!("{name}.bad-{ms}"));
    std::fs::copy(path, &bak).map_err(|e| e.to_string())?;
    Ok(bak)
}

/// Reads a JSON file. Missing or blank: the default, no error. Unreadable (locked, no access) or
/// not parsing: the default and an error, and (when `aside`) a parse failure is copied to
/// `<name>.bad-<ms>` first.
pub(crate) fn load_guarded<T: serde::de::DeserializeOwned + Default>(path: &std::path::Path, aside: bool) -> Guarded<T> {
    use crate::i18n::tf;
    let text = match std::fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Guarded { data: T::default(), error: None },
        Err(e) => return Guarded { data: T::default(), error: Some(tf(format!("Không đọc được {}: {e}", path.display()))) },
    };
    if text.trim().is_empty() {
        return Guarded { data: T::default(), error: None };
    }
    match serde_json::from_str(&text) {
        Ok(data) => Guarded { data, error: None },
        Err(e) => {
            let what = tf(format!("File {} bị hỏng ({e})", path.display()));
            let error = if !aside {
                what
            } else {
                match keep_aside(path) {
                    Ok(b) => tf(format!("{what}. Bản gốc được giữ ở {}", b.display())),
                    Err(e) => tf(format!("{what}. Không tạo được bản sao: {e}")),
                }
            };
            Guarded { data: T::default(), error: Some(error) }
        }
    }
}

fn envs() -> &'static Mutex<Guarded<HashMap<String, String>>> {
    static E: OnceLock<Mutex<Guarded<HashMap<String, String>>>> = OnceLock::new();
    E.get_or_init(|| {
        // Tests never read the user's file.
        let g = if cfg!(test) { Guarded { data: HashMap::new(), error: None } } else { load_guarded(&env_path(), can_write()) };
        Mutex::new(g)
    })
}

/// What went wrong reading `native-db-env.json`. While set, every connection needs a confirmation
/// before a write (`needs_confirm`) and environments cannot be changed.
pub fn env_error() -> Option<String> {
    envs().lock().unwrap_or_else(|e| e.into_inner()).error.clone()
}

/// The environment shown for a connection: the saved one, or the test switch
/// DEVSUITE_NATIVE_DB_ENV=<env> (screenshots), which never relabels a production connection
/// (nor any connection while the environment file is unreadable) as something else.
fn effective_env(saved: &str, switch: Option<&str>, broken: bool) -> String {
    match switch {
        Some(e) if saved != "prod" && !broken => e.to_string(),
        _ => saved.to_string(),
    }
}

/// "", "dev", "staging" or "prod".
pub fn env_of(conn: &str) -> String {
    let g = envs().lock().unwrap_or_else(|e| e.into_inner());
    let saved = g.data.get(conn).map(String::as_str).unwrap_or("");
    let switch = std::env::var("DEVSUITE_NATIVE_DB_ENV").ok();
    effective_env(saved, switch.as_deref(), g.error.is_some())
}

/// A write on this connection must be confirmed first: it is production, or the environment file
/// could not be read (so whether it is production is unknown).
pub fn needs_confirm(conn: &str) -> bool {
    env_error().is_some() || env_of(conn) == "prod"
}

/// Sets a connection's environment and writes `native-db-env.json`. Refused while that file is
/// unreadable, so the tags in it are never overwritten.
pub fn set_env(conn: &str, env: &str) -> Result<(), String> {
    let mut g = envs().lock().unwrap_or_else(|e| e.into_inner());
    if let Some(e) = &g.error {
        return Err(crate::i18n::tf(format!("Không đổi được môi trường: {e}")));
    }
    let mut m = g.data.clone();
    if env.is_empty() {
        m.remove(conn);
    } else {
        m.insert(conn.to_string(), env.to_string());
    }
    // Atomic: a crash mid-write must not lose which connections are production.
    if can_write() && !cfg!(test) {
        let t = serde_json::to_string_pretty(&m).map_err(|e| e.to_string())?;
        crate::theme::write_atomic(&env_path(), &t)?;
    }
    g.data = m;
    Ok(())
}

pub fn env_color(env: &str) -> Option<Color32> {
    match env {
        "dev" => Some(Color32::from_rgb(0x2d, 0xa4, 0x4e)),
        "staging" => Some(Color32::from_rgb(0xd2, 0x99, 0x22)),
        "prod" => Some(Color32::from_rgb(0xcf, 0x22, 0x2e)),
        _ => None,
    }
}

pub fn env_short(env: &str) -> &'static str {
    match env {
        "dev" => "DEV",
        "staging" => "STG",
        "prod" => "PROD",
        _ => "",
    }
}

/// A small coloured pill with the environment name, painted at `pos` (right-aligned).
pub fn env_pill(painter: &egui::Painter, right_center: egui::Pos2, env: &str) -> Option<egui::Rect> {
    let c = env_color(env)?;
    let font = egui::FontId::new(9.5, crate::theme::bold());
    let g = painter.layout_no_wrap(env_short(env).to_string(), font, Color32::WHITE);
    let r = egui::Rect::from_min_size(right_center - egui::vec2(g.size().x + 10.0, 7.5), egui::vec2(g.size().x + 10.0, 15.0));
    painter.rect_filled(r, 7.5, c);
    painter.galley(r.center() - g.size() / 2.0, g, Color32::WHITE);
    Some(r)
}

/// MySQL / MariaDB read a backslash in a quoted string as an escape; PostgreSQL (standard strings),
/// SQLite and the rest do not.
fn bs_escapes(engine: &str) -> bool {
    matches!(engine, "mysql" | "mariadb")
}

/// A MySQL `#` comment starts here. Only MySQL / MariaDB have them; elsewhere `#` is an operator
/// (PostgreSQL's `#` xor, `#>` / `#>>` / `#-` JSON operators), so text after it is still read.
fn hash_comment(c: &[char], i: usize, engine: &str) -> bool {
    bs_escapes(engine) && c[i] == '#'
}

/// A `--` comment starts here. MySQL / MariaDB need a space or control character after the
/// dashes: there `1--1` is 1 - -1, and a `;` after it still ends the statement (so a DROP after
/// it is seen).
fn dash_comment(c: &[char], i: usize, engine: &str) -> bool {
    c[i] == '-' && c.get(i + 1) == Some(&'-') && (!bs_escapes(engine) || c.get(i + 2).is_none_or(|x| x.is_whitespace() || x.is_control()))
}

/// Where a `--` or `#` comment ends: at the end of the line, which for PostgreSQL is a lone
/// carriage return too (the statement after it runs there, so it must be seen).
fn line_end(ch: char, engine: &str) -> bool {
    ch == '\n' || ch == '\r' && engine.starts_with("postgres")
}

/// The end (exclusive) of the `/* … */` comment at `c[i]`; `None` when it is never closed. In
/// PostgreSQL and SQL Server comments nest; in MySQL and SQLite the first `*/` ends it.
fn comment_end(c: &[char], i: usize, engine: &str) -> Option<usize> {
    let nests = engine.starts_with("postgres") || matches!(engine, "mssql" | "sqlserver");
    let (mut depth, mut j) = (1, i + 2);
    while j + 1 < c.len() {
        if c[j] == '*' && c[j + 1] == '/' {
            depth -= 1;
            j += 2;
            if depth == 0 {
                return Some(j);
            }
        } else if nests && c[j] == '/' && c[j + 1] == '*' {
            depth += 1;
            j += 2;
        } else {
            j += 1;
        }
    }
    None
}

/// A quoted text or name starts at `c[i]`: also `[a'b]` where the engine has such names, or the
/// quote in it would hide the statements after it.
fn quote_start(c: &[char], i: usize, engine: &str) -> bool {
    matches!(c[i], '\'' | '"' | '`') || c[i] == '[' && matches!(engine, "sqlite" | "mssql" | "sqlserver")
}

/// The quote at `c[i]` opens a PostgreSQL `E'…'` string (only PostgreSQL has them: elsewhere
/// reading `e'a\'` as one string would hide the statements after it).
fn e_string(c: &[char], i: usize, engine: &str) -> bool {
    engine.starts_with("postgres") && c[i] == '\'' && i > 0 && matches!(c[i - 1], 'e' | 'E') && (i < 2 || !(c[i - 2].is_alphanumeric() || c[i - 2] == '_'))
}

/// PostgreSQL joins `'a'` and a `'b'` on a later line into one string, and the escapes of an
/// `E'…'` go on in it: where that text starts, when the string closed before `c[i]` goes on.
fn e_goes_on(c: &[char], mut i: usize) -> Option<usize> {
    let mut line = false;
    while i < c.len() {
        if c[i] == '-' && c.get(i + 1) == Some(&'-') {
            while i < c.len() && !line_end(c[i], "postgres") {
                i += 1;
            }
        } else if c[i].is_whitespace() {
            line |= matches!(c[i], '\n' | '\r');
            i += 1;
        } else {
            return (line && c[i] == '\'').then_some(i + 1);
        }
    }
    None
}

/// The end (exclusive) of the quoted text starting at `c[i]` (a quote); `None` when it is never
/// closed. Backslash escapes: MySQL, and PostgreSQL `E'…'` strings.
fn quote_end(c: &[char], i: usize, engine: &str) -> Option<usize> {
    if c[i] == '[' {
        // SQLite ends the name at the first `]`; SQL Server reads `]]` as one inside it.
        let mut j = i + 1;
        while j < c.len() {
            if c[j] != ']' {
                j += 1;
            } else if engine != "sqlite" && c.get(j + 1) == Some(&']') {
                j += 2;
            } else {
                return Some(j + 1);
            }
        }
        return None;
    }
    let q = c[i];
    let e_str = e_string(c, i, engine);
    let bs = q != '`' && (bs_escapes(engine) || e_str);
    let mut j = i + 1;
    while j < c.len() {
        if bs && c[j] == '\\' {
            j += 2;
        } else if c[j] == q {
            // An E-string goes on after `''`: read as a new string, a `\'` in it would close it.
            // (Elsewhere the two halves read the same way, so stopping here is right too.)
            match e_str.then(|| if c.get(j + 1) == Some(&q) { Some(j + 2) } else { e_goes_on(c, j + 1) }).flatten() {
                Some(k) => j = k,
                None => return Some(j + 1),
            }
        } else {
            j += 1;
        }
    }
    None
}

/// The SQL without comments and string contents (for keyword checks), and whether it cannot be read
/// for sure: a quote or a comment is left open (then the rest counts as part of it), comments nest
/// and the engine is not known, or a quote or `--` in a MySQL `/*! … */` goes on past its `*/` (an
/// older server skips the whole comment, and runs what is after it).
fn strip_open(sql: &str, engine: &str) -> (String, bool) {
    let mut out = String::new();
    let c: Vec<char> = sql.chars().collect();
    let mut i = 0;
    let mut open = false;
    // Inside a MySQL executable comment `/*! … */`.
    let mut exec = false;
    // `c[a..b]` holds a `*/`.
    let past = |a: usize, b: usize| c[a..b.min(c.len())].windows(2).any(|w| w == ['*', '/']);
    while i < c.len() {
        if dash_comment(&c, i, engine) || hash_comment(&c, i, engine) {
            let st = i;
            while i < c.len() && !line_end(c[i], engine) {
                i += 1;
            }
            open |= exec && past(st, i);
        } else if exec && c[i] == '*' && c.get(i + 1) == Some(&'/') {
            // The end of a MySQL `/*! … */`.
            exec = false;
            out.push(' ');
            i += 2;
        } else if bs_escapes(engine) && c[i] == '/' && c.get(i + 1) == Some(&'*') && (c.get(i + 2) == Some(&'!') || c.get(i + 2) == Some(&'M') && c.get(i + 3) == Some(&'!')) {
            // MySQL runs the text of `/*!50001 DROP TABLE t */`, MariaDB also that of
            // `/*M!100100 … */`: it is read as code.
            i += if c[i + 2] == 'M' { 4 } else { 3 };
            while i < c.len() && c[i].is_ascii_digit() {
                i += 1;
            }
            exec = true;
            out.push(' ');
        } else if c[i] == '/' && c.get(i + 1) == Some(&'*') {
            let e = comment_end(&c, i, engine);
            open |= e.is_none() || engine.is_empty() && e != comment_end(&c, i, "postgres");
            i = e.unwrap_or(c.len());
            // It parts words: `DROP/**/TABLE`.
            out.push(' ');
        } else if quote_start(&c, i, engine) {
            match quote_end(&c, i, engine) {
                Some(e) => {
                    open |= exec && past(i, e);
                    i = e;
                }
                None => {
                    open = true;
                    i = c.len();
                }
            }
            out.push_str(" x ");
        } else if c[i] == '$' && engine.starts_with("postgres") && (i == 0 || !(c[i - 1].is_alphanumeric() || c[i - 1] == '_')) && dollar_end(&c, i).is_some() {
            // A PostgreSQL `$$ … $$` string: its text (`$$it's$$`) is no code; never closed, the
            // rest counts as a string.
            let tag_len = c[i + 1..].iter().position(|x| *x == '$').map_or(1, |k| k + 2);
            let e = dollar_end(&c, i).unwrap_or(c.len());
            let closed = e >= i + 2 * tag_len && c[e - tag_len..e] == c[i..i + tag_len];
            open |= !closed;
            i = e;
            out.push_str(" x ");
        } else {
            out.push(c[i]);
            i += 1;
        }
    }
    (out, open || exec)
}

fn strip(sql: &str, engine: &str) -> String {
    strip_open(sql, engine).0
}

/// The statement changes data or schema (INSERT, UPDATE, DELETE, DROP, ALTER…), or may: a
/// procedure call (CALL, EXEC), a PostgreSQL DO block, COPY, SELECT … INTO, EXPLAIN ANALYZE of a
/// write (which runs it). A quote left open counts as a write: what follows it cannot be read
/// safely.
pub fn is_write(sql: &str, engine: &str) -> bool {
    // Redis runs a command per line and MongoDB shell calls: read with their own rules, any
    // command not known to only read counts as a write.
    if engine == "redis" {
        return range_texts(sql, &redis_ranges(sql)).iter().any(|l| redis_write(l));
    }
    if is_mongo(engine) {
        return range_texts(sql, &mongo_ranges(sql)).iter().any(|s| mongo_write(s));
    }
    // The statements as they are sent (a routine body or a `DELIMITER //` script stays whole),
    // each also cut at every `;` of its code, so a `/*! …; DROP … */` part is judged too.
    let (_, open) = strip_open(sql, engine);
    let (ranges, open2) = split(sql, engine);
    let c: Vec<char> = sql.chars().collect();
    open || open2
        || ranges.iter().any(|&(a, b)| {
            let (text, unsure) = strip_open(&c[a..b].iter().collect::<String>(), engine);
            unsure || text.split(';').any(|st| {
                let words: Vec<String> = st.split(|c: char| !c.is_alphanumeric() && c != '_').filter(|w| !w.is_empty()).map(str::to_lowercase).collect();
                words_write(&words) || words.first().is_some_and(|w| w == "pragma") && pragma_write(st)
            })
        })
}

/// A SQLite PRAGMA (without strings and comments) may change something: `name = value`, `name(value)`
/// (the same thing written otherwise) unless the argument only says what to read, and the ones
/// that act by themselves.
fn pragma_write(st: &str) -> bool {
    const READ: [&str; 10] = ["table_info", "table_xinfo", "table_list", "index_list", "index_info", "index_xinfo", "foreign_key_list", "foreign_key_check", "integrity_check", "quick_check"];
    const ACT: [&str; 4] = ["optimize", "incremental_vacuum", "wal_checkpoint", "shrink_memory"];
    if st.contains('=') {
        return true;
    }
    let (head, arg) = st.split_once('(').map_or((st, false), |(h, _)| (h, true));
    // The last word: `PRAGMA main.table_info(t)`.
    let name = head.split(|c: char| !c.is_alphanumeric() && c != '_').rfind(|w| !w.is_empty()).unwrap_or("").to_lowercase();
    ACT.contains(&name.as_str()) || arg && !READ.contains(&name.as_str())
}

/// `is_write` for one statement, as lower-case words without strings and comments.
fn words_write(words: &[String]) -> bool {
    // `bulk`: SQL Server BULK INSERT; `shutdown`, `restore`, `install` / `uninstall` (MySQL plugins).
    // `stop`, `change`: MySQL replication; the last line SQL Server's.
    const W: [&str; 53] = [
        "insert", "update", "delete", "drop", "truncate", "alter", "create", "replace", "rename", "grant", "revoke", "merge", "upsert", "call", "exec", "execute", "do", "copy", "load", "import", "lock", "vacuum", "reindex", "cluster", "comment", "refresh", "attach", "detach", "optimize", "repair", "flush", "kill", "purge", "reassign", "discard", "bulk",
        "shutdown", "restore", "install", "uninstall", "stop", "change", "binlog", "clone", "security",
        "backup", "dbcc", "deny", "disable", "enable", "reconfigure", "writetext", "updatetext",
    ];
    let Some(first) = words.first().map(String::as_str) else { return false };
    const DML: [&str; 7] = ["select", "insert", "update", "delete", "replace", "merge", "with"];
    let second = words.get(1).map_or("", String::as_str);
    // MariaDB `ANALYZE [FORMAT=JSON] DELETE …` runs the statement; ANALYZE TABLE only counts.
    if matches!(first, "analyze" | "analyse") {
        return !matches!(second, "table" | "tables" | "local" | "no_write_to_binlog") && words.iter().position(|w| DML.contains(&w.as_str())).is_some_and(|i| words_write(&words[i..]));
    }
    // START TRANSACTION and a session's RESET change no data; replication and the logs do.
    if first == "start" {
        return matches!(second, "replica" | "slave" | "group_replication" | "all");
    }
    if first == "reset" {
        return matches!(second, "master" | "replica" | "slave" | "query" | "binary" | "persist");
    }
    // Blocks that hold statements (MariaDB BEGIN NOT ATOMIC, SQL Server IF / WHILE / DECLARE), and
    // MariaDB `SET STATEMENT … FOR DELETE …`.
    if (matches!(first, "begin" | "if" | "while" | "declare") || first == "set" && second == "statement") && words.iter().skip(1).any(|w| W.contains(&w.as_str())) {
        return true;
    }
    if matches!(first, "explain" | "describe" | "desc") {
        // Plain EXPLAIN only plans; with ANALYZE the statement runs. Judge the statement itself
        // (the first verb after the options); none found: held, to be safe.
        if !words.iter().any(|w| w == "analyze" || w == "analyse") {
            return false;
        }
        const VERBS: [&str; 10] = ["select", "with", "insert", "update", "delete", "merge", "create", "execute", "values", "table"];
        return match words.iter().skip(1).position(|w| VERBS.contains(&w.as_str())) {
            Some(i) => words_write(&words[i + 1..]),
            None => true,
        };
    }
    // SELECT … INTO makes a table (PostgreSQL, SQL Server) or writes a file (MySQL OUTFILE).
    if words.iter().any(|w| w == "into") {
        return true;
    }
    // MySQL SET GLOBAL / PERSIST changes the server for everyone, SET PASSWORD an account; a
    // plain SET only the session.
    // (`SET a = 1, GLOBAL b = 2` too.)
    if first == "set" && (matches!(second, "password" | "default") || words.iter().any(|w| matches!(w.as_str(), "global" | "persist" | "persist_only"))) {
        return true;
    }
    // PostgreSQL functions that act when selected: end sessions, move sequences, files.
    // (`load_extension`: SQLite, runs a library's code.)
    const ACTS: [&str; 29] = ["pg_terminate_backend", "pg_cancel_backend", "setval", "nextval", "pg_reload_conf", "lo_unlink", "lo_import", "lo_export", "pg_drop_replication_slot", "pg_switch_wal", "dblink_exec", "dblink", "lo_create", "lo_put", "lo_from_bytea", "pg_promote", "pg_rotate_logfile", "pg_create_restore_point", "pg_replication_slot_advance", "pg_logical_emit_message", "lo_truncate", "lowrite", "pg_create_physical_replication_slot", "pg_create_logical_replication_slot", "pg_logical_slot_get_changes", "pg_stat_reset", "pg_stat_statements_reset", "load_extension", "writefile"];
    if words.iter().any(|w| ACTS.contains(&w.as_str())) {
        return true;
    }
    // WITH … (DELETE|UPDATE|INSERT|MERGE) counts too.
    W.contains(&first) || (first == "with" && words.iter().any(|w| matches!(w.as_str(), "delete" | "update" | "insert" | "merge")))
}

// ---------- MongoDB shell and Redis commands ----------

fn is_mongo(engine: &str) -> bool {
    matches!(engine, "mongodb" | "mongo")
}

/// Reason of a Mongo deleteMany / remove that matches every document (Vietnamese, for `i18n::t`).
const MONGO_DELETE_ALL: &str = "deleteMany / remove với bộ lọc rỗng: xoá mọi document";
/// Reason of a Mongo updateMany that matches every document.
const MONGO_UPDATE_ALL: &str = "updateMany với bộ lọc rỗng: sửa mọi document";
/// Reason of a command that stops the server (SQL SHUTDOWN, Redis SHUTDOWN, Mongo shutdownServer).
const SHUTDOWN: &str = "SHUTDOWN dừng máy chủ";

/// The texts of char ranges of `s`.
fn range_texts(s: &str, ranges: &[(usize, usize)]) -> Vec<String> {
    let c: Vec<char> = s.chars().collect();
    ranges.iter().map(|&(a, b)| c[a.min(c.len())..b.min(c.len())].iter().collect()).collect()
}

/// `[a, b)` without surrounding whitespace; `None` when blank.
fn ws_trim(c: &[char], mut a: usize, mut b: usize) -> Option<(usize, usize)> {
    while a < b && c[a].is_whitespace() {
        a += 1;
    }
    while b > a && c[b - 1].is_whitespace() {
        b -= 1;
    }
    (a < b).then_some((a, b))
}

/// The end (exclusive) of a JavaScript string starting at `c[i]` (a quote), a backslash escaping
/// the next character; never closed: the end.
fn js_quote_end(c: &[char], i: usize) -> usize {
    let mut j = i + 1;
    while j < c.len() {
        if c[j] == '\\' {
            j += 2;
        } else if c[j] == c[i] {
            return j + 1;
        } else {
            j += 1;
        }
    }
    c.len()
}

/// The `)` closing the bracket at `c[open]`, skipping strings and nested brackets; the end when
/// it is never closed.
fn js_close(c: &[char], open: usize) -> usize {
    let mut depth = 0i32;
    let mut j = open;
    while j < c.len() {
        match c[j] {
            '"' | '\'' => {
                j = js_quote_end(c, j);
                continue;
            }
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' => {
                depth -= 1;
                if depth == 0 {
                    return j;
                }
            }
            _ => {}
        }
        j += 1;
    }
    c.len()
}

/// Char ranges of the statements of a MongoDB shell script, split the way Strata runs them: on
/// `;` or a line break outside strings and brackets; a part starting with `.` continues the call
/// before it (`db.t.find()` then `.limit(5)` on the next line); `//` lines are skipped.
fn mongo_ranges(src: &str) -> Vec<(usize, usize)> {
    let c: Vec<char> = src.chars().collect();
    let n = c.len();
    let mut parts = vec![];
    let (mut start, mut depth, mut i) = (0usize, 0i32, 0usize);
    while i < n {
        match c[i] {
            '"' | '\'' => {
                i = js_quote_end(&c, i);
                continue;
            }
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' => depth -= 1,
            ';' | '\n' if depth <= 0 => {
                parts.extend(ws_trim(&c, start, i));
                start = i + 1;
            }
            _ => {}
        }
        i += 1;
    }
    parts.extend(ws_trim(&c, start.min(n), n));
    let mut out: Vec<(usize, usize)> = vec![];
    for (a, b) in parts {
        if c[a] == '.' {
            if let Some(last) = out.last_mut() {
                last.1 = b;
                continue;
            }
        }
        if c[a] == '/' && c.get(a + 1) == Some(&'/') {
            continue;
        }
        out.push((a, b));
    }
    out
}

/// The chained calls of a Mongo shell statement as (method, argument text):
/// `db.users.find({a: 1}).limit(5)` gives `find` and `limit`. Text inside strings and arguments
/// is not read, so `find({n: "x.drop()"})` is one `find`.
fn mongo_calls(st: &str) -> Vec<(String, String)> {
    let c: Vec<char> = st.chars().collect();
    let n = c.len();
    let mut out = vec![];
    let mut i = 0;
    while i < n {
        match c[i] {
            '"' | '\'' => {
                i = js_quote_end(&c, i);
                continue;
            }
            '(' | '[' | '{' => {
                // Arguments without a method before them (`db.x.find` is no call): skipped whole.
                i = js_close(&c, i) + 1;
                continue;
            }
            '.' => {
                let mut j = i + 1;
                while j < n && c[j].is_whitespace() {
                    j += 1;
                }
                let s = j;
                while j < n && (c[j].is_alphanumeric() || c[j] == '_' || c[j] == '$') {
                    j += 1;
                }
                let mut k = j;
                while k < n && c[k].is_whitespace() {
                    k += 1;
                }
                if j > s && k < n && c[k] == '(' {
                    let end = js_close(&c, k);
                    out.push((c[s..j].iter().collect(), c[k + 1..end.min(n)].iter().collect()));
                    i = end + 1;
                } else {
                    i = j.max(i + 1);
                }
                continue;
            }
            _ => {}
        }
        i += 1;
    }
    out
}

/// The first argument of an argument list (up to a comma outside brackets and strings), trimmed.
fn js_first_arg(a: &str) -> String {
    let c: Vec<char> = a.chars().collect();
    let mut depth = 0i32;
    let mut i = 0;
    while i < c.len() {
        match c[i] {
            '"' | '\'' => {
                i = js_quote_end(&c, i);
                continue;
            }
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' => depth -= 1,
            ',' if depth == 0 => return c[..i].iter().collect::<String>().trim().to_string(),
            _ => {}
        }
        i += 1;
    }
    a.trim().to_string()
}

/// No filter, or `{}`: the call matches every document.
fn empty_filter(args: &str) -> bool {
    let f = js_first_arg(args);
    f.is_empty() || f.starts_with('{') && f.ends_with('}') && f[1..f.len() - 1].trim().is_empty()
}

/// The first key of a command document (`{ "drop": "t" }` → `drop`), lower case.
fn mongo_cmd_key(doc: &str) -> Option<String> {
    let rest = doc.trim().strip_prefix('{')?.trim_start();
    let rest = rest.strip_prefix(['"', '\'']).unwrap_or(rest);
    let key: String = rest.chars().take_while(|c| c.is_alphanumeric() || *c == '_' || *c == '$').collect();
    (!key.is_empty()).then(|| key.to_lowercase())
}

/// An aggregation stage that writes (`$out`, `$merge`) appears in the text.
fn writes_stage(text: &str) -> bool {
    let l = text.to_lowercase();
    l.contains("$out") || l.contains("$merge")
}

/// A database command (`{ … }` alone, or the argument of runCommand) may write: anything but the
/// commands known to only read.
fn mongo_cmd_write(doc: &str) -> bool {
    const READ: [&str; 17] = ["find", "count", "aggregate", "distinct", "listcollections", "listindexes", "listdatabases", "dbstats", "collstats", "serverstatus", "buildinfo", "hello", "ismaster", "ping", "explain", "hostinfo", "connectionstatus"];
    match mongo_cmd_key(doc) {
        Some(k) if READ.contains(&k.as_str()) => k == "aggregate" && writes_stage(doc),
        _ => true,
    }
}

/// A Mongo shell statement may change data: any call but the ones known to only read (`find`,
/// `aggregate` without `$out` / `$merge`, `countDocuments`…). `show dbs` / `show collections` read.
fn mongo_write(st: &str) -> bool {
    const READ: [&str; 23] = [
        "find", "findone", "aggregate", "countdocuments", "count", "estimateddocumentcount", "distinct", "getindexes", "stats", "getcollectionnames", "getcollection", "getcollectioninfos", "getsiblingdb", "sort", "limit", "skip", "pretty", "toarray", "explain", "hint", "batchsize", "itcount", "getname",
    ];
    let t = st.trim();
    if t.to_lowercase().starts_with("show ") {
        return false;
    }
    if t.starts_with('{') {
        return mongo_cmd_write(t);
    }
    mongo_calls(t).iter().any(|(m, a)| {
        let m = m.to_lowercase();
        match m.as_str() {
            "runcommand" | "admincommand" => mongo_cmd_write(&js_first_arg(a)),
            "aggregate" => writes_stage(a),
            _ => !READ.contains(&m.as_str()),
        }
    })
}

/// Why a Mongo shell statement deserves a confirmation: a drop, or a deleteMany / remove /
/// updateMany that matches every document.
fn mongo_danger(st: &str) -> Option<&'static str> {
    const DROP: &str = "DROP không hoàn tác được";
    let cmd = |d: &str| match mongo_cmd_key(d).as_deref() {
        Some("drop" | "dropdatabase") => Some(DROP),
        Some("shutdown") => Some(SHUTDOWN),
        _ => None,
    };
    let t = st.trim();
    if t.starts_with('{') {
        return cmd(t);
    }
    for (m, a) in mongo_calls(t) {
        match m.to_lowercase().as_str() {
            "drop" | "dropdatabase" => return Some(DROP),
            "shutdownserver" => return Some(SHUTDOWN),
            "runcommand" | "admincommand" if cmd(&js_first_arg(&a)).is_some() => return cmd(&js_first_arg(&a)),
            "deletemany" | "remove" if empty_filter(&a) => return Some(MONGO_DELETE_ALL),
            "updatemany" if empty_filter(&a) => return Some(MONGO_UPDATE_ALL),
            _ => {}
        }
    }
    None
}

/// Char ranges of the commands of a Redis script: one per line, as Strata runs them (blank lines
/// and `#` / `//` comment lines skipped).
fn redis_ranges(src: &str) -> Vec<(usize, usize)> {
    let c: Vec<char> = src.chars().collect();
    let mut out = vec![];
    let mut start = 0;
    for i in 0..=c.len() {
        if i == c.len() || c[i] == '\n' {
            if let Some((a, b)) = ws_trim(&c, start, i) {
                if !(c[a] == '#' || c[a] == '/' && c.get(a + 1) == Some(&'/')) {
                    out.push((a, b));
                }
            }
            start = i + 1;
        }
    }
    out
}

/// The first `max` words of a Redis command line, lower case (a quoted word without its quotes).
fn redis_words(line: &str, max: usize) -> Vec<String> {
    let c: Vec<char> = line.chars().collect();
    let mut out = vec![];
    let mut i = 0;
    while i < c.len() && out.len() < max {
        if c[i].is_whitespace() {
            i += 1;
            continue;
        }
        let (a, b, next) = if c[i] == '"' || c[i] == '\'' {
            let e = js_quote_end(&c, i);
            let closed = e >= i + 2 && c[e - 1] == c[i];
            (i + 1, if closed { e - 1 } else { e }, e)
        } else {
            let mut j = i;
            while j < c.len() && !c[j].is_whitespace() {
                j += 1;
            }
            (i, j, j)
        };
        out.push(c[a..b.min(c.len())].iter().collect::<String>().to_lowercase());
        i = next;
    }
    out
}

/// A Redis command may change data: anything but the commands known to only read.
fn redis_write(line: &str) -> bool {
    const READ: [&str; 87] = [
        "get", "mget", "getrange", "substr", "strlen", "exists", "type", "ttl", "pttl", "expiretime", "pexpiretime", "keys", "scan", "randomkey", "dbsize", "dump", "hget", "hmget", "hgetall", "hkeys", "hvals", "hlen", "hexists", "hstrlen", "hscan", "hrandfield", "lrange", "llen", "lindex", "lpos", "smembers", "scard", "sismember", "smismember", "srandmember", "sscan", "sunion", "sinter",
        "sdiff", "sintercard", "zrange", "zrangebyscore", "zrangebylex", "zrevrange", "zrevrangebyscore", "zrevrangebylex", "zcard", "zscore", "zmscore", "zrank", "zrevrank", "zcount", "zlexcount", "zscan", "zrandmember", "zunion", "zinter", "zdiff", "xrange", "xrevrange", "xlen", "xread", "xpending", "pfcount", "bitcount", "bitpos", "getbit", "bitfield_ro", "geopos",
        "geodist", "geohash", "georadius_ro", "georadiusbymember_ro", "geosearch", "info", "ping", "echo", "time", "lastsave", "role", "select", "lcs", "sort_ro", "json.get", "json.mget", "json.type", "ft.search",
    ];
    // Commands with a subcommand: only these subcommands read (`CONFIG GET`, not `CONFIG SET`).
    const READ_SUB: [&str; 29] = [
        "", "get", "list", "info", "getname", "id", "len", "whoami", "users", "cat", "nodes", "slots", "shards", "myid", "exists", "stats", "help", "getuser", "keyslot", "countkeysinslot", "usage", "doctor", "encoding", "freq", "idletime", "refcount", "stream", "groups", "consumers",
    ];
    let w = redis_words(line, 2);
    let cmd = w.first().map_or("", String::as_str);
    let sub = w.get(1).map_or("", String::as_str);
    match cmd {
        "" => false,
        "config" | "client" | "slowlog" | "acl" | "cluster" | "script" | "function" | "memory" | "object" | "xinfo" | "pubsub" | "command" => !(READ_SUB.contains(&sub) || matches!(sub, "channels" | "numsub" | "numpat" | "count" | "docs" | "getkeys")),
        c => !READ.contains(&c),
    }
}

// ---------- statements ----------

/// `[a, b)` without surrounding whitespace; `None` when only whitespace and comments are left.
fn trim_range(c: &[char], mut a: usize, mut b: usize, engine: &str) -> Option<(usize, usize)> {
    while a < b && c[a].is_whitespace() {
        a += 1;
    }
    while b > a && c[b - 1].is_whitespace() {
        b -= 1;
    }
    let text: String = c[a..b].iter().collect();
    (!strip(&text, engine).trim().is_empty()).then_some((a, b))
}

/// Statements of a script (see `statements`) and whether a quote is left open at the end.
fn split(sql: &str, engine: &str) -> (Vec<(usize, usize)>, bool) {
    let c: Vec<char> = sql.chars().collect();
    let mut out = vec![];
    let (mut from, mut blocks) = (0, true);
    loop {
        match split_scan(&c, from, engine, blocks, &mut out) {
            Ok(open) => return (out, open),
            // A routine whose BEGIN never closes: read again from its start on plain `;`, so a
            // statement after it (a DROP) is never hidden inside it.
            Err(start) => (from, blocks) = (start, false),
        }
    }
}

/// PostgreSQL reads `$tag$ … $tag$` bodies; elsewhere `$a$` is a name (MySQL) or a parameter
/// (SQLite), and reading it as a body would hide the statements after it.
fn dollar_quotes(engine: &str) -> bool {
    engine.starts_with("postgres") || engine.is_empty()
}

/// The end (exclusive) of the word (letters, digits, `_`) starting at `c[i]`.
fn word_end(c: &[char], i: usize) -> usize {
    i + c[i.min(c.len())..].iter().take_while(|x| x.is_alphanumeric() || **x == '_').count()
}

/// The word starting at `c[i]`, lower case.
fn word_at(c: &[char], i: usize) -> String {
    c[i.min(c.len())..word_end(c, i)].iter().collect::<String>().to_lowercase()
}

/// Scans `c` from `from` (a statement start) and pushes the statements' ranges: `Ok(quote left
/// open)` at the end, or `Err(start)` when `blocks` and the last statement is a routine whose
/// BEGIN … END never closes. With `blocks`, a CREATE PROCEDURE / FUNCTION / TRIGGER / EVENT keeps
/// the `;` of its BEGIN … END body (MySQL routines, SQLite triggers, PostgreSQL BEGIN ATOMIC).
/// MySQL scripts may also change the statement end with the client command `DELIMITER //`; those
/// lines are no statements.
fn split_scan(c: &[char], from: usize, engine: &str, blocks: bool, out: &mut Vec<(usize, usize)>) -> Result<bool, usize> {
    let n = c.len();
    let ident = |x: char| x.is_alphanumeric() || x == '_';
    let (mut start, mut i, mut open) = (from, from, false);
    let mut delim: Vec<char> = vec![';'];
    // The statement so far: code seen (a DELIMITER line must come first), words read, a `(`
    // seen, it is a routine, and the BEGIN / CASE … END depth of its body.
    let (mut code, mut words, mut paren, mut routine, mut depth) = (false, 0usize, false, false, 0i32);
    let mut create = false;
    while i < n {
        let ch = c[i];
        if dash_comment(c, i, engine) || hash_comment(c, i, engine) {
            while i < n && !line_end(c[i], engine) {
                i += 1;
            }
            continue;
        }
        if ch == '/' && c.get(i + 1) == Some(&'*') {
            // Never closed: `strip_open` tells.
            i = comment_end(c, i, engine).unwrap_or(n);
            continue;
        }
        if bs_escapes(engine) && !code && matches!(ch, 'd' | 'D') && word_at(c, i) == "delimiter" && c.get(word_end(c, i)).is_some_and(|x| *x == ' ' || *x == '\t') {
            // `DELIMITER //`: a command of the mysql client, never sent to the server.
            let mut j = word_end(c, i);
            while j < n && (c[j] == ' ' || c[j] == '\t') {
                j += 1;
            }
            let mut k = j;
            while k < n && !c[k].is_whitespace() {
                k += 1;
            }
            if k > j {
                delim = c[j..k].to_vec();
            }
            while k < n && c[k] != '\n' {
                k += 1;
            }
            (i, start) = (k, k);
            continue;
        }
        let end = if delim == [';'] { ch == ';' && depth == 0 } else { c[i..].starts_with(&delim) };
        if end {
            out.extend(trim_range(c, start, i, engine));
            i += delim.len();
            start = i;
            (code, words, paren, routine, depth, create) = (false, 0, false, false, 0, false);
            continue;
        }
        if !ch.is_whitespace() {
            code = true;
        }
        if quote_start(c, i, engine) {
            match quote_end(c, i, engine) {
                Some(e) => i = e,
                None => {
                    open = true;
                    i = n;
                }
            }
        } else if ch == '$' && dollar_quotes(engine) && (i == 0 || !ident(c[i - 1])) {
            // `$$ … $$` or `$body$ … $body$`, but not a `$1` parameter.
            let mut j = i + 1;
            while j < n && ident(c[j]) {
                j += 1;
            }
            if j < n && c[j] == '$' && !c.get(i + 1).is_some_and(|d| d.is_ascii_digit()) {
                let tag = &c[i..=j];
                let mut k = j + 1;
                while k + tag.len() <= n && &c[k..k + tag.len()] != tag {
                    k += 1;
                }
                i = (k + tag.len()).min(n);
            } else {
                i += 1;
            }
        } else if ident(ch) && (i == 0 || !ident(c[i - 1])) {
            let w = word_at(c, i);
            let mut j = word_end(c, i);
            // `new.end` is a column, not the end of a block.
            let named = i > 0 && c[i - 1] == '.';
            if blocks && delim == [';'] && !named {
                if words == 0 {
                    create = w == "create";
                } else if create && !routine && !paren && words < 8 && matches!(w.as_str(), "procedure" | "function" | "trigger" | "event") {
                    routine = true;
                } else if matches!(w.as_str(), "as" | "select" | "on") {
                    create &= routine;
                }
                if routine {
                    match w.as_str() {
                        "begin" | "case" => depth += 1,
                        "end" => {
                            let mut k = j;
                            while k < n && c[k].is_whitespace() {
                                k += 1;
                            }
                            let next = if k < n { word_at(c, k) } else { String::new() };
                            // END IF / LOOP / WHILE / REPEAT close blocks that were not counted.
                            if !matches!(next.as_str(), "if" | "loop" | "while" | "repeat" | "for") {
                                depth = (depth - 1).max(0);
                                if next == "case" {
                                    j = word_end(c, k);
                                }
                            }
                        }
                        _ => {}
                    }
                }
            }
            words += 1;
            i = j;
        } else {
            if ch == '(' {
                paren = true;
            }
            i += 1;
        }
    }
    if blocks && routine && depth > 0 {
        return Err(start);
    }
    out.extend(trim_range(c, start.min(n), n, engine));
    Ok(open)
}

/// Char ranges `[start, end)` of the statements of a script, split on `;` outside strings, quoted
/// names, comments and PostgreSQL `$tag$` bodies, read the way `engine` reads them (backslash
/// escapes and `#` comments only for MySQL / MariaDB). Trimmed; parts with only comments are
/// dropped. A quote left open runs to the end. The BEGIN … END body of a CREATE PROCEDURE /
/// TRIGGER… stays in its statement, and MySQL `DELIMITER //` lines change the statement end
/// (see `split_scan`). Redis: one command per line; MongoDB: the shell
/// statements as Strata splits them (so Ctrl+Enter runs the one at the cursor, not the script).
pub fn statements(sql: &str, engine: &str) -> Vec<(usize, usize)> {
    if engine == "redis" {
        return redis_ranges(sql);
    }
    if is_mongo(engine) {
        return mongo_ranges(sql);
    }
    split(sql, engine).0
}

/// The statement to run for a cursor (char index): the one it is in, else the one ending on its
/// line (just after the `;`), else the next one, else the last one.
pub fn statement_at(sql: &str, cursor: usize, engine: &str) -> Option<(usize, usize)> {
    let st = statements(sql, engine);
    if let Some(s) = st.iter().find(|(a, b)| *a <= cursor && cursor <= *b) {
        return Some(*s);
    }
    let c: Vec<char> = sql.chars().collect();
    let prev = st.iter().rev().find(|(_, b)| *b <= cursor).copied();
    if let Some((a, b)) = prev {
        if !c[b.min(c.len())..cursor.min(c.len())].contains(&'\n') {
            return Some((a, b));
        }
    }
    st.iter().find(|(a, _)| *a > cursor).copied().or(prev)
}

/// Why running `sql` deserves a confirmation, per risky statement: UPDATE or DELETE without WHERE,
/// DROP, TRUNCATE, ALTER … DROP, SHUTDOWN, EXPLAIN ANALYZE of such an UPDATE / DELETE (it runs),
/// also when it stands inside a `WITH … AS (…)`,
/// Redis FLUSHALL / FLUSHDB (one command per line), MongoDB drops
/// and deleteMany / updateMany with an empty filter, and a quote or comment whose end is not sure
/// (the script cannot be split safely, so it is held). Returns (reason, statement); the reasons are Vietnamese source
/// texts for `i18n::t`.
pub fn dangers(sql: &str, engine: &str) -> Vec<(&'static str, String)> {
    if engine == "redis" {
        return range_texts(sql, &redis_ranges(sql))
            .into_iter()
            .filter_map(|l| match redis_words(&l, 1).first().map(String::as_str) {
                Some("flushall" | "flushdb") => Some(("FLUSH xoá mọi khoá", l)),
                Some("shutdown") => Some((SHUTDOWN, l)),
                _ => None,
            })
            .collect();
    }
    if is_mongo(engine) {
        return range_texts(sql, &mongo_ranges(sql)).into_iter().filter_map(|s| mongo_danger(&s).map(|why| (why, s))).collect();
    }
    let chars: Vec<char> = sql.chars().collect();
    let (ranges, open) = split(sql, engine);
    let mut out = vec![];
    if open {
        out.push(("Có dấu nháy chưa đóng: không tách được câu lệnh an toàn", sql.trim().to_string()));
    }
    let texts: Vec<String> = ranges.into_iter().map(|(a, b)| chars[a..b].iter().collect()).collect();
    if !open && (strip_open(sql, engine).1 || texts.iter().any(|t| strip_open(t, engine).1)) {
        out.push(("Có chú thích hay đoạn trích không rõ chỗ kết thúc: không tách được câu lệnh an toàn", sql.trim().to_string()));
    }
    for text in texts {
        let mut why = vec![];
        risks(&strip(&text, engine), &mut why);
        out.extend(why.into_iter().map(|w| (w, text.clone())));
    }
    out
}

/// Adds why running `st` (one statement, without strings and comments) deserves a confirmation.
fn risks(st: &str, out: &mut Vec<&'static str>) {
    // Words outside parentheses, so a WHERE in a subquery does not count; and the text of each
    // `AS (…)` group (a CTE).
    let mut top: Vec<String> = vec![];
    let mut groups: Vec<&str> = vec![];
    let (mut depth, mut w, mut open) = (0i32, String::new(), None);
    for (at, ch) in st.char_indices().chain([(st.len(), ' ')]) {
        if ch.is_alphanumeric() || ch == '_' {
            w.push(ch);
            continue;
        }
        if !w.is_empty() && depth == 0 {
            top.push(w.to_lowercase());
        }
        w.clear();
        match ch {
            '(' => {
                // PostgreSQL also has `AS [NOT] MATERIALIZED (`.
                if depth == 0 && top.last().is_some_and(|w| w == "as" || w == "materialized") {
                    open = Some(at + 1);
                }
                depth += 1;
            }
            ')' => {
                depth -= 1;
                if depth == 0 {
                    groups.extend(open.take().map(|a| &st[a..at]));
                }
            }
            _ => {}
        }
    }
    // WITH … AS (…) DELETE: the statement after the CTEs. EXPLAIN ANALYZE runs the
    // statement it explains (ANALYZE may sit in `(…)` options, hence every word).
    let analyze = || st.split(|c: char| !c.is_alphanumeric() && c != '_').any(|w| w.eq_ignore_ascii_case("analyze") || w.eq_ignore_ascii_case("analyse"));
    let verb = || top.iter().position(|w| matches!(w.as_str(), "with" | "select" | "insert" | "update" | "delete"));
    let k = match top.first().map(String::as_str) {
        // MariaDB: `ANALYZE DELETE FROM t` runs it.
        Some("explain" | "analyze" | "analyse" | "describe" | "desc") if analyze() => verb(),
        _ => Some(0),
    };
    let Some(mut k) = k.filter(|k| *k < top.len()) else { return };
    let mut add = |why| {
        if !out.contains(&why) {
            out.push(why);
        }
    };
    if top[k] == "with" {
        // PostgreSQL runs a DELETE inside a CTE whatever the statement after it is.
        let mut inner = vec![];
        for g in groups {
            risks(g, &mut inner);
        }
        inner.into_iter().for_each(&mut add);
        let Some(n) = top.iter().position(|w| matches!(w.as_str(), "select" | "insert" | "update" | "delete")) else { return };
        k = n;
    }
    let rest = &top[k + 1..];
    let no_where = !rest.iter().any(|w| w == "where");
    add(match top[k].as_str() {
        "delete" if no_where => "DELETE không có WHERE: xoá mọi dòng",
        "update" if no_where => "UPDATE không có WHERE: sửa mọi dòng",
        "drop" => "DROP không hoàn tác được",
        "truncate" => "TRUNCATE xoá mọi dòng",
        // Not DROP DEFAULT / NOT NULL / EXPRESSION / IDENTITY, which only change a column.
        "alter" if rest.windows(2).any(|p| p[0] == "drop" && !matches!(p[1].as_str(), "default" | "not" | "expression" | "identity")) => "ALTER … DROP xoá một cột hoặc một khoá",
        "flushall" | "flushdb" => "FLUSH xoá mọi khoá",
        "shutdown" => SHUTDOWN,
        _ => return,
    });
}

// ---------- errors ----------

/// Case-insensitive matches of `needle` in `hay`; `word`: not inside a longer name.
fn find_ci(hay: &[char], needle: &[char], word: bool) -> Vec<usize> {
    let ident = |c: char| c.is_alphanumeric() || c == '_';
    if needle.is_empty() || needle.len() > hay.len() {
        return vec![];
    }
    (0..=hay.len() - needle.len())
        .filter(|&i| hay[i..i + needle.len()].iter().zip(needle).all(|(a, b)| a.to_lowercase().eq(b.to_lowercase())))
        .filter(|&i| !word || !(ident(needle[0]) && i > 0 && ident(hay[i - 1]) || ident(needle[needle.len() - 1]) && hay.get(i + needle.len()).is_some_and(|c| ident(*c))))
        .collect()
}

/// Where an engine's error points in `sql`, as a char index: the text it quotes (MySQL
/// `near 'x' at line 2`, PostgreSQL `at or near "x"`, SQLite `near "x": syntax error`, or a missing
/// table / column), the end for "end of input", else the start of the line it names.
pub fn error_pos(sql: &str, err: &str) -> Option<usize> {
    static RE: OnceLock<Vec<regex::Regex>> = OnceLock::new();
    let res = RE.get_or_init(|| {
        [
            r"(?s)near '(.*)' at line \d+",
            r#"at or near "([^"]*)""#,
            r#"near "([^"]*)": syntax error"#,
            r#"(?:relation|column|table|schema|type|database) "([^"]+)"(?: of relation "[^"]+")? does not exist"#,
            r"column ([\w.]+) does not exist",
            r"no such (?:table|column|function|collation): ([\w.$]+)",
            r"(?:Table|Unknown table|Unknown column|Unknown database) '([^']+)'",
            r"FUNCTION ([\w.]+) does not exist",
        ]
        .iter()
        .map(|r| regex::Regex::new(r).unwrap())
        .collect()
    });
    static LINE: OnceLock<regex::Regex> = OnceLock::new();
    let hint: Option<usize> = LINE.get_or_init(|| regex::Regex::new(r"at line (\d+)").unwrap()).captures(err).and_then(|m| m[1].parse().ok());
    let c: Vec<char> = sql.chars().collect();
    let line_of = |k: usize| c[..k].iter().filter(|&&x| x == '\n').count() + 1;
    let end = sql.trim_end().chars().count();
    for (k, re) in res.iter().enumerate() {
        let Some(text) = re.captures(err).and_then(|m| m.get(1)).map(|m| m.as_str().to_string()) else { continue };
        if k == 0 {
            // MySQL quotes the statement from the error on (cut after ~80 chars); empty = at the end.
            let first: Vec<char> = text.lines().next().unwrap_or("").trim().chars().take(40).collect();
            if first.is_empty() {
                return Some(end);
            }
            let hits = find_ci(&c, &first, false);
            if let Some(h) = hits.iter().find(|h| Some(line_of(**h)) == hint).or(hits.first()) {
                return Some(*h);
            }
            continue;
        }
        // A name: as written (`u.name`), then its last part.
        let last = text.rsplit('.').next().unwrap_or(&text).to_string();
        for nm in [&text, &last] {
            let needle: Vec<char> = nm.chars().collect();
            if let Some(h) = find_ci(&c, &needle, true).first() {
                return Some(*h);
            }
        }
    }
    if err.contains("end of input") || err.contains("incomplete input") {
        return Some(end);
    }
    // The start of the named line (the end when there are fewer lines).
    let l = hint?;
    let mut line = 1;
    for (k, &x) in c.iter().enumerate() {
        if line >= l {
            return Some(k);
        }
        if x == '\n' {
            line += 1;
        }
    }
    Some(c.len())
}

/// 1-based line and column of a char index.
pub fn line_col(sql: &str, pos: usize) -> (usize, usize) {
    let (mut line, mut col) = (1, 1);
    for ch in sql.chars().take(pos) {
        if ch == '\n' {
            line += 1;
            col = 1;
        } else {
            col += 1;
        }
    }
    (line, col)
}

// ---------- copy ----------

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum CopyAs {
    Tsv,
    Csv,
    Json,
    Insert,
    Markdown,
    /// The distinct values as `IN (1, 2, 'x')`, to paste after `WHERE id`.
    InList,
}

/// The "Copy as" menu of the result grid (labels are Vietnamese source texts for `i18n::t`).
pub const COPY_AS: [(CopyAs, &str); 6] = [(CopyAs::Tsv, "TSV kèm tiêu đề"), (CopyAs::Csv, "CSV"), (CopyAs::Json, "JSON"), (CopyAs::Insert, "SQL INSERT"), (CopyAs::Markdown, "Bảng Markdown"), (CopyAs::InList, "Danh sách IN (…)")];

fn ident(engine: &str, s: &str) -> String {
    match engine {
        "mysql" | "mariadb" => format!("`{}`", s.replace('`', "``")),
        "mssql" | "sqlserver" => format!("[{}]", s.replace(']', "]]")),
        _ => format!("\"{}\"", s.replace('"', "\"\"")),
    }
}

/// A value as an SQL literal.
pub fn sql_literal(engine: &str, v: &Value) -> String {
    match v {
        Value::Null => "NULL".into(),
        Value::Bool(b) => (if *b { "TRUE" } else { "FALSE" }).into(),
        Value::Number(n) => n.to_string(),
        other => {
            let s = sv(other).replace('\'', "''");
            // MySQL reads a backslash in a string as an escape.
            if matches!(engine, "mysql" | "mariadb") {
                format!("'{}'", s.replace('\\', "\\\\"))
            } else {
                format!("'{s}'")
            }
        }
    }
}

/// Cells as text for the clipboard: TSV for spreadsheets (`header`: column names first), CSV, a
/// JSON array of objects, one INSERT per row into `table`, or a Markdown table. NULL is empty in
/// TSV / CSV.
pub fn copy_as(fmt: CopyAs, engine: &str, table: &str, cols: &[String], rows: &[Vec<Value>], header: bool) -> String {
    let lines = |sep: &str, cell: &dyn Fn(&str) -> String, head: bool| -> String {
        let mut out: Vec<String> = vec![];
        if head {
            out.push(cols.iter().map(|c| cell(c.as_str())).collect::<Vec<_>>().join(sep));
        }
        for r in rows {
            out.push(r.iter().map(|v| cell(sv(v).as_str())).collect::<Vec<_>>().join(sep));
        }
        out.join("\n")
    };
    let quoted = |s: &str| format!("\"{}\"", s.replace('"', "\"\""));
    match fmt {
        CopyAs::Tsv => lines("\t", &|s: &str| if s.contains(['\t', '\n', '\r', '"']) { quoted(s) } else { s.to_string() }, header),
        CopyAs::Csv => lines(",", &|s: &str| if s.contains([',', '"', '\n', '\r']) || s.trim() != s { quoted(s) } else { s.to_string() }, true),
        CopyAs::Json => {
            if rows.is_empty() {
                return "[]".into();
            }
            // Written by hand to keep the column order; a name seen twice (joins) gets a suffix.
            let names = unique_names(cols);
            let obj = |r: &Vec<Value>| -> String {
                let fields: Vec<String> = names.iter().zip(r).map(|(k, v)| format!("    {}: {v}", Value::String(k.clone()))).collect();
                format!("  {{\n{}\n  }}", fields.join(",\n"))
            };
            format!("[\n{}\n]", rows.iter().map(obj).collect::<Vec<_>>().join(",\n"))
        }
        CopyAs::Insert => {
            let t = table.split('.').map(|p| ident(engine, p)).collect::<Vec<_>>().join(".");
            let names = cols.iter().map(|c| ident(engine, c)).collect::<Vec<_>>().join(", ");
            rows.iter().map(|r| format!("INSERT INTO {t} ({names}) VALUES ({});", r.iter().map(|v| sql_literal(engine, v)).collect::<Vec<_>>().join(", "))).collect::<Vec<_>>().join("\n")
        }
        CopyAs::Markdown => {
            let cell = |s: &str| s.replace('|', "\\|").replace('\r', "").replace('\n', "<br>");
            let mut out = format!("| {} |\n| {} |", cols.iter().map(|c| cell(c.as_str())).collect::<Vec<_>>().join(" | "), vec!["---"; cols.len()].join(" | "));
            for r in rows {
                out += &format!("\n| {} |", r.iter().map(|v| if v.is_null() { "NULL".to_string() } else { cell(sv(v).as_str()) }).collect::<Vec<_>>().join(" | "));
            }
            out
        }
        CopyAs::InList => {
            // Row by row, each value once, NULL left out (`IN (NULL)` matches nothing, and
            // stays valid SQL when every cell is NULL).
            let mut seen = std::collections::HashSet::new();
            let vals: Vec<String> = rows.iter().flatten().filter(|v| !v.is_null()).map(|v| sql_literal(engine, v)).filter(|l| seen.insert(l.clone())).collect();
            format!("IN ({})", if vals.is_empty() { "NULL".to_string() } else { vals.join(", ") })
        }
    }
}

/// The "Export" menu of a query result: (format, label, file extension).
pub const EXPORT_AS: [(CopyAs, &str, &str); 5] = [(CopyAs::Csv, "CSV", "csv"), (CopyAs::Tsv, "TSV", "tsv"), (CopyAs::Json, "JSON", "json"), (CopyAs::Insert, "SQL INSERT", "sql"), (CopyAs::Markdown, "Markdown", "md")];

/// A result set (rows as JSON arrays) as a file: the copy format with the column names, ending
/// with a newline; CSV starts with a UTF-8 BOM so Excel reads accents right.
pub fn export_text(fmt: CopyAs, engine: &str, table: &str, cols: &[String], rows: &[Value]) -> String {
    let cells: Vec<Vec<Value>> = rows.iter().map(|r| r.as_array().cloned().unwrap_or_default()).collect();
    let mut s = copy_as(fmt, engine, table, cols, &cells, true);
    if !s.ends_with('\n') {
        s.push('\n');
    }
    if fmt == CopyAs::Csv {
        s.insert(0, '\u{feff}');
    }
    s
}

// ---------- running a script statement by statement ----------

/// A script run one statement at a time, so each statement gets its own result tab, results show
/// as they come, and the run stops at the first error.
#[derive(Default, Debug)]
pub struct Batch {
    /// (char offset in the editor, statement text).
    pub stmts: Vec<(usize, String)>,
    /// The statement running (or next to run).
    pub next: usize,
    /// Result sets so far, each tagged with `_sql` (its statement) and `_n` (its number, from 1).
    pub sets: Vec<Value>,
    pub elapsed: u64,
}

impl Batch {
    /// The statements of `sql` (as `engine` reads it), which starts at char `base` of the editor.
    pub fn new(base: usize, sql: &str, engine: &str) -> Batch {
        let c: Vec<char> = sql.chars().collect();
        Batch { stmts: statements(sql, engine).into_iter().map(|(a, b)| (base + a, c[a..b].iter().collect())).collect(), ..Default::default() }
    }

    pub fn current(&self) -> Option<&(usize, String)> {
        self.stmts.get(self.next)
    }

    pub fn done(&self) -> bool {
        self.next >= self.stmts.len()
    }

    /// Records the `/execute` response of the current statement and moves to the next one. A
    /// statement that returns no set still gets one ("OK"), so every statement has a tab.
    pub fn take(&mut self, resp: &Value) {
        let Some((_, st)) = self.stmts.get(self.next).cloned() else { return };
        self.next += 1;
        let mut sets = resp["results"].as_array().cloned().unwrap_or_default();
        if sets.is_empty() {
            sets.push(serde_json::json!({ "columns": [], "rows": [], "message": "OK" }));
        }
        for mut s in sets {
            if let Some(o) = s.as_object_mut() {
                o.insert("_sql".into(), Value::String(st.clone()));
                o.insert("_n".into(), Value::from(self.next));
            }
            self.sets.push(s);
        }
        self.elapsed += resp["elapsed_ms"].as_f64().map_or(0, |f| f.max(0.0).round() as u64);
    }

    /// Stops after the statement that is running.
    pub fn stop(&mut self) {
        self.stmts.truncate(self.next + 1);
    }

    /// The results so far, shaped like one `/execute` response.
    pub fn results(&self) -> Value {
        serde_json::json!({ "results": self.sets, "elapsed_ms": self.elapsed })
    }
}

/// Tags the result sets of a single run with the statement text (for the tab tooltips).
pub fn tag_sets(resp: &mut Value, sql: &str) {
    for s in resp["results"].as_array_mut().into_iter().flatten() {
        if let Some(o) = s.as_object_mut() {
            o.entry("_sql").or_insert_with(|| Value::String(sql.trim().to_string()));
        }
    }
}

/// The first keyword of a statement, upper case ("SELECT", "UPDATE"…).
pub fn verb(sql: &str) -> String {
    strip(sql, "").split(|c: char| !c.is_alphanumeric() && c != '_').find(|w| !w.is_empty()).unwrap_or("").to_uppercase()
}

/// The label of result tab `i`: "2. UPDATE" for a statement of a script, else "Result 3".
pub fn set_label(i: usize, set: &Value) -> String {
    match (set["_n"].as_u64(), set["_sql"].as_str()) {
        (Some(n), Some(sql)) => format!("{n}. {}", verb(sql)),
        _ => crate::i18n::tf(format!("Kết quả {}", i + 1)),
    }
}

// ---------- query history and saved queries ----------

/// No settings are written while the app takes a test screenshot.
pub fn can_write() -> bool {
    std::env::var_os("DEVSUITE_NATIVE_SHOT").is_none()
}

/// The longest query kept in the history, in bytes.
const HISTORY_MAX_SQL: usize = 100_000;

/// Adds a query to the history (newest last). Running it again on the same connection moves it to
/// the end and keeps its pin (another connection has its own entry); past `max`, the oldest entries that are not pinned go (pinned ones may pass it). A script
/// above `HISTORY_MAX_SQL` (a pasted dump) is not kept: it made the history file, written after
/// every run, huge; and a shortened one would be run again incomplete.
pub fn history_add(list: &mut Vec<Value>, conn: &str, db: Option<&str>, sql: &str, at: &str, max: usize) {
    let sql = sql.trim();
    if sql.len() > HISTORY_MAX_SQL {
        return;
    }
    let pin = list.iter().any(|h| history_is(h, conn, sql) && h["pin"].as_bool().unwrap_or(false));
    list.retain(|h| !history_is(h, conn, sql));
    let mut h = serde_json::json!({ "sql": sql, "conn": conn, "db": db, "at": at });
    if pin {
        h["pin"] = Value::Bool(true);
    }
    list.push(h);
    while list.len() > max {
        // Never the entry just added.
        match list[..list.len() - 1].iter().position(|h| !h["pin"].as_bool().unwrap_or(false)) {
            Some(k) => {
                list.remove(k);
            }
            None => break,
        }
    }
}

/// The history entry of `sql` on `conn`.
fn history_is(h: &Value, conn: &str, sql: &str) -> bool {
    h["sql"].as_str() == Some(sql) && h["conn"].as_str().unwrap_or("") == conn
}

/// Pins or unpins the history entry of `sql` on `conn`. Returns the new state.
pub fn history_pin(list: &mut [Value], conn: &str, sql: &str) -> bool {
    let mut on = false;
    for h in list.iter_mut().filter(|h| history_is(h, conn, sql)) {
        on = !h["pin"].as_bool().unwrap_or(false);
        h["pin"] = Value::Bool(on);
    }
    on
}

/// The history shown: this connection's (or all) entries containing `q`, pinned ones first, then
/// newest first.
pub fn history_view(list: &[Value], conn: &str, all: bool, q: &str) -> Vec<Value> {
    let q = q.trim().to_lowercase();
    let hit = |h: &&Value| (all || h["conn"] == conn) && (q.is_empty() || h["sql"].as_str().unwrap_or("").to_lowercase().contains(&q));
    let pinned = |h: &&Value| h["pin"].as_bool().unwrap_or(false);
    let mut out: Vec<Value> = list.iter().rev().filter(hit).filter(pinned).cloned().collect();
    out.extend(list.iter().rev().filter(hit).filter(|h| !pinned(h)).cloned());
    out
}

/// What a run gave, for its history entry: (milliseconds, rows returned plus rows affected) of an
/// `/execute` response.
pub fn run_stats(resp: &Value) -> (u64, u64) {
    let ms = resp["elapsed_ms"].as_f64().map_or(0, |f| f.max(0.0).round() as u64);
    let rows = resp["results"].as_array().into_iter().flatten().map(|s| s["rows"].as_array().map_or(0, |r| r.len() as u64) + s["affected"].as_u64().unwrap_or(0)).sum();
    (ms, rows)
}

/// Records how the last run of `sql` on `conn` went on its history entry: its time and row count, or its
/// error (first line, at most 200 characters). Returns false when `sql` is not in the history.
pub fn history_result(list: &mut [Value], conn: &str, sql: &str, ms: u64, rows: u64, err: Option<&str>) -> bool {
    let sql = sql.trim();
    let Some(h) = list.iter_mut().rev().find(|h| history_is(h, conn, sql)) else { return false };
    let Some(o) = h.as_object_mut() else { return false };
    o.insert("ms".into(), Value::from(ms));
    match err {
        Some(e) => {
            o.remove("rows");
            // Servers quote the statement in their errors; masked before the cut, which may drop the closing quote.
            o.insert("err".into(), Value::String(crate::database::mask_sql_secrets(e.lines().next().unwrap_or("")).chars().take(200).collect()));
        }
        None => {
            o.remove("err");
            o.insert("rows".into(), Value::from(rows));
        }
    }
    true
}

/// A duration for people: "850 ms", "1.2 s", "2 m 05 s".
pub fn fmt_ms(ms: u64) -> String {
    match ms {
        0..=999 => format!("{ms} ms"),
        // From 59 950 on it would round to "60.0 s".
        1_000..=59_949 => format!("{:.1} s", ms as f64 / 1000.0),
        _ => {
            let s = (ms + 500) / 1000;
            format!("{} m {:02} s", s / 60, s % 60)
        }
    }
}

/// The column names, each once: a repeated one (`SELECT a.id, b.id`) becomes `id_2`, or the next
/// number no other column has. Unique names stay as they are.
pub fn unique_names(cols: &[String]) -> Vec<String> {
    let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
    let real: std::collections::HashSet<&String> = cols.iter().collect();
    cols.iter()
        .map(|c| {
            let (mut k, mut n) = (c.clone(), 2);
            while seen.contains(&k) || n > 2 && real.contains(&k) {
                k = format!("{c}_{n}");
                n += 1;
            }
            seen.insert(k.clone());
            k
        })
        .collect()
}

/// A row of a result as an object, column name (see `unique_names`) → value (the row detail panel
/// copies this).
pub fn row_object(cols: &[String], row: &Value) -> Value {
    let mut m = serde_json::Map::new();
    for (i, c) in unique_names(cols).into_iter().enumerate() {
        m.insert(c, row.get(i).cloned().unwrap_or(Value::Null));
    }
    Value::Object(m)
}

/// Starting widths of the grid columns, from the longest of the name and the first `sample` cells
/// (in characters, NULL counting as 4), at `char_w` points a character plus `pad`; between `min`
/// and `max`.
pub fn col_widths(cols: &[String], rows: &[Value], sample: usize, char_w: f32, pad: f32, (min, max): (f32, f32)) -> Vec<f32> {
    cols.iter()
        .enumerate()
        .map(|(i, c)| {
            let cells = rows.iter().take(sample).map(|r| match r.get(i) {
                None | Some(Value::Null) => 4,
                Some(Value::String(s)) => s.lines().next().unwrap_or("").chars().count() + usize::from(s.contains('\n')) * 3,
                Some(v) => v.to_string().chars().count(),
            });
            // The name gets room for a sort arrow.
            let n = cells.max().unwrap_or(0).max(c.chars().count() + 3);
            (n as f32 * char_w + pad).clamp(min, max)
        })
        .collect()
}

/// SQL templates of the editor's snippet menu: (Vietnamese label for `i18n::t`, text). The
/// table-size query depends on the engine.
pub fn snippets(engine: &str) -> Vec<(&'static str, String)> {
    let mut v: Vec<(&'static str, String)> = vec![
        ("SELECT 100 dòng đầu", "SELECT *\nFROM table_name\nLIMIT 100;".into()),
        ("Đếm theo nhóm", "SELECT column_name, COUNT(*) AS n\nFROM table_name\nGROUP BY column_name\nORDER BY n DESC;".into()),
        ("Tìm giá trị trùng", "SELECT column_name, COUNT(*) AS n\nFROM table_name\nGROUP BY column_name\nHAVING COUNT(*) > 1;".into()),
        ("JOIN hai bảng", "SELECT a.*, b.*\nFROM table_a a\nJOIN table_b b ON b.a_id = a.id\nLIMIT 100;".into()),
        ("CTE (WITH)", "WITH t AS (\n  SELECT *\n  FROM table_name\n)\nSELECT *\nFROM t;".into()),
        ("INSERT", "INSERT INTO table_name (col1, col2)\nVALUES (value1, value2);".into()),
        ("UPDATE có WHERE", "UPDATE table_name\nSET column_name = value\nWHERE id = 1;".into()),
        ("DELETE có WHERE", "DELETE FROM table_name\nWHERE id = 1;".into()),
    ];
    let sizes = match engine {
        "mysql" | "mariadb" => Some("SELECT table_name, table_rows,\n  ROUND((data_length + index_length) / 1024 / 1024, 2) AS size_mb\nFROM information_schema.tables\nWHERE table_schema = DATABASE()\nORDER BY size_mb DESC;"),
        "postgres" => Some("SELECT relname AS table_name, n_live_tup AS table_rows,\n  pg_size_pretty(pg_total_relation_size(relid)) AS size\nFROM pg_stat_user_tables\nORDER BY pg_total_relation_size(relid) DESC;"),
        "sqlite" => Some("SELECT name, type\nFROM sqlite_master\nWHERE type IN ('table', 'view')\nORDER BY name;"),
        _ => None,
    };
    if let Some(s) = sizes {
        v.push(("Kích thước các bảng", s.into()));
    }
    // Cancelling here only stops waiting: this is how to stop a query on the server. The
    // placeholders are names, so that sent as they are they stop nothing.
    let running = match engine {
        "mysql" | "mariadb" => Some(("SELECT id, user, host, db, command, time AS seconds, state, info\nFROM information_schema.processlist\nWHERE command <> 'Sleep'\nORDER BY time DESC;", "KILL QUERY process_id;")),
        "postgres" => Some(("SELECT pid, usename, datname, state,\n  EXTRACT(EPOCH FROM now() - query_start)::int AS seconds, query\nFROM pg_stat_activity\nWHERE state <> 'idle' AND pid <> pg_backend_pid()\nORDER BY query_start;", "SELECT pg_cancel_backend(process_id);")),
        _ => None,
    };
    if let Some((list, stop)) = running {
        v.push(("Truy vấn đang chạy", list.into()));
        v.push(("Dừng một truy vấn", stop.into()));
    }
    v
}

/// Where `needle` is in `text` (char indexes of the starts), left to right without overlaps, for
/// find and replace in the editor. Every match is as many chars long as `needle`.
pub fn text_hits(text: &str, needle: &str, case: bool) -> Vec<usize> {
    let (hay, needle): (Vec<char>, Vec<char>) = (text.chars().collect(), needle.chars().collect());
    let all = if !case {
        find_ci(&hay, &needle, false)
    } else if needle.is_empty() {
        vec![]
    } else {
        hay.windows(needle.len()).enumerate().filter(|(_, w)| *w == needle.as_slice()).map(|(i, _)| i).collect()
    };
    let mut end = 0;
    all.into_iter()
        .filter(|&i| {
            let free = i >= end;
            if free {
                end = i + needle.len();
            }
            free
        })
        .collect()
}

/// `text` with `to` in place of the `len` chars at each of `hits` (as `text_hits` gives them).
pub fn replace_hits(text: &str, hits: &[usize], len: usize, to: &str) -> String {
    let c: Vec<char> = text.chars().collect();
    let (mut out, mut at) = (String::with_capacity(text.len()), 0);
    for &h in hits.iter().filter(|h| **h + len <= c.len()) {
        out.extend(&c[at..h]);
        out.push_str(to);
        at = h + len;
    }
    out.extend(&c[at..]);
    out
}

/// Puts `snippet` into `text` at char `at` (replacing chars `at..to`, the selection), on lines
/// of its own when the cursor is inside a line. Returns the char index after it.
pub fn insert_snippet(text: &mut String, at: usize, to: usize, snippet: &str) -> usize {
    let chars: Vec<char> = text.chars().collect();
    let (a, b) = (at.min(chars.len()), to.min(chars.len()).max(at.min(chars.len())));
    let before = a > 0 && chars[a - 1] != '\n';
    let after = b < chars.len() && chars[b] != '\n';
    let mut ins = String::new();
    if before {
        ins.push('\n');
    }
    ins.push_str(snippet);
    if after {
        ins.push('\n');
    }
    let end = a + ins.chars().count() - usize::from(after);
    *text = chars[..a].iter().copied().chain(ins.chars()).chain(chars[b..].iter().copied()).collect();
    end
}

/// Ctrl+/ in the query editor: comments out with `-- ` the lines that the selection `[a, b)` (char
/// indexes; a cursor when equal) touches, or uncomments them when every non-blank one already is.
/// Returns the new text and the new selection: the cursor stays on its text, a selection covers
/// the whole lines.
pub fn toggle_comment(text: &str, a: usize, b: usize) -> (String, (usize, usize)) {
    let chars: Vec<char> = text.chars().collect();
    let n = chars.len();
    let (a, b) = (a.min(b).min(n), a.max(b).min(n));
    // Line starts (char indexes).
    let mut starts = vec![0];
    starts.extend(chars.iter().enumerate().filter(|(_, c)| **c == '\n').map(|(i, _)| i + 1));
    let line_of = |k: usize| starts.iter().rposition(|s| *s <= k).unwrap_or(0);
    let first = line_of(a);
    // A selection ending at the start of a line does not take that line.
    let last = if b > a && starts.contains(&b) && line_of(b) > first { line_of(b) - 1 } else { line_of(b) };
    let line = |l: usize| -> &[char] {
        let s = starts[l];
        let e = starts.get(l + 1).map_or(n, |x| x - 1);
        &chars[s..e]
    };
    let body = |l: &[char]| -> usize { l.iter().take_while(|c| **c == ' ' || **c == '\t').count() };
    let commented = |l: &[char]| l[body(l)..].starts_with(&['-', '-']);
    let lines: Vec<usize> = (first..=last).collect();
    let filled: Vec<usize> = lines.iter().copied().filter(|l| line(*l).iter().any(|c| !c.is_whitespace())).collect();
    let remove = !filled.is_empty() && filled.iter().all(|l| commented(line(*l)));
    let mut out = String::with_capacity(text.len() + 3 * lines.len());
    let mut cursor_shift: isize = 0;
    let cur_line = line_of(a);
    let mut new_first_start = 0;
    let mut new_last_end = 0;
    for l in 0..starts.len() {
        let src = line(l);
        if l == first {
            new_first_start = out.chars().count();
        }
        if (first..=last).contains(&l) && (remove || !src.iter().all(|c| c.is_whitespace()) || lines.len() == 1) {
            if remove {
                let k = body(src);
                if commented(src) {
                    let drop = if src.get(k + 2) == Some(&' ') { 3 } else { 2 };
                    out.extend(src[..k].iter());
                    out.extend(src[k + drop..].iter());
                    if l == cur_line {
                        // The cursor inside the removed marker goes to where it was.
                        let col = a - starts[l];
                        cursor_shift = if col >= k + drop { -(drop as isize) } else if col > k { -((col - k) as isize) } else { 0 };
                    }
                } else {
                    out.extend(src.iter());
                }
            } else {
                out.push_str("-- ");
                out.extend(src.iter());
                if l == cur_line {
                    cursor_shift = 3;
                }
            }
        } else {
            out.extend(src.iter());
        }
        if l == last {
            new_last_end = out.chars().count();
        }
        if l + 1 < starts.len() {
            out.push('\n');
        }
    }
    let sel = if a == b { (((a as isize) + cursor_shift).max(0) as usize, ((a as isize) + cursor_shift).max(0) as usize) } else { (new_first_start, new_last_end) };
    (out, sel)
}

/// A name for a saved query: its first 40 characters on one line.
pub fn default_name(sql: &str) -> String {
    let one: String = sql.split_whitespace().collect::<Vec<_>>().join(" ");
    if one.chars().count() > 40 {
        one.chars().take(39).chain(['…']).collect()
    } else {
        one
    }
}

/// Saves a query under a name for a connection, replacing one of the same name. Without a name it
/// gets an automatic one, which never replaces another query: two long queries that start alike
/// have the same one, so the second becomes "… (2)".
pub fn saved_upsert(list: &mut Vec<Value>, conn: &str, name: &str, db: Option<&str>, sql: &str) -> bool {
    // Its password was hidden when the text was kept: saved, it would replace the real one.
    if sql.contains(crate::database::SECRET_MASK) {
        return false;
    }
    let name = name.trim();
    let name = if name.is_empty() {
        let base = default_name(sql);
        let taken = |n: &str| list.iter().any(|s| s["conn"] == conn && s["name"] == n && !(s["sql"].as_str() == Some(sql.trim()) && s["db"].as_str() == db));
        let (mut n, mut k) = (base.clone(), 2);
        while taken(&n) {
            n = format!("{base} ({k})");
            k += 1;
        }
        n
    } else {
        name.to_string()
    };
    let item = serde_json::json!({ "conn": conn, "name": name, "db": db, "sql": sql.trim() });
    match list.iter_mut().find(|s| s["conn"] == conn && s["name"] == name.as_str()) {
        Some(s) => *s = item,
        None => list.push(item),
    }
    true
}

pub fn saved_remove(list: &mut Vec<Value>, conn: &str, name: &str) -> bool {
    let n = list.len();
    list.retain(|s| !(s["conn"] == conn && s["name"] == name));
    list.len() != n
}

/// The saved queries of a connection, by name.
pub fn saved_list(list: &[Value], conn: &str) -> Vec<Value> {
    let mut out: Vec<Value> = list.iter().filter(|s| s["conn"] == conn).cloned().collect();
    out.sort_by_key(|s| s["name"].as_str().unwrap_or("").to_lowercase());
    out
}

fn saved_path() -> std::path::PathBuf {
    devsuite_server::default_data_dir().join("native-db-saved.json")
}

fn saved_store() -> &'static Mutex<Guarded<Vec<Value>>> {
    static S: OnceLock<Mutex<Guarded<Vec<Value>>>> = OnceLock::new();
    S.get_or_init(|| {
        // Tests never read the user's file.
        let g = if cfg!(test) { Guarded { data: vec![], error: None } } else { load_guarded(&saved_path(), can_write()) };
        Mutex::new(g)
    })
}

/// What went wrong reading `native-db-saved.json`; while set, saved queries cannot be changed.
pub fn saved_error() -> Option<String> {
    saved_store().lock().unwrap_or_else(|e| e.into_inner()).error.clone()
}

/// Changes the saved queries and writes them to `native-db-saved.json`. Refused while that file is
/// unreadable (it is kept, never overwritten), and when the write fails (memory stays as the file).
pub fn with_saved<R>(f: impl FnOnce(&mut Vec<Value>) -> R) -> Result<R, String> {
    let mut g = saved_store().lock().unwrap_or_else(|e| e.into_inner());
    if let Some(e) = &g.error {
        return Err(crate::i18n::tf(format!("Không lưu được truy vấn: {e}")));
    }
    let mut l = g.data.clone();
    let r = f(&mut l);
    if can_write() && !cfg!(test) {
        let t = serde_json::to_string_pretty(&l).map_err(|e| e.to_string())?;
        crate::theme::write_atomic(&saved_path(), &t)?;
    }
    g.data = l;
    Ok(r)
}

pub fn saved_of(conn: &str) -> Vec<Value> {
    saved_list(&saved_store().lock().unwrap_or_else(|e| e.into_inner()).data, conn)
}

/// The table a query reads (`FROM x`), without quotes: the target of copied INSERTs. The FROM of the
/// statement itself counts, not one in a comment, a string, a function (`EXTRACT(YEAR FROM d)`),
/// `IS DISTINCT FROM` or a subquery beside it. Reading from a subquery or a CTE gives the table
/// that one reads.
pub fn first_table(sql: &str, engine: &str) -> Option<String> {
    let toks: Vec<Tok> = tokens_gap(sql, engine).into_iter().map(|t| t.0).filter(|t| !matches!(t, Tok::Comment(_))).collect();
    let word = |i: usize| match toks.get(i) {
        Some(Tok::Word(w)) => w.to_lowercase(),
        _ => String::new(),
    };
    // FROMs of statements: (the token after it, depth in parentheses); CTEs: (name, its token).
    let mut froms: Vec<(usize, usize)> = vec![];
    let mut ctes: Vec<(String, usize)> = vec![];
    // For each open parenthesis: it holds a statement, whose CTEs are being listed, and the next
    // name is one. The first entry is the statement itself.
    let mut open = vec![(true, false, false)];
    for (i, t) in toks.iter().enumerate() {
        let depth = open.len() - 1;
        let (stmt, listing, naming) = &mut open[depth];
        match t {
            Tok::Punct('(') => open.push((false, false, false)),
            Tok::Punct(')') if depth > 0 => {
                open.pop();
            }
            Tok::Punct(',') if *listing => *naming = true,
            Tok::Word(_) | Tok::Str(_) if *naming => {
                if word(i) != "recursive" {
                    *naming = false;
                    ctes.push((if let Tok::Word(w) | Tok::Str(w) = t { unquote(w).to_lowercase() } else { String::new() }, i));
                }
            }
            Tok::Word(w) => match w.to_lowercase().as_str() {
                "with" if i == 0 || toks[i - 1] == Tok::Punct('(') => (*stmt, *listing, *naming) = (true, true, true),
                "select" | "insert" | "update" | "delete" | "values" => (*stmt, *listing) = (true, false),
                "from" if *stmt && (i == 0 || word(i - 1) != "distinct") => froms.push((i + 1, depth)),
                _ => {}
            },
            _ => {}
        }
    }
    // The end of the group whose `(` is token `k`.
    let close = |k: usize| {
        let mut depth = 0;
        for (i, t) in toks.iter().enumerate().skip(k) {
            match t {
                Tok::Punct('(') => depth += 1,
                Tok::Punct(')') => depth -= 1,
                _ => {}
            }
            if depth == 0 {
                return i;
            }
        }
        toks.len()
    };
    let (mut from, mut to) = (0, toks.len() + 1);
    // Each step goes into a subquery or a CTE; a recursive one could go round for ever.
    for _ in 0..=froms.len() {
        let at = froms.iter().filter(|f| from < f.0 && f.0 < to).min_by_key(|f| f.1)?.0;
        let mut k = at;
        while toks.get(k) == Some(&Tok::Punct('(')) || word(k) == "lateral" || engine.starts_with("postgres") && word(k) == "only" {
            k += 1;
        }
        if matches!(word(k).as_str(), "select" | "with" | "values") {
            (from, to) = (at, close(at + usize::from(word(at) == "lateral")));
            continue;
        }
        // The parts of the name: words (they may hold dots), quoted names, dots.
        let (mut parts, mut more): (Vec<String>, bool) = (vec![], true);
        loop {
            match toks.get(k) {
                Some(Tok::Word(w)) if more && !w.starts_with(['@', ':']) => {
                    parts.extend(w.split('.').filter(|p| !p.is_empty()).map(str::to_string));
                    more = w.ends_with('.');
                }
                Some(Tok::Str(s)) if more && s.starts_with(['"', '`', '[']) => {
                    parts.push(unquote(s));
                    more = false;
                }
                Some(Tok::Op(o)) if o == "." && !more => more = true,
                _ => break,
            }
            k += 1;
        }
        let cte = ctes.iter().find(|c| parts.len() == 1 && c.0 == parts[0].to_lowercase());
        let Some(&(_, name)) = cte else { return (!parts.is_empty()).then(|| parts.join(".")) };
        let body = (name + 1..toks.len()).find(|&i| toks[i] == Tok::Punct('(') && matches!(word(i - 1).as_str(), "as" | "materialized"))?;
        (from, to) = (body, close(body));
    }
    None
}

/// A cell that is a whole number, exact.
fn whole(v: &Value) -> Option<i128> {
    match v {
        Value::Number(n) => n.as_i64().map(i128::from).or_else(|| n.as_u64().map(i128::from)),
        Value::String(s) => s.trim().parse().ok(),
        _ => None,
    }
}

/// From here on not every whole number has an f64 of its own.
const F64_EXACT: f64 = 9_007_199_254_740_992.0;

/// Orders grid cells: NULL first, then booleans, numbers and numeric text by value, other text
/// without case. (Strata sends the whole numbers an f64 cannot hold as text, in the same column as
/// the others.) A total order (the sort may panic otherwise).
pub fn cmp_cells(a: &Value, b: &Value) -> std::cmp::Ordering {
    let num = |v: &Value| match v {
        Value::Number(n) => Some(n.as_f64().unwrap_or(0.0)),
        Value::String(s) => s.trim().parse::<f64>().ok().filter(|f| f.is_finite()),
        _ => None,
    };
    let (p, q) = (num(a), num(b));
    let rank = |v: &Value, n: Option<f64>| match v {
        Value::Null => 0,
        Value::Bool(_) => 1,
        _ if n.is_some() => 2,
        Value::String(_) => 3,
        _ => 4,
    };
    match (a, b) {
        // Large whole numbers that share an f64: by their exact value.
        _ if p.is_some() && q.is_some() => {
            let (p, q) = (p.unwrap_or(0.0), q.unwrap_or(0.0));
            p.total_cmp(&q).then_with(|| if p.abs() >= F64_EXACT { whole(a).cmp(&whole(b)) } else { std::cmp::Ordering::Equal })
        }
        (Value::String(x), Value::String(y)) if p.is_none() && q.is_none() => x.to_lowercase().cmp(&y.to_lowercase()).then_with(|| x.cmp(y)),
        (Value::Bool(x), Value::Bool(y)) => x.cmp(y),
        _ => rank(a, p).cmp(&rank(b, q)).then_with(|| a.to_string().cmp(&b.to_string())),
    }
}

/// Sorts result rows (JSON arrays) by (column, descending) keys, in the grid, without a query. The
/// keys name columns as `unique_names` does, so the second `id` of a join can be sorted too.
pub fn sort_rows(cols: &[String], rows: &mut [Value], sort: &[(String, bool)]) {
    let cols = unique_names(cols);
    let keys: Vec<(usize, bool)> = sort.iter().filter_map(|(c, d)| cols.iter().position(|x| x == c).map(|i| (i, *d))).collect();
    if keys.is_empty() {
        return;
    }
    rows.sort_by(|a, b| {
        for &(i, desc) in &keys {
            let o = cmp_cells(&a[i], &b[i]);
            let o = if desc { o.reverse() } else { o };
            if o.is_ne() {
                return o;
            }
        }
        std::cmp::Ordering::Equal
    });
}

// ---------- formatter ----------

const KEYWORDS: &[&str] = &[
    "select", "from", "where", "and", "or", "not", "in", "is", "null", "like", "between", "exists", "as", "on", "join", "left", "right", "inner", "outer", "full", "cross", "group", "by", "order", "having", "limit", "offset", "union", "all", "distinct", "insert", "into", "values", "update", "set", "delete", "create", "table", "alter",
    "drop", "index", "view", "primary", "key", "foreign", "references", "default", "case", "when", "then", "else", "end", "asc", "desc", "with", "returning", "count", "sum", "avg", "min", "max", "true", "false", "add", "column", "constraint", "unique", "if", "using", "natural", "except", "intersect", "explain", "analyze", "describe", "show", "truncate",
    "replace", "ignore", "duplicate", "lateral", "over", "partition", "window", "cast", "coalesce", "interval", "date", "now", "rows", "range", "unsigned", "auto_increment", "engine", "charset", "collate", "varchar", "int", "bigint", "text", "boolean", "timestamp", "datetime", "decimal", "float", "double", "json", "jsonb", "serial",
];

#[derive(Debug, PartialEq)]
enum Tok {
    Word(String),
    Str(String),
    Comment(String),
    Punct(char),
    Op(String),
}

/// The end (exclusive) of the quoted text that starts at `c[i]` for the formatter: a doubled quote
/// stays inside (`'it''s'`), and so does a backslash-escaped one where `engine` reads it so (see
/// `quote_end`; elsewhere `'C:\'` is a whole string). `[…]` (SQL Server names) ends at `]`, with `]]`
/// inside; in PostgreSQL it is a subscript or an array. Unclosed: the end.
fn fmt_quote_end(c: &[char], i: usize, engine: &str) -> usize {
    quote_close(c, i, engine).map_or(c.len(), |e| e.min(c.len()))
}

/// `fmt_quote_end`, `None` when the quote is never closed.
fn quote_close(c: &[char], i: usize, engine: &str) -> Option<usize> {
    if c[i] == '[' && engine.starts_with("postgres") {
        return bracket_close(c, i, engine);
    }
    let close = if c[i] == '[' { ']' } else { c[i] };
    let e_str = e_string(c, i, engine);
    let bs = matches!(c[i], '\'' | '"') && bs_escapes(engine) || e_str;
    let mut j = i + 1;
    while j < c.len() {
        if bs && c[j] == '\\' {
            j += 2;
        } else if c[j] == close {
            if c.get(j + 1) == Some(&close) {
                j += 2;
            } else if let Some(k) = e_goes_on(c, j + 1).filter(|_| e_str) {
                j = k;
            } else {
                return Some(j + 1);
            }
        } else {
            j += 1;
        }
    }
    None
}

/// The end (exclusive) of a PostgreSQL `[…]` at `c[i]`: brackets nest, and a `]` in a string or a
/// comment closes nothing (`ARRAY['x]  y']`).
fn bracket_close(c: &[char], i: usize, engine: &str) -> Option<usize> {
    let (mut depth, mut j) = (0, i);
    while j < c.len() {
        match c[j] {
            '\'' | '"' => {
                j = quote_close(c, j, engine)?;
                continue;
            }
            '-' if c.get(j + 1) == Some(&'-') => {
                while j < c.len() && !line_end(c[j], engine) {
                    j += 1;
                }
                continue;
            }
            '[' => depth += 1,
            ']' => {
                depth -= 1;
                if depth == 0 {
                    return Some(j + 1);
                }
            }
            _ => {}
        }
        j += 1;
    }
    None
}

/// The end (exclusive) of a PostgreSQL `$tag$ … $tag$` body starting at `c[i]` (a `$`), or `None`
/// when this `$` does not open one (`$1` parameters, `$` inside a name).
fn dollar_end(c: &[char], i: usize) -> Option<usize> {
    if c.get(i + 1).is_some_and(|d| d.is_ascii_digit()) {
        return None;
    }
    let mut j = i + 1;
    while j < c.len() && (c[j].is_alphanumeric() || c[j] == '_') {
        j += 1;
    }
    if c.get(j) != Some(&'$') {
        return None;
    }
    let tag = &c[i..=j];
    let mut k = j + 1;
    while k + tag.len() <= c.len() {
        if &c[k..k + tag.len()] == tag {
            return Some(k + tag.len());
        }
        k += 1;
    }
    Some(c.len())
}

/// The delimiter a mysql client `DELIMITER //` line starting at `c[i]` sets: the line holds only
/// spaces before it, and the word is followed by a space and the new end.
fn delimiter_line(c: &[char], i: usize) -> Option<String> {
    // The cheap tests first: this runs at every token.
    if !matches!(c.get(i), Some('d' | 'D')) || word_at(c, i) != "delimiter" {
        return None;
    }
    let e = word_end(c, i);
    let line_start = c[..i].iter().rev().take_while(|x| **x != '\n').all(|x| *x == ' ' || *x == '\t');
    if !line_start || !c.get(e).is_some_and(|x| *x == ' ' || *x == '\t') {
        return None;
    }
    let d: String = c[e..].iter().skip_while(|x| **x == ' ' || **x == '\t').take_while(|x| !x.is_whitespace()).collect();
    (!d.is_empty()).then_some(d)
}

/// The end (exclusive) of the operator that starts at `c[i]`. A space inside one breaks the query, and
/// so does joining two.
fn op_end(c: &[char], i: usize, pg: bool) -> usize {
    // Not into a comment that starts right after an operator (`=--x`, `*/*`).
    let comment = |j: usize| c[j] == '-' && c.get(j + 1) == Some(&'-') || c[j] == '/' && c.get(j + 1) == Some(&'*');
    let run = |ok: &dyn Fn(char) -> bool| i + 1 + (i + 1..c.len()).take_while(|&j| ok(c[j]) && !comment(j)).count();
    let set = |x: char| "+-*/<>=~!@#%^&|?".contains(x);
    if pg && set(c[i]) {
        // PostgreSQL's own rule (extensions add operators): as long as it goes, but one that ends
        // with + or - must hold one of these other characters (`a=-1` is `=` and `-`).
        let mut e = run(&set);
        if !c[i..e].iter().any(|x| "~!@#%^&|?".contains(*x)) {
            while e > i + 1 && matches!(c[e - 1], '+' | '-') {
                e -= 1;
            }
        }
        return e;
    }
    // The longest first.
    const OPS: [&str; 25] = ["->>", "<=>", "->", "<=", ">=", "<>", "!=", "!<", "!>", "==", "<<", ">>", "||", "&&", ":=", "::", "+=", "-=", "*=", "/=", "%=", "&=", "^=", "|=", "=>"];
    if let Some(o) = OPS.iter().find(|o| o.chars().enumerate().all(|(k, x)| c.get(i + k) == Some(&x))) {
        return i + o.len();
    }
    // `//` or `%%` as a mysql client delimiter, `??` as a placeholder.
    if c[i] == '.' { i + 1 } else { run(&|x| x == c[i]) }
}

/// Tokens of SQL for the formatter, each with whether whitespace came before it in the source.
/// Strings, quoted names, comments and `$tag$` bodies are kept whole and verbatim, as `engine`
/// reads them.
fn tokens_gap(s: &str, engine: &str) -> Vec<(Tok, bool)> {
    let c: Vec<char> = s.chars().collect();
    let n = c.len();
    let mut out = vec![];
    let mut i = 0;
    let mut gap = false;
    let pg = engine.starts_with("postgres");
    let push = |out: &mut Vec<(Tok, bool)>, t: Tok, gap: &mut bool| {
        out.push((t, *gap));
        *gap = false;
    };
    while i < n {
        let ch = c[i];
        if ch.is_whitespace() {
            gap = true;
            i += 1;
        } else if ch == '-' && c.get(i + 1) == Some(&'-') || ch == '#' && !pg {
            // A `#` is a MySQL comment (or starts a SQL Server `#temp` name): kept verbatim to the
            // end of its line. In PostgreSQL it is an operator: a string after it may go on in the
            // next line.
            let st = i;
            while i < n && !line_end(c[i], engine) {
                i += 1;
            }
            push(&mut out, Tok::Comment(c[st..i].iter().collect::<String>().trim_end().to_string()), &mut gap);
        } else if ch == '/' && c.get(i + 1) == Some(&'*') {
            let st = i;
            i = comment_end(&c, i, engine).unwrap_or(n);
            push(&mut out, Tok::Comment(c[st..i].iter().collect()), &mut gap);
        } else if matches!(ch, '\'' | '"' | '`' | '[') {
            let st = i;
            i = fmt_quote_end(&c, i, engine);
            push(&mut out, Tok::Str(c[st..i].iter().collect()), &mut gap);
        } else if ch == '$' && dollar_end(&c, i).is_some() {
            let st = i;
            i = dollar_end(&c, i).unwrap_or(n);
            push(&mut out, Tok::Str(c[st..i].iter().collect()), &mut gap);
        } else if delimiter_line(&c, i).is_some() {
            // A mysql client `DELIMITER //` line stays whole, on a line of its own.
            let st = i;
            while i < n && c[i] != '\n' {
                i += 1;
            }
            push(&mut out, Tok::Comment(c[st..i].iter().collect::<String>().trim_end().to_string()), &mut gap);
        } else if ch.is_alphanumeric() || ch == '_' || ch == '$' || ch == '@' && !pg || ch == ':' && c.get(i + 1).is_some_and(|x| x.is_alphabetic()) {
            let st = i;
            i += 1;
            // MySQL and SQL Server `@@version`.
            if ch == '@' && c.get(i) == Some(&'@') {
                i += 1;
            }
            let num = ch.is_ascii_digit();
            while i < n && (c[i].is_alphanumeric() || c[i] == '_' || c[i] == '$' || c[i] == '.' || num && matches!(c[i], '+' | '-') && matches!(c[i - 1], 'e' | 'E') && c.get(i + 1).is_some_and(|d| d.is_ascii_digit())) {
                i += 1;
            }
            // E'…' (PostgreSQL escapes), N'…' (national), X'…' / B'…' (hex, bits): one string; a
            // space between would change what it is.
            if i - st == 1 && c.get(i) == Some(&'\'') && matches!(ch, 'e' | 'E' | 'n' | 'N' | 'x' | 'X' | 'b' | 'B') {
                i = fmt_quote_end(&c, i, engine);
                push(&mut out, Tok::Str(c[st..i].iter().collect()), &mut gap);
            } else if pg && i - st == 1 && matches!(ch, 'u' | 'U') && c.get(i) == Some(&'&') && matches!(c.get(i + 1), Some('\'' | '"')) {
                // U&'\0041' (Unicode escapes): one string too.
                i = fmt_quote_end(&c, i + 1, engine);
                push(&mut out, Tok::Str(c[st..i].iter().collect()), &mut gap);
            } else {
                push(&mut out, Tok::Word(c[st..i].iter().collect()), &mut gap);
            }
        } else if "(),;".contains(ch) {
            push(&mut out, Tok::Punct(ch), &mut gap);
            i += 1;
        } else {
            let st = i;
            i = op_end(&c, i, pg);
            push(&mut out, Tok::Op(c[st..i].iter().collect()), &mut gap);
        }
    }
    out
}

#[cfg(test)]
fn tokens(s: &str, engine: &str) -> Vec<Tok> {
    tokens_gap(s, engine).into_iter().map(|t| t.0).collect()
}

/// Formats SQL: keywords upper case, one clause per line, select lists and AND/OR conditions
/// indented. Text inside parentheses stays on its line.
pub fn format_sql(sql: &str, engine: &str) -> String {
    let (toks, gaps): (Vec<Tok>, Vec<bool>) = tokens_gap(sql, engine).into_iter().unzip();
    let is_kw = |w: &str| KEYWORDS.contains(&w.to_lowercase().as_str());
    let up = |w: &str| if is_kw(w) { w.to_uppercase() } else { w.to_string() };
    let word = |i: usize| match toks.get(i) {
        Some(Tok::Word(w)) => w.to_lowercase(),
        _ => String::new(),
    };
    let mut out = String::new();
    let mut depth = 0i32;
    let mut clause = String::new();
    let mut i = 0;
    let mut need_space = false;
    // The statement end set by a mysql client `DELIMITER` line.
    let mut delim = ";".to_string();
    // Text that would start a comment if written right after `out` (`-` then `-1`, `/` then `*`).
    let would_comment = |out: &str, s: &str| out.ends_with('-') && s.starts_with('-') || out.ends_with('/') && s.starts_with('*');
    let nl = |out: &mut String| {
        while out.ends_with(' ') {
            out.pop();
        }
        if !out.is_empty() && !out.ends_with('\n') {
            out.push('\n');
        }
    };
    while i < toks.len() {
        match &toks[i] {
            Tok::Word(w) => {
                let lw = w.to_lowercase();
                let two = format!("{lw} {}", word(i + 1));
                let starts = depth == 0
                    && (matches!(lw.as_str(), "select" | "from" | "where" | "having" | "limit" | "offset" | "values" | "set" | "returning" | "union" | "except" | "intersect" | "update" | "delete" | "insert" | "with")
                        || matches!(two.as_str(), "group by" | "order by")
                        || (matches!(lw.as_str(), "left" | "right" | "inner" | "outer" | "full" | "cross" | "natural") && (word(i + 1) == "join" || word(i + 2) == "join"))
                        || (lw == "join" && !matches!(word(i.wrapping_sub(1)).as_str(), "left" | "right" | "inner" | "outer" | "full" | "cross" | "natural")));
                // DELETE FROM / INSERT INTO keep FROM / INTO on the same line.
                let joined = depth == 0 && lw == "from" && clause == "delete";
                if starts && !joined {
                    nl(&mut out);
                    clause = lw.clone();
                    if two == "group by" || two == "order by" {
                        out.push_str(&format!("{} BY", lw.to_uppercase()));
                        i += 2;
                        need_space = true;
                        continue;
                    }
                    out.push_str(&up(w));
                    if lw == "select" {
                        // SELECT DISTINCT stays together.
                        if word(i + 1) == "distinct" {
                            out.push_str(" DISTINCT");
                            i += 1;
                        }
                        out.push_str("\n  ");
                        need_space = false;
                    } else {
                        need_space = true;
                    }
                    i += 1;
                    continue;
                }
                if depth == 0 && matches!(lw.as_str(), "and" | "or") && matches!(clause.as_str(), "where" | "having") && !(lw == "and" && toks[..i].iter().rev().take(4).any(|t| matches!(t, Tok::Word(x) if x.eq_ignore_ascii_case("between")))) {
                    nl(&mut out);
                    out.push_str("  ");
                    out.push_str(&lw.to_uppercase());
                    need_space = true;
                    i += 1;
                    continue;
                }
                if depth == 0 && lw == "on" && clause.ends_with("join") || depth == 0 && lw == "on" && (clause == "join" || clause.starts_with("left") || clause.starts_with("inner") || clause.starts_with("right") || clause.starts_with("full") || clause.starts_with("cross")) {
                    nl(&mut out);
                    out.push_str("  ON");
                    need_space = true;
                    i += 1;
                    continue;
                }
                // `'u'@localhost`, `root@localhost`: one account name.
                let account = w.starts_with('@') && !gaps[i] && i > 0 && matches!(&toks[i - 1], Tok::Str(_) | Tok::Word(_));
                if need_space && !account {
                    out.push(' ');
                }
                // A table name stays as written, even one that reads like a keyword (`FROM date`):
                // MySQL on Linux compares table names with case.
                let named = matches!(word(i.wrapping_sub(1)).as_str(), "from" | "join" | "into" | "update" | "table") && !matches!(lw.as_str(), "if" | "lateral" | "only" | "select" | "values" | "set" | "ignore" | "not");
                out.push_str(&if named { w.clone() } else { up(w) });
                need_space = true;
            }
            Tok::Op(s) if s == "::" || s == "." => {
                // Casts (`x::int`) and name parts (`"s"."t"`) stay together.
                while out.ends_with(' ') {
                    out.pop();
                }
                out.push_str(s);
                need_space = false;
            }
            Tok::Str(s) | Tok::Op(s) => {
                // `a.*`, `t.\`col\`` and `arr[1]` (written without a space) stay together.
                let glued = out.ends_with('.') || !gaps[i] && i > 0 && (s.starts_with('[') || matches!(&toks[i], Tok::Str(_)) && matches!(&toks[i - 1], Tok::Word(w) if w == "@"));
                // Two operators (`- @x`) would become another one.
                let two = matches!(&toks[i], Tok::Op(_)) && matches!(i.checked_sub(1).map(|k| &toks[k]), Some(Tok::Op(o)) if o != "." && o != "::");
                if (need_space || two) && !glued || would_comment(&out, s) {
                    out.push(' ');
                }
                out.push_str(s);
                if delim != ";" && *s == delim {
                    // The end of a statement under `DELIMITER //`.
                    out.push_str("\n\n");
                    clause.clear();
                    need_space = false;
                    i += 1;
                    continue;
                }
                // A sign (`= -1`, `(-x`): the number follows it directly.
                let sign = matches!(&toks[i], Tok::Op(o) if o == "-" || o == "+")
                    && match i.checked_sub(1).map(|k| &toks[k]) {
                        None | Some(Tok::Op(_)) | Some(Tok::Punct('(' | ',')) => true,
                        Some(Tok::Word(w)) => is_kw(w) && !matches!(w.to_lowercase().as_str(), "count" | "sum" | "avg" | "min" | "max" | "now" | "date" | "rows" | "key" | "text" | "json" | "true" | "false" | "null" | "end"),
                        _ => false,
                    };
                need_space = !sign;
            }
            Tok::Comment(s) if s.get(..9).is_some_and(|w| w.eq_ignore_ascii_case("delimiter")) => {
                // `DELIMITER //` on a line of its own; the statements after it end with `//`.
                nl(&mut out);
                out.push_str(s);
                out.push('\n');
                delim = s[9..].split_whitespace().next().unwrap_or(";").to_string();
                clause.clear();
                need_space = false;
            }
            Tok::Comment(s) => {
                if need_space || would_comment(&out, s) {
                    out.push(' ');
                }
                out.push_str(s);
                if s.starts_with("--") || s.starts_with('#') {
                    out.push('\n');
                    need_space = false;
                } else {
                    need_space = true;
                }
            }
            Tok::Punct('(') => {
                if need_space && !matches!(toks.get(i.wrapping_sub(1)), Some(Tok::Word(w)) if !KEYWORDS.contains(&w.to_lowercase().as_str()) || matches!(w.to_lowercase().as_str(), "count" | "sum" | "avg" | "min" | "max" | "coalesce" | "cast" | "now" | "exists" | "in" | "values")) || matches!(toks.get(i.wrapping_sub(1)), Some(Tok::Word(w)) if matches!(w.to_lowercase().as_str(), "in" | "values" | "exists" | "as" | "on" | "and" | "or" | "from" | "join" | "where" | "not"))
                {
                    out.push(' ');
                }
                out.push('(');
                depth += 1;
                need_space = false;
            }
            Tok::Punct(')') => {
                depth = (depth - 1).max(0);
                out.push(')');
                need_space = true;
            }
            Tok::Punct(',') => {
                out.push(',');
                if depth == 0 && clause == "select" {
                    out.push_str("\n  ");
                    need_space = false;
                } else {
                    need_space = true;
                }
            }
            // Part of a delimiter like `;;`: written as it is, no statement ends here.
            Tok::Punct(';') if delim.contains(';') && delim != ";" => {
                out.push(';');
                need_space = true;
            }
            Tok::Punct(';') => {
                while out.ends_with(' ') {
                    out.pop();
                }
                out.push_str(";\n\n");
                clause.clear();
                need_space = false;
            }
            Tok::Punct(c) => {
                out.push(*c);
                need_space = true;
            }
        }
        i += 1;
    }
    let mut s = out.trim_end().to_string();
    s.push('\n');
    s
}

// ---------- completion ----------

/// Names the query editor completes: (text, kind) where kind is "keyword", "table" or "column".
pub fn completion_words(tables: &[Value]) -> Vec<(String, &'static str)> {
    let mut out: Vec<(String, &'static str)> = vec![];
    // A set: looking through the list was slow with thousands of columns.
    let mut seen = std::collections::HashSet::new();
    for t in tables {
        if let Some(n) = t["table"]["name"].as_str() {
            out.push((n.to_string(), "table"));
        }
        for c in t["columns"].as_array().into_iter().flatten() {
            if let Some(n) = c["name"].as_str() {
                if seen.insert(n) {
                    out.push((n.to_string(), "column"));
                }
            }
        }
    }
    for k in KEYWORDS {
        out.push((k.to_uppercase(), "keyword"));
    }
    out
}

/// Columns of a table (for `table.` and `alias.` completion).
fn columns_of(tables: &[Value], table: &str) -> Vec<(String, &'static str)> {
    tables
        .iter()
        .find(|t| t["table"]["name"].as_str().is_some_and(|n| n.eq_ignore_ascii_case(table)))
        .and_then(|t| t["columns"].as_array())
        .map(|c| c.iter().filter_map(|c| c["name"].as_str().map(|n| (n.to_string(), "column"))).collect())
        .unwrap_or_default()
}

/// A quoted name without its quotes (`"a""b"` → `a"b`, `[x]` → `x`); other text as it is.
fn unquote(s: &str) -> String {
    let c: Vec<char> = s.chars().collect();
    let close = match c.first() {
        Some('"') => '"',
        Some('`') => '`',
        Some('[') => ']',
        _ => return s.to_string(),
    };
    if c.len() < 2 || c[c.len() - 1] != close {
        return s.to_string();
    }
    let d = format!("{close}{close}");
    c[1..c.len() - 1].iter().collect::<String>().replace(&d, &close.to_string())
}

/// How the completion reads quotes for `engine`: where it is not an SQL one (JSON in the Elasticsearch
/// console, the MongoDB shell) or not known, a backslash is an escape, as in MySQL.
fn text_engine(engine: &str) -> &str {
    if engine.starts_with("postgres") || matches!(engine, "sqlite" | "mssql" | "sqlserver") { engine } else { "mysql" }
}

/// `FROM orders o` / `JOIN users AS u` / `FROM a x, b y` / `FROM "app"."Users" u`: alias → table
/// (the last part of the name, without quotes), keys in lower case. Names inside strings and
/// comments are not read.
fn aliases(sql: &str, engine: &str) -> HashMap<String, String> {
    let toks: Vec<Tok> = tokens_gap(sql, text_engine(engine)).into_iter().map(|t| t.0).filter(|t| !matches!(t, Tok::Comment(_))).collect();
    let lower = |t: Option<&Tok>| match t {
        Some(Tok::Word(w)) => w.to_lowercase(),
        _ => String::new(),
    };
    let mut m = HashMap::new();
    let mut i = 0;
    while i < toks.len() {
        if !matches!(lower(toks.get(i)).as_str(), "from" | "join" | "update" | "into") {
            i += 1;
            continue;
        }
        i += 1;
        // `FROM a x, b y`: each name of the list.
        loop {
            // A name: words, quoted parts and dots (`"app"."Users"`, `shop.users`).
            let mut last: Option<String> = None;
            let mut more = true;
            while more {
                let part = match toks.get(i) {
                    Some(Tok::Word(w)) if last.is_some() || !KEYWORDS.contains(&w.to_lowercase().as_str()) => {
                        // `shop.users` is one word; `shop.` before a quoted part ends with the dot.
                        more = w.ends_with('.');
                        w.trim_end_matches('.').rsplit('.').next().unwrap_or("").to_string()
                    }
                    Some(Tok::Str(s)) if !s.starts_with('\'') => {
                        more = false;
                        unquote(s)
                    }
                    _ => break,
                };
                last = Some(part);
                i += 1;
                if !more && matches!(toks.get(i), Some(Tok::Op(o)) if o == ".") {
                    more = true;
                    i += 1;
                }
            }
            let Some(t) = last.filter(|t| !t.is_empty()) else { break };
            m.insert(t.to_lowercase(), t.clone());
            if lower(toks.get(i)) == "as" {
                i += 1;
            }
            let alias = match toks.get(i) {
                Some(Tok::Word(a)) if !KEYWORDS.contains(&a.to_lowercase().as_str()) && !a.contains('.') => Some(a.to_lowercase()),
                Some(Tok::Str(a)) if !a.starts_with('\'') => Some(unquote(a).to_lowercase()),
                _ => None,
            };
            if let Some(a) = alias {
                m.insert(a, t);
                i += 1;
            }
            if matches!(toks.get(i), Some(Tok::Punct(','))) {
                i += 1;
            } else {
                break;
            }
        }
    }
    m
}

/// The table or alias written before the `.` at char `dot` (`u.`, `"Users".`, `` `t`. ``,
/// `[x].`), lower case; `None` when there is no name there.
fn owner_before(c: &[char], dot: usize) -> Option<String> {
    let end = dot;
    let last = *c.get(end.checked_sub(1)?)?;
    let open = match last {
        '"' => Some('"'),
        '`' => Some('`'),
        ']' => Some('['),
        _ => None,
    };
    let name: String = match open {
        Some(o) => {
            let st = c[..end - 1].iter().rposition(|x| *x == o)?;
            c[st + 1..end - 1].iter().collect()
        }
        None => {
            let mut q = end;
            while q > 0 && (c[q - 1].is_alphanumeric() || c[q - 1] == '_' || c[q - 1] == '$') {
                q -= 1;
            }
            c[q..end].iter().collect()
        }
    };
    (!name.is_empty()).then(|| name.to_lowercase())
}

/// Whether char `pos` is inside a single-quoted string or a comment (`--`, `/* */`), where the
/// editor offers no completion (Enter there must stay a new line). Double-quoted and backquoted
/// text counts as code: they hold names (and JSON keys in the Elasticsearch console).
fn in_text_or_comment(c: &[char], pos: usize, engine: &str) -> bool {
    let engine = text_engine(engine);
    let pos = pos.min(c.len());
    let mut i = 0;
    while i < pos {
        let ch = c[i];
        if ch == '-' && c.get(i + 1) == Some(&'-') {
            // To the end of the line; the cursor just before the line break is still in it.
            let end = c[i..].iter().position(|x| line_end(*x, engine)).map_or(c.len(), |k| i + k);
            if pos <= end {
                return true;
            }
            i = end;
        } else if ch == '/' && c.get(i + 1) == Some(&'*') {
            match comment_end(c, i, engine) {
                Some(e) if pos >= e => i = e,
                _ => return true,
            }
        } else if ch == '\'' {
            match quote_close(c, i, engine) {
                Some(e) if pos >= e => i = e,
                _ => return true,
            }
        } else if ch == '"' || ch == '`' {
            // Skipped (a `'` or `--` inside is not read), but the inside counts as code.
            match quote_close(c, i, engine) {
                Some(e) if pos >= e => i = e,
                _ => return false,
            }
        } else {
            i += 1;
        }
    }
    false
}

/// The completions for `word` from `pool`: names starting with it first (tables and columns before
/// keywords, shorter first), then names with a part (after `_`) starting with it. Not the word
/// itself, nothing twice, at most `max`. An empty word gives the whole pool when `all`.
#[cfg(test)]
fn suggest(pool: &[(String, &'static str)], word: &str, all: bool, max: usize) -> Vec<(String, &'static str)> {
    suggest_by(pool, word, all, max, &|_, _| false)
}

/// `suggest`, with the items `prefer` picks (the columns of the tables the statement reads, or
/// tables after FROM / JOIN) ahead of the others in each group.
fn suggest_by(pool: &[(String, &'static str)], word: &str, all: bool, max: usize, prefer: &dyn Fn(&str, &str) -> bool) -> Vec<(String, &'static str)> {
    let lw = word.to_lowercase();
    if lw.is_empty() && !all {
        return vec![];
    }
    let mut head: Vec<(String, &'static str)> = vec![];
    let mut part: Vec<(String, &'static str)> = vec![];
    let mut seen = std::collections::HashSet::new();
    for (w, k) in pool {
        let l = w.to_lowercase();
        if l == lw {
            continue;
        }
        if l.starts_with(&lw) {
            if seen.insert(w) {
                head.push((w.clone(), k));
            }
        } else if !lw.is_empty() && l.split(['_', '.']).skip(1).any(|p| p.starts_with(&lw)) && seen.insert(w) {
            part.push((w.clone(), k));
        }
    }
    // With nothing typed (Ctrl+Space): tables, then columns, then keywords.
    let key = |(w, k): &(String, &'static str)| (usize::from(!prefer(w, k)), if lw.is_empty() { usize::from(*k != "table") } else { 0 } + usize::from(*k == "keyword"), w.chars().count());
    head.sort_by_key(key);
    part.sort_by_key(key);
    head.extend(part);
    head.truncate(max);
    head
}

/// What the editor offers at char `pos` of `c`: the start of the text the pick replaces and the
/// items. `table.` / `alias.` / `"Table".` give that table's columns; a dotted name that is no
/// known table (an Elasticsearch field like `title.k`) is matched whole against `words`. Nothing
/// inside a string or comment, nor for a number. `force` (Ctrl+Space): the list even for an
/// empty word.
fn completions(c: &[char], pos: usize, tables: &[Value], words: &[(String, &'static str)], force: bool, engine: &str) -> (usize, Vec<(String, &'static str)>) {
    let pos = pos.min(c.len());
    let mut st = pos;
    while st > 0 && (c[st - 1].is_alphanumeric() || c[st - 1] == '_') {
        st -= 1;
    }
    if in_text_or_comment(c, st, engine) || c.get(st).is_some_and(|x| x.is_ascii_digit()) {
        return (st, vec![]);
    }
    let word: String = c[st..pos].iter().collect();
    if st > 0 && c[st - 1] == '.' {
        let sql: String = c.iter().collect();
        if let Some(owner) = owner_before(c, st - 1) {
            let al = aliases(&sql, engine);
            let cols = columns_of(tables, al.get(&owner).map(String::as_str).unwrap_or(&owner));
            if !cols.is_empty() {
                // Columns keep their table order when nothing is typed yet.
                return (st, if word.is_empty() { cols.into_iter().take(COMPLETE_MAX).collect() } else { suggest_by(&cols, &word, true, COMPLETE_MAX, &|_, _| false) });
            }
        }
        // A dotted name: matched whole.
        let mut q = st - 1;
        while q > 0 && (c[q - 1].is_alphanumeric() || matches!(c[q - 1], '_' | '.')) {
            q -= 1;
        }
        let whole: String = c[q..pos].iter().collect();
        if q < st - 1 && words.iter().any(|(w, _)| w.contains('.')) {
            return (q, suggest_by(words, &whole, false, COMPLETE_MAX, &|_, _| false));
        }
        return (st, vec![]);
    }
    if word.is_empty() && !force {
        return (st, vec![]);
    }
    match complete_context(c, st, tables, engine) {
        Ctx::Tables => (st, suggest_by(words, &word, force, COMPLETE_MAX, &|_, k| k == "table")),
        Ctx::Columns(names) => (st, suggest_by(words, &word, force, COMPLETE_MAX, &|w, k| k == "column" && names.iter().any(|n| n.eq_ignore_ascii_case(w)))),
    }
}

/// What fits where the word starts: a table (after FROM, JOIN, INTO, UPDATE, TABLE, or a comma
/// in a FROM list), else a column of the tables the statement reads.
#[derive(Debug, PartialEq)]
enum Ctx {
    Tables,
    Columns(Vec<String>),
}

fn complete_context(c: &[char], st: usize, tables: &[Value], engine: &str) -> Ctx {
    // The statement around the word, so the tables of other statements do not count.
    let text: String = c.iter().collect();
    let (a, b) = statement_at(&text, st, engine).filter(|(a, _)| *a <= st).unwrap_or((0, c.len()));
    // The word before, skipping spaces.
    let mut k = st.min(c.len());
    while k > a && c[k - 1].is_whitespace() {
        k -= 1;
    }
    let mut w0 = k;
    while w0 > a && (c[w0 - 1].is_alphanumeric() || c[w0 - 1] == '_') {
        w0 -= 1;
    }
    let prev: String = c[w0..k].iter().collect::<String>().to_lowercase();
    if matches!(prev.as_str(), "from" | "join" | "into" | "update" | "table") {
        return Ctx::Tables;
    }
    // `FROM a, b|`: the word after a comma of a FROM list is a table too (the last clause
    // keyword before it is FROM).
    if k > a && c[k - 1] == ',' {
        let before: String = c[a..k].iter().collect::<String>().to_lowercase();
        let last_kw = ["from", "where", "select", "set", "on", "join", "group", "order", "having", "values", "by"].iter().filter_map(|kw| find_word_last(&before, kw).map(|p| (p, *kw))).max_by_key(|(p, _)| *p);
        if last_kw.is_some_and(|(_, kw)| kw == "from") {
            return Ctx::Tables;
        }
    }
    let stmt: String = c[a..b.min(c.len())].iter().collect();
    let mut names: Vec<String> = vec![];
    for t in aliases(&stmt, engine).into_values() {
        for (n, _) in columns_of(tables, &t) {
            if !names.contains(&n) {
                names.push(n);
            }
        }
    }
    Ctx::Columns(names)
}

/// The byte position of the last whole-word `kw` in `s` (both lower case).
fn find_word_last(s: &str, kw: &str) -> Option<usize> {
    let ident = |c: char| c.is_alphanumeric() || c == '_';
    s.rmatch_indices(kw).map(|(i, _)| i).find(|&i| !s[..i].chars().next_back().is_some_and(ident) && !s[i + kw.len()..].chars().next().is_some_and(ident))
}

/// `kit::elide` for monospace text.
fn kit_elide_mono(ui: &egui::Ui, text: &str, width: f32, size: f32) -> String {
    let font = egui::FontId::monospace(size);
    crate::kit::elide_with(text, width, |t| ui.fonts_mut(|f| f.layout_no_wrap(t.to_string(), font.clone(), Color32::WHITE).size().x))
}

#[derive(Default)]
pub struct Complete {
    /// The engine the editor's text is for (empty: not SQL), set by the caller.
    pub engine: String,
    open: bool,
    sel: usize,
    /// Char range of the word being completed.
    start: usize,
    end: usize,
    items: Vec<(String, &'static str)>,
    /// Ctrl+Space asked for the list (shown even for an empty word).
    force: bool,
    /// The selection moved with the keys: scroll it into view.
    scroll: bool,
}

/// How many completions the list holds (it scrolls past ~10).
const COMPLETE_MAX: usize = 60;

impl Complete {
    /// Call before drawing the editor: Ctrl+Space opens the list; when it is open, arrows and
    /// Page Up / Down move, Tab / Enter insert and Esc closes (the editor does not get those keys).
    pub fn keys(&mut self, ctx: &egui::Context, id: egui::Id, sql: &mut String) {
        if ctx.memory(|m| m.has_focus(id)) && ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::Space)) {
            self.force = true;
        }
        if !self.open || self.items.is_empty() {
            return;
        }
        // Left open when its tab was hidden: Enter and the arrows belong to what has the focus now.
        if !ctx.memory(|m| m.has_focus(id)) {
            self.open = false;
            return;
        }
        let (down, up, pg_down, pg_up, pick, esc) = ctx.input_mut(|i| {
            (
                i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowDown),
                i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowUp),
                i.consume_key(egui::Modifiers::NONE, egui::Key::PageDown),
                i.consume_key(egui::Modifiers::NONE, egui::Key::PageUp),
                i.consume_key(egui::Modifiers::NONE, egui::Key::Tab) || i.consume_key(egui::Modifiers::NONE, egui::Key::Enter),
                i.consume_key(egui::Modifiers::NONE, egui::Key::Escape),
            )
        });
        let n = self.items.len();
        if down {
            self.sel = (self.sel + 1) % n;
        }
        if up {
            self.sel = (self.sel + n - 1) % n;
        }
        if pg_down {
            self.sel = (self.sel + 8).min(n - 1);
        }
        if pg_up {
            self.sel = self.sel.saturating_sub(8);
        }
        self.scroll |= down || up || pg_down || pg_up;
        if esc {
            self.open = false;
        }
        if pick {
            self.insert(ctx, id, sql, self.sel);
        }
    }

    fn insert(&mut self, ctx: &egui::Context, id: egui::Id, sql: &mut String, k: usize) {
        let Some((w, _)) = self.items.get(k).cloned() else { return };
        let chars: Vec<char> = sql.chars().collect();
        let (a, b) = (self.start.min(chars.len()), self.end.min(chars.len()));
        *sql = chars[..a].iter().chain(w.chars().collect::<Vec<_>>().iter()).chain(chars[b..].iter()).collect();
        let pos = a + w.chars().count();
        if let Some(mut st) = egui::TextEdit::load_state(ctx, id) {
            st.cursor.set_char_range(Some(egui::text::CCursorRange::one(egui::text::CCursor::new(pos))));
            st.store(ctx, id);
        }
        self.open = false;
    }

    /// Call after drawing the editor: updates the list from the word at the cursor and draws it.
    pub fn after(&mut self, ui: &egui::Ui, p: &Palette, out: &egui::text_edit::TextEditOutput, id: egui::Id, sql: &mut String, tables: &[Value], words: &[(String, &'static str)]) {
        let Some(cur) = out.cursor_range else {
            self.open = false;
            return;
        };
        if !out.response.has_focus() {
            self.open = false;
            self.force = false;
            return;
        }
        let pos: usize = cur.primary.index.into();
        let force = std::mem::take(&mut self.force);
        if out.response.changed() || force {
            let chars: Vec<char> = sql.chars().collect();
            let (st, items) = completions(&chars, pos, tables, words, force, &self.engine);
            self.open = !items.is_empty();
            self.items = items;
            self.sel = 0;
            self.start = st;
            self.end = pos.min(chars.len());
        } else if self.open && (pos != self.end || cur.primary != cur.secondary) {
            // The cursor moved away (arrows, a click): the list no longer fits where it is.
            self.open = false;
        }
        if !self.open {
            return;
        }
        let r = out.galley.pos_from_cursor(cur.primary);
        // Under the line, or over it when there is no room: moved up by the window edge, the list
        // covered the line being typed.
        const ROW: f32 = 22.0;
        let height = self.items.len().min(10) as f32 * ROW + 36.0;
        let (top, bottom) = (out.galley_pos.y + r.top(), out.galley_pos.y + r.bottom());
        let screen = ui.ctx().content_rect();
        let above = bottom + 2.0 + height > screen.bottom() && top - 2.0 - height >= screen.top();
        let pos = egui::pos2(out.galley_pos.x + r.left(), if above { top - 2.0 } else { bottom + 2.0 });
        let pivot = if above { egui::Align2::LEFT_BOTTOM } else { egui::Align2::LEFT_TOP };
        let mut clicked = None;
        let scroll = std::mem::take(&mut self.scroll);
        egui::Area::new(id.with("complete")).order(egui::Order::Foreground).pivot(pivot).fixed_pos(pos).show(ui.ctx(), |ui| {
            egui::Frame::new().fill(p.bg).stroke(egui::Stroke::new(1.0, p.border)).corner_radius(6).inner_margin(4).shadow(ui.visuals().popup_shadow).show(ui, |ui| {
                ui.set_min_width(260.0);
                egui::ScrollArea::vertical().id_salt("complete-list").max_height(ROW * 10.0).auto_shrink([false, true]).show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    for (k, (w, kind)) in self.items.iter().enumerate() {
                        let (rr, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width().max(260.0), ROW), egui::Sense::click());
                        if k == self.sel {
                            ui.painter().rect_filled(rr, 4.0, p.sel);
                            if scroll {
                                ui.scroll_to_rect(rr, None);
                            }
                        } else if resp.hovered() {
                            ui.painter().rect_filled(rr, 4.0, p.bg3);
                        }
                        let (tag, col, what) = match *kind {
                            "table" => ("T", Color32::from_rgb(0x2f, 0x6f, 0xe4), "bảng"),
                            "column" => ("C", Color32::from_rgb(0x8a, 0x5c, 0xd6), "cột"),
                            _ => ("K", p.fg3, "từ khoá"),
                        };
                        // The letter readable on its tinted square in light and dark themes.
                        let ink = crate::theme::readable(col, p.bg, p.fg, 4.5);
                        let tr = egui::Rect::from_center_size(egui::pos2(rr.left() + 12.0, rr.center().y), egui::vec2(16.0, 16.0));
                        ui.painter().rect_filled(tr, 3.0, col.gamma_multiply(0.18));
                        ui.painter().text(tr.center(), egui::Align2::CENTER_CENTER, tag, egui::FontId::new(10.0, crate::theme::bold()), ink);
                        let kind_g = ui.painter().layout_no_wrap(crate::i18n::t(what).to_string(), egui::FontId::proportional(10.5), p.fg3);
                        let kind_w = kind_g.size().x;
                        ui.painter().galley(egui::pos2(rr.right() - 6.0 - kind_w, rr.center().y - kind_g.size().y / 2.0), kind_g, p.fg3);
                        // Long names are cut to the room left of the kind.
                        let room = (rr.width() - 26.0 - kind_w - 14.0).max(20.0);
                        let shown = kit_elide_mono(ui, w, room, 12.5);
                        ui.painter().text(egui::pos2(rr.left() + 26.0, rr.center().y), egui::Align2::LEFT_CENTER, &shown, egui::FontId::monospace(12.5), p.fg);
                        let resp = if shown != *w { resp.on_hover_text(w) } else { resp };
                        if resp.clicked() {
                            clicked = Some(k);
                        }
                    }
                });
                ui.label(RichText::new(crate::i18n::t("↑↓ chọn · Tab/Enter chèn · Esc đóng · Ctrl+Space mở lại")).size(10.5).color(p.fg3));
            });
        });
        if let Some(k) = clicked {
            self.insert(ui.ctx(), id, sql, k);
        }
    }
}

// ---------- EXPLAIN ----------

/// The EXPLAIN statement that returns a plan this module can draw, for an engine.
pub fn explain_sql(engine: &str, q: &str) -> Option<String> {
    let q = q.trim().trim_end_matches(';').trim_end();
    // A statement that is already a plain EXPLAIN gets its plan drawn instead of an error for
    // `EXPLAIN EXPLAIN`. One with ANALYZE stays as it is: it would run the statement.
    static PLAIN: OnceLock<regex::Regex> = OnceLock::new();
    let re = PLAIN.get_or_init(|| regex::Regex::new(r"(?is)^explain\b\s*(?:query\s+plan\b|format\s*=\s*\w+|\([^)]*\))?\s*").unwrap());
    let q = match re.find(q) {
        Some(m) => {
            let rest = &q[m.end()..];
            let next = rest.split(|c: char| !c.is_alphanumeric() && c != '_').next().unwrap_or("").to_lowercase();
            let analyze = m.as_str().to_lowercase().contains("analy");
            if analyze || rest.is_empty() || matches!(next.as_str(), "analyze" | "analyse" | "verbose" | "extended" | "partitions" | "format" | "query") {
                q
            } else {
                rest
            }
        }
        None => q,
    };
    match engine {
        "mysql" | "mariadb" => Some(format!("EXPLAIN FORMAT=JSON {q}")),
        "postgres" | "postgresql" => Some(format!("EXPLAIN (FORMAT JSON) {q}")),
        "sqlite" => Some(format!("EXPLAIN QUERY PLAN {q}")),
        _ => None,
    }
}

#[derive(Default, Debug)]
pub struct PlanNode {
    pub title: String,
    pub detail: Vec<(String, String)>,
    /// 0..1: this step's own share of the total cost (without the steps under it), for the bar.
    pub weight: f32,
    /// Reads every row of a table.
    pub warn: bool,
    /// Other things worth a look: Vietnamese source texts for `i18n::t` (a sort or a temporary
    /// table without an index).
    pub notes: Vec<&'static str>,
    /// The engine's cost for this step with the steps under it, when it gives one.
    pub cost: Option<f64>,
    pub children: Vec<PlanNode>,
}

/// Note of a plan step that sorts or groups without an index.
const NOTE_SORT: &str = "sắp xếp / nhóm không dùng index";
/// Note of a plan step that builds a temporary table.
const NOTE_TEMP: &str = "dùng bảng tạm";
/// Note of a plan step (EXPLAIN ANALYZE) whose real row count is far from the estimate.
const NOTE_ESTIMATE: &str = "ước lượng số dòng lệch xa thực tế";
/// Note of a sort that did not fit in memory (EXPLAIN ANALYZE).
const NOTE_DISK: &str = "sắp xếp tràn ra đĩa";

/// What to do about a note of a plan step, shown on hover.
fn note_tip(note: &str) -> &'static str {
    match note {
        NOTE_ESTIMATE => "Thống kê của bảng có thể đã cũ: chạy ANALYZE cho bảng rồi xem lại kế hoạch",
        NOTE_DISK => "Dữ liệu sắp xếp không vừa bộ nhớ: thêm index theo thứ tự cần, hoặc tăng work_mem",
        NOTE_TEMP => "Kết quả trung gian được ghi ra bảng tạm: lọc bớt dòng trước, hoặc thêm index cho cột nhóm",
        _ => "Một index đúng các cột sắp xếp / nhóm, theo đúng thứ tự, giúp bỏ được bước này",
    }
}

/// The planner's row estimate is off by 10× or more (and by at least 100 rows): statistics may
/// be stale (ANALYZE the table) or the condition is hard to estimate. Only with EXPLAIN ANALYZE.
fn pg_misestimate(plan: Option<f64>, actual: Option<f64>) -> bool {
    let (Some(p), Some(a)) = (plan, actual) else { return false };
    let (lo, hi) = (p.min(a).max(1.0), p.max(a));
    hi - lo >= 100.0 && hi / lo >= 10.0
}

/// The step that costs the most on its own (its title and share), for the plan summary; `None`
/// when no step has a cost share.
pub fn plan_hottest(n: &PlanNode) -> Option<(&str, f32)> {
    let mut best: Option<(&str, f32)> = (n.weight > 0.0).then_some((n.title.as_str(), n.weight));
    for c in &n.children {
        if let Some(h) = plan_hottest(c) {
            if best.is_none_or(|b| h.1 > b.1) {
                best = Some(h);
            }
        }
    }
    best
}

fn sv(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        _ => v.to_string(),
    }
}

/// A finite number from a number or a text holding one.
fn f64_of(v: &Value) -> Option<f64> {
    v.as_f64().or_else(|| v.as_str().and_then(|s| s.trim().parse().ok())).filter(|f: &f64| f.is_finite())
}

/// A whole number from a number or a text holding one.
fn int_of(v: &Value) -> Option<i64> {
    v.as_i64().or_else(|| v.as_str().and_then(|s| s.trim().parse().ok()))
}

/// The plan of an EXPLAIN result set (the shape depends on the engine).
pub fn parse_plan(engine: &str, set: &Value) -> Option<PlanNode> {
    let rows = set["rows"].as_array()?;
    match engine {
        "sqlite" => {
            let cols: Vec<String> = set["columns"].as_array()?.iter().map(|c| c["name"].as_str().unwrap_or("").to_string()).collect();
            let ix = |n: &str| cols.iter().position(|c| c == n);
            let (id, parent, detail) = (ix("id")?, ix("parent")?, ix("detail")?);
            // Subqueries kept as a result of their own: scanning one is no scan of a table.
            let made: Vec<String> = rows.iter().filter_map(|r| {
                let d = sv(&r[detail]).to_uppercase();
                d.strip_prefix("MATERIALIZE ").or_else(|| d.strip_prefix("CO-ROUTINE ")).map(|n| n.trim().to_string())
            }).collect();
            // `path` holds the ids above: a row that is its own parent, or a loop of rows, is not
            // walked again (no endless recursion); `path.len()` also bounds the depth.
            fn build(rows: &[Value], pid: i64, id: usize, parent: usize, detail: usize, made: &[String], path: &mut Vec<i64>) -> Vec<PlanNode> {
                if path.len() > 64 {
                    return vec![];
                }
                path.push(pid);
                let mine: Vec<&Value> = rows.iter().filter(|r| int_of(&r[parent]) == Some(pid) && int_of(&r[id]).is_some_and(|k| !path.contains(&k))).collect();
                let out = mine
                    .into_iter()
                    .map(|r| {
                        let d = sv(&r[detail]);
                        let up = d.to_uppercase();
                        let warn = up.starts_with("SCAN") && !up.contains("USING") && !up.contains("CONSTANT ROW") && !up.contains("SUBQUERY") && !up.split_whitespace().nth(1).is_some_and(|n| made.iter().any(|m| m == n));
                        // UNION / EXCEPT / INTERSECT only drop repeated rows with it.
                        let set_op = ["UNION", "EXCEPT", "INTERSECT"].iter().any(|k| up.starts_with(k));
                        let notes = if !up.contains("TEMP B-TREE") { vec![] } else if set_op { vec![NOTE_TEMP] } else { vec![NOTE_SORT] };
                        let children = int_of(&r[id]).map(|k| build(rows, k, id, parent, detail, made, path)).unwrap_or_default();
                        PlanNode { warn, notes, title: d, children, ..Default::default() }
                    })
                    .collect();
                path.pop();
                out
            }
            Some(PlanNode { title: "QUERY PLAN".into(), children: build(rows, 0, id, parent, detail, &made, &mut vec![]), ..Default::default() })
        }
        _ => {
            let raw = rows.first()?.as_array()?.first()?;
            let v: Value = match raw {
                Value::String(s) => serde_json::from_str(s).ok()?,
                v => v.clone(),
            };
            if engine.starts_with("postgres") {
                let plan = v.get(0).map(|x| &x["Plan"]).or_else(|| v.get("Plan")).filter(|p| p.is_object())?;
                let total = plan["Total Cost"].as_f64().unwrap_or(1.0).max(1e-9);
                fn pg(n: &Value, total: f64, depth: usize) -> PlanNode {
                    let mut title = n["Node Type"].as_str().unwrap_or("?").to_string();
                    if let Some(r) = n["Relation Name"].as_str() {
                        title += &format!(" on {r}");
                    }
                    if let Some(a) = n["Alias"].as_str().filter(|a| Some(*a) != n["Relation Name"].as_str()) {
                        title += &format!(" {a}");
                    }
                    let mut detail = vec![];
                    for k in ["Total Cost", "Plan Rows", "Index Name", "Index Cond", "Recheck Cond", "Filter", "Rows Removed by Filter", "Join Type", "Hash Cond", "Merge Cond", "Join Filter", "Sort Key", "Sort Method", "Sort Space Used", "Group Key", "Actual Total Time", "Actual Rows", "Actual Loops"] {
                        if !n[k].is_null() {
                            detail.push((k.to_string(), sv(&n[k])));
                        }
                    }
                    let mut notes = vec![];
                    if pg_misestimate(f64_of(&n["Plan Rows"]), f64_of(&n["Actual Rows"])) {
                        notes.push(NOTE_ESTIMATE);
                    }
                    if n["Sort Space Type"] == "Disk" || n["Sort Method"].as_str().is_some_and(|m| m.starts_with("external")) {
                        notes.push(NOTE_DISK);
                    }
                    let cost = n["Total Cost"].as_f64();
                    let children: Vec<PlanNode> = if depth > 200 { vec![] } else { n["Plans"].as_array().map(|a| a.iter().map(|c| pg(c, total, depth + 1)).collect()).unwrap_or_default() };
                    // Costs include the steps below: the bar shows what this step adds (a Limit
                    // can cost less than its input, hence the floor at 0).
                    let below: f64 = children.iter().filter_map(|c| c.cost).sum();
                    let weight = cost.map_or(0.0, |c| ((c - below).max(0.0) / total) as f32);
                    PlanNode { warn: n["Node Type"] == "Seq Scan", title, detail, weight, cost, children, notes }
                }
                Some(pg(plan, total, 0))
            } else {
                // MySQL: query_block → nested_loop / table / ordering_operation …
                let total = f64_of(&v["query_block"]["cost_info"]["query_cost"]).unwrap_or(1.0).max(1e-9);
                fn my(key: &str, n: &Value, total: f64, depth: usize) -> PlanNode {
                    let mut node = PlanNode { title: key.replace('_', " "), ..Default::default() };
                    if let Some(t) = n["table_name"].as_str() {
                        node.title = format!("{} on {t}", n["access_type"].as_str().unwrap_or("table"));
                        node.warn = n["access_type"] == "ALL";
                    }
                    for k in ["select_id", "possible_keys", "key", "key_length", "used_key_parts", "rows", "rows_examined_per_scan", "rows_produced_per_join", "r_rows", "filtered", "attached_condition", "sort_key", "using_filesort", "using_temporary_table", "message"] {
                        if !n[k].is_null() {
                            node.detail.push((k.to_string(), sv(&n[k])));
                        }
                    }
                    if n["using_filesort"] == true {
                        node.notes.push(NOTE_SORT);
                    }
                    // MariaDB gives the sort and the temporary table as steps of their own.
                    if key == "filesort" {
                        node.notes.push(NOTE_SORT);
                    }
                    if n["using_temporary_table"] == true || key == "temporary_table" {
                        node.notes.push(NOTE_TEMP);
                    }
                    // prefix_cost: this table and the ones joined before it; query_cost: all.
                    // Costs are texts in MySQL 5.7 / 8, numbers in some versions and in MariaDB.
                    let prefix = f64_of(&n["cost_info"]["prefix_cost"]);
                    if let Some(c) = [&n["cost_info"]["prefix_cost"], &n["cost_info"]["query_cost"]].into_iter().find(|c| f64_of(c).is_some()) {
                        node.detail.push(("cost".into(), sv(c)));
                        node.cost = f64_of(c);
                    }
                    if let Some(c) = prefix {
                        node.weight = (c / total) as f32;
                    }
                    if let Some(o) = n.as_object().filter(|_| depth <= 200) {
                        for (k, c) in o {
                            match c {
                                Value::Object(_) if k != "cost_info" => node.children.push(my(k, c, total, depth + 1)),
                                Value::Array(a) => {
                                    let mut items = vec![];
                                    for x in a {
                                        if let Some((ck, cv)) = x.as_object().and_then(|m| m.iter().next()).filter(|_| x.as_object().is_some_and(|m| m.len() == 1)) {
                                            items.push(my(ck, cv, total, depth + 1));
                                        } else if x.is_object() {
                                            items.push(my(k, x, total, depth + 1));
                                        }
                                    }
                                    if k == "nested_loop" {
                                        // The tables of a nested loop: each one's prefix cost holds
                                        // the ones before it, so its own share is the difference.
                                        let mut before = 0.0;
                                        for c in items.iter_mut() {
                                            if let Some(pc) = c.cost {
                                                c.weight = ((pc - before).max(0.0) / total) as f32;
                                                before = pc;
                                            }
                                        }
                                        node.children.push(PlanNode { title: "nested loop".into(), children: items, ..Default::default() });
                                    } else {
                                        node.children.extend(items);
                                    }
                                }
                                _ => {}
                            }
                        }
                    }
                    node
                }
                let block = &v["query_block"];
                if !block.is_object() {
                    return None;
                }
                Some(my("query_block", block, total, 0))
            }
        }
    }
}

/// (steps, full table scans, other notes) under a plan's root.
pub fn plan_stats(n: &PlanNode) -> (usize, usize, usize) {
    n.children.iter().fold((0, 0, 0), |(a, b, c), ch| {
        let (x, y, z) = plan_stats(ch);
        (a + 1 + x, b + usize::from(ch.warn) + y, c + ch.notes.len() + z)
    })
}

/// A plan as indented text (to paste in a ticket or chat): each step with its share of the cost
/// and its marks, then its details one level deeper.
pub fn plan_text(n: &PlanNode) -> String {
    fn walk(n: &PlanNode, depth: usize, out: &mut String) {
        let pad = "  ".repeat(depth);
        out.push_str(&pad);
        out.push_str(&n.title);
        if n.weight >= 0.005 {
            out.push_str(&format!("  [{:.0}%]", n.weight.clamp(0.0, 1.0) * 100.0));
        }
        if n.warn {
            out.push_str("  ");
            out.push_str(crate::i18n::t("⚠ quét toàn bảng"));
        }
        for &note in &n.notes {
            out.push_str("  · ");
            out.push_str(crate::i18n::t(note));
        }
        out.push('\n');
        for (k, v) in &n.detail {
            out.push_str(&format!("{pad}    {k}: {}\n", v.replace('\n', " ")));
        }
        for c in &n.children {
            walk(c, depth + 1, out);
        }
    }
    let mut s = String::new();
    walk(n, 0, &mut s);
    s
}

/// Draws a plan as an indented tree with cost bars; full scans and other costly steps are marked.
/// At the root: a summary line and a button that copies the plan as text. Steps with steps under
/// them fold (click the arrow).
pub fn plan_ui(ui: &mut egui::Ui, p: &Palette, n: &PlanNode, depth: usize) {
    let id = ui.scope_id().with("plan-tree");
    if depth == 0 {
        let (steps, scans, notes) = plan_stats(n);
        // Wrapped: in a narrow pane the buttons go under the summary instead of past the edge.
        ui.horizontal_wrapped(|ui| {
            ui.set_min_height(30.0);
            // Icons for the fold buttons when narrow: "Fold all" went alone on a second row.
            let narrow = ui.available_width() < 600.0;
            let mut parts = vec![crate::i18n::tf(format!("{steps} bước"))];
            if scans > 0 {
                parts.push(crate::i18n::tf(format!("{scans} lần quét toàn bảng")));
            }
            if notes > 0 {
                parts.push(crate::i18n::tf(format!("{notes} điểm cần xem")));
            }
            let s = parts.join(" · ");
            ui.label(RichText::new(s).size(12.0).color(if scans > 0 { crate::kit::warn_text(p) } else { p.fg2 }));
            if crate::kit::btn(ui, p, "copy", crate::i18n::t("Sao chép kế hoạch")).on_hover_text(crate::i18n::t("Kế hoạch dạng văn bản thụt lề, kèm chi tiết từng bước")).clicked() {
                ui.ctx().copy_text(plan_text(n));
                crate::kit::toast(ui.ctx(), crate::kit::Kind::Ok, crate::i18n::t("Đã sao chép kế hoạch"));
            }
            if steps > 1 {
                if crate::kit::btn(ui, p, "chevron-down", if narrow { "" } else { crate::i18n::t("Mở hết") }).on_hover_text(crate::i18n::t("Mở mọi bước của kế hoạch")).clicked() {
                    plan_set_open(ui, n, id, true);
                }
                if crate::kit::btn(ui, p, "chevron-right", if narrow { "" } else { crate::i18n::t("Thu hết") }).on_hover_text(crate::i18n::t("Chỉ để lại bước gốc")).clicked() {
                    plan_set_open(ui, n, id, false);
                }
            }
        });
        // Where the time goes: the step with the largest own share of the cost.
        if let Some((title, w)) = plan_hottest(n).filter(|h| h.1 >= 0.005) {
            ui.horizontal(|ui| {
                ui.label(RichText::new(crate::i18n::t("Tốn nhất:")).size(12.0).color(p.fg3));
                let line = format!("{title} ({:.0}%)", w.clamp(0.0, 1.0) * 100.0);
                let room = (ui.available_width() - 8.0).max(60.0);
                let shown = crate::kit::elide(ui, &line, room, 12.0);
                let r = ui.label(RichText::new(&shown).size(12.0).family(crate::theme::semibold()).color(if w > 0.5 { crate::kit::warn_text(p) } else { p.fg }));
                if shown != line {
                    r.on_hover_text(&line);
                }
            });
        }
        if n.children.is_empty() && n.detail.is_empty() {
            ui.add_space(8.0);
            ui.label(RichText::new(crate::i18n::t("Máy chủ không trả bước nào cho câu lệnh này")).color(p.fg2));
            return;
        }
        ui.add_space(4.0);
    }
    // Steps close together: more of the plan shows at once.
    ui.spacing_mut().item_spacing.y = 3.0;
    plan_node(ui, p, n, depth, id);
}

/// Opens or folds every step with steps under it (the ids `plan_node` keeps their state under);
/// "fold all" keeps the root open so its first steps still show.
fn plan_set_open(ui: &egui::Ui, n: &PlanNode, id: egui::Id, open: bool) {
    fn walk(ui: &egui::Ui, n: &PlanNode, id: egui::Id, open: bool, root: bool) {
        if n.children.is_empty() {
            return;
        }
        ui.data_mut(|d| d.insert_temp(id.with("open"), open || root));
        for (k, c) in n.children.iter().enumerate() {
            walk(ui, c, id.with(k), open, false);
        }
    }
    walk(ui, n, id, open, true);
}

fn plan_node(ui: &mut egui::Ui, p: &Palette, n: &PlanNode, depth: usize, id: egui::Id) {
    let warn = crate::kit::warn_text(p);
    let open_id = id.with("open");
    let open = ui.data(|d| d.get_temp::<bool>(open_id)).unwrap_or(true);
    ui.horizontal(|ui| {
        ui.set_min_height(22.0);
        ui.add_space(depth as f32 * 18.0);
        if n.children.is_empty() {
            // As wide as the arrow with its gap, so the dots of steps side by side line up.
            ui.allocate_space(egui::vec2(16.0, 18.0));
        } else {
            let (r, resp) = ui.allocate_exact_size(egui::vec2(16.0, 18.0), egui::Sense::click());
            crate::icons::paint(ui, r, if open { "chevron-down" } else { "chevron-right" }, 12.0, if resp.hovered() { p.fg } else { p.fg3 });
            if resp.on_hover_text(if open { crate::i18n::t("Thu gọn") } else { crate::i18n::t("Mở rộng") }).clicked() {
                ui.data_mut(|d| d.insert_temp(open_id, !open));
            }
        }
        let (r, _) = ui.allocate_exact_size(egui::vec2(10.0, 18.0), egui::Sense::hover());
        ui.painter().circle_filled(r.center(), 4.0, if n.warn { warn } else { p.accent });
        // Cut to the room left of the marks: a long condition ran past the pane's edge.
        let marks = if n.warn { 130.0 } else { 0.0 } + n.notes.len() as f32 * 190.0 + if n.weight > 0.0 { 130.0 } else { 0.0 } + if open { 0.0 } else { 80.0 };
        let room = (ui.available_width() - marks - 8.0).max(180.0);
        let font = egui::FontId::new(13.0, crate::theme::semibold());
        let shown = crate::kit::elide_with(&n.title, room, |t| ui.fonts_mut(|f| f.layout_no_wrap(t.to_string(), font.clone(), Color32::WHITE).size().x));
        let cut = shown != n.title;
        let title = ui.add(egui::Label::new(RichText::new(shown).font(font.clone()).color(p.fg)).wrap_mode(egui::TextWrapMode::Extend));
        if cut {
            title.on_hover_text(&n.title);
        }
        if !open {
            let hidden = plan_stats(n).0;
            ui.label(RichText::new(crate::i18n::tf(format!("(+{hidden} bước)"))).size(11.5).color(p.fg3));
        }
        if n.warn {
            ui.label(RichText::new(crate::i18n::t("⚠ quét toàn bảng")).size(11.5).color(warn)).on_hover_text(crate::i18n::t("Đọc mọi dòng của bảng: cân nhắc thêm index cho điều kiện lọc / join"));
        }
        for &note in &n.notes {
            ui.label(RichText::new(crate::i18n::t(note)).size(11.5).color(warn)).on_hover_text(crate::i18n::t(note_tip(note)));
        }
        if n.weight > 0.0 {
            let w = n.weight.clamp(0.0, 1.0);
            let (b, resp) = ui.allocate_exact_size(egui::vec2(80.0, 8.0), egui::Sense::hover());
            ui.painter().rect_filled(b, 3.0, p.bg3);
            ui.painter().rect_filled(egui::Rect::from_min_size(b.min, egui::vec2(80.0 * w, 8.0)), 3.0, if w > 0.5 { warn } else { p.accent });
            resp.on_hover_text(crate::i18n::t("Phần chi phí của riêng bước này (không tính các bước con)"));
            ui.label(RichText::new(format!("{:.0}%", w * 100.0)).size(11.0).color(p.fg3));
        }
    });
    if !n.detail.is_empty() {
        // The indent is a column of its own, so wrapped details stay under their step instead of
        // going back to the left edge.
        ui.horizontal_top(|ui| {
            ui.add_space(depth as f32 * 18.0 + 38.0);
            ui.vertical(|ui| {
                ui.horizontal_wrapped(|ui| plan_details(ui, p, n));
            });
        });
    }
    if open {
        for (k, c) in n.children.iter().enumerate() {
            plan_node(ui, p, c, depth + 1, id.with(k));
        }
    }
}

/// The details of a plan step, side by side.
fn plan_details(ui: &mut egui::Ui, p: &Palette, n: &PlanNode) {
    for (k, v) in &n.detail {
        // A long condition is cut; the whole of it shows on hover (and in the copied plan).
        let line = format!("{k}: {}", v.replace('\n', " "));
        let short: String = if line.chars().count() > 140 { line.chars().take(139).chain(['…']).collect() } else { line.clone() };
        let r = ui.label(RichText::new(&short).size(11.5).monospace().color(p.fg2));
        if short != line {
            r.on_hover_text(&line);
        }
        ui.add_space(6.0);
    }
}

// ---------- ER diagram ----------

fn mm_ident(s: &str) -> String {
    let s: String = s.chars().map(|c| if c.is_alphanumeric() || c == '_' { c } else { '_' }).collect();
    if s.is_empty() {
        "_".into()
    } else {
        s
    }
}

fn mm_type(s: &str) -> String {
    let t: String = s.split(['(', ' ']).next().unwrap_or(s).chars().filter(|c| c.is_alphanumeric() || *c == '_').collect();
    if t.is_empty() {
        "any".into()
    } else {
        t.to_lowercase()
    }
}

/// The tables an ER diagram shows: those matching `filter` (words, any of them in the name) and
/// the tables their foreign keys point to or come from, at most `max`. Returns (tables, matched).
pub fn er_subset(tables: &[Value], filter: &str, max: usize) -> (Vec<Value>, usize) {
    let name = |t: &Value| t["table"]["name"].as_str().unwrap_or("").to_lowercase();
    let words: Vec<String> = filter.split([',', ' ']).map(|w| w.trim().to_lowercase()).filter(|w| !w.is_empty()).collect();
    let hit: Vec<&Value> = tables.iter().filter(|t| words.is_empty() || words.iter().any(|w| name(t).contains(w))).collect();
    let matched = hit.len();
    let hit_names: std::collections::HashSet<String> = hit.iter().map(|t| name(t)).collect();
    let mut keep = hit_names.clone();
    if !words.is_empty() {
        // Neighbours through foreign keys, both ways.
        for t in tables {
            let refs: Vec<String> = t["foreign_keys"].as_array().into_iter().flatten().filter_map(|f| f["ref_table"].as_str().map(str::to_lowercase)).collect();
            let n = name(t);
            if keep.contains(&n) {
                keep.extend(refs);
            } else if refs.iter().any(|r| hit_names.contains(r)) {
                keep.insert(n);
            }
        }
    }
    // Past `max`, neighbours go before the tables that match: those are what was asked for.
    let mut out: Vec<Value> = tables.iter().filter(|t| hit_names.contains(&name(t))).chain(tables.iter().filter(|t| !hit_names.contains(&name(t)) && keep.contains(&name(t)))).cloned().collect();
    out.truncate(max);
    (out, matched)
}

/// Mermaid `erDiagram` text for Strata's `/er` tables: columns with PK / FK marks, and one
/// relationship per foreign key.
pub fn er_mermaid(db: &str, tables: &[Value]) -> String {
    // The title is YAML: a name like `a: b` or `2025` is quoted, or the diagram does not parse.
    let plain = db.starts_with(|c: char| c.is_alphabetic()) && db.chars().all(|c| c.is_alphanumeric() || matches!(c, '_' | '-' | '.')) && !matches!(db.to_lowercase().as_str(), "true" | "false" | "null" | "yes" | "no" | "on" | "off");
    let title = if plain { db.to_string() } else { Value::String(db.to_string()).to_string() };
    let mut s = format!("---\ntitle: {title}\n---\nerDiagram\n");
    let raw = |t: &Value| t["table"]["name"].as_str().unwrap_or("?").to_string();
    // Two schemas may have a table of the same name: those carry their schema, or they would be
    // drawn as one box.
    let mut count: HashMap<String, usize> = HashMap::new();
    for t in tables {
        *count.entry(raw(t).to_lowercase()).or_default() += 1;
    }
    let shown = |t: &Value| match t["table"]["schema"].as_str().filter(|x| !x.is_empty()) {
        Some(sc) if count.get(&raw(t).to_lowercase()).is_some_and(|n| *n > 1) => mm_ident(&format!("{sc}_{}", raw(t))),
        _ => mm_ident(&raw(t)),
    };
    for t in tables {
        let name = shown(t);
        let fk_cols: Vec<String> = t["foreign_keys"].as_array().into_iter().flatten().flat_map(|f| f["columns"].as_array().into_iter().flatten().filter_map(|c| c.as_str().map(str::to_string))).collect();
        s += &format!("    {name} {{\n");
        for c in t["columns"].as_array().into_iter().flatten() {
            let cn = c["name"].as_str().unwrap_or("");
            let mut keys = vec![];
            if c["primary_key"].as_bool().unwrap_or(false) {
                keys.push("PK");
            }
            if fk_cols.iter().any(|f| f.eq_ignore_ascii_case(cn)) {
                keys.push("FK");
            }
            s += &format!("        {} {}{}\n", mm_type(c["data_type"].as_str().unwrap_or("")), mm_ident(cn), if keys.is_empty() { String::new() } else { format!(" {}", keys.join(",")) });
        }
        s += "    }\n";
    }
    for t in tables {
        let name = shown(t);
        for f in t["foreign_keys"].as_array().into_iter().flatten() {
            // Without case: SQLite keeps `REFERENCES Users` as typed for a table `users`.
            let schema = f["ref_schema"].as_str().or(t["table"]["schema"].as_str());
            let to = f["ref_table"].as_str().unwrap_or("");
            let Some(target) = tables.iter().filter(|x| raw(x).eq_ignore_ascii_case(to)).min_by_key(|x| x["table"]["schema"].as_str() != schema).map(shown) else { continue };
            let on: Vec<String> = f["columns"].as_array().into_iter().flatten().filter_map(|c| c.as_str().map(str::to_lowercase)).collect();
            // The parent may be missing when a key column takes NULL; the child is at most one
            // row when the key columns are its primary key or a unique index.
            let nullable = t["columns"].as_array().into_iter().flatten().any(|c| c["nullable"] == true && c["primary_key"] != true && on.contains(&c["name"].as_str().unwrap_or("").to_lowercase()));
            let same = |mut names: Vec<String>| {
                let mut on = on.clone();
                names.sort();
                on.sort();
                !on.is_empty() && names == on
            };
            let pk = t["columns"].as_array().into_iter().flatten().filter(|c| c["primary_key"] == true).filter_map(|c| c["name"].as_str().map(str::to_lowercase)).collect();
            let unique = same(pk) || t["indexes"].as_array().into_iter().flatten().filter(|i| i["unique"] == true).any(|i| same(i["columns"].as_array().into_iter().flatten().filter_map(|c| c.as_str().map(str::to_lowercase)).collect()));
            let link = format!("{}--{}", if nullable { "|o" } else { "||" }, if unique { "o|" } else { "o{" });
            let label = f["columns"].as_array().map(|a| a.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(", ")).unwrap_or_default();
            s += &format!("    {target} {link} {name} : \"{}\"\n", label.replace('"', "'"));
        }
    }
    s
}

// ---------- schema comparison ----------

#[derive(Debug, PartialEq)]
pub enum Diff {
    /// Table only in the source.
    TableMissing(String),
    /// Table only in the target.
    TableExtra(String),
    ColumnMissing(String, String, String),
    ColumnExtra(String, String),
    /// (table, column, source type, target type); a type ends with ` NOT NULL` on the side that has
    /// it when the two differ in that.
    TypeDiffers(String, String, String, String),
}

fn cols(t: &Value) -> Vec<(String, String, bool)> {
    t["columns"].as_array().into_iter().flatten().map(|c| (c["name"].as_str().unwrap_or("").to_string(), c["data_type"].as_str().unwrap_or("").to_string(), c["nullable"].as_bool().unwrap_or(true))).collect()
}

/// Ends the type of the side that is NOT NULL in `Diff::TypeDiffers`.
const NOT_NULL: &str = " NOT NULL";

/// The missing tables of `diffs` with the ones their foreign keys point to first (a CREATE TABLE
/// needs those to exist); the other differences follow in their order. Tables in a loop of keys
/// stay as they come.
fn create_order<'a>(source: &[Value], diffs: &'a [Diff]) -> Vec<&'a Diff> {
    let (mut todo, rest): (Vec<&Diff>, Vec<&Diff>) = diffs.iter().partition(|d| matches!(d, Diff::TableMissing(_)));
    let name = |d: &Diff| if let Diff::TableMissing(t) = d { t.to_lowercase() } else { String::new() };
    let mut refs: HashMap<String, Vec<String>> = HashMap::new();
    for t in source {
        // The schema counts only for engines that have them (MySQL gives the database there).
        let own = t["table"]["schema"].as_str();
        let to = t["foreign_keys"].as_array().into_iter().flatten().map(|f| full_name(&serde_json::json!({ "table": { "name": f["ref_table"], "schema": own.map(|o| f["ref_schema"].as_str().unwrap_or(o)) } })).to_lowercase()).collect();
        refs.insert(full_name(t).to_lowercase(), to);
    }
    let mut out = vec![];
    while !todo.is_empty() {
        let left: std::collections::HashSet<String> = todo.iter().map(|d| name(d)).collect();
        let free = |d: &&Diff| {
            let n = name(d);
            refs.get(&n).is_none_or(|r| r.iter().all(|x| *x == n || !left.contains(x)))
        };
        let (ready, wait): (Vec<&Diff>, Vec<&Diff>) = todo.into_iter().partition(free);
        if ready.is_empty() {
            out.extend(wait);
            break;
        }
        out.extend(ready);
        todo = wait;
    }
    out.extend(rest);
    out
}

/// A table's name for the comparison: with its schema (PostgreSQL), but `public`.
fn full_name(t: &Value) -> String {
    let n = t["table"]["name"].as_str().unwrap_or("");
    match t["table"]["schema"].as_str().filter(|s| !s.is_empty() && *s != "public") {
        Some(s) => format!("{s}.{n}"),
        None => n.to_string(),
    }
}

/// Which of `b` entries each of `a` entries is, each used once: the first test of `same` for all of
/// them, then the next one for those left.
fn pair_up(a: usize, b: usize, same: &[&dyn Fn(usize, usize) -> bool]) -> Vec<Option<usize>> {
    let (mut out, mut used) = (vec![None; a], vec![false; b]);
    for f in same {
        for (i, o) in out.iter_mut().enumerate().filter(|(_, o)| o.is_none()) {
            *o = (0..b).find(|&j| !used[j] && f(i, j));
            if let Some(j) = *o {
                used[j] = true;
            }
        }
    }
    out
}

/// What the target lacks or has extra compared with the source. A table or column is the one with
/// exactly its name, else one that differs only in case and is nobody else's (PostgreSQL can have
/// both `"Users"` and `users`). Schemas count when both sides have one (`a.t` and `b.t` are two
/// tables; MySQL and SQLite tables have none).
pub fn diff(source: &[Value], target: &[Value]) -> Vec<Diff> {
    let is_pk = |t: &Value, c: &str| t["columns"].as_array().into_iter().flatten().any(|x| x["primary_key"] == true && x["name"].as_str() == Some(c));
    let names = |l: &[Value]| -> Vec<(String, String, String)> { l.iter().map(|t| (full_name(t), t["table"]["schema"].as_str().unwrap_or("").to_string(), t["table"]["name"].as_str().unwrap_or("").to_string())).collect() };
    let (a, b) = (names(source), names(target));
    let low = |l: &[(String, String, String)]| -> Vec<(String, String)> { l.iter().map(|x| (x.1.to_lowercase(), x.2.to_lowercase())).collect() };
    let (al, bl) = (low(&a), low(&b));
    let schema = |x: &str, y: &str| x.is_empty() || y.is_empty() || x == y;
    let exact = |i: usize, j: usize| a[i].2 == b[j].2 && schema(&a[i].1, &b[j].1);
    let loose = |i: usize, j: usize| al[i].1 == bl[j].1 && schema(&al[i].0, &bl[j].0);
    let pairs = pair_up(a.len(), b.len(), &[&|i, j| a[i].0 == b[j].0 && exact(i, j), &exact, &loose]);
    let mut out = vec![];
    for (i, s) in source.iter().enumerate() {
        let n = a[i].0.clone();
        let Some(t) = pairs[i].map(|j| &target[j]) else {
            out.push(Diff::TableMissing(n));
            continue;
        };
        let (sc, tc) = (cols(s), cols(t));
        let same = pair_up(sc.len(), tc.len(), &[&|i, j| sc[i].0 == tc[j].0, &|i, j| sc[i].0.eq_ignore_ascii_case(&tc[j].0)]);
        for ((c, ty, null), to) in sc.iter().zip(&same) {
            match to.map(|j| &tc[j]) {
                None => out.push(Diff::ColumnMissing(n.clone(), c.clone(), ty.clone())),
                Some(x) => {
                    // Not for key columns: engines report those either way.
                    let nulls = *null != x.2 && !is_pk(s, c) && !is_pk(t, &x.0);
                    if nulls || !x.1.eq_ignore_ascii_case(ty) {
                        let side = |ty: &str, null: bool| if nulls && !null { format!("{ty}{NOT_NULL}") } else { ty.to_string() };
                        out.push(Diff::TypeDiffers(n.clone(), c.clone(), side(ty, *null), side(&x.1, x.2)));
                    }
                }
            }
        }
        for (j, (c, _, _)) in tc.into_iter().enumerate() {
            if !same.contains(&Some(j)) {
                out.push(Diff::ColumnExtra(n.clone(), c));
            }
        }
    }
    for (j, x) in b.into_iter().enumerate() {
        if !pairs.contains(&Some(j)) {
            out.push(Diff::TableExtra(x.0));
        }
    }
    out
}

/// What the statements for `diffs` need to exist in PostgreSQL: the schemas of the missing tables
/// the target shows nothing of, and the sequences behind `serial` defaults (`nextval('t_id_seq')`).
fn pg_needs(source: &[Value], diffs: &[Diff]) -> String {
    let missing: std::collections::HashSet<&str> = diffs.iter().filter_map(|d| if let Diff::TableMissing(t) = d { Some(t.as_str()) } else { None }).collect();
    let schema = |t: &Value| t["table"]["schema"].as_str().filter(|s| !s.is_empty() && *s != "public").map(str::to_string);
    let there: Vec<String> = source.iter().filter(|t| !missing.contains(full_name(t).as_str())).filter_map(schema).collect();
    let mut out: Vec<String> = vec![];
    let mut add = |s: String| {
        if !out.contains(&s) {
            out.push(s);
        }
    };
    for s in source.iter().filter(|t| missing.contains(full_name(t).as_str())).filter_map(schema).filter(|s| !there.contains(s)) {
        add(format!("CREATE SCHEMA IF NOT EXISTS {};\n", ident("postgres", &s)));
    }
    for t in source {
        let n = full_name(t);
        let new = |c: &Value| missing.contains(n.as_str()) || diffs.iter().any(|d| matches!(d, Diff::ColumnMissing(t, x, _) if *t == n && c["name"].as_str() == Some(x.as_str())));
        for c in t["columns"].as_array().into_iter().flatten().filter(|c| c["default"].as_str().is_some_and(|d| d.contains("nextval("))).filter(|c| new(c)) {
            for seq in sequences(c["default"].as_str().unwrap_or("")) {
                add(format!("CREATE SEQUENCE IF NOT EXISTS {seq};\n"));
            }
        }
    }
    if out.is_empty() {
        return String::new();
    }
    out.concat() + "\n"
}

/// The sequences a default reads: the text of each `nextval('…'`, already quoted as SQL needs it.
fn sequences(default: &str) -> Vec<String> {
    default
        .split("nextval(")
        .skip(1)
        .filter_map(|s| {
            let c: Vec<char> = s.trim_start_matches(['(', ' ']).chars().collect();
            let e = (c.first() == Some(&'\'')).then(|| quote_close(&c, 0, "postgres")).flatten()?;
            Some(c[1..e - 1].iter().collect::<String>().replace("''", "'"))
        })
        .collect()
}

/// SQL that brings the target closer to the source: CREATE TABLE (from the source's DDL when
/// Strata has it, else built from the columns), ADD COLUMN and type changes. Nothing is dropped.
pub fn diff_sql(engine: &str, source: &[Value], diffs: &[Diff]) -> String {
    // Names quoted (and their quote characters doubled) for the target engine.
    let q = |s: &str| ident(engine, s);
    let table = |t: &str| source.iter().find(|x| full_name(x) == t);
    // With its schema for the engines that have them.
    let qt = |t: &str| match table(t) {
        Some(x) => qualified(engine, x["table"]["schema"].as_str().filter(|_| engine.starts_with("postgres") || matches!(engine, "mssql" | "sqlserver")), x["table"]["name"].as_str().unwrap_or(t)),
        None => q(t),
    };
    let column = |t: &str, c: &str| table(t).and_then(|x| x["columns"].as_array()?.iter().find(|x| x["name"].as_str() == Some(c)));
    let mysql = matches!(engine, "mysql" | "mariadb");
    let pg = engine.starts_with("postgres");
    let mut out = if pg { pg_needs(source, diffs) } else { String::new() };
    for d in create_order(source, diffs) {
        match d {
            Diff::TableMissing(t) => {
                let src = table(t);
                if let Some(ddl) = src.and_then(|s| s["ddl"].as_str()).filter(|d| !d.trim().is_empty()) {
                    out += &format!("{};\n\n", ddl.trim().trim_end_matches(';'));
                } else if let Some(s) = src {
                    let body: Vec<String> = s["columns"].as_array().into_iter().flatten().map(|c| format!("  {}", column_full(engine, c))).collect();
                    let pk: Vec<String> = s["columns"].as_array().into_iter().flatten().filter(|c| c["primary_key"].as_bool().unwrap_or(false)).filter_map(|c| c["name"].as_str().map(|n| q(n))).collect();
                    let mut lines = body;
                    if !pk.is_empty() {
                        lines.push(format!("  PRIMARY KEY ({})", pk.join(", ")));
                    }
                    out += &format!("CREATE TABLE {} (\n{}\n);\n\n", qt(t), lines.join(",\n"));
                }
            }
            Diff::ColumnMissing(t, c, ty) => {
                // SQL Server has no COLUMN here.
                let add = if matches!(engine, "mssql" | "sqlserver") { "ADD" } else { "ADD COLUMN" };
                let src = column(t, c).cloned().unwrap_or_else(|| serde_json::json!({ "name": c, "data_type": ty }));
                // NOT NULL without a default fails on a table with rows (MySQL fills in a zero).
                // An identity column fills itself in.
                let identity = is_identity(&src);
                let bare = src["nullable"] == false && default_sql(engine, &src).is_none() && !(pg && identity);
                if mysql {
                    out += &mysql_column_sql(&format!("ALTER TABLE {} {add}", qt(t)), engine, table(t), &src);
                    continue;
                }
                let def = if bare { format!("{} {ty}", q(c)) } else { column_full(engine, &src) };
                out += &format!("ALTER TABLE {} {add} {def};{}\n", qt(t), match (bare, identity && !pg) {
                    (true, false) => " -- NOT NULL in the source",
                    (true, true) => " -- NOT NULL, identity in the source",
                    (false, true) => " -- identity in the source",
                    (false, false) => "",
                });
            }
            Diff::TypeDiffers(t, c, ty, was) => {
                let (base, not_null) = ty.strip_suffix(NOT_NULL).map_or((ty.as_str(), false), |b| (b, true));
                let (old, was_not_null) = was.strip_suffix(NOT_NULL).map_or((was.as_str(), false), |b| (b, true));
                if engine.starts_with("postgres") {
                    let alter = format!("ALTER TABLE {} ALTER COLUMN {}", qt(t), q(c));
                    if !base.eq_ignore_ascii_case(old) {
                        out += &format!("{alter} TYPE {base};\n");
                    }
                    if not_null != was_not_null {
                        out += &format!("{alter} {} NOT NULL;\n", if not_null { "SET" } else { "DROP" });
                    }
                } else if mysql {
                    // MODIFY replaces the whole definition: with the type alone, NOT NULL, the
                    // default and AUTO_INCREMENT were lost.
                    let alter = format!("ALTER TABLE {} MODIFY COLUMN", qt(t));
                    match column(t, c) {
                        Some(src) => out += &mysql_column_sql(&alter, engine, table(t), src),
                        None => out += &format!("-- {alter} {} {ty};\n", q(c)),
                    }
                } else if matches!(engine, "mssql" | "sqlserver") {
                    // Without NOT NULL the column would take NULL from now on.
                    let keep = !not_null && column(t, c).is_some_and(|x| x["nullable"] == false);
                    out += &format!("ALTER TABLE {} ALTER COLUMN {} {ty}{};\n", qt(t), q(c), if keep { NOT_NULL } else { "" });
                } else {
                    out += &format!("-- {t}.{c}: {ty} (SQLite cannot change a column type in place)\n");
                }
            }
            _ => {}
        }
    }
    out
}

/// A column as the source's own MySQL DDL writes it (`SHOW CREATE TABLE`: one per line), with its
/// character set, collation and generated expression, which the column list does not have.
fn mysql_ddl_column(table: &Value, c: &Value) -> Option<String> {
    let name = format!("{} ", ident("mysql", c["name"].as_str()?));
    let ty = c["data_type"].as_str().filter(|t| !t.is_empty())?;
    table["ddl"].as_str()?.lines().skip(1).find_map(|l| {
        let l = l.trim();
        let l = l.strip_suffix(',').unwrap_or(l);
        // Another engine's DDL may quote names the same way: the type must be there as listed.
        let rest = l.strip_prefix(&name)?;
        let same = rest.get(..ty.len()).is_some_and(|x| x.eq_ignore_ascii_case(ty)) && !rest[ty.len()..].starts_with(|x: char| x.is_alphanumeric() || x == '(');
        same.then(|| l.to_string())
    })
}

/// `alter` (ADD or MODIFY COLUMN) with the whole definition of a MySQL column. What cannot be
/// written completely is commented out: run as it is, it would lose a part of the column.
fn mysql_column_sql(alter: &str, engine: &str, table: Option<&Value>, c: &Value) -> String {
    let ddl = table.and_then(|t| mysql_ddl_column(t, c));
    let extra = c["extra"].as_str().unwrap_or("").to_uppercase();
    let lost = if ddl.is_some() {
        None
    } else if extra.contains("GENERATED") && !extra.contains("DEFAULT_GENERATED") {
        Some("generated in the source: add its expression")
    } else if c["default"].as_str().is_some_and(|d| !d.is_empty()) && default_sql(engine, c).is_none() {
        Some("the source's default does not work here")
    } else {
        None
    };
    // One line: a comment only covers its own.
    let def = ddl.unwrap_or_else(|| column_full(engine, c));
    if let Some(why) = lost {
        return format!("-- {alter} {}; -- {why}\n", def.replace(['\r', '\n'], " "));
    }
    let up = def.to_uppercase();
    let ty = c["data_type"].as_str().unwrap_or("").to_lowercase();
    let text = ["char", "varchar", "tinytext", "text", "mediumtext", "longtext", "enum", "set"].contains(&ty.split(|x: char| !x.is_alphanumeric()).next().unwrap_or(""));
    // Left out, both become the target table's default.
    let note = if text && !up.contains("COLLATE ") && !up.contains("CHARACTER SET ") { " -- character set and collation: the table's default" } else { "" };
    format!("{alter} {def};{note}\n")
}

// ---------- tree search ----------

/// Where `needle` first appears in `hay`, ignoring case, as a char range `[start, end)` of `hay`.
/// An empty (or blank) needle finds nothing.
pub fn find_hit(hay: &str, needle: &str) -> Option<(usize, usize)> {
    let low = |c: char| c.to_lowercase().collect::<String>();
    let n: Vec<String> = needle.trim().chars().map(low).collect();
    let h: Vec<String> = hay.chars().map(low).collect();
    if n.is_empty() || n.len() > h.len() {
        return None;
    }
    (0..=h.len() - n.len()).find(|&i| h[i..i + n.len()] == n[..]).map(|i| (i, i + n.len()))
}

/// Byte range of a char range of `s` (for text layout sections).
pub fn byte_range(s: &str, (a, b): (usize, usize)) -> std::ops::Range<usize> {
    let at = |k: usize| s.char_indices().nth(k).map_or(s.len(), |(i, _)| i);
    at(a)..at(b)
}

/// Whether a tree node matches the search: `Some(true)` when its name or something under it does,
/// `Some(false)` when nothing does and its children are known (loaded), `None` when they are not
/// loaded yet (it may hold a match, so it stays shown). `children`: each child's own answer.
pub fn tree_match(self_hit: bool, children: Option<&[Option<bool>]>) -> Option<bool> {
    if self_hit || children.is_some_and(|c| c.contains(&Some(true))) {
        return Some(true);
    }
    match children {
        Some(c) if c.iter().all(|x| *x == Some(false)) => Some(false),
        _ => None,
    }
}

// ---------- scripts for the editor ----------

/// `schema.name` (when there is a schema), each part quoted for `engine`.
pub fn qualified(engine: &str, schema: Option<&str>, name: &str) -> String {
    match schema.filter(|s| !s.is_empty()) {
        Some(s) => format!("{}.{}", ident(engine, s), ident(engine, name)),
        None => ident(engine, name),
    }
}

/// A SELECT of a table's columns (all of them with `*` when they are not known), first 100 rows.
pub fn script_select(engine: &str, schema: Option<&str>, name: &str, cols: &[String]) -> String {
    let list = if cols.is_empty() { "*".to_string() } else { cols.iter().map(|c| ident(engine, c)).collect::<Vec<_>>().join(",\n  ") };
    let t = qualified(engine, schema, name);
    if matches!(engine, "mssql" | "sqlserver") {
        format!("SELECT TOP 100\n  {list}\nFROM {t};\n")
    } else {
        format!("SELECT\n  {list}\nFROM {t}\nLIMIT 100;\n")
    }
}

/// An INSERT template: every column with a NULL to replace and its type in a comment. Only text
/// for the editor; nothing runs until the user runs it.
pub fn script_insert(engine: &str, schema: Option<&str>, name: &str, cols: &[(String, String)]) -> String {
    let t = qualified(engine, schema, name);
    if cols.is_empty() {
        return format!("INSERT INTO {t}\nVALUES ();\n");
    }
    let names = cols.iter().map(|(c, _)| format!("  {}", ident(engine, c))).collect::<Vec<_>>().join(",\n");
    let n = cols.len();
    let vals = cols
        .iter()
        .enumerate()
        .map(|(i, (c, ty))| {
            let comma = if i + 1 < n { "," } else { "" };
            let what = if ty.is_empty() { c.clone() } else { format!("{c} {ty}") };
            format!("  NULL{comma} -- {}", what.replace('\n', " "))
        })
        .collect::<Vec<_>>()
        .join("\n");
    format!("INSERT INTO {t} (\n{names}\n) VALUES (\n{vals}\n);\n")
}

/// A table's DDL as a script: trimmed, ending with `;`.
pub fn script_ddl(ddl: &str) -> String {
    let d = ddl.trim().trim_end_matches(';').trim_end();
    if d.is_empty() {
        String::new()
    } else {
        format!("{d};\n")
    }
}

/// The WHERE part of an UPDATE / DELETE template: the key columns compared with NULL (matches no
/// row until the user fills them in), or `1 = 0` when the table has no key.
fn key_where(engine: &str, pk: &[String]) -> String {
    if pk.is_empty() {
        "WHERE 1 = 0;".to_string()
    } else {
        format!("WHERE {};", pk.iter().map(|c| format!("{} = NULL", ident(engine, c))).collect::<Vec<_>>().join("\n  AND "))
    }
}

/// An UPDATE template: every column that is not a key set to NULL with its type in a comment,
/// WHERE on the primary key. Text for the editor only; as written it changes no row.
pub fn script_update(engine: &str, schema: Option<&str>, name: &str, cols: &[(String, String)], pk: &[String]) -> String {
    let t = qualified(engine, schema, name);
    let set: Vec<&(String, String)> = cols.iter().filter(|(c, _)| !pk.contains(c)).collect();
    let set: Vec<&(String, String)> = if set.is_empty() { cols.iter().collect() } else { set };
    if set.is_empty() {
        return format!("UPDATE {t}\nSET ? = NULL\n{}\n", key_where(engine, pk));
    }
    let n = set.len();
    let lines = set
        .iter()
        .enumerate()
        .map(|(i, (c, ty))| {
            let comma = if i + 1 < n { "," } else { "" };
            let note = if ty.is_empty() { String::new() } else { format!(" -- {}", ty.replace('\n', " ")) };
            format!("  {} = NULL{comma}{note}", ident(engine, c))
        })
        .collect::<Vec<_>>()
        .join("\n");
    format!("UPDATE {t}\nSET\n{lines}\n{}\n", key_where(engine, pk))
}

/// A DELETE template with a WHERE on the primary key (as written it deletes no row).
pub fn script_delete(engine: &str, schema: Option<&str>, name: &str, pk: &[String]) -> String {
    format!("DELETE FROM {}\n{}\n", qualified(engine, schema, name), key_where(engine, pk))
}

/// `name` with `suffix`, cut so that it stays within the 63 bytes PostgreSQL keeps of a name (it
/// would drop the suffix without a word).
fn name_with(name: &str, suffix: &str) -> String {
    let mut n = name.to_string();
    while n.len() + suffix.len() > 63 {
        n.pop();
    }
    n + suffix
}

/// Copies a table with its rows to `<name>_copy`: `cols` are its columns as (name, extra) of
/// `/describe`, to leave out those the server computes. Says in a comment what is not copied.
pub fn script_copy(engine: &str, schema: Option<&str>, name: &str, cols: &[(String, String)]) -> String {
    let from = qualified(engine, schema, name);
    let to = qualified(engine, schema, &name_with(name, "_copy"));
    let has = |extra: &str, words: &[&str]| extra.to_uppercase().split_whitespace().any(|w| words.contains(&w));
    if engine.starts_with("postgres") {
        let note = crate::i18n::t("Không sao chép khoá ngoại và trigger. Cột serial dùng chung bộ đếm với bảng gốc, cột identity đếm lại từ đầu");
        let over = if cols.iter().any(|c| has(&c.1, &["ALWAYS"])) { " OVERRIDING SYSTEM VALUE" } else { "" };
        format!("-- {note}\nCREATE TABLE {to} (LIKE {from} INCLUDING ALL);\nINSERT INTO {to}{over}\nSELECT * FROM {from};\n")
    } else if bs_escapes(engine) {
        let note = crate::i18n::t("Không sao chép khoá ngoại và trigger");
        // MySQL refuses values for its generated columns ("DEFAULT_GENERATED" is only a default).
        let computed = |c: &&(String, String)| has(&c.1, &["VIRTUAL", "STORED", "PERSISTENT"]);
        let (names, list) = if cols.iter().any(|c| computed(&c)) {
            let l = cols.iter().filter(|c| !computed(c)).map(|c| ident(engine, &c.0)).collect::<Vec<_>>().join(", ");
            (format!(" ({l})"), l)
        } else {
            (String::new(), "*".to_string())
        };
        format!("-- {note}\nCREATE TABLE {to} LIKE {from};\nINSERT INTO {to}{names}\nSELECT {list} FROM {from};\n")
    } else {
        let note = crate::i18n::t("Chỉ sao chép cột và dữ liệu: không có khoá, index, giá trị mặc định và trigger");
        format!("-- {note}\nCREATE TABLE {to} AS\nSELECT * FROM {from};\n")
    }
}

/// Renames a table to `<name>_new` (to be changed in the editor).
pub fn script_rename(engine: &str, schema: Option<&str>, name: &str) -> String {
    let (from, to) = (qualified(engine, schema, name), name_with(name, "_new"));
    if bs_escapes(engine) {
        format!("RENAME TABLE {from} TO {};\n", qualified(engine, schema, &to))
    } else {
        // The new name takes no schema here: the table stays in its own.
        format!("ALTER TABLE {from} RENAME TO {};\n", ident(engine, &to))
    }
}

/// Removes every row of a table (SQLite has no TRUNCATE).
pub fn script_empty(engine: &str, schema: Option<&str>, name: &str) -> String {
    let t = qualified(engine, schema, name);
    if engine == "sqlite" { format!("DELETE FROM {t};\n") } else { format!("TRUNCATE TABLE {t};\n") }
}

pub fn script_drop(engine: &str, schema: Option<&str>, name: &str) -> String {
    format!("DROP TABLE {};\n", qualified(engine, schema, name))
}

/// `CREATE [UNIQUE] INDEX` for an index of Strata's `/describe` (`{name, columns, unique,
/// primary, definition}`); a primary key as `ALTER TABLE … ADD PRIMARY KEY`. PostgreSQL's own
/// definition is used when Strata has it.
pub fn index_ddl(engine: &str, schema: Option<&str>, table: &str, idx: &Value) -> String {
    if let Some(d) = idx["definition"].as_str().filter(|d| d.trim().to_uppercase().starts_with("CREATE")) {
        return format!("{};", d.trim().trim_end_matches(';'));
    }
    let t = qualified(engine, schema, table);
    let cols: Vec<String> = idx["columns"].as_array().into_iter().flatten().filter_map(Value::as_str).map(|c| ident(engine, c)).collect();
    let list = cols.join(", ");
    if idx["primary"].as_bool().unwrap_or(false) {
        return format!("ALTER TABLE {t} ADD PRIMARY KEY ({list});");
    }
    let unique = if idx["unique"].as_bool().unwrap_or(false) { "UNIQUE " } else { "" };
    let name = idx["name"].as_str().unwrap_or("");
    let name = if name.is_empty() { format!("idx_{table}_{}", idx["columns"].as_array().into_iter().flatten().filter_map(Value::as_str).collect::<Vec<_>>().join("_")) } else { name.to_string() };
    format!("CREATE {unique}INDEX {} ON {t} ({list});", ident(engine, &name))
}

/// `ALTER TABLE … ADD CONSTRAINT … FOREIGN KEY … REFERENCES …` for a foreign key of `/describe`
/// (`{name, columns, ref_schema, ref_table, ref_columns}`).
pub fn fk_ddl(engine: &str, schema: Option<&str>, table: &str, fk: &Value) -> String {
    let list = |k: &str| fk[k].as_array().into_iter().flatten().filter_map(Value::as_str).map(|c| ident(engine, c)).collect::<Vec<_>>().join(", ");
    let name = fk["name"].as_str().filter(|n| !n.is_empty()).map(|n| format!(" CONSTRAINT {}", ident(engine, n))).unwrap_or_default();
    let target = qualified(engine, fk["ref_schema"].as_str(), fk["ref_table"].as_str().unwrap_or(""));
    format!("ALTER TABLE {}\n  ADD{name} FOREIGN KEY ({}) REFERENCES {target} ({});", qualified(engine, schema, table), list("columns"), list("ref_columns"))
}

/// A foreign key in a line: `a, b → other.x, y`.
pub fn fk_text(fk: &Value) -> String {
    let list = |k: &str| fk[k].as_array().into_iter().flatten().filter_map(Value::as_str).collect::<Vec<_>>().join(", ");
    let target = match fk["ref_schema"].as_str().filter(|s| !s.is_empty()) {
        Some(s) => format!("{s}.{}", fk["ref_table"].as_str().unwrap_or("")),
        None => fk["ref_table"].as_str().unwrap_or("").to_string(),
    };
    format!("{} → {target} ({})", list("columns"), list("ref_columns"))
}

/// A column as in a CREATE TABLE: `name type [NOT NULL] [DEFAULT x]`.
pub fn column_def(engine: &str, c: &Value) -> String {
    let mut s = format!("{} {}", ident(engine, c["name"].as_str().unwrap_or("")), c["data_type"].as_str().unwrap_or(""));
    if !c["nullable"].as_bool().unwrap_or(true) {
        s.push_str(" NOT NULL");
    }
    if let Some(d) = default_sql(engine, c) {
        s.push_str(&format!(" DEFAULT {d}"));
    }
    s.trim_end().to_string()
}

/// A column's default as SQL. MySQL reports a text default without its quotes (`new` for
/// `DEFAULT 'new'`); a PostgreSQL expression (`nextval(…)`, `'x'::text`) is left out for others.
fn default_sql(engine: &str, c: &Value) -> Option<String> {
    let d = c["default"].as_str()?;
    if d.is_empty() {
        // MySQL's `DEFAULT ''`; no default is null there.
        return matches!(engine, "mysql" | "mariadb").then(|| "''".to_string());
    }
    if !engine.starts_with("postgres") && (d.contains("::") || d.starts_with("nextval(")) {
        return None;
    }
    if !matches!(engine, "mysql" | "mariadb") {
        return Some(d.to_string());
    }
    let l = d.to_lowercase();
    let now = ["current_timestamp", "current_date", "current_time", "localtime", "now("].iter().any(|k| l.starts_with(k));
    // MySQL 8 marks an expression default, which must stand in parentheses.
    let expr = c["extra"].as_str().is_some_and(|e| e.to_lowercase().contains("default_generated"));
    // Digits as a number, but `007` or `1e3` of a text column would become 7 and 1000.
    let digits = d.strip_prefix('-').unwrap_or(d);
    let number = digits.parse::<f64>().is_ok() && digits.starts_with(|c: char| c.is_ascii_digit()) && digits.chars().all(|c| c.is_ascii_digit() || c == '.') && !(digits.len() > 1 && digits.starts_with('0') && !digits.starts_with("0."));
    Some(if now || l == "null" || number || d.starts_with(['\'', '(']) || l.starts_with("b'") || l.starts_with("x'") {
        d.to_string()
    } else if expr {
        format!("({d})")
    } else {
        sql_literal(engine, &Value::String(d.to_string()))
    })
}

/// A PostgreSQL identity column (`GENERATED … AS IDENTITY`).
fn is_identity(c: &Value) -> bool {
    c["extra"].as_str().is_some_and(|e| e.to_uppercase().contains("AS IDENTITY"))
}

/// `column_def` with what else a MySQL column has (AUTO_INCREMENT, ON UPDATE and its comment), or a
/// PostgreSQL one (its identity).
fn column_full(engine: &str, c: &Value) -> String {
    let mut s = column_def(engine, c);
    if engine.starts_with("postgres") && is_identity(c) {
        s.push_str(&format!(" {}", c["extra"].as_str().unwrap_or("")));
    }
    if matches!(engine, "mysql" | "mariadb") {
        let extra = c["extra"].as_str().unwrap_or("").to_lowercase();
        if extra.contains("auto_increment") {
            s.push_str(" AUTO_INCREMENT");
        }
        if let Some(k) = extra.find("on update ") {
            s.push_str(&format!(" ON UPDATE {}", extra[k + 10..].trim().to_uppercase()));
        }
        if let Some(t) = c["comment"].as_str().filter(|t| !t.is_empty()) {
            s.push_str(&format!(" COMMENT {}", sql_literal(engine, &Value::String(t.to_string()))));
        }
    }
    s
}

// ---------- selection statistics ----------

/// What the grid footer shows for the selected cells: how many, how many not NULL, and over the
/// numeric ones (numbers or text that reads as a number) their count, sum, min and max.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SelStats {
    pub cells: usize,
    pub filled: usize,
    pub nums: usize,
    pub sum: f64,
    pub min: f64,
    pub max: f64,
    /// Sum, min and max while every number is a whole one: exact, an f64 loses digits above 2^53.
    pub int: Option<(i128, i128, i128)>,
}

impl SelStats {
    pub fn avg(&self) -> Option<f64> {
        (self.nums > 0).then(|| self.sum / self.nums as f64)
    }

    /// Sum, min and max, each as (text shown, text copied).
    pub fn totals(&self) -> [(String, String); 3] {
        match self.int {
            Some((sum, min, max)) => [sum, min, max].map(|n| (group_digits(&n.to_string()), n.to_string())),
            None => [self.sum, self.min, self.max].map(|f| (fmt_num(f), f.to_string())),
        }
    }
}

pub fn sel_stats<'a>(cells: impl IntoIterator<Item = &'a Value>) -> SelStats {
    let mut s = SelStats { min: f64::INFINITY, max: f64::NEG_INFINITY, int: Some((0, i128::MAX, i128::MIN)), ..Default::default() };
    for v in cells {
        s.cells += 1;
        let n = match v {
            Value::Null => continue,
            Value::Number(n) => n.as_f64(),
            Value::String(t) => t.trim().parse::<f64>().ok().filter(|f| f.is_finite() && !t.trim().is_empty()),
            _ => None,
        };
        s.filled += 1;
        if let Some(f) = n {
            s.nums += 1;
            s.sum += f;
            s.min = s.min.min(f);
            s.max = s.max.max(f);
            s.int = s.int.zip(whole(v)).and_then(|((sum, min, max), n)| Some((sum.checked_add(n)?, min.min(n), max.max(n))));
        }
    }
    if s.nums == 0 {
        s.min = 0.0;
        s.max = 0.0;
        s.int = None;
    }
    s
}

/// A number for the footer: whole numbers without decimals, others with at most 4, thousands
/// separated by spaces ("1 234 567.5").
pub fn fmt_num(f: f64) -> String {
    if !f.is_finite() {
        return f.to_string();
    }
    let raw = if f.fract() == 0.0 && f.abs() < 1e15 { format!("{f:.0}") } else { format!("{f:.4}").trim_end_matches('0').trim_end_matches('.').to_string() };
    // -0.0, or a tiny negative rounded away: no "-0".
    group_digits(if raw == "-0" { "0" } else { &raw })
}

/// A number's text with its thousands separated by spaces.
fn group_digits(raw: &str) -> String {
    let (sign, body) = raw.strip_prefix('-').map_or(("", raw), |b| ("-", b));
    let (int, frac) = body.split_once('.').map_or((body, None), |(a, b)| (a, Some(b)));
    let mut grouped = String::new();
    for (i, ch) in int.chars().enumerate() {
        if i > 0 && (int.len() - i) % 3 == 0 {
            grouped.push(' ');
        }
        grouped.push(ch);
    }
    match frac {
        Some(fr) => format!("{sign}{grouped}.{fr}"),
        None => format!("{sign}{grouped}"),
    }
}

// ---------- query editor buffers ----------

/// An open query tab as kept between sessions.
#[derive(Clone, Debug, PartialEq)]
pub struct Buffer {
    pub conn: String,
    pub db: Option<String>,
    pub title: String,
    pub sql: String,
}

/// The buffers to keep: those with text, at most `max` (the last ones).
pub fn buffers_json(list: &[Buffer], max: usize) -> Value {
    let keep: Vec<&Buffer> = list.iter().filter(|b| !b.sql.trim().is_empty()).collect();
    let from = keep.len().saturating_sub(max);
    Value::Array(keep[from..].iter().map(|b| serde_json::json!({ "conn": b.conn, "db": b.db, "title": b.title, "sql": b.sql })).collect())
}

/// Buffers read back, those of connections in `known` only.
pub fn buffers_parse(v: &Value, known: &[String]) -> Vec<Buffer> {
    v.as_array()
        .into_iter()
        .flatten()
        .filter_map(|b| {
            let conn = b["conn"].as_str()?.to_string();
            let sql = b["sql"].as_str()?.to_string();
            (known.contains(&conn) && !sql.trim().is_empty()).then(|| Buffer { conn, db: b["db"].as_str().filter(|d| !d.is_empty()).map(str::to_string), title: b["title"].as_str().unwrap_or("").to_string(), sql })
        })
        .collect()
}

pub(crate) fn buffers_path() -> std::path::PathBuf {
    devsuite_server::default_data_dir().join("native-db-tabs.json")
}

/// Writes the buffers to `native-db-tabs.json` (not while a test screenshot is taken).
pub fn buffers_store(list: &[Buffer]) {
    if !can_write() {
        return;
    }
    if let Ok(t) = serde_json::to_string_pretty(&buffers_json(list, 30)) {
        let _ = crate::theme::write_atomic(&buffers_path(), &t);
    }
}

// ---------- import ----------

/// A file read for import: column names and rows of JSON values.
pub struct Sheet {
    pub columns: Vec<String>,
    pub rows: Vec<Vec<Value>>,
}

#[cfg(test)]
fn parse_csv(text: &str, sep: char) -> Sheet {
    scan_csv(text, sep).0
}

/// The names of an imported file made usable: without spaces around them, a blank one as
/// `column_N`, and a repeated one with a number. The rows are sent as name → value, so of two
/// columns with one name the first was dropped without a word; now the import names the extra one.
/// A column without a name and without values is removed.
fn clean_columns(sheet: &mut Sheet) {
    for k in (0..sheet.columns.len()).rev() {
        let empty = |r: &Vec<Value>| match r.get(k) {
            None | Some(Value::Null) => true,
            Some(v) => v.as_str().is_some_and(|s| s.trim().is_empty()),
        };
        if sheet.columns[k].trim().is_empty() && sheet.rows.iter().all(empty) {
            sheet.columns.remove(k);
            for r in sheet.rows.iter_mut().filter(|r| r.len() > k) {
                r.remove(k);
            }
        }
    }
    let mut seen = std::collections::HashSet::new();
    for (k, c) in sheet.columns.iter_mut().enumerate() {
        let base = if c.trim().is_empty() { format!("column_{}", k + 1) } else { c.trim().to_string() };
        let (mut name, mut n) = (base.clone(), 2);
        while !seen.insert(name.to_lowercase()) {
            name = format!("{base}_{n}");
            n += 1;
        }
        *c = name;
    }
}

/// Reads CSV text; also the line of a quote that is never closed (everything after it went into
/// that one cell).
fn scan_csv(text: &str, sep: char) -> (Sheet, Option<usize>) {
    let mut rows: Vec<Vec<String>> = vec![];
    let mut row = vec![];
    let mut cell = String::new();
    let mut quoted = false;
    let (mut line, mut quote_line, mut prev) = (1, 1, ' ');
    let mut it = text.trim_start_matches('\u{feff}').chars().peekable();
    while let Some(c) = it.next() {
        // `\r\n` counts once, at its `\r`.
        if c == '\r' || c == '\n' && prev != '\r' {
            line += 1;
        }
        prev = c;
        if quoted {
            if c == '"' {
                if it.peek() == Some(&'"') {
                    cell.push('"');
                    it.next();
                } else {
                    quoted = false;
                }
            } else {
                cell.push(c);
            }
        } else if c == '"' && cell.trim().is_empty() {
            // `a, "b, c"`: the spaces before an opening quote go (as Excel and LibreOffice read it).
            cell.clear();
            quoted = true;
            quote_line = line;
        } else if c == sep {
            row.push(std::mem::take(&mut cell));
        } else if c == '\n' || c == '\r' {
            if c == '\r' && it.peek() == Some(&'\n') {
                it.next();
            }
            row.push(std::mem::take(&mut cell));
            if !(row.len() == 1 && row[0].is_empty()) {
                rows.push(std::mem::take(&mut row));
            } else {
                row.clear();
            }
        } else {
            cell.push(c);
        }
    }
    if !cell.is_empty() || !row.is_empty() {
        row.push(cell);
        rows.push(row);
    }
    let mut columns = if rows.is_empty() { vec![] } else { rows.remove(0) };
    // A row longer than the header (a stray separator, a value with an unquoted comma): its
    // trailing empty cells go, and filled ones get a column of their own (`column_4`), so the
    // import fails on an unknown column instead of dropping those values without a word.
    for r in rows.iter_mut() {
        while r.len() > columns.len() && r.last().is_some_and(|v| v.is_empty()) {
            r.pop();
        }
        while r.len() > columns.len() {
            columns.push(format!("column_{}", columns.len() + 1));
        }
    }
    // Empty cells become NULL; the rest stay text (the database converts).
    let rows = rows.into_iter().map(|r| r.into_iter().map(|v| if v.is_empty() { Value::Null } else { Value::String(v) }).collect()).collect();
    (Sheet { columns, rows }, quoted.then_some(quote_line))
}

/// Clipboard text as rows of cells: tab-separated lines as spreadsheets and the grid copy them, a
/// cell with a tab, a line break or a quote in it being quoted. Text on one line without a tab,
/// or one JSON value, is a single cell as it is.
pub fn paste_grid(text: &str) -> Vec<Vec<String>> {
    if text.is_empty() {
        return vec![];
    }
    let t = text.trim();
    let json = t.starts_with(['{', '[']) && serde_json::from_str::<Value>(t).is_ok();
    let line = text.trim_end_matches(['\r', '\n']);
    if json || !line.contains(['\t', '\r', '\n']) {
        return vec![vec![if json { text } else { line }.to_string()]];
    }
    // A quote that is never closed (`"12 inch`) is part of the text: read as a quoted cell it took
    // in every row after it.
    grid_rows(text, true).or_else(|| grid_rows(text, false)).unwrap_or_default()
}

/// The rows of tab-separated text; `quotes`: a cell may be quoted. `None` when a quote is never
/// closed.
fn grid_rows(text: &str, quotes: bool) -> Option<Vec<Vec<String>>> {
    let (mut rows, mut row, mut cell) = (vec![], vec![], String::new());
    let mut quoted = false;
    // Something of a row was read since the last line break.
    let mut any = false;
    let mut it = text.chars().peekable();
    while let Some(c) = it.next() {
        any = true;
        match c {
            '"' if quoted && it.peek() == Some(&'"') => {
                cell.push('"');
                it.next();
            }
            '"' if quoted => quoted = false,
            _ if quoted => cell.push(c),
            '"' if quotes && cell.is_empty() => quoted = true,
            '\t' => row.push(std::mem::take(&mut cell)),
            '\r' if it.peek() == Some(&'\n') => {}
            '\r' | '\n' => {
                row.push(std::mem::take(&mut cell));
                rows.push(std::mem::take(&mut row));
                any = false;
            }
            _ => cell.push(c),
        }
    }
    if quoted {
        return None;
    }
    if any {
        row.push(cell);
        rows.push(row);
    }
    Some(rows)
}

/// A CREATE TABLE written on one line (SQLite keeps it as typed) with each column and constraint
/// on a line of its own. DDL that already has line breaks inside a statement is left as it is.
pub fn ddl_lines(ddl: &str) -> String {
    ddl.split('\n').map(ddl_line).collect::<Vec<_>>().join("\n")
}

fn ddl_line(st: &str) -> String {
    let c: Vec<char> = st.chars().collect();
    let up = st.trim_start().to_uppercase();
    if !up.starts_with("CREATE") || !up.split_whitespace().take(4).any(|w| w == "TABLE") {
        return st.to_string();
    }
    let mut out = String::new();
    let (mut depth, mut i, mut opened) = (0usize, 0, false);
    while i < c.len() {
        if matches!(c[i], '\'' | '"' | '`' | '[') {
            // Never closed: it goes on in the next line.
            let Some(e) = quote_close(&c, i, "sqlite").map(|e| e.clamp(i + 1, c.len())) else { return st.to_string() };
            out.extend(&c[i..e]);
            i = e;
            continue;
        }
        let mut eat = false;
        match c[i] {
            // Comments may hold commas and quotes: left as typed.
            '-' if c.get(i + 1) == Some(&'-') => return st.to_string(),
            '/' if c.get(i + 1) == Some(&'*') => return st.to_string(),
            // CREATE TABLE … AS SELECT: no column list.
            '(' if !opened && out.to_uppercase().split_whitespace().any(|w| w == "AS") => return st.to_string(),
            '(' => {
                depth += 1;
                out.push('(');
                if depth == 1 && !opened {
                    opened = true;
                    out.push_str("\n  ");
                    eat = true;
                }
            }
            ')' => {
                // The list opened first is the only one split.
                if depth == 1 {
                    out.push('\n');
                    out.push(')');
                    out.extend(&c[i + 1..]);
                    return out;
                }
                depth = depth.saturating_sub(1);
                out.push(')');
            }
            ',' if depth == 1 => {
                out.push_str(",\n  ");
                eat = true;
            }
            x => out.push(x),
        }
        i += 1;
        while eat && c.get(i).is_some_and(|x| x.is_whitespace()) {
            i += 1;
        }
    }
    // Not closed on this line: the statement goes on below, already laid out by hand.
    st.to_string()
}

/// A text file's content: UTF-8 (a BOM dropped), or UTF-16 with a BOM (what Excel's "Unicode
/// text" and PowerShell write). Other bytes that are no UTF-8: an error naming the encoding to use.
fn decode_text(bytes: &[u8]) -> Result<String, String> {
    let utf16 = |be: bool| -> Result<String, String> {
        let units: Vec<u16> = bytes[2..].chunks_exact(2).map(|p| if be { u16::from_be_bytes([p[0], p[1]]) } else { u16::from_le_bytes([p[0], p[1]]) }).collect();
        String::from_utf16(&units).map_err(|e| e.to_string())
    };
    match bytes {
        [0xFF, 0xFE, ..] => utf16(false),
        [0xFE, 0xFF, ..] => utf16(true),
        _ => {
            let b = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
            String::from_utf8(b.to_vec()).map_err(|_| crate::i18n::t("File không phải UTF-8: hãy lưu lại dưới dạng UTF-8 (CSV UTF-8 trong Excel)").to_string())
        }
    }
}

/// Reads a CSV, TSV, JSON (array of objects) or spreadsheet file, its column names made usable.
pub fn read_file(path: &std::path::Path) -> Result<Sheet, String> {
    let mut sheet = read_raw(path)?;
    clean_columns(&mut sheet);
    Ok(sheet)
}

/// One object per line (JSON Lines); an error names its line in the file.
fn json_lines(text: &str) -> Result<Vec<Value>, String> {
    text.lines()
        .enumerate()
        .filter(|(_, l)| !l.trim().is_empty())
        .map(|(k, l)| {
            serde_json::from_str(l).map_err(|e| {
                // serde counts lines within the text it got: always 1 here.
                let e = e.to_string();
                crate::i18n::tf(format!("Dòng {}: {}", k + 1, e.split(" at line ").next().unwrap_or(&e)))
            })
        })
        .collect()
}

fn read_raw(path: &std::path::Path) -> Result<Sheet, String> {
    let ext = path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    match ext.as_str() {
        "xlsx" | "xls" | "xlsm" | "ods" => {
            let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
            let sheets = strata_core::export::parse_spreadsheet(bytes).map_err(|e| e.to_string())?;
            let s = sheets.into_iter().next().ok_or(crate::i18n::t("File bảng tính không có trang nào"))?;
            Ok(Sheet { columns: s.columns, rows: s.rows })
        }
        "json" | "jsonl" | "ndjson" => {
            let text = decode_text(&std::fs::read(path).map_err(|e| e.to_string())?)?;
            let items: Vec<Value> = match serde_json::from_str::<Value>(&text) {
                Ok(Value::Array(a)) => a,
                Ok(v @ Value::Object(_)) => vec![v],
                // A broken array: where it breaks, not a complaint about its first line alone.
                Err(e) if text.trim_start().starts_with('[') => return Err(e.to_string()),
                _ => json_lines(&text)?,
            };
            // `[1, 2]` or `["a"]` have no fields to import.
            if items.iter().any(|it| !it.is_object()) {
                return Err(crate::i18n::t("File JSON phải là một mảng các object (hoặc mỗi dòng một object)").to_string());
            }
            let mut columns: Vec<String> = vec![];
            for it in &items {
                for k in it.as_object().into_iter().flat_map(|o| o.keys()) {
                    if !columns.contains(k) {
                        columns.push(k.clone());
                    }
                }
            }
            let rows = items
                .iter()
                .map(|it| {
                    columns
                        .iter()
                        .map(|c| match &it[c] {
                            v @ (Value::Object(_) | Value::Array(_)) => Value::String(v.to_string()),
                            v => v.clone(),
                        })
                        .collect()
                })
                .collect();
            Ok(Sheet { columns, rows })
        }
        _ => {
            let text = decode_text(&std::fs::read(path).map_err(|e| e.to_string())?)?;
            let first = text.lines().next().unwrap_or("");
            let sep = if ext == "tsv" || first.matches('\t').count() > first.matches(',').count() { '\t' } else if first.matches(';').count() > first.matches(',').count() { ';' } else { ',' };
            match scan_csv(&text, sep) {
                (_, Some(line)) => Err(crate::i18n::tf(format!("Dấu nháy mở ở dòng {line} không được đóng: phần còn lại của file bị đọc thành một ô"))),
                (sheet, None) => Ok(sheet),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Most tests below read SQL as MySQL does.
    fn format_sql(sql: &str) -> String {
        super::format_sql(sql, "mysql")
    }

    fn first_table(sql: &str) -> Option<String> {
        super::first_table(sql, "mysql")
    }

    // The completion as for a text whose engine is not known.
    fn aliases(sql: &str) -> HashMap<String, String> {
        super::aliases(sql, "")
    }

    fn in_text_or_comment(c: &[char], pos: usize) -> bool {
        super::in_text_or_comment(c, pos, "")
    }

    fn completions(c: &[char], pos: usize, tables: &[Value], words: &[(String, &'static str)], force: bool) -> (usize, Vec<(String, &'static str)>) {
        super::completions(c, pos, tables, words, force, "")
    }
    use serde_json::json;

    #[test]
    fn writes() {
        assert!(is_write("update t set a=1", "mysql"));
        assert!(is_write("  -- x\nDELETE FROM t", "postgres"));
        assert!(is_write("select 1; drop table t", "sqlite"));
        assert!(!is_write("select * from t where note = 'delete me'", "postgres"));
        assert!(!is_write("SELECT 1", "mysql"));
        assert!(is_write("with x as (select 1) delete from t", "postgres"));
        // A backslash does not escape a quote in PostgreSQL / SQLite: the DROP is seen.
        let sneaky = "SELECT * FROM files WHERE path = 'C:\\';\nDROP TABLE files; -- it's fine";
        assert!(is_write(sneaky, "postgres"));
        assert!(is_write(sneaky, "sqlite"));
        // In MySQL it does: the string runs to the `'` of "it's", one statement that fails to parse.
        assert!(!is_write(sneaky, "mysql"));
        // A quote left open: held as a write (fail closed).
        assert!(is_write("select 'a\\'; drop table t", "mysql"));
        assert!(!is_write("select 'it\\'s'", "mysql"));
        // PostgreSQL `#` is an operator, not a comment.
        assert!(is_write("select 2 # 3; drop table t", "postgres"));
    }

    #[test]
    fn writes_beyond_plain_dml() {
        for (sql, engine) in [
            ("EXEC dbo.purge_old", "mssql"),
            ("execute sp_rename 'a', 'b'", "mssql"),
            ("EXECUTE stmt USING 1", "postgres"),
            ("call cleanup()", "mysql"),
            ("DO $ BEGIN DELETE FROM t; END $", "postgres"),
            ("COPY t FROM '/tmp/x.csv'", "postgres"),
            ("select * into backup_t from t", "postgres"),
            ("SELECT a FROM t INTO OUTFILE '/tmp/a'", "mysql"),
            ("explain analyze delete from t", "postgres"),
            ("EXPLAIN (ANALYZE, BUFFERS) UPDATE t SET a = 1", "postgres"),
            ("explain analyse insert into t values (1)", "postgres"),
            ("merge into t using s on t.id = s.id when matched then delete", "postgres"),
            ("REPLACE INTO t VALUES (1)", "mysql"),
            ("grant all on t to bob", "postgres"),
            ("REVOKE select ON t FROM bob", "postgres"),
            ("with s as (select 1) merge into t using s on true when matched then delete", "postgres"),
            ("vacuum full t", "postgres"),
            ("LOAD DATA INFILE 'x' INTO TABLE t", "mysql"),
            ("/*!40000 DROP TABLE t */", "mysql"),
        ] {
            assert!(is_write(sql, engine), "{sql}");
        }
        for (sql, engine) in [
            ("explain select * from t", "postgres"),
            ("EXPLAIN ANALYZE SELECT * FROM t", "postgres"),
            ("explain delete from t", "postgres"),
            ("select replace(name, 'a', 'b') from t", "mysql"),
            ("select * from t where note = 'into the copy'", "postgres"),
            ("select update_time, executed_at from t", "postgres"),
            ("/* drop table t */ select 1", "mysql"),
            // Outside MySQL `/*! … */` is a plain comment.
            ("/*!40000 DROP TABLE t */ select 1", "postgres"),
        ] {
            assert!(!is_write(sql, engine), "{sql}");
        }
    }

    #[test]
    fn mysql_dash_needs_a_space() {
        // MySQL: `1--1` is 1 - -1, so the DROP after the `;` runs and must be seen.
        let s = "select 1--1; drop table t";
        assert_eq!(texts(s, "mysql"), vec!["select 1--1", "drop table t"]);
        assert!(is_write(s, "mysql"));
        assert_eq!(dangers(s, "mysql").len(), 1);
        // Elsewhere `--` always starts a comment.
        assert_eq!(texts(s, "postgres"), vec![s]);
        assert!(!is_write(s, "postgres"));
        // With a space (or at a line end) it is a comment in MySQL too.
        assert_eq!(texts("select 1; -- a; b\nselect 2", "mysql"), vec!["select 1", "-- a; b\nselect 2"]);
        assert!(!is_write("select 1 --\n", "mysql"));
        // E'…' escapes are PostgreSQL's only: in SQLite `\'` ends the string, the DROP is seen.
        let e = "select 1 e'a\\'; drop table t -- '";
        assert_eq!(dangers(e, "sqlite").first().map(|d| d.0), Some("DROP không hoàn tác được"));
        assert!(dangers(e, "postgres").is_empty());
        assert!(is_write("BULK INSERT t FROM 'f.csv'", "mssql"));
    }

    #[test]
    fn redis_commands() {
        assert!(!is_write("GET a\nHGETALL h\n  ttl a", "redis"));
        assert!(is_write("GET a\nDEL a", "redis"));
        assert!(is_write("set k v", "redis"));
        assert!(!is_write("CONFIG GET maxmemory", "redis"));
        assert!(is_write("config set maxmemory 1", "redis"));
        assert!(!is_write("client list", "redis"));
        assert!(is_write("CLIENT KILL ID 5", "redis"));
        // Comment lines do not run; a quoted command is still that command.
        assert!(!is_write("# DEL x\n// DEL y\nGET a", "redis"));
        assert!(is_write("\"DEL\" a", "redis"));
        assert!(!is_write("", "redis"));
        assert_eq!(redis_words("\"my key\" x y", 2), vec!["my key", "x"]);
        assert_eq!(redis_words("'open", 1), vec!["open"]);
        // A quote in a value is no open SQL string.
        assert!(dangers("SET k it's\nGET a", "redis").is_empty());
        assert_eq!(dangers("GET a\n\"FLUSHALL\"", "redis"), vec![("FLUSH xoá mọi khoá", "\"FLUSHALL\"".to_string())]);
        // One command per line: Ctrl+Enter runs the line at the cursor.
        assert_eq!(statements("GET a\n\n  DEL b  \n# c", "redis"), vec![(0, 5), (9, 14)]);
        assert_eq!(statement_at("GET a\nDEL b", 7, "redis"), Some((6, 11)));
    }

    #[test]
    fn mongo_statements() {
        let w = |s: &str| is_write(s, "mongodb");
        assert!(!w("db.users.find({a: 1}).sort({b: -1}).limit(5)"));
        assert!(!w("db.users.find({n: \"x.drop()\"})"));
        assert!(!w("db.users.countDocuments({})\ndb.users.distinct(\"city\")"));
        assert!(w("db.users.deleteOne({_id: 1})"));
        assert!(w("db.getCollection(\"a b\").insertOne({x: 1})"));
        assert!(w("db.t.aggregate([{$match: {}}, {$out: \"x\"}])"));
        assert!(!w("db.t.aggregate([{$match: {}}])"));
        assert!(!w("show collections"));
        assert!(!w("{ \"ping\": 1 }"));
        assert!(w("{ \"drop\": \"t\" }"));
        assert!(!w("db.runCommand({dbStats: 1})"));
        assert!(w("db.runCommand({delete: \"t\", deletes: []})"));
        assert!(w("db.t.find()\n  .limit(1)\ndb.t.drop()"));
        assert!(!w("// db.t.drop()\ndb.t.find()"));
        // Statements as Strata splits them: a line starting with `.` continues the call.
        let s = "db.a.find()\n  .limit(2)\n\ndb.b.count()";
        assert_eq!(statements(s, "mongodb"), vec![(0, 23), (25, 37)]);
        assert_eq!(range_texts(s, &statements(s, "mongodb"))[0], "db.a.find()\n  .limit(2)");
        let why = |s: &str| dangers(s, "mongodb").into_iter().map(|d| d.0).collect::<Vec<_>>();
        assert_eq!(why("db.t.deleteMany({})"), vec![MONGO_DELETE_ALL]);
        assert!(why("db.t.deleteMany({ a: 1 })").is_empty());
        assert_eq!(why("db.t.updateMany( { } , {$set: {a: 1}})"), vec![MONGO_UPDATE_ALL]);
        assert!(why("db.t.updateMany({a: 1}, {$set: {a: 2}})").is_empty());
        assert_eq!(why("db.t.remove()"), vec![MONGO_DELETE_ALL]);
        assert_eq!(why("db.t.drop()\ndb.dropDatabase()\ndb.runCommand({drop: 't'})").len(), 3);
        assert!(why("db.drop.find()").is_empty());
        assert_eq!(dangers("db.a.find()\ndb.t.deleteMany({})", "mongodb")[0].1, "db.t.deleteMany({})");
    }

    #[test]
    fn copies_in_list() {
        let cols = vec!["id".to_string(), "name".to_string()];
        let rows = vec![vec![json!(1), json!("O'x")], vec![json!(1), Value::Null], vec![json!(2.5), json!("a\\b")]];
        assert_eq!(copy_as(CopyAs::InList, "mysql", "t", &cols, &rows, true), "IN (1, 'O''x', 2.5, 'a\\\\b')");
        assert_eq!(copy_as(CopyAs::InList, "postgres", "t", &cols[..1], &[vec![Value::Null]], true), "IN (NULL)");
        assert!(COPY_AS.iter().any(|(f, _)| *f == CopyAs::InList));
    }

    #[test]
    fn env_switch_never_downgrades_production() {
        assert_eq!(effective_env("", Some("prod"), false), "prod");
        assert_eq!(effective_env("dev", Some("staging"), false), "staging");
        assert_eq!(effective_env("dev", None, false), "dev");
        assert_eq!(effective_env("prod", Some("dev"), false), "prod");
        assert_eq!(effective_env("prod", Some(""), false), "prod");
        // The environment file is unreadable: the switch is ignored.
        assert_eq!(effective_env("", Some("dev"), true), "");
    }

    fn scratch_dir(tag: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("devsuite-dbx-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn guarded_load_keeps_broken_files() {
        let d = scratch_dir("guard");
        let f = d.join("native-db-env.json");
        // Missing and blank: empty, no error.
        let g: Guarded<HashMap<String, String>> = load_guarded(&f, true);
        assert!(g.data.is_empty() && g.error.is_none());
        std::fs::write(&f, "  \n").unwrap();
        let g: Guarded<HashMap<String, String>> = load_guarded(&f, true);
        assert!(g.data.is_empty() && g.error.is_none());
        // Good.
        std::fs::write(&f, r#"{"a": "prod"}"#).unwrap();
        let g: Guarded<HashMap<String, String>> = load_guarded(&f, true);
        assert_eq!(g.data.get("a").map(String::as_str), Some("prod"));
        assert!(g.error.is_none());
        // Truncated: an error, the file untouched and a copy next to it.
        std::fs::write(&f, r#"{"a": "pro"#).unwrap();
        let g: Guarded<HashMap<String, String>> = load_guarded(&f, true);
        assert!(g.data.is_empty());
        assert!(g.error.as_deref().unwrap_or("").contains(".bad-"), "{:?}", g.error);
        assert_eq!(std::fs::read_to_string(&f).unwrap(), r#"{"a": "pro"#);
        let copies: Vec<_> = std::fs::read_dir(&d).unwrap().filter_map(|e| e.ok()).filter(|e| e.file_name().to_string_lossy().starts_with("native-db-env.json.bad-")).collect();
        assert_eq!(copies.len(), 1);
        // Without `aside`, no copy is made but it is still an error.
        let g: Guarded<Vec<Value>> = load_guarded(&f, false);
        assert!(g.error.is_some());
        // A folder where the file should be: cannot be read, an error (not "no data").
        let g: Guarded<Vec<Value>> = load_guarded(&d, true);
        assert!(g.error.is_some());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn formats() {
        let f = format_sql("select a, b, count(*) from orders o left join users u on u.id = o.user_id where a = 1 and b in (1,2) group by a order by b desc limit 10");
        assert_eq!(
            f,
            "SELECT\n  a,\n  b,\n  COUNT(*)\nFROM orders o\nLEFT JOIN users u\n  ON u.id = o.user_id\nWHERE a = 1\n  AND b IN (1, 2)\nGROUP BY a\nORDER BY b DESC\nLIMIT 10\n"
        );
        assert_eq!(format_sql("select a.* from t a"), "SELECT\n  a.*\nFROM t a\n");
        assert_eq!(format_sql("select 'a, b' from t; delete from t where x between 1 and 2"), "SELECT\n  'a, b'\nFROM t;\n\nDELETE FROM t\nWHERE x BETWEEN 1 AND 2\n");
    }

    #[test]
    fn csv() {
        let s = parse_csv("a,b\n1,\"x, \"\"y\"\"\"\n2,\n", ',');
        assert_eq!(s.columns, vec!["a", "b"]);
        assert_eq!(s.rows[0][1], json!("x, \"y\""));
        assert_eq!(s.rows[1][1], Value::Null);
    }

    #[test]
    fn er_and_diff() {
        let users = json!({"table":{"name":"users"},"columns":[{"name":"id","data_type":"int","primary_key":true,"nullable":false}],"foreign_keys":[]});
        let orders = json!({"table":{"name":"orders"},"columns":[{"name":"id","data_type":"int","primary_key":true},{"name":"user_id","data_type":"int"}],"foreign_keys":[{"columns":["user_id"],"ref_table":"users"}]});
        let m = er_mermaid("shop", &[users.clone(), orders.clone()]);
        assert!(m.contains("users ||--o{ orders : \"user_id\""));
        assert!(m.contains("int user_id FK"));
        let d = diff(&[users.clone(), orders.clone()], &[json!({"table":{"name":"users"},"columns":[{"name":"id","data_type":"bigint"}]})]);
        assert!(d.contains(&Diff::TableMissing("orders".into())));
        assert!(d.contains(&Diff::TypeDiffers("users".into(), "id".into(), "int".into(), "bigint".into())));
        let sql = diff_sql("mysql", &[users, orders], &d);
        assert!(sql.contains("CREATE TABLE `orders`"));
        assert!(sql.contains("MODIFY COLUMN `id` int"));
    }

    #[test]
    fn plans() {
        let set = json!({"columns":[{"name":"id"},{"name":"parent"},{"name":"notused"},{"name":"detail"}],"rows":[[2,0,0,"SCAN t"],[3,0,0,"SEARCH u USING INDEX x (id=?)"]]});
        let p = parse_plan("sqlite", &set).unwrap();
        assert_eq!(p.children.len(), 2);
        assert!(p.children[0].warn);
        let pg = json!({"columns":[{"name":"QUERY PLAN"}],"rows":[[[{"Plan":{"Node Type":"Hash Join","Total Cost":10.0,"Plans":[{"Node Type":"Seq Scan","Relation Name":"t","Total Cost":4.0}]}}]]]});
        let p = parse_plan("postgres", &pg).unwrap();
        assert_eq!(p.children[0].title, "Seq Scan on t");
        let my = json!({"columns":[{"name":"EXPLAIN"}],"rows":[["{\"query_block\":{\"select_id\":1,\"cost_info\":{\"query_cost\":\"2.0\"},\"table\":{\"table_name\":\"t\",\"access_type\":\"ALL\",\"cost_info\":{\"prefix_cost\":\"2.0\"}}}}"]]});
        let p = parse_plan("mysql", &my).unwrap();
        assert_eq!(p.children[0].title, "ALL on t");
        assert!(p.children[0].warn);
    }

    fn texts(sql: &str, engine: &str) -> Vec<String> {
        let c: Vec<char> = sql.chars().collect();
        statements(sql, engine).into_iter().map(|(a, b)| c[a..b].iter().collect()).collect()
    }

    #[test]
    fn splits_statements() {
        assert_eq!(texts("select 1; select 2;", "postgres"), vec!["select 1", "select 2"]);
        assert_eq!(texts("select ';' as a;\n-- x; y\nselect \"a;b\" /* ; */ from t", "sqlite"), vec!["select ';' as a", "-- x; y\nselect \"a;b\" /* ; */ from t"]);
        assert_eq!(texts("select 'it''s; ok'; select 'a\\'; b'", "mysql"), vec!["select 'it''s; ok'", "select 'a\\'; b'"]);
        // PostgreSQL / SQLite: a backslash is a plain character.
        assert_eq!(texts("select 'a\\'; select 2", "postgres"), vec!["select 'a\\'", "select 2"]);
        assert_eq!(texts("select 'C:\\'; drop table f", "sqlite"), vec!["select 'C:\\'", "drop table f"]);
        // … except in PostgreSQL E'…' strings.
        assert_eq!(texts("select E'a\\'; b'; select 2", "postgres"), vec!["select E'a\\'; b'", "select 2"]);
        assert_eq!(texts("select name'x\\'; select 2", "postgres"), vec!["select name'x\\'", "select 2"]);
        assert_eq!(texts("create function f() returns int as $$ begin return 1; end $$ language plpgsql; select f()", "postgres"), vec!["create function f() returns int as $$ begin return 1; end $$ language plpgsql", "select f()"]);
        assert_eq!(texts("select $1; select $body$ a; b $body$", "postgres"), vec!["select $1", "select $body$ a; b $body$"]);
        // A MySQL `#` comment; in PostgreSQL `#` is an operator and the text after it counts.
        assert_eq!(texts("select 2 # c; d\nselect 3", "mysql"), vec!["select 2 # c; d\nselect 3"]);
        assert_eq!(texts("select d #>> '{a}' from t; select 2 # 3; d\n", "postgres"), vec!["select d #>> '{a}' from t", "select 2 # 3", "d"]);
        assert_eq!(texts("select 1;\n-- only a comment\n;  ;", ""), vec!["select 1"]);
        assert!(texts("  \n -- nothing\n", "").is_empty());
        // Ranges are in chars, not bytes.
        assert_eq!(texts("select 'Hà Nội'; select 2", "mysql"), vec!["select 'Hà Nội'", "select 2"]);
        // A quote left open runs to the end.
        assert_eq!(texts("select 'a; drop table t", "postgres"), vec!["select 'a; drop table t"]);
    }

    #[test]
    fn statement_under_cursor() {
        let sql = "select 1;\nselect 2;\n\nselect 3";
        let at = |k: usize| statement_at(sql, k, "mysql").map(|(a, b)| sql.chars().skip(a).take(b - a).collect::<String>());
        assert_eq!(at(0).as_deref(), Some("select 1"));
        assert_eq!(at(4).as_deref(), Some("select 1"));
        // Right after the `;` on the same line: that statement.
        assert_eq!(at(9).as_deref(), Some("select 1"));
        assert_eq!(at(10).as_deref(), Some("select 2"));
        // On the blank line: the next statement.
        assert_eq!(at(20).as_deref(), Some("select 3"));
        assert_eq!(at(28).as_deref(), Some("select 3"));
        assert_eq!(at(99).as_deref(), Some("select 3"));
        assert_eq!(statement_at("\n\nselect 1", 0, ""), Some((2, 10)));
        assert_eq!(statement_at("select 1;\n\n", 11, ""), Some((0, 8)));
        assert_eq!(statement_at("", 0, ""), None);
    }

    #[test]
    fn risky_statements() {
        let why = |s: &str| dangers(s, "postgres").into_iter().map(|d| d.0).collect::<Vec<_>>();
        assert_eq!(why("delete from t"), vec!["DELETE không có WHERE: xoá mọi dòng"]);
        assert!(why("delete from t where id = 1").is_empty());
        assert_eq!(why("UPDATE t SET a = (SELECT max(x) FROM y WHERE y.k = 1)"), vec!["UPDATE không có WHERE: sửa mọi dòng"]);
        assert!(why("update t set a = 1 where id in (select id from u)").is_empty());
        assert!(why("insert into t values (1) on duplicate key update a = 1").is_empty());
        assert!(why("select 'drop table x'").is_empty());
        assert!(why("-- delete from t\nselect 1").is_empty());
        assert_eq!(why("drop table if exists t; truncate u").len(), 2);
        assert_eq!(why("with x as (select 1) delete from t"), vec!["DELETE không có WHERE: xoá mọi dòng"]);
        assert!(why("with x as (select id from u where a) delete from t where id in (select id from x)").is_empty());
        assert!(why("alter table t alter column c drop default").is_empty());
        assert_eq!(why("alter table t drop column c").len(), 1);
        assert!(why("select * from t").is_empty());
        assert_eq!(dangers("select 1; delete from t", "mysql").first().map(|d| d.1.as_str()), Some("delete from t"));
        // The reviewer's case: a backslash before the quote does not hide the DROP from PostgreSQL / SQLite.
        let sneaky = "SELECT * FROM files WHERE path = 'C:\\';\nDROP TABLE files; -- it's fine";
        assert_eq!(why(sneaky), vec!["DROP không hoàn tác được"]);
        assert_eq!(dangers(sneaky, "sqlite").len(), 1);
        // MySQL reads `\'` as an escape: the string ends at "it's"; nothing runs but a syntax error.
        assert!(dangers(sneaky, "mysql").is_empty());
        // A quote left open: held (fail closed).
        assert_eq!(dangers("select 'a\\'; drop table t", "mysql")[0].0, "Có dấu nháy chưa đóng: không tách được câu lệnh an toàn");
        assert_eq!(why("select 'oops"), vec!["Có dấu nháy chưa đóng: không tách được câu lệnh an toàn"]);
        assert!(dangers("select 'it\\'s'", "mysql").is_empty());
        assert_eq!(why("select E'x\\'; drop table t'"), Vec::<&str>::new());
        // Redis: one command per line.
        assert_eq!(dangers("FLUSHALL", "redis").len(), 1);
        assert_eq!(dangers("GET a\nFLUSHALL", "redis").len(), 1);
        assert_eq!(dangers("GET a\r\n  flushdb  \nSET b 1", "redis")[0].1, "flushdb");
        assert!(dangers("GET a\nSET b 1", "redis").is_empty());
    }

    #[test]
    fn error_positions() {
        let sql = "select *\nform users";
        let mysql = "error returned from database: 1064 (42000): You have an error in your SQL syntax; check the manual that corresponds to your MySQL server version for the right syntax to use near 'form users' at line 2";
        assert_eq!(error_pos(sql, mysql), Some(9));
        assert_eq!(line_col(sql, 9), (2, 1));
        assert_eq!(error_pos(sql, "error returned from database: syntax error at or near \"form\""), Some(9));
        assert_eq!(error_pos(sql, "error returned from database: (code: 1) near \"form\": syntax error"), Some(9));
        assert_eq!(error_pos("select * from userz u", "relation \"userz\" does not exist"), Some(14));
        assert_eq!(error_pos("select * from userz u", "Table 'shop.userz' doesn't exist"), Some(14));
        // A whole name, not the start of a longer one.
        assert_eq!(error_pos("select user_id from user", "no such table: user"), Some(20));
        assert_eq!(error_pos("select u.nam from users u", "Unknown column 'u.nam' in 'field list'"), Some(7));
        assert_eq!(error_pos("select * from", "syntax error at end of input"), Some(13));
        assert_eq!(error_pos("select 1;\nselect (", "You have an error in your SQL syntax; check the manual near '' at line 2"), Some(18));
        assert_eq!(error_pos("a\nb\nc", "something odd at line 3"), Some(4));
        assert_eq!(error_pos("select 1", "connection refused"), None);
        assert_eq!(line_col("ab\ncd", 4), (2, 2));
    }

    #[test]
    fn copies_cells() {
        let cols = vec!["id".to_string(), "name".to_string()];
        let rows = vec![vec![json!(1), json!("a\tb")], vec![Value::Null, json!("say \"hi\"")]];
        assert_eq!(copy_as(CopyAs::Tsv, "", "t", &cols, &rows, false), "1\t\"a\tb\"\n\t\"say \"\"hi\"\"\"");
        assert_eq!(copy_as(CopyAs::Tsv, "", "t", &cols, &rows[..1], true), "id\tname\n1\t\"a\tb\"");
        let csv_rows = vec![vec![json!(1), json!("a,b")], vec![Value::Null, json!(" c")]];
        assert_eq!(copy_as(CopyAs::Csv, "", "t", &cols, &csv_rows, false), "id,name\n1,\"a,b\"\n,\" c\"");
        let j = copy_as(CopyAs::Json, "", "t", &cols, &rows, true);
        assert_eq!(serde_json::from_str::<Value>(&j).unwrap(), json!([{ "id": 1, "name": "a\tb" }, { "id": null, "name": "say \"hi\"" }]));
        assert!(j.find("\"id\"").unwrap() < j.find("\"name\"").unwrap());
        let dup = copy_as(CopyAs::Json, "", "t", &["id".to_string(), "id".to_string()], &[vec![json!(1), json!(2)]], true);
        assert_eq!(serde_json::from_str::<Value>(&dup).unwrap(), json!([{ "id": 1, "id_2": 2 }]));
        assert_eq!(copy_as(CopyAs::Json, "", "t", &cols, &[], true), "[]");
        let ins = vec![vec![json!(1), json!("O'Neil \\ x"), json!(true)], vec![json!(2.5), Value::Null, json!(false)]];
        let cols3 = vec!["id".to_string(), "name".to_string(), "ok".to_string()];
        assert_eq!(
            copy_as(CopyAs::Insert, "mysql", "shop.users", &cols3, &ins, true),
            "INSERT INTO `shop`.`users` (`id`, `name`, `ok`) VALUES (1, 'O''Neil \\\\ x', TRUE);\nINSERT INTO `shop`.`users` (`id`, `name`, `ok`) VALUES (2.5, NULL, FALSE);"
        );
        assert_eq!(copy_as(CopyAs::Insert, "postgres", "users", &cols3, &ins[..1], true), "INSERT INTO \"users\" (\"id\", \"name\", \"ok\") VALUES (1, 'O''Neil \\ x', TRUE);");
        assert_eq!(sql_literal("sqlite", &json!({"a": 1})), "'{\"a\":1}'");
        let md = vec![vec![json!(1), json!("x|y\nz")], vec![Value::Null, json!("")]];
        assert_eq!(copy_as(CopyAs::Markdown, "", "t", &cols, &md, true), "| id | name |\n| --- | --- |\n| 1 | x\\|y<br>z |\n| NULL |  |");
    }

    #[test]
    fn table_and_sort() {
        assert_eq!(first_table("SELECT * FROM `shop`.`users` u WHERE 1").as_deref(), Some("shop.users"));
        assert_eq!(first_table("select a from \"public\".\"Orders\"").as_deref(), Some("public.Orders"));
        assert_eq!(first_table("select 1"), None);
        let cols = vec!["n".to_string(), "s".to_string()];
        let mut rows = vec![json!([10, "b"]), json!([null, "a"]), json!([3, "B"]), json!([3, "a"])];
        sort_rows(&cols, &mut rows, &[("n".into(), false), ("s".into(), true)]);
        assert_eq!(rows, vec![json!([null, "a"]), json!([3, "B"]), json!([3, "a"]), json!([10, "b"])]);
        sort_rows(&cols, &mut rows, &[("n".into(), true)]);
        assert_eq!(rows[0], json!([10, "b"]));
        assert_eq!(rows[3], json!([null, "a"]));
        let mut text = vec![json!(["10"]), json!(["9"]), json!(["x"])];
        sort_rows(&["v".to_string()], &mut text, &[("v".into(), false)]);
        assert_eq!(text, vec![json!(["9"]), json!(["10"]), json!(["x"])]);
    }

    #[test]
    fn batches() {
        let mut b = Batch::new(5, "select 1;\nupdate t set a = 1 where id = 2; create table x (a int)", "mysql");
        assert_eq!(b.stmts.len(), 3);
        assert_eq!(b.current(), Some(&(5, "select 1".to_string())));
        assert_eq!(b.stmts[1].0, 15);
        b.take(&json!({ "results": [{ "columns": [{ "name": "1" }], "rows": [[1]] }], "elapsed_ms": 3 }));
        assert_eq!(b.next, 1);
        assert!(!b.done());
        b.take(&json!({ "results": [{ "columns": [], "rows": [], "affected": 1 }], "elapsed_ms": 2.4 }));
        let r = b.results();
        assert_eq!(r["elapsed_ms"], json!(5));
        assert_eq!(r["results"][1]["_sql"], json!("update t set a = 1 where id = 2"));
        assert_eq!(r["results"][1]["_n"], json!(2));
        assert_eq!(set_label(1, &r["results"][1]), "2. UPDATE");
        // Stop: the running statement is the last.
        b.stop();
        assert_eq!(b.stmts.len(), 3);
        b.take(&json!({ "results": [] }));
        assert!(b.done());
        assert_eq!(b.sets[2]["message"], json!("OK"));
        assert_eq!(set_label(2, &b.sets[2]), "3. CREATE");
        let mut s = Batch::new(0, "select 1; select 2; select 3", "");
        s.take(&json!({ "results": [] }));
        s.stop();
        s.take(&json!({ "results": [] }));
        assert!(s.done());
        assert_eq!(s.sets.len(), 2);
        assert_eq!(set_label(0, &json!({})), "Kết quả 1");
        assert_eq!(verb("-- note\n  with x as (select 1) select * from x"), "WITH");
        let mut one = json!({ "results": [{ "columns": [] }, { "columns": [], "_sql": "keep" }] });
        tag_sets(&mut one, " call p() ");
        assert_eq!(one["results"][0]["_sql"], json!("call p()"));
        assert_eq!(one["results"][1]["_sql"], json!("keep"));
    }

    #[test]
    fn exports() {
        let cols = vec!["id".to_string(), "name".to_string()];
        let rows = vec![json!([1, "Hà Nội"]), json!([2, null])];
        assert_eq!(export_text(CopyAs::Csv, "", "t", &cols, &rows), "\u{feff}id,name\n1,Hà Nội\n2,\n");
        assert_eq!(export_text(CopyAs::Tsv, "", "t", &cols, &rows), "id\tname\n1\tHà Nội\n2\t\n");
        assert_eq!(export_text(CopyAs::Insert, "postgres", "t", &cols, &rows[1..]), "INSERT INTO \"t\" (\"id\", \"name\") VALUES (2, NULL);\n");
        let j: Value = serde_json::from_str(&export_text(CopyAs::Json, "", "t", &cols, &rows)).unwrap();
        assert_eq!(j, json!([{ "id": 1, "name": "Hà Nội" }, { "id": 2, "name": null }]));
        assert!(export_text(CopyAs::Markdown, "", "t", &cols, &[]).starts_with("| id | name |"));
        assert_eq!(EXPORT_AS.iter().map(|e| e.2).collect::<Vec<_>>(), vec!["csv", "tsv", "json", "sql", "md"]);
    }

    #[test]
    fn history_pins() {
        let mut l = vec![];
        history_add(&mut l, "a", Some("shop"), " select 1 ", "01/01 10:00", 3);
        history_add(&mut l, "a", None, "select 2", "01/01 10:01", 3);
        history_add(&mut l, "b", None, "select 3", "01/01 10:02", 3);
        assert!(history_pin(&mut l, "a", "select 1"));
        // A fourth entry drops the oldest unpinned one (select 2), not the pinned one.
        history_add(&mut l, "a", None, "select 4", "01/01 10:03", 3);
        let sqls = |v: &[Value]| v.iter().map(|h| h["sql"].as_str().unwrap().to_string()).collect::<Vec<_>>();
        assert_eq!(sqls(&l), vec!["select 1", "select 3", "select 4"]);
        // Running a pinned query again keeps the pin.
        history_add(&mut l, "a", None, "select 1", "01/01 10:04", 3);
        assert_eq!(l[2]["pin"], json!(true));
        history_pin(&mut l, "a", "select 4");
        assert_eq!(sqls(&history_view(&l, "a", false, "")), vec!["select 1", "select 4"]);
        assert!(!history_pin(&mut l, "a", "select 1"));
        assert_eq!(sqls(&history_view(&l, "a", false, "")), vec!["select 4", "select 1"]);
        assert_eq!(sqls(&history_view(&l, "a", true, "")), vec!["select 4", "select 1", "select 3"]);
        assert_eq!(sqls(&history_view(&l, "a", true, "SELECT 3")), vec!["select 3"]);
        // All the others pinned: nothing is dropped, the new one stays too.
        let mut p = vec![];
        history_add(&mut p, "a", None, "x", "", 1);
        history_pin(&mut p, "a", "x");
        history_add(&mut p, "a", None, "y", "", 1);
        history_pin(&mut p, "a", "y");
        history_add(&mut p, "a", None, "z", "", 1);
        assert_eq!(sqls(&p), vec!["x", "y", "z"]);
    }

    #[test]
    fn history_results() {
        let resp = json!({ "elapsed_ms": 12.6, "results": [{ "columns": [{ "name": "a" }], "rows": [[1], [2]] }, { "columns": [], "rows": [], "affected": 5 }] });
        assert_eq!(run_stats(&resp), (13, 7));
        assert_eq!(run_stats(&json!({})), (0, 0));
        let mut l = vec![];
        history_add(&mut l, "a", None, "select 1", "", 10);
        history_add(&mut l, "a", None, "select 2", "", 10);
        assert!(history_result(&mut l, "a", " select 1\n", 40, 1, None));
        assert_eq!((l[0]["ms"].clone(), l[0]["rows"].clone()), (json!(40), json!(1)));
        assert!(history_result(&mut l, "a", "select 1", 7, 0, Some("syntax error\nat line 2")));
        assert_eq!(l[0]["err"], json!("syntax error"));
        assert!(l[0].get("rows").is_none());
        assert!(history_result(&mut l, "a", "select 1", 5, 3, None));
        assert!(l[0].get("err").is_none());
        assert!(history_result(&mut l, "a", "select 1", 7, 0, Some("denied: IDENTIFIED BY 'hunter2'")));
        assert!(!l[0]["err"].as_str().unwrap().contains("hunter2"), "{}", l[0]["err"]);
        assert!(history_result(&mut l, "a", "select 1", 5, 3, None));
        assert!(!history_result(&mut l, "a", "select 9", 1, 1, None));
        // Running it again keeps the stats until the new result comes.
        history_add(&mut l, "a", None, "select 1", "", 10);
        assert_eq!(l[1]["sql"], json!("select 1"));
        assert_eq!(fmt_ms(850), "850 ms");
        assert_eq!(fmt_ms(1234), "1.2 s");
        assert_eq!(fmt_ms(125_000), "2 m 05 s");
    }

    #[test]
    fn grid_helpers() {
        let cols = vec!["id".to_string(), "description".to_string()];
        let row = json!([1, "x"]);
        assert_eq!(row_object(&cols, &row), json!({ "id": 1, "description": "x" }));
        assert_eq!(row_object(&cols, &json!([1])), json!({ "id": 1, "description": null }));
        let rows = vec![json!([12345, null]), json!([1, "a much longer text value here"])];
        let w = col_widths(&cols, &rows, 50, 7.0, 20.0, (60.0, 400.0));
        // "id" + room for an arrow = 5 chars, as "12345": 55, so the minimum.
        assert_eq!(w[0], 60.0);
        assert_eq!(w[1], 29.0 * 7.0 + 20.0);
        // Only the first row read: NULL (4) loses to the name (11 + 3).
        let w = col_widths(&cols, &rows, 1, 7.0, 20.0, (60.0, 400.0));
        assert_eq!(w[1], 14.0 * 7.0 + 20.0);
        assert_eq!(col_widths(&cols, &[json!([1, "x".repeat(500)])], 10, 7.0, 20.0, (60.0, 200.0))[1], 200.0);
    }

    #[test]
    fn snippet_insert() {
        assert!(snippets("postgres").iter().any(|(_, s)| s.contains("pg_total_relation_size")));
        assert!(snippets("mongodb").iter().all(|(_, s)| !s.contains("information_schema")));
        let mut t = String::new();
        assert_eq!(insert_snippet(&mut t, 0, 0, "SELECT 1;"), 9);
        assert_eq!(t, "SELECT 1;");
        // Inside a line: on lines of its own.
        let mut t = "ab".to_string();
        let end = insert_snippet(&mut t, 1, 1, "X");
        assert_eq!(t, "a\nX\nb");
        assert_eq!(end, 3);
        // The selection is replaced.
        let mut t = "héllo\nworld".to_string();
        let end = insert_snippet(&mut t, 0, 5, "Y");
        assert_eq!(t, "Y\nworld");
        assert_eq!(end, 1);
        // Past the end is clamped.
        let mut t = "a\n".to_string();
        assert_eq!(insert_snippet(&mut t, 99, 99, "Z"), 3);
        assert_eq!(t, "a\nZ");
    }

    #[test]
    fn saved_queries() {
        let mut l = vec![];
        saved_upsert(&mut l, "a", "Users", Some("shop"), "select * from users ");
        saved_upsert(&mut l, "a", "", None, "select id, name, email, created_at from customers where 1 = 1");
        saved_upsert(&mut l, "b", "Users", None, "select 1");
        saved_upsert(&mut l, "a", "Users", None, "select 2");
        assert_eq!(l.len(), 3);
        let a = saved_list(&l, "a");
        assert_eq!(a.len(), 2);
        assert_eq!(a[0]["name"], json!("select id, name, email, created_at from…"));
        assert_eq!(a[1]["sql"], json!("select 2"));
        assert_eq!(a[1]["db"], Value::Null);
        assert!(saved_remove(&mut l, "a", "Users"));
        assert!(!saved_remove(&mut l, "a", "Users"));
        assert_eq!(saved_list(&l, "b").len(), 1);
        assert_eq!(default_name("select\n  1"), "select 1");
    }

    #[test]
    fn tree_search() {
        assert_eq!(find_hit("Khách_Hàng", "HÀNG"), Some((6, 10)));
        assert_eq!(find_hit("orders", "  ord "), Some((0, 3)));
        assert_eq!(find_hit("orders", ""), None);
        assert_eq!(find_hit("ab", "abc"), None);
        assert_eq!(find_hit("users", "x"), None);
        let s = "Đơn hàng";
        let r = byte_range(s, find_hit(s, "hàng").unwrap());
        assert_eq!(&s[r], "hàng");
        assert_eq!(byte_range("ab", (1, 5)), 1..2);
        // A hit on the node itself or below it: shown (and opened).
        assert_eq!(tree_match(true, None), Some(true));
        assert_eq!(tree_match(false, Some(&[None, Some(true)])), Some(true));
        // Everything below is known and nothing matches: hidden.
        assert_eq!(tree_match(false, Some(&[Some(false), Some(false)])), Some(false));
        assert_eq!(tree_match(false, Some(&[])), Some(false));
        // Not loaded yet (or partly): it may hold a match, so it stays.
        assert_eq!(tree_match(false, None), None);
        assert_eq!(tree_match(false, Some(&[Some(false), None])), None);
    }

    #[test]
    fn scripts() {
        let cols = vec!["id".to_string(), "name".to_string()];
        assert_eq!(script_select("mysql", None, "users", &cols), "SELECT\n  `id`,\n  `name`\nFROM `users`\nLIMIT 100;\n");
        assert_eq!(script_select("postgres", Some("public"), "Users", &[]), "SELECT\n  *\nFROM \"public\".\"Users\"\nLIMIT 100;\n");
        assert_eq!(script_select("mssql", Some("dbo"), "t", &[]), "SELECT TOP 100\n  *\nFROM [dbo].[t];\n");
        assert_eq!(qualified("sqlite", Some(""), "a\"b"), "\"a\"\"b\"");
        let typed = vec![("id".to_string(), "int".to_string()), ("note".to_string(), String::new())];
        let ins = script_insert("postgres", None, "t", &typed);
        assert_eq!(ins, "INSERT INTO \"t\" (\n  \"id\",\n  \"note\"\n) VALUES (\n  NULL, -- id int\n  NULL -- note\n);\n");
        // One statement, an INSERT: it goes through the same write checks as any typed query.
        assert_eq!(statements(&ins, "postgres").len(), 1);
        assert!(is_write(&ins, "postgres"));
        assert!(dangers(&ins, "postgres").is_empty());
        assert_eq!(script_insert("mysql", None, "t", &[]), "INSERT INTO `t`\nVALUES ();\n");
        assert_eq!(script_ddl("  CREATE TABLE t (a int);; \n"), "CREATE TABLE t (a int);\n");
        assert_eq!(script_ddl("  "), "");
    }

    #[test]
    fn table_scripts() {
        let plain = vec![("id".to_string(), "auto_increment".to_string()), ("at".to_string(), "DEFAULT_GENERATED".to_string())];
        let s = script_copy("mysql", None, "kh", &plain);
        assert!(s.ends_with("\nCREATE TABLE `kh_copy` LIKE `kh`;\nINSERT INTO `kh_copy`\nSELECT * FROM `kh`;\n"), "{s}");
        assert!(s.starts_with("-- "));
        assert_eq!(statements(&s, "mysql").len(), 2);
        assert!(is_write(&s, "mysql") && dangers(&s, "mysql").is_empty());
        let s = script_copy("mysql", None, "kh", &[("id".into(), String::new()), ("sum".into(), "STORED GENERATED".into())]);
        assert!(s.ends_with("INSERT INTO `kh_copy` (`id`)\nSELECT `id` FROM `kh`;\n"), "{s}");
        let s = script_copy("postgres", Some("app"), "kh", &[("id".into(), "GENERATED ALWAYS AS IDENTITY".into())]);
        assert!(s.ends_with("CREATE TABLE \"app\".\"kh_copy\" (LIKE \"app\".\"kh\" INCLUDING ALL);\nINSERT INTO \"app\".\"kh_copy\" OVERRIDING SYSTEM VALUE\nSELECT * FROM \"app\".\"kh\";\n"), "{s}");
        assert!(script_copy("sqlite", None, "kh", &[]).ends_with("CREATE TABLE \"kh_copy\" AS\nSELECT * FROM \"kh\";\n"));
        assert_eq!(script_rename("mysql", None, "kh"), "RENAME TABLE `kh` TO `kh_new`;\n");
        assert_eq!(script_rename("postgres", Some("app"), "kh"), "ALTER TABLE \"app\".\"kh\" RENAME TO \"kh_new\";\n");
        assert_eq!(script_empty("postgres", None, "kh"), "TRUNCATE TABLE \"kh\";\n");
        // Running any of them asks first.
        for e in ["mysql", "postgres", "sqlite"] {
            assert!(is_write(&script_rename(e, None, "a`\"b"), e), "{e}");
            assert_eq!(dangers(&script_empty(e, None, "a`\"b"), e).len(), 1, "{e}");
            assert_eq!(dangers(&script_drop(e, None, "a`\"b"), e).len(), 1, "{e}");
        }
        // A long name keeps its suffix and is cut between characters.
        let long = name_with(&"ế".repeat(30), "_copy");
        assert!(long.ends_with("ế_copy") && long.len() <= 63);
    }

    #[test]
    fn running_query_snippets() {
        for e in ["mysql", "postgres"] {
            let v = snippets(e);
            let of = |label: &str| v.iter().find(|s| s.0 == label).map(|s| s.1.clone()).unwrap();
            assert!(!is_write(&of("Truy vấn đang chạy"), e), "{e}");
            // Stopping one is held on production.
            assert!(is_write(&of("Dừng một truy vấn"), e), "{e}");
        }
        assert!(snippets("sqlite").iter().all(|s| s.0 != "Dừng một truy vấn"));
    }

    #[test]
    fn find_and_replace() {
        assert_eq!(text_hits("SELECT Tên, tên FROM t", "TÊN", false), vec![7, 12]);
        assert_eq!(text_hits("SELECT Tên, tên FROM t", "tên", true), vec![12]);
        // No overlaps, and nothing for an empty search.
        assert_eq!(text_hits("aaaaa", "aa", false), vec![0, 2]);
        assert_eq!(text_hits("aaaaa", "aa", true), vec![0, 2]);
        assert!(text_hits("abc", "", true).is_empty() && text_hits("abc", "", false).is_empty());
        assert!(text_hits("a", "abc", true).is_empty());
        assert_eq!(replace_hits("ế x ế", &[0, 4], 1, "yy"), "yy x yy");
        assert_eq!(replace_hits("abcabc", &[3], 3, ""), "abc");
        // A stale position past the end is left out.
        assert_eq!(replace_hits("ab", &[1], 5, "x"), "ab");
    }

    #[test]
    fn update_delete_templates() {
        let cols = vec![("id".to_string(), "int".to_string()), ("name".to_string(), "text".to_string()), ("city".to_string(), String::new())];
        let pk = vec!["id".to_string()];
        let up = script_update("mysql", None, "kh", &cols, &pk);
        assert_eq!(up, "UPDATE `kh`\nSET\n  `name` = NULL, -- text\n  `city` = NULL\nWHERE `id` = NULL;\n");
        // One statement with a WHERE: not flagged as risky, but a write (prod still asks).
        assert_eq!(statements(&up, "mysql").len(), 1);
        assert!(dangers(&up, "mysql").is_empty());
        assert!(is_write(&up, "mysql"));
        let del = script_delete("postgres", Some("app"), "kh", &["a".to_string(), "b".to_string()]);
        assert_eq!(del, "DELETE FROM \"app\".\"kh\"\nWHERE \"a\" = NULL\n  AND \"b\" = NULL;\n");
        assert!(dangers(&del, "postgres").is_empty());
        // No key: a WHERE that matches nothing.
        assert_eq!(script_delete("sqlite", None, "t", &[]), "DELETE FROM \"t\"\nWHERE 1 = 0;\n");
        assert!(dangers(&script_delete("sqlite", None, "t", &[]), "sqlite").is_empty());
        // Only key columns: they are set too.
        assert!(script_update("sqlite", None, "t", &[("id".into(), "int".into())], &pk).contains("\"id\" = NULL -- int\nWHERE"));
    }

    #[test]
    fn structure_ddl() {
        let idx = serde_json::json!({ "name": "ix_city", "columns": ["city", "zip"], "unique": true, "primary": false });
        assert_eq!(index_ddl("mysql", None, "kh", &idx), "CREATE UNIQUE INDEX `ix_city` ON `kh` (`city`, `zip`);");
        let pk = serde_json::json!({ "name": "PRIMARY", "columns": ["id"], "unique": true, "primary": true });
        assert_eq!(index_ddl("postgres", Some("app"), "kh", &pk), "ALTER TABLE \"app\".\"kh\" ADD PRIMARY KEY (\"id\");");
        let pg = serde_json::json!({ "name": "i", "columns": ["a"], "unique": false, "primary": false, "definition": "CREATE INDEX i ON public.t USING btree (a)" });
        assert_eq!(index_ddl("postgres", None, "t", &pg), "CREATE INDEX i ON public.t USING btree (a);");
        let unnamed = serde_json::json!({ "columns": ["a", "b"] });
        assert_eq!(index_ddl("sqlite", None, "t", &unnamed), "CREATE INDEX \"idx_t_a_b\" ON \"t\" (\"a\", \"b\");");
        let fk = serde_json::json!({ "name": "fk_kh", "columns": ["kh_id"], "ref_schema": null, "ref_table": "kh", "ref_columns": ["id"] });
        assert_eq!(fk_ddl("mysql", None, "orders", &fk), "ALTER TABLE `orders`\n  ADD CONSTRAINT `fk_kh` FOREIGN KEY (`kh_id`) REFERENCES `kh` (`id`);");
        assert_eq!(fk_text(&fk), "kh_id → kh (id)");
        let fk2 = serde_json::json!({ "name": "", "columns": ["a", "b"], "ref_schema": "s", "ref_table": "t", "ref_columns": ["x", "y"] });
        assert_eq!(fk_text(&fk2), "a, b → s.t (x, y)");
        assert!(fk_ddl("postgres", None, "o", &fk2).contains("ADD FOREIGN KEY (\"a\", \"b\") REFERENCES \"s\".\"t\" (\"x\", \"y\")"));
        let c = serde_json::json!({ "name": "qty", "data_type": "int", "nullable": false, "default": "0" });
        assert_eq!(column_def("mysql", &c), "`qty` int NOT NULL DEFAULT 0");
        assert_eq!(column_def("sqlite", &serde_json::json!({ "name": "n", "data_type": "text", "nullable": true })), "\"n\" text");
    }

    #[test]
    fn selection_stats() {
        let cells = [serde_json::json!(1), serde_json::json!("2.5"), Value::Null, serde_json::json!("abc"), serde_json::json!(-4), serde_json::json!(true), serde_json::json!(" ")];
        let s = sel_stats(cells.iter());
        assert_eq!((s.cells, s.filled, s.nums), (7, 6, 3));
        assert_eq!((s.sum, s.min, s.max), (-0.5, -4.0, 2.5));
        assert!((s.avg().unwrap() + 0.5 / 3.0).abs() < 1e-9);
        let none = sel_stats([Value::Null, serde_json::json!("x")].iter());
        assert_eq!((none.nums, none.min, none.max, none.avg()), (0, 0.0, 0.0, None));
        assert_eq!(fmt_num(1234567.0), "1 234 567");
        assert_eq!(fmt_num(-1234.5), "-1 234.5");
        assert_eq!(fmt_num(0.333333333), "0.3333");
        assert_eq!(fmt_num(100.0), "100");
        assert_eq!(fmt_num(0.0), "0");
    }

    #[test]
    fn editor_buffers() {
        let b = |conn: &str, sql: &str| Buffer { conn: conn.into(), db: Some("shop".into()), title: format!("T {conn}"), sql: sql.into() };
        let list = vec![b("a", "select 1"), b("b", "  "), b("c", "select 3"), b("a", "select 4")];
        let v = buffers_json(&list, 2);
        // Empty ones are not kept; past the limit the oldest go.
        assert_eq!(v.as_array().unwrap().len(), 2);
        assert_eq!(v[0]["sql"], "select 3");
        let back = buffers_parse(&buffers_json(&list, 10), &["a".to_string()]);
        assert_eq!(back, vec![b("a", "select 1"), b("a", "select 4")]);
        // Odd entries are skipped; an empty database is none.
        let odd = serde_json::json!([{ "conn": "a" }, { "conn": "a", "sql": "x", "db": "" }, 5]);
        assert_eq!(buffers_parse(&odd, &["a".to_string()]), vec![Buffer { conn: "a".into(), db: None, title: String::new(), sql: "x".into() }]);
    }

    #[test]
    fn comment_toggle() {
        // A cursor: its line, and the cursor stays on its text.
        assert_eq!(toggle_comment("select 1\nselect 2", 11, 11), ("select 1\n-- select 2".to_string(), (14, 14)));
        assert_eq!(toggle_comment("select 1\n-- select 2", 14, 14), ("select 1\nselect 2".to_string(), (11, 11)));
        // Cursor inside the removed marker: to the start of the text.
        assert_eq!(toggle_comment("  --x", 3, 3), ("  x".to_string(), (2, 2)));
        // A selection over lines; blank lines stay blank; the result selects the whole lines.
        let (t, sel) = toggle_comment("a\n\nb\nc", 0, 4);
        assert_eq!(t, "-- a\n\n-- b\nc");
        assert_eq!(sel, (0, 10));
        assert_eq!(toggle_comment(&t, 0, 10).0, "a\n\nb\nc");
        // A selection ending at the start of a line does not take that line.
        assert_eq!(toggle_comment("a\nb", 0, 2).0, "-- a\nb");
        // Mixed: some lines not commented, so all are commented.
        assert_eq!(toggle_comment("-- a\nb", 0, 6).0, "-- -- a\n-- b");
        // Indented comments and `--` without a space come off too.
        assert_eq!(toggle_comment("  -- a\n\t--b", 0, 11).0, "  a\n\tb");
        // Empty text, past the end, Vietnamese text (char indexes).
        assert_eq!(toggle_comment("", 0, 0), ("-- ".to_string(), (3, 3)));
        assert_eq!(toggle_comment("Hà Nội", 99, 99).0, "-- Hà Nội");
        assert_eq!(toggle_comment("x\nHà", 3, 3), ("x\n-- Hà".to_string(), (6, 6)));
    }

    #[test]
    fn diff_sql_quotes_names() {
        let src = vec![json!({"table":{"name":"a`b"},"columns":[{"name":"c\"d","data_type":"int"}]})];
        let d = diff(&src, &[]);
        assert!(diff_sql("mysql", &src, &d).contains("CREATE TABLE `a``b`"));
        assert!(diff_sql("postgres", &src, &d).contains("\"c\"\"d\" int"));
    }

    #[test]
    fn alias_map() {
        let a = aliases("select * from orders o join shop.users as u on u.id = o.uid");
        assert_eq!(a.get("o").map(String::as_str), Some("orders"));
        assert_eq!(a.get("u").map(String::as_str), Some("users"));
    }

    /// The tokens a formatter must keep: words without case, the rest exactly.
    fn norm(s: &str) -> Vec<String> {
        tokens(s, "mysql")
            .into_iter()
            .map(|t| match t {
                Tok::Word(w) => format!("w:{}", w.to_lowercase()),
                Tok::Str(s) => format!("s:{s}"),
                Tok::Comment(s) => format!("c:{s}"),
                Tok::Punct(c) => format!("p:{c}"),
                Tok::Op(o) => format!("o:{o}"),
            })
            .collect()
    }

    #[test]
    fn formatter_keeps_strings_and_names() {
        // A doubled quote stays inside its string (was split into 'it' 's').
        assert_eq!(format_sql("select 'it''s' from t"), "SELECT\n  'it''s'\nFROM t\n");
        assert_eq!(format_sql("select \"a\"\"b\" from t"), "SELECT\n  \"a\"\"b\"\nFROM t\n");
        // E'…', N'…', X'…' stay one token: a space would change what they are.
        assert_eq!(format_sql("select E'a\\'b' as x, N'Hà' as y, x'0F'"), "SELECT\n  E'a\\'b' AS x,\n  N'Hà' AS y,\n  x'0F'\n");
        // PostgreSQL bodies are verbatim.
        let f = format_sql("create function f() returns int as $$ begin return 1; end $$ language sql");
        assert!(f.contains("$$ begin return 1; end $$"), "{f}");
        assert!(format_sql("select $body$ a;  b $body$, $1").contains("$body$ a;  b $body$"));
        // SQL Server names and array subscripts.
        assert_eq!(format_sql("select [my col] from [dbo].[t]"), "SELECT\n  [my col]\nFROM [dbo].[t]\n");
        assert_eq!(format_sql("select arr[1] from t"), "SELECT\n  arr[1]\nFROM t\n");
        assert_eq!(format_sql("select \"s\".\"t\".x from \"s\".\"t\""), "SELECT\n  \"s\".\"t\".x\nFROM \"s\".\"t\"\n");
        // Casts, exponents and signs stay together.
        assert_eq!(format_sql("select x::int, 1e-5, 2.5E+3 from t"), "SELECT\n  x::INT,\n  1e-5,\n  2.5E+3\nFROM t\n");
        assert_eq!(format_sql("select * from t where a = -1 and b = - 2"), "SELECT\n  *\nFROM t\nWHERE a = -1\n  AND b = -2\n");
        assert_eq!(format_sql("select 5 - -3"), "SELECT\n  5 - -3\n");
        // A sign before a negative number never becomes a `--` comment.
        assert_eq!(format_sql("select - -3"), "SELECT\n  - -3\n");
        // `#` (MySQL comment): the rest of its line stays as it is, then a new line.
        assert_eq!(format_sql("select 1 # note\nfrom t"), "SELECT\n  1 # note\nFROM t\n");
        assert_eq!(format_sql("select a # c\n, b from t"), "SELECT\n  a # c\n,\n  b\nFROM t\n");
        // Table names that read like keywords keep their case.
        assert_eq!(format_sql("select * from date d"), "SELECT\n  *\nFROM date d\n");
        assert_eq!(format_sql("insert into Text values (1)"), "INSERT INTO Text\nVALUES (1)\n");
        assert_eq!(format_sql("create table if not exists t (a int)"), "CREATE TABLE IF NOT EXISTS t(a INT)\n");
        // Unclosed string / comment: kept to the end.
        assert_eq!(format_sql("select 'abc"), "SELECT\n  'abc\n");
        assert_eq!(format_sql("select 1 /* open"), "SELECT\n  1 /* open\n");
        assert_eq!(format_sql(""), "\n");
    }

    #[test]
    fn formatter_changes_only_layout() {
        let samples = [
            "select a, b, count(*) from orders o left join users u on u.id = o.user_id where a = 1 and b in (1,2) group by a order by b desc limit 10",
            "select 'it''s; -- not a comment' as x, \"q\"\"q\" from t where y = 'a\\'b' -- trailing\nand z = 1",
            "select x::text, a->>'k', b #>> '{a,b}' from t",
            "SELECT * FROM t WHERE a=-1 OR b<>2 AND c>=-0.5e-3",
            "update t set a = a - -1, b = 'x' where id in (select id from u where v between 1 and 2)",
            "with x as (select 1 as n) select n from x union all select 2",
            "select [a]]b], `c``d` from `db`.`t` /* c */ where e = N'é'",
            "do $$ begin perform 1; end $$; select 1;",
            "select 1--x\n, 2",
            "select a-- b\n-c from t",
            "select 'Hà Nội', \"Đơn\" from \"Khách hàng\"",
        ];
        for s in samples {
            let f = format_sql(s);
            assert_eq!(norm(&f), norm(s), "{s}\n=>\n{f}");
            // Formatting twice gives the same text.
            assert_eq!(format_sql(&f), f, "{s}");
        }
    }

    #[test]
    fn completion_context() {
        let c = |s: &str| s.chars().collect::<Vec<char>>();
        assert!(in_text_or_comment(&c("select 'abc"), 11));
        assert!(!in_text_or_comment(&c("select 'a' x"), 11));
        assert!(in_text_or_comment(&c("select 'it''s"), 13));
        assert!(in_text_or_comment(&c("-- sel"), 6));
        assert!(!in_text_or_comment(&c("a -- c\nsel"), 10));
        assert!(!in_text_or_comment(&c("/* x */ se"), 10));
        assert!(in_text_or_comment(&c("/* x"), 4));
        // Double quotes hold names (and JSON keys): code, and a `'` inside them opens nothing.
        assert!(!in_text_or_comment(&c("{\"it's\": \"ti"), 12));
        assert!(!in_text_or_comment(&c("select \"Us"), 10));
        assert_eq!(owner_before(&c("u."), 1).as_deref(), Some("u"));
        assert_eq!(owner_before(&c("x \"Khách Hàng\"."), 14).as_deref(), Some("khách hàng"));
        assert_eq!(owner_before(&c("[dbo].[T]."), 9).as_deref(), Some("t"));
        assert_eq!(owner_before(&c(" ."), 1), None);
        assert_eq!(owner_before(&c("."), 0), None);
    }

    #[test]
    fn completion_items() {
        let tables = vec![json!({"table":{"name":"users"},"columns":[{"name":"id"},{"name":"user_name"},{"name":"email"}]}), json!({"table":{"name":"Khách Hàng"},"columns":[{"name":"mã"}]})];
        let words = completion_words(&tables);
        let at = |s: &str, force: bool| {
            let c: Vec<char> = s.chars().collect();
            let (st, items) = completions(&c, c.len(), &tables, &words, force);
            (st, items.into_iter().map(|(w, _)| w).collect::<Vec<_>>())
        };
        let (st, items) = at("select us", false);
        assert_eq!(st, 7);
        assert_eq!(&items[..2], &["users", "user_name"]);
        // Keywords come after names ("USING").
        assert!(items.iter().position(|w| w == "USING") > items.iter().position(|w| w == "user_name"));
        // Not in strings or comments, not for numbers, nothing for an empty word unless asked.
        assert!(at("select 'us", false).1.is_empty());
        assert!(at("-- us", false).1.is_empty());
        assert!(at("select 1", false).1.is_empty());
        assert!(at("select ", false).1.is_empty());
        assert_eq!(at("select ", true).1.first().map(String::as_str), Some("users"));
        // `alias.`: the columns in table order, through `AS`, commas and quoted names.
        assert_eq!(at("select * from users u where u.", false).1, vec!["id", "user_name", "email"]);
        assert_eq!(at("select * from a x, users as y where y.e", false).1, vec!["email"]);
        assert_eq!(at("select * from \"Khách Hàng\" k where k.", false).1, vec!["mã"]);
        assert_eq!(at("select \"Khách Hàng\".", false).1, vec!["mã"]);
        // A part of a name: `name` finds user_name (after names that start with it).
        assert!(at("select nam", false).1.contains(&"user_name".to_string()));
        // An Elasticsearch field path is matched whole.
        let es = vec![("title".to_string(), "column"), ("title.keyword".to_string(), "column")];
        let c: Vec<char> = "{\"match\": {\"title.k".chars().collect();
        let (st, items) = completions(&c, c.len(), &[], &es, false);
        assert_eq!((st, items), (12, vec![("title.keyword".to_string(), "column")]));
        // suggest: prefix first, then parts; never the word itself; nothing twice; capped.
        let pool = vec![("user_name".to_string(), "column"), ("names".to_string(), "table"), ("NAME".to_string(), "keyword"), ("names".to_string(), "column")];
        assert_eq!(suggest(&pool, "na", false, 10).into_iter().map(|x| x.0).collect::<Vec<_>>(), vec!["names", "NAME", "user_name"]);
        assert!(suggest(&pool, "name", false, 10).iter().all(|x| x.0 != "NAME"));
        assert_eq!(suggest(&pool, "", true, 2).len(), 2);
    }

    #[test]
    fn dollar_quotes_by_engine() {
        // MySQL: `$a$` is a name, so the DROP between two of them is its own statement.
        let sql = "select $a$; drop table t; select $a$";
        assert_eq!(texts(sql, "mysql").len(), 3);
        assert_eq!(dangers(sql, "mysql").len(), 1);
        // PostgreSQL: one body.
        assert_eq!(texts("select $a$; drop table t; $a$", "postgres").len(), 1);
        // A quote inside a PostgreSQL body is no open string: a read stays a read.
        assert!(!is_write("select $$it's$$ as x", "postgres"));
        assert!(!is_write("select $q$ drop table t $q$", "postgres"));
        assert!(is_write("select $$x$$; drop table t", "postgres"));
        // Never closed: held as a write.
        assert!(is_write("select $$it's", "postgres"));
        // Elsewhere nothing changes.
        assert!(is_write("select $$it's$$", "mysql"));
    }

    #[test]
    fn explain_wraps() {
        assert_eq!(explain_sql("postgres", "select 1;").as_deref(), Some("EXPLAIN (FORMAT JSON) select 1"));
        // A plain EXPLAIN is not doubled.
        assert_eq!(explain_sql("mysql", "explain select * from t").as_deref(), Some("EXPLAIN FORMAT=JSON select * from t"));
        assert_eq!(explain_sql("mysql", "EXPLAIN FORMAT=TREE select 1").as_deref(), Some("EXPLAIN FORMAT=JSON select 1"));
        assert_eq!(explain_sql("sqlite", "explain query plan select 1").as_deref(), Some("EXPLAIN QUERY PLAN select 1"));
        assert_eq!(explain_sql("postgres", "EXPLAIN (COSTS OFF) select 1").as_deref(), Some("EXPLAIN (FORMAT JSON) select 1"));
        // With ANALYZE (it would run the statement) it is left alone.
        assert_eq!(explain_sql("postgres", "explain analyze delete from t").as_deref(), Some("EXPLAIN (FORMAT JSON) explain analyze delete from t"));
        assert_eq!(explain_sql("postgres", "explain (analyze) delete from t").as_deref(), Some("EXPLAIN (FORMAT JSON) explain (analyze) delete from t"));
        assert_eq!(explain_sql("postgres", "explain verbose select 1").as_deref(), Some("EXPLAIN (FORMAT JSON) explain verbose select 1"));
        // A name that starts with "explain" is no keyword.
        assert_eq!(explain_sql("mysql", "explained").as_deref(), Some("EXPLAIN FORMAT=JSON explained"));
        assert_eq!(explain_sql("redis", "x"), None);
    }

    #[test]
    fn plan_notes_and_hottest() {
        // EXPLAIN ANALYZE: an estimate 10× off, a sort spilled to disk.
        let pg = json!({"rows":[[[{"Plan":{"Node Type":"Sort","Total Cost":100.0,"Plan Rows":10,"Actual Rows":5000,"Sort Method":"external merge","Sort Space Type":"Disk","Plans":[{"Node Type":"Seq Scan","Relation Name":"t","Total Cost":90.0,"Plan Rows":5000,"Actual Rows":4800,"Rows Removed by Filter":100000}]}}]]]});
        let p = parse_plan("postgres", &pg).unwrap();
        assert_eq!(p.notes, vec![NOTE_ESTIMATE, NOTE_DISK]);
        assert!(p.children[0].notes.is_empty());
        assert!(p.children[0].detail.iter().any(|(k, v)| k == "Rows Removed by Filter" && v == "100000"));
        assert_eq!(plan_hottest(&p).map(|h| h.0), Some("Seq Scan on t"));
        assert!(!pg_misestimate(Some(1.0), Some(50.0)));
        assert!(pg_misestimate(Some(0.0), Some(200.0)));
        assert!(!pg_misestimate(Some(10.0), None));
        // MySQL / MariaDB with costs as numbers.
        let my = json!({"query_block":{"cost_info":{"query_cost":8.0},"table":{"table_name":"t","access_type":"ALL","cost_info":{"prefix_cost":8.0}}}});
        let p = parse_plan("mysql", &json!({"rows":[[my.to_string()]]})).unwrap();
        assert!((p.children[0].weight - 1.0).abs() < 1e-6);
        assert_eq!(p.children[0].cost, Some(8.0));
        // SQLite has no costs.
        let cols = json!([{"name":"id"},{"name":"parent"},{"name":"notused"},{"name":"detail"}]);
        assert_eq!(plan_hottest(&parse_plan("sqlite", &json!({"columns": cols, "rows":[[2,0,0,"SCAN t"]]})).unwrap()), None);
    }

    #[test]
    fn completion_by_context() {
        let tables = vec![
            json!({"table":{"name":"orders"},"columns":[{"name":"id"},{"name":"total"},{"name":"user_id"}]}),
            json!({"table":{"name":"users"},"columns":[{"name":"id"},{"name":"email"},{"name":"tier"}]}),
            json!({"table":{"name":"tickets"},"columns":[{"name":"title"}]}),
        ];
        let words = completion_words(&tables);
        let at = |s: &str, force: bool| {
            let c: Vec<char> = s.chars().collect();
            completions(&c, c.len(), &tables, &words, force).1.into_iter().map(|(w, _)| w).collect::<Vec<_>>()
        };
        // After FROM / JOIN: tables first ("tickets" before the shorter column "tier").
        assert_eq!(at("select * from users u join ti", false)[0], "tickets");
        assert_eq!(at("select * from a, t", false)[0], "tickets");
        // In WHERE: the columns of the tables read come first.
        assert_eq!(at("select * from users where ti", false)[0], "tier");
        assert_eq!(at("select * from orders where t", false)[0], "total");
        // Ctrl+Space in the select list: that table's columns first (shorter first).
        let c: Vec<char> = "select  from users".chars().collect();
        let (_, items) = completions(&c, 7, &tables, &words, true);
        assert_eq!(items.iter().take(3).map(|x| x.0.as_str()).collect::<Vec<_>>(), vec!["id", "tier", "email"]);
        // Other statements of the script do not count.
        assert_eq!(at("select * from users;\nselect * from orders where t", false)[0], "total");
        assert_eq!(find_word_last("a from b, from_x", "from"), Some(2));
    }

    #[test]
    fn import_files() {
        let d = scratch_dir("import");
        // UTF-16 LE with a BOM (Excel "Unicode text"), tab-separated.
        let mut b = vec![0xFF, 0xFE];
        b.extend("a\tb\r\n1\tHà\r\n".encode_utf16().flat_map(|u| u.to_le_bytes()));
        std::fs::write(d.join("x.txt"), &b).unwrap();
        let s = read_file(&d.join("x.txt")).unwrap();
        assert_eq!(s.columns, vec!["a", "b"]);
        assert_eq!(s.rows[0][1], json!("Hà"));
        // JSON with a UTF-8 BOM (Notepad, PowerShell).
        std::fs::write(d.join("y.json"), "\u{feff}[{\"a\": 1}]").unwrap();
        assert_eq!(read_file(&d.join("y.json")).unwrap().rows, vec![vec![json!(1)]]);
        // Not UTF-8: an error, not garbage.
        std::fs::write(d.join("z.csv"), [b'a', b',', 0xE0, b'\n']).unwrap();
        assert!(read_file(&d.join("z.csv")).is_err());
        let _ = std::fs::remove_dir_all(&d);
        // Rows longer than the header: values get a column, trailing empty cells go.
        let s = parse_csv("a,b\n1,2,\n3,4,5\n", ',');
        assert_eq!(s.columns, vec!["a", "b", "column_3"]);
        assert_eq!(s.rows[0], vec![json!("1"), json!("2")]);
        assert_eq!(s.rows[1], vec![json!("3"), json!("4"), json!("5")]);
    }

    #[test]
    fn er_keeps_matches_and_misc() {
        let t = |n: &str, refs: &[&str]| json!({"table":{"name":n},"columns":[],"foreign_keys":refs.iter().map(|r| json!({"columns":["x"],"ref_table":r})).collect::<Vec<_>>()});
        let all = vec![t("a_log", &["orders"]), t("b_log", &["orders"]), t("orders", &[])];
        let (sub, matched) = er_subset(&all, "orders", 1);
        assert_eq!(matched, 1);
        assert_eq!(sub[0]["table"]["name"], json!("orders"));
        assert_eq!(er_subset(&all, "orders", 9).0.len(), 3);
        let src = vec![json!({"table":{"name":"t"},"columns":[{"name":"c","data_type":"int"}]})];
        let d = diff(&src, &[json!({"table":{"name":"t"},"columns":[{"name":"c","data_type":"bigint"}]})]);
        assert_eq!(diff_sql("mssql", &src, &d), "ALTER TABLE [t] ALTER COLUMN [c] int;\n");
        assert_eq!(fmt_num(-0.0), "0");
        assert_eq!(fmt_num(-0.00001), "0");
    }

    #[test]
    fn alias_lists_and_quotes() {
        let a = aliases("select * from \"app\".\"Users\" u join shop.orders as o on 1=1, items i -- from fake f\nwhere x in (select 1 from logs l)");
        assert_eq!(a.get("u").map(String::as_str), Some("Users"));
        assert_eq!(a.get("o").map(String::as_str), Some("orders"));
        assert_eq!(a.get("l").map(String::as_str), Some("logs"));
        assert_eq!(a.get("f"), None);
        let b = aliases("select * from a x, b y where 1");
        assert_eq!((b.get("x").map(String::as_str), b.get("y").map(String::as_str)), (Some("a"), Some("b")));
        // A keyword after the name is no alias.
        assert_eq!(aliases("select * from t where a").get("where"), None);
        assert_eq!(aliases("delete from `my db`.`t``x` z").get("z").map(String::as_str), Some("t`x"));
        assert!(aliases("select * from").is_empty());
    }

    #[test]
    fn plan_costs_and_text() {
        // PostgreSQL: each step's own share (the join's cost includes the scan under it).
        let pg = json!({"columns":[{"name":"QUERY PLAN"}],"rows":[[[{"Plan":{"Node Type":"Hash Join","Total Cost":10.0,"Plans":[{"Node Type":"Seq Scan","Relation Name":"t","Alias":"x","Total Cost":4.0,"Filter":"(a = 1)"}]}}]]]});
        let p = parse_plan("postgres", &pg).unwrap();
        assert!((p.weight - 0.6).abs() < 1e-6 && (p.children[0].weight - 0.4).abs() < 1e-6);
        assert_eq!(plan_stats(&p), (1, 1, 0));
        let text = plan_text(&p);
        assert!(text.starts_with("Hash Join  [60%]\n    Total Cost: 10.0\n"), "{text}");
        assert!(text.contains("\n  Seq Scan on t x  [40%]  "), "{text}");
        assert!(text.contains("\n      Filter: (a = 1)\n"), "{text}");
        // A Limit costs less than its input: no negative share.
        let lim = json!({"rows":[[[{"Plan":{"Node Type":"Limit","Total Cost":1.0,"Plans":[{"Node Type":"Index Scan","Total Cost":50.0}]}}]]]});
        assert_eq!(parse_plan("postgres", &lim).unwrap().weight, 0.0);
        assert!(parse_plan("postgres", &json!({"rows":[[[{}]]]})).is_none());
        // MySQL: tables of a nested loop by the difference of their prefix costs; sorts noted.
        let my = json!({"query_block":{"cost_info":{"query_cost":"10.0"},"ordering_operation":{"using_filesort":true,"nested_loop":[{"table":{"table_name":"a","access_type":"ref","cost_info":{"prefix_cost":"4.0"}}},{"table":{"table_name":"b","access_type":"ALL","cost_info":{"prefix_cost":"10.0"}}}]}}});
        let set = json!({"rows":[[my.to_string()]]});
        let p = parse_plan("mysql", &set).unwrap();
        assert_eq!(p.weight, 0.0);
        let order = &p.children[0];
        assert_eq!(order.notes, vec![NOTE_SORT]);
        let nl = &order.children[0];
        assert_eq!(nl.title, "nested loop");
        assert!((nl.children[0].weight - 0.4).abs() < 1e-6 && (nl.children[1].weight - 0.6).abs() < 1e-6);
        assert_eq!(plan_stats(&p), (4, 1, 1));
        assert!(parse_plan("mysql", &json!({"rows":[["{}"]]})).is_none());
        // SQLite: a row that is its own parent, a loop and text ids do not hang; temp B-trees noted.
        let cols = json!([{"name":"id"},{"name":"parent"},{"name":"notused"},{"name":"detail"}]);
        let p = parse_plan("sqlite", &json!({"columns": cols, "rows":[[0,0,0,"SCAN self"],["2","0",0,"SCAN t"],[3,2,0,"USE TEMP B-TREE FOR ORDER BY"],[2,3,0,"loop"],[5,0,0,"SCAN CONSTANT ROW"]]})).unwrap();
        assert_eq!(p.children.iter().map(|c| c.title.as_str()).collect::<Vec<_>>(), vec!["SCAN t", "SCAN CONSTANT ROW"]);
        assert!(p.children[0].warn && !p.children[1].warn);
        assert_eq!(p.children[0].children[0].notes, vec![NOTE_SORT]);
        // The row that leads back up the loop is not walked again.
        assert!(p.children[0].children[0].children.is_empty());
        // An empty plan: no steps.
        assert_eq!(plan_stats(&parse_plan("sqlite", &json!({"columns": cols, "rows": []})).unwrap()), (0, 0, 0));
    }

    #[test]
    fn routine_bodies_stay_whole() {
        // SQLite triggers and MySQL routines keep the `;` of their BEGIN … END body.
        let trg = "create trigger t after insert on a begin update b set n = n + 1; insert into c values (new.x); end; select 1";
        assert_eq!(texts(trg, "sqlite"), vec!["create trigger t after insert on a begin update b set n = n + 1; insert into c values (new.x); end", "select 1"]);
        let proc = "CREATE PROCEDURE p(x INT) BEGIN IF x > 0 THEN SELECT CASE WHEN x = 1 THEN 'a' ELSE 'b' END; END IF; CASE x WHEN 2 THEN SELECT 2; END CASE; END; DROP TABLE t";
        assert_eq!(texts(proc, "mysql").len(), 2);
        assert_eq!(texts(proc, "mysql")[1], "DROP TABLE t");
        assert_eq!(dangers(proc, "mysql").len(), 1);
        // `new.end` is a column; a DEFINER before the kind is read.
        let t2 = "create definer=`root`@`%` trigger t before update on a for each row begin set new.end = 1; end; select 2";
        assert_eq!(texts(t2, "mysql").len(), 2);
        // PostgreSQL BEGIN ATOMIC bodies.
        assert_eq!(texts("create function f() returns int language sql begin atomic select 1; end; select f()", "postgres").len(), 2);
        // A transaction and a view with an `event` column are no routines.
        assert_eq!(texts("begin; update t set a = 1 where id = 1; commit;", "mysql").len(), 3);
        assert_eq!(texts("create view v as select event, begin from t; select 1", "mysql").len(), 2);
        // A body never closed: split on every `;` again, so the DROP after it is seen.
        let open = "create procedure p() begin select 1; drop table t";
        assert_eq!(texts(open, "mysql"), vec!["create procedure p() begin select 1", "drop table t"]);
        assert_eq!(dangers(open, "mysql").len(), 1);
        // Batch runs the routine as one statement.
        assert_eq!(Batch::new(0, trg, "sqlite").stmts.len(), 2);
    }

    #[test]
    fn mysql_delimiter_scripts() {
        let s = "DELIMITER //\nCREATE PROCEDURE p()\nBEGIN\n  SELECT 1;\nEND//\nDELIMITER ;\nCALL p();\nDROP TABLE t";
        assert_eq!(texts(s, "mysql"), vec!["CREATE PROCEDURE p()\nBEGIN\n  SELECT 1;\nEND", "CALL p()", "DROP TABLE t"]);
        assert!(is_write(s, "mysql"));
        assert_eq!(dangers(s, "mysql").len(), 1);
        // The DELIMITER line itself is no statement, and does not hide what follows it.
        assert!(is_write("DELIMITER $$\nDROP TABLE t$$", "mysql"));
        assert_eq!(dangers("delimiter $$\ndrop table t $$\n", "mysql").len(), 1);
        assert_eq!(texts("delimiter ;;\nselect 1;; select 2;;", "mysql"), vec!["select 1", "select 2"]);
        // Only the mysql client has it.
        assert_eq!(texts("delimiter //\nselect 1", "postgres"), vec!["delimiter //\nselect 1"]);
        // The formatter keeps those lines whole, on lines of their own.
        let f = format_sql(s);
        assert!(f.lines().any(|l| l == "DELIMITER //") && f.lines().any(|l| l == "DELIMITER ;"), "{f}");
        let st = texts(&f, "mysql");
        assert_eq!(st.len(), 3, "{f}");
        assert!(st[0].starts_with("CREATE PROCEDURE p()") && st[0].ends_with("END"), "{f}");
    }

    #[test]
    fn more_writes_and_risks() {
        // SQLite: `$a$` is a parameter, not a body that hides the DROP.
        let sql = "select $a$; drop table t; select $a$";
        assert_eq!(texts(sql, "sqlite").len(), 3);
        assert_eq!(dangers(sql, "sqlite").len(), 1);
        for (sql, engine) in [("SET GLOBAL read_only = 0", "mysql"), ("select pg_terminate_backend(123)", "postgres"), ("SELECT setval('s', 1)", "postgres"), ("PRAGMA foreign_keys = OFF", "sqlite")] {
            assert!(is_write(sql, engine), "{sql}");
        }
        for (sql, engine) in [("set names utf8mb4", "mysql"), ("SET search_path TO app", "postgres"), ("PRAGMA table_info(t)", "sqlite")] {
            assert!(!is_write(sql, engine), "{sql}");
        }
        // EXPLAIN ANALYZE runs the statement: an UPDATE / DELETE without WHERE is held.
        let why = |s: &str| dangers(s, "postgres").into_iter().map(|d| d.0).collect::<Vec<_>>();
        assert_eq!(why("explain analyze delete from t"), vec!["DELETE không có WHERE: xoá mọi dòng"]);
        assert_eq!(why("EXPLAIN (ANALYZE, BUFFERS) UPDATE t SET a = 1"), vec!["UPDATE không có WHERE: sửa mọi dòng"]);
        assert!(why("explain delete from t").is_empty());
        assert!(why("explain analyze select * from t where a for update").is_empty());
        // Stopping the server.
        assert_eq!(dangers("shutdown", "mysql")[0].0, SHUTDOWN);
        assert_eq!(dangers("GET a\nSHUTDOWN NOSAVE", "redis"), vec![(SHUTDOWN, "SHUTDOWN NOSAVE".to_string())]);
        assert_eq!(dangers("db.shutdownServer()\ndb.adminCommand({shutdown: 1})\ndb.t.find()", "mongodb").len(), 2);
    }

    #[test]
    fn import_quotes_and_json_shapes() {
        // Spaces before an opening quote: the quoted value, comma and all.
        let s = parse_csv("a,b\n1, \"x, y\"\n", ',');
        assert_eq!(s.rows[0], vec![json!("1"), json!("x, y")]);
        let d = scratch_dir("import2");
        std::fs::write(d.join("n.json"), "[1, 2]").unwrap();
        assert!(read_file(&d.join("n.json")).is_err());
        std::fs::write(d.join("o.jsonl"), "{\"a\": 1}\n{\"b\": \"x\"}\n").unwrap();
        let s = read_file(&d.join("o.jsonl")).unwrap();
        assert_eq!(s.columns, vec!["a", "b"]);
        assert_eq!(s.rows[1], vec![Value::Null, json!("x")]);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn clipboard_cells() {
        let g = |t: &str| paste_grid(t);
        assert_eq!(g("a\tb\r\n\tc\r\n"), vec![vec!["a", "b"], vec!["", "c"]]);
        assert_eq!(g("\"x\ty\"\t\"say \"\"hi\"\"\"\n\"l1\nl2\"\tz"), vec![vec!["x\ty", "say \"hi\""], vec!["l1\nl2", "z"]]);
        // One cell: as it is, quotes included, without the line break Excel adds.
        assert_eq!(g("\"quoted\" text\r\n"), vec![vec!["\"quoted\" text"]]);
        assert_eq!(g("{\n  \"a\": 1\n}"), vec![vec!["{\n  \"a\": 1\n}"]]);
        assert_eq!(g("1\n\n3"), vec![vec!["1"], vec![""], vec!["3"]]);
        assert!(g("").is_empty());
    }

    #[test]
    fn one_line_ddl() {
        assert_eq!(ddl_lines("CREATE TABLE t(id INTEGER, p DECIMAL(12,2) DEFAULT 'a,(b', UNIQUE (id, p)) STRICT"), "CREATE TABLE t(\n  id INTEGER,\n  p DECIMAL(12,2) DEFAULT 'a,(b',\n  UNIQUE (id, p)\n) STRICT");
        for same in ["CREATE TABLE t (\n  id INTEGER,\n  n TEXT\n)", "CREATE INDEX i ON t (a, b)", "CREATE TABLE t(a TEXT, -- note\n b TEXT)", "CREATE TABLE t AS SELECT count(*) FROM u", "CREATE TABLE t(a TEXT DEFAULT 'x", ""] {
            assert_eq!(ddl_lines(same), same);
        }
    }

    #[test]
    fn pass14_import_names_and_errors() {
        let mut s = scan_csv(" id ,name,,name\n1,a,,b\n", ',').0;
        clean_columns(&mut s);
        assert_eq!(s.columns, vec!["id", "name", "name_2"]);
        assert_eq!(s.rows[0], vec![json!("1"), json!("a"), json!("b")]);
        let mut s = scan_csv("id,\n1,x\n", ',').0;
        clean_columns(&mut s);
        assert_eq!(s.columns, vec!["id", "column_2"]);
        assert_eq!(scan_csv("a,b\r\n1,\"x\r\n2,y\r\n", ',').1, Some(2));
        assert_eq!(scan_csv("a,b\n1,\"x\ny\"\n", ',').1, None);
        assert_eq!(json_lines("{\"a\":1}\n\n{\"a\":2}").unwrap().len(), 2);
        assert!(json_lines("{\"a\":1}\n\n{\"a\"").unwrap_err().contains('3'));
    }

    #[test]
    fn pass14_er_links() {
        let t = |n: &str, cols: Value, fks: Value, idx: Value| json!({"table":{"name":n},"columns":cols,"foreign_keys":fks,"indexes":idx});
        let users = t("users", json!([{"name":"id","data_type":"int","primary_key":true}]), json!([]), json!([]));
        let fk = json!([{"columns":["user_id"],"ref_table":"Users"}]);
        let col = |may: bool| json!([{"name":"user_id","data_type":"int","nullable":may,"primary_key":false}]);
        let m = er_mermaid("a: b", &[users, t("notes", col(true), fk.clone(), json!([])), t("profile", col(false), fk, json!([{"columns":["user_id"],"unique":true}]))]);
        assert!(m.starts_with("---\ntitle: \"a: b\"\n---\n"), "{m}");
        assert!(m.contains("users |o--o{ notes :"), "{m}");
        assert!(m.contains("users ||--o| profile :"), "{m}");
        // The same name in two schemas: two boxes, linked to the right one.
        let s = |sc: &str, n: &str, fks: Value| json!({"table":{"name":n,"schema":sc},"columns":[],"foreign_keys":fks});
        let m = er_mermaid("d", &[s("a", "t", json!([])), s("b", "t", json!([])), s("b", "x", json!([{"columns":["t_id"],"ref_schema":"b","ref_table":"t"}]))]);
        assert!(m.contains("    a_t {") && m.contains("b_t ||--o{ x :"), "{m}");
    }

    #[test]
    fn pass14_compare_sql() {
        let src = vec![
            json!({"table":{"name":"items"},"columns":[],"ddl":"CREATE TABLE items(x)","foreign_keys":[{"columns":["x"],"ref_table":"orders"}]}),
            json!({"table":{"name":"orders"},"columns":[],"ddl":"CREATE TABLE orders(id)","foreign_keys":[]}),
            json!({"table":{"name":"t"},"columns":[
                {"name":"n","data_type":"bigint","nullable":false,"default":"0"},
                {"name":"s","data_type":"varchar(9)","nullable":false,"default":"new","comment":"it's"},
                {"name":"r","data_type":"int","nullable":false},
                {"name":"same","data_type":"int","nullable":true}]}),
        ];
        let dst = vec![json!({"table":{"name":"t"},"columns":[{"name":"n","data_type":"int","nullable":true},{"name":"same","data_type":"INT","nullable":true}]})];
        let d = diff(&src, &dst);
        assert!(d.contains(&Diff::TypeDiffers("t".into(), "n".into(), "bigint NOT NULL".into(), "int".into())));
        assert_eq!(d.len(), 5);
        let my = diff_sql("mysql", &src, &d);
        assert!(my.find("TABLE orders").unwrap() < my.find("TABLE items").unwrap(), "{my}");
        assert!(my.contains("MODIFY COLUMN `n` bigint NOT NULL DEFAULT 0;"), "{my}");
        assert!(my.contains("ADD COLUMN `s` varchar(9) NOT NULL DEFAULT 'new' COMMENT 'it''s';"), "{my}");
        let pg = diff_sql("postgres", &src, &d);
        assert!(pg.contains("ALTER COLUMN \"n\" TYPE bigint;\nALTER TABLE \"t\" ALTER COLUMN \"n\" SET NOT NULL;\n"), "{pg}");
        assert!(pg.contains("ADD COLUMN \"r\" int; -- NOT NULL in the source\n"), "{pg}");
        assert!(diff_sql("mssql", &src, &d).contains("ALTER TABLE [t] ADD [r] int;"));
    }

    #[test]
    fn pass14_defaults_and_misc() {
        let c = |d: &str, extra: &str| json!({"name":"c","data_type":"text","default":d,"extra":extra});
        assert_eq!(default_sql("mysql", &c("new", "")).as_deref(), Some("'new'"));
        assert_eq!(default_sql("mysql", &c("CURRENT_TIMESTAMP", "DEFAULT_GENERATED")).as_deref(), Some("CURRENT_TIMESTAMP"));
        assert_eq!(default_sql("mysql", &c("uuid()", "DEFAULT_GENERATED")).as_deref(), Some("(uuid())"));
        assert_eq!(default_sql("mysql", &c("'x'::text", "")), None);
        assert_eq!(default_sql("postgres", &c("'x'::text", "")).as_deref(), Some("'x'::text"));
        assert_eq!(first_table("select * from \"Order details\" d").as_deref(), Some("Order details"));
        assert_eq!(first_table("select * from [dbo] . [My t]").as_deref(), Some("dbo.My t"));
        assert_eq!(fmt_ms(59_949), "59.9 s");
        assert_eq!(fmt_ms(59_970), "1 m 00 s");
        let my = json!({"rows":[["{\"query_block\":{\"select_id\":1,\"filesort\":{\"sort_key\":\"t.a\",\"temporary_table\":{\"table\":{\"table_name\":\"t\",\"access_type\":\"ALL\"}}}}}"]]});
        let p = parse_plan("mysql", &my).unwrap();
        assert_eq!(p.children[0].notes, vec![NOTE_SORT]);
        assert_eq!(p.children[0].children[0].notes, vec![NOTE_TEMP]);
        let lite = json!({"columns":[{"name":"id"},{"name":"parent"},{"name":"detail"}],"rows":[[1,0,"MATERIALIZE big"],[2,1,"SCAN orders"],[3,0,"SCAN big"],[4,0,"UNION USING TEMP B-TREE"]]});
        let p = parse_plan("sqlite", &lite).unwrap();
        assert!(p.children[0].children[0].warn && !p.children[1].warn);
        assert_eq!(p.children[2].notes, vec![NOTE_TEMP]);
    }

    #[test]
    fn pass14_review_guard() {
        for (sql, engine) in [
            ("RESET MASTER", "mysql"),
            ("reset replica all", "mysql"),
            ("STOP REPLICA", "mysql"),
            ("START SLAVE", "mysql"),
            ("CHANGE MASTER TO MASTER_HOST='x'", "mysql"),
            ("CHANGE REPLICATION SOURCE TO SOURCE_HOST='x'", "mysql"),
            ("ANALYZE DELETE FROM t", "mysql"),
            ("ANALYZE FORMAT=JSON UPDATE t SET a = 1", "mysql"),
            ("/*M!100100 DROP TABLE t */", "mysql"),
            ("SET STATEMENT max_statement_time = 1 FOR DELETE FROM t", "mysql"),
            ("SET @a = 1, GLOBAL read_only = 0", "mysql"),
            ("BEGIN NOT ATOMIC DELETE FROM t; END", "mysql"),
            ("LOAD DATA INFILE 'x' INTO TABLE t", "mysql"),
            ("DO $$ begin delete from t; end $$", "postgres"),
            ("COPY t FROM STDIN", "postgres"),
            ("REFRESH MATERIALIZED VIEW v", "postgres"),
            ("VACUUM", "sqlite"),
            ("with d as (delete from t returning *) select * from d", "postgres"),
            ("START ALL SLAVES", "mariadb"),
            ("CALL p()", "mysql"),
            ("select load_extension('x')", "sqlite"),
            ("PRAGMA foreign_keys(0)", "sqlite"),
            ("PRAGMA main.user_version(3)", "sqlite"),
            ("PRAGMA wal_checkpoint", "sqlite"),
        ] {
            assert!(is_write(sql, engine), "{sql}");
        }
        for (sql, engine) in [
            ("START TRANSACTION", "mysql"),
            ("BEGIN", "postgres"),
            ("ANALYZE SELECT * FROM t", "mysql"),
            ("ANALYZE SELECT replace(a, 'x', 'y') FROM t", "mysql"),
            ("ANALYZE TABLE t", "mysql"),
            ("RESET search_path", "postgres"),
            ("describe t", "mysql"),
            ("PRAGMA main.table_info('t')", "sqlite"),
            ("PRAGMA user_version", "sqlite"),
            ("PRAGMA integrity_check(10)", "sqlite"),
        ] {
            assert!(!is_write(sql, engine), "{sql}");
        }
        assert_eq!(dangers("ANALYZE DELETE FROM t", "mysql").len(), 1);
        assert!(dangers("ANALYZE TABLE t", "mysql").is_empty());
    }

    #[test]
    fn pass14_review_paste_saved_history() {
        assert_eq!(paste_grid("\"12 inch\ta\nx\tb\n"), vec![vec!["\"12 inch", "a"], vec!["x", "b"]]);
        assert_eq!(paste_grid("\"a\nb\"\tc\n"), vec![vec!["a\nb", "c"]]);
        let mut l = vec![];
        let base = "select id, name, email, created_at from customers where id = ";
        for k in [1, 2, 3, 2] {
            saved_upsert(&mut l, "a", "", None, &format!("{base}{k}"));
        }
        assert_eq!(l.len(), 3);
        assert_eq!(l[2]["name"], json!("select id, name, email, created_at from… (3)"));
        assert!(l[1]["sql"].as_str().unwrap().ends_with("= 2"));
        // A name that was typed still replaces.
        saved_upsert(&mut l, "a", "x", None, "select 1");
        saved_upsert(&mut l, "a", "x", None, "select 2");
        assert_eq!(l.len(), 4);
        let mut h = vec![];
        history_add(&mut h, "a", None, &"x".repeat(HISTORY_MAX_SQL + 1), "", 9);
        assert!(h.is_empty());
        history_add(&mut h, "a", None, &"x".repeat(HISTORY_MAX_SQL), "", 9);
        assert_eq!(h.len(), 1);
    }

    #[test]
    fn pass14_review_compare_schemas() {
        let t = |schema: &str, ty: &str| json!({"table":{"name":"t","schema":schema},"columns":[{"name":"c","data_type":ty,"nullable":true}],"foreign_keys":[]});
        let src = vec![t("public", "int"), t("app", "bigint"), t("old", "int")];
        let d = diff(&src, &[t("app", "int"), t("public", "int")]);
        assert_eq!(d, vec![Diff::TypeDiffers("app.t".into(), "c".into(), "bigint".into(), "int".into()), Diff::TableMissing("old.t".into())]);
        let sql = diff_sql("postgres", &src, &d);
        assert!(sql.contains("ALTER TABLE \"app\".\"t\" ALTER COLUMN \"c\" TYPE bigint;"), "{sql}");
        assert!(sql.contains("CREATE TABLE \"old\".\"t\" ("), "{sql}");
        // Everything a MySQL column has survives a MODIFY.
        let col = |ty: &str| vec![json!({"table":{"name":"t"},"columns":[{"name":"id","data_type":ty,"nullable":false,"primary_key":true,"extra":"auto_increment","comment":"key"},{"name":"at","data_type":ty,"nullable":false,"default":"CURRENT_TIMESTAMP","extra":"DEFAULT_GENERATED on update CURRENT_TIMESTAMP"}]})];
        let (a, b) = (col("x"), col("y"));
        let sql = diff_sql("mysql", &a, &diff(&a, &b));
        assert!(sql.contains("MODIFY COLUMN `id` x NOT NULL AUTO_INCREMENT COMMENT 'key';"), "{sql}");
        assert!(sql.contains("MODIFY COLUMN `at` x NOT NULL DEFAULT CURRENT_TIMESTAMP ON UPDATE CURRENT_TIMESTAMP;"), "{sql}");
    }

    #[test]
    fn pass14_mysql_whole_column() {
        let ddl = "CREATE TABLE `t` (\n  `s` varchar(9) CHARACTER SET latin1 COLLATE latin1_bin NOT NULL DEFAULT 'a',\n  `g` int GENERATED ALWAYS AS ((`a` + 1)) STORED,\n  KEY `s` (`s`)\n) ENGINE=InnoDB";
        let s = json!({"name":"s","data_type":"varchar(9)","nullable":false,"default":"a"});
        let g = json!({"name":"g","data_type":"int","nullable":true,"extra":"STORED GENERATED"});
        let with = vec![json!({"table":{"name":"t"},"ddl":ddl,"columns":[s, g]})];
        let without = vec![json!({"table":{"name":"t"},"columns":[s, g]})];
        let old = vec![json!({"table":{"name":"t"},"columns":[{"name":"s","data_type":"varchar(5)","nullable":false}]})];
        let sql = diff_sql("mysql", &with, &diff(&with, &old));
        assert_eq!(sql, "ALTER TABLE `t` MODIFY COLUMN `s` varchar(9) CHARACTER SET latin1 COLLATE latin1_bin NOT NULL DEFAULT 'a';\nALTER TABLE `t` ADD COLUMN `g` int GENERATED ALWAYS AS ((`a` + 1)) STORED;\n");
        // Without the DDL: the character set is not known, nor how the other one is computed.
        let sql = diff_sql("mysql", &without, &diff(&without, &old));
        assert_eq!(sql, "ALTER TABLE `t` MODIFY COLUMN `s` varchar(9) NOT NULL DEFAULT 'a'; -- character set and collation: the table's default\n-- ALTER TABLE `t` ADD COLUMN `g` int; -- generated in the source: add its expression\n");
        let d = |v: &str| default_sql("mysql", &json!({"name":"c","default":v}));
        assert_eq!(d("").as_deref(), Some("''"));
        assert_eq!(d("007").as_deref(), Some("'007'"));
        assert_eq!(d("1e3").as_deref(), Some("'1e3'"));
        assert_eq!(d("-0.50").as_deref(), Some("-0.50"));
        assert_eq!(default_sql("sqlite", &json!({"name":"c","default":""})), None);
        assert!(diff_sql("mssql", &without, &diff(&without, &old)).contains("ALTER COLUMN [s] varchar(9) NOT NULL;"));
    }

    #[test]
    fn fix_formatter_reads_strings_as_the_engine() {
        for engine in ["postgres", "sqlite", "mssql"] {
            assert_eq!(super::format_sql("SELECT 'C:\\', 'a  b' from t", engine), "SELECT\n  'C:\\',\n  'a  b'\nFROM t\n");
        }
        assert_eq!(format_sql("select 'a\\'  from  b'"), "SELECT\n  'a\\'  from  b'\n");
        let pg = |s: &str| super::format_sql(s, "postgres");
        for lit in ["E'a''\\'  from  b'", "E'a'\n  '\\'  from  b'", "'a\\'", "U&'a  \\0041'", "ARRAY['x]  from  y', '[']", "arr[idx[1]]"] {
            assert_eq!(pg(&format!("select {lit}, 'c  d'")), format!("SELECT\n  {lit},\n  'c  d'\n"));
        }
        // `#>>` is an operator there: the string after it may go on in the next line.
        assert_eq!(pg("select b #>> '{a,\n  b}', c # 2"), "SELECT\n  b #>> '{a,\n  b}',\n  c # 2\n");
    }

    #[test]
    fn fix_guard_sees_past_e_strings() {
        for sql in ["SELECT E'a''\\'x'; DROP TABLE t; SELECT E'b''\\'y'", "SELECT E'a'\n'\\'x'; DROP TABLE t; SELECT E'b' -- c\n'\\'y'"] {
            assert_eq!(texts(sql, "postgres").len(), 3, "{sql}");
            assert!(is_write(sql, "postgres"), "{sql}");
            assert_eq!(dangers(sql, "postgres").len(), 1, "{sql}");
        }
        // Text that only looks like a DROP, and two strings on one line, stay free.
        for sql in ["select E'a''\\'; drop table t' from x", "select E'a' 'b'", "select 'it''s', E'\\n' from t"] {
            assert!(!is_write(sql, "postgres") && dangers(sql, "postgres").is_empty(), "{sql}");
        }
    }

    #[test]
    fn fix_risks_inside_ctes() {
        let why = |s: &str| dangers(s, "postgres").into_iter().map(|d| d.0).collect::<Vec<_>>();
        let (del, upd) = ("DELETE không có WHERE: xoá mọi dòng", "UPDATE không có WHERE: sửa mọi dòng");
        assert_eq!(why("WITH d AS (DELETE FROM t RETURNING *) SELECT * FROM d"), vec![del]);
        assert_eq!(why("with a(x) as (select 1), d as not materialized (update t set a = (select 1 where true) returning *) select * from d where x"), vec![upd]);
        assert_eq!(why("with d as (delete from t returning *) update u set a = 1"), vec![del, upd]);
        assert_eq!(why("with d as (delete from t returning *) delete from u"), vec![del]);
        assert_eq!(why("explain (analyze) with d as (delete from t returning *) select * from d"), vec![del]);
        assert!(why("explain with d as (delete from t returning *) select * from d").is_empty());
        assert!(why("with d as (delete from t where id = 1 returning *) select * from d").is_empty());
        assert!(why("with d as (select cast(a as int) from t) select * from d").is_empty());
    }

    #[test]
    fn fix_first_table() {
        for (sql, want) in [
            ("SELECT EXTRACT(YEAR FROM created_at) y, total FROM orders", Some("orders")),
            ("select substring(x from 2), trim(both ' ' from name) from app.users u", Some("app.users")),
            ("select a is distinct from b from t", Some("t")),
            ("select 1 -- from x\n, ' from y ' /* from z */ from t", Some("t")),
            ("select (select max(x) from a) m from b", Some("b")),
            ("select * from (select extract(year from d) from t) s", Some("t")),
            ("select (select max(x) from a) m from (select * from t) s", Some("t")),
            ("select * from ((select (select 1 from q) from t)) s", Some("t")),
            ("select * from (a join b on a.id = b.id)", Some("a")),
            ("with x as (select * from orders where a in (select 1 from z)) select * from x", Some("orders")),
            ("with recursive x(a) as (select a from o), \"Y\" as (select * from x) select * from \"Y\"", Some("o")),
            ("select * from (with x as (select * from o) select * from x) s", Some("o")),
            ("with x as (select * from x) select * from x", None),
            ("with x as (select 1) select * from t join x on true", Some("t")),
            ("select * from (values (1)) v", None),
            ("select extract(year from d)", None),
            ("select * from shop . users", Some("shop.users")),
            ("delete from only t", Some("t")),
        ] {
            assert_eq!(super::first_table(sql, "postgres").as_deref(), want, "{sql}");
        }
        assert_eq!(super::first_table("select 'C:\\', a from t where b = ' from x'", "sqlite").as_deref(), Some("t"));
        assert_eq!(super::first_table("select * from [dbo].[My t]", "mssql").as_deref(), Some("dbo.My t"));
    }

    #[test]
    fn fix_large_whole_numbers() {
        use std::cmp::Ordering::{Equal, Greater, Less};
        assert_eq!(cmp_cells(&json!("9007199254740993"), &json!("9007199254740992")), Greater);
        assert_eq!(cmp_cells(&json!("-9007199254740993"), &json!(-5)), Less);
        assert_eq!(cmp_cells(&json!("9007199254740993"), &json!(5)), Greater);
        assert_eq!(cmp_cells(&json!("1.0"), &json!("1")), Equal);
        assert_eq!(cmp_cells(&json!("x"), &json!("9007199254740993")), Greater);
        // A total order, also with values that share an f64.
        let v = [json!(null), json!(true), json!(5), json!("5"), json!("9007199254740992.5"), json!("9007199254740992"), json!("9007199254740993"), json!(9007199254740992i64), json!("9e15"), json!("a"), json!("B"), json!([1])];
        for a in &v {
            for b in &v {
                assert_eq!(cmp_cells(a, b), cmp_cells(b, a).reverse(), "{a} {b}");
                for c in &v {
                    assert!(!(cmp_cells(a, b).is_le() && cmp_cells(b, c).is_le()) || cmp_cells(a, c).is_le(), "{a} {b} {c}");
                }
            }
        }
        let s = sel_stats([json!("9007199254740993"), json!(2), Value::Null, json!("x")].iter());
        assert_eq!(s.totals()[0], ("9 007 199 254 740 995".to_string(), "9007199254740995".to_string()));
        assert_eq!(s.totals()[1].1, "2");
        assert_eq!(s.totals()[2].1, "9007199254740993");
        let s = sel_stats([json!(1), json!("2.5")].iter());
        assert_eq!((s.int, s.totals()[0].0.as_str(), s.totals()[2].1.as_str()), (None, "3.5", "2.5"));
        assert_eq!(sel_stats([json!("x")].iter()).int, None);
    }

    #[test]
    fn fix_columns_with_one_name() {
        let names = |l: &[&str]| unique_names(&l.iter().map(|s| s.to_string()).collect::<Vec<_>>());
        assert_eq!(names(&["id", "a", "id", "id"]), vec!["id", "a", "id_2", "id_3"]);
        assert_eq!(names(&["id", "id", "id_2"]), vec!["id", "id_3", "id_2"]);
        let cols = vec!["id".to_string(), "id".to_string()];
        assert_eq!(row_object(&cols, &json!([1, 2])), json!({ "id": 1, "id_2": 2 }));
        let mut rows = vec![json!([1, 9]), json!([2, 8])];
        sort_rows(&cols, &mut rows, &[("id_2".into(), false)]);
        assert_eq!(rows, vec![json!([2, 8]), json!([1, 9])]);
        sort_rows(&cols, &mut rows, &[("id".into(), false)]);
        assert_eq!(rows, vec![json!([1, 9]), json!([2, 8])]);
    }

    #[test]
    fn fix_postgres_compare_sql() {
        let src = vec![
            json!({"table":{"name":"old","schema":"app"},"columns":[{"name":"id","data_type":"int","nullable":false,"default":"nextval('app.\"Old_seq\"'::regclass)"}],"ddl":"CREATE TABLE \"app\".\"old\" (…);"}),
            json!({"table":{"name":"new","schema":"crm"},"columns":[{"name":"id","data_type":"bigint","nullable":false,"primary_key":true,"extra":"GENERATED ALWAYS AS IDENTITY"}]}),
            json!({"table":{"name":"t","schema":"app"},"columns":[
                {"name":"a","data_type":"int","nullable":true},
                {"name":"id","data_type":"bigint","nullable":false,"extra":"GENERATED BY DEFAULT AS IDENTITY"},
                {"name":"n","data_type":"int","nullable":false,"default":"nextval('t_n_seq'::regclass)"}]}),
        ];
        let dst = vec![json!({"table":{"name":"t","schema":"app"},"columns":[{"name":"a","data_type":"int","nullable":true}]})];
        let d = diff(&src, &dst);
        let sql = diff_sql("postgres", &src, &d);
        // `app` is there already: the target has `app.t`.
        assert!(sql.starts_with("CREATE SCHEMA IF NOT EXISTS \"crm\";\nCREATE SEQUENCE IF NOT EXISTS app.\"Old_seq\";\nCREATE SEQUENCE IF NOT EXISTS t_n_seq;\n\n"), "{sql}");
        assert!(sql.contains("\"id\" bigint NOT NULL GENERATED ALWAYS AS IDENTITY,\n  PRIMARY KEY (\"id\")"), "{sql}");
        assert!(sql.contains("ADD COLUMN \"id\" bigint NOT NULL GENERATED BY DEFAULT AS IDENTITY;\n"), "{sql}");
        assert!(sql.contains("ADD COLUMN \"n\" int NOT NULL DEFAULT nextval('t_n_seq'::regclass);\n"), "{sql}");
        // Elsewhere the identity is not lost without a word.
        let lite = diff_sql("sqlite", &src, &d);
        assert!(lite.contains("ADD COLUMN \"id\" bigint; -- NOT NULL, identity in the source\n") && !lite.contains("SEQUENCE"), "{lite}");
    }

    #[test]
    fn fix_history_by_connection() {
        let mut l = vec![];
        history_add(&mut l, "a", None, "select 1", "", 9);
        history_pin(&mut l, "a", "select 1");
        history_add(&mut l, "b", None, "select 1", "", 9);
        assert_eq!(l.len(), 2);
        assert_eq!((l[0]["conn"].clone(), l[0]["pin"].clone(), l[1].get("pin")), (json!("a"), json!(true), None));
        assert!(history_result(&mut l, "a", "select 1", 7, 1, None));
        assert!(l[0]["ms"] == 7 && l[1].get("ms").is_none());
        assert!(!history_result(&mut l, "c", "select 1", 7, 1, None));
    }

    #[test]
    fn fix_compare_names_by_case() {
        let t = |name: &str, cols: &[&str]| json!({"table":{"name":name},"columns":cols.iter().map(|c| json!({"name":c,"data_type":"int","nullable":true})).collect::<Vec<_>>()});
        let d = diff(&[t("Users", &["x"]), t("users", &["Id", "id"])], &[t("users", &["id"])]);
        assert_eq!(d, vec![Diff::TableMissing("Users".into()), Diff::ColumnMissing("users".into(), "Id".into(), "int".into())]);
        // Only the case differs and there is no other: the same.
        assert!(diff(&[t("Users", &["Id"])], &[t("users", &["id"])]).is_empty());
        assert_eq!(diff(&[t("users", &["id"])], &[t("Users", &["id"]), t("users", &["id", "ID"])]), vec![Diff::ColumnExtra("users".into(), "ID".into()), Diff::TableExtra("Users".into())]);
    }

    #[test]
    fn fix_masked_text_never_replaces_a_saved_query() {
        let mut l = vec![];
        assert!(saved_upsert(&mut l, "a", "mkuser", None, "CREATE USER a IDENTIFIED BY 'real'"));
        let kept = l.clone();
        for name in ["mkuser", ""] {
            assert!(!saved_upsert(&mut l, "a", name, None, &crate::database::mask_sql_secrets("CREATE USER a IDENTIFIED BY 'real'")));
        }
        assert_eq!(l, kept);
    }

    #[test]
    fn fix3_carriage_return_ends_a_postgres_comment() {
        let sql = "-- clean up\rDELETE FROM orders;";
        assert!(is_write(sql, "postgres"));
        assert_eq!(dangers(sql, "postgres").len(), 1);
        assert_eq!(statements("-- a\rSELECT 1; SELECT 2", "postgres").len(), 2);
        // MySQL and SQLite read on to the line feed.
        assert!(!is_write(sql, "mysql"));
        assert!(!is_write(sql, "sqlite"));
        assert!(is_write("-- clean up\r\nDELETE FROM orders;", "mysql"));
    }

    #[test]
    fn fix2_guard_reads_comments_as_the_engine() {
        // The inner comment does not end the outer one: the `'` is still in it, the DROP is not.
        let nested = "/* /* */ ' */ SELECT 1; DROP TABLE t; -- '";
        for engine in ["postgres", "mssql"] {
            assert!(is_write(nested, engine), "{engine}");
            assert_eq!(dangers(nested, engine).iter().map(|d| d.0).collect::<Vec<_>>(), vec!["DROP không hoàn tác được"], "{engine}");
        }
        // Not sure: held, in both checks.
        for (sql, engine) in [
            (nested, ""),
            ("select 1 /* /* */; drop table t", "postgres"),
            ("select 1 /* open", "sqlite"),
            ("/*!99999 ' */ DROP TABLE t; -- '", "mysql"),
            ("/*!99999 ' */ DROP TABLE t /* ' */", "mysql"),
            ("/*!99999 -- */ DROP TABLE t", "mysql"),
        ] {
            assert!(is_write(sql, engine), "{sql}");
            assert!(!dangers(sql, engine).is_empty(), "{sql}");
        }
        // A comment parts words; a quote in a `[name]` opens nothing.
        assert!(is_write("DROP/**/TABLE t", "mysql"));
        assert_eq!(dangers("DROP/* a */TABLE t", "postgres").len(), 1);
        for engine in ["sqlite", "mssql"] {
            assert_eq!(dangers("select [a'b] from t; drop table t; select [c'd] from t", engine).len(), 1, "{engine}");
        }
        assert_eq!(dangers("select [a]]'b]; drop table t; select [c'd]", "mssql").len(), 1);
        // Plain reads stay free.
        for (sql, engine) in [
            ("/* a /* drop table t; */ it's */ select 1", "postgres"),
            ("/* it's */ select '/*' from t -- /* x", "postgres"),
            ("/* a /* b */ select 1", "mysql"),
            ("select /* it's */ 1", ""),
            ("select /*!40001 SQL_NO_CACHE */ 'a' from t", "mysql"),
            ("select arr[1], ARRAY['a]'] from t", "postgres"),
        ] {
            assert!(!is_write(sql, engine), "{sql}");
            assert!(dangers(sql, engine).is_empty(), "{sql}");
        }
    }

    #[test]
    fn fix2_operators_stay_whole() {
        for op in [
            "@>", "<@", "?", "?|", "?&", "#>", "#>>", "#-", "->", "->>", "||", "|/", "||/", "~", "~*", "!~", "!~*", "~~", "~~*", "!~~", "@@", "@@@", "@?", "&&", "&<", "&>", "&<|", "|&>", "<<", ">>", "<<|", "|>>", "-|-", "<->", "<#>", "<=>", "<%", "%>", "<<->", "##", "?-|", "?||", "~=", "^@", "<=", ">=", "<>", "!=", "=>", ":=", "#", "^", "%",
        ] {
            assert_eq!(super::format_sql(&format!("select a {op} b"), "postgres"), format!("SELECT\n  a {op} b\n"));
            assert_eq!(super::format_sql(&format!("select a{op}'b'"), "postgres"), format!("SELECT\n  a {op} 'b'\n"));
        }
        for op in ["<=>", ":=", "->", "->>", "&&", "||", "<<", ">>", "!=", "<>", "<=", ">=", "^", "|", "&", "%"] {
            assert_eq!(format_sql(&format!("select a{op}'b'")), format!("SELECT\n  a {op} 'b'\n"));
        }
        for op in ["+=", "-=", "*=", "/=", "%=", "&=", "^=", "|=", "!<", "!>", "!=", "<>"] {
            assert_eq!(super::format_sql(&format!("select @a{op}'b'"), "mssql"), format!("SELECT\n  @a {op} 'b'\n"));
        }
        let pg = |s: &str| super::format_sql(s, "postgres");
        assert_eq!(pg("select a=-1, b->-1, c::jsonb@>d, @ -5, - @e"), "SELECT\n  a = -1,\n  b -> -1,\n  c::JSONB @> d,\n  @ -5,\n  - @ e\n");
        assert_eq!(pg("select * from t where a=:id"), "SELECT\n  *\nFROM t\nWHERE a = :id\n");
        // MySQL variables and accounts.
        assert_eq!(format_sql("select @@version, @a:=@a+1"), "SELECT\n  @@version,\n  @a := @a + 1\n");
        assert!(format_sql("grant all on t to 'u'@'h', root@localhost").ends_with("'u'@'h', root@localhost\n"));
        // Formatting again changes nothing, and nested comments stay whole.
        for s in ["select a @> b, - @c, d #>> '{a}'", "select 1 /* a /* b  c */ d  'e */ from t"] {
            assert_eq!(pg(&pg(s)), pg(s));
        }
        assert!(pg("select 1 /* a /* b */ c  d */ from t").contains("/* a /* b */ c  d */"));
    }

    #[test]
    fn fix2_completion_reads_strings_as_the_engine() {
        let text = "select 'C:\\' from t where ";
        let c: Vec<char> = text.chars().collect();
        for engine in ["postgres", "sqlite", "mssql"] {
            assert!(!super::in_text_or_comment(&c, c.len(), engine), "{engine}");
        }
        for engine in ["mysql", "", "mongodb"] {
            assert!(super::in_text_or_comment(&c, c.len(), engine), "{engine}");
        }
        let e: Vec<char> = "select E'a\\'b".chars().collect();
        assert!(super::in_text_or_comment(&e, e.len(), "postgres"));
        assert_eq!(super::aliases("select 'C:\\' from orders o", "sqlite").get("o").map(String::as_str), Some("orders"));
        // The columns of `o.` are offered after such a string.
        let tables = vec![json!({"table":{"name":"orders"},"columns":[{"name":"total"}]})];
        let c: Vec<char> = "select 'C:\\' from orders o where o.".chars().collect();
        assert_eq!(super::completions(&c, c.len(), &tables, &[], false, "sqlite").1.first().map(|x| x.0.as_str()), Some("total"));
    }
}
