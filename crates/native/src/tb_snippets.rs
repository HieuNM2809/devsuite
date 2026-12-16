//! Toolbox page "Đoạn mã": a library of code snippets (title, folder, language, tags, description,
//! code) with accent-insensitive search, folder / language / tag filters, language colours, a
//! highlighted editor, one-click copy, `${name}` / `${name:default}` and VS Code style `${1:text}`
//! placeholders filled in a small form before copying, a usage count with "recently used" /
//! "most used" / title sorting, search matches highlighted in the code and the list, duplicate
//! (Ctrl+D), stars with a "Yêu thích" filter (Ctrl+Shift+S), a right-click menu on each row,
//! Delete to delete the selected snippet (after asking), JSON import / export, a library file
//! that cannot be read is backed up and never saved over until the user starts a new one, and atomic persistence in native-tb-snippets.json.
//! A delete can be undone for a few seconds ("Hoàn tác" bar or Ctrl+Z); a failed save is retried
//! and the library is written once more when the page closes.

use crate::i18n::{t, tf};
use crate::kit;
use crate::syntax::{self, Lang};
use crate::theme::Palette;
use eframe::egui::{self, Color32, RichText, Sense, Stroke, Vec2};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Mutex};

// ---------- data ----------

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Snippet {
    pub id: u64,
    pub title: String,
    /// The language's display name (`syntax::Lang::name`), kept as text so files from other
    /// versions or hand-written imports still load.
    pub lang: String,
    pub tags: Vec<String>,
    pub description: String,
    pub code: String,
    /// Unix time, seconds.
    pub updated: i64,
    /// "" for none; "a/b" for a folder inside another.
    pub folder: String,
    /// How many times it was copied.
    pub uses: u32,
    /// When it was last copied (Unix seconds, 0 = never).
    pub last_used: i64,
    /// Starred: listed under the "Yêu thích" filter.
    pub favorite: bool,
}

impl Default for Snippet {
    fn default() -> Self {
        Snippet { id: 0, title: String::new(), lang: Lang::Plain.name().to_string(), tags: Vec::new(), description: String::new(), code: String::new(), updated: 0, folder: String::new(), uses: 0, last_used: 0, favorite: false }
    }
}

/// The file format of native-tb-snippets.json and of exports.
#[derive(Serialize, Deserialize)]
struct Library {
    version: u32,
    snippets: Vec<Snippet>,
}

/// The highlighter language for a snippet's language name (display names and common aliases).
pub fn lang_of(name: &str) -> Lang {
    let n = name.trim().to_lowercase();
    if let Some(l) = Lang::ALL.iter().find(|l| l.name().to_lowercase() == n) {
        return *l;
    }
    match n.as_str() {
        "bash" | "sh" | "zsh" | "shell script" => Lang::Shell,
        "ps" | "ps1" | "pwsh" => Lang::PowerShell,
        "docker" => Lang::Dockerfile,
        "js" | "node" => Lang::JavaScript,
        "ts" => Lang::TypeScript,
        "py" => Lang::Python,
        "cmd" | "bat" => Lang::Batch,
        "yml" => Lang::Yaml,
        "md" => Lang::Markdown,
        "cs" | "csharp" => Lang::CSharp,
        "c++" | "cpp" => Lang::Cpp,
        "golang" => Lang::Go,
        "rs" => Lang::Rust,
        "postgres" | "postgresql" | "mysql" | "tsql" | "plsql" => Lang::Sql,
        _ => Lang::Plain,
    }
}

/// A colour for a language (close to the ones code hosts use), for its dot in chips and lists.
pub fn lang_color(l: Lang) -> Color32 {
    let rgb = |r, g, b| Color32::from_rgb(r, g, b);
    match l {
        Lang::Rust => rgb(0xde, 0xa5, 0x84),
        Lang::JavaScript => rgb(0xf1, 0xe0, 0x5a),
        Lang::TypeScript => rgb(0x31, 0x78, 0xc6),
        Lang::Python => rgb(0x35, 0x72, 0xa5),
        Lang::Go => rgb(0x00, 0xad, 0xd8),
        Lang::Java => rgb(0xb0, 0x72, 0x19),
        Lang::Kotlin => rgb(0xa9, 0x7b, 0xff),
        Lang::C => rgb(0x55, 0x55, 0x55),
        Lang::Cpp => rgb(0xf3, 0x4b, 0x7d),
        Lang::CSharp => rgb(0x17, 0x86, 0x00),
        Lang::Php => rgb(0x4f, 0x5d, 0x95),
        Lang::Ruby => rgb(0x70, 0x15, 0x16),
        Lang::Lua => rgb(0x00, 0x00, 0x80),
        Lang::Swift => rgb(0xf0, 0x51, 0x38),
        Lang::Dart => rgb(0x00, 0xb4, 0xab),
        Lang::Scala => rgb(0xc2, 0x2d, 0x40),
        Lang::R => rgb(0x19, 0x8c, 0xe7),
        Lang::Shell => rgb(0x89, 0xe0, 0x51),
        Lang::PowerShell => rgb(0x01, 0x24, 0x56),
        Lang::Batch => rgb(0xc1, 0xf1, 0x2e),
        Lang::Sql => rgb(0xe3, 0x8c, 0x00),
        Lang::GraphQl => rgb(0xe1, 0x00, 0x98),
        Lang::Proto => rgb(0x6a, 0x8a, 0xc2),
        Lang::Json => rgb(0x29, 0x29, 0x29),
        Lang::Yaml => rgb(0xcb, 0x17, 0x1e),
        Lang::Toml => rgb(0x9c, 0x42, 0x21),
        Lang::Ini => rgb(0xd1, 0xdb, 0xe0),
        Lang::Hcl => rgb(0x84, 0x4f, 0xba),
        Lang::Nginx => rgb(0x00, 0x96, 0x39),
        Lang::Css => rgb(0x66, 0x33, 0x99),
        Lang::Html => rgb(0xe3, 0x4c, 0x26),
        Lang::Vue => rgb(0x41, 0xb8, 0x83),
        Lang::Svelte => rgb(0xff, 0x3e, 0x00),
        Lang::Xml => rgb(0x00, 0x60, 0xac),
        Lang::Markdown => rgb(0x08, 0x3f, 0xa1),
        Lang::Dockerfile => rgb(0x38, 0x4d, 0x54),
        Lang::Makefile => rgb(0x42, 0x78, 0x19),
        Lang::Diff => rgb(0x88, 0xdd, 0xdd),
        Lang::Csv | Lang::Tsv => rgb(0x23, 0x7d, 0x4b),
        Lang::Mermaid => rgb(0xff, 0x36, 0x70),
        Lang::Ignore | Lang::Plain => rgb(0x8b, 0x94, 0x9e),
    }
}

/// A language's dot colour made visible on `bg` (very dark or very light ones are lifted).
fn dot_color(p: &Palette, l: Lang) -> Color32 {
    crate::theme::readable(lang_color(l), p.bg, p.fg, 1.6)
}

/// A folder as stored: "/"-separated parts, each trimmed, empty parts dropped.
pub fn clean_folder(s: &str) -> String {
    s.split(['/', '\\']).map(str::trim).filter(|x| !x.is_empty()).collect::<Vec<_>>().join("/")
}

/// Whether a snippet is in `folder` or a folder inside it (case-insensitive).
pub fn in_folder(s: &Snippet, folder: &str) -> bool {
    let (a, b) = (s.folder.to_lowercase(), folder.to_lowercase());
    a == b || a.starts_with(&format!("{b}/"))
}

/// Every folder in use (parents of nested folders too), sorted, with how many snippets are in it
/// or below it.
pub fn folder_counts(list: &[Snippet]) -> Vec<(String, usize)> {
    let mut out: Vec<(String, usize)> = Vec::new();
    for s in list.iter().filter(|s| !s.folder.is_empty()) {
        let parts: Vec<&str> = s.folder.split('/').collect();
        for k in 1..=parts.len() {
            let f = parts[..k].join("/");
            match out.iter_mut().find(|x| x.0.eq_ignore_ascii_case(&f)) {
                Some(x) => x.1 += 1,
                None => out.push((f, 1)),
            }
        }
    }
    out.sort_by_key(|a| a.0.to_lowercase());
    out
}

/// A tag as stored: trimmed, without a leading '#', inner whitespace collapsed to '-'.
pub fn clean_tag(s: &str) -> String {
    s.trim().trim_start_matches('#').split_whitespace().collect::<Vec<_>>().join("-")
}

/// Cleans a snippet read from a file: tags trimmed and de-duplicated (case-insensitive), an
/// unknown language kept as written, an empty language made Plain Text.
fn normalize(s: &mut Snippet) {
    let mut seen: Vec<String> = Vec::new();
    s.tags = std::mem::take(&mut s.tags)
        .into_iter()
        .map(|t| clean_tag(&t))
        .filter(|t| {
            let k = t.to_lowercase();
            if t.is_empty() || seen.contains(&k) {
                return false;
            }
            seen.push(k);
            true
        })
        .collect();
    s.folder = clean_folder(&s.folder);
    // A title is one line (a hand-written import may hold line breaks, which the list cannot draw).
    if s.title.contains(['\r', '\n']) {
        s.title = s.title.split(['\r', '\n']).map(str::trim).filter(|x| !x.is_empty()).collect::<Vec<_>>().join(" ");
    }
    if s.lang.trim().is_empty() {
        s.lang = Lang::Plain.name().to_string();
    } else if lang_of(&s.lang) != Lang::Plain || s.lang.eq_ignore_ascii_case("plain text") {
        // Aliases ("bash", "ps1") become the display name, so the filter chips group them.
        s.lang = lang_of(&s.lang).name().to_string();
    }
}

// ---------- placeholders ----------

#[derive(Clone, Debug, PartialEq)]
pub struct Placeholder {
    pub name: String,
    pub default: String,
}

impl Placeholder {
    /// The tab-stop number of a VS Code style `${1:text}`.
    pub fn number(&self) -> Option<u32> {
        if self.name.bytes().all(|b| b.is_ascii_digit()) { self.name.parse().ok() } else { None }
    }

    /// What the fill form calls it: the text of `${1:text}`, else the name.
    pub fn label(&self) -> String {
        match self.number() {
            Some(n) if self.default.trim().is_empty() => format!("${n}"),
            Some(_) => self.default.trim().to_string(),
            None => self.name.clone(),
        }
    }
}

/// What a typed value is remembered under: a name is shared by every snippet (`${base}`), a tab
/// stop number means something else in each one, so it goes with the snippet.
fn remember_key(snippet: u64, p: &Placeholder) -> String {
    // A name never holds a ':'.
    if p.number().is_some() { format!("{snippet}:{}", p.name) } else { p.name.clone() }
}

enum Piece<'a> {
    Text(&'a str),
    Var(&'a str, &'a str),
}

fn valid_name(n: &str) -> bool {
    !n.is_empty() && n.chars().all(|c| c.is_alphanumeric() || matches!(c, '_' | '-' | '.' | ' '))
}

/// Splits code into text and `${name}` / `${name:default}` pieces. `$${` is a literal `${`.
/// Anything that does not form a valid placeholder (no `}`, a newline inside, an odd name) stays
/// text.
fn pieces(code: &str) -> Vec<Piece<'_>> {
    let mut out = Vec::new();
    let b = code.as_bytes();
    let (mut i, mut start) = (0usize, 0usize);
    while i < b.len() {
        if b[i] != b'$' {
            i += 1;
            continue;
        }
        if b[i..].starts_with(b"$${") {
            out.push(Piece::Text(&code[start..i]));
            out.push(Piece::Text("${"));
            i += 3;
            start = i;
            continue;
        }
        if b[i..].starts_with(b"${") {
            if let Some(end) = code[i + 2..].find('}') {
                let inner = &code[i + 2..i + 2 + end];
                let (name, default) = inner.split_once(':').unwrap_or((inner, ""));
                let name = name.trim();
                if !inner.contains('\n') && valid_name(name) {
                    out.push(Piece::Text(&code[start..i]));
                    out.push(Piece::Var(name, default));
                    i += 2 + end + 1;
                    start = i;
                    continue;
                }
            }
        }
        i += 1;
    }
    out.push(Piece::Text(&code[start..]));
    out.retain(|p| !matches!(p, Piece::Text("")));
    out
}

/// The placeholders of a snippet, each name once: numbered tab stops (`${1:text}`) first in number
/// order with `${0}` last among them, then named ones in order of first use. A default given on
/// any use counts.
pub fn placeholders(code: &str) -> Vec<Placeholder> {
    let mut v = placeholders_in_order(code);
    // Stable: named ones keep their order.
    v.sort_by_key(|p| match p.number() {
        Some(0) => (0u8, u32::MAX),
        Some(n) => (0u8, n),
        None => (1u8, 0),
    });
    v
}

fn placeholders_in_order(code: &str) -> Vec<Placeholder> {
    let mut out: Vec<Placeholder> = Vec::new();
    for p in pieces(code) {
        if let Piece::Var(name, default) = p {
            match out.iter_mut().find(|o| o.name == name) {
                Some(o) if o.default.is_empty() => o.default = default.to_string(),
                Some(_) => {}
                None => out.push(Placeholder { name: name.to_string(), default: default.to_string() }),
            }
        }
    }
    out
}

/// The code with each placeholder replaced by its value (or its default when no value is given)
/// and `$${` turned into `${`.
pub fn fill(code: &str, values: &HashMap<String, String>) -> String {
    let mut s = String::with_capacity(code.len());
    let defaults = placeholders(code);
    for p in pieces(code) {
        match p {
            Piece::Text(t) => s.push_str(t),
            Piece::Var(name, _) => match values.get(name) {
                Some(v) => s.push_str(v),
                None => s.push_str(defaults.iter().find(|d| d.name == name).map_or("", |d| d.default.as_str())),
            },
        }
    }
    s
}

// ---------- search ----------

/// Lower case without accents or Vietnamese marks ("Sao lưu" and "sao luu" match).
pub fn fold(s: &str) -> String {
    s.chars().filter(|c| !('\u{300}'..='\u{36f}').contains(c)).map(crate::palette::fold).collect()
}

/// The search words of a query, folded.
fn words(q: &str) -> Vec<String> {
    fold(q).split_whitespace().map(|w| w.trim_start_matches('#').to_string()).filter(|w| !w.is_empty()).collect()
}

