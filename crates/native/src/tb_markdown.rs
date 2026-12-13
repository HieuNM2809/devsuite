//! Toolbox page "Markdown": an editor on the left and the rendered preview on the right.
//!
//! The preview is `crate::preview::markdown` (the renderer the Code tool uses: headings, emphasis,
//! nested and task lists, highlighted code blocks, tables, links, quotes and alerts, images by
//! path relative to the open file, shown as their alt text when they cannot be found). The two
//! panes scroll together (optional), a contents panel lists the headings and jumps to them, a
//! format bar inserts Markdown (bold, italic, strikethrough, code, link, heading, quote, lists,
//! checklist, table, rule), the status bar counts words and reading time, and the document can be
//! opened from and saved to .md files, exported as an HTML file or copied as HTML.
//!
//! The draft (text, file path, view settings) is kept in native-tb-markdown.json, written by a
//! background thread a moment after the last change, never while DEVSUITE_NATIVE_SHOT is set.
//! File dialogs and file reads and writes run on worker threads.

use crate::i18n::{t, tf};
use crate::kit;
use crate::theme::Palette;
use eframe::egui::{self, Color32, RichText, Sense, Stroke};
use pulldown_cmark::{Event, Options, Parser, Tag, TagEnd};
use serde::{Deserialize, Serialize};
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::sync::Arc;

/// Seconds of quiet after the last change before the draft is written.
const SAVE_DELAY: f64 = 1.0;
/// Below this width only one pane (editor or preview) is shown.
const NARROW: f32 = 640.0;
/// Below this width the contents panel is hidden (the preview's own contents button remains).
const TOC_MIN: f32 = 860.0;
const TOC_W: f32 = 220.0;
/// Words per minute for the reading time.
const WPM: usize = 200;

// ------------------------------------------------------------------ pure logic

fn md_options() -> Options {
    Options::ENABLE_TABLES | Options::ENABLE_TASKLISTS | Options::ENABLE_STRIKETHROUGH | Options::ENABLE_FOOTNOTES | Options::ENABLE_GFM
}

/// Byte offset of char index `ci` (the end of the text when past it).
fn char_to_byte(s: &str, ci: usize) -> usize {
    s.char_indices().nth(ci).map_or(s.len(), |(b, _)| b)
}

fn byte_to_char(s: &str, b: usize) -> usize {
    s[..b.min(s.len())].chars().count()
}

/// The result of a format action: the new text and the selection (char indices) to show.
#[derive(Debug, PartialEq)]
pub struct Edited {
    pub text: String,
    pub sel: (usize, usize),
}

fn edited(text: String, a_byte: usize, b_byte: usize) -> Edited {
    let sel = (byte_to_char(&text, a_byte), byte_to_char(&text, b_byte));
    Edited { text, sel }
}

/// Whether `before` ends and `after` starts with `mark`, without taking one `*` of a `**` pair
/// for italics.
fn around(before: &str, after: &str, mark: &str) -> bool {
    if !(before.ends_with(mark) && after.starts_with(mark)) {
        return false;
    }
    if mark == "*" {
        let b2 = before.ends_with("**") && !before.ends_with("***");
        let a2 = after.starts_with("**") && !after.starts_with("***");
        return !(b2 || a2);
    }
    true
}

/// Wraps the selection in `mark` (`**`, `*`, `~~`, `` ` ``), or unwraps it when it is already
/// wrapped (inside or just around the selection). An empty selection inserts `placeholder`
/// between the marks and selects it.
pub fn wrap_inline(text: &str, sel: (usize, usize), mark: &str, placeholder: &str) -> Edited {
    let (a, b) = (char_to_byte(text, sel.0.min(sel.1)), char_to_byte(text, sel.0.max(sel.1)));
    let inner = &text[a..b];
    let m = mark.len();
    // Selected text that already carries the marks.
    if inner.len() >= 2 * m && inner.starts_with(mark) && inner.ends_with(mark) && !(mark == "*" && inner.starts_with("**") && !inner.starts_with("***")) {
        let out = format!("{}{}{}", &text[..a], &inner[m..inner.len() - m], &text[b..]);
        return edited(out, a, b - 2 * m);
    }
    // Marks just outside the selection.
    if around(&text[..a], &text[b..], mark) {
        let out = format!("{}{}{}", &text[..a - m], inner, &text[b + m..]);
        return edited(out, a - m, b - m);
    }
    if a == b {
        let out = format!("{}{mark}{placeholder}{mark}{}", &text[..a], &text[b..]);
        return edited(out, a + m, a + m + placeholder.len());
    }
    // Keep surrounding spaces outside the marks: "**word** " not "**word **".
    let lead = inner.len() - inner.trim_start().len();
    let trail = inner.len() - inner.trim_end().len();
    if lead + trail >= inner.len() {
        let out = format!("{}{mark}{placeholder}{mark}{}", &text[..b], &text[b..]);
        return edited(out, b + m, b + m + placeholder.len());
    }
    let core = &inner[lead..inner.len() - trail];
    let out = format!("{}{}{mark}{core}{mark}{}{}", &text[..a], &inner[..lead], &inner[inner.len() - trail..], &text[b..]);
    edited(out, a + lead + m, a + lead + m + core.len())
}

