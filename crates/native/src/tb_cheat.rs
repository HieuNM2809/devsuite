//! Toolbox page "Tra cứu nhanh": built-in reference sheets (Git, Docker, Linux shell, PowerShell,
//! SQL and its window functions, regex, HTTP status codes and headers, Vim, Markdown, cron,
//! kubectl, SSH, Rust, Python, CSS flexbox / grid) plus the user's own entries ("Của tôi"). Each
//! entry is a snippet and a one-line description. A search across every sheet ignores case and
//! Vietnamese marks and highlights what matched; clicking an entry copies its snippet (with a
//! toast); starred entries and the user's own entries are kept in native-tb-cheat.json (a damaged
//! file is copied aside before it is saved over). The user's entries export to / import from JSON,
//! and any built-in entry can be copied into them to edit. Deleting one of them can be undone for a
//! few seconds; a failed save is retried, and the page writes once more when it closes.

use crate::i18n::{t, tf};
use crate::kit;
use crate::theme::Palette;
use eframe::egui::{self, Color32, RichText, Sense, Stroke, Vec2};
use serde::{Deserialize, Serialize};
use std::ops::Range;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

// ---------- data ----------

pub struct Entry {
    /// Unique within its sheet; with the sheet id it makes the entry's id.
    pub key: &'static str,
    /// The snippet, copied as is (never translated).
    pub code: &'static str,
    /// One line in Vietnamese, shown through `t`.
    pub desc: &'static str,
}

pub struct Sheet {
    pub id: &'static str,
    /// Shown through `t`.
    pub name: &'static str,
    pub icon: &'static str,
    pub entries: &'static [Entry],
}

const fn e(key: &'static str, code: &'static str, desc: &'static str) -> Entry {
    Entry { key, code, desc }
}

/// An entry the user added (kept in native-tb-cheat.json).
#[derive(Clone, Serialize, Deserialize, Default, Debug, PartialEq)]
#[serde(default)]
pub struct Custom {
    /// Unique among the user's entries; the entry's id is "custom:<key>".
    pub key: String,
    pub code: String,
    pub desc: String,
}

/// The sheet id of the user's own entries.
pub const CUSTOM_ID: &str = "custom";
/// The name of the user's own sheet (shown through `t`).
const CUSTOM_NAME: &str = "Của tôi";
const CUSTOM_ICON: &str = "edit";

/// The sheet index the user's own entries take in (sheet, entry) pairs: one past the built-in ones.
pub fn custom_si() -> usize {
    SHEETS.len()
}

/// The id of an entry, as saved in the favourites: "sheet:key".
pub fn entry_id(s: &Sheet, e: &Entry) -> String {
    format!("{}:{}", s.id, e.key)
}

/// What a row shows, for a built-in entry or one of the user's.
pub struct Item<'a> {
    pub id: String,
    pub code: &'a str,
    /// In the current language (the user's own text as typed).
    pub desc: String,
    pub sheet: String,
    pub icon: &'static str,
    pub custom: bool,
}

pub fn item(custom: &[Custom], si: usize, ei: usize) -> Option<Item<'_>> {
    if si == custom_si() {
        let c = custom.get(ei)?;
        return Some(Item { id: format!("{CUSTOM_ID}:{}", c.key), code: &c.code, desc: c.desc.clone(), sheet: t(CUSTOM_NAME).to_string(), icon: CUSTOM_ICON, custom: true });
    }
    let s = SHEETS.get(si)?;
    let e = s.entries.get(ei)?;
    Some(Item { id: entry_id(s, e), code: e.code, desc: t(e.desc).to_string(), sheet: t(s.name).to_string(), icon: s.icon, custom: false })
}

fn id_at(custom: &[Custom], si: usize, ei: usize) -> String {
    item(custom, si, ei).map(|x| x.id).unwrap_or_default()
}

/// The sheet and entry indexes of an id (the user's entries included).
pub fn find(id: &str, custom: &[Custom]) -> Option<(usize, usize)> {
    let (sid, key) = id.split_once(':')?;
    if sid == CUSTOM_ID {
        return custom.iter().position(|c| c.key == key).map(|ei| (custom_si(), ei));
    }
    let si = SHEETS.iter().position(|s| s.id == sid)?;
    let ei = SHEETS[si].entries.iter().position(|e| e.key == key)?;
    Some((si, ei))
}

// ---------- the user's entries ----------

/// A key not used by any of the user's entries, from a seed (the time it was made).
pub fn new_key(custom: &[Custom], seed: u64) -> String {
    free_key(seed, |k| custom.iter().any(|c| c.key == k))
}

/// A key from a seed that `used` does not report.
fn free_key(seed: u64, used: impl Fn(&str) -> bool) -> String {
    let base = format!("{seed:x}");
    let mut k = base.clone();
    let mut n = 2;
    while used(&k) {
        k = format!("{base}-{n}");
        n += 1;
    }
    k
}

/// A snippet as it is stored: no blank lines around it, no trailing spaces at its end.
fn norm_code(code: &str) -> String {
    code.trim_matches(|c: char| c == '\n' || c == '\r').trim_end().to_string()
}

/// A description as it is stored: one line, single spaces.
fn norm_desc(desc: &str) -> String {
    desc.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Adds the imported entries that are not there yet (same snippet and description); returns how
/// many were added. Empty snippets are skipped.
pub fn merge_custom(custom: &mut Vec<Custom>, incoming: Vec<Custom>, seed: u64) -> usize {
    let mut added = 0;
    for (i, c) in incoming.into_iter().enumerate() {
        let (code, desc) = (norm_code(&c.code), norm_desc(&c.desc));
        if code.trim().is_empty() || custom.iter().any(|x| x.code == code && x.desc == desc) {
            continue;
        }
        if upsert(custom, None, &code, &desc, seed.wrapping_add(i as u64)).is_ok() {
            added += 1;
        }
    }
    added
}

/// Reads an import file: an export of this page (or the page's own data file), or a bare list of
/// entries.
pub fn parse_import(text: &str) -> Result<Vec<Custom>, String> {
    let text = text.trim_start_matches('\u{feff}');
    if let Ok(v) = serde_json::from_str::<Vec<Custom>>(text) {
        return Ok(v);
    }
    from_json(text).map(|s| s.custom)
}

/// The export file of the user's entries (the data file's shape, without the favourites).
pub fn export_json(custom: &[Custom]) -> String {
    to_json(&Saved { version: 2, favorites: Vec::new(), sheet: String::new(), custom: custom.to_vec(), recent: Vec::new() })
}

/// Adds an entry (`key` None) or changes one; returns its key. The snippet is trimmed and must not
/// be empty; the description is put on one line.
pub fn upsert(custom: &mut Vec<Custom>, key: Option<&str>, code: &str, desc: &str, seed: u64) -> Result<String, &'static str> {
    let code = norm_code(code);
    if code.trim().is_empty() {
        return Err("Đoạn mã đang trống");
    }
    let desc = norm_desc(desc);
    match key.and_then(|k| custom.iter_mut().find(|c| c.key == k)) {
        Some(c) => {
            c.code = code;
            c.desc = desc;
            Ok(c.key.clone())
        }
        None => {
            let k = new_key(custom, seed);
            custom.push(Custom { key: k.clone(), code, desc });
            Ok(k)
        }
    }
}

/// Whether the add / edit form (`key` None for a new entry) holds text that replacing it would
/// lose: a new entry with any text, or an edit that differs from the saved entry (as it would be
/// saved). An edit of an entry deleted meanwhile counts as new.
pub fn form_dirty(custom: &[Custom], key: Option<&str>, code: &str, desc: &str) -> bool {
    match key.and_then(|k| custom.iter().find(|c| c.key == k)) {
        Some(c) => norm_code(code) != norm_code(&c.code) || norm_desc(desc) != norm_desc(&c.desc),
        None => !code.trim().is_empty() || !desc.trim().is_empty(),
    }
}

/// Removes one of the user's entries and its star; true when it was there.
pub fn remove_custom(custom: &mut Vec<Custom>, favs: &mut Vec<String>, key: &str) -> bool {
    let before = custom.len();
    custom.retain(|c| c.key != key);
    let id = format!("{CUSTOM_ID}:{key}");
    favs.retain(|f| *f != id);
    custom.len() != before
}

/// Undoes `remove_custom`: puts the entry back at index `at` (the end when the list got shorter)
/// and its star back at `fav_at`. An entry made since with the same key makes it take a new key
/// (from `seed`). Returns its key.
pub fn restore_custom(custom: &mut Vec<Custom>, favs: &mut Vec<String>, mut c: Custom, at: usize, fav_at: Option<usize>, seed: u64) -> String {
    if !valid_key(&c.key) || custom.iter().any(|x| x.key == c.key) {
        c.key = new_key(custom, seed);
    }
    let key = c.key.clone();
    custom.insert(at.min(custom.len()), c);
    if let Some(f) = fav_at {
        let id = format!("{CUSTOM_ID}:{key}");
        if !favs.contains(&id) {
            favs.insert(f.min(favs.len()), id);
        }
    }
    key
}

// ---------- blanks ----------

/// The byte ranges of the blanks to fill in a snippet: "<branch>", "<user:pass>"… Not a generic
/// type ("Vec<i32>"), a named regex group ("(?<year>…"), a URL or HTML.
fn blanks(code: &str) -> Vec<Range<usize>> {
    let mut out = Vec::new();
    if code.contains("</") {
        return out;
    }
    let mut at = 0;
    while let Some(i) = code[at..].find('<').map(|i| at + i) {
        at = i + 1;
        if code[..i].chars().next_back().is_some_and(|c| c.is_alphanumeric() || matches!(c, '_' | '?' | '<')) {
            continue;
        }
        let Some(j) = code[at..].find('>').map(|j| at + j) else { break };
        let name = &code[at..j];
        if name.chars().next().is_some_and(char::is_lowercase) && name.chars().all(|c| c.is_alphanumeric() || matches!(c, '_' | '-' | ':' | '(' | ')' | '.')) {
            out.push(i..j + 1);
            at = j + 1;
        }
    }
    out
}

/// The names of the blanks, each once, in the order they appear.
pub fn blank_names(code: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for r in blanks(code) {
        let name = &code[r.start + 1..r.end - 1];
        if !out.iter().any(|x| x == name) {
            out.push(name.to_string());
        }
    }
    out
}

/// The snippet with its blanks replaced; one left empty stays as it was.
pub fn fill_blanks(code: &str, values: &[(String, String)]) -> String {
    let mut out = String::new();
    let mut at = 0;
    for r in blanks(code) {
        let name = &code[r.start + 1..r.end - 1];
        out.push_str(&code[at..r.start]);
        match values.iter().find(|v| v.0 == name && !v.1.trim().is_empty()) {
            Some(v) => out.push_str(v.1.trim()),
            None => out.push_str(&code[r.clone()]),
        }
        at = r.end;
    }
    out.push_str(&code[at..]);
    out
}

// ---------- search ----------

/// Lower case without accents or Vietnamese marks ("Nhánh" and "nhanh" match).
pub fn fold(s: &str) -> String {
    s.chars().filter(|c| !is_mark(*c)).map(crate::palette::fold).collect()
}

fn is_mark(c: char) -> bool {
    ('\u{300}'..='\u{36f}').contains(&c)
}

/// The search words of a query, folded.
pub fn words(q: &str) -> Vec<String> {
    fold(q).split_whitespace().map(str::to_string).collect()
}

/// Everything a query is matched against: the snippet, the description in Vietnamese and in the
/// current language, the sheet's name and the entry's key.
fn haystack(s: &Sheet, e: &Entry) -> String {
    fold(&format!("{}\n{}\n{}\n{}\n{}\n{}", e.code, e.desc, t(e.desc), s.name, t(s.name), e.key))
}

fn custom_haystack(c: &Custom) -> String {
    fold(&format!("{}\n{}\n{}\n{}\n{}", c.code, c.desc, CUSTOM_NAME, t(CUSTOM_NAME), CUSTOM_ID))
}

/// The entries matching every word of the query, grouped by sheet in sheet order (the user's own
/// last); within a sheet the entries whose snippet holds every word come first. An empty query
/// matches nothing.
pub fn search(query: &str, custom: &[Custom]) -> Vec<(usize, usize)> {
    let ws = words(query);
    if ws.is_empty() {
        return Vec::new();
    }
    let all = |code: &str| {
        let c = fold(code);
        ws.iter().all(|w| c.contains(w.as_str()))
    };
    let mut out = Vec::new();
    for (si, s) in SHEETS.iter().enumerate() {
        let mut hits: Vec<(bool, usize)> = s
            .entries
            .iter()
            .enumerate()
            .filter(|(_, e)| {
                let hay = haystack(s, e);
                ws.iter().all(|w| hay.contains(w.as_str()))
            })
            .map(|(ei, e)| (all(e.code), ei))
            .collect();
        hits.sort_by_key(|h| !h.0);
        out.extend(hits.into_iter().map(|h| (si, h.1)));
    }
    let mut hits: Vec<(bool, usize)> = custom
        .iter()
        .enumerate()
        .filter(|(_, c)| {
            let hay = custom_haystack(c);
            ws.iter().all(|w| hay.contains(w.as_str()))
        })
        .map(|(ei, c)| (all(&c.code), ei))
        .collect();
    hits.sort_by_key(|h| !h.0);
    out.extend(hits.into_iter().map(|h| (custom_si(), h.1)));
    out
}

/// The byte ranges of `text` where a search word matches, ignoring case and marks like the
/// search does; overlapping and touching matches are merged.
pub fn highlight_ranges(text: &str, ws: &[String]) -> Vec<Range<usize>> {
    // One folded char per char of the text, and the bytes it covers (with its combining marks).
    let mut chars: Vec<char> = Vec::new();
    let mut spans: Vec<(usize, usize)> = Vec::new();
    for (b, c) in text.char_indices() {
        let end = b + c.len_utf8();
        if is_mark(c) {
            if let Some(l) = spans.last_mut() {
                l.1 = end;
            }
            continue;
        }
        chars.push(crate::palette::fold(c));
        spans.push((b, end));
    }
    let mut on = vec![false; chars.len()];
    for w in ws {
        let wc: Vec<char> = w.chars().collect();
        if wc.is_empty() || wc.len() > chars.len() {
            continue;
        }
        for i in 0..=chars.len() - wc.len() {
            if chars[i..i + wc.len()] == wc[..] {
                on[i..i + wc.len()].fill(true);
            }
        }
    }
    let mut out = Vec::new();
    let mut i = 0;
    while i < on.len() {
        if on[i] {
            let s = i;
            while i < on.len() && on[i] {
                i += 1;
            }
            out.push(spans[s].0..spans[i - 1].1);
        } else {
            i += 1;
        }
    }
    out
}

/// `0..len` cut wherever a search match or a blank starts or ends: (part, matches, is a blank).
/// Both lists are in order and do not overlap themselves.
fn parts(len: usize, hits: &[Range<usize>], blanks: &[Range<usize>]) -> Vec<(Range<usize>, bool, bool)> {
    let mut cuts: Vec<usize> = hits.iter().chain(blanks).flat_map(|r| [r.start, r.end]).chain([0, len]).filter(|c| *c <= len).collect();
    cuts.sort_unstable();
    cuts.dedup();
    let within = |list: &[Range<usize>], at: usize| list.iter().any(|r| r.contains(&at));
    cuts.windows(2).map(|w| (w[0]..w[1], within(hits, w[0]), within(blanks, w[0]))).collect()
}

/// A text laid out with the search matches on a highlight background and its blanks in their own
/// colour.
#[allow(clippy::too_many_arguments)]
fn hl_job(text: &str, ws: &[String], blanks: &[Range<usize>], font: egui::FontId, color: Color32, blank: Color32, hl: Color32, wrap: f32) -> egui::text::LayoutJob {
    let mut job = egui::text::LayoutJob::default();
    job.wrap.max_width = wrap;
    let fmt = |on: bool, is_blank: bool| egui::TextFormat { font_id: font.clone(), color: if is_blank { blank } else { color }, background: if on { hl } else { Color32::TRANSPARENT }, ..Default::default() };
    if text.is_empty() {
        job.append("", 0.0, fmt(false, false));
    }
    for (r, on, is_blank) in parts(text.len(), &highlight_ranges(text, ws), blanks) {
        job.append(&text[r], 0.0, fmt(on, is_blank));
    }
    job
}

/// Which sheet is shown.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Pick {
    Favorites,
    /// The entries copied last, newest first.
    Recent,
    Custom,
    Sheet(usize),
}

/// The entries to list: the search results when there is a query, else the picked sheet (the
/// favourites in the order they were starred, unknown ids skipped).
pub fn view(pick: Pick, query: &str, favs: &[String], custom: &[Custom]) -> Vec<(usize, usize)> {
    if !words(query).is_empty() {
        return search(query, custom);
    }
    match pick {
        Pick::Favorites => favs.iter().filter_map(|id| find(id, custom)).collect(),
        Pick::Custom => (0..custom.len()).map(|ei| (custom_si(), ei)).collect(),
        // Listed from the page's own history (see `recent_view`).
        Pick::Recent => Vec::new(),
        Pick::Sheet(si) => SHEETS.get(si).map_or(Vec::new(), |s| (0..s.entries.len()).map(|ei| (si, ei)).collect()),
    }
}

/// How many copied entries "Gần đây" keeps.
pub const RECENT_MAX: usize = 30;

/// Puts `id` first in the history of copied entries (once), keeping at most `cap` of them.
pub fn push_recent(recent: &mut Vec<String>, id: &str, cap: usize) {
    recent.retain(|r| r != id);
    recent.insert(0, id.to_string());
    recent.truncate(cap);
}

/// The "Gần đây" list: the copied entries that still exist, newest first.
pub fn recent_view(recent: &[String], custom: &[Custom]) -> Vec<(usize, usize)> {
    recent.iter().filter_map(|id| find(id, custom)).collect()
}

/// Stars or unstars an entry; returns whether it is now a favourite.
pub fn toggle(favs: &mut Vec<String>, id: &str) -> bool {
    if let Some(i) = favs.iter().position(|f| f == id) {
        favs.remove(i);
        false
    } else {
        favs.push(id.to_string());
        true
    }
}

/// The first line of a snippet, shortened for a toast.
fn short(code: &str) -> String {
    let line = code.lines().next().unwrap_or("").trim();
    let mut s: String = line.chars().take(60).collect();
    if line.chars().count() > 60 || code.lines().nth(1).is_some() {
        s.push('…');
    }
    s
}

// ---------- persistence ----------

#[derive(Serialize, Deserialize, Default, Debug, PartialEq)]
#[serde(default)]
pub struct Saved {
    pub version: u32,
    /// Entry ids, in the order they were starred. Ids no longer in the data are kept, so a newer
    /// version's entries survive a round trip through an older one.
    pub favorites: Vec<String>,
    /// The sheet open last ("fav" for the favourites, "custom" for the user's own).
    pub sheet: String,
    /// The user's own entries.
    pub custom: Vec<Custom>,
    /// Ids of the entries copied last, newest first ("Gần đây").
    pub recent: Vec<String>,
}

pub fn to_json(s: &Saved) -> String {
    serde_json::to_string_pretty(s).unwrap_or_default()
}

pub fn from_json(text: &str) -> Result<Saved, String> {
    serde_json::from_str(text.trim_start_matches('\u{feff}')).map(tidy).map_err(|e| e.to_string())
}

/// Cleans a loaded file: favourites unique and non-empty, custom entries with code and unique keys.
fn tidy(mut s: Saved) -> Saved {
    let mut seen = std::collections::HashSet::new();
    s.favorites.retain(|f| !f.trim().is_empty() && seen.insert(f.clone()));
    let mut seen = std::collections::HashSet::new();
    s.recent.retain(|f| !f.trim().is_empty() && seen.insert(f.clone()));
    s.recent.truncate(RECENT_MAX);
    // A hand-edited file: no empty snippets, every key present and unique. A new key never takes
    // one a later entry already has (its star would move to the wrong entry).
    let taken: std::collections::HashSet<String> = s.custom.iter().filter(|c| valid_key(&c.key)).map(|c| c.key.clone()).collect();
    let mut keys = std::collections::HashSet::new();
    let mut custom = Vec::new();
    for (i, mut c) in std::mem::take(&mut s.custom).into_iter().enumerate() {
        if c.code.trim().is_empty() {
            continue;
        }
        if !valid_key(&c.key) || keys.contains(&c.key) {
            c.key = free_key(i as u64, |k| taken.contains(k) || keys.contains(k));
        }
        keys.insert(c.key.clone());
        custom.push(c);
    }
    s.custom = custom;
    s
}