/// Every word appears in the title, a tag, the folder, the description or the code.
fn matches(s: &Snippet, words: &[String]) -> bool {
    if words.is_empty() {
        return true;
    }
    let hay = fold(&format!("{}\n{}\n{}\n{}\n{}", s.title, s.tags.join(" "), s.folder, s.description, s.code));
    words.iter().all(|w| hay.contains(w.as_str()))
}

/// The indexes of the snippets to list: matching the query, the language and every chosen tag.
/// With a query, title matches come first; then the most recently changed.
pub fn filter(list: &[Snippet], query: &str, lang: Option<&str>, tags: &[String]) -> Vec<usize> {
    filter_in(list, query, None, lang, tags)
}

/// Like `filter`, also keeping only the snippets in `folder` (or folders inside it).
pub fn filter_in(list: &[Snippet], query: &str, folder: Option<&str>, lang: Option<&str>, tags: &[String]) -> Vec<usize> {
    let ws = words(query);
    let mut out: Vec<(bool, i64, usize)> = list
        .iter()
        .enumerate()
        .filter(|(_, s)| folder.is_none_or(|f| in_folder(s, f)))
        .filter(|(_, s)| lang.is_none_or(|l| s.lang.eq_ignore_ascii_case(l)))
        .filter(|(_, s)| tags.iter().all(|t| s.tags.iter().any(|x| x.eq_ignore_ascii_case(t))))
        .filter(|(_, s)| matches(s, &ws))
        .map(|(i, s)| {
            let title = fold(&s.title);
            let in_title = !ws.is_empty() && ws.iter().all(|w| title.contains(w.as_str()));
            (in_title, s.updated, i)
        })
        .collect();
    out.sort_by(|a, b| b.0.cmp(&a.0).then(b.1.cmp(&a.1)).then(list[a.2].title.to_lowercase().cmp(&list[b.2].title.to_lowercase())));
    out.into_iter().map(|x| x.2).collect()
}

/// The order of the list.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum SnipSort {
    /// Title matches first while searching, then the latest change.
    #[default]
    Updated,
    /// Last copied first; never copied ones after, by latest change.
    Recent,
    /// Copied most often first.
    Uses,
    /// A to Z, marks ignored.
    Title,
}

impl SnipSort {
    const ALL: [SnipSort; 4] = [SnipSort::Updated, SnipSort::Recent, SnipSort::Uses, SnipSort::Title];
    fn label(self) -> &'static str {
        match self {
            SnipSort::Updated => t("Sửa gần nhất"),
            SnipSort::Recent => t("Dùng gần đây"),
            SnipSort::Uses => t("Dùng nhiều nhất"),
            SnipSort::Title => t("Tiêu đề A–Z"),
        }
    }
}

/// Counts one copy of a snippet at `now` (Unix seconds).
pub fn record_use(s: &mut Snippet, now: i64) {
    s.uses = s.uses.saturating_add(1);
    s.last_used = now;
}

/// Re-orders the indexes `filter_in` gave (stable: its order breaks ties).
pub fn sort_view(list: &[Snippet], view: &mut [usize], sort: SnipSort) {
    match sort {
        SnipSort::Updated => {}
        SnipSort::Recent => view.sort_by(|&a, &b| list[b].last_used.cmp(&list[a].last_used)),
        SnipSort::Uses => view.sort_by(|&a, &b| list[b].uses.cmp(&list[a].uses).then(list[b].last_used.cmp(&list[a].last_used))),
        SnipSort::Title => view.sort_by_cached_key(|&i| fold(&list[i].title)),
    }
}

/// Byte ranges of `text` where a search word appears (marks and case ignored), sorted and
/// merged.
pub fn match_ranges(text: &str, query: &str) -> Vec<std::ops::Range<usize>> {
    let ws: Vec<Vec<char>> = words(query).iter().map(|w| w.chars().collect()).collect();
    if ws.is_empty() {
        return Vec::new();
    }
    // Folded chars with the bytes they came from (combining marks join the char before).
    let mut chars: Vec<char> = Vec::new();
    let mut spans: Vec<(usize, usize)> = Vec::new();
    for (i, c) in text.char_indices() {
        let end = i + c.len_utf8();
        if ('\u{300}'..='\u{36f}').contains(&c) {
            if let Some(l) = spans.last_mut() {
                l.1 = end;
            }
            continue;
        }
        chars.push(crate::palette::fold(c));
        spans.push((i, end));
    }
    let mut out: Vec<std::ops::Range<usize>> = Vec::new();
    for w in &ws {
        let n = w.len();
        let mut i = 0;
        while n > 0 && i + n <= chars.len() {
            if chars[i..i + n] == w[..] {
                out.push(spans[i].0..spans[i + n - 1].1);
                i += n;
            } else {
                i += 1;
            }
        }
    }
    out.sort_by_key(|r| r.start);
    let mut merged: Vec<std::ops::Range<usize>> = Vec::new();
    for r in out {
        match merged.last_mut() {
            Some(l) if r.start <= l.end => l.end = l.end.max(r.end),
            _ => merged.push(r),
        }
    }
    merged
}

/// Gives the bytes in `ranges` of a laid-out text a background (search matches).
pub fn mark_job(job: &mut egui::text::LayoutJob, ranges: &[std::ops::Range<usize>], bg: Color32) {
    if ranges.is_empty() {
        return;
    }
    let mut out = Vec::with_capacity(job.sections.len() + ranges.len() * 2);
    for sec in job.sections.drain(..) {
        let (start, end) = (sec.byte_range.start.0, sec.byte_range.end.0);
        let mut pos = start;
        let mut lead = sec.leading_space;
        let mut push = |r: std::ops::Range<usize>, marked: bool, lead: &mut f32| {
            let mut format = sec.format.clone();
            if marked {
                format.background = bg;
            }
            out.push(egui::text::LayoutSection { leading_space: std::mem::take(lead), wrap_indent: sec.wrap_indent, byte_range: egui::text::ByteIndex(r.start)..egui::text::ByteIndex(r.end), format });
        };
        for r in ranges.iter().filter(|r| r.end > start && r.start < end) {
            let (a, b) = (r.start.max(pos), r.end.min(end));
            if a >= b {
                continue;
            }
            if a > pos {
                push(pos..a, false, &mut lead);
            }
            push(a..b, true, &mut lead);
            pos = b;
        }
        if pos < end {
            push(pos..end, false, &mut lead);
        }
    }
    job.sections = out;
}

/// The star of a favourite.
const STAR: Color32 = Color32::from_rgb(0xe0, 0xa1, 0x1b);

/// The search match colour (a soft yellow that reads in light and dark themes).
fn match_bg(p: &Palette) -> Color32 {
    Color32::from_rgb(0xf2, 0xc9, 0x4c).gamma_multiply(if p.dark { 0.38 } else { 0.55 })
}

/// The line a list row shows: the first code line with a search match, else the first one.
pub fn preview_line<'a>(code: &'a str, query: &str) -> &'a str {
    let lines = || code.lines().map(str::trim).filter(|l| !l.is_empty());
    if !words(query).is_empty() {
        if let Some(l) = lines().find(|l| !match_ranges(l, query).is_empty()) {
            return l;
        }
    }
    lines().next().unwrap_or("")
}

/// The info string of a Markdown code fence for a snippet's language ("" for plain text): the
/// names chats and code hosts highlight, a language this page does not know as written.
pub fn fence_tag(lang: &str) -> String {
    let l = lang_of(lang);
    let tag = match l {
        Lang::Plain if !lang.trim().eq_ignore_ascii_case(Lang::Plain.name()) => return lang.trim().to_lowercase().replace(|c: char| c.is_whitespace() || c == '`', "-"),
        Lang::Plain | Lang::Ignore => "",
        Lang::Cpp => "cpp",
        Lang::CSharp => "csharp",
        Lang::Shell => "bash",
        Lang::Batch => "bat",
        Lang::Proto => "protobuf",
        Lang::Nginx => "nginx",
        Lang::Hcl => "hcl",
        _ => return l.name().to_lowercase(),
    };
    tag.to_string()
}

/// A snippet as a fenced Markdown code block, to paste into a chat, an issue or a document. The
/// fence is longer than any run of backticks in the code, so the code cannot close it.
pub fn markdown_block(s: &Snippet) -> String {
    let (mut run, mut longest) = (0usize, 0usize);
    for c in s.code.chars() {
        run = if c == '`' { run + 1 } else { 0 };
        longest = longest.max(run);
    }
    let fence = "`".repeat(longest.max(2) + 1);
    let code = s.code.strip_suffix('\n').unwrap_or(&s.code);
    let code = code.strip_suffix('\r').unwrap_or(code);
    format!("{fence}{}\n{code}\n{fence}", fence_tag(&s.lang))
}

// ---------- JSON ----------

pub fn to_json(list: &[Snippet]) -> String {
    serde_json::to_string_pretty(&Library { version: 1, snippets: list.to_vec() }).unwrap_or_default()
}

/// Reads a library: `{ "version": 1, "snippets": [...] }` or a bare array of snippets.
pub fn from_json(text: &str) -> Result<Vec<Snippet>, String> {
    let text = text.trim_start_matches('\u{feff}');
    let v: serde_json::Value = serde_json::from_str(text).map_err(|e| e.to_string())?;
    let arr = match v {
        serde_json::Value::Array(_) => v,
        serde_json::Value::Object(mut o) => o.remove("snippets").ok_or_else(|| "missing \"snippets\"".to_string())?,
        _ => return Err("expected an object or an array".into()),
    };
    let mut list: Vec<Snippet> = serde_json::from_value(arr).map_err(|e| e.to_string())?;
    list.iter_mut().for_each(normalize);
    Ok(list)
}

/// Adds imported snippets, skipping those with the same title and code as one already there.
/// New ones get fresh ids. Returns (added, skipped).
pub fn merge(into: &mut Vec<Snippet>, incoming: Vec<Snippet>) -> (usize, usize) {
    let mut next = into.iter().map(|s| s.id).max().unwrap_or(0) + 1;
    let (mut added, mut skipped) = (0, 0);
    for mut s in incoming {
        if into.iter().any(|x| x.title == s.title && x.code == s.code) {
            skipped += 1;
            continue;
        }
        s.id = next;
        next += 1;
        if s.updated == 0 {
            s.updated = now_ts();
        }
        into.push(s);
        added += 1;
    }
    (added, skipped)
}

/// Puts a deleted snippet back at index `at` (the end when the list got shorter), with a new id
/// when a snippet made since took its old one. Returns its id.
pub fn restore_snippet(list: &mut Vec<Snippet>, mut s: Snippet, at: usize) -> u64 {
    if s.id == 0 || list.iter().any(|x| x.id == s.id) {
        s.id = list.iter().map(|x| x.id).max().unwrap_or(0) + 1;
    }
    let id = s.id;
    list.insert(at.min(list.len()), s);
    id
}

fn now_ts() -> i64 {
    chrono::Local::now().timestamp()
}

// ---------- persistence ----------

fn data_path() -> PathBuf {
    devsuite_server::default_data_dir().join("native-tb-snippets.json")
}

fn shot() -> bool {
    std::env::var_os("DEVSUITE_NATIVE_SHOT").is_some()
}

/// Writes next to the target and renames over it, so a crash never leaves half a file.
fn write_atomic(path: &Path, text: &str) -> Result<(), String> {
    crate::theme::write_atomic(path, text)
}

enum Loaded {
    Missing,
    Ok(Vec<Snippet>),
    /// The file could not be read; it was copied aside to the given path.
    Bad(String, Option<PathBuf>),
}

fn load_from(path: &Path) -> Loaded {
    let text = match std::fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Loaded::Missing,
        // Locked or unreadable: try to keep a copy anyway (it may be readable for copying).
        Err(e) => return Loaded::Bad(e.to_string(), back_up(path)),
    };
    match from_json(&text) {
        Ok(list) => Loaded::Ok(list),
        // Keep the broken file, so a later save cannot lose what was in it.
        Err(e) => Loaded::Bad(e, back_up(path)),
    }
}

/// Copies a file that could not be loaded next to it as "….json.bad-<date>-<time>"; an earlier
/// copy is never overwritten. `None` when no copy could be made.
fn back_up(path: &Path) -> Option<PathBuf> {
    crate::tb_notes::copy_aside(path).ok().flatten()
}

/// Saves run on their own thread; a write that was overtaken by a newer one is dropped.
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

/// Writes now, on this thread, after any save already running: a background save started
/// earlier can no longer rename its older text over this one (they also share a temp file name).
fn save_blocking(path: &Path, text: &str) -> Result<(), String> {
    let seq = SAVE_SEQ.fetch_add(1, Ordering::SeqCst) + 1;
    write_in_turn(seq, path, text).unwrap_or(Ok(()))
}

/// Writes save number `seq` unless a newer one was written already (`None` then).
fn write_in_turn(seq: u64, path: &Path, text: &str) -> Option<Result<(), String>> {
    let mut last = SAVE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    if seq <= *last {
        return None;
    }
    *last = seq;
    Some(write_atomic(path, text))
}

// ---------- starters ----------