/// The byte range of the whole lines the selection touches (a selection ending at the start of
/// a line does not take that line).
fn line_span(text: &str, a: usize, b: usize) -> (usize, usize) {
    let start = text[..a].rfind('\n').map_or(0, |i| i + 1);
    let b = if b > a && text[..b].ends_with('\n') { b - 1 } else { b };
    let end = text[b..].find('\n').map_or(text.len(), |i| b + i);
    (start, end.max(start))
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum LineKind {
    Heading,
    Quote,
    Bullet,
    Numbered,
    Task,
}

/// A list or task marker at the start of `line` (after indentation): its length in bytes.
fn list_marker(line: &str) -> Option<usize> {
    let s = line.trim_start();
    let ind = line.len() - s.len();
    for m in ["- [ ] ", "- [x] ", "- [X] ", "* [ ] ", "* [x] ", "- ", "* ", "+ "] {
        if s.starts_with(m) {
            return Some(ind + m.len());
        }
    }
    let digits = s.bytes().take_while(u8::is_ascii_digit).count();
    if digits > 0 && (s[digits..].starts_with(". ") || s[digits..].starts_with(") ")) {
        return Some(ind + digits + 2);
    }
    None
}

fn has_prefix(line: &str, kind: LineKind) -> bool {
    let s = line.trim_start();
    match kind {
        LineKind::Heading => s.starts_with('#') && s.trim_start_matches('#').starts_with(' ') && s.len() - s.trim_start_matches('#').len() <= 6,
        LineKind::Quote => s.starts_with('>'),
        LineKind::Bullet => (s.starts_with("- ") || s.starts_with("* ") || s.starts_with("+ ")) && !is_task(s),
        LineKind::Numbered => {
            let d = s.bytes().take_while(u8::is_ascii_digit).count();
            d > 0 && (s[d..].starts_with(". ") || s[d..].starts_with(") "))
        }
        LineKind::Task => is_task(s),
    }
}

fn is_task(s: &str) -> bool {
    ["- [ ] ", "- [x] ", "- [X] ", "* [ ] ", "* [x] "].iter().any(|m| s.starts_with(m))
}

fn strip_prefix_kind(line: &str, kind: LineKind) -> String {
    let s = line.trim_start();
    let ind = &line[..line.len() - s.len()];
    let rest = match kind {
        LineKind::Heading => s.trim_start_matches('#').strip_prefix(' ').unwrap_or(s),
        LineKind::Quote => s.strip_prefix("> ").or_else(|| s.strip_prefix('>')).unwrap_or(s),
        _ => list_marker(line).map_or(s, |n| &line[n..]),
    };
    format!("{ind}{rest}")
}

fn add_prefix_kind(line: &str, kind: LineKind, n: usize) -> String {
    let s = line.trim_start();
    let ind = &line[..line.len() - s.len()];
    match kind {
        LineKind::Heading => format!("{ind}## {}", s.trim_start_matches('#').trim_start()),
        LineKind::Quote => format!("> {line}"),
        _ => {
            // Replace another list marker rather than stacking two.
            let rest = list_marker(line).map_or(s, |m| &line[m..]);
            let mark = match kind {
                LineKind::Bullet => "- ".to_string(),
                LineKind::Numbered => format!("{n}. "),
                _ => "- [ ] ".to_string(),
            };
            format!("{ind}{mark}{rest}")
        }
    }
}

/// Toggles a line prefix (heading, quote, bullet, number, task) on the selected lines: removed
/// when every non-blank line has it, added (replacing another list marker) otherwise. The whole
/// affected block is selected afterwards.
pub fn toggle_lines(text: &str, sel: (usize, usize), kind: LineKind) -> Edited {
    let (a, b) = (char_to_byte(text, sel.0.min(sel.1)), char_to_byte(text, sel.0.max(sel.1)));
    let (start, end) = line_span(text, a, b);
    let block = &text[start..end];
    let lines: Vec<&str> = block.split('\n').collect();
    let all = lines.iter().filter(|l| !l.trim().is_empty()).all(|l| has_prefix(l, kind)) && lines.iter().any(|l| !l.trim().is_empty());
    let single_empty = lines.len() == 1 && lines[0].trim().is_empty();
    let mut n = 0;
    let new: Vec<String> = lines
        .iter()
        .map(|l| {
            if single_empty {
                n += 1;
                add_prefix_kind(l, kind, n)
            } else if l.trim().is_empty() {
                l.to_string()
            } else if all {
                strip_prefix_kind(l, kind)
            } else {
                n += 1;
                add_prefix_kind(l, kind, n)
            }
        })
        .collect();
    let joined = new.join("\n");
    let out = format!("{}{}{}", &text[..start], joined, &text[end..]);
    if single_empty {
        let at = start + joined.len();
        return edited(out, at, at);
    }
    edited(out, start, start + joined.len())
}

/// Code: inline backticks for a selection within one line, a fenced block otherwise (an empty
/// selection on a blank line, or several lines).
pub fn toggle_code(text: &str, sel: (usize, usize)) -> Edited {
    let (a, b) = (char_to_byte(text, sel.0.min(sel.1)), char_to_byte(text, sel.0.max(sel.1)));
    let inner = &text[a..b];
    let (ls, le) = line_span(text, a, b);
    let blank_line = a == b && text[ls..le].trim().is_empty();
    if !inner.contains('\n') && !blank_line {
        return wrap_inline(text, sel, "`", "code");
    }
    let body = if inner.is_empty() { "" } else { inner.trim_end_matches('\n') };
    let pre = if a == 0 || text[..a].ends_with('\n') { "" } else { "\n" };
    let block = format!("{pre}```\n{body}\n```");
    let post = if text[b..].starts_with('\n') || b == text.len() { "" } else { "\n" };
    let out = format!("{}{block}{post}{}", &text[..a], &text[b..]);
    let c = a + pre.len() + 4;
    edited(out, c, c + body.len())
}

/// `[selection](https://)` with the URL selected, or `[placeholder](https://)` with the
/// placeholder selected. A selection that looks like a URL becomes the link target.
pub fn insert_link(text: &str, sel: (usize, usize), placeholder: &str) -> Edited {
    let (a, b) = (char_to_byte(text, sel.0.min(sel.1)), char_to_byte(text, sel.0.max(sel.1)));
    let inner = &text[a..b];
    if inner.starts_with("http://") || inner.starts_with("https://") {
        let out = format!("{}[{placeholder}]({inner}){}", &text[..a], &text[b..]);
        return edited(out, a + 1, a + 1 + placeholder.len());
    }
    let label = if inner.is_empty() { placeholder } else { inner };
    let url = "https://";
    let out = format!("{}[{label}]({url}){}", &text[..a], &text[b..]);
    if inner.is_empty() {
        return edited(out, a + 1, a + 1 + label.len());
    }
    let u = a + label.len() + 3;
    edited(out, u, u + url.len())
}

/// Puts `block` on its own lines at the selection, with a blank line before and after it.
/// `select` is a part of `block` to select afterwards (the first occurrence).
pub fn insert_block(text: &str, sel: (usize, usize), block: &str, select: &str) -> Edited {
    let (a, b) = (char_to_byte(text, sel.0.min(sel.1)), char_to_byte(text, sel.0.max(sel.1)));
    let before = &text[..a];
    let after = &text[b..];
    let pre = if before.is_empty() || before.ends_with("\n\n") {
        ""
    } else if before.ends_with('\n') {
        "\n"
    } else {
        "\n\n"
    };
    let post = if after.starts_with("\n\n") || after.is_empty() {
        if after.is_empty() { "\n" } else { "" }
    } else if after.starts_with('\n') {
        "\n"
    } else {
        "\n\n"
    };
    let out = format!("{before}{pre}{block}{post}{after}");
    let at = a + pre.len() + block.find(select).unwrap_or(0);
    edited(out, at, at + if block.contains(select) { select.len() } else { 0 })
}

/// A 3 x 2 table with the given column names.
pub fn table_template(cols: &[&str]) -> String {
    let head = cols.iter().map(|c| format!(" {c} ")).collect::<Vec<_>>().join("|");
    let rule = cols.iter().map(|c| format!(" {} ", "-".repeat(c.chars().count().max(3)))).collect::<Vec<_>>().join("|");
    let empty = cols.iter().map(|c| format!(" {} ", " ".repeat(c.chars().count().max(3)))).collect::<Vec<_>>().join("|");
    format!("|{head}|\n|{rule}|\n|{empty}|\n|{empty}|")
}

/// GitHub's heading anchor (as the preview makes it): lowercase, spaces to `-`, punctuation
/// dropped; repeats get `-1`, `-2`…
fn slug_base(text: &str) -> String {
    text.trim().to_lowercase().chars().filter_map(|c| if c.is_alphanumeric() || c == '-' || c == '_' { Some(c) } else if c.is_whitespace() { Some('-') } else { None }).collect()
}

#[derive(Clone, Debug, PartialEq)]
pub struct Heading {
    pub level: u8,
    pub title: String,
    pub slug: String,
    /// Char index of the heading's first character in the source.
    pub at: usize,
}

/// The headings of `text`, in order, with their anchors.
pub fn headings(text: &str) -> Vec<Heading> {
    let mut out = vec![];
    let mut seen: std::collections::HashMap<String, usize> = Default::default();
    let mut cur: Option<(u8, usize, String)> = None;
    let mut last_b = 0usize;
    let mut last_c = 0usize;
    for (ev, range) in Parser::new_ext(text, md_options()).into_offset_iter() {
        match ev {
            Event::Start(Tag::Heading { level, .. }) => {
                // Char offsets advance incrementally: headings come in order.
                last_c += text[last_b..range.start].chars().count();
                last_b = range.start;
                cur = Some((level as u8, last_c, String::new()));
            }
            Event::Text(s) | Event::Code(s) => {
                if let Some(c) = cur.as_mut() {
                    c.2.push_str(&s);
                }
            }
            Event::End(TagEnd::Heading(_)) => {
                if let Some((level, at, title)) = cur.take() {
                    let title = title.split_whitespace().collect::<Vec<_>>().join(" ");
                    let base = slug_base(&title);
                    let n = seen.entry(base.clone()).or_insert(0);
                    let slug = if *n == 0 { base } else { format!("{base}-{n}") };
                    *n += 1;
                    if !title.is_empty() {
                        out.push(Heading { level, title, slug, at });
                    }
                }
            }
            _ => {}
        }
    }
    out
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Stats {
    pub words: usize,
    pub chars: usize,
    pub lines: usize,
    /// Minutes, rounded up; 0 for an empty text.
    pub minutes: usize,
}

/// Words of the rendered text (Markdown syntax and link targets not counted), characters and
/// lines of the source, and the reading time at `WPM` words a minute.
pub fn stats(text: &str) -> Stats {
    let mut words = 0;
    let mut buf = String::new();
    for ev in Parser::new_ext(text, md_options()) {
        match ev {
            Event::Text(s) | Event::Code(s) => {
                buf.push_str(&s);
            }
            Event::SoftBreak | Event::HardBreak | Event::End(_) | Event::Start(_) => {
                words += count_words(&buf);
                buf.clear();
            }
            _ => {}
        }
    }
    words += count_words(&buf);
    let lines = if text.is_empty() { 0 } else { text.lines().count() + usize::from(text.ends_with('\n')) };
    Stats { words, chars: text.chars().count(), lines, minutes: words.div_ceil(WPM) }
}

fn count_words(s: &str) -> usize {
    s.split_whitespace().filter(|w| w.chars().any(char::is_alphanumeric)).count()
}

fn html_escape(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => o.push_str("&amp;"),
            '<' => o.push_str("&lt;"),
            '>' => o.push_str("&gt;"),
            '"' => o.push_str("&quot;"),
            '\'' => o.push_str("&#39;"),
            c => o.push(c),
        }
    }
    o
}

/// The HTML of the document body; headings carry the same ids as the contents panel.
pub fn html_body(text: &str) -> String {
    let slugs: Vec<String> = {
        // Every heading in order, including empty ones, so the ids line up.
        let mut seen: std::collections::HashMap<String, usize> = Default::default();
        let mut v = vec![];
        let mut cur: Option<String> = None;
        for ev in Parser::new_ext(text, md_options()) {
            match ev {
                Event::Start(Tag::Heading { .. }) => cur = Some(String::new()),
                Event::Text(s) | Event::Code(s) => {
                    if let Some(c) = cur.as_mut() {
                        c.push_str(&s);
                    }
                }
                Event::End(TagEnd::Heading(_)) => {
                    let t = cur.take().unwrap_or_default();
                    let base = slug_base(&t.split_whitespace().collect::<Vec<_>>().join(" "));
                    let n = seen.entry(base.clone()).or_insert(0);
                    v.push(if *n == 0 { base } else { format!("{base}-{n}") });
                    *n += 1;
                }
                _ => {}
            }
        }
        v
    };
    let mut i = 0;
    let events = Parser::new_ext(text, md_options()).map(|ev| match ev {
        Event::Start(Tag::Heading { level, id, classes, attrs }) => {
            let slug = slugs.get(i).cloned().unwrap_or_default();
            i += 1;
            let id = id.or_else(|| if slug.is_empty() { None } else { Some(slug.into()) });
            Event::Start(Tag::Heading { level, id, classes, attrs })
        }
        e => e,
    });
    let mut out = String::new();
    pulldown_cmark::html::push_html(&mut out, events);
    out
}