fn valid_key(k: &str) -> bool {
    !k.trim().is_empty() && !k.contains(':')
}

fn data_path() -> PathBuf {
    devsuite_server::default_data_dir().join("native-tb-cheat.json")
}

fn shot() -> bool {
    std::env::var_os("DEVSUITE_NATIVE_SHOT").is_some()
}

/// Saves run on their own thread; a write overtaken by a newer one is dropped.
static SAVE_SEQ: AtomicU64 = AtomicU64::new(0);
static SAVE_LOCK: Mutex<u64> = Mutex::new(0);

/// `result` gets how the write went (nothing when a newer save overtook it).
fn save_in_background(path: PathBuf, text: String, result: Arc<Mutex<Option<Result<(), String>>>>) {
    let seq = SAVE_SEQ.fetch_add(1, Ordering::SeqCst) + 1;
    std::thread::spawn(move || {
        if let Some(r) = write_in_turn(seq, &path, &text) {
            *result.lock().unwrap_or_else(|e| e.into_inner()) = Some(r);
        }
    });
}

/// Writes save number `seq` unless a newer one was written already (`None` then).
fn write_in_turn(seq: u64, path: &std::path::Path, text: &str) -> Option<Result<(), String>> {
    let mut last = SAVE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    if seq <= *last {
        return None;
    }
    *last = seq;
    Some(crate::theme::write_atomic(path, text))
}

/// Writes now, after any save already running, so an older background save can no longer land
/// after this one.
fn save_blocking(path: &std::path::Path, text: &str) -> Result<(), String> {
    let seq = SAVE_SEQ.fetch_add(1, Ordering::SeqCst) + 1;
    write_in_turn(seq, path, text).unwrap_or(Ok(()))
}

fn now_seed() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
}

// ---------- state ----------

#[derive(Clone, PartialEq)]
struct ViewKey {
    pick: Pick,
    query: String,
    fav_rev: u64,
    custom_rev: u64,
    recent_rev: u64,
    english: bool,
    only: Option<usize>,
}

/// The dialog that fills the blanks of a snippet before copying it.
struct Fill {
    id: String,
    code: String,
    /// (blank, value typed)
    values: Vec<(String, String)>,
    focus: bool,
}

/// The add / edit form for one of the user's entries.
struct Editor {
    /// None for a new entry.
    key: Option<String>,
    code: String,
    desc: String,
    focus: bool,
}

pub struct State {
    loaded: bool,
    pick: Pick,
    query: String,
    favs: Vec<String>,
    /// Bumped when the favourites change.
    fav_rev: u64,
    custom: Vec<Custom>,
    /// Bumped when the user's entries change.
    custom_rev: u64,
    editor: Option<Editor>,
    /// The key of the user's entry waiting for the delete confirmation.
    confirm_del: Option<String>,
    view_key: Option<ViewKey>,
    view: Vec<(usize, usize)>,
    /// Search matches per sheet (the user's own last), whatever `only` is.
    counts: Vec<usize>,
    /// While searching: only the results of this sheet are listed.
    only: Option<usize>,
    fill: Option<Fill>,
    /// What was typed for each blank, offered again next time (this run only).
    filled: std::collections::HashMap<String, String>,
    /// The highlighted entry, by id (kept while the list changes around it).
    selected: Option<String>,
    scroll_to_sel: bool,
    focus_search: bool,
    /// The entry copied last and when (egui time), for the check mark.
    copied: Option<(String, f64)>,
    /// Ids of the favourites file that are not in this version's data, kept on save.
    unknown_favs: Vec<String>,
    /// How the last background save went.
    save_err: Arc<Mutex<Option<Result<(), String>>>>,
    /// The last save failed; it is tried again at this egui time (and when the page closes).
    retry_at: Option<f64>,
    /// A save was started this session: the page writes once more when it closes.
    sent: bool,
    /// The entry of the user's own deleted last, its index, its place in the favourites (if it
    /// was starred) and until when (egui time) the undo bar shows.
    undo: Option<(Custom, usize, Option<usize>, f64)>,
    pending_toast: Option<(kit::Kind, String)>,
    /// The data file exists but could not be read: saving would replace the user's entries.
    save_blocked: bool,
    /// A copy of the damaged data file was kept (so "Ghi đè" needs no new one).
    bad_copy: bool,
    /// Ids of the entries copied last, newest first.
    recent: Vec<String>,
    recent_rev: u64,
}

impl Default for State {
    fn default() -> Self {
        State {
            loaded: false,
            pick: Pick::Sheet(0),
            query: String::new(),
            favs: Vec::new(),
            fav_rev: 0,
            custom: Vec::new(),
            custom_rev: 0,
            editor: None,
            confirm_del: None,
            view_key: None,
            view: Vec::new(),
            counts: vec![0; SHEETS.len() + 1],
            only: None,
            fill: None,
            filled: Default::default(),
            selected: None,
            scroll_to_sel: false,
            focus_search: false,
            copied: None,
            unknown_favs: Vec::new(),
            save_err: Arc::new(Mutex::new(None)),
            retry_at: None,
            sent: false,
            undo: None,
            pending_toast: None,
            save_blocked: false,
            bad_copy: false,
            recent: Vec::new(),
            recent_rev: 0,
        }
    }
}

impl Drop for State {
    fn drop(&mut self) {
        // A failed or still running save must not be the last word: write the current state once
        // more, after any background save (an older one can no longer land after this).
        if self.sent && !self.save_blocked && !shot() {
            let _ = save_blocking(&data_path(), &self.saved_text());
        }
    }
}

/// The star of the favourites.
const STAR: Color32 = Color32::from_rgb(0xe8, 0xa3, 0x17);

/// The background of a search match.
fn hl_color(p: &Palette) -> Color32 {
    if p.dark { Color32::from_rgba_unmultiplied(0xe8, 0xa3, 0x17, 80) } else { Color32::from_rgba_unmultiplied(0xff, 0xcc, 0x33, 120) }
}

impl State {
    fn load(&mut self) {
        self.loaded = true;
        // Screenshots show the built-in state, never the user's favourites; a run with its own
        // data folder may show that folder's, and any search.
        if shot() {
            if let Ok(q) = std::env::var("DEVSUITE_NATIVE_CHEAT_QUERY") {
                self.query = q;
            }
            if std::env::var_os("DEVSUITE_NATIVE_DATA_DIR").is_none_or(|d| d.is_empty()) {
                return;
            }
        }
        // A file that cannot be read (locked, not UTF-8…) or parsed is kept (a broken one is
        // copied to `.bad-<ms>`) and never saved over in this run.
        let k = crate::theme::load_or_keep::<Saved>(&data_path(), !cfg!(test) && !shot());
        self.save_blocked = k.blocked;
        self.bad_copy = k.copy.is_some();
        self.pending_toast = k.problem.map(|m| (kit::Kind::Error, m));
        if k.blocked {
            return;
        }
        self.apply(k.value, true);
        if shot() {
            self.shot_state();
        }
    }

    /// Screenshots only: DEVSUITE_NATIVE_CHEAT_OPEN opens a dialog or form: "new", "edit" (the
    /// first own entry), "delete" (the same), "fill:<entry id>" or "only:<sheet id>".
    fn shot_state(&mut self) {
        let Ok(what) = std::env::var("DEVSUITE_NATIVE_CHEAT_OPEN") else { return };
        match what.split_once(':').unwrap_or((what.as_str(), "")) {
            ("new", _) => {
                self.pick = Pick::Custom;
                self.editor = Some(Editor { key: None, code: "kubectl logs -f deploy/<name> -n staging".into(), desc: "Log bản thử nghiệm".into(), focus: true });
            }
            ("edit", _) => self.start_edit(0),
            ("delete", _) => self.confirm_del = self.custom.first().map(|c| c.key.clone()),
            ("fill", id) => {
                if let Some((si, ei)) = find(id, &self.custom) {
                    self.open_fill(si, ei);
                }
            }
            ("only", id) => self.only = SHEETS.iter().position(|s| s.id == id),
            _ => {}
        }
    }

    /// Takes over what the data file holds (and the sheet open last, with `pick`).
    fn apply(&mut self, s: Saved, pick: bool) {
        let s = tidy(s);
        self.recent = s.recent;
        self.custom = s.custom;
        let custom = &self.custom;
        let (known, unknown): (Vec<String>, Vec<String>) = s.favorites.into_iter().partition(|f| find(f, custom).is_some());
        self.favs = known;
        self.unknown_favs = unknown;
        self.fav_rev += 1;
        self.custom_rev += 1;
        self.recent_rev += 1;
        if !pick {
            return;
        }
        self.pick = match s.sheet.as_str() {
            "fav" => Pick::Favorites,
            "recent" => Pick::Recent,
            CUSTOM_ID => Pick::Custom,
            id => SHEETS.iter().position(|x| x.id == id).map_or(Pick::Sheet(0), Pick::Sheet),
        };
    }

    /// The data file's text for the current state.
    fn saved_text(&self) -> String {
        let sheet = match self.pick {
            Pick::Favorites => "fav".to_string(),
            Pick::Recent => "recent".to_string(),
            Pick::Custom => CUSTOM_ID.to_string(),
            Pick::Sheet(si) => SHEETS.get(si).map_or("", |s| s.id).to_string(),
        };
        let mut favorites = self.favs.clone();
        favorites.extend(self.unknown_favs.iter().cloned());
        to_json(&Saved { version: 2, favorites, sheet, custom: self.custom.clone(), recent: self.recent.clone() })
    }

    /// Reads the data file again (after the user fixed or unlocked it). What was added while it
    /// could not be read is kept: the user's new entries are merged in, stars and history of the
    /// built-in entries too.
    fn reload(&mut self, ctx: &egui::Context) {
        let k = crate::theme::load_or_keep::<Saved>(&data_path(), !self.bad_copy && !cfg!(test));
        self.bad_copy |= k.copy.is_some();
        if k.blocked {
            kit::toast(ctx, kit::Kind::Error, k.problem.unwrap_or_default());
            return;
        }
        let (mine, favs, recent) = (std::mem::take(&mut self.custom), std::mem::take(&mut self.favs), std::mem::take(&mut self.recent));
        self.apply(k.value, false);
        merge_custom(&mut self.custom, mine, now_seed());
        // The user's own entries were renumbered by the merge: only built-in ids carry over.
        let builtin = |id: &String| !id.starts_with(&format!("{CUSTOM_ID}:")) && find(id, &[]).is_some();
        for f in favs.into_iter().filter(builtin) {
            if !self.favs.contains(&f) {
                self.favs.push(f);
            }
        }
        for r in recent.into_iter().rev().filter(builtin) {
            if !self.recent.contains(&r) {
                push_recent(&mut self.recent, &r, RECENT_MAX);
            }
        }
        self.save_blocked = false;
        self.save();
        kit::toast(ctx, kit::Kind::Ok, t("Đã đọc lại"));
    }

    /// Writes the current state over a data file that could not be read, after keeping a copy of
    /// it (nothing is written when no copy can be made).
    fn overwrite(&mut self, ctx: &egui::Context) {
        if !self.bad_copy && !cfg!(test) {
            match crate::tb_notes::copy_aside(&data_path()) {
                Ok(_) => self.bad_copy = true,
                Err(e) => {
                    kit::toast(ctx, kit::Kind::Error, tf(format!("Không tạo được bản sao của tệp cũ nên chưa ghi đè: {}", e)));
                    return;
                }
            }
        }
        self.save_blocked = false;
        self.save();
        kit::toast(ctx, kit::Kind::Ok, t("Đã lưu"));
    }