fn starters() -> Vec<Snippet> {
    let mk = |title: &str, lang: Lang, tags: &[&str], description: &str, code: &str| Snippet {
        id: 0,
        title: title.to_string(),
        lang: lang.name().to_string(),
        tags: tags.iter().map(|t| t.to_string()).collect(),
        description: description.to_string(),
        code: code.to_string(),
        updated: 0,
        folder: match tags.first().copied() {
            Some("git") => "Git".into(),
            Some("docker") => "Docker".into(),
            Some("sql") => "SQL".into(),
            _ => "PowerShell".into(),
        },
        uses: 0,
        last_used: 0,
        favorite: false,
    };
    let mut v = vec![
        mk(t("Hoàn tác commit cuối, giữ thay đổi"), Lang::Shell, &["git"], t("Bỏ commit gần nhất nhưng giữ nguyên các tệp đã sửa."), "git reset --soft HEAD~1"),
        mk(t("Tạo nhánh mới từ nhánh chính"), Lang::Shell, &["git", "branch"], t("Lấy bản mới nhất rồi tạo nhánh."), "git fetch origin\ngit switch -c ${branch:feature/new} origin/${base:main}"),
        mk(t("Xoá các nhánh local đã merge"), Lang::PowerShell, &["git", "cleanup"], t("Xoá mọi nhánh local đã merge vào nhánh chính."), "git branch --merged ${base:main} | ForEach-Object { $_.Trim() } | Where-Object { $_ -and $_ -notmatch '^\\*|^${base:main}$' } | ForEach-Object { git branch -d $_ }"),
        mk(t("Chạy container với cổng và volume"), Lang::Shell, &["docker"], t("Chạy nền, tự khởi động lại, gắn thư mục hiện tại."), "docker run -d --name ${name:app} \\\n  -p ${port:8080}:${container_port:80} \\\n  -v \"$(pwd)\":/data \\\n  --restart unless-stopped \\\n  ${image:nginx:alpine}"),
        mk(t("Mở shell trong container"), Lang::Shell, &["docker", "debug"], "", "docker exec -it ${container} sh"),
        mk(t("Dọn dẹp Docker"), Lang::Shell, &["docker", "cleanup"], t("Xoá container dừng, image treo, mạng và cache build không dùng."), "docker system prune -f\ndocker builder prune -f"),
        mk(t("Tìm bản ghi trùng lặp"), Lang::Sql, &["sql", "data"], t("Các giá trị xuất hiện nhiều hơn một lần."), "SELECT ${column}, COUNT(*) AS so_lan\nFROM ${table}\nGROUP BY ${column}\nHAVING COUNT(*) > 1\nORDER BY so_lan DESC;"),
        mk(t("Kích thước các bảng (PostgreSQL)"), Lang::Sql, &["sql", "postgres"], t("20 bảng lớn nhất, gồm cả index."), "SELECT relname AS table_name,\n       pg_size_pretty(pg_total_relation_size(relid)) AS total_size\nFROM pg_catalog.pg_statio_user_tables\nORDER BY pg_total_relation_size(relid) DESC\nLIMIT 20;"),
        mk(t("Phân trang"), Lang::Sql, &["sql"], "", "SELECT *\nFROM ${table}\nORDER BY ${order_by:id}\nLIMIT ${size:50} OFFSET ${offset:0};"),
        mk(t("Tìm tiến trình đang dùng cổng"), Lang::PowerShell, &["powershell", "network"], t("Cho biết tiến trình nào đang nghe trên một cổng."), "Get-NetTCPConnection -LocalPort ${port:8080} -State Listen |\n  ForEach-Object { Get-Process -Id $_.OwningProcess }"),
        mk(t("Tìm chữ trong các tệp"), Lang::PowerShell, &["powershell", "search"], t("Tìm đệ quy, như grep -rn."), "Get-ChildItem -Path ${path:.} -Recurse -File -Include ${include:*.*} |\n  Select-String -Pattern '${pattern}' |\n  Select-Object Path, LineNumber, Line"),
        mk(t("Nén thư mục thành zip"), Lang::PowerShell, &["powershell", "files"], "", "Compress-Archive -Path '${folder}\\*' -DestinationPath '${zip:archive.zip}' -Force"),
    ];
    let now = now_ts();
    for (i, s) in v.iter_mut().enumerate() {
        s.id = i as u64 + 1;
        // The first starter lists first.
        s.updated = now - i as i64;
    }
    v
}

// ---------- state ----------

struct FillForm {
    id: u64,
    title: String,
    code: String,
    fields: Vec<(Placeholder, String)>,
    focus: bool,
}

enum Io {
    Imported(Result<Vec<Snippet>, String>),
    Exported(Result<(PathBuf, usize), String>),
    Cancelled,
}

#[derive(Clone, PartialEq)]
struct ViewKey {
    rev: u64,
    query: String,
    lang: Option<String>,
    tags: Vec<String>,
    folder: Option<String>,
    sort: SnipSort,
    fav_only: bool,
}

pub struct State {
    loaded: bool,
    snippets: Vec<Snippet>,
    selected: Option<u64>,
    query: String,
    lang_filter: Option<String>,
    tag_filter: Vec<String>,
    /// Every tag chip is shown, not only the first rows.
    all_tags: bool,
    folder_filter: Option<String>,
    /// Only starred snippets are listed.
    fav_only: bool,
    sort: SnipSort,
    /// The library file could not be read: nothing is saved over it until the user starts a
    /// new library or a reload works.
    load_error: Option<String>,
    /// A copy of the file that could not be read was kept (made when it was loaded).
    bad_copy: bool,
    /// The "new folder" field in the editor's folder menu.
    folder_input: String,
    /// Bumped on every change of the library: the filtered view is rebuilt when it moves.
    rev: u64,
    view_key: Option<ViewKey>,
    view: Vec<usize>,
    /// When the library last changed and has not been saved yet (egui time).
    dirty_at: Option<f64>,
    /// How the last background save went.
    save_err: Arc<Mutex<Option<Result<(), String>>>>,
    /// The last save failed: it is tried again a few seconds later and when the page closes.
    save_failing: bool,
    /// A save was started this session: the page writes once more when it closes, so a save
    /// still running then can never be the last word.
    sent: bool,
    /// The snippet deleted last, its index and until when (egui time) the undo bar shows.
    undo: Option<(Snippet, usize, f64)>,
    hl: syntax::Cache,
    /// Highlight versions, by (snippet id, library rev).
    hl_ver: crate::tb_markdown::HlVersions<(u64, u64)>,
    fill: Option<FillForm>,
    /// Values typed in fill forms this session, by `remember_key`.
    remembered: HashMap<String, String>,
    io: Option<mpsc::Receiver<Io>>,
    confirm_delete: Option<u64>,
    tag_input: String,
    /// At narrow widths: the editor is shown instead of the list.
    narrow_editor: bool,
    focus_search: bool,
    focus_title: bool,
    pending_toast: Option<(kit::Kind, String)>,
}

impl Default for State {
    fn default() -> Self {
        State {
            loaded: false,
            snippets: Vec::new(),
            selected: None,
            query: String::new(),
            lang_filter: None,
            tag_filter: Vec::new(),
            all_tags: false,
            folder_filter: None,
            fav_only: false,
            sort: SnipSort::Updated,
            load_error: None,
            bad_copy: false,
            folder_input: String::new(),
            rev: 0,
            view_key: None,
            view: Vec::new(),
            dirty_at: None,
            save_err: Arc::new(Mutex::new(None)),
            save_failing: false,
            sent: false,
            undo: None,
            hl: syntax::Cache::default(),
            hl_ver: Default::default(),
            fill: None,
            remembered: HashMap::new(),
            io: None,
            confirm_delete: None,
            tag_input: String::new(),
            narrow_editor: false,
            focus_search: false,
            focus_title: false,
            pending_toast: None,
        }
    }
}

impl Drop for State {
    fn drop(&mut self) {
        // Unsaved edits (or a failed or still running save) are written before the page goes away.
        if (self.dirty_at.is_some() || self.save_failing || self.sent) && self.load_error.is_none() && !shot() {
            let _ = save_blocking(&data_path(), &to_json(&self.snippets));
        }
    }
}

impl State {
    fn load(&mut self) {
        self.loaded = true;
        self.load_error = None;
        match load_from(&data_path()) {
            Loaded::Ok(list) => self.snippets = list,
            Loaded::Missing => {
                self.snippets = starters();
                if !shot() {
                    save_in_background(data_path(), to_json(&self.snippets), self.save_err.clone());
                }
            }
            Loaded::Bad(e, bak) => {
                self.bad_copy |= bak.is_some();
                let msg = match bak {
                    Some(b) => tf(format!("Tệp đoạn mã bị lỗi ({}), đã sao lưu sang {}", e, b.display())),
                    None => tf(format!("Không đọc được tệp đoạn mã: {}", e)),
                };
                self.snippets.clear();
                self.load_error = Some(msg);
            }
        }
        // Ids must be unique: a hand-edited file may repeat them.
        let mut seen = std::collections::HashSet::new();
        let mut next = self.snippets.iter().map(|s| s.id).max().unwrap_or(0) + 1;
        for s in &mut self.snippets {
            if s.id == 0 || !seen.insert(s.id) {
                s.id = next;
                seen.insert(next);
                next += 1;
            }
        }
        self.selected = self.snippets.iter().max_by_key(|s| s.updated).map(|s| s.id);
        self.rev += 1;
        // Screenshot runs can open the editor of a narrow window.
        self.narrow_editor |= shot() && std::env::var_os("DEVSUITE_NATIVE_SNIPPET_OPEN").is_some();
    }

    fn touch(&mut self, now: f64) {
        self.rev += 1;
        self.dirty_at = Some(now);
    }

    fn save_now(&mut self) {
        self.dirty_at = None;
        if shot() || self.load_error.is_some() {
            return;
        }
        save_in_background(data_path(), to_json(&self.snippets), self.save_err.clone());
        self.sent = true;
    }

    fn index_of(&self, id: u64) -> Option<usize> {
        self.snippets.iter().position(|s| s.id == id)
    }

    fn next_id(&self) -> u64 {
        self.snippets.iter().map(|s| s.id).max().unwrap_or(0) + 1
    }

    fn refresh_view(&mut self) {
        let key = ViewKey { rev: self.rev, query: self.query.clone(), lang: self.lang_filter.clone(), tags: self.tag_filter.clone(), folder: self.folder_filter.clone(), sort: self.sort, fav_only: self.fav_only };
        if self.view_key.as_ref() != Some(&key) {
            // The search or a filter changed (not only the library): a selected snippet they hide
            // gives way to the first one listed, so Enter in the search copies what is shown.
            let filters_moved = self.view_key.as_ref().is_some_and(|k| (&k.query, &k.lang, &k.tags, &k.folder, k.fav_only) != (&key.query, &key.lang, &key.tags, &key.folder, key.fav_only));
            self.view = filter_in(&self.snippets, &self.query, self.folder_filter.as_deref(), self.lang_filter.as_deref(), &self.tag_filter);
            if self.fav_only {
                self.view.retain(|&i| self.snippets[i].favorite);
            }
            sort_view(&self.snippets, &mut self.view, self.sort);
            self.view_key = Some(key);
            let shown = self.selected.is_some_and(|id| self.view.iter().any(|&v| self.snippets[v].id == id));
            if filters_moved && !shown {
                if let Some(&first) = self.view.first() {
                    self.selected = Some(self.snippets[first].id);
                }
            }
        }
    }

    fn new_snippet(&mut self, now: f64) {
        let s = Snippet {
            id: self.next_id(),
            title: t("Đoạn mã mới").to_string(),
            lang: self.lang_filter.clone().unwrap_or_else(|| Lang::Plain.name().to_string()),
            tags: self.tag_filter.clone(),
            folder: self.folder_filter.clone().unwrap_or_default(),
            updated: now_ts(),
            // Listed under the filters in use, the star one included.
            favorite: self.fav_only,
            ..Default::default()
        };
        self.selected = Some(s.id);
        self.snippets.push(s);
        self.query.clear();
        self.narrow_editor = true;
        self.focus_title = true;
        self.touch(now);
    }

    fn duplicate(&mut self, id: u64, now: f64) {
        let Some(i) = self.index_of(id) else { return };
        let mut s = self.snippets[i].clone();
        s.id = self.next_id();
        s.title = format!("{}{}", s.title, t(" (bản sao)"));
        s.updated = now_ts();
        s.uses = 0;
        s.last_used = 0;
        self.selected = Some(s.id);
        self.snippets.push(s);
        // Narrow: the copy opens, like a new snippet.
        self.narrow_editor = true;
        self.focus_title = true;
        self.touch(now);
    }

    fn delete(&mut self, id: u64, now: f64) {
        let Some(i) = self.index_of(id) else { return };
        let gone = self.snippets.remove(i);
        self.undo = Some((gone, i, now + crate::tb_notes::UNDO_SECS));
        // Select the neighbour in the list.
        let pos = self.view.iter().position(|&v| v == i);
        self.touch(now);
        self.refresh_view();
        self.selected = pos.and_then(|p| self.view.get(p.min(self.view.len().saturating_sub(1)))).map(|&v| self.snippets[v].id);
    }

    /// Puts the snippet deleted last back where it was, and selects it.
    fn undo_delete(&mut self, now: f64) {
        let Some((s, i, _)) = self.undo.take() else { return };
        let id = restore_snippet(&mut self.snippets, s, i);
        self.selected = Some(id);
        self.narrow_editor = false;
        self.touch(now);
        self.pending_toast = Some((kit::Kind::Ok, t("Đã khôi phục").to_string()));
    }

    /// Stars or unstars a snippet (does not count as an edit of its text).
    fn toggle_favorite(&mut self, id: u64, now: f64) {
        let Some(i) = self.index_of(id) else { return };
        self.snippets[i].favorite ^= true;
        self.touch(now);
    }

    /// Counts a copy of snippet `id` (usage count and "recently used" order).
    fn record_use(&mut self, id: u64) {
        let Some(i) = self.index_of(id) else { return };
        record_use(&mut self.snippets[i], now_ts());
        // Saved on the next frame (no edit pause to wait for); the order updates now.
        self.rev += 1;
        if self.dirty_at.is_none() {
            self.dirty_at = Some(f64::NEG_INFINITY);
        }
    }

    /// Copies a snippet, or opens the fill form first when it has placeholders.
    fn copy(&mut self, ctx: &egui::Context, id: u64) {
        let Some(i) = self.index_of(id) else { return };
        let s = &self.snippets[i];
        let ph = placeholders(&s.code);
        if ph.is_empty() {
            ctx.copy_text(fill(&s.code, &HashMap::new()));
            kit::toast(ctx, kit::Kind::Ok, tf(format!("Đã sao chép \"{}\"", display_title(&s.title))));
            self.record_use(id);
            return;
        }
        let fields = ph
            .into_iter()
            .map(|p| {
                let v = self.remembered.get(&remember_key(id, &p)).cloned().unwrap_or_else(|| p.default.clone());
                (p, v)
            })
            .collect();
        self.fill = Some(FillForm { id, title: s.title.clone(), code: s.code.clone(), fields, focus: true });
    }

    /// Copies a snippet as a fenced Markdown code block (the code as written, placeholders kept).
    fn copy_markdown(&mut self, ctx: &egui::Context, id: u64) {
        let Some(i) = self.index_of(id) else { return };
        let s = &self.snippets[i];
        ctx.copy_text(markdown_block(s));
        kit::toast(ctx, kit::Kind::Ok, tf(format!("Đã sao chép \"{}\" dạng khối Markdown", display_title(&s.title))));
        self.record_use(id);
    }

    /// The picker runs on its own thread, which repaints the page when it is done.
    fn start_import(&mut self, ctx: &egui::Context) {
        let ctx = ctx.clone();
        let (tx, rx) = mpsc::channel();
        self.io = Some(rx);
        let title = t("Nhập đoạn mã");
        std::thread::spawn(move || {
            let Some(path) = rfd::FileDialog::new().set_title(title).add_filter("JSON", &["json"]).add_filter("All files", &["*"]).pick_file() else {
                let _ = tx.send(Io::Cancelled);
                ctx.request_repaint();
                return;
            };
            let r = std::fs::read_to_string(&path).map_err(|e| e.to_string()).and_then(|t| from_json(&t));
            let _ = tx.send(Io::Imported(r));
            ctx.request_repaint();
        });
    }