/// A complete, self-contained HTML page (light and dark styles) for `text`.
pub fn html_document(text: &str, title: &str) -> String {
    format!(
        "<!DOCTYPE html>\n<html lang=\"vi\">\n<head>\n<meta charset=\"utf-8\">\n<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n<title>{}</title>\n<style>\n{}\n</style>\n</head>\n<body>\n<article class=\"markdown-body\">\n{}</article>\n</body>\n</html>\n",
        html_escape(title),
        HTML_CSS,
        html_body(text)
    )
}

const HTML_CSS: &str = "body{margin:0;background:#fff;color:#1f2328;font:16px/1.6 -apple-system,'Segoe UI',Roboto,Helvetica,Arial,sans-serif}
.markdown-body{max-width:860px;margin:0 auto;padding:32px 24px 64px}
h1,h2{border-bottom:1px solid #d1d9e0;padding-bottom:.3em}
h1,h2,h3,h4,h5,h6{margin:1.5em 0 .6em;line-height:1.25}
a{color:#0969da;text-decoration:none}a:hover{text-decoration:underline}
code,pre{font-family:ui-monospace,SFMono-Regular,Consolas,'Liberation Mono',monospace;font-size:85%}
code{background:#eff1f3;padding:.2em .4em;border-radius:6px}
pre{background:#f6f8fa;padding:16px;border-radius:6px;overflow:auto;line-height:1.45}
pre code{background:none;padding:0;font-size:100%}
blockquote{margin:0;padding:0 1em;color:#59636e;border-left:.25em solid #d1d9e0}
table{border-collapse:collapse;margin:1em 0;display:block;overflow:auto}
th,td{border:1px solid #d1d9e0;padding:6px 13px}tr:nth-child(2n){background:#f6f8fa}
img{max-width:100%}hr{border:0;border-top:1px solid #d1d9e0;margin:24px 0}
li.task-list-item,ul>li>input[type=checkbox]{list-style:none}
@media (prefers-color-scheme:dark){body{background:#0d1117;color:#e6edf3}a{color:#4493f8}
h1,h2,hr,th,td,blockquote{border-color:#3d444d}code{background:#2a313c}pre,tr:nth-child(2n){background:#151b23}blockquote{color:#9198a1}}";

/// The title of an export: the first heading, else the file name, else "Tài liệu".
fn doc_title(text: &str, path: Option<&Path>) -> String {
    headings(text)
        .first()
        .map(|h| h.title.clone())
        .or_else(|| path.and_then(|p| p.file_stem()).map(|s| s.to_string_lossy().into_owned()))
        .unwrap_or_else(|| t("Tài liệu").to_string())
}

fn hash_of(s: &str) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    s.hash(&mut h);
    h.finish()
}

/// Index of the heading the reader is in when char `at` is at the top of the view.
fn active_heading(hs: &[Heading], at: usize) -> Option<usize> {
    hs.iter().rposition(|h| h.at <= at).or(if hs.is_empty() { None } else { Some(0) })
}

/// (line, column), 1-based, of char index `at`.
fn line_col(text: &str, at: usize) -> (usize, usize) {
    let b = char_to_byte(text, at);
    let before = &text[..b];
    let line = before.matches('\n').count() + 1;
    let col = before.rsplit('\n').next().map_or(0, |l| l.chars().count()) + 1;
    (line, col)
}

fn sample() -> String {
    format!(
        "# {}\n\n{}\n\n## {}\n\n- **{}**, *{}*, ~~{}~~, `code`\n- [{}](https://commonmark.org)\n\n## {}\n\n- [x] {}\n- [ ] {}\n\n## {}\n\n```rust\nfn main() {{\n    println!(\"Xin chào!\");\n}}\n```\n\n## {}\n\n| {} | {} |\n| --- | --- |\n| Markdown | ✓ |\n| HTML | ✓ |\n\n> {}\n",
        t("Tiêu đề tài liệu"),
        t("Viết Markdown ở bên trái, xem kết quả ở bên phải."),
        t("Định dạng"),
        t("Đậm"),
        t("nghiêng"),
        t("gạch ngang"),
        t("Liên kết"),
        t("Danh sách việc"),
        t("Việc đã xong"),
        t("Việc cần làm"),
        t("Mã nguồn"),
        t("Bảng"),
        t("Cột 1"),
        t("Cột 2"),
        t("Trích dẫn: dùng thanh công cụ hoặc phím tắt để chèn định dạng."),
    )
}

// ------------------------------------------------------------------ persistence

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
pub enum View {
    Editor,
    #[default]
    Split,
    Preview,
}

#[derive(Serialize, Deserialize, Debug, PartialEq)]
#[serde(default)]
struct Saved {
    text: String,
    path: Option<PathBuf>,
    /// Hash of the text as last opened or saved to `path`: tells whether the draft has changes.
    clean: Option<u64>,
    view: View,
    toc: bool,
    sync: bool,
    split: f32,
}

impl Default for Saved {
    fn default() -> Self {
        Saved { text: String::new(), path: None, clean: None, view: View::Split, toc: true, sync: true, split: 0.5 }
    }
}

fn settings_path() -> PathBuf {
    devsuite_server::default_data_dir().join("native-tb-markdown.json")
}

fn shot_mode() -> bool {
    std::env::var_os("DEVSUITE_NATIVE_SHOT").is_some()
}

fn load_saved(path: &Path) -> Saved {
    std::fs::read_to_string(path).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
}

// ------------------------------------------------------------------ state

enum Msg {
    Opened(PathBuf, Result<String, String>),
    /// Saved Markdown: the path and the hash of the text written.
    Saved(PathBuf, u64, Result<(), String>),
    Exported(PathBuf, Result<(), String>),
    Cancelled,
}

#[derive(Clone, Copy, PartialEq)]
enum Pending {
    New,
    Open,
}

#[derive(Clone, Copy)]
enum Fmt {
    Bold,
    Italic,
    Strike,
    Code,
    Link,
    Line(LineKind),
    Table,
    Rule,
}

pub struct State {
    text: String,
    path: Option<PathBuf>,
    clean: Option<u64>,
    view: View,
    show_toc: bool,
    sync: bool,
    split: f32,
    /// Bumped on every text change; caches compare against it.
    gen: u64,
    text_hash: u64,
    hash_gen: u64,
    heads: Vec<Heading>,
    heads_gen: u64,
    stats: Stats,
    stats_gen: u64,
    /// Last known editor selection (char indices).
    sel: (usize, usize),
    lc: (usize, usize),
    lc_key: (u64, usize),
    images: crate::preview::Images,
    hl: crate::syntax::Cache,
    galley: Option<(u64, Arc<egui::Galley>)>,
    last_galley: Option<Arc<egui::Galley>>,
    // Scroll sync: the last offsets seen and the offsets to apply next frame.
    ed_off: f32,
    ed_max: f32,
    pv_off: f32,
    pv_max: f32,
    force_ed: Option<f32>,
    force_pv: Option<f32>,
    no_sync_until: f64,
    top_char: usize,
    // Files.
    tx: mpsc::Sender<Msg>,
    rx: mpsc::Receiver<Msg>,
    busy: bool,
    confirm: Option<Pending>,
    /// New or Open to continue with once the save asked for by the confirmation succeeds.
    after_save: Option<Pending>,
    // Draft saving.
    dirty_at: Option<f64>,
    store: PathBuf,
}

impl Default for State {
    fn default() -> Self {
        let store = settings_path();
        let s = if shot_mode() { Saved::default() } else { load_saved(&store) };
        Self::from_saved(s, store)
    }
}

impl State {
    fn from_saved(s: Saved, store: PathBuf) -> Self {
        let (tx, rx) = mpsc::channel();
        let text_hash = hash_of(&s.text);
        State {
            text: s.text,
            path: s.path,
            clean: s.clean,
            view: s.view,
            show_toc: s.toc,
            sync: s.sync,
            split: s.split.clamp(0.2, 0.8),
            gen: 1,
            text_hash,
            hash_gen: 1,
            heads: vec![],
            heads_gen: 0,
            stats: Stats::default(),
            stats_gen: 0,
            sel: (0, 0),
            lc: (1, 1),
            lc_key: (u64::MAX, 0),
            images: Default::default(),
            hl: Default::default(),
            galley: None,
            last_galley: None,
            ed_off: 0.0,
            ed_max: 0.0,
            pv_off: 0.0,
            pv_max: 0.0,
            force_ed: None,
            force_pv: None,
            no_sync_until: 0.0,
            top_char: 0,
            tx,
            rx,
            busy: false,
            confirm: None,
            after_save: None,
            dirty_at: None,
            store,
        }
    }

    fn editor_id() -> egui::Id {
        egui::Id::NULL.with("tb-md-editor")
    }

    fn changed(&mut self, now: f64) {
        self.gen += 1;
        self.dirty_at = Some(now);
    }

    fn hash(&mut self) -> u64 {
        if self.hash_gen != self.gen {
            self.text_hash = hash_of(&self.text);
            self.hash_gen = self.gen;
        }
        self.text_hash
    }

    /// Whether the text differs from the file (or, with no file, is not empty).
    fn modified(&mut self) -> bool {
        match self.clean {
            Some(c) => self.hash() != c,
            None => !self.text.trim().is_empty(),
        }
    }

    fn refresh(&mut self) {
        if self.heads_gen != self.gen {
            self.heads = headings(&self.text);
            self.heads_gen = self.gen;
        }
        if self.stats_gen != self.gen {
            self.stats = stats(&self.text);
            self.stats_gen = self.gen;
        }
    }

    fn snapshot(&self) -> Saved {
        Saved { text: self.text.clone(), path: self.path.clone(), clean: self.clean, view: self.view, toc: self.show_toc, sync: self.sync, split: self.split }
    }

    /// Writes the draft on a worker thread once the edits have paused.
    fn autosave(&mut self, ctx: &egui::Context, now: f64) {
        let Some(at) = self.dirty_at else { return };
        if now - at < SAVE_DELAY {
            ctx.request_repaint_after(std::time::Duration::from_secs_f64(SAVE_DELAY - (now - at) + 0.05));
            return;
        }
        self.dirty_at = None;
        if shot_mode() {
            return;
        }
        if let Ok(json) = serde_json::to_string(&self.snapshot()) {
            let path = self.store.clone();
            std::thread::spawn(move || {
                let _ = crate::theme::write_atomic(&path, &json);
            });
        }
    }

    fn apply(&mut self, ctx: &egui::Context, e: Edited, now: f64) {
        self.text = e.text;
        self.sel = e.sel;
        self.changed(now);
        let id = Self::editor_id();
        let mut st = egui::TextEdit::load_state(ctx, id).unwrap_or_default();
        st.cursor.set_char_range(Some(egui::text::CCursorRange::two(egui::text::CCursor::new(e.sel.0), egui::text::CCursor::new(e.sel.1))));
        st.store(ctx, id);
        ctx.memory_mut(|m| m.request_focus(id));
    }

    fn format(&mut self, ctx: &egui::Context, f: Fmt, now: f64) {
        let (text, sel) = (&self.text, self.sel);
        let e = match f {
            Fmt::Bold => wrap_inline(text, sel, "**", t("chữ đậm")),
            Fmt::Italic => wrap_inline(text, sel, "*", t("chữ nghiêng")),
            Fmt::Strike => wrap_inline(text, sel, "~~", t("gạch ngang")),
            Fmt::Code => toggle_code(text, sel),
            Fmt::Link => insert_link(text, sel, t("văn bản liên kết")),
            Fmt::Line(k) => toggle_lines(text, sel, k),
            Fmt::Table => {
                let c1 = t("Cột 1");
                insert_block(text, sel, &table_template(&[c1, t("Cột 2"), t("Cột 3")]), c1)
            }
            Fmt::Rule => insert_block(text, sel, "---", ""),
        };
        self.apply(ctx, e, now);
    }

    // ---------- files ----------

    fn request(&mut self, ctx: &egui::Context, what: Pending) {
        if self.busy {
            return;
        }
        if self.modified() {
            self.confirm = Some(what);
            return;
        }
        self.run(ctx, what);
    }

    fn run(&mut self, ctx: &egui::Context, what: Pending) {
        let now = ctx.input(|i| i.time);
        match what {
            Pending::New => {
                self.text.clear();
                self.path = None;
                self.clean = None;
                self.sel = (0, 0);
                self.force_ed = Some(0.0);
                self.force_pv = Some(0.0);
                self.changed(now);
            }
            Pending::Open => {
                self.busy = true;
                let tx = self.tx.clone();
                let dir = self.path.as_ref().and_then(|p| p.parent().map(Path::to_path_buf));
                let ctx = ctx.clone();
                let title = t("Mở tệp Markdown").to_string();
                let filter = t("Markdown").to_string();
                let all = t("Mọi tệp").to_string();
                std::thread::spawn(move || {
                    let mut d = rfd::FileDialog::new().set_title(title).add_filter(filter, &["md", "markdown", "mdx", "txt"]).add_filter(all, &["*"]);
                    if let Some(dir) = dir {
                        d = d.set_directory(dir);
                    }
                    let msg = match d.pick_file() {
                        Some(p) => {
                            let r = std::fs::read(&p).map_err(|e| e.to_string()).and_then(|b| String::from_utf8(b).map_err(|_| t("Tệp không phải văn bản UTF-8").to_string()));
                            Msg::Opened(p, r)
                        }
                        None => Msg::Cancelled,
                    };
                    let _ = tx.send(msg);
                    ctx.request_repaint();
                });
            }
        }
    }

    fn save(&mut self, ctx: &egui::Context, save_as: bool) {
        if self.busy {
            return;
        }
        let text = self.text.clone();
        let h = self.hash();
        let tx = self.tx.clone();
        let ctx2 = ctx.clone();
        match self.path.clone().filter(|_| !save_as) {
            Some(path) => {
                self.busy = true;
                std::thread::spawn(move || {
                    let r = crate::theme::write_atomic(&path, &text);
                    let _ = tx.send(Msg::Saved(path, h, r));
                    ctx2.request_repaint();
                });
            }
            None => {
                self.busy = true;
                let name = format!("{}.md", file_stem_for(&self.text, self.path.as_deref()));
                let dir = self.path.as_ref().and_then(|p| p.parent().map(Path::to_path_buf));
                let title = t("Lưu tệp Markdown").to_string();
                std::thread::spawn(move || {
                    let mut d = rfd::FileDialog::new().set_title(title).add_filter("Markdown", &["md", "markdown"]).set_file_name(name);
                    if let Some(dir) = dir {
                        d = d.set_directory(dir);
                    }
                    let msg = match d.save_file() {
                        Some(path) => {
                            let r = crate::theme::write_atomic(&path, &text);
                            Msg::Saved(path, h, r)
                        }
                        None => Msg::Cancelled,
                    };
                    let _ = tx.send(msg);
                    ctx2.request_repaint();
                });
            }
        }
    }

    fn export_html(&mut self, ctx: &egui::Context) {
        if self.busy {
            return;
        }
        self.busy = true;
        let html = html_document(&self.text, &doc_title(&self.text, self.path.as_deref()));
        let name = format!("{}.html", file_stem_for(&self.text, self.path.as_deref()));
        let dir = self.path.as_ref().and_then(|p| p.parent().map(Path::to_path_buf));
        let tx = self.tx.clone();
        let ctx = ctx.clone();
        let title = t("Xuất HTML").to_string();
        std::thread::spawn(move || {
            let mut d = rfd::FileDialog::new().set_title(title).add_filter("HTML", &["html", "htm"]).set_file_name(name);
            if let Some(dir) = dir {
                d = d.set_directory(dir);
            }
            let msg = match d.save_file() {
                Some(path) => {
                    let r = crate::theme::write_atomic(&path, &html);
                    Msg::Exported(path, r)
                }
                None => Msg::Cancelled,
            };
            let _ = tx.send(msg);
            ctx.request_repaint();
        });
    }

    fn poll(&mut self, ctx: &egui::Context, now: f64) {
        while let Ok(m) = self.rx.try_recv() {
            self.busy = false;
            match m {
                Msg::Cancelled => self.after_save = None,
                Msg::Opened(path, Ok(text)) => {
                    self.clean = Some(hash_of(&text));
                    self.text = text;
                    self.path = Some(path.clone());
                    self.sel = (0, 0);
                    self.force_ed = Some(0.0);
                    self.force_pv = Some(0.0);
                    self.changed(now);
                    let mut st = egui::TextEdit::load_state(ctx, Self::editor_id()).unwrap_or_default();
                    st.cursor.set_char_range(Some(egui::text::CCursorRange::one(egui::text::CCursor::new(0))));
                    st.store(ctx, Self::editor_id());
                    kit::toast(ctx, kit::Kind::Ok, tf(format!("Đã mở {}", file_name(&path))));
                }
                Msg::Opened(path, Err(e)) => kit::toast(ctx, kit::Kind::Error, tf(format!("Không mở được {}: {e}", file_name(&path)))),
                Msg::Saved(path, h, Ok(())) => {
                    self.path = Some(path.clone());
                    self.clean = Some(h);
                    self.dirty_at = Some(now);
                    kit::toast(ctx, kit::Kind::Ok, tf(format!("Đã lưu {}", file_name(&path))));
                    if let Some(next) = self.after_save.take() {
                        self.run(ctx, next);
                    }
                }
                Msg::Saved(path, _, Err(e)) => {
                    self.after_save = None;
                    kit::toast(ctx, kit::Kind::Error, tf(format!("Không lưu được {}: {e}", file_name(&path))));
                }
                Msg::Exported(path, Ok(())) => kit::toast(ctx, kit::Kind::Ok, tf(format!("Đã xuất HTML: {}", file_name(&path)))),
                Msg::Exported(path, Err(e)) => kit::toast(ctx, kit::Kind::Error, tf(format!("Không xuất được {}: {e}", file_name(&path)))),
            }
        }
    }

    // ---------- ui ----------

    pub fn ui(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let ctx = ui.ctx().clone();
        let now = ctx.input(|i| i.time);
        self.poll(&ctx, now);
        self.refresh();
        self.shortcuts(&ctx, now);

        ui.spacing_mut().item_spacing.y = 0.0;
        let full = ui.available_rect_before_wrap();
        let narrow = full.width() < NARROW;
        let view = if narrow && self.view == View::Split { View::Editor } else { self.view };

        let mut tb = ui.new_child(egui::UiBuilder::new().max_rect(full));
        self.toolbar(&mut tb, p, &ctx, narrow, now);
        let tb_bottom = tb.min_rect().bottom();
        ui.painter().hline(full.x_range(), tb_bottom, Stroke::new(1.0, p.border));

        let sb_h = 24.0;
        let body = egui::Rect::from_min_max(egui::pos2(full.left(), tb_bottom + 1.0), egui::pos2(full.right(), (full.bottom() - sb_h).max(tb_bottom + 1.0)));
        let sb = egui::Rect::from_min_max(egui::pos2(full.left(), body.bottom()), full.max);

        // The contents panel on the right.
        let toc_on = self.show_toc && full.width() >= TOC_MIN && !self.heads.is_empty();
        let main = if toc_on {
            let tr = egui::Rect::from_min_max(egui::pos2(body.right() - TOC_W, body.top()), body.max);
            ui.painter().rect_filled(tr, 0.0, p.panel);
            ui.painter().vline(tr.left(), tr.y_range(), Stroke::new(1.0, p.border));
            let mut cu = ui.new_child(egui::UiBuilder::new().max_rect(tr.shrink2(egui::vec2(0.0, 0.0))).id_salt("tb-md-toc"));
            self.toc_ui(&mut cu, p, &ctx, view, now);
            egui::Rect::from_min_max(body.min, egui::pos2(tr.left() - 1.0, body.bottom()))
        } else {
            body
        };

        let (forced_ed, forced_pv) = (self.force_ed.is_some(), self.force_pv.is_some());
        match view {
            View::Editor => {
                let mut eu = ui.new_child(egui::UiBuilder::new().max_rect(main).id_salt("tb-md-ed-pane"));
                self.editor_pane(&mut eu, p, &ctx, now);
            }
            View::Preview => {
                let mut pu = ui.new_child(egui::UiBuilder::new().max_rect(main).id_salt("tb-md-pv-pane"));
                self.preview_pane(&mut pu, p, &ctx, now);
            }
            View::Split => {
                let x = (main.left() + main.width() * self.split).round();
                let left = egui::Rect::from_min_max(main.min, egui::pos2(x - 3.0, main.bottom()));
                let right = egui::Rect::from_min_max(egui::pos2(x + 3.0, main.top()), main.max);
                let handle = egui::Rect::from_min_max(egui::pos2(x - 3.0, main.top()), egui::pos2(x + 3.0, main.bottom()));
                let hr = ui.interact(handle, egui::Id::NULL.with("tb-md-split"), Sense::drag());
                let hot = hr.hovered() || hr.dragged();
                if hot {
                    ctx.set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
                }
                if hr.dragged() {
                    if let Some(pos) = hr.interact_pointer_pos() {
                        self.split = ((pos.x - main.left()) / main.width().max(1.0)).clamp(0.2, 0.8);
                    }
                }
                if hr.drag_stopped() {
                    self.dirty_at = Some(now);
                }
                if hr.double_clicked() {
                    self.split = 0.5;
                    self.dirty_at = Some(now);
                }
                ui.painter().vline(x, main.y_range(), Stroke::new(if hot { 2.0 } else { 1.0 }, if hot { p.accent } else { p.border }));
                let mut eu = ui.new_child(egui::UiBuilder::new().max_rect(left).id_salt("tb-md-ed-pane"));
                self.editor_pane(&mut eu, p, &ctx, now);
                let mut pu = ui.new_child(egui::UiBuilder::new().max_rect(right).id_salt("tb-md-pv-pane"));
                self.preview_pane(&mut pu, p, &ctx, now);
                self.sync_scroll(&ctx, now, forced_ed, forced_pv);
            }
        }

        if view == View::Preview && self.pv_max > 0.0 {
            // No editor on screen: estimate the place in the source from the preview.
            self.top_char = ((self.pv_off / self.pv_max).clamp(0.0, 1.0) * self.stats.chars as f32) as usize;
        }
        let mut su = ui.new_child(egui::UiBuilder::new().max_rect(sb).id_salt("tb-md-status"));
        self.status(&mut su, p);
        ui.advance_cursor_after_rect(full);

        self.confirm_ui(&ctx, p);
        self.images.trim();
        self.autosave(&ctx, now);
    }

    /// Follows one pane's scrolling in the other, by the share of the document scrolled past.
    fn sync_scroll(&mut self, ctx: &egui::Context, now: f64, forced_ed: bool, forced_pv: bool) {
        let (ed, pv) = (self.ed_off, self.pv_off);
        let last = ctx.data(|d| d.get_temp::<(f32, f32)>(egui::Id::NULL.with("tb-md-last-off"))).unwrap_or((ed, pv));
        ctx.data_mut(|d| d.insert_temp(egui::Id::NULL.with("tb-md-last-off"), (ed, pv)));
        if !self.sync || now < self.no_sync_until {
            return;
        }
        let ed_moved = (ed - last.0).abs() > 0.5 && !forced_ed;
        let pv_moved = (pv - last.1).abs() > 0.5 && !forced_pv;
        let frac = |off: f32, max: f32| if max <= 0.0 { 0.0 } else { (off / max).clamp(0.0, 1.0) };
        if ed_moved {
            let y = frac(ed, self.ed_max) * self.pv_max;
            if (y - pv).abs() > 0.5 {
                self.force_pv = Some(y);
                ctx.request_repaint();
            }
        } else if pv_moved {
            let y = frac(pv, self.pv_max) * self.ed_max;
            if (y - ed).abs() > 0.5 {
                self.force_ed = Some(y);
                ctx.request_repaint();
            }
        }
    }

    fn shortcuts(&mut self, ctx: &egui::Context, now: f64) {
        use egui::{Key, KeyboardShortcut, Modifiers};
        let sc = |m: Modifiers, k: Key| KeyboardShortcut::new(m, k);
        let cs = Modifiers::COMMAND | Modifiers::SHIFT;
        if self.confirm.is_some() {
            return;
        }
        if ctx.input_mut(|i| i.consume_shortcut(&sc(cs, Key::S))) {
            self.save(ctx, true);
        } else if ctx.input_mut(|i| i.consume_shortcut(&sc(Modifiers::COMMAND, Key::S))) {
            self.save(ctx, false);
        }
        if ctx.input_mut(|i| i.consume_shortcut(&sc(Modifiers::COMMAND, Key::O))) {
            self.request(ctx, Pending::Open);
        }
        if ctx.input_mut(|i| i.consume_shortcut(&sc(cs, Key::C))) {
            self.copy_html(ctx);
        }
        let focused = ctx.memory(|m| m.has_focus(Self::editor_id()));
        if !focused {
            return;
        }
        let keys: [(Modifiers, Key, Fmt); 7] = [
            (Modifiers::COMMAND, Key::B, Fmt::Bold),
            (Modifiers::COMMAND, Key::I, Fmt::Italic),
            (Modifiers::COMMAND, Key::K, Fmt::Link),
            (Modifiers::COMMAND, Key::E, Fmt::Code),
            (cs, Key::X, Fmt::Strike),
            (cs, Key::L, Fmt::Line(LineKind::Task)),
            (cs, Key::Num8, Fmt::Line(LineKind::Bullet)),
        ];
        for (m, k, f) in keys {
            if ctx.input_mut(|i| i.consume_shortcut(&sc(m, k))) {
                self.format(ctx, f, now);
            }
        }
    }

    fn copy_html(&mut self, ctx: &egui::Context) {
        if self.text.trim().is_empty() {
            kit::toast(ctx, kit::Kind::Info, t("Chưa có nội dung để sao chép"));
            return;
        }
        ctx.copy_text(html_body(&self.text));
        kit::toast(ctx, kit::Kind::Ok, t("Đã sao chép HTML"));
    }

    fn toolbar(&mut self, ui: &mut egui::Ui, p: &Palette, ctx: &egui::Context, narrow: bool, now: f64) {
        kit::toolbar_frame(p).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = egui::vec2(6.0, 4.0);
                let label = |s: &'static str| if narrow { "" } else { s };
                if kit::btn(ui, p, "new-file", label(t("Mới"))).on_hover_text(t("Tài liệu mới")).clicked() {
                    self.request(ctx, Pending::New);
                }
                if kit::btn(ui, p, "folder", label(t("Mở"))).on_hover_text(t("Mở tệp .md (Ctrl+O)")).clicked() {
                    self.request(ctx, Pending::Open);
                }
                let save = kit::btn(ui, p, "save", label(t("Lưu"))).on_hover_text(t("Lưu (Ctrl+S); chuột phải: Lưu thành… (Ctrl+Shift+S)"));
                if save.clicked() {
                    self.save(ctx, false);
                }
                save.context_menu(|ui| {
                    if ui.button(t("Lưu thành…")).clicked() {
                        self.save(ctx, true);
                        ui.close();
                    }
                });
                if self.busy {
                    ui.add(egui::Spinner::new().size(14.0).color(p.fg3));
                }
                kit::tb_sep(ui, p);
                let mut v = self.view;
                let items: Vec<(View, &str)> = if narrow { vec![(View::Editor, t("Soạn")), (View::Preview, t("Xem"))] } else { vec![(View::Editor, t("Soạn")), (View::Split, t("Chia đôi")), (View::Preview, t("Xem"))] };
                if narrow && v == View::Split {
                    v = View::Editor;
                }
                if kit::seg(ui, p, &mut v, &items) {
                    self.view = v;
                    self.dirty_at = Some(now);
                }
                if kit::icon_btn_on(ui, p, "list", t("Mục lục"), self.show_toc).clicked() {
                    self.show_toc = !self.show_toc;
                    self.dirty_at = Some(now);
                }
                if kit::icon_btn_on(ui, p, "split", t("Cuộn đồng bộ hai khung"), self.sync).clicked() {
                    self.sync = !self.sync;
                    self.dirty_at = Some(now);
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    kit::icon_btn(ui, p, "keyboard", "").on_hover_text(shortcuts_help());
                    if kit::btn(ui, p, "download", label(t("Xuất HTML"))).on_hover_text(t("Lưu thành tệp .html")).clicked() {
                        if self.text.trim().is_empty() {
                            kit::toast(ctx, kit::Kind::Info, t("Chưa có nội dung để xuất"));
                        } else {
                            self.export_html(ctx);
                        }
                    }
                    if kit::btn(ui, p, "copy", label(t("Sao chép HTML"))).on_hover_text(t("Sao chép HTML (Ctrl+Shift+C)")).clicked() {
                        self.copy_html(ctx);
                    }
                });
            });
        });
    }

    fn format_bar(&mut self, ui: &mut egui::Ui, p: &Palette, ctx: &egui::Context, now: f64) {
        egui::Frame::new().fill(p.bg2).inner_margin(egui::Margin::symmetric(8, 4)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = egui::vec2(4.0, 4.0);
                let mut pick: Option<Fmt> = None;
                let mut b = |ui: &mut egui::Ui, icon: &str, label: &str, tip: &str, f: Fmt| {
                    if kit::btn(ui, p, icon, label).on_hover_text(tip).clicked() {
                        pick = Some(f);
                    }
                };
                b(ui, "", "H", t("Tiêu đề (##)"), Fmt::Line(LineKind::Heading));
                b(ui, "", "B", t("Đậm (Ctrl+B)"), Fmt::Bold);
                b(ui, "", "I", t("Nghiêng (Ctrl+I)"), Fmt::Italic);
                b(ui, "", "S", t("Gạch ngang (Ctrl+Shift+X)"), Fmt::Strike);
                b(ui, "code", "", t("Mã (Ctrl+E): trong dòng hoặc khối"), Fmt::Code);
                b(ui, "link", "", t("Liên kết (Ctrl+K)"), Fmt::Link);
                kit::tb_sep(ui, p);
                b(ui, "", "❝", t("Trích dẫn"), Fmt::Line(LineKind::Quote));
                b(ui, "list", "", t("Danh sách (Ctrl+Shift+8)"), Fmt::Line(LineKind::Bullet));
                b(ui, "", "1.", t("Danh sách đánh số"), Fmt::Line(LineKind::Numbered));
                b(ui, "check", "", t("Danh sách việc (Ctrl+Shift+L)"), Fmt::Line(LineKind::Task));
                b(ui, "table", "", t("Chèn bảng"), Fmt::Table);
                b(ui, "minus", "", t("Đường kẻ ngang"), Fmt::Rule);
                if let Some(f) = pick {
                    self.format(ctx, f, now);
                }
            });
        });
        let r = ui.min_rect();
        ui.painter().hline(r.x_range(), ui.cursor().top(), Stroke::new(1.0, p.border));
    }

    fn editor_pane(&mut self, ui: &mut egui::Ui, p: &Palette, ctx: &egui::Context, now: f64) {
        ui.spacing_mut().item_spacing.y = 0.0;
        self.format_bar(ui, p, ctx, now);
        ui.add_space(1.0);
        let id = Self::editor_id();
        let font = egui::FontId::monospace(13.5);
        let dark = p.dark;
        let fg = p.fg;
        let mut sa = egui::ScrollArea::vertical().id_salt("tb-md-ed-scroll").auto_shrink(false);
        if let Some(y) = self.force_ed.take() {
            sa = sa.vertical_scroll_offset(y);
        }
        let avail = ui.available_size();
        let hl = &mut self.hl;
        let cache = &mut self.galley;
        let mut layouter = |ui: &egui::Ui, buf: &dyn egui::TextBuffer, wrap: f32| -> Arc<egui::Galley> {
            let s = buf.as_str();
            let mut h = std::collections::hash_map::DefaultHasher::new();
            (s, dark, fg.to_array(), wrap.to_bits()).hash(&mut h);
            let key = h.finish();
            if let Some((k, g)) = cache.as_ref() {
                if *k == key {
                    return g.clone();
                }
            }
            let mut job = hl.get(s, crate::syntax::Lang::Markdown, dark, fg, &font);
            job.wrap.max_width = wrap;
            let g = ui.fonts_mut(|f| f.layout_job(job));
            *cache = Some((key, g.clone()));
            g
        };
        let text = &mut self.text;
        let out = sa.show(ui, |ui| {
            egui::TextEdit::multiline(text)
                .id(id)
                .frame(egui::Frame::NONE)
                .lock_focus(true)
                .desired_width(f32::INFINITY)
                .min_size(egui::vec2(avail.x, avail.y))
                .margin(egui::Margin { left: 14, right: 10, top: 10, bottom: 40 })
                .hint_text(RichText::new(t("Gõ Markdown ở đây… (# Tiêu đề, **đậm**, - [ ] việc cần làm)")).color(p.fg3))
                .layouter(&mut layouter)
                .show(ui)
        });
        let te = out.inner;
        if te.response.response.changed() {
            self.changed(now);
        }
        if let Some(r) = te.cursor_range {
            self.sel = (r.secondary.index.0.min(r.primary.index.0), r.secondary.index.0.max(r.primary.index.0));
            let key = (self.gen, r.primary.index.0);
            if key != self.lc_key {
                self.lc = line_col(&self.text, r.primary.index.0);
                self.lc_key = key;
            }
        }
        self.ed_off = out.state.clamped_offset().y;
        self.ed_max = (out.content_size.y - out.inner_rect.height()).max(0.0);
        // Galley y at the top edge of the view.
        let top = out.inner_rect.top() - te.galley_pos.y;
        self.top_char = te.galley.cursor_from_pos(egui::vec2(0.0, top.max(0.0) + 4.0)).index.0;
        self.last_galley = Some(te.galley.clone());
    }

    fn preview_pane(&mut self, ui: &mut egui::Ui, p: &Palette, ctx: &egui::Context, now: f64) {
        ui.painter().rect_filled(ui.max_rect(), 0.0, p.bg);
        if self.text.trim().is_empty() {
            kit::empty_state(ui, p, "markdown", RichText::new(t("Chưa có nội dung")).size(15.0).family(crate::theme::semibold()).color(p.fg), t("Gõ Markdown ở khung soạn thảo, mở một tệp .md hoặc chèn tài liệu mẫu."), |ui| {
                ui.horizontal(|ui| {
                    let w = 260.0;
                    ui.add_space(((ui.available_width() - w) / 2.0).max(0.0));
                    if ui.add(kit::primary(t("Chèn tài liệu mẫu"), p).min_size(egui::vec2(0.0, 30.0))).clicked() {
                        let e = Edited { text: sample(), sel: (0, 0) };
                        self.apply(ctx, e, now);
                    }
                    if kit::btn(ui, p, "folder", t("Mở tệp…")).clicked() {
                        self.request(ctx, Pending::Open);
                    }
                });
            });
            self.pv_off = 0.0;
            self.pv_max = 0.0;
            return;
        }
        let base = self.path.as_ref().and_then(|x| x.parent().map(Path::to_path_buf));
        let mut env = crate::preview::Env { p, base, images: &mut self.images, click: None, size: 14.5 };
        let mut sa = egui::ScrollArea::vertical().id_salt("tb-md-pv-scroll").auto_shrink(false);
        if let Some(y) = self.force_pv.take() {
            sa = sa.vertical_scroll_offset(y);
        }
        let text = &self.text;
        let out = sa.show(ui, |ui| {
            egui::Frame::new().inner_margin(egui::Margin { left: 0, right: 0, top: 18, bottom: 40 }).show(ui, |ui| {
                ui.set_width(ui.available_width());
                crate::preview::markdown(ui, text, &mut env);
            });
        });
        self.pv_off = out.state.clamped_offset().y;
        self.pv_max = (out.content_size.y - out.inner_rect.height()).max(0.0);
        if let Some(crate::preview::Click::Link(url)) = env.click {
            if url.starts_with("http://") || url.starts_with("https://") || url.starts_with("mailto:") {
                ctx.open_url(egui::OpenUrl::new_tab(&url));
            } else {
                ctx.copy_text(url.clone());
                kit::toast(ctx, kit::Kind::Info, tf(format!("Đã sao chép đường dẫn: {url}")));
            }
        }
    }

    fn toc_ui(&mut self, ui: &mut egui::Ui, p: &Palette, ctx: &egui::Context, view: View, now: f64) {
        ui.add_space(10.0);
        ui.horizontal(|ui| {
            ui.add_space(12.0);
            ui.label(RichText::new(t("Mục lục")).size(12.0).family(crate::theme::semibold()).color(p.fg3));
            ui.label(RichText::new(self.heads.len().to_string()).size(11.0).color(p.fg3));
        });
        ui.add_space(6.0);
        let active = active_heading(&self.heads, self.top_char);
        let top_level = self.heads.iter().map(|h| h.level).min().unwrap_or(1);
        let mut go: Option<usize> = None;
        egui::ScrollArea::vertical().id_salt("tb-md-toc-scroll").auto_shrink(false).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            for (i, h) in self.heads.iter().enumerate() {
                let depth = h.level.saturating_sub(top_level).min(4) as f32;
                let (rect, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 28.0), Sense::click());
                let rect = rect.shrink2(egui::vec2(6.0, 1.0));
                let (hv, _) = kit::anim(ui, &resp);
                let on = active == Some(i);
                if on {
                    ui.painter().rect_filled(rect, 5.0, kit::accent_bg(p));
                } else if hv > 0.0 {
                    ui.painter().rect_filled(rect, 5.0, p.bg3.gamma_multiply(hv));
                }
                let (size, family, color) = match depth as u8 {
                    0 => (13.0, crate::theme::semibold(), p.fg),
                    1 => (12.5, egui::FontFamily::Proportional, p.fg),
                    _ => (12.0, egui::FontFamily::Proportional, p.fg2),
                };
                let color = if on { p.accent } else { kit::mix(color, p.accent, hv * 0.5) };
                let x = rect.left() + 8.0 + depth * 12.0;
                let shown = kit::elide(ui, &h.title, rect.right() - x - 6.0, size);
                ui.painter().text(egui::pos2(x, rect.center().y), egui::Align2::LEFT_CENTER, shown, egui::FontId::new(size, family), color);
                if resp.hovered() {
                    ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
                }
                let resp = resp.on_hover_text(&h.title);
                if resp.clicked() {
                    go = Some(i);
                }
            }
        });
        if let Some(i) = go {
            self.goto_heading(ctx, i, view, now);
        }
    }

    /// Scrolls the editor to a heading and the preview to its anchor.
    fn goto_heading(&mut self, ctx: &egui::Context, i: usize, view: View, now: f64) {
        let Some(h) = self.heads.get(i).cloned() else { return };
        self.no_sync_until = now + 0.8;
        if view != View::Preview {
            if let Some(g) = &self.last_galley {
                let y = g.pos_from_cursor(egui::text::CCursor::new(h.at)).top();
                self.force_ed = Some((y + 10.0 - 8.0).max(0.0));
            }
            let mut st = egui::TextEdit::load_state(ctx, Self::editor_id()).unwrap_or_default();
            st.cursor.set_char_range(Some(egui::text::CCursorRange::one(egui::text::CCursor::new(h.at))));
            st.store(ctx, Self::editor_id());
            self.sel = (h.at, h.at);
        }
        if view != View::Editor {
            // The preview scrolls to a pending anchor on its next pass (same key and payload as
            // `preview::goto_anchor`).
            let pass = ctx.cumulative_pass_nr();
            ctx.data_mut(|d| d.insert_temp(egui::Id::NULL.with("md-preview-anchor"), (h.slug.clone(), pass)));
        }
        ctx.request_repaint();
    }

    fn status(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let s = self.stats;
        let mut left = vec![
            tf(format!("{} từ", s.words)).to_string(),
            tf(format!("{} ký tự", s.chars)).to_string(),
            tf(format!("{} dòng", s.lines)).to_string(),
            if s.minutes == 0 { t("Đọc: 0 phút").to_string() } else { tf(format!("Đọc ~{} phút", s.minutes)).to_string() },
        ];
        if self.view != View::Preview {
            left.push(tf(format!("Dòng {}, cột {}", self.lc.0, self.lc.1)).to_string());
        }
        let name = self.path.as_deref().map(file_name).unwrap_or_else(|| t("Chưa lưu thành tệp").to_string());
        let state = if self.modified() { t("● Có thay đổi") } else { t("Đã lưu") };
        let right = if self.path.is_some() || !self.text.is_empty() { vec![name, state.to_string()] } else { vec![] };
        kit::status_bar(ui, p, &left, &right);
    }

    fn confirm_ui(&mut self, ctx: &egui::Context, p: &Palette) {
        let Some(what) = self.confirm else { return };
        let mut close = false;
        let mut go = false;
        let mut save_first = false;
        let r = egui::Modal::new(egui::Id::NULL.with("tb-md-confirm"))
            .frame(egui::Frame::new().fill(p.bg).stroke(Stroke::new(1.0, p.border)).corner_radius(10).inner_margin(18))
            .show(ctx, |ui| {
                ui.set_width(400.0_f32.min(ctx.content_rect().width() - 60.0));
                ui.label(RichText::new(t("Bỏ các thay đổi chưa lưu?")).family(crate::theme::semibold()).size(15.0));
                ui.add_space(6.0);
                let msg = match what {
                    Pending::New => t("Tài liệu hiện tại có thay đổi chưa lưu. Tạo tài liệu mới sẽ bỏ chúng."),
                    Pending::Open => t("Tài liệu hiện tại có thay đổi chưa lưu. Mở tệp khác sẽ bỏ chúng."),
                };
                ui.add(egui::Label::new(RichText::new(msg).color(p.fg2)).wrap());
                ui.add_space(14.0);
                ui.horizontal(|ui| {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let del = ui.add(egui::Button::new(RichText::new(t("Bỏ thay đổi")).color(Color32::WHITE)).fill(kit::RED).stroke(Stroke::new(1.0, kit::RED)).corner_radius(5).min_size(egui::vec2(0.0, 30.0)));
                        if del.clicked() {
                            go = true;
                        }
                        if kit::btn(ui, p, "save", t("Lưu trước")).clicked() {
                            save_first = true;
                        }
                        if kit::btn(ui, p, "", t("Hủy")).clicked() {
                            close = true;
                        }
                    });
                });
            });
        if go {
            self.confirm = None;
            self.run(ctx, what);
        } else if save_first {
            self.confirm = None;
            self.after_save = Some(what);
            self.save(ctx, false);
        } else if close || r.should_close() {
            self.confirm = None;
        }
    }
}