    /// Above the list while the data file cannot be written: why, and the two ways out.
    fn blocked_bar(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let ctx = ui.ctx().clone();
        let (mut reload, mut over) = (false, false);
        egui::Frame::new().fill(kit::warn_text(p).gamma_multiply(0.12)).stroke(Stroke::new(1.0, kit::warn_text(p).gamma_multiply(0.5))).inner_margin(egui::Margin::symmetric(10, 6)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                ui.spacing_mut().interact_size.y = 30.0;
                crate::icons::show(ui, "alert", 15.0, kit::warn_text(p));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    over = kit::btn(ui, p, "save", t("Ghi đè")).on_hover_text(t("Lưu trạng thái hiện tại đè lên tệp (bản gốc được sao lưu trước)")).clicked();
                    reload = kit::btn(ui, p, "refresh", t("Đọc lại")).on_hover_text(t("Đọc lại tệp sau khi đã sửa; mục bạn thêm lúc này được giữ")).clicked();
                    ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                        let msg = t("Không đọc được tệp lưu của trang này nên thay đổi (yêu thích, mục riêng) chưa được lưu.");
                        let shown = kit::elide(ui, msg, ui.available_width(), 12.5);
                        let r = ui.label(RichText::new(&shown).size(12.5).color(p.fg));
                        if shown != msg {
                            r.on_hover_text(msg);
                        }
                    });
                });
            });
        });
        if reload {
            self.reload(&ctx);
        } else if over {
            self.overwrite(&ctx);
        }
    }

    fn save(&mut self) {
        if shot() || self.save_blocked {
            return;
        }
        save_in_background(data_path(), self.saved_text(), self.save_err.clone());
        self.sent = true;
        self.retry_at = None;
    }

    /// Reads how the last save went; a failed one is tried again a few seconds later.
    fn save_tick(&mut self, ctx: &egui::Context, now: f64) {
        let r = self.save_err.lock().unwrap_or_else(|e| e.into_inner()).take();
        match r {
            Some(Ok(())) => self.retry_at = None,
            Some(Err(e)) => {
                // Shown once per run of failures.
                if self.retry_at.is_none() {
                    kit::toast(ctx, kit::Kind::Error, tf(format!("Không lưu được danh sách yêu thích: {}", e)));
                }
                self.retry_at = Some(now + 4.0);
            }
            None => {}
        }
        if let Some(at) = self.retry_at {
            if now >= at {
                // Saving can be off (a file that could not be read): then stop retrying.
                let can = !shot() && !self.save_blocked;
                self.save();
                // Keep the failure state until the new result is in (no second toast).
                self.retry_at = can.then_some(f64::INFINITY);
                ctx.request_repaint_after(std::time::Duration::from_millis(300));
            } else {
                ctx.request_repaint_after(std::time::Duration::from_secs_f64((at - now).clamp(0.05, 5.0)));
            }
        }
    }

    fn refresh_view(&mut self) {
        // The sheet filter belongs to one search.
        if self.view_key.as_ref().is_some_and(|k| k.query != self.query) {
            self.only = None;
        }
        let key = ViewKey { only: self.only, pick: self.pick, query: self.query.clone(), fav_rev: self.fav_rev, custom_rev: self.custom_rev, recent_rev: self.recent_rev, english: crate::i18n::english() };
        if self.view_key.as_ref() == Some(&key) {
            return;
        }
        let query_changed = self.view_key.as_ref().is_none_or(|k| k.query != key.query || k.pick != key.pick || k.only != key.only);
        self.view = if self.pick == Pick::Recent && words(&self.query).is_empty() { recent_view(&self.recent, &self.custom) } else { view(self.pick, &self.query, &self.favs, &self.custom) };
        self.counts = vec![0; SHEETS.len() + 1];
        for &(si, _) in &self.view {
            self.counts[si] += 1;
        }
        // Nothing left in that sheet (an own entry deleted): every result again.
        if let Some(only) = self.only.filter(|&o| !words(&self.query).is_empty() && self.counts[o] > 0) {
            self.view.retain(|x| x.0 == only);
        }
        self.view_key = Some(key);
        // A new search or sheet starts at its first entry; otherwise the selection stays if it is
        // still listed.
        let custom = &self.custom;
        let listed = |id: &String| self.view.iter().any(|&(si, ei)| id_at(custom, si, ei) == *id);
        if query_changed && !words(&self.query).is_empty() {
            self.selected = self.view.first().map(|&(si, ei)| id_at(custom, si, ei));
        } else if query_changed || !self.selected.as_ref().is_some_and(listed) {
            self.selected = None;
        }
    }

    fn open(&mut self, pick: Pick) {
        if self.pick != pick || !self.query.is_empty() {
            self.pick = pick;
            self.query.clear();
            self.save();
        }
    }

    fn toggle_fav(&mut self, ctx: &egui::Context, si: usize, ei: usize) {
        let Some(id) = item(&self.custom, si, ei).map(|x| x.id) else { return };
        let on = toggle(&mut self.favs, &id);
        self.fav_rev += 1;
        self.save();
        let msg = if on { t("Đã thêm vào Yêu thích") } else { t("Đã bỏ khỏi Yêu thích") };
        kit::toast(ctx, kit::Kind::Info, msg);
    }

    fn copy(&mut self, ctx: &egui::Context, si: usize, ei: usize, now: f64) {
        let Some((id, code)) = item(&self.custom, si, ei).map(|it| (it.id, it.code.to_string())) else { return };
        self.copy_as(ctx, id, code, now);
    }

    /// Copies `code`, the text of entry `id` (as it is, or with its blanks filled).
    fn copy_as(&mut self, ctx: &egui::Context, id: String, code: String, now: f64) {
        kit::toast(ctx, kit::Kind::Ok, tf(format!("Đã sao chép: {}", short(&code))));
        ctx.copy_text(code);
        self.copied = Some((id.clone(), now));
        push_recent(&mut self.recent, &id, RECENT_MAX);
        // The "Gần đây" list is not re-ordered under the pointer while it is open.
        if self.pick != Pick::Recent {
            self.recent_rev += 1;
        }
        self.selected = Some(id);
        self.save();
    }

    /// Opens the dialog that fills an entry's blanks; false when it has none.
    fn open_fill(&mut self, si: usize, ei: usize) -> bool {
        let Some((id, code)) = item(&self.custom, si, ei).map(|it| (it.id, it.code.to_string())) else { return false };
        let values: Vec<(String, String)> = blank_names(&code).into_iter().map(|n| (n.clone(), self.filled.get(&n).cloned().unwrap_or_default())).collect();
        if values.is_empty() {
            return false;
        }
        self.selected = Some(id.clone());
        self.fill = Some(Fill { id, code, values, focus: true });
        true
    }

    /// A field for each blank of the snippet, and what will be copied.
    fn fill_dialog(&mut self, ctx: &egui::Context, p: &Palette, now: f64) {
        let Some(f) = &mut self.fill else { return };
        let (mut copy, mut close) = (false, false);
        let r = egui::Modal::new(egui::Id::NULL.with("tb-cheat-fill")).frame(egui::Frame::new().fill(p.bg).stroke(Stroke::new(1.0, p.border)).corner_radius(10).inner_margin(18)).show(ctx, |ui| {
            ui.set_width(440.0);
            ui.label(RichText::new(t("Điền chỗ trống rồi chép")).size(15.0).family(crate::theme::semibold()).color(p.fg));
            ui.add_space(8.0);
            let mut entered = false;
            for (i, (name, value)) in f.values.iter_mut().enumerate() {
                ui.label(RichText::new(name.as_str()).size(12.0).color(p.fg2));
                let r = ui.add(egui::TextEdit::singleline(value).id(egui::Id::NULL.with(("tb-cheat-fill", i))).font(egui::TextStyle::Monospace).desired_width(f32::INFINITY).min_size(Vec2::new(0.0, 30.0)).align(egui::Align2::LEFT_CENTER));
                if i == 0 && f.focus {
                    r.request_focus();
                }
                entered |= r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                ui.add_space(4.0);
            }
            f.focus = false;
            ui.add_space(4.0);
            egui::Frame::new().fill(p.bg2).stroke(Stroke::new(1.0, p.border)).corner_radius(6).inner_margin(egui::Margin::symmetric(10, 8)).show(ui, |ui| {
                ui.set_width(ui.available_width());
                // What is still blank stands out as in the list.
                let text = fill_blanks(&f.code, &f.values);
                let hole_c = crate::theme::readable(p.accent, p.bg2, p.fg, 4.5);
                ui.add(egui::Label::new(hl_job(&text, &[], &blanks(&text), egui::FontId::monospace(12.5), p.fg, hole_c, Color32::TRANSPARENT, ui.available_width())).wrap());
            });
            ui.add_space(12.0);
            ui.horizontal(|ui| {
                ui.spacing_mut().interact_size.y = 30.0;
                copy = kit::primary_btn(ui, p, "copy", t("Sao chép")).on_hover_text("Enter").clicked() || entered;
                close = kit::btn(ui, p, "close", t("Huỷ")).on_hover_text("Esc").clicked();
            });
        });
        close |= r.should_close();
        if copy {
            if let Some(f) = self.fill.take() {
                let code = fill_blanks(&f.code, &f.values);
                self.filled.extend(f.values);
                self.copy_as(ctx, f.id, code, now);
            }
        } else if close {
            self.fill = None;
        }
    }

    fn sel_pos(&self) -> Option<usize> {
        let id = self.selected.as_ref()?;
        self.view.iter().position(|&(si, ei)| id_at(&self.custom, si, ei) == *id)
    }

    /// False (and the open form keeps its text and takes the focus) when the form holds unsaved
    /// text: a new form must never silently replace it.
    fn form_free(&mut self) -> bool {
        let Some(ed) = &mut self.editor else { return true };
        if !form_dirty(&self.custom, ed.key.as_deref(), &ed.code, &ed.desc) {
            return true;
        }
        ed.focus = true;
        self.pending_toast = Some((kit::Kind::Info, t("Lưu hoặc huỷ mục đang soạn trước").to_string()));
        false
    }

    /// Opens the form for a new entry of the user's own.
    fn start_new(&mut self) {
        if !self.form_free() {
            return;
        }
        self.editor = Some(Editor { key: None, code: String::new(), desc: String::new(), focus: true });
        if self.pick != Pick::Custom || !self.query.is_empty() {
            self.open(Pick::Custom);
        }
    }

    fn start_edit(&mut self, ei: usize) {
        if !self.form_free() {
            return;
        }
        if let Some(c) = self.custom.get(ei) {
            self.editor = Some(Editor { key: Some(c.key.clone()), code: c.code.clone(), desc: c.desc.clone(), focus: true });
        }
    }

    fn commit_editor(&mut self, ctx: &egui::Context) {
        let Some(ed) = &self.editor else { return };
        match upsert(&mut self.custom, ed.key.as_deref(), &ed.code, &ed.desc, now_seed()) {
            Ok(key) => {
                let msg = if ed.key.is_some() { t("Đã lưu thay đổi") } else { t("Đã thêm mục riêng") };
                self.editor = None;
                self.custom_rev += 1;
                self.selected = Some(format!("{CUSTOM_ID}:{key}"));
                self.scroll_to_sel = true;
                self.save();
                kit::toast(ctx, kit::Kind::Ok, msg);
            }
            Err(e) => kit::toast(ctx, kit::Kind::Error, t(e)),
        }
    }

    fn delete_custom(&mut self, ctx: &egui::Context, key: &str) {
        let n = self.favs.len();
        let at = self.custom.iter().position(|c| c.key == key);
        let fav_at = self.favs.iter().position(|f| *f == format!("{CUSTOM_ID}:{key}"));
        if let Some(c) = at.map(|i| self.custom[i].clone()) {
            let until = ctx.input(|i| i.time) + crate::tb_notes::UNDO_SECS;
            self.undo = Some((c, at.unwrap_or(0), fav_at, until));
        }
        if remove_custom(&mut self.custom, &mut self.favs, key) {
            self.custom_rev += 1;
            if self.favs.len() != n {
                self.fav_rev += 1;
            }
            if self.editor.as_ref().is_some_and(|e| e.key.as_deref() == Some(key)) {
                self.editor = None;
            }
            self.save();
        }
    }

    /// Puts the entry deleted last back where it was, with its star.
    fn undo_delete(&mut self, ctx: &egui::Context) {
        let Some((c, at, fav_at, _)) = self.undo.take() else { return };
        let key = restore_custom(&mut self.custom, &mut self.favs, c, at, fav_at, now_seed());
        self.custom_rev += 1;
        self.fav_rev += 1;
        self.selected = Some(format!("{CUSTOM_ID}:{key}"));
        self.scroll_to_sel = true;
        self.save();
        kit::toast(ctx, kit::Kind::Ok, t("Đã khôi phục"));
    }

    /// Opens the add form filled with an entry, to keep an edited copy under "Của tôi".
    fn copy_to_mine(&mut self, si: usize, ei: usize) {
        let Some(it) = item(&self.custom, si, ei) else { return };
        let (code, desc) = (it.code.to_string(), it.desc);
        if !self.form_free() {
            return;
        }
        self.start_new();
        if let Some(ed) = &mut self.editor {
            ed.code = code;
            ed.desc = desc;
        }
    }

    /// Saves the user's entries to a JSON file the user picks.
    fn export_custom(&mut self, ctx: &egui::Context) {
        let name = format!("devsuite-cheat-{}.json", chrono::Local::now().format("%Y%m%d"));
        let Some(path) = rfd::FileDialog::new().set_title(t("Xuất mục riêng")).set_file_name(name).add_filter("JSON", &["json"]).save_file() else { return };
        match crate::theme::write_atomic(&path, &export_json(&self.custom)) {
            Ok(()) => kit::toast(ctx, kit::Kind::Ok, tf(format!("Đã xuất {} mục riêng", self.custom.len()))),
            Err(e) => kit::toast(ctx, kit::Kind::Error, tf(format!("Không lưu được tệp: {}", e))),
        }
    }

    /// Adds the entries of a JSON file (an export, or a list of {code, desc}); same ones are skipped.
    fn import_custom(&mut self, ctx: &egui::Context) {
        let Some(path) = rfd::FileDialog::new().set_title(t("Nhập mục riêng")).add_filter("JSON", &["json"]).pick_file() else { return };
        let read = std::fs::read_to_string(&path).map_err(|e| e.to_string()).and_then(|text| parse_import(&text));
        match read {
            Ok(list) => {
                let n = list.len();
                let added = merge_custom(&mut self.custom, list, now_seed());
                if added > 0 {
                    self.custom_rev += 1;
                    self.save();
                }
                kit::toast(ctx, kit::Kind::Ok, tf(format!("Đã nhập {} mục mới ({} mục đã có hoặc trống bị bỏ qua)", added, n - added)));
                self.open(Pick::Custom);
            }
            Err(e) => kit::toast(ctx, kit::Kind::Error, tf(format!("Không đọc được tệp nhập: {}", e))),
        }
    }

    pub fn ui(&mut self, ui: &mut egui::Ui, p: &Palette) {
        if !self.loaded {
            self.load();
        }
        let ctx = ui.ctx().clone();
        let now = ui.input(|i| i.time);
        self.save_tick(&ctx, now);
        let page = ui.max_rect();
        if let Some((_, at)) = &self.copied {
            if now - at > 1.5 {
                self.copied = None;
            } else {
                ctx.request_repaint_after(std::time::Duration::from_millis(200));
            }
        }
        let narrow = ui.available_width() < 600.0;
        // The filter is set and cleared in the sheet list, which a narrow page does not show.
        if narrow {
            self.only = None;
        }
        self.refresh_view();

        self.keys(&ctx, now);
        // No spacing under the band, so its border sits on its edge and the panes start at it.
        let gap = std::mem::replace(&mut ui.spacing_mut().item_spacing.y, 0.0);
        self.toolbar(ui, p, narrow);
        let y = ui.cursor().top();
        ui.painter().hline(ui.max_rect().x_range(), y - 0.5, Stroke::new(1.0, p.border));
        if self.save_blocked {
            self.blocked_bar(ui, p);
        }
        ui.spacing_mut().item_spacing.y = gap;

        if narrow {
            egui::CentralPanel::default().frame(egui::Frame::new().fill(p.bg).inner_margin(egui::Margin::symmetric(8, 8))).show(ui, |ui| self.entries(ui, p, now, true));
        } else {
            egui::Panel::left("tb-cheat-sheets")
                .resizable(true)
                .default_size(210.0)
                .size_range(170.0..=320.0)
                .frame(egui::Frame::new().fill(p.panel).inner_margin(egui::Margin::symmetric(0, 6)))
                .show(ui, |ui| self.sheets(ui, p));
            egui::CentralPanel::default().frame(egui::Frame::new().fill(p.bg).inner_margin(egui::Margin::symmetric(12, 10))).show(ui, |ui| self.entries(ui, p, now, false));
        }
        self.confirm_dialog(&ctx, p);
        self.fill_dialog(&ctx, p, now);
        let busy = self.confirm_del.is_some() || self.fill.is_some();
        if let Some((c, _, _, until)) = self.undo.as_mut().filter(|_| !busy) {
            let msg = tf(format!("Đã xoá mục riêng: {}", short(&c.code)));
            match crate::tb_notes::undo_bar(&ctx, p, page, "cheat", &msg, until) {
                crate::tb_notes::UndoAct::Undo => self.undo_delete(&ctx),
                crate::tb_notes::UndoAct::Close => self.undo = None,
                crate::tb_notes::UndoAct::Keep => {}
            }
        }
        // Last, so a message set this frame (a load problem, a form kept) shows now.
        if let Some((k, m)) = self.pending_toast.take() {
            kit::toast(&ctx, k, m);
        }
    }

    /// Asks before deleting one of the user's entries.
    fn confirm_dialog(&mut self, ctx: &egui::Context, p: &Palette) {
        let Some(key) = self.confirm_del.clone() else { return };
        let Some(c) = self.custom.iter().find(|c| c.key == key) else {
            self.confirm_del = None;
            return;
        };
        let what = short(&c.code);
        let mut close = false;
        let mut delete = false;
        let mut on_cancel = false;
        let r = egui::Modal::new(egui::Id::NULL.with("tb-cheat-confirm")).frame(egui::Frame::new().fill(p.bg).stroke(Stroke::new(1.0, p.border)).corner_radius(10).inner_margin(18)).show(ctx, |ui| {
            ui.set_width(380.0);
            ui.label(RichText::new(t("Xoá mục riêng?")).size(15.0).family(crate::theme::semibold()).color(p.fg));
            ui.add_space(6.0);
            ui.label(RichText::new(what).monospace().color(p.fg2));
            ui.add_space(4.0);
            ui.label(RichText::new(t("Hoàn tác được ngay sau khi xoá (Ctrl+Z).")).size(12.0).color(p.fg3));
            ui.add_space(12.0);
            ui.horizontal(|ui| {
                ui.spacing_mut().interact_size.y = 30.0;
                if kit::danger_btn(ui, p, "trash", t("Xoá")).clicked() {
                    delete = true;
                }
                let cancel = kit::btn(ui, p, "close", t("Huỷ"));
                close = cancel.clicked();
                on_cancel = cancel.has_focus();
            });
            // Enter on "Huỷ" (reached with Tab) presses it: it must not delete.
            if !on_cancel && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                delete = true;
            }
        });
        if r.should_close() {
            close = true;
        }
        if delete {
            self.confirm_del = None;
            self.delete_custom(ctx, &key);
        } else if close {
            self.confirm_del = None;
        }
    }

    fn keys(&mut self, ctx: &egui::Context, now: f64) {
        if self.confirm_del.is_some() || self.fill.is_some() {
            return;
        }
        let search_id = egui::Id::NULL.with("tb-cheat-search");
        let focused = ctx.memory(|m| m.focused());
        let free = focused.is_none() || focused == Some(search_id);
        // Before the plain Enter, which also matches with Shift held.
        let fill = free && ctx.input_mut(|i| i.consume_key(egui::Modifiers::SHIFT, egui::Key::Enter));
        let (find, new, up, down, enter, fav) = ctx.input_mut(|i| {
            (
                i.consume_key(egui::Modifiers::COMMAND, egui::Key::F),
                i.consume_key(egui::Modifiers::COMMAND, egui::Key::N),
                free && i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowUp),
                free && i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowDown),
                free && i.consume_key(egui::Modifiers::NONE, egui::Key::Enter),
                free && i.consume_key(egui::Modifiers::COMMAND, egui::Key::D),
            )
        });
        // F2 edits and Delete deletes (after asking) the selected entry of the user's own; Delete
        // only when no text box has the focus, so it never eats a key meant for the search box.
        let (f2, del) = ctx.input_mut(|i| (free && i.consume_key(egui::Modifiers::NONE, egui::Key::F2), focused.is_none() && i.consume_key(egui::Modifiers::NONE, egui::Key::Delete)));
        if let Some(pos) = self.sel_pos().filter(|_| f2 || del) {
            let (si, ei) = self.view[pos];
            if si == custom_si() {
                if f2 {
                    self.start_edit(ei);
                } else if let Some(c) = self.custom.get(ei) {
                    self.confirm_del = Some(c.key.clone());
                }
            }
        }
        if find {
            self.focus_search = true;
        }
        if new {
            self.start_new();
        }
        if (up || down) && !self.view.is_empty() {
            let next = match (self.sel_pos(), down) {
                (None, _) => 0,
                (Some(c), true) => (c + 1).min(self.view.len() - 1),
                (Some(c), false) => c.saturating_sub(1),
            };
            let (si, ei) = self.view[next];
            self.selected = Some(id_at(&self.custom, si, ei));
            self.scroll_to_sel = true;
        }
        if let Some(pos) = self.sel_pos() {
            let (si, ei) = self.view[pos];
            if enter || (fill && !self.open_fill(si, ei)) {
                self.copy(ctx, si, ei, now);
            }
            if fav {
                self.toggle_fav(ctx, si, ei);
            }
        }
    }

    fn toolbar(&mut self, ui: &mut egui::Ui, p: &Palette, narrow: bool) {
        egui::Frame::new().fill(p.panel).inner_margin(egui::Margin::symmetric(10, 7)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                ui.spacing_mut().interact_size.y = 30.0;
                let picker_w = if narrow { (ui.available_width() * 0.42).clamp(120.0, 200.0) } else { 0.0 };
                let w = (ui.available_width() - picker_w - if narrow { 6.0 } else { 0.0 }).max(120.0);
                // The search box: an icon and a frameless edit in one 30 px field.
                let (rect, _) = ui.allocate_exact_size(Vec2::new(w, 30.0), Sense::hover());
                let has_focus = ui.memory(|m| m.has_focus(egui::Id::NULL.with("tb-cheat-search")));
                ui.painter().rect(rect, 7.0, p.bg, Stroke::new(1.0, if has_focus { p.accent } else { crate::theme::border2(p) }), egui::StrokeKind::Inside);
                crate::icons::paint(ui, egui::Rect::from_center_size(egui::pos2(rect.left() + 15.0, rect.center().y), Vec2::splat(14.0)), "search", 14.0, p.fg3);
                let clear_w = if self.query.is_empty() { 0.0 } else { 26.0 };
                let edit_rect = egui::Rect::from_min_max(egui::pos2(rect.left() + 28.0, rect.top()), egui::pos2(rect.right() - 6.0 - clear_w, rect.bottom()));
                // In a child ui: `put` moves the row's cursor back to the edit's end, and the sheet
                // list was drawn touching the box.
                let mut field = ui.new_child(egui::UiBuilder::new().max_rect(rect));
                let r = field.put(
                    edit_rect,
                    egui::TextEdit::singleline(&mut self.query)
                        .id(egui::Id::NULL.with("tb-cheat-search"))
                        .frame(egui::Frame::NONE)
                        .hint_text(t("Tìm trong mọi bảng, gõ không dấu cũng được (Ctrl+F)"))
                        .align(egui::Align2::LEFT_CENTER)
                        .desired_width(edit_rect.width()),
                );
                if self.focus_search {
                    r.request_focus();
                    self.focus_search = false;
                }
                if r.has_focus() && ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                    self.query.clear();
                }
                if clear_w > 0.0 {
                    let cr = egui::Rect::from_center_size(egui::pos2(rect.right() - 17.0, rect.center().y), Vec2::splat(24.0));
                    if field.put(cr, |ui: &mut egui::Ui| kit::icon_btn(ui, p, "close", t("Xoá tìm kiếm"))).clicked() {
                        self.query.clear();
                    }
                }
                if narrow {
                    let label = match self.pick {
                        Pick::Favorites => format!("★ {}", t("Yêu thích")),
                        Pick::Recent => t("Gần đây").to_string(),
                        Pick::Custom => t(CUSTOM_NAME).to_string(),
                        Pick::Sheet(si) => t(SHEETS[si].name).to_string(),
                    };
                    let mut pick = None;
                    egui::ComboBox::from_id_salt("tb-cheat-picker").selected_text(label).width(picker_w).truncate().height(420.0).show_ui(ui, |ui| {
                        if ui.selectable_label(self.pick == Pick::Favorites, format!("★ {} ({})", t("Yêu thích"), self.favs.len())).clicked() {
                            pick = Some(Pick::Favorites);
                        }
                        if ui.selectable_label(self.pick == Pick::Recent, format!("{} ({})", t("Gần đây"), recent_view(&self.recent, &self.custom).len())).clicked() {
                            pick = Some(Pick::Recent);
                        }
                        if ui.selectable_label(self.pick == Pick::Custom, format!("{} ({})", t(CUSTOM_NAME), self.custom.len())).clicked() {
                            pick = Some(Pick::Custom);
                        }
                        for (si, s) in SHEETS.iter().enumerate() {
                            if ui.selectable_label(self.pick == Pick::Sheet(si), t(s.name)).clicked() {
                                pick = Some(Pick::Sheet(si));
                            }
                        }
                    });
                    if let Some(pk) = pick {
                        self.open(pk);
                    }
                }
            });
        });
    }

    /// The list of sheets on the left. While searching, each shows its number of matches.
    fn sheets(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let searching = !words(&self.query).is_empty();
        let counts = &self.counts;
        let mut pick = None;
        // While searching, a sheet with matches filters the results instead of ending the search.
        let mut only = None;
        let filter_tip = t("Chỉ xem kết quả trong bảng này; bấm lần nữa để xem tất cả");
        egui::ScrollArea::vertical().id_salt("tb-cheat-sheets-scroll").auto_shrink(false).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 1.0;
            let fav_n = if searching { String::new() } else { self.favs.len().to_string() };
            let r = kit::tree_row(ui, p, "star", t("Yêu thích"), &fav_n, false, !searching && self.pick == Pick::Favorites);
            if r.clicked() {
                pick = Some(Pick::Favorites);
            }
            let recent_n = if searching { String::new() } else { recent_view(&self.recent, &self.custom).len().to_string() };
            let r = kit::tree_row(ui, p, "history", t("Gần đây"), &recent_n, false, !searching && self.pick == Pick::Recent);
            if r.on_hover_text(t("Các mục bạn sao chép gần đây, mới nhất trước")).clicked() {
                pick = Some(Pick::Recent);
            }
            // While searching a sheet without a match shows no number: a column of zeros hid the rest.
            let count = |n: usize| if searching && n == 0 { String::new() } else { n.to_string() };
            let own_n = if searching { counts[custom_si()] } else { self.custom.len() };
            let r = kit::tree_row(ui, p, CUSTOM_ICON, t(CUSTOM_NAME), &count(own_n), false, if searching { self.only == Some(custom_si()) } else { self.pick == Pick::Custom });
            let filters = searching && own_n > 0;
            if r.on_hover_text(if filters { filter_tip } else { t("Các mục bạn tự thêm (Ctrl+N)") }).clicked() {
                if filters {
                    only = Some(custom_si());
                } else {
                    pick = Some(Pick::Custom);
                }
            }
            ui.add_space(4.0);
            let y = ui.cursor().top();
            ui.painter().hline(ui.max_rect().x_range().shrink(10.0), y, Stroke::new(1.0, p.border));
            ui.add_space(5.0);
            for (si, s) in SHEETS.iter().enumerate() {
                let n = if searching { counts[si] } else { s.entries.len() };
                let sel = if searching { self.only == Some(si) } else { self.pick == Pick::Sheet(si) };
                let mut r = kit::tree_row(ui, p, s.icon, t(s.name), &count(n), false, sel);
                let filters = searching && n > 0;
                if filters {
                    r = r.on_hover_text(filter_tip);
                }
                if r.clicked() {
                    if filters {
                        only = Some(si);
                    } else {
                        pick = Some(Pick::Sheet(si));
                    }
                }
            }
        });
        if only.is_some() {
            self.only = if self.only == only { None } else { only };
        }
        if let Some(pk) = pick {
            self.open(pk);
        }
    }

    /// The add / edit form of the user's own entries, above the list.
    fn editor_ui(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let ctx = ui.ctx().clone();
        let Some(ed) = &mut self.editor else { return };
        let mut save = false;
        let mut cancel = false;
        egui::Frame::new().fill(p.bg2).stroke(Stroke::new(1.0, p.border)).corner_radius(8).inner_margin(egui::Margin::same(12)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().interact_size.y = 30.0;
            let title = if ed.key.is_some() { t("Sửa mục riêng") } else { t("Thêm mục riêng") };
            ui.label(RichText::new(title).size(13.5).family(crate::theme::semibold()).color(p.fg));
            ui.add_space(6.0);
            ui.label(RichText::new(t("Đoạn mã")).size(12.0).color(p.fg2));
            let code = ui.add(egui::TextEdit::multiline(&mut ed.code).font(egui::TextStyle::Monospace).desired_rows(3).desired_width(f32::INFINITY).hint_text(t("Lệnh hoặc đoạn mã sẽ được sao chép")));
            if ed.focus {
                code.request_focus();
                ed.focus = false;
            }
            ui.add_space(4.0);
            ui.label(RichText::new(t("Mô tả")).size(12.0).color(p.fg2));
            let desc = ui.add(egui::TextEdit::singleline(&mut ed.desc).desired_width(f32::INFINITY).min_size(Vec2::new(0.0, 30.0)).align(egui::Align2::LEFT_CENTER).hint_text(t("Một dòng giải thích (tuỳ chọn)")));
            // Esc counts only in the form's own fields (a field gives up the focus on Esc): Esc in
            // the search box or a menu must not throw the typed text away.
            let in_form = [&code, &desc].iter().any(|r| r.has_focus() || r.lost_focus());
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                let ok = !ed.code.trim().is_empty();
                if ui.add_enabled(ok, kit::primary(t("Lưu"), p).min_size(Vec2::new(80.0, 30.0))).on_hover_text(t("Ctrl+Enter")).clicked() {
                    save = true;
                }
                if kit::btn(ui, p, "close", t("Huỷ")).on_hover_text(t("Esc")).clicked() {
                    cancel = true;
                }
            });
            let (ce, esc) = ui.input_mut(|i| (i.consume_key(egui::Modifiers::COMMAND, egui::Key::Enter), i.key_pressed(egui::Key::Escape)));
            // Enter in the one-line description is done typing: save.
            let done = desc.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            if (ce || done) && !ed.code.trim().is_empty() {
                save = true;
            }
            if esc && in_form {
                cancel = true;
            }
        });
        ui.add_space(8.0);
        if save {
            self.commit_editor(&ctx);
        } else if cancel {
            self.editor = None;
        }
    }

    fn entries(&mut self, ui: &mut egui::Ui, p: &Palette, now: f64, narrow: bool) {
        let ctx = ui.ctx().clone();
        let searching = !words(&self.query).is_empty();
        // Header: what is listed and how many.
        ui.horizontal(|ui| {
            // The row is as high as its buttons from the start: the title stood 2 px above them.
            ui.set_min_height(30.0);
            ui.spacing_mut().item_spacing.x = 8.0;
            ui.spacing_mut().interact_size.y = 30.0;
            let (icon, title) = if searching {
                ("search", t("Kết quả tìm kiếm"))
            } else {
                match self.pick {
                    Pick::Favorites => ("star", t("Yêu thích")),
                    Pick::Recent => ("history", t("Gần đây")),
                    Pick::Custom => (CUSTOM_ICON, t(CUSTOM_NAME)),
                    Pick::Sheet(si) => (SHEETS[si].icon, t(SHEETS[si].name)),
                }
            };
            let (r, _) = ui.allocate_exact_size(Vec2::splat(18.0), Sense::hover());
            crate::icons::paint(ui, r, icon, 16.0, p.accent);
            ui.label(RichText::new(title).size(15.0).family(crate::theme::semibold()).color(p.fg));
            let n = self.view.len();
            let count = if searching { tf(format!("{} kết quả", n)) } else { tf(format!("{} mục", n)) };
            ui.label(RichText::new(count).size(12.0).color(p.fg3));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let add = kit::btn(ui, p, "plus", if narrow { "" } else { t("Thêm mục") });
                if add.on_hover_text(t("Thêm một mục của riêng bạn (Ctrl+N)")).clicked() {
                    self.start_new();
                }
                if self.pick == Pick::Recent && !searching && !self.recent.is_empty() && kit::icon_btn(ui, p, "trash", t("Xoá lịch sử")).clicked() {
                    self.recent.clear();
                    self.recent_rev += 1;
                    self.save();
                }
                if self.pick == Pick::Custom && !searching {
                    if kit::icon_btn(ui, p, "import", t("Nhập mục riêng từ tệp JSON (mục đã có được bỏ qua)")).clicked() {
                        self.import_custom(&ctx);
                    }
                    if !self.custom.is_empty() && kit::icon_btn(ui, p, "export", t("Xuất mục riêng ra tệp JSON")).clicked() {
                        self.export_custom(&ctx);
                    }
                }
                // The hint only where it fits beside the title, else a keyboard button says it.
                let hint = t("Bấm để sao chép · ↑↓ Enter · Ctrl+D: yêu thích");
                let w = ui.fonts_mut(|f| f.layout_no_wrap(hint.to_string(), egui::FontId::proportional(11.5), p.fg3).size().x);
                let keys = t(
                    "Phím tắt:\nCtrl+F: tìm\n↑ ↓: chọn mục\nEnter: sao chép\nShift+Enter: điền các chỗ <…> rồi sao chép\nCtrl+D: thêm / bỏ yêu thích\nCtrl+N: thêm mục riêng\nF2: sửa mục riêng · Delete: xoá mục riêng\nChuột phải một mục: thêm lựa chọn",
                );
                if ui.available_width() >= w + 8.0 {
                    ui.label(RichText::new(hint).size(11.5).color(p.fg3)).on_hover_text(keys);
                } else {
                    kit::icon_btn(ui, p, "keyboard", keys);
                }
            });
        });
        ui.add_space(6.0);
        self.editor_ui(ui, p);

        if self.view.is_empty() {
            if searching {
                let mut clear = false;
                kit::empty_state(ui, p, "search", RichText::new(t("Không tìm thấy kết quả")).family(crate::theme::semibold()), t("Thử từ khóa khác, không cần gõ dấu."), |ui| {
                    clear = kit::btn(ui, p, "close", t("Xoá tìm kiếm")).clicked();
                });
                if clear {
                    self.query.clear();
                }
            } else if self.pick == Pick::Custom {
                if self.editor.is_none() {
                    let mut add = false;
                    kit::empty_state(ui, p, CUSTOM_ICON, RichText::new(t("Chưa có mục riêng nào")).family(crate::theme::semibold()), t("Lưu các lệnh bạn hay dùng; chúng được tìm cùng mọi bảng. Chuột phải một mục để sửa hoặc xoá."), |ui| {
                        add = ui.add(kit::primary(t("Thêm mục"), p).min_size(Vec2::new(0.0, 30.0))).clicked();
                    });
                    if add {
                        self.start_new();
                    }
                }
            } else if self.pick == Pick::Recent {
                kit::empty_state(ui, p, "history", RichText::new(t("Chưa sao chép mục nào")).family(crate::theme::semibold()), t("Các mục bạn sao chép gần đây sẽ hiện ở đây để dùng lại nhanh."), |_| {});
            } else {
                kit::empty_state(ui, p, "star", RichText::new(t("Chưa có mục yêu thích")).family(crate::theme::semibold()), t("Bấm ngôi sao cạnh một mục để ghim nó vào đây."), |_| {});
            }
            return;
        }

        let scroll_to = std::mem::take(&mut self.scroll_to_sel);
        let ws = words(&self.query);
        let mut copy = None;
        let mut star = None;
        let mut pick = None;
        let mut edit = None;
        let mut delete = None;
        let mut mine = None;
        let mut fill = None;
        // Beside the sheet list in a small window two columns are too thin: code over description.
        let stacked = narrow || ui.available_width() < 480.0;
        let show_sheet = searching || matches!(self.pick, Pick::Favorites | Pick::Recent);
        egui::ScrollArea::vertical().id_salt("tb-cheat-entries").auto_shrink(false).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            let mut last_sheet = None;
            for &(si, ei) in &self.view {
                let Some(it) = item(&self.custom, si, ei) else { continue };
                // Search results are grouped under their sheet's name.
                if searching && last_sheet != Some(si) {
                    if last_sheet.is_some() {
                        ui.add_space(8.0);
                    }
                    let h = group_heading(ui, p, it.icon, &it.sheet);
                    if h.clicked() {
                        pick = Some(if it.custom { Pick::Custom } else { Pick::Sheet(si) });
                    }
                    last_sheet = Some(si);
                }
                let fav = self.favs.contains(&it.id);
                let sel = self.selected.as_ref() == Some(&it.id);
                let copied = self.copied.as_ref().is_some_and(|c| c.0 == it.id);
                let label = if show_sheet && !searching { Some(it.sheet.as_str()) } else { None };
                let (resp, starred) = entry_row(ui, p, (si, ei), &it, &ws, label, fav, sel, copied, stacked);
                if starred {
                    star = Some((si, ei));
                } else if resp.clicked() {
                    if ui.input(|i| i.modifiers.shift) {
                        fill = Some((si, ei));
                    } else {
                        copy = Some((si, ei));
                    }
                }
                if sel && scroll_to {
                    resp.scroll_to_me(None);
                }
                let key = if it.custom { self.custom.get(ei).map(|c| c.key.clone()) } else { None };
                resp.context_menu(|ui| {
                    if ui.button(t("Sao chép")).clicked() {
                        copy = Some((si, ei));
                        ui.close();
                    }
                    if !blanks(it.code).is_empty() && ui.button(t("Điền chỗ trống rồi chép… (Shift+Enter)")).clicked() {
                        fill = Some((si, ei));
                        ui.close();
                    }
                    if ui.button(if fav { t("Bỏ khỏi Yêu thích") } else { t("Thêm vào Yêu thích") }).clicked() {
                        star = Some((si, ei));
                        ui.close();
                    }
                    if let Some(key) = &key {
                        if ui.button(t("Sửa (F2)")).clicked() {
                            edit = Some(ei);
                            ui.close();
                        }
                        if ui.button(t("Xoá… (Delete)")).clicked() {
                            delete = Some(key.clone());
                            ui.close();
                        }
                    } else if ui.button(t("Chép vào \"Của tôi\" để sửa")).clicked() {
                        mine = Some((si, ei));
                        ui.close();
                    }
                });
            }
            ui.add_space(8.0);
        });
        if let Some((si, ei)) = copy {
            self.copy(&ctx, si, ei, now);
        }
        if let Some((si, ei)) = fill {
            if !self.open_fill(si, ei) {
                self.copy(&ctx, si, ei, now);
            }
        }
        if let Some((si, ei)) = star {
            self.toggle_fav(&ctx, si, ei);
        }
        if let Some(pk) = pick {
            self.open(pk);
        }
        if let Some(ei) = edit {
            self.start_edit(ei);
        }
        if let Some(k) = delete {
            self.confirm_del = Some(k);
        }
        if let Some((si, ei)) = mine {
            self.copy_to_mine(si, ei);
        }
    }
}