    fn start_export(&mut self, ctx: &egui::Context) {
        let ctx = ctx.clone();
        let (tx, rx) = mpsc::channel();
        self.io = Some(rx);
        let title = t("Xuất đoạn mã");
        let n = self.snippets.len();
        let text = to_json(&self.snippets);
        std::thread::spawn(move || {
            let Some(path) = rfd::FileDialog::new().set_title(title).set_file_name("snippets.json").add_filter("JSON", &["json"]).save_file() else {
                let _ = tx.send(Io::Cancelled);
                ctx.request_repaint();
                return;
            };
            let r = write_atomic(&path, &text).map(|_| (path, n));
            let _ = tx.send(Io::Exported(r));
            ctx.request_repaint();
        });
    }

    fn poll(&mut self, ctx: &egui::Context, now: f64) {
        if let Some((k, m)) = self.pending_toast.take() {
            kit::toast(ctx, k, m);
        }
        let saved = self.save_err.lock().unwrap_or_else(|e| e.into_inner()).take();
        match saved {
            Some(Ok(())) => self.save_failing = false,
            Some(Err(e)) => {
                // Shown once per run of failures; the library is written again a few seconds
                // later (and when the page closes) instead of the change being forgotten.
                if !self.save_failing {
                    kit::toast(ctx, kit::Kind::Error, tf(format!("Không lưu được thư viện đoạn mã: {}", e)));
                }
                self.save_failing = true;
                if self.dirty_at.is_none() {
                    self.dirty_at = Some(now + 4.0);
                }
            }
            None => {}
        }
        if let Some(rx) = &self.io {
            match rx.try_recv() {
                Ok(msg) => {
                    self.io = None;
                    match msg {
                        Io::Imported(Ok(list)) => {
                            let (a, s) = merge(&mut self.snippets, list);
                            if a > 0 {
                                self.touch(now);
                            }
                            kit::toast(ctx, kit::Kind::Ok, tf(format!("Đã nhập {} đoạn mã, bỏ qua {} trùng", a, s)));
                        }
                        Io::Imported(Err(e)) => kit::toast(ctx, kit::Kind::Error, tf(format!("Không nhập được: {}", e))),
                        Io::Exported(Ok((path, n))) => kit::toast(ctx, kit::Kind::Ok, tf(format!("Đã xuất {} đoạn mã ra {}", n, path.display()))),
                        Io::Exported(Err(e)) => kit::toast(ctx, kit::Kind::Error, tf(format!("Không xuất được: {}", e))),
                        Io::Cancelled => {}
                    }
                }
                // The picker thread repaints when it sends its result.
                Err(mpsc::TryRecvError::Empty) => {}
                Err(mpsc::TryRecvError::Disconnected) => self.io = None,
            }
        }
        // Debounced save: 0.8 s after the last change.
        if let Some(at) = self.dirty_at {
            if now - at > 0.8 {
                self.save_now();
                // Read back how the write went.
                ctx.request_repaint_after(std::time::Duration::from_millis(300));
            } else {
                ctx.request_repaint_after(std::time::Duration::from_secs_f64((at + 0.85 - now).clamp(0.05, 5.0)));
            }
        }
    }

    pub fn ui(&mut self, ui: &mut egui::Ui, p: &Palette) {
        if !self.loaded {
            self.load();
        }
        let page = ui.max_rect();
        let ctx = ui.ctx().clone();
        let now = ui.input(|i| i.time);
        self.poll(&ctx, now);
        if let Some(err) = self.load_error.clone() {
            self.load_error_ui(ui, p, &err, now);
            return;
        }
        self.refresh_view();
        if self.selected.is_some_and(|id| self.index_of(id).is_none()) {
            self.selected = None;
        }

        let narrow = ui.available_width() < 640.0;
        self.keys(&ctx, now, narrow);

        // The strips touch: the style's row gap let the page show through as white bands.
        let gap = std::mem::take(&mut ui.spacing_mut().item_spacing.y);
        self.toolbar(ui, p, now);
        // Beside the list only: in a narrow window the open snippet needs the height.
        if !(narrow && self.narrow_editor && self.selected.is_some()) {
            self.chips(ui, p);
        }
        let y = ui.cursor().top() + 0.5;
        ui.painter().hline(ui.max_rect().x_range(), y, Stroke::new(1.0, p.border));
        ui.add_space(1.0);
        ui.spacing_mut().item_spacing.y = gap;

        if self.snippets.is_empty() {
            let mut new = false;
            let mut import = false;
            kit::empty_state(ui, p, "code", RichText::new(t("Chưa có đoạn mã nào")).size(15.0).family(crate::theme::semibold()), t("Tạo đoạn mã đầu tiên hoặc nhập từ tệp JSON."), |ui| {
                kit::centered_row(ui, |ui| {
                    new = kit::primary_btn(ui, p, "plus", t("Tạo đoạn mã")).clicked();
                    import = kit::btn(ui, p, "import", t("Nhập")).clicked();
                });
            });
            if new {
                self.new_snippet(now);
            }
            if import && self.io.is_none() {
                self.start_import(ui.ctx());
            }
        } else if narrow {
            if self.narrow_editor && self.selected.is_some() {
                self.editor(ui, p, now, true);
            } else {
                egui::Frame::new().inner_margin(egui::Margin { left: 6, right: 6, top: 6, bottom: 0 }).show(ui, |ui| self.list(ui, p));
            }
        } else {
            egui::Panel::left("tb-snip-list")
                .resizable(true)
                .default_size(300.0)
                .size_range(220.0..=520.0)
                .frame(egui::Frame::new().fill(p.panel).inner_margin(egui::Margin { left: 6, right: 6, top: 6, bottom: 6 }))
                .show(ui, |ui| self.list(ui, p));
            egui::CentralPanel::default().frame(egui::Frame::new().fill(p.bg).inner_margin(12)).show(ui, |ui| self.editor(ui, p, now, false));
        }

        self.fill_ui(&ctx, p);
        self.delete_ui(&ctx, p, now);
        let busy = self.fill.is_some() || self.confirm_delete.is_some();
        if let Some((s, _, until)) = self.undo.as_mut().filter(|_| !busy) {
            let msg = tf(format!("Đã xoá \"{}\"", display_title(&s.title)));
            match crate::tb_notes::undo_bar(&ctx, p, page, "snippets", &msg, until) {
                crate::tb_notes::UndoAct::Undo => self.undo_delete(now),
                crate::tb_notes::UndoAct::Close => self.undo = None,
                crate::tb_notes::UndoAct::Keep => {}
            }
        }
    }

    /// The library file could not be read: try again, or start a new library over it.
    fn load_error_ui(&mut self, ui: &mut egui::Ui, p: &Palette, err: &str, now: f64) {
        let (mut retry, mut fresh) = (false, false);
        kit::empty_state(ui, p, "alert", RichText::new(t("Không mở được thư viện đoạn mã")).size(15.0).family(crate::theme::semibold()), err, |ui| {
            kit::centered_row(ui, |ui| {
                retry = kit::btn(ui, p, "refresh", t("Thử lại")).clicked();
                fresh = kit::btn(ui, p, "plus", t("Bắt đầu thư viện mới"))
                    .on_hover_text(t("Dùng thư viện mẫu và lưu đè lên tệp hiện tại, sau khi giữ một bản sao của tệp cũ (không tạo được bản sao thì không ghi đè)."))
                    .clicked();
            });
        });
        if retry {
            self.load();
            if let Some(e) = &self.load_error {
                kit::toast(ui.ctx(), kit::Kind::Error, e.clone());
            }
        } else if fresh {
            // Never write over the unreadable file without a copy of it: a locked or unreadable
            // file that cannot be copied stays as it is.
            if !self.bad_copy {
                match crate::tb_notes::copy_aside(&data_path()) {
                    Ok(_) => self.bad_copy = true,
                    Err(e) => {
                        kit::toast(ui.ctx(), kit::Kind::Error, tf(format!("Không tạo được bản sao của tệp cũ nên chưa ghi đè: {}", e)));
                        return;
                    }
                }
            }
            self.load_error = None;
            self.snippets = starters();
            self.selected = self.snippets.first().map(|s| s.id);
            self.touch(now);
        }
    }