fn file_name(p: &Path) -> String {
    p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| p.to_string_lossy().into_owned())
}

/// A file name (no extension) for Save As / export: the file's own, else the first heading made
/// safe for a file name, else "tai-lieu".
fn file_stem_for(text: &str, path: Option<&Path>) -> String {
    if let Some(s) = path.and_then(|p| p.file_stem()) {
        return s.to_string_lossy().into_owned();
    }
    let h = headings(text).first().map(|h| h.title.clone()).unwrap_or_default();
    let clean: String = h.chars().filter(|c| !matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*') && !c.is_control()).collect();
    let clean = clean.trim().trim_end_matches('.').chars().take(60).collect::<String>();
    if clean.is_empty() { "tai-lieu".into() } else { clean }
}

fn shortcuts_help() -> String {
    [
        t("Phím tắt"),
        t("Ctrl+O: mở tệp"),
        t("Ctrl+S: lưu · Ctrl+Shift+S: lưu thành…"),
        t("Ctrl+Shift+C: sao chép HTML"),
        t("Ctrl+B / Ctrl+I: đậm / nghiêng"),
        t("Ctrl+E: mã · Ctrl+K: liên kết"),
        t("Ctrl+Shift+X: gạch ngang"),
        t("Ctrl+Shift+8: danh sách · Ctrl+Shift+L: danh sách việc"),
        t("Kéo vạch giữa hai khung để đổi cỡ, nhấp đúp để đặt lại"),
    ]
    .join("\n")
}

// ------------------------------------------------------------------ tests

#[cfg(test)]
mod tests {
    use super::*;

    fn sel_text(e: &Edited) -> String {
        e.text.chars().skip(e.sel.0).take(e.sel.1 - e.sel.0).collect()
    }

    #[test]
    fn char_byte_round_trip_with_vietnamese() {
        let s = "Tiếng Việt";
        assert_eq!(char_to_byte(s, 0), 0);
        assert_eq!(char_to_byte(s, 4), "Tiến".len());
        assert_eq!(char_to_byte(s, 99), s.len());
        assert_eq!(byte_to_char(s, "Tiến".len()), 4);
    }

    #[test]
    fn bold_wraps_and_unwraps() {
        let e = wrap_inline("say hello now", (4, 9), "**", "x");
        assert_eq!(e.text, "say **hello** now");
        assert_eq!(sel_text(&e), "hello");
        // Toggle back with the inner selection.
        let e2 = wrap_inline(&e.text, e.sel, "**", "x");
        assert_eq!(e2.text, "say hello now");
        assert_eq!(sel_text(&e2), "hello");
        // Selection including the marks.
        let e3 = wrap_inline("a **b** c", (2, 7), "**", "x");
        assert_eq!(e3.text, "a b c");
    }

    #[test]
    fn bold_empty_inserts_placeholder_selected() {
        let e = wrap_inline("ab", (1, 1), "**", "đậm");
        assert_eq!(e.text, "a**đậm**b");
        assert_eq!(sel_text(&e), "đậm");
    }

    #[test]
    fn bold_keeps_spaces_outside() {
        let e = wrap_inline("one two three", (3, 8), "**", "x");
        assert_eq!(e.text, "one **two** three");
        assert_eq!(sel_text(&e), "two");
    }

    #[test]
    fn italic_inside_bold_is_not_unwrapping_bold() {
        let e = wrap_inline("**word**", (2, 6), "*", "x");
        assert_eq!(e.text, "***word***");
        let e2 = wrap_inline("*word*", (1, 5), "*", "x");
        assert_eq!(e2.text, "word");
    }

    #[test]
    fn task_list_toggles_and_converts_bullets() {
        let e = toggle_lines("buy milk\nwalk dog", (0, 17), LineKind::Task);
        assert_eq!(e.text, "- [ ] buy milk\n- [ ] walk dog");
        let e2 = toggle_lines(&e.text, (0, 3), LineKind::Task);
        assert_eq!(e2.text, "buy milk\n- [ ] walk dog");
        let e3 = toggle_lines("- a\n- b", (0, 7), LineKind::Task);
        assert_eq!(e3.text, "- [ ] a\n- [ ] b");
        let e4 = toggle_lines("- [x] done", (0, 0), LineKind::Task);
        assert_eq!(e4.text, "done");
    }

    #[test]
    fn numbered_and_quote_and_heading() {
        let e = toggle_lines("a\n\nb", (0, 4), LineKind::Numbered);
        assert_eq!(e.text, "1. a\n\n2. b");
        let q = toggle_lines("x\ny", (0, 3), LineKind::Quote);
        assert_eq!(q.text, "> x\n> y");
        assert_eq!(toggle_lines(&q.text, (0, 7), LineKind::Quote).text, "x\ny");
        let h = toggle_lines("Title", (2, 2), LineKind::Heading);
        assert_eq!(h.text, "## Title");
        assert_eq!(toggle_lines("### T", (0, 0), LineKind::Heading).text, "T");
    }

    #[test]
    fn selection_ending_at_line_start_skips_that_line() {
        let e = toggle_lines("a\nb\nc", (0, 2), LineKind::Bullet);
        assert_eq!(e.text, "- a\nb\nc");
    }

    #[test]
    fn empty_line_gets_marker_and_cursor_after_it() {
        let e = toggle_lines("x\n", (2, 2), LineKind::Task);
        assert_eq!(e.text, "x\n- [ ] ");
        assert_eq!(e.sel, (8, 8));
    }

    #[test]
    fn code_inline_and_block() {
        let e = toggle_code("run ls now", (4, 6));
        assert_eq!(e.text, "run `ls` now");
        let b = toggle_code("a\nb", (0, 3));
        assert_eq!(b.text, "```\na\nb\n```");
        assert_eq!(sel_text(&b), "a\nb");
        let empty = toggle_code("", (0, 0));
        assert_eq!(empty.text, "```\n\n```");
        assert_eq!(empty.sel, (4, 4));
    }

    #[test]
    fn link_selects_url_or_label() {
        let e = insert_link("see docs", (4, 8), "text");
        assert_eq!(e.text, "see [docs](https://)");
        assert_eq!(sel_text(&e), "https://");
        let e2 = insert_link("", (0, 0), "liên kết");
        assert_eq!(e2.text, "[liên kết](https://)");
        assert_eq!(sel_text(&e2), "liên kết");
        let e3 = insert_link("https://x.dev", (0, 13), "text");
        assert_eq!(e3.text, "[text](https://x.dev)");
        assert_eq!(sel_text(&e3), "text");
    }

    #[test]
    fn table_block_is_separated_by_blank_lines() {
        let tbl = table_template(&["A", "B"]);
        assert_eq!(tbl, "| A | B |\n| --- | --- |\n|     |     |\n|     |     |");
        let e = insert_block("para", (4, 4), &tbl, "A");
        assert!(e.text.starts_with("para\n\n| A |"));
        assert!(e.text.ends_with("|\n"));
        assert_eq!(sel_text(&e), "A");
        // The table parses as a table.
        let html = html_body(&e.text);
        assert!(html.contains("<table>"), "{html}");
    }

    #[test]
    fn headings_have_github_slugs_and_offsets() {
        let text = "# Xin chào\n\ntext\n\n## Cài đặt `cargo`\n\n## Cài đặt `cargo`\n\nSetext\n---\n";
        let hs = headings(text);
        assert_eq!(hs.len(), 4);
        assert_eq!(hs[0].slug, "xin-chào");
        assert_eq!(hs[1].title, "Cài đặt cargo");
        assert_eq!(hs[1].slug, "cài-đặt-cargo");
        assert_eq!(hs[2].slug, "cài-đặt-cargo-1");
        assert_eq!(hs[3].level, 2);
        assert_eq!(hs[1].at, text[..text.find("## Cài").unwrap()].chars().count());
        assert_eq!(active_heading(&hs, 0), Some(0));
        assert_eq!(active_heading(&hs, hs[2].at + 3), Some(2));
    }

    #[test]
    fn stats_count_rendered_words() {
        let s = stats("# Hello world\n\nSee [the docs](https://example.com/a/b) now.\n\n- [ ] one\n");
        assert_eq!(s.words, 2 + 4 + 1);
        assert_eq!(s.minutes, 1);
        assert_eq!(s.lines, 6);
        assert_eq!(stats(""), Stats::default());
        let long = "word ".repeat(401);
        assert_eq!(stats(&long).minutes, 3);
    }

    #[test]
    fn html_document_has_ids_and_escaped_title() {
        let doc = html_document("# A & B\n\n## Phần 2\n\n**x** <b>", "A & <B>");
        assert!(doc.starts_with("<!DOCTYPE html>"));
        assert!(doc.contains("<title>A &amp; &lt;B&gt;</title>"));
        assert!(doc.contains("<h1 id=\"a--b\">A &amp; B</h1>"), "{doc}");
        assert!(doc.contains("<h2 id=\"phần-2\">"));
        assert!(doc.contains("<strong>x</strong>"));
        let tasks = html_body("- [x] done\n- [ ] todo\n");
        assert!(tasks.contains("checkbox"));
        let code = html_body("```rust\nfn x() {}\n```\n");
        assert!(code.contains("language-rust"));
    }

    #[test]
    fn title_and_stem_fallbacks() {
        assert_eq!(doc_title("# Ghi chú\n", None), "Ghi chú");
        assert_eq!(doc_title("plain", Some(Path::new("C:/x/readme.md"))), "readme");
        assert_eq!(file_stem_for("# a/b: c?\n", None), "ab c");
        assert_eq!(file_stem_for("", None), "tai-lieu");
        assert_eq!(file_stem_for("# x", Some(Path::new("/d/notes.md"))), "notes");
    }

    #[test]
    fn line_col_counts_chars() {
        assert_eq!(line_col("ab\nđcd", 0), (1, 1));
        assert_eq!(line_col("ab\nđcd", 4), (2, 2));
    }

    #[test]
    fn saved_round_trip_and_defaults() {
        let s = Saved { text: "# x".into(), path: Some(PathBuf::from("a.md")), clean: Some(5), view: View::Preview, toc: false, sync: false, split: 0.3 };
        let json = serde_json::to_string(&s).unwrap();
        assert_eq!(serde_json::from_str::<Saved>(&json).unwrap(), s);
        let d: Saved = serde_json::from_str("{}").unwrap();
        assert_eq!(d, Saved::default());
        let dir = std::env::temp_dir().join(format!("tb-md-test-{}", std::process::id()));
        let path = dir.join("native-tb-markdown.json");
        crate::theme::write_atomic(&path, &json).unwrap();
        assert_eq!(load_saved(&path), s);
        assert_eq!(load_saved(&dir.join("missing.json")), Saved::default());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn modified_tracks_clean_hash() {
        let mut st = State::from_saved(Saved::default(), PathBuf::from("unused.json"));
        assert!(!st.modified());
        st.text = "x".into();
        st.gen += 1;
        assert!(st.modified());
        st.clean = Some(hash_of("x"));
        assert!(!st.modified());
        st.text.push('y');
        st.gen += 1;
        assert!(st.modified());
    }
}