/// A sheet's name above its search results; clicking opens the sheet.
fn group_heading(ui: &mut egui::Ui, p: &Palette, icon: &str, name: &str) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 26.0), Sense::click());
    let hover = resp.hovered();
    crate::icons::paint(ui, egui::Rect::from_center_size(egui::pos2(rect.left() + 9.0, rect.center().y), Vec2::splat(13.0)), icon, 13.0, p.fg3);
    let font = egui::FontId::new(12.0, crate::theme::semibold());
    ui.painter().text(egui::pos2(rect.left() + 22.0, rect.center().y), egui::Align2::LEFT_CENTER, name.to_uppercase(), font, if hover { p.accent } else { p.fg2 });
    resp.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(t("Mở bảng này"))
}

/// One entry: the snippet in a code chip, the description beside it (under it when narrow), and
/// a copy mark and a star on the right; search matches are highlighted. Returns the row's
/// response and whether the star was clicked.
#[allow(clippy::too_many_arguments)]
fn entry_row(ui: &mut egui::Ui, p: &Palette, salt: (usize, usize), it: &Item, ws: &[String], sheet: Option<&str>, fav: bool, sel: bool, copied: bool, narrow: bool) -> (egui::Response, bool) {
    let full_w = ui.available_width();
    let (pad_x, pad_y, chip_pad, actions_w, gap) = (8.0, 6.0, 7.0, 54.0, 14.0);
    let inner_w = (full_w - 2.0 * pad_x - actions_w).max(80.0);
    let (code_w, desc_w) = if narrow { (inner_w, inner_w) } else {
        // The snippet gets the larger part: it wraps badly, the description is one short line.
        let cw = (inner_w * 0.54).clamp(150.0, 560.0);
        (cw, (inner_w - cw - gap).max(60.0))
    };
    let painter = ui.painter().clone();
    let hl = hl_color(p);
    let chip_fill = if p.dark { p.bg3 } else { kit::mix(p.bg2, p.bg3, 0.5) };
    // The blanks stand out, so one sees what is left to fill in.
    let holes = blanks(it.code);
    let hole_c = crate::theme::readable(p.accent, chip_fill, p.fg, 4.5);
    let code_g = painter.layout_job(hl_job(it.code, ws, &holes, egui::FontId::monospace(12.5), p.fg, hole_c, hl, code_w - 2.0 * chip_pad));
    let desc_text = if it.desc.is_empty() { "—" } else { it.desc.as_str() };
    let desc_g = painter.layout_job(hl_job(desc_text, ws, &[], egui::FontId::proportional(13.0), p.fg2, p.fg2, hl, desc_w));
    let label_g = sheet.map(|s| painter.layout_no_wrap(s.to_string(), egui::FontId::proportional(11.0), p.fg3));
    // The first lines of both texts are centred on one line, whatever their fonts.
    let first_h = |g: &egui::Galley| g.rows.first().map_or(0.0, |r| r.height());
    let desc_dy = (4.0 + (first_h(&code_g) - first_h(&desc_g)) / 2.0).max(0.0);
    let chip_h = code_g.size().y + 8.0;
    let label_h = label_g.as_ref().map_or(0.0, |g| g.size().y + 2.0);
    let right_h = desc_g.size().y + label_h;
    let h = if narrow { chip_h + 5.0 + right_h } else { chip_h.max(right_h + 4.0) } + 2.0 * pad_y;

    let (rect, resp) = ui.allocate_exact_size(Vec2::new(full_w, h.max(34.0)), Sense::click());
    let hovered = resp.hovered();
    if sel {
        painter.rect_filled(rect, 6.0, p.sel);
    } else if hovered {
        painter.rect_filled(rect, 6.0, p.bg2);
    }
    if !sel && !hovered {
        painter.hline(rect.x_range().shrink(4.0), rect.bottom() - 0.5, Stroke::new(1.0, p.border.gamma_multiply(0.6)));
    }

    // The code chip.
    let chip = egui::Rect::from_min_size(egui::pos2(rect.left() + pad_x, rect.top() + pad_y), Vec2::new((code_g.size().x + 2.0 * chip_pad).min(code_w), chip_h));
    painter.rect(chip, 5.0, chip_fill, Stroke::new(1.0, if hovered { kit::mix(p.border, p.accent, 0.5) } else { p.border }), egui::StrokeKind::Inside);
    painter.galley(egui::pos2(chip.left() + chip_pad, chip.top() + 4.0), code_g, p.fg);

    // The description, and the sheet's name in the favourites.
    let desc_pos = if narrow { egui::pos2(rect.left() + pad_x, chip.bottom() + 5.0) } else { egui::pos2(rect.left() + pad_x + code_w + gap, rect.top() + pad_y + desc_dy) };
    let desc_bottom = desc_pos.y + desc_g.size().y;
    painter.galley(desc_pos, desc_g, p.fg2);
    if let Some(g) = label_g {
        painter.galley(egui::pos2(desc_pos.x, desc_bottom + 2.0), g, p.fg3);
    }

    // The copy mark and the star, centred on the first line of the snippet.
    let cy = chip.top() + chip_h.min(26.0) / 2.0;
    let star_rect = egui::Rect::from_center_size(egui::pos2(rect.right() - pad_x - 12.0, cy), Vec2::splat(24.0));
    let copy_rect = egui::Rect::from_center_size(egui::pos2(star_rect.left() - 14.0, cy), Vec2::splat(16.0));
    if copied {
        crate::icons::paint(ui, copy_rect, "check", 15.0, kit::GREEN);
    } else if hovered || sel {
        crate::icons::paint(ui, copy_rect, "copy", 14.0, p.fg3);
    }
    let star = ui.interact(star_rect, egui::Id::NULL.with(("tb-cheat-star", salt)), Sense::click());
    if star.hovered() {
        painter.rect_filled(star_rect, 6.0, p.bg3);
    }
    if fav {
        paint_star(&painter, star_rect.center(), 8.0, STAR);
    } else {
        crate::icons::paint(ui, star_rect, "star", 15.0, if star.hovered() { STAR } else if hovered || sel { p.fg2 } else { p.fg3.gamma_multiply(0.7) });
    }
    let star_clicked = star.clicked();
    star.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(if fav { t("Bỏ khỏi Yêu thích (Ctrl+D)") } else { t("Thêm vào Yêu thích (Ctrl+D)") });
    let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
    let resp = if it.custom { resp.on_hover_text(t("Bấm để sao chép · chuột phải để sửa hoặc xoá")) } else { resp };
    let resp = if hovered && !holes.is_empty() { resp.on_hover_text(t("Shift+bấm: điền các chỗ <…> rồi sao chép")) } else { resp };
    (resp, star_clicked)
}

/// A filled five-pointed star of outer radius `r`.
fn paint_star(painter: &egui::Painter, c: egui::Pos2, r: f32, color: Color32) {
    let pts: Vec<egui::Pos2> = (0..10)
        .map(|k| {
            let a = -std::f32::consts::FRAC_PI_2 + k as f32 * std::f32::consts::PI / 5.0;
            let rr = if k % 2 == 0 { r } else { r * 0.45 };
            egui::pos2(c.x + rr * a.cos(), c.y + rr * a.sin())
        })
        .collect();
    // The star is star-shaped around its centre, so a fan of triangles fills it.
    let mut mesh = egui::Mesh::default();
    mesh.colored_vertex(c, color);
    for q in &pts {
        mesh.colored_vertex(*q, color);
    }
    for k in 0..10u32 {
        mesh.add_triangle(0, 1 + k, 1 + (k + 1) % 10);
    }
    painter.add(egui::Shape::mesh(mesh));
    // A thin outline smooths the edges.
    painter.add(egui::Shape::closed_line(pts, Stroke::new(1.0, color)));
}

// ---- data (generated) ----