    fn keys(&mut self, ctx: &egui::Context, now: f64, narrow: bool) {
        if self.fill.is_some() || self.confirm_delete.is_some() {
            return;
        }
        let search_id = egui::Id::NULL.with("tb-snip-search");
        let focused = ctx.memory(|m| m.focused());
        let free = focused.is_none() || focused == Some(search_id);
        let dup = ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::D));
        if dup {
            if let Some(id) = self.selected {
                self.duplicate(id, now);
            }
        }
        if ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND | egui::Modifiers::SHIFT, egui::Key::S)) {
            if let Some(id) = self.selected {
                self.toggle_favorite(id, now);
            }
        }
        let (find, new, copy, up, down, del) = ctx.input_mut(|i| {
            (
                i.consume_key(egui::Modifiers::COMMAND, egui::Key::F),
                i.consume_key(egui::Modifiers::COMMAND, egui::Key::N),
                i.consume_key(egui::Modifiers::COMMAND, egui::Key::Enter),
                free && i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowUp),
                free && i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowDown),
                // Only with no text box focused, so it never eats a key meant for a field.
                focused.is_none() && i.consume_key(egui::Modifiers::NONE, egui::Key::Delete),
            )
        });
        if del {
            // Asks first, like the trash button.
            self.confirm_delete = self.selected.filter(|id| self.index_of(*id).is_some());
        }
        if find {
            self.focus_search = true;
            if narrow {
                self.narrow_editor = false;
            }
        }
        if new {
            self.new_snippet(now);
        }
        if copy {
            if let Some(id) = self.selected {
                self.copy(ctx, id);
            }
        }
        if (up || down) && !self.view.is_empty() {
            let cur = self.selected.and_then(|id| self.view.iter().position(|&v| self.snippets[v].id == id));
            let next = match (cur, down) {
                (None, _) => 0,
                (Some(c), true) => (c + 1).min(self.view.len() - 1),
                (Some(c), false) => c.saturating_sub(1),
            };
            self.selected = Some(self.snippets[self.view[next]].id);
            ctx.data_mut(|d| d.insert_temp(egui::Id::NULL.with("tb-snip-scroll"), true));
        }
    }

    fn toolbar(&mut self, ui: &mut egui::Ui, p: &Palette, now: f64) {
        egui::Frame::new().fill(p.panel).inner_margin(egui::Margin::symmetric(10, 7)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().interact_size.y = 30.0;
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                // The buttons as `kit::btn` sizes them, the 24 px shortcuts icon and the gaps.
                let labels_w: f32 = [t("Mới"), t("Nhập"), t("Xuất")].iter().map(|s| ui.fonts_mut(|f| f.layout_no_wrap(s.to_string(), egui::FontId::proportional(13.0), p.fg).size().x) + 46.0).sum();
                let compact = ui.available_width() - labels_w < 260.0;
                let buttons_w = if compact { 3.0 * 30.0 } else { labels_w } + 24.0 + 4.0 * 6.0;
                let w = (ui.available_width() - buttons_w).max(120.0);
                // The search box: an icon and a frameless edit in one 30 px field.
                let (rect, _) = ui.allocate_exact_size(Vec2::new(w, 30.0), Sense::hover());
                let has_focus = ui.memory(|m| m.has_focus(egui::Id::NULL.with("tb-snip-search")));
                ui.painter().rect(rect, 7.0, p.bg, Stroke::new(1.0, if has_focus { p.accent } else { crate::theme::border2(p) }), egui::StrokeKind::Inside);
                crate::icons::paint(ui, egui::Rect::from_center_size(egui::pos2(rect.left() + 15.0, rect.center().y), Vec2::splat(14.0)), "search", 14.0, p.fg3);
                let clear_w = if self.query.is_empty() { 0.0 } else { 26.0 };
                let edit_rect = egui::Rect::from_min_max(egui::pos2(rect.left() + 28.0, rect.top()), egui::pos2(rect.right() - 6.0 - clear_w, rect.bottom()));
                // In a ui of its own: `put` moves the row's cursor to the end of the edit, inside the
                // box, so the next button touched it.
                let mut field = ui.new_child(egui::UiBuilder::new().max_rect(rect));
                let r = field.put(
                    edit_rect,
                    egui::TextEdit::singleline(&mut self.query)
                        .id(egui::Id::NULL.with("tb-snip-search"))
                        .frame(egui::Frame::NONE)
                        .hint_text(t("Tìm theo tiêu đề, thẻ, mã…"))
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
                if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    if let Some(id) = self.selected {
                        let ctx = ui.ctx().clone();
                        self.copy(&ctx, id);
                    }
                }
                if clear_w > 0.0 {
                    let cr = egui::Rect::from_center_size(egui::pos2(rect.right() - 17.0, rect.center().y), Vec2::splat(24.0));
                    if field.put(cr, |ui: &mut egui::Ui| kit::icon_btn(ui, p, "close", t("Xoá tìm kiếm"))).clicked() {
                        self.query.clear();
                    }
                }
                let busy = self.io.is_some();
                let lbl = |s: &'static str| if compact { "" } else { t(s) };
                if kit::btn(ui, p, "plus", lbl("Mới")).on_hover_text(t("Đoạn mã mới (Ctrl+N)")).clicked() {
                    self.new_snippet(now);
                }
                let r = ui.add_enabled(!busy, |ui: &mut egui::Ui| kit::btn(ui, p, "import", lbl("Nhập"))).on_hover_text(t("Nhập từ tệp JSON"));
                if r.clicked() && !busy {
                    self.start_import(ui.ctx());
                }
                let r = ui.add_enabled(!busy && !self.snippets.is_empty(), |ui: &mut egui::Ui| kit::btn(ui, p, "export", lbl("Xuất"))).on_hover_text(t("Xuất toàn bộ ra tệp JSON"));
                if r.clicked() && !busy && !self.snippets.is_empty() {
                    self.start_export(ui.ctx());
                }
                kit::icon_btn(ui, p, "keyboard", t("Phím tắt:\nCtrl+F — tìm đoạn mã\nCtrl+N — đoạn mã mới\nCtrl+Enter / Enter trong ô tìm — sao chép đoạn đang chọn\n↑ / ↓ — chọn đoạn trước / sau\nCtrl+D — nhân bản\nCtrl+Shift+S — gắn / bỏ sao\nDelete — xoá đoạn đang chọn (có hỏi lại)\nEsc trong ô tìm — xoá tìm kiếm\nNhấn đúp một dòng — sao chép · chuột phải — thêm lựa chọn\n\nBiến: ${tên}, ${tên:mặc định}, ${1:chữ} — điền trước khi chép; $${ là ${ thật"));
            });
        });
    }

    fn chips(&mut self, ui: &mut egui::Ui, p: &Palette) {
        if self.snippets.is_empty() {
            return;
        }
        // Languages and tags in use, with counts, most used first.
        let mut langs: Vec<(String, usize)> = Vec::new();
        let mut tags: Vec<(String, usize)> = Vec::new();
        for s in &self.snippets {
            match langs.iter_mut().find(|l| l.0 == s.lang) {
                Some(l) => l.1 += 1,
                None => langs.push((s.lang.clone(), 1)),
            }
            for tg in &s.tags {
                match tags.iter_mut().find(|x| x.0.eq_ignore_ascii_case(tg)) {
                    Some(x) => x.1 += 1,
                    None => tags.push((tg.clone(), 1)),
                }
            }
        }
        let by_count = |a: &(String, usize), b: &(String, usize)| b.1.cmp(&a.1).then(a.0.to_lowercase().cmp(&b.0.to_lowercase()));
        langs.sort_by(by_count);
        tags.sort_by(by_count);
        let folders = folder_counts(&self.snippets);
        if self.folder_filter.as_ref().is_some_and(|f| !folders.iter().any(|x| x.0.eq_ignore_ascii_case(f))) {
            self.folder_filter = None;
        }
        egui::Frame::new().fill(p.panel).inner_margin(egui::Margin { left: 10, right: 10, top: 0, bottom: 8 }).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = egui::vec2(5.0, 5.0);
                let favs = self.snippets.iter().filter(|s| s.favorite).count();
                if favs == 0 {
                    self.fav_only = false;
                } else {
                    let on = self.fav_only;
                    if chip(ui, p, &format!("★ {}", t("Yêu thích")), favs, on, None).on_hover_text(t("Chỉ hiện đoạn mã đã gắn sao")).clicked() {
                        self.fav_only = !on;
                    }
                    ui.add_space(6.0);
                }
                if let Some((fd, n)) = folders.first() {
                    chips_label(ui, p, t("Thư mục"), chip_width(ui, fd, *n, false));
                    for (fd, n) in &folders {
                        let on = self.folder_filter.as_ref().is_some_and(|x| x.eq_ignore_ascii_case(fd));
                        // Nested folders show their last part, indented by a "›" per level.
                        let depth = fd.matches('/').count();
                        let name = format!("{}{}", "› ".repeat(depth), fd.rsplit('/').next().unwrap_or(fd));
                        if chip(ui, p, &name, *n, on, None).on_hover_text(fd).clicked() {
                            self.folder_filter = if on { None } else { Some(fd.clone()) };
                        }
                    }
                    ui.add_space(6.0);
                }
                if let Some((l, n)) = langs.first() {
                    chips_label(ui, p, t("Ngôn ngữ"), chip_width(ui, l, *n, true));
                }
                for (l, n) in &langs {
                    let on = self.lang_filter.as_deref() == Some(l.as_str());
                    if chip(ui, p, l, *n, on, Some(dot_color(p, lang_of(l)))).clicked() {
                        self.lang_filter = if on { None } else { Some(l.clone()) };
                    }
                }
                if !tags.is_empty() {
                    ui.add_space(6.0);
                    let widths: Vec<f32> = tags.iter().map(|(tg, n)| chip_width(ui, &format!("#{tg}"), *n, false)).collect();
                    chips_label(ui, p, t("Thẻ"), widths[0]);
                    // The rest of this row and one more; the other tags behind a "+N" chip, so a
                    // big library's tags do not push the list off the page.
                    let (row, x) = (ui.max_rect(), ui.cursor().left());
                    let fit = crate::tb_notes::chips_that_fit(&widths, x - row.left(), row.width(), 5.0, 2, chip_width(ui, "+", tags.len(), false));
                    for (k, (tg, n)) in tags.iter().enumerate() {
                        let on = self.tag_filter.iter().any(|x| x.eq_ignore_ascii_case(tg));
                        // A tag in use always shows.
                        if k >= fit && !self.all_tags && !on {
                            continue;
                        }
                        if chip(ui, p, &format!("#{tg}"), *n, on, None).clicked() {
                            if on {
                                self.tag_filter.retain(|x| !x.eq_ignore_ascii_case(tg));
                            } else {
                                self.tag_filter.push(tg.clone());
                            }
                        }
                    }
                    if fit < tags.len() {
                        let (text, tip) = if self.all_tags { (t("Thu gọn").to_string(), t("Chỉ hiện các thẻ dùng nhiều nhất")) } else { (format!("+{}", tags.len() - fit), t("Hiện tất cả thẻ")) };
                        let r = ui.add(egui::Label::new(RichText::new(text).size(12.0).color(p.accent)).selectable(false).sense(Sense::click()));
                        if r.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(tip).clicked() {
                            self.all_tags ^= true;
                        }
                    }
                }
                if self.lang_filter.is_some() || !self.tag_filter.is_empty() || self.folder_filter.is_some() || self.fav_only {
                    ui.add_space(4.0);
                    if ui.add(egui::Label::new(RichText::new(t("Bỏ lọc")).size(12.0).color(p.accent)).sense(Sense::click())).on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                        self.lang_filter = None;
                        self.tag_filter.clear();
                        self.folder_filter = None;
                        self.fav_only = false;
                    }
                }
            });
        });
    }

    fn list(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let ctx = ui.ctx().clone();
        ui.horizontal(|ui| {
            ui.add_space(4.0);
            let total = self.snippets.len();
            let shown = self.view.len();
            let text = if shown == total { tf(format!("{} đoạn mã", total)) } else { tf(format!("{} / {} đoạn mã", shown, total)) };
            ui.label(RichText::new(text).size(11.5).color(p.fg3));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let b = kit::icon_btn_on(ui, p, "sort", &tf(format!("Sắp xếp: {}", self.sort.label())), self.sort != SnipSort::Updated);
                egui::Popup::menu(&b).show(|ui| {
                    for s in SnipSort::ALL {
                        if ui.selectable_label(self.sort == s, s.label()).clicked() {
                            self.sort = s;
                            ui.close();
                        }
                    }
                });
                if self.sort != SnipSort::Updated {
                    ui.label(RichText::new(self.sort.label()).size(11.5).color(p.accent));
                }
            });
        });
        ui.add_space(2.0);
        if self.view.is_empty() {
            kit::empty_state(ui, p, "search", RichText::new(t("Không tìm thấy đoạn mã phù hợp")).family(crate::theme::semibold()), t("Thử từ khóa khác hoặc bỏ bớt bộ lọc."), |ui| {
                if kit::btn(ui, p, "close", t("Bỏ lọc")).clicked() {
                    self.query.clear();
                    self.lang_filter = None;
                    self.tag_filter.clear();
                    self.folder_filter = None;
                    self.fav_only = false;
                }
            });
            return;
        }
        let scroll_to = ctx.data_mut(|d| d.remove_temp::<bool>(egui::Id::NULL.with("tb-snip-scroll"))).unwrap_or(false);
        let mut pick = None;
        let mut copy = None;
        let mut copy_md = None;
        // From a row's right-click menu: duplicate, star, delete (after asking).
        let (mut dup, mut fav, mut del) = (None, None, None);
        egui::ScrollArea::vertical().id_salt("tb-snip-scroll-area").auto_shrink(false).show(ui, |ui| {
            for &i in &self.view {
                let s = &self.snippets[i];
                let sel = self.selected == Some(s.id);
                let (resp, c) = row(ui, p, s, sel, &self.query);
                if resp.clicked() {
                    pick = Some(s.id);
                }
                if resp.double_clicked() || c {
                    copy = Some(s.id);
                }
                if sel && scroll_to {
                    resp.scroll_to_me(None);
                }
                let (id, starred) = (s.id, s.favorite);
                resp.context_menu(|ui| {
                    if ui.button(t("Sao chép")).clicked() {
                        copy = Some(id);
                        ui.close();
                    }
                    if ui.button(t("Sao chép dạng khối Markdown")).on_hover_text(t("Mã trong khối ``` kèm tên ngôn ngữ, để dán vào chat, issue hoặc tài liệu")).clicked() {
                        copy_md = Some(id);
                        ui.close();
                    }
                    if ui.button(t("Nhân bản (Ctrl+D)")).clicked() {
                        dup = Some(id);
                        ui.close();
                    }
                    if ui.button(if starred { t("Bỏ sao (Ctrl+Shift+S)") } else { t("Gắn sao (Ctrl+Shift+S)") }).clicked() {
                        fav = Some(id);
                        ui.close();
                    }
                    ui.separator();
                    if ui.button(t("Xoá… (Delete)")).clicked() {
                        del = Some(id);
                        ui.close();
                    }
                });
            }
        });
        if let Some(id) = pick {
            self.selected = Some(id);
            self.narrow_editor = true;
        }
        if let Some(id) = copy {
            self.copy(&ctx, id);
        }
        if let Some(id) = copy_md {
            self.copy_markdown(&ctx, id);
        }
        let now = ui.input(|i| i.time);
        if let Some(id) = dup {
            self.duplicate(id, now);
            self.narrow_editor = true;
        }
        if let Some(id) = fav {
            self.toggle_favorite(id, now);
        }
        if let Some(id) = del {
            self.selected = Some(id);
            self.confirm_delete = Some(id);
        }
    }

    fn editor(&mut self, ui: &mut egui::Ui, p: &Palette, now: f64, narrow: bool) {
        let Some(i) = self.selected.and_then(|id| self.index_of(id)) else {
            kit::empty_state(ui, p, "code", RichText::new(t("Chưa chọn đoạn mã")).family(crate::theme::semibold()), t("Chọn một đoạn mã trong danh sách để xem và sửa."), |_| {});
            return;
        };
        let ctx = ui.ctx().clone();
        let id = self.snippets[i].id;
        let mut changed = false;
        let (mut do_copy, mut do_dup, mut do_del, mut do_fav, mut do_md) = (false, false, false, false, false);
        let pad = if narrow { 8 } else { 0 };
        egui::Frame::new().inner_margin(egui::Margin::same(pad)).show(ui, |ui| {
            // Title and actions.
            ui.spacing_mut().interact_size.y = 30.0;
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                if narrow && kit::btn(ui, p, "chevron-left", "").on_hover_text(t("Quay lại")).clicked() {
                    self.narrow_editor = false;
                }
                // "Sao chép" (104), three 30 px buttons and the gaps, with some air after the title.
                let actions_w = 104.0 + 3.0 * 30.0 + 4.0 * 6.0 + 8.0;
                let s = &mut self.snippets[i];
                // An id per snippet: with a shared one, Ctrl+Z after picking another snippet put
                // the title of the one left behind into it.
                let width = (ui.available_width() - actions_w).max(80.0);
                let r = crate::tb_notes::title_edit(ui, p, egui::Id::NULL.with(("tb-snip-title", id)), &mut s.title, 16.0, width);
                if self.focus_title {
                    r.request_focus();
                    if let Some(mut st) = egui::TextEdit::load_state(ui.ctx(), r.id) {
                        st.cursor.set_char_range(Some(egui::text::CCursorRange::two(egui::text::CCursor::new(0), egui::text::CCursor::new(s.title.chars().count()))));
                        st.store(ui.ctx(), r.id);
                    }
                    self.focus_title = false;
                }
                changed |= r.changed();
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    do_del = kit::btn(ui, p, "trash", "").on_hover_text(t("Xoá")).clicked();
                    do_dup = kit::btn(ui, p, "copy", "").on_hover_text(t("Nhân bản (Ctrl+D)")).clicked();
                    let fav = self.snippets[i].favorite;
                    // As big as its neighbours; the star is gold when set.
                    let r = kit::btn(ui, p, "", "").on_hover_text(if fav { t("Bỏ sao (Ctrl+Shift+S)") } else { t("Gắn sao — vào mục Yêu thích (Ctrl+Shift+S)") });
                    crate::icons::paint(ui, egui::Rect::from_center_size(r.rect.center(), Vec2::splat(15.0)), "star", 15.0, if fav { STAR } else { p.fg2 });
                    do_fav = r.clicked();
                    let cb = ui.add_sized([104.0, 30.0], kit::primary(t("Sao chép"), p)).on_hover_text(t("Sao chép mã (Ctrl+Enter); chuột phải: dạng khối Markdown"));
                    do_copy = cb.clicked();
                    cb.context_menu(|ui| {
                        if ui.button(t("Sao chép dạng khối Markdown")).clicked() {
                            do_md = true;
                            ui.close();
                        }
                    });
                });
            });
            ui.add_space(6.0);
            // Folder, language and tags.
            let folders = folder_counts(&self.snippets);
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = egui::vec2(6.0, 6.0);
                ui.spacing_mut().interact_size.y = 30.0;
                let s = &mut self.snippets[i];
                let folder_label = if s.folder.is_empty() { t("Không thư mục").to_string() } else { s.folder.clone() };
                let folder_input = &mut self.folder_input;
                egui::ComboBox::from_id_salt(("tb-snip-folder", id)).selected_text(folder_label).width(140.0).height(320.0).show_ui(ui, |ui| {
                    if ui.selectable_label(s.folder.is_empty(), t("Không thư mục")).clicked() && !s.folder.is_empty() {
                        s.folder.clear();
                        changed = true;
                    }
                    for (fd, _) in &folders {
                        if ui.selectable_label(s.folder.eq_ignore_ascii_case(fd), fd).clicked() && !s.folder.eq_ignore_ascii_case(fd) {
                            s.folder = fd.clone();
                            changed = true;
                        }
                    }
                    ui.separator();
                    let r = ui.add(egui::TextEdit::singleline(folder_input).align(egui::Align2::LEFT_CENTER).hint_text(t("Thư mục mới… (Enter)")).desired_width(180.0));
                    if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                        let fd = clean_folder(folder_input);
                        if !fd.is_empty() && fd != s.folder {
                            s.folder = fd;
                            changed = true;
                        }
                        folder_input.clear();
                        ui.close();
                    }
                    r.on_hover_text(t("Dùng / để đặt thư mục trong thư mục khác, ví dụ Git/Nhánh"));
                })
                .response
                .on_hover_text(t("Thư mục"));
                let cur = lang_of(&s.lang);
                // The dot sits in the box with the name: between the two boxes it belonged to neither.
                let dot = dot_color(p, cur);
                let dot = egui::Atom::paint(Vec2::splat(10.0), move |ui, args| {
                    ui.painter().circle_filled(args.rect.center(), 4.5, dot);
                });
                let label = if cur == Lang::Plain && !s.lang.eq_ignore_ascii_case(Lang::Plain.name()) { s.lang.clone() } else { cur.name().to_string() };
                egui::ComboBox::from_id_salt(("tb-snip-lang", id)).selected_text((dot, label)).width(140.0).height(320.0).show_ui(ui, |ui| {
                    for l in Lang::ALL {
                        if l == Lang::Mermaid {
                            continue;
                        }
                        if ui.selectable_label(cur == l && s.lang.eq_ignore_ascii_case(l.name()), l.name()).clicked() {
                            s.lang = l.name().to_string();
                            changed = true;
                        }
                    }
                })
                .response
                .on_hover_text(t("Ngôn ngữ"));
                let mut remove = None;
                for (k, tg) in s.tags.iter().enumerate() {
                    if tag_chip(ui, p, tg).clicked() {
                        remove = Some(k);
                    }
                }
                if let Some(k) = remove {
                    s.tags.remove(k);
                    changed = true;
                }
                // Before the edit: Backspace may have just removed the field's last char.
                let was_empty = self.tag_input.is_empty();
                let r = ui.add_sized([110.0, 30.0], egui::TextEdit::singleline(&mut self.tag_input).hint_text(t("+ thẻ")).align(egui::Align2::LEFT_CENTER));
                let commit = (r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter))) || self.tag_input.contains(',');
                if commit {
                    for part in self.tag_input.split(',') {
                        let tg = clean_tag(part);
                        if !tg.is_empty() && !s.tags.iter().any(|x| x.eq_ignore_ascii_case(&tg)) {
                            s.tags.push(tg);
                            changed = true;
                        }
                    }
                    self.tag_input.clear();
                    if r.lost_focus() {
                        r.request_focus();
                    }
                }
                if r.has_focus() && was_empty && self.tag_input.is_empty() && ui.input(|i| i.key_pressed(egui::Key::Backspace)) && s.tags.pop().is_some() {
                    changed = true;
                }
            });
            ui.add_space(6.0);
            {
                let s = &mut self.snippets[i];
                let did = egui::Id::NULL.with(("tb-snip-desc", id));
                let r = ui.add(egui::TextEdit::multiline(&mut s.description).id(did).hint_text(t("Mô tả ngắn (không bắt buộc)")).desired_rows(1).desired_width(f32::INFINITY).min_size(egui::vec2(0.0, 30.0)).align(egui::Align2::LEFT_CENTER));
                changed |= r.changed();
            }
            ui.add_space(8.0);
            // The code, highlighted.
            // The footer: the placeholders on the left, the stats on the right, or under them when
            // both do not fit in one row (measured first: the code box takes the height left).
            let (ph, used, stats) = {
                let s = &self.snippets[i];
                let used = (s.uses > 0).then(|| {
                    let last = chrono::DateTime::from_timestamp(s.last_used, 0).map(|d| d.with_timezone(&chrono::Local).format("%d/%m %H:%M").to_string()).unwrap_or_default();
                    tf(format!("Đã dùng {} lần, gần nhất {}", s.uses, last))
                });
                let date = chrono::DateTime::from_timestamp(s.updated, 0).map(|d| d.with_timezone(&chrono::Local).format("%d/%m/%Y %H:%M").to_string()).unwrap_or_default();
                let stats = tf(format!("{} dòng · {} ký tự · {}", s.code.lines().count().max(1), s.code.chars().count(), date));
                (placeholders(&s.code), used, stats)
            };
            let wide = |x: &str, size: f32| ui.fonts_mut(|f| f.layout_no_wrap(x.to_string(), egui::FontId::proportional(size), p.fg3).size().x);
            let hint = format!("{} ${{name}} · ${{name:default}} · ${{1:text}}", t("Tạo biến bằng"));
            let badges: Vec<(String, f32)> = ph
                .iter()
                .map(|v| {
                    let short = kit::elide(ui, &v.label(), 120.0, 11.0);
                    let w = wide(&short, 11.0) + 12.0;
                    (short, w)
                })
                .collect();
            let stats_w = wide(&stats, 11.5) + used.as_ref().map_or(0.0, |u| wide(u, 11.5) + 20.0);
            let hits = match_ranges(&self.snippets[i].code, &self.query).len();
            let hits_text = (hits > 0).then(|| tf(format!("{} chỗ khớp tìm kiếm", hits)));
            let hits_w = hits_text.as_ref().map_or(0.0, |h| wide(h, 11.5) + 16.0);
            let label_w = if ph.is_empty() { wide(&hint, 11.5) } else { wide(t("Biến:"), 11.5) + 5.0 };
            let row_w = ui.available_width();
            // Badges past one row are counted in a "+N" badge.
            let widths: Vec<f32> = badges.iter().map(|b| b.1).collect();
            let shown = crate::tb_notes::chips_that_fit(&widths, label_w, (row_w - hits_w).max(0.0), 5.0, 1, 40.0);
            let left_w = label_w + widths[..shown].iter().map(|w| w + 5.0).sum::<f32>() + if shown < widths.len() { 45.0 } else { 0.0 } + hits_w;
            let two_rows = left_w + 16.0 + stats_w > row_w;
            let footer_h = if two_rows { 45.0 } else { 20.0 };
            let code_h = (ui.available_height() - footer_h - 6.0 - 2.0 * ui.spacing().item_spacing.y - 2.0).max(120.0);
            let lang = lang_of(&self.snippets[i].lang);
            let (dark, fg) = (p.dark, p.fg);
            let (query, mbg) = (self.query.clone(), match_bg(p));
            let hl = &mut self.hl;
            let hv = &mut self.hl_ver;
            let mut first = true;
            let hv_key = (id, self.rev);
            let s = &mut self.snippets[i];
            egui::Frame::new().fill(if p.dark { p.bg2 } else { p.bg }).stroke(Stroke::new(1.0, p.border)).corner_radius(7).inner_margin(8).show(ui, |ui| {
                ui.set_height(code_h - 16.0);
                egui::ScrollArea::both().id_salt(("tb-snip-code", id)).auto_shrink(false).show(ui, |ui| {
                    let font = egui::FontId::monospace(13.0);
                    let mut lay = |ui: &egui::Ui, buf: &dyn egui::TextBuffer, _wrap: f32| {
                        // The first layout of a frame sees the code at (id, rev); later ones follow
                        // edits made inside the TextEdit.
                        let ver = if std::mem::take(&mut first) { hv.at(hv_key) } else { hv.fresh() };
                        let mut job = hl.get_versioned(ver, buf.as_str(), lang, dark, fg, &font);
                        job.wrap.max_width = f32::INFINITY;
                        if !query.trim().is_empty() {
                            let r = match_ranges(&job.text, &query);
                            mark_job(&mut job, &r, mbg);
                        }
                        ui.fonts_mut(|f| f.layout_job(job))
                    };
                    let r = ui.add(
                        egui::TextEdit::multiline(&mut s.code)
                            .id(egui::Id::NULL.with(("tb-snip-code-edit", id)))
                            .font(egui::TextStyle::Monospace)
                            .code_editor()
                            .frame(egui::Frame::NONE)
                            .hint_text(t("Dán hoặc gõ mã ở đây…"))
                            .desired_width(f32::INFINITY)
                            .desired_rows(12)
                            .min_size(ui.available_size())
                            .layouter(&mut lay),
                    );
                    changed |= r.changed();
                });
            });
            ui.add_space(6.0);
            // Footer: placeholders and stats.
            let stats_ui = |ui: &mut egui::Ui| {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if let Some(u) = &used {
                        ui.label(RichText::new(u).size(11.5).color(p.fg3));
                        ui.label(RichText::new("·").size(11.5).color(p.fg3));
                    }
                    ui.label(RichText::new(&stats).size(11.5).color(p.fg3));
                });
            };
            ui.spacing_mut().interact_size.y = 20.0;
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 5.0;
                if ph.is_empty() {
                    ui.label(RichText::new(&hint).size(11.5).color(p.fg3));
                } else {
                    ui.label(RichText::new(t("Biến:")).size(11.5).color(p.fg3));
                    for (v, (short, _)) in ph.iter().zip(&badges).take(shown) {
                        let tip = if v.default.is_empty() { v.name.clone() } else { tf(format!("Mặc định: {}", v.default)) };
                        kit::badge(ui, p, short).on_hover_text(tip);
                    }
                    if shown < ph.len() {
                        kit::badge(ui, p, &format!("+{}", ph.len() - shown)).on_hover_text(ph[shown..].iter().map(|v| v.label()).collect::<Vec<_>>().join("\n"));
                    }
                }
                if let Some(h) = &hits_text {
                    ui.add_space(6.0);
                    ui.label(RichText::new(h).size(11.5).color(p.accent));
                }
                if !two_rows {
                    stats_ui(ui);
                }
            });
            if two_rows {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 5.0;
                    stats_ui(ui);
                });
            }
        });
        if changed {
            self.snippets[i].updated = now_ts();
            self.touch(now);
        }
        self.hl_ver.settle((id, self.rev));
        if do_copy {
            self.copy(&ctx, id);
        }
        if do_md {
            self.copy_markdown(&ctx, id);
        }
        if do_dup {
            self.duplicate(id, now);
        }
        if do_fav {
            self.toggle_favorite(id, now);
        }
        if do_del {
            self.confirm_delete = Some(id);
        }
    }

    fn fill_ui(&mut self, ctx: &egui::Context, p: &Palette) {
        let Some(form) = self.fill.as_mut() else { return };
        let mut copy = false;
        let mut copy_raw = false;
        let mut cancel = false;
        let resp = egui::Modal::new(egui::Id::NULL.with("tb-snip-fill"))
            .frame(egui::Frame::new().fill(p.bg).stroke(Stroke::new(1.0, p.border)).corner_radius(10).inner_margin(18))
            .show(ctx, |ui| {
                let w = (ctx.content_rect().width() - 80.0).clamp(280.0, 460.0);
                ui.set_width(w);
                ui.label(RichText::new(t("Điền giá trị")).family(crate::theme::semibold()).size(15.0));
                ui.label(RichText::new(display_title(&form.title)).size(12.0).color(p.fg2));
                ui.add_space(10.0);
                let n = form.fields.len();
                egui::Grid::new("tb-snip-fill-grid").num_columns(2).spacing([10.0, 8.0]).show(ui, |ui| {
                    for (k, (ph, v)) in form.fields.iter_mut().enumerate() {
                        // A long `${1:text}` label is shortened so the field keeps its room.
                        let full = ph.label();
                        let shown = kit::elide(ui, &full, 112.0, 13.0);
                        let tip = if ph.number().is_some() { tf(format!("Vị trí ${}", ph.name)) } else { format!("${{{}}}", ph.name) };
                        let tip = if shown != full { format!("{full}\n{tip}") } else { tip };
                        ui.label(RichText::new(shown).size(13.0).color(p.fg2)).on_hover_text(tip);
                        let r = ui.add_sized([w - 130.0, 30.0], egui::TextEdit::singleline(v).hint_text(ph.default.as_str()).align(egui::Align2::LEFT_CENTER));
                        if k == 0 && form.focus {
                            r.request_focus();
                        }
                        if k + 1 == n && r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                            copy = true;
                        }
                        ui.end_row();
                    }
                });
                form.focus = false;
                ui.add_space(10.0);
                ui.label(RichText::new(t("Xem trước")).size(11.5).color(p.fg3));
                let values: HashMap<String, String> = form.fields.iter().map(|(ph, v)| (ph.name.clone(), if v.is_empty() { ph.default.clone() } else { v.clone() })).collect();
                let out = fill(&form.code, &values);
                egui::Frame::new().fill(p.bg2).stroke(Stroke::new(1.0, p.border)).corner_radius(6).inner_margin(8).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    egui::ScrollArea::both().id_salt("tb-snip-fill-preview").max_height(160.0).show(ui, |ui| {
                        ui.add(egui::Label::new(RichText::new(out).monospace().size(12.0).color(p.fg)).extend());
                    });
                });
                ui.add_space(12.0);
                ui.horizontal(|ui| {
                    copy_raw = kit::btn(ui, p, "", t("Sao chép bản gốc")).clicked();
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        copy |= ui.add_sized([104.0, 30.0], kit::primary(t("Sao chép"), p)).clicked();
                        cancel = kit::btn(ui, p, "", t("Huỷ")).clicked();
                    });
                });
            });
        if resp.should_close() {
            cancel = true;
        }
        if copy {
            let values: HashMap<String, String> = form.fields.iter().map(|(ph, v)| (ph.name.clone(), if v.is_empty() { ph.default.clone() } else { v.clone() })).collect();
            for (ph, v) in &form.fields {
                if !v.is_empty() {
                    self.remembered.insert(remember_key(form.id, ph), v.clone());
                }
            }
            ctx.copy_text(fill(&form.code, &values));
            kit::toast(ctx, kit::Kind::Ok, tf(format!("Đã sao chép \"{}\"", display_title(&form.title))));
            let id = form.id;
            self.fill = None;
            self.record_use(id);
        } else if copy_raw {
            ctx.copy_text(form.code.clone());
            kit::toast(ctx, kit::Kind::Ok, t("Đã sao chép bản gốc"));
            let id = form.id;
            self.fill = None;
            self.record_use(id);
        } else if cancel {
            self.fill = None;
        }
    }

    fn delete_ui(&mut self, ctx: &egui::Context, p: &Palette, now: f64) {
        let Some(id) = self.confirm_delete else { return };
        let Some(i) = self.index_of(id) else {
            self.confirm_delete = None;
            return;
        };
        let title = display_title(&self.snippets[i].title);
        let (mut yes, mut no) = (false, false);
        let resp = egui::Modal::new(egui::Id::NULL.with("tb-snip-del"))
            .frame(egui::Frame::new().fill(p.bg).stroke(Stroke::new(1.0, p.border)).corner_radius(10).inner_margin(18))
            .show(ctx, |ui| {
                ui.set_width(340.0);
                ui.label(RichText::new(t("Xoá đoạn mã?")).family(crate::theme::semibold()).size(15.0));
                ui.add_space(6.0);
                ui.label(RichText::new(tf(format!("\"{}\" sẽ bị xoá khỏi thư viện (hoàn tác được ngay sau đó bằng Ctrl+Z).", title))).color(p.fg2));
                ui.add_space(14.0);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    yes = kit::danger_btn(ui, p, "trash", t("Xoá")).clicked() || ui.input(|i| i.key_pressed(egui::Key::Enter));
                    no = kit::btn(ui, p, "", t("Huỷ")).clicked();
                });
            });
        if resp.should_close() {
            no = true;
        }
        if yes {
            self.confirm_delete = None;
            self.delete(id, now);
            self.narrow_editor = false;
        } else if no {
            self.confirm_delete = None;
        }
    }
}

