//! Code, native: a small VS Code drawn by egui. Explorer, search in folder, source control,
//! tabs with a highlighted editor, find/replace, quick open (Ctrl+P), command palette
//! (Ctrl+Shift+P) and a terminal panel (Ctrl+`). Files are read and written through the
//! backend's /fs routes, so encodings (UTF-8 BOM, UTF-16, Windows-1252) round-trip.

use crate::backend::{self, Pending};
use crate::syntax::{self, Lang};
use crate::terminal::Terminal;
use crate::theme::Palette;
use crate::Action;
use eframe::egui::{self, text::CCursor, text::CCursorRange, Color32, Key, Modifiers, RichText};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

const AUTO_SAVE_DELAY: Duration = Duration::from_millis(1000);

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
enum Pane {
    #[default]
    Explorer,
    Search,
    Scm,
    /// The symbols of the active editor.
    Outline,
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
enum AutoSave {
    Off,
    #[default]
    AfterDelay,
    OnFocusChange,
}

impl AutoSave {
    fn label(self) -> &'static str {
        match self {
            AutoSave::Off => crate::i18n::t("Tự lưu: Tắt"),
            AutoSave::AfterDelay => crate::i18n::t("● Tự lưu"),
            AutoSave::OnFocusChange => crate::i18n::t("● Tự lưu (khi rời)"),
        }
    }
    fn next(self) -> Self {
        match self {
            AutoSave::Off => AutoSave::AfterDelay,
            AutoSave::AfterDelay => AutoSave::OnFocusChange,
            AutoSave::OnFocusChange => AutoSave::Off,
        }
    }
}

#[derive(Serialize, Deserialize, Clone)]
struct Draft {
    #[serde(default)]
    path: Option<PathBuf>,
    #[serde(default)]
    name: String,
    #[serde(default)]
    text: String,
    /// The file's modified time the draft was typed over (0: unknown, or no file).
    #[serde(default)]
    mtime: u64,
}

#[derive(Serialize, Deserialize, Default)]
struct Saved {
    root: Option<PathBuf>,
    #[serde(default)]
    expanded: Vec<PathBuf>,
    #[serde(default)]
    tabs: Vec<PathBuf>,
    active: Option<PathBuf>,
    #[serde(default)]
    recent: Vec<PathBuf>,
    font: Option<f32>,
    #[serde(default)]
    wrap: bool,
    #[serde(default = "yes")]
    minimap: bool,
    #[serde(default, deserialize_with = "lenient")]
    auto_save: AutoSave,
    #[serde(default, deserialize_with = "lenient")]
    pane: Pane,
    #[serde(default)]
    side: Option<bool>,
    #[serde(default)]
    panel: bool,
    #[serde(default)]
    drafts: Vec<Draft>,
    #[serde(default)]
    trim_ws: bool,
    /// End the file with a line break when saving.
    #[serde(default)]
    final_nl: bool,
    /// Pin the headers of the enclosing scopes at the top of the editor.
    #[serde(default = "yes")]
    sticky: bool,
}

fn yes() -> bool {
    true
}

/// A field whose value this build does not know (a pane or mode added by a newer one) takes its
/// default instead of making the whole saved file unreadable.
fn lenient<'de, D: serde::Deserializer<'de>, T: serde::de::DeserializeOwned + Default>(d: D) -> Result<T, D::Error> {
    Ok(T::deserialize(Value::deserialize(d)?).unwrap_or_default())
}

fn saved_path() -> PathBuf {
    devsuite_server::default_data_dir().join("native-code.json")
}

// ------------------------------------------------------------------ settings and file saves that never lose data

/// A settings file read back: its value, a message for the user when the file could not be used,
/// and whether writing it is refused (a save would replace data that was never read or kept).
pub(crate) struct Loaded<T> {
    pub value: T,
    pub error: Option<String>,
    pub blocked: bool,
}

/// The JSON of a settings file: `Ok(None)` when blank, an error when it is not UTF-8 or not valid.
fn parse_settings<T: serde::de::DeserializeOwned>(bytes: &[u8]) -> Result<Option<T>, String> {
    let text = std::str::from_utf8(bytes).map_err(|e| e.to_string())?;
    let text = text.trim_start_matches('\u{feff}');
    if text.trim().is_empty() {
        return Ok(None);
    }
    serde_json::from_str(text).map(Some).map_err(|e| e.to_string())
}

/// Copies `path` to `<name>.bad-<ms>` next to it; returns the copy's path.
fn keep_aside(path: &Path) -> Result<PathBuf, String> {
    let ms = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0);
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let bak = path.with_file_name(format!("{name}.bad-{ms}"));
    std::fs::copy(path, &bak).map_err(|e| e.to_string())?;
    Ok(bak)
}

/// Reads a JSON settings file. A missing or blank file is the default. One that does not parse is
/// copied to `<name>.bad-<ms>` first, and writing it is refused if that copy fails. One that cannot
/// be read at all (locked by OneDrive or an antivirus, no access) blocks writing too: a save would
/// replace data that was never seen.
pub(crate) fn load_settings<T: serde::de::DeserializeOwned + Default>(path: &Path) -> Loaded<T> {
    use crate::i18n::tf;
    let blocked = |what: String| Loaded { value: T::default(), error: Some(tf(format!("{what}. Sẽ không ghi vào file này cho tới khi mở lại DevSuite"))), blocked: true };
    let bytes = match std::fs::read(path) {
        Ok(b) => b,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Loaded { value: T::default(), error: None, blocked: false },
        Err(e) => return blocked(tf(format!("Không đọc được {}: {}", path.display(), e))),
    };
    match parse_settings(&bytes) {
        Ok(v) => Loaded { value: v.unwrap_or_default(), error: None, blocked: false },
        Err(e) => match keep_aside(path) {
            Ok(bak) => Loaded { value: T::default(), error: Some(tf(format!("Không đọc được dữ liệu đã lưu, bản gốc giữ ở {}", bak.display()))), blocked: false },
            Err(c) => {
                let what = tf(format!("Không đọc được {}: {}", path.display(), e));
                blocked(tf(format!("{what}. Không tạo được bản sao: {c}")))
            }
        },
    }
}

/// Windows-1252 bytes 0x80..=0x9F (the WHATWG table, which `/fs/read` decodes with).
const CP1252_HIGH: [u16; 32] = [
    0x20AC, 0x81, 0x201A, 0x0192, 0x201E, 0x2026, 0x2020, 0x2021, 0x02C6, 0x2030, 0x0160, 0x2039, 0x0152, 0x8D, 0x017D, 0x8F, //
    0x90, 0x2018, 0x2019, 0x201C, 0x201D, 0x2022, 0x2013, 0x2014, 0x02DC, 0x2122, 0x0161, 0x203A, 0x0153, 0x9D, 0x017E, 0x0178,
];

/// `text` in the encoding the file was read with (the names `/fs/read` gives). A character
/// Windows-1252 lacks would become `&#n;`: saving never gets there, see `save_encoding`.
fn encode_text(text: &str, encoding: &str) -> Vec<u8> {
    match encoding {
        "utf-8-bom" => [&[0xEF, 0xBB, 0xBF][..], text.as_bytes()].concat(),
        "utf-16le" => [0xFF, 0xFE].into_iter().chain(text.encode_utf16().flat_map(u16::to_le_bytes)).collect(),
        "utf-16be" => [0xFE, 0xFF].into_iter().chain(text.encode_utf16().flat_map(u16::to_be_bytes)).collect(),
        "windows-1252" => {
            let mut out = Vec::with_capacity(text.len());
            for c in text.chars() {
                let u = c as u32;
                match u {
                    0..=0x7F | 0xA0..=0xFF => out.push(u as u8),
                    _ => match CP1252_HIGH.iter().position(|&x| x as u32 == u) {
                        Some(i) => out.push(0x80 + i as u8),
                        None => out.extend_from_slice(format!("&#{u};").as_bytes()),
                    },
                }
            }
            out
        }
        _ => text.as_bytes().to_vec(),
    }
}

/// Saves a user's file whole or not at all: the bytes go to a temp file in the same folder, are
/// flushed to disk, and then replace the file in one step, so a crash, power cut or full disk never
/// leaves it truncated. On Windows `ReplaceFileW` keeps the file's attributes, ACL, creation time
/// and streams; a link is followed and its target is written. Only when the folder refuses new
/// files (it allows editing the ones there) is the file written in place: on a full disk that would
/// empty the file first and then have no room for the new text.
pub(crate) fn save_file(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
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
        // Not built from the file's name: one near the 255 character limit leaves no room.
        let tmp = target.with_file_name(format!(".devsuite.tmp-{}-n{seq}", std::process::id()));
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
            None => crate::theme::replace_file(&tmp, &target),
        }
    })();
    // ReplaceFileW can fail after taking the old file away; if the rename after it failed too, the
    // temp file is the only copy left and stays.
    if res.is_err() && (existing.is_none() || std::fs::symlink_metadata(&target).is_ok()) {
        let _ = std::fs::remove_file(&tmp);
    }
    res
}

/// Puts `tmp` in place of the existing file `target`, keeping what describes the file.
#[cfg(windows)]
fn replace_keeping(tmp: &Path, target: &Path, _old: &std::fs::Metadata) -> std::io::Result<()> {
    use windows::core::{HSTRING, PCWSTR};
    use windows::Win32::Storage::FileSystem::{ReplaceFileW, REPLACEFILE_IGNORE_ACL_ERRORS, REPLACEFILE_IGNORE_MERGE_ERRORS};
    let (to, from) = (HSTRING::from(target), HSTRING::from(tmp));
    let mut wait = 10;
    loop {
        // SAFETY: both strings are valid NUL-terminated paths that outlive the call; no backup name.
        let r = unsafe { ReplaceFileW(&to, &from, PCWSTR::null(), REPLACEFILE_IGNORE_MERGE_ERRORS | REPLACEFILE_IGNORE_ACL_ERRORS, None, None) };
        match r {
            Ok(()) => return Ok(()),
            // Sharing (32) or lock (33) violation, access denied (5): a scanner or editor holds it.
            Err(e) if matches!(e.code().0 as u32 & 0xFFFF, 5 | 32 | 33) && wait <= 160 => {
                std::thread::sleep(Duration::from_millis(wait));
                wait *= 2;
            }
            // Anything else (a file system without ReplaceFile): a plain rename is still atomic.
            Err(_) => return crate::theme::replace_file(tmp, target),
        }
    }
}

#[cfg(not(windows))]
fn replace_keeping(tmp: &Path, target: &Path, old: &std::fs::Metadata) -> std::io::Result<()> {
    let _ = std::fs::set_permissions(tmp, old.permissions());
    crate::theme::replace_file(tmp, target)
}

/// The encoding `text` is saved in: the file's own, except Windows-1252 when the text has a
/// character it lacks, which is saved as UTF-8 instead of being changed (as the backend's
/// `/fs/write` does).
fn save_encoding<'a>(text: &str, encoding: &'a str) -> &'a str {
    let fits = |c: char| matches!(c as u32, 0..=0x7F | 0xA0..=0xFF) || CP1252_HIGH.iter().any(|&x| x as u32 == c as u32);
    if encoding == "windows-1252" && !text.chars().all(fits) {
        "utf-8"
    } else {
        encoding
    }
}

/// Encodes and saves an editor's text (see `save_file`); returns the new modified time, and
/// `"converted": true` with the encoding used when it is not the file's (`save_encoding`).
fn write_text(path: &Path, text: &str, encoding: &str) -> Result<Value, String> {
    let enc = save_encoding(text, encoding);
    save_file(path, &encode_text(text, enc)).map_err(|e| e.to_string())?;
    Ok(json!({ "ok": true, "mtime": mtime_ms(path), "encoding": enc, "converted": enc != encoding }))
}

/// A file's text as the editor holds it (lines end with "\n"), whether its lines end with CRLF
/// (most of them), and, only for a file that mixes both, how each line ends (true: CRLF).
fn split_eols(content: &str) -> (String, bool, Vec<bool>) {
    let all = content.bytes().filter(|b| *b == b'\n').count();
    let crlf = content.matches("\r\n").count();
    if crlf == 0 {
        return (content.to_string(), false, vec![]);
    }
    let text = content.replace("\r\n", "\n");
    if crlf == all {
        return (text, true, vec![]);
    }
    let b = content.as_bytes();
    let eols = content.match_indices('\n').map(|(i, _)| i > 0 && b[i - 1] == b'\r').collect();
    (text, crlf * 2 > all, eols)
}

/// The text to write for `text`, and how its lines end now. In a file with mixed line ends
/// (`eols`, those of `saved`) every line that is still there keeps its own; new ones get what
/// most lines have. One CRLF line must not turn all the others into CRLF.
fn join_eols(text: &str, crlf: bool, saved: &str, eols: &[bool]) -> (String, Vec<bool>) {
    if eols.is_empty() {
        return (if crlf { text.replace('\n', "\r\n") } else { text.to_string() }, vec![]);
    }
    let (a, b): (Vec<&str>, Vec<&str>) = (saved.split('\n').collect(), text.split('\n').collect());
    let mut own = vec![crlf; b.len() - 1];
    for r in side_by_side(&a, &b) {
        let (Some(old), Some(new)) = (r.old, r.new) else { continue };
        if let (Some(k), Some(slot)) = (eols.get(old), own.get_mut(new)) {
            *slot = *k;
        }
    }
    let mut out = String::with_capacity(text.len() + own.len());
    for (i, l) in b.iter().enumerate() {
        out.push_str(l);
        if let Some(k) = own.get(i) {
            out.push_str(if *k { "\r\n" } else { "\n" });
        }
    }
    (out, own)
}

enum Body {
    Loading,
    Text,
    Diff(Vec<(u8, String)>),
    Binary(String),
    Image,
    /// Rendered view of another tab (Markdown, Mermaid, SVG).
    Preview(u64),
    /// Side by side: the file at HEAD against the open tab `src` (live).
    Changes(Box<Changes>),
}

struct Changes {
    src: u64,
    /// HEAD's text; `None` while loading.
    head: Option<String>,
    error: Option<String>,
    rows: Vec<DRow>,
    /// Hash of the texts the rows were made from.
    key: u64,
    starts: Vec<usize>,
    /// Scroll to this change (index in `starts`) on the next frame.
    jump: Option<usize>,
    cur: usize,
    /// The longest line in chars, and how far the text is scrolled sideways.
    wide: usize,
    x: f32,
    /// The tab's text the rows were made from.
    shown: String,
    /// Making the rows took long: the next time only after a pause in typing.
    slow: bool,
    /// The text (hash) waiting for that pause, and since when.
    wait: Option<(u64, Instant)>,
}

/// How long the typing must pause before the rows of a big difference are made again.
const DIFF_PAUSE: Duration = Duration::from_millis(400);

struct Doc {
    id: u64,
    path: Option<PathBuf>,
    name: String,
    text: String,
    saved: String,
    encoding: String,
    crlf: bool,
    /// How each line of `saved` ends (true: CRLF) in a file that mixes both; else empty.
    eols: Vec<bool>,
    mtime: u64,
    /// The version on disk (mtime) that could not be shown as text: not read again and again.
    unreadable: u64,
    dirty: bool,
    preview: bool,
    lang: Lang,
    indent: String,
    gutter: Vec<[u32; 3]>,
    body: Body,
    hl: syntax::Cache,
    /// Bumped on every change of `text` (edit, undo, reload): lets the highlighter skip comparing it.
    ver: u64,
    /// Line count and the `ver` it was counted at (the gutter width needs it every frame).
    nl: Option<(u64, usize)>,
    edited: Option<Instant>,
    /// Select this char range and scroll to it on the next frame; `bool`: also focus the editor.
    reveal: Option<(usize, usize, bool)>,
    /// Line, column, selected chars (status bar).
    pos: (usize, usize, usize),
    last_cursor: Option<(usize, usize)>,
    saving: bool,
    /// Extra cursors (anchor, head) besides the TextEdit's own, as char indexes.
    extra: Vec<(usize, usize)>,
    /// Scroll the caret into view on the next frame: the TextEdit only does it for its own edits.
    follow: bool,
    /// Editor groups showing this tab (bit 0: left, bit 1: right); 0 until placed.
    groups: u8,
    /// "Save" in the close dialog: close the tab once the save has succeeded.
    close_after_save: bool,
    /// Shown in its own window (see `Code::popups`), not in a tab of the main editor.
    popped: bool,
    /// Unsaved text of the last session (and the mtime it was typed over), until the file is
    /// read. The session file must keep it meanwhile: it is the only copy.
    draft: Option<(String, u64)>,
    /// The version on disk (mtime) the "not saved" note of auto save was shown for.
    conflict_told: u64,
    /// The version on disk (mtime) the user chose to write over. `mtime` stays the version read, so
    /// a save that fails, or a file changed once more, asks again about anything newer.
    agreed: u64,
}

impl Doc {
    fn new(id: u64, path: Option<PathBuf>, name: String) -> Self {
        let lang = path.as_deref().map(Lang::from_path).unwrap_or(Lang::Plain);
        Doc {
            id,
            path,
            name,
            text: String::new(),
            saved: String::new(),
            encoding: "utf-8".into(),
            crlf: cfg!(windows),
            eols: vec![],
            mtime: 0,
            unreadable: 0,
            dirty: false,
            preview: false,
            lang,
            indent: "    ".into(),
            gutter: vec![],
            body: Body::Loading,
            hl: syntax::Cache::default(),
            ver: 0,
            nl: None,
            edited: None,
            reveal: None,
            pos: (1, 1, 0),
            last_cursor: None,
            saving: false,
            extra: vec![],
            follow: false,
            groups: 0,
            close_after_save: false,
            popped: false,
            draft: None,
            conflict_told: 0,
            agreed: 0,
        }
    }
    fn is_text(&self) -> bool {
        matches!(self.body, Body::Text)
    }
    /// The version of the file on disk when it is not the one this tab read or wrote last:
    /// saving over it would throw away someone else's changes. An mtime of 0 is unknown.
    fn changed_on_disk(&self) -> Option<u64> {
        self.path.as_deref().and_then(mtime_ms).filter(|m| self.mtime != 0 && *m != self.mtime && *m != self.agreed)
    }
    /// Takes the line ends of a file just read; returns its text for the editor.
    fn take_eols(&mut self, content: &str) -> String {
        let (text, crlf, eols) = split_eols(content);
        self.crlf = crlf;
        self.eols = eols;
        text
    }
    /// What is written to disk for the text as it is now, and how its lines end.
    fn to_disk(&self) -> (String, Vec<bool>) {
        join_eols(&self.text, self.crlf, &self.saved, &self.eols)
    }
    /// `text` went to disk with these line ends, as version `mtime`.
    fn mark_saved(&mut self, text: String, eols: Vec<bool>, mtime: Option<u64>) {
        self.saved = text;
        self.dirty = self.text != self.saved;
        self.preview = false;
        self.mtime = mtime.unwrap_or(self.mtime);
        self.agreed = 0;
        // Emptied meanwhile: the line ends were changed for the whole file.
        if !self.eols.is_empty() {
            self.eols = eols;
        }
    }
    /// What the session file keeps of this tab: text not saved, or not yet put back.
    fn as_draft(&self) -> Option<Draft> {
        let (text, mtime) = match &self.draft {
            Some((t, m)) => (t.clone(), *m),
            None if self.dirty && self.is_text() => (self.text.clone(), self.mtime),
            None => return None,
        };
        Some(Draft { path: self.path.clone(), name: self.name.clone(), text, mtime })
    }
    /// Lines in `text`, counted again only after an edit.
    fn line_count(&mut self) -> usize {
        match self.nl {
            Some((v, n)) if v == self.ver => n,
            _ => {
                let n = self.text.bytes().filter(|b| *b == b'\n').count() + 1;
                self.nl = Some((self.ver, n));
                n
            }
        }
    }
}

struct Entry {
    name: String,
    path: PathBuf,
    dir: bool,
}

struct Hit {
    line: usize,
    col: usize,
    len: usize,
    text: String,
    /// Every match in `text` (from, to; in characters): the search gives the first of each line.
    marks: Vec<(usize, usize)>,
}

struct FileHits {
    path: PathBuf,
    /// When the file was written, as the search saw it (0: not told).
    mtime: u64,
    hits: Vec<Hit>,
    open: bool,
    /// Passes the file filter.
    shown: bool,
}

impl FileHits {
    /// Matches, not lines: the number the replace dialog gives too.
    fn count(&self) -> usize {
        self.hits.iter().map(|h| h.marks.len()).sum()
    }
}

struct ScmItem {
    x: char,
    y: char,
    rel: String,
    full: PathBuf,
    /// The old name of a renamed (or copied) file.
    orig: Option<String>,
}

/// Both sides of a merge changed the file, and it is not resolved.
fn is_conflict(x: char, y: char) -> bool {
    x == 'U' || y == 'U' || matches!((x, y), ('A', 'A') | ('D', 'D'))
}

impl ScmItem {
    /// Something of the file is in the index, ready for the next commit.
    fn staged(&self) -> bool {
        !matches!(self.x, ' ' | '?' | '!') && !is_conflict(self.x, self.y)
    }
    /// Staged as it is on disk: nothing of it is left to stage.
    fn all_staged(&self) -> bool {
        self.staged() && self.y == ' '
    }
    /// git's arguments that stage the whole file, or take all of it out of the index. The file on
    /// disk is not touched. A rename has two names, and both go together.
    fn stage_args(&self, stage: bool) -> Vec<&str> {
        // `reset` with a path also works before the first commit and in the middle of a merge.
        let mut a = if stage { vec!["--literal-pathspecs", "add", "-A", "--"] } else { vec!["--literal-pathspecs", "reset", "-q", "--"] };
        a.push(&self.rel);
        a.extend(self.orig.as_deref().filter(|_| (if stage { self.y } else { self.x }) == 'R'));
        a
    }
    /// The one letter shown for the two git gives (index, work tree).
    fn letter(&self) -> char {
        if self.x == '?' { 'U' } else if self.y != ' ' { self.y } else { self.x }
    }
}

enum Job {
    Open { id: u64, sel: Option<(usize, usize, usize)> },
    Save { id: u64, text: String, eols: Vec<bool> },
    Gutter { id: u64 },
    /// seen: the version on disk (mtime) it was asked for.
    Reload { id: u64, seen: u64 },
    /// File: Revert File: the text on disk replaces the unsaved edits (as one undo step).
    Revert { id: u64 },
    /// seq: the search it answers; an answer to an older one is dropped.
    Search { seq: u64 },
    Replace,
    Top,
    Status,
    Diff { id: u64 },
    Show { id: u64 },
    /// The tabs a commit saves first: (doc, text written, its line ends).
    Wrote { saved: Vec<(u64, String, Vec<bool>)> },
    /// The git part of a commit, with its message.
    Commit { msg: String },
    /// Moved to the Recycle Bin (or failed).
    Delete { path: PathBuf },
    /// Discarded one file's changes (git checkout, or the Recycle Bin for a new file).
    Discard { path: PathBuf, removed: bool },
    /// Staged or unstaged one file.
    Stage,
    Branch,
    Files { root: PathBuf },
    Init,
    PickFolder,
    PickFile,
    SaveAs { id: u64 },
}

enum Modal {
    Create { dir: PathBuf, is_dir: bool, name: String },
    Rename { path: PathBuf, name: String },
    Delete { path: PathBuf, dir: bool },
    /// Source control: throw away one file's changes.
    Discard { rel: String, full: PathBuf, kind: DiscardKind },
    CloseDirty { id: u64 },
    /// Saving a file that another program changed since it was read.
    Conflict { id: u64 },
    /// Revert File on a tab too big for its edits to be undone.
    Revert { id: u64 },
    /// `mtimes`: when each file of the search was written; one written since is not changed.
    ReplaceAll { plan: Result<Vec<PlanFile>, String>, on: Vec<bool>, mtimes: HashMap<PathBuf, u64> },
}

#[derive(Clone, Copy, PartialEq)]
enum QMode {
    Files,
    Commands,
    Lang,
}

struct Quick {
    mode: QMode,
    q: String,
    sel: usize,
    focus: bool,
}

#[derive(Default)]
struct Find {
    q: String,
    rep: String,
    case: bool,
    word: bool,
    regex: bool,
    replace: bool,
    cur: usize,
    focus: bool,
    /// What `matches` were last asked for: the query and options, the scope, the document and its
    /// edit counter. None: not searched yet.
    asked: Option<(u64, Option<(usize, usize)>, u64, u64)>,
    /// "Replace" was used: go to the next match once the matches are listed again.
    advance: bool,
    /// F3 (1) or Shift+F3 (-1) was pressed: done once the matches are listed.
    step: i32,
    /// One of the bar's boxes has the keyboard.
    typing: bool,
    matches: Vec<(usize, usize)>,
    error: Option<String>,
    /// Replace keeps the case of what it replaces (foo → bar, Foo → Bar, FOO → BAR).
    keep_case: bool,
    /// Find in selection: only matches inside this char range count.
    scope: Option<(usize, usize)>,
    /// The editor's selection when the bar was opened (the find bar's matches select text
    /// afterwards): what "find in selection" takes.
    seed: Option<(usize, usize)>,
    /// The document `scope` and `seed` belong to: another one drops them.
    scope_doc: Option<u64>,
    /// The document's length in chars when `scope` was last placed: an edit since then moves
    /// or stretches the scope.
    scope_len: usize,
    /// The document's edit counter when `scope` was last placed; None: not placed yet.
    scope_ver: Option<u64>,
    /// The text then (up to `SCOPE_COPY_MAX`): the exact edit since, even one that keeps the
    /// length (typing over a selection, a moved line), is found by comparing with it.
    scope_text: Option<String>,
    /// The scope's lines to shade in the editor, and the (scope, version) they were made for.
    shade: Option<(usize, usize)>,
    shade_key: Option<((usize, usize), u64)>,
}

/// Texts up to this size are copied when find-in-selection is placed (see `Find::scope_text`).
const SCOPE_COPY_MAX: usize = 8 << 20;

impl Find {
    /// Lists the matches in `d` again when the query, the options, the scope or the text changed.
    /// Returns the match to select: for a new question or after "Replace" only. An edit, or going
    /// to another tab, selects nothing: the next key typed would replace what was selected.
    fn refresh(&mut self, d: &Doc) -> Option<(usize, usize)> {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        (&self.q, self.case, self.word, self.regex).hash(&mut h);
        // The edit counter, not the text: hashing a big file every frame was the cost.
        let now = (h.finish(), self.scope, d.id, d.ver);
        if self.asked == Some(now) {
            return None;
        }
        let ask = match self.asked.replace(now) {
            None => true,
            // The scope moves by itself with an edit: that is no new question.
            Some((q, scope, doc, ver)) => doc == d.id && (q != now.0 || (scope != now.1 && ver == d.ver)),
        };
        let go = std::mem::take(&mut self.advance) || ask;
        self.matches.clear();
        self.error = None;
        if !self.q.is_empty() {
            match find_regex(&self.q, self.regex, self.case, self.word) {
                Ok(re) => {
                    let scope = self.scope.map(|(a, b)| (byte_of(&d.text, a), byte_of(&d.text, b)));
                    self.matches = find_matches(&d.text, &re, scope, FIND_MAX);
                }
                Err(e) => self.error = Some(e),
            }
        }
        let c = d.last_cursor.map(|c| c.0.min(c.1)).unwrap_or(0);
        self.cur = self.matches.iter().position(|m| m.0 >= c).unwrap_or(0);
        self.matches.get(self.cur).copied().filter(|_| go)
    }

    /// Remembers `d` as the text `scope` and `seed` belong to.
    fn snap(&mut self, d: &Doc) {
        if self.scope.is_none() && self.seed.is_none() {
            self.scope_ver = None;
            self.scope_text = None;
            return;
        }
        self.scope_ver = Some(d.ver);
        self.scope_len = d.text.chars().count();
        self.scope_text = (d.text.len() <= SCOPE_COPY_MAX).then(|| d.text.clone());
    }

    /// Moves the scope, and the selection it is taken from, with the edits made to `d` since `snap`.
    fn follow_edits(&mut self, d: &Doc) {
        if (self.scope.is_none() && self.seed.is_none()) || self.scope_ver == Some(d.ver) {
            return;
        }
        if self.scope_ver.is_some() {
            let after = |s: (usize, usize)| match &self.scope_text {
                Some(old) => scope_after_edit(s, old, &d.text),
                None => {
                    let n = d.text.chars().count();
                    let caret = d.last_cursor.map(|c| c.0).unwrap_or(n);
                    shift_scope(s, self.scope_len, n, caret)
                }
            };
            let (scope, seed) = (self.scope.map(after), self.seed.map(after));
            self.scope = scope;
            self.seed = seed;
        }
        self.snap(d);
    }

    /// Find in selection on or off. Off keeps where the scope is now, for the next time.
    fn toggle_scope(&mut self, d: &Doc) {
        self.scope = match self.scope {
            Some(s) => {
                self.seed = Some(s);
                None
            }
            None => self.seed.filter(|(a, b)| a < b),
        };
        self.snap(d);
    }

    /// Updates `shade` for `d`: the scope's lines, a scope ending at the start of a line
    /// not taking that line.
    fn update_shade(&mut self, d: &Doc) {
        let Some((a, b)) = self.scope.filter(|(a, b)| a < b) else {
            self.shade = None;
            self.shade_key = None;
            return;
        };
        if self.shade_key == Some(((a, b), d.ver)) {
            return;
        }
        let n = d.text.chars().count();
        let (a, b) = (a.min(n), b.min(n));
        let b = if b > a && d.text[byte_of(&d.text, b - 1)..].starts_with('\n') { b - 1 } else { b };
        self.shade = Some((a, b));
        self.shade_key = Some((self.scope.unwrap_or_default(), d.ver));
    }
}

/// At most this many matches are listed in the find bar.
const FIND_MAX: usize = 20_000;

/// At most this many cursors from Ctrl+Shift+L or Alt+Enter in the find bar.
const MULTI_MAX: usize = 10_000;

/// A document popped out into its own window: that window's own find bar and close prompt.
struct Pop {
    id: u64,
    find: Option<Find>,
    /// Ctrl+W with unsaved changes: the window asks Save / Don't save / Cancel.
    ask_close: bool,
    /// The window had the keyboard last frame (auto save "when leaving the editor").
    focused: bool,
}

/// The editor "group" of a popped-out document: its TextEdit id, scroll and minimap are its own.
const POP_G: usize = 2;

/// Is a tab shown in group `g` of the main editor? `fg` is the focused group, which takes the
/// tabs that are not placed yet. A popped-out document is in no group.
fn in_group(groups: u8, popped: bool, g: usize, fg: usize) -> bool {
    !popped && (groups & (1 << g) != 0 || (groups == 0 && g == fg))
}

/// The title of a popped-out document's window: a dot in front while it has unsaved changes.
fn pop_title(name: &str, dirty: bool) -> String {
    if dirty {
        format!("● {name}")
    } else {
        name.to_string()
    }
}

/// The key of a popped-out document's window (kit::popup_window, kit::popup_viewport_id).
fn pop_key(id: u64) -> (&'static str, u64) {
    ("code-doc", id)
}

/// The window kit::popup_window opens for a popped-out document.
fn pop_viewport(id: u64) -> egui::ViewportId {
    crate::kit::popup_viewport_id(&pop_key(id))
}

#[derive(Clone, Copy)]
enum Cmd {
    OpenFolder,
    OpenFile,
    NewFile,
    Save,
    SaveAll,
    CloseFolder,
    CloseEditor,
    CloseAll,
    ToggleTerminal,
    NewTerminal,
    ToggleSide,
    Explorer,
    Search,
    Scm,
    Wrap,
    Minimap,
    FontUp,
    FontDown,
    GotoLine,
    Find,
    Replace,
    Lang,
    Eol,
    Comment,
    MoveLineUp,
    MoveLineDown,
    CopyLineUp,
    CopyLineDown,
    DeleteLine,
    InsertLineBelow,
    InsertLineAbove,
    IndentLine,
    OutdentLine,
    JoinLines,
    SortAsc,
    SortDesc,
    UniqueLines,
    ReverseLines,
    CopyPath,
    CopyRelPath,
    Upper,
    Lower,
    Title,
    /// Ctrl+Shift+L: a cursor on every place of the selection.
    SelectAllOccurrences,
    /// Ctrl+D: the next place of the selection gets a cursor too.
    AddNextOccurrence,
    ReplaceInFolder,
    OpenInGit,
    FileHistory,
    FileBlame,
    Reveal,
    AutoSave,
    Preview,
    /// The preview in the other group, the source kept in this one.
    PreviewSide,
    TrimOnSave,
    Split,
    MoveToOtherGroup,
    FocusLeft,
    FocusRight,
    Outline,
    OpenChanges,
    ReopenClosed,
    GotoBracket,
    CloseSaved,
    FinalNewline,
    StickyScroll,
    OutlinePane,
    Zen,
    IndentSpaces(u8),
    IndentTabs,
    IndentDetect,
    IndentToSpaces,
    IndentToTabs,
    Encoding(&'static str),
    /// Alt+←: back to where the caret was before the last jump.
    NavBack,
    /// Alt+→: forward again.
    NavForward,
    /// Reads the file again, dropping the unsaved edits.
    Revert,
    /// F3 / Shift+F3: the next / previous match, from the caret on.
    FindNext,
    FindPrev,
    /// F12: where the name at the caret is defined in this file, else a search of the folder.
    GotoSymbol,
    /// The file's path with the caret's line, `src/a.rs:12`.
    CopyPos,
}

/// What was picked in the editor's right-click menu.
enum EdMenu {
    /// Cut, copy or paste, done by the editor itself as for the keys.
    Clip(egui::ViewportCommand),
    SelectAll,
    Run(Cmd),
}

const COMMANDS: &[(&str, &str, Cmd)] = &[
    ("File: Mở thư mục…", "", Cmd::OpenFolder),
    ("File: Mở file…", "Ctrl+O", Cmd::OpenFile),
    ("File: File mới (Untitled)", "Ctrl+N", Cmd::NewFile),
    ("File: Lưu", "Ctrl+S", Cmd::Save),
    ("File: Lưu tất cả", "Ctrl+Alt+S", Cmd::SaveAll),
    ("File: Đóng thư mục", "", Cmd::CloseFolder),
    ("File: Bật/tắt tự lưu", "", Cmd::AutoSave),
    ("File: Bật/tắt xoá khoảng trắng cuối dòng khi lưu", "", Cmd::TrimOnSave),
    ("File: Bật/tắt thêm dòng trống cuối file khi lưu", "", Cmd::FinalNewline),
    ("File: Lưu với encoding UTF-8", "", Cmd::Encoding("utf-8")),
    ("File: Lưu với encoding UTF-8 with BOM", "", Cmd::Encoding("utf-8-bom")),
    ("File: Lưu với encoding UTF-16 LE", "", Cmd::Encoding("utf-16le")),
    ("File: Lưu với encoding Windows 1252", "", Cmd::Encoding("windows-1252")),
    ("File: Hoàn nguyên file (bỏ thay đổi chưa lưu)", "", Cmd::Revert),
    ("Go: Quay lại vị trí trước", "Alt+←", Cmd::NavBack),
    ("Go: Tới vị trí sau", "Alt+→", Cmd::NavForward),
    ("View: Đóng editor", "Ctrl+W", Cmd::CloseEditor),
    ("View: Đóng tất cả editor", "", Cmd::CloseAll),
    ("View: Đóng các editor đã lưu", "", Cmd::CloseSaved),
    ("View: Mở lại editor vừa đóng", "Ctrl+Shift+T", Cmd::ReopenClosed),
    ("View: Bật/tắt Terminal", "Ctrl+`", Cmd::ToggleTerminal),
    ("Terminal: Terminal mới", "", Cmd::NewTerminal),
    ("View: Bật/tắt Sidebar", "Ctrl+B", Cmd::ToggleSide),
    ("View: Explorer", "Ctrl+Shift+E", Cmd::Explorer),
    ("View: Tìm trong thư mục", "Ctrl+Shift+F", Cmd::Search),
    ("View: Source Control", "Ctrl+Shift+G", Cmd::Scm),
    ("View: Bật/tắt Word Wrap", "Alt+Z", Cmd::Wrap),
    ("View: Bật/tắt Minimap", "", Cmd::Minimap),
    ("View: Bật/tắt Sticky Scroll", "", Cmd::StickyScroll),
    ("View: Outline", "Ctrl+Alt+O", Cmd::OutlinePane),
    ("View: Bật/tắt Zen mode", "Ctrl+Alt+Z", Cmd::Zen),
    ("View: Tách editor sang phải", "Ctrl+\\", Cmd::Split),
    ("View: Chuyển editor sang nhóm bên kia", "Ctrl+Alt+→", Cmd::MoveToOtherGroup),
    ("View: Focus nhóm editor bên trái", "", Cmd::FocusLeft),
    ("View: Focus nhóm editor bên phải", "", Cmd::FocusRight),
    ("View: Tăng cỡ chữ", "Ctrl+=", Cmd::FontUp),
    ("View: Giảm cỡ chữ", "Ctrl+-", Cmd::FontDown),
    ("Editor: Đi tới dòng…", "Ctrl+G", Cmd::GotoLine),
    ("Editor: Tìm", "Ctrl+F", Cmd::Find),
    ("Editor: Thay thế", "Ctrl+H", Cmd::Replace),
    ("Editor: Kết quả tìm tiếp theo", "F3", Cmd::FindNext),
    ("Editor: Kết quả tìm trước đó", "Shift+F3", Cmd::FindPrev),
    ("Editor: Bật/tắt comment dòng", "Ctrl+/", Cmd::Comment),
    ("Editor: Chuyển dòng lên", "Alt+↑", Cmd::MoveLineUp),
    ("Editor: Chuyển dòng xuống", "Alt+↓", Cmd::MoveLineDown),
    ("Editor: Nhân bản dòng lên", "Shift+Alt+↑", Cmd::CopyLineUp),
    ("Editor: Nhân bản dòng xuống", "Shift+Alt+↓", Cmd::CopyLineDown),
    ("Editor: Xoá dòng", "Ctrl+Shift+K", Cmd::DeleteLine),
    ("Editor: Chèn dòng bên dưới", "Ctrl+Enter", Cmd::InsertLineBelow),
    ("Editor: Chèn dòng bên trên", "Ctrl+Shift+Enter", Cmd::InsertLineAbove),
    ("Editor: Thụt lề dòng", "Ctrl+]", Cmd::IndentLine),
    ("Editor: Giảm thụt lề dòng", "Ctrl+[", Cmd::OutdentLine),
    ("Editor: Nối dòng", "Ctrl+J", Cmd::JoinLines),
    ("Editor: Sắp xếp dòng tăng dần", "", Cmd::SortAsc),
    ("Editor: Sắp xếp dòng giảm dần", "", Cmd::SortDesc),
    ("Editor: Xoá dòng trùng lặp", "", Cmd::UniqueLines),
    ("Editor: Đảo ngược thứ tự dòng", "", Cmd::ReverseLines),
    ("Editor: Chuyển sang CHỮ HOA", "", Cmd::Upper),
    ("Editor: Chuyển sang chữ thường", "", Cmd::Lower),
    ("Editor: Viết Hoa Chữ Đầu Mỗi Từ", "", Cmd::Title),
    ("Editor: Đặt con trỏ ở mọi chỗ giống vùng chọn", "Ctrl+Shift+L", Cmd::SelectAllOccurrences),
    ("Editor: Thêm chỗ giống vùng chọn tiếp theo", "Ctrl+D", Cmd::AddNextOccurrence),
    ("Editor: Đi tới symbol…", "Ctrl+Shift+O", Cmd::Outline),
    ("Editor: Đi tới symbol tại con trỏ", "F12", Cmd::GotoSymbol),
    ("Editor: Đi tới dấu ngoặc khớp", "Ctrl+Shift+\\", Cmd::GotoBracket),
    ("Editor: Đổi ngôn ngữ…", "", Cmd::Lang),
    ("Editor: Đổi CRLF/LF", "", Cmd::Eol),
    ("Editor: Thụt lề bằng 2 dấu cách", "", Cmd::IndentSpaces(2)),
    ("Editor: Thụt lề bằng 4 dấu cách", "", Cmd::IndentSpaces(4)),
    ("Editor: Thụt lề bằng Tab", "", Cmd::IndentTabs),
    ("Editor: Nhận diện thụt lề từ nội dung", "", Cmd::IndentDetect),
    ("Editor: Chuyển thụt lề sang dấu cách", "", Cmd::IndentToSpaces),
    ("Editor: Chuyển thụt lề sang Tab", "", Cmd::IndentToTabs),
    ("Search: Thay thế trong thư mục", "Ctrl+Shift+H", Cmd::ReplaceInFolder),
    ("Git: Mở thay đổi của file (so với HEAD)", "", Cmd::OpenChanges),
    ("Git: Mở repository trong Git", "", Cmd::OpenInGit),
    ("Git: Lịch sử của file hiện tại", "", Cmd::FileHistory),
    ("Git: Ai sửa từng dòng của file hiện tại (blame)", "", Cmd::FileBlame),
    ("Explorer: Hiện file hiện tại", "", Cmd::Reveal),
    ("File: Sao chép đường dẫn của file hiện tại", "Shift+Alt+C", Cmd::CopyPath),
    ("File: Sao chép đường dẫn tương đối của file hiện tại", "", Cmd::CopyRelPath),
    ("File: Sao chép đường dẫn kèm số dòng", "", Cmd::CopyPos),
    ("View: Mở preview", "Ctrl+Shift+V", Cmd::Preview),
    ("View: Mở preview bên cạnh", "", Cmd::PreviewSide),
];

pub struct Code {
    root: Option<PathBuf>,
    expanded: HashSet<PathBuf>,
    /// Folders read so far. Shared: the tree is walked every frame, and copying thousands of names is slow.
    dirs: HashMap<PathBuf, Arc<Vec<Arc<Entry>>>>,
    /// Folders of `dirs` that could not be read, and why: they are not empty folders.
    dir_errs: HashMap<PathBuf, String>,
    sel: Option<PathBuf>,
    docs: Vec<Doc>,
    active: Option<u64>,
    next_id: u64,
    pane: Pane,
    side: bool,
    /// The pane is too narrow for the sidebar beside the editor (measured every frame): it opens
    /// over the editor instead, while `side_over`.
    narrow: bool,
    side_over: bool,
    /// The Explorer's tree has the keyboard (after a click in it, or Ctrl+Shift+E).
    tree_keys: bool,
    /// Scroll the tree to the selected row on the next frame.
    tree_show: bool,
    /// Where the tree was scrolled to last frame, and its height.
    tree_view: (f32, f32),
    panel: bool,
    term: Option<Terminal>,
    font: f32,
    wrap: bool,
    minimap: bool,
    /// Scroll the editor of this group to this offset on the next frame (minimap click).
    mm_scroll: Option<(usize, f32)>,
    /// Two editor groups side by side.
    split: bool,
    /// The focused group (0: left, 1: right); `active` is its tab, `other` the other group's.
    fg: usize,
    other: Option<u64>,
    /// Where the groups were drawn last frame (tab drops, focus clicks).
    group_rects: [egui::Rect; 2],
    /// A tab being dragged: (doc, from group).
    drag_tab: Option<(u64, usize)>,
    /// The tables of the CSV previews, by the id of the tab they show.
    csv: HashMap<u64, CsvView>,
    /// Test switch DEVSUITE_NATIVE_CODE_DEMO=multi=<word>: cursors on the first matches.
    demo_multi: Option<String>,
    /// Commands for the next frame, once a text tab is active: from the editor's right-click menu,
    /// and from the test switch DEVSUITE_NATIVE_CODE_DEMO.
    late: Vec<Cmd>,
    /// Test switch DEVSUITE_NATIVE_CODE_DEMO=menu: the editor's right-click menu stays open.
    demo_menu: bool,
    /// Test switch DEVSUITE_NATIVE_CODE_DEMO=diff: opens the first changed file's diff.
    demo_diff: bool,
    auto_save: AutoSave,
    /// Take trailing spaces and tabs off the lines when saving.
    trim_ws: bool,
    /// End files with a line break when saving.
    final_nl: bool,
    /// Sticky scroll: the enclosing scopes' header lines stay pinned at the editor's top.
    sticky: bool,
    /// Zen mode: only the editor (no sidebar, panel, status bar or minimap). Not saved.
    zen: bool,
    /// Outline pane filter.
    outline_q: String,
    /// Ctrl+K took the keyboard from this editor (for the app's palette): give it back once the
    /// palette is gone. `bool`: something else has had the focus since.
    refocus: Option<(u64, bool)>,
    recent: Vec<PathBuf>,
    /// Recently closed file tabs, newest last: (path, 1-based line, 1-based column). Ctrl+Shift+T.
    closed: Vec<(PathBuf, usize, usize)>,
    /// Breadcrumb symbols of the shown text: (doc, text hash) they were made from.
    crumb_syms: Vec<(u64, u64, Vec<Sym>)>,
    jobs: Vec<(Job, Pending)>,
    images: crate::preview::Images,
    // search
    sq: String,
    srep: String,
    s_case: bool,
    s_word: bool,
    s_re: bool,
    s_results: Vec<FileHits>,
    s_info: String,
    s_focus: bool,
    /// The latest search sent; older answers are dropped.
    s_seq: u64,
    /// What `s_results` answers: text, case, whole word, regex.
    s_for: (String, bool, bool, bool),
    /// Ask to replace once the search now running has answered.
    s_replace: bool,
    /// The search stopped at its limit: the last file is not listed to its end.
    s_truncated: bool,
    /// Which files' results are shown (`file_filter`).
    s_filter: String,
    // source control
    scm_top: Option<PathBuf>,
    scm_items: Vec<ScmItem>,
    /// Explorer colours: lower-case path → git status letter ('•': a folder with changes).
    git_marks: HashMap<String, char>,
    /// The status was asked for again while it was being read: read it once more.
    scm_again: bool,
    scm_msg: String,
    scm_state: String,
    /// A commit job is running: the button waits for it.
    committing: bool,
    /// HEAD moved: the open diffs are made again with the next status.
    diff_stale: bool,
    branch: String,
    // overlays
    quick: Option<Quick>,
    files: Option<Vec<String>>,
    /// The indexes in `files` that match this text, best first (quick open).
    quick_found: Option<(String, Vec<usize>)>,
    find: Option<Find>,
    modal: Option<Modal>,
    toast: Option<(String, bool, Instant)>,
    restore_active: Option<PathBuf>,
    persist_at: Option<Instant>,
    last_poll: Instant,
    window_focused: bool,
    /// Test switch DEVSUITE_NATIVE_CODE_OPEN: opens a folder or file and never writes the session.
    no_persist: bool,
    /// Documents shown in their own windows, in the order they were popped out.
    pops: Vec<Pop>,
    /// Go Back / Go Forward places.
    nav: Nav,
}

fn enc(s: &str) -> String {
    let mut o = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) {
            o.push(b as char);
        } else {
            o.push_str(&format!("%{b:02X}"));
        }
    }
    o
}

fn file_name(p: &Path) -> String {
    p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| p.display().to_string())
}

fn mtime_ms(p: &Path) -> Option<u64> {
    std::fs::metadata(p).ok()?.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok().map(|d| d.as_millis() as u64)
}

fn same_path(a: &Path, b: &Path) -> bool {
    // Not only ASCII: Windows takes "đơn.txt" and "Đơn.txt" for one file too.
    a == b || a.to_string_lossy().to_lowercase() == b.to_string_lossy().to_lowercase()
}

/// Trailing whitespace is meaningful in Markdown (two spaces: a line break) and in diffs and
/// patches (an empty context line is one space): those keep it on save.
fn trims_on_save(lang: Lang, path: &Path) -> bool {
    let ext = path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    !matches!(lang, Lang::Markdown | Lang::Diff) && !matches!(ext.as_str(), "md" | "markdown" | "diff" | "patch")
}

/// Whether an edit timer still leads to an auto save: the tab has unsaved changes and a file.
fn autosave_pending(dirty: bool, has_path: bool) -> bool {
    dirty && has_path
}

/// How "discard changes" undoes a file, from its git status letters (index x, work tree y).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum DiscardKind {
    /// Tracked and changed or deleted: back to HEAD's copy.
    Checkout,
    /// Untracked: the file goes to the Recycle Bin.
    Recycle,
    /// Added to the index but not in HEAD: taken out of the index, then to the Recycle Bin.
    Unadd,
}

/// None for what one click cannot undo safely: renames, copies and merge conflicts.
fn discard_kind(x: char, y: char) -> Option<DiscardKind> {
    match (x, y) {
        ('?', _) => Some(DiscardKind::Recycle),
        ('U', _) | (_, 'U') | ('A', 'A') | ('D', 'D') | ('R' | 'C', _) | (_, 'R' | 'C') | ('!', _) => None,
        ('A', _) => Some(DiscardKind::Unadd),
        (' ' | 'M' | 'D' | 'T', ' ' | 'M' | 'D' | 'T') if (x, y) != (' ', ' ') => Some(DiscardKind::Checkout),
        _ => None,
    }
}

/// A new name typed in the rename box: None when it is fine, else why not.
fn rename_problem(old: &Path, name: &str) -> Option<&'static str> {
    let name = name.trim();
    if name.is_empty() || name == "." || name == ".." {
        return Some(crate::i18n::t("Tên không hợp lệ"));
    }
    if name.contains(['/', '\\', ':', '*', '?', '"', '<', '>', '|']) {
        return Some(crate::i18n::t("Tên không được chứa / \\ : * ? \" < > |"));
    }
    let to = old.with_file_name(name);
    // A change of case only is the same entry on Windows: allowed.
    if to.exists() && !same_path(&to, old) {
        return Some(crate::i18n::t("Đã có file hoặc thư mục trùng tên"));
    }
    None
}

/// A name typed in the "new file / new folder" box (it may hold sub-folders, `src/app.js`):
/// None when it stays inside the folder and is a valid Windows name, else why not. An absolute
/// path, a drive, `..` or an empty part would put the file somewhere else than the folder chosen.
fn create_problem(dir: &Path, name: &str) -> Option<&'static str> {
    let name = name.trim();
    if name.is_empty() {
        return Some(crate::i18n::t("Tên không hợp lệ"));
    }
    if name.contains([':', '*', '?', '"', '<', '>', '|']) {
        return Some(crate::i18n::t("Tên không được chứa : * ? \" < > |"));
    }
    if name.split(['/', '\\']).any(|c| c.trim().is_empty() || c == "." || c == "..") {
        return Some(crate::i18n::t("Tên không hợp lệ"));
    }
    if dir.join(name.replace('/', "\\")).exists() {
        return Some(crate::i18n::t("Đã có file hoặc thư mục trùng tên"));
    }
    None
}

/// The pFrom list for SHFileOperationW: each path ends with a NUL and the list with one more.
/// Only full, plain paths: the shell ignores FOF_ALLOWUNDO for a relative path (it would delete
/// it for good) and expands wildcards.
#[cfg_attr(not(windows), allow(dead_code))]
fn shell_list(paths: &[PathBuf]) -> Result<Vec<u16>, String> {
    let mut out = Vec::new();
    for p in paths {
        let ok = |s: &&str| {
            let b = s.as_bytes();
            let drive = b.len() > 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && b[2] == b'\\';
            let unc = s.len() > 2 && s.starts_with(r"\\");
            (drive || unc) && !s.contains('/') && !s.contains(['*', '?', '\0']) && !s.starts_with(r"\\?\") && !s.split('\\').any(|c| c == "." || c == "..")
        };
        let s = p.to_str().filter(ok).ok_or_else(|| crate::i18n::tf(format!("Không chuyển được vào Thùng rác: đường dẫn không hợp lệ ({})", p.display())))?;
        out.extend(s.encode_utf16());
        out.push(0);
    }
    if out.is_empty() {
        return Err(crate::i18n::t("Không có mục nào để chuyển vào Thùng rác.").into());
    }
    out.push(0);
    Ok(out)
}

/// Moves paths to the Recycle Bin through the Windows shell, as Delete does in Explorer.
/// When Windows cannot recycle an item, FOF_WANTNUKEWARNING makes it ask before deleting it for
/// good, so this never deletes permanently on its own. Blocking: call it off the UI thread.
#[cfg(windows)]
fn recycle(paths: &[PathBuf]) -> Result<(), String> {
    use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED};
    use windows::Win32::UI::Shell::{SHFileOperationW, FOF_ALLOWUNDO, FOF_NOCONFIRMATION, FOF_WANTNUKEWARNING, FO_DELETE, SHFILEOPSTRUCTW};
    let from = shell_list(paths)?;
    let mut op = SHFILEOPSTRUCTW {
        wFunc: FO_DELETE,
        pFrom: windows::core::PCWSTR(from.as_ptr()),
        // Our dialog already asked; the shell still warns before anything would be destroyed.
        fFlags: (FOF_ALLOWUNDO.0 | FOF_NOCONFIRMATION.0 | FOF_WANTNUKEWARNING.0) as u16,
        ..Default::default()
    };
    let com = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.is_ok();
    let rc = unsafe { SHFileOperationW(&mut op) };
    if com {
        unsafe { CoUninitialize() };
    }
    if op.fAnyOperationsAborted.as_bool() {
        Err(crate::i18n::t("Đã dừng: có mục chưa được chuyển vào Thùng rác.").into())
    } else if rc != 0 {
        Err(crate::i18n::tf(format!("Windows không chuyển được vào Thùng rác (mã {rc:#x}).")))
    } else {
        Ok(())
    }
}

#[cfg(not(windows))]
fn recycle(_paths: &[PathBuf]) -> Result<(), String> {
    Err("The Recycle Bin is only on Windows".into())
}

/// How long until an edit timer that has run for elapsed is due (at least a few ms).
fn autosave_wait(elapsed: Duration) -> Duration {
    AUTO_SAVE_DELAY.saturating_sub(elapsed).max(Duration::from_millis(10))
}

/// What a drop on the window opens: (the folder, the files). Files win over folders dropped with
/// them, so picking up a folder by accident does not replace the open one. At most 30 files.
fn split_dropped(paths: Vec<PathBuf>, is_dir: impl Fn(&Path) -> bool) -> (Option<PathBuf>, Vec<PathBuf>) {
    let (dirs, mut files): (Vec<PathBuf>, Vec<PathBuf>) = paths.into_iter().partition(|p| is_dir(p));
    files.truncate(30);
    (if files.is_empty() { dirs.into_iter().next() } else { None }, files)
}

/// The tab to show once `id` leaves `list`: the next one, else the previous one.
fn neighbor(list: &[u64], id: u64) -> Option<u64> {
    match list.iter().position(|x| *x == id) {
        Some(i) => list.get(i + 1).or(i.checked_sub(1).and_then(|j| list.get(j))).copied(),
        None => list.first().copied(),
    }
}

/// A caret move of at least this many lines counts as a jump (Go Back returns before it).
const NAV_JUMP_LINES: usize = 10;
/// Places kept for Go Back.
const NAV_MAX: usize = 50;

/// Go Back / Go Forward (Alt+← / Alt+→), as in VS Code: places (doc, char index) the caret
/// left by a jump: another tab, or a move of `NAV_JUMP_LINES` lines or more.
#[derive(Default)]
struct Nav {
    back: Vec<(u64, usize)>,
    fwd: Vec<(u64, usize)>,
    /// Where the caret was last frame: (doc, 1-based line, char index).
    last: Option<(u64, usize, usize)>,
}

impl Nav {
    /// Where the caret is now; a jump from the last place records that place.
    fn observe(&mut self, doc: u64, line: usize, at: usize) {
        if let Some((d, l, c)) = self.last {
            if d != doc || l.abs_diff(line) >= NAV_JUMP_LINES {
                self.back.retain(|x| *x != (d, c));
                self.back.push((d, c));
                if self.back.len() > NAV_MAX {
                    self.back.remove(0);
                }
                self.fwd.clear();
            }
        }
        self.last = Some((doc, line, at));
    }

    /// One step back (`fwd`: forward) from `cur`, skipping places whose document is gone. The
    /// move it causes is not recorded again.
    fn step(&mut self, cur: Option<(u64, usize)>, fwd: bool, alive: impl Fn(u64) -> bool) -> Option<(u64, usize)> {
        let (from, to) = if fwd { (&mut self.fwd, &mut self.back) } else { (&mut self.back, &mut self.fwd) };
        while let Some(x) = from.pop() {
            if alive(x.0) && Some(x) != cur {
                if let Some(c) = cur {
                    to.push(c);
                }
                self.last = None;
                return Some(x);
            }
        }
        None
    }
}

/// The TextEdit of tab `id` in editor group `g` (each group keeps its own caret and scroll).
fn ed_key(id: u64, g: usize) -> egui::Id {
    if g == 0 {
        egui::Id::NULL.with(("code-ed", id))
    } else {
        egui::Id::NULL.with(("code-ed", id, g))
    }
}

fn text_hash(parts: &[&str]) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    for p in parts {
        p.hash(&mut h);
    }
    h.finish()
}

/// Key of a document's symbols (breadcrumbs, outline, sticky scroll): its edit counter and
/// language, not a hash of the whole text every frame.
fn sym_key(d: &Doc) -> u64 {
    text_hash(&[&d.ver.to_string(), d.lang.name()])
}

fn byte_of(t: &str, ci: usize) -> usize {
    t.char_indices().nth(ci).map(|(b, _)| b).unwrap_or(t.len())
}

fn char_of(t: &str, bi: usize) -> usize {
    t[..bi.min(t.len())].chars().count()
}

fn line_start(t: &str, b: usize) -> usize {
    t[..b].rfind('\n').map(|i| i + 1).unwrap_or(0)
}

fn line_end(t: &str, b: usize) -> usize {
    t[b..].find('\n').map(|i| b + i).unwrap_or(t.len())
}

/// Char index of `line` (1-based), `col` (1-based).
fn char_at_line(t: &str, line: usize, col: usize) -> usize {
    let mut b = 0;
    for _ in 1..line.max(1) {
        match t[b..].find('\n') {
            Some(i) => b += i + 1,
            None => break,
        }
    }
    let le = line_end(t, b);
    let line_chars = t[b..le].chars().count();
    char_of(t, b) + (col.max(1) - 1).min(line_chars)
}

fn detect_indent(t: &str) -> String {
    let (mut tabs, mut two, mut four) = (0, 0, 0);
    for l in t.lines().take(3000) {
        if l.trim().is_empty() {
            continue;
        }
        if l.starts_with('\t') {
            tabs += 1;
        } else {
            let n = l.len() - l.trim_start_matches(' ').len();
            if n == 2 {
                two += 1;
            } else if n == 4 {
                four += 1;
            }
        }
    }
    if tabs > two + four {
        "\t".into()
    } else if two > 0 && two * 2 >= four {
        "  ".into()
    } else {
        "    ".into()
    }
}

/// Subsequence match, case-insensitive. Higher is better.
fn fuzzy(q: &str, s: &str) -> Option<i32> {
    if q.is_empty() {
        return Some(0);
    }
    // One lower-case char per char: "İ" lower-cases to two, which would put `s_low` and `sb`
    // out of step (and index `sb` past its end).
    let s_low: Vec<char> = s.chars().map(|c| c.to_lowercase().next().unwrap_or(c)).collect();
    let sb: Vec<char> = s.chars().collect();
    let mut score = 0;
    let mut si = 0;
    let mut last: Option<usize> = None;
    for qc in q.chars().map(|c| c.to_lowercase().next().unwrap_or(c)) {
        if qc == ' ' {
            continue;
        }
        let mut found = None;
        while si < s_low.len() {
            if s_low[si] == qc {
                found = Some(si);
                break;
            }
            si += 1;
        }
        let i = found?;
        score += 1;
        if last == Some(i.wrapping_sub(1)) {
            score += 5;
        }
        if i == 0 || matches!(sb.get(i - 1), Some('/' | '\\' | '_' | '-' | '.' | ' ')) || (sb[i].is_uppercase() && sb.get(i - 1).is_some_and(|c| c.is_lowercase())) {
            score += 4;
        }
        last = Some(i);
        si = i + 1;
    }
    // Prefer matches in the file name and shorter paths.
    let name_start = s.rfind(['/', '\\']).map(|i| i + 1).unwrap_or(0);
    if last.is_some_and(|l| l >= s[..name_start].chars().count()) {
        score += 6;
    }
    Some(score * 10 - (s.len() as i32 / 8))
}

fn ft_badge(name: &str) -> (&'static str, Color32) {
    let ext = name.rsplit('.').next().unwrap_or("").to_lowercase();
    let c = |v: u32| Color32::from_rgb((v >> 16) as u8, (v >> 8) as u8, v as u8);
    match ext.as_str() {
        "rs" => ("RS", c(0xdea584)),
        "js" | "mjs" | "cjs" | "jsx" => ("JS", c(0xd8b41c)),
        "ts" | "tsx" => ("TS", c(0x3178c6)),
        "json" | "jsonc" => ("{}", c(0xcb9a1c)),
        "md" => ("M↓", c(0x4a8fd8)),
        "py" => ("PY", c(0x3c78aa)),
        "go" => ("GO", c(0x00add8)),
        "html" | "htm" | "vue" => ("<>", c(0xe44d26)),
        "css" | "scss" | "less" => ("#", c(0x663399)),
        "java" | "kt" => ("JV", c(0xb07219)),
        "cs" => ("C#", c(0x68217a)),
        "c" | "h" | "cpp" | "hpp" => ("C", c(0x659ad2)),
        "php" => ("PH", c(0x777bb4)),
        "sql" => ("SQ", c(0xe38c00)),
        "sh" | "bash" | "ps1" | "bat" | "cmd" => ("$", c(0x4eaa25)),
        "yml" | "yaml" | "toml" | "ini" | "cfg" => ("≡", c(0xcb4b16)),
        "xml" | "svg" => ("<>", c(0x0060ac)),
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "ico" | "bmp" => ("▣", c(0x26a269)),
        "lock" => ("🔒", c(0x8b949e)),
        "csv" | "tsv" => ("▦", c(0x26a269)),
        "mmd" => ("◇", c(0xff3670)),
        _ => ("≡", c(0x8b949e)),
    }
}

/// The file's icon centered on `c`, as in the Explorer: its typed badge, or for a file without
/// one the 14 px `file` icon (pictures, tables and locks have icons too: their signs were tiny). `badge` overrides the badge (the "±" of a diff tab).
fn file_icon(ui: &egui::Ui, c: egui::Pos2, name: &str, badge: Option<(&str, Color32)>) {
    let (b, color) = badge.unwrap_or_else(|| ft_badge(name));
    // Some of the brand colours are too pale on a light theme.
    let p = crate::theme::current(ui.ctx());
    let color = crate::theme::readable_on(color, &[p.bg, p.panel], p.fg, 3.0);
    let icon = match b {
        "≡" => "file",
        "▣" => "image",
        "▦" => "table",
        "🔒" => "lock",
        _ => "",
    };
    if !icon.is_empty() {
        crate::icons::paint(ui, egui::Rect::from_center_size(c, egui::vec2(14.0, 14.0)), icon, 14.0, color);
    } else {
        let g = ui.painter().layout_no_wrap(b.to_string(), egui::FontId::monospace(9.5), color);
        ui.painter().galley(egui::pos2(c.x - g.size().x / 2.0, cap_top(&g, c.y, 9.5)), g, color);
    }
}

/// Sort key of a file name: case ignored, digits by their value ("page2" before "page10").
fn name_key(name: &str) -> (String, String) {
    let low = name.to_lowercase();
    let mut key = String::with_capacity(low.len() + 8);
    let mut rest = low.as_str();
    while let Some(c) = rest.chars().next() {
        if c.is_ascii_digit() {
            let run = rest.len() - rest.trim_start_matches(|c: char| c.is_ascii_digit()).len();
            let n = rest[..run].trim_start_matches('0');
            // How many digits, then the digits: a longer number is a bigger one. The '0' keeps
            // digits where they sort among other characters.
            key.push('0');
            key.push(char::from_u32(n.len() as u32 + 1).unwrap_or(char::MAX));
            key.push_str(n);
            rest = &rest[run..];
        } else {
            key.push(c);
            rest = &rest[c.len_utf8()..];
        }
    }
    (key, name.to_string())
}

/// `kit::empty_state` for the sidebar: its text keeps off the edges.
fn side_empty(ui: &mut egui::Ui, p: &Palette, icon: &str, title: &str, help: &str, add: impl FnOnce(&mut egui::Ui)) {
    egui::Frame::new().inner_margin(egui::Margin::symmetric(16, 0)).show(ui, |ui| crate::kit::empty_state(ui, p, icon, title, help, add));
}

/// How many characters of a name stand before its extension (all of a folder's, and of ".env").
fn stem_len(name: &str, dir: bool) -> usize {
    match name.rfind('.') {
        Some(i) if i > 0 && !dir => name[..i].chars().count(),
        _ => name.chars().count(),
    }
}

/// Every match of the search in a found line, as (from, to) in characters; at least the one the
/// search gave (1-based `col`), which may lie behind the 300 characters sent of a long line.
fn line_marks(re: Option<&regex::Regex>, text: &str, col: usize, len: usize) -> Vec<(usize, usize)> {
    let mut out = vec![];
    // Counted on from the last match, not from the start for each.
    let (mut byte, mut ch) = (0, 0);
    for m in re.iter().flat_map(|r| r.find_iter(text)).filter(|m| !m.is_empty()) {
        ch += text[byte..m.start()].chars().count();
        let from = ch;
        ch += m.as_str().chars().count();
        byte = m.end();
        out.push((from, ch));
    }
    if out.is_empty() {
        let from = col.saturating_sub(1);
        out.push((from, from + len));
    }
    out
}

/// The part that differs in a changed line: (from, to) in characters on each side, between what
/// both start and end with. None when they share too little for it to say anything.
fn changed_part(a: &str, b: &str) -> Option<((usize, usize), (usize, usize))> {
    let (x, y): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    let pre = x.iter().zip(&y).take_while(|(c, d)| c == d).count();
    let suf = x[pre..].iter().rev().zip(y[pre..].iter().rev()).take_while(|(c, d)| c == d).count();
    let ink = |s: &[char]| s.iter().filter(|c| !c.is_whitespace()).count();
    let common = ink(&x[..pre]) + ink(&x[x.len() - suf..]);
    (common > 0 && common * 3 >= ink(&x).max(ink(&y))).then(|| ((pre, x.len() - suf), (pre, y.len() - suf)))
}

/// A line of a diff view with its middle at `cy`, the changed part on a stronger colour.
fn diff_line(painter: &egui::Painter, x: f32, cy: f32, text: String, font: &egui::FontId, color: Color32, part: Option<((usize, usize), Color32)>) {
    let g = painter.layout_no_wrap(text, font.clone(), color);
    let top = cy - g.size().y / 2.0;
    if let Some(((from, to), mark)) = part.filter(|((from, to), _)| from < to) {
        let at = |n: usize| x + g.pos_from_cursor(CCursor::new(n)).min.x;
        painter.rect_filled(egui::Rect::from_min_max(egui::pos2(at(from), top), egui::pos2(at(to), top + g.size().y)), 2.0, mark);
    }
    painter.galley(egui::pos2(x, top), g, color);
}

/// Whether the file filter of the search pane lets `rel` (a path in the folder) through: parts
/// between commas, "!" before one to leave files out. A part with * or ? is a pattern for the
/// file name (for the whole path when it has a "/"), any other is a piece of the path.
fn file_filter(filter: &str, rel: &str) -> bool {
    fn glob(pat: &[char], s: &[char]) -> bool {
        // After a "*": where it stands and how much of `s` it has taken.
        let (mut i, mut j, mut star) = (0, 0, None);
        while j < s.len() {
            if i < pat.len() && pat[i] == '*' {
                star = Some((i, j));
                i += 1;
            } else if i < pat.len() && (pat[i] == '?' || pat[i] == s[j]) {
                i += 1;
                j += 1;
            } else if let Some((si, sj)) = star {
                star = Some((si, sj + 1));
                i = si + 1;
                j = sj + 1;
            } else {
                return false;
            }
        }
        pat[i..].iter().all(|c| *c == '*')
    }
    let rel = rel.replace('\\', "/").to_lowercase();
    let name = rel.rsplit('/').next().unwrap_or(&rel);
    let hit = |part: &str| {
        if !part.contains(['*', '?']) {
            return rel.contains(part);
        }
        let pat: Vec<char> = part.chars().collect();
        let s: Vec<char> = if part.contains('/') { rel.chars().collect() } else { name.chars().collect() };
        glob(&pat, &s)
    };
    let filter = filter.replace('\\', "/").to_lowercase();
    let (mut any, mut ok) = (false, false);
    for part in filter.split(',').map(str::trim).filter(|x| !x.is_empty()) {
        match part.strip_prefix('!').map(str::trim) {
            // "!" alone: still being typed.
            Some("") => {}
            Some(out) => {
                if hit(out) {
                    return false;
                }
            }
            None => {
                any = true;
                ok |= hit(part);
            }
        }
    }
    ok || !any
}

/// Below this width the sidebar has no place beside the editor.
const NARROW: f32 = 520.0;
/// Row height of the sidebar's lists.
const ROW_H: f32 = 25.0;

/// The entries of `git status --porcelain=v1 -z`: "XY path", and after a rename or copy the old
/// path as a part of its own. Either column can say so: a rename in the work tree (after
/// `git add -N`) is " R".
fn parse_status(out: &str, top: &Path) -> Vec<ScmItem> {
    let mut items = vec![];
    let mut parts = out.split('\0').filter(|s| !s.is_empty());
    while let Some(s) = parts.next() {
        let mut ch = s.chars();
        let (x, y) = (ch.next().unwrap_or(' '), ch.next().unwrap_or(' '));
        let orig = if matches!(x, 'R' | 'C') || matches!(y, 'R' | 'C') { parts.next().map(str::to_string) } else { None };
        // Not an entry: skipped, never cut inside a character.
        let Some(rel) = s.get(3..).filter(|r| !r.is_empty() && s.as_bytes()[2] == b' ') else { continue };
        items.push(ScmItem { x, y, full: top.join(rel.replace('/', "\\")), rel: rel.to_string(), orig });
    }
    items
}

/// The staged files, sorted: what a commit without `add` takes.
fn staged_files(items: &[ScmItem]) -> Vec<String> {
    let mut v: Vec<String> = items.iter().filter(|i| i.staged()).map(|i| i.rel.clone()).collect();
    v.sort();
    v
}

/// git's arguments for a file's changes since HEAD, from its status letters. `rel` is a file, not a
/// pattern: `[id].tsx` would name `i.tsx` too.
fn diff_args(x: char, y: char, rel: &str) -> Vec<String> {
    // An added file is not in HEAD; before the first commit there is no HEAD to compare with at all.
    let args = if x == '?' || (x == 'A' && y != 'D') {
        vec!["--literal-pathspecs", "diff", "--no-color", "--no-index", "--", if cfg!(windows) { "NUL" } else { "/dev/null" }, rel]
    } else {
        vec!["--literal-pathspecs", "diff", "--no-color", "HEAD", "--", rel]
    };
    args.into_iter().map(str::to_string).collect()
}

/// The colour of a git status letter ('•': a folder with changes in it).
fn status_color(p: &Palette, st: char) -> Color32 {
    match st {
        'M' | '•' => crate::kit::warn_text(p),
        'A' | 'U' => crate::kit::ok_text(p),
        'D' => crate::kit::bad_text(p),
        'R' => Color32::from_rgb(0xa3, 0x71, 0xf7),
        _ => p.fg2,
    }
}

/// How `git_marks` spells a path: git's case and slashes may differ from the Explorer's on Windows.
fn mark_key(p: &Path) -> String {
    p.to_string_lossy().replace('/', "\\").to_lowercase()
}

/// Every changed file's status letter, and '•' on the folders above it (inside the repository).
fn git_marks(top: &Path, items: &[ScmItem]) -> HashMap<String, char> {
    let mut m = HashMap::new();
    for it in items {
        m.insert(mark_key(&it.full), it.letter());
        for dir in it.full.ancestors().skip(1).take_while(|d| *d != top && d.starts_with(top)) {
            // Marked: so are the ones above it.
            if m.insert(mark_key(dir), '•').is_some() {
                break;
            }
        }
    }
    m
}

const TREE_KEYS: [Key; 7] = [Key::ArrowDown, Key::ArrowUp, Key::ArrowRight, Key::ArrowLeft, Key::Home, Key::End, Key::Enter];

#[derive(Debug, PartialEq)]
enum TreeMove {
    Select(usize),
    /// Open or close the folder.
    Toggle(usize),
    /// Open the file.
    Open(usize),
    None,
}

/// What a key does in the Explorer's tree of `n` visible rows, `row(i)` = (depth, folder, open).
fn tree_step(n: usize, row: impl Fn(usize) -> Option<(usize, bool, bool)>, cur: Option<usize>, key: Key) -> TreeMove {
    if n == 0 {
        return TreeMove::None;
    }
    let Some(i) = cur.filter(|i| *i < n) else {
        return TreeMove::Select(if key == Key::End { n - 1 } else { 0 });
    };
    let Some((depth, dir, open)) = row(i) else { return TreeMove::None };
    match key {
        Key::ArrowDown => TreeMove::Select((i + 1).min(n - 1)),
        Key::ArrowUp => TreeMove::Select(i.saturating_sub(1)),
        Key::Home => TreeMove::Select(0),
        Key::End => TreeMove::Select(n - 1),
        Key::ArrowRight if dir && !open => TreeMove::Toggle(i),
        // Into the open folder (an empty one has nothing to go to).
        Key::ArrowRight if dir => if row(i + 1).is_some_and(|r| r.0 > depth) { TreeMove::Select(i + 1) } else { TreeMove::None },
        Key::ArrowLeft if open => TreeMove::Toggle(i),
        Key::ArrowLeft => (0..i).rev().find(|k| row(*k).is_some_and(|r| r.0 < depth)).map_or(TreeMove::None, TreeMove::Select),
        Key::Enter if dir => TreeMove::Toggle(i),
        Key::Enter => TreeMove::Open(i),
        _ => TreeMove::None,
    }
}

/// A file name and its folder on one row `room` wide: the name first, the folder in what is left
/// (6 px after the name), both cut with an ellipsis.
fn name_and_dir(ui: &egui::Ui, name: &str, dir: &str, room: f32, name_size: f32, dir_size: f32) -> (String, String) {
    let shown = crate::kit::elide(ui, name, room, name_size);
    let nw = ui.fonts_mut(|f| f.layout_no_wrap(shown.clone(), egui::FontId::proportional(name_size), Color32::WHITE).size().x);
    let left = room - nw - 6.0;
    let dir = if dir.is_empty() || left < 24.0 { String::new() } else { crate::kit::elide(ui, dir, left, dir_size) };
    (shown, dir)
}

/// Top of a one-row galley whose capital letters should be centered on `y`. The row box is not
/// centered on its letters: Consolas keeps its line gap below them (the text looks high), Segoe
/// UI its room above (the text looks low). Capitals are about 0.68 of the font size tall.
fn cap_top(g: &egui::Galley, y: f32, size: f32) -> f32 {
    let first = g.rows.first().and_then(|r| r.glyphs.first());
    let baseline = first.map(|gl| gl.pos.y).unwrap_or(g.size().y * 0.75);
    // theme::install_fonts draws Consolas 0.15 em lower than the baseline says (a glyph taken
    // from a fallback font is not moved).
    let mono = g.job.sections.first().is_some_and(|s| s.format.font_id.family == egui::FontFamily::Monospace);
    let drop = if mono && first.is_some_and(|gl| gl.font_face_ascent == gl.font_ascent) { size * 0.15 } else { 0.0 };
    y - baseline - drop + size * 0.34
}

/// An item of the status bar: text (and an icon before it) with room around it, filled on hover.
fn status_item(ui: &mut egui::Ui, p: &Palette, icon: &str, text: &str, tip: &str, color: Color32) -> egui::Response {
    let g = ui.painter().layout_no_wrap(text.to_string(), egui::FontId::proportional(12.0), color);
    let iw = if icon.is_empty() { 0.0 } else { 18.0 };
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(g.size().x + iw + 16.0, 24.0), egui::Sense::click());
    if resp.hovered() {
        ui.painter().rect_filled(rect, 5.0, p.bg3);
    }
    let (x, cy) = (rect.left() + 8.0, rect.center().y);
    if !icon.is_empty() {
        crate::icons::paint(ui, egui::Rect::from_center_size(egui::pos2(x + 6.5, cy), egui::vec2(13.0, 13.0)), icon, 13.0, color);
    }
    ui.painter().galley(egui::pos2(x + iw, cap_top(&g, cy, 12.0)), g, color);
    crate::kit::focus_ring(ui, p, &resp, rect, 5.0);
    resp.on_hover_text(tip)
}

/// How many of the start page's four cards stand side by side in a column `col` wide.
fn start_cards_per_row(col: f32) -> usize {
    if col >= 440.0 {
        4
    } else if col >= 230.0 {
        2
    } else {
        1
    }
}

/// Width of the button that lists all tabs, right of a full tab row.
const TAB_LIST_W: f32 = 34.0;

/// Width of a search option toggle (`opt_btn`).
const OPT_W: f32 = 28.0;

/// A search option (Aa, ab, .*): a toggle of a fixed width, so the box beside it can take
/// exactly the rest of the row.
fn opt_btn(ui: &mut egui::Ui, p: &Palette, label: &str, tip: &str, on: bool, enabled: bool) -> egui::Response {
    let h = ui.spacing().interact_size.y.clamp(24.0, 30.0);
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(OPT_W, h), if enabled { egui::Sense::click() } else { egui::Sense::hover() });
    if on {
        ui.painter().rect(rect, 6.0, crate::kit::accent_bg(p), egui::Stroke::new(1.0, p.accent.gamma_multiply(0.6)), egui::StrokeKind::Inside);
    } else if enabled && resp.hovered() {
        ui.painter().rect_filled(rect, 6.0, p.bg3);
    }
    let color = if !enabled { crate::kit::disabled_fg(p) } else if on { p.accent } else { p.fg2 };
    let g = ui.painter().layout_no_wrap(label.to_string(), egui::FontId::monospace(12.0), color);
    ui.painter().galley(egui::pos2(rect.center().x - g.size().x / 2.0, cap_top(&g, rect.center().y, 12.0)), g, color);
    crate::kit::focus_ring(ui, p, &resp, rect, 6.0);
    resp.on_hover_text(tip)
}

/// The find bar's measures over an editor `area` wide: (bar width, text box width, status width,
/// compact). Compact: the toggles (with the status) and the replace buttons go on rows of their
/// own, so the box is not squeezed.
fn find_bar_sizes(area: f32) -> (f32, f32, f32, bool) {
    let w = (area - 32.0).clamp(240.0, 500.0);
    let info = if w < 430.0 { 60.0 } else { 96.0 };
    // The chevron (24), the status, previous / next / close (76), and the gaps around the box and the status.
    let rest = 24.0 + 6.0 + 6.0 + info + 6.0 + 76.0;
    let toggles = 4.0 * OPT_W + 4.0 * 2.0 + 4.0;
    let compact = w - rest - toggles < 70.0;
    if compact {
        return (w, (w - rest + info).clamp(60.0, 180.0), 0.0, true);
    }
    (w, (w - rest - toggles).clamp(60.0, 180.0), info, false)
}

/// Room above the first line for the find bar over it, or the bar would hide the first lines (and
/// the match found there). `gap`: between the bar's rows.
fn find_bar_room(compact: bool, replace: bool, gap: f32) -> f32 {
    let rows = 1.0 + if compact { 1.0 } else { 0.0 } + if replace { if compact { 2.0 } else { 1.0 } } else { 0.0 };
    // 4 above the bar, 14 for its margins and border, 30 a row.
    4.0 + 14.0 + rows * 30.0 + (rows - 1.0) * gap
}

/// One breadcrumb above the editor.
#[derive(Clone)]
enum Crumb {
    /// A folder (click: show it in the Explorer).
    Dir(PathBuf, String),
    /// The file (click: Go to Symbol).
    File(String),
    /// A symbol around the caret: 1-based line (click: go there).
    Sym(usize, String, SymKind),
}

/// How many leading crumbs to leave out so the rest fit in `room` (folders go first, the file
/// and the symbols stay). `widths`: each crumb's width; `sep`: a separator; `dots`: the "…".
fn crumbs_skip(widths: &[f32], dirs: usize, sep: f32, dots: f32, room: f32) -> usize {
    let total = |skip: usize| widths[skip..].iter().sum::<f32>() + sep * widths.len().saturating_sub(skip + 1) as f32 + if skip > 0 { dots + sep } else { 0.0 };
    (0..=dirs).find(|s| total(*s) <= room).unwrap_or(dirs)
}

/// Draws the breadcrumbs in a row `room` wide; returns the one clicked. `file_tip`: what a click
/// on the file does (its path where it does nothing).
fn crumbs_ui(ui: &mut egui::Ui, p: &Palette, crumbs: &[Crumb], room: f32, full: &str, file_tip: &str) -> Option<Crumb> {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(room, 28.0), egui::Sense::hover());
    let painter = ui.painter_at(rect);
    let cy = rect.center().y;
    let size = 12.0;
    let font = egui::FontId::proportional(size);
    let lay = |t: &str, c: Color32| ui.painter().layout_no_wrap(t.to_string(), font.clone(), c);
    // Icon room before the text: the file's badge, a symbol's letter.
    let icon_w = |c: &Crumb| match c {
        Crumb::Dir(..) => 0.0,
        Crumb::File(_) | Crumb::Sym(..) => 18.0,
    };
    let label = |c: &Crumb| -> String {
        match c {
            Crumb::Dir(_, n) | Crumb::File(n) | Crumb::Sym(_, n, _) => n.clone(),
        }
    };
    // The longest a crumb gets: more in a wide pane.
    let cap = (room * 0.6).clamp(220.0, 600.0);
    let widths: Vec<f32> = crumbs.iter().map(|c| icon_w(c) + lay(&crate::kit::elide(ui, &label(c), cap, size), p.fg3).size().x + 8.0).collect();
    let sep_g = lay("›", p.fg3);
    let sep_w = sep_g.size().x + 8.0;
    let dots_w = lay("…", p.fg3).size().x + 8.0;
    let dirs = crumbs.iter().take_while(|c| matches!(c, Crumb::Dir(..))).count();
    let skip = crumbs_skip(&widths, dirs, sep_w, dots_w, room);
    let mut x = rect.left();
    let mut hit = None;
    let sep = |x: &mut f32| {
        let g = lay("›", p.fg3);
        painter.galley(egui::pos2(*x + 4.0, cap_top(&g, cy, size)), g, p.fg3);
        *x += sep_w;
    };
    if skip > 0 {
        let g = lay("…", p.fg3);
        painter.galley(egui::pos2(x + 4.0, cap_top(&g, cy, size)), g, p.fg3);
        x += dots_w;
        sep(&mut x);
    }
    let n = crumbs.len();
    for (i, c) in crumbs.iter().enumerate().skip(skip) {
        // No room for all of them: the last one shown is cut with "…", not in the middle of a letter.
        let left = rect.right() - x;
        let w = widths[i].min(left);
        let r = egui::Rect::from_min_size(egui::pos2(x, cy - 11.0), egui::vec2(w, 22.0)).intersect(rect);
        let cr = ui.interact(r, ui.make_persistent_id(("code-crumb", i)), egui::Sense::click());
        let hover = cr.hovered();
        if hover {
            painter.rect_filled(r, 4.0, p.bg2);
        }
        let last = i + 1 == n || left - w < sep_w + 40.0;
        let color = if hover || last { p.fg } else { p.fg3 };
        let mut tx = x + 4.0;
        match c {
            // A diff tab: the icon of its file.
            Crumb::File(name) => file_icon(ui, egui::pos2(x + 11.0, cy), name.trim_end_matches(" (HEAD ↔ Working)"), None),
            Crumb::Sym(_, _, kind) => {
                let (b, col) = kind.badge();
                let g = ui.painter().layout_no_wrap(b.to_string(), egui::FontId::monospace(10.0), col);
                painter.galley(egui::pos2(x + 11.0 - g.size().x / 2.0, cap_top(&g, cy, 10.0)), g, col);
            }
            Crumb::Dir(..) => {}
        }
        tx += icon_w(c);
        // Half a pixel more: a label that fits exactly is not cut.
        let g = lay(&crate::kit::elide(ui, &label(c), cap.min(w - icon_w(c) - 7.5), size), color);
        painter.galley(egui::pos2(tx, cap_top(&g, cy, size)), g, color);
        let tip = match c {
            Crumb::Dir(path, _) => {
                let dir = path.display();
                crate::i18n::tf(format!("{dir} — bấm để hiện trong Explorer"))
            }
            Crumb::File(_) => file_tip.to_string(),
            Crumb::Sym(line, name, kind) => {
                let kind = kind.label();
                crate::i18n::tf(format!("{kind} {name} — dòng {line}"))
            }
        };
        let cr = cr.on_hover_text(tip);
        if cr.clicked() {
            hit = Some(c.clone());
        }
        if hover {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        x += w;
        if last {
            break;
        }
        sep(&mut x);
    }
    if skip > 0 {
        resp.on_hover_text(full);
    }
    hit
}

fn previewable(d: &Doc) -> bool {
    d.is_text() && (matches!(d.lang, Lang::Markdown | Lang::Mermaid | Lang::Csv | Lang::Tsv) || d.path.as_ref().and_then(|p| p.extension()).is_some_and(|e| e.eq_ignore_ascii_case("svg")))
}

/// The most of a CSV file its preview shows: every cell costs memory besides its text.
const CSV_BYTES: usize = 8 << 20;
const CSV_CELLS: usize = 1_000_000;
/// Heights of the CSV preview's rows, header and footer.
const CSV_ROW: f32 = 27.0;
const CSV_HEAD: f32 = 31.0;
const CSV_FOOT: f32 = 27.0;

/// The table preview of a CSV / TSV tab, made from its text of version `ver`.
struct CsvView {
    ver: u64,
    tsv: bool,
    table: crate::tb_table::Table,
    /// The rows in the order shown.
    order: Vec<u32>,
    /// Columns of numbers stand on the right.
    numeric: Vec<bool>,
    /// Column widths; measured when first drawn.
    widths: Vec<f32>,
    /// (column, descending)
    sort: Option<(usize, bool)>,
    /// Only the start of the file is shown.
    cut: bool,
}

/// Where to stop reading `text` so that at most `max_bytes` and about `max_cells` (of `cells`
/// estimated in the whole) are read: after a line break when there is one, else on a char.
fn csv_cut(text: &str, cells: usize, max_bytes: usize, max_cells: usize) -> usize {
    let mut n = text.len().min(max_bytes);
    if cells > max_cells {
        n = n.min((text.len() as f64 * (max_cells as f64 / cells as f64)) as usize);
    }
    if n >= text.len() {
        return text.len();
    }
    if let Some(i) = text.as_bytes()[..n].iter().rposition(|b| *b == b'\n') {
        return i + 1;
    }
    while !text.is_char_boundary(n) {
        n -= 1;
    }
    n
}

fn csv_view(text: &str, ver: u64, tsv: bool, sort: Option<(usize, bool)>) -> CsvView {
    use crate::tb_table as tb;
    let text = tb::strip_bom(text);
    let delim = if tsv { b'\t' } else { tb::detect_delimiter(text) };
    let end = csv_cut(text, tb::estimate_cells(text, delim), CSV_BYTES, CSV_CELLS);
    let table = tb::Table::from_records(tb::parse_records(&text[..end], delim), true);
    let sample: Vec<u32> = (0..table.rows.len().min(1000) as u32).collect();
    let numeric = tb::col_kinds(&table, &sample).iter().map(|(k, _)| matches!(k, tb::CellKind::Int | tb::CellKind::Float)).collect();
    let sort = sort.filter(|(c, _)| *c < table.cols());
    let mut order: Vec<u32> = (0..table.rows.len() as u32).collect();
    if let Some((c, desc)) = sort {
        tb::sort_view(&table, &mut order, c, desc);
    }
    CsvView { ver, tsv, table, order, numeric, widths: vec![], sort, cut: end < text.len() }
}

/// A click on the header of column `c`: up, down, then the file's own order again.
fn next_sort(cur: Option<(usize, bool)>, c: usize) -> Option<(usize, bool)> {
    match cur {
        Some((x, false)) if x == c => Some((c, true)),
        Some((x, true)) if x == c => None,
        _ => Some((c, false)),
    }
}

/// A cell on one line, as drawn: its first 300 chars, line breaks as ↵.
fn csv_cell(s: &str) -> String {
    s.chars().filter(|c| *c != '\r').take(300).map(|c| match c {
        '\n' => '↵',
        '\t' => ' ',
        c => c,
    }).collect()
}

/// What tells tabs of one file name apart: the last folder names that differ ("net" and "http"
/// for net/mod.rs and http/mod.rs). Tabs with a name of their own are not in the map.
fn tab_hints(tabs: &[(u64, &Path)]) -> HashMap<u64, String> {
    let name = |p: &Path| p.file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default();
    let dirs = |p: &Path| -> Vec<String> { p.parent().map(|d| d.components().filter_map(|c| match c {
        std::path::Component::Normal(n) => Some(n.to_string_lossy().into_owned()),
        _ => None,
    }).collect()).unwrap_or_default() };
    let mut by_name: HashMap<String, Vec<usize>> = HashMap::new();
    for (i, (_, p)) in tabs.iter().enumerate() {
        by_name.entry(name(p)).or_default().push(i);
    }
    let mut out = HashMap::new();
    for list in by_name.into_values().filter(|l| l.len() > 1) {
        for &i in &list {
            let (id, path) = tabs[i];
            let others: Vec<Vec<String>> = list.iter().filter(|&&j| !same_path(tabs[j].1, path)).map(|&j| dirs(tabs[j].1)).collect();
            if others.is_empty() {
                continue;
            }
            let own = dirs(path);
            let tail = |d: &[String], n: usize| d[d.len().saturating_sub(n)..].join("\\");
            let n = (1..=own.len()).find(|&n| others.iter().all(|o| !tail(o, n).eq_ignore_ascii_case(&tail(&own, n)))).unwrap_or(own.len());
            let hint = tail(&own, n);
            out.insert(id, if hint.is_empty() { path.parent().map(|d| d.display().to_string()).unwrap_or_default() } else { hint });
        }
    }
    out
}

/// A tab's name as shown: a preview says that it is one.
fn tab_label(d: &Doc) -> String {
    if matches!(d.body, Body::Preview(_)) {
        let name = &d.name;
        crate::i18n::tf(format!("Xem trước: {name}"))
    } else {
        d.name.clone()
    }
}

fn human_size(n: u64) -> String {
    match n {
        0..=1023 => format!("{n} B"),
        1024..=1_048_575 => format!("{:.1} KB", n as f64 / 1024.0),
        _ => format!("{:.1} MB", n as f64 / 1_048_576.0),
    }
}

/// A picture in the middle of `rect`, shrunk to fit: squares show through it only where it is
/// transparent, and its size stands in the corner.
fn picture(ui: &egui::Ui, p: &Palette, rect: egui::Rect, tex: &egui::TextureHandle, size: egui::Vec2, bytes: u64) {
    let room = rect.shrink(24.0);
    let s = (room.width() / size.x.max(1.0)).min(room.height() / size.y.max(1.0)).clamp(0.01, 1.0);
    let r = egui::Rect::from_center_size(rect.center(), size * s);
    checkerboard(ui, r, p);
    ui.painter().image(tex.id(), r, egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)), Color32::WHITE);
    ui.painter().rect_stroke(r, 0.0, egui::Stroke::new(1.0, p.border), egui::StrokeKind::Outside);
    let info = format!("{} × {}   {}   {:.0}%", size.x as u32, size.y as u32, human_size(bytes), s * 100.0);
    let g = ui.painter().layout_no_wrap(info, egui::FontId::proportional(12.0), p.fg2);
    let ir = egui::Rect::from_min_size(egui::pos2(rect.right() - g.size().x - 28.0, rect.bottom() - g.size().y - 20.0), g.size() + egui::vec2(16.0, 8.0));
    ui.painter().rect_filled(ir, 6.0, p.bg2.gamma_multiply(0.92));
    ui.painter().galley(ir.min + egui::vec2(8.0, 4.0), g, p.fg2);
}

/// A picture being loaded, loaded, or what went wrong.
fn picture_ui(ui: &mut egui::Ui, p: &Palette, rect: egui::Rect, got: Option<Result<(egui::TextureHandle, egui::Vec2), String>>, bytes: u64) {
    match got {
        None => {
            ui.scope_builder(egui::UiBuilder::new().max_rect(egui::Rect::from_center_size(rect.center(), egui::vec2(40.0, 40.0))), |ui| crate::kit::spinner(ui, 40.0, p.fg3));
        }
        Some(Ok((tex, size))) => picture(ui, p, rect, &tex, size, bytes),
        Some(Err(e)) => {
            ui.scope_builder(egui::UiBuilder::new().max_rect(rect).layout(egui::Layout::top_down(egui::Align::Min)), |ui| {
                crate::kit::empty_state(ui, p, "image", RichText::new(crate::i18n::tf(format!("Không hiển thị được ảnh: {e}"))).size(14.0).color(p.fg), "", |_| {});
            });
        }
    }
}

fn checkerboard(ui: &egui::Ui, rect: egui::Rect, p: &Palette) {
    let painter = ui.painter_at(rect);
    let (a, b) = if p.dark { (Color32::from_gray(38), Color32::from_gray(46)) } else { (Color32::from_gray(245), Color32::from_gray(232)) };
    painter.rect_filled(rect, 0.0, a);
    let s = 12.0;
    let mut y = rect.top();
    let mut row = 0;
    while y < rect.bottom() {
        let mut x = rect.left() + if row % 2 == 0 { 0.0 } else { s };
        while x < rect.right() {
            painter.rect_filled(egui::Rect::from_min_size(egui::pos2(x, y), egui::vec2(s, s)), 0.0, b);
            x += 2.0 * s;
        }
        y += s;
        row += 1;
    }
}

const IMG_EXT: [&str; 9] = ["png", "jpg", "jpeg", "gif", "bmp", "webp", "ico", "avif", "tiff"];

impl Code {
    /// Goes on with work in progress while the page is not drawn.
    pub fn background(&mut self, ctx: &egui::Context) {
        self.poll(ctx);
        self.autosave_tick(ctx);
    }

    /// Work that closing DevSuite would cut off (see `ToolHooks` in main.rs).
    pub fn busy(&self) -> Option<String> {
        self.term.as_ref()?.busy()
    }


    /// Separate windows for pieces of this tool that the user popped out (see kit::popup_window).
    /// Called by main.rs every frame, also while this tool is hidden or itself popped out.
    ///
    /// A popped-out document keeps its `Doc` (text, undo, dirty dot, auto save, drafts) and is
    /// drawn by the same `editor_ui`, as group `POP_G`; it leaves the main editor's tabs until
    /// its window is put back or closed, which both bring it back as a tab (never discarding).
    pub fn popups(&mut self, ctx: &egui::Context, p: &crate::theme::Palette) {
        // Tabs popped out of the terminal panel.
        if let Some(t) = self.term.as_mut() {
            t.popups(ctx, p);
        }
        // Documents that are gone (closed, deleted) take their windows with them.
        let docs = &self.docs;
        self.pops.retain(|x| docs.iter().any(|d| d.id == x.id && d.popped));
        for d in self.docs.iter_mut().filter(|d| d.popped) {
            if !self.pops.iter().any(|x| x.id == d.id) {
                d.popped = false;
            }
        }
        if self.pops.is_empty() {
            return;
        }
        // Saves finish and auto save runs also while the tool itself is hidden.
        self.poll(ctx);
        self.autosave_tick(ctx);
        let mut back = vec![];
        for mut pop in std::mem::take(&mut self.pops) {
            let Some(d) = self.docs.iter().find(|d| d.id == pop.id) else { continue };
            let title = pop_title(&d.name, d.dirty);
            let ev = crate::kit::popup_window(ctx, p, pop_key(pop.id), "file", &title, |ui| self.pop_ui(ui, p, &mut pop));
            if ev == crate::kit::PopupEvent::Open {
                self.pops.push(pop);
            } else {
                // Back, or the window's close button: a tab again, unsaved changes and all.
                back.push(pop.id);
            }
        }
        for id in back {
            self.pop_in(ctx, id);
        }
    }

    /// Moves a text document from the main editor into its own window.
    fn pop_out(&mut self, ctx: &egui::Context, id: u64) {
        let fg = self.fg;
        let list = self.group_ids(fg);
        let was_active = self.active == Some(id);
        let Some(d) = self.doc_mut(id).filter(|d| d.is_text() && !d.popped) else { return };
        d.popped = true;
        d.groups = 0;
        d.preview = false;
        d.extra.clear();
        // The same selection, focused in the new window.
        d.reveal = Some(d.last_cursor.map(|(h, a)| (a, h, true)).unwrap_or((0, 0, true)));
        // The undo history goes along.
        if let Some(st) = egui::TextEdit::load_state(ctx, ed_key(id, fg)) {
            egui::TextEdit::store_state(ctx, ed_key(id, POP_G), st);
        }
        if was_active {
            self.active = neighbor(&list, id);
        }
        if self.other == Some(id) {
            self.other = None;
        }
        // Its find bar goes along too.
        let find = if was_active { self.find.take() } else { None };
        self.normalize_groups();
        self.pops.push(Pop { id, find, ask_close: false, focused: false });
        self.persist();
    }

    /// Puts a popped-out document back as the active tab of the main editor.
    fn pop_in(&mut self, ctx: &egui::Context, id: u64) {
        self.pops.retain(|x| x.id != id);
        let Some(d) = self.doc_mut(id) else { return };
        if !d.popped {
            return;
        }
        d.popped = false;
        d.groups = 0;
        d.extra.clear();
        d.reveal = Some(d.last_cursor.map(|(h, a)| (a, h, true)).unwrap_or((0, 0, true)));
        self.active = Some(id);
        self.normalize_groups();
        if let Some(st) = egui::TextEdit::load_state(ctx, ed_key(id, POP_G)) {
            egui::TextEdit::store_state(ctx, ed_key(id, self.fg), st);
        }
        self.persist();
    }

    /// A popped-out document's window: the editor with its find bar, a status line, and the
    /// "save changes?" prompt. Runs inside that window, so `ui.ctx()` input is its keyboard only.
    fn pop_ui(&mut self, ui: &mut egui::Ui, p: &Palette, pop: &mut Pop) {
        let ctx = ui.ctx().clone();
        let id = pop.id;
        // Leaving the window saves it when auto save is "when leaving the editor".
        let focused = ctx.input(|i| i.viewport().focused.unwrap_or(false));
        if pop.focused && !focused && self.auto_save == AutoSave::OnFocusChange && self.docs.iter().any(|d| d.id == id && d.dirty && d.path.is_some()) {
            self.save_ex(&ctx, id, true);
        }
        pop.focused = focused;
        if !pop.ask_close && !matches!(self.modal, Some(Modal::Conflict { id: x }) if x == id) {
            self.pop_keys(&ctx, pop);
        }
        let Some(idx) = self.docs.iter().position(|d| d.id == id) else { return };
        let area = ui.max_rect();
        let status_h = 26.0;
        let body = egui::Rect::from_min_max(area.min, egui::pos2(area.right(), (area.bottom() - status_h).max(area.top())));
        let bar = egui::Rect::from_min_max(egui::pos2(area.left(), body.bottom()), area.max);
        self.update_syms(id);
        // The editor works with the find bar of the window it is drawn in.
        std::mem::swap(&mut self.find, &mut pop.find);
        ui.scope_builder(egui::UiBuilder::new().max_rect(body).layout(egui::Layout::top_down(egui::Align::Min)), |ui| {
            ui.set_clip_rect(body.intersect(ui.clip_rect()));
            self.editor_ui(ui, p, &ctx, idx, POP_G);
            self.find_ui(ui, p, &ctx, idx, body, POP_G);
        });
        std::mem::swap(&mut self.find, &mut pop.find);
        // Status line: where the file is, the caret, the line breaks and encoding, save.
        let Some(d) = self.docs.iter().find(|d| d.id == id) else { return };
        let (l, c, n) = d.pos;
        let place = d.path.as_ref().map(|x| x.display().to_string()).unwrap_or_else(|| d.name.clone());
        let (crlf, encoding, dirty) = (d.crlf, encoding_label(&d.encoding).to_string(), d.dirty);
        ui.painter().rect_filled(bar, 0.0, p.panel);
        ui.painter().hline(bar.x_range(), bar.top() + 0.5, egui::Stroke::new(1.0, p.border));
        let mut save = false;
        ui.scope_builder(egui::UiBuilder::new().max_rect(bar.shrink2(egui::vec2(10.0, 0.0))).layout(egui::Layout::right_to_left(egui::Align::Center)), |ui| {
            ui.spacing_mut().item_spacing.x = 10.0;
            if crate::kit::icon_btn(ui, p, "save", crate::i18n::t("Lưu (Ctrl+S)")).clicked() {
                save = true;
            }
            let small = |ui: &mut egui::Ui, text: String| ui.label(RichText::new(text).size(12.0).color(p.fg2));
            small(ui, if crlf { "CRLF".into() } else { "LF".into() });
            small(ui, encoding);
            small(ui, if n > 0 { crate::i18n::tf(format!("Dòng {l}, Cột {c} (đã chọn {n})")) } else { crate::i18n::tf(format!("Dòng {l}, Cột {c}")) });
            if dirty {
                ui.painter().circle_filled(ui.cursor().right_center() - egui::vec2(4.0, 0.0), 4.0, p.fg2);
                ui.add_space(8.0);
            }
            let room = (ui.available_width() - 8.0).max(20.0);
            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                ui.label(RichText::new(crate::kit::elide(ui, &place, room, 12.0)).size(12.0).color(p.fg3)).on_hover_text(place.as_str());
            });
        });
        if save {
            self.save(&ctx, id);
        }
        if pop.ask_close {
            self.pop_close_prompt(&ctx, p, pop);
        } else if matches!(self.modal, Some(Modal::Conflict { id: x }) if x == id) {
            self.modal_ui(&ctx, p);
        }
        self.toast_ui(&ctx, p);
    }

    /// The keys of a popped-out document's window. Only this window's input is read, so the
    /// main editor and the other windows never see these presses (nor this one theirs).
    fn pop_keys(&mut self, ctx: &egui::Context, pop: &mut Pop) {
        let id = pop.id;
        let ed = ed_key(id, POP_G);
        let has_focus = ctx.memory(|m| m.has_focus(ed));
        let (mut save_all, mut save, mut find, mut replace, mut close, mut comment, mut wrap, mut font) = (false, false, false, false, false, false, false, 0.0f32);
        let mut again = None;
        ctx.input_mut(|i| {
            let ctrl = Modifiers::COMMAND;
            save_all = i.consume_key(Modifiers::COMMAND | Modifiers::ALT, Key::S);
            save = i.consume_key(ctrl, Key::S);
            replace = i.consume_key(ctrl, Key::H);
            find = i.consume_key(ctrl, Key::F);
            close = i.consume_key(ctrl, Key::W);
            comment = has_focus && i.consume_key(ctrl, Key::Slash);
            wrap = i.consume_key(Modifiers::ALT, Key::Z);
            if take_key(i, Modifiers::SHIFT, Key::F3) {
                again = Some(false);
            } else if take_key(i, Modifiers::NONE, Key::F3) {
                again = Some(true);
            }
            if i.consume_key(ctrl, Key::Equals) || i.consume_key(ctrl, Key::Plus) {
                font = 1.0;
            } else if i.consume_key(ctrl, Key::Minus) {
                font = -1.0;
            }
        });
        if save_all {
            self.save_all(ctx, false);
        }
        if save {
            self.save(ctx, id);
        }
        if find || replace {
            pop.find = Self::open_find(pop.find.take(), self.docs.iter().find(|d| d.id == id), replace);
        }
        if let Some(next) = again {
            pop.find = Self::find_again(pop.find.take(), self.docs.iter().find(|d| d.id == id), next);
        }
        if comment {
            if let (Some(d), Some(sel)) = (self.doc_mut(id), cursor_of(ctx, ed)) {
                if line_cmd(ctx, ed, d, Cmd::Comment, sel) {
                    self.persist_at = Some(Instant::now());
                }
            }
        }
        if wrap {
            self.wrap = !self.wrap;
            self.persist();
        }
        if font != 0.0 {
            self.font = (self.font + font).clamp(8.0, 32.0);
            self.persist();
        }
        // Ctrl+W closes the document; with unsaved changes it asks first, in this window.
        if close {
            if self.docs.iter().any(|d| d.id == id && d.dirty) {
                pop.ask_close = true;
            } else {
                self.close(id, true);
            }
        }
    }

    /// "Save changes?" for a popped-out document being closed (Ctrl+W), shown in its window.
    fn pop_close_prompt(&mut self, ctx: &egui::Context, p: &Palette, pop: &mut Pop) {
        let id = pop.id;
        let name = self.docs.iter().find(|d| d.id == id).map(|d| d.name.clone()).unwrap_or_default();
        // 0: save, 1: don't save, 2: cancel.
        let mut result: Option<u8> = None;
        let resp = egui::Modal::new(egui::Id::NULL.with(("code-pop-close", id))).frame(egui::Frame::new().fill(p.bg).stroke(egui::Stroke::new(1.0, p.border)).corner_radius(10).inner_margin(18)).show(ctx, |ui| {
            ui.set_width(420.0_f32.min(ctx.content_rect().width() - 80.0).max(200.0));
            ui.label(RichText::new("Code").size(16.0).family(crate::theme::semibold()));
            ui.add_space(6.0);
            ui.label(crate::i18n::tf(format!("Lưu thay đổi của \"{name}\"?")));
            ui.label(RichText::new(crate::i18n::t("Thay đổi sẽ mất nếu không lưu.")).color(p.fg2));
            ui.add_space(14.0);
            ui.horizontal(|ui| {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if crate::kit::primary_btn(ui, p, "", crate::i18n::t("Lưu")).clicked() {
                        result = Some(0);
                    }
                    if crate::kit::btn(ui, p, "", crate::i18n::t("Không lưu")).clicked() {
                        result = Some(1);
                    }
                    if crate::kit::btn(ui, p, "", crate::i18n::t("Huỷ")).clicked() {
                        result = Some(2);
                    }
                });
            });
        });
        if resp.should_close() && result.is_none() {
            result = Some(2);
        }
        let Some(r) = result else { return };
        pop.ask_close = false;
        match r {
            0 => {
                // Closed by the save's result: a failed save keeps the window and its text.
                if let Some(d) = self.doc_mut(id) {
                    d.close_after_save = true;
                }
                self.save(ctx, id);
            }
            1 => self.close(id, true),
            _ => {}
        }
    }

    pub fn new(ctx: &egui::Context) -> Self {
        // The file holds the only copy of unsaved Untitled tabs: one that cannot be read is kept
        // aside (or, when that fails, never written over this run).
        let loaded = load_settings::<Saved>(&saved_path());
        if let Some(e) = &loaded.error {
            crate::kit::toast(ctx, crate::kit::Kind::Error, e.clone());
        }
        let s = loaded.value;
        let open_env = std::env::var_os("DEVSUITE_NATIVE_CODE_OPEN").map(PathBuf::from);
        let mut c = Code {
            root: None,
            expanded: HashSet::new(),
            dirs: HashMap::new(),
            dir_errs: HashMap::new(),
            sel: None,
            docs: vec![],
            active: None,
            next_id: 1,
            pane: s.pane,
            side: s.side.unwrap_or(true),
            narrow: false,
            side_over: false,
            tree_keys: false,
            tree_show: false,
            tree_view: (0.0, 0.0),
            panel: false,
            term: None,
            font: s.font.unwrap_or(14.0).clamp(8.0, 32.0),
            wrap: s.wrap,
            minimap: s.minimap,
            mm_scroll: None,
            split: false,
            fg: 0,
            other: None,
            group_rects: [egui::Rect::NOTHING; 2],
            drag_tab: None,
            csv: HashMap::new(),
            demo_multi: None,
            late: vec![],
            demo_menu: false,
            demo_diff: false,
            auto_save: s.auto_save,
            trim_ws: s.trim_ws,
            final_nl: s.final_nl,
            sticky: s.sticky,
            zen: false,
            outline_q: String::new(),
            refocus: None,
            recent: s.recent.clone(),
            closed: vec![],
            crumb_syms: vec![],
            jobs: vec![],
            images: Default::default(),
            sq: String::new(),
            srep: String::new(),
            s_case: false,
            s_word: false,
            s_re: false,
            s_results: vec![],
            s_info: String::new(),
            s_focus: false,
            s_seq: 0,
            s_for: Default::default(),
            s_replace: false,
            s_truncated: false,
            s_filter: String::new(),
            scm_top: None,
            scm_items: vec![],
            git_marks: HashMap::new(),
            scm_again: false,
            scm_msg: String::new(),
            scm_state: String::new(),
            committing: false,
            diff_stale: false,
            branch: String::new(),
            quick: None,
            files: None,
            quick_found: None,
            find: None,
            modal: None,
            toast: None,
            restore_active: None,
            persist_at: None,
            last_poll: Instant::now(),
            window_focused: true,
            no_persist: open_env.is_some() || loaded.blocked,
            pops: vec![],
            nav: Nav::default(),
        };
        if let Some(p) = open_env {
            if p.is_dir() {
                c.open_folder(ctx, p);
            } else {
                if let Some(d) = p.parent() {
                    c.open_folder(ctx, d.to_path_buf());
                }
                c.open_file(ctx, &p, false, None);
            }
            // DEVSUITE_NATIVE_CODE_DEMO=search=<q>,find=<q>,scm,quick,palette,term,outline,
            // wrap,minimap,changes,split,zen,side,diff,menu,goto=<text for Ctrl+P>,preview,preview-side,open=<file>,filter=<file filter>,replace=<text>,
            // rename,delete,create,close — screenshots only.
            for part in std::env::var("DEVSUITE_NATIVE_CODE_DEMO").unwrap_or_default().split(',') {
                let (k, v) = part.split_once('=').unwrap_or((part, ""));
                match k {
                    "search" => {
                        c.pane = Pane::Search;
                        c.sq = v.into();
                        c.run_search(ctx);
                    }
                    "find" => c.find = Some(Find { q: v.into(), replace: true, ..Default::default() }),
                    "scm" => {
                        c.pane = Pane::Scm;
                        c.refresh_scm(ctx);
                    }
                    "quick" => c.quick_open(ctx),
                    "palette" => c.quick = Some(Quick { mode: QMode::Commands, q: String::new(), sel: 0, focus: true }),
                    "term" => c.panel = true,
                    "multi" => c.demo_multi = Some(v.into()),
                    "outline" => c.pane = Pane::Outline,
                    "side" => c.side_over = true,
                    // Another tab, beside the first one (a path in the open folder).
                    "open" => {
                        if let Some(f) = c.root.as_ref().map(|r| r.join(v)) {
                            c.open_file(ctx, &f, false, None);
                        }
                    }
                    "diff" => c.demo_diff = true,
                    "menu" => c.demo_menu = true,
                    "goto" => c.quick = Some(Quick { mode: QMode::Files, q: v.into(), sel: 0, focus: true }),
                    "filter" => c.s_filter = v.into(),
                    "replace" => {
                        c.srep = v.into();
                        c.s_replace = true;
                    }
                    "rename" => c.modal = c.docs.first().and_then(|d| Some(Modal::Rename { path: d.path.clone()?, name: d.name.clone() })),
                    "delete" => c.modal = c.docs.first().and_then(|d| Some(Modal::Delete { path: d.path.clone()?, dir: false })),
                    "create" => c.modal = c.root.clone().map(|dir| Modal::Create { dir, is_dir: false, name: v.into() }),
                    "close" => c.modal = c.docs.first().map(|d| Modal::CloseDirty { id: d.id }),
                    "wrap" => c.wrap = true,
                    "minimap" => c.minimap = true,
                    "changes" => c.late.push(Cmd::OpenChanges),
                    "split" => c.late.push(Cmd::Split),
                    "zen" => c.late.push(Cmd::Zen),
                    "preview" => c.late.push(Cmd::Preview),
                    "preview-side" => c.late.push(Cmd::PreviewSide),
                    _ => {}
                }
            }
            return c;
        }
        if let Some(root) = s.root.filter(|r| r.is_dir()) {
            c.expanded = s.expanded.into_iter().collect();
            c.set_root(ctx, root, true);
        }
        for path in &s.tabs {
            let draft = s.drafts.iter().find(|d| d.path.as_deref().is_some_and(|p| same_path(p, path))).map(|d| (d.text.clone(), d.mtime));
            c.open_inner(ctx, path, false, None, draft);
        }
        for d in s.drafts.iter().filter(|d| d.path.is_none()) {
            c.new_untitled(Some(d.name.clone()), d.text.clone());
        }
        c.restore_active = s.active;
        if s.panel {
            c.panel = true;
        }
        c
    }

    // ------------------------------------------------------------------ session

    fn persist(&self) {
        if self.no_persist || std::env::var_os("DEVSUITE_NATIVE_SHOT").is_some() {
            return;
        }
        let s = Saved {
            root: self.root.clone(),
            expanded: self.expanded.iter().cloned().collect(),
            tabs: self.docs.iter().filter(|d| !matches!(d.body, Body::Diff(_) | Body::Preview(_))).filter_map(|d| d.path.clone()).collect(),
            active: self.active_doc().and_then(|d| d.path.clone()),
            recent: self.recent.clone(),
            font: Some(self.font),
            wrap: self.wrap,
            minimap: self.minimap,
            auto_save: self.auto_save,
            pane: self.pane,
            side: Some(self.side),
            panel: self.panel,
            drafts: self.docs.iter().filter_map(Doc::as_draft).collect(),
            trim_ws: self.trim_ws,
            final_nl: self.final_nl,
            sticky: self.sticky,
        };
        if let Ok(t) = serde_json::to_string(&s) {
            let _ = crate::theme::write_atomic(&saved_path(), &t);
        }
    }

    pub fn on_exit(&self) {
        self.persist();
    }

    fn toast(&mut self, msg: impl Into<String>, ok: bool) {
        self.toast = Some((msg.into(), ok, Instant::now()));
    }

    fn active_doc(&self) -> Option<&Doc> {
        self.active.and_then(|id| self.docs.iter().find(|d| d.id == id))
    }

    fn doc_mut(&mut self, id: u64) -> Option<&mut Doc> {
        self.docs.iter_mut().find(|d| d.id == id)
    }

    fn rel(&self, p: &Path) -> String {
        match &self.root {
            Some(r) => p.strip_prefix(r).map(|x| x.to_string_lossy().replace('\\', "/")).unwrap_or_else(|_| p.display().to_string()),
            None => p.display().to_string(),
        }
    }

    // ------------------------------------------------------------------ folders and files

    /// Opens a path from another tool: a folder becomes the workspace, a file opens in a tab.
    /// Recently opened folders (command palette).
    pub fn recent_dirs(&self) -> Vec<PathBuf> {
        self.recent.clone()
    }

    pub fn open_path(&mut self, ctx: &egui::Context, p: &Path) {
        if p.is_dir() {
            self.open_folder(ctx, p.to_path_buf());
        } else {
            if self.root.is_none() {
                if let Some(d) = p.parent() {
                    self.open_folder(ctx, d.to_path_buf());
                }
            }
            self.open_file(ctx, p, false, None);
        }
    }

    /// Opens a file at a 1-based line and column (a link clicked in the terminal).
    pub fn open_at(&mut self, ctx: &egui::Context, p: &Path, line: usize, col: usize) {
        if self.root.is_none() {
            if let Some(d) = p.parent() {
                self.open_folder(ctx, d.to_path_buf());
            }
        }
        self.open_file(ctx, p, false, Some((line.max(1), col.max(1), 0)));
    }

    fn open_folder(&mut self, ctx: &egui::Context, dir: PathBuf) {
        self.expanded.clear();
        self.set_root(ctx, dir, false);
    }

    fn set_root(&mut self, ctx: &egui::Context, dir: PathBuf, restore: bool) {
        self.recent.retain(|r| !same_path(r, &dir));
        self.recent.insert(0, dir.clone());
        self.recent.truncate(12);
        self.root = Some(dir);
        self.dirs.clear();
        self.files = None;
        self.sel = None;
        // A search still running answers about the folder before.
        self.s_seq += 1;
        self.s_replace = false;
        self.s_results.clear();
        self.s_info.clear();
        self.scm_items.clear();
        self.scm_top = None;
        self.branch.clear();
        self.drop_scm_jobs();
        self.refresh_branch(ctx);
        self.refresh_scm(ctx);
        if !restore {
            self.persist();
        }
    }

    fn close_folder(&mut self) {
        self.root = None;
        self.dirs.clear();
        self.expanded.clear();
        self.branch.clear();
        self.scm_items.clear();
        self.drop_scm_jobs();
        // Ctrl+Enter in the message box must not commit in the folder just closed.
        self.scm_top = None;
        self.scm_state = crate::i18n::t("Chưa mở thư mục.").into();
        self.sel = None;
        self.s_seq += 1;
        self.s_results.clear();
        self.s_info.clear();
        self.files = None;
        self.persist();
    }

    fn list(&mut self, dir: &Path) -> Arc<Vec<Arc<Entry>>> {
        if let Some(v) = self.dirs.get(dir) {
            return v.clone();
        }
        let read = std::fs::read_dir(dir);
        match &read {
            Ok(_) => self.dir_errs.remove(dir),
            Err(e) => self.dir_errs.insert(dir.to_path_buf(), e.to_string()),
        };
        let mut v: Vec<Arc<Entry>> = read
            .map(|rd| {
                rd.flatten()
                    // Git's own data, not the project's (VS Code hides it too).
                    .filter(|e| e.file_name() != ".git")
                    .map(|e| {
                        let path = e.path();
                        let dir = e.file_type().map(|t| t.is_dir() || (t.is_symlink() && path.is_dir())).unwrap_or(false);
                        Arc::new(Entry { name: e.file_name().to_string_lossy().into_owned(), path, dir })
                    })
                    .collect()
            })
            .unwrap_or_default();
        v.sort_by_cached_key(|e| (!e.dir, name_key(&e.name)));
        let v = Arc::new(v);
        self.dirs.insert(dir.to_path_buf(), v.clone());
        v
    }

    fn refresh_tree(&mut self) {
        self.dirs.clear();
        self.files = None;
    }

    fn refresh_branch(&mut self, ctx: &egui::Context) {
        if let Some(r) = &self.root {
            let p = backend::post(ctx, "/git/exec", json!({ "repo": r, "args": ["rev-parse", "--abbrev-ref", "HEAD"] }));
            self.jobs.push((Job::Branch, p));
        }
    }

    fn new_id(&mut self) -> u64 {
        self.next_id += 1;
        self.next_id
    }

    fn new_untitled(&mut self, name: Option<String>, text: String) {
        let id = self.new_id();
        // The first number free: counting the tabs gave a second "Untitled-2" once "-1" was closed.
        let n = (1..).find(|n| !self.docs.iter().any(|d| d.path.is_none() && d.name == format!("Untitled-{n}"))).unwrap_or(1);
        let mut d = Doc::new(id, None, name.unwrap_or_else(|| format!("Untitled-{n}")));
        d.body = Body::Text;
        d.dirty = !text.is_empty();
        d.text = text;
        d.reveal = Some((0, 0, true));
        self.docs.push(d);
        self.active = Some(id);
    }

    /// Opens `path` in a tab (or shows its tab). `preview`: replaces the current preview tab.
    /// `sel`: (line, col, len) to select once loaded.
    fn open_file(&mut self, ctx: &egui::Context, path: &Path, preview: bool, sel: Option<(usize, usize, usize)>) {
        self.side_over = false;
        let mut focus = false;
        if let Some(d) = self.docs.iter_mut().find(|d| d.path.as_deref().is_some_and(|p| same_path(p, path)) && !matches!(d.body, Body::Diff(_))) {
            if !preview {
                d.preview = false;
            }
            if let Some((l, c, n)) = sel {
                if d.is_text() {
                    let a = char_at_line(&d.text, l, c);
                    d.reveal = Some((a, a + n, true));
                }
            } else {
                focus = !preview;
            }
            // Shown in its own window: that window comes to the front.
            if d.popped {
                let vp = pop_viewport(d.id);
                ctx.send_viewport_cmd_to(vp, egui::ViewportCommand::Minimized(false));
                ctx.send_viewport_cmd_to(vp, egui::ViewportCommand::Focus);
                return;
            }
            let id = d.id;
            self.active = Some(id);
            if focus {
                // Not in this group yet: it joins it.
                self.normalize_groups();
                self.focus_editor(ctx, id);
            }
            self.persist();
            return;
        }
        let id = self.open_inner(ctx, path, preview, sel, None);
        self.active = Some(id);
        self.persist();
    }

    fn open_inner(&mut self, ctx: &egui::Context, path: &Path, preview: bool, sel: Option<(usize, usize, usize)>, draft: Option<(String, u64)>) -> u64 {
        let id = self.new_id();
        let mut d = Doc::new(id, Some(path.to_path_buf()), file_name(path));
        d.preview = preview;
        let ext = path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
        if IMG_EXT.contains(&ext.as_str()) {
            d.body = Body::Image;
        } else {
            let p = backend::get(ctx, &format!("/fs/read?path={}", enc(&path.to_string_lossy())));
            d.draft = draft;
            self.jobs.push((Job::Open { id, sel }, p));
        }
        // A new preview tab takes the place of the old one (unless that one was edited).
        if preview {
            let bit = 1u8 << self.fg;
            if let Some(i) = self.docs.iter().position(|x| x.preview && !x.dirty && !x.popped && (x.groups == 0 || x.groups == bit)) {
                self.docs[i] = d;
                return id;
            }
        }
        // Insert after the active tab, like VS Code.
        let at = self.active.and_then(|a| self.docs.iter().position(|x| x.id == a)).map(|i| i + 1).unwrap_or(self.docs.len());
        self.docs.insert(at, d);
        id
    }

    fn save(&mut self, ctx: &egui::Context, id: u64) {
        self.save_ex(ctx, id, false);
    }

    /// `auto`: an auto save, which leaves the trailing whitespace of the caret's line alone.
    fn save_ex(&mut self, ctx: &egui::Context, id: u64, auto: bool) {
        let (trim, final_nl, fg) = (self.trim_ws, self.final_nl, self.ed_group(id));
        let Some(d) = self.doc_mut(id) else { return };
        if !d.is_text() || d.saving {
            return;
        }
        // Changed by another program since it was read: never written over without asking.
        if let Some(m) = d.changed_on_disk() {
            let told = std::mem::replace(&mut d.conflict_told, m) == m;
            let name = d.name.clone();
            if matches!(self.modal, Some(Modal::Conflict { id: x }) if x == id) {
                return;
            }
            if !auto && self.modal.is_none() {
                self.modal = Some(Modal::Conflict { id });
                return;
            }
            if let Some(d) = self.doc_mut(id) {
                d.close_after_save = false;
            }
            if !auto || !told {
                self.toast(crate::i18n::tf(format!("\"{name}\" đã đổi trên đĩa nên chưa lưu. Nhấn Ctrl+S để chọn giữ bản nào.")), false);
            }
            return;
        }
        if final_nl {
            if let Some(text) = with_final_newline(&d.text) {
                let ed = ed_key(id, fg);
                let sel = cursor_of(ctx, ed).or(d.last_cursor.map(|(h, a)| (a, h))).unwrap_or((0, 0));
                let follow = d.follow;
                commit_edit(ctx, ed, d, sel, text, sel);
                d.follow = follow;
            }
        }
        // Two spaces end a line break in Markdown: its whitespace is kept.
        if trim && d.path.as_deref().is_some_and(|p| trims_on_save(d.lang, p)) {
            let ed = ed_key(id, fg);
            let sel = cursor_of(ctx, ed).or(d.last_cursor.map(|(h, a)| (a, h))).unwrap_or((0, 0));
            let keep = auto.then(|| line_col(&d.text, sel.1.min(d.text.chars().count())).0);
            if let Some((text, new_sel)) = trim_trailing(&d.text, sel, keep) {
                // Not a reason to scroll.
                let follow = d.follow;
                commit_edit(ctx, ed, d, sel, text, new_sel);
                d.follow = follow;
            }
        }
        let Some(path) = d.path.clone() else {
            let name = d.name.clone();
            let dir = self.root.clone();
            let p = backend::spawn(ctx, async move {
                let r = tokio::task::spawn_blocking(move || {
                    let mut f = rfd::FileDialog::new().set_title(crate::i18n::t("Lưu thành")).set_file_name(format!("{name}.txt"));
                    if let Some(d) = dir {
                        f = f.set_directory(d);
                    }
                    f.save_file()
                })
                .await
                .ok()
                .flatten();
                Ok(r.map(|p| json!(p)).unwrap_or(Value::Null))
            });
            self.jobs.push((Job::SaveAs { id }, p));
            return;
        };
        d.saving = true;
        let text = d.text.clone();
        let (content, eols) = d.to_disk();
        // Written by the UI itself, whole or not at all (the backend's /fs/write writes in place).
        let encoding = d.encoding.clone();
        let p = backend::spawn(ctx, async move { tokio::task::spawn_blocking(move || write_text(&path, &content, &encoding)).await.map_err(|e| e.to_string())? });
        self.jobs.push((Job::Save { id, text, eols }, p));
    }

    fn save_all(&mut self, ctx: &egui::Context, auto: bool) {
        let ids: Vec<u64> = self.docs.iter().filter(|d| d.dirty && d.path.is_some()).map(|d| d.id).collect();
        for id in ids {
            self.save_ex(ctx, id, auto);
        }
    }

    fn close(&mut self, id: u64, force: bool) {
        let Some(i) = self.docs.iter().position(|d| d.id == id) else { return };
        // Its unsaved text waits for the file to be read, and there is no other copy.
        if self.docs[i].draft.is_some() && !force {
            let name = self.docs[i].name.clone();
            self.toast(crate::i18n::tf(format!("\"{name}\" còn bản nháp chưa lưu và đang được mở: đợi mở xong rồi đóng")), false);
            return;
        }
        if self.docs[i].dirty && !force {
            // A popped-out document asks in its own window.
            if let Some(pop) = self.pops.iter_mut().find(|x| x.id == id) {
                pop.ask_close = true;
                return;
            }
            self.active = Some(id);
            self.modal = Some(Modal::CloseDirty { id });
            return;
        }
        self.pops.retain(|x| x.id != id);
        let list = self.group_ids(self.fg);
        let d = self.docs.remove(i);
        if let (Some(path), true) = (d.path.clone(), d.is_text() || matches!(d.body, Body::Image)) {
            let (l, c) = d.last_cursor.map(|(h, _)| line_col(&d.text, h.min(d.text.chars().count()))).unwrap_or((0, 0));
            push_closed(&mut self.closed, path, l + 1, c + 1);
        }
        self.crumb_syms.retain(|c| c.0 != id);
        if self.other == Some(id) {
            self.other = None;
        }
        if self.active == Some(id) {
            self.active = neighbor(&list, id);
            self.normalize_groups();
            if let Some(a) = self.active {
                if let Some(d) = self.doc_mut(a) {
                    let c = d.last_cursor.map(|c| c.0).unwrap_or(0);
                    if d.is_text() {
                        d.reveal = Some((c, c, true));
                    }
                }
            }
        }
        self.find = self.find.take().filter(|_| self.active.is_some());
        self.persist();
    }

    /// Ctrl+Shift+T: opens the most recently closed file that is not open now, at its old caret.
    fn reopen_closed(&mut self, ctx: &egui::Context) {
        let open: Vec<PathBuf> = self.docs.iter().filter(|d| !matches!(d.body, Body::Diff(_) | Body::Changes(_) | Body::Preview(_))).filter_map(|d| d.path.clone()).collect();
        let Some((path, l, c)) = pop_closed(&mut self.closed, &open, |p| p.is_file()) else {
            self.toast(crate::i18n::t("Không còn editor nào vừa đóng để mở lại"), false);
            return;
        };
        self.open_file(ctx, &path, false, Some((l, c, 0)));
    }

    /// Closes the focused group's tabs without unsaved changes (Close Saved).
    fn close_saved(&mut self) {
        let ids: Vec<u64> = self.group_ids(self.fg).into_iter().filter(|id| self.docs.iter().any(|d| d.id == *id && !d.dirty && d.draft.is_none())).collect();
        for id in ids {
            self.close_tab(id);
        }
    }

    fn cycle(&mut self, step: i32) {
        let list = self.group_ids(self.fg);
        if list.is_empty() {
            return;
        }
        let i = self.active.and_then(|a| list.iter().position(|d| *d == a)).unwrap_or(0) as i32;
        let n = list.len() as i32;
        self.active = Some(list[((i + step).rem_euclid(n)) as usize]);
    }

    // ------------------------------------------------------------------ editor groups

    /// The tabs of group `g`, in tab order.
    fn group_ids(&self, g: usize) -> Vec<u64> {
        self.docs.iter().filter(|d| in_group(d.groups, d.popped, g, self.fg)).map(|d| d.id).collect()
    }

    /// The editor group whose TextEdit holds this document's caret: its own when popped out.
    fn ed_group(&self, id: u64) -> usize {
        if self.docs.iter().any(|d| d.id == id && d.popped) {
            POP_G
        } else {
            self.fg
        }
    }

    /// Makes group `g` the focused one: `active` and `other` trade places.
    fn focus_group(&mut self, g: usize) {
        if self.split && g != self.fg && g < 2 {
            std::mem::swap(&mut self.active, &mut self.other);
            self.fg = g;
        }
    }

    /// Keeps the groups consistent: every tab in a group, no empty group while split, the
    /// active tab shown in the focused group.
    fn normalize_groups(&mut self) {
        let bit = 1u8 << self.fg;
        for d in self.docs.iter_mut().filter(|d| d.groups == 0 && !d.popped) {
            d.groups = bit;
        }
        let exists = |c: &Code, id: Option<u64>| id.filter(|a| c.docs.iter().any(|d| d.id == *a && !d.popped));
        if self.split {
            let has = |g: usize| self.docs.iter().any(|d| !d.popped && d.groups & (1 << g) != 0);
            if !has(0) || !has(1) {
                self.active = exists(self, self.active).or(exists(self, self.other));
                self.split = false;
            }
        }
        if !self.split {
            for d in self.docs.iter_mut().filter(|d| !d.popped) {
                d.groups = 1;
            }
            self.fg = 0;
            self.other = None;
        }
        let bit = 1u8 << self.fg;
        self.active = exists(self, self.active);
        if let Some(d) = self.active.and_then(|a| self.docs.iter_mut().find(|d| d.id == a)) {
            d.groups |= bit;
        }
        if self.active.is_none() {
            self.active = self.group_ids(self.fg).first().copied();
        }
        if self.split {
            let og = 1 - self.fg;
            let list = self.group_ids(og);
            if self.other.is_none_or(|o| !list.contains(&o)) {
                self.other = list.first().copied();
            }
        }
    }

    /// Ctrl+\: shows the active tab in the other group too (opening the right group if needed).
    fn split_editor(&mut self) {
        self.normalize_groups();
        let Some(a) = self.active else { return };
        let to = if self.split { 1 - self.fg } else { 1 };
        self.split = true;
        if let Some(d) = self.doc_mut(a) {
            d.groups |= 1 << to;
        }
        self.focus_group(to);
        self.active = Some(a);
        self.normalize_groups();
    }

    /// Moves a tab from group `from` to group `to` (opening the split if needed).
    fn move_to_group(&mut self, id: u64, from: usize, to: usize) {
        if from == to || to > 1 {
            return;
        }
        let list = self.group_ids(from);
        let Some(d) = self.doc_mut(id) else { return };
        d.groups = (d.groups & !(1 << from)) | (1 << to);
        self.split = true;
        let next = neighbor(&list, id);
        if from == self.fg {
            if self.active == Some(id) {
                self.active = next;
            }
        } else if self.other == Some(id) {
            self.other = next;
        }
        self.focus_group(to);
        self.active = Some(id);
        self.normalize_groups();
        self.persist();
    }

    /// Closes a tab in the focused group: only takes it out of the group while the other group
    /// still shows it, else closes it (asking about unsaved changes).
    fn close_tab(&mut self, id: u64) {
        let bit = 1u8 << self.fg;
        let shared = self.split && self.docs.iter().any(|d| d.id == id && d.groups & bit != 0 && d.groups & !bit != 0);
        if !shared {
            self.close(id, false);
            return;
        }
        let list = self.group_ids(self.fg);
        if let Some(d) = self.doc_mut(id) {
            d.groups &= !bit;
        }
        if self.active == Some(id) {
            self.active = neighbor(&list, id);
        }
        self.normalize_groups();
        self.persist();
    }

    fn reveal_in_tree(&mut self, p: &Path) {
        if !self.root.as_ref().is_some_and(|r| p.starts_with(r)) {
            return;
        }
        self.select_in_tree(p);
        self.pane = Pane::Explorer;
        self.side = true;
        self.side_over = self.narrow;
    }

    /// Selects a path in the Explorer's tree, with every folder above it open.
    fn select_in_tree(&mut self, p: &Path) {
        let Some(root) = self.root.clone() else { return };
        for x in p.ancestors().skip(1).take_while(|x| *x != root && x.starts_with(&root)) {
            self.expanded.insert(x.to_path_buf());
        }
        self.sel = Some(p.to_path_buf());
        self.tree_show = true;
    }

    fn open_diff(&mut self, ctx: &egui::Context, it_idx: usize) {
        let Some(top) = self.scm_top.clone() else { return };
        let Some(it) = self.scm_items.get(it_idx) else { return };
        let (x, y, rel, full) = (it.x, it.y, it.rel.clone(), it.full.clone());
        let title = format!("{} (HEAD ↔ Working)", file_name(Path::new(&rel)));
        self.side_over = false;
        // By path: two files of one name (mod.rs, index.ts) have the same title.
        let id = match self.docs.iter().find(|d| matches!(d.body, Body::Diff(_)) && d.path.as_deref().is_some_and(|x| same_path(x, &full))) {
            Some(d) => d.id,
            None => {
                let id = self.new_id();
                let mut d = Doc::new(id, Some(full), title);
                d.body = Body::Diff(vec![]);
                self.docs.push(d);
                id
            }
        };
        self.run_diff(ctx, id, &top, diff_args(x, y, &rel));
        self.active = Some(id);
    }

    fn run_diff(&mut self, ctx: &egui::Context, id: u64, top: &Path, args: Vec<String>) {
        // An answer still on its way is of an older state.
        self.jobs.retain(|(j, _)| !matches!(j, Job::Diff { id: x } if *x == id));
        self.jobs.push((Job::Diff { id }, backend::post(ctx, "/git/exec", json!({ "repo": top, "args": args }))));
    }

    /// The open diffs against HEAD, made again from a status read after HEAD moved.
    fn refresh_diffs(&mut self, ctx: &egui::Context, top: &Path) {
        let open: Vec<(u64, PathBuf)> = self.docs.iter().filter(|d| matches!(d.body, Body::Diff(_))).filter_map(|d| Some((d.id, d.path.clone()?))).filter(|(_, p)| p.starts_with(top)).collect();
        for (id, path) in open {
            match self.scm_items.iter().find(|i| same_path(&i.full, &path)).map(|i| diff_args(i.x, i.y, &i.rel)) {
                Some(args) => self.run_diff(ctx, id, top, args),
                None => {
                    self.jobs.retain(|(j, _)| !matches!(j, Job::Diff { id: x } if *x == id));
                    if let Some(d) = self.doc_mut(id) {
                        d.body = Body::Diff(vec![(b' ', crate::i18n::t("Không có khác biệt.").to_string())]);
                    }
                }
            }
        }
    }

    /// Reads HEAD's text for a side-by-side tab (again): a commit, pull or checkout moves HEAD.
    fn load_head(&mut self, ctx: &egui::Context, id: u64) {
        let Some(Body::Changes(c)) = self.docs.iter().find(|d| d.id == id).map(|d| &d.body) else { return };
        let Some(path) = self.docs.iter().find(|d| d.id == c.src).and_then(|d| d.path.clone()) else { return };
        let dir = path.parent().map(Path::to_path_buf).unwrap_or_default();
        let p = backend::post(ctx, "/git/show", json!({ "repo": dir, "rev": "HEAD", "path": format!("./{}", file_name(&path)) }));
        self.jobs.retain(|(j, _)| !matches!(j, Job::Show { id: x } if *x == id));
        self.jobs.push((Job::Show { id }, p));
    }

    fn load_heads(&mut self, ctx: &egui::Context) {
        let ids: Vec<u64> = self.docs.iter().filter(|d| matches!(d.body, Body::Changes(_))).map(|d| d.id).collect();
        for id in ids {
            self.load_head(ctx, id);
        }
    }

    // ------------------------------------------------------------------ search / scm

    fn run_search(&mut self, ctx: &egui::Context) {
        // Whatever is still on its way answers an older query.
        self.s_seq += 1;
        self.s_replace = false;
        self.s_truncated = false;
        self.s_results.clear();
        self.s_for = (self.sq.clone(), self.s_case, self.s_word, self.s_re);
        if self.sq.is_empty() {
            self.s_info.clear();
            return;
        }
        let Some(root) = &self.root else {
            self.s_info = crate::i18n::t("Mở một thư mục trước.").into();
            return;
        };
        self.s_info = crate::i18n::t("Đang tìm…").into();
        let url = format!("/fs/search?root={}&q={}&case={}&word={}&regex={}", enc(&root.to_string_lossy()), enc(&self.sq), self.s_case, self.s_word, self.s_re);
        self.jobs.push((Job::Search { seq: self.s_seq }, backend::get(ctx, &url)));
    }

    /// Shows the results in the files `s_filter` names, and counts them.
    fn filter_results(&mut self) {
        let root = self.root.clone().unwrap_or_default();
        for f in &mut self.s_results {
            f.shown = file_filter(&self.s_filter, &f.path.strip_prefix(&root).unwrap_or(&f.path).to_string_lossy());
        }
        let (total, files) = self.s_results.iter().filter(|f| f.shown).fold((0, 0), |(n, k), f| (n + f.count(), k + 1));
        self.s_info = if files == 0 { crate::i18n::t("Không có kết quả").to_string() } else { crate::i18n::tf(format!("{total} kết quả trong {files} file{}", if self.s_truncated { crate::i18n::t(" (đã giới hạn)") } else { "" })) };
    }

    /// The preview of "replace all", for the confirmation.
    fn replace_modal(&self) -> Modal {
        let files: Vec<(PathBuf, Vec<(usize, String)>)> = self.s_results.iter().filter(|f| f.shown).map(|f| (f.path.clone(), f.hits.iter().map(|h| (h.line, h.text.clone())).collect())).collect();
        let dirty: Vec<PathBuf> = self.docs.iter().filter(|d| d.dirty).filter_map(|d| d.path.clone()).collect();
        // The search stopped inside the last file: the rest of its matches would change unseen.
        let cut = self.s_results.last().filter(|_| self.s_truncated).map(|f| f.path.as_path());
        let plan = plan_replace(&files, &dirty, cut, &self.s_for.0, &self.srep, self.s_for.3, self.s_for.1, self.s_for.2);
        let on = vec![true; plan.as_ref().map(Vec::len).unwrap_or(0)];
        let mtimes = self.s_results.iter().map(|f| (f.path.clone(), f.mtime)).collect();
        Modal::ReplaceAll { plan, on, mtimes }
    }

    fn replace_in_folder(&mut self, ctx: &egui::Context, paths: Vec<String>, mtimes: &HashMap<PathBuf, u64>) {
        let mtimes: Vec<u64> = paths.iter().map(|p| mtimes.get(Path::new(p)).copied().unwrap_or(0)).collect();
        // The search the preview was made from, whatever the boxes hold now.
        let (q, case, word, regex) = &self.s_for;
        let body = json!({ "q": q, "replacement": self.srep, "paths": paths, "mtimes": mtimes, "case": case, "word": word, "regex": regex });
        self.jobs.push((Job::Replace, backend::post(ctx, "/fs/replace", body)));
    }

    /// Answers about the folder open before must not fill the lists of the new one.
    fn drop_scm_jobs(&mut self) {
        self.jobs.retain(|(j, _)| !matches!(j, Job::Top | Job::Status | Job::Branch | Job::Files { .. }));
        self.scm_again = false;
        self.git_marks.clear();
        self.scm_state.clear();
    }

    /// Reads git's status: the Changes pane, its count and the Explorer's colours.
    fn refresh_scm(&mut self, ctx: &egui::Context) {
        let Some(r) = &self.root else {
            self.scm_state = crate::i18n::t("Chưa mở thư mục.").into();
            return;
        };
        // One at a time: a save every second must not pile them up on a slow repository.
        if self.jobs.iter().any(|(j, _)| matches!(j, Job::Top | Job::Status)) {
            self.scm_again = true;
            return;
        }
        // What is shown (a list, "no changes") stays still while it is read again.
        if self.scm_items.is_empty() && self.scm_state.is_empty() {
            self.scm_state = crate::i18n::t("Đang tải…").into();
        }
        self.jobs.push((Job::Top, backend::post(ctx, "/git/exec", json!({ "repo": r, "args": ["rev-parse", "--show-toplevel"] }))));
    }

    fn commit(&mut self, ctx: &egui::Context) {
        if self.committing {
            return;
        }
        let msg = self.scm_msg.trim().to_string();
        if msg.is_empty() {
            self.toast(crate::i18n::t("Nhập commit message"), false);
            return;
        }
        let Some(top) = self.scm_top.clone() else { return };
        if let Some(d) = self.docs.iter().find(|d| d.dirty && d.is_text() && !d.saving && d.changed_on_disk().is_some()) {
            self.modal = Some(Modal::Conflict { id: d.id });
            return;
        }
        if self.scm_items.iter().any(|i| is_conflict(i.x, i.y)) {
            self.toast(crate::i18n::t("Còn file xung đột: giải quyết và stage chúng trong Git trước"), false);
            return;
        }
        // Save first, then commit. Two jobs: a tab is saved once its write has gone through, whatever
        // the hooks do to the file afterwards and however long they take.
        let mut saved = vec![];
        let mut writes = vec![];
        for d in self.docs.iter_mut().filter(|d| d.dirty && d.is_text() && !d.saving) {
            let Some(path) = d.path.clone() else { continue };
            let (content, eols) = d.to_disk();
            saved.push((d.id, d.text.clone(), eols));
            writes.push((path, content, d.encoding.clone()));
            d.saving = true;
        }
        // None: every file was written.
        let (tx, rx) = tokio::sync::oneshot::channel::<Option<String>>();
        let wrote = backend::spawn(ctx, async move {
            // The version each write left on disk, for the files saved before anything failed.
            let mut mtimes = vec![];
            let mut error = None;
            for (path, content, encoding) in writes {
                match tokio::task::spawn_blocking(move || write_text(&path, &content, &encoding)).await.map_err(|e| e.to_string()).and_then(|r| r) {
                    Ok(v) => mtimes.push(v["mtime"].clone()),
                    Err(e) => {
                        error = Some(crate::i18n::tf(format!("Lưu lỗi: {e}")));
                        break;
                    }
                }
            }
            let _ = tx.send(error);
            Ok(json!(mtimes))
        });
        self.jobs.push((Job::Wrote { saved }, wrote));
        // What was staged by hand is committed alone; every change only when nothing was.
        let staged = staged_files(&self.scm_items);
        let text = msg.clone();
        let p = backend::spawn(ctx, async move {
            if let Some(e) = rx.await.map_err(|e| e.to_string())? {
                return Err(e);
            }
            // Staged or unstaged elsewhere since the list was read: not what the button said.
            let now = git_run(&top, &["status", "--porcelain=v1", "-z", "-uno"], None).await?;
            let now = parse_status(&now, &top);
            if staged_files(&now) != staged || now.iter().any(|i| is_conflict(i.x, i.y)) {
                return Err(crate::i18n::t("Các file đã stage vừa thay đổi nên chưa commit: xem lại danh sách rồi commit lần nữa").to_string());
            }
            if staged.is_empty() {
                git_run(&top, &["add", "-A"], None).await?;
            }
            if let Err(e) = git_run(&top, &["commit", "-F", "-"], Some(text)).await {
                if staged.is_empty() {
                    // Not staged by hand: left in the index, the next try would commit only this
                    // version, without what a hook or the user corrects now. The path keeps a merge going.
                    let _ = git_run(&top, &["reset", "-q", "--", "."], None).await;
                }
                return Err(e);
            }
            Ok(Value::Null)
        });
        self.committing = true;
        self.jobs.push((Job::Commit { msg }, p));
    }

    /// Stages one file of the list, or takes it out of the index: only the index changes.
    fn stage(&mut self, ctx: &egui::Context, idx: usize, on: bool) {
        // One git at a time: two would fight over the index's lock.
        if self.committing || self.jobs.iter().any(|(j, _)| matches!(j, Job::Stage)) {
            return;
        }
        let (Some(top), Some(it)) = (self.scm_top.clone(), self.scm_items.get(idx)) else { return };
        let args: Vec<String> = it.stage_args(on).into_iter().map(str::to_string).collect();
        let unsaved = on && self.docs.iter().any(|d| d.dirty && d.path.as_deref().is_some_and(|p| same_path(p, &it.full)));
        let p = backend::spawn(ctx, async move {
            let args: Vec<&str> = args.iter().map(String::as_str).collect();
            git_run(&top, &args, None).await.map(|_| Value::Null)
        });
        self.jobs.push((Job::Stage, p));
        if unsaved {
            self.toast(crate::i18n::t("Đã stage bản trên đĩa: tab của file này còn thay đổi chưa lưu"), true);
        }
    }

    /// Throws away one file's changes in the background (asked first by Modal::Discard).
    fn discard(&mut self, ctx: &egui::Context, rel: String, full: PathBuf, kind: DiscardKind) {
        let Some(top) = self.scm_top.clone() else { return };
        let path = full.clone();
        let p = backend::spawn(ctx, async move {
            if kind == DiscardKind::Unadd {
                // -f: git refuses a file edited after it was added. With --cached only the index changes.
                let r = backend_call("POST", "/git/exec", Some(json!({ "repo": top, "args": ["--literal-pathspecs", "rm", "-f", "--cached", "-q", "--", rel.clone()] }))).await?;
                if r["code"].as_i64() != Some(0) {
                    return Err(r["stderr"].as_str().unwrap_or("git rm failed").trim().to_string());
                }
            }
            if kind == DiscardKind::Checkout {
                let r = backend_call("POST", "/git/exec", Some(json!({ "repo": top, "args": ["--literal-pathspecs", "checkout", "HEAD", "--", rel] }))).await?;
                if r["code"].as_i64() != Some(0) {
                    return Err(r["stderr"].as_str().unwrap_or("git checkout failed").trim().to_string());
                }
                return Ok(Value::Null);
            }
            // A new file: to the Recycle Bin, so it can still be brought back.
            if full.exists() {
                tokio::task::spawn_blocking(move || recycle(&[full])).await.map_err(|e| e.to_string())??;
            }
            Ok(Value::Null)
        });
        self.jobs.push((Job::Discard { path, removed: kind != DiscardKind::Checkout }, p));
    }

    /// path left the disk (Recycle Bin): its saved tabs close; tabs with unsaved changes stay
    /// open so their text can still be saved somewhere.
    fn forget_removed(&mut self, ctx: &egui::Context, path: &Path) {
        let gone: Vec<u64> = self.docs.iter().filter(|d| !d.dirty && d.draft.is_none() && d.path.as_ref().is_some_and(|p| p.starts_with(path))).map(|d| d.id).collect();
        for id in gone {
            self.close(id, true);
        }
        self.expanded.retain(|e| !e.starts_with(path));
        if self.sel.as_ref().is_some_and(|s| s.starts_with(path)) {
            self.sel = None;
        }
        self.refresh_tree();
        self.refresh_scm(ctx);
        self.persist();
    }

    // ------------------------------------------------------------------ jobs

    fn poll(&mut self, ctx: &egui::Context) {
        let jobs = std::mem::take(&mut self.jobs);
        let mut done = vec![];
        for (j, p) in jobs {
            match p.poll() {
                Some(r) => done.push((j, r)),
                None => self.jobs.push((j, p)),
            }
        }
        for (j, r) in done {
            self.finish(ctx, j, r);
        }
    }

    fn finish(&mut self, ctx: &egui::Context, job: Job, r: Result<Value, String>) {
        match job {
            Job::Open { id, sel } => {
                let Some(d) = self.doc_mut(id) else { return };
                let draft = d.draft.take();
                let readable = matches!(&r, Ok(v) if v["binary"].as_bool() != Some(true));
                match r {
                    // The file is gone, or not text any more: the unsaved text must not go with it.
                    _ if !readable && draft.is_some() => {
                        d.text = draft.map(|x| x.0).unwrap_or_default();
                        d.lang = Lang::detect(d.path.as_deref(), &d.text);
                        d.dirty = true;
                        d.indent = detect_indent(&d.text);
                        d.body = Body::Text;
                        d.ver = d.ver.wrapping_add(1);
                        // Whatever is there was never read by this tab: saving over it asks first.
                        d.mtime = 1;
                        let msg = crate::i18n::tf(format!("Không đọc được \"{}\": đã giữ bản nháp chưa lưu", d.name));
                        self.toast(msg, false);
                    }
                    Ok(v) if v["binary"].as_bool() == Some(true) => d.body = Body::Binary(crate::i18n::t("File nhị phân: không mở được trong editor.").into()),
                    Ok(v) => {
                        let content = v["content"].as_str().unwrap_or("");
                        d.text = d.take_eols(content);
                        d.saved = d.text.clone();
                        d.encoding = v["encoding"].as_str().unwrap_or("utf-8").to_string();
                        d.mtime = v["mtime"].as_u64().unwrap_or(0);
                        d.indent = detect_indent(&d.text);
                        d.body = Body::Text;
                        if d.lang == Lang::Plain {
                            d.lang = Lang::detect(None, &d.text);
                        }
                        if let Some((t, over)) = draft.filter(|x| x.0 != d.text) {
                            d.text = t;
                            d.dirty = true;
                            // Changed since the draft was typed: the save asks (`changed_on_disk`).
                            if over != 0 {
                                d.mtime = over;
                            }
                        }
                        d.ver = d.ver.wrapping_add(1);
                        let focus = !d.preview;
                        d.reveal = Some(match sel {
                            Some((l, c, n)) => {
                                let a = char_at_line(&d.text, l, c);
                                (a, a + n, true)
                            }
                            None => (0, 0, focus),
                        });
                        let path = d.path.clone();
                        if let Some(p) = path {
                            self.jobs.push((Job::Gutter { id }, backend::post(ctx, "/git/gutter", json!({ "path": p }))));
                        }
                    }
                    Err(e) => d.body = Body::Binary(crate::i18n::tf(format!("Không mở được: {e}"))),
                }
                if let Some(a) = self.restore_active.clone() {
                    if let Some(d) = self.docs.iter().find(|d| d.path.as_deref().is_some_and(|p| same_path(p, &a))) {
                        self.active = Some(d.id);
                        self.restore_active = None;
                    }
                }
            }
            Job::Save { id, text, eols } => {
                let Some(d) = self.doc_mut(id) else {
                    if let Err(e) = r {
                        self.toast(crate::i18n::tf(format!("Lưu lỗi: {e}")), false);
                    }
                    return;
                };
                d.saving = false;
                let close_now = std::mem::take(&mut d.close_after_save);
                match r {
                    Ok(v) => {
                        d.mark_saved(text, eols, v["mtime"].as_u64());
                        let converted = v["converted"].as_bool() == Some(true);
                        if let (true, Some(e)) = (converted, v["encoding"].as_str()) {
                            d.encoding = e.to_string();
                        }
                        // Typed again while it was saving: the tab stays, with its dot.
                        let close_now = close_now && !d.dirty;
                        let path = d.path.clone();
                        if let Some(p) = path {
                            if let Some(parent) = p.parent() {
                                self.dirs.remove(parent);
                            }
                            self.jobs.push((Job::Gutter { id }, backend::post(ctx, "/git/gutter", json!({ "path": p }))));
                        }
                        self.refresh_scm(ctx);
                        if close_now {
                            self.close(id, true);
                        }
                        if converted {
                            self.toast(crate::i18n::t("File có ký tự Windows-1252 không có: đã lưu dạng UTF-8"), true);
                        }
                        self.persist();
                    }
                    Err(e) => self.toast(crate::i18n::tf(format!("Lưu lỗi: {e}")), false),
                }
            }
            Job::SaveAs { id } => {
                if let Ok(Value::String(p)) = r {
                    let path = PathBuf::from(p);
                    if let Some(d) = self.doc_mut(id) {
                        d.name = file_name(&path);
                        d.lang = Lang::detect(Some(&path), &d.text);
                        d.path = Some(path);
                    }
                    self.save(ctx, id);
                    self.refresh_tree();
                } else if let Some(d) = self.doc_mut(id) {
                    // The dialog was cancelled: the tab stays open.
                    d.close_after_save = false;
                }
            }
            Job::Gutter { id } => {
                if let (Some(d), Ok(v)) = (self.doc_mut(id), r) {
                    d.gutter = v["ranges"].as_array().map(|a| a.iter().filter_map(|x| Some([x[0].as_u64()? as u32, x[1].as_u64()? as u32, x[2].as_u64()? as u32])).collect()).unwrap_or_default();
                }
            }
            Job::Reload { id, seen } => {
                let mut changed = None;
                // Not read (locked, say): the tab keeps its old version, so the next check tries
                // again and a save asks first.
                if let (Some(d), Ok(v)) = (self.doc_mut(id), r) {
                    match v["content"].as_str().filter(|_| v["binary"].as_bool() != Some(true)) {
                        None => d.unreadable = seen,
                        // The save's answer says what is on disk.
                        Some(_) if d.saving => {}
                        Some(content) if !d.dirty => {
                            // The file may have changed its line breaks or encoding too: the next save keeps what is on disk.
                            if let Some(e) = v["encoding"].as_str() {
                                d.encoding = e.to_string();
                            }
                            let t = d.take_eols(content);
                            if t != d.text {
                                d.text = t.clone();
                                d.ver = d.ver.wrapping_add(1);
                                // They pointed into the old text.
                                d.extra.clear();
                                changed = d.path.clone();
                            }
                            d.saved = t;
                            d.mtime = v["mtime"].as_u64().unwrap_or(d.mtime);
                        }
                        // Typed in while the new version was being read: the save must still ask,
                        // unless the file only got a new date.
                        Some(content) => d.mtime = if content.replace("\r\n", "\n") == d.saved { v["mtime"].as_u64().unwrap_or(1) } else { 1 },
                    }
                }
                // A pull or checkout outside: the change bars follow the new text.
                if let Some(p) = changed {
                    self.jobs.push((Job::Gutter { id }, backend::post(ctx, "/git/gutter", json!({ "path": p }))));
                }
            }
            Job::Revert { id } => {
                let fg = self.ed_group(id);
                let Some(d) = self.doc_mut(id) else { return };
                let v = match r {
                    Ok(v) if v["binary"].as_bool() != Some(true) && v["content"].is_string() => v,
                    Ok(_) => return self.toast(crate::i18n::t("Không hoàn nguyên được: file không còn là văn bản"), false),
                    Err(e) => return self.toast(crate::i18n::tf(format!("Không hoàn nguyên được: {e}")), false),
                };
                let content = v["content"].as_str().unwrap_or("");
                let t = d.take_eols(content);
                d.encoding = v["encoding"].as_str().unwrap_or("utf-8").to_string();
                d.mtime = v["mtime"].as_u64().unwrap_or(d.mtime);
                d.saved = t.clone();
                if t != d.text {
                    // One undo step: Ctrl+Z brings the discarded edits back.
                    let ed = ed_key(id, fg);
                    let before = cursor_of(ctx, ed).or(d.last_cursor.map(|(h, a)| (a, h))).unwrap_or((0, 0));
                    let n = t.chars().count();
                    let sel = (before.0.min(n), before.1.min(n));
                    commit_edit(ctx, ed, d, before, t, sel);
                }
                d.dirty = false;
                d.edited = None;
                let path = d.path.clone();
                if let Some(p) = path {
                    self.jobs.push((Job::Gutter { id }, backend::post(ctx, "/git/gutter", json!({ "path": p }))));
                }
                self.toast(crate::i18n::t("Đã hoàn nguyên theo file trên đĩa (Ctrl+Z để lấy lại)"), true);
                self.persist();
            }
            Job::Search { seq } if seq != self.s_seq => {}
            Job::Search { .. } => match r {
                Ok(v) => {
                    self.s_truncated = v["truncated"].as_bool() == Some(true);
                    let (q, case, word, rx) = &self.s_for;
                    let re = search_regex(q, *rx, *case, *word).ok();
                    self.s_results = v["results"]
                        .as_array()
                        .map(|a| {
                            a.iter()
                                .map(|f| FileHits {
                                    path: PathBuf::from(f["path"].as_str().unwrap_or("")),
                                    mtime: f["mtime"].as_u64().unwrap_or(0),
                                    open: true,
                                    shown: true,
                                    hits: f["matches"]
                                        .as_array()
                                        .map(|m| {
                                            m.iter()
                                                .map(|h| {
                                                    let (col, len) = (h["col"].as_u64().unwrap_or(1) as usize, h["len"].as_u64().unwrap_or(0) as usize);
                                                    let text = h["text"].as_str().unwrap_or("").to_string();
                                                    let marks = line_marks(re.as_ref(), &text, col, len);
                                                    Hit { line: h["line"].as_u64().unwrap_or(1) as usize, col, len, text, marks }
                                                })
                                                .collect()
                                        })
                                        .unwrap_or_default(),
                                })
                                .collect()
                        })
                        .unwrap_or_default();
                    self.filter_results();
                    if std::mem::take(&mut self.s_replace) && self.modal.is_none() && self.s_results.iter().any(|f| f.shown) {
                        self.modal = Some(self.replace_modal());
                    }
                }
                Err(e) => {
                    self.s_replace = false;
                    self.s_info = e;
                }
            },
            Job::Replace => match r {
                Ok(v) => {
                    let errs = v["errors"].as_array().map(|a| a.len()).unwrap_or(0);
                    let (count, files) = (v["count"].as_u64().unwrap_or(0), v["files"].as_u64().unwrap_or(0));
                    let msg = if errs > 0 { crate::i18n::tf(format!("Đã thay {count} chỗ trong {files} file, {errs} file lỗi")) } else { crate::i18n::tf(format!("Đã thay {count} chỗ trong {files} file")) };
                    self.toast(msg, errs == 0);
                    let changed = v["changed"].as_array().map_or(0, Vec::len);
                    if changed > 0 {
                        self.toast(crate::i18n::tf(format!("{changed} file vừa được chương trình khác sửa nên chưa thay. Xem lại kết quả tìm rồi thay lần nữa.")), false);
                    }
                    self.check_disk(ctx, true);
                    self.run_search(ctx);
                    self.refresh_scm(ctx);
                }
                Err(e) => self.toast(e, false),
            },
            Job::Top => match r {
                Ok(v) if v["code"].as_i64() == Some(0) => {
                    let top = PathBuf::from(v["stdout"].as_str().unwrap_or("").trim().replace('/', "\\"));
                    self.scm_top = Some(top.clone());
                    self.jobs.push((Job::Status, backend::post(ctx, "/git/exec", json!({ "repo": top, "args": ["status", "--porcelain=v1", "-z", "-uall"] }))));
                }
                _ => {
                    self.scm_top = None;
                    self.scm_items.clear();
                    self.git_marks.clear();
                    self.scm_state = "not-repo".into();
                    if std::mem::take(&mut self.scm_again) {
                        self.refresh_scm(ctx);
                    }
                }
            },
            Job::Status => {
                let r = match r {
                    Ok(v) if v["code"].as_i64().is_some_and(|c| c != 0) => Err(v["stderr"].as_str().unwrap_or("git status failed").trim().to_string()),
                    r => r,
                };
                if let Err(e) = &r {
                    // Not left on "Loading…".
                    self.scm_items.clear();
                    self.git_marks.clear();
                    self.scm_state = crate::i18n::tf(format!("Không đọc được trạng thái git: {e}"));
                }
                if let (Ok(v), Some(top)) = (r, self.scm_top.clone()) {
                    let out = v["stdout"].as_str().unwrap_or("");
                    let items = parse_status(out, &top);
                    self.scm_state = if items.is_empty() { crate::i18n::t("Không có thay đổi.").into() } else { String::new() };
                    self.git_marks = git_marks(&top, &items);
                    self.scm_items = items;
                    // Asked again meanwhile: this answer may be from before HEAD moved.
                    if !self.scm_again && std::mem::take(&mut self.diff_stale) {
                        self.refresh_diffs(ctx, &top);
                    }
                    if !self.scm_items.is_empty() && std::mem::take(&mut self.demo_diff) {
                        self.open_diff(ctx, 0);
                    }
                }
                if std::mem::take(&mut self.scm_again) {
                    self.refresh_scm(ctx);
                }
            }
            Job::Diff { id } => {
                let lines = match r {
                    Ok(v) => {
                        let out = v["stdout"].as_str().unwrap_or("");
                        let err = v["stderr"].as_str().unwrap_or("").trim();
                        // git's 0 and 1 (--no-index) are answers; anything else failed.
                        if v["code"].as_i64().is_some_and(|c| c != 0 && c != 1) && !err.is_empty() {
                            err.lines().map(|l| (b'\\', l.to_string())).collect()
                        } else if out.is_empty() {
                            vec![(b' ', crate::i18n::t("Không có khác biệt.").to_string())]
                        } else {
                            diff_body(out)
                        }
                    }
                    Err(e) => vec![(b'-', e)],
                };
                if let Some(d) = self.doc_mut(id) {
                    d.body = Body::Diff(lines);
                }
            }
            Job::Show { id } => {
                let Some(d) = self.doc_mut(id) else { return };
                let Body::Changes(c) = &mut d.body else { return };
                match r {
                    Ok(v) if v["binary"].as_bool() == Some(true) => c.error = Some(crate::i18n::t("File nhị phân: không so sánh được.").into()),
                    Ok(v) if v["tooLarge"].as_bool() == Some(true) => c.error = Some(crate::i18n::t("File quá lớn để so sánh.").into()),
                    // Not in HEAD (a new file): everything is added.
                    Ok(v) => {
                        c.error = None;
                        let head = v["content"].as_str().unwrap_or("").replace("\r\n", "\n");
                        if c.head.as_ref() != Some(&head) {
                            // Read again: the view stays where it is (0 would go to the first change).
                            c.key = (c.key != 0) as u64;
                            // The rows are of the old text: made anew at once.
                            c.slow = false;
                            c.head = Some(head);
                        }
                    }
                    Err(e) => c.error = Some(e),
                }
            }
            Job::Wrote { saved } => {
                let mtimes = r.ok().and_then(|v| v.as_array().cloned()).unwrap_or_default();
                let mut close = vec![];
                // The files written before a failure are saved; the others keep their changes.
                for (i, (id, text, eols)) in saved.into_iter().enumerate() {
                    let Some(d) = self.doc_mut(id) else { continue };
                    d.saving = false;
                    let closing = std::mem::take(&mut d.close_after_save);
                    let Some(m) = mtimes.get(i) else { continue };
                    // Written as UTF-8 when Windows-1252 could not hold it (`write_text`).
                    d.encoding = save_encoding(&text, &d.encoding).to_string();
                    // The version written, not the one there now: a hook may have changed the file
                    // since, and then it is read again.
                    d.mark_saved(text, eols, m.as_u64());
                    if closing && !d.dirty {
                        close.push(id);
                    }
                }
                for id in close {
                    self.close(id, true);
                }
                self.persist();
            }
            Job::Commit { msg } => {
                self.committing = false;
                match r {
                    Ok(_) => {
                        // Still the message committed: the next one may be typed already.
                        if self.scm_msg.trim() == msg {
                            self.scm_msg.clear();
                        }
                        self.diff_stale = true;
                        self.load_heads(ctx);
                        self.toast(crate::i18n::t("Đã commit"), true);
                    }
                    Err(e) => self.toast(e, false),
                }
                self.check_disk(ctx, false);
                self.refresh_scm(ctx);
                let docs: Vec<(u64, PathBuf)> = self.docs.iter().filter(|d| d.is_text()).filter_map(|d| Some((d.id, d.path.clone()?))).collect();
                for (id, p) in docs {
                    self.jobs.push((Job::Gutter { id }, backend::post(ctx, "/git/gutter", json!({ "path": p }))));
                }
            }
            Job::Delete { path } => match r {
                Ok(_) => {
                    self.toast(crate::i18n::tf(format!("Đã chuyển \"{}\" vào Thùng rác", file_name(&path))), true);
                    self.forget_removed(ctx, &path);
                }
                Err(e) => {
                    self.toast(e, false);
                    self.refresh_tree();
                }
            },
            Job::Discard { path, removed } => match r {
                Ok(_) => {
                    self.toast(crate::i18n::tf(format!("Đã huỷ thay đổi của \"{}\"", file_name(&path))), true);
                    if removed {
                        self.forget_removed(ctx, &path);
                    } else {
                        // Saved tabs of the file show HEAD's text again.
                        self.check_disk(ctx, true);
                        self.refresh_tree();
                        self.refresh_scm(ctx);
                    }
                    let docs: Vec<(u64, PathBuf)> = self.docs.iter().filter(|d| d.is_text() && d.path.as_deref().is_some_and(|p| same_path(p, &path))).filter_map(|d| Some((d.id, d.path.clone()?))).collect();
                    for (id, p) in docs {
                        self.jobs.push((Job::Gutter { id }, backend::post(ctx, "/git/gutter", json!({ "path": p }))));
                    }
                }
                Err(e) => {
                    self.toast(e, false);
                    self.refresh_scm(ctx);
                }
            },
            Job::Stage => {
                if let Err(e) = r {
                    self.toast(e, false);
                }
                self.refresh_scm(ctx);
            }
            Job::Branch => {
                // The old name stays until the answer is here: clearing it first made it blink.
                self.branch = match r {
                    Ok(v) if v["code"].as_i64() == Some(0) && self.root.is_some() => v["stdout"].as_str().unwrap_or("").trim().to_string(),
                    _ => String::new(),
                };
            }
            // The list of a folder closed since (answered in the same frame as the change).
            Job::Files { root } if self.root.as_ref() != Some(&root) => {}
            Job::Files { .. } => {
                self.quick_found = None;
                match r {
                    Ok(v) => self.files = Some(v["files"].as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect()).unwrap_or_default()),
                    Err(e) => {
                        // Not left on "indexing".
                        self.files = Some(vec![]);
                        self.toast(e, false);
                    }
                }
            }
            Job::Init => {
                self.refresh_scm(ctx);
                self.refresh_branch(ctx);
            }
            Job::PickFolder => {
                if let Ok(Value::String(p)) = r {
                    self.open_folder(ctx, PathBuf::from(p));
                }
            }
            Job::PickFile => {
                if let Ok(Value::String(p)) = r {
                    self.open_file(ctx, Path::new(&p), false, None);
                }
            }
        }
    }

    fn pick(&mut self, ctx: &egui::Context, folder: bool) {
        let dir = self.root.clone();
        let p = backend::spawn(ctx, async move {
            let r = tokio::task::spawn_blocking(move || {
                let mut f = rfd::FileDialog::new().set_title(if folder { crate::i18n::t("Mở thư mục") } else { crate::i18n::t("Mở file") });
                if let Some(d) = dir {
                    f = f.set_directory(d);
                }
                if folder {
                    f.pick_folder()
                } else {
                    f.pick_file()
                }
            })
            .await
            .ok()
            .flatten();
            Ok(r.map(|p| json!(p)).unwrap_or(Value::Null))
        });
        self.jobs.push((if folder { Job::PickFolder } else { Job::PickFile }, p));
    }

    /// File: Revert File: reads the tab's file again; Job::Revert puts it in place of the edits.
    fn revert(&mut self, ctx: &egui::Context, id: u64) {
        let Some(path) = self.docs.iter().find(|d| d.id == id).and_then(|d| d.path.clone()) else { return };
        let p = backend::get(ctx, &format!("/fs/read?path={}", enc(&path.to_string_lossy())));
        self.jobs.push((Job::Revert { id }, p));
    }

    /// Reloads open files that changed on disk (only those without unsaved edits).
    fn check_disk(&mut self, ctx: &egui::Context, force: bool) {
        let mut reload = vec![];
        for d in &self.docs {
            // Being read already: its answer sets the new version.
            if d.dirty || d.saving || !d.is_text() || self.jobs.iter().any(|(j, _)| matches!(j, Job::Reload { id, .. } if *id == d.id)) {
                continue;
            }
            if let Some(p) = &d.path {
                if let Some(m) = mtime_ms(p) {
                    if force || (d.mtime != 0 && m != d.mtime && m != d.unreadable) {
                        reload.push((d.id, p.clone(), m));
                    }
                }
            }
        }
        for (id, p, seen) in reload {
            self.jobs.push((Job::Reload { id, seen }, backend::get(ctx, &format!("/fs/read?path={}", enc(&p.to_string_lossy())))));
        }
    }

    // ------------------------------------------------------------------ commands

    fn run(&mut self, ctx: &egui::Context, c: Cmd, actions: &mut Vec<Action>) {
        match c {
            Cmd::OpenFolder => self.pick(ctx, true),
            Cmd::OpenFile => self.pick(ctx, false),
            Cmd::NewFile => self.new_untitled(None, String::new()),
            Cmd::Save => {
                if let Some(a) = self.active {
                    self.save(ctx, a);
                }
            }
            Cmd::SaveAll => self.save_all(ctx, false),
            Cmd::CloseFolder => self.close_folder(),
            Cmd::CloseEditor => {
                if let Some(a) = self.active {
                    self.close_tab(a);
                }
            }
            Cmd::Split => self.split_editor(),
            Cmd::MoveToOtherGroup => {
                if let Some(a) = self.active {
                    let from = self.fg;
                    self.move_to_group(a, from, if self.split { 1 - from } else { 1 });
                }
            }
            Cmd::FocusLeft | Cmd::FocusRight => {
                self.focus_group(if matches!(c, Cmd::FocusLeft) { 0 } else { 1 });
                if let Some(a) = self.active.filter(|_| self.active_doc().is_some_and(|d| d.is_text())) {
                    ctx.memory_mut(|m| m.request_focus(ed_key(a, self.fg)));
                }
            }
            Cmd::Outline => {
                if self.active_doc().is_some_and(|d| d.is_text()) {
                    self.quick = Some(Quick { mode: QMode::Files, q: "@".into(), sel: 0, focus: true });
                }
            }
            Cmd::OpenChanges => self.open_changes(ctx),
            Cmd::ReopenClosed => self.reopen_closed(ctx),
            Cmd::CloseSaved => self.close_saved(),
            Cmd::GotoBracket => {
                if let Some(a) = self.active {
                    let fg = self.fg;
                    if let Some(d) = self.doc_mut(a).filter(|d| d.is_text()) {
                        let ed = ed_key(d.id, fg);
                        let caret = cursor_of(ctx, ed).map(|(_, h)| h).or(d.last_cursor.map(|c| c.0)).unwrap_or(0);
                        match bracket_jump(&d.text, caret) {
                            Some(to) => {
                                d.reveal = Some((to, to, true));
                                d.extra.clear();
                            }
                            None => {
                                ctx.memory_mut(|m| m.request_focus(ed));
                            }
                        }
                    }
                }
            }
            Cmd::CloseAll => {
                // The main editor's tabs: popped-out documents have their own windows.
                for id in self.docs.iter().filter(|d| !d.popped).map(|d| d.id).collect::<Vec<_>>() {
                    self.close(id, false);
                    if self.modal.is_some() {
                        break;
                    }
                }
            }
            Cmd::ToggleTerminal => {
                self.panel = !self.panel;
                self.persist();
            }
            Cmd::NewTerminal => {
                self.panel = true;
                let dir = self.root.clone().unwrap_or_else(|| dirs::home_dir().unwrap_or_default());
                self.term.get_or_insert_with(|| Terminal::embedded(dir.clone())).open_in(ctx, &dir);
            }
            Cmd::ToggleSide => self.toggle_side(),
            Cmd::Explorer => self.show_pane(ctx, Pane::Explorer),
            Cmd::Search => self.search_selection(ctx),
            Cmd::Scm => self.show_pane(ctx, Pane::Scm),
            Cmd::Wrap => {
                self.wrap = !self.wrap;
                self.persist();
            }
            Cmd::Minimap => {
                self.minimap = !self.minimap;
                self.persist();
            }
            Cmd::FontUp | Cmd::FontDown => {
                self.font = (self.font + if matches!(c, Cmd::FontUp) { 1.0 } else { -1.0 }).clamp(8.0, 32.0);
                self.persist();
            }
            Cmd::GotoLine => {
                self.quick = Some(Quick { mode: QMode::Files, q: ":".into(), sel: 0, focus: true });
            }
            Cmd::Find | Cmd::Replace => {
                if let Some(a) = self.active {
                    self.find = Self::open_find(self.find.take(), self.docs.iter().find(|d| d.id == a), matches!(c, Cmd::Replace));
                }
            }
            Cmd::FindNext | Cmd::FindPrev => {
                if let Some(a) = self.active.filter(|_| self.active_doc().is_some_and(|d| d.is_text())) {
                    self.find = Self::find_again(self.find.take(), self.docs.iter().find(|d| d.id == a), matches!(c, Cmd::FindNext));
                    // From the palette the editor has lost the keyboard.
                    if self.find.as_ref().is_some_and(|f| f.step != 0 && !f.typing) {
                        ctx.memory_mut(|m| m.request_focus(ed_key(a, self.fg)));
                    }
                }
            }
            Cmd::GotoSymbol => self.goto_symbol(ctx),
            Cmd::CopyPos => {
                if let Some(a) = self.active {
                    self.copy_pos(ctx, a);
                }
            }
            Cmd::Lang => {
                if self.active_doc().is_some_and(|d| d.is_text()) {
                    self.quick = Some(Quick { mode: QMode::Lang, q: String::new(), sel: 0, focus: true });
                }
            }
            Cmd::Eol => {
                if let Some(a) = self.active {
                    // An image or a diff has no line breaks to change: a dirty dot there could never be saved away.
                    if let Some(d) = self.doc_mut(a).filter(|d| d.is_text()) {
                        d.crlf = !d.crlf;
                        // Every line, also in a file that mixed them.
                        d.eols.clear();
                        d.dirty = true;
                        d.edited = Some(Instant::now());
                    }
                }
            }
            Cmd::Comment | Cmd::MoveLineUp | Cmd::MoveLineDown | Cmd::CopyLineUp | Cmd::CopyLineDown | Cmd::DeleteLine | Cmd::InsertLineBelow | Cmd::InsertLineAbove | Cmd::IndentLine | Cmd::OutdentLine | Cmd::JoinLines | Cmd::SortAsc | Cmd::SortDesc | Cmd::UniqueLines | Cmd::ReverseLines | Cmd::Upper | Cmd::Lower | Cmd::Title => {
                if let Some(a) = self.active {
                    let fg = self.fg;
                    if let Some(d) = self.doc_mut(a) {
                        // From the palette the editor has lost the keyboard: work on its last selection, then give the keyboard back.
                        if let (true, Some((head, anchor))) = (d.is_text(), d.last_cursor) {
                            let ed = ed_key(d.id, fg);
                            let done = line_cmd(ctx, ed, d, c, (anchor, head));
                            if done {
                                self.persist_at = Some(Instant::now());
                            }
                            ctx.memory_mut(|m| m.request_focus(ed));
                            // From the palette nothing visible happens otherwise.
                            let why = match c {
                                Cmd::SortAsc | Cmd::SortDesc => Some(crate::i18n::t("Các dòng đã đúng thứ tự")),
                                Cmd::UniqueLines => Some(crate::i18n::t("Không có dòng trùng lặp")),
                                Cmd::Comment => Some(crate::i18n::t("Không đổi comment được: ngôn ngữ này không có comment, hoặc vùng chọn đã chứa comment")),
                                Cmd::ReverseLines => Some(crate::i18n::t("Chọn ít nhất hai dòng khác nhau để đảo")),
                                _ => None,
                            };
                            if let (false, Some(why)) = (done, why) {
                                self.toast(why, true);
                            }
                        }
                    }
                }
            }
            Cmd::SelectAllOccurrences | Cmd::AddNextOccurrence => {
                // From the palette: the editor's keys run on its last selection, then it gets the keyboard back.
                let fg = self.fg;
                if let Some(d) = self.active.and_then(|a| self.docs.iter_mut().find(|d| d.id == a)).filter(|d| d.is_text()) {
                    let ed = ed_key(d.id, fg);
                    if let Some(prim) = cursor_of(ctx, ed).or(d.last_cursor.map(|(h, a)| (a, h))) {
                        if matches!(c, Cmd::SelectAllOccurrences) {
                            select_all_occurrences(ctx, ed, d, prim);
                        } else {
                            add_next_occurrence(ctx, ed, d, prim);
                        }
                    }
                    ctx.memory_mut(|m| m.request_focus(ed));
                }
            }
            Cmd::ReplaceInFolder => self.search_selection(ctx),
            Cmd::OpenInGit => {
                if let Some(r) = &self.root {
                    actions.push(Action::OpenInGit(r.clone()));
                }
            }
            Cmd::FileHistory | Cmd::FileBlame => {
                if let Some(p) = self.active_doc().and_then(|d| d.path.clone()) {
                    actions.push(Action::GitFile(p, matches!(c, Cmd::FileBlame)));
                }
            }
            Cmd::Reveal => {
                if let Some(p) = self.active_doc().and_then(|d| d.path.clone()) {
                    self.reveal_in_tree(&p);
                }
            }
            Cmd::CopyPath | Cmd::CopyRelPath => match self.active_doc().and_then(|d| d.path.clone()) {
                Some(p) => {
                    let local = if matches!(c, Cmd::CopyRelPath) { self.rel(&p) } else { p.display().to_string() };
                    ctx.copy_text(local.clone());
                    self.toast(crate::i18n::tf(format!("Đã sao chép: {local}")), true);
                }
                None => self.toast(crate::i18n::t("Tab này chưa được lưu thành file"), false),
            },
            Cmd::Preview => self.open_preview(ctx, false),
            Cmd::PreviewSide => self.open_preview(ctx, true),
            Cmd::TrimOnSave => {
                self.trim_ws = !self.trim_ws;
                let l = if self.trim_ws { crate::i18n::t("Xoá khoảng trắng cuối dòng khi lưu: Bật") } else { crate::i18n::t("Xoá khoảng trắng cuối dòng khi lưu: Tắt") };
                self.toast(l, true);
                self.persist();
            }
            Cmd::FinalNewline => {
                self.final_nl = !self.final_nl;
                let l = if self.final_nl { crate::i18n::t("Thêm dòng trống cuối file khi lưu: Bật") } else { crate::i18n::t("Thêm dòng trống cuối file khi lưu: Tắt") };
                self.toast(l, true);
                self.persist();
            }
            Cmd::StickyScroll => {
                self.sticky = !self.sticky;
                let l = if self.sticky { crate::i18n::t("Sticky Scroll: Bật") } else { crate::i18n::t("Sticky Scroll: Tắt") };
                self.toast(l, true);
                self.persist();
            }
            Cmd::OutlinePane => {
                if self.side_shown() && self.pane == Pane::Outline {
                    self.toggle_side();
                } else {
                    self.show_pane(ctx, Pane::Outline);
                }
            }
            Cmd::Zen => {
                self.zen = !self.zen;
                if self.zen {
                    self.toast(crate::i18n::t("Zen mode: nhấn Esc hoặc Ctrl+Alt+Z để thoát"), true);
                }
                if let Some(a) = self.active.filter(|_| self.active_doc().is_some_and(|d| d.is_text())) {
                    ctx.memory_mut(|m| m.request_focus(ed_key(a, self.fg)));
                }
            }
            Cmd::IndentSpaces(_) | Cmd::IndentTabs | Cmd::IndentDetect => {
                if let Some(d) = self.active.and_then(|a| self.docs.iter_mut().find(|d| d.id == a)).filter(|d| d.is_text()) {
                    d.indent = match c {
                        Cmd::IndentSpaces(n) => " ".repeat(n.clamp(1, 8) as usize),
                        Cmd::IndentTabs => "\t".into(),
                        _ => detect_indent(&d.text),
                    };
                    let l = indent_label(&d.indent);
                    self.toast(crate::i18n::tf(format!("Thụt lề: {l}")), true);
                }
            }
            Cmd::IndentToSpaces | Cmd::IndentToTabs => {
                let fg = self.fg;
                if let Some(d) = self.active.and_then(|a| self.docs.iter_mut().find(|d| d.id == a)).filter(|d| d.is_text()) {
                    let size = if d.indent == "\t" { 4 } else { d.indent.len().max(1) };
                    let tabs = matches!(c, Cmd::IndentToTabs);
                    let ed = ed_key(d.id, fg);
                    let sel = cursor_of(ctx, ed).or(d.last_cursor.map(|(h, a)| (a, h))).unwrap_or((0, 0));
                    match convert_indent(&d.text, tabs, size, sel) {
                        Some((text, new_sel)) => {
                            commit_edit(ctx, ed, d, sel, text, new_sel);
                            d.indent = if tabs { "\t".into() } else { " ".repeat(size) };
                            self.persist_at = Some(Instant::now());
                            ctx.memory_mut(|m| m.request_focus(ed));
                        }
                        None => self.toast(crate::i18n::t("Thụt lề đã đúng kiểu, không có gì để đổi"), true),
                    }
                }
            }
            Cmd::Encoding(e) => {
                let Some(d) = self.active.and_then(|a| self.docs.iter_mut().find(|d| d.id == a)).filter(|d| d.is_text()) else { return };
                if d.encoding == e {
                    return;
                }
                if e == "windows-1252" {
                    if let Some(ch) = d.text.chars().find(|c| !cp1252_has(*c)) {
                        self.toast(crate::i18n::tf(format!("Windows 1252 không chứa được ký tự “{ch}”: giữ encoding cũ")), false);
                        return;
                    }
                }
                d.encoding = e.to_string();
                // Save with Encoding: written now (untitled files on their first save).
                let (id, on_disk) = (d.id, d.path.is_some());
                let name = encoding_label(e);
                if on_disk {
                    self.save(ctx, id);
                    self.toast(crate::i18n::tf(format!("Đang lưu với encoding {name}…")), true);
                } else {
                    self.toast(crate::i18n::tf(format!("Sẽ lưu với encoding {name}")), true);
                }
            }
            Cmd::NavBack | Cmd::NavForward => {
                let cur = self.active_doc().filter(|d| d.is_text() && !d.popped).map(|d| (d.id, d.last_cursor.map_or(0, |c| c.0)));
                let docs = &self.docs;
                let alive = |id: u64| docs.iter().any(|d| d.id == id && d.is_text() && !d.popped);
                match self.nav.step(cur, matches!(c, Cmd::NavForward), alive) {
                    Some((id, at)) => {
                        self.active = Some(id);
                        if let Some(d) = self.doc_mut(id) {
                            let at = at.min(d.text.chars().count());
                            d.reveal = Some((at, at, true));
                            d.extra.clear();
                        }
                        self.normalize_groups();
                    }
                    None => {
                        let msg = if matches!(c, Cmd::NavForward) { crate::i18n::t("Không còn vị trí phía sau") } else { crate::i18n::t("Không còn vị trí phía trước") };
                        self.toast(msg, true);
                    }
                }
            }
            Cmd::Revert => {
                let doc = self.active_doc().filter(|d| d.is_text()).map(|d| (d.id, d.path.clone(), d.dirty && d.text.len() > UNDO_STEP_MAX));
                match doc {
                    // Too big for one undo step: the edits could not be brought back, so ask first.
                    Some((id, Some(_), true)) => self.modal = Some(Modal::Revert { id }),
                    Some((id, Some(_), false)) => self.revert(ctx, id),
                    Some((_, None, _)) => self.toast(crate::i18n::t("File chưa lưu lần nào: không có gì để hoàn nguyên"), false),
                    None => {}
                }
            }
            Cmd::AutoSave => {
                self.auto_save = self.auto_save.next();
                let l = self.auto_save.label();
                self.toast(l, true);
                self.persist();
            }
        }
    }

    /// Ctrl+F / Ctrl+H on `doc`: opens the find bar `find` (or focuses it), seeded with the
    /// selected text when it is on one line. Not a text document: `find` stays as it is.
    fn open_find(find: Option<Find>, doc: Option<&Doc>, replace: bool) -> Option<Find> {
        let Some(d) = doc.filter(|d| d.is_text()) else { return find };
        let range = d.last_cursor.map(|(a, b)| (a.min(b), a.max(b))).filter(|(a, b)| a < b);
        let text_sel: Option<String> = range.map(|(a, b)| d.text.chars().skip(a).take(b - a).collect());
        let seed = text_sel.as_ref().filter(|s| !s.contains('\n')).cloned();
        // A selection on several lines is kept for "find in selection" instead.
        let scope_seed = range.filter(|_| text_sel.as_ref().is_some_and(|s| s.contains('\n')));
        Some(match find {
            Some(mut f) => {
                f.replace = replace || f.replace;
                f.focus = true;
                if let Some(s) = seed {
                    f.q = s;
                }
                // A scope or seed of another document means nothing here.
                if f.scope_doc != Some(d.id) {
                    f.scope = None;
                    f.seed = None;
                    f.scope_doc = Some(d.id);
                    f.snap(d);
                }
                f.follow_edits(d);
                // The bar's own matches select text too: only a selection that is not one of them is new.
                if let Some(r) = scope_seed.filter(|r| !f.matches.contains(r)) {
                    f.seed = Some(r);
                    // Find in selection already on: it moves to the new selection.
                    if f.scope.is_some() {
                        f.scope = scope_seed;
                    }
                    f.snap(d);
                }
                f
            }
            None => {
                let mut f = Find { q: seed.unwrap_or_default(), replace, focus: true, seed: scope_seed, scope_doc: Some(d.id), ..Default::default() };
                f.snap(d);
                f
            }
        })
    }

    /// F3 / Shift+F3 on `doc`: one match on or back from the caret. A bar that is closed or empty
    /// takes the selected text first; without one it waits for something to look for.
    fn find_again(find: Option<Find>, doc: Option<&Doc>, next: bool) -> Option<Find> {
        let Some(d) = doc.filter(|d| d.is_text()) else { return find };
        let mut f = match find {
            Some(f) if !f.q.is_empty() => f,
            f => Self::open_find(f, Some(d), false)?,
        };
        f.focus = f.q.is_empty();
        f.step = if f.q.is_empty() { 0 } else if next { 1 } else { -1 };
        Some(f)
    }

    /// F12: goes to where the outline has the name at the caret. Several places: a list to pick
    /// from. None: the whole word is searched for in the folder.
    fn goto_symbol(&mut self, ctx: &egui::Context) {
        let Some(d) = self.active_doc().filter(|d| d.is_text()) else { return };
        let id = d.id;
        let (a, b) = word_at(&d.text, d.last_cursor.map_or(0, |c| c.0.min(c.1)));
        let word: String = d.text.chars().skip(a).take(b - a).collect();
        if word.is_empty() {
            self.toast(crate::i18n::t("Đặt con trỏ vào một tên trước"), false);
            return;
        }
        let syms = if d.text.len() > 1 << 20 { vec![] } else { symbols(&d.text, d.lang) };
        let lines = symbol_lines(&syms, &word);
        let here = line_col(&d.text, a).0 + 1;
        match lines[..] {
            [line] if line != here => {
                let lt = d.text.split('\n').nth(line - 1).unwrap_or("");
                let col = find_all(lt, &word, true, 1).first().map_or(0, |m| m.0);
                let c = char_at_line(&d.text, line, col + 1);
                if let Some(d) = self.doc_mut(id) {
                    d.reveal = Some((c, c + (b - a), true));
                    d.extra.clear();
                }
            }
            // Not defined here, or this is the definition: where it is used.
            [] | [_] if self.root.is_some() => {
                (self.s_re, self.s_word, self.s_case) = (false, true, true);
                self.sq = word;
                self.show_pane(ctx, Pane::Search);
                self.run_search(ctx);
            }
            [] | [_] => self.toast(crate::i18n::tf(format!("Không thấy chỗ khai báo khác của “{word}” trong file. Mở thư mục để tìm rộng hơn.")), true),
            _ => self.quick = Some(Quick { mode: QMode::Files, q: format!("@{word}"), sel: 0, focus: true }),
        }
    }

    /// Copies `src/a.rs:12` for the caret of a tab: what Ctrl+P and the terminal's links take.
    fn copy_pos(&mut self, ctx: &egui::Context, id: u64) {
        let Some(d) = self.docs.iter().find(|d| d.id == id) else { return };
        let Some(path) = d.path.as_deref() else {
            self.toast(crate::i18n::t("Tab này chưa được lưu thành file"), false);
            return;
        };
        let local = format!("{}:{}", self.rel(path), d.pos.0.max(1));
        ctx.copy_text(local.clone());
        self.toast(crate::i18n::tf(format!("Đã sao chép: {local}")), true);
    }

    /// Opens (or shows) the side-by-side diff of the active file against its git HEAD.
    fn open_changes(&mut self, ctx: &egui::Context) {
        let Some(src) = self.active_doc() else { return };
        if matches!(src.body, Body::Changes(_)) {
            return;
        }
        let (Some(path), true) = (src.path.clone(), src.is_text()) else {
            self.toast(crate::i18n::t("Chỉ so sánh được file văn bản đã lưu trên đĩa"), false);
            return;
        };
        let (src_id, src_lang) = (src.id, src.lang);
        if let Some(d) = self.docs.iter().find(|d| matches!(&d.body, Body::Changes(c) if c.src == src_id)) {
            let id = d.id;
            self.active = Some(id);
            self.load_head(ctx, id);
            return;
        }
        let id = self.new_id();
        let mut d = Doc::new(id, None, format!("{} (HEAD ↔ Working)", file_name(&path)));
        // As in the tab: known by its first line, or picked by hand.
        d.lang = src_lang;
        d.body = Body::Changes(Box::new(Changes { src: src_id, head: None, error: None, rows: vec![], key: 0, starts: vec![], jump: None, cur: 0, wide: 0, x: 0.0, shown: String::new(), slow: false, wait: None }));
        let at = self.docs.iter().position(|x| x.id == src_id).map(|i| i + 1).unwrap_or(self.docs.len());
        self.docs.insert(at, d);
        self.active = Some(id);
        self.load_head(ctx, id);
    }

    /// Opens (or shows) the rendered view of the active Markdown / Mermaid / SVG / CSV tab, next to
    /// it, or in the other group (`side`). On a preview: back to its source.
    fn open_preview(&mut self, ctx: &egui::Context, side: bool) {
        let Some(at) = self.active_doc() else { return };
        let src_id = match at.body {
            Body::Preview(s) if !side => {
                self.show_source(ctx, s);
                return;
            }
            Body::Preview(s) => s,
            _ => at.id,
        };
        let Some(src) = self.docs.iter().find(|d| d.id == src_id) else { return };
        if !previewable(src) {
            self.toast(crate::i18n::t("Preview dùng cho file Markdown, Mermaid, SVG và CSV"), false);
            return;
        }
        let id = match self.docs.iter().find(|d| matches!(d.body, Body::Preview(s) if s == src_id)) {
            Some(d) => d.id,
            None => {
                let name = src.name.clone();
                let id = self.new_id();
                let mut d = Doc::new(id, None, name);
                d.body = Body::Preview(src_id);
                let at = self.docs.iter().position(|x| x.id == src_id).map(|i| i + 1).unwrap_or(self.docs.len());
                self.docs.insert(at, d);
                id
            }
        };
        if !side {
            self.active = Some(id);
            return;
        }
        // The source stays in this group and keeps the keyboard.
        let (from, to) = (self.fg, 1 - self.fg);
        if self.split && self.docs.iter().any(|d| d.id == id && d.groups & (1 << to) != 0) {
            self.other = Some(id);
        } else {
            self.active = Some(src_id);
            self.normalize_groups();
            self.move_to_group(id, from, to);
            self.focus_group(from);
        }
        self.active = Some(src_id);
        self.normalize_groups();
        self.focus_editor(ctx, src_id);
    }

    /// Shows the tab a preview was made from (its window, when it is popped out).
    fn show_source(&mut self, ctx: &egui::Context, src: u64) {
        let Some(d) = self.docs.iter().find(|d| d.id == src) else { return };
        if d.popped {
            ctx.send_viewport_cmd_to(pop_viewport(src), egui::ViewportCommand::Focus);
            return;
        }
        self.active = Some(src);
        self.normalize_groups();
        self.focus_editor(ctx, src);
    }

    /// Ctrl+Shift+F / Ctrl+Shift+H: the search pane, for the text selected in the editor (one line).
    fn search_selection(&mut self, ctx: &egui::Context) {
        let seed = self.active_doc().filter(|d| d.is_text()).and_then(|d| {
            let (a, b) = d.last_cursor.map(|(a, b)| (a.min(b), a.max(b)))?;
            let s: String = d.text.chars().skip(a).take((b - a).min(201)).collect();
            (!s.trim().is_empty() && b - a <= 200 && !s.contains('\n')).then_some(s)
        });
        self.show_pane(ctx, Pane::Search);
        if let Some(s) = seed.filter(|s| *s != self.sq) {
            // Taken as it is written, not as a pattern.
            self.s_re = false;
            self.sq = s;
            if self.root.is_some() {
                self.run_search(ctx);
            }
        }
    }

    /// Whether the sidebar is on screen: beside the editor, or over it in a narrow pane.
    fn side_shown(&self) -> bool {
        if self.narrow && !self.docs.iter().all(|d| d.popped) { self.side_over } else { self.side }
    }

    /// Ctrl+B and the status bar's button.
    fn toggle_side(&mut self) {
        if self.narrow && !self.docs.iter().all(|d| d.popped) {
            self.side_over = !self.side_over;
        } else {
            self.side = !self.side;
            self.persist();
        }
    }

    /// Gives the keyboard to a tab's editor where it was left: its scroll position stays (a
    /// reveal would bring the caret back into view on every change of tabs).
    fn focus_editor(&mut self, ctx: &egui::Context, id: u64) {
        let ed = ed_key(id, self.fg);
        let Some(d) = self.doc_mut(id).filter(|d| d.is_text()) else { return };
        if cursor_of(ctx, ed).is_some() {
            ctx.memory_mut(|m| m.request_focus(ed));
        } else if d.reveal.is_none() {
            let c = d.last_cursor.map(|c| c.0).unwrap_or(0);
            d.reveal = Some((c, c, true));
        }
    }

    fn show_pane(&mut self, ctx: &egui::Context, pane: Pane) {
        // Zen mode has no sidebar: the pane asked for would stay out of sight.
        self.zen = false;
        self.side = true;
        self.side_over = self.narrow;
        self.pane = pane;
        if pane == Pane::Explorer {
            // The arrow keys go to the tree, starting at the file being edited.
            if self.sel.is_none() {
                self.sel = self.active_doc().and_then(|d| d.path.clone());
            }
            self.tree_keys = true;
            self.tree_show = true;
            ctx.memory_mut(|m| {
                if let Some(id) = m.focused() {
                    m.surrender_focus(id);
                }
            });
        }
        if pane == Pane::Search {
            self.s_focus = true;
        }
        if pane == Pane::Scm {
            self.refresh_scm(ctx);
        }
        self.persist();
    }

    fn shortcuts(&mut self, ctx: &egui::Context, actions: &mut Vec<Action>) {
        if self.modal.is_some() {
            return;
        }
        let mut cmds = vec![];
        let mut quick_open = false;
        let mut cycle = 0;
        // Esc leaves zen mode when nothing else wants it (find bar, pickers, extra cursors).
        if self.narrow && self.side_over && self.quick.is_none() && ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape)) {
            self.side_over = false;
            if let Some(a) = self.active {
                self.focus_editor(ctx, a);
            }
        }
        let zen_esc = self.zen && self.find.is_none() && self.quick.is_none() && !self.active_doc().is_some_and(|d| !d.extra.is_empty());
        let focused = ctx.memory(|m| m.focused());
        let in_editor = self.quick.is_none() && self.active.is_some_and(|a| focused == Some(ed_key(a, self.fg)));
        let nav_keys = in_editor || self.quick.is_none() && focused.is_none();
        // Not for a terminal, whose programs have an F3 of their own.
        let find_keys = in_editor || self.quick.is_none() && self.find.as_ref().is_some_and(|f| f.typing || focused.is_none());
        ctx.input_mut(|i| {
            let ctrl = Modifiers::COMMAND;
            let cs = Modifiers::COMMAND | Modifiers::SHIFT;
            if i.consume_key(cs, Key::P) || i.consume_key(Modifiers::NONE, Key::F1) {
                cmds.push(None);
            }
            if i.consume_key(ctrl, Key::P) {
                quick_open = true;
            }
            if i.consume_key(cs, Key::F) {
                cmds.push(Some(Cmd::Search));
            }
            if i.consume_key(cs, Key::H) {
                cmds.push(Some(Cmd::ReplaceInFolder));
            }
            if i.consume_key(cs, Key::E) {
                cmds.push(Some(Cmd::Explorer));
            }
            if i.consume_key(cs, Key::G) {
                cmds.push(Some(Cmd::Scm));
            }
            if i.consume_key(cs, Key::V) {
                cmds.push(Some(Cmd::Preview));
            }
            if i.consume_key(cs, Key::O) {
                cmds.push(Some(Cmd::Outline));
            }
            if i.consume_key(cs, Key::T) {
                cmds.push(Some(Cmd::ReopenClosed));
            }
            // Exactly Shift+Alt: with Ctrl it would be AltGr+Shift on some keyboards.
            if take_key(i, Modifiers::SHIFT | Modifiers::ALT, Key::C) {
                cmds.push(Some(Cmd::CopyPath));
            }
            if i.consume_key(Modifiers::COMMAND | Modifiers::ALT, Key::O) {
                cmds.push(Some(Cmd::OutlinePane));
            }
            if i.consume_key(Modifiers::COMMAND | Modifiers::ALT, Key::Z) || (zen_esc && i.consume_key(Modifiers::NONE, Key::Escape)) {
                cmds.push(Some(Cmd::Zen));
            }
            // With Shift the layout may report "|" instead of "\".
            if i.consume_key(cs, Key::Backslash) || i.consume_key(cs, Key::Pipe) {
                cmds.push(Some(Cmd::GotoBracket));
            } else if i.consume_key(ctrl, Key::Backslash) {
                cmds.push(Some(Cmd::Split));
            }
            let ca = Modifiers::COMMAND | Modifiers::ALT;
            if i.consume_key(ca, Key::ArrowRight) {
                if !self.split || self.fg == 0 {
                    cmds.push(Some(Cmd::MoveToOtherGroup));
                }
            } else if i.consume_key(ca, Key::ArrowLeft) && self.split && self.fg == 1 {
                cmds.push(Some(Cmd::MoveToOtherGroup));
            }
            if i.consume_key(Modifiers::COMMAND | Modifiers::ALT, Key::S) {
                cmds.push(Some(Cmd::SaveAll));
            }
            // Exactly Alt: Shift+Alt+arrows belong to the editor; a terminal or text box keeps its keys.
            if nav_keys && take_key(i, Modifiers::ALT, Key::ArrowLeft) {
                cmds.push(Some(Cmd::NavBack));
            } else if nav_keys && take_key(i, Modifiers::ALT, Key::ArrowRight) {
                cmds.push(Some(Cmd::NavForward));
            }
            if find_keys && take_key(i, Modifiers::SHIFT, Key::F3) {
                cmds.push(Some(Cmd::FindPrev));
            } else if find_keys && take_key(i, Modifiers::NONE, Key::F3) {
                cmds.push(Some(Cmd::FindNext));
            }
            if in_editor && take_key(i, Modifiers::NONE, Key::F12) {
                cmds.push(Some(Cmd::GotoSymbol));
            }
            if i.consume_key(ctrl, Key::S) {
                cmds.push(Some(Cmd::Save));
            }
            if i.consume_key(ctrl, Key::W) {
                cmds.push(Some(Cmd::CloseEditor));
            }
            if i.consume_key(ctrl, Key::N) {
                cmds.push(Some(Cmd::NewFile));
            }
            if i.consume_key(ctrl, Key::O) {
                cmds.push(Some(Cmd::OpenFile));
            }
            if i.consume_key(ctrl, Key::B) {
                cmds.push(Some(Cmd::ToggleSide));
            }
            if i.consume_key(ctrl, Key::Backtick) {
                cmds.push(Some(Cmd::ToggleTerminal));
            }
            if i.consume_key(ctrl, Key::G) {
                cmds.push(Some(Cmd::GotoLine));
            }
            if i.consume_key(ctrl, Key::F) {
                cmds.push(Some(Cmd::Find));
            }
            if i.consume_key(ctrl, Key::H) {
                cmds.push(Some(Cmd::Replace));
            }
            if i.consume_key(ctrl, Key::Slash) {
                cmds.push(Some(Cmd::Comment));
            }
            if i.consume_key(Modifiers::ALT, Key::Z) {
                cmds.push(Some(Cmd::Wrap));
            }
            if i.consume_key(ctrl, Key::Equals) || i.consume_key(ctrl, Key::Plus) {
                cmds.push(Some(Cmd::FontUp));
            }
            if i.consume_key(ctrl, Key::Minus) {
                cmds.push(Some(Cmd::FontDown));
            }
            if i.consume_key(cs, Key::Tab) {
                cycle = -1;
            } else if i.consume_key(ctrl, Key::Tab) {
                cycle = 1;
            }
        });
        if quick_open {
            self.quick_open(ctx);
        }
        if cycle != 0 {
            self.cycle(cycle);
            // Typing goes on in the tab shown (its editor had not the keyboard after Ctrl+Tab).
            if let Some(a) = self.active {
                self.focus_editor(ctx, a);
            }
        }
        for c in cmds {
            match c {
                None => self.quick = Some(Quick { mode: QMode::Commands, q: String::new(), sel: 0, focus: true }),
                Some(c) => self.run(ctx, c, actions),
            }
        }
    }

    fn quick_open(&mut self, ctx: &egui::Context) {
        if self.root.is_none() {
            self.pick(ctx, false);
            return;
        }
        // The list of files is asked for by `quick_ui`.
        self.quick = Some(Quick { mode: QMode::Files, q: String::new(), sel: 0, focus: true });
    }

    // ------------------------------------------------------------------ UI

    pub fn ui(&mut self, ui: &mut egui::Ui, p: &Palette, actions: &mut Vec<Action>) {
        let ctx = ui.ctx().clone();
        self.poll(&ctx);
        self.shortcuts(&ctx, actions);
        self.timers(&ctx);
        if !self.late.is_empty() && self.active_doc().is_some_and(|d| d.is_text()) {
            for c in std::mem::take(&mut self.late) {
                self.run(&ctx, c, actions);
            }
        }
        // Dragged in from Explorer: files open as tabs; a folder alone becomes the open folder.
        let dropped: Vec<PathBuf> = if self.modal.is_some() { vec![] } else { ctx.input(|i| i.raw.dropped_files.iter().map(|f| f.path().to_path_buf()).filter(|p| !p.as_os_str().is_empty()).collect()) };
        let (folder, files) = split_dropped(dropped, |p| p.is_dir());
        if let Some(dir) = folder {
            self.open_folder(&ctx, dir);
        }
        for f in files {
            self.open_file(&ctx, &f, false, None);
        }
        if self.modal.is_none() && ctx.input(|i| !i.raw.hovered_files.is_empty()) {
            let area = ui.available_rect_before_wrap().shrink(8.0);
            let painter = ctx.layer_painter(egui::LayerId::new(egui::Order::Foreground, egui::Id::NULL.with("code-drop")));
            painter.rect(area, 10.0, crate::kit::mix(p.bg, p.accent, 0.08).gamma_multiply(0.94), egui::Stroke::new(2.0, p.accent), egui::StrokeKind::Inside);
            painter.text(area.center(), egui::Align2::CENTER_CENTER, crate::i18n::t("Thả file để mở tab, thả thư mục để mở thư mục đó"), egui::FontId::new(15.0, crate::theme::semibold()), p.fg);
        }

        if !self.zen {
            egui::Panel::bottom("code-status").exact_size(ui.spacing().interact_size.y + 6.0).frame(egui::Frame::new().fill(p.panel).inner_margin(egui::Margin::symmetric(10, 0))).show(ui, |ui| self.status_ui(ui, p, &ctx, actions));
        }
        // Beside the start page in a narrow pane (split view) an empty sidebar only takes its room.
        self.narrow = ui.available_width() < NARROW;
        // Zen mode shows no sidebar: one left open hid the find bar and took the first Esc.
        if !self.narrow || self.zen {
            self.side_over = false;
        }
        let empty = self.docs.iter().all(|d| d.popped);
        // A narrow pane with a folder and no tab: the folder takes the whole of it.
        let whole = self.narrow && self.side && !self.zen && empty && self.root.is_some();
        if self.side && !self.zen && !self.narrow {
            // The editor keeps 320 px, whatever the sidebar was dragged to in a bigger window.
            let max = (ui.available_width() - 320.0).clamp(190.0, 700.0);
            egui::Panel::left("code-side").resizable(true).default_size(300.0_f32.min(max)).size_range(190.0..=max).frame(egui::Frame::new().fill(p.panel)).show(ui, |ui| self.side_ui(ui, p, &ctx, actions));
        }
        if self.panel && !self.zen {
            let max = (ui.available_height() - 140.0).clamp(90.0, 900.0);
            egui::Panel::bottom("code-term").resizable(true).default_size(260.0_f32.min(max)).size_range(90.0..=max).frame(egui::Frame::new().fill(p.bg)).show(ui, |ui| {
                let dir = self.root.clone().unwrap_or_else(|| dirs::home_dir().unwrap_or_default());
                let term = self.term.get_or_insert_with(|| Terminal::embedded(dir));
                ui.horizontal(|ui| {
                    ui.add_space(10.0);
                    ui.label(RichText::new(crate::i18n::t("TERMINAL")).size(11.0).family(crate::theme::semibold()).color(p.fg2));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.add_space(4.0);
                        if crate::kit::icon_btn(ui, p, "chevron-down", crate::i18n::t("Ẩn panel (Ctrl+`)")).clicked() {
                            self.panel = false;
                        }
                        if crate::kit::icon_btn(ui, p, "trash", crate::i18n::t("Dừng terminal")).clicked() {
                            term.close_active();
                            if term.is_empty() {
                                self.panel = false;
                            }
                        }
                    });
                });
                if self.panel {
                    term.ui(ui, p);
                }
            });
        }
        egui::CentralPanel::default().frame(egui::Frame::new().fill(if whole { p.panel } else { p.bg })).show(ui, |ui| {
            let pane = ui.available_rect_before_wrap();
            if whole {
                self.side_ui(ui, p, &ctx, actions);
            } else if self.zen {
                // Text in a centred column, with a way out in the corner.
                let full = ui.available_rect_before_wrap();
                let w = zen_width(full.width(), self.font);
                let col = egui::Rect::from_center_size(full.center(), egui::vec2(w, full.height()));
                ui.scope_builder(egui::UiBuilder::new().max_rect(col).layout(egui::Layout::top_down(egui::Align::Min)), |ui| self.center_ui(ui, p, &ctx, actions));
                let r = egui::Rect::from_min_size(egui::pos2(full.right() - 34.0, full.top() + 2.0), egui::vec2(30.0, 30.0));
                if ui.put(r, egui::Button::new(RichText::new("✕").size(13.0).color(p.fg3)).frame(false)).on_hover_text(crate::i18n::t("Thoát Zen mode (Esc, Ctrl+Alt+Z)")).clicked() {
                    self.zen = false;
                }
            } else {
                self.center_ui(ui, p, &ctx, actions);
                if self.narrow && self.side_over && !empty {
                    self.side_over_ui(p, &ctx, actions, pane);
                }
            }
        });
        // Go Back: where the caret of the main editor is now (a jump records where it was).
        if let Some((id, line, at)) = self.active_doc().filter(|d| d.is_text() && !d.popped).and_then(|d| d.last_cursor.map(|c| (d.id, d.pos.0, c.0))) {
            self.nav.observe(id, line, at);
        }

        self.quick_ui(&ctx, p, actions);
        // A popped-out document asks in its own window (`pop_ui`).
        if !matches!(self.modal, Some(Modal::Conflict { id }) if self.docs.iter().any(|d| d.id == id && d.popped)) {
            self.modal_ui(&ctx, p);
        }
        self.toast_ui(&ctx, p);
    }

    /// The sidebar over the editor of a narrow pane. A click beside it, Esc or Ctrl+B closes it,
    /// and so does opening something from it.
    fn side_over_ui(&mut self, p: &Palette, ctx: &egui::Context, actions: &mut Vec<Action>, pane: egui::Rect) {
        let side = egui::Rect::from_min_size(pane.min, egui::vec2((pane.width() - 48.0).clamp(150.0, 300.0), pane.height()));
        let rest = egui::Rect::from_min_max(egui::pos2(side.right(), pane.top()), pane.max);
        // Under the menus and dialogs (Foreground).
        egui::Area::new(egui::Id::NULL.with("code-side-over")).order(egui::Order::Middle).fixed_pos(pane.min).constrain(false).fade_in(false).show(ctx, |ui| {
            ui.set_clip_rect(pane);
            ui.allocate_rect(pane, egui::Sense::hover());
            ui.painter().rect_filled(rest, 0.0, Color32::from_black_alpha(if p.dark { 120 } else { 60 }));
            if ui.interact(rest, ui.make_persistent_id("code-side-rest"), egui::Sense::click()).clicked() {
                self.side_over = false;
            }
            ui.painter().rect_filled(side, 0.0, p.panel);
            ui.painter().vline(side.right() - 0.5, side.y_range(), egui::Stroke::new(1.0, p.border));
            ui.scope_builder(egui::UiBuilder::new().max_rect(side).layout(egui::Layout::top_down(egui::Align::Min)), |ui| {
                ui.set_clip_rect(side);
                self.side_ui(ui, p, ctx, actions);
            });
        });
    }

    /// The tool's toast, in the bottom right corner of the window `ctx` is drawing.
    fn toast_ui(&mut self, ctx: &egui::Context, p: &Palette) {
        if let Some((msg, ok, at)) = &self.toast {
            let age = at.elapsed().as_secs_f32();
            if age > 4.0 {
                self.toast = None;
            } else {
                let alpha = ((4.0 - age) * 3.0).clamp(0.0, 1.0);
                let r = ctx.content_rect();
                egui::Area::new(egui::Id::NULL.with("code-toast")).order(egui::Order::Tooltip).fixed_pos(egui::pos2(r.right() - 24.0, r.bottom() - 46.0)).pivot(egui::Align2::RIGHT_BOTTOM).show(ctx, |ui| {
                    ui.multiply_opacity(alpha);
                    egui::Frame::new().fill(p.bg2).stroke(egui::Stroke::new(1.0, if *ok { p.border } else { crate::kit::RED })).corner_radius(8).inner_margin(egui::Margin::symmetric(14, 8)).shadow(ui.visuals().popup_shadow).show(ui, |ui| {
                        ui.label(RichText::new(msg.as_str()).color(if *ok { p.fg } else { crate::kit::bad_text(p) }));
                    });
                });
                ctx.request_repaint_after(Duration::from_millis(100));
            }
        }
    }

    fn timers(&mut self, ctx: &egui::Context) {
        self.autosave_tick(ctx);
        // On focus change: save when the window loses focus; re-read changed files when it gets it back.
        let focused = ctx.input(|i| i.viewport().focused.unwrap_or(true));
        if focused != self.window_focused {
            self.window_focused = focused;
            if !focused {
                if self.auto_save == AutoSave::OnFocusChange {
                    self.save_all(ctx, true);
                }
                self.persist();
            } else {
                self.refresh_tree();
                self.check_disk(ctx, false);
                self.refresh_branch(ctx);
                // A pull or checkout may have moved HEAD.
                self.diff_stale = true;
                self.refresh_scm(ctx);
                self.load_heads(ctx);
            }
        }
        if self.last_poll.elapsed() > Duration::from_secs(3) {
            self.last_poll = Instant::now();
            self.check_disk(ctx, false);
        }
    }

    /// Auto save after a pause in typing, and the session (unsaved drafts) shortly after an
    /// edit. Also run by `popups`, for popped-out documents while the tool itself is hidden.
    fn autosave_tick(&mut self, ctx: &egui::Context) {
        if self.auto_save == AutoSave::AfterDelay {
            // An untitled tab cannot be auto saved and an undo back to the saved text leaves nothing
            // to save: their timers would keep the window repainting four times a second for ever.
            for d in self.docs.iter_mut().filter(|d| d.edited.is_some() && !autosave_pending(d.dirty, d.path.is_some())) {
                d.edited = None;
            }
            let due: Vec<u64> = self.docs.iter().filter(|d| d.dirty && d.path.is_some() && !d.saving && d.edited.is_some_and(|t| t.elapsed() >= AUTO_SAVE_DELAY)).map(|d| d.id).collect();
            for id in due {
                if let Some(d) = self.doc_mut(id) {
                    d.edited = None;
                }
                self.save_ex(ctx, id, true);
            }
            // Wake once when the next timer is due, not on a fixed poll.
            if let Some(left) = self.docs.iter().filter_map(|d| d.edited).map(|t| autosave_wait(t.elapsed())).min() {
                ctx.request_repaint_after(left);
            }
        }
        if let Some(t) = self.persist_at {
            if t.elapsed() > Duration::from_millis(800) {
                self.persist_at = None;
                self.persist();
            } else {
                ctx.request_repaint_after(Duration::from_millis(300));
            }
        }
    }

    // ---------------------------------------------------------------- sidebar

    fn side_ui(&mut self, ui: &mut egui::Ui, p: &Palette, ctx: &egui::Context, actions: &mut Vec<Action>) {
        egui::Frame::new().inner_margin(egui::Margin { left: 8, right: 8, top: 8, bottom: 4 }).show(ui, |ui| {
            let scm = if self.scm_items.is_empty() { crate::i18n::t("Thay đổi").to_string() } else { crate::i18n::tf(format!("Thay đổi ({})", self.scm_items.len())) };
            let mut pane = self.pane;
            if crate::kit::seg_fill(ui, p, &mut pane, &[(Pane::Explorer, crate::i18n::t("Cây thư mục")), (Pane::Search, crate::i18n::t("Tìm kiếm")), (Pane::Scm, &scm), (Pane::Outline, crate::i18n::t("Dàn ý"))]) {
                self.show_pane(ctx, pane);
            }
        });
        ui.painter().hline(ui.max_rect().x_range(), ui.cursor().top(), egui::Stroke::new(1.0, p.border));
        ui.add_space(4.0);
        match self.pane {
            Pane::Explorer => self.explorer_ui(ui, p, ctx, actions),
            Pane::Search => self.search_ui(ui, p, ctx),
            Pane::Scm => self.scm_ui(ui, p, ctx, actions),
            Pane::Outline => self.outline_ui(ui, p),
        }
    }

    /// The symbols of the active editor as a tree; the one around the caret is highlighted.
    fn outline_ui(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let doc = self.active_doc().filter(|d| d.is_text()).map(|d| (d.id, d.lang, d.pos.0, d.text.len()));
        let Some((id, lang, line, len)) = doc else {
            side_empty(ui, p, "brackets", crate::i18n::t("Chưa có editor nào"), crate::i18n::t("Mở một file văn bản để xem các symbol của nó."), |_| {});
            return;
        };
        if len > 1 << 20 || (lang != Lang::Markdown && sym_rules(lang).is_none()) {
            let msg = if len > 1 << 20 { crate::i18n::t("File quá lớn để lập outline (trên 1 MB).") } else { crate::i18n::t("Ngôn ngữ này chưa có outline (Rust, JS/TS, Python, Go, C#, Java, Markdown).") };
            side_empty(ui, p, "brackets", crate::i18n::t("Không có outline"), msg, |_| {});
            return;
        }
        // Same cache as the breadcrumbs.
        if let Some(d) = self.active_doc() {
            let key = sym_key(d);
            if !self.crumb_syms.iter().any(|c| c.0 == id && c.1 == key) {
                let syms = symbols(&d.text, d.lang);
                self.crumb_syms.retain(|c| c.0 != id);
                self.crumb_syms.push((id, key, syms));
                if self.crumb_syms.len() > 3 {
                    self.crumb_syms.remove(0);
                }
            }
        }
        let syms: Vec<Sym> = self.crumb_syms.iter().find(|c| c.0 == id).map(|c| c.2.clone()).unwrap_or_default();
        egui::Frame::new().inner_margin(egui::Margin::symmetric(10, 4)).show(ui, |ui| {
            ui.horizontal(|ui| {
                let w = ui.available_width();
                ui.add_sized(egui::vec2(w, 30.0), egui::TextEdit::singleline(&mut self.outline_q).align(egui::Align2::LEFT_CENTER).hint_text(crate::i18n::t("Lọc symbol…")));
            });
        });
        if syms.is_empty() {
            side_empty(ui, p, "brackets", crate::i18n::t("Không tìm thấy symbol"), crate::i18n::t("File này chưa có hàm, kiểu hay tiêu đề nào."), |_| {});
            return;
        }
        let cur = sym_trail(&syms, line).last().map(|s| s.line);
        let q = self.outline_q.trim().to_string();
        let shown = outline_filter(&syms, &q);
        let mut jump: Option<usize> = None;
        egui::ScrollArea::vertical().id_salt("code-outline").auto_shrink(false).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            if shown.is_empty() {
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    ui.add_space(14.0);
                    ui.label(RichText::new(crate::i18n::tf(format!("Không có symbol nào khớp “{q}”"))).size(12.0).color(p.fg3));
                });
            }
            for &i in &shown {
                let s = &syms[i];
                let (rect, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), ROW_H), egui::Sense::click());
                if !ui.is_rect_visible(rect) {
                    continue;
                }
                let is_cur = cur == Some(s.line);
                if is_cur {
                    ui.painter().rect_filled(rect, 0.0, p.accent.gamma_multiply(0.16));
                } else if resp.hovered() {
                    ui.painter().rect_filled(rect, 0.0, p.bg3.gamma_multiply(0.7));
                }
                let indent = if q.is_empty() { s.depth.min(8) as f32 * 12.0 } else { 0.0 };
                let cy = rect.center().y;
                let (badge, color) = s.kind.badge();
                let bx = rect.left() + 18.0 + indent;
                ui.painter().text(egui::pos2(bx, cy), egui::Align2::CENTER_CENTER, badge, egui::FontId::monospace(11.5), color);
                let ln = s.line.to_string();
                let lw = ui.painter().text(egui::pos2(rect.right() - 10.0, cy), egui::Align2::RIGHT_CENTER, &ln, egui::FontId::monospace(11.0), p.fg3).width();
                let room = (rect.right() - 10.0 - lw - 8.0 - (bx + 12.0)).max(10.0);
                let name = crate::kit::elide(ui, &s.name, room, 13.0);
                ui.painter().text(egui::pos2(bx + 12.0, cy), egui::Align2::LEFT_CENTER, name, egui::FontId::proportional(13.0), if is_cur { p.fg } else { p.fg2 });
                if resp.on_hover_text(format!("{} {} · {}", s.kind.label(), s.name, crate::i18n::tf(format!("dòng {line}", line = s.line)))).clicked() {
                    jump = Some(s.line);
                }
            }
        });
        if let Some(l) = jump {
            self.side_over = false;
            if let Some(d) = self.doc_mut(id) {
                let lt = d.text.split('\n').nth(l.saturating_sub(1)).unwrap_or("");
                let col = lt.chars().take_while(|c| c.is_whitespace()).count() + 1;
                let a = char_at_line(&d.text, l, col);
                d.reveal = Some((a, a, true));
                d.extra.clear();
            }
        }
    }

    fn icon_btn(ui: &mut egui::Ui, icon: &str, tip: &str) -> bool {
        // The glyphs callers pass map to the shared line icons.
        let name = match icon {
            "📂" => "folder",
            "⊟" => "collapse",
            "⟳" => "refresh",
            "🗀" => "new-folder",
            "🗋" => "new-file",
            "⑂" => "git",
            other => other,
        };
        let p = crate::theme::current(ui.ctx());
        crate::kit::icon_btn(ui, &p, name, tip).clicked()
    }

    fn explorer_ui(&mut self, ui: &mut egui::Ui, p: &Palette, ctx: &egui::Context, actions: &mut Vec<Action>) {
        let Some(root) = self.root.clone() else {
            side_empty(ui, p, "folder", crate::i18n::t("Chưa mở thư mục"), "", |ui| {
                if ui.add(crate::kit::primary(crate::i18n::t("Mở thư mục"), p)).clicked() {
                    self.pick(ctx, true);
                }
                if !self.recent.is_empty() {
                    ui.add_space(16.0);
                    ui.label(RichText::new(crate::i18n::t("Gần đây")).size(11.5).color(p.fg3));
                    for r in self.recent.clone().iter().take(8) {
                        if ui.link(file_name(r)).on_hover_text(r.display().to_string()).clicked() {
                            self.open_folder(ctx, r.clone());
                        }
                    }
                }
            });
            return;
        };
        let mut create: Option<(PathBuf, bool)> = None;
        ui.horizontal(|ui| {
            ui.add_space(8.0);
            // Cut before the five buttons on its right (they would be pushed out of a narrow sidebar).
            let name = crate::kit::elide(ui, &file_name(&root).to_uppercase(), ui.available_width() - 184.0, 12.0);
            ui.label(RichText::new(name).size(11.5).family(crate::theme::semibold()).color(p.fg2)).on_hover_text(root.display().to_string());
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.add_space(4.0);
                if Self::icon_btn(ui, "📂", crate::i18n::t("Mở thư mục…")) {
                    self.pick(ctx, true);
                }
                if Self::icon_btn(ui, "⊟", crate::i18n::t("Thu gọn tất cả")) {
                    self.expanded.clear();
                    self.persist();
                }
                if Self::icon_btn(ui, "⟳", crate::i18n::t("Làm mới")) {
                    self.refresh_tree();
                }
                let target = self.selected_dir();
                if Self::icon_btn(ui, "🗀", crate::i18n::t("Thư mục mới…")) {
                    create = Some((target.clone(), true));
                }
                if Self::icon_btn(ui, "🗋", crate::i18n::t("File mới…")) {
                    create = Some((target, false));
                }
            });
        });
        if let Some((dir, is_dir)) = create {
            self.modal = Some(Modal::Create { dir, is_dir, name: String::new() });
        }
        // Flatten the visible tree.
        let mut rows: Vec<(Arc<Entry>, usize)> = vec![];
        // Depth-first, keeping order: walk recursively.
        fn walk(c: &mut Code, dir: &Path, depth: usize, rows: &mut Vec<(Arc<Entry>, usize)>) {
            for e in c.list(dir).iter() {
                rows.push((e.clone(), depth));
                if e.dir && rows.len() < 20000 && c.expanded.contains(&e.path) {
                    walk(c, &e.path, depth + 1, rows);
                }
            }
        }
        walk(self, &root, 0, &mut rows);
        let dirty: Vec<PathBuf> = self.docs.iter().filter(|d| d.dirty).filter_map(|d| d.path.clone()).collect();
        let active_path = self.active_doc().and_then(|d| d.path.clone());
        let row_h = ROW_H;
        // The arrow keys walk the tree while it has the keyboard: until a click elsewhere, or
        // until something else takes the focus.
        if self.tree_keys && (ctx.memory(|m| m.focused().is_some()) || ctx.input(|i| i.pointer.any_pressed() && i.pointer.interact_pos().is_some_and(|q| !ui.max_rect().contains(q)))) {
            self.tree_keys = false;
        }
        if self.tree_keys && self.modal.is_none() && self.quick.is_none() {
            let key = ctx.input_mut(|i| TREE_KEYS.into_iter().find(|k| take_key(i, Modifiers::NONE, *k)));
            let cur = self.sel.as_ref().and_then(|s| rows.iter().position(|(e, _)| e.path == *s));
            let shape = |i: usize| rows.get(i).map(|(e, d)| (*d, e.dir, e.dir && self.expanded.contains(&e.path)));
            match key.map(|k| tree_step(rows.len(), shape, cur, k)) {
                Some(TreeMove::Select(i)) => {
                    self.sel = Some(rows[i].0.path.clone());
                    self.tree_show = true;
                }
                Some(TreeMove::Toggle(i)) => {
                    let path = rows[i].0.path.clone();
                    if !self.expanded.remove(&path) {
                        self.expanded.insert(path);
                    }
                    self.persist();
                    // The rows below are of the tree as it was.
                    ctx.request_repaint();
                }
                Some(TreeMove::Open(i)) => {
                    let path = rows[i].0.path.clone();
                    self.tree_keys = false;
                    self.open_file(ctx, &path, false, None);
                }
                Some(TreeMove::None) | None => {}
            }
        }
        let mut tree = egui::ScrollArea::vertical().id_salt("code-tree").auto_shrink(false);
        if self.tree_view.1 <= 0.0 {
            // Its height is known after the first frame.
            if self.tree_show {
                ctx.request_repaint();
            }
        } else if std::mem::take(&mut self.tree_show) {
            if let Some(i) = self.sel.as_ref().and_then(|s| rows.iter().position(|(e, _)| same_path(&e.path, s))) {
                let (off, h) = self.tree_view;
                let y = i as f32 * row_h;
                if y < off || y + row_h > off + h {
                    tree = tree.vertical_scroll_offset((y - (h - row_h).max(0.0) / 2.0).max(0.0));
                }
            }
        }
        let mut clicked: Option<(Arc<Entry>, bool)> = None;
        let mut menu: Option<(Arc<Entry>, &'static str)> = None;
        // The empty space under the rows: a click clears the selection (new files go to the root),
        // a right click has the root's menu. Before the rows: egui gives a click to the widget
        // added last, and this one, added after them, took every click in the tree.
        let rest = ui.interact(ui.available_rect_before_wrap(), ui.make_persistent_id("tree-bg"), egui::Sense::click());
        if rest.clicked() {
            self.sel = None;
            self.tree_keys = false;
        }
        rest.context_menu(|ui| {
            for (label, what) in [(crate::i18n::t("File mới…"), "new-file"), (crate::i18n::t("Thư mục mới…"), "new-folder")] {
                if ui.button(label).clicked() {
                    menu = Some((Arc::new(Entry { name: file_name(&root), path: root.clone(), dir: true }), what));
                    ui.close();
                }
            }
        });
        if let Some(why) = self.dir_errs.get(&root).cloned() {
            side_empty(ui, p, "folder", crate::i18n::t("Không đọc được thư mục"), &crate::i18n::tf(why), |ui| {
                if crate::kit::btn(ui, p, "refresh", crate::i18n::t("Thử lại")).clicked() {
                    self.refresh_tree();
                }
            });
        } else if rows.is_empty() {
            side_empty(ui, p, "folder", crate::i18n::t("Thư mục trống"), "", |ui| {
                if crate::kit::btn(ui, p, "new-file", crate::i18n::t("File mới…")).clicked() {
                    self.modal = Some(Modal::Create { dir: root.clone(), is_dir: false, name: String::new() });
                }
            });
        }
        // No gaps: they broke the indent guides into dashes.
        let gap = std::mem::replace(&mut ui.spacing_mut().item_spacing.y, 0.0);
        let out = tree.show_rows(ui, row_h, rows.len(), |ui, range| {
            for (e, depth) in &rows[range] {
                let (rect, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), row_h), egui::Sense::click());
                let selected = self.sel.as_deref() == Some(e.path.as_path());
                let is_active = active_path.as_deref() == Some(e.path.as_path());
                if selected {
                    ui.painter().rect_filled(rect, 0.0, p.sel.gamma_multiply(if p.dark { 0.8 } else { 1.0 }));
                    if self.tree_keys {
                        ui.painter().rect_stroke(rect, 0.0, egui::Stroke::new(1.0, p.accent), egui::StrokeKind::Inside);
                    }
                } else if resp.hovered() {
                    ui.painter().rect_filled(rect, 0.0, p.bg3.gamma_multiply(0.7));
                } else if is_active {
                    ui.painter().rect_filled(rect, 0.0, p.bg3.gamma_multiply(0.45));
                }
                let x0 = rect.left() + 10.0 + *depth as f32 * 14.0;
                // Indent guides.
                for d in 0..*depth {
                    let x = rect.left() + 16.0 + d as f32 * 14.0;
                    ui.painter().vline(x, rect.y_range(), egui::Stroke::new(1.0, p.border.gamma_multiply(0.6)));
                }
                let cy = rect.center().y;
                let painter = ui.painter();
                if e.dir {
                    let open = self.expanded.contains(&e.path);
                    // Line icons like the files': chevron and folder, centered on the row.
                    crate::icons::paint(ui, egui::Rect::from_center_size(egui::pos2(x0 + 4.0, cy), egui::vec2(12.0, 12.0)), if open { "chevron-down" } else { "chevron-right" }, 12.0, p.fg3);
                    crate::icons::paint(ui, egui::Rect::from_center_size(egui::pos2(x0 + 18.0, cy), egui::vec2(14.0, 14.0)), "folder", 14.0, if p.dark { Color32::from_rgb(0xdc, 0xb6, 0x4f) } else { Color32::from_rgb(0xc0, 0x8a, 0x10) });
                } else {
                    file_icon(ui, egui::pos2(x0 + 18.0, cy), &e.name, None);
                }
                let is_dirty = dirty.iter().any(|d| same_path(d, &e.path));
                // Git's status like VS Code: the name coloured, the letter on the right.
                let mark = if self.git_marks.is_empty() { None } else { self.git_marks.get(&mark_key(&e.path)).copied() };
                let color = if is_dirty { crate::kit::warn_text(p) } else { mark.map_or(p.fg, |m| status_color(p, m)) };
                let mark_w = if mark.is_some() { 16.0 } else { 0.0 };
                if let Some(m) = mark {
                    let c = egui::pos2(rect.right() - 12.0, cy);
                    if m == '•' {
                        painter.circle_filled(c, 2.5, status_color(p, m).gamma_multiply(0.8));
                    } else {
                        painter.text(c, egui::Align2::CENTER_CENTER, m, egui::FontId::monospace(11.5), status_color(p, m));
                    }
                }
                // Cut with an ellipsis at the panel edge (before the dirty dot); the full name on hover.
                let shown = crate::kit::elide(ui, &e.name, rect.right() - (x0 + 30.0) - mark_w - if is_dirty { 22.0 } else { 8.0 }, 13.0);
                painter.text(egui::pos2(x0 + 30.0, cy), egui::Align2::LEFT_CENTER, &shown, egui::FontId::proportional(13.0), color);
                if is_dirty {
                    painter.circle_filled(egui::pos2(rect.right() - 12.0 - mark_w, cy), 3.5, color);
                }
                let resp = if shown != e.name { resp.on_hover_text(e.name.as_str()) } else { resp };
                if resp.clicked() {
                    clicked = Some((e.clone(), false));
                }
                if resp.double_clicked() {
                    clicked = Some((e.clone(), true));
                }
                let e2 = e.clone();
                resp.context_menu(|ui| {
                    ui.set_min_width(200.0);
                    let mut item = |ui: &mut egui::Ui, label: &str, what: &'static str| {
                        if ui.button(label).clicked() {
                            menu = Some((e2.clone(), what));
                            ui.close();
                        }
                    };
                    item(ui, crate::i18n::t("File mới…"), "new-file");
                    item(ui, crate::i18n::t("Thư mục mới…"), "new-folder");
                    ui.separator();
                    if !e2.dir {
                        item(ui, crate::i18n::t("Mở"), "open");
                    }
                    if e2.name.to_lowercase().ends_with(".mmd") {
                        item(ui, crate::i18n::t("Mở trong Mermaid"), "mermaid");
                    }
                    item(ui, crate::i18n::t("Mở Terminal tại đây"), "terminal");
                    if e2.dir {
                        item(ui, crate::i18n::t("Mở trong Git"), "git");
                    } else {
                        item(ui, crate::i18n::t("Lịch sử file"), "history");
                        item(ui, crate::i18n::t("Blame (ai sửa từng dòng)"), "blame");
                    }
                    item(ui, crate::i18n::t("Hiện trong Arke"), "arke");
                    ui.separator();
                    item(ui, crate::i18n::t("Sao chép đường dẫn"), "copy");
                    item(ui, crate::i18n::t("Sao chép đường dẫn tương đối"), "copy-rel");
                    ui.separator();
                    item(ui, crate::i18n::t("Đổi tên…      F2"), "rename");
                    item(ui, crate::i18n::t("Xoá       Del"), "delete");
                });
            }
        });
        ui.spacing_mut().item_spacing.y = gap;
        self.tree_view = (out.state.clamped_offset().y, out.inner_rect.height());
        if let Some((e, dbl)) = clicked {
            self.sel = Some(e.path.clone());
            self.tree_keys = !dbl;
            if e.dir {
                if !dbl {
                    if !self.expanded.remove(&e.path) {
                        self.expanded.insert(e.path.clone());
                    }
                    self.persist();
                }
            } else {
                self.open_file(ctx, &e.path, !dbl, None);
            }
        }
        if let Some((e, what)) = menu {
            self.sel = Some(e.path.clone());
            let dir = if e.dir { e.path.clone() } else { e.path.parent().map(Path::to_path_buf).unwrap_or_default() };
            match what {
                "new-file" => self.modal = Some(Modal::Create { dir, is_dir: false, name: String::new() }),
                "new-folder" => self.modal = Some(Modal::Create { dir, is_dir: true, name: String::new() }),
                "open" => self.open_file(ctx, &e.path, false, None),
                "terminal" => {
                    self.panel = true;
                    self.term.get_or_insert_with(|| Terminal::embedded(dir.clone())).open_in(ctx, &dir);
                }
                "git" => actions.push(Action::OpenInGit(e.path.clone())),
                "history" => actions.push(Action::GitFile(e.path.clone(), false)),
                "blame" => actions.push(Action::GitFile(e.path.clone(), true)),
                "arke" => actions.push(Action::OpenInArke(e.path.clone())),
                "mermaid" => actions.push(Action::OpenInMermaid(e.path.clone())),
                "copy" => ctx.copy_text(e.path.display().to_string()),
                "copy-rel" => ctx.copy_text(self.rel(&e.path)),
                "rename" => self.modal = Some(Modal::Rename { name: e.name.clone(), path: e.path.clone() }),
                "delete" => self.modal = Some(Modal::Delete { path: e.path.clone(), dir: e.dir }),
                _ => {}
            }
        }
        // F2 / Delete on the selected entry while nothing has keyboard focus.
        if (self.tree_keys || ui.ui_contains_pointer()) && self.modal.is_none() && self.quick.is_none() && ctx.memory(|m| m.focused().is_none()) {
            if let Some(sel) = self.sel.clone().filter(|s| *s != root) {
                if ctx.input(|i| i.key_pressed(Key::F2)) {
                    self.modal = Some(Modal::Rename { name: file_name(&sel), path: sel });
                } else if ctx.input(|i| i.key_pressed(Key::Delete)) {
                    let dir = sel.is_dir();
                    self.modal = Some(Modal::Delete { path: sel, dir });
                }
            }
        }
    }

    fn selected_dir(&self) -> PathBuf {
        let root = self.root.clone().unwrap_or_default();
        match &self.sel {
            Some(s) if s.is_dir() => s.clone(),
            Some(s) => s.parent().map(Path::to_path_buf).unwrap_or(root),
            None => root,
        }
    }

    fn search_ui(&mut self, ui: &mut egui::Ui, p: &Palette, ctx: &egui::Context) {
        let mut go = false;
        let mut replace = false;
        let mut clear = false;
        let mut refilter = false;
        egui::Frame::new().inner_margin(egui::Margin::symmetric(10, 4)).show(ui, |ui| {
            ui.set_max_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                // Exactly what the three toggles leave: when the row was wider than the panel, the
                // panel grew every frame up to its maximum and covered the editor.
                let w = (ui.available_width() - 3.0 * (OPT_W + 2.0)).max(60.0);
                let r = ui.add(egui::TextEdit::singleline(&mut self.sq).align(egui::Align2::LEFT_CENTER).hint_text(crate::i18n::t("Tìm kiếm (Enter)")).desired_width(w));
                if std::mem::take(&mut self.s_focus) {
                    r.request_focus();
                    // Selected: typing replaces the old query.
                    set_sel(ctx, r.id, 0, self.sq.chars().count());
                }
                if r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                    go = true;
                }
                ui.spacing_mut().item_spacing.x = 2.0;
                for (on, label, tip) in [(&mut self.s_case, "Aa", crate::i18n::t("Phân biệt hoa/thường")), (&mut self.s_word, "ab", crate::i18n::t("Nguyên từ")), (&mut self.s_re, ".*", crate::i18n::t("Dùng biểu thức chính quy"))] {
                    if opt_btn(ui, p, label, tip, *on, true).clicked() {
                        *on = !*on;
                        go = true;
                    }
                }
            });
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                let all = crate::i18n::t("Thay tất cả");
                let all_w = ui.fonts_mut(|f| f.layout_no_wrap(all.to_string(), egui::FontId::proportional(13.0), p.fg).size().x) + 2.0 * ui.spacing().button_padding.x + 2.0;
                // At least as wide as the three toggles above, so the two boxes end on one line.
                let all_w = all_w.ceil().max(3.0 * (OPT_W + 2.0) - 4.0);
                let w = (ui.available_width() - all_w - 4.0).max(60.0);
                let r = ui.add(egui::TextEdit::singleline(&mut self.srep).align(egui::Align2::LEFT_CENTER).hint_text(crate::i18n::t("Thay thế")).desired_width(w));
                if r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter) && i.modifiers.ctrl) {
                    replace = true;
                }
                if ui.add_enabled(self.s_results.iter().any(|f| f.shown), egui::Button::new(all).min_size(egui::vec2(all_w, 0.0))).on_hover_text(crate::i18n::t("Thay tất cả kết quả và lưu xuống file (Ctrl+Enter)")).on_disabled_hover_text(crate::i18n::t("Không có kết quả để thay")).clicked() {
                    replace = true;
                }
            });
            if !self.s_results.is_empty() {
                refilter = ui.add(egui::TextEdit::singleline(&mut self.s_filter).align(egui::Align2::LEFT_CENTER).hint_text(crate::i18n::t("Lọc file: *.rs, src/, !test")).desired_width(f32::INFINITY)).on_hover_text(crate::i18n::t("Chỉ hiện và thay trong các file khớp. Cách nhau bằng dấu phẩy; ! ở đầu để loại ra.")).changed();
            }
            if !self.s_info.is_empty() && self.s_results.is_empty() {
                // A message (a regex error can be long): on as many lines as it needs.
                ui.add(egui::Label::new(RichText::new(&self.s_info).size(11.5).color(p.fg2)).wrap());
            } else if !self.s_results.is_empty() {
                ui.horizontal(|ui| {
                    let shown = crate::kit::elide(ui, &self.s_info, ui.available_width() - 62.0, 11.5);
                    ui.label(RichText::new(shown).size(11.5).color(p.fg2)).on_hover_text(self.s_info.as_str());
                    {
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if crate::kit::icon_btn(ui, p, "close", crate::i18n::t("Xoá kết quả")).clicked() {
                                clear = true;
                            }
                            let all_open = self.s_results.iter().all(|f| f.open);
                            let (icon, tip) = if all_open { ("collapse", crate::i18n::t("Thu gọn tất cả")) } else { ("chevron-down", crate::i18n::t("Mở rộng tất cả")) };
                            if crate::kit::icon_btn(ui, p, icon, tip).clicked() {
                                for f in self.s_results.iter_mut() {
                                    f.open = !all_open;
                                }
                            }
                        });
                    }
                });
            }
        });
        if refilter {
            self.filter_results();
        }
        if clear {
            // Also drops an answer still on its way.
            self.s_seq += 1;
            self.s_filter.clear();
            self.s_results.clear();
            self.s_info.clear();
        }
        if go {
            self.run_search(ctx);
        }
        if replace && self.s_results.iter().any(|f| f.shown) {
            // Always from a new search: the list may be of another text, or older than the files.
            self.run_search(ctx);
            self.s_replace = true;
        }
        if self.s_results.is_empty() && self.s_info.is_empty() {
            side_empty(ui, p, "search", crate::i18n::t("Tìm trong thư mục"), crate::i18n::t("Gõ từ cần tìm rồi nhấn Enter. Aa: phân biệt hoa/thường, ab: nguyên từ, .*: regex."), |_| {});
            return;
        }
        let mut open: Option<(PathBuf, usize, usize, usize)> = None;
        let root = self.root.clone();
        egui::ScrollArea::vertical().id_salt("code-search").auto_shrink(false).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            for f in self.s_results.iter_mut().filter(|f| f.shown) {
                let (rect, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), ROW_H), egui::Sense::click());
                // Thousands of files: the closed ones, and those out of view with all their
                // matches, only take their height.
                if !ui.is_rect_visible(rect) {
                    let h = if f.open { f.hits.len() as f32 * ROW_H } else { 0.0 };
                    let below = egui::Rect::from_min_size(rect.left_bottom(), egui::vec2(rect.width(), h));
                    if !ui.is_rect_visible(below) {
                        ui.allocate_space(egui::vec2(rect.width(), h));
                        continue;
                    }
                }
                let name = file_name(&f.path);
                let dir = root.as_ref().and_then(|r| f.path.parent()?.strip_prefix(r).ok().map(|x| x.to_string_lossy().replace('\\', "/"))).unwrap_or_default();
                if resp.hovered() {
                    ui.painter().rect_filled(rect, 0.0, p.bg3.gamma_multiply(0.7));
                }
                let cy = rect.center().y;
                crate::icons::paint(ui, egui::Rect::from_center_size(egui::pos2(rect.left() + 13.0, cy), egui::vec2(12.0, 12.0)), if f.open { "chevron-down" } else { "chevron-right" }, 12.0, p.fg3);
                file_icon(ui, egui::pos2(rect.left() + 30.0, cy), &name, None);
                let badge = f.count().to_string();
                let bw = ui.painter().text(egui::pos2(rect.right() - 12.0, cy), egui::Align2::RIGHT_CENTER, badge, egui::FontId::proportional(11.0), p.fg2).width();
                let (nx, room) = (rect.left() + 44.0, rect.right() - 12.0 - bw - 10.0 - (rect.left() + 44.0));
                let (shown_name, shown_dir) = name_and_dir(ui, &name, &dir, room, 13.0, 11.5);
                let nr = ui.painter().text(egui::pos2(nx, cy), egui::Align2::LEFT_CENTER, &shown_name, egui::FontId::proportional(13.0), p.fg);
                ui.painter().text(egui::pos2(nr.right() + 6.0, cy), egui::Align2::LEFT_CENTER, &shown_dir, egui::FontId::proportional(11.5), p.fg3);
                let resp = resp.on_hover_text(f.path.display().to_string());
                if resp.clicked() {
                    f.open = !f.open;
                }
                resp.context_menu(|ui| {
                    if ui.button(crate::i18n::t("Mở file")).clicked() {
                        open = Some((f.path.clone(), f.hits.first().map(|h| h.line).unwrap_or(1), 1, 0));
                        ui.close();
                    }
                    if ui.button(crate::i18n::t("Sao chép đường dẫn")).clicked() {
                        ui.ctx().copy_text(f.path.display().to_string());
                        ui.close();
                    }
                    if ui.button(crate::i18n::t("Sao chép đường dẫn tương đối")).clicked() {
                        let rel = root.as_ref().and_then(|r| f.path.strip_prefix(r).ok()).map(|x| x.to_string_lossy().replace('\\', "/")).unwrap_or_else(|| f.path.display().to_string());
                        ui.ctx().copy_text(rel);
                        ui.close();
                    }
                });
                if !f.open {
                    continue;
                }
                for h in &f.hits {
                    let (rect, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), ROW_H), egui::Sense::click());
                    // Thousands of matches: only those in view are laid out.
                    if !ui.is_rect_visible(rect) {
                        continue;
                    }
                    if resp.hovered() {
                        ui.painter().rect_filled(rect, 0.0, p.bg3.gamma_multiply(0.7));
                    }
                    let chars: Vec<char> = h.text.chars().collect();
                    let s = h.col.saturating_sub(1).min(chars.len());
                    let mut pre: String = chars[s.saturating_sub(30)..s].iter().collect::<String>().trim_start().to_string();
                    if chars.iter().take(s.saturating_sub(30)).any(|c| !c.is_whitespace()) {
                        pre.insert(0, '…');
                    }
                    let font = egui::FontId::proportional(12.5);
                    let mut job = egui::text::LayoutJob::default();
                    job.append(&pre, 0.0, egui::TextFormat { font_id: font.clone(), color: p.fg2, ..Default::default() });
                    let end = (s + 200).min(chars.len());
                    let mut at = s;
                    for &(a, b) in h.marks.iter().filter(|m| m.0 >= s && m.0 < end) {
                        let (a, b) = (a.max(at), b.min(end));
                        job.append(&chars[at..a].iter().collect::<String>(), 0.0, egui::TextFormat { font_id: font.clone(), color: p.fg2, ..Default::default() });
                        job.append(&chars[a..b.max(a)].iter().collect::<String>(), 0.0, egui::TextFormat { font_id: font.clone(), color: p.fg, background: Color32::from_rgba_unmultiplied(0xea, 0x5c, 0x00, if p.dark { 90 } else { 70 }), ..Default::default() });
                        at = b.max(a);
                    }
                    job.append(&chars[at..end].iter().collect::<String>(), 0.0, egui::TextFormat { font_id: font, color: p.fg2, ..Default::default() });
                    // One row, with an ellipsis at the panel's edge.
                    job.wrap = egui::text::TextWrapping::truncate_at_width(rect.width() - 34.0 - 8.0);
                    let g = ui.painter().layout_job(job);
                    let clip = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
                    clip.galley(egui::pos2(rect.left() + 34.0, rect.center().y - g.size().y / 2.0), g, p.fg);
                    let resp = resp.on_hover_text(format!("{}: {}", h.line, h.text.trim()));
                    if resp.clicked() {
                        open = Some((f.path.clone(), h.line, h.col, h.len));
                    }
                    resp.context_menu(|ui| {
                        if ui.button(crate::i18n::t("Sao chép dòng")).clicked() {
                            ui.ctx().copy_text(h.text.trim().to_string());
                            ui.close();
                        }
                        if ui.button(crate::i18n::t("Sao chép đường dẫn:dòng")).clicked() {
                            ui.ctx().copy_text(format!("{}:{}:{}", f.path.display(), h.line, h.col));
                            ui.close();
                        }
                    });
                }
            }
        });
        if let Some((path, l, c, n)) = open {
            self.open_file(ctx, &path, true, Some((l, c, n)));
        }
    }

    fn scm_ui(&mut self, ui: &mut egui::Ui, p: &Palette, ctx: &egui::Context, actions: &mut Vec<Action>) {
        ui.horizontal(|ui| {
            ui.add_space(8.0);
            let title = crate::i18n::t("QUẢN LÝ MÃ NGUỒN");
            let shown = crate::kit::elide(ui, title, ui.available_width() - 72.0, 12.0);
            ui.label(RichText::new(shown).size(11.5).family(crate::theme::semibold()).color(p.fg2)).on_hover_text(title);
            if !self.branch.is_empty() {
                // A long branch name is cut before the two buttons (19: its icon).
                let b = crate::kit::elide(ui, &self.branch, ui.available_width() - 72.0 - 19.0, 11.5);
                if !b.is_empty() {
                    crate::icons::show(ui, "git", 13.0, p.fg3);
                    ui.label(RichText::new(b).size(11.5).color(p.fg3)).on_hover_text(self.branch.as_str());
                }
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.add_space(4.0);
                if Self::icon_btn(ui, "⑂", crate::i18n::t("Mở trong Git")) {
                    if let Some(r) = &self.root {
                        actions.push(Action::OpenInGit(r.clone()));
                    }
                }
                if Self::icon_btn(ui, "⟳", crate::i18n::t("Làm mới")) {
                    self.refresh_scm(ctx);
                }
            });
        });
        if self.scm_state == "not-repo" {
            side_empty(ui, p, "git", crate::i18n::t("Thư mục không phải git repository."), "", |ui| {
                if ui.add(crate::kit::primary(crate::i18n::t("Khởi tạo repository"), p)).clicked() {
                    if let Some(r) = &self.root {
                        let p = backend::post(ctx, "/git/exec", json!({ "repo": r, "args": ["init"] }));
                        self.jobs.push((Job::Init, p));
                    }
                }
            });
            return;
        }
        let mut commit = false;
        egui::Frame::new().inner_margin(egui::Margin::symmetric(10, 4)).show(ui, |ui| {
            let r = ui.add(egui::TextEdit::multiline(&mut self.scm_msg).hint_text(crate::i18n::t("Commit message (Ctrl+Enter để commit)")).desired_rows(3).desired_width(f32::INFINITY));
            if r.has_focus() && ui.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::Enter)) {
                commit = true;
            }
            ui.add_space(4.0);
            let staged = self.scm_items.iter().filter(|i| i.staged()).count();
            let conflict = self.scm_items.iter().any(|i| is_conflict(i.x, i.y));
            let label = if self.committing {
                crate::i18n::t("Đang commit…").to_string()
            } else if staged > 0 {
                crate::i18n::tf(format!("✓ Commit {staged} file đã stage"))
            } else {
                crate::i18n::t("✓ Commit tất cả").to_string()
            };
            let tip = if staged > 0 {
                crate::i18n::t("Lưu các tab đang sửa rồi chỉ commit phần đã stage, đúng như lúc stage: sửa sau đó không vào commit (Ctrl+Enter trong ô message)")
            } else {
                crate::i18n::t("Lưu các tab đang sửa, git add -A rồi commit (Ctrl+Enter trong ô message)")
            };
            let can = !self.scm_items.is_empty() && !self.committing && !conflict;
            let why = if self.committing {
                label.as_str()
            } else if conflict {
                crate::i18n::t("Còn file xung đột: giải quyết và stage chúng trong Git trước")
            } else {
                crate::i18n::t("Không có thay đổi để commit")
            };
            if ui.add_enabled(can, |ui: &mut egui::Ui| crate::kit::primary_btn(ui, p, "", &label)).on_hover_text(tip).on_disabled_hover_text(why).clicked() {
                commit = true;
            }
        });
        if commit {
            self.commit(ctx);
        }
        if !self.scm_state.is_empty() {
            ui.add_space(6.0);
            egui::Frame::new().inner_margin(egui::Margin::symmetric(16, 0)).show(ui, |ui| ui.vertical_centered(|ui| ui.label(RichText::new(&self.scm_state).color(p.fg2))));
        }
        let mut open_diff = None;
        let mut open_file = None;
        let mut discard: Option<Modal> = None;
        let mut stage: Option<(usize, bool)> = None;
        egui::ScrollArea::vertical().id_salt("code-scm").auto_shrink(false).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            for (i, it) in self.scm_items.iter().enumerate() {
                let st = it.letter();
                let color = status_color(p, st);
                let (rect, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), ROW_H), egui::Sense::click());
                if !ui.is_rect_visible(rect) {
                    continue;
                }
                let cy = rect.center().y;
                // Before the letter: a tick on what the next commit takes, a "+" under the mouse on the rest.
                let conflict = is_conflict(it.x, it.y);
                let mark = egui::Rect::from_center_size(egui::pos2(rect.right() - 36.0, cy), egui::vec2(22.0, 22.0));
                let mark_resp = (!conflict).then(|| ui.interact(mark, resp.id.with("stage"), egui::Sense::click()));
                let over = resp.hovered() || mark_resp.as_ref().is_some_and(|r| r.hovered() || r.has_focus());
                if over {
                    ui.painter().rect_filled(rect, 0.0, p.bg3.gamma_multiply(0.7));
                }
                if let Some(r) = mark_resp {
                    if r.hovered() {
                        ui.painter().rect_filled(mark, 5.0, p.bg3);
                    }
                    if it.staged() {
                        crate::icons::paint(ui, mark, "check", 13.0, if it.all_staged() { p.accent } else { p.fg3 });
                    } else if over {
                        crate::icons::paint(ui, mark, "plus", 13.0, p.fg2);
                    }
                    crate::kit::focus_ring(ui, p, &r, mark, 5.0);
                    let tip = if it.all_staged() {
                        crate::i18n::t("Đã stage: nhấn để bỏ stage")
                    } else if it.staged() {
                        crate::i18n::t("Mới stage một phần: nhấn để stage cả file")
                    } else {
                        crate::i18n::t("Stage: chỉ file đã stage vào commit tới")
                    };
                    if r.on_hover_text(tip).clicked() {
                        stage = Some((i, !it.all_staged()));
                    }
                }
                let name = file_name(Path::new(&it.rel));
                file_icon(ui, egui::pos2(rect.left() + 18.0, cy), &name, None);
                let dir = Path::new(&it.rel).parent().map(|d| d.to_string_lossy().into_owned()).unwrap_or_default();
                let (shown_name, shown_dir) = name_and_dir(ui, &name, &dir, rect.right() - 52.0 - (rect.left() + 30.0), 13.0, 11.5);
                let nr = ui.painter().text(egui::pos2(rect.left() + 30.0, cy), egui::Align2::LEFT_CENTER, &shown_name, egui::FontId::proportional(13.0), if st == 'D' { color } else { p.fg });
                ui.painter().text(egui::pos2(nr.right() + 6.0, cy), egui::Align2::LEFT_CENTER, &shown_dir, egui::FontId::proportional(11.5), p.fg3);
                ui.painter().text(egui::pos2(rect.right() - 12.0, cy), egui::Align2::RIGHT_CENTER, st.to_string(), egui::FontId::monospace(12.0), color);
                let resp = resp.on_hover_text(it.full.display().to_string());
                if resp.clicked() {
                    open_diff = Some(i);
                }
                resp.context_menu(|ui| {
                    if ui.button(crate::i18n::t("Mở file")).clicked() {
                        open_file = Some(it.full.clone());
                        ui.close();
                    }
                    if ui.button(crate::i18n::t("Mở thay đổi")).clicked() {
                        open_diff = Some(i);
                        ui.close();
                    }
                    if ui.button(crate::i18n::t("Sao chép đường dẫn")).clicked() {
                        ctx.copy_text(it.full.display().to_string());
                        ui.close();
                    }
                    if ui.button(crate::i18n::t("Sao chép đường dẫn tương đối")).clicked() {
                        ctx.copy_text(it.rel.clone());
                        ui.close();
                    }
                    ui.separator();
                    for (label, on, can) in [(crate::i18n::t("Stage"), true, !it.all_staged()), (crate::i18n::t("Bỏ stage"), false, it.staged())] {
                        let r = ui.add_enabled(can && !conflict, egui::Button::new(label));
                        let r = if conflict { r.on_disabled_hover_text(crate::i18n::t("Còn file xung đột: giải quyết và stage chúng trong Git trước")) } else { r };
                        if r.clicked() {
                            stage = Some((i, on));
                            ui.close();
                        }
                    }
                    ui.separator();
                    let kind = discard_kind(it.x, it.y);
                    let r = ui.add_enabled(kind.is_some(), egui::Button::new(crate::i18n::t("Huỷ thay đổi…")));
                    let r = if kind.is_none() { r.on_disabled_hover_text(crate::i18n::t("Đổi tên, sao chép hay xung đột merge: hãy dùng Git")) } else { r };
                    if r.clicked() {
                        if let Some(kind) = kind {
                            discard = Some(Modal::Discard { rel: it.rel.clone(), full: it.full.clone(), kind });
                        }
                        ui.close();
                    }
                });
            }
        });
        if let Some((i, on)) = stage {
            self.stage(ctx, i, on);
        }
        if let Some(m) = discard {
            self.modal = Some(m);
        }
        if let Some(i) = open_diff {
            self.open_diff(ctx, i);
        }
        if let Some(f) = open_file {
            self.open_file(ctx, &f, false, None);
        }
    }

    // ---------------------------------------------------------------- center

    fn center_ui(&mut self, ui: &mut egui::Ui, p: &Palette, ctx: &egui::Context, actions: &mut Vec<Action>) {
        if self.docs.iter().all(|d| d.popped) {
            self.split = false;
            self.fg = 0;
            self.other = None;
            self.drag_tab = None;
            self.welcome_ui(ui, p, ctx, actions);
            return;
        }
        self.normalize_groups();
        let full = ui.available_rect_before_wrap();
        let rects = if self.split {
            let mid = full.center().x.round();
            [egui::Rect::from_min_max(full.min, egui::pos2(mid, full.bottom())), egui::Rect::from_min_max(egui::pos2(mid + 1.0, full.top()), full.max)]
        } else {
            [full, egui::Rect::NOTHING]
        };
        // A click in the other group focuses it.
        if self.split && self.quick.is_none() && self.modal.is_none() && ctx.input(|i| i.pointer.any_pressed()) {
            if let Some(pt) = ctx.input(|i| i.pointer.interact_pos()) {
                let g = 1 - self.fg;
                if rects[g].contains(pt) {
                    self.focus_group(g);
                }
            }
        }
        self.group_rects = rects;
        for g in 0..if self.split { 2 } else { 1 } {
            ui.scope_builder(egui::UiBuilder::new().max_rect(rects[g]).layout(egui::Layout::top_down(egui::Align::Min)), |ui| {
                ui.set_clip_rect(rects[g].intersect(ui.clip_rect()));
                self.group_ui(ui, p, ctx, g);
            });
        }
        if self.split {
            ui.painter().vline(rects[0].right() + 0.5, full.y_range(), egui::Stroke::new(1.0, p.border));
        }
        self.tab_drop(ui, p, ctx, full);
    }

    /// Where a dragged tab goes: the other group, or a new right group when dropped on the
    /// right third of a single group.
    fn drop_target(&self, pt: egui::Pos2, full: egui::Rect) -> Option<usize> {
        let (id, from) = self.drag_tab?;
        if self.split {
            let to = (0..2).find(|g| self.group_rects[*g].contains(pt))?;
            (to != from).then_some(to)
        } else {
            let _ = id;
            (self.docs.iter().filter(|d| !d.popped).count() > 1 && full.contains(pt) && pt.x > full.right() - full.width() / 3.0).then_some(1)
        }
    }

    fn tab_drop(&mut self, ui: &mut egui::Ui, p: &Palette, ctx: &egui::Context, full: egui::Rect) {
        let Some((id, from)) = self.drag_tab else { return };
        let pt = ctx.input(|i| i.pointer.latest_pos());
        let target = pt.and_then(|pt| self.drop_target(pt, full));
        if let Some(to) = target {
            let r = if self.split { self.group_rects[to] } else { egui::Rect::from_min_max(egui::pos2(full.center().x, full.top()), full.max) };
            let painter = ui.ctx().layer_painter(egui::LayerId::new(egui::Order::Foreground, egui::Id::NULL.with("code-tab-drop")));
            painter.rect(r.shrink(2.0), 6.0, p.accent.gamma_multiply(0.12), egui::Stroke::new(1.5, p.accent.gamma_multiply(0.7)), egui::StrokeKind::Inside);
        }
        if let Some(pt) = pt {
            let name = self.docs.iter().find(|d| d.id == id).map(tab_label).unwrap_or_default();
            egui::Area::new(egui::Id::NULL.with("code-tab-ghost")).order(egui::Order::Tooltip).fixed_pos(pt + egui::vec2(12.0, 8.0)).interactable(false).show(ctx, |ui| {
                egui::Frame::new().fill(p.bg2).stroke(egui::Stroke::new(1.0, p.border)).corner_radius(6).inner_margin(egui::Margin::symmetric(10, 5)).show(ui, |ui| {
                    ui.label(RichText::new(name).size(12.5).color(p.fg));
                });
            });
        }
        if ctx.input(|i| !i.pointer.any_down()) {
            self.drag_tab = None;
            if let Some(to) = target {
                self.move_to_group(id, from, to);
            }
        }
    }

    /// The symbols of a text document (breadcrumbs, sticky scroll), made again when its text changed.
    fn update_syms(&mut self, id: u64) {
        let Some(doc) = self.docs.iter().find(|d| d.id == id) else { return };
        if !(doc.is_text() && doc.text.len() <= 1 << 20 && (doc.lang == Lang::Markdown || sym_rules(doc.lang).is_some())) {
            return;
        }
        let key = sym_key(doc);
        if !self.crumb_syms.iter().any(|c| c.0 == id && c.1 == key) {
            let syms = symbols(&doc.text, doc.lang);
            self.crumb_syms.retain(|c| c.0 != id);
            self.crumb_syms.push((id, key, syms));
            // Two groups and a few popped-out windows each keep theirs.
            if self.crumb_syms.len() > 2 + self.pops.len() {
                self.crumb_syms.remove(0);
            }
        }
    }

    fn group_ui(&mut self, ui: &mut egui::Ui, p: &Palette, ctx: &egui::Context, g: usize) {
        self.tabs_ui(ui, p, ctx, g);
        let Some(id) = (if g == self.fg { self.active } else { self.other }) else { return };
        let Some(doc) = self.docs.iter().find(|d| d.id == id) else { return };
        // Breadcrumbs (folders, the file, the symbols around the caret), and the tab's actions on the right.
        let mut crumbs: Vec<Crumb> = vec![];
        // A preview has the crumbs of the file it shows.
        let src = match doc.body {
            Body::Preview(s) => Some(s),
            _ => None,
        };
        let of = src.and_then(|s| self.docs.iter().find(|d| d.id == s)).unwrap_or(doc);
        let full_crumb = match &of.path {
            Some(path) => {
                let rel = self.rel(path);
                let parts: Vec<&str> = rel.split(['/', '\\']).filter(|s| !s.is_empty()).collect();
                if let Some(root) = self.root.as_ref().filter(|r| path.starts_with(r)) {
                    let mut dir = root.clone();
                    for part in parts.iter().take(parts.len().saturating_sub(1)) {
                        dir.push(part);
                        crumbs.push(Crumb::Dir(dir.clone(), part.to_string()));
                    }
                } else if let Some(dir) = path.parent() {
                    crumbs.push(Crumb::Dir(dir.to_path_buf(), dir.display().to_string()));
                }
                crumbs.push(Crumb::File(doc.name.clone()));
                parts.join("  ›  ")
            }
            None => {
                crumbs.push(Crumb::File(doc.name.clone()));
                doc.name.clone()
            }
        };
        let doc_is_text = doc.is_text();
        let has_src = src.is_some() && of.id != doc.id;
        let file_tip = if doc_is_text {
            crate::i18n::t("Đi tới symbol… (Ctrl+Shift+O)").to_string()
        } else if has_src {
            crate::i18n::t("Về file nguồn (Ctrl+Shift+V)").to_string()
        } else {
            full_crumb.clone()
        };
        let line = doc.pos.0;
        self.update_syms(id);
        let Some(doc) = self.docs.iter().find(|d| d.id == id) else { return };
        if let Some((_, _, syms)) = self.crumb_syms.iter().find(|c| c.0 == id) {
            for s in sym_trail(syms, line) {
                crumbs.push(Crumb::Sym(s.line, s.name.clone(), s.kind));
            }
        }
        let can_preview = previewable(doc);
        let can_pop = doc_is_text;
        let can_diff = doc.is_text() && doc.path.is_some() && (!doc.gutter.is_empty() || doc.dirty);
        let mut want: Option<Cmd> = None;
        let mut crumb_hit: Option<Crumb> = None;
        let mut pop_out = false;
        let mut to_source = false;
        ui.horizontal(|ui| {
            ui.set_height(28.0);
            ui.add_space(14.0);
            // The buttons on the right: split always, the others when they apply.
            let n = 1 + [can_pop, can_diff, can_preview, has_src].iter().filter(|x| **x).count();
            let room = (ui.available_width() - 34.0 * n as f32 - 14.0).max(40.0);
            crumb_hit = crumbs_ui(ui, p, &crumbs, room, &full_crumb, &file_tip);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.add_space(6.0);
                ui.spacing_mut().item_spacing.x = 2.0;
                if can_pop && crate::kit::icon_btn(ui, p, "external", crate::i18n::t("Mở trong cửa sổ riêng")).clicked() {
                    pop_out = true;
                }
                if crate::kit::icon_btn(ui, p, "split", crate::i18n::t("Tách editor sang phải (Ctrl+\\)")).clicked() {
                    want = Some(Cmd::Split);
                }
                if can_diff && crate::kit::icon_btn(ui, p, "changes", crate::i18n::t("Mở thay đổi (so với HEAD)")).clicked() {
                    want = Some(Cmd::OpenChanges);
                }
                if can_preview && crate::kit::icon_btn(ui, p, "eye", crate::i18n::t("Mở preview (Ctrl+Shift+V)\nAlt+bấm: mở bên cạnh")).clicked() {
                    want = Some(if ui.input(|i| i.modifiers.alt) { Cmd::PreviewSide } else { Cmd::Preview });
                }
                if has_src && crate::kit::icon_btn(ui, p, "edit", crate::i18n::t("Về file nguồn (Ctrl+Shift+V)")).clicked() {
                    to_source = true;
                }
            });
        });
        match crumb_hit {
            Some(Crumb::Dir(dir, _)) => {
                self.reveal_in_tree(&dir);
                if self.root.as_ref().is_some_and(|r| dir.starts_with(r)) {
                    self.expanded.insert(dir);
                }
            }
            Some(Crumb::File(_)) if doc_is_text => want = Some(Cmd::Outline),
            Some(Crumb::File(_)) if has_src => to_source = true,
            Some(Crumb::Sym(line, ..)) => {
                self.focus_group(g);
                self.active = Some(id);
                if let Some(d) = self.doc_mut(id) {
                    let l = d.text.split('\n').nth(line.saturating_sub(1)).unwrap_or("");
                    let col = l.chars().take_while(|c| c.is_whitespace()).count() + 1;
                    let a = char_at_line(&d.text, line, col);
                    d.reveal = Some((a, a, true));
                    d.extra.clear();
                }
                return;
            }
            _ => {}
        }
        if pop_out {
            self.pop_out(ctx, id);
            return;
        }
        if let (true, Some(s)) = (to_source, src) {
            self.focus_group(g);
            self.show_source(ctx, s);
            return;
        }
        if let Some(c) = want {
            self.focus_group(g);
            self.active = Some(id);
            self.run(ctx, c, &mut vec![]);
            return;
        }
        let rect = ui.available_rect_before_wrap();
        let idx = self.docs.iter().position(|d| d.id == id).unwrap();
        match &self.docs[idx].body {
            Body::Loading => {
                egui::Frame::new().inner_margin(egui::Margin { left: 56, right: 24, top: 14, bottom: 0 }).show(ui, |ui| crate::kit::skeleton(ui, p, 16));
            }
            Body::Binary(msg) => {
                let msg = msg.clone();
                let path = self.docs[idx].path.clone();
                let image = msg == "Image";
                let text = if image { crate::i18n::t("File ảnh không hiện trong editor.") } else { msg.as_str() };
                crate::kit::empty_state(ui, p, if image { "image" } else { "file" }, RichText::new(text).size(14.0).color(p.fg), "", |ui| {
                    if let Some(path) = path.filter(|x| x.is_file()) {
                        if crate::kit::btn(ui, p, "external", crate::i18n::t("Mở bằng ứng dụng mặc định")).clicked() {
                            let _ = std::process::Command::new("explorer").arg(&path).spawn();
                        }
                    }
                });
            }
            Body::Diff(_) => self.diff_ui(ui, p, idx, g),
            Body::Changes(_) => self.changes_ui(ui, p, ctx, idx, g),
            Body::Image => self.image_ui(ui, p, idx),
            Body::Preview(src) => {
                let src = *src;
                self.preview_ui(ui, p, ctx, src, g);
            }
            Body::Text => {
                self.editor_ui(ui, p, ctx, idx, g);
                // The sidebar over the editor of a narrow pane covers the bar's place.
                if g == self.fg && !(self.narrow && self.side_over) {
                    self.find_ui(ui, p, ctx, idx, rect, g);
                }
            }
        }
    }

    fn welcome_ui(&mut self, ui: &mut egui::Ui, p: &Palette, ctx: &egui::Context, actions: &mut Vec<Action>) {
        let r = ui.available_rect_before_wrap();
        // Scrolls when the window is low or the terminal is open.
        egui::ScrollArea::vertical().id_salt("code-welcome").auto_shrink(false).show(ui, |ui| ui.vertical_centered(|ui| {
            ui.add_space((r.height() * 0.16).max(20.0));
            ui.label(RichText::new("</>").size(if r.width() < 340.0 { 36.0 } else { 54.0 }).color(p.accent.gamma_multiply(0.85)));
            ui.label(RichText::new("DevSuite Code").size(if r.width() < 340.0 { 19.0 } else { 26.0 }).family(crate::theme::semibold()).color(p.fg));
            ui.label(RichText::new(crate::i18n::t("Trình soạn thảo native viết bằng Rust")).size(13.0).color(p.fg3));
            ui.add_space(22.0);
            // One centered column: action cards, recent folders, shortcuts.
            let col = 560.0_f32.min(ui.available_width() - 32.0).max(90.0);
            let side = ((ui.available_width() - col) / 2.0).max(0.0);
            ui.horizontal(|ui| {
                ui.add_space(side);
                ui.vertical(|ui| {
                    ui.set_width(col);
                    let gap = 10.0;
                    // Two by two, then one under the other, when they would be narrower than their labels.
                    let per = start_cards_per_row(col);
                    let cw = (col - gap * (per - 1) as f32) / per as f32;
                    let items: [(&str, &str, &str, bool); 4] = [
                        ("folder", crate::i18n::t("Mở thư mục…"), "", true),
                        ("file", crate::i18n::t("Mở file…"), "Ctrl+O", false),
                        ("plus", crate::i18n::t("File mới"), "Ctrl+N", false),
                        ("terminal", "Terminal", "Ctrl+`", false),
                    ];
                    for row in 0..items.len() / per {
                    if row > 0 {
                        ui.add_space(gap - ui.spacing().item_spacing.y);
                    }
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = gap;
                        for (i, (icon, label, key, primary)) in items.into_iter().enumerate().skip(row * per).take(per) {
                            let (rect, resp) = ui.allocate_exact_size(egui::vec2(cw, if per == 1 { 38.0 } else { 78.0 }), egui::Sense::click());
                            let hover = resp.hovered();
                            let (fill, fg) = if primary {
                                // The app's solid button colour: white text is readable on it.
                                let base = crate::theme::accent_fill(p);
                                (if hover { crate::kit::mix(base, Color32::BLACK, 0.1) } else { base }, Color32::WHITE)
                            } else {
                                (if hover { p.bg3 } else { p.bg2 }, p.fg)
                            };
                            let painter = ui.painter();
                            painter.rect(rect, 10.0, fill, egui::Stroke::new(1.0, if primary { fill } else { p.border }), egui::StrokeKind::Inside);
                            if per == 1 {
                                // A low card: the icon and its label side by side.
                                crate::icons::paint(ui, egui::Rect::from_center_size(egui::pos2(rect.left() + 20.0, rect.center().y), egui::vec2(18.0, 18.0)), icon, 18.0, if primary { Color32::WHITE } else { p.accent });
                                let shown = crate::kit::elide(ui, label, cw - 46.0, 13.5);
                                painter.text(egui::pos2(rect.left() + 38.0, rect.center().y), egui::Align2::LEFT_CENTER, shown, egui::FontId::new(13.0, crate::theme::semibold()), fg);
                            } else {
                            // Icon, label and shortcut line as one centered block; a card without a shortcut keeps the same places.
                            crate::icons::paint(ui, egui::Rect::from_center_size(rect.center() - egui::vec2(0.0, 18.0), egui::vec2(20.0, 20.0)), icon, 20.0, if primary { Color32::WHITE } else { p.accent });
                            painter.text(rect.center() + egui::vec2(0.0, 7.0), egui::Align2::CENTER_CENTER, label, egui::FontId::new(13.0, crate::theme::semibold()), fg);
                            if !key.is_empty() {
                                painter.text(rect.center() + egui::vec2(0.0, 24.0), egui::Align2::CENTER_CENTER, key, egui::FontId::monospace(10.5), if primary { Color32::WHITE } else { p.fg3 });
                            }
                            }
                            if resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                                match i {
                                    0 => self.pick(ctx, true),
                                    1 => self.pick(ctx, false),
                                    2 => self.new_untitled(None, String::new()),
                                    _ => self.run(ctx, Cmd::NewTerminal, actions),
                                }
                            }
                        }
                    });
                    }
                    let section = |ui: &mut egui::Ui, title: &str| {
                        ui.add_space(26.0);
                        ui.label(RichText::new(title).size(11.5).family(crate::theme::semibold()).color(p.fg3));
                        ui.add_space(4.0);
                    };
                    if !self.recent.is_empty() {
                        section(ui, crate::i18n::t("Gần đây"));
                        for d in self.recent.clone().iter().take(6) {
                            let (rect, resp) = ui.allocate_exact_size(egui::vec2(col, 30.0), egui::Sense::click());
                            if resp.hovered() {
                                ui.painter().rect_filled(rect, 6.0, p.bg2);
                            }
                            crate::icons::paint(ui, egui::Rect::from_center_size(egui::pos2(rect.left() + 16.0, rect.center().y), egui::vec2(15.0, 15.0)), "folder", 15.0, p.accent);
                            let name = ui.painter().text(egui::pos2(rect.left() + 32.0, rect.center().y), egui::Align2::LEFT_CENTER, crate::kit::elide(ui, &file_name(d), col - 44.0, 13.5), egui::FontId::new(13.0, crate::theme::semibold()), p.fg);
                            let path = d.display().to_string();
                            let room = rect.right() - name.right() - 20.0;
                            let path = crate::kit::elide(ui, &path, room, 12.0);
                            ui.painter().text(egui::pos2(name.right() + 12.0, rect.center().y), egui::Align2::LEFT_CENTER, path, egui::FontId::proportional(12.0), p.fg3);
                            if resp.on_hover_text(d.display().to_string()).on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                                self.open_folder(ctx, d.clone());
                            }
                        }
                    }
                    // No room for a label beside its keys: the list is left out.
                    let list = col >= 250.0;
                    if list {
                        section(ui, crate::i18n::t("Phím tắt"));
                    }
                    for (l, k) in [(crate::i18n::t("Mở nhanh file"), "Ctrl+P"), (crate::i18n::t("Bảng lệnh"), "Ctrl+Shift+P"), (crate::i18n::t("Tìm trong thư mục"), "Ctrl+Shift+F"), (crate::i18n::t("Bật/tắt Terminal"), "Ctrl+`"), (crate::i18n::t("Chuyển ứng dụng"), "Ctrl+1 … Ctrl+0")].into_iter().filter(|_| list) {
                        let (rect, row) = ui.allocate_exact_size(egui::vec2(col, 28.0), egui::Sense::hover());
                        let cy = rect.center().y;
                        // Each key in its own chip, right aligned.
                        let mut x = rect.right() - 4.0;
                        for part in k.rsplit(' ').collect::<Vec<_>>() {
                            for key in part.rsplit('+') {
                                let g = ui.painter().layout_no_wrap(key.to_string(), egui::FontId::monospace(11.5), p.fg);
                                let w = g.size().x + 12.0;
                                let chip = egui::Rect::from_min_size(egui::pos2(x - w, cy - 10.0), egui::vec2(w, 20.0));
                                if key != "…" {
                                    ui.painter().rect(chip, 4.0, p.bg2, egui::Stroke::new(1.0, p.border), egui::StrokeKind::Inside);
                                }
                                ui.painter().galley(egui::pos2(chip.center().x - g.size().x / 2.0, cap_top(&g, cy, 11.5)), g, p.fg);
                                x -= w + 4.0;
                            }
                            x -= 6.0;
                        }
                        // The label in what the keys leave.
                        let shown = crate::kit::elide(ui, l, x - rect.left() - 10.0, 13.0);
                        if shown != l {
                            row.on_hover_text(l);
                        }
                        let lg = ui.painter().layout_no_wrap(shown, egui::FontId::proportional(13.0), p.fg2);
                        ui.painter().galley(egui::pos2(rect.left() + 8.0, cap_top(&lg, cy, 13.0)), lg, p.fg2);
                        ui.painter().hline(rect.x_range(), rect.bottom(), egui::Stroke::new(1.0, crate::kit::mix(p.border, p.bg, 0.5)));
                    }
                    ui.add_space(16.0);
                });
            });
        }));
    }

    fn tabs_ui(&mut self, ui: &mut egui::Ui, p: &Palette, ctx: &egui::Context, g: usize) {
        let shown_id = if g == self.fg { self.active } else { self.other };
        let grp = g;
        let focused = g == self.fg;
        let bit = 1u8 << g;
        let dragging = self.drag_tab.map(|x| x.0);
        let mut drag_start = None;
        let mut activate = None;
        let mut close = None;
        let mut pin = None;
        let mut menu: Option<(u64, &'static str)> = None;
        let can_reopen = !self.closed.is_empty();
        // The line sits right under the tabs (the row gap left a strip there) and opens under the shown one.
        let gap = std::mem::replace(&mut ui.spacing_mut().item_spacing.y, 0.0);
        let mut on_rect: Option<egui::Rect> = None;
        let paths: Vec<(u64, &Path)> = self.docs.iter().filter(|d| !d.popped).filter_map(|d| Some((d.id, d.path.as_deref()?))).collect();
        let hints = tab_hints(&paths);
        // More tabs than the row holds: a list of them all at its right end.
        let over_id = egui::Id::NULL.with(("code-tabs-over", g));
        let over = ctx.data(|d| d.get_temp::<bool>(over_id)).unwrap_or(false);
        // In zen mode the column stands on the plain page: a band as wide as it looked cut off.
        egui::Frame::new().fill(if self.zen { p.bg } else { p.panel }).show(ui, |ui| {
            ui.set_width(ui.available_width());
            // The wheel scrolls the tabs without Shift.
            ui.style_mut().always_scroll_the_only_direction = true;
            let row_w = ui.available_width();
            let tabs = egui::ScrollArea::horizontal().id_salt(("code-tabs", g)).max_width(row_w - if over { TAB_LIST_W } else { 0.0 }).scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden).show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 0.0;
                    for d in self.docs.iter().filter(|d| d.groups & bit != 0 && !d.popped) {
                        let on = Some(d.id) == shown_id;
                        let font = egui::FontId::proportional(13.0);
                        let badge = match d.body {
                            Body::Diff(_) | Body::Changes(_) => Some(("±", Color32::from_rgb(0xa3, 0x71, 0xf7))),
                            _ => None,
                        };
                        // Long names are cut; the full path is on hover.
                        let shown = crate::kit::elide(ui, &tab_label(d), 220.0, 13.0);
                        let name_g = ui.painter().layout_no_wrap(shown.clone(), font.clone(), if on { p.fg } else { p.fg2 });
                        // The folder, beside the name of a tab that shares it with another one.
                        let hint = hints.get(&d.id).map(|h| {
                            let h = crate::kit::elide_middle(ui, h, 120.0, 11.5);
                            ui.painter().layout_no_wrap(h, egui::FontId::proportional(11.5), p.fg3)
                        });
                        let hint_w = hint.as_ref().map_or(0.0, |h| h.size().x + 7.0);
                        let w = 30.0 + name_g.size().x + hint_w + 30.0;
                        let (rect, resp) = ui.allocate_exact_size(egui::vec2(w, 34.0), egui::Sense::click_and_drag());
                        let hover = resp.hovered();
                        if resp.drag_started() {
                            drag_start = Some(d.id);
                        }
                        if dragging == Some(d.id) {
                            ui.painter().rect_filled(rect, 0.0, p.bg3);
                        } else if on {
                            ui.painter().rect_filled(rect, 0.0, p.bg);
                            on_rect = Some(rect);
                            // The focused group's tab has the accent; the other group's a quiet line.
                            ui.painter().hline(rect.x_range(), rect.top() + 1.0, egui::Stroke::new(2.0, if focused { p.accent } else { p.fg3.gamma_multiply(0.6) }));
                        } else if hover {
                            ui.painter().rect_filled(rect, 0.0, p.bg2);
                        }
                        ui.painter().vline(rect.right() - 0.5, rect.y_range(), egui::Stroke::new(1.0, p.border.gamma_multiply(0.7)));
                        let cy = rect.center().y;
                        if matches!(d.body, Body::Preview(_)) {
                            crate::icons::paint(ui, egui::Rect::from_center_size(egui::pos2(rect.left() + 17.0, cy), egui::vec2(14.0, 14.0)), "eye", 14.0, if on { p.accent } else { p.fg2 });
                        } else {
                            file_icon(ui, egui::pos2(rect.left() + 17.0, cy), &d.name, badge);
                        }
                        let mut job = egui::text::LayoutJob::default();
                        job.append(&shown, 0.0, egui::TextFormat { font_id: font.clone(), color: if on { p.fg } else { p.fg2 }, italics: d.preview, ..Default::default() });
                        let g = ui.painter().layout_job(job);
                        let name_right = rect.left() + 28.0 + g.size().x;
                        ui.painter().galley(egui::pos2(rect.left() + 28.0, cy - g.size().y / 2.0), g, p.fg);
                        if let Some(h) = hint {
                            ui.painter().galley(egui::pos2(name_right + 7.0, cap_top(&h, cy, 11.5)), h, p.fg3);
                        }
                        let xr = egui::Rect::from_center_size(egui::pos2(rect.right() - 15.0, cy), egui::vec2(18.0, 18.0));
                        let x_hover = ui.rect_contains_pointer(xr);
                        if d.dirty && !x_hover {
                            ui.painter().circle_filled(xr.center(), 4.0, if on { p.fg } else { p.fg2 });
                        } else if on || hover {
                            if x_hover {
                                ui.painter().rect_filled(xr, 4.0, p.bg3);
                            }
                            crate::icons::paint(ui, xr, "close", 12.0, if x_hover { p.fg } else { p.fg2 });
                        }
                        if resp.clicked() {
                            if x_hover {
                                close = Some(d.id);
                            } else {
                                activate = Some(d.id);
                            }
                        }
                        if resp.double_clicked() {
                            pin = Some(d.id);
                        }
                        if resp.middle_clicked() {
                            close = Some(d.id);
                        }
                        if on && focused && self.active_changed_scroll(ctx) {
                            resp.scroll_to_me(None);
                        }
                        let id = d.id;
                        let has_path = d.path.is_some();
                        let can_pop = d.is_text();
                        resp.on_hover_text(d.path.as_ref().map(|x| x.display().to_string()).unwrap_or_else(|| tab_label(d))).context_menu(|ui| {
                            ui.set_min_width(190.0);
                            for (label, what) in [(crate::i18n::t("Đóng        Ctrl+W"), "close"), (crate::i18n::t("Đóng các tab khác"), "others"), (crate::i18n::t("Đóng các tab bên phải"), "right"), (crate::i18n::t("Đóng các tab đã lưu"), "saved"), (crate::i18n::t("Đóng tất cả"), "all")] {
                                if ui.button(label).clicked() {
                                    menu = Some((id, what));
                                    ui.close();
                                }
                            }
                            if ui.add_enabled(can_reopen, egui::Button::new(crate::i18n::t("Mở lại tab vừa đóng   Ctrl+Shift+T"))).clicked() {
                                menu = Some((id, "reopen"));
                                ui.close();
                            }
                            ui.separator();
                            let other = if grp == 0 { crate::i18n::t("Chuyển sang nhóm bên phải") } else { crate::i18n::t("Chuyển sang nhóm bên trái") };
                            for (label, what) in [(crate::i18n::t("Tách sang phải"), "split"), (other, "move")] {
                                if ui.button(label).clicked() {
                                    menu = Some((id, what));
                                    ui.close();
                                }
                            }
                            if can_pop && ui.button(crate::i18n::t("Mở trong cửa sổ riêng")).clicked() {
                                menu = Some((id, "popout"));
                                ui.close();
                            }
                            if has_path {
                                ui.separator();
                                for (label, what) in [(crate::i18n::t("Sao chép đường dẫn"), "copy"), (crate::i18n::t("Sao chép đường dẫn tương đối"), "copy-rel"), (crate::i18n::t("Hiện trong Explorer"), "reveal")] {
                                    if ui.button(label).clicked() {
                                        menu = Some((id, what));
                                        ui.close();
                                    }
                                }
                            }
                        });
                    }
                });
            });
            let now = tabs.content_size.x > row_w + 0.5;
            if now != over {
                ctx.data_mut(|d| d.insert_temp(over_id, now));
                ctx.request_repaint();
            }
            if over {
                let right = ui.max_rect().right();
                let r = egui::Rect::from_min_max(egui::pos2(right - TAB_LIST_W, tabs.inner_rect.top()), egui::pos2(right, tabs.inner_rect.bottom()));
                let resp = ui.interact(r, over_id, egui::Sense::click());
                if resp.hovered() {
                    ui.painter().rect_filled(r.shrink(3.0), 5.0, p.bg3);
                }
                ui.painter().vline(r.left() + 0.5, r.y_range(), egui::Stroke::new(1.0, p.border.gamma_multiply(0.7)));
                crate::icons::paint(ui, r, "chevron-down", 14.0, p.fg2);
                crate::kit::focus_ring(ui, p, &resp, r.shrink(3.0), 5.0);
                let resp = resp.on_hover_text(crate::i18n::t("Mọi tab đang mở"));
                egui::Popup::menu(&resp).show(|ui| {
                    egui::ScrollArea::vertical().max_height(360.0).show(ui, |ui| {
                        ui.set_min_width(220.0);
                        for d in self.docs.iter().filter(|d| d.groups & bit != 0 && !d.popped) {
                            let mut name = crate::kit::elide(ui, &tab_label(d), 260.0, 13.0);
                            if let Some(h) = hints.get(&d.id) {
                                name = format!("{name}  ·  {}", crate::kit::elide_middle(ui, h, 140.0, 13.0));
                            }
                            if d.dirty {
                                name.push_str("  ●");
                            }
                            if ui.add(egui::Button::selectable(Some(d.id) == shown_id, name).min_size(egui::vec2(220.0, 26.0))).clicked() {
                                activate = Some(d.id);
                                ui.close();
                            }
                        }
                    });
                });
            }
        });
        ui.spacing_mut().item_spacing.y = gap;
        let (row, y) = (ui.max_rect().x_range(), ui.cursor().top() - 0.5);
        let line = egui::Stroke::new(1.0, p.border);
        match on_rect {
            Some(r) => {
                ui.painter().hline(row.min..=r.left().clamp(row.min, row.max), y, line);
                ui.painter().hline((r.right() - 1.0).clamp(row.min, row.max)..=row.max, y, line);
            }
            None => {
                ui.painter().hline(row, y, line);
            }
        }
        if let Some(id) = drag_start {
            self.drag_tab = Some((id, g));
        }
        if activate.is_some() || close.is_some() || pin.is_some() || menu.is_some() {
            self.focus_group(g);
        }
        if let Some(id) = activate {
            self.active = Some(id);
            self.focus_editor(ctx, id);
            self.persist();
        }
        if let Some(id) = pin {
            if let Some(d) = self.doc_mut(id) {
                d.preview = false;
            }
        }
        if let Some(id) = close {
            self.close_tab(id);
        }
        if let Some((id, what)) = menu {
            match what {
                "close" => self.close_tab(id),
                "others" => {
                    self.active = Some(id);
                    for x in self.group_ids(g).into_iter().filter(|x| *x != id) {
                        self.close_tab(x);
                        if self.modal.is_some() {
                            break;
                        }
                    }
                }
                "all" => {
                    for x in self.group_ids(g) {
                        self.close_tab(x);
                        if self.modal.is_some() {
                            break;
                        }
                    }
                }
                "right" => {
                    for x in ids_right_of(&self.group_ids(g), id) {
                        self.close_tab(x);
                        if self.modal.is_some() {
                            break;
                        }
                    }
                }
                "saved" => self.close_saved(),
                "reopen" => self.reopen_closed(ctx),
                "split" => {
                    self.active = Some(id);
                    self.split_editor();
                }
                "move" => self.move_to_group(id, g, 1 - g.min(1)),
                "popout" => self.pop_out(ctx, id),
                "copy" => {
                    if let Some(p) = self.docs.iter().find(|d| d.id == id).and_then(|d| d.path.clone()) {
                        ctx.copy_text(p.display().to_string());
                    }
                }
                "copy-rel" => {
                    if let Some(p) = self.docs.iter().find(|d| d.id == id).and_then(|d| d.path.clone()) {
                        ctx.copy_text(self.rel(&p));
                    }
                }
                "reveal" => {
                    if let Some(p) = self.docs.iter().find(|d| d.id == id).and_then(|d| d.path.clone()) {
                        self.reveal_in_tree(&p);
                    }
                }
                _ => {}
            }
        }
    }

    /// True once after the active tab changed (so its tab scrolls into view).
    fn active_changed_scroll(&self, ctx: &egui::Context) -> bool {
        let id = egui::Id::NULL.with("code-last-active");
        let prev = ctx.data(|d| d.get_temp::<u64>(id));
        let now = self.active.unwrap_or(0);
        if prev != Some(now) {
            ctx.data_mut(|d| d.insert_temp(id, now));
            true
        } else {
            false
        }
    }

    fn image_ui(&mut self, ui: &mut egui::Ui, p: &Palette, idx: usize) {
        let Some(path) = self.docs[idx].path.clone() else { return };
        let mtime = mtime_ms(&path).unwrap_or(0);
        let key = crate::preview::key_of(("file", &path, mtime));
        let pc = path.clone();
        let rect = ui.available_rect_before_wrap();
        ui.allocate_rect(rect, egui::Sense::hover());
        let got = self.images.get(ui.ctx(), key, move || crate::preview::load_image(&pc));
        let bytes = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
        picture_ui(ui, p, rect, got, bytes);
    }

    fn preview_ui(&mut self, ui: &mut egui::Ui, p: &Palette, ctx: &egui::Context, src: u64, g: usize) {
        let Some(d) = self.docs.iter().find(|d| d.id == src) else {
            crate::kit::empty_state(ui, p, "eye-off", RichText::new(crate::i18n::t("File nguồn đã đóng.")).size(14.0).color(p.fg), "", |_| {});
            return;
        };
        if matches!(d.lang, Lang::Csv | Lang::Tsv) {
            self.csv_ui(ui, p, ctx, src, g);
            return;
        }
        let (text, path, lang) = (d.text.clone(), d.path.clone(), d.lang);
        let base = path.as_ref().and_then(|x| x.parent().map(Path::to_path_buf));
        let is_svg = path.as_ref().and_then(|x| x.extension()).is_some_and(|e| e.eq_ignore_ascii_case("svg"));
        if is_svg {
            // Centred on the pane, like any other picture.
            let rect = ui.available_rect_before_wrap();
            ui.allocate_rect(rect, egui::Sense::hover());
            let (key, bytes) = (crate::preview::key_of(("svg", &text)), text.len() as u64);
            let got = self.images.get(ctx, key, move || crate::mermaid::svg_image(&text, 2.0));
            picture_ui(ui, p, rect, got, bytes);
            self.images.trim();
            return;
        }
        let mut env = crate::preview::Env { p, base: base.clone(), images: &mut self.images, click: None, size: 14.5 };
        egui::ScrollArea::vertical().id_salt(("code-preview", src, g)).auto_shrink(false).show(ui, |ui| {
            // A centred column with 24 px on each side at least. The left room is a space, not a
            // Margin: those are i8 and stop at 127 px, which left wide windows off centre.
            let avail = ui.available_width();
            let w = (avail - 48.0).clamp(80.0, 940.0);
            let pad = ((avail - w) / 2.0).max(24.0);
            ui.horizontal_top(|ui| {
            ui.add_space(pad);
            // A column of its own: in the row its blocks would sit side by side.
            ui.vertical(|ui| {
                ui.set_width(w);
                ui.add_space(20.0);
                if lang == Lang::Mermaid {
                    crate::preview::mermaid(ui, &text, &mut env);
                } else {
                    crate::preview::markdown(ui, &text, &mut env);
                }
                ui.add_space(40.0);
            });
            });
        });
        if let Some(crate::preview::Click::Link(url)) = env.click {
            if is_web_link(&url) {
                let _ = std::process::Command::new("explorer").arg(&url).spawn();
            } else if !url.starts_with('#') {
                if let Some(target) = base.as_deref().and_then(|b| local_link(b, &url)) {
                    if target.is_file() {
                        self.open_file(ctx, &target, false, None);
                    }
                }
            }
        }
        self.images.trim();
    }

    /// A CSV / TSV tab as a table: the first record as the header (click: sort), row numbers, a
    /// line of counts. Header and row numbers stay in view; only the rows in view are drawn.
    fn csv_ui(&mut self, ui: &mut egui::Ui, p: &Palette, ctx: &egui::Context, src: u64, g: usize) {
        let Some(d) = self.docs.iter().find(|d| d.id == src) else { return };
        let tsv = d.lang == Lang::Tsv;
        let old = self.csv.get(&src);
        if old.is_none_or(|v| v.ver != d.ver || v.tsv != tsv) {
            // A big file is read again once the typing rests.
            let wait = Duration::from_millis(400);
            let since = d.edited.map(|t| t.elapsed()).filter(|t| d.text.len() > 512 << 10 && *t < wait && old.is_some());
            if let Some(t) = since {
                ctx.request_repaint_after(wait - t);
            } else {
                let v = csv_view(&d.text, d.ver, tsv, old.and_then(|v| v.sort));
                let docs = &self.docs;
                self.csv.retain(|id, _| docs.iter().any(|d| matches!(d.body, Body::Preview(s) if s == *id)));
                self.csv.insert(src, v);
            }
        }
        let Some(v) = self.csv.get_mut(&src) else { return };
        if v.table.cols() == 0 {
            crate::kit::empty_state(ui, p, "table", RichText::new(crate::i18n::t("Bảng trống")).size(14.0).color(p.fg), "", |_| {});
            return;
        }
        let font = egui::FontId::proportional(13.0);
        let head_font = egui::FontId::new(13.0, crate::theme::semibold());
        if v.widths.is_empty() {
            let table = &v.table;
            v.widths = ui.fonts_mut(|f| {
                (0..table.cols())
                    .map(|c| {
                        // 22 more in the header: the sort arrow.
                        let head = f.layout_no_wrap(csv_cell(&table.headers[c]), head_font.clone(), p.fg).size().x + 22.0;
                        let body = (0..table.rows.len().min(100)).map(|r| f.layout_no_wrap(csv_cell(table.cell(r, c)), font.clone(), p.fg).size().x).fold(0.0, f32::max);
                        (head.max(body) + 20.0).clamp(60.0, 320.0).ceil()
                    })
                    .collect()
            });
        }
        // One line of a cell or header, cut to its column.
        let lay = |ui: &egui::Ui, s: &str, font: &egui::FontId, color: Color32, w: f32| {
            let mut job = egui::text::LayoutJob::simple_singleline(csv_cell(s), font.clone(), color);
            job.wrap = egui::text::TextWrapping::truncate_at_width(w);
            ui.painter().layout_job(job)
        };
        let full = ui.available_rect_before_wrap();
        ui.allocate_rect(full, egui::Sense::hover());
        let n = v.order.len();
        let num_w = ui.fonts_mut(|f| f.glyph_width(&egui::FontId::monospace(11.5), '0')) * n.to_string().len().max(2) as f32 + 24.0;
        let foot = egui::Rect::from_min_max(egui::pos2(full.left(), (full.bottom() - CSV_FOOT).max(full.top())), full.max);
        let head = egui::Rect::from_min_max(egui::pos2(full.left() + num_w, full.top()), egui::pos2(full.right(), full.top() + CSV_HEAD));
        let grid = egui::Rect::from_min_max(egui::pos2(head.left(), head.bottom()), egui::pos2(full.right(), foot.top().max(head.bottom())));
        let mut xs = vec![0.0];
        for w in &v.widths {
            xs.push(xs[xs.len() - 1] + w);
        }
        let total = xs[xs.len() - 1];
        let line = egui::Stroke::new(1.0, crate::kit::mix(p.bg, p.border, 0.6));
        // Where the first row and column in view landed: the header and row numbers follow them.
        let mut origin = grid.min;
        let mut shown = 0..0;
        let (table, order, numeric, widths) = (&v.table, &v.order, &v.numeric, &v.widths);
        ui.scope_builder(egui::UiBuilder::new().max_rect(grid).layout(egui::Layout::top_down(egui::Align::Min)), |ui| {
            ui.set_clip_rect(grid.intersect(ui.clip_rect()));
            ui.spacing_mut().item_spacing.y = 0.0;
            egui::ScrollArea::both().id_salt(("code-csv", src, g)).auto_shrink(false).show_rows(ui, CSV_ROW, n, |ui, range| {
                origin = ui.cursor().min;
                shown = range.clone();
                if n == 0 {
                    // Wide headers scroll without rows too.
                    ui.allocate_exact_size(egui::vec2(total, 1.0), egui::Sense::hover());
                }
                for i in range {
                    let r = order[i] as usize;
                    let (rect, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width().max(total), CSV_ROW), egui::Sense::CLICK);
                    let clip = ui.clip_rect();
                    if resp.hovered() {
                        ui.painter().rect_filled(rect, 0.0, p.bg2);
                    }
                    ui.painter().hline(rect.x_range(), rect.bottom() - 0.5, line);
                    for c in 0..widths.len() {
                        let cell = egui::Rect::from_min_max(egui::pos2(rect.left() + xs[c], rect.top()), egui::pos2(rect.left() + xs[c + 1], rect.bottom()));
                        if cell.right() < clip.left() || cell.left() > clip.right() {
                            continue;
                        }
                        let s = table.cell(r, c);
                        if !s.is_empty() {
                            let gl = lay(ui, s, &font, p.fg, widths[c] - 20.0);
                            let x = if numeric[c] { cell.right() - 10.0 - gl.size().x } else { cell.left() + 10.0 };
                            ui.painter().galley(egui::pos2(x, cap_top(&gl, cell.center().y, 13.0)), gl, p.fg);
                        }
                        ui.painter().vline(cell.right() - 0.5, cell.y_range(), line);
                    }
                    // The cell under the pointer: its whole text when it is cut, copy on right click.
                    let at = |pt: egui::Pos2| (0..widths.len()).find(|&c| pt.x < rect.left() + xs[c + 1]);
                    let menu_id = resp.id.with("cell");
                    if resp.secondary_clicked() {
                        let c = resp.interact_pointer_pos().and_then(at);
                        ui.data_mut(|d| d.insert_temp(menu_id, c));
                    }
                    let mut tip = None;
                    if let Some(c) = resp.hover_pos().and_then(at) {
                        let s = table.cell(r, c);
                        if s.contains('\n') || (!s.is_empty() && lay(ui, s, &font, p.fg, widths[c] - 20.0).elided) {
                            tip = Some(s.chars().take(2000).collect::<String>());
                        }
                    }
                    let resp = match tip {
                        Some(s) => resp.on_hover_text_at_pointer(s),
                        None => resp,
                    };
                    resp.context_menu(|ui| {
                        ui.set_min_width(170.0);
                        if let Some(c) = ui.data(|d| d.get_temp::<Option<usize>>(menu_id)).flatten() {
                            if ui.button(crate::i18n::t("Sao chép ô")).clicked() {
                                ui.ctx().copy_text(table.cell(r, c).to_string());
                                ui.close();
                            }
                        }
                        if ui.button(crate::i18n::t("Sao chép dòng (TSV)")).clicked() {
                            let s = crate::tb_table::to_csv(table, &[r as u32], b'\t', false, false);
                            ui.ctx().copy_text(s.trim_end_matches('\n').to_string());
                            ui.close();
                        }
                    });
                }
            });
        });
        // Header.
        let band = egui::Rect::from_min_max(full.min, head.max);
        ui.painter().rect_filled(band, 0.0, p.panel);
        let hp = ui.painter_at(head);
        let mut clicked = None;
        for c in 0..v.widths.len() {
            let r = egui::Rect::from_min_max(egui::pos2(origin.x + xs[c], head.top()), egui::pos2(origin.x + xs[c + 1], head.bottom()));
            let seen = r.intersect(head);
            if !seen.is_positive() {
                continue;
            }
            let resp = ui.interact(seen, ui.make_persistent_id(("code-csv-head", src, g, c)), egui::Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
            if resp.hovered() {
                hp.rect_filled(r, 0.0, p.bg3);
            }
            let name = &v.table.headers[c];
            let gl = lay(ui, name, &head_font, p.fg, v.widths[c] - 38.0);
            let cut = gl.elided;
            let (tw, cy) = (gl.size().x, r.center().y);
            // The arrow keeps its place on the side away from the text.
            let (tx, ax) = if v.numeric[c] { (r.right() - 10.0 - tw, r.left() + 14.0) } else { (r.left() + 10.0, r.right() - 14.0) };
            hp.galley(egui::pos2(tx, cap_top(&gl, cy, 13.0)), gl, p.fg);
            if let Some((_, desc)) = v.sort.filter(|s| s.0 == c) {
                let ar = egui::Rect::from_center_size(egui::pos2(ax, cy), egui::vec2(12.0, 12.0));
                if head.contains_rect(ar) {
                    crate::icons::paint(ui, ar, if desc { "arrow-down" } else { "arrow-up" }, 12.0, p.accent);
                }
            }
            hp.vline(r.right() - 0.5, r.y_range(), line);
            crate::kit::focus_ring(ui, p, &resp, seen.shrink(1.0), 3.0);
            let tip = crate::i18n::t("Bấm để sắp xếp: tăng dần, giảm dần, thứ tự gốc");
            if resp.on_hover_text(if cut { format!("{name}\n{tip}") } else { tip.to_string() }).clicked() {
                clicked = Some(c);
            }
        }
        // Row numbers: the place in the file, also when sorted.
        let nums = egui::Rect::from_min_max(egui::pos2(full.left(), grid.top()), egui::pos2(grid.left(), grid.bottom()));
        ui.painter().rect_filled(nums, 0.0, p.panel);
        let np = ui.painter_at(nums);
        for i in shown.clone() {
            let y = origin.y + (i - shown.start) as f32 * CSV_ROW;
            let gl = np.layout_no_wrap((v.order[i] + 1).to_string(), egui::FontId::monospace(11.5), p.fg3);
            np.galley(egui::pos2(nums.right() - 12.0 - gl.size().x, cap_top(&gl, y + CSV_ROW / 2.0, 11.5)), gl, p.fg3);
        }
        let border = egui::Stroke::new(1.0, p.border);
        ui.painter().vline(nums.right() - 0.5, full.top()..=grid.bottom(), border);
        ui.painter().hline(band.x_range(), band.bottom() - 0.5, border);
        // Footer.
        ui.painter().rect_filled(foot, 0.0, p.panel);
        ui.painter().hline(foot.x_range(), foot.top() + 0.5, border);
        let (rows, cols) = (crate::tb_table::fmt_count(n), crate::tb_table::fmt_count(v.table.cols()));
        let mut info = crate::i18n::tf(format!("{rows} dòng × {cols} cột"));
        if v.cut {
            info.push_str("  ·  ");
            info.push_str(crate::i18n::t("File lớn: chỉ hiện phần đầu"));
        }
        let gl = lay(ui, &info, &egui::FontId::proportional(12.0), p.fg2, foot.width() - 24.0);
        ui.painter().galley(egui::pos2(foot.left() + 12.0, cap_top(&gl, foot.center().y, 12.0)), gl, p.fg2);
        if let Some(c) = clicked {
            v.sort = next_sort(v.sort, c);
            v.order = (0..v.table.rows.len() as u32).collect();
            if let Some((c, desc)) = v.sort {
                crate::tb_table::sort_view(&v.table, &mut v.order, c, desc);
            }
            ctx.request_repaint();
        }
    }

    fn diff_ui(&mut self, ui: &mut egui::Ui, p: &Palette, idx: usize, g: usize) {
        let Body::Diff(lines) = &self.docs[idx].body else { return };
        if lines.is_empty() {
            egui::Frame::new().inner_margin(egui::Margin { left: 56, right: 24, top: 14, bottom: 0 }).show(ui, |ui| crate::kit::skeleton(ui, p, 16));
            return;
        }
        let font = egui::FontId::monospace(self.font - 1.0);
        let row_h = ui.fonts_mut(|f| f.row_height(&font)) + 2.0;
        let (add_bg, del_bg) = if p.dark { (Color32::from_rgba_unmultiplied(46, 160, 67, 40), Color32::from_rgba_unmultiplied(248, 81, 73, 40)) } else { (Color32::from_rgb(0xe6, 0xff, 0xec), Color32::from_rgb(0xff, 0xeb, 0xe9)) };
        let nums = diff_numbers(lines);
        let cw = ui.fonts_mut(|f| f.glyph_width(&font, '0'));
        let digits = nums.iter().map(|n| n.0.max(n.1)).max().unwrap_or(0);
        // Two columns of numbers; none for a message.
        let num_w = if digits == 0 { 0.0 } else { digits.to_string().len().max(3) as f32 * cw + 12.0 };
        let wide = 2.0 * num_w + 32.0 + cw * lines.iter().map(|(_, l)| l.chars().map(|c| if c == '\t' { 4 } else { 1 }).sum::<usize>()).max().unwrap_or(0) as f32;
        // Double click or the button: the file, at that line. A deleted file has none.
        let mut open: Option<usize> = None;
        let gone = lines.iter().any(|(k, l)| *k == b'@' && l.contains(" +0,0 "));
        if digits > 0 {
            let count = |sign: u8| lines.iter().zip(&nums).filter(|((k, _), n)| *k == sign && **n != (0, 0)).count();
            let (adds, dels) = (count(b'+'), count(b'-'));
            let x = ui.available_rect_before_wrap().x_range();
            ui.horizontal(|ui| {
                ui.set_height(30.0);
                ui.add_space(14.0);
                ui.label(RichText::new(format!("HEAD → {}", crate::i18n::t("Working tree"))).size(12.0).family(crate::theme::semibold()).color(p.fg2));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.add_space(8.0);
                    ui.spacing_mut().item_spacing.x = 2.0;
                    if !gone && crate::kit::icon_btn(ui, p, "file", crate::i18n::t("Mở file")).clicked() {
                        open = Some(nums.iter().map(|n| n.1).find(|n| *n > 0).unwrap_or(1));
                    }
                    ui.add_space(6.0);
                    ui.label(RichText::new(format!("−{dels}")).size(12.0).color(crate::kit::bad_text(p)));
                    ui.add_space(6.0);
                    ui.label(RichText::new(format!("+{adds}")).size(12.0).color(crate::kit::ok_text(p)));
                });
            });
            ui.painter().hline(x, ui.cursor().top(), egui::Stroke::new(1.0, p.border.gamma_multiply(0.7)));
        }
        // Rows without gaps: the colours of a change are one block.
        ui.spacing_mut().item_spacing.y = 0.0;
        egui::ScrollArea::both().id_salt(("code-diff", self.docs[idx].id, g)).auto_shrink(false).show_rows(ui, row_h, lines.len(), |ui, range| {
            for (i, (k, l)) in lines.iter().enumerate().take(range.end).skip(range.start) {
                let (rect, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width().max(wide), row_h), egui::Sense::click());
                if resp.double_clicked() && !gone {
                    // A removed line has none of its own in the file: the next one that has.
                    open = nums[i..].iter().map(|n| n.1).find(|n| *n > 0);
                }
                let (bg, fg) = match k {
                    b'+' => (add_bg, p.fg),
                    b'-' => (del_bg, p.fg),
                    b'@' => (p.bg2, Color32::from_rgb(0x4f, 0x8c, 0xff)),
                    b'\\' => (Color32::TRANSPARENT, p.fg3),
                    _ => (Color32::TRANSPARENT, p.fg2),
                };
                ui.painter().rect_filled(rect, 0.0, bg);
                for (n, right) in [(nums[i].0, num_w), (nums[i].1, 2.0 * num_w)] {
                    if n > 0 {
                        ui.painter().text(egui::pos2(rect.left() + right, rect.center().y), egui::Align2::RIGHT_CENTER, n.to_string(), font.clone(), p.fg3);
                    }
                }
                ui.painter().text(egui::pos2(rect.left() + 2.0 * num_w + 12.0, rect.center().y), egui::Align2::LEFT_CENTER, l.replace('\t', "    "), font.clone(), fg);
            }
        });
        if let (Some(line), Some(path)) = (open, self.docs[idx].path.clone()) {
            self.focus_group(g);
            let ctx = ui.ctx().clone();
            self.open_file(&ctx, &path, false, Some((line, 1, 0)));
        }
    }

    /// Side by side: HEAD on the left, the open tab (live, unsaved edits included) on the right.
    fn changes_ui(&mut self, ui: &mut egui::Ui, p: &Palette, ctx: &egui::Context, idx: usize, g: usize) {
        let id = self.docs[idx].id;
        let Body::Changes(c) = &self.docs[idx].body else { return };
        let src_id = c.src;
        let Some(si) = self.docs.iter().position(|d| d.id == src_id) else {
            ui.centered_and_justified(|ui| ui.label(RichText::new(crate::i18n::t("File nguồn đã đóng.")).color(p.fg3)));
            return;
        };
        if let Some(e) = &c.error {
            let e = e.clone();
            crate::kit::empty_state(ui, p, "alert", crate::i18n::t("Không so sánh được"), &e, |_| {});
            return;
        }
        let Some(head) = &c.head else {
            egui::Frame::new().inner_margin(egui::Margin { left: 56, right: 24, top: 14, bottom: 0 }).show(ui, |ui| crate::kit::skeleton(ui, p, 16));
            return;
        };
        // Rows follow the live text.
        let key = text_hash(&[head, &self.docs[si].text]);
        // Every key would wait for the rows of a very big difference: those wait for a pause.
        let left = match c.wait {
            _ if key == c.key || c.key == 0 || !c.slow => Duration::ZERO,
            Some((k, t)) if k == key => DIFF_PAUSE.saturating_sub(t.elapsed()),
            _ => DIFF_PAUSE,
        };
        if !left.is_zero() {
            ctx.request_repaint_after(left);
            let Body::Changes(c) = &mut self.docs[idx].body else { return };
            if c.wait.is_none_or(|w| w.0 != key) {
                c.wait = Some((key, Instant::now()));
            }
        } else if key != c.key {
            let new_text = self.docs[si].text.clone();
            let began = Instant::now();
            let Body::Changes(c) = &mut self.docs[idx].body else { return };
            let head = c.head.clone().unwrap_or_default();
            let (a, b): (Vec<&str>, Vec<&str>) = (head.split('\n').collect(), new_text.split('\n').collect());
            c.rows = side_by_side(&a, &b);
            c.starts = change_starts(&c.rows, &a, &b);
            c.wide = a.iter().chain(&b).map(|l| l.chars().map(|c| if c == '\t' { 4 } else { 1 }).sum::<usize>()).max().unwrap_or(0);
            // Opening: show the first change.
            if c.key == 0 {
                c.jump = (!c.starts.is_empty()).then_some(0);
                c.cur = 0;
            }
            c.key = key;
            if c.cur >= c.starts.len() {
                c.cur = 0;
            }
            c.shown = new_text;
            c.wait = None;
            c.slow = began.elapsed() > Duration::from_millis(40);
        }
        let Body::Changes(c) = &self.docs[idx].body else { return };
        let head = c.head.as_deref().unwrap_or("");
        // The text the rows were made from: they may be a moment behind the tab.
        let (a, b): (Vec<&str>, Vec<&str>) = (head.split('\n').collect(), c.shown.split('\n').collect());
        let (mut adds, mut dels) = (0usize, 0usize);
        for r in &c.rows {
            match r.kind(&a, &b) {
                b'+' => adds += 1,
                b'-' => dels += 1,
                b'~' => {
                    adds += 1;
                    dels += 1;
                }
                _ => {}
            }
        }
        if c.starts.is_empty() {
            // Two equal columns say nothing: one message, and the way back to the file.
            let mut back = false;
            crate::kit::empty_state(ui, p, "check", crate::i18n::t("Không có khác biệt"), crate::i18n::t("Nội dung trong tab giống hệt bản ở HEAD."), |ui| {
                back = crate::kit::btn(ui, p, "", crate::i18n::t("Mở file")).clicked();
            });
            if back {
                self.focus_group(g);
                self.active = Some(src_id);
                self.focus_editor(ctx, src_id);
            }
            return;
        }
        let mut step: i32 = 0;
        if self.active == Some(id) && self.fg == g && self.modal.is_none() && self.quick.is_none() {
            ctx.input_mut(|i| {
                if take_key(i, Modifiers::SHIFT, Key::F7) {
                    step = -1;
                } else if take_key(i, Modifiers::NONE, Key::F7) {
                    step = 1;
                }
            });
        }
        let mut open_line: Option<usize> = None;
        let jump = c.jump;
        // Header: the two sides, the counts, previous / next change.
        let full = ui.available_rect_before_wrap();
        let half = (full.width() / 2.0).floor();
        // Two columns of a narrow pane hold a few words each: one under the other there.
        let inline = full.width() < 640.0;
        ui.horizontal(|ui| {
            ui.set_height(30.0);
            ui.spacing_mut().item_spacing.x = 6.0;
            ui.add_space(14.0);
            let work = crate::i18n::t("Working tree");
            let title = |t: &str| RichText::new(t).size(12.0).family(crate::theme::semibold()).color(p.fg2);
            if inline {
                ui.label(title(&format!("HEAD → {work}")));
            } else {
                ui.label(title("HEAD"));
                // Over its own column.
                ui.add_space((full.left() + half + 14.0 - ui.cursor().left()).max(8.0));
                ui.label(title(work));
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.add_space(8.0);
                ui.spacing_mut().item_spacing.x = 2.0;
                if crate::kit::icon_btn(ui, p, "arrow-down", crate::i18n::t("Thay đổi kế tiếp (F7)")).clicked() {
                    step = 1;
                }
                if crate::kit::icon_btn(ui, p, "arrow-up", crate::i18n::t("Thay đổi trước (Shift+F7)")).clicked() {
                    step = -1;
                }
                ui.add_space(6.0);
                ui.label(RichText::new(format!("−{dels}")).size(12.0).color(crate::kit::bad_text(p)));
                ui.add_space(6.0);
                ui.label(RichText::new(format!("+{adds}")).size(12.0).color(crate::kit::ok_text(p)));
            });
        });
        ui.painter().hline(full.x_range(), ui.cursor().top(), egui::Stroke::new(1.0, p.border.gamma_multiply(0.7)));
        let font = egui::FontId::monospace(self.font - 1.0);
        // The text's own size, so number and text sit on one line.
        let num_font = font.clone();
        let row_h = ui.fonts_mut(|f| f.row_height(&font)) + 3.0;
        let (add_bg, del_bg, add_strong, del_strong) = if p.dark {
            (Color32::from_rgba_unmultiplied(46, 160, 67, 34), Color32::from_rgba_unmultiplied(248, 81, 73, 34), Color32::from_rgb(0x3f, 0xb9, 0x50), Color32::from_rgb(0xe5, 0x53, 0x4b))
        } else {
            (Color32::from_rgb(0xe6, 0xff, 0xec), Color32::from_rgb(0xff, 0xeb, 0xe9), Color32::from_rgb(0x1a, 0x7f, 0x37), Color32::from_rgb(0xcf, 0x22, 0x2e))
        };
        let (add_mark, del_mark) = if p.dark { (Color32::from_rgba_unmultiplied(46, 160, 67, 90), Color32::from_rgba_unmultiplied(248, 81, 73, 90)) } else { (Color32::from_rgb(0xab, 0xf2, 0xbc), Color32::from_rgb(0xff, 0xc4, 0xc0)) };
        let tabs = |s: &str| s.replace('\t', "    ");
        let digits = a.len().max(b.len()).to_string().len().max(3) as f32;
        let num_w = 14.0 + digits * font.size * 0.56;
        // The other side of a changed line, for the one-column view.
        let changed: Vec<DRow> = if inline { c.rows.iter().filter(|r| r.kind(&a, &b) == b'~').copied().collect() } else { vec![] };
        let (lines, starts) = if inline { inline_rows(&c.rows, &a, &b) } else { (vec![], vec![]) };
        let (total, starts) = if inline { (lines.len(), &starts) } else { (c.rows.len(), &c.starts) };
        // Long lines: both sides scroll sideways together (Shift + wheel, or a touchpad).
        let cw = ui.fonts_mut(|f| f.glyph_width(&font, '0'));
        let text_x = if inline { 2.0 * num_w + 18.0 } else { num_w + 18.0 };
        let text_w = if inline { full.width() } else { half } - text_x;
        let dx = if ui.rect_contains_pointer(full) { ui.input(|i| i.smooth_scroll_delta.x) } else { 0.0 };
        let x_off = (c.x - dx).clamp(0.0, (c.wide as f32 * cw + 40.0 - text_w).max(0.0));
        // Rows without gaps: they cut the middle line and the colours into dashes.
        ui.spacing_mut().item_spacing.y = 0.0;
        if !inline {
            ui.painter().vline(full.left() + half + 0.5, egui::Rangef::new(ui.cursor().top(), full.bottom()), egui::Stroke::new(1.0, p.border.gamma_multiply(0.7)));
        }
        let mut sa = egui::ScrollArea::vertical().id_salt(("code-changes", id, g)).auto_shrink(false);
        if let Some(r) = jump.and_then(|k| starts.get(k)).copied() {
            sa = sa.vertical_scroll_offset((r as f32 * row_h - full.height() / 3.0).max(0.0));
        }
        let rows = &c.rows;
        sa.show_rows(ui, row_h, total, |ui, range| {
            for i in range {
                if inline {
                    let (k, old, new) = lines[i];
                    let (rect, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), row_h), egui::Sense::click());
                    let (bg, strong, sign) = match k {
                        b'-' => (del_bg, del_strong, "−"),
                        b'+' => (add_bg, add_strong, "+"),
                        _ => (Color32::TRANSPARENT, p.fg3, ""),
                    };
                    let (painter, cy) = (ui.painter(), rect.center().y);
                    painter.rect_filled(rect, 0.0, bg);
                    for (n, right) in [(old, num_w - 6.0), (new, 2.0 * num_w - 6.0)] {
                        if let Some(n) = n {
                            painter.text(egui::pos2(rect.left() + right, cy), egui::Align2::RIGHT_CENTER, (n + 1).to_string(), num_font.clone(), strong);
                        }
                    }
                    painter.text(egui::pos2(rect.left() + 2.0 * num_w + 4.0, cy), egui::Align2::LEFT_CENTER, sign, font.clone(), strong);
                    let text = new.map(|n| b[n]).or(old.map(|n| a[n])).unwrap_or("");
                    let clip = egui::Rect::from_min_max(egui::pos2(rect.left() + text_x - 1.0, rect.top()), rect.max).intersect(ui.clip_rect());
                    let twin = match k {
                        b'-' => changed.binary_search_by_key(&old, |r| r.old).ok(),
                        b'+' => changed.binary_search_by_key(&new, |r| r.new).ok(),
                        _ => None,
                    };
                    let part = twin.and_then(|i| changed[i].old.zip(changed[i].new)).and_then(|(o, n)| changed_part(&tabs(a[o]), &tabs(b[n]))).map(|(o, n)| if k == b'-' { (o, del_mark) } else { (n, add_mark) });
                    diff_line(&painter.with_clip_rect(clip), rect.left() + text_x - x_off, cy, tabs(text), &font, if k == b' ' { p.fg2 } else { p.fg }, part);
                    if resp.double_clicked() {
                        // A removed line has no line of its own in the file: the next one that has.
                        open_line = new.or_else(|| lines[i..].iter().find_map(|l| l.2)).map(|n| n + 1);
                    }
                    continue;
                }
                let r = &rows[i];
                let (rect, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), row_h), egui::Sense::click());
                let k = r.kind(&a, &b);
                let mid = full.left() + half;
                let part = r.old.zip(r.new).filter(|_| k == b'~').and_then(|(o, n)| changed_part(&tabs(a[o]), &tabs(b[n])));
                let sides = [
                    (egui::Rect::from_min_max(rect.min, egui::pos2(mid, rect.bottom())), r.old.map(|i| (i, a[i])), matches!(k, b'-' | b'~'), del_bg, del_strong, "−", part.map(|x| (x.0, del_mark))),
                    (egui::Rect::from_min_max(egui::pos2(mid + 1.0, rect.top()), rect.max), r.new.map(|i| (i, b[i])), matches!(k, b'+' | b'~'), add_bg, add_strong, "+", part.map(|x| (x.1, add_mark))),
                ];
                for (sr, line, marked, bg, strong, sign, part) in sides {
                    let painter = ui.painter().with_clip_rect(sr.intersect(ui.clip_rect()));
                    match line {
                        None => {
                            // Nothing on this side: a quiet filler.
                            painter.rect_filled(sr, 0.0, p.bg2.gamma_multiply(if p.dark { 0.6 } else { 0.8 }));
                        }
                        Some((i, text)) => {
                            if marked {
                                painter.rect_filled(sr, 0.0, bg);
                                painter.text(egui::pos2(sr.left() + num_w + 4.0, sr.center().y), egui::Align2::LEFT_CENTER, sign, font.clone(), strong);
                            }
                            painter.text(egui::pos2(sr.left() + num_w - 6.0, sr.center().y), egui::Align2::RIGHT_CENTER, (i + 1).to_string(), num_font.clone(), if marked { strong.gamma_multiply(0.9) } else { p.fg3 });
                            let clip = egui::Rect::from_min_max(egui::pos2(sr.left() + text_x - 1.0, sr.top()), sr.max).intersect(ui.clip_rect());
                            diff_line(&painter.with_clip_rect(clip), sr.left() + text_x - x_off, sr.center().y, tabs(text), &font, if marked { p.fg } else { p.fg2 }, part);
                        }
                    }
                }
                if resp.double_clicked() {
                    // A removed line has no line of its own in the file: the next one that has.
                    open_line = r.new.or_else(|| rows[i..].iter().find_map(|l| l.new)).map(|n| n + 1);
                }
            }
        });
        // Write back: next / previous change, or a double click opens the file there.
        let Body::Changes(c) = &mut self.docs[idx].body else { return };
        c.jump = None;
        c.x = x_off;
        if step != 0 && !c.starts.is_empty() {
            let n = c.starts.len() as i32;
            c.cur = ((c.cur as i32 + step).rem_euclid(n)) as usize;
            c.jump = Some(c.cur);
            ctx.request_repaint();
        }
        if let Some(l) = open_line {
            self.focus_group(g);
            self.active = Some(src_id);
            if let Some(d) = self.doc_mut(src_id) {
                let ch = char_at_line(&d.text, l, 1);
                d.reveal = Some((ch, ch, true));
            }
        }
    }

    fn editor_ui(&mut self, ui: &mut egui::Ui, p: &Palette, ctx: &egui::Context, idx: usize, g: usize) {
        let font = egui::FontId::monospace(self.font);
        let row_h = ui.fonts_mut(|f| f.row_height(&font));
        let wrap = self.wrap;
        let mm_w = self.minimap_w();
        // Programmatic selection, scrolling and the find bar belong to the focused group (a
        // popped-out document's window is the only one showing it).
        let main_fg = g == self.fg;
        let is_fg = main_fg || g == POP_G;
        if self.docs[idx].text.is_empty() || self.demo_multi.is_none() || !main_fg {
        } else if let Some(w) = self.demo_multi.take() {
            let d = &mut self.docs[idx];
            let hits: Vec<usize> = d.text.match_indices(&w).take(4).map(|(b, _)| char_of(&d.text, b)).collect();
            let n = w.chars().count();
            if let Some((last, rest)) = hits.split_last() {
                d.extra = rest.iter().map(|&a| (a, a + n)).collect();
                d.reveal = Some((*last, last + n, true));
            }
        }
        let doc = &mut self.docs[idx];
        let ed_id = ed_key(doc.id, g);
        let lines = doc.line_count();
        let gutter_w = 30.0 + 8.0 * (self.font / 13.0) * lines.to_string().len().max(3) as f32;

        // Our keys (line commands, multi-cursor, bracket pairs, indent, auto-indent) before the
        // TextEdit sees them, and only while the editor has the keyboard.
        let mut keyed = false;
        // Ctrl+K went to the palette: once it is gone (something else had the keyboard, now
        // nothing has), the editor takes the keyboard back. A click anywhere decides instead.
        if let (Some((rid, seen)), true) = (self.refocus, main_fg) {
            let focused = ctx.memory(|m| m.focused());
            if rid != doc.id || ctx.input(|i| i.pointer.any_pressed()) || focused == Some(ed_id) {
                self.refocus = None;
            } else if focused.is_some() {
                self.refocus = Some((rid, true));
            } else if seen {
                ui.memory_mut(|m| m.request_focus(ed_id));
                self.refocus = None;
            }
        }
        // Ctrl+K opens the app's palette in the main window only.
        if main_fg && ui.memory(|m| m.has_focus(ed_id)) && ctrl_k_guard(ctx, ed_id) {
            self.refocus = Some((doc.id, false));
        }
        if ui.memory(|m| m.has_focus(ed_id)) {
            keyed |= line_clip_keys(ctx, ed_id, doc);
            keyed |= line_keys(ctx, ed_id, doc);
            keyed |= multi_keys(ctx, ed_id, doc);
            keyed |= pair_keys(ctx, ed_id, doc);
            keyed |= editor_keys(ctx, ed_id, doc);
        }
        let has_focus = ui.memory(|m| m.has_focus(ed_id));
        let follow = if is_fg || has_focus { std::mem::take(&mut doc.follow) } else { false };
        let alt_down = ctx.input(|i| i.modifiers.alt);
        let prev_primary = egui::TextEdit::load_state(ctx, ed_id).and_then(|s| s.cursor.char_range()).map(|r| (r.secondary.index.0, r.primary.index.0));
        let (menu_press, menu_down) = ctx.input(|i| (i.pointer.secondary_pressed(), i.pointer.secondary_down() || i.pointer.secondary_released()));
        let demo_menu = self.demo_menu && main_fg;
        let mut picked: Option<EdMenu> = None;
        let full = ui.available_rect_before_wrap();
        let ed_rect = egui::Rect::from_min_max(full.min, egui::pos2(full.right() - mm_w, full.bottom()));
        let mm_jump = match self.mm_scroll {
            Some((mg, y)) if mg == g => {
                self.mm_scroll = None;
                Some(y)
            }
            _ => None,
        };
        // The find bar floats over the top: the text starts under it, and what is in view stays put
        // when the bar comes, goes or grows a row.
        let pad = self.find.as_ref().filter(|_| is_fg).map_or(0.0, |f| find_bar_room(find_bar_sizes(full.width() - mm_w).3, f.replace, ui.spacing().item_spacing.y));
        let pad_id = ed_id.with("find-pad");
        let (old_pad, old_off): (f32, f32) = ctx.data(|d| d.get_temp(pad_id)).unwrap_or((0.0, 0.0));
        let pad_jump = (pad != old_pad && old_off > 0.5).then(|| (old_off + pad - old_pad).max(0.0));
        let mut sa_out = None;
        // Programmatic selection (open at a line, find, go to line).
        let reveal = if is_fg { doc.reveal.take() } else { None };
        if let Some((a, b, focus)) = reveal {
            let mut st = egui::TextEdit::load_state(ctx, ed_id).unwrap_or_default();
            st.cursor.set_char_range(Some(CCursorRange::two(CCursor::new(a), CCursor::new(b))));
            egui::TextEdit::store_state(ctx, ed_id, st);
            if focus {
                ui.memory_mut(|m| m.request_focus(ed_id));
            }
        }
        let find_ranges: Vec<(usize, usize)> = self.find.as_ref().filter(|_| is_fg).map(|f| f.matches.clone()).unwrap_or_default();
        let find_cur = self.find.as_ref().map(|f| f.cur);
        // Find in selection: its lines are shaded.
        let find_scope = self.find.as_ref().filter(|f| is_fg && f.scope_doc == Some(doc.id) && f.scope.is_some()).and_then(|f| f.shade);
        // Sticky scroll uses the symbols the breadcrumbs found (same text, same cache).
        let doc_id = doc.id;
        let sticky_syms: &[Sym] = if self.sticky { self.crumb_syms.iter().find(|c| c.0 == doc_id).map(|c| c.2.as_slice()).unwrap_or(&[]) } else { &[] };
        let mut sticky_jump: Option<usize> = None;
        let Doc { text, hl, ver, lang, gutter, dirty, saved, edited, preview, pos, last_cursor, extra, path, .. } = doc;
        let ver0 = *ver;
        let lang = *lang;
        let (dark, fg) = (p.dark, p.fg);
        let mut changed = false;
        let mut cursor_rect = None;
        ui.scope_builder(egui::UiBuilder::new().max_rect(ed_rect), |ui| {
        let mut sa = egui::ScrollArea::both().id_salt(("code-scroll", ed_id)).auto_shrink(false);
        if let Some(y) = mm_jump.or(pad_jump) {
            sa = sa.vertical_scroll_offset(y);
        }
        let sa_o = sa.show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            ui.add_space(pad);
            let bg_slot = ui.painter().add(egui::Shape::Noop);
            let font2 = font.clone();
            // The first layout of a frame is of the text as it came in (version `ver0`); a later one
            // follows an edit the TextEdit just made, so that one compares the text.
            let mut first = true;
            let mut layouter = |ui: &egui::Ui, buf: &dyn egui::TextBuffer, wrap_w: f32| {
                let mut job = if std::mem::take(&mut first) { hl.get_versioned(ver0, buf.as_str(), lang, dark, fg, &font2) } else { hl.get(buf.as_str(), lang, dark, fg, &font2) };
                job.wrap.max_width = if wrap { wrap_w } else { f32::INFINITY };
                ui.fonts_mut(|f| f.layout_job(job))
            };
            let avail = ui.available_size() - egui::vec2(gutter_w + 10.0, 0.0);
            let out = ui
                .horizontal_top(|ui| {
                    ui.spacing_mut().item_spacing.x = 0.0;
                    ui.add_space(gutter_w + 10.0);
                    egui::TextEdit::multiline(text)
                        .id(ed_id)
                        .font(font.clone())
                        .code_editor()
                        // On the frame: egui ignores `.margin` once a frame is set.
                        .frame(egui::Frame::NONE.inner_margin(egui::Margin { left: 0, right: 20, top: 6, bottom: 6 }))
                        .desired_width(if wrap { avail.x } else { f32::INFINITY })
                        .min_size(avail)
                        .lock_focus(true)
                        .layouter(&mut layouter)
                        .show(ui)
                })
                .inner;
            changed = out.response.changed();
            // The TextEdit changed the text at its own cursor (undo, redo, Ctrl+Backspace): the
            // extra ones point into the old text.
            if changed {
                extra.clear();
            }
            // Alt+click adds a cursor; a plain click drops the extra ones.
            if out.response.hovered() && ctx.input(|i| i.pointer.primary_pressed()) {
                if alt_down {
                    if let Some(p0) = prev_primary {
                        if !extra.contains(&p0) {
                            extra.push(p0);
                        }
                    }
                } else {
                    extra.clear();
                }
            }
            // egui's caret follows the right button as it does the left one: a selection clicked
            // in stays for the menu, and elsewhere the caret goes there without selecting.
            let mut cursor_range = out.cursor_range;
            let hold_id = ed_id.with("menu-sel");
            if menu_press {
                let keep = cursor_range.filter(|_| out.response.hovered()).map(|r| {
                    let at = r.primary.index.0;
                    let inside = |(a, h): (usize, usize)| a != h && (a.min(h)..=a.max(h)).contains(&at);
                    match prev_primary.filter(|s| inside(*s) || extra.iter().any(|e| inside(*e))) {
                        Some(s) => s,
                        None => {
                            extra.clear();
                            (at, at)
                        }
                    }
                });
                ctx.data_mut(|d| d.insert_temp(hold_id, keep));
            }
            if menu_down {
                if let Some((a, h)) = ctx.data(|d| d.get_temp::<Option<(usize, usize)>>(hold_id)).flatten() {
                    set_sel(ctx, ed_id, a, h);
                    cursor_range = Some(CCursorRange::two(CCursor::new(a), CCursor::new(h)));
                }
            }
            let mut menu = egui::Popup::context_menu(&out.response);
            if demo_menu {
                menu = menu.open(true).at_position(out.galley_pos + egui::vec2(120.0, 60.0));
            }
            menu.show(|ui| {
                ui.set_min_width(250.0);
                let mut item = |ui: &mut egui::Ui, label: &str, key: &str, act: EdMenu| {
                    if ui.add(egui::Button::new(label).shortcut_text(key)).clicked() {
                        picked = Some(act);
                        ui.close();
                    }
                };
                item(ui, crate::i18n::t("Cắt"), "Ctrl+X", EdMenu::Clip(egui::ViewportCommand::RequestCut));
                item(ui, crate::i18n::t("Sao chép"), "Ctrl+C", EdMenu::Clip(egui::ViewportCommand::RequestCopy));
                item(ui, crate::i18n::t("Dán"), "Ctrl+V", EdMenu::Clip(egui::ViewportCommand::RequestPaste));
                item(ui, crate::i18n::t("Chọn tất cả"), "Ctrl+A", EdMenu::SelectAll);
                ui.separator();
                item(ui, crate::i18n::t("Bật/tắt comment dòng"), "Ctrl+/", EdMenu::Run(Cmd::Comment));
                // The rest works in the main window: its panes, its lists.
                if g != POP_G {
                    item(ui, crate::i18n::t("Đi tới symbol tại con trỏ"), "F12", EdMenu::Run(Cmd::GotoSymbol));
                    item(ui, crate::i18n::t("Tìm trong thư mục"), "Ctrl+Shift+F", EdMenu::Run(Cmd::Search));
                }
                if path.is_some() {
                    ui.separator();
                    if g != POP_G {
                        item(ui, crate::i18n::t("Mở thay đổi (so với HEAD)"), "", EdMenu::Run(Cmd::OpenChanges));
                    }
                    item(ui, crate::i18n::t("Sao chép đường dẫn kèm số dòng"), "", EdMenu::Run(Cmd::CopyPos));
                }
            });
            let clip = ui.clip_rect();
            let galley = &out.galley;
            let gp = out.galley_pos;
            // Current line, find matches: painted under the text.
            let mut under = vec![];
            if let Some(cr) = cursor_range {
                let c = galley.pos_from_cursor(cr.primary).translate(gp.to_vec2());
                cursor_rect = Some(c);
                if follow {
                    // Clear of the gutter, which is painted over the left edge.
                    ui.scroll_to_rect(egui::Rect::from_min_max(egui::pos2(c.left() - gutter_w - 10.0, c.top()), egui::pos2(c.right() + 8.0, c.top() + row_h)), None);
                }
                if out.response.has_focus() || cr.primary.index == cr.secondary.index {
                    let line = egui::Rect::from_min_max(egui::pos2(clip.left(), c.top()), egui::pos2(clip.right(), c.top() + row_h));
                    under.push(egui::Shape::rect_filled(line, 0.0, if dark { Color32::from_white_alpha(9) } else { Color32::from_black_alpha(9) }));
                }
                let (a, b) = (cr.primary.index.0, cr.secondary.index.0);
                if is_fg || has_focus {
                    *last_cursor = Some((a, b));
                }
            }
            if let Some((a, b)) = find_scope {
                // Made by the find bar (`Find::update_shade`), not counted here every frame.
                let ra = galley.pos_from_cursor(CCursor::new(a)).translate(gp.to_vec2());
                let rb = galley.pos_from_cursor(CCursor::new(b)).translate(gp.to_vec2());
                let r = egui::Rect::from_min_max(egui::pos2(clip.left(), ra.top()), egui::pos2(clip.right(), rb.top() + row_h)).intersect(clip);
                if r.is_positive() {
                    under.push(egui::Shape::rect_filled(r, 0.0, if dark { Color32::from_rgba_unmultiplied(0x4c, 0x8b, 0xf5, 22) } else { Color32::from_rgba_unmultiplied(0x1a, 0x6f, 0xe0, 18) }));
                }
            }
            if !find_ranges.is_empty() {
                let top = galley.cursor_from_pos(egui::vec2(0.0, clip.top() - gp.y - row_h)).index.0;
                let bot = galley.cursor_from_pos(egui::vec2(f32::INFINITY, clip.bottom() - gp.y + row_h)).index.0;
                let first = find_ranges.partition_point(|r| r.1 < top);
                for (k, (a, b)) in find_ranges.iter().enumerate().skip(first) {
                    if *a > bot {
                        break;
                    }
                    let ra = galley.pos_from_cursor(CCursor::new(*a)).translate(gp.to_vec2());
                    let rb = galley.pos_from_cursor(CCursor::new(*b)).translate(gp.to_vec2());
                    if (ra.top() - rb.top()).abs() < 1.0 {
                        let r = egui::Rect::from_min_max(ra.min, egui::pos2(rb.max.x.max(ra.min.x + 2.0), ra.min.y + row_h));
                        let cur = Some(k) == find_cur;
                        under.push(egui::Shape::rect_filled(r, 2.0, if cur { Color32::from_rgba_unmultiplied(0xf2, 0x9e, 0x4c, if dark { 150 } else { 170 }) } else { Color32::from_rgba_unmultiplied(0xea, 0x5c, 0x00, if dark { 60 } else { 55 }) }));
                    }
                }
            }
            // The selected word's other places, and the bracket pair at the caret.
            if let Some(cr) = cursor_range {
                let (h, a) = (cr.primary.index.0, cr.secondary.index.0);
                let top = galley.cursor_from_pos(egui::vec2(0.0, clip.top() - gp.y - row_h)).index.0;
                let bot = galley.cursor_from_pos(egui::vec2(f32::INFINITY, clip.bottom() - gp.y + row_h)).index.0;
                let one_row = |s: usize, e: usize| {
                    let ra = galley.pos_from_cursor(CCursor::new(s)).translate(gp.to_vec2());
                    let rb = galley.pos_from_cursor(CCursor::new(e)).translate(gp.to_vec2());
                    ((ra.top() - rb.top()).abs() < 1.0).then(|| egui::Rect::from_min_max(ra.min, egui::pos2(rb.max.x.max(ra.min.x + 2.0), ra.min.y + row_h)))
                };
                if h != a && text.len() <= 4 << 20 {
                    let fill = if dark { Color32::from_white_alpha(28) } else { Color32::from_black_alpha(22) };
                    for (s, e) in occurrences(text, (a, h), 5000) {
                        if e >= top && s <= bot {
                            if let Some(r) = one_row(s, e) {
                                under.push(egui::Shape::rect_filled(r, 2.0, fill));
                            }
                        }
                    }
                } else if h == a {
                    if let Some((x, y)) = match_bracket(text, h) {
                        let fill = if dark { Color32::from_white_alpha(18) } else { Color32::from_black_alpha(12) };
                        for c in [x, y] {
                            if let Some(r) = one_row(c, c + 1) {
                                under.push(egui::Shape::Rect(egui::epaint::RectShape::new(r, 2.0, fill, egui::Stroke::new(1.0, p.fg3), egui::StrokeKind::Inside)));
                            }
                        }
                    }
                }
            }
            // Extra cursors: selection under the text, caret on top.
            let mut carets = vec![];
            // Thousands of cursors: only those in view are placed.
            let view = if extra.is_empty() { (0, 0) } else { (galley.cursor_from_pos(egui::vec2(0.0, clip.top() - gp.y - row_h)).index.0, galley.cursor_from_pos(egui::vec2(f32::INFINITY, clip.bottom() - gp.y + row_h)).index.0) };
            for &(a, b) in extra.iter() {
                let (lo, hi) = (a.min(b), a.max(b));
                if hi < view.0 || lo > view.1 {
                    continue;
                }
                let ra = galley.pos_from_cursor(CCursor::new(lo)).translate(gp.to_vec2());
                let rb = galley.pos_from_cursor(CCursor::new(hi)).translate(gp.to_vec2());
                if lo != hi && (ra.top() - rb.top()).abs() < 1.0 {
                    under.push(egui::Shape::rect_filled(egui::Rect::from_min_max(ra.min, egui::pos2(rb.max.x, ra.min.y + row_h)), 2.0, p.accent.gamma_multiply(0.28)));
                }
                let c = galley.pos_from_cursor(CCursor::new(b)).translate(gp.to_vec2());
                carets.push(egui::Shape::line_segment([egui::pos2(c.left(), c.top()), egui::pos2(c.left(), c.top() + row_h)], egui::Stroke::new(2.0, p.accent)));
            }
            ui.painter().set(bg_slot, egui::Shape::Vec(under));
            ui.painter().extend(carets);

            // Gutter: fixed at the left edge, over horizontally scrolled text.
            let g_rect = egui::Rect::from_min_max(egui::pos2(clip.left(), clip.top()), egui::pos2(clip.left() + gutter_w, clip.bottom()));
            let painter = ui.painter();
            painter.rect_filled(g_rect, 0.0, p.bg);
            let cur_line = cursor_range.map(|cr| galley.layout_from_cursor(cr.primary));
            // The code's own size: a smaller one has another baseline, so numbers and text were not level.
            let num_font = font.clone();
            let mut line = 1usize;
            let mut new_line = true;
            let mut line_rows: Vec<(f32, f32)> = Vec::with_capacity(lines);
            let cur_row = cur_line.map(|c| c.row);
            let mut cur_line_no = 0;
            for (ri, row) in galley.rows.iter().enumerate() {
                let r = row.rect().translate(gp.to_vec2());
                if new_line {
                    line_rows.push((r.top(), r.top() + row_h));
                    if r.bottom() >= clip.top() && r.top() <= clip.bottom() {
                        let is_cur = cur_row.is_some_and(|cr| {
                            // The cursor's line: the logical line containing its row.
                            let mut k = cr;
                            while k > 0 && !galley.rows[k - 1].ends_with_newline {
                                k -= 1;
                            }
                            k == ri
                        });
                        if is_cur {
                            cur_line_no = line;
                        }
                        painter.text(egui::pos2(g_rect.right() - 14.0, r.top()), egui::Align2::RIGHT_TOP, line.to_string(), num_font.clone(), if is_cur { p.fg } else { p.fg3 });
                    }
                } else if let Some(last) = line_rows.last_mut() {
                    last.1 = r.top() + row_h;
                }
                new_line = row.ends_with_newline;
                if row.ends_with_newline {
                    line += 1;
                }
            }
            let _ = cur_line_no;
            // Git change bars.
            for [kind, start, n] in gutter.iter().copied() {
                let x = g_rect.right() - 6.0;
                if kind == 2 {
                    if let Some((t, _)) = line_rows.get(start.saturating_sub(1) as usize) {
                        let y = *t;
                        painter.add(egui::Shape::convex_polygon(vec![egui::pos2(x - 3.0, y - 4.0), egui::pos2(x + 3.0, y), egui::pos2(x - 3.0, y + 4.0)], Color32::from_rgb(0xe5, 0x53, 0x4b), egui::Stroke::NONE));
                    }
                    continue;
                }
                let (a, b) = (start.saturating_sub(1) as usize, (start + n).saturating_sub(1) as usize);
                if let (Some(t), Some(bt)) = (line_rows.get(a), line_rows.get(b.saturating_sub(1).max(a))) {
                    let r = egui::Rect::from_min_max(egui::pos2(x - 1.5, t.0), egui::pos2(x + 1.5, bt.1));
                    painter.rect_filled(r, 0.0, if kind == 0 { Color32::from_rgb(0x3f, 0xb9, 0x50) } else { Color32::from_rgb(0x4f, 0x8c, 0xff) });
                }
            }
            painter.vline(g_rect.right() - 0.5, g_rect.y_range(), egui::Stroke::new(1.0, p.border.gamma_multiply(0.5)));
            // Sticky scroll: the headers of the scopes the top line is in, pinned over the text.
            let first = line_rows.partition_point(|r| r.1 <= clip.top() + 1.0) + 1;
            if !sticky_syms.is_empty() && first > 1 {
                let spans = line_spans(text);
                let t: &str = text;
                let line_text = |l: usize| spans.get(l.wrapping_sub(1)).map(|&(s, e, _)| &t[s..e]).unwrap_or("");
                let heads = sticky_headers(sticky_syms, line_text, first, 4, lang == Lang::Markdown);
                if !heads.is_empty() {
                    let band = egui::Rect::from_min_size(clip.left_top(), egui::vec2(clip.width(), row_h * heads.len() as f32));
                    painter.rect_filled(band, 0.0, p.bg);
                    let tab = " ".repeat(4);
                    for (k, s) in heads.iter().enumerate() {
                        let r = egui::Rect::from_min_size(egui::pos2(clip.left(), clip.top() + k as f32 * row_h), egui::vec2(clip.width(), row_h));
                        let resp = ui.interact(r, ed_id.with(("sticky", k)), egui::Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
                        if resp.hovered() {
                            painter.rect_filled(r, 0.0, p.bg3.gamma_multiply(0.7));
                        }
                        if resp.clicked() {
                            sticky_jump = Some(s.line);
                        }
                        painter.text(egui::pos2(g_rect.right() - 14.0, r.center().y), egui::Align2::RIGHT_CENTER, s.line.to_string(), num_font.clone(), p.fg3);
                        let body = line_text(s.line).replace('\t', &tab);
                        let tp = painter.with_clip_rect(egui::Rect::from_min_max(egui::pos2(g_rect.right() + 1.0, r.top()), r.max));
                        tp.text(egui::pos2(gp.x, r.center().y), egui::Align2::LEFT_CENTER, body, font.clone(), p.fg);
                    }
                    painter.hline(band.x_range(), band.bottom() - 0.5, egui::Stroke::new(1.0, p.border));
                    painter.rect_filled(egui::Rect::from_min_size(egui::pos2(band.left(), band.bottom()), egui::vec2(band.width(), 3.0)), 0.0, if dark { Color32::from_black_alpha(60) } else { Color32::from_black_alpha(18) });
                }
            }
            if let Some((a, b, _)) = reveal {
                let ra = galley.pos_from_cursor(CCursor::new(a)).translate(gp.to_vec2());
                let rb = galley.pos_from_cursor(CCursor::new(b)).translate(gp.to_vec2());
                // Scroll vertically to center it; horizontally only when it is out of view.
                let target = ra.union(rb);
                let x = if target.left() < clip.left() + gutter_w || target.right() > clip.right() { target.expand2(egui::vec2(60.0, 0.0)).x_range() } else { clip.x_range() };
                // In view already (clear of the find bar and the pinned headers): the page stays still.
                let top = pad.max(if sticky_syms.is_empty() { 0.0 } else { 4.0 * row_h });
                let seen = target.top() >= clip.top() + top && target.bottom() <= clip.bottom() - row_h;
                let y = if seen { clip.y_range() } else { target.expand2(egui::vec2(0.0, row_h * 2.0)).y_range() };
                ui.scroll_to_rect(egui::Rect::from_x_y_ranges(x, y), Some(egui::Align::Center));
            }
        });
        sa_out = Some((sa_o.state.clamped_offset(), sa_o.content_size, sa_o.inner_rect));
        });
        let _ = cursor_rect;
        if let Some((off, ..)) = &sa_out {
            ctx.data_mut(|d| d.insert_temp(pad_id, (pad, off.y)));
        }
        if let (true, Some((off, content, inner))) = (mm_w > 0.0, sa_out) {
            let mm = egui::Rect::from_min_max(egui::pos2(full.right() - mm_w, full.top()), full.max);
            let resp = ui.interact(mm, ed_id.with("minimap"), egui::Sense::click_and_drag());
            let painter = ui.painter_at(mm);
            painter.rect_filled(mm, 0.0, p.bg);
            painter.vline(mm.left() + 0.5, mm.y_range(), egui::Stroke::new(1.0, p.border.gamma_multiply(0.5)));
            let scale = ((mm.height() - 8.0) / lines as f32).min(3.0);
            let map_h = scale * lines as f32;
            let top = mm.top() + 4.0;
            // Viewport band.
            let total = content.y.max(1.0);
            let vt = top + off.y / total * map_h;
            let vh = (inner.height() / total * map_h).max(8.0);
            let band = egui::Rect::from_min_max(egui::pos2(mm.left() + 1.0, vt), egui::pos2(mm.right(), vt + vh));
            painter.rect_filled(band, 0.0, if resp.hovered() || resp.dragged() { p.fg.gamma_multiply(0.12) } else { p.fg.gamma_multiply(0.07) });
            // Lines as thin bars: indent and length, one in every `step` when they do not fit.
            let step = (1.0 / scale).ceil().max(1.0) as usize;
            let bar_h = (scale * 0.7).clamp(1.0, 2.0);
            let ink = p.fg2.gamma_multiply(0.8);
            for (i, l) in text.split('\n').enumerate().step_by(step) {
                let y = top + i as f32 * scale;
                let lead = l.chars().take_while(|c| c.is_whitespace()).map(|c| if c == '\t' { 4 } else { 1 }).sum::<usize>();
                let len = l.trim().chars().count();
                if len == 0 {
                    continue;
                }
                let x0 = (mm.left() + 6.0 + lead as f32 * 0.8).min(mm.right() - 4.0);
                let x1 = (x0 + len as f32 * 0.8).min(mm.right() - 4.0);
                painter.rect_filled(egui::Rect::from_min_max(egui::pos2(x0, y), egui::pos2(x1, y + bar_h)), 0.0, ink);
            }
            // Git changes and find matches on the edges.
            for [kind, start, n] in gutter.iter().copied() {
                let c = match kind {
                    0 => Color32::from_rgb(0x3f, 0xb9, 0x50),
                    1 => Color32::from_rgb(0x4f, 0x8c, 0xff),
                    _ => Color32::from_rgb(0xe5, 0x53, 0x4b),
                };
                let y0 = top + start.saturating_sub(1) as f32 * scale;
                painter.rect_filled(egui::Rect::from_min_max(egui::pos2(mm.left() + 1.0, y0), egui::pos2(mm.left() + 3.5, y0 + (n.max(1) as f32 * scale).max(2.0))), 0.0, c);
            }
            if !find_ranges.is_empty() {
                let mut li = 0usize;
                let mut last_b = 0usize;
                let mut last_line = usize::MAX;
                let mut last_c = 0usize;
                for (a, _) in find_ranges.iter().take(5000) {
                    // From the last match on (they are in order): from the top each time was
                    // quadratic, every frame, on a big file with many matches.
                    if *a < last_c {
                        continue;
                    }
                    let b = last_b + byte_of(&text[last_b..], *a - last_c);
                    li += text[last_b..b].bytes().filter(|x| *x == b'\n').count();
                    (last_b, last_c) = (b, *a);
                    if li != last_line {
                        last_line = li;
                        let y = top + li as f32 * scale;
                        painter.rect_filled(egui::Rect::from_min_max(egui::pos2(mm.right() - 5.0, y), egui::pos2(mm.right() - 1.0, y + scale.max(2.0))), 0.0, Color32::from_rgb(0xf2, 0x9e, 0x4c));
                    }
                }
            }
            if resp.dragged() || resp.clicked() {
                if let Some(pt) = resp.interact_pointer_pos() {
                    let frac = ((pt.y - top) / map_h.max(1.0)).clamp(0.0, 1.0);
                    self.mm_scroll = Some((g, (frac * total - inner.height() / 2.0).max(0.0)));
                    ctx.request_repaint();
                }
            }
        }
        if let Some((a, b)) = *last_cursor {
            let ba = byte_of(text, a.min(b));
            let ls = line_start(text, byte_of(text, a));
            let l = text[..ls].bytes().filter(|x| *x == b'\n').count() + 1;
            let col = text[ls..byte_of(text, a)].chars().count() + 1;
            let _ = ba;
            *pos = (l, col, a.abs_diff(b));
        }
        if changed {
            *ver = ver.wrapping_add(1);
            *dirty = *text != *saved;
            *preview = false;
            *edited = Some(Instant::now());
        }
        if changed || keyed {
            self.persist_at = Some(Instant::now());
        }
        match picked {
            None => {}
            Some(EdMenu::Clip(c)) => {
                // Arrives as the key's own event on the next frame: one cursor or many, a whole
                // line without a selection.
                ctx.memory_mut(|m| m.request_focus(ed_id));
                ctx.send_viewport_cmd(c);
            }
            Some(EdMenu::SelectAll) => {
                set_sel(ctx, ed_id, 0, self.docs[idx].text.chars().count());
                self.docs[idx].extra.clear();
                ctx.memory_mut(|m| m.request_focus(ed_id));
            }
            Some(EdMenu::Run(Cmd::CopyPos)) => self.copy_pos(ctx, doc_id),
            Some(EdMenu::Run(c)) if g == POP_G => {
                let d = &mut self.docs[idx];
                if let Some((h, a)) = d.last_cursor {
                    if line_cmd(ctx, ed_id, d, c, (a, h)) {
                        self.persist_at = Some(Instant::now());
                    }
                }
                ctx.memory_mut(|m| m.request_focus(ed_id));
            }
            Some(EdMenu::Run(c)) => {
                self.late.push(c);
                ctx.request_repaint();
            }
        }
        if let Some(l) = sticky_jump {
            let d = &mut self.docs[idx];
            let lt = d.text.split('\n').nth(l.saturating_sub(1)).unwrap_or("");
            let col = lt.chars().take_while(|c| c.is_whitespace()).count() + 1;
            let a = char_at_line(&d.text, l, col);
            d.reveal = Some((a, a, true));
            d.extra.clear();
            if g != self.fg {
                self.focus_group(g);
            }
        }
    }

    /// Width of the minimap column beside the text.
    fn minimap_w(&self) -> f32 {
        if self.minimap && !self.zen { 96.0 } else { 0.0 }
    }

    fn find_ui(&mut self, ui: &mut egui::Ui, p: &Palette, ctx: &egui::Context, idx: usize, area: egui::Rect, g: usize) {
        let mm_w = self.minimap_w();
        let Some(f) = self.find.as_mut() else { return };
        let doc = &mut self.docs[idx];
        // A selection range of another document means nothing here.
        if f.scope_doc != Some(doc.id) {
            f.scope = None;
            f.seed = None;
            f.scope_doc = Some(doc.id);
            f.snap(doc);
        }
        // Edits since the scope was placed: it moves with the text before it and stretches
        // with the text inside it. Only on an edit, not every frame.
        f.follow_edits(doc);
        f.update_shade(doc);
        if let Some(m) = f.refresh(doc) {
            doc.reveal = Some((m.0, m.1, false));
        }
        // From the caret, which may have moved since the last match shown.
        let again = std::mem::take(&mut f.step);
        if again != 0 {
            let c = doc.last_cursor.unwrap_or((0, 0));
            if let Some(k) = match_from(&f.matches, (c.0.min(c.1), c.0.max(c.1)), again > 0) {
                f.cur = k;
                doc.reveal = Some((f.matches[k].0, f.matches[k].1, false));
            }
        }
        f.typing = false;
        let mut close = false;
        let mut step = 0i32;
        let mut replace_one = false;
        let mut replace_all = false;
        let mut select_all = false;
        let mut toggle_scope = false;
        let ed_id = ed_key(doc.id, g);
        // Narrow popped-out windows get a narrower bar.
        // Left of the minimap, which shows where the matches are.
        let right = area.right() - mm_w;
        let (w, box_w, info_w, compact) = find_bar_sizes(area.width() - mm_w);
        // 18: the frame's margins and border.
        let pos = egui::pos2(right - w - 18.0 - 10.0, area.top() + 4.0);
        let seed_ok = f.seed.is_some_and(|(a, b)| a < b);
        // A narrow bar: a short status ("0 / 0", "⚠"; the words on hover), so the buttons stay inside it.
        let narrow = info_w < 90.0;
        // How many matches there are, or what is wrong with the query, `w` wide.
        let status = |ui: &mut egui::Ui, f: &Find, w: f32| {
            let (info, bad, full) = if let Some(e) = &f.error {
                (if narrow { "⚠".to_string() } else { crate::i18n::t("Regex lỗi").to_string() }, true, e.clone())
            } else if f.q.is_empty() {
                (String::new(), false, String::new())
            } else if f.matches.is_empty() {
                let none = crate::i18n::t("Không có kết quả").to_string();
                (if narrow { "0 / 0".to_string() } else { none.clone() }, true, none)
            } else if f.matches.len() >= FIND_MAX {
                (format!("{} / {}+", f.cur + 1, f.matches.len()), false, crate::i18n::tf(format!("Chỉ liệt kê {FIND_MAX} kết quả đầu")))
            } else {
                let s = format!("{} / {}", f.cur + 1, f.matches.len());
                (s.clone(), false, s)
            };
            let (ir, lr) = ui.allocate_exact_size(egui::vec2(w, 24.0), egui::Sense::hover());
            let color = if bad { crate::kit::bad_text(p) } else { p.fg2 };
            let shown = crate::kit::elide(ui, &info, w, 11.5);
            ui.painter().text(ir.left_center(), egui::Align2::LEFT_CENTER, shown, egui::FontId::proportional(11.5), color);
            if !full.is_empty() {
                lr.on_hover_text(full);
            }
        };
        // The search options: in the first row, or in a row of their own in a compact bar.
        // True: "find in selection" was clicked.
        let toggles = |ui: &mut egui::Ui, f: &mut Find| -> bool {
            ui.spacing_mut().item_spacing.x = 2.0;
            for (on, label, tip) in [(&mut f.case, "Aa", crate::i18n::t("Phân biệt hoa/thường")), (&mut f.word, "ab", crate::i18n::t("Nguyên từ")), (&mut f.regex, ".*", crate::i18n::t("Dùng biểu thức chính quy"))] {
                if opt_btn(ui, p, label, tip, *on, true).clicked() {
                    *on = !*on;
                }
            }
            // Find in selection: the selection the bar was opened with (several lines).
            let on = f.scope.is_some();
            let tip = if on || seed_ok { crate::i18n::t("Tìm trong vùng chọn (Alt+L)") } else { crate::i18n::t("Tìm trong vùng chọn (Alt+L): chọn vài dòng rồi nhấn Ctrl+F") };
            opt_btn(ui, p, "[ ]", tip, on, on || seed_ok).clicked()
        };
        // Replace, replace all: which one was clicked.
        let replace_btns = |ui: &mut egui::Ui, none: bool| -> (bool, bool) {
            ui.spacing_mut().item_spacing.x = 6.0;
            let why = crate::i18n::t("Không có kết quả để thay");
            let one = ui.add_enabled(!none, |ui: &mut egui::Ui| crate::kit::btn(ui, p, "", crate::i18n::t("Thay thế"))).on_hover_text(crate::i18n::t("Thay kết quả đang chọn (Enter)")).on_disabled_hover_text(why).clicked();
            let all = ui.add_enabled(!none, |ui: &mut egui::Ui| crate::kit::btn(ui, p, "", crate::i18n::t("Thay tất cả"))).on_hover_text(crate::i18n::t("Thay mọi kết quả (Ctrl+Alt+Enter)")).on_disabled_hover_text(why).clicked();
            (one, all)
        };
        egui::Area::new(egui::Id::NULL.with(("code-find", g))).order(egui::Order::Foreground).fixed_pos(pos).show(ctx, |ui| {
            egui::Frame::new().fill(p.bg2).stroke(egui::Stroke::new(1.0, p.border)).corner_radius(8).inner_margin(egui::Margin::symmetric(8, 6)).shadow(ui.visuals().popup_shadow).show(ui, |ui| {
                ui.set_width(w);
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    if crate::kit::icon_btn(ui, p, if f.replace { "chevron-down" } else { "chevron-right" }, crate::i18n::t("Bật/tắt thay thế")).clicked() {
                        f.replace = !f.replace;
                    }
                    let r = ui.add(egui::TextEdit::singleline(&mut f.q).align(egui::Align2::LEFT_CENTER).hint_text(crate::i18n::t("Tìm")).desired_width(box_w)).on_hover_text(crate::i18n::t("Enter / Shift+Enter: kết quả sau / trước\nAlt+Enter: đặt con trỏ ở mọi kết quả\nAlt+L: tìm trong vùng chọn\nEsc: đóng"));
                    if std::mem::take(&mut f.focus) {
                        r.request_focus();
                        if let Some(mut st) = egui::TextEdit::load_state(ctx, r.id) {
                            st.cursor.set_char_range(Some(CCursorRange::two(CCursor::new(0), CCursor::new(f.q.chars().count()))));
                            st.store(ctx, r.id);
                        }
                    }
                    f.typing |= r.has_focus();
                    if r.has_focus() {
                        ui.input_mut(|i| {
                            if take_key(i, Modifiers::ALT, Key::Enter) {
                                select_all = true;
                            } else if take_key(i, Modifiers::ALT, Key::L) {
                                toggle_scope = true;
                            } else if i.consume_key(Modifiers::SHIFT, Key::Enter) {
                                step = -1;
                            } else if i.consume_key(Modifiers::NONE, Key::Enter) {
                                step = 1;
                            }
                        });
                    }
                    if r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                        step = if ui.input(|i| i.modifiers.shift) { -1 } else { 1 };
                        r.request_focus();
                    }
                    if !compact {
                        toggle_scope |= toggles(ui, f);
                        ui.add_space(4.0);
                    }
                    // A fixed width: the buttons after it do not move while typing.
                    if !compact {
                        ui.spacing_mut().item_spacing.x = 6.0;
                        status(ui, f, info_w);
                    }
                    ui.spacing_mut().item_spacing.x = 2.0;
                    if crate::kit::icon_btn(ui, p, "arrow-up", crate::i18n::t("Kết quả trước (Shift+Enter, Shift+F3)")).clicked() {
                        step = -1;
                    }
                    if crate::kit::icon_btn(ui, p, "arrow-down", crate::i18n::t("Kết quả sau (Enter, F3)")).clicked() {
                        step = 1;
                    }
                    if crate::kit::icon_btn(ui, p, "close", crate::i18n::t("Đóng (Esc)")).clicked() {
                        close = true;
                    }
                });
                if compact {
                    ui.horizontal(|ui| {
                        ui.add_space(30.0);
                        toggle_scope |= toggles(ui, f);
                        ui.add_space(8.0);
                        let left = (w - 30.0 - 4.0 * (OPT_W + 2.0) - 14.0).max(20.0);
                        status(ui, f, left);
                    });
                }
                if f.replace {
                    ui.horizontal(|ui| {
                        // The buttons are taller than the box: the row is as tall from the start, so all are centred.
                        ui.set_height(30.0);
                        // Under the search box: past the chevron (24) and its gap.
                        ui.spacing_mut().item_spacing.x = 6.0;
                        ui.add_space(30.0);
                        let hint = if f.regex { crate::i18n::t("Thay thế ($1, \\n…)") } else { crate::i18n::t("Thay thế") };
                        let r = ui.add(egui::TextEdit::singleline(&mut f.rep).align(egui::Align2::LEFT_CENTER).hint_text(hint).desired_width(box_w)).on_hover_text(crate::i18n::t("Enter: thay thế\nCtrl+Alt+Enter: thay tất cả\nVới .*: $1 là nhóm 1, $& là cả chỗ khớp, \\n xuống dòng, \\t tab"));
                        f.typing |= r.has_focus();
                        if r.has_focus() && ui.input_mut(|i| take_key(i, Modifiers::COMMAND | Modifiers::ALT, Key::Enter)) {
                            replace_all = true;
                        }
                        if r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                            replace_one = true;
                            r.request_focus();
                        }
                        if opt_btn(ui, p, "AB", crate::i18n::t("Giữ kiểu hoa/thường khi thay (foo → bar, Foo → Bar, FOO → BAR)"), f.keep_case, true).clicked() {
                            f.keep_case = !f.keep_case;
                        }
                        if !compact {
                            let (one, all) = replace_btns(ui, f.matches.is_empty());
                            replace_one |= one;
                            replace_all |= all;
                        }
                    });
                    if compact {
                        ui.horizontal(|ui| {
                            ui.add_space(30.0);
                            let (one, all) = replace_btns(ui, f.matches.is_empty());
                            replace_one |= one;
                            replace_all |= all;
                        });
                    }
                }
            });
        });
        // Esc closes the quick-open list or a dialog over the editor first (drawn after this bar).
        let over = g != POP_G && (self.quick.is_some() || self.modal.is_some());
        if !over && ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape)) {
            close = true;
        }
        if toggle_scope {
            f.toggle_scope(doc);
        }
        if step != 0 && !f.matches.is_empty() {
            let n = f.matches.len() as i32;
            f.cur = (f.cur as i32 + step).rem_euclid(n) as usize;
            let m = f.matches[f.cur];
            doc.reveal = Some((m.0, m.1, false));
        }
        if (replace_one || replace_all) && !f.matches.is_empty() {
            if let Ok(re) = find_regex(&f.q, f.regex, f.case, f.word) {
                let tpl = if f.regex { rep_template(&f.rep) } else { f.rep.clone() };
                let before = cursor_of(ctx, ed_id).or(doc.last_cursor.map(|(h, a)| (a, h))).unwrap_or((0, 0));
                if replace_all {
                    let scope = f.scope.map(|(a, b)| (byte_of(&doc.text, a), byte_of(&doc.text, b)));
                    let (out, n) = replace_matches(&doc.text, &re, &tpl, f.regex, f.keep_case, scope);
                    if n > 0 && out != doc.text {
                        // Replacements stand all over the text: where the kept selection goes is
                        // counted, not guessed from the one span that changed.
                        let seed = f.seed.filter(|_| f.scope.is_none()).map(|(a, b)| {
                            let at = |c| char_after_replace(&doc.text, &re, &tpl, f.regex, f.keep_case, c);
                            (at(a), at(b))
                        });
                        let new_chars = out.chars().count();
                        let caret = before.1.min(new_chars);
                        // One undo step; the caret stays (clamped) and the view does not jump.
                        commit_edit(ctx, ed_id, doc, before, out, (caret, caret));
                        self.persist_at = Some(Instant::now());
                        doc.follow = false;
                        // The scope follows by itself (`Find::follow_edits`) on the next frame.
                        if seed.is_some() {
                            f.seed = seed;
                            f.snap(doc);
                        }
                    }
                    self.toast = Some((crate::i18n::tf(format!("Đã thay {n} chỗ")), true, Instant::now()));
                } else {
                    let (a, _) = f.matches[f.cur.min(f.matches.len() - 1)];
                    let ba = byte_of(&doc.text, a);
                    if let Some((bb, rep)) = replace_one_at(&doc.text, &re, ba, &tpl, f.regex, f.keep_case) {
                        let mut out = doc.text.clone();
                        out.replace_range(ba..bb, &rep);
                        let e = a + rep.chars().count();
                        commit_edit(ctx, ed_id, doc, before, out, (e, e));
                        self.persist_at = Some(Instant::now());
                        doc.reveal = Some((e, e, false));
                        f.advance = true;
                    }
                }
            }
        }
        if select_all && !f.matches.is_empty() {
            // Alt+Enter: a cursor on every match; the current one is the primary.
            let k = f.cur.min(f.matches.len() - 1);
            let m = f.matches[k];
            doc.extra = f.matches.iter().take(MULTI_MAX).copied().filter(|x| *x != m).collect();
            doc.reveal = Some((m.0, m.1, true));
            self.find = None;
            return;
        }
        if close {
            self.find = None;
            let c = doc.last_cursor.unwrap_or((0, 0));
            doc.reveal = Some((c.0, c.1, true));
        }
    }

    // ---------------------------------------------------------------- status bar

    fn status_ui(&mut self, ui: &mut egui::Ui, p: &Palette, ctx: &egui::Context, actions: &mut Vec<Action>) {
        // A narrow pane (split view) shows the items that matter most: the caret and the language
        // stay, the others leave one by one before anything would be drawn over something else.
        let bar = ui.available_width();
        ui.horizontal_centered(|ui| {
            // Each item has 8 px of its own on both sides, so neighbours stand 18 px apart.
            ui.spacing_mut().item_spacing.x = 2.0;
            let item = |ui: &mut egui::Ui, text: String, tip: &str| status_item(ui, p, "", &text, tip, p.fg2).clicked();
            if crate::kit::icon_btn_on(ui, p, "menu", crate::i18n::t("Ẩn/hiện thanh bên (Ctrl+B)"), self.side_shown()).clicked() {
                self.toggle_side();
            }
            let left = if !self.branch.is_empty() {
                self.branch.clone()
            } else if let Some(r) = &self.root {
                file_name(r)
            } else {
                crate::i18n::t("Chưa mở thư mục").into()
            };
            // A long branch name leaves room for the caret, encoding and the rest on the right.
            let left_full = left.clone();
            // In the narrowest panes only its icon (the name on hover).
            let left = if bar < 380.0 { String::new() } else { crate::kit::elide(ui, &left, (bar - 590.0).min(bar * 0.3).max(80.0), 12.0) };
            let tip = if left == left_full { crate::i18n::t("Mở trong Git").to_string() } else { format!("{left_full}\n{}", crate::i18n::t("Mở trong Git")) };
            if status_item(ui, p, if self.branch.is_empty() { "folder" } else { "git" }, &left, &tip, p.fg2).clicked() {
                if let Some(r) = &self.root {
                    actions.push(Action::OpenInGit(r.clone()));
                }
            }
            // A native file dialog waits on the user, not on work: no spinner (it repaints at 60 fps).
            // What is read quietly after every save (git status, change bars) would make it blink.
            if self.jobs.iter().any(|(j, _)| !matches!(j, Job::PickFolder | Job::PickFile | Job::SaveAs { .. } | Job::Top | Job::Status | Job::Branch | Job::Gutter { .. })) {
                crate::kit::spinner(ui, 11.0, p.fg3);
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if crate::kit::icon_btn_on(ui, p, "terminal", crate::i18n::t("Bật/tắt Terminal (Ctrl+`)"), self.panel).clicked() {
                    self.panel = !self.panel;
                    self.persist();
                }
                let doc = self.active_doc().filter(|d| d.is_text()).map(|d| (d.lang.name(), d.crlf, d.encoding.clone(), d.indent.clone(), d.pos));
                if let Some((lang, crlf, encoding, indent, (l, c, n))) = doc {
                    if item(ui, lang.to_string(), crate::i18n::t("Chọn ngôn ngữ")) {
                        self.run(ctx, Cmd::Lang, actions);
                    }
                    if bar >= 620.0 && item(ui, if crlf { "CRLF".into() } else { "LF".into() }, crate::i18n::t("Đổi kiểu xuống dòng")) {
                        self.run(ctx, Cmd::Eol, actions);
                    }
                    let mut pick: Option<Cmd> = None;
                    if bar >= 480.0 {
                    let er = status_item(ui, p, "", encoding_label(&encoding), crate::i18n::t("Encoding: bấm để chọn encoding khi lưu"), p.fg2);
                    egui::Popup::menu(&er).show(|ui| {
                        ui.label(RichText::new(crate::i18n::t("Lưu với encoding")).size(11.5).color(p.fg3));
                        for e in ENCODINGS {
                            if ui.add(egui::Button::selectable(encoding == *e, encoding_label(e)).min_size(egui::vec2(170.0, 26.0))).clicked() {
                                pick = Some(Cmd::Encoding(e));
                            }
                        }
                    });
                    }
                    if bar >= 620.0 {
                    let ir = status_item(ui, p, "", &indent_label(&indent), crate::i18n::t("Thụt lề: bấm để đổi"), p.fg2);
                    egui::Popup::menu(&ir).show(|ui| {
                        ui.set_min_width(230.0);
                        ui.label(RichText::new(crate::i18n::t("Thụt lề bằng")).size(11.5).color(p.fg3));
                        for n in [2u8, 4, 8] {
                            if ui.add(egui::Button::selectable(indent == " ".repeat(n as usize), crate::i18n::tf(format!("{n} dấu cách"))).min_size(egui::vec2(0.0, 26.0))).clicked() {
                                pick = Some(Cmd::IndentSpaces(n));
                            }
                        }
                        if ui.add(egui::Button::selectable(indent == "\t", "Tab").min_size(egui::vec2(0.0, 26.0))).clicked() {
                            pick = Some(Cmd::IndentTabs);
                        }
                        ui.separator();
                        for (label, c) in [(crate::i18n::t("Nhận diện từ nội dung"), Cmd::IndentDetect), (crate::i18n::t("Chuyển thụt lề sang dấu cách"), Cmd::IndentToSpaces), (crate::i18n::t("Chuyển thụt lề sang Tab"), Cmd::IndentToTabs)] {
                            if ui.add(egui::Button::new(label).frame(false).min_size(egui::vec2(0.0, 26.0))).clicked() {
                                pick = Some(c);
                            }
                        }
                    });
                    }
                    if let Some(c) = pick {
                        self.run(ctx, c, actions);
                    }
                    let pos = if n > 0 && bar >= 400.0 { crate::i18n::tf(format!("Dòng {l}, Cột {c} (đã chọn {n})")) } else { crate::i18n::tf(format!("Dòng {l}, Cột {c}")) };
                    if item(ui, pos, crate::i18n::t("Đi tới dòng (Ctrl+G)")) {
                        self.run(ctx, Cmd::GotoLine, actions);
                    }
                }
                let on = self.auto_save != AutoSave::Off;
                if bar >= 540.0 {
                let b = status_item(ui, p, "", self.auto_save.label(), crate::i18n::t("Bấm để đổi kiểu tự lưu (Tắt / Sau một lúc / Khi rời editor)"), if on { p.accent } else { p.fg3 });
                if b.clicked() {
                    self.run(ctx, Cmd::AutoSave, actions);
                }
                }
                if self.wrap && bar >= 700.0 && status_item(ui, p, "", "Wrap", crate::i18n::t("Đang tự xuống dòng: bấm để tắt (Alt+Z)"), p.fg2).clicked() {
                    self.run(ctx, Cmd::Wrap, actions);
                }
            });
        });
    }

    // ---------------------------------------------------------------- overlays

    fn quick_ui(&mut self, ctx: &egui::Context, p: &Palette, actions: &mut Vec<Action>) {
        // Also after a refresh dropped the list while this is open (it stayed on "indexing" then).
        if self.files.is_none() && self.quick.as_ref().is_some_and(|q| matches!(q.mode, QMode::Files)) && !self.jobs.iter().any(|(j, _)| matches!(j, Job::Files { .. })) {
            if let Some(root) = &self.root {
                self.jobs.push((Job::Files { root: root.clone() }, backend::get(ctx, &format!("/fs/files?root={}", enc(&root.to_string_lossy())))));
            }
        }
        let Some(q) = self.quick.as_mut() else { return };
        // Items for the current text.
        #[derive(Clone)]
        enum It {
            File(String),
            Line(usize, usize),
            Cmd(usize),
            Lang(Lang),
            Recent(PathBuf),
            Sym(usize, SymKind),
        }
        let mut items: Vec<(String, String, String, It)> = vec![];
        let mut text = q.q.clone();
        // "src/a.rs:12": the line is kept for the file picked.
        let mut place = None;
        if q.mode == QMode::Files && !text.starts_with(['@', ':']) {
            (text, place) = split_place(&text, self.root.as_deref());
        }
        match q.mode {
            QMode::Files if text.starts_with('@') => match self.active_doc().filter(|d| d.is_text()) {
                None => items.push((crate::i18n::t("Không có editor đang mở").into(), String::new(), String::new(), It::Line(0, 0))),
                Some(d) if d.text.len() > 1 << 20 => items.push((crate::i18n::t("File quá lớn để lập outline (trên 1 MB).").into(), String::new(), String::new(), It::Line(0, 0))),
                Some(d) => {
                    // The breadcrumbs' symbols of this text (made this frame); parsing the file on
                    // every frame the list is open would stall on big files.
                    let key = sym_key(d);
                    let fresh;
                    let syms: &[Sym] = match self.crumb_syms.iter().find(|c| c.0 == d.id && c.1 == key) {
                        Some(c) => &c.2,
                        None => {
                            fresh = symbols(&d.text, d.lang);
                            &fresh
                        }
                    };
                    let f = text[1..].trim();
                    let mut v: Vec<(i32, &Sym)> = syms.iter().filter_map(|s| fuzzy(f, &s.name).map(|k| (k, s))).collect();
                    if !f.is_empty() {
                        v.sort_by(|a, b| b.0.cmp(&a.0));
                    }
                    if syms.is_empty() {
                        items.push((crate::i18n::tf(format!("Không tìm thấy symbol trong file ({})", d.lang.name())), String::new(), String::new(), It::Line(0, 0)));
                    }
                    for (_, s) in v {
                        let indent = if f.is_empty() { "    ".repeat(s.depth.min(6)) } else { String::new() };
                        items.push((format!("{indent}{}", s.name), s.kind.label().to_string(), format!(":{}", s.line), It::Sym(s.line, s.kind)));
                    }
                }
            },
            QMode::Files if text.starts_with(':') => {
                match (parse_goto(&text[1..]), self.active_doc().filter(|d| d.is_text())) {
                    (_, None) => items.push((crate::i18n::t("Không có editor đang mở").into(), String::new(), String::new(), It::Line(0, 0))),
                    (Some((n, 0)), Some(_)) => items.push((crate::i18n::tf(format!("Đi tới dòng {n}")), String::new(), String::new(), It::Line(n, 1))),
                    (Some((n, c)), Some(_)) => items.push((crate::i18n::tf(format!("Đi tới dòng {n}, cột {c}")), String::new(), String::new(), It::Line(n, c))),
                    (None, Some(d)) => {
                        let max = d.text.split('\n').count();
                        items.push((crate::i18n::tf(format!("Nhập số dòng từ 1 đến {max} (dòng:cột để tới một cột)")), String::new(), String::new(), It::Line(0, 0)));
                    }
                }
            }
            QMode::Files => match &self.files {
                None => items.push((crate::i18n::t("Đang lập chỉ mục file…").into(), String::new(), String::new(), It::Line(0, 0))),
                Some(files) => {
                    let mut scored: Vec<(i32, &String)> = if text.is_empty() {
                        let open: Vec<String> = self.docs.iter().filter_map(|d| d.path.as_ref()).filter_map(|p| p.strip_prefix(self.root.as_ref()?).ok()).map(|r| r.to_string_lossy().replace('\\', "/")).collect();
                        files.iter().filter(|f| open.contains(f)).chain(files.iter().filter(|f| !open.contains(f)).take(60)).map(|f| (0, f)).collect()
                    } else {
                        // Kept while the text stays: matching 30 000 names on every frame (the
                        // caret blinks) is slow.
                        if self.quick_found.as_ref().is_none_or(|q| q.0 != text) {
                            let mut v: Vec<(i32, usize)> = files.iter().enumerate().filter_map(|(i, f)| fuzzy(&text, f).map(|s| (s, i))).collect();
                            v.sort_by(|a, b| b.0.cmp(&a.0));
                            v.truncate(80);
                            self.quick_found = Some((text.clone(), v.into_iter().map(|x| x.1).collect()));
                        }
                        self.quick_found.iter().flat_map(|q| &q.1).filter_map(|i| Some((0, files.get(*i)?))).collect()
                    };
                    scored.dedup_by(|a, b| a.1 == b.1);
                    for (_, f) in scored {
                        // The folder only: the name is not worth showing twice (the whole path on hover).
                        let (dir, name) = f.rsplit_once('/').unwrap_or(("", f));
                        let at = match place {
                            Some((l, 0)) => format!(":{l}"),
                            Some((l, c)) => format!(":{l}:{c}"),
                            None => String::new(),
                        };
                        items.push((name.to_string(), dir.to_string(), at, It::File(f.clone())));
                    }
                }
            },
            QMode::Commands => {
                let mut v: Vec<(i32, usize)> = COMMANDS.iter().enumerate().filter_map(|(i, c)| fuzzy(&text, crate::i18n::t(c.0)).map(|s| (s, i))).collect();
                if !text.is_empty() {
                    v.sort_by(|a, b| b.0.cmp(&a.0));
                }
                for (_, i) in v {
                    items.push((crate::i18n::t(COMMANDS[i].0).to_string(), String::new(), COMMANDS[i].1.to_string(), It::Cmd(i)));
                }
                for r in self.recent.iter().take(8) {
                    let label = crate::i18n::tf(format!("Mở gần đây: {}", file_name(r)));
                    if fuzzy(&text, &label).is_some() {
                        items.push((label, r.display().to_string(), String::new(), It::Recent(r.clone())));
                    }
                }
            }
            QMode::Lang => {
                for l in Lang::ALL {
                    if fuzzy(&text, l.name()).is_some() {
                        items.push((l.name().to_string(), String::new(), String::new(), It::Lang(l)));
                    }
                }
            }
        }
        if items.is_empty() {
            items.push((crate::i18n::t("Không có kết quả").into(), String::new(), String::new(), It::Line(0, 0)));
        }
        let cur_lang = self.active_doc().map(|d| d.lang);
        let q = self.quick.as_mut().unwrap();
        q.sel = q.sel.min(items.len().saturating_sub(1));
        // The popup sizes itself from the previous frame: draw once more when the list changes.
        let count_id = egui::Id::NULL.with("code-quick-count");
        if ctx.data(|d| d.get_temp::<usize>(count_id)) != Some(items.len()) {
            ctx.data_mut(|d| d.insert_temp(count_id, items.len()));
            ctx.request_repaint();
        }
        let list_h = (items.len().min(200) as f32 * 26.0 + 4.0).min(420.0);
        let mut chosen: Option<It> = None;
        let mut close = false;
        let r = ctx.content_rect();
        // Narrow windows: still 240 px wide and inside the window.
        let w = 620.0_f32.min(r.width() - 120.0).max(240.0);
        let x = (r.center().x - w / 2.0 + 34.0).min(r.right() - w - 24.0).max(r.left() + 8.0);
        let placeholder = match q.mode {
            QMode::Files if q.q.starts_with('@') => crate::i18n::t("@ Đi tới symbol trong file…"),
            QMode::Files => crate::i18n::t("Tìm file theo tên… (gõ : để đi tới dòng, @ để đi tới symbol)"),
            QMode::Commands => crate::i18n::t("> Lệnh…"),
            QMode::Lang => crate::i18n::t("Chọn ngôn ngữ"),
        };
        let area = egui::Area::new(egui::Id::NULL.with("code-quick")).order(egui::Order::Foreground).fixed_pos(egui::pos2(x, r.top() + 36.0)).show(ctx, |ui| {
            egui::Frame::new().fill(p.bg).stroke(egui::Stroke::new(1.0, p.border)).corner_radius(10).inner_margin(8).shadow(ui.visuals().window_shadow).show(ui, |ui| {
                ui.set_width(w);
                let te = ui.add(egui::TextEdit::singleline(&mut q.q).align(egui::Align2::LEFT_CENTER).hint_text(placeholder).desired_width(f32::INFINITY).font(egui::FontId::proportional(14.0)));
                if std::mem::take(&mut q.focus) {
                    te.request_focus();
                    if let Some(mut st) = egui::TextEdit::load_state(ctx, te.id) {
                        let n = q.q.chars().count();
                        st.cursor.set_char_range(Some(CCursorRange::one(CCursor::new(n))));
                        st.store(ctx, te.id);
                    }
                }
                if te.changed() {
                    q.sel = 0;
                }
                ui.input_mut(|i| {
                    if i.consume_key(Modifiers::NONE, Key::ArrowDown) {
                        q.sel = (q.sel + 1).min(items.len().saturating_sub(1));
                    }
                    if i.consume_key(Modifiers::NONE, Key::ArrowUp) {
                        q.sel = q.sel.saturating_sub(1);
                    }
                    if i.consume_key(Modifiers::NONE, Key::Enter) {
                        chosen = items.get(q.sel).map(|x| x.3.clone());
                        // A message ("indexing", "no results") is nothing to pick.
                        close = !matches!(chosen, Some(It::Line(0, _)) | None);
                    }
                    if i.consume_key(Modifiers::NONE, Key::Escape) {
                        close = true;
                    }
                });
                if te.lost_focus() && !close {
                    te.request_focus();
                }
                ui.add_space(4.0);
                egui::ScrollArea::vertical().max_height(list_h).min_scrolled_height(list_h).auto_shrink(false).show(ui, |ui| {
                    // `list_h` counts rows of 26 px without gaps.
                    ui.spacing_mut().item_spacing.y = 0.0;
                    for (i, (label, desc, key, it)) in items.iter().enumerate().take(200) {
                        let (rect, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 26.0), egui::Sense::click());
                        let on = i == q.sel;
                        if on {
                            ui.painter().rect_filled(rect, 6.0, p.sel);
                            resp.scroll_to_me(None);
                        } else if resp.hovered() {
                            ui.painter().rect_filled(rect, 6.0, p.bg2);
                        }
                        let cy = rect.center().y;
                        let mut x = rect.left() + 10.0;
                        if let It::File(_) = it {
                            file_icon(ui, egui::pos2(x + 7.0, cy), label, None);
                            x += 22.0;
                        }
                        if let It::Sym(_, kind) = it {
                            let lead = label.chars().take_while(|c| *c == ' ').count() as f32 * 3.0;
                            let (letter, color) = kind.badge();
                            let br = egui::Rect::from_center_size(egui::pos2(x + lead + 8.0, cy), egui::vec2(16.0, 16.0));
                            ui.painter().rect_filled(br, 4.0, color.gamma_multiply(if p.dark { 0.25 } else { 0.15 }));
                            ui.painter().text(br.center(), egui::Align2::CENTER_CENTER, letter, egui::FontId::monospace(10.5), color);
                            x += lead + 24.0;
                        }
                        if let It::Lang(l) = it {
                            if cur_lang == Some(*l) {
                                crate::icons::paint(ui, egui::Rect::from_center_size(egui::pos2(x + 6.0, cy), egui::vec2(12.0, 12.0)), "check", 12.0, p.accent);
                            }
                            x += 20.0;
                        }
                        let kw = if key.is_empty() { 0.0 } else { ui.painter().text(egui::pos2(rect.right() - 10.0, cy), egui::Align2::RIGHT_CENTER, key, egui::FontId::monospace(11.5), p.fg2).width() + 12.0 };
                        let (shown, shown_desc) = name_and_dir(ui, if matches!(it, It::Sym(..)) { label.trim_start() } else { label }, desc, rect.right() - 10.0 - kw - x, 13.5, 12.0);
                        let lr = ui.painter().text(egui::pos2(x, cy), egui::Align2::LEFT_CENTER, &shown, egui::FontId::proportional(13.5), p.fg);
                        ui.painter().text(egui::pos2(lr.right() + 6.0, cy), egui::Align2::LEFT_CENTER, &shown_desc, egui::FontId::proportional(12.0), p.fg3);
                        let full = match it {
                            It::File(f) => self.root.as_ref().map(|r| r.join(f.replace('/', "\\")).display().to_string()),
                            It::Recent(r) => Some(r.display().to_string()),
                            It::Sym(..) => (shown != label.trim_start()).then(|| label.trim_start().to_string()),
                            _ => (shown != *label || shown_desc != *desc).then(|| label.clone()),
                        };
                        let resp = match full {
                            Some(t) => resp.on_hover_text(t),
                            None => resp,
                        };
                        if resp.clicked() {
                            chosen = Some(it.clone());
                            close = true;
                        }
                    }
                });
            });
        });
        // Click outside closes.
        if ctx.input(|i| i.pointer.any_pressed()) && !ctx.rect_contains_pointer(area.response.layer_id, area.response.rect) {
            close = true;
        }
        if close {
            self.quick = None;
        }
        match chosen {
            Some(It::File(f)) => {
                if let Some(root) = self.root.clone() {
                    self.open_file(ctx, &root.join(f.replace('/', "\\")), false, place.map(|(l, c)| (l, c.max(1), 0)));
                }
            }
            Some(It::Line(n, col)) if n > 0 => {
                if let Some(a) = self.active {
                    if let Some(d) = self.doc_mut(a).filter(|d| d.is_text()) {
                        let c = char_at_line(&d.text, n, col);
                        d.reveal = Some((c, c, true));
                    }
                }
            }
            Some(It::Cmd(i)) => self.run(ctx, COMMANDS[i].2, actions),
            Some(It::Lang(l)) => {
                if let Some(a) = self.active {
                    if let Some(d) = self.doc_mut(a) {
                        d.lang = l;
                    }
                }
            }
            Some(It::Recent(r)) => self.open_folder(ctx, r),
            Some(It::Sym(line, _)) => {
                if let Some(a) = self.active {
                    if let Some(d) = self.doc_mut(a) {
                        let c = char_at_line(&d.text, line, 1);
                        // The name, not the indentation.
                        let lead = d.text.chars().skip(c).take_while(|ch| *ch == ' ' || *ch == '\t').count();
                        d.reveal = Some((c + lead, c + lead, true));
                    }
                }
            }
            _ => {}
        }
    }

    fn modal_ui(&mut self, ctx: &egui::Context, p: &Palette) {
        let Some(modal) = self.modal.as_mut() else { return };
        if matches!(modal, Modal::Conflict { id } if !self.docs.iter().any(|d| d.id == *id)) {
            self.modal = None;
            return;
        }
        let mut result: Option<bool> = None;
        // The first frame of this dialog: its text box takes the keyboard once (asking for it on
        // every frame kept Tab from ever reaching the buttons).
        let seen = egui::Id::NULL.with("code-modal-pass");
        let pass = ctx.cumulative_pass_nr();
        let fresh = ctx.data(|d| d.get_temp::<u64>(seen)).is_none_or(|n| n + 1 < pass);
        ctx.data_mut(|d| d.insert_temp(seen, pass));
        if fresh {
            // Not the editor below: it would get the Enter meant for the dialog.
            ctx.memory_mut(|m| {
                if let Some(id) = m.focused() {
                    m.surrender_focus(id);
                }
            });
        }
        // The second button: "Don't save" (closing), "Use the file on disk" (a conflict).
        let mut dont_save = false;
        let resp = egui::Modal::new(egui::Id::NULL.with("code-modal")).frame(egui::Frame::new().fill(p.bg).stroke(egui::Stroke::new(1.0, p.border)).corner_radius(10).inner_margin(18)).show(ctx, |ui| {
            // Never wider than the window (narrow layouts).
            let room = (ctx.content_rect().width() - 80.0).max(240.0);
            ui.set_width(if matches!(modal, Modal::ReplaceAll { .. }) { 680.0_f32.min(room) } else { 420.0_f32.min(room) });
            let enter = ui.input(|i| i.key_pressed(Key::Enter));
            match modal {
                Modal::Create { dir, is_dir, name } => {
                    ui.label(RichText::new(if *is_dir { crate::i18n::t("Thư mục mới") } else { crate::i18n::t("File mới") }).size(16.0).family(crate::theme::semibold()));
                    ui.label(RichText::new(dir.display().to_string()).size(11.5).color(p.fg3));
                    ui.add_space(8.0);
                    let r = ui.add(egui::TextEdit::singleline(name).align(egui::Align2::LEFT_CENTER).hint_text(crate::i18n::t("Tên (có thể gồm thư mục con, vd: src/app.js)")).desired_width(f32::INFINITY));
                    // Asked before the focus is given back (a name with a problem stays being typed).
                    let entered = enter && r.lost_focus();
                    if fresh || entered {
                        r.request_focus();
                    }
                    // Nothing typed yet is not an error to show.
                    let problem = if name.trim().is_empty() { None } else { create_problem(dir, name) };
                    if let Some(why) = problem {
                        ui.label(RichText::new(why).size(12.0).color(crate::kit::bad_text(p)));
                    }
                    if entered && create_problem(dir, name).is_none() {
                        result = Some(true);
                    }
                }
                Modal::Rename { path, name } => {
                    ui.label(RichText::new(crate::i18n::t("Đổi tên")).size(16.0).family(crate::theme::semibold()));
                    ui.label(RichText::new(path.display().to_string()).size(11.5).color(p.fg3));
                    ui.add_space(8.0);
                    let r = ui.add(egui::TextEdit::singleline(name).align(egui::Align2::LEFT_CENTER).desired_width(f32::INFINITY));
                    // Asked before the focus is given back (a name with a problem stays being typed).
                    let entered = enter && r.lost_focus();
                    if fresh || entered {
                        r.request_focus();
                    }
                    if fresh {
                        // Selected without the extension: typing gives the new name.
                        set_sel(ctx, r.id, 0, stem_len(name, path.is_dir()));
                    }
                    // Unchanged is not a problem to show; it just does nothing.
                    let problem = if name.trim() == file_name(path) { None } else { rename_problem(path, name) };
                    if let Some(why) = problem {
                        ui.label(RichText::new(why).size(12.0).color(crate::kit::bad_text(p)));
                    }
                    if entered && problem.is_none() && !name.trim().is_empty() {
                        result = Some(true);
                    }
                }
                Modal::Delete { path, dir } => {
                    ui.label(RichText::new(crate::i18n::t("Xoá")).size(16.0).family(crate::theme::semibold()));
                    ui.add_space(6.0);
                    ui.label(crate::i18n::tf(format!("Chuyển \"{}\"{} vào Thùng rác?", file_name(path), if *dir { crate::i18n::t(" và toàn bộ nội dung") } else { "" })));
                    let dirty = self.docs.iter().any(|d| d.dirty && d.path.as_ref().is_some_and(|x| x.starts_with(&*path)));
                    ui.label(RichText::new(crate::i18n::t("Có thể khôi phục từ Thùng rác của Windows.")).color(p.fg2));
                    if dirty {
                        ui.label(RichText::new(crate::i18n::t("Tab có thay đổi chưa lưu vẫn được giữ lại.")).color(p.fg2));
                    }
                }
                Modal::Discard { rel, kind, .. } => {
                    ui.label(RichText::new(crate::i18n::t("Huỷ thay đổi")).size(16.0).family(crate::theme::semibold()));
                    ui.add_space(6.0);
                    ui.label(crate::i18n::tf(format!("Huỷ mọi thay đổi của \"{rel}\"?")));
                    let (note, warn) = match kind {
                        DiscardKind::Checkout => (crate::i18n::t("File trở về bản ở HEAD. Không thể hoàn tác."), true),
                        DiscardKind::Recycle | DiscardKind::Unadd => (crate::i18n::t("File mới này được chuyển vào Thùng rác."), false),
                    };
                    ui.label(RichText::new(note).color(if warn { crate::kit::bad_text(p) } else { p.fg2 }));
                }
                Modal::CloseDirty { id } => {
                    let name = self.docs.iter().find(|d| d.id == *id).map(|d| d.name.clone()).unwrap_or_default();
                    ui.label(RichText::new("Code").size(16.0).family(crate::theme::semibold()));
                    ui.add_space(6.0);
                    ui.label(crate::i18n::tf(format!("Lưu thay đổi của \"{name}\"?")));
                    ui.label(RichText::new(crate::i18n::t("Thay đổi sẽ mất nếu không lưu.")).color(p.fg2));
                }
                Modal::Conflict { id } => {
                    let name = self.docs.iter().find(|d| d.id == *id).map(|d| d.name.clone()).unwrap_or_default();
                    ui.label(RichText::new(crate::i18n::t("File đã đổi trên đĩa")).size(16.0).family(crate::theme::semibold()));
                    ui.add_space(6.0);
                    ui.label(crate::i18n::tf(format!("Một chương trình khác đã sửa \"{name}\" sau khi tab này đọc nó.")));
                    ui.label(RichText::new(crate::i18n::t("Ghi đè: giữ nội dung trong tab. Dùng bản trên đĩa: bỏ thay đổi chưa lưu trong tab.")).color(p.fg2));
                }
                Modal::Revert { id } => {
                    let name = self.docs.iter().find(|d| d.id == *id).map(|d| d.name.clone()).unwrap_or_default();
                    ui.label(RichText::new(crate::i18n::t("Hoàn nguyên file")).size(16.0).family(crate::theme::semibold()));
                    ui.add_space(6.0);
                    ui.label(crate::i18n::tf(format!("Bỏ mọi thay đổi chưa lưu của \"{name}\" và đọc lại file trên đĩa?")));
                    ui.label(RichText::new(crate::i18n::t("File lớn: không thể hoàn tác (Ctrl+Z) việc này.")).color(crate::kit::bad_text(p)));
                }
                Modal::ReplaceAll { plan, on, .. } => {
                    ui.label(RichText::new(crate::i18n::t("Thay thế trong thư mục")).size(16.0).family(crate::theme::semibold()));
                    ui.add_space(6.0);
                    match plan {
                        Err(e) => {
                            ui.label(RichText::new(e.as_str()).color(crate::kit::bad_text(p)));
                        }
                        Ok(plan) => {
                            let (n, files) = plan.iter().zip(on.iter()).filter(|(f, on)| **on && !f.skipped()).fold((0, 0), |(n, k), (f, _)| (n + f.count, k + 1));
                            ui.label(crate::i18n::tf(format!("Thay {n} chỗ \"{}\" bằng \"{}\" trong {files} file?", self.s_for.0, self.srep)));
                            ui.label(RichText::new(crate::i18n::t("Bỏ chọn file không muốn đổi. File đang mở chưa lưu sẽ được bỏ qua.")).size(12.0).color(p.fg2));
                            if self.s_truncated {
                                ui.label(RichText::new(crate::i18n::t("Có quá nhiều kết quả nên danh sách bị cắt: chỉ thay trong các file hiện ở đây. File cuối chưa liệt kê hết nên được bỏ qua.")).size(12.0).color(crate::kit::warn_text(p)));
                            }
                            if plan.iter().any(|f| !f.skipped() && f.lines.iter().any(|l| l.more)) {
                                ui.label(RichText::new(crate::i18n::t("Dòng rất dài chỉ hiện phần đầu: các chỗ khớp phía sau cũng được thay.")).size(12.0).color(crate::kit::warn_text(p)));
                            }
                            ui.add_space(8.0);
                            let mono = egui::FontId::monospace(12.0);
                            let (add_bg, del_bg) = if p.dark { (Color32::from_rgba_unmultiplied(46, 160, 67, 40), Color32::from_rgba_unmultiplied(248, 81, 73, 40)) } else { (Color32::from_rgb(0xe6, 0xff, 0xec), Color32::from_rgb(0xff, 0xeb, 0xe9)) };
                            egui::Frame::new().fill(p.bg2).stroke(egui::Stroke::new(1.0, p.border)).corner_radius(8).inner_margin(6).show(ui, |ui| {
                                egui::ScrollArea::vertical().id_salt("code-replace-plan").max_height((ctx.content_rect().height() - 260.0).clamp(120.0, 420.0)).auto_shrink([false, true]).show(ui, |ui| {
                                    for (f, on) in plan.iter().zip(on.iter_mut()) {
                                        let name = file_name(&f.path);
                                        let dir = self.root.as_ref().and_then(|r| f.path.parent()?.strip_prefix(r).ok().map(|x| x.to_string_lossy().replace('\\', "/"))).unwrap_or_default();
                                        ui.horizontal(|ui| {
                                            ui.set_height(26.0);
                                            ui.add_enabled_ui(!f.skipped(), |ui| ui.checkbox(on, ""));
                                            file_icon(ui, ui.cursor().min + egui::vec2(7.0, 13.0), &name, None);
                                            ui.add_space(18.0);
                                            let room = ui.available_width() - if f.skipped() { 170.0 } else { 60.0 };
                                            let (shown, shown_dir) = name_and_dir(ui, &name, &dir, room, 13.0, 11.5);
                                            ui.label(RichText::new(shown).size(13.0).color(if *on && !f.skipped() { p.fg } else { p.fg3 })).on_hover_text(f.path.display().to_string());
                                            ui.label(RichText::new(shown_dir).size(11.5).color(p.fg3));
                                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                                ui.add_space(4.0);
                                                ui.label(RichText::new(f.count.to_string()).size(11.5).color(p.fg2));
                                                if f.skipped() {
                                                    let why = if f.dirty { crate::i18n::t("chưa lưu: bỏ qua") } else { crate::i18n::t("chưa liệt kê hết: bỏ qua") };
                                                    ui.label(RichText::new(why).size(11.5).color(crate::kit::warn_text(p)));
                                                }
                                            });
                                        });
                                        if !*on || f.skipped() {
                                            continue;
                                        }
                                        for l in f.lines.iter().take(30) {
                                            for (text, bg, sign) in [(&l.before, del_bg, "−"), (&l.after, add_bg, "+")] {
                                                let (rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 19.0), egui::Sense::hover());
                                                ui.painter().rect_filled(rect, 0.0, bg);
                                                let painter = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
                                                let num = if sign == "−" { l.line.to_string() } else { String::new() };
                                                painter.text(egui::pos2(rect.left() + 52.0, rect.center().y), egui::Align2::RIGHT_CENTER, num, egui::FontId::monospace(11.0), p.fg3);
                                                painter.text(egui::pos2(rect.left() + 60.0, rect.center().y), egui::Align2::LEFT_CENTER, sign, mono.clone(), p.fg2);
                                                painter.text(egui::pos2(rect.left() + 76.0, rect.center().y), egui::Align2::LEFT_CENTER, text.trim_start().replace('\t', "    ") + if l.more { " …" } else { "" }, mono.clone(), p.fg);
                                            }
                                            ui.add_space(2.0);
                                        }
                                        if f.lines.len() > 30 {
                                            ui.label(RichText::new(crate::i18n::tf(format!("… và {} dòng nữa", f.lines.len() - 30))).size(11.5).color(p.fg3));
                                        }
                                        ui.add_space(4.0);
                                    }
                                });
                            });
                        }
                    }
                }
            }
            ui.add_space(14.0);
            ui.horizontal(|ui| {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let (ok, danger) = match modal {
                        Modal::Create { .. } => (crate::i18n::t("Tạo"), false),
                        Modal::Rename { .. } => (crate::i18n::t("Đổi tên"), false),
                        Modal::Delete { .. } => (crate::i18n::t("Chuyển vào Thùng rác"), true),
                        Modal::Discard { .. } => (crate::i18n::t("Huỷ thay đổi"), true),
                        Modal::CloseDirty { .. } => (crate::i18n::t("Lưu"), false),
                        Modal::Conflict { .. } => (crate::i18n::t("Ghi đè"), true),
                        Modal::Revert { .. } => (crate::i18n::t("Hoàn nguyên"), true),
                        Modal::ReplaceAll { .. } => (crate::i18n::t("Thay tất cả"), true),
                    };
                    let can = match modal {
                        Modal::ReplaceAll { plan, on, .. } => plan.as_ref().is_ok_and(|p| !replace_targets(p, on).is_empty()),
                        Modal::Rename { path, name } => rename_problem(path, name).is_none(),
                        Modal::Create { dir, name, .. } => create_problem(dir, name).is_none(),
                        _ => true,
                    };
                    let go = ui.add_enabled_ui(can, |ui| if danger { crate::kit::danger_btn(ui, p, "", ok) } else { crate::kit::primary_btn(ui, p, "", ok) }).inner;
                    if go.clicked() {
                        result = Some(true);
                    }
                    if matches!(modal, Modal::CloseDirty { .. }) && crate::kit::btn(ui, p, "", crate::i18n::t("Không lưu")).clicked() {
                        dont_save = true;
                        result = Some(true);
                    }
                    if matches!(modal, Modal::Conflict { .. }) && crate::kit::btn(ui, p, "", crate::i18n::t("Dùng bản trên đĩa")).clicked() {
                        dont_save = true;
                        result = Some(true);
                    }
                    if crate::kit::btn(ui, p, "", crate::i18n::t("Huỷ")).clicked() {
                        result = Some(false);
                    }
                });
            });
        });
        if resp.should_close() && result.is_none() {
            result = Some(false);
        }
        // Enter is the main button where nothing is lost for good, unless Tab went to another one.
        if result.is_none() && !fresh && matches!(modal, Modal::Delete { .. } | Modal::CloseDirty { .. }) && ctx.memory(|m| m.focused().is_none()) && ctx.input(|i| i.key_pressed(Key::Enter)) {
            result = Some(true);
        }
        let Some(ok) = result else { return };
        let Some(modal) = self.modal.take() else { return };
        if !ok {
            if let Modal::Conflict { id } = modal {
                if let Some(d) = self.doc_mut(id) {
                    d.close_after_save = false;
                }
            }
            if let (Modal::CloseDirty { .. } | Modal::Conflict { .. } | Modal::Revert { .. }, Some(a)) = (&modal, self.active) {
                self.focus_editor(ctx, a);
            }
            return;
        }
        // The save would bring the old name back, with the newest text in it. It takes a moment.
        let saving = match &modal {
            Modal::Rename { path, .. } | Modal::Delete { path, .. } | Modal::Discard { full: path, .. } => self.docs.iter().any(|d| d.saving && d.path.as_ref().is_some_and(|x| x.starts_with(path))),
            _ => false,
        };
        if saving {
            self.toast(crate::i18n::t("File đang được lưu: thử lại sau giây lát"), false);
            self.modal = Some(modal);
            return;
        }
        match modal {
            Modal::Create { dir, is_dir, name } => {
                let path = dir.join(name.trim().replace('/', "\\"));
                let res = if let Some(why) = create_problem(&dir, &name) {
                    Err(why.to_string())
                } else if path.exists() {
                    Err(crate::i18n::t("đã tồn tại").to_string())
                } else if is_dir {
                    std::fs::create_dir_all(&path).map_err(|e| e.to_string())
                } else {
                    path.parent().map(std::fs::create_dir_all).transpose().and_then(|_| std::fs::write(&path, b"")).map_err(|e| e.to_string())
                };
                match res {
                    Ok(()) => {
                        self.refresh_tree();
                        // Also the sub-folders typed in the name ("src/app.js").
                        self.select_in_tree(&path);
                        self.refresh_scm(ctx);
                        if !is_dir {
                            self.open_file(ctx, &path, false, None);
                        }
                    }
                    Err(e) => self.toast(e, false),
                }
            }
            Modal::Rename { path, name } => {
                if name.trim() == file_name(&path) {
                    return;
                }
                if let Some(why) = rename_problem(&path, &name) {
                    self.toast(why, false);
                    return;
                }
                let to = path.with_file_name(name.trim());
                match std::fs::rename(&path, &to) {
                    Ok(()) => {
                        for d in self.docs.iter_mut() {
                            if let Some(dp) = d.path.clone() {
                                if let Ok(rest) = dp.strip_prefix(&path) {
                                    let np = if rest.as_os_str().is_empty() { to.clone() } else { to.join(rest) };
                                    // A new extension: the highlighting follows (diff views keep theirs).
                                    if d.is_text() && np.extension() != dp.extension() {
                                        d.lang = Lang::detect(Some(&np), &d.text);
                                        d.hl = syntax::Cache::default();
                                    }
                                    if !matches!(d.body, Body::Diff(_)) {
                                        d.name = file_name(&np);
                                    }
                                    d.path = Some(np);
                                }
                            }
                        }
                        // The folder's expanded children move with it.
                        let moved: Vec<PathBuf> = self.expanded.iter().filter(|e| e.starts_with(&path)).cloned().collect();
                        for e in moved {
                            self.expanded.remove(&e);
                            let rest = e.strip_prefix(&path).map(Path::to_path_buf).unwrap_or_default();
                            self.expanded.insert(if rest.as_os_str().is_empty() { to.clone() } else { to.join(rest) });
                        }
                        self.sel = Some(to);
                        self.refresh_tree();
                        self.refresh_scm(ctx);
                        self.persist();
                    }
                    Err(e) => self.toast(e.to_string(), false),
                }
            }
            Modal::Delete { path, .. } => {
                // To the Recycle Bin off the UI thread (a big folder takes a while); the tabs
                // and the tree follow once it is done (Job::Delete).
                let paths = vec![path.clone()];
                let p = backend::spawn(ctx, async move {
                    tokio::task::spawn_blocking(move || recycle(&paths)).await.map_err(|e| e.to_string())??;
                    Ok(Value::Null)
                });
                self.jobs.push((Job::Delete { path }, p));
            }
            Modal::Discard { rel, full, kind } => self.discard(ctx, rel, full, kind),
            Modal::CloseDirty { id } => {
                if dont_save {
                    self.close(id, true);
                } else {
                    // Closed by the save's result: a failed save keeps the tab and its text.
                    if let Some(d) = self.doc_mut(id) {
                        d.close_after_save = true;
                    }
                    self.save(ctx, id);
                }
            }
            Modal::Conflict { id } => {
                if let Some(d) = self.doc_mut(id) {
                    if dont_save {
                        d.close_after_save = false;
                    } else {
                        // Only the version there now: one written after this asks again.
                        d.agreed = d.changed_on_disk().unwrap_or(d.agreed);
                    }
                }
                if dont_save {
                    self.revert(ctx, id);
                } else {
                    self.save(ctx, id);
                }
            }
            Modal::Revert { id } => self.revert(ctx, id),
            Modal::ReplaceAll { plan, on, mtimes } => {
                if let Ok(plan) = plan {
                    let paths = replace_targets(&plan, &on);
                    if !paths.is_empty() {
                        self.replace_in_folder(ctx, paths, &mtimes);
                    }
                }
            }
        }
    }
}

/// Calls the in-process backend from inside a spawned job.
async fn backend_call(method: &str, path: &str, body: Option<Value>) -> Result<Value, String> {
    backend::call_async(method, path, body).await
}

/// Runs git in `top`; what it printed, or as the error everything it said when it failed.
async fn git_run(top: &Path, args: &[&str], input: Option<String>) -> Result<String, String> {
    let r = backend_call("POST", "/git/exec", Some(json!({ "repo": top, "args": args, "input": input }))).await?;
    let (out, err) = (r["stdout"].as_str().unwrap_or(""), r["stderr"].as_str().unwrap_or(""));
    if r["code"].as_i64() == Some(0) {
        return Ok(out.to_string());
    }
    let all = format!("{out}{err}").trim().to_string();
    Err(if all.is_empty() { format!("git {} failed", args[0]) } else { all })
}

// ------------------------------------------------------------------ editing keys

fn line_col(t: &str, c: usize) -> (usize, usize) {
    let b = byte_of(t, c);
    let ls = line_start(t, b);
    (t[..ls].bytes().filter(|x| *x == b'\n').count(), t[ls..b].chars().count())
}

fn word_at(t: &str, c: usize) -> (usize, usize) {
    let chars: Vec<char> = t.chars().collect();
    let w = |ch: char| ch.is_alphanumeric() || ch == '_';
    let (mut a, mut b) = (c.min(chars.len()), c.min(chars.len()));
    while a > 0 && w(chars[a - 1]) {
        a -= 1;
    }
    while b < chars.len() && w(chars[b]) {
        b += 1;
    }
    (a, b)
}

enum MOp {
    Ins(Vec<String>),
    Back,
    Del,
    /// Ctrl+X: the selections only (they were copied first).
    Cut,
    Move(Key),
}

/// Multi-cursor keys: Ctrl+D (next match), Ctrl+Shift+L (every match), Ctrl+Alt+Up/Down
/// (cursor above/below), Esc,
/// and, while there are extra cursors, typing / deleting / moving at every cursor.
/// True when the text changed.
fn multi_keys(ctx: &egui::Context, id: egui::Id, d: &mut Doc) -> bool {
    let has_extra = !d.extra.is_empty();
    let (ctrl_d, all, up, down, esc) = ctx.input_mut(|i| {
        (
            i.consume_key(Modifiers::COMMAND, Key::D),
            take_key(i, Modifiers::COMMAND | Modifiers::SHIFT, Key::L),
            i.consume_key(Modifiers::COMMAND | Modifiers::ALT, Key::ArrowUp),
            i.consume_key(Modifiers::COMMAND | Modifiers::ALT, Key::ArrowDown),
            has_extra && i.consume_key(Modifiers::NONE, Key::Escape),
        )
    });
    let st = egui::TextEdit::load_state(ctx, id).unwrap_or_default();
    let Some(r) = st.cursor.char_range() else { return false };
    let prim = (r.secondary.index.0, r.primary.index.0);
    if esc {
        d.extra.clear();
        return false;
    }
    if ctrl_d {
        add_next_occurrence(ctx, id, d, prim);
        return false;
    }
    if all {
        select_all_occurrences(ctx, id, d, prim);
        return false;
    }
    if up || down {
        let (l, c) = line_col(&d.text, prim.1);
        let total = d.text.bytes().filter(|x| *x == b'\n').count();
        let nl = if up { l.checked_sub(1) } else { (l < total).then_some(l + 1) };
        if let Some(nl) = nl {
            let nc = char_at_line(&d.text, nl + 1, c + 1);
            if !d.extra.contains(&prim) {
                d.extra.push(prim);
            }
            set_sel(ctx, id, nc, nc);
        }
        return false;
    }
    if !has_extra {
        return false;
    }
    // Collect the edits this frame and take them away from the TextEdit.
    let n_cur = d.extra.len() + 1;
    let unit = d.indent.clone();
    let mut ops = vec![];
    let mut copy = false;
    ctx.input_mut(|i| {
        i.events.retain(|e| {
            let op = match e {
                egui::Event::Text(t) => Some(MOp::Ins(vec![t.clone()])),
                // From an input method: at every cursor once a word is finished. The word being
                // composed would go in at one cursor only and move the text under the others.
                egui::Event::Ime(egui::ImeEvent::Commit(t)) if !matches!(t.as_str(), "" | "\n" | "\r") => Some(MOp::Ins(vec![t.clone()])),
                egui::Event::Ime(egui::ImeEvent::Commit(_) | egui::ImeEvent::Preedit { .. }) => return false,
                egui::Event::Paste(t) => {
                    let ls: Vec<String> = t.replace("\r\n", "\n").split('\n').map(str::to_string).collect();
                    Some(MOp::Ins(if ls.len() == n_cur { ls } else { vec![t.replace("\r\n", "\n")] }))
                }
                egui::Event::Copy => {
                    copy = true;
                    return false;
                }
                // Left to the TextEdit it cut the main selection alone, and moved the text under the other cursors.
                egui::Event::Cut => {
                    copy = true;
                    Some(MOp::Cut)
                }
                egui::Event::Key { key, pressed: true, modifiers, .. } if modifiers.is_none() || *modifiers == Modifiers::SHIFT => match key {
                    Key::Backspace => Some(MOp::Back),
                    Key::Delete => Some(MOp::Del),
                    Key::Enter => Some(MOp::Ins(vec!["\n".into()])),
                    Key::Tab if modifiers.is_none() => Some(MOp::Ins(vec![unit.clone()])),
                    Key::ArrowLeft | Key::ArrowRight | Key::ArrowUp | Key::ArrowDown | Key::Home | Key::End => Some(MOp::Move(*key)),
                    _ => None,
                },
                egui::Event::Key { key: Key::Backspace | Key::Delete | Key::Enter | Key::Tab | Key::ArrowLeft | Key::ArrowRight | Key::ArrowUp | Key::ArrowDown | Key::Home | Key::End, .. } => return false,
                _ => None,
            };
            match op {
                Some(o) => {
                    ops.push(o);
                    false
                }
                None => true,
            }
        });
    });
    // All cursors, primary last-but-tracked, sorted by position; overlaps merged.
    let curs: Vec<(usize, usize, bool)> = d.extra.iter().map(|&(a, b)| (a, b, false)).chain([(prim.0, prim.1, true)]).collect();
    let mut curs = merge_cursors(curs, d.text.chars().count());
    if copy {
        curs.sort_by_key(|c| c.0.min(c.1));
        let at = byte_offsets(&d.text, curs.iter().flat_map(|&(a, b, _)| [a.min(b), a.max(b)]));
        let parts: Vec<&str> = at.chunks(2).map(|x| &d.text[x[0]..x[1]]).collect();
        // Nothing selected anywhere: the clipboard keeps what it has.
        if parts.iter().any(|x| !x.is_empty()) {
            ctx.copy_text(parts.join("\n"));
        }
    }
    if ops.is_empty() {
        return false;
    }
    let mut edited = false;
    for op in ops {
        curs.sort_by_key(|c| c.0.min(c.1));
        match &op {
            MOp::Move(key) => move_cursors(&d.text, &mut curs, *key),
            _ => edited |= edit_at_cursors(&mut d.text, &mut curs, &op),
        }
        // Cursors that met merge into one.
        curs.sort_by_key(|c| (c.1, !c.2));
        curs.dedup_by(|b, a| {
            if a.1 == b.1 {
                a.2 |= b.2;
                true
            } else {
                false
            }
        });
    }
    let p = curs.iter().find(|c| c.2).copied().unwrap_or(curs[0]);
    d.extra = curs.iter().filter(|c| !c.2).map(|c| (c.0, c.1)).collect();
    set_sel(ctx, id, p.0, p.1);
    if edited {
        mark_edit(d);
    }
    edited
}

/// The byte offsets of char indexes that never go down (past the end: the end), in one pass.
fn byte_offsets(t: &str, at: impl Iterator<Item = usize>) -> Vec<usize> {
    let mut starts = t.char_indices().map(|x| x.0).chain([t.len()]).enumerate();
    let (mut c, mut b) = starts.next().unwrap_or((0, 0));
    at.map(|want| {
        while c < want {
            let Some(next) = starts.next() else { break };
            (c, b) = next;
        }
        b
    })
    .collect()
}

/// Types or deletes at every cursor (sorted, not overlapping), leaving a caret at each. The text is
/// built once: moving its tail for each of thousands of cursors froze the window. True: it changed.
fn edit_at_cursors(text: &mut String, curs: &mut [(usize, usize, bool)], op: &MOp) -> bool {
    let n = text.chars().count();
    let mut last = 0;
    let gone: Vec<(usize, usize)> = curs
        .iter()
        .map(|c| {
            let (s, e) = (c.0.min(c.1), c.0.max(c.1));
            let (s, e) = match op {
                MOp::Back if s == e => (s.saturating_sub(1), s),
                MOp::Del if s == e => (s, (s + 1).min(n)),
                _ => (s, e),
            };
            let s = s.max(last);
            last = e.max(s);
            (s, last)
        })
        .collect();
    let parts: &[String] = if let MOp::Ins(p) = op { p } else { &[] };
    let lens: Vec<usize> = parts.iter().map(|p| p.chars().count()).collect();
    let at = byte_offsets(text, gone.iter().flat_map(|g| [g.0, g.1]));
    let mut out = String::with_capacity(text.len() + curs.len() * parts.first().map_or(0, String::len));
    // Where the text not copied yet starts (byte, char), and the chars in `out`.
    let (mut from, mut from_c, mut len) = (0, 0, 0);
    for (k, c) in curs.iter_mut().enumerate() {
        out.push_str(&text[from..at[2 * k]]);
        len += gone[k].0 - from_c;
        if let Some(i) = parts.len().checked_sub(1).map(|m| k.min(m)) {
            out.push_str(&parts[i]);
            len += lens[i];
        }
        (from, from_c) = (at[2 * k + 1], gone[k].1);
        c.0 = len;
        c.1 = len;
    }
    out.push_str(&text[from..]);
    *text = out;
    !parts.is_empty() || gone.iter().any(|g| g.0 < g.1)
}

/// Moves every cursor by an arrow key, Home or End; selections collapse.
fn move_cursors(text: &str, curs: &mut [(usize, usize, bool)], key: Key) {
    let mut n = 0;
    let mut starts = vec![0usize];
    for ch in text.chars() {
        n += 1;
        if ch == '\n' {
            starts.push(n);
        }
    }
    let end = |l: usize| starts.get(l + 1).map_or(n, |s| s - 1);
    for c in curs.iter_mut() {
        let (s, e, h) = (c.0.min(c.1), c.0.max(c.1), c.1.min(n));
        let l = starts.partition_point(|x| *x <= h) - 1;
        let col = h - starts[l];
        let to = |l: usize| (starts[l] + col).min(end(l));
        let caret = match key {
            Key::ArrowLeft => if s < e { s } else { h.saturating_sub(1) },
            Key::ArrowRight => if s < e { e } else { (h + 1).min(n) },
            Key::Home => starts[l],
            Key::End => end(l),
            Key::ArrowUp if l > 0 => to(l - 1),
            Key::ArrowDown if l + 1 < starts.len() => to(l + 1),
            _ => h,
        };
        c.0 = caret;
        c.1 = caret;
    }
}

/// Ctrl+D from the selection `prim` (anchor, head): an empty one selects the word at the caret;
/// otherwise the next place of the selection not taken yet becomes the selection and the old one
/// an extra cursor.
fn add_next_occurrence(ctx: &egui::Context, id: egui::Id, d: &mut Doc, prim: (usize, usize)) {
    let (a, b) = (prim.0.min(prim.1), prim.0.max(prim.1));
    if a == b {
        let (wa, wb) = word_at(&d.text, a);
        if wa < wb {
            set_sel(ctx, id, wa, wb);
        }
        return;
    }
    let Some((_, needle, whole)) = occurrence_needle(&d.text, a, b) else { return };
    let from = d.extra.iter().map(|x| x.0.max(x.1)).chain([b]).max().unwrap_or(b);
    let taken: Vec<(usize, usize)> = d.extra.iter().map(|x| (x.0.min(x.1), x.0.max(x.1))).chain([(a, b)]).collect();
    if let Some(hr) = next_occurrence(&d.text, &needle, whole, from, &taken) {
        d.extra.push(prim);
        d.reveal = Some((hr.0, hr.1, true));
    }
}

/// Ctrl+Shift+L from the selection `prim`: a cursor on every place of the selection (or of the
/// word at the caret). The primary stays where the selection was.
fn select_all_occurrences(ctx: &egui::Context, id: egui::Id, d: &mut Doc, prim: (usize, usize)) {
    let (a, b) = (prim.0.min(prim.1), prim.0.max(prim.1));
    let Some((range, needle, whole)) = occurrence_needle(&d.text, a, b) else { return };
    let hits = find_all(&d.text, &needle, whole, MULTI_MAX);
    let main = hits.iter().copied().find(|h| *h == range).or(hits.last().copied());
    if let Some(m) = main {
        d.extra = hits.into_iter().filter(|h| *h != m).collect();
        set_sel(ctx, id, m.0, m.1);
    }
}

fn sel_range(ctx: &egui::Context, id: egui::Id, t: &str) -> (usize, usize) {
    let st = egui::TextEdit::load_state(ctx, id).unwrap_or_default();
    let r = st.cursor.char_range().unwrap_or_else(|| CCursorRange::one(CCursor::new(t.chars().count())));
    let (a, b) = (r.primary.index.0, r.secondary.index.0);
    (a.min(b), a.max(b))
}

fn set_sel(ctx: &egui::Context, id: egui::Id, a: usize, b: usize) {
    let mut st = egui::TextEdit::load_state(ctx, id).unwrap_or_default();
    st.cursor.set_char_range(Some(CCursorRange::two(CCursor::new(a), CCursor::new(b))));
    egui::TextEdit::store_state(ctx, id, st);
}

fn mark_edit(d: &mut Doc) {
    d.ver = d.ver.wrapping_add(1);
    d.dirty = d.text != d.saved;
    d.edited = Some(Instant::now());
    d.preview = false;
}

/// Finds this frame's first event that is `hit` and does what was typed before it (text,
/// Backspace, Delete), which would otherwise come after it: a slow frame, or an input method that
/// sends a burst, puts several in one. Returns where the event is now and whether the text
/// changed. None: there is none, or something else (a paste, a moved caret) stands before it.
fn type_up_to(ctx: &egui::Context, id: egui::Id, d: &mut Doc, hit: impl Fn(&egui::Event) -> bool) -> Option<(usize, bool)> {
    use egui::Event as E;
    // Some(true): typing; Some(false): nothing to the text or the caret; None: anything else.
    let typed = |e: &E| match e {
        E::Text(_) => Some(true),
        E::Key { key: Key::Backspace | Key::Delete, pressed: true, modifiers, .. } if modifiers.is_none() => Some(true),
        E::Key { key, pressed: true, modifiers, .. } => {
            let acts = modifiers.command || modifiers.ctrl || modifiers.mac_cmd || matches!(key, Key::Backspace | Key::Delete | Key::Enter | Key::Tab | Key::Escape | Key::ArrowLeft | Key::ArrowRight | Key::ArrowUp | Key::ArrowDown | Key::Home | Key::End | Key::PageUp | Key::PageDown);
            (!acts).then_some(false)
        }
        E::Paste(_) | E::Copy | E::Cut | E::Ime(_) | E::PointerButton { .. } => None,
        _ => Some(false),
    };
    let (at, before) = ctx.input_mut(|i| {
        let k = i.events.iter().position(&hit)?;
        if i.events[..k].iter().any(|e| typed(e).is_none()) {
            return None;
        }
        let (head, rest): (Vec<E>, Vec<E>) = i.events.drain(..k).partition(|e| typed(e) == Some(true));
        let at = rest.len();
        i.events.splice(..0, rest);
        Some((at, head))
    })?;
    if before.is_empty() {
        return Some((at, false));
    }
    let (mut a, mut b) = sel_range(ctx, id, &d.text);
    let mut edited = false;
    for e in before {
        let ins = match &e {
            // As the TextEdit: line breaks come as the Enter key.
            E::Text(t) if matches!(t.as_str(), "" | "\n" | "\r") => continue,
            E::Text(t) => t.as_str(),
            E::Key { key: Key::Backspace, .. } => {
                a = if a == b { a.saturating_sub(1) } else { a };
                ""
            }
            _ => {
                b = if a == b { b + 1 } else { b };
                ""
            }
        };
        let (ba, bb) = (byte_of(&d.text, a), byte_of(&d.text, b));
        edited |= ba < bb || !ins.is_empty();
        d.text.replace_range(ba..bb, ins);
        a += ins.chars().count();
        b = a;
    }
    set_sel(ctx, id, a, b);
    if edited {
        d.follow = true;
        mark_edit(d);
    }
    Some((at, edited))
}

/// Enter with auto-indent, Tab and Shift+Tab, each press in its place among this frame's typing.
fn editor_keys(ctx: &egui::Context, id: egui::Id, d: &mut Doc) -> bool {
    let ours = |e: &egui::Event| matches!(e, egui::Event::Key { key: Key::Enter | Key::Tab, pressed: true, modifiers, .. } if modifiers.matches_logically(Modifiers::NONE));
    let mut edited = false;
    while let Some((at, typed)) = type_up_to(ctx, id, d, ours) {
        edited |= typed;
        if let egui::Event::Key { key, modifiers, .. } = ctx.input_mut(|i| i.events.remove(at)) {
            edited |= enter_or_tab(ctx, id, d, key == Key::Enter, modifiers.shift);
        }
    }
    // Left to the TextEdit, in order, after what only it can do; its own Tab would type "\t".
    ctx.input_mut(|i| {
        for e in i.events.iter_mut() {
            if matches!(e, egui::Event::Key { key: Key::Tab, modifiers, .. } if !modifiers.shift) && ours(e) {
                *e = egui::Event::Text(d.indent.clone());
            }
        }
    });
    edited
}

fn enter_or_tab(ctx: &egui::Context, id: egui::Id, d: &mut Doc, enter: bool, shift: bool) -> bool {
    let (tab, shift_tab) = (!enter && !shift, !enter && shift);
    let (a, b) = sel_range(ctx, id, &d.text);
    if shift_tab || (tab && d.text[byte_of(&d.text, a)..byte_of(&d.text, b)].contains('\n')) {
        // Indent / outdent every line in the selection: the same edit as Ctrl+] / Ctrl+[.
        let sel = cursor_of(ctx, id).unwrap_or((a, b));
        return line_cmd(ctx, id, d, if shift_tab { Cmd::OutdentLine } else { Cmd::IndentLine }, sel);
    }
    let unit = d.indent.clone();
    let uw = if unit == "\t" { 1 } else { unit.len() };
    let t = &mut d.text;
    if enter {
        let (ba, bb) = (byte_of(t, a), byte_of(t, b));
        let ls = line_start(t, ba);
        let lead: String = t[ls..ba].chars().take_while(|c| *c == ' ' || *c == '\t').collect();
        let before = t[ls..ba].trim_end().chars().last();
        let after = t[bb..].chars().next();
        let opens = matches!(before, Some('{' | '[' | '(')) || (before == Some(':') && matches!(d.lang, Lang::Python | Lang::Yaml));
        let mut ins = format!("\n{lead}");
        let mut caret = a + ins.chars().count();
        if opens {
            ins.push_str(&unit);
            caret += unit.chars().count();
            if matches!((before, after), (Some('{'), Some('}')) | (Some('['), Some(']')) | (Some('('), Some(')'))) {
                ins.push_str(&format!("\n{lead}"));
            }
        }
        t.replace_range(ba..bb, &ins);
        set_sel(ctx, id, caret, caret);
    } else {
        let (ba, bb) = (byte_of(t, a), byte_of(t, b));
        let ins = if unit == "\t" {
            "\t".to_string()
        } else {
            let col = t[line_start(t, ba)..ba].chars().count();
            " ".repeat(uw - col % uw)
        };
        t.replace_range(ba..bb, &ins);
        let c = a + ins.chars().count();
        set_sel(ctx, id, c, c);
    }
    d.follow = true;
    mark_edit(d);
    true
}

// ------------------------------------------------------------------ line commands
//
// The text operations are pure. A selection is (anchor, head) in chars, as egui's cursor; both
// "\n" and "\r\n" end a line, and a new line gets the ending its neighbours have.

/// Byte spans of every line: (start, end of its text, start of the next line). The last line
/// has no line ending, so there is always at least one span.
fn line_spans(t: &str) -> Vec<(usize, usize, usize)> {
    let b = t.as_bytes();
    let mut v = vec![];
    let mut s = 0;
    for (i, _) in t.match_indices('\n') {
        v.push((s, if i > s && b[i - 1] == b'\r' { i - 1 } else { i }, i + 1));
        s = i + 1;
    }
    v.push((s, t.len(), t.len()));
    v
}

/// Char index of line `l`, column `col` (at most the end of its text); past the last line: the end of the text.
fn char_at(t: &str, spans: &[(usize, usize, usize)], l: usize, col: usize) -> usize {
    match spans.get(l) {
        Some(&(s, e, _)) => char_of(t, s) + col.min(t[s..e].chars().count()),
        None => t.chars().count(),
    }
}

/// First and last line the selection touches. One that ends at the very start of a line does not take that line.
fn sel_lines(t: &str, (a, h): (usize, usize)) -> (usize, usize) {
    let (i, (j, col)) = (line_col(t, a.min(h)).0, line_col(t, a.max(h)));
    if j > i && col == 0 { (i, j - 1) } else { (i, j) }
}

/// The line ending for a new line next to line `l`: that line's own, else what the text uses.
fn eol_at<'a>(t: &'a str, spans: &[(usize, usize, usize)], l: usize) -> &'a str {
    let (_, e, n) = spans[l];
    if n > e {
        &t[e..n]
    } else if t.contains("\r\n") {
        "\r\n"
    } else {
        "\n"
    }
}

/// Moves the selected lines one line up or down. None at the first / last line.
fn move_lines(text: &str, sel: (usize, usize), up: bool) -> Option<(String, (usize, usize))> {
    let spans = line_spans(text);
    let (i, j) = sel_lines(text, sel);
    if (up && i == 0) || (!up && j + 1 >= spans.len()) {
        return None;
    }
    // The neighbour line jumps over the block. The line endings stay in place, so a last line
    // without one still ends the text.
    let (first, last) = if up { (i - 1, j) } else { (i, j + 1) };
    let mut order: Vec<usize> = (first..=last).collect();
    if up {
        order.rotate_left(1);
    } else {
        order.rotate_right(1);
    }
    let mut out = String::with_capacity(text.len());
    out.push_str(&text[..spans[first].0]);
    for (k, &src) in order.iter().enumerate() {
        out.push_str(&text[spans[src].0..spans[src].1]);
        out.push_str(&text[spans[first + k].1..spans[first + k].2]);
    }
    out.push_str(&text[spans[last].2..]);
    // Both ends of the selection go with their line, at the same column.
    let new_spans = line_spans(&out);
    let map = |c: usize| {
        let (l, col) = line_col(text, c);
        char_at(&out, &new_spans, if up { l - 1 } else { l + 1 }, col)
    };
    let sel = (map(sel.0), map(sel.1));
    Some((out, sel))
}

/// Copies the selected lines above or below themselves. Up: the selection stays on the first
/// copy; down: it goes to the second.
fn copy_lines(text: &str, sel: (usize, usize), up: bool) -> (String, (usize, usize)) {
    let spans = line_spans(text);
    let (i, j) = sel_lines(text, sel);
    let block = &text[spans[i].0..spans[j].1];
    let eol = eol_at(text, &spans, j);
    let out = format!("{}{eol}{block}{}", &text[..spans[j].1], &text[spans[j].1..]);
    let d = if up { 0 } else { block.chars().count() + eol.chars().count() };
    (out, (sel.0 + d, sel.1 + d))
}

/// Deletes the selected lines; the caret keeps its column on the line that takes their place.
fn delete_lines(text: &str, sel: (usize, usize)) -> Option<(String, (usize, usize))> {
    if text.is_empty() {
        return None;
    }
    let spans = line_spans(text);
    let (i, j) = sel_lines(text, sel);
    let col = line_col(text, sel.1).1;
    // With a line after the block its own line ending goes too; at the end of the text it is the one before the block.
    let (from, to, line) = if j + 1 < spans.len() {
        (spans[i].0, spans[j].2, i)
    } else if i > 0 {
        (spans[i - 1].1, text.len(), i - 1)
    } else {
        (0, text.len(), 0)
    };
    let out = format!("{}{}", &text[..from], &text[to..]);
    let c = char_at(&out, &line_spans(&out), line, col);
    Some((out, (c, c)))
}

/// A new line below or above the caret's line, with that line's indent; the caret goes to it.
fn insert_line(text: &str, sel: (usize, usize), above: bool) -> (String, (usize, usize)) {
    let spans = line_spans(text);
    let l = line_col(text, sel.1).0;
    let (s, e, _) = spans[l];
    let indent: String = text[s..e].chars().take_while(|c| *c == ' ' || *c == '\t').collect();
    let eol = eol_at(text, &spans, l);
    let (at, ins, caret) = if above { (s, format!("{indent}{eol}"), char_of(text, s) + indent.chars().count()) } else { (e, format!("{eol}{indent}"), char_of(text, e) + eol.chars().count() + indent.chars().count()) };
    (format!("{}{ins}{}", &text[..at], &text[at..]), (caret, caret))
}

/// Indents the selected lines by one `unit` (a tab or the file's spaces), or takes one away.
/// None when nothing changes.
fn indent_lines(text: &str, sel: (usize, usize), unit: &str, outdent: bool) -> Option<(String, (usize, usize))> {
    let spans = line_spans(text);
    let (i, j) = sel_lines(text, sel);
    // A tab counts as 4 columns, as in the status bar.
    let w = if unit == "\t" { 4 } else { unit.len().max(1) };
    let mut out = String::with_capacity(text.len() + (j - i + 1) * w);
    out.push_str(&text[..spans[i].0]);
    // Chars added to (negative: taken from) the start of each line.
    let mut delta = vec![0i64; j - i + 1];
    for l in i..=j {
        let (s, e, n) = spans[l];
        let line = &text[s..e];
        if outdent {
            let cut = if line.starts_with('\t') { 1 } else { (line.len() - line.trim_start_matches(' ').len()).min(w) };
            out.push_str(&line[cut..]);
            delta[l - i] = -(cut as i64);
        } else {
            // Empty lines inside a block stay empty.
            if !line.is_empty() || i == j {
                out.push_str(unit);
                delta[l - i] = unit.chars().count() as i64;
            }
            out.push_str(line);
        }
        out.push_str(&text[e..n]);
    }
    out.push_str(&text[spans[j].2..]);
    if out == text {
        return None;
    }
    let new_spans = line_spans(&out);
    let lo = sel.0.min(sel.1);
    let map = |c: usize| {
        let (l, col) = line_col(text, c);
        let d = if (i..=j).contains(&l) { delta[l - i] } else { 0 };
        // The start of a selection at column 0 stays there: the new indent is selected too.
        let col = if d > 0 && col == 0 && c == lo && sel.0 != sel.1 { 0 } else { (col as i64 + d).max(0) as usize };
        char_at(&out, &new_spans, l, col)
    };
    let sel = (map(sel.0), map(sel.1));
    Some((out, sel))
}

/// Joins the caret's line with the next one, or all the selected lines, with one space between
/// the texts. The caret goes to the (last) joint. None on the last line.
fn join_lines(text: &str, sel: (usize, usize)) -> Option<(String, (usize, usize))> {
    let spans = line_spans(text);
    let (i, j) = sel_lines(text, sel);
    let j = if i == j { j + 1 } else { j };
    if j >= spans.len() {
        return None;
    }
    let ws = |c: char| c == ' ' || c == '\t';
    let mut acc = text[spans[i].0..spans[i].1].to_string();
    let mut joint = 0;
    for l in i + 1..=j {
        let next = text[spans[l].0..spans[l].1].trim_start_matches(ws);
        if !next.is_empty() {
            acc.truncate(acc.trim_end_matches(ws).len());
        }
        joint = acc.chars().count();
        if !next.is_empty() {
            if !acc.is_empty() {
                acc.push(' ');
            }
            acc.push_str(next);
        }
    }
    let c = char_of(text, spans[i].0) + joint;
    Some((format!("{}{acc}{}", &text[..spans[i].0], &text[spans[j].1..]), (c, c)))
}

/// Comments the selected lines out with `tok` at their smallest indent, or, when every non-blank
/// one already starts with it, takes it (and one space after it) away. Blank lines stay as they
/// are. The selection follows its text. None when there is nothing to change.
fn comment_lines(text: &str, sel: (usize, usize), tok: &str) -> Option<(String, (usize, usize))> {
    let tok = tok.trim_end();
    if tok.is_empty() {
        return None;
    }
    let spans = line_spans(text);
    let (i, j) = sel_lines(text, sel);
    let lines: Vec<&str> = (i..=j).map(|l| &text[spans[l].0..spans[l].1]).collect();
    // Indents are spaces and tabs, so their bytes are their chars.
    let indent = |l: &str| l.len() - l.trim_start_matches([' ', '\t']).len();
    let blank = |l: &str| l.trim().is_empty();
    let code: Vec<&str> = lines.iter().copied().filter(|l| !blank(l)).collect();
    if code.is_empty() {
        return None;
    }
    let all = code.iter().all(|l| l[indent(l)..].starts_with(tok));
    let min = code.iter().map(|l| indent(l)).min().unwrap_or(0);
    // Per line: the column of the change and the chars added there (negative: taken away).
    let mut edits = vec![(0usize, 0i64); lines.len()];
    let mut out = String::with_capacity(text.len() + lines.len() * (tok.len() + 1));
    out.push_str(&text[..spans[i].0]);
    for (k, l) in lines.iter().enumerate() {
        if blank(l) {
            out.push_str(l);
        } else if all {
            let n = indent(l);
            let cut = tok.len() + usize::from(l[n + tok.len()..].starts_with(' '));
            out.push_str(&l[..n]);
            out.push_str(&l[n + cut..]);
            edits[k] = (n, -(cut as i64));
        } else {
            out.push_str(&l[..min]);
            out.push_str(tok);
            out.push(' ');
            out.push_str(&l[min..]);
            edits[k] = (min, tok.len() as i64 + 1);
        }
        out.push_str(&text[spans[i + k].1..spans[i + k].2]);
    }
    out.push_str(&text[spans[j].2..]);
    if out == text {
        return None;
    }
    let new_spans = line_spans(&out);
    let lo = sel.0.min(sel.1);
    let map = |c: usize| {
        let (l, col) = line_col(text, c);
        let col = match (i..=j).contains(&l).then(|| edits[l - i]) {
            // The start of a selection at the comment's column takes the new comment in.
            Some((at, d)) if d > 0 => if col > at || (col == at && !(c == lo && sel.0 != sel.1)) { col + d as usize } else { col },
            Some((at, d)) if d < 0 => if col <= at { col } else { col.saturating_sub((-d) as usize).max(at) },
            _ => col,
        };
        char_at(&out, &new_spans, l, col)
    };
    let sel = (map(sel.0), map(sel.1));
    Some((out, sel))
}

/// How a comment is written at byte `at`: (start, end), the end empty for line comments. In HTML,
/// Vue and Svelte files the scripts and styles have their own.
fn comment_style(lang: Lang, text: &str, at: usize) -> Option<(&'static str, &'static str)> {
    if let Some(tok) = lang.line_comment() {
        return Some((tok, ""));
    }
    let (html, css) = (("<!--", "-->"), ("/*", "*/"));
    match lang {
        Lang::Css => Some(css),
        Lang::Html | Lang::Vue | Lang::Svelte => {
            // Up to the start of the line: on the line of the tag itself it is markup.
            let before = text[..line_start(text, at)].to_ascii_lowercase();
            let inside = |open: &str, close: &str| before.rfind(open).is_some_and(|o| before[o..].contains('>') && !before[o..].contains(close));
            // The line that closes the section is markup too.
            let line = text[line_start(text, at)..line_end(text, at)].trim_start().to_ascii_lowercase();
            if inside("<script", "</script") && !line.starts_with("</script") {
                Some(("//", ""))
            } else if inside("<style", "</style") && !line.starts_with("</style") {
                Some(css)
            } else {
                Some(html)
            }
        }
        Lang::Xml | Lang::Markdown => Some(html),
        _ => None,
    }
}

/// Puts the selected lines in one block comment, or takes away the one around them. Blank lines
/// at the ends stay outside. The selection follows its text. None when there is no text, or a
/// comment among the lines (these do not nest: the first end would close both).
fn comment_block(text: &str, sel: (usize, usize), open: &str, close: &str) -> Option<(String, (usize, usize))> {
    let spans = line_spans(text);
    let (i, j) = sel_lines(text, sel);
    let all = &text[spans[i].0..spans[j].1];
    let body = all.trim();
    if body.is_empty() {
        return None;
    }
    let a = spans[i].0 + (all.len() - all.trim_start().len());
    let b = a + body.len();
    let (ca, cb) = (char_of(text, a), char_of(text, b));
    if let Some(inner) = body.strip_prefix(open).and_then(|x| x.strip_suffix(close)) {
        if inner.contains(open) || inner.contains(close) {
            return None;
        }
        let inner = inner.strip_prefix(' ').unwrap_or(inner);
        let inner = inner.strip_suffix(' ').unwrap_or(inner);
        // Chars taken off each end (the marks and a space are ASCII).
        let head = text[a..].find(inner).filter(|_| !inner.is_empty()).unwrap_or(open.len());
        let n = inner.chars().count();
        let map = |c: usize| if c <= ca { c } else if c >= cb { c - (cb - ca - n) } else { ca + (c - ca).saturating_sub(head).min(n) };
        return Some((format!("{}{inner}{}", &text[..a], &text[b..]), (map(sel.0), map(sel.1))));
    }
    if body.contains(open) || body.contains(close) {
        return None;
    }
    let (o, c) = (open.len() + 1, close.len() + 1);
    let lo = sel.0.min(sel.1);
    let map = |x: usize| {
        // The start of a selection at the comment's start takes it in; a caret moves with its text.
        let start = x > ca || (x == ca && !(x == lo && sel.0 != sel.1));
        x + if start { o } else { 0 } + if x > cb { c } else { 0 }
    };
    Some((format!("{}{open} {body} {close}{}", &text[..a], &text[b..]), (map(sel.0), map(sel.1))))
}

/// Takes the spaces and tabs off the ends of the lines, except line `keep` (0-based: the caret's
/// line during an auto save, where they may be what was just typed). The selection (anchor,
/// head) stays on its text. None when no line has any.
fn trim_trailing(text: &str, sel: (usize, usize), keep: Option<usize>) -> Option<(String, (usize, usize))> {
    let spans = line_spans(text);
    let mut out = String::with_capacity(text.len());
    let mut changed = false;
    for (l, &(s, e, n)) in spans.iter().enumerate() {
        let line = &text[s..e];
        let t = if keep == Some(l) { line } else { line.trim_end_matches([' ', '\t']) };
        changed |= t.len() != line.len();
        out.push_str(t);
        out.push_str(&text[e..n]);
    }
    if !changed {
        return None;
    }
    // Only line ends went: a column past the new end lands on it.
    let new_spans = line_spans(&out);
    let map = |c: usize| {
        let (l, col) = line_col(text, c);
        char_at(&out, &new_spans, l, col)
    };
    let sel = (map(sel.0), map(sel.1));
    Some((out, sel))
}

/// The match F3 goes to from the selection `sel` (start <= end): the first after it, or the last
/// before it, round the ends. The one selected already does not count.
fn match_from(matches: &[(usize, usize)], sel: (usize, usize), next: bool) -> Option<usize> {
    if next {
        // A match may start where the selected one ends; one starting at a bare caret counts too.
        matches.iter().position(|m| m.0 >= sel.1 && *m != sel).or((!matches.is_empty()).then_some(0))
    } else {
        matches.iter().rposition(|m| m.1 <= sel.0 && *m != sel).or(matches.len().checked_sub(1))
    }
}

/// The lines (1-based) that define `name`. Rust's `impl` blocks only when nothing else does.
fn symbol_lines(syms: &[Sym], name: &str) -> Vec<usize> {
    let of = |impls: bool| -> Vec<usize> { syms.iter().filter(|s| s.name == name && (s.kind == SymKind::Impl) == impls).map(|s| s.line).collect() };
    let v = of(false);
    if v.is_empty() { of(true) } else { v }
}

/// A place pasted into Ctrl+P, as logs and compilers write it: `src/a.rs:12`, `a.rs:12:5`,
/// `src\a.cs(12,5)`, also with the open folder `root` in front. Returns what to look for in the
/// list of files, and the (line, column) to go to.
fn split_place(s: &str, root: Option<&Path>) -> (String, Option<(usize, usize)>) {
    let s = s.trim().replace('\\', "/");
    let mut found = None;
    if let Some((head, at)) = s.strip_suffix(')').and_then(|t| t.rsplit_once('(')).and_then(|(h, t)| Some((h, parse_goto(t)?))) {
        found = Some((head.to_string(), Some(at)));
    }
    if found.is_none() {
        for (i, _) in s.match_indices(':') {
            // The ":" of a drive is followed by a slash, never by a number.
            let rest = &s[i + 1..];
            let n = rest.find(|c: char| !c.is_ascii_digit() && c != ':').unwrap_or(rest.len());
            // Still being typed: "a.rs:".
            if rest.is_empty() {
                found = Some((s[..i].to_string(), None));
            } else if let Some(at) = parse_goto(rest[..n].trim_end_matches(':')) {
                found = Some((s[..i].to_string(), Some(at)));
            }
            if found.is_some() {
                break;
            }
        }
    }
    let (mut name, at) = found.unwrap_or((s, None));
    if let Some(r) = root.map(|r| format!("{}/", r.to_string_lossy().replace('\\', "/").trim_end_matches('/'))) {
        // Windows names ignore case. `get`: never cut inside a character.
        if name.get(..r.len()).is_some_and(|h| h.eq_ignore_ascii_case(&r)) {
            name = name.split_off(r.len());
        }
    }
    if let Some(rest) = name.strip_prefix("./") {
        name = rest.to_string();
    }
    (name, at)
}

/// "12", "12:5", "12,5" or "12 5" typed after ":" in Go to Line: (line, column), column 0 when
/// none was given. None when there is no line number (or it is 0).
fn parse_goto(s: &str) -> Option<(usize, usize)> {
    let mut it = s.trim().splitn(2, [':', ',', ' ']);
    let line = it.next()?.trim().parse::<usize>().ok().filter(|l| *l > 0)?;
    let col = match it.next().map(str::trim).filter(|c| !c.is_empty()) {
        Some(c) => c.parse::<usize>().ok()?.max(1),
        None => 0,
    };
    Some((line, col))
}

/// The lines a whole-line command works on: the selected ones, or every line when the selection
/// is within one line. An empty last line (the text ends with a line break) is left out.
fn block_lines(text: &str, spans: &[(usize, usize, usize)], sel: (usize, usize)) -> (usize, usize, bool) {
    let (i, j) = sel_lines(text, sel);
    let (i, mut j, whole) = if i == j { (0, spans.len() - 1, true) } else { (i, j, false) };
    if j > i && spans[j].0 == spans[j].1 && spans[j].2 == text.len() {
        j -= 1;
    }
    (i, j, whole)
}

/// Writes `lines` in place of lines `i..=j`; the line endings stay where they were (the last line
/// written takes line `j`'s). Returns the text and the char range of the written block.
fn put_lines(text: &str, spans: &[(usize, usize, usize)], i: usize, j: usize, lines: &[&str]) -> (String, (usize, usize)) {
    let mut out = String::with_capacity(text.len());
    out.push_str(&text[..spans[i].0]);
    let start = out.chars().count();
    let mut end = start;
    for (k, l) in lines.iter().enumerate() {
        out.push_str(l);
        end = out.chars().count();
        let src = if k + 1 == lines.len() { j } else { i + k };
        out.push_str(&text[spans[src].1..spans[src].2]);
    }
    out.push_str(&text[spans[j].2..]);
    (out, (start, end))
}

/// Sorts the selected lines (every line when nothing spans lines), case-insensitively first,
/// ascending or `desc`. The sorted block is selected; on a whole-file sort the caret stays. None:
/// already in order.
fn sort_lines(text: &str, sel: (usize, usize), desc: bool) -> Option<(String, (usize, usize))> {
    let spans = line_spans(text);
    let (i, j, whole) = block_lines(text, &spans, sel);
    let mut lines: Vec<&str> = (i..=j).map(|l| &text[spans[l].0..spans[l].1]).collect();
    lines.sort_by(|a, b| {
        let o = a.to_lowercase().cmp(&b.to_lowercase()).then_with(|| a.cmp(b));
        if desc { o.reverse() } else { o }
    });
    let (out, block) = put_lines(text, &spans, i, j, &lines);
    if out == text {
        return None;
    }
    let n = out.chars().count();
    Some((out, if whole { (sel.0.min(n), sel.1.min(n)) } else { block }))
}

/// Takes away the selected lines (every line when nothing spans lines) that repeat an earlier
/// one, exactly. The rest is selected; on a whole-file pass the caret goes to the start of its
/// line, which may have moved up. None: no line repeats.
fn unique_lines(text: &str, sel: (usize, usize)) -> Option<(String, (usize, usize))> {
    let spans = line_spans(text);
    let (i, j, whole) = block_lines(text, &spans, sel);
    let mut seen = HashSet::new();
    let lines: Vec<&str> = (i..=j).map(|l| &text[spans[l].0..spans[l].1]).filter(|l| seen.insert(*l)).collect();
    if lines.len() == j - i + 1 {
        return None;
    }
    let (out, block) = put_lines(text, &spans, i, j, &lines);
    if !whole {
        return Some((out, block));
    }
    let new_spans = line_spans(&out);
    let l = line_col(text, sel.1).0.min(new_spans.len() - 1);
    let c = char_at(&out, &new_spans, l, 0);
    Some((out, (c, c)))
}

/// Reverses the order of the selected lines (every line when nothing spans lines). Selection
/// as in `sort_lines`. None: nothing would change.
fn reverse_lines(text: &str, sel: (usize, usize)) -> Option<(String, (usize, usize))> {
    let spans = line_spans(text);
    let (i, j, whole) = block_lines(text, &spans, sel);
    let lines: Vec<&str> = (i..=j).rev().map(|l| &text[spans[l].0..spans[l].1]).collect();
    let (out, block) = put_lines(text, &spans, i, j, &lines);
    if out == text {
        return None;
    }
    let n = out.chars().count();
    Some((out, if whole { (sel.0.min(n), sel.1.min(n)) } else { block }))
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Case {
    Upper,
    Lower,
    Title,
}

/// Each word with a capital first letter and the rest lower case.
fn title_case(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut start = true;
    for c in s.chars() {
        if c.is_alphanumeric() {
            if start {
                out.extend(c.to_uppercase());
            } else {
                out.extend(c.to_lowercase());
            }
            start = false;
        } else {
            // "don't" stays one word.
            start = !(c == '\'' || c == '’');
            out.push(c);
        }
    }
    out
}

/// Changes the case of the selection, or of the word at the caret when nothing is selected. The
/// changed text stays selected (in the selection's direction; the length may change: "ß" → "SS").
/// None: nothing to change.
fn change_case(text: &str, sel: (usize, usize), case: Case) -> Option<(String, (usize, usize))> {
    let (lo, hi) = if sel.0 == sel.1 { word_at(text, sel.0) } else { (sel.0.min(sel.1), sel.0.max(sel.1)) };
    if lo == hi {
        return None;
    }
    let (bl, bh) = (byte_of(text, lo), byte_of(text, hi));
    let part = &text[bl..bh];
    let new = match case {
        Case::Upper => part.to_uppercase(),
        Case::Lower => part.to_lowercase(),
        Case::Title => title_case(part),
    };
    if new == part {
        return None;
    }
    let end = lo + new.chars().count();
    let out = format!("{}{new}{}", &text[..bl], &text[bh..]);
    // A caret in a word keeps its place; a selection keeps its direction.
    let sel = if sel.0 == sel.1 { (sel.0.min(end), sel.0.min(end)) } else if sel.0 <= sel.1 { (lo, end) } else { (end, lo) };
    Some((out, sel))
}

const BRACKETS: [(u8, u8); 3] = [(b'(', b')'), (b'[', b']'), (b'{', b'}')];

/// How far (bytes) a bracket looks for its partner.
const BRACKET_SCAN: usize = 200_000;

/// The bracket touching the caret (the one before it first) and its partner, as char indexes.
/// Brackets in strings and comments are counted like the others. None: no bracket there, or no
/// partner within reach.
fn match_bracket(text: &str, caret: usize) -> Option<(usize, usize)> {
    let bytes = text.as_bytes();
    let b = byte_of(text, caret);
    // `at` holds an ASCII bracket, so it is a char of its own at char index `ci`.
    let partner = |at: usize, ci: usize| -> Option<(usize, usize)> {
        let ch = *bytes.get(at)?;
        if let Some(&(o, c)) = BRACKETS.iter().find(|p| p.0 == ch) {
            let mut depth = 0usize;
            for k in at..(at + BRACKET_SCAN).min(bytes.len()) {
                if bytes[k] == o {
                    depth += 1;
                } else if bytes[k] == c {
                    depth -= 1;
                    if depth == 0 {
                        return Some((ci, ci + text[at..k].chars().count()));
                    }
                }
            }
        } else if let Some(&(o, c)) = BRACKETS.iter().find(|p| p.1 == ch) {
            let mut depth = 0usize;
            for k in (at.saturating_sub(BRACKET_SCAN)..=at).rev() {
                if bytes[k] == c {
                    depth += 1;
                } else if bytes[k] == o {
                    depth -= 1;
                    if depth == 0 {
                        return Some((ci, ci - text[k..at].chars().count()));
                    }
                }
            }
        }
        None
    };
    (b > 0).then(|| partner(b - 1, caret - 1)).flatten().or_else(|| partner(b, caret))
}

/// Go to Bracket (Ctrl+Shift+\): the caret goes just after the partner of the bracket at the
/// caret, so the bracket before it is the one matched next time and the key goes back and forth.
fn bracket_jump(text: &str, caret: usize) -> Option<usize> {
    match_bracket(text, caret).map(|(_, to)| to + 1)
}

/// Remembers a closed file tab (newest last, one entry per path, at most 20).
fn push_closed(list: &mut Vec<(PathBuf, usize, usize)>, path: PathBuf, line: usize, col: usize) {
    list.retain(|(p, _, _)| !same_path(p, &path));
    list.push((path, line, col));
    if list.len() > 20 {
        list.remove(0);
    }
}

/// Takes the newest closed file that is not open now and still `exists`; entries passed over
/// because they are gone are dropped, open ones are kept for later.
fn pop_closed(list: &mut Vec<(PathBuf, usize, usize)>, open: &[PathBuf], exists: impl Fn(&Path) -> bool) -> Option<(PathBuf, usize, usize)> {
    let mut i = list.len();
    while i > 0 {
        i -= 1;
        if open.iter().any(|o| same_path(o, &list[i].0)) {
            continue;
        }
        let e = list.remove(i);
        if exists(&e.0) {
            return Some(e);
        }
    }
    None
}

/// The symbols around 1-based `line`, outermost first (the breadcrumb trail): each symbol at or
/// above the line, kept while nothing at its depth or shallower comes after it.
fn sym_trail(syms: &[Sym], line: usize) -> Vec<&Sym> {
    let mut stack: Vec<&Sym> = vec![];
    for s in syms.iter().take_while(|s| s.line <= line) {
        while stack.last().is_some_and(|t| t.depth >= s.depth) {
            stack.pop();
        }
        stack.push(s);
    }
    stack
}

/// Sticky scroll: the headers of the scopes that enclose the first line shown under them, outermost
/// first, at most `max`. `first` is the 1-based top line of the view; the pinned rows cover lines,
/// so the line under them decides. A scope is left once a line is back at (or left of) its
/// header's indentation, except the closing bracket line; Markdown sections only end at the
/// next heading.
fn sticky_headers<'a>(syms: &'a [Sym], line_text: impl Fn(usize) -> &'a str, first: usize, max: usize, md: bool) -> Vec<&'a Sym> {
    let indent = |s: &str| s.chars().take_while(|c| *c == ' ' || *c == '\t').map(|c| if c == '\t' { 4 } else { 1 }).sum::<usize>();
    let encloses = |s: &Sym, l: usize| {
        if s.line >= l {
            return false;
        }
        if md {
            return true;
        }
        let head = indent(line_text(s.line));
        // The nearest non-blank line at or above `l`, past the header.
        let mut k = l;
        while k > s.line {
            let t = line_text(k);
            if !t.trim().is_empty() {
                let tt = t.trim_start();
                return indent(t) > head || (indent(t) == head && k == l && tt.starts_with(['}', ')', ']']));
            }
            k -= 1;
        }
        true
    };
    let mut n = 0;
    let mut out: Vec<&Sym> = vec![];
    // Each pinned row hides one more line: settle on a count that is stable.
    for _ in 0..=max {
        let l = first + n;
        let mut t: Vec<&Sym> = sym_trail(syms, l).into_iter().filter(|s| encloses(s, l)).collect();
        if t.len() > max {
            t.drain(..t.len() - max);
        }
        let len = t.len();
        out = t;
        if len == n {
            break;
        }
        n = len;
    }
    out
}

/// Indexes of the symbols whose name matches the outline filter (all of them, in order, when
/// it is empty); best match first otherwise.
fn outline_filter(syms: &[Sym], q: &str) -> Vec<usize> {
    if q.is_empty() {
        return (0..syms.len()).collect();
    }
    let mut v: Vec<(i32, usize)> = syms.iter().enumerate().filter_map(|(i, s)| fuzzy(q, &s.name).map(|k| (k, i))).collect();
    v.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
    v.into_iter().map(|x| x.1).collect()
}

/// The text with a line break at its end, or None when it has one (or is empty).
fn with_final_newline(text: &str) -> Option<String> {
    (!text.is_empty() && !text.ends_with('\n')).then(|| format!("{text}\n"))
}

/// Rewrites each line's leading whitespace as tabs (`to_tabs`, `size` columns per tab, the
/// remainder as spaces) or as spaces. Keeps the selection on the same line and text. None: no
/// change.
fn convert_indent(text: &str, to_tabs: bool, size: usize, sel: (usize, usize)) -> Option<(String, (usize, usize))> {
    let size = size.max(1);
    let spans = line_spans(text);
    let mut out = String::with_capacity(text.len());
    let mut changed = false;
    // Per line: (old leading chars, new leading chars).
    let mut lead: Vec<(usize, usize)> = Vec::with_capacity(spans.len());
    for &(s, e, n) in &spans {
        let line = &text[s..e];
        let ws_len = line.len() - line.trim_start_matches([' ', '\t']).len();
        let ws = &line[..ws_len];
        let mut cols = 0;
        for c in ws.chars() {
            cols = if c == '\t' { (cols / size + 1) * size } else { cols + 1 };
        }
        let new_ws = if to_tabs { format!("{}{}", "\t".repeat(cols / size), " ".repeat(cols % size)) } else { " ".repeat(cols) };
        changed |= new_ws != ws;
        lead.push((ws.chars().count(), new_ws.chars().count()));
        out.push_str(&new_ws);
        out.push_str(&line[ws_len..]);
        out.push_str(&text[e..n]);
    }
    if !changed {
        return None;
    }
    let new_spans = line_spans(&out);
    let map = |c: usize| {
        let (l, col) = line_col(text, c);
        let (old, new) = lead.get(l).copied().unwrap_or((0, 0));
        let col = if col >= old { col - old + new } else { col.min(new) };
        char_at(&out, &new_spans, l, col)
    };
    let sel = (map(sel.0), map(sel.1));
    Some((out, sel))
}

/// Status bar text of an indent unit.
fn indent_label(indent: &str) -> String {
    if indent == "\t" {
        "Tab Size: 4".into()
    } else {
        format!("Spaces: {}", indent.len())
    }
}

/// Encodings the backend writes.
const ENCODINGS: &[&str] = &["utf-8", "utf-8-bom", "utf-16le", "utf-16be", "windows-1252"];

fn encoding_label(e: &str) -> &str {
    match e {
        "utf-8" => "UTF-8",
        "utf-8-bom" => "UTF-8 with BOM",
        "utf-16le" => "UTF-16 LE",
        "utf-16be" => "UTF-16 BE",
        "windows-1252" => "Windows 1252",
        x => x,
    }
}

/// Whether Windows-1252 has the char (the backend would write an HTML entity instead).
fn cp1252_has(c: char) -> bool {
    const HIGH: &str = "€‚ƒ„…†‡ˆ‰Š‹ŒŽ‘’“”•–—˜™š›œžŸ";
    let u = c as u32;
    u < 0x80 || (0xA0..=0xFF).contains(&u) || matches!(u, 0x81 | 0x8D | 0x8F | 0x90 | 0x9D) || HIGH.contains(c)
}

/// Width of the zen mode text column: about 120 columns, kept clear of the exit button.
fn zen_width(avail: f32, font: f32) -> f32 {
    let want = font * 0.6 * 120.0 + 100.0;
    want.min(avail - 80.0).max(avail.min(360.0))
}

/// The tabs after `id` in `list` (Close to the Right).
fn ids_right_of(list: &[u64], id: u64) -> Vec<u64> {
    list.iter().position(|x| *x == id).map(|i| list[i + 1..].to_vec()).unwrap_or_default()
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// The other places of the selected word, as char ranges: whole-word, case-sensitive matches,
/// at most `max`. Empty unless the selection is exactly one word.
fn occurrences(text: &str, sel: (usize, usize), max: usize) -> Vec<(usize, usize)> {
    let (a, b) = (sel.0.min(sel.1), sel.0.max(sel.1));
    if a == b || b - a > 200 {
        return vec![];
    }
    let (ba, bb) = (byte_of(text, a), byte_of(text, b));
    let needle = &text[ba..bb];
    let whole = |s: usize, e: usize| !text[..s].chars().next_back().is_some_and(is_word) && !text[e..].chars().next().is_some_and(is_word);
    if !needle.chars().all(is_word) || !whole(ba, bb) {
        return vec![];
    }
    let n = b - a;
    let mut v = vec![];
    // Byte offsets to char offsets in one walk.
    let (mut last_b, mut last_c) = (0usize, 0usize);
    for (s, _) in text.match_indices(needle) {
        let e = s + needle.len();
        if !whole(s, e) {
            continue;
        }
        last_c += text[last_b..s].chars().count();
        last_b = s;
        if last_c != a {
            v.push((last_c, last_c + n));
            if v.len() >= max {
                break;
            }
        }
    }
    v
}

/// Plain Ctrl+K opens the app's command palette, which reads it after the tools have drawn;
/// the TextEdit would first take it as "delete to the end of the line". When this frame has
/// one, the editor gives up the keyboard so the TextEdit leaves the text alone. True: it did.
fn ctrl_k_guard(ctx: &egui::Context, id: egui::Id) -> bool {
    let hit = ctx.input(|i| i.events.iter().any(|e| matches!(e, egui::Event::Key { key: Key::K, pressed: true, modifiers, .. } if modifiers.ctrl && !modifiers.shift)));
    if hit {
        ctx.memory_mut(|m| m.surrender_focus(id));
    }
    hit
}

const PAIRS: [(char, char); 6] = [('(', ')'), ('[', ']'), ('{', '}'), ('"', '"'), ('\'', '\''), ('`', '`')];

/// What typing `ch` does when it is a bracket or a quote: it goes around the selection, steps
/// over the same closing character, or comes with its pair (caret inside). None: nothing
/// special, it is typed as usual. A stepped-over character gives the text back unchanged.
fn type_pair(text: &str, sel: (usize, usize), ch: char) -> Option<(String, (usize, usize))> {
    let (lo, hi) = (sel.0.min(sel.1), sel.0.max(sel.1));
    let (blo, bhi) = (byte_of(text, lo), byte_of(text, hi));
    let close = PAIRS.iter().find(|p| p.0 == ch).map(|p| p.1);
    if lo < hi {
        let close = close?;
        return Some((format!("{}{ch}{}{close}{}", &text[..blo], &text[blo..bhi], &text[bhi..]), (sel.0 + 1, sel.1 + 1)));
    }
    let (prev, next) = (text[..blo].chars().next_back(), text[blo..].chars().next());
    let quote = close == Some(ch);
    if quote && prev == Some('\\') {
        // An escaped quote.
        return None;
    }
    if next == Some(ch) && PAIRS.iter().any(|p| p.1 == ch) {
        return Some((text.to_string(), (lo + 1, lo + 1)));
    }
    let close = close?;
    // Not glued to what follows; and no quote inside a word (don't) or as a third in a row (""").
    let room = next.is_none_or(|c| c.is_whitespace() || ")]}>,;:.".contains(c));
    if !room || (quote && prev.is_some_and(|c| c.is_alphanumeric() || c == '_' || c == ch)) {
        return None;
    }
    Some((format!("{}{ch}{close}{}", &text[..blo], &text[blo..]), (lo + 1, lo + 1)))
}

/// Backspace between an empty pair takes both characters. None: an ordinary Backspace.
fn backspace_pair(text: &str, sel: (usize, usize)) -> Option<(String, (usize, usize))> {
    if sel.0 != sel.1 {
        return None;
    }
    let b = byte_of(text, sel.0);
    let (prev, next) = (text[..b].chars().next_back()?, text[b..].chars().next()?);
    if !PAIRS.contains(&(prev, next)) {
        return None;
    }
    Some((format!("{}{}", &text[..b - prev.len_utf8()], &text[b + next.len_utf8()..]), (sel.0 - 1, sel.0 - 1)))
}

/// The editor's selection as (anchor, head), in chars.
fn cursor_of(ctx: &egui::Context, id: egui::Id) -> Option<(usize, usize)> {
    let r = egui::TextEdit::load_state(ctx, id)?.cursor.char_range()?;
    Some((r.secondary.index.0, r.primary.index.0))
}

/// Above this size an edit is left to egui's own undo timing: the undo history can only be
/// reached by cloning it, and each of its entries holds the whole text.
const UNDO_STEP_MAX: usize = 512 * 1024;

/// Replaces the text and the selection as one undo step. egui makes an undo point only after a
/// second without changes, so both the state before and the state after are added here: one
/// Ctrl+Z takes back exactly this edit, and what was typed just before it stays.
fn commit_edit(ctx: &egui::Context, id: egui::Id, d: &mut Doc, before: (usize, usize), text: String, sel: (usize, usize)) {
    let range = |(a, h): (usize, usize)| CCursorRange::two(CCursor::new(a), CCursor::new(h));
    let mut st = egui::TextEdit::load_state(ctx, id).unwrap_or_default();
    if d.text.len().max(text.len()) <= UNDO_STEP_MAX {
        // The stored range when it is the one we worked on: it is what egui last fed the undoer.
        let was = st.cursor.char_range().filter(|r| (r.secondary.index.0, r.primary.index.0) == before).unwrap_or_else(|| range(before));
        let after = (range(sel), text.clone());
        let mut undo = st.undoer();
        undo.add_undo(&(was, d.text.clone()));
        // Feeding the new state drops stale redos, which add_undo alone keeps.
        undo.feed_state(ctx.input(|i| i.time), &after);
        undo.add_undo(&after);
        st.set_undoer(undo);
    }
    st.cursor.set_char_range(Some(range(sel)));
    egui::TextEdit::store_state(ctx, id, st);
    d.text = text;
    // The extra cursors point into the old text.
    d.extra.clear();
    d.follow = true;
    mark_edit(d);
}

/// Runs a line command on the selection `sel` (anchor, head). False: nothing to do.
fn line_cmd(ctx: &egui::Context, id: egui::Id, d: &mut Doc, c: Cmd, sel: (usize, usize)) -> bool {
    let n = d.text.chars().count();
    let sel = (sel.0.min(n), sel.1.min(n));
    let t = d.text.as_str();
    let r = match c {
        Cmd::MoveLineUp => move_lines(t, sel, true),
        Cmd::MoveLineDown => move_lines(t, sel, false),
        Cmd::CopyLineUp => Some(copy_lines(t, sel, true)),
        Cmd::CopyLineDown => Some(copy_lines(t, sel, false)),
        Cmd::DeleteLine => delete_lines(t, sel),
        Cmd::InsertLineBelow => Some(insert_line(t, sel, false)),
        Cmd::InsertLineAbove => Some(insert_line(t, sel, true)),
        Cmd::IndentLine => indent_lines(t, sel, &d.indent, false),
        Cmd::OutdentLine => indent_lines(t, sel, &d.indent, true),
        Cmd::JoinLines => join_lines(t, sel),
        Cmd::Comment => match comment_style(d.lang, t, byte_of(t, sel.0.min(sel.1))) {
            Some((tok, "")) => comment_lines(t, sel, tok),
            Some((open, close)) => comment_block(t, sel, open, close),
            None => None,
        },
        Cmd::SortAsc => sort_lines(t, sel, false),
        Cmd::SortDesc => sort_lines(t, sel, true),
        Cmd::UniqueLines => unique_lines(t, sel),
        Cmd::ReverseLines => reverse_lines(t, sel),
        Cmd::Upper => change_case(t, sel, Case::Upper),
        Cmd::Lower => change_case(t, sel, Case::Lower),
        Cmd::Title => change_case(t, sel, Case::Title),
        _ => None,
    };
    let Some((text, new_sel)) = r else { return false };
    commit_edit(ctx, id, d, sel, text, new_sel);
    true
}

/// Takes a key press with exactly these modifiers. `consume_key` lets extra Shift and Alt
/// through: Alt+Up would also take Shift+Alt+Up, and Ctrl+[ would take AltGr+8 (Ctrl+Alt),
/// which types "[" on many keyboards.
fn take_key(i: &mut egui::InputState, m: Modifiers, k: Key) -> bool {
    let n = i.events.len();
    i.events.retain(|e| !matches!(e, egui::Event::Key { key, pressed: true, modifiers, .. } if *key == k && modifiers.matches_exact(m)));
    i.events.len() != n
}

/// The caret's whole line with its line break: what Ctrl+C and Ctrl+X take without a selection.
fn caret_line(text: &str, caret: usize) -> String {
    let b = byte_of(text, caret);
    format!("{}\n", text[line_start(text, b)..line_end(text, b)].trim_end_matches('\r'))
}

/// Pastes a line taken by `caret_line` above the caret's line; the caret stays on its text.
fn paste_line(text: &str, caret: usize, line: &str) -> (String, (usize, usize)) {
    let ls = line_start(text, byte_of(text, caret));
    let c = caret.min(text.chars().count()) + line.chars().count();
    (format!("{}{line}{}", &text[..ls], &text[ls..]), (c, c))
}

/// Ctrl+C / Ctrl+X without a selection take the whole line, and pasting it again puts it above
/// the caret's line, like VS Code. With a selection or several cursors the usual keys act.
fn line_clip_keys(ctx: &egui::Context, id: egui::Id, d: &mut Doc) -> bool {
    let Some((a, h)) = cursor_of(ctx, id) else { return false };
    if a != h || !d.extra.is_empty() || d.text.is_empty() {
        return false;
    }
    let slot = egui::Id::NULL.with("code-line-clip");
    let ours: Option<String> = ctx.data(|x| x.get_temp(slot));
    // The first of these events only: one frame holds one key press of them.
    let hit = ctx.input_mut(|i| {
        let k = i.events.iter().position(|e| match e {
            egui::Event::Copy | egui::Event::Cut => true,
            egui::Event::Paste(t) => ours.as_ref().is_some_and(|o| *o == t.replace("\r\n", "\n")),
            _ => false,
        })?;
        Some(i.events.remove(k))
    });
    match hit {
        Some(egui::Event::Paste(_)) => {
            let (text, sel) = paste_line(&d.text, h, ours.as_deref().unwrap_or(""));
            commit_edit(ctx, id, d, (a, h), text, sel);
            true
        }
        Some(e) => {
            let line = caret_line(&d.text, h);
            ctx.data_mut(|x| x.insert_temp(slot, line.clone()));
            ctx.copy_text(line);
            e == egui::Event::Cut && line_cmd(ctx, id, d, Cmd::DeleteLine, (a, h))
        }
        None => false,
    }
}

/// The line commands on their keys. A key is taken even when its command has nothing to do
/// (Alt+Up on the first line), so it never moves the caret instead.
fn line_keys(ctx: &egui::Context, id: egui::Id, d: &mut Doc) -> bool {
    let (alt, shift, cmd) = (Modifiers::ALT, Modifiers::SHIFT, Modifiers::COMMAND);
    let keys = [
        (alt, Key::ArrowUp, Cmd::MoveLineUp),
        (alt, Key::ArrowDown, Cmd::MoveLineDown),
        (alt | shift, Key::ArrowUp, Cmd::CopyLineUp),
        (alt | shift, Key::ArrowDown, Cmd::CopyLineDown),
        (cmd | shift, Key::K, Cmd::DeleteLine),
        (cmd, Key::Enter, Cmd::InsertLineBelow),
        (cmd | shift, Key::Enter, Cmd::InsertLineAbove),
        (cmd, Key::CloseBracket, Cmd::IndentLine),
        (cmd, Key::OpenBracket, Cmd::OutdentLine),
        (cmd, Key::J, Cmd::JoinLines),
    ];
    // What was typed before the key goes in first (at several cursors: `multi_keys`).
    let typed = d.extra.is_empty()
        && type_up_to(ctx, id, d, |e| matches!(e, egui::Event::Key { key, pressed: true, modifiers, .. } if keys.iter().any(|(m, k, _)| k == key && modifiers.matches_exact(*m)))).is_some_and(|x| x.1);
    let mut hit = None;
    ctx.input_mut(|i| {
        for (m, k, c) in keys {
            if take_key(i, m, k) {
                hit = Some(c);
            }
        }
    });
    let (Some(c), Some(sel)) = (hit, cursor_of(ctx, id)) else { return typed };
    line_cmd(ctx, id, d, c, sel) || typed
}

/// Bracket and quote pairs. Takes the typed characters (and a Backspace inside an empty pair)
/// only from the head of this frame's events, so what comes after them (a Backspace and a
/// letter from an input method, say) still reaches the TextEdit in order. Undo is egui's own,
/// as for any typing.
fn pair_keys(ctx: &egui::Context, id: egui::Id, d: &mut Doc) -> bool {
    // With extra cursors the typing belongs to multi_keys.
    if !d.extra.is_empty() {
        return false;
    }
    let Some(mut sel) = cursor_of(ctx, id) else { return false };
    // In Rust "'" starts a lifetime far more often than a char.
    let skip = (d.lang == Lang::Rust).then_some('\'');
    let mut text: Option<String> = None;
    let mut head = true;
    ctx.input_mut(|i| {
        i.events.retain(|e| {
            if !head {
                return true;
            }
            let cur = text.as_deref().unwrap_or(&d.text);
            let r = match e {
                egui::Event::Text(s) => {
                    let mut cs = s.chars();
                    match (cs.next(), cs.next()) {
                        (Some(ch), None) if Some(ch) != skip => type_pair(cur, sel, ch),
                        _ => None,
                    }
                }
                egui::Event::Key { key: Key::Backspace, pressed: true, modifiers, .. } if modifiers.is_none() => backspace_pair(cur, sel),
                // A press that edits or moves ends the run; the press that comes with a typed character does not.
                egui::Event::Key { key, pressed: true, modifiers, .. } => {
                    head = !(modifiers.command || modifiers.ctrl || modifiers.mac_cmd || matches!(key, Key::Backspace | Key::Delete | Key::Enter | Key::Tab | Key::Escape | Key::ArrowLeft | Key::ArrowRight | Key::ArrowUp | Key::ArrowDown | Key::Home | Key::End | Key::PageUp | Key::PageDown));
                    return true;
                }
                egui::Event::Paste(_) | egui::Event::Cut | egui::Event::Ime(_) | egui::Event::PointerButton { .. } => {
                    head = false;
                    return true;
                }
                _ => return true,
            };
            match r {
                Some((t, s)) => {
                    text = Some(t);
                    sel = s;
                    false
                }
                None => {
                    head = false;
                    true
                }
            }
        });
    });
    let Some(text) = text else { return false };
    set_sel(ctx, id, sel.0, sel.1);
    d.follow = true;
    if text == d.text {
        // Only stepped over a closing character.
        return false;
    }
    d.text = text;
    mark_edit(d);
    true
}

// ------------------------------------------------------------------ outline (symbols)

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum SymKind {
    Function,
    Method,
    Class,
    Struct,
    Enum,
    Interface,
    Type,
    Module,
    Impl,
    Const,
    Macro,
    Heading,
}

impl SymKind {
    /// Badge letter and colour, like VS Code's symbol icons.
    fn badge(self) -> (&'static str, Color32) {
        let purple = Color32::from_rgb(0xa3, 0x71, 0xf7);
        let orange = Color32::from_rgb(0xe3, 0x8b, 0x2f);
        let blue = Color32::from_rgb(0x4f, 0x8c, 0xff);
        let teal = Color32::from_rgb(0x2a, 0xa1, 0x98);
        match self {
            SymKind::Function => ("ƒ", purple),
            SymKind::Method => ("m", purple),
            SymKind::Class => ("C", orange),
            SymKind::Struct => ("S", orange),
            SymKind::Enum => ("E", orange),
            SymKind::Interface => ("I", blue),
            SymKind::Type => ("T", blue),
            SymKind::Module => ("{}", teal),
            SymKind::Impl => ("⊢", teal),
            SymKind::Const => ("K", blue),
            SymKind::Macro => ("!", teal),
            SymKind::Heading => ("#", teal),
        }
    }
    fn label(self) -> &'static str {
        match self {
            SymKind::Function => "function",
            SymKind::Method => "method",
            SymKind::Class => "class",
            SymKind::Struct => "struct",
            SymKind::Enum => "enum",
            SymKind::Interface => "interface",
            SymKind::Type => "type",
            SymKind::Module => "module",
            SymKind::Impl => "impl",
            SymKind::Const => "const",
            SymKind::Macro => "macro",
            SymKind::Heading => "heading",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
struct Sym {
    name: String,
    kind: SymKind,
    /// 1-based.
    line: usize,
    depth: usize,
}

struct SymRules {
    /// (pattern, kind, capture group of the name; 0: the `impl` header text).
    rules: Vec<(regex::Regex, SymKind, usize)>,
}

fn sym_rules(lang: Lang) -> Option<&'static SymRules> {
    use std::sync::OnceLock;
    static RUST: OnceLock<SymRules> = OnceLock::new();
    static JS: OnceLock<SymRules> = OnceLock::new();
    static PY: OnceLock<SymRules> = OnceLock::new();
    static GO: OnceLock<SymRules> = OnceLock::new();
    static CS: OnceLock<SymRules> = OnceLock::new();
    let re = |s: &str| regex::Regex::new(s).expect("symbol regex");
    const VIS: &str = r"^\s*(?:pub(?:\s*\([^)]*\))?\s+)?";
    let cell = match lang {
        Lang::Rust => &RUST,
        Lang::JavaScript | Lang::TypeScript => &JS,
        Lang::Python => &PY,
        Lang::Go => &GO,
        Lang::CSharp | Lang::Java | Lang::Kotlin => &CS,
        _ => return None,
    };
    Some(cell.get_or_init(|| match lang {
        Lang::Rust => SymRules {
            rules: vec![
                (re(&format!(r#"{VIS}(?:(?:const|async|unsafe|extern\s+"[^"]*")\s+)*fn\s+([A-Za-z_]\w*)"#)), SymKind::Function, 1),
                (re(&format!(r"{VIS}struct\s+([A-Za-z_]\w*)")), SymKind::Struct, 1),
                (re(&format!(r"{VIS}union\s+([A-Za-z_]\w*)")), SymKind::Struct, 1),
                (re(&format!(r"{VIS}enum\s+([A-Za-z_]\w*)")), SymKind::Enum, 1),
                (re(&format!(r"{VIS}(?:unsafe\s+)?trait\s+([A-Za-z_]\w*)")), SymKind::Interface, 1),
                (re(&format!(r"{VIS}type\s+([A-Za-z_]\w*)")), SymKind::Type, 1),
                (re(&format!(r"{VIS}mod\s+([A-Za-z_]\w*)")), SymKind::Module, 1),
                (re(&format!(r"{VIS}(?:const|static)\s+(?:mut\s+)?([A-Za-z_]\w*)\s*:")), SymKind::Const, 1),
                (re(r"^\s*macro_rules!\s*([A-Za-z_]\w*)"), SymKind::Macro, 1),
                (re(r"^\s*(?:unsafe\s+)?impl\b(?:\s*<[^{]*?>)?\s+([^{]+?)\s*(?:\bwhere\b.*)?\{?\s*$"), SymKind::Impl, 1),
            ],
        },
        Lang::JavaScript | Lang::TypeScript => SymRules {
            rules: vec![
                (re(r"^\s*(?:export\s+)?(?:default\s+)?(?:async\s+)?function\s*\*?\s*([A-Za-z_$][\w$]*)"), SymKind::Function, 1),
                (re(r"^\s*(?:export\s+)?(?:default\s+)?(?:abstract\s+)?class\s+([A-Za-z_$][\w$]*)"), SymKind::Class, 1),
                (re(r"^\s*(?:export\s+)?(?:declare\s+)?interface\s+([A-Za-z_$][\w$]*)"), SymKind::Interface, 1),
                (re(r"^\s*(?:export\s+)?(?:declare\s+)?type\s+([A-Za-z_$][\w$]*)\s*(?:<[^=]*>)?\s*="), SymKind::Type, 1),
                (re(r"^\s*(?:export\s+)?(?:declare\s+)?(?:const\s+)?enum\s+([A-Za-z_$][\w$]*)"), SymKind::Enum, 1),
                (re(r"^\s*(?:export\s+)?(?:declare\s+)?(?:namespace|module)\s+([A-Za-z_$][\w$.]*)\s*\{"), SymKind::Module, 1),
                (re(r"^\s*(?:export\s+)?(?:const|let|var)\s+([A-Za-z_$][\w$]*)\s*(?::[^=]+)?=\s*(?:async\s+)?(?:function\b|\([^)]*\)\s*(?::[^=]+)?=>|[A-Za-z_$][\w$]*\s*=>)"), SymKind::Function, 1),
                (re(r"^\s+(?:(?:public|private|protected|static|async|readonly|override|abstract|get|set)\s+)*\*?([A-Za-z_$#][\w$]*)\s*(?:<[^>]*>)?\s*\([^)]*\)\s*(?::\s*[^{=;]+)?\{\s*$"), SymKind::Method, 1),
            ],
        },
        Lang::Python => SymRules {
            rules: vec![
                (re(r"^\s*(?:async\s+)?def\s+([A-Za-z_]\w*)"), SymKind::Function, 1),
                (re(r"^\s*class\s+([A-Za-z_]\w*)"), SymKind::Class, 1),
            ],
        },
        Lang::Go => SymRules {
            rules: vec![
                (re(r"^func\s+\(\s*\w*\s+\*?([A-Za-z_]\w*)(?:\[[^\]]*\])?\s*\)\s*([A-Za-z_]\w*)"), SymKind::Method, 2),
                (re(r"^func\s+([A-Za-z_]\w*)"), SymKind::Function, 1),
                (re(r"^type\s+([A-Za-z_]\w*)(?:\[[^\]]*\])?\s+struct\b"), SymKind::Struct, 1),
                (re(r"^type\s+([A-Za-z_]\w*)(?:\[[^\]]*\])?\s+interface\b"), SymKind::Interface, 1),
                (re(r"^type\s+([A-Za-z_]\w*)"), SymKind::Type, 1),
                (re(r"^\s*([A-Za-z_]\w*)\s+(?:\[[^\]]*\])?\s*struct\s*\{"), SymKind::Struct, 1),
            ],
        },
        _ => SymRules {
            // C#, Java, Kotlin.
            rules: vec![
                (re(r"^\s*(?:\[[^\]]*\]\s*)*(?:(?:public|private|protected|internal|static|abstract|sealed|partial|final|readonly|data|open|ref|unsafe|file)\s+)*(?:class|record(?:\s+(?:class|struct))?|object)\s+([A-Za-z_]\w*)"), SymKind::Class, 1),
                (re(r"^\s*(?:(?:public|private|protected|internal|static|readonly|ref|unsafe)\s+)*struct\s+([A-Za-z_]\w*)"), SymKind::Struct, 1),
                (re(r"^\s*(?:(?:public|private|protected|internal|static|sealed|fun)\s+)*(?:interface|@interface)\s+([A-Za-z_]\w*)"), SymKind::Interface, 1),
                (re(r"^\s*(?:(?:public|private|protected|internal|static)\s+)*enum(?:\s+class)?\s+([A-Za-z_]\w*)"), SymKind::Enum, 1),
                (re(r"^\s*(?:(?:public|private|protected|internal|file)\s+)*namespace\s+([A-Za-z_][\w.]*)"), SymKind::Module, 1),
                (re(r"^\s*(?:(?:public|private|protected|internal|override|open|suspend|inline|operator|abstract)\s+)*fun\s+(?:<[^>]*>\s*)?(?:[\w.]+\.)?([A-Za-z_]\w*)\s*\("), SymKind::Function, 1),
                (re(r"^\s*(?:\[[^\]]*\]\s*)*(?:(?:public|private|protected|internal|static|abstract|virtual|override|async|final|synchronized|sealed|extern|new|native|default|unsafe|partial)\s+)+(?:[\w<>\[\],.?]+(?:<[^()]*>)?\s+)?([A-Za-z_]\w*)\s*(?:<[^()]*>)?\s*\("), SymKind::Method, 1),
            ],
        },
    }))
}

const SYM_SKIP: [&str; 14] = ["if", "for", "while", "switch", "catch", "return", "function", "else", "new", "using", "lock", "foreach", "do", "constructor"];

/// The symbols of a file, from one regular expression per line and kind (no parser): good
/// enough for an outline and "go to symbol". Markdown gives its headings.
fn symbols(text: &str, lang: Lang) -> Vec<Sym> {
    let mut out = vec![];
    if lang == Lang::Markdown {
        let mut fence: Option<&str> = None;
        for (i, l) in text.lines().enumerate() {
            let t = l.trim_start();
            if let Some(f) = fence {
                if t.starts_with(f) {
                    fence = None;
                }
                continue;
            }
            if t.starts_with("```") || t.starts_with("~~~") {
                fence = Some(&t[..3]);
                continue;
            }
            if l.len() - t.len() > 3 {
                continue;
            }
            let level = t.bytes().take_while(|b| *b == b'#').count();
            if (1..=6).contains(&level) && t[level..].starts_with([' ', '\t']) {
                let name = t[level..].trim().trim_end_matches('#').trim_end().to_string();
                if !name.is_empty() {
                    out.push(Sym { name, kind: SymKind::Heading, line: i + 1, depth: level - 1 });
                }
            }
        }
        return out;
    }
    let Some(rules) = sym_rules(lang) else { return out };
    let mut in_block = false;
    for (i, l) in text.lines().enumerate() {
        let t = l.trim_start();
        // Comments: a line comment, or a /* */ block (by lines).
        if in_block {
            if t.contains("*/") {
                in_block = false;
            }
            continue;
        }
        if t.starts_with("/*") {
            in_block = !t.contains("*/");
            continue;
        }
        if t.is_empty() || t.starts_with("//") || t.starts_with('*') || (lang == Lang::Python && t.starts_with('#')) || t.starts_with("#[") || t.starts_with('@') && lang != Lang::Java {
            continue;
        }
        if l.len() > 400 {
            continue;
        }
        let indent: usize = l.chars().take_while(|c| c.is_whitespace()).map(|c| if c == '\t' { 4 } else { 1 }).sum();
        for (re, kind, g) in &rules.rules {
            let Some(c) = re.captures(l) else { continue };
            let mut kind = *kind;
            let name = match (lang, kind) {
                (Lang::Go, SymKind::Method) => format!("{}.{}", &c[1], &c[2]),
                _ => c.get(*g).map(|m| m.as_str().trim().to_string()).unwrap_or_default(),
            };
            // Only the rules for methods can mistake a keyword for a name: `fn new` and `def do` are names.
            if name.is_empty() || (kind == SymKind::Method && SYM_SKIP.contains(&name.as_str())) {
                continue;
            }
            // C#/Java: a call or an assignment is not a declaration.
            if kind == SymKind::Method && matches!(lang, Lang::CSharp | Lang::Java | Lang::Kotlin) {
                let head = &l[..l.find('(').unwrap_or(l.len())];
                if head.contains('=') || head.contains('.') || t.starts_with("return ") || t.starts_with("throw ") {
                    continue;
                }
            }
            if kind == SymKind::Method && matches!(lang, Lang::JavaScript | Lang::TypeScript) && t.starts_with("} ") {
                continue;
            }
            // Nested functions are methods (Rust impl/trait items, Python methods).
            if kind == SymKind::Function && indent > 0 && matches!(lang, Lang::Rust | Lang::Python) {
                kind = SymKind::Method;
            }
            out.push(Sym { name, kind, line: i + 1, depth: (indent / 4).min(8) });
            break;
        }
    }
    out
}

// ------------------------------------------------------------------ side-by-side diff

/// One row of a side-by-side diff: line indexes (0-based) in the old and the new text.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct DRow {
    old: Option<usize>,
    new: Option<usize>,
}

impl DRow {
    /// b' ' same, b'-' removed, b'+' added, b'~' changed.
    fn kind(&self, a: &[&str], b: &[&str]) -> u8 {
        match (self.old, self.new) {
            (Some(x), Some(y)) if a.get(x) == b.get(y) => b' ',
            (Some(_), Some(_)) => b'~',
            (Some(_), None) => b'-',
            _ => b'+',
        }
    }
}

/// Edit script between two line lists (Myers, O((N+M)·D)); `None` past `limit` edits.
fn myers(a: &[&str], b: &[&str], limit: usize) -> Option<Vec<(Option<usize>, Option<usize>)>> {
    let (n, m) = (a.len() as isize, b.len() as isize);
    let max = (n + m) as usize;
    let off = max as isize + 1;
    let mut v = vec![0isize; 2 * max + 3];
    let mut trace: Vec<Vec<isize>> = vec![];
    let mut done = false;
    for d in 0..=(max as isize) {
        if d as usize > limit {
            return None;
        }
        trace.push(v[(off - d - 1).max(0) as usize..=(off + d + 1) as usize].to_vec());
        let mut k = -d;
        while k <= d {
            let mut x = if k == -d || (k != d && v[(off + k - 1) as usize] < v[(off + k + 1) as usize]) { v[(off + k + 1) as usize] } else { v[(off + k - 1) as usize] + 1 };
            let mut y = x - k;
            while x < n && y < m && a[x as usize] == b[y as usize] {
                x += 1;
                y += 1;
            }
            v[(off + k) as usize] = x;
            if x >= n && y >= m {
                done = true;
                break;
            }
            k += 2;
        }
        if done {
            break;
        }
    }
    // Walk back through the saved rows.
    let mut ops = vec![];
    let (mut x, mut y) = (n, m);
    for d in (0..trace.len() as isize).rev() {
        let row = &trace[d as usize];
        // row[i] = v[off - d - 1 + i]
        let at = |k: isize| row[(k + d + 1) as usize];
        let k = x - y;
        if d == 0 {
            while x > 0 && y > 0 {
                ops.push((Some((x - 1) as usize), Some((y - 1) as usize)));
                x -= 1;
                y -= 1;
            }
            break;
        }
        let pk = if k == -d || (k != d && at(k - 1) < at(k + 1)) { k + 1 } else { k - 1 };
        let px = at(pk);
        let py = px - pk;
        while x > px && y > py {
            ops.push((Some((x - 1) as usize), Some((y - 1) as usize)));
            x -= 1;
            y -= 1;
        }
        if x == px {
            ops.push((None, Some((y - 1) as usize)));
        } else {
            ops.push((Some((x - 1) as usize), None));
        }
        x = px;
        y = py;
    }
    ops.reverse();
    Some(ops)
}

/// Rows for a side-by-side view of `old` → `new`: removed lines next to the added lines that
/// took their place.
/// The lines git diff gives for one file, without its header. Only what stands before the first
/// hunk is header: a removed line "-- note" reads "--- note" there and must stay.
fn diff_body(out: &str) -> Vec<(u8, String)> {
    let head = |l: &str| ["diff --git", "index ", "--- ", "+++ ", "new file mode"].iter().any(|h| l.starts_with(h));
    let mut hunks = false;
    out.lines()
        .filter(|l| {
            hunks |= l.starts_with("@@");
            hunks || !head(l)
        })
        .map(|l| (l.bytes().next().unwrap_or(b' '), l.to_string()))
        .collect()
}

/// Line numbers (old, new; 0: none) of the lines of a unified diff, from its "@@ -a,b +c,d @@".
fn diff_numbers(lines: &[(u8, String)]) -> Vec<(usize, usize)> {
    let start = |l: &str, sign: char| l.split(' ').find_map(|w| w.strip_prefix(sign)).and_then(|w| w.split(',').next()?.parse::<usize>().ok());
    // Not in a hunk yet.
    let mut at: Option<(usize, usize)> = None;
    lines
        .iter()
        .map(|(k, l)| {
            if *k == b'@' {
                at = start(l, '-').zip(start(l, '+'));
                return (0, 0);
            }
            let Some((o, n)) = at.as_mut() else { return (0, 0) };
            let (old, new) = (matches!(k, b' ' | b'-'), matches!(k, b' ' | b'+'));
            let r = (if old { *o } else { 0 }, if new { *n } else { 0 });
            *o += old as usize;
            *n += new as usize;
            r
        })
        .collect()
}

/// One line of the inline view: b' ' same, b'-' removed, b'+' added; its line on each side.
type InlineRow = (u8, Option<usize>, Option<usize>);

/// The rows for one column (a narrow pane): the removed lines of each change, then its added
/// ones; and where each change starts, in the order of `change_starts`.
fn inline_rows(rows: &[DRow], a: &[&str], b: &[&str]) -> (Vec<InlineRow>, Vec<usize>) {
    let mut out: Vec<InlineRow> = Vec::with_capacity(rows.len());
    let mut starts = vec![];
    let mut i = 0;
    while i < rows.len() {
        if rows[i].kind(a, b) == b' ' {
            out.push((b' ', rows[i].old, rows[i].new));
            i += 1;
            continue;
        }
        let end = i + rows[i..].iter().take_while(|r| r.kind(a, b) != b' ').count();
        starts.push(out.len());
        out.extend(rows[i..end].iter().filter(|r| r.old.is_some()).map(|r| (b'-', r.old, None)));
        out.extend(rows[i..end].iter().filter(|r| r.new.is_some()).map(|r| (b'+', None, r.new)));
        i = end;
    }
    (out, starts)
}

fn side_by_side(a: &[&str], b: &[&str]) -> Vec<DRow> {
    let pre = a.iter().zip(b).take_while(|(x, y)| x == y).count();
    let suf = a[pre..].iter().rev().zip(b[pre..].iter().rev()).take_while(|(x, y)| x == y).count();
    let (am, bm) = (&a[pre..a.len() - suf], &b[pre..b.len() - suf]);
    let ops = myers(am, bm, 4000).unwrap_or_else(|| am.iter().enumerate().map(|(i, _)| (Some(i), None)).chain(bm.iter().enumerate().map(|(j, _)| (None, Some(j)))).collect());
    let mut rows: Vec<DRow> = (0..pre).map(|i| DRow { old: Some(i), new: Some(i) }).collect();
    let (mut dels, mut adds): (Vec<usize>, Vec<usize>) = (vec![], vec![]);
    let flush = |rows: &mut Vec<DRow>, dels: &mut Vec<usize>, adds: &mut Vec<usize>| {
        for k in 0..dels.len().max(adds.len()) {
            rows.push(DRow { old: dels.get(k).copied(), new: adds.get(k).copied() });
        }
        dels.clear();
        adds.clear();
    };
    for op in ops {
        match op {
            (Some(x), Some(y)) => {
                flush(&mut rows, &mut dels, &mut adds);
                rows.push(DRow { old: Some(x + pre), new: Some(y + pre) });
            }
            (Some(x), None) => dels.push(x + pre),
            (None, Some(y)) => adds.push(y + pre),
            _ => {}
        }
    }
    flush(&mut rows, &mut dels, &mut adds);
    for k in 0..suf {
        rows.push(DRow { old: Some(a.len() - suf + k), new: Some(b.len() - suf + k) });
    }
    rows
}

/// First rows of each block of changes (for next / previous change).
fn change_starts(rows: &[DRow], a: &[&str], b: &[&str]) -> Vec<usize> {
    let mut out = vec![];
    let mut prev_same = true;
    for (i, r) in rows.iter().enumerate() {
        let same = r.kind(a, b) == b' ';
        if !same && prev_same {
            out.push(i);
        }
        prev_same = same;
    }
    out
}

// ------------------------------------------------------------------ replace in files (plan)

struct PlanLine {
    line: usize,
    before: String,
    after: String,
    /// The line goes on after the excerpt: matches there are replaced too, unseen.
    more: bool,
}

/// The search gives this many characters of a line.
const EXCERPT: usize = 300;

struct PlanFile {
    path: PathBuf,
    lines: Vec<PlanLine>,
    count: usize,
    /// The search stopped inside this file, so not every match is listed: left alone.
    cut: bool,
    /// Open with unsaved changes: left alone.
    dirty: bool,
}

/// The same pattern the backend's /fs/search and /fs/replace build.
fn search_regex(q: &str, regex: bool, case: bool, word: bool) -> Result<regex::Regex, String> {
    let mut pat = if regex { q.to_string() } else { regex::escape(q) };
    if word {
        // Grouped, like the backend: "a|b" is two whole words.
        pat = format!(r"\b(?:{pat})\b");
    }
    regex::RegexBuilder::new(&pat).case_insensitive(!case).build().map_err(|e| e.to_string())
}

/// The editor find bar's pattern. Whole word wraps the pattern in a group, so `a|b` is
/// `\b(?:a|b)\b` and not `\ba|b\b`.
fn find_regex(q: &str, regex: bool, case: bool, word: bool) -> Result<regex::Regex, String> {
    let pat = if regex { q.to_string() } else { regex::escape(q) };
    let pat = if word { format!(r"\b(?:{pat})\b") } else { pat };
    regex::RegexBuilder::new(&pat).case_insensitive(!case).multi_line(true).build().map_err(|e| e.to_string())
}

/// The find bar's regex replacement as a template for `Captures::expand`, as VS Code reads it:
/// `\n`, `\t` and `\\` are a line break, a tab and a backslash; `$1` is group 1 even when a
/// letter follows (`$1px`, which the regex crate would read as a group named "1px"); `$&` is the
/// whole match; `$$` a dollar sign; `${name}` and `$name` as usual.
fn rep_template(rep: &str) -> String {
    let mut out = String::with_capacity(rep.len() + 8);
    let mut it = rep.chars().peekable();
    while let Some(c) = it.next() {
        match c {
            '\\' => match it.peek() {
                Some('n') => {
                    it.next();
                    out.push('\n');
                }
                Some('t') => {
                    it.next();
                    out.push('\t');
                }
                Some('\\') => {
                    it.next();
                    out.push('\\');
                }
                _ => out.push('\\'),
            },
            '$' => match it.peek() {
                Some(d) if d.is_ascii_digit() => {
                    let mut n = String::new();
                    while let Some(d) = it.peek().filter(|d| d.is_ascii_digit()) {
                        n.push(*d);
                        it.next();
                    }
                    out.push_str(&format!("${{{n}}}"));
                }
                Some('&') => {
                    it.next();
                    out.push_str("${0}");
                }
                Some('$') => {
                    it.next();
                    out.push_str("$$");
                }
                _ => out.push('$'),
            },
            _ => out.push(c),
        }
    }
    out
}

/// Preserve case (VS Code's rules): the replacement in capitals when the match is all capitals,
/// in lower case when it is all lower case, else with its first letter in the case of the
/// match's first letter. A match without letters leaves it as it is.
fn preserve_case(matched: &str, rep: &str) -> String {
    if !matched.chars().any(char::is_alphabetic) || rep.is_empty() {
        return rep.to_string();
    }
    if matched.to_uppercase() == matched {
        return rep.to_uppercase();
    }
    if matched.to_lowercase() == matched {
        return rep.to_lowercase();
    }
    let first = matched.chars().next().unwrap_or(' ');
    let mut cs = rep.chars();
    let head = cs.next().unwrap_or(' ');
    let rest = cs.as_str();
    if first.is_uppercase() {
        format!("{}{rest}", head.to_uppercase())
    } else if first.is_lowercase() {
        format!("{}{rest}", head.to_lowercase())
    } else {
        rep.to_string()
    }
}

/// The text one match is replaced with. `tpl`: `rep_template` of the replacement in regex
/// mode, the replacement itself otherwise.
fn replacement_for(caps: &regex::Captures, tpl: &str, regex: bool, keep_case: bool) -> String {
    let mut s = String::new();
    if regex {
        caps.expand(tpl, &mut s);
    } else {
        s.push_str(tpl);
    }
    if keep_case {
        preserve_case(&caps[0], &s)
    } else {
        s
    }
}

/// The find bar's matches as char ranges: not empty, inside the byte range `scope` (the whole
/// text when None), at most `max`. Matched on the whole text, so anchors and word boundaries see
/// what is around the scope.
fn find_matches(text: &str, re: &regex::Regex, scope: Option<(usize, usize)>, max: usize) -> Vec<(usize, usize)> {
    let (bs, be) = scope.unwrap_or((0, text.len()));
    let mut v = vec![];
    // Byte ranges to char ranges in one walk.
    let (mut bi, mut ci) = (0usize, 0usize);
    for m in re.find_iter(text) {
        if m.start() >= be && m.start() > bs {
            break;
        }
        if m.start() == m.end() || m.start() < bs || m.end() > be {
            continue;
        }
        ci += text[bi..m.start()].chars().count();
        let a = ci;
        ci += text[m.start()..m.end()].chars().count();
        bi = m.end();
        v.push((a, ci));
        if v.len() >= max {
            break;
        }
    }
    v
}

/// A preview link the browser (or mail app) opens: http, https or mailto, in any case.
fn is_web_link(url: &str) -> bool {
    let u = url.trim_start().to_ascii_lowercase();
    u.starts_with("http://") || u.starts_with("https://") || u.starts_with("mailto:")
}

/// The file a relative preview link points at, next to the previewed file. None for anything
/// that is not a plain relative path: a scheme or drive (`file://`, `C:`), or a path from the
/// root or a server (`/x`, `\\server\x`, `//server/x`), which Windows would reach over the
/// network with the user's login.
fn local_link(base: &Path, url: &str) -> Option<PathBuf> {
    let rel = url.split(['#', '?']).next().unwrap_or("").trim().replace('/', "\\");
    if rel.is_empty() || rel.starts_with('\\') || rel.contains(':') {
        return None;
    }
    Some(base.join(rel))
}

/// The find-in-selection char range `(a, b)` after an edit took the text from `old_n` to `new_n`
/// chars, with the caret at `caret` afterwards: an insertion ended at the caret, a deletion
/// started there. Text added before the scope moves it, text added inside it (or at either
/// end) stretches it, text removed shrinks it; always inside the new text.
fn shift_scope((a, b): (usize, usize), old_n: usize, new_n: usize, caret: usize) -> (usize, usize) {
    let (a, b) = if new_n >= old_n {
        let d = new_n - old_n;
        let at = caret.saturating_sub(d);
        if at < a {
            (a + d, b + d)
        } else if at <= b {
            (a, b + d)
        } else {
            (a, b)
        }
    } else {
        let d = old_n - new_n;
        let f = |x: usize| if x <= caret { x } else if x >= caret + d { x - d } else { caret };
        (f(a), f(b))
    };
    let b = b.min(new_n);
    (a.min(b), b)
}

/// The one changed span between two texts, in bytes on char boundaries: (start, end in
/// `old`, end in `new`). Equal texts give an empty span at the end.
fn edit_span(old: &str, new: &str) -> (usize, usize, usize) {
    let (o, n) = (old.as_bytes(), new.as_bytes());
    let mut p = o.iter().zip(n).take_while(|(x, y)| x == y).count();
    while !old.is_char_boundary(p) {
        p -= 1;
    }
    let room = o.len().min(n.len()) - p;
    let mut s = o.iter().rev().zip(n.iter().rev()).take(room).take_while(|(x, y)| x == y).count();
    while !old.is_char_boundary(o.len() - s) || !new.is_char_boundary(n.len() - s) {
        s -= 1;
    }
    (p, o.len() - s, n.len() - s)
}

/// The find-in-selection char range `(a, b)` of `old` in `new`: text changed before it moves
/// it, text changed inside it or added at either end stretches or shrinks it, text after it
/// leaves it. Works for edits that keep the length too (typing over a selection, a moved line).
fn scope_after_edit((a, b): (usize, usize), old: &str, new: &str) -> (usize, usize) {
    let (s, oe, ne) = edit_span(old, new);
    let sc = old[..s].chars().count();
    let (oc, nc) = (sc + old[s..oe].chars().count(), sc + new[s..ne].chars().count());
    // Text added right at either end joins the scope: `a` keeps its place, `b` moves.
    let a = if a <= sc { a } else if a >= oc { a - oc + nc } else { sc };
    let b = if b >= oc { b - oc + nc } else if b <= sc { b } else { nc };
    let n = new.chars().count();
    let b = b.min(n);
    (a.min(b), b)
}

/// Replace All in the editor: every match `find_matches` would list (no limit), in the byte
/// range `scope`. Returns the new text and how many were replaced.
fn replace_matches(text: &str, re: &regex::Regex, tpl: &str, regex: bool, keep_case: bool, scope: Option<(usize, usize)>) -> (String, usize) {
    let (bs, be) = scope.unwrap_or((0, text.len()));
    let mut out = String::with_capacity(text.len());
    let (mut last, mut n) = (0usize, 0usize);
    for caps in re.captures_iter(text) {
        let Some(m) = caps.get(0) else { continue };
        if m.start() >= be && m.start() > bs {
            break;
        }
        if m.start() == m.end() || m.start() < bs || m.end() > be {
            continue;
        }
        out.push_str(&text[last..m.start()]);
        out.push_str(&replacement_for(&caps, tpl, regex, keep_case));
        last = m.end();
        n += 1;
    }
    out.push_str(&text[last..]);
    (out, n)
}

/// Where the place before char `c` is after `replace_matches` on the whole text.
fn char_after_replace(text: &str, re: &regex::Regex, tpl: &str, regex: bool, keep_case: bool, c: usize) -> usize {
    let b = byte_of(text, c);
    let (out, _) = replace_matches(text, re, tpl, regex, keep_case, Some((0, b)));
    out.chars().count() - text[b..].chars().count()
}

/// Replace (one) in the editor: the match starting at byte `at`, matched in the whole text so
/// anchors and word boundaries hold. Returns its end byte and what it becomes; None when no
/// match (or an empty one) starts there.
fn replace_one_at(text: &str, re: &regex::Regex, at: usize, tpl: &str, regex: bool, keep_case: bool) -> Option<(usize, String)> {
    let caps = re.captures_at(text, at)?;
    let m = caps.get(0)?;
    (m.start() == at && m.end() > at).then(|| (m.end(), replacement_for(&caps, tpl, regex, keep_case)))
}

/// Char ranges of `needle` in `text`, in order, without overlaps; `whole`: only where it is not
/// part of a longer word. At most `max`.
fn find_all(text: &str, needle: &str, whole: bool, max: usize) -> Vec<(usize, usize)> {
    if needle.is_empty() {
        return vec![];
    }
    let n = needle.chars().count();
    let ok = |s: usize, e: usize| !whole || (!text[..s].chars().next_back().is_some_and(is_word) && !text[e..].chars().next().is_some_and(is_word));
    let mut v = vec![];
    let (mut last_b, mut last_c) = (0usize, 0usize);
    for (s, _) in text.match_indices(needle) {
        if !ok(s, s + needle.len()) {
            continue;
        }
        last_c += text[last_b..s].chars().count();
        last_b = s;
        v.push((last_c, last_c + n));
        if v.len() >= max {
            break;
        }
    }
    v
}

/// What Ctrl+D and Ctrl+Shift+L look for from the selection `(a, b)` (chars, a <= b): its text,
/// and whether only whole words count (the selection is exactly one word, as the editor
/// highlights its other places). An empty selection takes the word at the caret. None: nothing.
fn occurrence_needle(text: &str, a: usize, b: usize) -> Option<((usize, usize), String, bool)> {
    let (a, b) = if a == b { word_at(text, a) } else { (a, b) };
    if a >= b {
        return None;
    }
    let (ba, bb) = (byte_of(text, a), byte_of(text, b));
    let needle = text[ba..bb].to_string();
    let whole = needle.chars().all(is_word) && !text[..ba].chars().next_back().is_some_and(is_word) && !text[bb..].chars().next().is_some_and(is_word);
    Some(((a, b), needle, whole))
}

/// Ctrl+D: the next place of `needle` after char `from` that no cursor has yet (`taken`, as
/// sorted or unsorted (start, end) ranges), wrapping around to the top.
fn next_occurrence(text: &str, needle: &str, whole: bool, from: usize, taken: &[(usize, usize)]) -> Option<(usize, usize)> {
    let all = find_all(text, needle, whole, 200_000);
    let free = |r: &&(usize, usize)| !taken.contains(r);
    all.iter().filter(free).find(|r| r.0 >= from).or_else(|| all.iter().find(free)).copied()
}

/// Cursors (anchor, head, primary) sorted by where they start, clamped to the text's `n` chars,
/// with overlapping ones merged, and a caret at either end of a selection merged into it (a
/// merged cursor is primary if any part was). Typing would otherwise edit the same text twice.
fn merge_cursors(mut curs: Vec<(usize, usize, bool)>, n: usize) -> Vec<(usize, usize, bool)> {
    for c in curs.iter_mut() {
        c.0 = c.0.min(n);
        c.1 = c.1.min(n);
    }
    curs.sort_by_key(|c| (c.0.min(c.1), c.0.max(c.1)));
    let mut out: Vec<(usize, usize, bool)> = Vec::with_capacity(curs.len());
    for c in curs {
        let (s, e) = (c.0.min(c.1), c.0.max(c.1));
        if let Some(last) = out.last_mut() {
            let (ls, le) = (last.0.min(last.1), last.0.max(last.1));
            // Overlapping, or a caret where the other one starts or ends.
            if s < le || (s == le && (s == e || ls == le)) {
                let (ns, ne) = (ls, le.max(e));
                let fwd = last.1 >= last.0;
                *last = if fwd { (ns, ne, last.2 || c.2) } else { (ne, ns, last.2 || c.2) };
                continue;
            }
        }
        out.push(c);
    }
    out
}

/// What "replace all" will do to each matched line, for the preview. Literal replacement unless
/// `regex` (then `$1` group references work), like the backend.
#[allow(clippy::too_many_arguments)]
fn plan_replace(files: &[(PathBuf, Vec<(usize, String)>)], dirty: &[PathBuf], cut: Option<&Path>, q: &str, rep: &str, regex: bool, case: bool, word: bool) -> Result<Vec<PlanFile>, String> {
    if q.is_empty() {
        return Err("empty search".into());
    }
    let re = search_regex(q, regex, case, word)?;
    let mut out = vec![];
    for (path, hits) in files {
        let mut lines = vec![];
        let mut count = 0;
        for (line, text) in hits {
            let n = re.find_iter(text).count();
            let more = text.chars().count() >= EXCERPT;
            if n == 0 && !more {
                continue;
            }
            // The match lies behind the excerpt: listed all the same, it is replaced too.
            count += n.max(1);
            let after = if n == 0 {
                crate::i18n::t("(chỗ khớp nằm sau phần đầu dòng hiện ở đây)").to_string()
            } else if regex {
                re.replace_all(text, rep).into_owned()
            } else {
                re.replace_all(text, regex::NoExpand(rep)).into_owned()
            };
            lines.push(PlanLine { line: *line, before: text.clone(), after, more });
        }
        if count > 0 {
            out.push(PlanFile { path: path.clone(), lines, count, cut: cut == Some(path.as_path()), dirty: dirty.iter().any(|d| same_path(d, path)) });
        }
    }
    Ok(out)
}

impl PlanFile {
    fn skipped(&self) -> bool {
        self.dirty || self.cut
    }
}

/// The files to send to /fs/replace: ticked, not dirty and listed to their end.
fn replace_targets(plan: &[PlanFile], on: &[bool]) -> Vec<String> {
    plan.iter().zip(on.iter().chain(std::iter::repeat(&true))).filter(|(f, on)| **on && !f.skipped()).map(|(f, _)| f.path.to_string_lossy().into_owned()).collect()
}

#[cfg(test)]
mod trim_save_tests {
    use super::*;

    #[test]
    fn markdown_and_patches_keep_trailing_spaces() {
        assert!(trims_on_save(Lang::Rust, Path::new("a.rs")));
        assert!(trims_on_save(Lang::Plain, Path::new("notes.txt")));
        assert!(!trims_on_save(Lang::Markdown, Path::new("README.md")));
        assert!(!trims_on_save(Lang::Diff, Path::new("fix.diff")));
        assert!(!trims_on_save(Lang::Plain, Path::new("fix.patch")));
        assert!(!trims_on_save(Lang::Plain, Path::new("FIX.PATCH")));
        assert!(!trims_on_save(Lang::Diff, Path::new("changes")));
    }

    #[test]
    fn neighbor_tab_after_close() {
        assert_eq!(neighbor(&[1, 2, 3], 2), Some(3));
        assert_eq!(neighbor(&[1, 2, 3], 3), Some(2));
        assert_eq!(neighbor(&[1], 1), None);
        assert_eq!(neighbor(&[4, 5], 9), Some(4));
    }
}

#[cfg(test)]
mod pass14_side_tests {
    use super::*;

    #[test]
    fn names_sort_by_the_value_of_their_digits() {
        let mut v = ["page10.md", "Page2.md", "a.rs", "B.rs", "page02.md", "page.md", "ảnh1.png", "v1.10", "v1.9"];
        v.sort_by_cached_key(|n| name_key(n));
        assert_eq!(v, ["a.rs", "B.rs", "page.md", "Page2.md", "page02.md", "page10.md", "v1.9", "v1.10", "ảnh1.png"]);
    }

    #[test]
    fn file_filter_parts() {
        let f = |q: &str| file_filter(q, "src\\Net\\mod.rs");
        for yes in ["", " , ", "*.rs", "*.ts, *.rs", "net/", "src\\net", "src/*", "MOD", "m?d.rs", "!test", "!", "*.rs, !*.ts"] {
            assert!(f(yes), "{yes}");
        }
        for no in ["*.ts", "!*.rs", "*.rs, !net", "src/*.ts", "m?.rs", "mod.rsx"] {
            assert!(!f(no), "{no}");
        }
    }

    #[test]
    fn status_with_renames_in_either_column() {
        let top = Path::new("repo");
        let list = |out: &str| parse_status(out, top).into_iter().map(|i| (i.x, i.y, i.rel)).collect::<Vec<_>>();
        // A rename in the work tree: the old path has a character over its third byte.
        assert_eq!(list(" R b.txt\0aế.txt\0?? new.rs\0"), [(' ', 'R', "b.txt".to_string()), ('?', '?', "new.rs".to_string())]);
        assert_eq!(list("R  dir/b.txt\0a.txt\0 M ghi chú.md\0"), [('R', ' ', "dir/b.txt".to_string()), (' ', 'M', "ghi chú.md".to_string())]);
        assert_eq!(list(" C b\0a\0D  c\0"), [(' ', 'C', "b".to_string()), ('D', ' ', "c".to_string())]);
        // Nothing readable: no entry, no panic.
        assert_eq!(list("aế.txt\0ế\0 M \0R\0"), []);
        assert_eq!(list(""), []);
        assert!(discard_kind(' ', 'R').is_none() && discard_kind('A', 'R').is_none());
    }

    #[test]
    fn every_match_of_a_line_is_marked() {
        let re = search_regex("giỏ", false, false, false).unwrap();
        assert_eq!(line_marks(Some(&re), "để giỏ = Giỏ::new()", 4, 3), [(3, 6), (9, 12)]);
        // Nothing found in the part sent, or no pattern: what the search said.
        assert_eq!(line_marks(Some(&re), "abc", 401, 3), [(400, 403)]);
        assert_eq!(line_marks(None, "abc", 1, 2), [(0, 2)]);
        let words = search_regex("a|b", true, true, true).unwrap();
        assert_eq!(line_marks(Some(&words), "ab a cb b", 4, 1), [(3, 4), (8, 9)]);
    }

    #[test]
    fn changed_part_of_a_line() {
        assert_eq!(changed_part("  sum(a)", "  sum(a, b)"), Some(((7, 7), (7, 10))));
        assert_eq!(changed_part("đổi x thành y", "đổi xx thành y"), Some(((5, 5), (5, 6))));
        // Only the indentation is shared.
        assert_eq!(changed_part("    foo", "    bar"), None);
        assert_eq!(changed_part("", "a"), None);
    }

    #[test]
    fn outline_has_functions_named_like_keywords() {
        let names = |t: &str, l: Lang| symbols(t, l).into_iter().map(|s| s.name).collect::<Vec<_>>();
        assert_eq!(names("impl A {\n    pub fn new() -> Self {\n", Lang::Rust), ["A", "new"]);
        assert_eq!(names("class A {\n    if (x) {\n    go() {\n", Lang::JavaScript), ["A", "go"]);
    }

    #[test]
    fn rename_selects_the_name_without_its_extension() {
        assert_eq!(stem_len("báo cáo.tar.gz", false), 11);
        assert_eq!(stem_len(".env", false), 4);
        assert_eq!(stem_len("Makefile", false), 8);
        assert_eq!(stem_len("v1.2", true), 4);
    }
}

#[cfg(test)]
mod outline_tests {
    use super::*;

    fn names(text: &str, lang: Lang) -> Vec<(String, SymKind)> {
        symbols(text, lang).into_iter().map(|s| (s.name, s.kind)).collect()
    }

    #[test]
    fn rust_symbols() {
        let src = "use x;\n// fn not_me() {}\npub struct Foo<T> {\n    a: u8,\n}\nimpl<T: Clone> Display for Foo<T> {\n    pub(crate) async fn bar(&self) {}\n}\nconst fn c() {}\npub const MAX: usize = 3;\nenum E { A }\ntrait Tr {}\nmod m;\nmacro_rules! mac { () => {} }\ntype R = u8;\n#[cfg(test)]\nfn main() { let s = \"fn fake\"; }\n";
        let got = names(src, Lang::Rust);
        assert_eq!(
            got,
            vec![
                ("Foo".into(), SymKind::Struct),
                ("Display for Foo<T>".into(), SymKind::Impl),
                ("bar".into(), SymKind::Method),
                ("c".into(), SymKind::Function),
                ("MAX".into(), SymKind::Const),
                ("E".into(), SymKind::Enum),
                ("Tr".into(), SymKind::Interface),
                ("m".into(), SymKind::Module),
                ("mac".into(), SymKind::Macro),
                ("R".into(), SymKind::Type),
                ("main".into(), SymKind::Function),
            ]
        );
        let s = symbols(src, Lang::Rust);
        assert_eq!(s[0].line, 3);
        assert_eq!(s[2].depth, 1);
    }

    #[test]
    fn js_ts_symbols() {
        let src = "export default async function load(a) {\n}\nexport class Store extends Base {\n  constructor(x) {\n  }\n  async fetchAll(id: string): Promise<void> {\n    if (x) {\n    }\n  }\n}\nconst add = (a, b) => a + b;\nexport const h = async x => x;\nlet n = 5;\ninterface Props { a: string }\nexport type Id = string;\nenum Color { Red }\n";
        assert_eq!(
            names(src, Lang::TypeScript),
            vec![
                ("load".into(), SymKind::Function),
                ("Store".into(), SymKind::Class),
                ("fetchAll".into(), SymKind::Method),
                ("add".into(), SymKind::Function),
                ("h".into(), SymKind::Function),
                ("Props".into(), SymKind::Interface),
                ("Id".into(), SymKind::Type),
                ("Color".into(), SymKind::Enum),
            ]
        );
    }

    #[test]
    fn python_symbols() {
        let src = "import os\n# def commented(): pass\nclass A(B):\n    def m(self):\n        pass\n    async def n(self):\n        pass\ndef top():\n    pass\n";
        let s = symbols(src, Lang::Python);
        assert_eq!(s.iter().map(|x| (x.name.as_str(), x.kind, x.depth)).collect::<Vec<_>>(), vec![("A", SymKind::Class, 0), ("m", SymKind::Method, 1), ("n", SymKind::Method, 1), ("top", SymKind::Function, 0)]);
    }

    #[test]
    fn go_symbols() {
        let src = "package main\ntype Server struct {\n}\ntype Handler interface {\n}\ntype ID int\nfunc (s *Server) Start(port int) error {\n}\nfunc main() {\n}\n";
        assert_eq!(
            names(src, Lang::Go),
            vec![("Server".into(), SymKind::Struct), ("Handler".into(), SymKind::Interface), ("ID".into(), SymKind::Type), ("Server.Start".into(), SymKind::Method), ("main".into(), SymKind::Function)]
        );
    }

    #[test]
    fn csharp_and_java_symbols() {
        let cs = "namespace App.Core\n{\n    public sealed class Repo : IRepo\n    {\n        [HttpGet]\n        public async Task<List<int>> GetAll(int id)\n        {\n            var x = Foo(1);\n            return Bar(x);\n        }\n        public Repo(string s) { }\n        private readonly int _x = Make();\n    }\n    public interface IRepo { }\n    internal enum Kind { A }\n    public record Point(int X, int Y);\n}\n";
        assert_eq!(
            names(cs, Lang::CSharp),
            vec![
                ("App.Core".into(), SymKind::Module),
                ("Repo".into(), SymKind::Class),
                ("GetAll".into(), SymKind::Method),
                ("Repo".into(), SymKind::Method),
                ("IRepo".into(), SymKind::Interface),
                ("Kind".into(), SymKind::Enum),
                ("Point".into(), SymKind::Class),
            ]
        );
        let java = "public class Main {\n    @Override\n    public static void main(String[] args) {\n        System.out.println(\"x\");\n    }\n    private List<String> names() { return null; }\n}\n";
        assert_eq!(names(java, Lang::Java), vec![("Main".into(), SymKind::Class), ("main".into(), SymKind::Method), ("names".into(), SymKind::Method)]);
    }

    #[test]
    fn markdown_headings() {
        let md = "# Title\ntext\n## Part one ##\n```\n# not a heading\n```\n#nospace\n    # code\n### Deep\n";
        let s = symbols(md, Lang::Markdown);
        assert_eq!(s.iter().map(|x| (x.name.as_str(), x.line, x.depth)).collect::<Vec<_>>(), vec![("Title", 1, 0), ("Part one", 3, 1), ("Deep", 9, 2)]);
    }

    #[test]
    fn plain_text_has_none() {
        assert!(symbols("fn x() {}", Lang::Plain).is_empty());
    }
}

#[cfg(test)]
mod diff_tests {
    use super::*;

    fn kinds(a: &str, b: &str) -> String {
        let (a, b): (Vec<&str>, Vec<&str>) = (a.lines().collect(), b.lines().collect());
        side_by_side(&a, &b).iter().map(|r| r.kind(&a, &b) as char).collect()
    }

    #[test]
    fn same_text() {
        assert_eq!(kinds("a\nb\nc", "a\nb\nc"), "   ");
    }

    #[test]
    fn added_removed_changed() {
        assert_eq!(kinds("a\nb\nc", "a\nx\nb\nc"), " +  ");
        assert_eq!(kinds("a\nb\nc", "a\nc"), " - ");
        assert_eq!(kinds("a\nb\nc", "a\nB\nc"), " ~ ");
        assert_eq!(kinds("", "a\nb"), "++");
        assert_eq!(kinds("a\nb", ""), "--");
        // Two removed, one added in their place: one changed row and one removed row.
        assert_eq!(kinds("a\nb\nc\nd", "a\nX\nd"), " ~- ");
    }

    #[test]
    fn rows_cover_both_sides_in_order() {
        let a: Vec<&str> = "1\n2\n3\n4\n5\n6\n7\n8".lines().collect();
        let b: Vec<&str> = "0\n1\n3\n4\nfour\n6\n8\n9".lines().collect();
        let rows = side_by_side(&a, &b);
        let olds: Vec<usize> = rows.iter().filter_map(|r| r.old).collect();
        let news: Vec<usize> = rows.iter().filter_map(|r| r.new).collect();
        assert_eq!(olds, (0..a.len()).collect::<Vec<_>>());
        assert_eq!(news, (0..b.len()).collect::<Vec<_>>());
        for r in &rows {
            if r.kind(&a, &b) == b' ' {
                assert_eq!(a[r.old.unwrap()], b[r.new.unwrap()]);
            }
        }
        // +0, -2, 5→four, -7, +9.
        assert_eq!(change_starts(&rows, &a, &b).len(), 5);
    }

    #[test]
    fn myers_gives_up_past_the_limit() {
        let a: Vec<String> = (0..50).map(|i| format!("a{i}")).collect();
        let b: Vec<String> = (0..50).map(|i| format!("b{i}")).collect();
        let (a, b): (Vec<&str>, Vec<&str>) = (a.iter().map(String::as_str).collect(), b.iter().map(String::as_str).collect());
        assert!(myers(&a, &b, 10).is_none());
        let rows = side_by_side(&a, &b);
        assert_eq!(rows.len(), 50);
        assert!(rows.iter().all(|r| r.kind(&a, &b) == b'~'));
    }
}

#[cfg(test)]
mod replace_plan_tests {
    use super::*;

    fn files() -> Vec<(PathBuf, Vec<(usize, String)>)> {
        vec![
            (PathBuf::from("C:/p/a.rs"), vec![(1, "let foo = Foo::new(); foo.run();".into()), (7, "nothing here".into())]),
            (PathBuf::from("C:/p/b.rs"), vec![(3, "fn foo_bar() {}".into())]),
        ]
    }

    #[test]
    fn literal_case_insensitive() {
        let plan = plan_replace(&files(), &[], None, "foo", "x$1", false, false, false).unwrap();
        assert_eq!(plan.len(), 2);
        assert_eq!(plan[0].count, 3);
        assert_eq!(plan[0].lines.len(), 1);
        assert_eq!(plan[0].lines[0].after, "let x$1 = x$1::new(); x$1.run();");
        assert_eq!(plan[1].lines[0].after, "fn x$1_bar() {}");
    }

    #[test]
    fn case_and_whole_word() {
        let plan = plan_replace(&files(), &[], None, "foo", "y", false, true, true).unwrap();
        assert_eq!(plan.len(), 1);
        assert_eq!(plan[0].count, 2);
        assert_eq!(plan[0].lines[0].after, "let y = Foo::new(); y.run();");
    }

    #[test]
    fn regex_groups() {
        let plan = plan_replace(&files(), &[], None, r"(\w+)::new", "$1::default", true, true, false).unwrap();
        assert_eq!(plan.len(), 1);
        assert_eq!(plan[0].lines[0].after, "let foo = Foo::default(); foo.run();");
        assert!(plan_replace(&files(), &[], None, "(", "", true, true, false).is_err());
        assert!(plan_replace(&files(), &[], None, "", "", false, false, false).is_err());
    }

    #[test]
    fn targets_skip_unticked_and_dirty() {
        let dirty = vec![PathBuf::from("C:/p/b.rs")];
        let plan = plan_replace(&files(), &dirty, None, "foo", "z", false, false, false).unwrap();
        assert!(plan[1].dirty && !plan[0].dirty);
        assert_eq!(replace_targets(&plan, &[true, true]), vec!["C:/p/a.rs".to_string()]);
        assert!(replace_targets(&plan, &[false, true]).is_empty());
        assert_eq!(replace_targets(&plan, &[]), vec!["C:/p/a.rs".to_string()]);
    }
}

#[cfg(test)]
mod multi_tests {
    use super::*;

    fn frame(ctx: &egui::Context, id: egui::Id, d: &mut Doc, events: Vec<egui::Event>) {
        let raw = egui::RawInput { events, ..Default::default() };
        ctx.run_ui(raw, |ui| { multi_keys(ui.ctx(), id, d); }).textures_delta.clear();
    }

    #[test]
    fn types_at_every_cursor() {
        let ctx = egui::Context::default();
        let id = egui::Id::NULL.with("t");
        let mut d = Doc::new(1, None, "t".into());
        d.text = "let a = 1;\nlet a = 2;\nlet a = 3;\n".into();
        set_sel(&ctx, id, 4, 5);
        d.extra = vec![(15, 16), (26, 27)];
        frame(&ctx, id, &mut d, vec![egui::Event::Text("bb".into())]);
        assert_eq!(d.text, "let bb = 1;\nlet bb = 2;\nlet bb = 3;\n");
        frame(&ctx, id, &mut d, vec![egui::Event::Key { key: Key::Backspace, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::NONE }]);
        assert_eq!(d.text, "let b = 1;\nlet b = 2;\nlet b = 3;\n");
        assert_eq!(d.extra.len(), 2);
    }

    #[test]
    fn ctrl_d_adds_next_match() {
        let ctx = egui::Context::default();
        let id = egui::Id::NULL.with("t");
        let mut d = Doc::new(1, None, "t".into());
        d.text = "foo bar foo baz foo".into();
        set_sel(&ctx, id, 0, 3);
        let ev = egui::Event::Key { key: Key::D, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::COMMAND };
        frame(&ctx, id, &mut d, vec![ev]);
        assert_eq!(d.extra, vec![(0, 3)]);
        assert_eq!(d.reveal.map(|r| (r.0, r.1)), Some((8, 11)));
    }
}

#[cfg(test)]
mod line_tests {
    use super::*;

    fn s(t: &str) -> String {
        t.to_string()
    }

    fn key(key: Key, modifiers: Modifiers) -> egui::Event {
        egui::Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers }
    }

    /// One frame of the editor's key handlers, in the order editor_ui calls them.
    fn frame(ctx: &egui::Context, id: egui::Id, d: &mut Doc, events: Vec<egui::Event>) {
        let raw = egui::RawInput { events, ..Default::default() };
        ctx.run_ui(raw, |ui| {
            line_keys(ui.ctx(), id, d);
            multi_keys(ui.ctx(), id, d);
            pair_keys(ui.ctx(), id, d);
            editor_keys(ui.ctx(), id, d);
        })
        // A toast may lay out text, filling the font atlas: no renderer takes it here.
        .textures_delta
        .clear();
    }

    fn doc(text: &str) -> Doc {
        let mut d = Doc::new(1, None, "t".into());
        d.text = text.into();
        d
    }

    #[test]
    fn spans_and_selected_lines() {
        assert_eq!(line_spans(""), vec![(0, 0, 0)]);
        assert_eq!(line_spans("a\r\nb\n"), vec![(0, 1, 3), (3, 4, 5), (5, 5, 5)]);
        let t = "a\nb\nc";
        assert_eq!(sel_lines(t, (2, 2)), (1, 1));
        assert_eq!(sel_lines(t, (5, 0)), (0, 2));
        // Ends at the start of "b": only "a".
        assert_eq!(sel_lines(t, (0, 2)), (0, 0));
    }

    #[test]
    fn move_one_line() {
        let t = "one\ntwo\nthree";
        assert_eq!(move_lines(t, (5, 5), true), Some((s("two\none\nthree"), (1, 1))));
        assert_eq!(move_lines(t, (5, 5), false), Some((s("one\nthree\ntwo"), (11, 11))));
        // The last line has no line ending: it gets one when it goes up, the new last line has none.
        assert_eq!(move_lines(t, (13, 13), true), Some((s("one\nthree\ntwo"), (9, 9))));
    }

    #[test]
    fn move_stops_at_the_ends() {
        let t = "one\ntwo\nthree";
        assert_eq!(move_lines(t, (0, 0), true), None);
        assert_eq!(move_lines(t, (13, 13), false), None);
        assert_eq!(move_lines(t, (0, 13), true), None);
        assert_eq!(move_lines(t, (0, 13), false), None);
        assert_eq!(move_lines("", (0, 0), true), None);
        assert_eq!(move_lines("", (0, 0), false), None);
    }

    #[test]
    fn move_a_selection_keeps_its_direction() {
        // Anchor in "two", head in "one": both lines go down, the selection stays head-first.
        assert_eq!(move_lines("one\ntwo\nthree", (6, 1), false), Some((s("three\none\ntwo"), (12, 7))));
        // A selection that ends at the start of a line does not take that line.
        assert_eq!(move_lines("a\nb\nc", (0, 2), false), Some((s("b\na\nc"), (2, 4))));
        // Moved to the end of the text, it ends at the end of its line.
        assert_eq!(move_lines("a\nb", (0, 2), false), Some((s("b\na"), (2, 3))));
        // A trailing line ending is an empty last line.
        assert_eq!(move_lines("a\nb\n", (2, 2), false), Some((s("a\n\nb"), (3, 3))));
    }

    #[test]
    fn move_vietnamese_and_emoji_by_chars() {
        let t = "một\nhai dòng\nba";
        let c = "một\nhai d".chars().count();
        let up = "hai d".chars().count();
        assert_eq!(move_lines(t, (c, c), true), Some((s("hai dòng\nmột\nba"), (up, up))));
        // And back: the same text and caret.
        assert_eq!(move_lines("hai dòng\nmột\nba", (up, up), false), Some((s(t), (c, c))));
        assert_eq!(move_lines("😀 a\nbé", (1, 1), false), Some((s("bé\n😀 a"), (4, 4))));
    }

    #[test]
    fn crlf_text() {
        let t = "a\r\nb\r\nc";
        assert_eq!(move_lines(t, (7, 7), true), Some((s("a\r\nc\r\nb"), (4, 4))));
        assert_eq!(move_lines(t, (0, 0), false), Some((s("b\r\na\r\nc"), (3, 3))));
        assert_eq!(copy_lines(t, (7, 7), false), (s("a\r\nb\r\nc\r\nc"), (10, 10)));
        assert_eq!(copy_lines(t, (3, 3), true), (s("a\r\nb\r\nb\r\nc"), (3, 3)));
        assert_eq!(delete_lines(t, (3, 3)), Some((s("a\r\nc"), (3, 3))));
        assert_eq!(delete_lines(t, (7, 7)), Some((s("a\r\nb"), (4, 4))));
        assert_eq!(insert_line("  a\r\nb", (1, 1), false), (s("  a\r\n  \r\nb"), (7, 7)));
        assert_eq!(insert_line("  a\r\nb", (1, 1), true), (s("  \r\n  a\r\nb"), (2, 2)));
        // The last line has no line ending of its own: the new one is the file's.
        assert_eq!(insert_line(t, (7, 7), false), (s("a\r\nb\r\nc\r\n"), (9, 9)));
        assert_eq!(indent_lines("a\r\nb", (0, 4), "    ", false), Some((s("    a\r\n    b"), (0, 12))));
        assert_eq!(join_lines(t, (0, 0)), Some((s("a b\r\nc"), (1, 1))));
    }

    #[test]
    fn copy_lines_up_and_down() {
        assert_eq!(copy_lines("one\ntwo", (1, 1), true), (s("one\none\ntwo"), (1, 1)));
        assert_eq!(copy_lines("one\ntwo", (1, 1), false), (s("one\none\ntwo"), (5, 5)));
        // A block: the selection goes to the lower copy.
        assert_eq!(copy_lines("a\nb\nc", (0, 3), false), (s("a\nb\na\nb\nc"), (4, 7)));
        // The last line without a line ending, and an empty text.
        assert_eq!(copy_lines("a", (1, 1), false), (s("a\na"), (3, 3)));
        assert_eq!(copy_lines("", (0, 0), false), (s("\n"), (1, 1)));
        let t = "chào\nbạn";
        let n = t.chars().count();
        assert_eq!(copy_lines(t, (n, n), false), (s("chào\nbạn\nbạn"), (n + 4, n + 4)));
    }

    #[test]
    fn delete_lines_keeps_the_column() {
        let t = "one\ntwo\nthree";
        assert_eq!(delete_lines(t, (5, 5)), Some((s("one\nthree"), (5, 5))));
        assert_eq!(delete_lines(t, (1, 6)), Some((s("three"), (2, 2))));
        // The last line: the line ending before it goes, the caret lands on the new last line.
        assert_eq!(delete_lines(t, (13, 13)), Some((s("one\ntwo"), (7, 7))));
        assert_eq!(delete_lines("a\n", (2, 2)), Some((s("a"), (0, 0))));
        assert_eq!(delete_lines("abc", (1, 1)), Some((s(""), (0, 0))));
        assert_eq!(delete_lines("", (0, 0)), None);
        assert_eq!(delete_lines("một\nhai", (1, 1)), Some((s("hai"), (1, 1))));
    }

    #[test]
    fn insert_line_keeps_the_indent() {
        assert_eq!(insert_line("    foo\nbar", (5, 5), false), (s("    foo\n    \nbar"), (12, 12)));
        assert_eq!(insert_line("    foo\nbar", (5, 5), true), (s("    \n    foo\nbar"), (4, 4)));
        assert_eq!(insert_line("\tfoo", (2, 2), false), (s("\tfoo\n\t"), (6, 6)));
        assert_eq!(insert_line("x", (1, 1), false), (s("x\n"), (2, 2)));
        assert_eq!(insert_line("x", (1, 1), true), (s("\nx"), (0, 0)));
        assert_eq!(insert_line("", (0, 0), false), (s("\n"), (1, 1)));
        // The head's line counts, not the anchor's.
        assert_eq!(insert_line("a\nb", (0, 3), false), (s("a\nb\n"), (4, 4)));
    }

    #[test]
    fn indent_and_outdent() {
        // Empty lines inside a block stay empty; a selection from column 0 takes the new indent in.
        assert_eq!(indent_lines("a\n\nb", (0, 4), "  ", false), Some((s("  a\n\n  b"), (0, 8))));
        assert_eq!(indent_lines("a\nb", (0, 3), "\t", false), Some((s("\ta\n\tb"), (0, 5))));
        // One line: the caret goes with its text, and an empty line is indented.
        assert_eq!(indent_lines("foo", (1, 1), "    ", false), Some((s("    foo"), (5, 5))));
        assert_eq!(indent_lines("", (0, 0), "    ", false), Some((s("    "), (4, 4))));
        // Outdent: one unit of spaces at most, or one tab.
        assert_eq!(indent_lines("    a\n  b\n\tc\nd", (0, 14), "    ", true), Some((s("a\nb\nc\nd"), (0, 7))));
        assert_eq!(indent_lines("      a", (7, 7), "\t", true), Some((s("  a"), (3, 3))));
        assert_eq!(indent_lines("    foo", (6, 6), "    ", true), Some((s("foo"), (2, 2))));
        assert_eq!(indent_lines("    foo", (2, 2), "    ", true), Some((s("foo"), (0, 0))));
        assert_eq!(indent_lines("a\nb", (0, 3), "    ", true), None);
        // A selection that ends at the start of a line leaves that line alone.
        assert_eq!(indent_lines("a\nb", (0, 2), "  ", false), Some((s("  a\nb"), (0, 4))));
        assert_eq!(indent_lines("một\nhai", (1, 5), "  ", false), Some((s("  một\n  hai"), (3, 9))));
    }

    #[test]
    fn join() {
        assert_eq!(join_lines("foo  \n    bar\nbaz", (1, 1)), Some((s("foo bar\nbaz"), (3, 3))));
        assert_eq!(join_lines("a\nb", (2, 2)), None);
        assert_eq!(join_lines("", (0, 0)), None);
        // An empty next line just goes; an empty first line takes the next one as it is.
        assert_eq!(join_lines("a\n\nb", (0, 0)), Some((s("a\nb"), (1, 1))));
        assert_eq!(join_lines("\n  foo", (0, 0)), Some((s("foo"), (0, 0))));
        // A selection over several lines joins them all.
        assert_eq!(join_lines("a\n b\n  c\nd", (0, 7)), Some((s("a b c\nd"), (3, 3))));
        let n = "xin chào".chars().count();
        assert_eq!(join_lines("xin chào\n  thế giới", (0, 0)), Some((s("xin chào thế giới"), (n, n))));
    }

    #[test]
    fn pairs() {
        assert_eq!(type_pair("", (0, 0), '('), Some((s("()"), (1, 1))));
        assert_eq!(type_pair("foo", (3, 3), '{'), Some((s("foo{}"), (4, 4))));
        assert_eq!(type_pair("f()", (2, 2), '['), Some((s("f([])"), (3, 3))));
        assert_eq!(type_pair("chào", (4, 4), '('), Some((s("chào()"), (5, 5))));
        // Not in front of a word.
        assert_eq!(type_pair("foo", (0, 0), '('), None);
        // Around a selection, which stays selected in its direction.
        assert_eq!(type_pair("say hi", (4, 6), '"'), Some((s("say \"hi\""), (5, 7))));
        assert_eq!(type_pair("say hi", (6, 4), '('), Some((s("say (hi)"), (7, 5))));
        assert_eq!(type_pair("xin chào", (4, 8), '['), Some((s("xin [chào]"), (5, 9))));
        // The closing character in front of the same one steps over it.
        assert_eq!(type_pair("()", (1, 1), ')'), Some((s("()"), (2, 2))));
        assert_eq!(type_pair("\"\"", (1, 1), '"'), Some((s("\"\""), (2, 2))));
        // A closing bracket anywhere else, and other characters, are typed as usual.
        assert_eq!(type_pair("a", (1, 1), ')'), None);
        assert_eq!(type_pair("a", (1, 1), 'x'), None);
        assert_eq!(type_pair("ab", (0, 2), 'x'), None);
    }

    #[test]
    fn quotes_not_inside_a_word() {
        assert_eq!(type_pair("x = ", (4, 4), '"'), Some((s("x = \"\""), (5, 5))));
        assert_eq!(type_pair("f()", (2, 2), '\''), Some((s("f('')"), (3, 3))));
        assert_eq!(type_pair("don", (3, 3), '\''), None);
        assert_eq!(type_pair("bạn", (3, 3), '"'), None);
        assert_eq!(type_pair("x = foo", (4, 4), '"'), None);
        // A third quote in a row, and a quote after a backslash.
        assert_eq!(type_pair("\"\"", (2, 2), '"'), None);
        assert_eq!(type_pair("\"a\\\"", (3, 3), '"'), None);
    }

    #[test]
    fn backspace_in_an_empty_pair() {
        assert_eq!(backspace_pair("f()", (2, 2)), Some((s("f"), (1, 1))));
        assert_eq!(backspace_pair("ạ\"\"", (2, 2)), Some((s("ạ"), (1, 1))));
        assert_eq!(backspace_pair("(a)", (1, 1)), None);
        assert_eq!(backspace_pair("(]", (1, 1)), None);
        assert_eq!(backspace_pair("()", (0, 2)), None);
        assert_eq!(backspace_pair("()", (0, 0)), None);
        assert_eq!(backspace_pair("()", (2, 2)), None);
    }

    #[test]
    fn a_command_is_one_undo_step() {
        let ctx = egui::Context::default();
        let id = egui::Id::NULL.with("t");
        let mut d = doc("one\ntwo");
        set_sel(&ctx, id, 1, 1);
        assert!(line_cmd(&ctx, id, &mut d, Cmd::MoveLineDown, (1, 1)));
        assert_eq!(d.text, "two\none");
        assert_eq!(cursor_of(&ctx, id), Some((5, 5)));
        assert!(d.dirty && d.follow);
        // Undo from the new state gives the state before the command, caret included.
        let one = |c: usize| CCursorRange::one(CCursor::new(c));
        let mut undo = egui::TextEdit::load_state(&ctx, id).unwrap().undoer();
        assert_eq!(undo.undo(&(one(5), d.text.clone())).cloned(), Some((one(1), s("one\ntwo"))));
        // A second command is a second step.
        assert!(line_cmd(&ctx, id, &mut d, Cmd::CopyLineDown, (5, 5)));
        assert_eq!(d.text, "two\none\none");
        let mut undo = egui::TextEdit::load_state(&ctx, id).unwrap().undoer();
        assert_eq!(undo.undo(&(one(9), d.text.clone())).cloned(), Some((one(5), s("two\none"))));
        // Nothing to do: no edit, no undo point.
        assert!(!line_cmd(&ctx, id, &mut d, Cmd::MoveLineDown, (9, 9)));
        assert_eq!(d.text, "two\none\none");
    }

    #[test]
    fn keys_run_the_commands() {
        let ctx = egui::Context::default();
        let id = egui::Id::NULL.with("t");
        let mut d = doc("one\ntwo\nthree");
        set_sel(&ctx, id, 1, 1);
        frame(&ctx, id, &mut d, vec![key(Key::ArrowDown, Modifiers::ALT)]);
        assert_eq!(d.text, "two\none\nthree");
        assert_eq!(cursor_of(&ctx, id), Some((5, 5)));
        // Shift+Alt+Down copies: it is not taken for Alt+Down.
        frame(&ctx, id, &mut d, vec![key(Key::ArrowDown, Modifiers::ALT | Modifiers::SHIFT)]);
        assert_eq!(d.text, "two\none\none\nthree");
        assert_eq!(cursor_of(&ctx, id), Some((9, 9)));
        frame(&ctx, id, &mut d, vec![key(Key::K, Modifiers::COMMAND | Modifiers::SHIFT)]);
        assert_eq!(d.text, "two\none\nthree");
        assert_eq!(cursor_of(&ctx, id), Some((9, 9)));
        // On the last line there is nothing to join; from "one" it takes "three".
        frame(&ctx, id, &mut d, vec![key(Key::J, Modifiers::COMMAND)]);
        assert_eq!(d.text, "two\none\nthree");
        set_sel(&ctx, id, 5, 5);
        frame(&ctx, id, &mut d, vec![key(Key::J, Modifiers::COMMAND)]);
        assert_eq!(d.text, "two\none three");
        assert_eq!(cursor_of(&ctx, id), Some((7, 7)));
        frame(&ctx, id, &mut d, vec![key(Key::Enter, Modifiers::COMMAND | Modifiers::SHIFT)]);
        assert_eq!(d.text, "two\n\none three");
        assert_eq!(cursor_of(&ctx, id), Some((4, 4)));
        frame(&ctx, id, &mut d, vec![key(Key::CloseBracket, Modifiers::COMMAND)]);
        assert_eq!(d.text, "two\n    \none three");
        frame(&ctx, id, &mut d, vec![key(Key::OpenBracket, Modifiers::COMMAND)]);
        assert_eq!(d.text, "two\n\none three");
        // Ctrl+Alt+Down is the multi-cursor key, and AltGr+8 ("[" on many keyboards) is Ctrl+Alt: not ours.
        frame(&ctx, id, &mut d, vec![key(Key::OpenBracket, Modifiers::COMMAND | Modifiers::ALT), key(Key::ArrowUp, Modifiers::COMMAND | Modifiers::ALT)]);
        assert_eq!(d.text, "two\n\none three");
    }

    #[test]
    fn tab_and_shift_tab_on_a_selection() {
        let ctx = egui::Context::default();
        let id = egui::Id::NULL.with("t");
        let mut d = doc("a\nb");
        d.indent = "  ".into();
        set_sel(&ctx, id, 0, 3);
        frame(&ctx, id, &mut d, vec![key(Key::Tab, Modifiers::NONE)]);
        assert_eq!(d.text, "  a\n  b");
        assert_eq!(cursor_of(&ctx, id), Some((0, 7)));
        frame(&ctx, id, &mut d, vec![key(Key::Tab, Modifiers::SHIFT)]);
        assert_eq!(d.text, "a\nb");
        assert_eq!(cursor_of(&ctx, id), Some((0, 3)));
        // A caret: Tab types an indent, Shift+Tab outdents the line.
        set_sel(&ctx, id, 3, 3);
        frame(&ctx, id, &mut d, vec![key(Key::Tab, Modifiers::NONE)]);
        assert_eq!(d.text, "a\nb ");
        set_sel(&ctx, id, 2, 2);
        frame(&ctx, id, &mut d, vec![key(Key::Tab, Modifiers::NONE)]);
        assert_eq!(d.text, "a\n  b ");
        frame(&ctx, id, &mut d, vec![key(Key::Tab, Modifiers::SHIFT)]);
        assert_eq!(d.text, "a\nb ");
        assert_eq!(cursor_of(&ctx, id), Some((2, 2)));
    }

    #[test]
    fn typed_pairs_only_at_the_head_of_the_events() {
        let ctx = egui::Context::default();
        let id = egui::Id::NULL.with("t");
        let mut d = doc("");
        set_sel(&ctx, id, 0, 0);
        // The key press comes with the character it types.
        frame(&ctx, id, &mut d, vec![key(Key::Num9, Modifiers::SHIFT), egui::Event::Text("(".into())]);
        assert_eq!(d.text, "()");
        assert_eq!(cursor_of(&ctx, id), Some((1, 1)));
        frame(&ctx, id, &mut d, vec![egui::Event::Text(")".into())]);
        assert_eq!(d.text, "()");
        assert_eq!(cursor_of(&ctx, id), Some((2, 2)));
        set_sel(&ctx, id, 1, 1);
        frame(&ctx, id, &mut d, vec![key(Key::Backspace, Modifiers::NONE)]);
        assert_eq!(d.text, "");
        // After an edit that is not ours (an input method: Backspace, then the text) the
        // character is left to the TextEdit, in order.
        d.text = "ab".into();
        set_sel(&ctx, id, 2, 2);
        frame(&ctx, id, &mut d, vec![key(Key::Backspace, Modifiers::NONE), egui::Event::Text("(".into())]);
        assert_eq!(d.text, "ab");
        // "'" is left alone in Rust (lifetimes).
        d.text = String::new();
        d.lang = Lang::Rust;
        set_sel(&ctx, id, 0, 0);
        frame(&ctx, id, &mut d, vec![egui::Event::Text("'".into())]);
        assert_eq!(d.text, "");
    }
}

#[cfg(test)]
mod editor_extra_tests {
    use super::*;

    fn s(t: &str) -> String {
        t.to_string()
    }

    #[test]
    fn brackets_match_both_ways() {
        let t = "f(a[1], {b})";
        // After "(", after ")", and between two closing brackets, where the one before wins.
        assert_eq!(match_bracket(t, 2), Some((1, 11)));
        assert_eq!(match_bracket(t, 12), Some((11, 1)));
        assert_eq!(match_bracket(t, 11), Some((10, 8)));
        assert_eq!(match_bracket(t, 1), Some((1, 11)));
        // The one before the caret wins: "]" at 5 (caret 6) over nothing after.
        assert_eq!(match_bracket(t, 6), Some((5, 3)));
        assert_eq!(match_bracket(t, 9), Some((8, 10)));
        // Nested and with Vietnamese text in between: char indexes, not bytes.
        let v = "{ \"chào\" (x) }";
        assert_eq!(match_bracket(v, 1), Some((0, v.chars().count() - 1)));
        // No bracket, or an unmatched one.
        assert_eq!(match_bracket("abc", 1), None);
        assert_eq!(match_bracket("(abc", 1), None);
        assert_eq!(match_bracket("", 0), None);
        assert_eq!(match_bracket("x)", 2), None);
    }

    #[test]
    fn occurrences_of_a_whole_word() {
        let t = "foo bar foo_x foo\nfoo";
        // "foo" at 0 selected: the other whole words, not "foo_x".
        assert_eq!(occurrences(t, (0, 3), 100), vec![(14, 17), (18, 21)]);
        // Either direction of the selection.
        assert_eq!(occurrences(t, (17, 14), 100), vec![(0, 3), (18, 21)]);
        // Part of a word, several words, or a caret: nothing.
        assert!(occurrences(t, (0, 2), 100).is_empty());
        assert!(occurrences(t, (0, 7), 100).is_empty());
        assert!(occurrences(t, (1, 1), 100).is_empty());
        // Case-sensitive, Vietnamese words, and the cap.
        assert!(occurrences("Foo foo", (0, 3), 100).is_empty());
        let v = "biến x = biến + biến";
        let n = "biến".chars().count();
        assert_eq!(occurrences(v, (0, n), 100), vec![(9, 9 + n), (16, 16 + n)]);
        assert_eq!(occurrences(v, (0, n), 1), vec![(9, 9 + n)]);
    }

    #[test]
    fn trims_trailing_whitespace() {
        assert_eq!(trim_trailing("a  \n\tb\t\n  \nc", (0, 0), None), Some((s("a\n\tb\n\nc"), (0, 0))));
        assert_eq!(trim_trailing("a\nb", (1, 1), None), None);
        // CRLF line endings stay.
        assert_eq!(trim_trailing("a \r\nb ", (0, 0), None), Some((s("a\r\nb"), (0, 0))));
        // A caret in the trimmed part lands at the new end of its line; later ones shift.
        assert_eq!(trim_trailing("ab   \ncd", (4, 7), None), Some((s("ab\ncd"), (2, 4))));
        // The kept line (auto save on the caret's line) keeps its spaces.
        assert_eq!(trim_trailing("a  \nb  ", (7, 7), Some(1)), Some((s("a\nb  "), (5, 5))));
        assert_eq!(trim_trailing("b  ", (3, 3), Some(0)), None);
        assert_eq!(trim_trailing("chào  \nbạn", (9, 9), None), Some((s("chào\nbạn"), (7, 7))));
    }

    #[test]
    fn comments_lines() {
        // One line: in and out again, the caret with its text.
        assert_eq!(comment_lines("    foo", (5, 5), "//"), Some((s("    // foo"), (8, 8))));
        assert_eq!(comment_lines("    // foo", (8, 8), "//"), Some((s("    foo"), (5, 5))));
        assert_eq!(comment_lines("    //foo", (7, 7), "//"), Some((s("    foo"), (5, 5))));
        // A block at its smallest indent; blank lines stay blank.
        assert_eq!(comment_lines("  a\n\n    b", (0, 10), "#"), Some((s("  # a\n\n  #   b"), (0, 14))));
        // Mixed: comments everything; all commented: takes it off.
        assert_eq!(comment_lines("// a\nb", (0, 6), "//"), Some((s("// // a\n// b"), (0, 12))));
        assert_eq!(comment_lines("// a\n// b", (0, 9), "//"), Some((s("a\nb"), (0, 3))));
        // A token with a trailing space ("REM ") works as its trimmed self.
        assert_eq!(comment_lines("echo", (0, 0), "REM "), Some((s("REM echo"), (4, 4))));
        // Nothing to comment.
        assert_eq!(comment_lines("   \n", (0, 0), "//"), None);
        assert_eq!(comment_lines("x", (0, 0), ""), None);
    }

    #[test]
    fn comment_is_one_undo_step() {
        let ctx = egui::Context::default();
        let id = egui::Id::NULL.with("t");
        let mut d = Doc::new(1, None, "t".into());
        d.text = "let a = 1;".into();
        d.lang = Lang::Rust;
        set_sel(&ctx, id, 4, 4);
        assert!(line_cmd(&ctx, id, &mut d, Cmd::Comment, (4, 4)));
        assert_eq!(d.text, "// let a = 1;");
        assert_eq!(cursor_of(&ctx, id), Some((7, 7)));
        let one = |c: usize| CCursorRange::one(CCursor::new(c));
        let mut undo = egui::TextEdit::load_state(&ctx, id).unwrap().undoer();
        assert_eq!(undo.undo(&(one(7), d.text.clone())).cloned(), Some((one(4), s("let a = 1;"))));
        // A language without line comments: nothing happens.
        d.lang = Lang::Plain;
        assert!(!line_cmd(&ctx, id, &mut d, Cmd::Comment, (7, 7)));
    }

    #[test]
    fn ctrl_k_does_not_edit() {
        let ctx = egui::Context::default();
        let id = egui::Id::NULL.with("ed");
        let mut text = s("hello world");
        let k = |m: Modifiers| egui::Event::Key { key: Key::K, physical_key: None, pressed: true, repeat: false, modifiers: m };
        let frame = |events: Vec<egui::Event>, guard: bool, text: &mut String| {
            let raw = egui::RawInput { events, ..Default::default() };
            let mut out = ctx.run_ui(raw, |ui| {
                ui.memory_mut(|m| m.request_focus(id));
                if guard {
                    ctrl_k_guard(ui.ctx(), id);
                }
                egui::TextEdit::multiline(text).id(id).show(ui);
            });
            // The font atlas this drew: there is no renderer to hand it to.
            out.textures_delta.clear();
        };
        frame(vec![], false, &mut text);
        set_sel(&ctx, id, 5, 5);
        frame(vec![], false, &mut text);
        // Unguarded, egui's TextEdit takes Ctrl+K as "delete to the end of the line".
        let mut probe = text.clone();
        frame(vec![k(Modifiers::CTRL)], false, &mut probe);
        assert_eq!(probe, "hello");
        set_sel(&ctx, id, 5, 5);
        frame(vec![k(Modifiers::CTRL)], true, &mut text);
        assert_eq!(text, "hello world");
        // Other keys still reach it.
        frame(vec![egui::Event::Text("!".into())], true, &mut text);
        assert_eq!(text.chars().count(), 12);
    }
}

#[cfg(test)]
mod polish_tests {
    use super::*;

    fn sym(name: &str, line: usize, depth: usize) -> Sym {
        Sym { name: name.into(), kind: SymKind::Function, line, depth }
    }

    #[test]
    fn closed_tabs_newest_last_one_per_path() {
        let mut l = vec![];
        push_closed(&mut l, PathBuf::from("C:/a.rs"), 3, 1);
        push_closed(&mut l, PathBuf::from("C:/b.rs"), 1, 1);
        push_closed(&mut l, PathBuf::from("c:/A.rs"), 9, 2);
        assert_eq!(l.len(), 2);
        assert_eq!(l.last().unwrap().1, 9);
        for i in 0..30 {
            push_closed(&mut l, PathBuf::from(format!("C:/f{i}.rs")), 1, 1);
        }
        assert_eq!(l.len(), 20);
        assert_eq!(l.last().unwrap().0, PathBuf::from("C:/f29.rs"));
    }

    #[test]
    fn reopen_skips_open_and_drops_missing() {
        let mut l = vec![];
        push_closed(&mut l, PathBuf::from("C:/keep.rs"), 1, 1);
        push_closed(&mut l, PathBuf::from("C:/gone.rs"), 1, 1);
        push_closed(&mut l, PathBuf::from("C:/open.rs"), 1, 1);
        let open = vec![PathBuf::from("C:/OPEN.rs")];
        let got = pop_closed(&mut l, &open, |p| !p.ends_with("gone.rs"));
        assert_eq!(got.map(|g| g.0), Some(PathBuf::from("C:/keep.rs")));
        // The open one stays for later, the missing one is gone.
        assert_eq!(l, vec![(PathBuf::from("C:/open.rs"), 1, 1)]);
        assert_eq!(pop_closed(&mut l, &open, |_| true), None);
        assert_eq!(pop_closed(&mut l, &[], |_| true).map(|g| g.0), Some(PathBuf::from("C:/open.rs")));
        assert!(l.is_empty());
    }

    #[test]
    fn breadcrumb_symbol_trail() {
        let syms = vec![sym("A", 1, 0), sym("a1", 2, 1), sym("a2", 5, 1), sym("B", 10, 0), sym("b1", 11, 1)];
        let names = |line| sym_trail(&syms, line).iter().map(|s| s.name.clone()).collect::<Vec<_>>();
        assert!(names(0).is_empty());
        assert_eq!(names(1), ["A"]);
        assert_eq!(names(3), ["A", "a1"]);
        assert_eq!(names(7), ["A", "a2"]);
        assert_eq!(names(10), ["B"]);
        assert_eq!(names(99), ["B", "b1"]);
        // Real symbols: a method inside its impl.
        let src = "struct S;\nimpl S {\n    fn go(&self) {\n        let x = 1;\n    }\n}\n";
        let s = symbols(src, Lang::Rust);
        let t: Vec<String> = sym_trail(&s, 4).iter().map(|s| s.name.clone()).collect();
        assert_eq!(t.last().map(String::as_str), Some("go"));
        assert_eq!(t.len(), 2);
    }

    #[test]
    fn crumbs_drop_folders_first() {
        // dir, dir, file, symbol: 40 each, separators 10, "…" 10.
        let w = [40.0, 40.0, 40.0, 40.0];
        assert_eq!(crumbs_skip(&w, 2, 10.0, 10.0, 1000.0), 0);
        assert_eq!(crumbs_skip(&w, 2, 10.0, 10.0, 190.0), 0);
        // Without the first folder: "…" + sep + 3 crumbs + 2 seps = 20 + 120 + 20 = 160.
        assert_eq!(crumbs_skip(&w, 2, 10.0, 10.0, 180.0), 1);
        assert_eq!(crumbs_skip(&w, 2, 10.0, 10.0, 100.0), 2);
        assert_eq!(crumbs_skip(&[50.0], 0, 10.0, 10.0, 10.0), 0);
    }

    #[test]
    fn close_to_the_right() {
        assert_eq!(ids_right_of(&[1, 2, 3, 4], 2), vec![3, 4]);
        assert!(ids_right_of(&[1, 2], 2).is_empty());
        assert!(ids_right_of(&[1, 2], 9).is_empty());
    }

    #[test]
    fn go_to_bracket_goes_back_and_forth() {
        let t = "f((a), [b])";
        // After the outer "(" (caret 2): to just after its ")".
        assert_eq!(bracket_jump(t, 2), Some(11));
        // And back: just after the "(".
        assert_eq!(bracket_jump(t, 11), Some(2));
        assert_eq!(bracket_jump(t, 3), Some(5));
        assert_eq!(bracket_jump(t, 5), Some(3));
        assert_eq!(bracket_jump("abc", 1), None);
        // Char indexes with Vietnamese text inside.
        let v = "(chào)";
        assert_eq!(bracket_jump(v, 1), Some(6));
        assert_eq!(bracket_jump(v, 6), Some(1));
    }
}

#[cfg(test)]
mod pass3_tests {
    use super::*;

    fn sym(name: &str, line: usize, depth: usize) -> Sym {
        Sym { name: name.into(), kind: SymKind::Function, line, depth }
    }

    fn heads(src: &str, syms: &[Sym], first: usize, md: bool) -> Vec<String> {
        let lines: Vec<&str> = src.split('\n').collect();
        sticky_headers(syms, |l| lines.get(l.wrapping_sub(1)).copied().unwrap_or(""), first, 4, md).iter().map(|s| s.name.clone()).collect()
    }

    #[test]
    fn sticky_headers_follow_the_scopes() {
        let src = "impl A {\n    fn a() {\n        x();\n        y();\n    }\n\n    fn b() {\n        z();\n    }\n}\nfn c() {}\n";
        let syms = vec![sym("A", 1, 0), sym("a", 2, 1), sym("b", 7, 1), sym("c", 11, 0)];
        // At the top nothing is pinned.
        assert!(heads(src, &syms, 1, false).is_empty());
        // Line 3 is under two pinned rows, so line 5 ("    }") decides: still in `a`.
        assert_eq!(heads(src, &syms, 3, false), ["A", "a"]);
        // Line 6 is blank, line 7 is b's header (shown itself): only A.
        assert_eq!(heads(src, &syms, 6, false), ["A"]);
        // Past the impl's closing brace nothing is pinned.
        assert!(heads(src, &syms, 11, false).is_empty());
    }

    #[test]
    fn sticky_markdown_sections() {
        let src = "# Top\ntext\n## Sub\nmore\nmore\nmore\n";
        let syms = vec![sym("Top", 1, 0), sym("Sub", 3, 1)];
        assert_eq!(heads(src, &syms, 2, true), ["Top"]);
        assert_eq!(heads(src, &syms, 4, true), ["Top", "Sub"]);
    }

    #[test]
    fn outline_filter_keeps_order_or_ranks() {
        let syms = vec![sym("parse_header", 1, 0), sym("render", 5, 0), sym("parse", 9, 0)];
        assert_eq!(outline_filter(&syms, ""), [0, 1, 2]);
        let v = outline_filter(&syms, "parse");
        assert_eq!(v.len(), 2);
        assert!(v.contains(&0) && v.contains(&2));
        assert!(outline_filter(&syms, "zzz").is_empty());
    }

    #[test]
    fn final_newline() {
        assert_eq!(with_final_newline("a\nb").as_deref(), Some("a\nb\n"));
        assert_eq!(with_final_newline("a\n"), None);
        assert_eq!(with_final_newline(""), None);
    }

    #[test]
    fn indent_to_tabs_and_back() {
        let src = "fn a() {\n    x();\n        y();\n      z();\n}";
        let (t, _) = convert_indent(src, true, 4, (0, 0)).unwrap();
        assert_eq!(t, "fn a() {\n\tx();\n\t\ty();\n\t  z();\n}");
        let (s, _) = convert_indent(&t, false, 4, (0, 0)).unwrap();
        assert_eq!(s, src);
        assert!(convert_indent(src, false, 4, (0, 0)).is_none());
        // A tab before spaces stops at the next tab stop.
        assert_eq!(convert_indent("\t  x", false, 2, (0, 0)).unwrap().0, "    x");
        // CRLF line ends stay.
        assert_eq!(convert_indent("a\r\n    b\r\n", true, 4, (0, 0)).unwrap().0, "a\r\n\tb\r\n");
    }

    #[test]
    fn indent_keeps_the_caret_on_its_text() {
        let src = "a\n        bc";
        // Caret before "c": line 1, column 9.
        let caret = src.chars().count() - 1;
        let (t, (x, y)) = convert_indent(src, true, 4, (caret, caret)).unwrap();
        assert_eq!(t, "a\n\t\tbc");
        assert_eq!((x, y), (t.chars().count() - 1, t.chars().count() - 1));
        // A caret inside the old indent stays inside the new one.
        let (_, (x, _)) = convert_indent(src, true, 4, (6, 6)).unwrap();
        assert!(x <= 4);
    }

    #[test]
    fn labels_and_cp1252() {
        assert_eq!(indent_label("\t"), "Tab Size: 4");
        assert_eq!(indent_label("  "), "Spaces: 2");
        assert_eq!(encoding_label("utf-16le"), "UTF-16 LE");
        assert_eq!(encoding_label("x-unknown"), "x-unknown");
        for c in ['a', 'é', 'ÿ', '€', '™', 'Ÿ'] {
            assert!(cp1252_has(c), "{c}");
        }
        for c in ['ệ', 'Đ', '中', '😀', '\u{80}'] {
            assert!(!cp1252_has(c), "{c}");
        }
    }

    #[test]
    fn zen_column() {
        assert!((zen_width(3000.0, 14.0) - (14.0 * 0.6 * 120.0 + 100.0)).abs() < 0.01);
        // Narrow windows keep clear of the exit button, but never below 360 px when there is room.
        assert_eq!(zen_width(900.0, 14.0), 820.0);
        assert_eq!(zen_width(300.0, 14.0), 300.0);
    }
}

#[cfg(test)]
mod popout_tests {
    use super::*;

    #[test]
    fn popped_docs_are_in_no_group() {
        // Placed in the left group.
        assert!(in_group(1, false, 0, 0));
        assert!(!in_group(1, false, 1, 0));
        // Not placed yet: the focused group takes it.
        assert!(in_group(0, false, 1, 1));
        assert!(!in_group(0, false, 0, 1));
        // In both groups.
        assert!(in_group(3, false, 0, 1) && in_group(3, false, 1, 0));
        // Popped out: none, whatever its bits say.
        for g in 0..2 {
            assert!(!in_group(0, true, g, g));
            assert!(!in_group(3, true, g, 0));
        }
    }

    #[test]
    fn window_title_shows_unsaved_changes() {
        assert_eq!(pop_title("main.rs", false), "main.rs");
        assert_eq!(pop_title("main.rs", true), "● main.rs");
        assert_eq!(pop_title("ghi chú.md", true), "● ghi chú.md");
    }

    #[test]
    fn find_bar_opens_seeded_from_a_one_line_selection() {
        let mut d = Doc::new(1, None, "a".into());
        d.body = Body::Text;
        d.text = "hello world\nnext".into();
        // (head, anchor) of "world".
        d.last_cursor = Some((11, 6));
        let f = Code::open_find(None, Some(&d), false).unwrap();
        assert_eq!(f.q, "world");
        assert!(!f.replace && f.focus);
        // Open again with Ctrl+H: the same bar, now with replace.
        let f = Code::open_find(Some(f), Some(&d), true).unwrap();
        assert!(f.replace);
        // A selection over two lines does not seed it.
        d.last_cursor = Some((0, 14));
        assert_eq!(Code::open_find(None, Some(&d), false).unwrap().q, "");
        // Not a text document: nothing opens.
        d.body = Body::Image;
        assert!(Code::open_find(None, Some(&d), false).is_none());
    }
}

#[cfg(test)]
mod pass6_tests {
    use super::*;

    #[test]
    fn discard_by_status() {
        assert_eq!(discard_kind('?', '?'), Some(DiscardKind::Recycle));
        assert_eq!(discard_kind(' ', 'M'), Some(DiscardKind::Checkout));
        assert_eq!(discard_kind('M', ' '), Some(DiscardKind::Checkout));
        assert_eq!(discard_kind('M', 'M'), Some(DiscardKind::Checkout));
        assert_eq!(discard_kind(' ', 'D'), Some(DiscardKind::Checkout));
        assert_eq!(discard_kind('D', ' '), Some(DiscardKind::Checkout));
        assert_eq!(discard_kind('A', ' '), Some(DiscardKind::Unadd));
        assert_eq!(discard_kind('A', 'M'), Some(DiscardKind::Unadd));
        // Renames, copies and merge conflicts are left to Git.
        for (x, y) in [('R', ' '), ('C', 'M'), ('U', 'U'), ('A', 'A'), ('D', 'D'), ('A', 'U'), (' ', ' ')] {
            assert_eq!(discard_kind(x, y), None, "{x}{y}");
        }
    }

    #[test]
    fn rename_checks() {
        let dir = std::env::temp_dir().join(format!("devsuite-code-rename-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let a = dir.join("readme.md");
        let b = dir.join("other.txt");
        std::fs::write(&a, "a").unwrap();
        std::fs::write(&b, "b").unwrap();
        assert!(rename_problem(&a, "notes.md").is_none());
        assert!(rename_problem(&a, "  notes.md ").is_none());
        assert!(rename_problem(&a, "").is_some());
        assert!(rename_problem(&a, "..").is_some());
        assert!(rename_problem(&a, "sub/notes.md").is_some());
        assert!(rename_problem(&a, "sub\\notes.md").is_some());
        assert!(rename_problem(&a, "a:b").is_some());
        assert!(rename_problem(&a, "other.txt").is_some());
        // Only the case changes: the same entry, allowed.
        assert!(rename_problem(&a, "README.md").is_none());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn recycle_list_takes_only_full_plain_paths() {
        let list = shell_list(&[PathBuf::from(r"C:\work\a.txt"), PathBuf::from(r"\\server\share\b")]).unwrap();
        let s = String::from_utf16(&list).unwrap();
        assert_eq!(s, "C:\\work\\a.txt\0\\\\server\\share\\b\0\0");
        for bad in [r"a.txt", r"C:\work\*.txt", r"C:\work\..\x", r"C:/work/a", r"\\?\C:\x", r"C:\"] {
            assert!(shell_list(&[PathBuf::from(bad)]).is_err(), "{bad}");
        }
        assert!(shell_list(&[]).is_err());
    }

    #[test]
    fn autosave_needs_changes_and_a_file() {
        assert!(autosave_pending(true, true));
        assert!(!autosave_pending(true, false));
        assert!(!autosave_pending(false, true));
        assert_eq!(autosave_wait(Duration::ZERO), AUTO_SAVE_DELAY);
        assert_eq!(autosave_wait(Duration::from_millis(400)), AUTO_SAVE_DELAY - Duration::from_millis(400));
        assert_eq!(autosave_wait(Duration::from_secs(5)), Duration::from_millis(10));
    }
}

#[cfg(test)]
mod safe_file_tests {
    use super::*;

    fn temp(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("devsuite-code-safe-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn settings_parse() {
        assert!(matches!(parse_settings::<Saved>(b""), Ok(None)));
        assert!(matches!(parse_settings::<Saved>(b" \r\n"), Ok(None)));
        assert!(parse_settings::<Saved>(b"{\"tabs\": [").is_err());
        assert!(parse_settings::<Saved>(&[0x7B, 0xFF, 0x7D]).is_err(), "not UTF-8 is broken, not empty");
        let s: Saved = parse_settings("\u{feff}{\"drafts\":[{\"text\":\"keep me\"}],\"pane\":\"Timeline\",\"auto_save\":\"Later\"}".as_bytes()).unwrap().unwrap();
        assert_eq!(s.drafts.len(), 1);
        assert_eq!(s.drafts[0].text, "keep me");
        assert!(s.drafts[0].path.is_none() && s.drafts[0].name.is_empty());
        assert!(s.pane == Pane::Explorer && s.auto_save == AutoSave::AfterDelay, "unknown names from a newer build fall back");
    }

    #[test]
    fn broken_settings_are_kept_aside() {
        let d = temp("load");
        let f = d.join("native-code.json");
        let l = load_settings::<Saved>(&f);
        assert!(l.error.is_none() && !l.blocked, "a missing file is just empty");
        std::fs::write(&f, "{\"drafts\":[{\"name\":\"Untitled-1\",\"text\":\"only copy").unwrap();
        let l = load_settings::<Saved>(&f);
        assert!(l.error.is_some() && !l.blocked && l.value.drafts.is_empty());
        let baks: Vec<PathBuf> = std::fs::read_dir(&d).unwrap().filter_map(|e| Some(e.ok()?.path())).filter(|p| p.to_string_lossy().contains(".bad-")).collect();
        assert_eq!(baks.len(), 1);
        assert!(std::fs::read_to_string(&baks[0]).unwrap().contains("only copy"));
        // A folder in its place cannot be read: writing is refused.
        let g = d.join("dir.json");
        std::fs::create_dir_all(&g).unwrap();
        let l = load_settings::<Saved>(&g);
        assert!(l.blocked && l.error.is_some());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn encodings_match_the_backend() {
        assert_eq!(encode_text("aé", "utf-8"), "aé".as_bytes());
        assert_eq!(encode_text("a", "utf-8-bom"), [0xEF, 0xBB, 0xBF, b'a']);
        assert_eq!(encode_text("a€", "utf-16le"), [0xFF, 0xFE, b'a', 0, 0xAC, 0x20]);
        assert_eq!(encode_text("a€", "utf-16be"), [0xFE, 0xFF, 0, b'a', 0x20, 0xAC]);
        assert_eq!(encode_text("aé€\u{81}Ÿ", "windows-1252"), [b'a', 0xE9, 0x80, 0x81, 0x9F]);
        assert_eq!(encode_text("ơ", "windows-1252"), b"&#417;");
        assert_eq!(encode_text("x", "anything"), b"x");
    }

    #[test]
    fn saves_whole_files() {
        let d = temp("save");
        let f = d.join("sub").join("a.txt");
        save_file(&f, b"one").unwrap();
        assert_eq!(std::fs::read(&f).unwrap(), b"one");
        save_file(&f, b"two, longer").unwrap();
        assert_eq!(std::fs::read(&f).unwrap(), b"two, longer");
        save_file(&f, b"").unwrap();
        assert_eq!(std::fs::read(&f).unwrap(), b"");
        let left: Vec<_> = std::fs::read_dir(f.parent().unwrap()).unwrap().filter_map(|e| e.ok()).filter(|e| e.file_name().to_string_lossy().contains(".tmp-")).collect();
        assert!(left.is_empty(), "no temp file is left behind");
        assert!(save_file(f.parent().unwrap(), b"x").is_err(), "a folder is not a file");
        let mut perm = std::fs::metadata(&f).unwrap().permissions();
        perm.set_readonly(true);
        std::fs::set_permissions(&f, perm.clone()).unwrap();
        assert!(save_file(&f, b"three").is_err(), "a read-only file stays as it is");
        assert_eq!(std::fs::read(&f).unwrap(), b"");
        #[allow(clippy::permissions_set_readonly_false)]
        perm.set_readonly(false);
        std::fs::set_permissions(&f, perm).unwrap();
        let v = write_text(&f, "a\r\nb", "utf-8-bom").unwrap();
        assert!(v["mtime"].as_u64().is_some());
        assert_eq!(std::fs::read(&f).unwrap(), [0xEF, 0xBB, 0xBF, b'a', b'\r', b'\n', b'b']);
        let _ = std::fs::remove_dir_all(&d);
    }
}

#[cfg(test)]
mod pass8_tests {
    use super::*;

    fn re(q: &str, regex: bool, case: bool, word: bool) -> regex::Regex {
        find_regex(q, regex, case, word).unwrap()
    }

    #[test]
    fn whole_word_wraps_an_alternation() {
        let r = re("a|b", true, true, true);
        // `\ba|b\b` would match the "a" of "ab" and the "b" of "cab".
        assert_eq!(find_matches("ab a cab b", &r, None, 100), vec![(3, 4), (9, 10)]);
    }

    #[test]
    fn replacement_templates() {
        assert_eq!(rep_template(r"$1px"), "${1}px");
        assert_eq!(rep_template(r"$12"), "${12}");
        assert_eq!(rep_template(r"[$&]"), "[${0}]");
        assert_eq!(rep_template(r"a\nb\tc\\n"), "a\nb\tc\\n");
        assert_eq!(rep_template(r"$$ ${name} $x \d"), r"$$ ${name} $x \d");
        assert_eq!(rep_template("$"), "$");
        let r = re(r"(\d+)(\w*)", true, true, false);
        let (out, n) = replace_matches("w: 10em;", &r, &rep_template(r"$1px$&"), true, false, None);
        assert_eq!((out.as_str(), n), ("w: 10px10em;", 1));
    }

    #[test]
    fn keeps_the_case() {
        assert_eq!(preserve_case("foo", "Bar"), "bar");
        assert_eq!(preserve_case("FOO", "bar"), "BAR");
        assert_eq!(preserve_case("Foo", "bar"), "Bar");
        assert_eq!(preserve_case("fOO", "Bar"), "bar");
        assert_eq!(preserve_case("123", "bar"), "bar");
        assert_eq!(preserve_case("Đường", "phố"), "Phố");
        let r = re("foo", false, false, false);
        let (out, n) = replace_matches("foo Foo FOO", &r, "bar", false, true, None);
        assert_eq!((out.as_str(), n), ("bar Bar BAR", 3));
    }

    #[test]
    fn replace_all_skips_empty_matches_and_counts() {
        // `x*` also matches the empty string everywhere; only the shown matches are replaced.
        let r = re("x*", true, true, false);
        let (out, n) = replace_matches("axxb x", &r, "-", true, false, None);
        assert_eq!((out.as_str(), n), ("a-b -", 2));
        // Literal mode keeps `$` as it is.
        let r = re("a", false, true, false);
        assert_eq!(replace_matches("a b a", &r, "$1", false, false, None).0, "$1 b $1");
    }

    #[test]
    fn replace_one_sees_the_context() {
        // `\Bx` matches the "x" inside "ax"; matched on that piece alone it would not.
        let text = "ax x";
        let r = re(r"\Bx", true, true, false);
        let m = find_matches(text, &r, None, 10);
        assert_eq!(m, vec![(1, 2)]);
        assert_eq!(replace_one_at(text, &r, 1, "y", true, false), Some((2, "y".to_string())));
        // No match starts there.
        assert_eq!(replace_one_at(text, &r, 3, "y", true, false), None);
        // Groups work for one replacement too.
        let r = re(r"(\w)(\w)", true, true, false);
        assert_eq!(replace_one_at("ab cd", &r, 3, "$2$1", true, false), Some((5, "dc".to_string())));
    }

    #[test]
    fn find_in_a_scope() {
        let text = "ab\nab\nab\n";
        let r = re("ab", false, true, false);
        // Bytes 3..6 hold the second line.
        assert_eq!(find_matches(text, &r, Some((3, 6)), 10), vec![(3, 5)]);
        // A match crossing the scope's end does not count.
        assert_eq!(find_matches(text, &r, Some((3, 4)), 10), vec![]);
        let (out, n) = replace_matches(text, &r, "X", false, false, Some((3, 9)));
        assert_eq!((out.as_str(), n), ("ab\nX\nX\n", 2));
        // Unicode: char ranges.
        let text = "đá đá";
        let r = re("đá", false, true, false);
        assert_eq!(find_matches(text, &r, None, 10), vec![(0, 2), (3, 5)]);
        assert_eq!(find_matches(text, &r, None, 1), vec![(0, 2)]);
    }

    #[test]
    fn occurrences_for_ctrl_d() {
        let text = "foo foobar foo";
        // Empty selection: the word at the caret, whole words only.
        let (range, needle, whole) = occurrence_needle(text, 1, 1).unwrap();
        assert_eq!((range, needle.as_str(), whole), ((0, 3), "foo", true));
        assert_eq!(find_all(text, "foo", true, 10), vec![(0, 3), (11, 14)]);
        assert_eq!(find_all(text, "foo", false, 10), vec![(0, 3), (4, 7), (11, 14)]);
        // A part of a word matches anywhere.
        let (_, needle, whole) = occurrence_needle(text, 4, 6).unwrap();
        assert_eq!((needle.as_str(), whole), ("fo", false));
        // Next after the last cursor, skipping taken ones, wrapping to the top.
        assert_eq!(next_occurrence(text, "foo", true, 3, &[(0, 3)]), Some((11, 14)));
        assert_eq!(next_occurrence(text, "foo", true, 14, &[(11, 14)]), Some((0, 3)));
        assert_eq!(next_occurrence(text, "foo", true, 14, &[(11, 14), (0, 3)]), None);
        assert!(occurrence_needle("  ", 1, 1).is_none());
        assert!(find_all("abc", "", false, 10).is_empty());
    }

    #[test]
    fn overlapping_cursors_merge() {
        // Two overlapping selections and a caret inside one of them.
        let m = merge_cursors(vec![(4, 8, false), (0, 5, true), (6, 6, false)], 20);
        assert_eq!(m, vec![(0, 8, true)]);
        // A caret at the end of a selection joins it; separate ones stay.
        assert_eq!(merge_cursors(vec![(0, 3, false), (3, 3, true), (5, 5, false)], 20), vec![(0, 3, true), (5, 5, false)]);
        // Selections that only touch stay two cursors; same carets become one.
        assert_eq!(merge_cursors(vec![(3, 6, false), (0, 3, false)], 20), vec![(0, 3, false), (3, 6, false)]);
        assert_eq!(merge_cursors(vec![(2, 2, false), (2, 2, true)], 20), vec![(2, 2, true)]);
        // Stale cursors past the end are clamped.
        assert_eq!(merge_cursors(vec![(30, 40, false), (1, 1, true)], 5), vec![(1, 1, true), (5, 5, false)]);
        // A backwards selection keeps its direction.
        assert_eq!(merge_cursors(vec![(5, 2, true)], 9), vec![(5, 2, true)]);
    }

    #[test]
    fn find_bar_keeps_a_multi_line_selection_for_find_in_selection() {
        let mut d = Doc::new(1, None, "a".into());
        d.body = Body::Text;
        d.text = "one\ntwo\nthree".into();
        // (head, anchor) over two lines.
        d.last_cursor = Some((7, 0));
        let f = Code::open_find(None, Some(&d), false).unwrap();
        assert_eq!((f.q.as_str(), f.seed, f.scope), ("", Some((0, 7)), None));
        assert_eq!(f.scope_doc, Some(1));
        // Reopened from a one-line match: the scope seed stays.
        d.last_cursor = Some((3, 0));
        let f = Code::open_find(Some(f), Some(&d), false).unwrap();
        assert_eq!((f.q.as_str(), f.seed), ("one", Some((0, 7))));
    }

    #[test]
    fn multi_cursor_typing_over_overlapping_selections() {
        let ctx = egui::Context::default();
        let id = egui::Id::NULL.with("t");
        let mut d = Doc::new(1, None, "t".into());
        d.text = "abcdef".into();
        // Primary 0..4, extra 2..6: one merged selection, replaced once.
        set_sel(&ctx, id, 0, 4);
        d.extra = vec![(2, 6)];
        ctx.run_ui(egui::RawInput { events: vec![egui::Event::Text("X".into())], ..Default::default() }, |ui| { multi_keys(ui.ctx(), id, &mut d); }).textures_delta.clear();
        assert_eq!(d.text, "X");
        assert!(d.extra.is_empty());
    }

    #[test]
    fn ctrl_shift_l_selects_every_whole_word() {
        let ctx = egui::Context::default();
        let id = egui::Id::NULL.with("t");
        let mut d = Doc::new(1, None, "t".into());
        d.text = "foo foobar foo
foo".into();
        // Caret inside the second "foo" (no selection).
        set_sel(&ctx, id, 12, 12);
        let ev = egui::Event::Key { key: Key::L, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::COMMAND | Modifiers::SHIFT };
        ctx.run_ui(egui::RawInput { events: vec![ev], ..Default::default() }, |ui| { multi_keys(ui.ctx(), id, &mut d); }).textures_delta.clear();
        assert_eq!(cursor_of(&ctx, id), Some((11, 14)));
        assert_eq!(d.extra, vec![(0, 3), (15, 18)]);
    }
}

#[cfg(test)]
mod pass9_tests {
    use super::*;

    #[test]
    fn fuzzy_with_letters_that_lower_case_to_two() {
        // "İ" lower-cases to "i̇": the scorer must not index past the name.
        assert!(fuzzy("a", "İa").is_some());
        assert!(fuzzy("ia", "İa").is_some());
        assert!(fuzzy("x", "İİİ").is_none());
        assert!(fuzzy("app", "src/App.tsx").is_some());
    }

    #[test]
    fn new_names_stay_in_the_folder() {
        let dir = std::env::temp_dir().join(format!("devsuite-code-p9-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(create_problem(&dir, "src/app.js"), None);
        assert_eq!(create_problem(&dir, "a\\b\\c.txt"), None);
        for bad in ["", "  ", "../x", "a/../../x", "a//b", "/x", "\\\\server\\x", "src/", ".", "C:\\x", "a:b", "a*b", "a?b", "a|b"] {
            assert!(create_problem(&dir, bad).is_some(), "{bad:?}");
        }
        std::fs::write(dir.join("taken.txt"), b"").unwrap();
        assert!(create_problem(&dir, "taken.txt").is_some());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn goto_line_and_column() {
        assert_eq!(parse_goto("12"), Some((12, 0)));
        assert_eq!(parse_goto(" 12:5 "), Some((12, 5)));
        assert_eq!(parse_goto("12,5"), Some((12, 5)));
        assert_eq!(parse_goto("12 5"), Some((12, 5)));
        assert_eq!(parse_goto("12:"), Some((12, 0)));
        assert_eq!(parse_goto("12:0"), Some((12, 1)));
        assert_eq!(parse_goto("0"), None);
        assert_eq!(parse_goto(""), None);
        assert_eq!(parse_goto("x"), None);
        assert_eq!(parse_goto("3:y"), None);
        assert_eq!(parse_goto("99999999999999999999999"), None);
        // Column past the end of the line lands at its end.
        assert_eq!(char_at_line("ab\ncd", 2, 9), 5);
    }

    #[test]
    fn sorts_the_selected_lines() {
        let t = "x\nc\nA\nb\ny";
        // Lines 2..4 selected (anchor at "c", head inside "b").
        let (out, sel) = sort_lines(t, (2, 7), false).unwrap();
        assert_eq!(out, "x\nA\nb\nc\ny");
        assert_eq!(sel, (2, 7));
        let (out, _) = sort_lines(t, (2, 7), true).unwrap();
        assert_eq!(out, "x\nc\nb\nA\ny");
        // Already sorted: nothing to do.
        assert!(sort_lines("a\nb\nc", (0, 5), false).is_none());
    }

    #[test]
    fn sorts_the_whole_file_and_keeps_line_endings() {
        // A caret on one line sorts every line; the final line break stays last.
        let (out, sel) = sort_lines("b\r\na\r\nc\r\n", (1, 1), false).unwrap();
        assert_eq!(out, "a\r\nb\r\nc\r\n");
        assert_eq!(sel, (1, 1));
        // Vietnamese and emoji by chars.
        let (out, _) = sort_lines("ồ\nă\n😀", (0, 0), false).unwrap();
        assert_eq!(out, "ă\nồ\n😀");
    }

    #[test]
    fn deletes_repeated_lines() {
        let (out, sel) = unique_lines("a\nb\na\nc\nb", (0, 0)).unwrap();
        assert_eq!(out, "a\nb\nc");
        assert_eq!(sel, (0, 0));
        // Selected block only; the caret line moved up keeps a valid caret.
        let (out, sel) = unique_lines("z\nq\nq\nq\nz", (2, 7)).unwrap();
        assert_eq!(out, "z\nq\nz");
        assert_eq!(sel, (2, 3));
        assert!(unique_lines("a\nb", (0, 0)).is_none());
        // Whole-file pass with the caret on a line that goes away.
        let (out, (a, b)) = unique_lines("a\na\na", (5, 5)).unwrap();
        assert_eq!(out, "a");
        assert!(a <= 1 && b <= 1);
    }

    #[test]
    fn changes_case() {
        assert_eq!(change_case("hello world", (0, 5), Case::Upper), Some(("HELLO world".into(), (0, 5))));
        // Backwards selection keeps its direction.
        assert_eq!(change_case("HELLO", (5, 0), Case::Lower), Some(("hello".into(), (5, 0))));
        // A caret: the word around it.
        assert_eq!(change_case("say héllo now", (6, 6), Case::Upper), Some(("say HÉLLO now".into(), (6, 6))));
        assert_eq!(change_case("đường phố don't", (0, 15), Case::Title).map(|x| x.0), Some("Đường Phố Don't".into()));
        // The length may change.
        assert_eq!(change_case("ß", (0, 1), Case::Upper), Some(("SS".into(), (0, 2))));
        assert!(change_case("ABC", (0, 3), Case::Upper).is_none());
        assert!(change_case("  ", (1, 1), Case::Upper).is_none());
    }
}

#[cfg(test)]
mod pass10_tests {
    use super::*;

    #[test]
    fn go_back_records_jumps_not_small_moves() {
        let mut n = Nav::default();
        n.observe(1, 1, 0);
        // Four lines down: typing, not a jump.
        n.observe(1, 5, 40);
        assert!(n.back.is_empty());
        n.observe(1, 30, 300);
        assert_eq!(n.back, vec![(1, 40)]);
        // Another tab.
        n.observe(2, 1, 0);
        assert_eq!(n.back, vec![(1, 40), (1, 300)]);
        assert_eq!(n.step(Some((2, 0)), false, |_| true), Some((1, 300)));
        assert_eq!(n.fwd, vec![(2, 0)]);
        // The move Go Back made is not recorded again.
        n.observe(1, 30, 300);
        assert_eq!(n.back, vec![(1, 40)]);
        assert_eq!(n.step(Some((1, 300)), true, |_| true), Some((2, 0)));
        assert_eq!(n.back, vec![(1, 40), (1, 300)]);
        assert!(n.fwd.is_empty());
    }

    #[test]
    fn go_back_skips_closed_tabs_and_a_new_jump_drops_forward() {
        let mut n = Nav::default();
        n.observe(1, 1, 0);
        n.observe(2, 1, 0);
        n.observe(3, 1, 0);
        // Tab 2 was closed.
        assert_eq!(n.step(Some((3, 0)), false, |id| id != 2), Some((1, 0)));
        assert!(n.back.is_empty());
        assert_eq!(n.fwd, vec![(3, 0)]);
        n.observe(1, 1, 0);
        n.observe(4, 1, 0);
        assert_eq!(n.back, vec![(1, 0)]);
        assert!(n.fwd.is_empty());
        assert_eq!(n.step(None, true, |_| true), None);
    }

    #[test]
    fn go_back_keeps_the_newest_places() {
        let mut n = Nav::default();
        for i in 0..NAV_MAX as u64 + 10 {
            n.observe(i, 1, 0);
        }
        assert_eq!(n.back.len(), NAV_MAX);
        assert_eq!(n.back[0], (9, 0));
        assert_eq!(n.back.last(), Some(&(NAV_MAX as u64 + 8, 0)));
    }
}

#[cfg(test)]
mod find_scope_tests {
    use super::*;

    #[test]
    fn scope_follows_typing() {
        // Scope 10..20 of a 30-char text.
        // Typed 3 chars before it (caret after the insertion at 5): moves.
        assert_eq!(shift_scope((10, 20), 30, 33, 5), (13, 23));
        // Typed inside it, or at either end: stretches.
        assert_eq!(shift_scope((10, 20), 30, 31, 16), (10, 21));
        assert_eq!(shift_scope((10, 20), 30, 32, 12), (10, 22));
        assert_eq!(shift_scope((10, 20), 30, 31, 21), (10, 21));
        // Typed after it: stays.
        assert_eq!(shift_scope((10, 20), 30, 31, 26), (10, 20));
        // Deleted before it, inside it, across its start, after it.
        assert_eq!(shift_scope((10, 20), 30, 28, 3), (8, 18));
        assert_eq!(shift_scope((10, 20), 30, 28, 14), (10, 18));
        assert_eq!(shift_scope((10, 20), 30, 25, 8), (8, 15));
        assert_eq!(shift_scope((10, 20), 30, 29, 25), (10, 20));
        // Everything deleted: an empty scope at the top, inside the text.
        assert_eq!(shift_scope((10, 20), 30, 0, 0), (0, 0));
        // A stale caret past the end cannot push the scope out of the text.
        assert_eq!(shift_scope((10, 20), 30, 22, 40), (10, 20));
        assert_eq!(shift_scope((25, 30), 30, 22, 40), (22, 22));
    }

    #[test]
    fn reopening_on_another_doc_drops_the_old_scope() {
        let mut a = Doc::new(1, None, "a".into());
        a.body = Body::Text;
        a.text = "one\ntwo\nthree\nfour".into();
        a.last_cursor = Some((9, 0));
        let mut f = Code::open_find(None, Some(&a), false).unwrap();
        f.scope = f.seed;
        assert_eq!(f.scope, Some((0, 9)));
        // Ctrl+F in another document with a one-line selection: nothing of the first stays.
        let mut b = Doc::new(2, None, "b".into());
        b.body = Body::Text;
        b.text = "x\ny".into();
        b.last_cursor = Some((1, 0));
        let f = Code::open_find(Some(f), Some(&b), false).unwrap();
        assert_eq!((f.scope, f.seed, f.scope_doc, f.q.as_str()), (None, None, Some(2), "x"));
    }

    #[test]
    fn a_new_selection_moves_an_active_scope() {
        let mut d = Doc::new(1, None, "a".into());
        d.body = Body::Text;
        d.text = "one\ntwo\nthree\nfour".into();
        d.last_cursor = Some((7, 0));
        let mut f = Code::open_find(None, Some(&d), false).unwrap();
        f.scope = f.seed;
        // Lines two to four selected, Ctrl+F again: the scope moves there.
        d.last_cursor = Some((18, 4));
        let f = Code::open_find(Some(f), Some(&d), false).unwrap();
        assert_eq!((f.seed, f.scope), (Some((4, 18)), Some((4, 18))));
        // A multi-line regex match selected by the bar itself is not a new selection.
        let mut f = f;
        f.matches = vec![(0, 7)];
        d.last_cursor = Some((7, 0));
        let f = Code::open_find(Some(f), Some(&d), false).unwrap();
        assert_eq!(f.scope, Some((4, 18)));
    }
}

#[cfg(test)]
mod preview_link_tests {
    use super::*;

    #[test]
    fn web_links_in_any_case() {
        assert!(is_web_link("https://example.com"));
        assert!(is_web_link("HTTPS://EXAMPLE.COM"));
        assert!(is_web_link("Http://x"));
        assert!(is_web_link("MailTo:a@b.c"));
        assert!(!is_web_link("file://server/x"));
        assert!(!is_web_link("docs/a.md"));
        assert!(!is_web_link("httpx://a"));
    }

    #[test]
    fn local_links_stay_local() {
        let base = Path::new(r"C:\proj\docs");
        assert_eq!(local_link(base, "a/b.md#top"), Some(PathBuf::from(r"C:\proj\docs\a\b.md")));
        assert_eq!(local_link(base, "../README.md"), Some(PathBuf::from(r"C:\proj\docs\..\README.md")));
        for bad in ["", "#x", r"\\server\share\x.md", "//server/share/x.md", "/x.md", "file://server/x.md", "file:////server/x.md", "FILE:///C:/x.md", r"C:\x.md", "smb://h/x"] {
            assert_eq!(local_link(base, bad), None, "{bad:?}");
        }
    }
}

#[cfg(test)]
mod hl_version_tests {
    use super::*;

    #[test]
    fn every_edit_path_bumps_the_version() {
        let ctx = egui::Context::default();
        let id = egui::Id::NULL.with("hl-ver");
        let font = egui::FontId::monospace(13.0);
        let fg = Color32::from_rgb(1, 2, 3);
        let mut d = Doc::new(1, None, "a".into());
        d.body = Body::Text;
        d.text = "let".into();
        assert_eq!(d.hl.get_versioned(d.ver, &d.text, Lang::Rust, true, fg, &font).text, "let");
        // Same length, other text: a stale version would keep the old layout.
        let v = d.ver;
        commit_edit(&ctx, id, &mut d, (0, 0), "abc".into(), (3, 3));
        assert_ne!(d.ver, v);
        assert_eq!(d.hl.get_versioned(d.ver, &d.text, Lang::Rust, true, fg, &font).text, "abc");
        let v = d.ver;
        d.text = "xyz".into();
        mark_edit(&mut d);
        assert_ne!(d.ver, v);
        assert_eq!(d.hl.get_versioned(d.ver, &d.text, Lang::Rust, true, fg, &font).text, "xyz");
    }
}

#[cfg(test)]
mod scope_edit_tests {
    use super::*;

    #[test]
    fn scope_follows_any_edit() {
        let s = |sc, o: &str, n: &str| scope_after_edit(sc, o, n);
        // Typed before it: moves; typed at its end: stretches.
        assert_eq!(s((5, 10), "0123456789abcdefghij", "01XY23456789abcdefghij"), (7, 12));
        assert_eq!(s((1, 3), "abcdef", "abcXdef"), (1, 4));
        // Typed over one char inside it: stays.
        assert_eq!(s((5, 10), "0123456789abcdefghij", "0123456Z89abcdefghij"), (5, 10));
        // A line moved up across its start (same length): it takes both lines.
        assert_eq!(s((4, 8), "aaa\nbbb\nccc\n", "bbb\naaa\nccc\n"), (0, 8));
        // Deleted across its start, everything deleted, nothing changed.
        assert_eq!(s((4, 8), "0123456789", "016789"), (2, 4));
        assert_eq!(s((2, 6), "abcdef", ""), (0, 0));
        assert_eq!(s((1, 3), "abcdef", "abcdef"), (1, 3));
        // Multi-byte chars: the span stays on char boundaries.
        assert_eq!(edit_span("ăâê", "đăâê"), (0, 0, 2));
        assert_eq!(edit_span("é", "è"), (0, 2, 2));
        assert_eq!(s((1, 3), "ăâê", "đăâê"), (2, 4));
    }

    #[test]
    fn find_bar_scope_follows_a_moved_line() {
        let mut d = Doc::new(1, None, "a".into());
        d.body = Body::Text;
        d.text = "aaa\nbbb\nccc\n".into();
        let mut f = Find { scope: Some((4, 8)), scope_doc: Some(1), ..Default::default() };
        f.snap(&d);
        f.update_shade(&d);
        // A scope ending at the start of a line does not shade that line.
        assert_eq!(f.shade, Some((4, 7)));
        d.text = "bbb\naaa\nccc\n".into();
        mark_edit(&mut d);
        f.follow_edits(&d);
        f.update_shade(&d);
        assert_eq!((f.scope, f.shade), (Some((0, 8)), Some((0, 7))));
        // No edit since: nothing moves.
        f.follow_edits(&d);
        assert_eq!(f.scope, Some((0, 8)));
    }

    #[test]
    fn line_count_follows_edits() {
        let mut d = Doc::new(1, None, "a".into());
        d.text = "a\nb".into();
        assert_eq!(d.line_count(), 2);
        d.text = "a\nb\nc\n".into();
        mark_edit(&mut d);
        assert_eq!(d.line_count(), 4);
    }
}

#[cfg(test)]
mod save_encoding_tests {
    use super::*;

    #[test]
    fn cp1252_without_room_saves_utf8() {
        assert_eq!(save_encoding("aé€Ÿ", "windows-1252"), "windows-1252");
        assert_eq!(save_encoding("ơ", "windows-1252"), "utf-8");
        assert_eq!(save_encoding("ơ", "utf-16le"), "utf-16le");
        let d = std::env::temp_dir().join(format!("devsuite-code-enc-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let f = d.join("a.txt");
        let v = write_text(&f, "é", "windows-1252").unwrap();
        assert_eq!((v["converted"].as_bool(), std::fs::read(&f).unwrap()), (Some(false), vec![0xE9]));
        let v = write_text(&f, "ơé", "windows-1252").unwrap();
        assert_eq!((v["converted"].as_bool(), v["encoding"].as_str()), (Some(true), Some("utf-8")));
        assert_eq!(std::fs::read(&f).unwrap(), "ơé".as_bytes());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn reverse_lines_of_a_block_or_file() {
        // Whole file (no selection across lines): the caret stays.
        assert_eq!(reverse_lines("a\nb\nc", (0, 0)), Some(("c\nb\na".to_string(), (0, 0))));
        // Lines one and two of three (selection from "b" into "c"): block selected.
        assert_eq!(reverse_lines("a\nb\nc\n", (2, 5)), Some(("a\nc\nb\n".to_string(), (2, 5))));
        assert_eq!(reverse_lines("x", (0, 0)), None);
        assert_eq!(reverse_lines("x\nx", (0, 0)), None);
    }
}

#[cfg(test)]
mod pass12_tests {
    use super::*;

    #[test]
    fn find_bar_fits_its_row() {
        for area in [100.0, 272.0, 320.0, 400.0, 430.0, 500.0, 700.0, 2000.0] {
            let (w, b, info, compact) = find_bar_sizes(area);
            assert!((240.0..=500.0).contains(&w));
            assert!((60.0..=180.0).contains(&b));
            let row = 24.0 + 6.0 + b + 6.0 + info + 6.0 + 76.0 + if compact { 0.0 } else { 4.0 * OPT_W + 12.0 };
            assert!(row <= w, "area {area}: row {row} in {w}");
        }
        assert!(find_bar_sizes(300.0).3 && !find_bar_sizes(900.0).3);
    }

    #[test]
    fn start_cards_stack_in_a_narrow_pane() {
        // The column is 32 px less than the pane.
        assert_eq!([560.0, 440.0, 268.0, 196.0, 98.0].map(start_cards_per_row), [4, 4, 2, 1, 1]);
    }

    #[test]
    fn a_file_changed_outside_is_noticed() {
        let f = std::env::temp_dir().join(format!("devsuite-code-conflict-{}.txt", std::process::id()));
        std::fs::write(&f, "one").unwrap();
        let m = mtime_ms(&f).unwrap();
        let mut d = Doc::new(1, Some(f.clone()), "x".into());
        // Unknown, then the version read: nothing to ask.
        assert_eq!(d.changed_on_disk(), None);
        d.mtime = m;
        assert_eq!(d.changed_on_disk(), None);
        d.mtime = m - 1;
        assert_eq!(d.changed_on_disk(), Some(m));
        // "Overwrite" is for that version only, and is over once the file is saved.
        d.agreed = m;
        assert_eq!(d.changed_on_disk(), None);
        d.agreed = m - 2;
        assert_eq!(d.changed_on_disk(), Some(m));
        d.agreed = m;
        d.mark_saved("one".into(), vec![], Some(m - 3));
        assert_eq!(d.changed_on_disk(), Some(m));
        // Deleted: the save writes it again.
        std::fs::remove_file(&f).unwrap();
        assert_eq!(d.changed_on_disk(), None);
    }

    #[test]
    fn a_draft_waits_for_its_file() {
        let mut d = Doc::new(1, Some(PathBuf::from("a.rs")), "a.rs".into());
        assert!(d.as_draft().is_none());
        // Still loading: the session file keeps the draft.
        d.draft = Some(("typed".into(), 7));
        let k = d.as_draft().unwrap();
        assert_eq!((k.text.as_str(), k.mtime), ("typed", 7));
        // Loaded with unsaved changes, then saved.
        d.draft = None;
        d.body = Body::Text;
        d.text = "more".into();
        d.mtime = 9;
        d.dirty = true;
        let k = d.as_draft().unwrap();
        assert_eq!((k.text.as_str(), k.mtime), ("more", 9));
        d.dirty = false;
        assert!(d.as_draft().is_none());
    }

    #[test]
    fn drops_open_files_or_one_folder() {
        let v = |x: &[&str]| x.iter().map(PathBuf::from).collect::<Vec<_>>();
        let dir = |p: &Path| p.extension().is_none();
        assert_eq!(split_dropped(v(&["src", "lib"]), dir), (Some(PathBuf::from("src")), vec![]));
        assert_eq!(split_dropped(v(&["src", "a.rs", "b.rs"]), dir), (None, v(&["a.rs", "b.rs"])));
        assert_eq!(split_dropped(vec![], dir), (None, vec![]));
    }
}

#[cfg(test)]
mod pass13_tests {
    use super::*;

    #[test]
    fn diff_keeps_lines_that_look_like_a_header() {
        let out = "diff --git a/q.sql b/q.sql\nindex 1..2 100644\n--- a/q.sql\n+++ b/q.sql\n@@ -3,3 +3,3 @@ x\n same\n--- old note\n+++ new\n end\n";
        let body = diff_body(out);
        assert_eq!(body.iter().map(|l| l.1.as_str()).collect::<Vec<_>>(), ["@@ -3,3 +3,3 @@ x", " same", "--- old note", "+++ new", " end"]);
        assert_eq!(diff_numbers(&body), [(0, 0), (3, 3), (4, 0), (0, 4), (5, 5)]);
        // A message has no numbers.
        assert_eq!(diff_numbers(&[(b' ', "none".into())]), [(0, 0)]);
    }

    #[test]
    fn inline_view_lists_removed_then_added() {
        let (a, b) = (["1", "2", "3", "4"], ["1", "x", "y", "z", "4", "5"]);
        let rows = side_by_side(&a, &b);
        let (lines, starts) = inline_rows(&rows, &a, &b);
        let kinds: String = lines.iter().map(|l| l.0 as char).collect();
        assert_eq!(kinds, " --+++ +");
        assert_eq!(starts, [1, 7]);
        assert_eq!(starts.len(), change_starts(&rows, &a, &b).len());
        assert_eq!(lines[1], (b'-', Some(1), None));
        assert_eq!(lines[7], (b'+', None, Some(5)));
    }

    #[test]
    fn whole_line_copy_and_paste() {
        let t = "một\nhai\nba";
        assert_eq!(caret_line(t, 5), "hai\n");
        // The last line gets a line break of its own.
        assert_eq!(caret_line(t, 10), "ba\n");
        assert_eq!(paste_line(t, 5, "hai\n"), ("một\nhai\nhai\nba".to_string(), (9, 9)));
        assert_eq!(paste_line("", 0, "a\n"), ("a\n".to_string(), (2, 2)));
    }

    #[test]
    fn multi_cursor_cut_takes_every_selection() {
        let ctx = egui::Context::default();
        let id = egui::Id::NULL.with("multi-cut");
        let mut d = Doc::new(1, None, "t".into());
        d.text = "ab cd ab cd".into();
        d.extra = vec![(0, 2)];
        set_sel(&ctx, id, 6, 8);
        ctx.run_ui(egui::RawInput { events: vec![egui::Event::Cut], ..Default::default() }, |ui| { multi_keys(ui.ctx(), id, &mut d); }).textures_delta.clear();
        assert_eq!(d.text, " cd  cd");
        assert_eq!(d.extra, [(0, 0)]);
        assert_eq!(cursor_of(&ctx, id), Some((4, 4)));
    }

    #[test]
    fn arrow_keys_walk_the_tree() {
        // src (open) > net (closed), main.rs; README.
        let rows = [(0, true, true), (1, true, false), (1, false, false), (0, false, false)];
        let step = |cur, k| tree_step(rows.len(), |i| rows.get(i).copied(), cur, k);
        assert_eq!(step(None, Key::ArrowDown), TreeMove::Select(0));
        assert_eq!(step(Some(3), Key::ArrowDown), TreeMove::Select(3));
        assert_eq!(step(Some(0), Key::ArrowRight), TreeMove::Select(1));
        assert_eq!(step(Some(1), Key::ArrowRight), TreeMove::Toggle(1));
        assert_eq!(step(Some(2), Key::ArrowLeft), TreeMove::Select(0));
        assert_eq!(step(Some(0), Key::ArrowLeft), TreeMove::Toggle(0));
        assert_eq!(step(Some(3), Key::ArrowLeft), TreeMove::None);
        assert_eq!(step(Some(2), Key::Enter), TreeMove::Open(2));
        assert_eq!(tree_step(0, |_| None, None, Key::Enter), TreeMove::None);
    }

    #[test]
    fn git_marks_colour_files_and_their_folders() {
        let top = Path::new("repo");
        let item = |x, y, rel: &str| ScmItem { x, y, rel: rel.into(), full: top.join(rel), orig: None };
        let m = git_marks(top, &[item(' ', 'M', "src/net/a.rs"), item('?', '?', "src/New.rs"), item('A', ' ', "b.rs")]);
        let get = |rel: &str| m.get(&mark_key(&top.join(rel))).copied();
        assert_eq!(get("src/net/a.rs"), Some('M'));
        assert_eq!(get("src/new.rs"), Some('U'));
        assert_eq!(get("b.rs"), Some('A'));
        assert_eq!((get("src"), get("src/net")), (Some('•'), Some('•')));
        // Not the repository itself.
        assert_eq!(m.len(), 5);
    }

    #[test]
    fn find_bar_room_by_rows() {
        assert_eq!(find_bar_room(false, false, 5.0), 48.0);
        assert_eq!(find_bar_room(false, true, 5.0), 83.0);
        assert_eq!(find_bar_room(true, true, 5.0), 153.0);
    }
}

#[cfg(test)]
mod pass14_editor_tests {
    use super::*;

    #[test]
    fn csv_reads_whole_records_only() {
        assert_eq!(csv_cut("a,b\n1,2\n", 4, 100, 100), 8);
        // Cut after a line break.
        assert_eq!(csv_cut("a,b\n1,2\n3,4\n", 6, 9, 100), 8);
        // Half of the cells: half of the text, then back to the last line break.
        assert_eq!(csv_cut("a,b\n1,2\n3,4\n5,6\n", 8, 100, 4), 8);
        // No line break: never inside a char ("ế" is 3 bytes).
        assert_eq!(csv_cut("ếếế", 1, 4, 100), 3);
        assert_eq!(csv_cut("", 0, 4, 100), 0);
    }

    #[test]
    fn csv_preview_sorts_and_finds_number_columns() {
        let v = csv_view("name;qty\nB;10\nA;9\n\"x;y\";100\n", 3, false, Some((1, false)));
        assert_eq!(v.table.headers, ["name", "qty"]);
        assert_eq!(v.order, [1, 0, 2]);
        assert_eq!(v.numeric, [false, true]);
        assert_eq!(v.table.cell(2, 0), "x;y");
        assert!(!v.cut);
        // A sort by a column that is gone is dropped.
        let v = csv_view("a\nb\n", 1, true, Some((4, true)));
        assert_eq!((v.sort, v.order), (None, vec![0]));
        assert_eq!(csv_view("", 1, false, None).table.cols(), 0);
    }

    fn text_doc(id: u64, text: &str) -> Doc {
        let mut d = Doc::new(id, None, "t".into());
        d.body = Body::Text;
        d.text = text.into();
        d
    }

    #[test]
    fn editing_with_the_find_bar_open_selects_nothing() {
        let mut d = text_doc(1, "ab ab ab");
        let mut f = Find { q: "ab".into(), ..Default::default() };
        assert_eq!(f.refresh(&d), Some((0, 2)));
        assert_eq!(f.refresh(&d), None);
        // Typed at the start: the matches move, no selection.
        d.text = "x ab ab ab".into();
        d.last_cursor = Some((1, 1));
        mark_edit(&mut d);
        assert_eq!(f.refresh(&d), None);
        assert_eq!((f.matches.clone(), f.cur), (vec![(2, 4), (5, 7), (8, 10)], 0));
        // "Replace" goes on to the next match, once.
        d.text = "x yy ab ab".into();
        d.last_cursor = Some((4, 4));
        mark_edit(&mut d);
        f.advance = true;
        assert_eq!(f.refresh(&d), Some((5, 7)));
        mark_edit(&mut d);
        assert_eq!(f.refresh(&d), None);
        // A new query or option asks again; another tab does not.
        f.q = "x".into();
        assert_eq!(f.refresh(&d), Some((0, 1)));
        assert_eq!(f.refresh(&text_doc(2, "a x")), None);
        assert_eq!(f.matches, [(2, 3)]);
    }

    #[test]
    fn an_edit_inside_the_find_scope_selects_nothing() {
        let mut d = text_doc(1, "ab\nab\nab");
        let mut f = Find { q: "ab".into(), scope_doc: Some(1), ..Default::default() };
        f.refresh(&d);
        // Switched on: a new question.
        f.scope = Some((0, 5));
        f.snap(&d);
        assert_eq!(f.refresh(&d), Some((0, 2)));
        // Typed inside it: the scope grows with the text.
        d.text = "ab\nxab\nab".into();
        d.last_cursor = Some((4, 4));
        mark_edit(&mut d);
        f.follow_edits(&d);
        assert_eq!(f.scope, Some((0, 6)));
        assert_eq!(f.refresh(&d), None);
        assert_eq!(f.matches, [(0, 2), (4, 6)]);
    }

    #[test]
    fn multi_cursor_typing_reports_its_edit() {
        let ctx = egui::Context::default();
        let id = egui::Id::NULL.with("multi-edit-test");
        let mut d = text_doc(1, "a b");
        d.extra = vec![(0, 0)];
        set_sel(&ctx, id, 2, 2);
        let run = |d: &mut Doc, events: Vec<egui::Event>| {
            let mut edited = false;
            ctx.run_ui(egui::RawInput { events, ..Default::default() }, |ui| edited |= multi_keys(ui.ctx(), id, d)).textures_delta.clear();
            edited
        };
        assert!(run(&mut d, vec![egui::Event::Text("X".into())]));
        assert_eq!(d.text, "Xa Xb");
        assert!(d.dirty && d.edited.is_some());
        assert!(!run(&mut d, vec![]));
    }

    #[test]
    fn block_comments_wrap_and_unwrap() {
        let html = |t: &str, sel| comment_block(t, sel, "<!--", "-->");
        let s = |t: &str| t.to_string();
        // The caret keeps its place in the text, both ways.
        assert_eq!(html("  <p>é</p>", (5, 5)), Some((s("  <!-- <p>é</p> -->"), (10, 10))));
        assert_eq!(html("  <!-- <p>é</p> -->", (10, 10)), Some((s("  <p>é</p>"), (5, 5))));
        // Two lines, one comment; written without spaces it goes away too.
        assert_eq!(comment_block("a {\n}\nb", (0, 5), "/*", "*/"), Some((s("/* a {\n} */\nb"), (0, 8))));
        assert_eq!(comment_block("/*a*/", (0, 5), "/*", "*/"), Some((s("a"), (0, 1))));
        assert_eq!(comment_block("/**/", (0, 0), "/*", "*/"), Some((s(""), (0, 0))));
        // Comments do not nest.
        assert_eq!(comment_block("/* a */ x", (0, 0), "/*", "*/"), None);
        assert_eq!(comment_block("/* a */ x /* b */", (0, 0), "/*", "*/"), None);
        assert_eq!(comment_block("/*/", (0, 0), "/*", "*/"), None);
        assert_eq!(html("  \n", (0, 0)), None);
    }

    #[test]
    fn comments_follow_the_section_of_a_vue_file() {
        let t = "<template>\n<p/>\n</template>\n<script setup>\nlet a\n</script>\n<style>\np {}\n</style>\n";
        let at = |x: &str| comment_style(Lang::Vue, t, t.find(x).unwrap());
        assert_eq!(at("<p/>"), Some(("<!--", "-->")));
        assert_eq!(at("<script setup"), Some(("<!--", "-->")));
        assert_eq!(at("let a"), Some(("//", "")));
        assert_eq!(at("</script>"), Some(("<!--", "-->")));
        assert_eq!(at("p {}"), Some(("/*", "*/")));
        assert_eq!(comment_style(Lang::Css, "a", 0), Some(("/*", "*/")));
        assert_eq!(comment_style(Lang::Markdown, "a", 0), Some(("<!--", "-->")));
        assert_eq!(comment_style(Lang::Rust, "a", 0), Some(("//", "")));
        assert_eq!(comment_style(Lang::Plain, "a", 0), None);
    }

    #[test]
    fn header_clicks_go_round() {
        let a = next_sort(None, 2);
        let b = next_sort(a, 2);
        assert_eq!((a, b, next_sort(b, 2)), (Some((2, false)), Some((2, true)), None));
        assert_eq!(next_sort(b, 0), Some((0, false)));
    }

    #[test]
    fn tabs_of_one_name_show_their_folder() {
        let p: Vec<PathBuf> = ["w/a/src/mod.rs", "w/b/src/mod.rs", "w/net/mod.rs", "w/main.rs"].iter().map(PathBuf::from).collect();
        let tabs: Vec<(u64, &Path)> = p.iter().enumerate().map(|(i, p)| (i as u64, p.as_path())).collect();
        let h = tab_hints(&tabs);
        assert_eq!(h.get(&0).map(String::as_str), Some("a\\src"));
        assert_eq!(h.get(&1).map(String::as_str), Some("b\\src"));
        assert_eq!(h.get(&2).map(String::as_str), Some("net"));
        assert_eq!(h.get(&3), None);
        // The same file twice (its text and its diff) needs none.
        assert!(tab_hints(&[(1, p[0].as_path()), (2, p[0].as_path())]).is_empty());
    }
}

#[cfg(test)]
mod review14_tests {
    use super::*;

    fn text_doc(text: &str) -> Doc {
        let mut d = Doc::new(1, None, "t".into());
        d.body = Body::Text;
        d.text = text.into();
        d.saved = text.into();
        d
    }

    fn key(key: Key, modifiers: Modifiers) -> egui::Event {
        egui::Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers }
    }

    fn typed(t: &str) -> egui::Event {
        egui::Event::Text(t.into())
    }

    /// One frame of the editor's keys; returns the events left to the TextEdit.
    fn frame(ctx: &egui::Context, id: egui::Id, d: &mut Doc, events: Vec<egui::Event>) -> Vec<egui::Event> {
        let mut left = vec![];
        ctx.run_ui(egui::RawInput { events, ..Default::default() }, |ui| {
            line_keys(ui.ctx(), id, d);
            multi_keys(ui.ctx(), id, d);
            pair_keys(ui.ctx(), id, d);
            editor_keys(ui.ctx(), id, d);
            left = ui.input(|i| i.events.clone());
        })
        .textures_delta
        .clear();
        left
    }

    #[test]
    fn mixed_line_ends_come_back_as_they_were() {
        for t in ["", "a", "a\nb\n", "a\r\nb\r\n", "a\nb\r\nc\n", "a\r\nb\nc\r\n", "\n\r\n", "a\rb\nc\r\r\nd"] {
            let (text, crlf, eols) = split_eols(t);
            assert!(!text.contains("\r\n") || t.contains("\r\r\n"), "{t:?}");
            assert_eq!(join_eols(&text, crlf, &text, &eols).0, t, "{t:?}");
        }
        assert_eq!(split_eols("a\nb\r\nc\n"), ("a\nb\nc\n".into(), false, vec![false, true, false]));
        assert!(split_eols("a\r\nb\nc\r\n").1);
    }

    #[test]
    fn an_edit_in_a_mixed_file_keeps_the_other_line_ends() {
        let (saved, crlf, eols) = split_eols("a\nb\r\nc\nd\n");
        // A line added at the top, one changed, one added at the end: the new ones get LF.
        let (out, own) = join_eols("new\na\nB\nc\nd\ne\n", crlf, &saved, &eols);
        assert_eq!(out, "new\na\nB\r\nc\nd\ne\n");
        // And the next save starts from those.
        assert_eq!(join_eols("a\nB\nc\nd\ne\n", crlf, "new\na\nB\nc\nd\ne\n", &own).0, "a\nB\r\nc\nd\ne\n");
    }

    #[test]
    fn a_save_keeps_the_version_it_wrote() {
        let mut d = text_doc("one");
        d.text = "two".into();
        d.dirty = true;
        d.mtime = 5;
        d.mark_saved("two".into(), vec![], Some(9));
        assert_eq!((d.mtime, d.dirty, d.saved.as_str()), (9, false, "two"));
        // Typed on while it was written.
        d.text = "three".into();
        d.mark_saved("two".into(), vec![], None);
        assert_eq!((d.mtime, d.dirty), (9, true));
    }

    #[test]
    fn one_file_under_two_spellings() {
        assert!(same_path(Path::new("C:\\x\\đơn.txt"), Path::new("C:\\X\\Đơn.txt")));
        assert!(!same_path(Path::new("C:\\x\\đơn.txt"), Path::new("C:\\x\\don.txt")));
    }

    #[test]
    fn a_name_near_the_limit_is_saved() {
        let d = std::env::temp_dir().join(format!("devsuite-code-long-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        // Short enough for a path of 260 characters, too long for a name with something added.
        let f = d.join("n".repeat(250usize.min(255 - d.as_os_str().len())));
        save_file(&f, b"one").unwrap();
        save_file(&f, b"two").unwrap();
        assert_eq!(std::fs::read(&f).unwrap(), b"two");
        assert_eq!(std::fs::read_dir(&d).unwrap().count(), 1);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn staged_files_are_told_from_the_rest() {
        let items = parse_status("M  b.rs\0MM a.rs\0 M c.rs\0?? d.rs\0 A e.rs\0UU f.rs\0AA g.rs\0R  new.rs\0old.rs\0D  h.rs\0", Path::new("C:\\r"));
        assert_eq!(staged_files(&items), ["a.rs", "b.rs", "h.rs", "new.rs"]);
        assert_eq!(items.iter().filter(|i| is_conflict(i.x, i.y)).count(), 2);
    }

    #[test]
    fn diffs_name_one_file() {
        assert_eq!(diff_args(' ', 'M', "p/[id].tsx"), ["--literal-pathspecs", "diff", "--no-color", "HEAD", "--", "p/[id].tsx"]);
        assert!(diff_args('?', '?', "a").contains(&"--no-index".to_string()));
        assert!(!diff_args('A', 'D', "a").contains(&"--no-index".to_string()));
    }

    #[test]
    fn replace_lists_matches_behind_the_excerpt_and_skips_a_cut_file() {
        let long: String = "x".repeat(EXCERPT);
        let files = vec![(PathBuf::from("a"), vec![(1, "foo".to_string()), (2, long)]), (PathBuf::from("b"), vec![(1, "foo".to_string())])];
        let plan = plan_replace(&files, &[], Some(Path::new("b")), "foo", "y", false, false, false).unwrap();
        assert_eq!((plan[0].count, plan[0].lines.len()), (2, 2));
        assert!(!plan[0].lines[0].more && plan[0].lines[1].more);
        assert!(plan[1].cut);
        assert_eq!(replace_targets(&plan, &[true, true]), ["a"]);
    }

    #[test]
    fn enter_stands_where_it_was_typed() {
        let id = egui::Id::NULL.with("order");
        let run = |text: &str, at: usize, events: Vec<egui::Event>| {
            // A context of its own: egui marks a key pressed again without a release as held.
            let ctx = egui::Context::default();
            let mut d = text_doc(text);
            d.indent = "  ".into();
            set_sel(&ctx, id, at, at);
            let left = frame(&ctx, id, &mut d, events);
            (d.text, cursor_of(&ctx, id), left)
        };
        let enter = || key(Key::Enter, Modifiers::NONE);
        assert_eq!(run("", 0, vec![typed("a"), enter()]).0, "a\n");
        assert_eq!(run("", 0, vec![enter(), enter()]).0, "\n\n");
        // Text after the key stays for the TextEdit.
        let (t, c, left) = run("", 0, vec![typed("a"), enter(), typed("b")]);
        assert_eq!((t.as_str(), c, left), ("a\n", Some((2, 2)), vec![typed("b")]));
        // An input method: Backspace and the new letter, then Enter.
        assert_eq!(run("  a", 3, vec![key(Key::Backspace, Modifiers::NONE), typed("ă"), enter()]).0, "  ă\n  ");
        assert_eq!(run("ab", 0, vec![typed("x"), key(Key::Delete, Modifiers::NONE), key(Key::Tab, Modifiers::NONE)]).0, "x b");
        // A line command too.
        assert_eq!(run("a", 1, vec![typed("b"), key(Key::Enter, Modifiers::COMMAND)]).0, "ab\n");
        // After something only the TextEdit does, the key is left to it, a Tab as the file's indent.
        let events = vec![egui::Event::Paste("p".into()), enter(), key(Key::Tab, Modifiers::NONE)];
        let (t, _, left) = run("", 0, events);
        assert_eq!((t.as_str(), left), ("", vec![egui::Event::Paste("p".into()), enter(), typed("  ")]));
    }

    #[test]
    fn an_input_method_types_at_every_cursor() {
        let ctx = egui::Context::default();
        let id = egui::Id::NULL.with("ime");
        let mut d = text_doc("a b");
        d.extra = vec![(1, 1)];
        set_sel(&ctx, id, 3, 3);
        let ime = |e| vec![egui::Event::Ime(e)];
        assert!(frame(&ctx, id, &mut d, ime(egui::ImeEvent::Preedit { text: "v".into(), active_range_chars: None })).is_empty());
        assert_eq!(d.text, "a b");
        frame(&ctx, id, &mut d, ime(egui::ImeEvent::Commit("vị".into())));
        assert_eq!(d.text, "avị bvị");
        assert_eq!((d.extra.as_slice(), cursor_of(&ctx, id)), ([(3, 3)].as_slice(), Some((7, 7))));
    }

    #[test]
    fn many_cursors_edit_in_one_pass() {
        // The same as one edit after the other, from the last cursor to the first.
        let text = "đa\nbộ cd\n\nef";
        let n = text.chars().count();
        let sels = [(0, 1, false), (3, 3, true), (6, 4, false), (n, n, false)];
        for op in [MOp::Ins(vec!["ộ!".into()]), MOp::Ins(vec!["1".into(), "22".into(), "".into(), "4".into()]), MOp::Back, MOp::Del, MOp::Cut] {
            let mut want: Vec<char> = text.chars().collect();
            for (k, c) in sels.iter().enumerate().rev() {
                let (s, e) = (c.0.min(c.1), c.0.max(c.1));
                let (s, e) = match op {
                    MOp::Back if s == e => (s - 1, s),
                    MOp::Del if s == e => (s, (s + 1).min(n)),
                    _ => (s, e),
                };
                let ins: Vec<char> = if let MOp::Ins(p) = &op { p[k.min(p.len() - 1)].chars().collect() } else { vec![] };
                want.splice(s..e, ins);
            }
            let (mut t, mut curs) = (text.to_string(), sels);
            assert!(edit_at_cursors(&mut t, &mut curs, &op));
            assert_eq!(t, want.into_iter().collect::<String>());
            assert_eq!(curs[3].1, t.chars().count());
        }
        // Many: at once.
        let mut t = "ab ".repeat(100_000);
        let mut curs: Vec<_> = (0..10_000).map(|i| (i * 30, i * 30 + 2, false)).collect();
        assert!(edit_at_cursors(&mut t, &mut curs, &MOp::Ins(vec!["x".into()])));
        assert_eq!((t.len(), curs[9_999].1), (290_000, 9_999 * 29 + 1));
    }

    #[test]
    fn many_cursors_move_by_lines() {
        let text = "abc\nd\n\nefgh";
        let go = |at: usize, k: Key| {
            let mut c = [(at, at, true)];
            move_cursors(text, &mut c, k);
            c[0].1
        };
        assert_eq!([go(2, Key::ArrowDown), go(5, Key::ArrowDown), go(6, Key::ArrowDown), go(9, Key::ArrowDown)], [5, 6, 7, 9]);
        assert_eq!([go(2, Key::ArrowUp), go(10, Key::ArrowUp), go(5, Key::ArrowUp)], [2, 6, 1]);
        assert_eq!([go(2, Key::Home), go(5, Key::Home), go(8, Key::End), go(1, Key::End), go(6, Key::End)], [0, 4, 11, 3, 6]);
        assert_eq!([go(0, Key::ArrowLeft), go(11, Key::ArrowRight), go(3, Key::ArrowRight)], [0, 11, 4]);
        let mut c = [(1, 3, true)];
        move_cursors(text, &mut c, Key::ArrowLeft);
        assert_eq!(c[0], (1, 1, true));
    }

    #[test]
    fn the_kept_selection_follows_edits() {
        let mut d = text_doc("one\ntwo\nthree\nfour");
        d.last_cursor = Some((13, 4));
        let mut f = Code::open_find(None, Some(&d), true).unwrap();
        assert_eq!(f.seed, Some((4, 13)));
        // Lines added at the top before it is switched on.
        d.text.insert_str(0, "x\ny\n");
        d.ver += 1;
        f.follow_edits(&d);
        f.toggle_scope(&d);
        assert_eq!(f.scope, Some((8, 17)));
        // Off, another edit, on again.
        d.text.insert_str(0, "z");
        d.ver += 1;
        f.follow_edits(&d);
        f.toggle_scope(&d);
        assert_eq!((f.scope, f.seed), (None, Some((9, 18))));
        d.text.insert_str(0, "zz");
        d.ver += 1;
        f.follow_edits(&d);
        f.toggle_scope(&d);
        assert_eq!(f.scope, Some((11, 20)));
    }

    #[test]
    fn replace_all_moves_the_kept_selection_exactly() {
        let re = find_regex("o", false, true, false).unwrap();
        // "o x o y o": x and y lie between replacements of three characters.
        let at = |c| char_after_replace("o x o y o", &re, "ooo", false, false, c);
        assert_eq!([at(0), at(2), at(7), at(9)], [0, 4, 11, 15]);
    }
}

#[cfg(test)]
mod pass15_tests {
    use super::*;

    #[test]
    fn f3_goes_on_from_the_caret() {
        let m = [(2, 4), (4, 6), (10, 12)];
        assert_eq!(match_from(&m, (0, 0), true), Some(0));
        assert_eq!(match_from(&m, (2, 4), true), Some(1));
        assert_eq!(match_from(&m, (4, 4), true), Some(1));
        assert_eq!(match_from(&m, (10, 12), true), Some(0));
        assert_eq!(match_from(&m, (10, 12), false), Some(1));
        assert_eq!(match_from(&m, (4, 6), false), Some(0));
        assert_eq!(match_from(&m, (2, 4), false), Some(2));
        assert_eq!(match_from(&[], (1, 1), true), None);
        assert_eq!(match_from(&[], (1, 1), false), None);
    }

    #[test]
    fn f3_takes_the_selection_when_the_bar_is_closed() {
        let mut d = Doc::new(1, None, "x".into());
        d.body = Body::Text;
        d.text = "ab cd ab".into();
        d.last_cursor = Some((2, 0));
        let f = Code::find_again(None, Some(&d), true).unwrap();
        assert_eq!((f.q.as_str(), f.step, f.focus), ("ab", 1, false));
        // Nothing selected and nothing to look for: the box waits for it.
        d.last_cursor = Some((2, 2));
        let f = Code::find_again(None, Some(&d), false).unwrap();
        assert_eq!((f.q.as_str(), f.step, f.focus), ("", 0, true));
        // A bar with a query keeps it, whatever is selected.
        d.last_cursor = Some((5, 3));
        let f = Code::find_again(Some(Find { q: "ab".into(), ..Default::default() }), Some(&d), false).unwrap();
        assert_eq!((f.q.as_str(), f.step), ("ab", -1));
    }

    #[test]
    fn places_pasted_into_ctrl_p() {
        let root = Path::new("D:\\work\\App");
        let at = |s: &str| split_place(s, Some(root));
        let is = |name: &str, p: Option<(usize, usize)>| (name.to_string(), p);
        assert_eq!(at("src/a.rs"), is("src/a.rs", None));
        assert_eq!(at("src/a.rs:"), is("src/a.rs", None));
        assert_eq!(at("src\\a.rs:120"), is("src/a.rs", Some((120, 0))));
        assert_eq!(at(" ./src/a.rs:120:7 "), is("src/a.rs", Some((120, 7))));
        assert_eq!(at("src/a.rs:12:5: error: no"), is("src/a.rs", Some((12, 5))));
        assert_eq!(at("Foo.cs(12,5)"), is("Foo.cs", Some((12, 5))));
        assert_eq!(at("d:\\Work\\app\\src\\a.rs:3"), is("src/a.rs", Some((3, 0))));
        // Not places.
        assert_eq!(at("a (copy)"), is("a (copy)", None));
        assert_eq!(at("a.rs:0"), is("a.rs:0", None));
        assert_eq!(at("thư mục/ghi chú"), is("thư mục/ghi chú", None));
        assert_eq!(split_place("", None), is("", None));
    }

    #[test]
    fn a_name_is_found_in_the_outline() {
        let syms = symbols("struct Basket {\n}\n\nimpl Basket {\n    fn total(&self) {}\n}\n\nfn main() {}\n", Lang::Rust);
        assert_eq!(symbol_lines(&syms, "Basket"), [1]);
        assert_eq!(symbol_lines(&syms, "total"), [5]);
        assert!(symbol_lines(&syms, "tot").is_empty());
    }

    #[test]
    fn staging_takes_both_names_of_a_rename() {
        let items = parse_status("R  new.rs\0old.rs\0MM a.rs\0?? n.txt\0UU c.rs\0", Path::new("repo"));
        assert_eq!(items.iter().map(|i| (i.staged(), i.all_staged())).collect::<Vec<_>>(), [(true, true), (true, false), (false, false), (false, false)]);
        assert_eq!(items[0].stage_args(false), ["--literal-pathspecs", "reset", "-q", "--", "new.rs", "old.rs"]);
        // The old name has left the index already: git add would not find it.
        assert_eq!(items[0].stage_args(true), ["--literal-pathspecs", "add", "-A", "--", "new.rs"]);
        assert_eq!(items[2].stage_args(true), ["--literal-pathspecs", "add", "-A", "--", "n.txt"]);
    }
}