pub static SHEETS: &[Sheet] = &[
    Sheet {
        id: "git",
        name: "Git",
        icon: "git",
        entries: &[
            e("status", "git status -sb", "Xem trạng thái ngắn gọn kèm tên nhánh"),
            e("init", "git init", "Tạo kho Git mới trong thư mục hiện tại"),
            e("clone", "git clone <url> [dir]", "Sao chép một kho từ xa về máy"),
            e("add-p", "git add -p", "Chọn từng đoạn thay đổi để đưa vào vùng chờ"),
            e("add-all", "git add -A", "Đưa mọi thay đổi vào vùng chờ, kể cả tệp mới và tệp đã xoá"),
            e("commit", "git commit -m \"message\"", "Tạo commit với thông điệp ngắn"),
            e("amend", "git commit --amend --no-edit", "Gộp phần đã stage vào commit cuối, giữ nguyên thông điệp"),
            e("log", "git log --oneline --graph --decorate --all", "Lịch sử dạng cây gọn của mọi nhánh"),
            e("log-file", "git log -p -- <file>", "Lịch sử thay đổi chi tiết của một tệp"),
            e("diff", "git diff", "Thay đổi chưa stage"),
            e("diff-staged", "git diff --staged", "Thay đổi đã stage so với commit cuối"),
            e("branch", "git branch -vv", "Liệt kê nhánh local kèm nhánh đang theo dõi"),
            e("switch-c", "git switch -c <branch>", "Tạo nhánh mới và chuyển sang"),
            e("switch", "git switch <branch>", "Chuyển sang một nhánh có sẵn"),
            e("merge", "git merge --no-ff <branch>", "Gộp nhánh, luôn tạo commit merge"),
            e("rebase", "git rebase origin/main", "Đặt lại các commit của nhánh hiện tại lên trên origin/main"),
            e("rebase-i", "git rebase -i HEAD~3", "Sửa, gộp hoặc sắp xếp lại 3 commit gần nhất"),
            e("fetch", "git fetch --prune", "Tải thay đổi từ remote, bỏ các nhánh remote đã bị xoá"),
            e("pull", "git pull --rebase", "Kéo về rồi rebase thay vì tạo commit merge"),
            e("push-u", "git push -u origin <branch>", "Đẩy nhánh lần đầu và đặt nhánh theo dõi"),
            e("push-force", "git push --force-with-lease", "Ghi đè nhánh remote, nhưng dừng nếu người khác đã đẩy thêm"),
            e("stash", "git stash push -u -m \"wip\"", "Cất tạm mọi thay đổi, kể cả tệp chưa theo dõi"),
            e("stash-pop", "git stash pop", "Lấy lại phần cất tạm gần nhất"),
            e("reset-soft", "git reset --soft HEAD~1", "Bỏ commit cuối nhưng giữ thay đổi trong vùng chờ"),
            e("restore", "git restore <file>", "Huỷ thay đổi chưa stage của một tệp"),
            e("restore-staged", "git restore --staged <file>", "Bỏ tệp khỏi vùng chờ, giữ nội dung đã sửa"),
            e("revert", "git revert <commit>", "Tạo commit mới đảo ngược một commit cũ"),
            e("cherry-pick", "git cherry-pick <commit>", "Áp dụng một commit từ nhánh khác vào nhánh hiện tại"),
            e("tag", "git tag -a v1.0.0 -m \"v1.0.0\"", "Tạo tag có chú thích"),
            e("blame", "git blame -L 10,20 <file>", "Ai đã sửa từng dòng từ dòng 10 đến 20"),
            e("reflog", "git reflog", "Nhật ký các vị trí HEAD từng trỏ tới, dùng để cứu commit bị mất"),
            e("clean", "git clean -fd", "Xoá tệp và thư mục chưa theo dõi (không hoàn tác được)"),
            e("remote", "git remote -v", "Liệt kê các remote và URL"),
            e("show", "git show <commit>", "Xem nội dung một commit"),
            e("log-s", "git log -S \"text\" --oneline", "Tìm các commit đã thêm hoặc xoá một chuỗi"),
            e("reset-hard", "git reset --hard origin/<branch>", "Đưa nhánh về đúng bản trên remote, bỏ mọi thay đổi ở tệp đang theo dõi"),
            e("branch-d", "git branch -d <branch>", "Xoá nhánh local đã gộp (-D để xoá cả khi chưa gộp)"),
            e("push-delete", "git push origin --delete <branch>", "Xoá nhánh trên remote"),
            e("worktree", "git worktree add ../<dir> <branch>", "Mở một nhánh khác ở thư mục riêng, không cần stash"),
            e("bisect", "git bisect start <bad> <good>", "Tìm nhị phân commit gây lỗi; sau đó đánh dấu git bisect good / bad"),
        ],
    },
    Sheet {
        id: "docker",
        name: "Docker",
        icon: "server",
        entries: &[
            e("ps", "docker ps -a", "Liệt kê mọi container, kể cả đã dừng"),
            e("images", "docker images", "Liệt kê các image trên máy"),
            e("run", "docker run -d --name web -p 8080:80 nginx", "Chạy container nền, cổng 8080 của máy vào cổng 80 của container"),
            e("run-rm", "docker run --rm -it ubuntu bash", "Chạy container tương tác, tự xoá khi thoát"),
            e("run-v", "docker run --rm -v \"$PWD\":/app -w /app node:24 npm test", "Gắn thư mục hiện tại vào container và chạy lệnh trong đó"),
            e("run-env", "docker run -e KEY=value --env-file .env <image>", "Truyền biến môi trường vào container"),
            e("exec", "docker exec -it <container> sh", "Mở shell trong container đang chạy"),
            e("logs", "docker logs -f --tail 100 <container>", "Theo dõi log, bắt đầu từ 100 dòng cuối"),
            e("stop", "docker stop <container>", "Dừng container (SIGTERM, sau thời gian chờ thì SIGKILL)"),
            e("start", "docker start <container>", "Chạy lại container đã dừng"),
            e("rm", "docker rm -f <container>", "Xoá container, dừng trước nếu đang chạy"),
            e("rmi", "docker rmi <image>", "Xoá image"),
            e("build", "docker build -t myapp:1.0 .", "Build image từ Dockerfile trong thư mục hiện tại"),
            e("build-f", "docker build -f Dockerfile.prod --no-cache -t myapp .", "Build với Dockerfile khác và bỏ qua cache"),
            e("pull", "docker pull postgres:16", "Tải image từ registry"),
            e("tag", "docker tag myapp:1.0 registry.example.com/myapp:1.0", "Đặt thêm tên cho image để đẩy lên registry"),
            e("push", "docker push registry.example.com/myapp:1.0", "Đẩy image lên registry"),
            e("inspect", "docker inspect <container>", "Cấu hình chi tiết dạng JSON"),
            e("stats", "docker stats", "CPU, RAM, mạng của các container theo thời gian thực"),
            e("cp", "docker cp <container>:/path/file ./", "Sao chép tệp từ container ra máy"),
            e("network", "docker network ls", "Liệt kê các mạng Docker"),
            e("volume", "docker volume ls", "Liệt kê các volume"),
            e("df", "docker system df", "Dung lượng của image, container, volume và cache"),
            e("prune", "docker system prune", "Xoá container đã dừng, mạng không dùng, image treo và cache build"),
            e("compose-up", "docker compose up -d", "Khởi động các dịch vụ trong compose.yaml ở chế độ nền"),
            e("compose-build", "docker compose up -d --build", "Build lại image rồi khởi động dịch vụ"),
            e("compose-down", "docker compose down -v", "Dừng và xoá dịch vụ, kèm volume"),
            e("compose-logs", "docker compose logs -f <service>", "Theo dõi log của một dịch vụ"),
            e("compose-ps", "docker compose ps", "Trạng thái các dịch vụ của dự án"),
            e("compose-exec", "docker compose exec <service> sh", "Mở shell trong dịch vụ đang chạy"),
            e("compose-config", "docker compose config", "Kiểm tra và in cấu hình sau khi thay biến"),
            e("image-prune", "docker image prune -a", "Xoá mọi image không có container nào dùng"),
        ],
    },
    Sheet {
        id: "linux",
        name: "Lệnh Linux",
        icon: "linux",
        entries: &[
            e("ls", "ls -lah", "Liệt kê chi tiết, kể cả tệp ẩn, kích thước dễ đọc"),
            e("mkdir", "mkdir -p a/b/c", "Tạo thư mục, kèm thư mục cha nếu chưa có"),
            e("cp", "cp -r src/ dest/", "Sao chép thư mục đệ quy"),
            e("mv", "mv old.txt new.txt", "Đổi tên hoặc di chuyển tệp"),
            e("rm", "rm -rf <dir>", "Xoá thư mục và mọi thứ bên trong, không hỏi lại"),
            e("ln", "ln -s /path/target link", "Tạo liên kết tượng trưng"),
            e("find-name", "find . -type f -name \"*.log\"", "Tìm tệp theo tên"),
            e("find-mtime", "find . -type f -mtime -1", "Tệp được sửa trong 24 giờ qua"),
            e("grep", "grep -rn \"text\" .", "Tìm chuỗi đệ quy, kèm số dòng"),
            e("grep-l", "grep -ril \"text\" --include=\"*.js\" .", "Liệt kê tệp .js chứa chuỗi, không phân biệt hoa thường"),
            e("tail", "tail -f -n 100 app.log", "Theo dõi cuối tệp log"),
            e("less", "less +F app.log", "Xem tệp ở chế độ theo dõi; Ctrl+C để cuộn tự do"),
            e("wc", "wc -l file", "Đếm số dòng"),
            e("sort-uniq", "sort file | uniq -c | sort -rn", "Đếm các dòng trùng, nhiều nhất lên đầu"),
            e("awk", "awk '{print $1}' access.log", "In cột đầu tiên của mỗi dòng"),
            e("sed", "sed -i 's/old/new/g' file", "Thay chuỗi ngay trong tệp (GNU sed)"),
            e("xargs", "find . -name \"*.tmp\" -print0 | xargs -0 rm", "Xoá các tệp tìm được, an toàn với tên có khoảng trắng"),
            e("redirect", "cmd > out.txt 2>&1", "Ghi cả stdout và stderr vào tệp"),
            e("chmod-x", "chmod +x script.sh", "Cho phép chạy tệp"),
            e("chmod-755", "chmod 755 dir", "Chủ sở hữu toàn quyền, người khác đọc và chạy"),
            e("chown", "chown -R user:group dir", "Đổi chủ sở hữu đệ quy"),
            e("ps", "ps aux | grep <name>", "Tìm tiến trình theo tên"),
            e("htop", "htop", "Theo dõi tiến trình và tài nguyên (cần cài htop)"),
            e("kill", "kill -9 <pid>", "Buộc dừng tiến trình"),
            e("pkill", "pkill -f <pattern>", "Dừng các tiến trình có dòng lệnh khớp mẫu"),
            e("df", "df -h", "Dung lượng còn trống của các ổ"),
            e("du", "du -sh * | sort -h", "Kích thước từng mục trong thư mục, nhỏ đến lớn"),
            e("free", "free -h", "Bộ nhớ RAM và swap"),
            e("ss", "ss -tulpn", "Các cổng đang lắng nghe và tiến trình sở hữu"),
            e("curl", "curl -sS -X POST -H \"Content-Type: application/json\" -d '{\"a\":1}' <url>", "Gửi yêu cầu POST với nội dung JSON"),
            e("tar-c", "tar -czf archive.tar.gz dir/", "Nén thư mục thành .tar.gz"),
            e("tar-x", "tar -xzf archive.tar.gz -C /dest", "Giải nén .tar.gz vào thư mục đích"),
            e("systemctl", "systemctl status <service>", "Trạng thái một dịch vụ systemd"),
            e("journalctl", "journalctl -u <service> -f", "Theo dõi log của một dịch vụ"),
            e("history", "history | grep <text>", "Tìm lại lệnh đã gõ"),
            e("tar-t", "tar -tzf archive.tar.gz", "Xem danh sách tệp trong .tar.gz mà không giải nén"),
            e("lsof", "lsof -i :8080", "Tiến trình đang dùng cổng 8080"),
            e("systemctl-enable", "sudo systemctl enable --now <service>", "Chạy dịch vụ ngay và tự chạy cùng máy"),
            e("nohup", "nohup ./script.sh > out.log 2>&1 &", "Chạy nền, không dừng khi đóng phiên đăng nhập"),
        ],
    },
    Sheet {
        id: "powershell",
        name: "PowerShell",
        icon: "terminal",
        entries: &[
            e("gci", "Get-ChildItem -Recurse -Filter *.log", "Liệt kê tệp .log đệ quy"),
            e("gci-force", "Get-ChildItem -Force", "Liệt kê kể cả tệp ẩn"),
            e("tail", "Get-Content app.log -Tail 50 -Wait", "Theo dõi 50 dòng cuối của tệp"),
            e("sls", "Select-String -Path *.cs -Pattern \"TODO\"", "Tìm chuỗi trong các tệp, như grep"),
            e("mkdir", "New-Item -ItemType Directory -Force <path>", "Tạo thư mục, kèm thư mục cha"),
            e("copy", "Copy-Item <src> <dest> -Recurse", "Sao chép tệp hoặc thư mục"),
            e("move", "Move-Item old.txt new.txt", "Di chuyển hoặc đổi tên"),
            e("remove", "Remove-Item <path> -Recurse -Force", "Xoá thư mục và nội dung bên trong"),
            e("test-path", "Test-Path .\\config.json", "Kiểm tra tệp hoặc thư mục có tồn tại"),
            e("top-cpu", "Get-Process | Sort-Object CPU -Descending | Select-Object -First 10", "10 tiến trình đã dùng nhiều thời gian CPU nhất (cộng dồn từ lúc chạy)"),
            e("stop-process", "Stop-Process -Name notepad", "Dừng tiến trình theo tên"),
            e("services", "Get-Service | Where-Object Status -eq Running", "Các dịch vụ đang chạy"),
            e("restart-service", "Restart-Service <name>", "Khởi động lại dịch vụ (cần quyền quản trị)"),
            e("port", "Get-NetTCPConnection -LocalPort 8080", "Kết nối đang dùng cổng 8080"),
            e("tnc", "Test-NetConnection <host> -Port 443", "Kiểm tra kết nối tới một cổng"),
            e("iwr", "Invoke-WebRequest <url> -OutFile file.zip", "Tải tệp từ URL"),
            e("irm", "Invoke-RestMethod <url> | ConvertTo-Json -Depth 5", "Gọi API và in kết quả dạng JSON"),
            e("json", "Get-Content data.json -Raw | ConvertFrom-Json", "Đọc tệp JSON thành đối tượng"),
            e("csv", "Import-Csv data.csv | Where-Object { [int]$_.Age -gt 30 }", "Đọc CSV và lọc theo một cột"),
            e("export-csv", "Get-Process | Export-Csv procs.csv -NoTypeInformation", "Xuất kết quả ra tệp CSV"),
            e("env-path", "$env:PATH -split ';'", "Xem từng thư mục trong PATH"),
            e("env-set", "$env:NODE_ENV = \"production\"", "Đặt biến môi trường cho phiên hiện tại"),
            e("lines", "(Get-Content file.txt).Count", "Đếm số dòng của tệp, kể cả dòng trống"),
            e("foreach", "1..5 | ForEach-Object { \"Item $_\" }", "Lặp qua từng phần tử của pipeline"),
            e("help", "Get-Help <cmdlet> -Examples", "Xem ví dụ cách dùng một lệnh"),
            e("gcm", "Get-Command *network*", "Tìm lệnh theo tên"),
            e("history", "Get-History", "Các lệnh đã chạy trong phiên"),
            e("policy", "Set-ExecutionPolicy -Scope CurrentUser RemoteSigned", "Cho phép chạy script cục bộ cho người dùng hiện tại"),
            e("zip", "Compress-Archive -Path dir\\* -DestinationPath out.zip", "Nén thành tệp zip"),
            e("unzip", "Expand-Archive out.zip -DestinationPath dir", "Giải nén tệp zip"),
            e("hash", "Get-FileHash file.zip -Algorithm SHA256", "Mã băm SHA-256 của tệp, để so với nơi tải"),
        ],
    },
    Sheet {
        id: "sql",
        name: "SQL",
        icon: "database",
        entries: &[
            e("select", "SELECT col1, col2 FROM t WHERE x = 1 ORDER BY col1 DESC;", "Lấy dữ liệu có điều kiện và sắp xếp"),
            e("distinct", "SELECT DISTINCT city FROM customers;", "Các giá trị không trùng nhau"),
            e("limit", "SELECT * FROM t ORDER BY id LIMIT 10 OFFSET 20;", "Phân trang (MySQL, PostgreSQL, SQLite)"),
            e("like", "WHERE name LIKE 'abc%'", "So khớp mẫu: % là chuỗi bất kỳ, _ là một ký tự"),
            e("ilike", "WHERE name ILIKE '%abc%'", "(PostgreSQL) LIKE không phân biệt hoa thường"),
            e("in", "WHERE status IN ('new', 'paid')", "Thuộc một danh sách giá trị"),
            e("between", "WHERE total BETWEEN 100 AND 200", "Trong khoảng, tính cả hai đầu"),
            e("date-range", "WHERE created_at >= '2024-01-01' AND created_at < '2025-01-01'", "Lọc trọn năm 2024: BETWEEN đến '2024-12-31' sẽ sót các giờ trong ngày cuối"),
            e("null", "WHERE deleted_at IS NULL", "So sánh với NULL phải dùng IS / IS NOT"),
            e("join", "SELECT o.id, c.name FROM orders o JOIN customers c ON c.id = o.customer_id;", "Chỉ lấy các dòng khớp ở cả hai bảng"),
            e("left-join", "SELECT c.name, o.id FROM customers c LEFT JOIN orders o ON o.customer_id = c.id;", "Giữ mọi dòng của bảng trái, NULL khi không khớp"),
            e("group-by", "SELECT status, COUNT(*) FROM orders GROUP BY status HAVING COUNT(*) > 10;", "Gom nhóm, lọc nhóm bằng HAVING"),
            e("aggregates", "SELECT COUNT(*), SUM(total), AVG(total), MIN(total), MAX(total) FROM orders;", "Các hàm tổng hợp thường dùng"),
            e("subquery", "SELECT * FROM t WHERE id IN (SELECT t_id FROM u);", "Truy vấn con"),
            e("union", "SELECT a FROM t1\nUNION ALL\nSELECT a FROM t2;", "Ghép kết quả hai truy vấn; UNION (không ALL) bỏ dòng trùng"),
            e("exists", "WHERE EXISTS (SELECT 1 FROM u WHERE u.t_id = t.id)", "Có ít nhất một dòng liên quan"),
            e("cte", "WITH big AS (SELECT * FROM orders WHERE total > 100)\nSELECT * FROM big;", "Bảng tạm đặt tên (CTE) cho truy vấn dễ đọc"),
            e("window", "SELECT name, ROW_NUMBER() OVER (PARTITION BY dept ORDER BY salary DESC) AS rn FROM emp;", "Hàm cửa sổ: đánh số trong từng nhóm"),
            e("case", "CASE WHEN total > 100 THEN 'big' ELSE 'small' END", "Biểu thức điều kiện"),
            e("coalesce", "COALESCE(phone, email, 'n/a')", "Giá trị đầu tiên khác NULL"),
            e("concat", "CONCAT(first_name, ' ', last_name)", "Nối chuỗi; PostgreSQL còn có toán tử ||"),
            e("insert", "INSERT INTO t (a, b) VALUES (1, 'x'), (2, 'y');", "Thêm nhiều dòng một lần"),
            e("update", "UPDATE t SET a = 1 WHERE id = 5;", "Sửa dữ liệu; đừng quên WHERE"),
            e("delete", "DELETE FROM t WHERE id = 5;", "Xoá dòng; thiếu WHERE sẽ xoá hết"),
            e("upsert-pg", "INSERT INTO t (id, a) VALUES (1, 'x')\nON CONFLICT (id) DO UPDATE SET a = EXCLUDED.a;", "(PostgreSQL) Thêm, hoặc cập nhật nếu trùng khóa"),
            e("upsert-mysql", "INSERT INTO t (id, a) VALUES (1, 'x')\nON DUPLICATE KEY UPDATE a = VALUES(a);", "(MySQL) Thêm, hoặc cập nhật nếu trùng khóa"),
            e("returning", "INSERT INTO t (a) VALUES (1) RETURNING id;", "(PostgreSQL) Trả về cột của dòng vừa thêm"),
            e("create-table", "CREATE TABLE users (\n  id BIGINT PRIMARY KEY,\n  email VARCHAR(255) NOT NULL UNIQUE,\n  created_at TIMESTAMP DEFAULT CURRENT_TIMESTAMP\n);", "Tạo bảng với khóa chính và ràng buộc"),
            e("identity-pg", "id BIGINT GENERATED ALWAYS AS IDENTITY PRIMARY KEY", "(PostgreSQL) Cột tự tăng theo chuẩn SQL"),
            e("auto-increment", "id BIGINT AUTO_INCREMENT PRIMARY KEY", "(MySQL) Cột tự tăng"),
            e("alter-add", "ALTER TABLE users ADD COLUMN phone VARCHAR(20);", "Thêm cột vào bảng"),
            e("index", "CREATE INDEX idx_orders_customer ON orders (customer_id);", "Tạo chỉ mục để tìm nhanh hơn"),
            e("transaction", "BEGIN;\nUPDATE accounts SET balance = balance - 100 WHERE id = 1;\nCOMMIT; -- or ROLLBACK;", "Giao dịch: tất cả cùng thành công hoặc cùng huỷ"),
            e("explain", "EXPLAIN ANALYZE SELECT * FROM orders WHERE customer_id = 1;", "Chạy và xem kế hoạch thực thi (PostgreSQL; MySQL 8.0.18+)"),
            e("show-tables", "SHOW TABLES;   -- MySQL\n\\dt            -- psql", "Liệt kê bảng: MySQL dùng SHOW TABLES, psql dùng \\dt"),
            e("describe", "DESCRIBE users;  -- MySQL\n\\d users        -- psql", "Xem cấu trúc một bảng"),
        ],
    },
    Sheet {
        id: "regex",
        name: "Biểu thức chính quy",
        icon: "regex",
        entries: &[
            e("dot", ".", "Một ký tự bất kỳ (trừ xuống dòng, nếu không bật cờ s)"),
            e("digit", "\\d", "Một chữ số; \\D là ký tự không phải số"),
            e("word", "\\w", "Chữ, số hoặc gạch dưới; \\W là ngược lại"),
            e("space", "\\s", "Khoảng trắng (cách, tab, xuống dòng); \\S là ngược lại"),
            e("set", "[abc]", "Một trong các ký tự a, b, c"),
            e("range", "[a-z0-9]", "Một ký tự trong khoảng"),
            e("not-set", "[^abc]", "Một ký tự không thuộc danh sách"),
            e("start", "^", "Đầu chuỗi (đầu dòng với cờ m)"),
            e("end", "$", "Cuối chuỗi (cuối dòng với cờ m)"),
            e("boundary", "\\bword\\b", "Ranh giới từ: khớp nguyên từ word"),
            e("star", "a*", "0 lần trở lên"),
            e("plus", "a+", "1 lần trở lên"),
            e("optional", "colou?r", "Ký tự đứng trước có hoặc không (color, colour)"),
            e("count", "a{2,5}", "Từ 2 đến 5 lần; {3} đúng 3 lần; {2,} ít nhất 2 lần"),
            e("lazy", ".*?", "Khớp ít nhất có thể (không tham lam)"),
            e("group", "(abc)", "Nhóm bắt, dùng lại bằng $1 hoặc \\1"),
            e("non-capture", "(?:abc)", "Nhóm nhưng không bắt"),
            e("named", "(?<year>\\d{4})", "Nhóm có tên (Python viết (?P<year>…))"),
            e("alternation", "cat|dog", "Cái này hoặc cái kia"),
            e("backreference", "(\\w)\\1", "Tham chiếu lại nhóm đã bắt: một ký tự lặp đôi"),
            e("lookahead", "foo(?=bar)", "foo khi ngay sau là bar (không lấy bar)"),
            e("neg-lookahead", "foo(?!bar)", "foo khi ngay sau không phải bar"),
            e("lookbehind", "(?<=\\$)\\d+", "Chuỗi số đứng sau dấu $ (không lấy dấu $)"),
            e("neg-lookbehind", "(?<![\\d-])\\d+", "Chuỗi số không đứng sau dấu trừ"),
            e("escape", "\\. \\* \\? \\( \\) \\[ \\\\", "Thêm \\ trước ký tự đặc biệt để khớp nguyên văn"),
            e("flag-i", "(?i)", "Không phân biệt hoa thường (cờ i)"),
            e("flag-m", "(?m)", "^ và $ khớp ở từng dòng (cờ m)"),
            e("flag-s", "(?s)", "Dấu . khớp cả xuống dòng (cờ s)"),
            e("email", "^[\\w.+-]+@[\\w-]+(\\.[\\w-]+)+$", "Email ở dạng đơn giản (không đủ theo chuẩn)"),
            e("ipv4", "^(\\d{1,3}\\.){3}\\d{1,3}$", "Dạng địa chỉ IPv4 (không kiểm tra giới hạn 255)"),
            e("date", "^\\d{4}-\\d{2}-\\d{2}$", "Ngày dạng YYYY-MM-DD"),
            e("phone-vn", "^(0|\\+84)\\d{9}$", "Số điện thoại Việt Nam 10 số (dạng đơn giản)"),
            e("trim", "^\\s+|\\s+$", "Khoảng trắng ở đầu hoặc cuối chuỗi"),
        ],
    },
    Sheet {
        id: "http-status",
        name: "Mã trạng thái HTTP",
        icon: "globe",
        entries: &[
            e("100", "100 Continue", "Máy chủ đã nhận phần đầu, máy khách gửi tiếp nội dung"),
            e("101", "101 Switching Protocols", "Chuyển giao thức, ví dụ nâng cấp lên WebSocket"),
            e("200", "200 OK", "Thành công"),
            e("201", "201 Created", "Đã tạo tài nguyên mới, thường kèm header Location"),
            e("202", "202 Accepted", "Đã nhận yêu cầu, sẽ xử lý sau"),
            e("204", "204 No Content", "Thành công, không có nội dung trả về"),
            e("206", "206 Partial Content", "Trả về một phần, theo header Range"),
            e("301", "301 Moved Permanently", "Đã chuyển hẳn sang địa chỉ khác"),
            e("302", "302 Found", "Chuyển hướng tạm thời"),
            e("303", "303 See Other", "Xem kết quả ở địa chỉ khác bằng GET (sau POST)"),
            e("304", "304 Not Modified", "Bản trong cache vẫn dùng được"),
            e("307", "307 Temporary Redirect", "Chuyển hướng tạm thời, giữ nguyên phương thức và nội dung"),
            e("308", "308 Permanent Redirect", "Chuyển hẳn, giữ nguyên phương thức và nội dung"),
            e("400", "400 Bad Request", "Yêu cầu sai cú pháp hoặc dữ liệu không hợp lệ"),
            e("401", "401 Unauthorized", "Chưa xác thực hoặc thông tin đăng nhập sai"),
            e("403", "403 Forbidden", "Đã xác thực nhưng không có quyền"),
            e("404", "404 Not Found", "Không tìm thấy tài nguyên"),
            e("405", "405 Method Not Allowed", "Địa chỉ này không hỗ trợ phương thức đó"),
            e("406", "406 Not Acceptable", "Không có dạng dữ liệu nào khớp header Accept"),
            e("408", "408 Request Timeout", "Máy khách gửi yêu cầu quá chậm"),
            e("409", "409 Conflict", "Xung đột với trạng thái hiện tại, ví dụ trùng dữ liệu"),
            e("410", "410 Gone", "Tài nguyên đã bị xoá vĩnh viễn"),
            e("412", "412 Precondition Failed", "Điều kiện If-Match / If-Unmodified-Since không thoả, ví dụ bản đã bị sửa"),
            e("413", "413 Content Too Large", "Nội dung gửi lên quá lớn"),
            e("415", "415 Unsupported Media Type", "Content-Type không được hỗ trợ"),
            e("422", "422 Unprocessable Content", "Đúng cú pháp nhưng dữ liệu không hợp lệ"),
            e("429", "429 Too Many Requests", "Gửi quá nhiều yêu cầu, xem Retry-After"),
            e("431", "431 Request Header Fields Too Large", "Header quá lớn, thường do cookie quá dài"),
            e("451", "451 Unavailable For Legal Reasons", "Bị chặn vì lý do pháp lý"),
            e("500", "500 Internal Server Error", "Lỗi không mong muốn ở máy chủ"),
            e("501", "501 Not Implemented", "Máy chủ không hỗ trợ chức năng này"),
            e("502", "502 Bad Gateway", "Proxy nhận phản hồi lỗi từ máy chủ phía sau"),
            e("503", "503 Service Unavailable", "Máy chủ quá tải hoặc đang bảo trì"),
            e("504", "504 Gateway Timeout", "Proxy chờ máy chủ phía sau quá lâu"),
        ],
    },
    Sheet {
        id: "http-headers",
        name: "Header HTTP",
        icon: "list",
        entries: &[
            e("content-type", "Content-Type: application/json; charset=utf-8", "Kiểu dữ liệu của nội dung"),
            e("accept", "Accept: application/json", "Kiểu dữ liệu máy khách muốn nhận"),
            e("authorization", "Authorization: Bearer <token>", "Gửi token xác thực"),
            e("basic-auth", "Authorization: Basic <base64(user:pass)>", "Xác thực cơ bản, tên và mật khẩu mã hóa Base64"),
            e("cache-no-store", "Cache-Control: no-store", "Không lưu phản hồi vào cache"),
            e("cache-no-cache", "Cache-Control: no-cache", "Được lưu cache nhưng phải hỏi lại máy chủ trước mỗi lần dùng"),
            e("cache-max-age", "Cache-Control: public, max-age=3600", "Cho phép cache trong 1 giờ"),
            e("etag", "ETag: \"33a64df5\"", "Mã phiên bản của tài nguyên"),
            e("if-none-match", "If-None-Match: \"33a64df5\"", "Chỉ trả nội dung nếu phiên bản đã đổi, không thì 304"),
            e("last-modified", "Last-Modified: Wed, 21 Oct 2015 07:28:00 GMT", "Thời điểm tài nguyên được sửa lần cuối"),
            e("content-length", "Content-Length: 348", "Độ dài nội dung, tính bằng byte"),
            e("content-encoding", "Content-Encoding: gzip", "Nội dung đã được nén"),
            e("accept-encoding", "Accept-Encoding: gzip, br", "Các kiểu nén máy khách hỗ trợ"),
            e("content-disposition", "Content-Disposition: attachment; filename=\"report.pdf\"", "Gợi ý trình duyệt tải về với tên tệp"),
            e("location", "Location: /users/42", "Địa chỉ chuyển hướng hoặc tài nguyên vừa tạo"),
            e("set-cookie", "Set-Cookie: id=abc; HttpOnly; Secure; SameSite=Lax", "Máy chủ đặt cookie"),
            e("cookie", "Cookie: id=abc; theme=dark", "Trình duyệt gửi các cookie đã lưu"),
            e("user-agent", "User-Agent: Mozilla/5.0 (...)", "Phần mềm gửi yêu cầu"),
            e("referer", "Referer: https://example.com/page", "Trang dẫn tới yêu cầu này"),
            e("origin", "Origin: https://app.example.com", "Nguồn gốc của yêu cầu, dùng cho CORS"),
            e("acao", "Access-Control-Allow-Origin: https://app.example.com", "CORS: nguồn gốc được phép đọc phản hồi"),
            e("acam", "Access-Control-Allow-Methods: GET, POST, PUT, DELETE", "CORS: các phương thức được phép"),
            e("acah", "Access-Control-Allow-Headers: Content-Type, Authorization", "CORS: các header máy khách được phép gửi"),
            e("acac", "Access-Control-Allow-Credentials: true", "CORS: cho gửi kèm cookie; khi đó Allow-Origin không được là *"),
            e("hsts", "Strict-Transport-Security: max-age=31536000; includeSubDomains", "Buộc trình duyệt chỉ dùng HTTPS trong một năm"),
            e("csp", "Content-Security-Policy: default-src 'self'", "Chỉ cho tải tài nguyên từ chính trang"),
            e("nosniff", "X-Content-Type-Options: nosniff", "Cấm trình duyệt tự đoán kiểu dữ liệu"),
            e("frame-options", "X-Frame-Options: DENY", "Cấm nhúng trang vào iframe (bản mới: CSP frame-ancestors)"),
            e("referrer-policy", "Referrer-Policy: strict-origin-when-cross-origin", "Chỉ gửi tên miền, không gửi đường dẫn, khi sang trang khác"),
            e("retry-after", "Retry-After: 120", "Số giây nên chờ trước khi thử lại"),
            e("range", "Range: bytes=0-1023", "Chỉ lấy một đoạn của tài nguyên"),
            e("x-forwarded-for", "X-Forwarded-For: 203.0.113.7, 10.0.0.1", "Địa chỉ IP gốc của máy khách đi qua proxy"),
            e("vary", "Vary: Accept-Encoding", "Cache phải phân biệt phản hồi theo header này"),
        ],
    },
    Sheet {
        id: "vim",
        name: "Vim cơ bản",
        icon: "edit",
        entries: &[
            e("esc", "Esc", "Về chế độ thường (Normal)"),
            e("i", "i", "Chèn trước con trỏ"),
            e("a", "a", "Chèn sau con trỏ"),
            e("o", "o / O", "Mở dòng mới bên dưới / bên trên"),
            e("write", ":w", "Lưu tệp"),
            e("quit", ":q", "Thoát"),
            e("write-quit", ":wq", "Lưu rồi thoát"),
            e("force-quit", ":q!", "Thoát, bỏ mọi thay đổi"),
            e("hjkl", "h j k l", "Sang trái, xuống, lên, sang phải"),
            e("words", "w / b", "Tới đầu từ kế tiếp / trước đó"),
            e("line-ends", "0 / $", "Đầu dòng / cuối dòng"),
            e("file-ends", "gg / G", "Đầu tệp / cuối tệp"),
            e("goto-line", ":42", "Tới dòng 42"),
            e("dd", "dd", "Cắt cả dòng"),
            e("yy", "yy", "Sao chép cả dòng"),
            e("p", "p / P", "Dán sau / trước con trỏ"),
            e("x", "x", "Xoá ký tự dưới con trỏ"),
            e("dw", "dw", "Xoá tới đầu từ kế tiếp"),
            e("ciw", "ciw", "Xoá từ dưới con trỏ và chuyển sang chèn"),
            e("undo", "u", "Hoàn tác"),
            e("redo", "Ctrl+r", "Làm lại"),
            e("repeat", ".", "Lặp lại thao tác sửa vừa rồi"),
            e("search", "/text", "Tìm xuống; n tới kết quả sau, N kết quả trước"),
            e("star", "*", "Tìm từ đang ở dưới con trỏ"),
            e("replace", ":%s/old/new/g", "Thay tất cả trong tệp"),
            e("replace-confirm", ":%s/old/new/gc", "Thay tất cả, hỏi từng chỗ"),
            e("visual", "v / V / Ctrl+v", "Chọn theo ký tự / dòng / khối"),
            e("indent", ">> / <<", "Thụt lề / bỏ thụt lề dòng"),
            e("number", ":set number", "Hiện số dòng"),
            e("edit", ":e <file>", "Mở tệp khác"),
            e("split", ":sp / :vsp", "Chia cửa sổ ngang / dọc"),
            e("window", "Ctrl+w w", "Chuyển sang cửa sổ kế tiếp"),
            e("half-page", "Ctrl+d / Ctrl+u", "Cuộn xuống / lên nửa trang"),
            e("match-pair", "%", "Nhảy tới dấu ngoặc tương ứng"),
            e("ci-quote", "ci\"", "Thay nội dung trong cặp dấu nháy kép (ci( với ngoặc tròn)"),
            e("noh", ":noh", "Tắt tô sáng kết quả tìm"),
        ],
    },
    Sheet {
        id: "markdown",
        name: "Markdown",
        icon: "markdown",
        entries: &[
            e("h1", "# Heading 1", "Tiêu đề cấp 1"),
            e("h2", "## Heading 2", "Tiêu đề cấp 2 (tới ###### là cấp 6)"),
            e("bold", "**bold**", "Chữ đậm"),
            e("italic", "*italic*", "Chữ nghiêng"),
            e("strike", "~~strike~~", "Gạch ngang (GFM)"),
            e("inline-code", "`code`", "Mã trong dòng"),
            e("code-block", "```js\nconsole.log(1);\n```", "Khối mã có tô màu theo ngôn ngữ"),
            e("link", "[text](https://example.com)", "Liên kết"),
            e("ref-link", "[text][id]\n\n[id]: https://example.com", "Liên kết tham chiếu, khai báo địa chỉ ở chỗ khác"),
            e("autolink", "<https://example.com>", "Liên kết tự động từ địa chỉ"),
            e("image", "![alt text](image.png)", "Chèn ảnh"),
            e("ul", "- item\n  - nested item", "Danh sách gạch đầu dòng, thụt 2 dấu cách để lồng"),
            e("ol", "1. first\n2. second", "Danh sách đánh số"),
            e("task", "- [ ] todo\n- [x] done", "Danh sách việc cần làm (GFM)"),
            e("quote", "> quoted text", "Trích dẫn"),
            e("hr", "---", "Đường kẻ ngang"),
            e("table", "| Name | Age |\n|:-----|----:|\n| An   |  30 |", "Bảng; dấu : quy định căn trái / phải (GFM)"),
            e("line-break", "line one  \nline two", "Hai dấu cách cuối dòng để xuống dòng mà không sang đoạn mới"),
            e("escape", "\\*not italic\\*", "Thêm \\ để hiện ký tự đặc biệt nguyên văn"),
            e("footnote", "Text[^1]\n\n[^1]: The note.", "Chú thích cuối trang (GFM)"),
            e("details", "<details>\n<summary>More</summary>\n\nHidden text\n</details>", "Phần thu gọn, bấm để mở (HTML trong Markdown)"),
            e("comment", "<!-- hidden comment -->", "Ghi chú không hiển thị"),
        ],
    },
    Sheet {
        id: "cron",
        name: "Cron",
        icon: "clock",
        entries: &[
            e("format", "* * * * * command", "5 trường: phút, giờ, ngày, tháng, thứ (0–7, 0 và 7 là Chủ nhật)"),
            e("every-5", "*/5 * * * *", "Mỗi 5 phút"),
            e("hourly", "0 * * * *", "Đầu mỗi giờ"),
            e("every-6h", "0 */6 * * *", "Mỗi 6 giờ (0h, 6h, 12h, 18h)"),
            e("daily-2am", "0 2 * * *", "2 giờ sáng mỗi ngày"),
            e("twice", "0 9,18 * * *", "9 giờ và 18 giờ mỗi ngày"),
            e("weekdays", "30 8 * * 1-5", "8 giờ 30 từ thứ Hai đến thứ Sáu"),
            e("office-hours", "*/15 9-17 * * 1-5", "Mỗi 15 phút trong giờ hành chính các ngày thường"),
            e("sunday", "0 0 * * 0", "Nửa đêm mỗi Chủ nhật"),
            e("monthly", "0 0 1 * *", "Nửa đêm ngày 1 mỗi tháng"),
            e("yearly", "0 0 1 1 *", "Nửa đêm ngày 1 tháng 1"),
            e("dom-or-dow", "0 0 13 * 5", "Ngày 13 HOẶC mọi thứ Sáu: đặt cả hai trường thì cron lấy hợp"),
            e("reboot", "@reboot command", "Chạy một lần khi máy khởi động"),
            e("at-hourly", "@hourly", "Như 0 * * * *"),
            e("at-daily", "@daily", "Như 0 0 * * *"),
            e("at-weekly", "@weekly", "Như 0 0 * * 0"),
            e("at-monthly", "@monthly", "Như 0 0 1 * *"),
            e("log", "0 2 * * * /opt/backup.sh >> /var/log/backup.log 2>&1", "Ghi kết quả và lỗi của tác vụ vào tệp log"),
            e("percent", "0 0 * * * tar -czf /bak/$(date +\\%F).tgz /data", "Trong crontab, % phải viết là \\%"),
            e("path", "PATH=/usr/local/bin:/usr/bin:/bin", "Cron chạy với PATH tối giản; khai báo ở đầu crontab"),
            e("mailto", "MAILTO=\"\"", "Không gửi thư kết quả tác vụ"),
            e("edit", "crontab -e", "Sửa crontab của người dùng hiện tại"),
            e("list", "crontab -l", "Xem crontab hiện tại"),
            e("remove", "crontab -r", "Xoá toàn bộ crontab (không hỏi lại)"),
        ],
    },
    Sheet {
        id: "kubectl",
        name: "Kubernetes (kubectl)",
        icon: "cloud",
        entries: &[
            e("get-pods-all", "kubectl get pods -A", "Pod của mọi namespace"),
            e("get-pods-wide", "kubectl get pods -o wide", "Pod kèm node và IP"),
            e("get-pods-label", "kubectl get pods -l app=<name> -w", "Pod theo nhãn, cập nhật liên tục khi có thay đổi"),
            e("get-all", "kubectl get deploy,svc,ingress", "Deployment, service và ingress của namespace"),
            e("describe", "kubectl describe pod <pod>", "Chi tiết và sự kiện của một pod"),
            e("yaml", "kubectl get pod <pod> -o yaml", "Xem định nghĩa đầy đủ dạng YAML"),
            e("logs", "kubectl logs -f <pod>", "Theo dõi log của pod"),
            e("logs-deploy", "kubectl logs -f deploy/<name> -c <container>", "Log của một container trong deployment"),
            e("logs-previous", "kubectl logs <pod> --previous", "Log của lần chạy trước (khi pod bị khởi động lại)"),
            e("exec", "kubectl exec -it <pod> -- sh", "Mở shell trong pod"),
            e("apply", "kubectl apply -f manifest.yaml", "Tạo hoặc cập nhật tài nguyên từ tệp"),
            e("diff", "kubectl diff -f manifest.yaml", "Xem trước thay đổi trước khi apply"),
            e("delete", "kubectl delete -f manifest.yaml", "Xoá các tài nguyên định nghĩa trong tệp"),
            e("scale", "kubectl scale deploy/<name> --replicas=3", "Đổi số bản chạy"),
            e("set-image", "kubectl set image deploy/<name> <container>=<image>:<tag>", "Cập nhật image của deployment"),
            e("rollout-status", "kubectl rollout status deploy/<name>", "Theo dõi tiến độ triển khai"),
            e("rollout-undo", "kubectl rollout undo deploy/<name>", "Quay về phiên bản trước"),
            e("rollout-restart", "kubectl rollout restart deploy/<name>", "Khởi động lại lần lượt các pod"),
            e("port-forward", "kubectl port-forward svc/<name> 8080:80", "Chuyển cổng 8080 của máy vào cổng 80 của service"),
            e("contexts", "kubectl config get-contexts", "Liệt kê các cụm (context) đã cấu hình"),
            e("use-context", "kubectl config use-context <name>", "Chuyển sang cụm khác"),
            e("namespace", "kubectl config set-context --current --namespace=<ns>", "Đặt namespace mặc định"),
            e("top", "kubectl top pods", "CPU và RAM của pod (cần metrics-server)"),
            e("events", "kubectl get events --sort-by=.metadata.creationTimestamp", "Sự kiện theo thứ tự thời gian"),
            e("secret", "kubectl create secret generic <name> --from-literal=password=<value>", "Tạo secret từ giá trị"),
            e("secret-read", "kubectl get secret <name> -o jsonpath='{.data.password}' | base64 -d", "Đọc một khóa của secret"),
            e("debug-pod", "kubectl run tmp --rm -it --image=busybox -- sh", "Pod tạm để gỡ lỗi, tự xoá khi thoát"),
            e("cp", "kubectl cp <pod>:/path/file ./file", "Sao chép tệp từ pod ra máy"),
            e("drain", "kubectl drain <node> --ignore-daemonsets", "Chuyển pod khỏi node để bảo trì"),
            e("uncordon", "kubectl uncordon <node>", "Cho node nhận pod trở lại sau bảo trì"),
            e("explain", "kubectl explain deployment.spec", "Giải thích các trường của tài nguyên"),
            e("api-resources", "kubectl api-resources", "Các loại tài nguyên cụm hỗ trợ"),
        ],
    },
    Sheet {
        id: "ssh",
        name: "SSH / SCP",
        icon: "key",
        entries: &[
            e("connect", "ssh user@host", "Kết nối tới máy chủ"),
            e("port", "ssh -p 2222 user@host", "Kết nối qua cổng khác"),
            e("identity", "ssh -i ~/.ssh/id_ed25519 user@host", "Dùng một khóa riêng cụ thể"),
            e("keygen", "ssh-keygen -t ed25519 -C \"you@example.com\"", "Tạo cặp khóa mới"),
            e("copy-id", "ssh-copy-id user@host", "Cài khóa công khai lên máy chủ để đăng nhập không cần mật khẩu"),
            e("agent", "eval \"$(ssh-agent -s)\" && ssh-add", "Nạp khóa vào ssh-agent để khỏi nhập passphrase nhiều lần"),
            e("config", "Host prod\n  HostName 203.0.113.10\n  User deploy\n  Port 2222\n  IdentityFile ~/.ssh/id_ed25519", "Khai báo trong ~/.ssh/config, sau đó chỉ cần ssh prod"),
            e("command", "ssh user@host 'df -h'", "Chạy một lệnh trên máy chủ rồi thoát"),
            e("local-forward", "ssh -L 5433:localhost:5432 user@host", "Mở cổng 5433 trên máy mình tới cổng 5432 phía máy chủ"),
            e("remote-forward", "ssh -R 8080:localhost:3000 user@host", "Cho máy chủ truy cập cổng 3000 của máy mình qua cổng 8080"),
            e("socks", "ssh -D 1080 user@host", "Proxy SOCKS qua máy chủ"),
            e("tunnel-only", "ssh -N -f -L 5433:localhost:5432 user@host", "Chỉ mở đường hầm, chạy nền, không mở shell"),
            e("jump", "ssh -J user@bastion user@internal", "Đi qua máy trung gian (bastion)"),
            e("verbose", "ssh -v user@host", "In chi tiết quá trình kết nối để gỡ lỗi"),
            e("known-hosts", "ssh-keygen -R host", "Xoá khóa cũ của máy chủ khỏi known_hosts"),
            e("key-perms", "chmod 700 ~/.ssh && chmod 600 ~/.ssh/id_ed25519", "Quyền đúng cho thư mục và khóa riêng"),
            e("scp-up", "scp file.txt user@host:/tmp/", "Gửi tệp lên máy chủ"),
            e("scp-down", "scp user@host:/var/log/app.log .", "Tải tệp từ máy chủ về"),
            e("scp-dir", "scp -r dir/ user@host:/srv/", "Sao chép cả thư mục"),
            e("scp-port", "scp -P 2222 file.txt user@host:~", "scp dùng -P (chữ hoa) để chọn cổng"),
            e("rsync", "rsync -avz --progress dir/ user@host:/srv/dir/", "Đồng bộ thư mục, chỉ gửi phần thay đổi"),
            e("rsync-delete", "rsync -avz --delete dir/ user@host:/srv/dir/", "Đồng bộ và xoá tệp không còn ở nguồn"),
            e("sftp", "sftp user@host", "Phiên truyền tệp tương tác (get, put, ls)"),
            e("fingerprint", "ssh-keygen -lf ~/.ssh/id_ed25519.pub", "Xem dấu vân tay của khóa"),
            e("escape-quit", "Enter ~ .", "Gõ lần lượt để ngắt một phiên SSH bị treo"),
        ],
    },
    Sheet {
        id: "rust",
        name: "Rust",
        icon: "code",
        entries: &[
            e("new", "cargo new myapp", "Tạo dự án chương trình mới (--lib cho thư viện)"),
            e("run", "cargo run --release", "Build bản tối ưu rồi chạy"),
            e("check", "cargo check", "Kiểm tra lỗi biên dịch, nhanh hơn build"),
            e("test", "cargo test -- --nocapture", "Chạy test, in cả println! của test"),
            e("test-one", "cargo test tests::parse_empty -- --exact", "Chạy đúng một test theo tên đầy đủ (bỏ --exact để lọc theo phần tên)"),
            e("clippy", "cargo clippy --all-targets -- -D warnings", "Lint, coi mọi cảnh báo là lỗi"),
            e("fmt", "cargo fmt --all", "Định dạng toàn bộ mã nguồn"),
            e("add", "cargo add serde --features derive", "Thêm thư viện vào Cargo.toml"),
            e("tree", "cargo tree -i <crate>", "Xem crate nào kéo một thư viện vào"),
            e("doc", "cargo doc --open", "Tạo tài liệu và mở trong trình duyệt"),
            e("struct", "#[derive(Debug, Clone, PartialEq)]\nstruct Point { x: f64, y: f64 }", "Khai báo struct kèm các trait thường dùng"),
            e("enum", "enum Shape { Circle(f64), Rect { w: f64, h: f64 } }", "Enum có dữ liệu đi kèm"),
            e("match", "match v {\n    Some(x) if x > 0 => x,\n    Some(_) | None => 0,\n}", "So khớp mẫu, có điều kiện phụ"),
            e("if-let", "if let Some(x) = opt { /* … */ }", "Chỉ xử lý khi khớp một mẫu"),
            e("let-else", "let Some(x) = opt else { return; };", "Lấy giá trị hoặc thoát sớm"),
            e("question", "let n: i32 = s.parse()?;", "Trả lỗi về hàm gọi bằng toán tử ?"),
            e("result", "fn read() -> Result<String, Box<dyn std::error::Error>> {\n    Ok(std::fs::read_to_string(\"a.txt\")?)\n}", "Hàm trả Result với kiểu lỗi chung"),
            e("iter", "let v: Vec<i32> = xs.iter().filter(|x| **x > 0).map(|x| x * 2).collect();", "Lọc và biến đổi bằng iterator"),
            e("hashmap", "*map.entry(key).or_insert(0) += 1;", "Đếm số lần xuất hiện bằng HashMap"),
            e("string", "let s = format!(\"{name} is {age}\");", "Tạo chuỗi có biến lồng vào"),
            e("impl-trait", "impl std::fmt::Display for Point {\n    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {\n        write!(f, \"({}, {})\", self.x, self.y)\n    }\n}", "Cài trait Display để in bằng {}"),
            e("generic", "fn largest<T: PartialOrd + Copy>(xs: &[T]) -> T", "Hàm generic có ràng buộc trait"),
            e("arc-mutex", "let n = Arc::new(Mutex::new(0));\n*n.lock().unwrap() += 1;", "Chia sẻ dữ liệu có khóa giữa các luồng"),
            e("thread", "let h = std::thread::spawn(move || work());\nh.join().unwrap();", "Chạy việc trên luồng khác rồi đợi"),
            e("test-mod", "#[cfg(test)]\nmod tests {\n    use super::*;\n    #[test]\n    fn works() { assert_eq!(2 + 2, 4); }\n}", "Khung module test"),
            e("lifetime", "fn first<'a>(a: &'a str, b: &str) -> &'a str", "Chú thích vòng đời cho tham chiếu trả về"),
        ],
    },
    Sheet {
        id: "python",
        name: "Python",
        icon: "terminal",
        entries: &[
            e("venv", "python -m venv .venv", "Tạo môi trường ảo trong thư mục .venv"),
            e("activate", ".venv\\Scripts\\activate   # Windows\nsource .venv/bin/activate  # Linux, macOS", "Kích hoạt môi trường ảo"),
            e("pip-install", "pip install -r requirements.txt", "Cài các thư viện trong requirements.txt"),
            e("pip-freeze", "pip freeze > requirements.txt", "Ghi danh sách thư viện đang cài"),
            e("http-server", "python -m http.server 8000", "Phục vụ thư mục hiện tại qua HTTP"),
            e("json-tool", "python -m json.tool data.json", "Định dạng đẹp một tệp JSON"),
            e("main", "if __name__ == \"__main__\":\n    main()", "Chỉ chạy khi tệp được chạy trực tiếp"),
            e("fstring", "f\"{name!r} has {total:,.2f} ({ratio:.1%})\"", "f-string: repr, phân cách nghìn, phần trăm"),
            e("list-comp", "[x * 2 for x in xs if x > 0]", "Tạo list bằng biểu thức gọn"),
            e("dict-comp", "{k: v for k, v in pairs if v is not None}", "Tạo dict bằng biểu thức gọn"),
            e("enumerate", "for i, item in enumerate(items, start=1):", "Lặp kèm số thứ tự"),
            e("zip", "for a, b in zip(xs, ys, strict=True):", "Lặp song song hai danh sách (báo lỗi nếu khác độ dài)"),
            e("sorted", "sorted(users, key=lambda u: (u.age, u.name), reverse=True)", "Sắp xếp theo nhiều khoá"),
            e("with-open", "with open(\"a.txt\", encoding=\"utf-8\") as f:\n    lines = f.read().splitlines()", "Đọc tệp văn bản, tự đóng tệp"),
            e("pathlib", "from pathlib import Path\nfor p in Path(\".\").rglob(\"*.py\"):\n    print(p)", "Duyệt tệp đệ quy bằng pathlib"),
            e("try", "try:\n    x = int(s)\nexcept ValueError as e:\n    print(e)\nfinally:\n    cleanup()", "Bắt lỗi và dọn dẹp"),
            e("dataclass", "from dataclasses import dataclass\n\n@dataclass\nclass Point:\n    x: float\n    y: float = 0.0", "Lớp dữ liệu tự sinh __init__, __repr__, __eq__"),
            e("typing", "def find(xs: list[int], v: int) -> int | None:", "Gợi ý kiểu cho tham số và kết quả"),
            e("counter", "from collections import Counter\nCounter(words).most_common(3)", "Đếm và lấy 3 phần tử nhiều nhất"),
            e("defaultdict", "from collections import defaultdict\ngroups = defaultdict(list)", "Dict tự tạo giá trị mặc định"),
            e("json", "import json\ndata = json.loads(text)\ntext = json.dumps(data, ensure_ascii=False, indent=2)", "Đọc và ghi JSON, giữ nguyên tiếng Việt"),
            e("datetime", "from datetime import datetime\ndatetime.now().strftime(\"%Y-%m-%d %H:%M\")", "Ngày giờ hiện tại thành chuỗi"),
            e("argparse", "import argparse\nap = argparse.ArgumentParser()\nap.add_argument(\"path\")\nargs = ap.parse_args()", "Đọc tham số dòng lệnh"),
            e("requests", "import requests\nr = requests.get(url, timeout=10)\nr.raise_for_status()\ndata = r.json()", "Gọi HTTP GET và đọc JSON (cần cài requests)"),
            e("pytest", "pytest -q -k \"parse and not slow\"", "Chạy test pytest theo biểu thức tên"),
            e("asyncio", "import asyncio\nasync def main():\n    await asyncio.gather(job(1), job(2))\nasyncio.run(main())", "Chạy nhiều tác vụ bất đồng bộ cùng lúc"),
        ],
    },
    Sheet {
        id: "sql-window",
        name: "SQL: hàm cửa sổ",
        icon: "table",
        entries: &[
            e("row-number", "ROW_NUMBER() OVER (ORDER BY created_at)", "Đánh số thứ tự liên tục 1, 2, 3…"),
            e("partition", "ROW_NUMBER() OVER (PARTITION BY dept ORDER BY salary DESC)", "Đánh số lại từ 1 trong từng nhóm"),
            e("rank", "RANK() OVER (ORDER BY score DESC)", "Xếp hạng, bằng điểm thì cùng hạng và bỏ số (1, 1, 3)"),
            e("dense-rank", "DENSE_RANK() OVER (ORDER BY score DESC)", "Xếp hạng không bỏ số (1, 1, 2)"),
            e("ntile", "NTILE(4) OVER (ORDER BY total)", "Chia thành 4 nhóm gần bằng nhau (tứ phân vị)"),
            e("percent-rank", "PERCENT_RANK() OVER (ORDER BY total)", "Vị trí tương đối từ 0 đến 1"),
            e("lag", "LAG(total, 1, 0) OVER (ORDER BY day)", "Giá trị của dòng trước (mặc định 0)"),
            e("lead", "LEAD(total) OVER (ORDER BY day)", "Giá trị của dòng sau"),
            e("first-value", "FIRST_VALUE(price) OVER (PARTITION BY item ORDER BY day)", "Giá trị đầu tiên trong nhóm"),
            e("last-value", "LAST_VALUE(price) OVER (PARTITION BY item ORDER BY day\n  ROWS BETWEEN UNBOUNDED PRECEDING AND UNBOUNDED FOLLOWING)", "Giá trị cuối nhóm; cần khung cả nhóm"),
            e("running-total", "SUM(amount) OVER (ORDER BY day ROWS UNBOUNDED PRECEDING)", "Tổng luỹ kế"),
            e("moving-avg", "AVG(amount) OVER (ORDER BY day ROWS BETWEEN 6 PRECEDING AND CURRENT ROW)", "Trung bình trượt 7 dòng"),
            e("share", "amount * 100.0 / SUM(amount) OVER (PARTITION BY dept)", "Tỷ lệ phần trăm trong nhóm"),
            e("count-over", "COUNT(*) OVER (PARTITION BY customer_id)", "Số dòng của nhóm, gắn vào từng dòng"),
            e("top-n", "SELECT * FROM (\n  SELECT *, ROW_NUMBER() OVER (PARTITION BY dept ORDER BY salary DESC) AS rn FROM emp\n) t WHERE rn <= 3;", "Lấy 3 dòng đầu của mỗi nhóm"),
            e("dedupe", "DELETE FROM t WHERE id IN (\n  SELECT id FROM (\n    SELECT id, ROW_NUMBER() OVER (PARTITION BY email ORDER BY id) AS rn FROM t\n  ) x WHERE rn > 1\n);", "Xoá bản trùng, giữ dòng có id nhỏ nhất"),
            e("named-window", "SELECT SUM(x) OVER w, AVG(x) OVER w FROM t\nWINDOW w AS (PARTITION BY g ORDER BY d);", "Đặt tên cửa sổ để dùng lại"),
            e("range", "SUM(amount) OVER (ORDER BY day RANGE BETWEEN INTERVAL '7 days' PRECEDING AND CURRENT ROW)", "(PostgreSQL) Khung theo khoảng giá trị, không theo số dòng"),
            e("filter", "COUNT(*) FILTER (WHERE status = 'paid') OVER (PARTITION BY customer_id)", "(PostgreSQL) Đếm có điều kiện trong cửa sổ"),
            e("gaps", "day - CAST(ROW_NUMBER() OVER (ORDER BY day) AS int) AS grp", "Tìm chuỗi ngày liên tiếp (gaps and islands, PostgreSQL)"),
        ],
    },
    Sheet {
        id: "css-layout",
        name: "CSS Flexbox / Grid",
        icon: "sliders",
        entries: &[
            e("flex", "display: flex;", "Bật flexbox: con xếp thành hàng"),
            e("direction", "flex-direction: column;", "Xếp con theo cột (row-reverse, column-reverse)"),
            e("justify", "justify-content: space-between;", "Chia khoảng theo trục chính (center, flex-end, space-around, space-evenly)"),
            e("align-items", "align-items: center;", "Căn theo trục phụ (stretch, flex-start, baseline)"),
            e("center", "display: flex;\njustify-content: center;\nalign-items: center;", "Căn giữa cả hai chiều"),
            e("wrap", "flex-wrap: wrap;", "Cho con xuống dòng khi hết chỗ"),
            e("gap", "gap: 12px 16px;", "Khoảng cách giữa các con (hàng, cột), dùng cho cả flex và grid"),
            e("grow", "flex: 1;", "Con giãn ra chiếm phần còn trống"),
            e("flex-shorthand", "flex: 0 0 200px;", "Không giãn, không co, rộng 200px"),
            e("min-width", "min-width: 0;", "Cho phép con flex co nhỏ hơn nội dung (sửa tràn chữ)"),
            e("align-self", "align-self: flex-end;", "Căn riêng một con"),
            e("order", "order: -1;", "Đổi thứ tự hiển thị của một con"),
            e("push-right", "margin-left: auto;", "Đẩy con (và các con sau) sang phải"),
            e("grid", "display: grid;\ngrid-template-columns: repeat(3, 1fr);", "Lưới 3 cột bằng nhau"),
            e("auto-fill", "grid-template-columns: repeat(auto-fill, minmax(200px, 1fr));", "Lưới tự chia số cột theo chiều rộng"),
            e("areas", "grid-template-areas:\n  \"head head\"\n  \"side main\";\ngrid-template-columns: 240px 1fr;", "Đặt tên vùng cho bố cục trang"),
            e("grid-area", "grid-area: main;", "Đặt phần tử vào vùng đã đặt tên"),
            e("span", "grid-column: 1 / -1;", "Trải từ cột đầu tới cột cuối"),
            e("span-n", "grid-column: span 2;", "Chiếm 2 cột"),
            e("rows", "grid-template-rows: auto 1fr auto;", "Đầu, thân giãn, chân trang"),
            e("place-items", "place-items: center;", "Căn giữa mọi ô của grid (align + justify)"),
            e("place-self", "place-self: end center;", "Căn riêng một ô của grid"),
            e("auto-flow", "grid-auto-flow: dense;", "Lấp chỗ trống bằng các phần tử sau"),
            e("auto-rows", "grid-auto-rows: minmax(100px, auto);", "Chiều cao các hàng tự sinh"),
            e("subgrid", "grid-template-columns: subgrid;", "Con dùng chung đường lưới với cha"),
            e("container-query", ".wrap { container-type: inline-size; }\n@container (min-width: 600px) { .card { display: grid; } }", "Đổi bố cục theo chiều rộng khung chứa"),
        ],
    },
];