fn display_title(s: &str) -> String {
    if s.trim().is_empty() { t("(không tên)").to_string() } else { s.trim().to_string() }
}

/// The label of a group of filter chips. It moves to the next row with its first chip
/// (`next_w` wide) instead of staying alone at the end of one.
fn chips_label(ui: &mut egui::Ui, p: &Palette, text: &str, next_w: f32) {
    let w = ui.fonts_mut(|f| f.layout_no_wrap(text.to_string(), egui::FontId::proportional(11.5), p.fg3).size().x);
    let (row, x) = (ui.max_rect(), ui.cursor().left());
    if x > row.left() && x + w + 5.0 + next_w > row.right() {
        ui.end_row();
    }
    // As tall as a chip: at the start of a row a plain label sat above the chips' middle.
    let (r, _) = ui.allocate_exact_size(egui::vec2(w, 24.0), Sense::hover());
    ui.painter().text(r.left_center(), egui::Align2::LEFT_CENTER, text, egui::FontId::proportional(11.5), p.fg3);
}

/// The width of a `chip`.
fn chip_width(ui: &egui::Ui, text: &str, count: usize, dot: bool) -> f32 {
    let w = |s: String, size: f32| ui.fonts_mut(|f| f.layout_no_wrap(s, egui::FontId::proportional(size), Color32::WHITE).size().x);
    w(text.to_string(), 12.0) + w(count.to_string(), 10.5) + if dot { 38.0 } else { 26.0 }
}

/// A filter chip: a rounded pill, accent when on.
fn chip(ui: &mut egui::Ui, p: &Palette, text: &str, count: usize, on: bool, dot: Option<Color32>) -> egui::Response {
    let font = egui::FontId::proportional(12.0);
    let small = egui::FontId::proportional(10.5);
    let n = count.to_string();
    let dw = if dot.is_some() { 12.0 } else { 0.0 };
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(chip_width(ui, text, count, dot.is_some()), 24.0), Sense::click());
    let (h, _) = kit::anim(ui, &resp);
    let fill = if on { kit::accent_bg(p) } else { kit::mix(p.bg, p.bg3, h) };
    let stroke = if on { p.accent.gamma_multiply(0.7) } else { kit::mix(p.border, p.accent, h * 0.6) };
    ui.painter().rect(rect, 12.0, fill, Stroke::new(1.0, stroke), egui::StrokeKind::Inside);
    let fg = if on { p.accent } else { kit::mix(p.fg2, p.fg, h) };
    if let Some(c) = dot {
        ui.painter().circle_filled(egui::pos2(rect.left() + 13.0, rect.center().y), 4.0, c);
    }
    ui.painter().text(egui::pos2(rect.left() + 10.0 + dw, rect.center().y), egui::Align2::LEFT_CENTER, text, font, fg);
    ui.painter().text(egui::pos2(rect.right() - 10.0, rect.center().y), egui::Align2::RIGHT_CENTER, n, small, if on { p.accent } else { p.fg3 });
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// A tag of the open snippet with a × that removes it.
fn tag_chip(ui: &mut egui::Ui, p: &Palette, tag: &str) -> egui::Response {
    let font = egui::FontId::proportional(12.0);
    let label = format!("#{tag}");
    let tw = ui.fonts_mut(|f| f.layout_no_wrap(label.clone(), font.clone(), p.fg).size().x);
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(tw + 34.0, 30.0), Sense::click());
    let (h, _) = kit::anim(ui, &resp);
    let r = rect.shrink2(Vec2::new(0.0, 3.0));
    ui.painter().rect(r, 12.0, kit::accent_bg(p), Stroke::new(1.0, kit::mix(p.accent.gamma_multiply(0.4), p.accent, h)), egui::StrokeKind::Inside);
    ui.painter().text(egui::pos2(r.left() + 10.0, r.center().y), egui::Align2::LEFT_CENTER, label, font, p.accent);
    crate::icons::paint(ui, egui::Rect::from_center_size(egui::pos2(r.right() - 12.0, r.center().y), Vec2::splat(11.0)), "close", 11.0, kit::mix(p.fg3, p.fg, h));
    resp.on_hover_text(t("Bỏ thẻ"))
}