// ---- end data ----

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_snippet_is_cut_at_matches_and_blanks() {
        assert_eq!(parts(0, &[], &[]), vec![]);
        assert_eq!(parts(4, &[], &[]), vec![(0..4, false, false)]);
        assert_eq!(parts(10, &[2..6], &[4..8]), vec![(0..2, false, false), (2..4, true, false), (4..6, true, true), (6..8, false, true), (8..10, false, false)]);
        assert_eq!(parts(5, &[0..5], &[0..5]), vec![(0..5, true, true)]);
    }
    use std::collections::HashSet;

    #[test]
    fn fold_drops_case_and_vietnamese_marks() {
        assert_eq!(fold("Trạng Thái NHÁNH"), "trang thai nhanh");
        assert_eq!(fold("Đổi tên"), "doi ten");
        // Decomposed marks (combining characters) are dropped too.
        assert_eq!(fold("Nha\u{301}nh"), "nhanh");
        assert_eq!(words("  Xóa   THƯ mục "), vec!["xoa", "thu", "muc"]);
    }

    #[test]
    fn search_ignores_marks_and_case() {
        let git_status = find("git:status", &[]).unwrap();
        for q in ["trạng thái", "trang thai", "TRANG THAI", "Trạng"] {
            assert!(search(q, &[]).contains(&git_status), "{q}");
        }
    }

    #[test]
    fn search_needs_every_word_and_matches_snippets() {
        let r = search("docker logs", &[]);
        assert!(r.contains(&find("docker:logs", &[]).unwrap()));
        assert!(r.iter().all(|&(si, _)| SHEETS[si].id == "docker"), "every word must match");
        assert!(search("kubectl port-forward", &[]).contains(&find("kubectl:port-forward", &[]).unwrap()));
        assert!(search("404", &[]).contains(&find("http-status:404", &[]).unwrap()));
        assert!(search("zzzz qqqq", &[]).is_empty());
        assert!(search("   ", &[]).is_empty());
    }

    #[test]
    fn search_groups_by_sheet_with_snippet_matches_first() {
        let r = search("log", &[]);
        let mut sheets: Vec<usize> = r.iter().map(|x| x.0).collect();
        sheets.dedup();
        let mut sorted = sheets.clone();
        sorted.sort();
        sorted.dedup();
        assert_eq!(sheets, sorted, "results are grouped by sheet in sheet order");
        for si in sorted {
            let in_code: Vec<bool> = r.iter().filter(|x| x.0 == si).map(|&(si, ei)| fold(SHEETS[si].entries[ei].code).contains("log")).collect();
            assert!(in_code.windows(2).all(|w| w[0] >= w[1]), "snippet matches first in {}", SHEETS[si].id);
        }
    }

    #[test]
    fn data_has_no_empty_fields_or_duplicate_ids() {
        let mut sheet_ids = HashSet::new();
        let mut entry_ids = HashSet::new();
        for s in SHEETS {
            assert!(!s.id.trim().is_empty() && !s.name.trim().is_empty() && !s.icon.trim().is_empty(), "sheet {}", s.id);
            assert!(!s.id.contains(':'), "sheet id {}", s.id);
            assert!(sheet_ids.insert(s.id), "duplicate sheet id {}", s.id);
            assert!((15..=40).contains(&s.entries.len()), "{} has {} entries", s.id, s.entries.len());
            let mut codes = HashSet::new();
            for e in s.entries {
                let id = entry_id(s, e);
                assert!(!e.key.trim().is_empty() && !e.code.trim().is_empty() && !e.desc.trim().is_empty(), "{id}");
                assert_eq!(e.desc.trim(), e.desc, "{id}: description has outer spaces");
                assert!(!e.desc.contains('\n'), "{id}: description is one line");
                assert_eq!(e.code.trim(), e.code, "{id}: snippet has outer spaces");
                assert!(entry_ids.insert(id.clone()), "duplicate id {id}");
                assert!(codes.insert(e.code), "{id}: same snippet twice in {}", s.id);
                assert_eq!(find(&id, &[]), Some((SHEETS.iter().position(|x| x.id == s.id).unwrap(), s.entries.iter().position(|x| x.key == e.key).unwrap())));
            }
        }
        assert_eq!(SHEETS.len(), 17);
    }

    #[test]
    fn view_lists_sheet_favourites_or_results() {
        assert_eq!(view(Pick::Sheet(1), "", &[], &[]).len(), SHEETS[1].entries.len());
        let favs = vec!["ssh:connect".to_string(), "no:such".to_string(), "git:status".to_string()];
        assert_eq!(view(Pick::Favorites, "", &favs, &[]), vec![find("ssh:connect", &[]).unwrap(), find("git:status", &[]).unwrap()]);
        assert_eq!(view(Pick::Favorites, "cherry", &favs, &[]), search("cherry", &[]));
        assert!(view(Pick::Sheet(99), "", &[], &[]).is_empty());
    }

    #[test]
    fn recent_history_is_newest_first_unique_and_capped() {
        let mut r = Vec::new();
        push_recent(&mut r, "git:status", 3);
        push_recent(&mut r, "ssh:connect", 3);
        push_recent(&mut r, "git:status", 3);
        assert_eq!(r, vec!["git:status".to_string(), "ssh:connect".to_string()]);
        push_recent(&mut r, "a:1", 3);
        push_recent(&mut r, "a:2", 3);
        assert_eq!(r, vec!["a:2".to_string(), "a:1".to_string(), "git:status".to_string()]);
        // Ids no longer there are skipped in the list (and kept in the file).
        let r = vec!["no:such".to_string(), "ssh:connect".to_string(), "custom:k".to_string()];
        let mine = vec![Custom { key: "k".into(), code: "ls".into(), desc: String::new() }];
        assert_eq!(recent_view(&r, &mine), vec![find("ssh:connect", &[]).unwrap(), (custom_si(), 0)]);
        // Old files have no history; a saved one is cleaned and comes back.
        assert!(from_json("{}").unwrap().recent.is_empty());
        let s = from_json(r#"{"recent":["a:b","a:b","","c:d"],"sheet":"recent"}"#).unwrap();
        assert_eq!(s.recent, vec!["a:b".to_string(), "c:d".to_string()]);
        assert_eq!(from_json(&to_json(&s)).unwrap(), s);
        let long = Saved { recent: (0..100).map(|i| format!("x:{i}")).collect(), ..Default::default() };
        assert_eq!(from_json(&to_json(&long)).unwrap().recent.len(), RECENT_MAX);
    }

    #[test]
    fn toggle_adds_and_removes() {
        let mut f = Vec::new();
        assert!(toggle(&mut f, "git:status"));
        assert!(toggle(&mut f, "sql:select"));
        assert!(!toggle(&mut f, "git:status"));
        assert_eq!(f, vec!["sql:select".to_string()]);
    }

    #[test]
    fn saved_round_trips_and_cleans_up() {
        let s = Saved { version: 2, favorites: vec!["git:status".into(), "future:entry".into()], sheet: "fav".into(), custom: vec![Custom { key: "a1".into(), code: "ls".into(), desc: "x".into() }], ..Default::default() };
        assert_eq!(from_json(&to_json(&s)).unwrap(), s);
        let s = from_json("\u{feff}{\"favorites\":[\"a:b\",\"a:b\",\"\",\"c:d\"]}").unwrap();
        assert_eq!(s.favorites, vec!["a:b".to_string(), "c:d".to_string()]);
        assert_eq!(s.sheet, "");
        assert!(from_json("not json").is_err());
    }

    #[test]
    fn short_keeps_the_first_line() {
        assert_eq!(short("git status"), "git status");
        assert_eq!(short("BEGIN;\nCOMMIT;"), "BEGIN;…");
        assert_eq!(short(&"x".repeat(80)).chars().count(), 61);
    }

    fn own() -> Vec<Custom> {
        vec![
            Custom { key: "a".into(), code: "npm run dev -- --port 5174".into(), desc: "Chạy máy chủ phát triển".into() },
            Custom { key: "b".into(), code: "git log --author=me".into(), desc: "".into() },
        ]
    }

    #[test]
    fn custom_entries_are_found_listed_and_searched() {
        let c = own();
        assert_eq!(find("custom:b", &c), Some((custom_si(), 1)));
        assert_eq!(find("custom:zz", &c), None);
        let it = item(&c, custom_si(), 0).unwrap();
        assert!(it.custom);
        assert_eq!(it.id, "custom:a");
        assert!(item(&c, custom_si(), 5).is_none());
        assert_eq!(view(Pick::Custom, "", &[], &c), vec![(custom_si(), 0), (custom_si(), 1)]);
        // The user's entries come after every built-in sheet in the results.
        let r = search("may chu phat trien", &c);
        assert_eq!(r, vec![(custom_si(), 0)]);
        let r = search("git log", &c);
        assert_eq!(r.last(), Some(&(custom_si(), 1)));
        assert!(r.iter().any(|x| SHEETS[x.0.min(SHEETS.len() - 1)].id == "git"));
        // Starred own entries show in the favourites.
        let favs = vec!["custom:b".to_string(), "git:status".to_string()];
        assert_eq!(view(Pick::Favorites, "", &favs, &c), vec![(custom_si(), 1), find("git:status", &[]).unwrap()]);
    }

    #[test]
    fn upsert_adds_edits_and_validates() {
        let mut c = Vec::new();
        assert_eq!(upsert(&mut c, None, "  \n ", "x", 1), Err("Đoạn mã đang trống"));
        let k = upsert(&mut c, None, "\nls -la  \n", "  liệt kê\n tệp ", 255).unwrap();
        assert_eq!(k, "ff");
        assert_eq!(c[0], Custom { key: "ff".into(), code: "ls -la".into(), desc: "liệt kê tệp".into() });
        // Same seed: a new key all the same.
        let k2 = upsert(&mut c, None, "pwd", "", 255).unwrap();
        assert_eq!(k2, "ff-2");
        assert_eq!(upsert(&mut c, Some("ff"), "ls", "d", 9).unwrap(), "ff");
        assert_eq!((c.len(), c[0].code.as_str(), c[0].desc.as_str()), (2, "ls", "d"));
        // An unknown key adds a new entry.
        upsert(&mut c, Some("nope"), "whoami", "", 1).unwrap();
        assert_eq!(c.len(), 3);
        // Indentation inside a snippet is kept.
        upsert(&mut c, None, "a:\n  b", "", 2).unwrap();
        assert_eq!(c[3].code, "a:\n  b");
    }

    #[test]
    fn a_form_with_unsaved_text_is_dirty() {
        let c = own();
        assert!(!form_dirty(&c, None, " \n", "  "), "an empty new form");
        assert!(form_dirty(&c, None, "ls", ""));
        assert!(form_dirty(&c, None, "", "mô tả"));
        // An edit as it would be saved: trimmed code, one-line description.
        assert!(!form_dirty(&c, Some("a"), "\nnpm run dev -- --port 5174  \n", " Chạy máy chủ\n phát triển "));
        assert!(form_dirty(&c, Some("a"), "npm run dev", "Chạy máy chủ phát triển"));
        assert!(form_dirty(&c, Some("b"), "git log --author=me", "mới"));
        // The entry was deleted meanwhile: its text would be lost.
        assert!(form_dirty(&c, Some("gone"), "x", ""));
    }

    #[test]
    fn remove_custom_drops_its_star() {
        let mut c = own();
        let mut favs = vec!["custom:a".to_string(), "git:status".to_string()];
        assert!(remove_custom(&mut c, &mut favs, "a"));
        assert_eq!(c.len(), 1);
        assert_eq!(favs, vec!["git:status".to_string()]);
        assert!(!remove_custom(&mut c, &mut favs, "a"));
    }

    #[test]
    fn undo_restores_an_entry_its_place_and_its_star() {
        let mut c = own();
        let mut favs = vec!["git:status".to_string(), "custom:a".to_string(), "docker:ps".to_string()];
        let gone = c[0].clone();
        assert!(remove_custom(&mut c, &mut favs, "a"));
        assert_eq!(restore_custom(&mut c, &mut favs, gone.clone(), 0, Some(1), 7), "a");
        assert_eq!(c, own());
        assert_eq!(favs, vec!["git:status".to_string(), "custom:a".to_string(), "docker:ps".to_string()]);
        // An entry made since took the key: the restored one gets a new key (its star follows).
        assert!(remove_custom(&mut c, &mut favs, "a"));
        c.push(Custom { key: "a".into(), code: "new".into(), desc: String::new() });
        let k = restore_custom(&mut c, &mut favs, gone, 9, Some(5), 0x10);
        assert_eq!(k, "10");
        assert_eq!(c.last().map(|x| x.key.as_str()), Some("10"));
        assert_eq!(favs.last().map(String::as_str), Some("custom:10"));
        assert_eq!(c.iter().filter(|x| x.key == "a").count(), 1);
    }

    #[test]
    fn saved_custom_is_cleaned() {
        let s = from_json(r#"{"custom":[{"key":"x","code":"a"},{"key":"x","code":"b"},{"code":"  "},{"key":"","code":"c"},{"key":"p:q","code":"d"}]}"#).unwrap();
        let codes: Vec<&str> = s.custom.iter().map(|c| c.code.as_str()).collect();
        assert_eq!(codes, vec!["a", "b", "c", "d"]);
        let keys: HashSet<&str> = s.custom.iter().map(|c| c.key.as_str()).collect();
        assert_eq!(keys.len(), 4);
        assert!(s.custom.iter().all(|c| !c.key.is_empty() && !c.key.contains(':')));
        // An older file without own entries still loads.
        assert!(from_json(r#"{"version":1,"favorites":["git:status"]}"#).unwrap().custom.is_empty());
    }

    #[test]
    fn highlight_finds_matches_ignoring_marks() {
        let ws = words("trang thai");
        let text = "Xem trạng thái ngắn";
        let r = highlight_ranges(text, &ws);
        let parts: Vec<&str> = r.iter().map(|x| &text[x.clone()]).collect();
        assert_eq!(parts, vec!["trạng", "thái"]);
        // Overlapping words merge into one range.
        let r = highlight_ranges("git status", &words("git status gi"));
        assert_eq!(r, vec![0..3, 4..10]);
        assert_eq!(highlight_ranges("GIT", &words("git")), vec![0..3]);
        // Decomposed marks stay inside the match.
        let d = "Nha\u{301}nh x";
        assert_eq!(&d[highlight_ranges(d, &words("nhanh"))[0].clone()], "Nha\u{301}nh");
        assert!(highlight_ranges("abc", &[]).is_empty());
        assert!(highlight_ranges("ab", &words("abc")).is_empty());
        assert_eq!(highlight_ranges("aaaa", &words("aa")), vec![0..4]);
    }

    #[test]
    fn blanks_are_found_and_filled() {
        assert_eq!(blank_names("git clone <url> [dir]"), vec!["url"]);
        assert_eq!(blank_names("kubectl set image deploy/<name> <container>=<image>:<tag>"), vec!["name", "container", "image", "tag"]);
        assert_eq!(blank_names("cp <f> <f>.bak"), vec!["f"]);
        assert_eq!(blank_names("Basic <base64(user:pass)>"), vec!["base64(user:pass)"]);
        assert_eq!(blank_names("đi <tên>"), vec!["tên"]);
        for none in ["let v: Vec<i32> = x;", "(?<year>\\d{4})", "<https://example.com>", "<b>x</b>", "a < b > c", "cat <<eof>x", "<", "<>", "x <a", "xs.filter(|x| **x > 0)"] {
            assert!(blank_names(none).is_empty(), "{none}");
        }
        let v = |k: &str, x: &str| (k.to_string(), x.to_string());
        assert_eq!(fill_blanks("cp <f> <f>.bak <d>", &[v("f", " a.txt "), v("d", " ")]), "cp a.txt a.txt.bak <d>");
        // A value that looks like a blank is not filled again.
        assert_eq!(fill_blanks("<a> <b>", &[v("a", "<b>"), v("b", "1")]), "<b> 1");
        assert_eq!(fill_blanks("ls", &[]), "ls");
        // Code sheets have none but the crate name of `cargo tree`.
        for s in SHEETS.iter().filter(|s| ["rust", "python", "markdown", "regex", "sql", "css-layout"].contains(&s.id)) {
            for e in s.entries {
                assert_eq!(blank_names(e.code).is_empty(), entry_id(s, e) != "rust:tree", "{}", entry_id(s, e));
            }
        }
    }

    #[test]
    fn a_search_can_be_limited_to_one_sheet() {
        let mut s = State::default();
        s.query = "log".into();
        s.refresh_view();
        let all = s.view.len();
        let docker = SHEETS.iter().position(|x| x.id == "docker").unwrap();
        s.only = Some(docker);
        s.refresh_view();
        assert!(s.view.len() < all && s.view.iter().all(|x| x.0 == docker));
        assert_eq!(s.view.len(), s.counts[docker]);
        assert_eq!(s.counts.iter().sum::<usize>(), all, "the counts stay those of the whole search");
        // Another search lists every sheet again.
        s.query = "log file".into();
        s.refresh_view();
        assert_eq!(s.only, None);
        // The user's own entries have no match: nothing is hidden.
        s.only = Some(custom_si());
        s.refresh_view();
        assert_eq!(s.view, search("log file", &[]));
    }

    #[test]
    fn new_key_skips_used_ones() {
        let c = vec![Custom { key: "a".into(), ..Default::default() }, Custom { key: "a-2".into(), ..Default::default() }];
        assert_eq!(new_key(&c, 10), "a-3");
        assert_eq!(new_key(&c, 11), "b");
    }

    #[test]
    fn a_repaired_key_never_takes_a_later_entrys_key() {
        // The first entry has no key; "0" (its seed) belongs to the second, starred one.
        let json = r#"{"favorites":["custom:0"],"custom":[{"key":"","code":"a"},{"key":"0","code":"b"},{"key":"0","code":"c"}]}"#;
        let s = from_json(json).unwrap();
        let keys: Vec<&str> = s.custom.iter().map(|c| c.key.as_str()).collect();
        assert_eq!(keys[1], "0");
        assert_ne!(keys[0], "0");
        assert!(keys[2] != "0" && keys[2] != keys[0]);
        assert_eq!(find("custom:0", &s.custom), Some((custom_si(), 1)));
    }

    #[test]
    fn import_reads_exports_and_bare_lists_and_skips_known_entries() {
        let mut mine = own();
        let exported = export_json(&mine);
        let back = parse_import(&exported).unwrap();
        assert_eq!(back, mine);
        // Everything is there already.
        assert_eq!(merge_custom(&mut mine, back, 1), 0);
        let list = parse_import("\u{feff}[{\"code\":\"  ls -la \\n\",\"desc\":\" list  all \"},{\"code\":\"   \"},{\"code\":\"git log --author=me\"}]").unwrap();
        assert_eq!(list.len(), 3);
        assert_eq!(merge_custom(&mut mine, list, 100), 1);
        assert_eq!(mine.len(), 3);
        assert_eq!((mine[2].code.as_str(), mine[2].desc.as_str()), ("  ls -la", "list all"));
        assert!(mine.iter().filter(|c| c.key == mine[2].key).count() == 1);
        assert!(parse_import("not json").is_err());
    }
}