/// One snippet in the list: title and language, the first line of code, the tags. Returns the
/// row's response and whether its copy button was clicked.
fn row(ui: &mut egui::Ui, p: &Palette, s: &Snippet, sel: bool, query: &str) -> (egui::Response, bool) {
    let has_tags = !s.tags.is_empty();
    let h = if has_tags { 64.0 } else { 48.0 };
    let w = ui.available_width();
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, h), Sense::click());
    let (hv, _) = kit::anim(ui, &resp);
    let hovered = ui.rect_contains_pointer(rect);
    let fill = if sel { kit::accent_bg(p) } else { kit::mix(p.panel, p.bg3, hv).gamma_multiply(if hv > 0.0 { 1.0 } else { 0.0 }) };
    if sel || hv > 0.0 {
        ui.painter().rect_filled(rect, 7.0, fill);
    }
    if sel {
        ui.painter().rect_filled(egui::Rect::from_min_size(rect.left_top() + egui::vec2(0.0, 8.0), egui::vec2(3.0, h - 16.0)), 2.0, p.accent);
    }
    let left = rect.left() + 12.0;
    let right = rect.right() - 10.0;
    // Language (or the copy button while hovered) on the right of the title line.
    let lang = s.lang.clone();
    let lw = ui.fonts_mut(|f| f.layout_no_wrap(lang.clone(), egui::FontId::proportional(11.0), p.fg).size().x);
    // 10.5 px of it is the dot and its gap to the name, the rest keeps the title off the dot.
    let side = if hovered { 30.0 } else { lw + 22.0 };
    // A starred snippet has a small star before its title.
    let star_w = if s.favorite { 16.0 } else { 0.0 };
    if s.favorite {
        crate::icons::paint(ui, egui::Rect::from_center_size(egui::pos2(left + 6.0, rect.top() + 15.0), Vec2::splat(12.0)), "star", 12.0, STAR);
    }
    let full = display_title(&s.title);
    let title = crate::tb_notes::elide_semibold(ui, &full, (right - left - side - star_w).max(10.0), 13.0);
    let cut = title != full;
    ui.painter().text(egui::pos2(left + star_w, rect.top() + 15.0), egui::Align2::LEFT_CENTER, title, egui::FontId::new(13.0, crate::theme::semibold()), p.fg);
    let mut copy = false;
    if hovered {
        let br = egui::Rect::from_center_size(egui::pos2(right - 10.0, rect.top() + 15.0), Vec2::splat(24.0));
        copy = ui.put(br, |ui: &mut egui::Ui| kit::icon_btn(ui, p, "copy", t("Sao chép"))).clicked();
    } else {
        ui.painter().circle_filled(egui::pos2(right - lw - 7.0, rect.top() + 15.0), 3.5, dot_color(p, lang_of(&lang)));
        ui.painter().text(egui::pos2(right, rect.top() + 15.0), egui::Align2::RIGHT_CENTER, lang, egui::FontId::proportional(11.0), p.fg3);
    }
    // The first code line with a search match (highlighted), else the first non-empty one.
    let first = preview_line(&s.code, query);
    let mono = egui::FontId::monospace(11.5);
    let line = kit::elide_with(first, right - left, |t| ui.fonts_mut(|f| f.layout_no_wrap(t.to_string(), mono.clone(), p.fg).size().x));
    let mut job = egui::text::LayoutJob::single_section(line.clone(), egui::TextFormat { font_id: mono.clone(), color: p.fg2, ..Default::default() });
    mark_job(&mut job, &match_ranges(&line, query), match_bg(p));
    let g = ui.painter().layout_job(job);
    ui.painter().galley(egui::pos2(left, rect.top() + 33.0 - g.size().y / 2.0), g, p.fg2);
    if has_tags {
        let tags = s.tags.iter().map(|t| format!("#{t}")).collect::<Vec<_>>().join("  ");
        let tags = kit::elide(ui, &tags, right - left, 11.0);
        ui.painter().text(egui::pos2(left, rect.top() + 50.0), egui::Align2::LEFT_CENTER, tags, egui::FontId::proportional(11.0), p.accent);
    }
    let desc = s.description.trim();
    let mut tip: Vec<String> = Vec::new();
    if cut {
        tip.push(full);
    }
    if !s.folder.is_empty() {
        tip.push(tf(format!("Thư mục: {}", s.folder)));
    }
    if !desc.is_empty() {
        tip.push(desc.to_string());
    }
    if s.uses > 0 {
        tip.push(tf(format!("Đã dùng {} lần", s.uses)));
    }
    let tip = tip.join("\n");
    let resp = if tip.is_empty() { resp } else { resp.on_hover_text(tip) };
    (resp, copy)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn snip(id: u64, title: &str, lang: &str, tags: &[&str], code: &str) -> Snippet {
        Snippet { id, title: title.into(), lang: lang.into(), tags: tags.iter().map(|t| t.to_string()).collect(), code: code.into(), updated: id as i64, ..Default::default() }
    }

    #[test]
    fn placeholders_are_found_once_in_order() {
        let ph = placeholders("docker run -p ${port:8080}:${port} ${image} --name ${ name }");
        assert_eq!(
            ph,
            vec![
                Placeholder { name: "port".into(), default: "8080".into() },
                Placeholder { name: "image".into(), default: String::new() },
                Placeholder { name: "name".into(), default: String::new() },
            ]
        );
    }

    #[test]
    fn typed_values_are_shared_by_name_but_not_by_tab_stop() {
        let ph = |n: &str| Placeholder { name: n.into(), default: String::new() };
        assert_eq!(remember_key(1, &ph("base")), remember_key(2, &ph("base")));
        assert_ne!(remember_key(1, &ph("1")), remember_key(2, &ph("1")));
        assert_eq!(remember_key(7, &ph("1")), "7:1");
    }

    #[test]
    fn default_from_a_later_use_counts() {
        let ph = placeholders("${a} ${a:x}");
        assert_eq!(ph, vec![Placeholder { name: "a".into(), default: "x".into() }]);
    }

    #[test]
    fn invalid_placeholders_stay_text() {
        assert!(placeholders("echo $HOME ${ } ${a\nb} ${unclosed ${x!y}").is_empty());
        assert_eq!(fill("cost: $5 ${", &HashMap::new()), "cost: $5 ${");
    }

    #[test]
    fn escaped_dollar_brace_is_literal() {
        let code = "echo $${HOME} ${who}";
        assert_eq!(placeholders(code).len(), 1);
        let mut v = HashMap::new();
        v.insert("who".to_string(), "bob".to_string());
        assert_eq!(fill(code, &v), "echo ${HOME} bob");
    }

    #[test]
    fn fill_uses_values_then_defaults() {
        let code = "SELECT * FROM ${table} LIMIT ${n:10}; -- ${table}";
        let mut v = HashMap::new();
        v.insert("table".to_string(), "users".to_string());
        assert_eq!(fill(code, &v), "SELECT * FROM users LIMIT 10; -- users");
        v.insert("n".to_string(), "5".to_string());
        assert_eq!(fill(code, &v), "SELECT * FROM users LIMIT 5; -- users");
    }

    #[test]
    fn unicode_names_and_default_with_colon() {
        let code = "${tên:Hà Nội} ${img:nginx:alpine}";
        let ph = placeholders(code);
        assert_eq!(ph[0], Placeholder { name: "tên".into(), default: "Hà Nội".into() });
        assert_eq!(ph[1], Placeholder { name: "img".into(), default: "nginx:alpine".into() });
        assert_eq!(fill(code, &HashMap::new()), "Hà Nội nginx:alpine");
    }

    #[test]
    fn search_is_accent_insensitive_over_title_tags_and_code() {
        let list = vec![
            snip(1, "Sao lưu cơ sở dữ liệu", "SQL", &["backup"], "BACKUP DATABASE x"),
            snip(2, "Docker prune", "Shell", &["docker", "dọn-dẹp"], "docker system prune"),
            snip(3, "Đổi nhánh", "Shell", &["git"], "git switch main"),
        ];
        assert_eq!(filter(&list, "sao luu", None, &[]), vec![0]);
        assert_eq!(filter(&list, "DON DEP", None, &[]), vec![1]);
        assert_eq!(filter(&list, "doi nhanh", None, &[]), vec![2]);
        assert_eq!(filter(&list, "switch", None, &[]), vec![2]);
        assert_eq!(filter(&list, "#git", None, &[]), vec![2]);
        assert_eq!(filter(&list, "docker prune", None, &[]), vec![1]);
        assert!(filter(&list, "docker git", None, &[]).is_empty());
    }

    #[test]
    fn filters_by_language_and_tags() {
        let list = vec![snip(1, "a", "SQL", &["db"], ""), snip(2, "b", "Shell", &["git", "db"], ""), snip(3, "c", "Shell", &["git"], "")];
        assert_eq!(filter(&list, "", Some("shell"), &[]), vec![2, 1]);
        assert_eq!(filter(&list, "", None, &["DB".to_string()]), vec![1, 0]);
        assert_eq!(filter(&list, "", Some("Shell"), &["db".to_string(), "git".to_string()]), vec![1]);
    }

    #[test]
    fn title_matches_rank_first() {
        let list = vec![snip(5, "Other", "Shell", &[], "uses docker inside"), snip(1, "Docker run", "Shell", &[], "")];
        assert_eq!(filter(&list, "docker", None, &[]), vec![1, 0]);
        assert_eq!(filter(&list, "", None, &[]), vec![0, 1]);
    }

    #[test]
    fn json_round_trip() {
        let list = vec![
            Snippet { id: 1, title: "Tạo nhánh".into(), lang: "Shell".into(), tags: vec!["git".into()], description: "mô tả \"quoted\"".into(), code: "git switch -c ${b}\n\tx".into(), updated: 1_700_000_000, folder: "Git/Nhánh".into(), uses: 3, last_used: 1_700_000_100, favorite: true },
            snip(2, "", "SQL", &[], ""),
        ];
        let back = from_json(&to_json(&list)).unwrap();
        assert_eq!(back, list);
    }

    #[test]
    fn json_accepts_bare_arrays_bom_and_missing_fields() {
        let text = "\u{feff}[{\"title\":\"x\",\"lang\":\"bash\",\"tags\":[\" #a \",\"A\",\"\",\"two words\"],\"code\":\"ls\"}]";
        let list = from_json(text).unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].lang, "Shell");
        assert_eq!(list[0].tags, vec!["a".to_string(), "two-words".to_string()]);
        assert!(from_json("{\"nope\":1}").is_err());
        assert!(from_json("not json").is_err());
    }

    #[test]
    fn merge_skips_duplicates_and_renumbers() {
        let mut lib = vec![snip(7, "a", "SQL", &[], "x")];
        let (added, skipped) = merge(&mut lib, vec![snip(7, "a", "SQL", &[], "x"), snip(7, "b", "SQL", &[], "y")]);
        assert_eq!((added, skipped), (1, 1));
        assert_eq!(lib[1].id, 8);
    }

    #[test]
    fn atomic_write_and_load() {
        let dir = std::env::temp_dir().join(format!("tb-snip-test-{}", std::process::id()));
        let path = dir.join("native-tb-snippets.json");
        let _ = std::fs::remove_dir_all(&dir);
        assert!(matches!(load_from(&path), Loaded::Missing));
        let list = starters();
        write_atomic(&path, &to_json(&list)).unwrap();
        write_atomic(&path, &to_json(&list)).unwrap();
        assert!(!path.with_extension("json.tmp").exists());
        match load_from(&path) {
            Loaded::Ok(l) => assert_eq!(l, list),
            _ => panic!("expected the saved list"),
        }
        std::fs::write(&path, "{broken").unwrap();
        assert!(matches!(load_from(&path), Loaded::Bad(_, Some(_))));
        assert!(std::fs::read_dir(&dir).unwrap().flatten().any(|e| e.file_name().to_string_lossy().starts_with("native-tb-snippets.json.bad-")));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn backups_never_overwrite_and_older_saves_lose_to_newer() {
        let dir = std::env::temp_dir().join(format!("tb-snip-bak-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("native-tb-snippets.json");
        std::fs::write(&path, "{broken").unwrap();
        let a = back_up(&path).unwrap();
        assert!(a.file_name().unwrap().to_string_lossy().starts_with("native-tb-snippets.json.bad-"));
        std::fs::write(&path, "{other").unwrap();
        let b = back_up(&path).unwrap();
        assert_ne!(a, b);
        assert_eq!(std::fs::read_to_string(&a).unwrap(), "{broken", "the first copy is kept");
        assert_eq!(std::fs::read_to_string(&b).unwrap(), "{other");
        // A save numbered before one already written is dropped.
        let s1 = SAVE_SEQ.fetch_add(1, Ordering::SeqCst) + 1;
        let s2 = SAVE_SEQ.fetch_add(1, Ordering::SeqCst) + 1;
        assert!(write_in_turn(s2, &path, "new").is_some());
        assert!(write_in_turn(s1, &path, "old").is_none());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "new");
        save_blocking(&path, "last").unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "last");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn favourites_filter_and_load_with_old_files() {
        let mut st = State::default();
        st.snippets = vec![snip(1, "a", "SQL", &[], ""), snip(2, "b", "SQL", &[], ""), snip(3, "c", "SQL", &[], "")];
        st.snippets[1].favorite = true;
        st.refresh_view();
        assert_eq!(st.view.len(), 3);
        st.fav_only = true;
        st.refresh_view();
        assert_eq!(st.view, vec![1]);
        st.toggle_favorite(1, 0.0);
        // Never let the page write the real library when the test ends.
        st.dirty_at = None;
        st.refresh_view();
        assert_eq!(st.view.iter().map(|&i| st.snippets[i].id).collect::<Vec<_>>(), vec![2, 1]);
        assert!(!from_json(r#"[{"title":"x"}]"#).unwrap()[0].favorite);
    }

    #[test]
    fn starters_cover_the_basics() {
        let s = starters();
        for lang in ["Shell", "PowerShell", "SQL"] {
            assert!(s.iter().any(|x| x.lang == lang));
        }
        for tag in ["git", "docker", "sql", "powershell"] {
            assert!(s.iter().any(|x| x.tags.iter().any(|t| t == tag)));
        }
        let mut ids: Vec<u64> = s.iter().map(|x| x.id).collect();
        ids.dedup();
        assert_eq!(ids.len(), s.len());
        // Every starter survives a JSON round trip unchanged (names already normal).
        assert_eq!(from_json(&to_json(&s)).unwrap(), s);
    }

    #[test]
    fn numbered_tab_stops_sort_first_and_read_their_text() {
        let code = "${name} ${2:port} ${1:host} ${0} ${2}";
        let ph = placeholders(code);
        let names: Vec<&str> = ph.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(names, vec!["1", "2", "0", "name"]);
        assert_eq!(ph.iter().map(|p| p.label()).collect::<Vec<_>>(), vec!["host", "port", "$0", "name"]);
        assert_eq!(ph[0].number(), Some(1));
        assert_eq!(ph[3].number(), None);
        // The same stop shares one value; unfilled stops use their text.
        let mut v = HashMap::new();
        v.insert("2".to_string(), "8080".to_string());
        assert_eq!(fill(code, &v), " 8080 host  8080");
        // "$1" without braces is left alone (shell arguments).
        assert!(placeholders("echo $1 $2").is_empty());
    }

    #[test]
    fn folders_clean_nest_count_and_filter() {
        assert_eq!(clean_folder(" Git / / Nhánh\\cũ "), "Git/Nhánh/cũ");
        assert_eq!(clean_folder(" / "), "");
        let mut a = snip(1, "a", "Shell", &[], "");
        a.folder = "Git".into();
        let mut b = snip(2, "b", "Shell", &[], "");
        b.folder = "Git/Nhánh".into();
        let mut c = snip(3, "c", "SQL", &[], "");
        c.folder = "Gitlab".into();
        let d = snip(4, "d", "SQL", &[], "");
        let list = vec![a, b, c, d];
        assert_eq!(folder_counts(&list), vec![("Git".to_string(), 2), ("Git/Nhánh".to_string(), 1), ("Gitlab".to_string(), 1)]);
        assert_eq!(filter_in(&list, "", Some("git"), None, &[]), vec![1, 0], "a folder includes those inside it, not 'Gitlab'");
        assert_eq!(filter_in(&list, "", Some("Git/Nhánh"), None, &[]), vec![1]);
        assert_eq!(filter_in(&list, "", Some("Gitlab"), Some("SQL"), &[]), vec![2]);
        assert_eq!(filter_in(&list, "nhanh", None, None, &[]), vec![1], "the folder is searched too");
        // Imports clean the folder.
        let back = from_json(r#"[{"title":"x","folder":" a\\b/ "}]"#).unwrap();
        assert_eq!(back[0].folder, "a/b");
    }

    #[test]
    fn every_language_has_a_colour() {
        for l in Lang::ALL {
            assert_ne!(lang_color(l), Color32::TRANSPARENT);
        }
        assert_ne!(lang_color(Lang::Rust), lang_color(Lang::Python));
        assert_eq!(lang_color(lang_of("bash")), lang_color(Lang::Shell));
    }

    #[test]
    fn lang_aliases() {
        assert_eq!(lang_of("bash"), Lang::Shell);
        assert_eq!(lang_of("PowerShell"), Lang::PowerShell);
        assert_eq!(lang_of("sql"), Lang::Sql);
        assert_eq!(lang_of("whatever"), Lang::Plain);
    }

    #[test]
    fn usage_is_counted_and_sorts() {
        let mut list = vec![snip(1, "Bê", "SQL", &[], ""), snip(2, "an", "SQL", &[], ""), snip(3, "Cá", "SQL", &[], "")];
        record_use(&mut list[0], 100);
        record_use(&mut list[0], 200);
        record_use(&mut list[2], 300);
        assert_eq!((list[0].uses, list[0].last_used), (2, 200));
        let base = filter(&list, "", None, &[]);
        assert_eq!(base, vec![2, 1, 0], "latest change first");
        let mut v = base.clone();
        sort_view(&list, &mut v, SnipSort::Recent);
        assert_eq!(v, vec![2, 0, 1], "last copied first, never-copied last");
        let mut v = base.clone();
        sort_view(&list, &mut v, SnipSort::Uses);
        assert_eq!(v, vec![0, 2, 1]);
        let mut v = base.clone();
        sort_view(&list, &mut v, SnipSort::Title);
        assert_eq!(v, vec![1, 0, 2], "marks and case ignored");
        let mut v = base.clone();
        sort_view(&list, &mut v, SnipSort::Updated);
        assert_eq!(v, base);
        // Old files without the fields load with zero uses.
        let old = from_json(r#"[{"title":"x"}]"#).unwrap();
        assert_eq!((old[0].uses, old[0].last_used), (0, 0));
    }

    #[test]
    fn match_ranges_ignore_marks_and_case() {
        let text = "SELECT Tên FROM bảng; -- bang";
        let r = match_ranges(text, "bang ten");
        let got: Vec<&str> = r.iter().map(|r| &text[r.clone()]).collect();
        assert_eq!(got, vec!["Tên", "bảng", "bang"]);
        assert!(match_ranges(text, "  ").is_empty());
        assert!(match_ranges(text, "khong").is_empty());
        // Decomposed marks stay inside the match; overlapping words merge.
        let d = "cafe\u{301} x";
        assert_eq!(match_ranges(d, "cafe"), vec![0..6]);
        assert_eq!(match_ranges("abcd", "abc bcd"), vec![0..4]);
        assert_eq!(match_ranges("#tag", "#tag"), vec![1..4]);
    }

    #[test]
    fn mark_job_splits_sections() {
        let fmt = egui::TextFormat::default();
        let mut job = egui::text::LayoutJob::default();
        job.append("hello ", 0.0, fmt.clone());
        // A different colour keeps egui from merging the two sections.
        job.append("world", 0.0, egui::TextFormat { color: Color32::BLUE, ..fmt });
        mark_job(&mut job, &[3..8], Color32::RED);
        let parts: Vec<(std::ops::Range<usize>, bool)> = job.sections.iter().map(|s| (s.byte_range.start.0..s.byte_range.end.0, s.format.background == Color32::RED)).collect();
        assert_eq!(parts, vec![(0..3, false), (3..6, true), (6..8, true), (8..11, false)]);
    }

    #[test]
    fn undo_puts_a_deleted_snippet_back_in_place() {
        let mut list = vec![snip(1, "a", "SQL", &[], ""), snip(2, "b", "SQL", &[], ""), snip(3, "c", "SQL", &[], "")];
        let gone = list.remove(1);
        assert_eq!(restore_snippet(&mut list, gone.clone(), 1), 2);
        assert_eq!(list.iter().map(|s| s.id).collect::<Vec<_>>(), vec![1, 2, 3]);
        // A snippet made since took the old id (ids are max + 1): the restored one gets a new id.
        let gone = list.remove(2);
        list.push(snip(3, "new", "SQL", &[], ""));
        assert_eq!(restore_snippet(&mut list, gone, 2), 4);
        assert_eq!(list.iter().map(|s| (s.id, s.title.as_str())).collect::<Vec<_>>(), vec![(1, "a"), (2, "b"), (4, "c"), (3, "new")]);
        // The list got shorter meanwhile: it goes to the end.
        let mut short = vec![snip(1, "a", "SQL", &[], "")];
        assert_eq!(restore_snippet(&mut short, gone_with(9), 5), 9);
        assert_eq!(short.last().map(|s| s.id), Some(9));
    }

    fn gone_with(id: u64) -> Snippet {
        snip(id, "x", "SQL", &[], "")
    }

    #[test]
    fn imported_titles_are_one_line() {
        let list = from_json(r#"[{"title":"  Tạo nhánh\r\n\n  mới ","code":"x"},{"title":"a  b","code":"y"}]"#).unwrap();
        assert_eq!(list[0].title, "Tạo nhánh mới");
        assert_eq!(list[1].title, "a  b", "a title without line breaks is kept as written");
    }

    #[test]
    fn preview_line_prefers_a_matching_line() {
        let code = "\n  first line\nsecond has Docker\n";
        assert_eq!(preview_line(code, ""), "first line");
        assert_eq!(preview_line(code, "docker"), "second has Docker");
        assert_eq!(preview_line(code, "nothing"), "first line");
        assert_eq!(preview_line("", "x"), "");
    }

    #[test]
    fn markdown_blocks_fence_the_code() {
        assert_eq!(markdown_block(&snip(1, "a", "Shell", &[], "ls -la\n")), "```bash\nls -la\n```");
        assert_eq!(markdown_block(&snip(1, "a", "Plain Text", &[], "x")), "```\nx\n```");
        // Backticks in the code: a longer fence.
        assert_eq!(markdown_block(&snip(1, "a", "Markdown", &[], "```js\nx\n```\r\n")), "````markdown\n```js\nx\n```\n````");
        assert_eq!(fence_tag("C#"), "csharp");
        assert_eq!(fence_tag("C++"), "cpp");
        assert_eq!(fence_tag("Terraform / HCL"), "hcl");
        assert_eq!(fence_tag("SQL"), "sql");
        assert_eq!(fence_tag("Elixir Lang"), "elixir-lang", "an unknown language as written");
        assert_eq!(fence_tag(""), "");
    }

    #[test]
    fn a_filter_that_hides_the_selection_selects_the_first_match() {
        // Nothing here marks the library dirty: dropping the state writes no file.
        let mut st = State::default();
        st.snippets = vec![snip(1, "alpha", "SQL", &[], "a"), snip(2, "beta", "SQL", &[], "b")];
        st.selected = Some(1);
        st.refresh_view();
        assert_eq!(st.selected, Some(1));
        st.query = "beta".into();
        st.refresh_view();
        assert_eq!(st.selected, Some(2), "Enter in the search copies what is listed");
        // A change of the library alone (an edit that stops matching) keeps the selection.
        st.snippets[1].title = "gamma".into();
        st.snippets[1].code = "g".into();
        st.rev += 1;
        st.refresh_view();
        assert!(st.view.is_empty());
        assert_eq!(st.selected, Some(2));
        // Nothing listed: the selection stays.
        st.query = "zzz".into();
        st.refresh_view();
        assert_eq!(st.selected, Some(2));
    }
}
