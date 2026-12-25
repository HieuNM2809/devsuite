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
//! Also: find and replace over the editor (Ctrl+F / Ctrl+H, match count, matches highlighted),
//! "tidy table" that lines up the pipe table under the cursor (Ctrl+Shift+T), a recent files
//! list, a print-friendly HTML export (right-click Export HTML) and a word goal shown as a
//! progress bar in the status bar. A file that arrives from the Open dialog after the draft was
//! edited in the meantime goes through the discard/save confirmation again.
//!
//! Typing like Typora / Obsidian: Enter continues a list, task list or quote (an empty item ends
//! it), Tab / Shift+Tab nest and un-nest list items, pasting a URL over selected text makes a
//! link, the H button sets heading levels 1–6, task boxes in the preview can be clicked, links to
//! other .md files open them, and files dropped on the page open (.md) or insert (images). The
//! status bar counts the selection. A draft file that does not parse is copied to `….json.bad`
//! (or `.bad-2`, …) before it can be overwritten; one that cannot be read, or copied, is never
//! written in that run.
//!
//! Files keep their line ends (`\r\n` files are edited with `\n` and written back with `\r\n`).
//! The open file is looked at again when the window gets the focus back or the page is shown
//! again: changed by another program, it is reloaded when the draft has no edits, else a bar
//! offers to reload it; saving over a file changed on disk since it was read asks first. Typing
//! `*`, `_`, a backtick, `~`, `"`, `(` or `[` over a selection wraps it. The link check
//! (Tools menu) lists `#anchors` with no heading and local files or images that do not exist.
//!
//! The Insert menu puts in what has no button of its own: images picked from disk, tables, quotes,
//! callouts, code blocks, footnotes, contents. A picture pasted from the clipboard is written to
//! `images/` next to the open document and inserted as a relative link.
//!
//! The draft (text, file path, view settings) is kept in native-tb-markdown.json, written by a
//! background thread a moment after the last change and once more when the page is dropped (on
//! exit), never while DEVSUITE_NATIVE_SHOT is set. File dialogs and file reads and writes run on
//! worker threads; no spinner turns while a native file dialog is open.

use crate::i18n::{t, tf};
use crate::kit;
use crate::theme::Palette;
use eframe::egui::{self, Color32, RichText, Sense, Stroke};
use pulldown_cmark::{Event, Options, Parser, Tag, TagEnd, TextMergeStream};
use serde::{Deserialize, Serialize};
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::sync::Arc;

/// Seconds of quiet after the last change before the draft is written.
const SAVE_DELAY: f64 = 1.0;
/// Seconds before a draft that could not be written is tried again.
const SAVE_RETRY: f64 = 5.0;
/// Below this width only one pane (editor or preview) is shown.
const NARROW: f32 = 640.0;
/// Below this width the contents panel is hidden: the contents button opens a menu instead.
const TOC_MIN: f32 = 860.0;
const TOC_W: f32 = 220.0;
/// Space above the first line in the editor and in the preview.
const ED_TOP: f32 = 10.0;
const PV_TOP: f32 = 18.0;
/// Words per minute for the reading time.
const WPM: usize = 200;

// ------------------------------------------------------------------ pure logic

/// The preview's options: word counts and the HTML export see the blocks the preview shows.
fn md_options() -> Options {
    crate::preview::options()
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

/// The longest run of backticks in `s`.
fn longest_ticks(s: &str) -> usize {
    s.split(|c| c != '`').map(str::len).max().unwrap_or(0)
}

/// A code fence that nothing in `body` closes: a backtick more than its longest run, three at least.
fn fence_for(body: &str) -> String {
    "`".repeat((longest_ticks(body) + 1).max(3))
}

/// Inline code around a selection that has backticks in it: marks one longer than its longest run,
/// with a space where a backtick would touch them. Taken off again when they are there already.
fn toggle_ticked(text: &str, a: usize, b: usize) -> Edited {
    let inner = &text[a..b];
    // The whole code span is selected, marks included.
    let n = inner.len() - inner.trim_start_matches('`').len();
    if n > 0 && inner.len() > 2 * n && inner.len() - inner.trim_end_matches('`').len() == n {
        let body = &inner[n..inner.len() - n];
        if !body.split(|c| c != '`').any(|run| run.len() == n) {
            let body = body.strip_prefix(' ').and_then(|s| s.strip_suffix(' ')).filter(|s| s.contains('`')).unwrap_or(body);
            return edited(format!("{}{body}{}", &text[..a], &text[b..]), a, a + body.len());
        }
    }
    // Outer spaces stay outside, as with the other marks.
    let core = inner.trim();
    let a = a + (inner.len() - inner.trim_start().len());
    let b = a + core.len();
    let ticks = "`".repeat(longest_ticks(core) + 1);
    let pad = if core.starts_with('`') || core.ends_with('`') { " " } else { "" };
    let (open, close) = (format!("{ticks}{pad}"), format!("{pad}{ticks}"));
    if text[..a].ends_with(&open) && text[b..].starts_with(&close) {
        return edited(format!("{}{core}{}", &text[..a - open.len()], &text[b + close.len()..]), a - open.len(), b - open.len());
    }
    edited(format!("{}{open}{core}{close}{}", &text[..a], &text[b..]), a + open.len(), b + open.len())
}

/// Code: inline backticks for a selection within one line, a fenced block otherwise (an empty
/// selection on a blank line, or several lines).
pub fn toggle_code(text: &str, sel: (usize, usize)) -> Edited {
    let (a, b) = (char_to_byte(text, sel.0.min(sel.1)), char_to_byte(text, sel.0.max(sel.1)));
    let inner = &text[a..b];
    let (ls, le) = line_span(text, a, b);
    let blank_line = a == b && text[ls..le].trim().is_empty();
    if !inner.contains('\n') && !blank_line {
        return if inner.contains('`') { toggle_ticked(text, a, b) } else { wrap_inline(text, sel, "`", "code") };
    }
    let body = if inner.is_empty() { "" } else { inner.trim_end_matches('\n') };
    let pre = if a == 0 || text[..a].ends_with('\n') { "" } else { "\n" };
    let fence = fence_for(body);
    let block = format!("{pre}{fence}\n{body}\n{fence}");
    let post = if text[b..].starts_with('\n') || b == text.len() { "" } else { "\n" };
    let out = format!("{}{block}{post}{}", &text[..a], &text[b..]);
    let c = a + pre.len() + fence.len() + 1;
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

/// A callout (`> [!KIND]`): around the selected lines, or a new one holding `placeholder`, selected.
pub fn insert_callout(text: &str, sel: (usize, usize), kind: &str, placeholder: &str) -> Edited {
    if sel.0 == sel.1 {
        return insert_block(text, sel, &format!("> [!{kind}]\n> {placeholder}"), placeholder);
    }
    let (a, b) = (char_to_byte(text, sel.0.min(sel.1)), char_to_byte(text, sel.0.max(sel.1)));
    let (start, end) = line_span(text, a, b);
    let body: Vec<String> = text[start..end].split('\n').map(|l| if l.trim().is_empty() { ">".to_string() } else { format!("> {l}") }).collect();
    let block = format!("> [!{kind}]\n{}", body.join("\n"));
    let whole = (byte_to_char(text, start), byte_to_char(text, end));
    insert_block(text, whole, &block, &block)
}

/// A fenced code block around the selection, or a new one with a word in it to type over.
pub fn insert_code_block(text: &str, sel: (usize, usize)) -> Edited {
    let (a, b) = (char_to_byte(text, sel.0.min(sel.1)), char_to_byte(text, sel.0.max(sel.1)));
    let inner = text[a..b].trim_matches('\n');
    let body = if inner.trim().is_empty() { "code" } else { inner };
    let fence = fence_for(body);
    insert_block(text, sel, &format!("{fence}\n{body}\n{fence}"), body)
}

/// A footnote: `[^n]` after the selection (`n` the first number not used yet) and its text, selected,
/// at the end of the document.
pub fn insert_footnote(text: &str, sel: (usize, usize), placeholder: &str) -> Edited {
    let n = (1..).find(|n| !text.contains(&format!("[^{n}]"))).unwrap_or(1);
    let b = char_to_byte(text, sel.0.max(sel.1));
    let body = format!("{}[^{n}]{}", &text[..b], &text[b..]);
    let body = body.trim_end_matches('\n');
    // Under the other footnotes without a blank line, else as a paragraph of its own.
    let last = body.rsplit('\n').next().unwrap_or("");
    let gap = if last.starts_with("[^") && last.contains("]:") { "\n" } else { "\n\n" };
    let out = format!("{body}{gap}[^{n}]: {placeholder}\n");
    let at = out.len() - 1 - placeholder.len();
    let end = out.len() - 1;
    edited(out, at, end)
}

/// Writes a pasted picture as PNG into `images/` in the document's folder `dir`, under the first free
/// name `stem-1.png`, `stem-2.png`… (never over a file that is there).
fn save_pasted(dir: &Path, stem: &str, img: &egui::ColorImage) -> Result<PathBuf, String> {
    use std::io::Write;
    let raw: Vec<u8> = img.pixels().iter().flat_map(|c| c.to_srgba_unmultiplied()).collect();
    let pic = image::RgbaImage::from_raw(img.resolution()[0] as u32, img.resolution()[1] as u32, raw).filter(|i| i.width() > 0 && i.height() > 0).ok_or_else(|| t("Ảnh trống").to_string())?;
    let mut png = std::io::Cursor::new(Vec::new());
    pic.write_to(&mut png, image::ImageFormat::Png).map_err(|e| e.to_string())?;
    let folder = dir.join("images");
    std::fs::create_dir_all(&folder).map_err(|e| e.to_string())?;
    let stem: String = stem.chars().map(|c| if c.is_whitespace() { '-' } else { c }).collect();
    for n in 1..100_000 {
        let path = folder.join(format!("{stem}-{n}.png"));
        match std::fs::OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(mut f) => {
                if let Err(e) = f.write_all(png.get_ref()).and_then(|_| f.flush()) {
                    drop(f);
                    let _ = std::fs::remove_file(&path);
                    return Err(e.to_string());
                }
                return Ok(path);
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e.to_string()),
        }
    }
    Err(t("Thư mục images đã đầy").to_string())
}

/// Which buttons of a bar get their label: `extra` is what each label adds to the width, most
/// useful first, `room` what the bar has left with icons only. Stops at the first that does not fit.
fn fit_labels(extra: &[f32], room: f32) -> Vec<bool> {
    let mut left = room;
    let mut on = true;
    extra
        .iter()
        .map(|w| {
            left -= w;
            on &= left >= 0.0;
            on
        })
        .collect()
}

/// A 3 x 2 table with the given column names.
pub fn table_template(cols: &[&str]) -> String {
    let head = cols.iter().map(|c| format!(" {c} ")).collect::<Vec<_>>().join("|");
    let rule = cols.iter().map(|c| format!(" {} ", "-".repeat(c.chars().count().max(3)))).collect::<Vec<_>>().join("|");
    let empty = cols.iter().map(|c| format!(" {} ", " ".repeat(c.chars().count().max(3)))).collect::<Vec<_>>().join("|");
    format!("|{head}|\n|{rule}|\n|{empty}|\n|{empty}|")
}

#[derive(Clone, Debug, PartialEq)]
pub struct Heading {
    pub level: u8,
    pub title: String,
    pub slug: String,
    /// Char index of the heading's first character in the source.
    pub at: usize,
}

/// The headings of `text`, in order, with the anchors the preview gives them (so a click in the
/// contents panel always finds its heading there: front matter, emoji, images and HTML in
/// headings are read the same way).
pub fn headings(text: &str) -> Vec<Heading> {
    let mut out = vec![];
    let (mut last_b, mut last_c) = (0usize, 0usize);
    for h in crate::preview::headings(text) {
        // Char offsets advance incrementally: headings come in order.
        let at_b = h.at.clamp(last_b, text.len());
        last_c += text.get(last_b..at_b).map_or(0, |s| s.chars().count());
        last_b = at_b;
        if !h.title.is_empty() {
            out.push(Heading { level: h.level, title: h.title, slug: h.slug, at: last_c });
        }
    }
    out
}

/// A table of contents for `heads`: a nested list of links to their anchors, levels counted
/// from the highest one present (no level is skipped in the nesting).
pub fn toc_markdown(heads: &[Heading]) -> String {
    let mut out = String::new();
    // The open levels above the current heading, to nest one step at a time.
    let mut open: Vec<u8> = vec![];
    for h in heads {
        while open.last().is_some_and(|&l| l >= h.level) {
            open.pop();
        }
        let depth = open.len();
        open.push(h.level);
        out.push_str(&format!("{}- {}\n", "  ".repeat(depth), heading_link(h)));
    }
    out.trim_end().to_string()
}

/// `[title](#slug)`: a Markdown link to a heading. The title is plain text, so the Markdown marks
/// in it (`*`, `_`, backticks, `<`…) are escaped and the link reads as the heading does.
pub fn heading_link(h: &Heading) -> String {
    let title: String = h.title.chars().fold(String::new(), |mut s, c| {
        if matches!(c, '\\' | '[' | ']' | '*' | '_' | '`' | '<' | '~') {
            s.push('\\');
        }
        s.push(c);
        s
    });
    format!("[{title}](#{})", h.slug)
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
    // Front matter is not read.
    let (_, _, body) = crate::preview::split_body(text);
    for ev in Parser::new_ext(body, md_options()) {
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
    html_body_with(text, false, |evs| evs)
}

/// `html_body` with the Markdown events passed through `change` first. `print`: what folds is written
/// open, since paper cannot be clicked.
fn html_body_with(text: &str, print: bool, change: impl for<'a> Fn(Vec<Event<'a>>) -> Vec<Event<'a>>) -> String {
    // Every Markdown heading in order, including empty ones, so the ids line up; the same
    // anchors as the preview and the contents panel.
    let slugs: Vec<String> = crate::preview::headings(text).into_iter().map(|h| h.slug).collect();
    // Front matter is shown as a YAML block, as in the preview.
    let (_, yaml, body) = crate::preview::split_body(text);
    let mut out = yaml.map_or_else(String::new, |y| format!("<pre><code class=\"language-yaml\">{}</code></pre>\n", html_escape(y)));
    let mut i = 0;
    let events: Vec<Event> = TextMergeStream::new(Parser::new_ext(body, md_options()))
        .map(|ev| match ev {
            Event::Start(Tag::Heading { level, id, classes, attrs }) => {
                let slug = slugs.get(i).cloned().unwrap_or_default();
                i += 1;
                let id = id.or_else(|| if slug.is_empty() { None } else { Some(slug.into()) });
                Event::Start(Tag::Heading { level, id, classes, attrs })
            }
            e => e,
        })
        .collect();
    pulldown_cmark::html::push_html(&mut out, preview_events(change(events), print).into_iter());
    out
}

/// Tags that run something or change the page they are pasted into.
const DROP_TAGS: [&str; 5] = ["script", "object", "embed", "base", "meta"];

/// HTML to paste elsewhere, with nothing in it that runs: no scripts, no `on…` attributes, no
/// `javascript:` addresses. An exported page has a policy against those, copied HTML has none.
/// Every `<` left in the result starts a whole tag read here, so a browser reads the same tags,
/// also where it takes the text as it is (in `<style>` or `<title>`).
fn clean_html(s: &str) -> String {
    let low = s.to_ascii_lowercase();
    let mut out = String::with_capacity(s.len());
    let mut i = 0;
    while let Some(k) = s[i..].find('<') {
        out.push_str(&s[i..i + k]);
        i += k;
        let rest = &s[i..];
        let skip = if rest.starts_with("<!--") {
            ["-->", "--!>"].iter().filter_map(|e| rest[2..].find(e).map(|n| 2 + n + e.len())).min()
        } else if rest[1..].starts_with(['!', '?']) || rest.strip_prefix("</").is_some_and(|r| !r.starts_with(|c: char| c.is_ascii_alphabetic())) {
            // A browser takes these for comments, up to the first `>`.
            rest.find('>').map(|n| n + 1)
        } else {
            read_tag(rest).map(|(len, text)| {
                out.push_str(&text);
                let script = low[i..].starts_with("<script") && text.is_empty();
                len + if script { script_end(&low[i + len..]).unwrap_or(0) } else { 0 }
            })
        };
        match skip {
            Some(n) => i += n,
            None => {
                out.push_str("&lt;");
                i += 1;
            }
        }
    }
    out.push_str(&s[i..]);
    out
}

/// Past the `</script>` that ends a script whose text starts `low` (in lower case).
fn script_end(low: &str) -> Option<usize> {
    low.match_indices("</script").map(|(n, e)| n + e.len()).find(|&n| low[n..].starts_with(|c: char| c == '>' || c == '/' || c.is_ascii_whitespace())).and_then(|n| low[n..].find('>').map(|k| n + k + 1))
}

/// The tag at the start of `s`: its length and what stays of it (nothing for `DROP_TAGS`). None
/// when it is no tag, or never ends.
fn read_tag(s: &str) -> Option<(usize, String)> {
    let b = s.as_bytes();
    let skip = |mut i: usize, f: &dyn Fn(u8) -> bool| {
        while i < b.len() && f(b[i]) {
            i += 1;
        }
        i
    };
    let plain = |n: &str| n.bytes().all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_' | b':' | b'.'));
    let close = b.get(1) == Some(&b'/');
    let at = 1 + close as usize;
    if !b.get(at)?.is_ascii_alphabetic() {
        return None;
    }
    let mut i = skip(at, &|c| !c.is_ascii_whitespace() && !matches!(c, b'/' | b'>'));
    let name = &s[at..i];
    let (mut kept, mut changed) = (String::new(), false);
    loop {
        i = skip(i, &|c| c.is_ascii_whitespace() || c == b'/');
        if *b.get(i)? == b'>' {
            break;
        }
        let st = i;
        // At least one byte: a stray `=` is part of the name.
        i = skip(i + 1, &|c| !c.is_ascii_whitespace() && !matches!(c, b'=' | b'>' | b'/'));
        let attr = &s[st..i];
        let eq = skip(i, &|c| c.is_ascii_whitespace());
        let mut value = None;
        if b.get(eq) == Some(&b'=') {
            let v = skip(eq + 1, &|c| c.is_ascii_whitespace());
            match *b.get(v)? {
                q @ (b'"' | b'\'') => {
                    let end = skip(v + 1, &|c| c != q);
                    b.get(end)?;
                    value = Some(&s[v + 1..end]);
                    i = end + 1;
                }
                _ => {
                    i = skip(v, &|c| !c.is_ascii_whitespace() && c != b'>');
                    value = Some(&s[v..i]);
                }
            }
        }
        if !plain(attr) || !attr_ok(&attr.to_ascii_lowercase(), value.unwrap_or("")) {
            changed = true;
            continue;
        }
        kept.push(' ');
        kept.push_str(attr);
        if let Some(v) = value {
            changed |= v.contains(['<', '>']);
            kept.push_str(&format!("=\"{}\"", v.replace('"', "&quot;").replace('<', "&lt;").replace('>', "&gt;")));
        }
    }
    let text = if !plain(name) || DROP_TAGS.iter().any(|d| name.eq_ignore_ascii_case(d)) {
        String::new()
    } else if close {
        format!("</{name}>")
    } else if changed {
        format!("<{name}{kept}{}>", if b[i - 1] == b'/' { " /" } else { "" })
    } else {
        s[..=i].to_string()
    };
    Some((i + 1, text))
}

/// Whether `clean_html` keeps an attribute (its name in lower case, its value as written).
fn attr_ok(name: &str, value: &str) -> bool {
    if name.starts_with("on") || name == "srcdoc" {
        return false;
    }
    // Text for people, not addresses: "JavaScript: the basics" is a fine title.
    if matches!(name, "alt" | "title" | "class" | "id" | "style" | "label" | "placeholder" | "summary") || name.starts_with("aria-") || name.starts_with("data-") {
        return true;
    }
    // Browsers skip control characters and line ends in an address.
    let url: String = crate::preview::decode_entities(value).chars().filter(|c| *c > ' ').collect::<String>().to_ascii_lowercase();
    // An entity still in front of the path is one written to hide the scheme (`&#106`, `&colon;`).
    let head = url.split(['/', '?']).next().unwrap_or("");
    let hidden = ["&#", "&colon;", "&tab;", "&newline;"].iter().any(|e| head.contains(e));
    // `values` of an SVG animation is a list.
    !hidden && !url.split(';').any(|u| u.starts_with("javascript:") || u.starts_with("vbscript:"))
}

/// Images above this size stay links in an export instead of going into the page.
const EMBED_MAX: u64 = 20 * 1024 * 1024;

/// Room for all the pictures of one export together: the page is built in memory.
const EMBED_TOTAL: u64 = 200 * 1024 * 1024;

/// What an export can still take in, and the pictures left out because they are too big for it.
struct Room {
    left: std::cell::Cell<u64>,
    skipped: std::cell::Cell<usize>,
}

impl Room {
    fn new(bytes: u64) -> Self {
        Room { left: bytes.into(), skipped: 0.into() }
    }

    /// Whether `n` more bytes fit; they are taken then.
    fn take(&self, n: u64) -> bool {
        if n > EMBED_MAX || n > self.left.get() {
            self.skipped.set(self.skipped.get() + 1);
            return false;
        }
        self.left.set(self.left.get() - n);
        true
    }
}

fn data_uri(mime: &str, bytes: &[u8]) -> String {
    use base64::Engine;
    format!("data:{mime};base64,{}", base64::engine::general_purpose::STANDARD.encode(bytes))
}

/// The local image `url` points at (found as the preview finds it) as a `data:` URL.
fn embed_image(dir: Option<&Path>, url: &str, room: &Room) -> Option<String> {
    let path = crate::preview::link_file(dir, url)?;
    let mime = match path.extension()?.to_string_lossy().to_ascii_lowercase().as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "svg" => "image/svg+xml",
        "bmp" => "image/bmp",
        "ico" => "image/x-icon",
        _ => return None,
    };
    let m = std::fs::metadata(&path).ok()?;
    if !m.is_file() || !room.take(m.len()) {
        return None;
    }
    Some(data_uri(mime, &std::fs::read(&path).ok()?))
}

/// Raw HTML with the `src` of its `<img>` tags replaced by what `embed` gives for it.
fn embed_img_tags(s: &str, embed: impl Fn(&str) -> Option<String>) -> String {
    let (low, b) = (s.to_ascii_lowercase(), s.as_bytes());
    let mut out = String::with_capacity(s.len());
    let (mut last, mut at) = (0, 0);
    while let Some(k) = low[at..].find("<img") {
        let mut i = at + k + 4;
        at = i;
        if !b.get(i).is_some_and(|c| c.is_ascii_whitespace() || *c == b'/') {
            continue;
        }
        // Where the value is written (quotes included), and the value.
        let mut src: Option<(std::ops::Range<usize>, &str)> = None;
        let skip = |mut i: usize, f: &dyn Fn(u8) -> bool| {
            while i < b.len() && f(b[i]) {
                i += 1;
            }
            i
        };
        loop {
            i = skip(i, &|c| c.is_ascii_whitespace() || c == b'/');
            if i >= b.len() || b[i] == b'>' {
                break;
            }
            let st = i;
            // At least one byte, so a stray `=` does not stop it here.
            i = skip(i + 1, &|c| !c.is_ascii_whitespace() && !matches!(c, b'=' | b'>' | b'/'));
            let name = st..i;
            let eq = skip(i, &|c| c.is_ascii_whitespace());
            if b.get(eq) != Some(&b'=') {
                continue;
            }
            let v = skip(eq + 1, &|c| c.is_ascii_whitespace());
            let (whole, value) = match b.get(v) {
                Some(&q @ (b'"' | b'\'')) => {
                    let end = skip(v + 1, &|c| c != q);
                    (v..(end + 1).min(b.len()), v + 1..end)
                }
                _ => {
                    let end = skip(v, &|c| !c.is_ascii_whitespace() && c != b'>');
                    (v..end, v..end)
                }
            };
            i = whole.end;
            if src.is_none() && low.get(name) == Some("src") {
                src = Some((whole, &s[value]));
            }
        }
        // A tag that never ends is no tag.
        if i >= b.len() {
            break;
        }
        at = i;
        if let Some((span, uri)) = src.and_then(|(span, v)| embed(&crate::preview::decode_entities(v)).map(|u| (span, u))) {
            out.push_str(&s[last..span.start]);
            out.push_str(&format!("\"{uri}\""));
            last = span.end;
        }
    }
    out.push_str(&s[last..]);
    out
}

/// A Mermaid diagram as a PNG on white, at twice its size, and the width to show it at. None when
/// it cannot be drawn.
fn mermaid_png(code: &str) -> Option<(String, u32)> {
    let draw = || crate::mermaid::render_image(code, false, [255, 255, 255], 2.0);
    let (img, size) = std::panic::catch_unwind(std::panic::AssertUnwindSafe(draw)).ok()?.ok()?;
    let raw: Vec<u8> = img.pixels().iter().flat_map(|c| c.to_srgba_unmultiplied()).collect();
    let pic = image::RgbaImage::from_raw(img.resolution()[0] as u32, img.resolution()[1] as u32, raw)?;
    let mut png = std::io::Cursor::new(Vec::new());
    pic.write_to(&mut png, image::ImageFormat::Png).ok()?;
    Some((data_uri("image/png", png.get_ref()), size.x.round() as u32))
}

/// Puts what an exported page would need from outside into it: local images, and Mermaid
/// diagrams as pictures (the source stays as code when `diagram` cannot draw it).
fn embed_events<'a>(evs: Vec<Event<'a>>, dir: Option<&Path>, diagram: impl Fn(&str) -> Option<(String, u32)>, room: &Room) -> Vec<Event<'a>> {
    use pulldown_cmark::CodeBlockKind;
    let mut out = Vec::with_capacity(evs.len());
    let mut it = evs.into_iter().peekable();
    while let Some(ev) = it.next() {
        match ev {
            Event::Html(s) => {
                // One event per line, and a tag may go over several.
                let mut s = s.to_string();
                while let Some(Event::Html(more)) = it.next_if(|e| matches!(e, Event::Html(_))) {
                    s.push_str(&more);
                }
                out.push(Event::Html(embed_img_tags(&s, |u| embed_image(dir, u, room)).into()));
            }
            Event::InlineHtml(s) => out.push(Event::InlineHtml(embed_img_tags(&s, |u| embed_image(dir, u, room)).into())),
            Event::Start(Tag::Image { link_type, dest_url, title, id }) => {
                let dest_url = embed_image(dir, &dest_url, room).map_or(dest_url, Into::into);
                out.push(Event::Start(Tag::Image { link_type, dest_url, title, id }));
            }
            Event::Start(Tag::CodeBlock(CodeBlockKind::Fenced(lang))) if lang.split_whitespace().next().is_some_and(|l| l.eq_ignore_ascii_case("mermaid")) => {
                let mut code = String::new();
                for e in it.by_ref() {
                    match e {
                        Event::Text(s) => code.push_str(&s),
                        Event::End(TagEnd::CodeBlock) => break,
                        _ => {}
                    }
                }
                match diagram(&code).filter(|(src, _)| room.take(src.len() as u64)) {
                    Some((src, w)) => out.push(Event::Html(format!("<p class=\"diagram\"><img src=\"{src}\" width=\"{w}\" alt=\"Mermaid\"></p>\n").into())),
                    None => out.extend([Event::Start(Tag::CodeBlock(CodeBlockKind::Fenced(lang))), Event::Text(code.into()), Event::End(TagEnd::CodeBlock)]),
                }
            }
            ev => out.push(ev),
        }
    }
    out
}

/// Raw HTML with its `<details>` open (a second `open` does no harm).
fn open_details(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let low = s.to_ascii_lowercase();
    let mut last = 0;
    for (i, tag) in low.match_indices("<details") {
        let end = i + tag.len();
        if low[end..].starts_with(|c: char| c == '>' || c.is_ascii_whitespace()) {
            out.push_str(&s[last..end]);
            out.push_str(" open");
            last = end;
        }
    }
    out.push_str(&s[last..]);
    out
}

/// The events with what the preview adds to Markdown written as HTML: callouts with their title
/// (`<details>` for the ones that fold) and `==highlighted==` text.
fn preview_events(evs: Vec<Event<'_>>, print: bool) -> Vec<Event<'_>> {
    use pulldown_cmark::BlockQuoteKind as K;
    let mut out = Vec::with_capacity(evs.len());
    // The end tags of the open quotes; None for a plain one.
    let mut ends: Vec<Option<&'static str>> = vec![];
    let mut in_code = false;
    let html = |s: String| Event::Html(s.into());
    let open = |kind: &str, fold: Option<bool>| match fold {
        None => format!("<blockquote class=\"markdown-alert markdown-alert-{kind}\">\n<p class=\"markdown-alert-title\">"),
        Some(o) => format!("<details class=\"markdown-alert markdown-alert-{kind}\"{}>\n<summary class=\"markdown-alert-title\">", if o { " open" } else { "" }),
    };
    let mut it = evs.into_iter().peekable();
    while let Some(ev) = it.next() {
        match ev {
            Event::Start(Tag::BlockQuote(Some(k))) => {
                let kind = match k {
                    K::Note => "note",
                    K::Tip => "tip",
                    K::Important => "important",
                    K::Warning => "warning",
                    K::Caution => "caution",
                };
                out.push(html(format!("{}{}</p>\n", open(kind, None), html_escape(&crate::preview::callout_title(kind)))));
                ends.push(Some("</blockquote>\n"));
            }
            Event::Start(Tag::BlockQuote(None)) => {
                if !matches!(it.peek(), Some(Event::Start(Tag::Paragraph))) {
                    out.push(Event::Start(Tag::BlockQuote(None)));
                    ends.push(None);
                    continue;
                }
                let para = it.next();
                let head = match it.peek() {
                    Some(Event::Text(s)) => crate::preview::callout_head(s).map(|(kind, fold, at)| (kind, fold, s[at..].to_string())),
                    _ => None,
                };
                let Some((kind, fold, title)) = head else {
                    out.push(Event::Start(Tag::BlockQuote(None)));
                    out.extend(para);
                    ends.push(None);
                    continue;
                };
                it.next();
                out.push(html(open(&kind, fold.map(|o| o || print))));
                let bare = title.trim().is_empty() && matches!(it.peek(), Some(Event::SoftBreak | Event::HardBreak | Event::End(TagEnd::Paragraph)) | None);
                out.push(Event::Text(if bare { crate::preview::callout_title(&kind) } else { title }.into()));
                // The rest of the first line is the title, the lines after it the first paragraph.
                let mut more = false;
                for e in it.by_ref() {
                    match e {
                        Event::End(TagEnd::Paragraph) => break,
                        Event::SoftBreak | Event::HardBreak => {
                            more = true;
                            break;
                        }
                        e => out.push(e),
                    }
                }
                out.push(html(if fold.is_some() { "</summary>\n" } else { "</p>\n" }.to_string()));
                if more {
                    out.push(Event::Start(Tag::Paragraph));
                }
                ends.push(Some(if fold.is_some() { "</details>\n" } else { "</blockquote>\n" }));
            }
            Event::End(TagEnd::BlockQuote(k)) => match ends.pop().flatten() {
                Some(end) => out.push(html(end.to_string())),
                None => out.push(Event::End(TagEnd::BlockQuote(k))),
            },
            Event::Html(s) if print => out.push(Event::Html(open_details(&s).into())),
            Event::InlineHtml(s) if print => out.push(Event::InlineHtml(open_details(&s).into())),
            Event::Text(s) if !in_code => match crate::preview::mark_split(&s) {
                Some(parts) => {
                    for (mark, part) in parts {
                        let text = Event::Text(part.to_string().into());
                        if mark {
                            out.extend([Event::InlineHtml("<mark>".into()), text, Event::InlineHtml("</mark>".into())]);
                        } else {
                            out.push(text);
                        }
                    }
                }
                None => out.push(Event::Text(s)),
            },
            ev => {
                match &ev {
                    // An image's text becomes its `alt`: no tags in it.
                    Event::Start(Tag::CodeBlock(_) | Tag::Image { .. } | Tag::Link { .. }) => in_code = true,
                    Event::End(TagEnd::CodeBlock | TagEnd::Image | TagEnd::Link) => in_code = false,
                    _ => {}
                }
                out.push(ev);
            }
        }
    }
    out
}

/// A complete, self-contained HTML page (light and dark styles) for `text`.
#[cfg(test)]
pub fn html_document(text: &str, title: &str) -> String {
    html_page(text, title, false)
}

/// `html_document`, or with `print` a print-friendly page: black on white whatever the system
/// theme, serif body, page margins, link targets written after external links, code wrapped
/// instead of cut off, and no page break inside code blocks or tables or right after a heading.
#[cfg(test)]
pub fn html_page(text: &str, title: &str, print: bool) -> String {
    page_of(&html_body_with(text, print, |evs| evs), title, print)
}

/// `html_page` that needs no other file: the images next to the document (in `dir`) and the
/// diagrams are in it, and how many were left out for their size. Reads files: for a worker thread.
fn html_page_embedded(text: &str, title: &str, print: bool, dir: Option<&Path>) -> (String, usize) {
    let room = Room::new(EMBED_TOTAL);
    let page = page_of(&html_body_with(text, print, |evs| embed_events(evs, dir, mermaid_png, &room)), title, print);
    (page, room.skipped.get())
}

/// Scripts in the document's raw HTML do nothing in the preview; the policy keeps them (and
/// `onerror=`, `javascript:` links) from running in a browser too.
fn page_of(body: &str, title: &str, print: bool) -> String {
    format!(
        "<!DOCTYPE html>\n<html lang=\"vi\">\n<head>\n<meta charset=\"utf-8\">\n<meta http-equiv=\"Content-Security-Policy\" content=\"script-src 'none'\">\n<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n<title>{}</title>\n<style>\n{}\n</style>\n</head>\n<body>\n<article class=\"markdown-body\">\n{}</article>\n</body>\n</html>\n",
        html_escape(title),
        if print { PRINT_CSS } else { HTML_CSS },
        body
    )
}

const PRINT_CSS: &str = "@page{margin:18mm 16mm}
body{margin:0;background:#fff;color:#000;font:11pt/1.55 Georgia,'Times New Roman',serif}
.markdown-body{max-width:none;margin:0;padding:0}
h1,h2,h3,h4,h5,h6{font-family:'Segoe UI',Roboto,Helvetica,Arial,sans-serif;line-height:1.25;margin:1.4em 0 .5em;break-after:avoid;page-break-after:avoid}
h1,h2{border-bottom:1px solid #999;padding-bottom:.2em}
a{color:#000;text-decoration:underline}
a[href^='http']::after{content:' (' attr(href) ')';font-size:85%;color:#444;word-break:break-all}
code,pre{font-family:Consolas,'Courier New',monospace;font-size:9.5pt}
code{background:#f2f2f2;padding:0 .2em}
pre{border:1px solid #bbb;padding:8pt;white-space:pre-wrap;overflow-wrap:anywhere;break-inside:avoid;page-break-inside:avoid}
pre code{background:none;padding:0}
blockquote{margin:0;padding:0 1em;border-left:3px solid #999;color:#333}
table{border-collapse:collapse;margin:1em 0;break-inside:avoid;page-break-inside:avoid}
thead{display:table-header-group}th,td{border:1px solid #999;padding:4pt 8pt}
img{max-width:100%;height:auto;break-inside:avoid}.diagram{text-align:center}hr{border:0;border-top:1px solid #999}
.markdown-alert{border-left:3px solid #0969da;padding:.5em 1em;margin:1em 0;color:inherit}
.markdown-alert>:last-child{margin-bottom:0}.markdown-alert-title{font-weight:600;margin:0 0 .4em}details>summary{cursor:pointer}
.markdown-alert-tip,.markdown-alert-hint,.markdown-alert-success,.markdown-alert-check,.markdown-alert-done{border-color:#1a7f37}
.markdown-alert-important,.markdown-alert-example{border-color:#8250df}
.markdown-alert-warning,.markdown-alert-attention,.markdown-alert-question,.markdown-alert-help,.markdown-alert-faq{border-color:#9a6700}
.markdown-alert-caution,.markdown-alert-danger,.markdown-alert-error,.markdown-alert-bug,.markdown-alert-failure,.markdown-alert-fail,.markdown-alert-missing{border-color:#d1242f}
.markdown-alert-quote,.markdown-alert-cite{border-color:#818b98}
.footnote-definition{font-size:85%;margin:.5em 0}.footnote-definition p{display:inline}.footnote-definition-label{margin-right:.4em}
li:has(>input[type=checkbox]),li:has(>p>input[type=checkbox]){list-style:none}
p,li{orphans:3;widows:3}";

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
img{max-width:100%;height:auto}.diagram{text-align:center}.diagram img{background:#fff;border-radius:6px}hr{border:0;border-top:1px solid #d1d9e0;margin:24px 0}
.markdown-alert{border-left:.25em solid #0969da;padding:.5em 1em;margin:1em 0;color:inherit}
.markdown-alert>:last-child{margin-bottom:0}.markdown-alert-title{font-weight:600;margin:0 0 .4em}details>summary{cursor:pointer}
.markdown-alert-tip,.markdown-alert-hint,.markdown-alert-success,.markdown-alert-check,.markdown-alert-done{border-color:#1a7f37}
.markdown-alert-important,.markdown-alert-example{border-color:#8250df}
.markdown-alert-warning,.markdown-alert-attention,.markdown-alert-question,.markdown-alert-help,.markdown-alert-faq{border-color:#9a6700}
.markdown-alert-caution,.markdown-alert-danger,.markdown-alert-error,.markdown-alert-bug,.markdown-alert-failure,.markdown-alert-fail,.markdown-alert-missing{border-color:#d1242f}
.markdown-alert-quote,.markdown-alert-cite{border-color:#818b98}
.footnote-definition{font-size:85%;margin:.5em 0}.footnote-definition p{display:inline}.footnote-definition-label{margin-right:.4em}
li:has(>input[type=checkbox]),li:has(>p>input[type=checkbox]){list-style:none}
@media (prefers-color-scheme:dark){body{background:#0d1117;color:#e6edf3}a{color:#4493f8}
h1,h2,hr,th,td,blockquote:not(.markdown-alert){border-color:#3d444d}code{background:#2a313c}pre,tr:nth-child(2n){background:#151b23}blockquote:not(.markdown-alert){color:#9198a1}}";

/// The title of an export: the first heading, else the file name, else "Tài liệu".
fn doc_title(text: &str, path: Option<&Path>) -> String {
    headings(text)
        .first()
        .map(|h| h.title.clone())
        .or_else(|| path.and_then(|p| p.file_stem()).map(|s| s.to_string_lossy().into_owned()))
        .unwrap_or_else(|| t("Tài liệu").to_string())
}

/// Versions for `syntax::Cache::get_versioned` from an edit counter `K`. A TextEdit's layouter
/// sees the text as it was at the counter on its first call of a frame (`at`), and a newer text
/// on each call after it (one per edit made inside the TextEdit, before the counter moves): those
/// get a version never given before (`fresh`). Once the counter has moved, `settle` ties the
/// last fresh version to it, so the next frame does not highlight the same text again.
pub(crate) struct HlVersions<K> {
    last: u64,
    of: Option<K>,
    fresh: bool,
}

impl<K> Default for HlVersions<K> {
    fn default() -> Self {
        HlVersions { last: 0, of: None, fresh: false }
    }
}

impl<K: PartialEq + Copy> HlVersions<K> {
    /// The version of the text as it is at `key`.
    pub(crate) fn at(&mut self, key: K) -> u64 {
        self.fresh = false;
        if self.of != Some(key) {
            self.last += 1;
            self.of = Some(key);
        }
        self.last
    }

    /// A version no text had before.
    pub(crate) fn fresh(&mut self) -> u64 {
        self.last += 1;
        self.of = None;
        self.fresh = true;
        self.last
    }

    /// The text laid out last (with a fresh version) is the text as it is at `key` now.
    pub(crate) fn settle(&mut self, key: K) {
        if self.fresh {
            self.of = Some(key);
            self.fresh = false;
        }
    }
}

pub(crate) fn hash_of(s: &str) -> u64 {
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

/// Pairs of scroll offsets (editor, preview) that show the same place: the top, every heading of
/// `heads` (its y in each pane) that both panes can scroll to the top, and the end. Both sides
/// always go up, so `sync_map` works in either direction.
fn sync_points(heads: &[(f32, f32)], max: (f32, f32)) -> Vec<(f32, f32)> {
    let mut out = vec![(0.0, 0.0)];
    for &(a, b) in heads {
        let last = out[out.len() - 1];
        if a > last.0 + 1.0 && b > last.1 + 1.0 && a < max.0 - 1.0 && b < max.1 - 1.0 {
            out.push((a, b));
        }
    }
    out.push(max);
    out
}

/// `y` carried from one pane to the other along `pts` (from, to), straight between points.
fn sync_map(y: f32, pts: &[(f32, f32)]) -> f32 {
    for w in pts.windows(2) {
        let ((a0, b0), (a1, b1)) = (w[0], w[1]);
        if y <= a1 {
            let k = if a1 > a0 { ((y - a0) / (a1 - a0)).clamp(0.0, 1.0) } else { 0.0 };
            return b0 + (b1 - b0) * k;
        }
    }
    pts.last().map_or(0.0, |p| p.1)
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

// ------------------------------------------------------------------ find and replace

/// Char ranges of every non-overlapping match of `query`, left to right. Without `case` letters
/// compare by their lowercase (one char for one, so the ranges stay char ranges of `text`).
pub fn find_all(text: &str, query: &str, case: bool) -> Vec<(usize, usize)> {
    if query.is_empty() {
        return vec![];
    }
    let fold = |c: char| if case { c } else { c.to_lowercase().next().unwrap_or(c) };
    let hay: Vec<char> = text.chars().map(fold).collect();
    let needle: Vec<char> = query.chars().map(fold).collect();
    let n = needle.len();
    let mut out = vec![];
    let mut i = 0;
    while i + n <= hay.len() {
        if hay[i..i + n] == needle[..] {
            out.push((i, i + n));
            i += n;
        } else {
            i += 1;
        }
    }
    out
}

/// Byte ranges for char ranges of `text` (sorted ranges, one pass).
fn char_ranges_to_bytes(text: &str, r: &[(usize, usize)]) -> Vec<(usize, usize)> {
    if r.is_empty() {
        return vec![];
    }
    let idx: Vec<usize> = text.char_indices().map(|(b, _)| b).chain(std::iter::once(text.len())).collect();
    let at = |c: usize| idx[c.min(idx.len() - 1)];
    r.iter().map(|&(a, b)| (at(a), at(b))).collect()
}

/// The match to go to from the selection `sel`: forward, the first one starting after the
/// selected match (or at/after the cursor), wrapping to the first; backward, the last one
/// starting before the selection, wrapping to the last.
pub fn next_match(m: &[(usize, usize)], sel: (usize, usize), forward: bool) -> Option<usize> {
    if m.is_empty() {
        return None;
    }
    if forward {
        let from = if m.contains(&sel) { sel.0 + 1 } else { sel.0 };
        Some(m.iter().position(|r| r.0 >= from).unwrap_or(0))
    } else {
        Some(m.iter().rposition(|r| r.0 < sel.0).unwrap_or(m.len() - 1))
    }
}

/// Replaces the selected match and selects the next one; with no match selected, only selects
/// the next match. None when there is no match at all.
pub fn replace_one(text: &str, sel: (usize, usize), query: &str, repl: &str, case: bool) -> Option<Edited> {
    let m = find_all(text, query, case);
    if m.contains(&sel) {
        let (a, b) = (char_to_byte(text, sel.0), char_to_byte(text, sel.1));
        let out = format!("{}{repl}{}", &text[..a], &text[b..]);
        let after = sel.0 + repl.chars().count();
        let m2 = find_all(&out, query, case);
        let s = m2.iter().find(|r| r.0 >= after).or(m2.first()).copied().unwrap_or((after, after));
        return Some(Edited { text: out, sel: s });
    }
    let i = next_match(&m, sel, true)?;
    Some(Edited { text: text.to_string(), sel: m[i] })
}

/// Replaces every match; returns the new text and the number of replacements.
pub fn replace_all(text: &str, query: &str, repl: &str, case: bool) -> (String, usize) {
    let m = find_all(text, query, case);
    if m.is_empty() {
        return (text.to_string(), 0);
    }
    let mut out = String::with_capacity(text.len());
    let mut last = 0;
    for (a, b) in char_ranges_to_bytes(text, &m) {
        out.push_str(&text[last..a]);
        out.push_str(repl);
        last = b;
    }
    out.push_str(&text[last..]);
    (out, m.len())
}

/// Gives the byte ranges `ranges` (sorted, non-overlapping) of the laid-out text a background:
/// `cur_bg` for the one at index `current`, `bg` for the rest. Sections are split as needed.
fn mark_ranges(job: &mut egui::text::LayoutJob, ranges: &[(usize, usize)], current: Option<usize>, bg: Color32, cur_bg: Color32) {
    if ranges.is_empty() {
        return;
    }
    let mut out = Vec::with_capacity(job.sections.len() + ranges.len() * 2);
    let mut ri = 0;
    for s in job.sections.drain(..) {
        let (start, end) = (s.byte_range.start.0, s.byte_range.end.0);
        let mut a = start;
        if a >= end {
            out.push(s);
            continue;
        }
        while a < end {
            while ri < ranges.len() && ranges[ri].1 <= a {
                ri += 1;
            }
            let (to, fill) = match ranges.get(ri) {
                Some(&(ra, rb)) if ra <= a => (rb.min(end), Some(if current == Some(ri) { cur_bg } else { bg })),
                Some(&(ra, _)) => (ra.min(end), None),
                None => (end, None),
            };
            let mut format = s.format.clone();
            if let Some(c) = fill {
                format.background = c;
            }
            out.push(egui::text::LayoutSection { leading_space: if a == start { s.leading_space } else { 0.0 }, byte_range: egui::text::ByteIndex(a)..egui::text::ByteIndex(to), format, ..s.clone() });
            a = to;
        }
    }
    job.sections = out;
}

// ------------------------------------------------------------------ table formatting

#[derive(Clone, Copy, Debug, PartialEq)]
enum ColAlign {
    None,
    Left,
    Center,
    Right,
}

/// The cells of a table row: outer pipes dropped, cells trimmed, escaped pipes (`\|`) kept.
fn split_row(line: &str) -> Vec<String> {
    let s = line.trim();
    let s = s.strip_prefix('|').unwrap_or(s);
    let s = if s.ends_with('|') && !s.ends_with("\\|") { &s[..s.len() - 1] } else { s };
    let mut cells = vec![];
    let mut cur = String::new();
    let mut esc = false;
    for c in s.chars() {
        if esc {
            cur.push(c);
            esc = false;
        } else if c == '\\' {
            cur.push(c);
            esc = true;
        } else if c == '|' {
            cells.push(cur.trim().to_string());
            cur.clear();
        } else {
            cur.push(c);
        }
    }
    cells.push(cur.trim().to_string());
    cells
}

fn delim_align(cell: &str) -> Option<ColAlign> {
    let c = cell.trim();
    let mid = c.trim_start_matches(':').trim_end_matches(':');
    if mid.is_empty() || !mid.chars().all(|x| x == '-') || c.len() - mid.len() > 2 {
        return None;
    }
    Some(match (c.starts_with(':'), c.ends_with(':')) {
        (true, true) => ColAlign::Center,
        (true, false) => ColAlign::Left,
        (false, true) => ColAlign::Right,
        _ => ColAlign::None,
    })
}

fn is_table_line(l: &str) -> bool {
    l.trim_start().starts_with('|')
}

/// Lines up the pipe table under char `at`: every column padded to its widest cell, the
/// delimiter row redrawn with its alignment (`:--`, `:-:`, `--:`), missing cells added. The
/// cursor goes to the start of the first cell of the same row. None when the cursor is not in a
/// table that has a delimiter row as its second line.
pub fn format_table(text: &str, at: usize) -> Option<Edited> {
    let b = char_to_byte(text, at);
    let lines: Vec<&str> = text.split('\n').collect();
    let cur = text[..b].matches('\n').count();
    if !is_table_line(lines.get(cur)?) {
        return None;
    }
    let mut first = cur;
    while first > 0 && is_table_line(lines[first - 1]) {
        first -= 1;
    }
    let mut last = cur;
    while last + 1 < lines.len() && is_table_line(lines[last + 1]) {
        last += 1;
    }
    if last - first < 1 {
        return None;
    }
    let rows: Vec<Vec<String>> = lines[first..=last].iter().map(|l| split_row(l)).collect();
    let aligns: Vec<ColAlign> = rows[1].iter().map(|c| delim_align(c)).collect::<Option<_>>()?;
    let ncols = rows.iter().map(Vec::len).max().unwrap_or(0).max(aligns.len());
    let width = |s: &str| s.chars().count();
    let mut w = vec![3usize; ncols];
    for (i, r) in rows.iter().enumerate() {
        if i == 1 {
            continue;
        }
        for (c, cell) in r.iter().enumerate() {
            w[c] = w[c].max(width(cell));
        }
    }
    let indent = &lines[first][..lines[first].len() - lines[first].trim_start().len()];
    let align_of = |c: usize| aligns.get(c).copied().unwrap_or(ColAlign::None);
    let mut out_rows = Vec::with_capacity(rows.len());
    for (i, r) in rows.iter().enumerate() {
        let cells: Vec<String> = (0..ncols)
            .map(|c| {
                if i == 1 {
                    let n = w[c];
                    return match align_of(c) {
                        ColAlign::None => "-".repeat(n),
                        ColAlign::Left => format!(":{}", "-".repeat(n - 1)),
                        ColAlign::Right => format!("{}:", "-".repeat(n - 1)),
                        ColAlign::Center => format!(":{}:", "-".repeat(n - 2)),
                    };
                }
                let s = r.get(c).map(String::as_str).unwrap_or("");
                let pad = w[c] - width(s);
                match align_of(c) {
                    ColAlign::Right => format!("{}{s}", " ".repeat(pad)),
                    ColAlign::Center => format!("{}{s}{}", " ".repeat(pad / 2), " ".repeat(pad - pad / 2)),
                    _ => format!("{s}{}", " ".repeat(pad)),
                }
            })
            .collect();
        out_rows.push(format!("{indent}| {} |", cells.join(" | ")));
    }
    let before: String = lines[..first].iter().map(|l| format!("{l}\n")).collect();
    let after: String = lines[last + 1..].iter().map(|l| format!("\n{l}")).collect();
    let block = out_rows.join("\n");
    let row_at = before.len() + out_rows[..cur - first].iter().map(|r| r.len() + 1).sum::<usize>() + indent.len() + 2;
    let out = format!("{before}{block}{after}");
    Some(edited(out, row_at, row_at))
}

// ------------------------------------------------------------------ typing helpers

/// Whether byte `at` (a line start) is inside a fenced code block: an odd number of fence lines
/// (``` or ~~~) comes before it.
fn in_fence(text: &str, at: usize) -> bool {
    text[..at].split('\n').filter(|l| is_fence_line(l)).count() % 2 == 1
}

/// Width of a bullet (`- `) or number (`12. `) marker at the start of `s`.
fn marker_width(s: &str) -> Option<usize> {
    if s.starts_with("- ") || s.starts_with("* ") || s.starts_with("+ ") {
        return Some(2);
    }
    let d = s.bytes().take_while(u8::is_ascii_digit).count();
    (d > 0 && d <= 9 && (s[d..].starts_with(". ") || s[d..].starts_with(") "))).then_some(d + 2)
}

/// What Enter continues on a line: (length of the line's prefix, prefix of the next line, what
/// is left of the line when the item is empty). Prefixes are quotes (`> `), list markers
/// (`- `, `3. ` → `4. `) and task boxes (`- [x] ` → `- [ ] `). None for other lines.
fn continuation(line: &str) -> Option<(usize, String, String)> {
    let mut i = line.len() - line.trim_start_matches([' ', '\t']).len();
    let mut quoted = false;
    while line[i..].starts_with('>') {
        quoted = true;
        i += 1;
        if line[i..].starts_with(' ') {
            i += 1;
        }
    }
    let quote_end = i;
    i += line[i..].len() - line[i..].trim_start_matches([' ', '\t']).len();
    let rest = &line[i..];
    let Some(w) = marker_width(rest) else {
        return quoted.then(|| (quote_end, line[..quote_end].to_string(), String::new()));
    };
    let lead = &line[..i];
    let next_marker = match rest.as_bytes()[0] {
        b'-' | b'*' | b'+' => rest[..2].to_string(),
        _ => {
            let n: u64 = rest[..w - 2].parse().ok()?;
            format!("{}{} ", n + 1, &rest[w - 2..w - 1])
        }
    };
    let after = &rest[w..];
    let task = ["[ ] ", "[x] ", "[X] "].iter().any(|m| after.starts_with(m)) || ["[ ]", "[x]", "[X]"].contains(&after);
    let plen = i + w + if task { 4.min(after.len()) } else { 0 };
    let next = format!("{lead}{next_marker}{}", if task { "[ ] " } else { "" });
    Some((plen, next, if quoted { line[..quote_end].to_string() } else { String::new() }))
}

/// Enter in a list, task list or quote: a new item (numbers counted up, task unchecked) with
/// the rest of the line moved into it; on an empty item the marker is removed instead (ending
/// the list). None where a plain new line is right: a selection, the cursor inside the marker,
/// a fenced code block, a line that is not a list or quote.
pub fn enter_list(text: &str, sel: (usize, usize)) -> Option<Edited> {
    if sel.0 != sel.1 {
        return None;
    }
    let b = char_to_byte(text, sel.0);
    let ls = text[..b].rfind('\n').map_or(0, |i| i + 1);
    let le = text[b..].find('\n').map_or(text.len(), |i| b + i);
    let line = &text[ls..le];
    let (plen, next, keep) = continuation(line)?;
    if b - ls < plen || in_fence(text, ls) {
        return None;
    }
    if line[plen..].trim().is_empty() {
        let out = format!("{}{keep}{}", &text[..ls], &text[le..]);
        let at = ls + keep.len();
        return Some(edited(out, at, at));
    }
    let out = format!("{}\n{next}{}{}", &text[..b], &text[b..le], count_up(&text[le..], line, &next));
    let at = b + 1 + next.len();
    Some(edited(out, at, at))
}

/// The lines after a new item (`after` is empty or starts with a line break) with the numbers of
/// the items that follow counted up by one. `line`: the item above, `next`: the new item's prefix.
/// Only the same list at the same level, up to the first gap: "1. 1. 1." stays as it is. Where a
/// number gets a digit longer, what is nested under it moves along, or it would leave the item.
fn count_up(after: &str, line: &str, next: &str) -> String {
    let digits = |s: &str| s.bytes().take_while(u8::is_ascii_digit).count();
    let lead = &next[..next.len() - next.trim_start_matches([' ', '\t', '>']).len()];
    let num = &next[lead.len()..];
    let Ok(mut n) = num[..digits(num)].parse::<u64>() else { return after.to_string() };
    let mark = &num[digits(num)..digits(num) + 2];
    let mut wider = digits(num) > line.get(lead.len()..).map_or(0, digits);
    let mut out = String::with_capacity(after.len() + 8);
    let (mut rest, mut blank) = (after, false);
    while let Some(l) = rest.strip_prefix('\n') {
        let row = l.split('\n').next().unwrap_or("");
        let new = if row.trim_matches([' ', '\t', '>']).is_empty() {
            blank = true;
            row.to_string()
        } else {
            let Some(body) = row.strip_prefix(lead) else { break };
            let after_blank = std::mem::take(&mut blank);
            let d = digits(body);
            if d > 0 && body[d..].starts_with(mark) {
                if body[..d].parse() != Ok(n) || n >= 999_999_999 {
                    break;
                }
                n += 1;
                let s = n.to_string();
                wider = s.len() > d;
                format!("{lead}{s}{}", &body[d..])
            } else if body.starts_with([' ', '\t']) {
                if wider { format!("{lead} {body}") } else { row.to_string() }
            } else if !after_blank && body.starts_with(char::is_alphabetic) {
                // The item's text going on without an indent.
                row.to_string()
            } else {
                break;
            }
        };
        out.push('\n');
        out.push_str(&new);
        rest = &l[row.len()..];
    }
    out.push_str(rest);
    out
}

/// Tab / Shift+Tab: indents or outdents the selected lines, a list item by its marker's width
/// (so it nests under the item above), other lines by 4 spaces. Tab on one line that is not a
/// list item gives None (a tab character is typed instead); Shift+Tab always gives an edit.
pub fn indent_lines(text: &str, sel: (usize, usize), outdent: bool) -> Option<Edited> {
    let (a, b) = (char_to_byte(text, sel.0.min(sel.1)), char_to_byte(text, sel.0.max(sel.1)));
    let (start, end) = line_span(text, a, b);
    let block = &text[start..end];
    let multi = block.contains('\n');
    let unit = |l: &str| {
        let s = l.trim_start_matches([' ', '\t']);
        let s = s.strip_prefix("> ").unwrap_or(s);
        marker_width(s).unwrap_or(4)
    };
    if !outdent && !multi && marker_width(block.trim_start_matches([' ', '\t'])).is_none() {
        return None;
    }
    let mut first_delta: isize = 0;
    let new: Vec<String> = block
        .split('\n')
        .enumerate()
        .map(|(k, l)| {
            let out = if outdent {
                if let Some(r) = l.strip_prefix('\t') {
                    r.to_string()
                } else {
                    let sp = l.len() - l.trim_start_matches(' ').len();
                    l[sp.min(unit(l))..].to_string()
                }
            } else if multi && l.trim().is_empty() {
                l.to_string()
            } else {
                format!("{}{l}", " ".repeat(unit(l)))
            };
            if k == 0 {
                first_delta = out.len() as isize - l.len() as isize;
            }
            out
        })
        .collect();
    let joined = new.join("\n");
    let out = format!("{}{joined}{}", &text[..start], &text[end..]);
    if multi {
        return Some(edited(out, start, start + joined.len()));
    }
    let shift = |x: usize| ((x as isize + first_delta).max(start as isize)) as usize;
    Some(edited(out, shift(a), shift(b)))
}

/// Pasting a URL over selected text (within one line) makes it a link: `[text](url)`.
pub fn paste_link(text: &str, sel: (usize, usize), pasted: &str) -> Option<Edited> {
    let url = pasted.trim();
    let web = url.starts_with("https://") || url.starts_with("http://");
    if sel.0 == sel.1 || !web || url.contains(char::is_whitespace) {
        return None;
    }
    let (a, b) = (char_to_byte(text, sel.0.min(sel.1)), char_to_byte(text, sel.0.max(sel.1)));
    let label = &text[a..b];
    if label.contains('\n') || label.contains("://") || label.trim().is_empty() {
        return None;
    }
    let out = format!("{}[{label}]({url}){}", &text[..a], &text[b..]);
    let at = a + label.len() + url.len() + 4;
    Some(edited(out, at, at))
}

/// Makes the selected lines headings of `level` (1 to 6; 0 = plain text). Lines that are all
/// headings of that level already go back to plain text.
pub fn set_heading(text: &str, sel: (usize, usize), level: u8) -> Edited {
    let (a, b) = (char_to_byte(text, sel.0.min(sel.1)), char_to_byte(text, sel.0.max(sel.1)));
    let (start, end) = line_span(text, a, b);
    let block = &text[start..end];
    let level_of = |l: &str| if has_prefix(l, LineKind::Heading) { l.trim_start().len() - l.trim_start().trim_start_matches('#').len() } else { 0 };
    let non_blank = || block.split('\n').filter(|l| !l.trim().is_empty());
    let level = if level > 0 && non_blank().count() > 0 && non_blank().all(|l| level_of(l) == level as usize) { 0 } else { level.min(6) };
    let new: Vec<String> = block
        .split('\n')
        .map(|l| {
            if l.trim().is_empty() && block.contains('\n') {
                return l.to_string();
            }
            let plain = if level_of(l) > 0 { strip_prefix_kind(l, LineKind::Heading) } else { l.to_string() };
            let plain = plain.trim_start();
            if level == 0 { plain.to_string() } else { format!("{} {plain}", "#".repeat(level as usize)) }
        })
        .collect();
    let joined = new.join("\n");
    let out = format!("{}{joined}{}", &text[..start], &text[end..]);
    if block.contains('\n') {
        return edited(out, start, start + joined.len());
    }
    let at = start + joined.len();
    edited(out, at, at)
}

/// Checks or unchecks task `n` (numbered as `preview::task_markers` numbers them). None when
/// there is no such task.
pub fn toggle_task(text: &str, n: usize) -> Option<String> {
    let (r, done) = crate::preview::task_markers(text).into_iter().nth(n)?;
    let open = r.start + text.get(r.clone())?.find('[')?;
    let c = text.get(open + 1..open + 2)?;
    if !matches!(c, " " | "x" | "X") {
        return None;
    }
    Some(format!("{}{}{}", &text[..open + 1], if done { " " } else { "x" }, &text[open + 2..]))
}

const IMAGE_EXTS: &[&str] = &["png", "jpg", "jpeg", "gif", "webp", "svg", "bmp", "ico"];

fn is_image_path(p: &Path) -> bool {
    p.extension().is_some_and(|e| IMAGE_EXTS.iter().any(|x| e.eq_ignore_ascii_case(x)))
}

fn is_markdown_path(p: &Path) -> bool {
    p.extension().is_some_and(|e| ["md", "markdown", "mdx", "txt"].iter().any(|x| e.eq_ignore_ascii_case(x)))
}

/// `![name](path)` for a dropped image: relative to the document's folder when it is inside
/// it, else absolute; `/` separators, and `<…>` around paths with spaces or brackets.
pub fn image_markdown(img: &Path, doc_dir: Option<&Path>) -> String {
    let alt = img.file_stem().map(|s| s.to_string_lossy().replace(['[', ']'], "")).unwrap_or_default();
    let rel = doc_dir.and_then(|d| img.strip_prefix(d).ok()).unwrap_or(img);
    // `#` would start an anchor and `%41` stand for another letter.
    let path = rel.to_string_lossy().replace('\\', "/").replace('%', "%25").replace('#', "%23");
    let path = if path.contains([' ', '(', ')', '<', '>']) { format!("<{}>", path.replace(['<', '>'], "")) } else { path };
    format!("![{alt}]({path})")
}

/// Inserts `s` at the selection (replacing it), the cursor after it.
fn insert_text(text: &str, sel: (usize, usize), s: &str) -> Edited {
    let (a, b) = (char_to_byte(text, sel.0.min(sel.1)), char_to_byte(text, sel.0.max(sel.1)));
    let out = format!("{}{s}{}", &text[..a], &text[b..]);
    edited(out, a + s.len(), a + s.len())
}

/// Tab-separated rows (cells copied from Excel, Google Sheets, a web table…) as an aligned pipe
/// table, the first row as its header. None unless it is clearly such a grid: two rows or more,
/// every row with the same number of tabs (one at least). `|` in cells is escaped, line breaks
/// in quoted cells are not taken apart (those pastes are left alone).
pub fn tsv_table(pasted: &str) -> Option<String> {
    let rows: Vec<Vec<String>> = pasted
        .trim_end_matches(['\r', '\n'])
        .split('\n')
        .map(|l| l.strip_suffix('\r').unwrap_or(l).split('\t').map(|c| c.trim().replace('|', "\\|")).collect())
        .collect();
    let cols = rows.first()?.len();
    // Every line starting with a tab is tab-indented code, not cells.
    let indented = rows.iter().all(|r| r[0].is_empty());
    if rows.len() < 2 || cols < 2 || indented || rows.iter().any(|r| r.len() != cols) || rows.iter().all(|r| r.iter().all(String::is_empty)) {
        return None;
    }
    let width = |s: &str| s.chars().count();
    let w: Vec<usize> = (0..cols).map(|c| rows.iter().map(|r| width(&r[c])).max().unwrap_or(0).max(3)).collect();
    let line = |cells: Vec<String>| format!("| {} |", cells.join(" | "));
    let pad = |r: &[String]| line(r.iter().zip(&w).map(|(s, &n)| format!("{s}{}", " ".repeat(n - width(s)))).collect());
    let mut out = vec![pad(&rows[0]), line(w.iter().map(|&n| "-".repeat(n)).collect())];
    out.extend(rows[1..].iter().map(|r| pad(r)));
    Some(out.join("\n"))
}

/// Pasting a grid of tab-separated cells (outside a code block) puts it in as a Markdown table on
/// its own lines, the cursor after it.
pub fn paste_table(text: &str, sel: (usize, usize), pasted: &str) -> Option<Edited> {
    let table = tsv_table(pasted)?;
    let a = char_to_byte(text, sel.0.min(sel.1));
    let ls = text[..a].rfind('\n').map_or(0, |i| i + 1);
    if in_fence(text, ls) {
        return None;
    }
    let e = insert_block(text, sel, &table, "");
    let end = e.sel.0 + table.chars().count();
    Some(Edited { sel: (end, end), ..e })
}

/// Alt+Up / Alt+Down: the selected lines change places with the line above (below), the
/// selection moving with them. None at the top (bottom) of the text.
pub fn move_lines(text: &str, sel: (usize, usize), up: bool) -> Option<Edited> {
    let (a, b) = (char_to_byte(text, sel.0.min(sel.1)), char_to_byte(text, sel.0.max(sel.1)));
    let (start, end) = line_span(text, a, b);
    let block = &text[start..end];
    if up {
        if start == 0 {
            return None;
        }
        let ps = text[..start - 1].rfind('\n').map_or(0, |i| i + 1);
        let prev = &text[ps..start - 1];
        let out = format!("{}{block}\n{prev}{}", &text[..ps], &text[end..]);
        let d = start - ps;
        Some(edited(out, a - d, b - d))
    } else {
        if end >= text.len() {
            return None;
        }
        let ne = text[end + 1..].find('\n').map_or(text.len(), |i| end + 1 + i);
        let next = &text[end + 1..ne];
        let out = format!("{}{next}\n{block}{}", &text[..start], &text[ne..]);
        let d = next.len() + 1;
        Some(edited(out, a + d, b + d))
    }
}

/// Typing `*`, `_`, `` ` ``, `~`, `"`, `(` or `[` over a selection (within one line) puts the
/// pair around it instead of replacing it, the text staying selected: `*` twice makes it bold,
/// `~` twice strikes it through. None for other characters, no selection or several lines.
pub fn wrap_typed(text: &str, sel: (usize, usize), typed: &str) -> Option<Edited> {
    let close = match typed {
        "*" | "_" | "`" | "~" | "\"" => typed,
        "(" => ")",
        "[" => "]",
        _ => return None,
    };
    let (a, b) = (char_to_byte(text, sel.0.min(sel.1)), char_to_byte(text, sel.0.max(sel.1)));
    if a == b || text[a..b].contains('\n') {
        return None;
    }
    let out = format!("{}{typed}{}{close}{}", &text[..a], &text[a..b], &text[b..]);
    Some(edited(out, a + typed.len(), b + typed.len()))
}

fn is_fence_line(l: &str) -> bool {
    let s = l.trim_start();
    s.starts_with("```") || s.starts_with("~~~")
}

/// Byte offset of the mark inside the task box of `line` (`- [ ] x`, `> 1. [x] y`), if it is one.
fn task_box(line: &str) -> Option<usize> {
    let mut i = line.len() - line.trim_start_matches([' ', '\t']).len();
    while line[i..].starts_with('>') {
        i += 1;
        i += line[i..].len() - line[i..].trim_start_matches([' ', '\t']).len();
    }
    let w = marker_width(&line[i..])?;
    let after = &line[i + w..];
    let boxed = ["[ ]", "[x]", "[X]"].iter().any(|m| after.starts_with(m)) && (after.len() == 3 || after[3..].starts_with([' ', '\t']));
    boxed.then_some(i + w + 1)
}

/// Ctrl+Enter: checks the task boxes on the selected lines, or unchecks them when all are checked
/// already. Other lines and lines in a fenced code block stay as they are; None when no selected
/// line is a task (the caller then makes the lines tasks). The selection does not move.
pub fn check_tasks(text: &str, sel: (usize, usize)) -> Option<Edited> {
    let (a, b) = (char_to_byte(text, sel.0.min(sel.1)), char_to_byte(text, sel.0.max(sel.1)));
    let (start, end) = line_span(text, a, b);
    let mut fenced = in_fence(text, start);
    let mut boxes = vec![];
    let mut ls = start;
    for line in text[start..end].split('\n') {
        if is_fence_line(line) {
            fenced = !fenced;
        } else if !fenced {
            if let Some(k) = task_box(line) {
                boxes.push(ls + k);
            }
        }
        ls += line.len() + 1;
    }
    if boxes.is_empty() {
        return None;
    }
    let check = boxes.iter().any(|&i| text.as_bytes()[i] == b' ');
    let mut out = text.to_string();
    for i in boxes {
        // ASCII for ASCII: char indices and the selection stay valid.
        out.replace_range(i..i + 1, if check { "x" } else { " " });
    }
    Some(Edited { text: out, sel })
}

/// Enter at the end of an opening code fence (```` ```lang ```` or `~~~`) that nothing closes
/// yet: the closing fence is put in too and the cursor goes on the empty line between them.
pub fn enter_fence(text: &str, sel: (usize, usize)) -> Option<Edited> {
    if sel.0 != sel.1 {
        return None;
    }
    let b = char_to_byte(text, sel.0);
    let ls = text[..b].rfind('\n').map_or(0, |i| i + 1);
    let le = text[b..].find('\n').map_or(text.len(), |i| b + i);
    if b != le {
        return None;
    }
    let line = &text[ls..le];
    let s = line.trim_start_matches(' ');
    let indent = &line[..line.len() - s.len()];
    let ch = s.chars().next()?;
    if indent.len() > 3 || !matches!(ch, '`' | '~') {
        return None;
    }
    let n = s.len() - s.trim_start_matches(ch).len();
    if n < 3 || (ch == '`' && s[n..].contains('`')) || in_fence(text, ls) {
        return None;
    }
    // An odd number of fences after this one: one of them closes it.
    if text[le..].split('\n').skip(1).filter(|l| is_fence_line(l)).count() % 2 == 1 {
        return None;
    }
    let out = format!("{}\n{indent}\n{indent}{}{}", &text[..b], &s[..n], &text[b..]);
    let at = b + 1 + indent.len();
    Some(edited(out, at, at))
}

/// Alt+Shift+Down / Alt+Shift+Up: a copy of the selected lines goes under (above) them; the
/// selection goes with the copy going down and stays on the upper copy going up (as in VS Code).
pub fn duplicate_lines(text: &str, sel: (usize, usize), up: bool) -> Edited {
    let (a, b) = (char_to_byte(text, sel.0.min(sel.1)), char_to_byte(text, sel.0.max(sel.1)));
    let (start, end) = line_span(text, a, b);
    let block = &text[start..end];
    if up {
        let out = format!("{}{block}\n{}", &text[..start], &text[start..]);
        return edited(out, a, b);
    }
    let out = format!("{}\n{block}{}", &text[..end], &text[end..]);
    let d = block.len() + 1;
    edited(out, a + d, b + d)
}

/// Ctrl+Shift+K: deletes the lines the selection touches (with their line break); the cursor
/// goes to the start of the line that moves up, or of the line above when the last line went.
/// None for an empty text.
pub fn delete_lines(text: &str, sel: (usize, usize)) -> Option<Edited> {
    if text.is_empty() {
        return None;
    }
    let (a, b) = (char_to_byte(text, sel.0.min(sel.1)), char_to_byte(text, sel.0.max(sel.1)));
    let (start, end) = line_span(text, a, b);
    let last = end >= text.len();
    let (cut_a, cut_b) = if !last { (start, end + 1) } else { (start.saturating_sub(1), end) };
    let out = format!("{}{}", &text[..cut_a], &text[cut_b..]);
    let at = if last { out[..cut_a].rfind('\n').map_or(0, |i| i + 1) } else { start };
    Some(edited(out, at, at))
}

/// Which items of a status bar stay when they do not all fit in `room`: each takes its width
/// plus `gap`; items are dropped lowest `prio` first (the earlier of equals first) until the rest
/// fit. Items with priority 255 always stay.
fn fit_items(widths: &[f32], prio: &[u8], gap: f32, room: f32) -> Vec<bool> {
    let mut keep = vec![true; widths.len()];
    let total = |keep: &[bool]| {
        let k: Vec<f32> = widths.iter().zip(keep).filter(|(_, k)| **k).map(|(w, _)| *w).collect();
        k.iter().sum::<f32>() + gap * k.len().saturating_sub(1) as f32
    };
    let mut order: Vec<usize> = (0..widths.len()).filter(|&i| prio.get(i).copied().unwrap_or(255) < 255).collect();
    order.sort_by_key(|&i| (prio[i], i));
    for i in order {
        if total(&keep) <= room {
            break;
        }
        keep[i] = false;
    }
    keep
}

// ------------------------------------------------------------------ line endings

/// A file's text as the editor keeps it (`\n` line ends) and whether the file used `\r\n`, so it
/// is written back the way it came: a Windows file does not end up with mixed line ends after
/// Enter, a moved line or a tidied table.
pub fn split_eol(s: String) -> (String, bool) {
    let crlf = s.matches("\r\n").count();
    if crlf > 0 {
        // Mixed: the more frequent one is for new lines; `keep_eol` leaves the others as they are.
        let most = crlf * 2 >= s.matches('\n').count();
        (s.replace("\r\n", "\n"), most)
    } else {
        (s, false)
    }
}

/// The text to write for the editor's `s`.
pub fn join_eol(s: &str, crlf: bool) -> String {
    if crlf {
        s.replace('\n', "\r\n")
    } else {
        s.to_string()
    }
}

/// `join_eol` for a file that holds `old` now: when that has both kinds of line ends, the lines not
/// edited keep theirs, so a one-letter edit does not change the whole file.
pub(crate) fn keep_eol(s: &str, old: Option<&str>, crlf: bool) -> String {
    use crate::tb_diff::engine;
    let Some(old) = old.filter(|o| engine::eol_of(o) == engine::Eol::Mixed) else { return join_eol(s, crlf) };
    let from: Vec<bool> = old.split_inclusive('\n').map(|l| l.ends_with("\r\n")).collect();
    let mut ends = vec![crlf; s.split_inclusive('\n').count()];
    for r in engine::diff_texts(old, s, engine::Opts::default()).rows {
        if let (Some(l), Some(n)) = (r.l, r.r) {
            if let (Some(e), Some(c)) = (ends.get_mut(n as usize), from.get(l as usize)) {
                *e = *c;
            }
        }
    }
    let mut out = String::with_capacity(s.len() + ends.len());
    for (line, crlf) in s.split_inclusive('\n').zip(ends) {
        match line.strip_suffix('\n') {
            Some(l) if crlf => {
                out.push_str(l);
                out.push_str("\r\n");
            }
            _ => out.push_str(line),
        }
    }
    out
}

// ------------------------------------------------------------------ link check

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum LinkProblem {
    /// `#anchor` with no heading (or footnote) of that name in the document.
    NoAnchor,
    /// A local file or image that does not exist.
    NoFile,
}

#[derive(Clone, Debug, PartialEq)]
pub struct BadLink {
    /// Char range of the whole link (`[text](target)`) in the source.
    pub range: (usize, usize),
    /// 1-based line of the link.
    pub line: usize,
    pub target: String,
    pub problem: LinkProblem,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct LinkReport {
    /// Links and images looked at: `#anchors` and local files.
    pub checked: usize,
    /// Relative paths not checked because the document has no folder yet (not saved).
    pub unchecked: usize,
    pub bad: Vec<BadLink>,
}

/// Checks the links and images of `text` the way the preview follows them: `#anchors` against
/// its headings and footnotes, local paths (relative to `dir`, the document's folder) with
/// `exists`. Web addresses are not checked.
pub fn check_links(text: &str, dir: Option<&Path>, exists: impl Fn(&Path) -> bool) -> LinkReport {
    let mut rep = LinkReport::default();
    let anchors = crate::preview::anchors(text);
    let (off, _, body) = crate::preview::split_body(text);
    let (mut last_b, mut last_c, mut line) = (0usize, 0usize, 1usize);
    for (ev, r) in Parser::new_ext(body, md_options()).into_offset_iter() {
        let dest = match ev {
            Event::Start(Tag::Link { dest_url, link_type, .. }) if link_type != pulldown_cmark::LinkType::Email => dest_url,
            Event::Start(Tag::Image { dest_url, .. }) => dest_url,
            _ => continue,
        };
        let problem = if let Some(a) = crate::preview::link_anchor(&dest) {
            rep.checked += 1;
            (!a.is_empty() && !anchors.contains(&a)).then_some(LinkProblem::NoAnchor)
        } else if let Some(p) = crate::preview::link_file(dir, &dest) {
            rep.checked += 1;
            (!exists(&p)).then_some(LinkProblem::NoFile)
        } else {
            if dir.is_none() && !dest.trim().is_empty() && crate::preview::link_file(Some(Path::new(".")), &dest).is_some() {
                rep.unchecked += 1;
            }
            None
        };
        let Some(problem) = problem else { continue };
        // Offsets come in order: count chars and lines from the last bad link on.
        let (a, b) = ((off + r.start).clamp(last_b, text.len()), (off + r.end).min(text.len()));
        let gap = text.get(last_b..a).unwrap_or("");
        last_c += gap.chars().count();
        line += gap.matches('\n').count();
        last_b = a;
        let len = text.get(a..b.max(a)).map_or(0, |s| s.chars().count());
        rep.bad.push(BadLink { range: (last_c, last_c + len), line, target: dest.to_string(), problem });
    }
    rep
}

// ------------------------------------------------------------------ recent files, word goal

const RECENT_MAX: usize = 10;

pub(crate) fn same_path(a: &Path, b: &Path) -> bool {
    if cfg!(windows) {
        a.to_string_lossy().replace('/', "\\").eq_ignore_ascii_case(&b.to_string_lossy().replace('/', "\\"))
    } else {
        a == b
    }
}

/// Puts `p` first in the recent list (once), keeping at most `RECENT_MAX` entries.
fn push_recent(list: &mut Vec<PathBuf>, p: &Path) {
    list.retain(|x| !same_path(x, p));
    list.insert(0, p.to_path_buf());
    list.truncate(RECENT_MAX);
}

/// Percent of the word goal reached (capped at 100); None without a goal.
pub fn goal_pct(words: usize, goal: u32) -> Option<u32> {
    if goal == 0 {
        return None;
    }
    Some(((words as u64 * 100) / goal as u64).min(100) as u32)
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
    /// Files opened or saved, newest first.
    recent: Vec<PathBuf>,
    /// Word goal for the document; 0 = none.
    goal: u32,
    /// Find: match case.
    find_case: bool,
    /// `path` uses `\r\n` line ends (the text here always has `\n`).
    crlf: bool,
}

impl Default for Saved {
    fn default() -> Self {
        Saved { text: String::new(), path: None, clean: None, view: View::Split, toc: true, sync: true, split: 0.5, recent: vec![], goal: 0, find_case: false, crlf: false }
    }
}

fn settings_path() -> PathBuf {
    devsuite_server::default_data_dir().join("native-tb-markdown.json")
}

fn shot_mode() -> bool {
    std::env::var_os("DEVSUITE_NATIVE_SHOT").is_some()
}

/// What `load_saved` found: the draft, whether the file may be written, and a warning.
#[derive(Debug, PartialEq)]
struct Loaded {
    saved: Saved,
    writable: bool,
    note: Option<String>,
}

/// The saved draft. A file that exists but cannot be read as a draft is copied aside first
/// (`bad_copy_path`), so the next autosave does not lose the text in it for good. When the file
/// cannot be read at all (locked, no access) or the copy fails, it is left alone: nothing is
/// written to it in this run.
fn load_saved(path: &Path) -> Loaded {
    let fine = |saved: Saved| Loaded { saved, writable: true, note: None };
    let bytes = match std::fs::read(path) {
        Ok(b) => b,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return fine(Saved::default()),
        Err(e) => return Loaded { saved: Saved::default(), writable: false, note: Some(tf(format!("Không đọc được bản nháp Markdown đã lưu ({e}); bản nháp sẽ không được lưu lần này để không ghi đè lên nó"))) },
    };
    if bytes.iter().all(u8::is_ascii_whitespace) {
        return fine(Saved::default());
    }
    match serde_json::from_slice(&bytes) {
        Ok(s) => fine(s),
        Err(_) => {
            let bak = bad_copy_path(path);
            match std::fs::copy(path, &bak) {
                Ok(_) => Loaded { saved: Saved::default(), writable: true, note: Some(tf(format!("Bản nháp Markdown đã lưu bị hỏng, bản gốc được giữ ở {}", bak.display()))) },
                Err(e) => Loaded { saved: Saved::default(), writable: false, note: Some(tf(format!("Bản nháp Markdown đã lưu bị hỏng và không sao lưu được ({e}); bản nháp sẽ không được lưu lần này"))) },
            }
        }
    }
}

/// Where a broken draft file is copied: `….json.bad`, or `.bad-2`, `.bad-3`… when that is
/// taken, so an older copy is never replaced.
fn bad_copy_path(path: &Path) -> PathBuf {
    let with = |suffix: String| {
        let mut s = path.as_os_str().to_owned();
        s.push(suffix);
        PathBuf::from(s)
    };
    let first = with(".bad".into());
    if !first.exists() {
        return first;
    }
    (2..10_000).map(|n| with(format!(".bad-{n}"))).find(|p| !p.exists()).unwrap_or(first)
}

// ------------------------------------------------------------------ state

/// A file's modification time and size as last read or written here: tells whether something
/// else changed it since.
pub(crate) type Stamp = (Option<std::time::SystemTime>, u64);

pub(crate) fn stamp_of(path: &Path) -> Option<Stamp> {
    std::fs::metadata(path).ok().map(|m| (m.modified().ok(), m.len()))
}

fn read_utf8(path: &Path) -> Result<String, String> {
    std::fs::read(path).map_err(|e| e.to_string()).and_then(|b| String::from_utf8(b).map_err(|_| t("Tệp không phải văn bản UTF-8").to_string()))
}

/// Reads a file to open (worker thread); the stamp is taken first, so a change made while it is
/// read is noticed the next time the file is looked at.
fn open_msg(path: PathBuf) -> Msg {
    let stamp = stamp_of(&path);
    match read_utf8(&path) {
        Ok(text) => Msg::Opened(Incoming { path, text, stamp }),
        Err(e) => Msg::OpenFailed(path, e),
    }
}

/// The document to write, for a worker thread.
struct Doc {
    text: String,
    crlf: bool,
    /// Hash of `text`.
    hash: u64,
    /// The file's stamp and the hash of its text when last read or written here. After a restart
    /// only the hash is known.
    stamp: Option<Stamp>,
    clean: Option<u64>,
}

/// Saves `d` to its own file. Unless `force`, a file that holds something else than what was last
/// read or written here (or cannot be read as text to tell) is left alone: `Conflict`.
fn write_doc(path: PathBuf, d: &Doc, force: bool) -> Msg {
    let now = stamp_of(&path);
    let old = read_utf8(&path).ok();
    if !force && now.is_some() && now != d.stamp {
        let disk = old.as_ref().map(|s| hash_of(&split_eol(s.clone()).0));
        if disk.is_none() || (disk != d.clean && disk != Some(d.hash)) {
            return Msg::Conflict;
        }
    }
    let r = crate::theme::write_atomic(&path, &keep_eol(&d.text, old.as_deref(), d.crlf)).map(|_| stamp_of(&path));
    Msg::Saved(path, d.hash, r)
}

/// A file read from disk, as it is there (line ends not changed yet).
struct Incoming {
    path: PathBuf,
    text: String,
    stamp: Option<Stamp>,
}

enum Msg {
    Opened(Incoming),
    OpenFailed(PathBuf, String),
    /// Saved Markdown: the path, the hash of the text written and the file's stamp after it.
    Saved(PathBuf, u64, Result<Option<Stamp>, String>),
    /// Not saved: the file changed on disk since it was opened or last saved here.
    Conflict,
    /// The page written, and how many pictures were too big to go into it.
    Exported(PathBuf, Result<usize, String>),
    /// Images to insert at the cursor: picked in the dialog, or one just pasted and saved.
    Images(Vec<PathBuf>),
    /// The pasted picture could not be saved.
    PasteFailed(String),
    Cancelled,
    /// The open file looked at again: its stamp and, when that is not the one known, its text.
    Disk(PathBuf, Option<Stamp>, Option<String>),
}

#[derive(Clone, PartialEq)]
enum Pending {
    New,
    Open,
    /// A file from the recent list.
    OpenPath(PathBuf),
    /// Show the file that was read while the draft changed (`State::incoming`).
    Loaded,
    /// Show the file as it is now on disk (`State::disk_change`), dropping the edits here.
    Reload,
    /// Save over a file that changed on disk since it was read.
    Overwrite,
}

/// The find and replace bar over the editor.
#[derive(Default)]
struct Find {
    open: bool,
    replace: bool,
    query: String,
    repl: String,
    case: bool,
    /// Focus (and select) the query field next frame.
    focus: bool,
    /// Match char ranges for `key` (text gen, query, case).
    matches: Vec<(usize, usize)>,
    key: Option<(u64, String, bool)>,
}

impl Find {
    fn refresh(&mut self, text: &str, gen: u64) {
        let key = (gen, self.query.clone(), self.case);
        if self.key.as_ref() == Some(&key) {
            return;
        }
        self.matches = if self.open { find_all(text, &self.query, self.case) } else { vec![] };
        self.key = Some(key);
    }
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
    /// Line up the pipe table under the cursor.
    TidyTable,
    /// Heading level 1 to 6; 0 = plain text.
    Heading(u8),
    /// A table of contents (links to the headings) at the cursor.
    Toc,
    /// A callout of this kind (`NOTE`, `TIP`…).
    Callout(&'static str),
    CodeBlock,
    Footnote,
}

pub struct State {
    text: String,
    path: Option<PathBuf>,
    clean: Option<u64>,
    view: View,
    show_toc: bool,
    sync: bool,
    split: f32,
    recent: Vec<PathBuf>,
    goal: u32,
    find: Find,
    /// Height of the editor's visible area (for scrolling a match into view).
    ed_view_h: f32,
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
    /// Words in the selection, for (text gen, selection).
    sel_words: usize,
    sel_key: (u64, (usize, usize)),
    images: crate::preview::Images,
    hl: crate::syntax::Cache,
    /// Highlight versions, by text gen.
    hl_ver: HlVersions<u64>,
    /// The highlighted text, by what it was made from. Not the galley: that one shows wrong letters
    /// once a font is added and egui builds a new glyph atlas (egui keeps it across frames itself).
    job: Option<(u64, egui::text::LayoutJob)>,
    /// The editor's text as laid out last, for positions only (never painted again).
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
    /// The job in `busy` waits on a native file dialog: no spinner, the dialog is the feedback
    /// (and a spinner would repaint the window the whole time it is open).
    in_dialog: bool,
    confirm: Option<Pending>,
    /// New or Open to continue with once the save asked for by the confirmation succeeds.
    after_save: Option<Pending>,
    /// Pictures pasted and not saved yet: while a file job runs, or before the document has a file.
    paste_queue: std::collections::VecDeque<Arc<egui::ColorImage>>,
    /// The save dialog now open was opened for a pasted picture: cancelling it drops the picture.
    paste_asked: bool,
    /// A file read from disk that waits for the discard confirmation: the draft changed while
    /// the file dialog was open.
    incoming: Option<Incoming>,
    /// The open file uses `\r\n` line ends.
    crlf: bool,
    /// The open file's stamp as last read or written here.
    stamp: Option<Stamp>,
    /// A look at the open file is running.
    checking: bool,
    /// The open file changed on disk while the draft has edits: a bar offers to reload it.
    disk_change: Option<Incoming>,
    /// Window focus and render pass last frame: the file is looked at again when the window
    /// gets the focus back or the page is shown again.
    was_focused: bool,
    last_pass: u64,
    /// The link check, for (text gen, document folder).
    links: Option<(u64, Option<PathBuf>, LinkReport)>,
    /// Hash of the draft the user agreed to replace when asking to open a file.
    discard_ok: Option<u64>,
    // Draft saving.
    dirty_at: Option<f64>,
    store: PathBuf,
    /// False when the draft file could not be read (or a broken one copied aside): it is then
    /// never written in this run, by the autosave or on exit.
    store_ok: bool,
    /// A warning from loading the draft, shown once as a toast.
    note: Option<String>,
    /// The autosave writer still running, joined before the next write and on drop so an older
    /// draft never lands after a newer one.
    saver: Option<std::thread::JoinHandle<bool>>,
    /// The last draft write failed: said once, until one works again.
    save_failed: bool,
    /// Test switch DEVSUITE_NATIVE_MD_OPEN (screenshots only): the menu to open.
    demo: Option<String>,
}

impl Drop for State {
    fn drop(&mut self) {
        self.flush();
    }
}

impl Default for State {
    fn default() -> Self {
        let store = settings_path();
        // A screenshot run reads a draft only from a data folder of its own, never the user's.
        let own = std::env::var_os("DEVSUITE_NATIVE_DATA_DIR").is_some_and(|d| !d.is_empty());
        let l = if shot_mode() && !own { Loaded { saved: Saved::default(), writable: false, note: None } } else { load_saved(&store) };
        let mut st = Self::from_saved(l.saved, store);
        st.store_ok = l.writable;
        st.note = l.note;
        if shot_mode() {
            // Test switch: the find and replace bar open with this query.
            if let Ok(q) = std::env::var("DEVSUITE_NATIVE_MD_FIND") {
                st.find.query = q;
                (st.find.open, st.find.replace) = (true, true);
            }
            // Test switch: a menu open (recent, tools, export, toc, heading, insert) or the
            // discard question (confirm).
            st.demo = std::env::var("DEVSUITE_NATIVE_MD_OPEN").ok();
            if st.demo.as_deref() == Some("confirm") {
                st.confirm = Some(Pending::New);
            }
        }
        st
    }
}

impl State {
    /// What closing DevSuite would lose. The text is kept as a draft that comes back at the next
    /// start, so that is nothing, unless the draft cannot be written.
    pub fn unsaved(&self) -> Option<String> {
        if self.store_ok && !self.save_failed {
            return None;
        }
        let changed = self.clean.map_or(!self.text.trim().is_empty(), |c| hash_of(&self.text) != c);
        changed.then(|| self.path.as_deref().map_or_else(|| t("(không tên)").to_string(), file_name))
    }

    fn from_saved(mut s: Saved, store: PathBuf) -> Self {
        let (tx, rx) = mpsc::channel();
        // A draft from before line ends were kept apart: the same text with `\n`, still clean
        // when it was.
        if s.text.contains("\r\n") {
            let was = hash_of(&s.text);
            let (text, crlf) = split_eol(std::mem::take(&mut s.text));
            s.text = text;
            s.crlf |= crlf;
            if s.clean == Some(was) {
                s.clean = Some(hash_of(&s.text));
            }
        }
        let text_hash = hash_of(&s.text);
        State {
            text: s.text,
            path: s.path,
            clean: s.clean,
            view: s.view,
            show_toc: s.toc,
            sync: s.sync,
            split: s.split.clamp(0.2, 0.8),
            recent: s.recent,
            goal: s.goal,
            find: Find { case: s.find_case, ..Default::default() },
            ed_view_h: 0.0,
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
            sel_words: 0,
            sel_key: (u64::MAX, (0, 0)),
            images: Default::default(),
            hl: Default::default(),
            hl_ver: HlVersions::default(),
            job: None,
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
            in_dialog: false,
            confirm: None,
            after_save: None,
            paste_queue: Default::default(),
            paste_asked: false,
            incoming: None,
            crlf: s.crlf,
            stamp: None,
            checking: false,
            disk_change: None,
            was_focused: false,
            last_pass: 0,
            links: None,
            discard_ok: None,
            dirty_at: None,
            store,
            store_ok: true,
            note: None,
            saver: None,
            save_failed: false,
            demo: None,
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
        Saved {
            text: self.text.clone(),
            path: self.path.clone(),
            clean: self.clean,
            view: self.view,
            toc: self.show_toc,
            sync: self.sync,
            split: self.split,
            recent: self.recent.clone(),
            goal: self.goal,
            find_case: self.find.case,
            crlf: self.crlf,
        }
    }

    /// Writes the draft on a worker thread once the edits have paused.
    fn autosave(&mut self, ctx: &egui::Context, now: f64) {
        if self.saver.as_ref().is_some_and(|h| h.is_finished()) {
            let ok = self.saver.take().is_some_and(|h| h.join().unwrap_or(false));
            if !ok {
                // Still to be written: again a little later, or with the next edit.
                self.dirty_at.get_or_insert(now + SAVE_RETRY);
                if !self.save_failed {
                    kit::toast(ctx, kit::Kind::Error, t("Không lưu được bản nháp Markdown; sẽ tự thử lại"));
                }
            }
            self.save_failed = !ok;
        }
        let Some(at) = self.dirty_at else { return };
        if now - at < SAVE_DELAY {
            ctx.request_repaint_after(std::time::Duration::from_secs_f64(SAVE_DELAY - (now - at) + 0.05));
            return;
        }
        if shot_mode() || !self.store_ok {
            self.dirty_at = None;
            return;
        }
        // The previous write is still going: try again shortly rather than race it.
        if self.saver.as_ref().is_some_and(|h| !h.is_finished()) {
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
            return;
        }
        self.dirty_at = None;
        if let Ok(json) = serde_json::to_string(&self.snapshot()) {
            let path = self.store.clone();
            let ctx = ctx.clone();
            self.saver = Some(std::thread::spawn(move || {
                let ok = crate::theme::write_atomic(&path, &json).is_ok();
                if !ok {
                    // For the next look at how it went.
                    ctx.request_repaint_after(std::time::Duration::from_millis(50));
                }
                ok
            }));
        }
    }

    /// Writes changes the autosave has not written yet, now, on this thread (the page is going
    /// away: closing the app, or edits made less than a second before leaving the page for good).
    fn flush(&mut self) {
        if let Some(h) = self.saver.take() {
            if !h.join().unwrap_or(false) {
                self.dirty_at.get_or_insert(0.0);
            }
        }
        if self.dirty_at.is_none() || !self.store_ok || shot_mode() {
            return;
        }
        if let Ok(json) = serde_json::to_string(&self.snapshot()) {
            if crate::theme::write_atomic(&self.store, &json).is_ok() {
                self.dirty_at = None;
            }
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
            Fmt::Callout(kind) => insert_callout(text, sel, kind, t("Nội dung")),
            Fmt::CodeBlock => insert_code_block(text, sel),
            Fmt::Footnote => insert_footnote(text, sel, t("Nội dung chú thích")),
            Fmt::Heading(l) => set_heading(text, sel, l),
            Fmt::Toc => {
                if self.heads.is_empty() {
                    kit::toast(ctx, kit::Kind::Info, t("Chưa có tiêu đề nào để làm mục lục"));
                    return;
                }
                insert_block(text, sel, &toc_markdown(&self.heads), "")
            }
            Fmt::TidyTable => match format_table(text, sel.1) {
                Some(e) => e,
                None => {
                    kit::toast(ctx, kit::Kind::Info, t("Đặt con trỏ trong một bảng Markdown (| … |) để căn bảng"));
                    return;
                }
            },
        };
        self.apply(ctx, e, now);
    }

    /// Inserts image files at the cursor, relative to the document's folder when they are in it.
    fn insert_images(&mut self, ctx: &egui::Context, files: &[PathBuf], now: f64) {
        let dir = self.path.as_ref().and_then(|x| x.parent().map(Path::to_path_buf));
        let imgs: Vec<String> = files.iter().map(|f| image_markdown(f, dir.as_deref())).collect();
        let e = insert_text(&self.text, self.sel, &imgs.join("\n"));
        self.apply(ctx, e, now);
        if self.path.is_none() {
            kit::toast(ctx, kit::Kind::Info, t("Ảnh được chèn bằng đường dẫn đầy đủ; lưu tài liệu trước để dùng đường dẫn tương đối"));
        }
    }

    /// Asks for images to insert.
    fn pick_images(&mut self, ctx: &egui::Context) {
        if self.busy {
            return;
        }
        (self.busy, self.in_dialog) = (true, true);
        let tx = self.tx.clone();
        let dir = self.path.as_ref().and_then(|p| p.parent().map(Path::to_path_buf));
        let ctx = ctx.clone();
        let (title, filter) = (t("Chèn ảnh").to_string(), t("Ảnh").to_string());
        std::thread::spawn(move || {
            let mut d = rfd::FileDialog::new().set_title(title).add_filter(filter, IMAGE_EXTS);
            if let Some(dir) = dir {
                d = d.set_directory(dir);
            }
            let _ = tx.send(d.pick_files().filter(|f| !f.is_empty()).map_or(Msg::Cancelled, Msg::Images));
            ctx.request_repaint();
        });
    }

    /// A picture pasted into the editor: saved next to the document, then inserted. A document with
    /// no file yet is saved first (asking where), then the picture goes in.
    fn paste_image(&mut self, ctx: &egui::Context, img: Arc<egui::ColorImage>) {
        self.paste_queue.push_back(img);
        self.next_paste(ctx);
    }

    /// Starts on the oldest picture pasted, unless a file job runs: `poll` calls again after it.
    fn next_paste(&mut self, ctx: &egui::Context) {
        if self.busy || self.confirm.is_some() || self.paste_queue.is_empty() {
            return;
        }
        let Some(path) = self.path.clone() else {
            self.paste_asked = true;
            kit::toast(ctx, kit::Kind::Info, t("Chọn nơi lưu tài liệu: ảnh dán được cất trong thư mục images cạnh tệp đó"));
            self.save(ctx, false);
            return;
        };
        let (Some(dir), Some(img)) = (path.parent().map(Path::to_path_buf), self.paste_queue.pop_front()) else { return };
        self.busy = true;
        let stem = file_stem_for("", Some(&path));
        let tx = self.tx.clone();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(save_pasted(&dir, &stem, &img).map_or_else(Msg::PasteFailed, |f| Msg::Images(vec![f])));
            ctx.request_repaint();
        });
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
        if matches!(what, Pending::Open | Pending::OpenPath(_)) {
            // The draft as it is now may be replaced; later edits (typed while the file dialog
            // is open) are asked about again when the file arrives.
            self.discard_ok = Some(self.hash());
        }
        match what {
            Pending::Loaded => {
                if let Some(f) = self.incoming.take() {
                    self.load_opened(ctx, f, now, false);
                }
            }
            Pending::Reload => {
                if let Some(f) = self.disk_change.take() {
                    self.load_opened(ctx, f, now, true);
                }
            }
            Pending::Overwrite => self.save_file(ctx, false, true),
            Pending::New => {
                self.paste_queue.clear();
                self.text.clear();
                self.path = None;
                self.clean = None;
                self.crlf = false;
                self.stamp = None;
                self.disk_change = None;
                self.sel = (0, 0);
                self.force_ed = Some(0.0);
                self.force_pv = Some(0.0);
                self.changed(now);
            }
            Pending::Open => {
                self.busy = true;
                self.in_dialog = true;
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
                        Some(p) => open_msg(p),
                        None => Msg::Cancelled,
                    };
                    let _ = tx.send(msg);
                    ctx.request_repaint();
                });
            }
            Pending::OpenPath(p) => {
                self.busy = true;
                let tx = self.tx.clone();
                let ctx = ctx.clone();
                std::thread::spawn(move || {
                    let _ = tx.send(open_msg(p));
                    ctx.request_repaint();
                });
            }
        }
    }

    fn save(&mut self, ctx: &egui::Context, save_as: bool) {
        self.save_file(ctx, save_as, false);
    }

    /// Writes the document (with the file's own line ends). Saving to the open file first checks
    /// that nothing else changed it since it was read or saved here; `force` writes anyway.
    fn save_file(&mut self, ctx: &egui::Context, save_as: bool, force: bool) {
        if self.busy {
            return;
        }
        let hash = self.hash();
        let doc = Doc { text: self.text.clone(), crlf: self.crlf, hash, stamp: self.stamp, clean: self.clean };
        let tx = self.tx.clone();
        let ctx2 = ctx.clone();
        match self.path.clone().filter(|_| !save_as) {
            Some(path) => {
                self.busy = true;
                std::thread::spawn(move || {
                    let _ = tx.send(write_doc(path, &doc, force));
                    ctx2.request_repaint();
                });
            }
            None => {
                self.busy = true;
                self.in_dialog = true;
                let name = format!("{}.md", file_stem_for(&self.text, self.path.as_deref()));
                let dir = self.path.as_ref().and_then(|p| p.parent().map(Path::to_path_buf));
                let title = t("Lưu tệp Markdown").to_string();
                let from = self.path.clone();
                std::thread::spawn(move || {
                    let mut d = rfd::FileDialog::new().set_title(title).add_filter("Markdown", &["md", "markdown"]).set_file_name(name);
                    if let Some(dir) = dir {
                        d = d.set_directory(dir);
                    }
                    let msg = match d.save_file() {
                        Some(path) => {
                            let old = from.and_then(|f| read_utf8(&f).ok());
                            let r = crate::theme::write_atomic(&path, &keep_eol(&doc.text, old.as_deref(), doc.crlf)).map(|_| stamp_of(&path));
                            Msg::Saved(path, doc.hash, r)
                        }
                        None => Msg::Cancelled,
                    };
                    let _ = tx.send(msg);
                    ctx2.request_repaint();
                });
            }
        }
    }

    /// Saves the document as HTML; `print` makes the print-friendly page.
    fn export_html(&mut self, ctx: &egui::Context, print: bool) {
        if self.busy {
            return;
        }
        if self.text.trim().is_empty() {
            kit::toast(ctx, kit::Kind::Info, t("Chưa có nội dung để xuất"));
            return;
        }
        self.busy = true;
        self.in_dialog = true;
        let (text, heading) = (self.text.clone(), doc_title(&self.text, self.path.as_deref()));
        let stem = file_stem_for(&self.text, self.path.as_deref());
        let name = if print { format!("{stem}-print.html") } else { format!("{stem}.html") };
        let dir = self.path.as_ref().and_then(|p| p.parent().map(Path::to_path_buf));
        let tx = self.tx.clone();
        let ctx = ctx.clone();
        let base = dir.clone();
        let title = if print { t("Xuất HTML để in") } else { t("Xuất HTML") }.to_string();
        std::thread::spawn(move || {
            let mut d = rfd::FileDialog::new().set_title(title).add_filter("HTML", &["html", "htm"]).set_file_name(name);
            if let Some(dir) = dir {
                d = d.set_directory(dir);
            }
            let msg = match d.save_file() {
                Some(path) => {
                    let (html, left_out) = html_page_embedded(&text, &heading, print, base.as_deref());
                    let r = crate::theme::write_atomic(&path, &html).map(|_| left_out);
                    Msg::Exported(path, r)
                }
                None => Msg::Cancelled,
            };
            let _ = tx.send(msg);
            ctx.request_repaint();
        });
    }

    /// Shows a file read from disk as the document. `reload`: the same file again, changed on
    /// disk; the cursor and the scroll position stay where they were.
    fn load_opened(&mut self, ctx: &egui::Context, f: Incoming, now: f64, reload: bool) {
        let Incoming { path, text, stamp } = f;
        let (text, crlf) = split_eol(text);
        self.clean = Some(hash_of(&text));
        self.text = text;
        self.crlf = crlf;
        self.stamp = stamp;
        self.disk_change = None;
        self.path = Some(path.clone());
        push_recent(&mut self.recent, &path);
        self.find.key = None;
        self.changed(now);
        let n = self.text.chars().count();
        let sel = if reload { (self.sel.0.min(n), self.sel.1.min(n)) } else { (0, 0) };
        self.sel = sel;
        if !reload {
            // Pasted into the document that was here before.
            self.paste_queue.clear();
            self.force_ed = Some(0.0);
            self.force_pv = Some(0.0);
        }
        let mut st = egui::TextEdit::load_state(ctx, Self::editor_id()).unwrap_or_default();
        st.cursor.set_char_range(Some(egui::text::CCursorRange::two(egui::text::CCursor::new(sel.0), egui::text::CCursor::new(sel.1))));
        if !reload {
            // Ctrl+Z must not bring the previous document's text back under this file's name.
            st.clear_undoer();
        }
        st.store(ctx, Self::editor_id());
        let msg = if reload { tf(format!("Đã tải lại {} (tệp được sửa bên ngoài)", file_name(&path))) } else { tf(format!("Đã mở {}", file_name(&path))) };
        kit::toast(ctx, kit::Kind::Ok, msg);
    }

    /// Looks at the open file again on a worker thread (reading it only when its stamp is not
    /// the one known), to notice changes made by other programs.
    fn check_disk(&mut self, ctx: &egui::Context) {
        if self.checking || self.busy || shot_mode() {
            return;
        }
        let Some(path) = self.path.clone() else { return };
        self.checking = true;
        let known = self.stamp;
        let tx = self.tx.clone();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let st = stamp_of(&path);
            let text = if st.is_some() && st != known { read_utf8(&path).ok() } else { None };
            let _ = tx.send(Msg::Disk(path, st, text));
            ctx.request_repaint();
        });
    }

    /// The open file as it is on disk now: nothing to do when it is what was opened or saved
    /// here; shown at once when the draft has no edits; else a bar offers to reload it.
    fn disk_seen(&mut self, ctx: &egui::Context, path: PathBuf, st: Option<Stamp>, text: Option<String>, now: f64) {
        self.checking = false;
        if self.busy || !self.path.as_ref().is_some_and(|p| same_path(p, &path)) {
            return;
        }
        let Some(text) = text else { return };
        let disk = hash_of(&split_eol(text.clone()).0);
        if Some(disk) == self.clean {
            self.stamp = st;
        } else if disk == self.hash() {
            // Changed on disk to what is in the editor already.
            self.clean = Some(disk);
            self.stamp = st;
            self.disk_change = None;
        } else if !self.modified() {
            self.load_opened(ctx, Incoming { path, text, stamp: st }, now, true);
        } else {
            self.disk_change = Some(Incoming { path, text, stamp: st });
        }
    }

    fn poll(&mut self, ctx: &egui::Context, now: f64) {
        while let Ok(m) = self.rx.try_recv() {
            if !matches!(m, Msg::Disk(..)) {
                self.busy = false;
                self.in_dialog = false;
                if std::mem::take(&mut self.paste_asked) && !matches!(m, Msg::Saved(_, _, Ok(_))) {
                    self.paste_queue.clear();
                }
            }
            match m {
                Msg::Cancelled => {
                    self.after_save = None;
                    self.discard_ok = None;
                    self.incoming = None;
                }
                Msg::Opened(f) => {
                    let ok = self.discard_ok.take();
                    if self.modified() && ok != Some(self.hash()) {
                        self.incoming = Some(f);
                        self.confirm = Some(Pending::Loaded);
                    } else {
                        self.load_opened(ctx, f, now, false);
                    }
                }
                Msg::OpenFailed(path, e) => {
                    // A recent entry that cannot be read any more leaves the list.
                    if !path.exists() {
                        self.recent.retain(|x| !same_path(x, &path));
                        self.dirty_at = Some(now);
                    }
                    kit::toast(ctx, kit::Kind::Error, tf(format!("Không mở được {}: {e}", file_name(&path))));
                }
                Msg::Saved(path, h, Ok(st)) => {
                    self.path = Some(path.clone());
                    self.clean = Some(h);
                    self.stamp = st;
                    self.disk_change = None;
                    push_recent(&mut self.recent, &path);
                    self.dirty_at = Some(now);
                    kit::toast(ctx, kit::Kind::Ok, tf(format!("Đã lưu {}", file_name(&path))));
                    if let Some(next) = self.after_save.take() {
                        // Text typed while the save dialog was open is not in the file: asked
                        // about again rather than dropped.
                        self.request(ctx, next);
                    }
                }
                Msg::Saved(path, _, Err(e)) => {
                    self.after_save = None;
                    kit::toast(ctx, kit::Kind::Error, tf(format!("Không lưu được {}: {e}", file_name(&path))));
                }
                Msg::Images(files) => self.insert_images(ctx, &files, now),
                Msg::PasteFailed(e) => kit::toast(ctx, kit::Kind::Error, tf(format!("Không lưu được ảnh dán: {e}"))),
                Msg::Conflict => self.confirm = Some(Pending::Overwrite),
                Msg::Disk(path, st, text) => self.disk_seen(ctx, path, st, text, now),
                Msg::Exported(path, Ok(n)) if n > 0 => kit::toast(ctx, kit::Kind::Info, tf(format!("Đã xuất HTML: {}. Không nhúng {n} ảnh vì quá lớn; cần giữ các tệp ảnh đi kèm", file_name(&path)))),
                Msg::Exported(path, Ok(_)) => kit::toast(ctx, kit::Kind::Ok, tf(format!("Đã xuất HTML: {}", file_name(&path)))),
                Msg::Exported(path, Err(e)) => kit::toast(ctx, kit::Kind::Error, tf(format!("Không xuất được {}: {e}", file_name(&path)))),
            }
        }
        self.next_paste(ctx);
    }

    // ---------- ui ----------

    pub fn ui(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let ctx = ui.ctx().clone();
        let now = ctx.input(|i| i.time);
        self.poll(&ctx, now);
        self.refresh();
        self.shortcuts(&ctx, now);
        // The open file is looked at again when the window gets the focus back or this page is
        // shown again (frames went to another page meanwhile): no timer, no idle work.
        let (pass, focused) = (ctx.cumulative_pass_nr(), ctx.input(|i| i.focused));
        if (focused && !self.was_focused) || pass > self.last_pass + 2 {
            self.check_disk(&ctx);
        }
        (self.was_focused, self.last_pass) = (focused, pass);

        ui.spacing_mut().item_spacing.y = 0.0;
        let full = ui.available_rect_before_wrap();
        let narrow = full.width() < NARROW;
        let view = if narrow && self.view == View::Split { View::Editor } else { self.view };

        let mut tb = ui.new_child(egui::UiBuilder::new().max_rect(full));
        self.toolbar(&mut tb, p, &ctx, narrow, now);
        let mut tb_bottom = tb.min_rect().bottom();
        ui.painter().hline(full.x_range(), tb_bottom, Stroke::new(1.0, p.border));
        if self.disk_change.is_some() {
            let br = egui::Rect::from_min_max(egui::pos2(full.left(), tb_bottom + 1.0), egui::pos2(full.right(), tb_bottom + 39.0));
            let mut bu = ui.new_child(egui::UiBuilder::new().max_rect(br).id_salt("tb-md-disk"));
            self.disk_bar(&mut bu, p, &ctx);
            tb_bottom = br.bottom();
            ui.painter().hline(full.x_range(), tb_bottom, Stroke::new(1.0, p.border));
        }

        // The status bar: its line, then 24 px.
        let sb_h = 25.0;
        let body = egui::Rect::from_min_max(egui::pos2(full.left(), tb_bottom + 1.0), egui::pos2(full.right(), (full.bottom() - sb_h).max(tb_bottom + 1.0)));
        ui.painter().hline(full.x_range(), body.bottom() + 0.5, Stroke::new(1.0, p.border));
        let sb = egui::Rect::from_min_max(egui::pos2(full.left(), body.bottom() + 1.0), full.max);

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
                self.editor_pane(&mut eu, p, &ctx, now, 0.0);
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
                let mut eu = ui.new_child(egui::UiBuilder::new().max_rect(left).id_salt("tb-md-ed-pane"));
                self.editor_pane(&mut eu, p, &ctx, now, 3.0);
                let mut pu = ui.new_child(egui::UiBuilder::new().max_rect(right).id_salt("tb-md-pv-pane"));
                self.preview_pane(&mut pu, p, &ctx, now);
                // Last, over the edge of the bars, which reach it.
                ui.painter().vline(x, main.y_range(), Stroke::new(if hot { 2.0 } else { 1.0 }, if hot { p.accent } else { p.border }));
                self.sync_scroll(&ctx, now, forced_ed, forced_pv);
            }
        }

        if view == View::Preview && self.pv_max > 0.0 {
            // No editor on screen: the place in the source is the last heading scrolled past,
            // or an estimate when the headings were not found.
            let tops = crate::preview::heading_tops(&self.text);
            let at = tops.iter().rev().find(|(_, y)| PV_TOP + y <= self.pv_off + 24.0).and_then(|(s, _)| self.heads.iter().find(|h| h.slug == *s)).map(|h| h.at);
            self.top_char = match at {
                Some(at) => at,
                None if tops.is_empty() => ((self.pv_off / self.pv_max).clamp(0.0, 1.0) * self.stats.chars as f32) as usize,
                None => 0,
            };
        }
        let mut su = ui.new_child(egui::UiBuilder::new().max_rect(sb).id_salt("tb-md-status"));
        self.status(&mut su, p);
        ui.advance_cursor_after_rect(full);

        self.drops(ui, p, &ctx, full, now);
        self.confirm_ui(&ctx, p);
        self.images.trim();
        self.autosave(&ctx, now);
        if let Some(n) = self.note.take() {
            kit::toast(&ctx, kit::Kind::Error, n);
        }
    }

    /// The bar shown when the open file changed on disk while the draft has edits: reload it
    /// (asking first: the edits here are dropped) or keep the draft (saving it later replaces the
    /// file without asking again).
    fn disk_bar(&mut self, ui: &mut egui::Ui, p: &Palette, ctx: &egui::Context) {
        let Some(name) = self.disk_change.as_ref().map(|f| file_name(&f.path)) else { return };
        let warn = kit::warn_text(p);
        let mut act = None;
        egui::Frame::new().fill(kit::mix(p.bg, kit::AMBER, if p.dark { 0.14 } else { 0.1 })).inner_margin(egui::Margin::symmetric(12, 4)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.set_height(30.0);
            ui.horizontal_centered(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                crate::icons::show(ui, "alert", 15.0, warn);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if kit::btn(ui, p, "", t("Giữ bản đang soạn")).on_hover_text(t("Bỏ qua thay đổi trên đĩa; lần lưu sau sẽ ghi đè tệp")).clicked() {
                        act = Some(false);
                    }
                    if kit::btn(ui, p, "refresh", t("Tải lại")).on_hover_text(t("Mở bản trên đĩa thay cho bản đang soạn (sẽ hỏi trước)")).clicked() {
                        act = Some(true);
                    }
                    let msg = tf(format!("{name} đã được sửa bên ngoài DevSuite trong lúc bạn đang soạn."));
                    let shown = kit::elide(ui, &msg, ui.available_width() - 4.0, 13.0);
                    let r = ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| ui.label(RichText::new(&shown).size(13.0).color(p.fg)));
                    if shown != msg {
                        r.inner.on_hover_text(&msg);
                    }
                });
            });
        });
        match act {
            Some(true) => self.confirm = Some(Pending::Reload),
            Some(false) => {
                if let Some(f) = self.disk_change.take() {
                    self.stamp = f.stamp;
                }
                ctx.request_repaint();
            }
            None => {}
        }
    }

    /// Files dragged onto the page: a hint while they hover; dropped, a Markdown file is opened
    /// and images are inserted at the cursor as `![name](path)`.
    fn drops(&mut self, ui: &mut egui::Ui, p: &Palette, ctx: &egui::Context, full: egui::Rect, now: f64) {
        let (hovering, dropped, pos) = ctx.input(|i| (!i.raw.hovered_files.is_empty(), i.raw.dropped_files.iter().map(|f| f.path().to_path_buf()).filter(|p| !p.as_os_str().is_empty()).collect::<Vec<_>>(), i.pointer.latest_pos()));
        let inside = pos.is_none_or(|q| full.contains(q));
        if hovering && inside && self.confirm.is_none() {
            let r = full.shrink(6.0);
            ui.painter().rect_filled(r, 10.0, p.bg.gamma_multiply(0.92));
            ui.painter().rect(r, 10.0, kit::accent_bg(p), Stroke::new(1.5, p.accent), egui::StrokeKind::Inside);
            ui.painter().text(r.center(), egui::Align2::CENTER_CENTER, t("Thả tệp .md để mở, ảnh để chèn vào vị trí con trỏ"), egui::FontId::proportional(15.0), p.accent);
        }
        if dropped.is_empty() || !inside || self.confirm.is_some() {
            return;
        }
        if let Some(md) = dropped.iter().find(|f| is_markdown_path(f)) {
            self.request(ctx, Pending::OpenPath(md.clone()));
            return;
        }
        let imgs: Vec<PathBuf> = dropped.into_iter().filter(|f| is_image_path(f)).collect();
        if imgs.is_empty() {
            kit::toast(ctx, kit::Kind::Info, t("Chỉ thả được tệp .md hoặc ảnh"));
            return;
        }
        self.insert_images(ctx, &imgs, now);
    }

    /// The scroll offsets of the two panes that go together: the headings, in the editor and in
    /// the preview.
    fn sync_points(&self) -> Vec<(f32, f32)> {
        let Some(g) = &self.last_galley else { return vec![(0.0, 0.0), (self.ed_max, self.pv_max)] };
        let tops = crate::preview::heading_tops(&self.text);
        let mut heads = self.heads.iter();
        let pairs: Vec<(f32, f32)> = tops
            .iter()
            .filter_map(|(slug, y)| {
                // Both lists are in document order: each search goes on from the last hit.
                let h = heads.clone().position(|h| h.slug == *slug).and_then(|i| heads.nth(i))?;
                Some((g.pos_from_cursor(egui::text::CCursor::new(h.at)).top() + ED_TOP, PV_TOP + y))
            })
            .collect();
        sync_points(&pairs, (self.ed_max, self.pv_max))
    }

    /// Follows one pane's scrolling in the other: heading by heading, and by the share of the
    /// section scrolled past between two of them.
    fn sync_scroll(&mut self, ctx: &egui::Context, now: f64, forced_ed: bool, forced_pv: bool) {
        let (ed, pv) = (self.ed_off, self.pv_off);
        let last = ctx.data(|d| d.get_temp::<(f32, f32)>(egui::Id::NULL.with("tb-md-last-off"))).unwrap_or((ed, pv));
        ctx.data_mut(|d| d.insert_temp(egui::Id::NULL.with("tb-md-last-off"), (ed, pv)));
        if !self.sync || now < self.no_sync_until {
            return;
        }
        let ed_moved = (ed - last.0).abs() > 0.5 && !forced_ed;
        let pv_moved = (pv - last.1).abs() > 0.5 && !forced_pv;
        if ed_moved {
            let y = sync_map(ed, &self.sync_points());
            if (y - pv).abs() > 0.5 {
                self.force_pv = Some(y);
                ctx.request_repaint();
            }
        } else if pv_moved {
            let back: Vec<(f32, f32)> = self.sync_points().iter().map(|&(a, b)| (b, a)).collect();
            let y = sync_map(pv, &back);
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
        if ctx.input_mut(|i| i.consume_shortcut(&sc(Modifiers::COMMAND, Key::F))) {
            self.open_find(ctx, false, now);
        }
        if ctx.input_mut(|i| i.consume_shortcut(&sc(Modifiers::COMMAND, Key::H))) {
            self.open_find(ctx, true, now);
        }
        if self.find.open {
            if ctx.input_mut(|i| i.consume_shortcut(&sc(Modifiers::SHIFT, Key::F3))) {
                self.find_step(ctx, false);
            } else if ctx.input_mut(|i| i.consume_shortcut(&sc(Modifiers::NONE, Key::F3))) {
                self.find_step(ctx, true);
            }
        }
        let focused = ctx.memory(|m| m.has_focus(Self::editor_id()));
        if !focused {
            return;
        }
        if self.find.open && ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape)) {
            self.close_find();
        }
        // Enter continues lists and quotes, Tab / Shift+Tab nest list items: only when nothing
        // else was typed this frame (the edit is made on the text as it is before the TextEdit
        // sees the other keys) and no IME composition is going on.
        let typing = ctx.input(|i| i.events.iter().any(|e| matches!(e, egui::Event::Text(_) | egui::Event::Ime(_))));
        if !typing {
            if ctx.input(|i| i.key_pressed(Key::Enter) && i.modifiers.is_none()) {
                if let Some(e) = enter_list(&self.text, self.sel).or_else(|| enter_fence(&self.text, self.sel)) {
                    ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Enter));
                    self.apply(ctx, e, now);
                }
            }
            let tab = ctx.input(|i| i.key_pressed(Key::Tab).then_some(i.modifiers));
            if let Some(m) = tab.filter(|m| !m.command && !m.alt) {
                if let Some(e) = indent_lines(&self.text, self.sel, m.shift) {
                    ctx.input_mut(|i| i.consume_key(m, Key::Tab));
                    if e.text != self.text {
                        self.apply(ctx, e, now);
                    }
                }
            }
        }
        let pasted = ctx.input(|i| i.events.iter().find_map(|e| if let egui::Event::Paste(s) = e { Some(s.clone()) } else { None }));
        if let Some(s) = pasted {
            let link = paste_link(&self.text, self.sel, &s);
            let table = if link.is_none() { paste_table(&self.text, self.sel, &s) } else { None };
            if table.is_some() {
                kit::toast(ctx, kit::Kind::Info, t("Đã dán các ô thành bảng Markdown (dán vào khối mã để giữ nguyên)"));
            }
            if let Some(e) = link.or(table) {
                ctx.input_mut(|i| i.events.retain(|e| !matches!(e, egui::Event::Paste(_))));
                self.apply(ctx, e, now);
            }
        }
        // egui sends a picture only when the clipboard holds no text.
        let picture = ctx.input_mut(|i| {
            let at = i.events.iter().position(|e| matches!(e, egui::Event::PasteImage(_)))?;
            if let egui::Event::PasteImage(img) = i.events.remove(at) { Some(img) } else { None }
        });
        if let Some(img) = picture {
            self.paste_image(ctx, img);
        }
        // `*`, `_`, `` ` ``, `~`, `"`, `(`, `[` typed over a selection go around it: only when it
        // is the one thing typed this frame and nothing moved the cursor first.
        let typed = ctx.input(|i| {
            let mut texts = i.events.iter().filter_map(|e| if let egui::Event::Text(s) = e { Some(s.as_str()) } else { None });
            let one = texts.next().map(str::to_string);
            let busy = texts.next().is_some()
                || i.events.iter().any(|e| match e {
                    egui::Event::Ime(_) | egui::Event::Paste(_) | egui::Event::Cut | egui::Event::Copy => true,
                    egui::Event::Key { key, pressed: true, .. } => matches!(key, Key::ArrowLeft | Key::ArrowRight | Key::ArrowUp | Key::ArrowDown | Key::Home | Key::End | Key::PageUp | Key::PageDown | Key::Backspace | Key::Delete | Key::Enter | Key::Tab | Key::A),
                    _ => false,
                });
            one.filter(|_| !busy)
        });
        if let Some(e) = typed.and_then(|s| wrap_typed(&self.text, self.sel, &s)) {
            ctx.input_mut(|i| i.events.retain(|e| !matches!(e, egui::Event::Text(_))));
            self.apply(ctx, e, now);
        }
        // Ctrl+Enter checks / unchecks the task boxes of the selected lines (makes them tasks
        // first when they are not).
        if ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::Enter)) {
            let e = check_tasks(&self.text, self.sel).unwrap_or_else(|| toggle_lines(&self.text, self.sel, LineKind::Task));
            if e.text != self.text {
                self.apply(ctx, e, now);
            }
        }
        // Alt+Shift+Up / Down copy the selected lines (before plain Alt, which would match too).
        for (key, up) in [(Key::ArrowUp, true), (Key::ArrowDown, false)] {
            if ctx.input_mut(|i| i.consume_key(Modifiers::ALT | Modifiers::SHIFT, key)) {
                let e = duplicate_lines(&self.text, self.sel, up);
                self.apply(ctx, e, now);
            }
        }
        // Alt+Up / Alt+Down move the selected lines.
        for (key, up) in [(Key::ArrowUp, true), (Key::ArrowDown, false)] {
            if ctx.input_mut(|i| i.consume_key(Modifiers::ALT, key)) {
                if let Some(e) = move_lines(&self.text, self.sel, up) {
                    self.apply(ctx, e, now);
                }
            }
        }
        // Ctrl+Shift+K deletes the selected lines (before Ctrl+K, which would match it too).
        if ctx.input_mut(|i| i.consume_shortcut(&sc(cs, Key::K))) {
            if let Some(e) = delete_lines(&self.text, self.sel) {
                self.apply(ctx, e, now);
            }
        }
        let keys: [(Modifiers, Key, Fmt); 8] = [
            (Modifiers::COMMAND, Key::B, Fmt::Bold),
            (Modifiers::COMMAND, Key::I, Fmt::Italic),
            (Modifiers::COMMAND, Key::K, Fmt::Link),
            (Modifiers::COMMAND, Key::E, Fmt::Code),
            (cs, Key::X, Fmt::Strike),
            (cs, Key::L, Fmt::Line(LineKind::Task)),
            (cs, Key::Num8, Fmt::Line(LineKind::Bullet)),
            (cs, Key::T, Fmt::TidyTable),
        ];
        for (m, k, f) in keys {
            if ctx.input_mut(|i| i.consume_shortcut(&sc(m, k))) {
                self.format(ctx, f, now);
            }
        }
    }

    // ---------- find and replace ----------

    fn open_find(&mut self, ctx: &egui::Context, replace: bool, now: f64) {
        self.find.open = true;
        self.find.replace = replace;
        self.find.focus = true;
        self.find.key = None;
        // The selection (one line, not too long) becomes the query.
        let (a, b) = self.sel;
        if b > a && b - a <= 200 {
            let (ba, bb) = (char_to_byte(&self.text, a), char_to_byte(&self.text, b));
            let s = &self.text[ba..bb];
            if !s.contains('\n') {
                self.find.query = s.to_string();
            }
        }
        if self.view == View::Preview {
            self.view = View::Split;
            self.dirty_at = Some(now);
        }
        ctx.request_repaint();
    }

    fn close_find(&mut self) {
        self.find.open = false;
        self.find.key = None;
        self.find.matches.clear();
    }

    /// Puts the editor's selection on `sel` (without taking the focus) and scrolls it into view.
    fn select_range(&mut self, ctx: &egui::Context, sel: (usize, usize)) {
        self.sel = sel;
        let id = Self::editor_id();
        let mut st = egui::TextEdit::load_state(ctx, id).unwrap_or_default();
        st.cursor.set_char_range(Some(egui::text::CCursorRange::two(egui::text::CCursor::new(sel.0), egui::text::CCursor::new(sel.1))));
        st.store(ctx, id);
        if let Some(g) = &self.last_galley {
            let y = g.pos_from_cursor(egui::text::CCursor::new(sel.0)).top() + ED_TOP;
            if y < self.ed_off || y + 24.0 > self.ed_off + self.ed_view_h {
                self.force_ed = Some((y - self.ed_view_h / 3.0).max(0.0));
            }
        }
        ctx.request_repaint();
    }

    fn find_step(&mut self, ctx: &egui::Context, forward: bool) {
        self.find.refresh(&self.text, self.gen);
        if let Some(i) = next_match(&self.find.matches, self.sel, forward) {
            let m = self.find.matches[i];
            self.select_range(ctx, m);
        }
    }

    fn replace_current(&mut self, ctx: &egui::Context, now: f64) {
        let f = &self.find;
        match replace_one(&self.text, self.sel, &f.query, &f.repl, f.case) {
            Some(e) => {
                if e.text != self.text {
                    self.text = e.text;
                    self.changed(now);
                }
                self.select_range(ctx, e.sel);
            }
            None => kit::toast(ctx, kit::Kind::Info, t("Không có kết quả")),
        }
    }

    fn replace_every(&mut self, ctx: &egui::Context, now: f64) {
        let (out, n) = replace_all(&self.text, &self.find.query, &self.find.repl, self.find.case);
        if n == 0 {
            kit::toast(ctx, kit::Kind::Info, t("Không có kết quả"));
            return;
        }
        self.text = out;
        let c = self.sel.0.min(self.text.chars().count());
        self.select_range(ctx, (c, c));
        self.changed(now);
        kit::toast(ctx, kit::Kind::Ok, tf(format!("Đã thay {n} chỗ")));
    }

    fn find_bar(&mut self, ui: &mut egui::Ui, p: &Palette, ctx: &egui::Context, now: f64, bleed: f32) {
        #[derive(PartialEq)]
        enum Act {
            Next,
            Prev,
            Typed,
            One,
            All,
            Close,
        }
        let mut act: Option<Act> = None;
        self.find.refresh(&self.text, self.gen);
        let n = self.find.matches.len();
        let cur = self.find.matches.iter().position(|m| *m == self.sel);
        let bar = egui::Frame::new().fill(p.bg2).inner_margin(egui::Margin::symmetric(8, 4)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing = egui::vec2(4.0, 4.0);
            // The controls after the query take 240 px: the field gets the rest, and on a very
            // narrow pane they wrap under it instead of being cut off at the right edge.
            let avail = ui.available_width();
            // Tight: the count gives up some of its room first.
            let count_w = (avail - 248.0).clamp(60.0, 96.0);
            let w = (avail - 148.0 - count_w).clamp(100.0, 320.0);
            let enter = |ui: &egui::Ui, r: &egui::Response| r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            let escape = |ui: &egui::Ui, r: &egui::Response| r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Escape));
            ui.horizontal_wrapped(|ui| {
                let qid = egui::Id::NULL.with("tb-md-find-q");
                let r = ui.add_sized([w, 30.0], egui::TextEdit::singleline(&mut self.find.query).align(egui::Align2::LEFT_CENTER).id(qid).hint_text(t("Tìm…")));
                if self.find.focus {
                    self.find.focus = false;
                    r.request_focus();
                    let mut st = egui::TextEdit::load_state(ctx, qid).unwrap_or_default();
                    let len = self.find.query.chars().count();
                    st.cursor.set_char_range(Some(egui::text::CCursorRange::two(egui::text::CCursor::new(0), egui::text::CCursor::new(len))));
                    st.store(ctx, qid);
                }
                if r.changed() {
                    act = Some(Act::Typed);
                }
                if enter(ui, &r) {
                    act = Some(if ui.input(|i| i.modifiers.shift) { Act::Prev } else { Act::Next });
                    r.request_focus();
                }
                if escape(ui, &r) {
                    act = Some(Act::Close);
                }
                let (txt, col) = if self.find.query.is_empty() {
                    (String::new(), p.fg3)
                } else if n == 0 {
                    (t("Không có kết quả").to_string(), kit::bad_text(p))
                } else if let Some(i) = cur {
                    (format!("{}/{n}", i + 1), p.fg2)
                } else {
                    (tf(format!("{n} kết quả")).to_string(), p.fg2)
                };
                let (lr, _) = ui.allocate_exact_size(egui::vec2(count_w, 30.0), Sense::hover());
                let shown = kit::elide(ui, &txt, lr.width() - 4.0, 11.5);
                if shown != txt {
                    ui.interact(lr, egui::Id::NULL.with("tb-md-find-n"), Sense::hover()).on_hover_text(&txt);
                }
                ui.painter().text(lr.left_center() + egui::vec2(4.0, 0.0), egui::Align2::LEFT_CENTER, shown, egui::FontId::proportional(11.5), col);
                if kit::icon_btn(ui, p, "chevron-up", t("Kết quả trước (Shift+Enter, Shift+F3)")).clicked() {
                    act = Some(Act::Prev);
                }
                if kit::icon_btn(ui, p, "chevron-down", t("Kết quả sau (Enter, F3)")).clicked() {
                    act = Some(Act::Next);
                }
                if text_toggle(ui, p, "Aa", t("Phân biệt chữ hoa/thường"), self.find.case).clicked() {
                    self.find.case = !self.find.case;
                    self.dirty_at = Some(now);
                    act = Some(Act::Typed);
                }
                if kit::icon_btn_on(ui, p, "swap", t("Thay thế (Ctrl+H)"), self.find.replace).clicked() {
                    self.find.replace = !self.find.replace;
                }
                if kit::icon_btn(ui, p, "x", t("Đóng (Esc)")).clicked() {
                    act = Some(Act::Close);
                }
            });
            if self.find.replace {
                ui.horizontal_wrapped(|ui| {
                    let r = ui.add_sized([w, 30.0], egui::TextEdit::singleline(&mut self.find.repl).align(egui::Align2::LEFT_CENTER).id(egui::Id::NULL.with("tb-md-find-r")).hint_text(t("Thay bằng…")));
                    if enter(ui, &r) {
                        act = Some(Act::One);
                        r.request_focus();
                    }
                    if escape(ui, &r) {
                        act = Some(Act::Close);
                    }
                    let can = n > 0;
                    let why = t("Không có kết quả để thay");
                    if ui.add_enabled(can, egui::Button::new(t("Thay")).min_size(egui::vec2(0.0, 30.0))).on_hover_text(t("Thay kết quả đang chọn rồi sang kết quả sau (Enter)")).on_disabled_hover_text(why).clicked() {
                        act = Some(Act::One);
                    }
                    if ui.add_enabled(can, egui::Button::new(t("Thay tất cả")).min_size(egui::vec2(0.0, 30.0))).on_disabled_hover_text(why).clicked() {
                        act = Some(Act::All);
                    }
                });
            }
        });
        bar_edge(ui, p, bar.response.rect, bleed);
        match act {
            Some(Act::Next) => self.find_step(ctx, true),
            Some(Act::Prev) => self.find_step(ctx, false),
            Some(Act::Typed) => {
                // Jump to the first match at or after the cursor as the query is typed.
                self.find.refresh(&self.text, self.gen);
                let at = (self.sel.0, self.sel.0);
                if let Some(i) = next_match(&self.find.matches, at, true) {
                    let m = self.find.matches[i];
                    self.select_range(ctx, m);
                }
            }
            Some(Act::One) => self.replace_current(ctx, now),
            Some(Act::All) => self.replace_every(ctx, now),
            Some(Act::Close) => {
                self.close_find();
                ctx.memory_mut(|m| m.request_focus(Self::editor_id()));
            }
            None => {}
        }
    }

    fn copy_html(&mut self, ctx: &egui::Context) {
        if self.text.trim().is_empty() {
            kit::toast(ctx, kit::Kind::Info, t("Chưa có nội dung để sao chép"));
            return;
        }
        ctx.copy_text(clean_html(&html_body(&self.text)));
        kit::toast(ctx, kit::Kind::Ok, t("Đã sao chép HTML"));
    }

    /// Test switch: opens the menu of `button` when it is the one asked for.
    fn demo_open(&mut self, ctx: &egui::Context, key: &str, button: &egui::Response) {
        if self.demo.as_deref() == Some(key) {
            self.demo = None;
            egui::Popup::open_id(ctx, egui::Popup::default_response_id(button));
        }
    }

    /// Links found broken by the last check, when the text has not changed since.
    fn bad_links(&self) -> usize {
        let dir = self.path.as_deref().and_then(Path::parent);
        self.links.as_ref().filter(|(g, d, _)| *g == self.gen && d.as_deref() == dir).map_or(0, |l| l.2.bad.len())
    }

    /// The Tools menu: scroll sync, the word goal and the link check, each with its name. Returns
    /// the char range of a broken link that was clicked.
    fn tools_menu(&mut self, ui: &mut egui::Ui, p: &Palette, now: f64, can_sync: bool) -> Option<(usize, usize)> {
        ui.set_width(360.0);
        let r = ui.add_enabled(can_sync, egui::Checkbox::new(&mut self.sync, t("Cuộn đồng bộ hai khung"))).on_disabled_hover_text(t("Chỉ có tác dụng khi xem chia đôi"));
        if r.changed() {
            self.dirty_at = Some(now);
        }
        ui.separator();
        ui.label(RichText::new(t("Mục tiêu số từ")).family(crate::theme::semibold()));
        ui.add_space(4.0);
        let mut g = self.goal;
        ui.horizontal(|ui| {
            // Fields and buttons with their frames: a menu's own style takes them off.
            ui.reset_style();
            ui.spacing_mut().item_spacing.x = 6.0;
            ui.add_sized([88.0, 30.0], egui::DragValue::new(&mut g).range(0..=1_000_000).speed(10.0).suffix(t(" từ")));
            for n in [300u32, 500, 1000, 2000] {
                if ui.add(egui::Button::new(n.to_string()).selected(g == n).min_size(egui::vec2(0.0, 30.0))).clicked() {
                    g = n;
                }
            }
            if ui.add_enabled(g > 0, egui::Button::new(t("Tắt")).min_size(egui::vec2(0.0, 30.0))).clicked() {
                g = 0;
            }
        });
        if g != self.goal {
            self.goal = g;
            self.dirty_at = Some(now);
        }
        ui.label(RichText::new(t("Tiến độ hiện ở thanh trạng thái; 0 = tắt.")).size(11.5).color(p.fg3));
        ui.separator();
        self.links_section(ui, p)
    }

    /// The link check: broken `#anchors` and missing files, each a button that selects the link in
    /// the editor (its char range is returned). It runs when the menu opens, again only after the
    /// text changes.
    fn links_section(&mut self, ui: &mut egui::Ui, p: &Palette) -> Option<(usize, usize)> {
        let dir = self.path.as_ref().and_then(|x| x.parent().map(Path::to_path_buf));
        let (text, gen, cache) = (&self.text, self.gen, &mut self.links);
        let mut go = None;
        if !cache.as_ref().is_some_and(|(g, d, _)| *g == gen && *d == dir) {
            *cache = Some((gen, dir.clone(), check_links(text, dir.as_deref(), Path::exists)));
        }
        let Some((_, _, rep)) = cache.as_ref() else { return None };
        ui.label(RichText::new(t("Kiểm tra liên kết")).family(crate::theme::semibold()));
        ui.add_space(4.0);
        let summary = if rep.bad.is_empty() {
            (tf(format!("Không có liên kết hỏng ({n} liên kết đã kiểm tra)", n = rep.checked)), kit::ok_text(p))
        } else {
            (tf(format!("{bad} liên kết hỏng / {n} đã kiểm tra", bad = rep.bad.len(), n = rep.checked)), kit::bad_text(p))
        };
        ui.label(RichText::new(summary.0).size(12.5).color(summary.1));
        if rep.unchecked > 0 {
            ui.label(RichText::new(tf(format!("{n} đường dẫn tương đối chưa kiểm tra được: lưu tài liệu thành tệp trước", n = rep.unchecked))).size(11.5).color(p.fg3));
        }
        if rep.bad.is_empty() {
            return None;
        }
        ui.add_space(4.0);
        egui::ScrollArea::vertical().max_height(220.0).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 2.0;
            for l in &rep.bad {
                let why = match l.problem {
                    LinkProblem::NoAnchor => t("không có tiêu đề này"),
                    LinkProblem::NoFile => t("không tìm thấy tệp"),
                };
                let line = tf(format!("Dòng {line}: {target} ({why})", line = l.line, target = l.target));
                let shown = kit::elide(ui, &line, ui.available_width() - 12.0, 13.0);
                let r = ui.add(egui::Button::new(RichText::new(shown).size(13.0)).frame(false).min_size(egui::vec2(ui.available_width(), 26.0)));
                if r.on_hover_text(format!("{}\n{}", l.target, t("Bấm để chọn liên kết trong khung soạn thảo"))).clicked() {
                    go = Some(l.range);
                }
            }
        });
        if go.is_some() {
            egui::Popup::close_all(ui.ctx());
        }
        go
    }

    fn toolbar(&mut self, ui: &mut egui::Ui, p: &Palette, ctx: &egui::Context, narrow: bool, now: f64) {
        let wide_toc = ui.available_width() >= TOC_MIN;
        kit::toolbar_frame(p).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = egui::vec2(6.0, 4.0);
                let items: Vec<(View, &str)> = if narrow { vec![(View::Editor, t("Soạn")), (View::Preview, t("Xem trước"))] } else { vec![(View::Editor, t("Soạn")), (View::Split, t("Chia đôi")), (View::Preview, t("Xem trước"))] };
                // Names go on the buttons as far as the row has room, first on those whose icon
                // says the least.
                let names = [t("Công cụ"), t("Mục lục"), t("Xuất"), t("Lưu"), t("Mở"), t("Mới"), t("Gần đây"), t("Sao chép HTML")];
                let seg_w = 6.0 + items.iter().map(|(_, s)| ui.fonts_mut(|f| f.layout_no_wrap(s.to_string(), egui::FontId::new(12.5, crate::theme::semibold()), p.fg).size().x) + 22.0).sum::<f32>();
                // Eight buttons (three with an arrow), the keyboard button, the divider, ten gaps,
                // and the spinner that comes and goes.
                let bare = 9.0 * 30.0 + 3.0 * CARET_W + 13.0 + seg_w + 10.0 * 6.0 + 20.0;
                let extra: Vec<f32> = names.iter().map(|s| btn_width(ui, s) - 30.0).collect();
                let fits = fit_labels(&extra, ui.available_width() - bare);
                let name = |i: usize| if fits[i] { names[i] } else { "" };

                if tool_btn(ui, p, "new-file", name(5), t("Tài liệu mới"), false, false).clicked() {
                    self.request(ctx, Pending::New);
                }
                if tool_btn(ui, p, "folder", name(4), t("Mở tệp .md (Ctrl+O)"), false, false).clicked() {
                    self.request(ctx, Pending::Open);
                }
                let rb = tool_btn(ui, p, "history", name(6), t("Tệp gần đây"), true, false);
                self.demo_open(ctx, "recent", &rb);
                let mut pick: Option<PathBuf> = None;
                let mut clear = false;
                egui::Popup::menu(&rb).show(|ui| {
                    ui.set_width(320.0);
                    ui.spacing_mut().item_spacing.y = 0.0;
                    if self.recent.is_empty() {
                        ui.label(RichText::new(t("Chưa có tệp gần đây")).color(p.fg3));
                        return;
                    }
                    for r in &self.recent {
                        // The folder tells files of the same name (README.md) apart.
                        let dir = r.parent().and_then(Path::file_name).map(|d| d.to_string_lossy().into_owned()).unwrap_or_default();
                        let dir = kit::elide(ui, &dir, 110.0, 11.5);
                        if menu_row(ui, p, "file", None, &file_name(r), &dir).on_hover_text(r.to_string_lossy()).clicked() {
                            pick = Some(r.clone());
                        }
                    }
                    ui.separator();
                    if menu_row(ui, p, "trash", None, t("Xóa danh sách"), "").clicked() {
                        clear = true;
                    }
                });
                if clear {
                    self.recent.clear();
                    self.dirty_at = Some(now);
                }
                if let Some(r) = pick {
                    self.request(ctx, Pending::OpenPath(r));
                }
                let save = tool_btn(ui, p, "save", name(3), t("Lưu (Ctrl+S); chuột phải: Lưu thành… (Ctrl+Shift+S)"), false, false);
                if save.clicked() {
                    self.save(ctx, false);
                }
                save.context_menu(|ui| {
                    if ui.button(t("Lưu thành…")).clicked() {
                        self.save(ctx, true);
                        ui.close();
                    }
                });
                if self.busy && !self.in_dialog {
                    kit::spinner(ui, 14.0, p.fg3);
                }
                kit::tb_sep(ui, p);
                let mut v = self.view;
                if narrow && v == View::Split {
                    v = View::Editor;
                }
                if kit::seg(ui, p, &mut v, &items) {
                    self.view = v;
                    self.dirty_at = Some(now);
                }
                if wide_toc {
                    let tip = if self.heads.is_empty() { t("Chưa có tiêu đề nào để làm mục lục") } else { t("Mục lục") };
                    if tool_btn(ui, p, "list", name(1), tip, false, self.show_toc && !self.heads.is_empty()).clicked() {
                        self.show_toc = !self.show_toc;
                        self.dirty_at = Some(now);
                    }
                } else {
                    // No room for the panel: the same list as a menu.
                    let b = tool_btn(ui, p, "list", name(1), t("Mục lục"), false, false);
                    self.demo_open(ctx, "toc", &b);
                    egui::Popup::menu(&b).width(280.0).show(|ui| {
                        ui.set_width(280.0);
                        if self.heads.is_empty() {
                            ui.label(RichText::new(t("Chưa có tiêu đề nào để làm mục lục")).color(p.fg3));
                            return;
                        }
                        // Title row 50 px, 28 px a heading, scrolling when there are many.
                        ui.set_max_height((50.0 + 28.0 * self.heads.len() as f32).min(380.0));
                        let view = if v == View::Split { View::Editor } else { v };
                        self.toc_ui(ui, p, ctx, view, now);
                    });
                }
                let bad = self.bad_links();
                let tip = if bad > 0 { tf(format!("Kiểm tra liên kết: {bad} liên kết hỏng")).to_string() } else { t("Cuộn đồng bộ, mục tiêu số từ, kiểm tra liên kết").to_string() };
                let tools = tool_btn(ui, p, "sliders", name(0), &tip, true, bad > 0);
                self.demo_open(ctx, "tools", &tools);
                let mut go = None;
                let can_sync = !narrow && self.view == View::Split;
                egui::Popup::menu(&tools).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).show(|ui| go = self.tools_menu(ui, p, now, can_sync));
                if let Some(at) = go {
                    if self.view == View::Preview {
                        self.view = View::Split;
                        self.dirty_at = Some(now);
                    }
                    self.select_range(ctx, at);
                    ctx.memory_mut(|m| m.request_focus(Self::editor_id()));
                }

                // The rest sits at the right end (on the next row when even the icons do not fit).
                let shown = |i: usize| if fits[i] { btn_width(ui, names[i]) } else { 30.0 };
                let rest = shown(2) + CARET_W + 30.0 + 6.0;
                let left = ui.available_rect_before_wrap().width() - 1.0;
                // Copy is in the Export menu too: its button goes first when the row is full.
                let copy = left >= rest + 6.0 + shown(7) || left < rest;
                let right = if copy { rest + 6.0 + shown(7) } else { rest };
                if left < right {
                    ui.end_row();
                }
                let spare = ui.available_rect_before_wrap().width() - right - 1.0;
                if spare > 0.0 {
                    ui.add_space(spare);
                }
                if copy && tool_btn(ui, p, "copy", name(7), t("Sao chép HTML (Ctrl+Shift+C)"), false, false).clicked() {
                    self.copy_html(ctx);
                }
                let ex = tool_btn(ui, p, "download", name(2), t("Xuất HTML, bản để in, hoặc lưu thành tệp khác"), true, false);
                self.demo_open(ctx, "export", &ex);
                egui::Popup::menu(&ex).show(|ui| {
                    ui.set_width(270.0);
                    ui.spacing_mut().item_spacing.y = 0.0;
                    if menu_row(ui, p, "globe", None, t("Xuất HTML…"), "").on_hover_text(t("Trang web một tệp, có nền sáng và tối; ảnh trên máy và sơ đồ Mermaid nằm luôn trong tệp")).clicked() {
                        self.export_html(ctx, false);
                    }
                    if menu_row(ui, p, "file", None, t("Xuất HTML để in…"), "").on_hover_text(t("Nền trắng chữ đen, lề trang, hiện địa chỉ liên kết; mở bằng trình duyệt rồi in (Ctrl+P)")).clicked() {
                        self.export_html(ctx, true);
                    }
                    if menu_row(ui, p, "copy", None, t("Sao chép HTML"), "Ctrl+Shift+C").clicked() {
                        self.copy_html(ctx);
                    }
                    ui.separator();
                    if menu_row(ui, p, "save", None, t("Lưu thành…"), "Ctrl+Shift+S").clicked() {
                        self.save(ctx, true);
                    }
                });
                tool_btn(ui, p, "keyboard", "", &shortcuts_help(), false, false);
            });
        });
    }

    /// `bleed`: how far the bar goes on past the pane's right edge, to meet the split line.
    fn format_bar(&mut self, ui: &mut egui::Ui, p: &Palette, ctx: &egui::Context, now: f64, bleed: f32) {
        let mut pick: Option<Fmt> = None;
        let mut image = false;
        let bar = egui::Frame::new().fill(p.bg2).inner_margin(egui::Margin::symmetric(8, 4)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = egui::vec2(4.0, 4.0);
                // With names when the whole row has room for them, else signs with tooltips; the
                // menus always say what they are.
                let text_w = |ui: &egui::Ui, s: &str| btn_width(ui, s) - 22.0;
                let (head, list, num, task, insert) = (t("Cấp tiêu đề"), t("Danh sách"), t("1. Đánh số"), t("Việc"), t("Chèn"));
                let full = text_w(ui, head) + CARET_W + 5.0 * 30.0 + 13.0 + btn_width(ui, list) + text_w(ui, num) + btn_width(ui, task) + text_w(ui, insert) + CARET_W + 10.0 * 4.0;
                let wide = ui.available_width() >= full + 1.0;
                // Not even room for the signs: the three lists go into the Insert menu, rather than
                // two buttons onto a row of their own.
                let bare = text_w(ui, "H") + CARET_W + 8.0 * 30.0 + 13.0 + text_w(ui, insert) + CARET_W + 10.0 * 4.0;
                let lists = ui.available_width() >= bare + 1.0;
                let name = |s: &'static str, short: &'static str| if wide { s } else { short };

                let hb = tool_btn(ui, p, "", name(head, "H"), t("Tiêu đề: chọn cấp 1–6 hoặc văn bản thường"), true, false);
                self.demo_open(ctx, "heading", &hb);
                egui::Popup::menu(&hb).show(|ui| {
                    ui.set_min_width(180.0);
                    for lv in 1..=6u8 {
                        let size = [19.0, 17.0, 15.5, 14.5, 13.5, 13.0][lv as usize - 1];
                        if ui.button(RichText::new(tf(format!("Tiêu đề {lv}"))).size(size).family(crate::theme::semibold())).clicked() {
                            pick = Some(Fmt::Heading(lv));
                        }
                    }
                    ui.separator();
                    if ui.button(t("Văn bản thường")).clicked() {
                        pick = Some(Fmt::Heading(0));
                    }
                });
                // B, I and S look like what they do: the letter is drawn over an empty button. The
                // I is the monospace one, with serifs: a bare slanted stroke reads as a slash.
                let mut styled = |ui: &mut egui::Ui, letter: &str, tip: &str, f: Fmt| {
                    let r = tool_btn(ui, p, "", "", tip, false, false);
                    let family = match f {
                        Fmt::Bold => crate::theme::bold(),
                        Fmt::Italic => egui::FontFamily::Monospace,
                        _ => egui::FontFamily::Proportional,
                    };
                    let strike = if matches!(f, Fmt::Strike) { Stroke::new(1.0, p.fg) } else { Stroke::NONE };
                    let fmt = egui::TextFormat { font_id: egui::FontId::new(14.0, family), color: p.fg, italics: matches!(f, Fmt::Italic), strikethrough: strike, ..Default::default() };
                    let g = ui.fonts_mut(|x| x.layout_job(egui::text::LayoutJob::single_section(letter.to_string(), fmt)));
                    // Centred by the letter as drawn: the monospace row is taller than the others.
                    ui.painter().galley(r.rect.center() - g.mesh_bounds.center().to_vec2(), g, p.fg);
                    if r.clicked() {
                        pick = Some(f);
                    }
                };
                styled(ui, "B", t("Đậm (Ctrl+B)"), Fmt::Bold);
                styled(ui, "I", t("Nghiêng (Ctrl+I)"), Fmt::Italic);
                styled(ui, "S", t("Gạch ngang (Ctrl+Shift+X)"), Fmt::Strike);
                let mut b = |ui: &mut egui::Ui, icon: &str, label: &str, tip: &str, f: Fmt| {
                    if tool_btn(ui, p, icon, label, tip, false, false).clicked() {
                        pick = Some(f);
                    }
                };
                b(ui, "code", "", t("Mã (Ctrl+E): trong dòng hoặc khối"), Fmt::Code);
                b(ui, "link", "", t("Liên kết (Ctrl+K)"), Fmt::Link);
                kit::tb_sep(ui, p);
                if lists {
                    b(ui, "list", name(list, ""), t("Danh sách (Ctrl+Shift+8)"), Fmt::Line(LineKind::Bullet));
                    b(ui, "", name(num, "1."), t("Danh sách đánh số"), Fmt::Line(LineKind::Numbered));
                    b(ui, "check", name(task, ""), t("Danh sách việc (Ctrl+Shift+L)"), Fmt::Line(LineKind::Task));
                }
                let ib = tool_btn(ui, p, "", insert, t("Chèn ảnh, bảng, trích dẫn, khối ghi chú, chú thích…"), true, false);
                self.demo_open(ctx, "insert", &ib);
                egui::Popup::menu(&ib).show(|ui| {
                    ui.set_width(330.0);
                    ui.spacing_mut().item_spacing.y = 0.0;
                    if menu_row(ui, p, "image", None, t("Ảnh từ máy…"), "").on_hover_text(t("Cũng có thể dán ảnh chụp màn hình hoặc kéo thả tệp ảnh vào đây")).clicked() {
                        image = true;
                    }
                    if !lists {
                        for (icon, label, key, k) in [("list", list, "Ctrl+Shift+8", LineKind::Bullet), ("hash", t("Danh sách đánh số"), "", LineKind::Numbered), ("check", t("Danh sách việc"), "Ctrl+Shift+L", LineKind::Task)] {
                            if menu_row(ui, p, icon, None, label, key).clicked() {
                                pick = Some(Fmt::Line(k));
                            }
                        }
                    }
                    let tidy = (t("Căn thẳng bảng dưới con trỏ"), "Ctrl+Shift+T");
                    for (icon, label, key, f) in [
                        ("table", t("Bảng"), "", Fmt::Table),
                        ("sliders", tidy.0, tidy.1, Fmt::TidyTable),
                        ("text", t("Trích dẫn"), "", Fmt::Line(LineKind::Quote)),
                        ("code", t("Khối mã"), "", Fmt::CodeBlock),
                        ("note", t("Chú thích cuối trang"), "", Fmt::Footnote),
                        ("minus", t("Đường kẻ ngang"), "", Fmt::Rule),
                    ] {
                        if menu_row(ui, p, icon, None, label, key).clicked() {
                            pick = Some(f);
                        }
                    }
                    let has = !self.heads.is_empty();
                    let toc = ui.add_enabled(has, |ui: &mut egui::Ui| menu_row(ui, p, "list", None, t("Mục lục"), ""));
                    if toc.on_hover_text(t("Danh sách liên kết tới các tiêu đề, chèn ở vị trí con trỏ")).on_disabled_hover_text(t("Chưa có tiêu đề nào để làm mục lục")).clicked() {
                        pick = Some(Fmt::Toc);
                    }
                    ui.separator();
                    ui.horizontal(|ui| {
                        ui.add_space(8.0);
                        ui.label(RichText::new(t("Khối ghi chú")).size(11.5).color(p.fg3));
                    });
                    for kind in ["NOTE", "TIP", "IMPORTANT", "WARNING", "CAUTION"] {
                        let (color, icon, title) = crate::preview::callout_look(&kind.to_ascii_lowercase(), p);
                        if menu_row(ui, p, icon, Some(color), &title, "").clicked() {
                            pick = Some(Fmt::Callout(kind));
                        }
                    }
                });
            });
        });
        if let Some(f) = pick {
            self.format(ctx, f, now);
        }
        if image {
            self.pick_images(ctx);
        }
        bar_edge(ui, p, bar.response.rect, bleed);
    }

    fn editor_pane(&mut self, ui: &mut egui::Ui, p: &Palette, ctx: &egui::Context, now: f64, bleed: f32) {
        ui.spacing_mut().item_spacing.y = 0.0;
        self.format_bar(ui, p, ctx, now, bleed);
        if self.find.open {
            ui.add_space(1.0);
            self.find_bar(ui, p, ctx, now, bleed);
        }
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
        let hv = &mut self.hl_ver;
        let gen = self.gen;
        let mut first = true;
        let cache = &mut self.job;
        let find = if self.find.open && !self.find.query.is_empty() { Some((self.find.query.clone(), self.find.case, self.sel)) } else { None };
        let (mark_bg, mark_cur) = if dark {
            (Color32::from_rgba_unmultiplied(0x4a, 0x90, 0xe2, 70), Color32::from_rgba_unmultiplied(0xf2, 0xb8, 0x2e, 120))
        } else {
            (Color32::from_rgba_unmultiplied(0x4a, 0x90, 0xe2, 55), Color32::from_rgba_unmultiplied(0xf2, 0xb8, 0x2e, 150))
        };
        let mut layouter = |ui: &egui::Ui, buf: &dyn egui::TextBuffer, wrap: f32| -> Arc<egui::Galley> {
            let s = buf.as_str();
            // The first call of a frame sees the text at `gen`; later ones follow edits made
            // inside the TextEdit. The version stands for the text, so it is not hashed (a full
            // pass over a large document every frame).
            let ver = if std::mem::take(&mut first) { hv.at(gen) } else { hv.fresh() };
            let mut h = std::collections::hash_map::DefaultHasher::new();
            (ver, s.len(), dark, fg.to_array(), wrap.to_bits(), &find).hash(&mut h);
            let key = h.finish();
            if let Some((k, j)) = cache.as_ref() {
                if *k == key {
                    return ui.fonts_mut(|f| f.layout_job(j.clone()));
                }
            }
            let mut job = hl.get_versioned(ver, s, crate::syntax::Lang::Markdown, dark, fg, &font);
            job.wrap.max_width = wrap;
            if let Some((q, case, sel)) = &find {
                // Matches of the text being laid out (it can be newer than the last refresh).
                let m = find_all(s, q, *case);
                let cur = m.iter().position(|r| r == sel);
                mark_ranges(&mut job, &char_ranges_to_bytes(s, &m), cur, mark_bg, mark_cur);
            }
            *cache = Some((key, job.clone()));
            ui.fonts_mut(|f| f.layout_job(job))
        };
        let text = &mut self.text;
        let out = sa.show(ui, |ui| {
            egui::TextEdit::multiline(text)
                .id(id)
                // The margin is the frame's: with a frame given, egui ignores `.margin()`.
                .frame(egui::Frame::NONE.inner_margin(egui::Margin { left: 14, right: 10, top: ED_TOP as i8, bottom: 40 }))
                .lock_focus(true)
                .desired_width(f32::INFINITY)
                .min_size(egui::vec2(avail.x, avail.y))
                .hint_text(RichText::new(t("Gõ Markdown ở đây… (# Tiêu đề, **đậm**, - [ ] việc cần làm)")).color(p.fg3))
                .layouter(&mut layouter)
                .show(ui)
        });
        let te = out.inner;
        if te.response.response.changed() {
            self.changed(now);
        }
        self.hl_ver.settle(self.gen);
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
        self.ed_view_h = out.inner_rect.height();
        // Galley y at the top edge of the view.
        let top = out.inner_rect.top() - te.galley_pos.y;
        self.top_char = te.galley.cursor_from_pos(egui::vec2(0.0, top.max(0.0) + 4.0)).index.0;
        self.last_galley = Some(te.galley.clone());
    }

    fn preview_pane(&mut self, ui: &mut egui::Ui, p: &Palette, ctx: &egui::Context, now: f64) {
        ui.painter().rect_filled(ui.max_rect(), 0.0, p.bg);
        if self.text.trim().is_empty() {
            kit::empty_state(ui, p, "markdown", RichText::new(t("Chưa có nội dung")).size(15.0).family(crate::theme::semibold()).color(p.fg), t("Gõ Markdown ở khung soạn thảo, mở một tệp .md hoặc chèn tài liệu mẫu."), |ui| {
                kit::centered_row(ui, |ui| {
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
            egui::Frame::new().inner_margin(egui::Margin { left: 0, right: 0, top: PV_TOP as i8, bottom: 40 }).show(ui, |ui| {
                ui.set_width(ui.available_width());
                crate::preview::markdown_tasks(ui, text, &mut env);
            });
        });
        self.pv_off = out.state.clamped_offset().y;
        self.pv_max = (out.content_size.y - out.inner_rect.height()).max(0.0);
        if let Some(crate::preview::Click::Task(n)) = env.click {
            match toggle_task(&self.text, n) {
                Some(t2) => {
                    // Same length: the editor's selection stays valid.
                    self.text = t2;
                    self.changed(now);
                }
                None => kit::toast(ctx, kit::Kind::Info, t("Không tìm thấy việc này trong văn bản")),
            }
        } else if let Some(crate::preview::Click::Link(url)) = env.click {
            let lower = url.to_ascii_lowercase();
            if lower.starts_with("http://") || lower.starts_with("https://") || lower.starts_with("mailto:") {
                ctx.open_url(egui::OpenUrl::new_tab(&url));
            } else if is_markdown_path(Path::new(&url)) && Path::new(&url).is_absolute() && Path::new(&url).is_file() {
                // Absolute only: a relative link in an unsaved document would be looked up in the
                // app's working folder, not next to the document.
                // A link to another Markdown file opens it here (asking first about unsaved changes).
                self.request(ctx, Pending::OpenPath(PathBuf::from(&url)));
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
                // `elide` measures the regular weight; the top level is drawn a little wider.
                let shown = kit::elide(ui, &h.title, (rect.right() - x - 6.0) * if depth == 0.0 { 0.94 } else { 1.0 }, size);
                ui.painter().text(egui::pos2(x, rect.center().y), egui::Align2::LEFT_CENTER, shown, egui::FontId::new(size, family), color);
                if resp.hovered() {
                    ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
                }
                let resp = resp.on_hover_text(&h.title);
                if resp.clicked() {
                    go = Some(i);
                }
                // Right click: a link to this heading, to paste elsewhere in the document.
                resp.context_menu(|ui| {
                    let link = heading_link(h);
                    if ui.button(t("Sao chép liên kết tới tiêu đề")).on_hover_text(&link).clicked() {
                        ctx.copy_text(link);
                        kit::toast(ctx, kit::Kind::Info, t("Đã sao chép liên kết tới tiêu đề"));
                        ui.close();
                    }
                });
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
                self.force_ed = Some((y + ED_TOP - 8.0).max(0.0));
            }
            let mut st = egui::TextEdit::load_state(ctx, Self::editor_id()).unwrap_or_default();
            st.cursor.set_char_range(Some(egui::text::CCursorRange::one(egui::text::CCursor::new(h.at))));
            st.store(ctx, Self::editor_id());
            self.sel = (h.at, h.at);
        }
        if view != View::Editor {
            // The preview scrolls to the anchor on its next pass.
            crate::preview::goto_anchor(ctx, &h.slug);
        }
        ctx.request_repaint();
    }

    fn status(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let s = self.stats;
        let pct = goal_pct(s.words, self.goal);
        let words = match pct {
            Some(pc) => tf(format!("{}/{} từ ({pc}%)", s.words, self.goal)).to_string(),
            None => tf(format!("{} từ", s.words)).to_string(),
        };
        // (text, priority): on a narrow page the least useful counts go first (see `fit_items`).
        let mut left: Vec<(String, u8)> = vec![
            (words, 255),
            (tf(format!("{} ký tự", s.chars)).to_string(), 1),
            (tf(format!("{} dòng chữ", s.lines)).to_string(), 0),
            (if s.minutes == 0 { t("Đọc: 0 phút").to_string() } else { tf(format!("Đọc ~{} phút", s.minutes)).to_string() }, 2),
        ];
        if self.view != View::Preview {
            left.push((tf(format!("Dòng {}, cột {}", self.lc.0, self.lc.1)).to_string(), 5));
            if self.sel.1 > self.sel.0 {
                let key = (self.gen, self.sel);
                if key != self.sel_key {
                    let (a, b) = (char_to_byte(&self.text, self.sel.0), char_to_byte(&self.text, self.sel.1));
                    self.sel_words = count_words(&self.text[a..b]);
                    self.sel_key = key;
                }
                left.push((tf(format!("Đã chọn {} ký tự, {} từ", self.sel.1 - self.sel.0, self.sel_words)).to_string(), 4));
            }
        }
        let name = self.path.as_deref().map(file_name).unwrap_or_else(|| t("Chưa lưu thành tệp").to_string());
        // A long file name is cut so the counts on the left keep their room.
        let name = kit::elide(ui, &name, (ui.available_width() * 0.3).max(80.0), 11.5);
        let state = if self.modified() { t("● Có thay đổi") } else { t("Đã lưu") };
        let mut right: Vec<(String, u8)> = if self.path.is_some() || !self.text.is_empty() { vec![(name, 3), (state.to_string(), 255)] } else { vec![] };
        if self.crlf && self.path.is_some() {
            right.insert(0, ("CRLF".to_string(), 0));
        }
        // Items that do not fit are left out rather than drawn over each other.
        let n_left = left.len();
        let all: Vec<&(String, u8)> = left.iter().chain(&right).collect();
        let font = egui::FontId::proportional(11.5);
        let widths: Vec<f32> = all.iter().map(|(s, _)| ui.fonts_mut(|f| f.layout_no_wrap(s.clone(), font.clone(), p.fg2).size().x)).collect();
        let prio: Vec<u8> = all.iter().map(|(_, k)| *k).collect();
        let keep = fit_items(&widths, &prio, 16.0, ui.available_width() - 20.0);
        let pick = |items: &[(String, u8)], from: usize| items.iter().enumerate().filter(|(i, _)| keep[from + i]).map(|(_, (s, _))| s.clone()).collect::<Vec<_>>();
        let (left, right) = (pick(&left, 0), pick(&right, n_left));
        // An 18 px row and the bar's 3 px margins: the text sits in the middle of the 24 px.
        ui.spacing_mut().interact_size.y = 18.0;
        kit::status_bar(ui, p, &left, &right);
        if let Some(pc) = pct {
            // Goal progress: a 2 px bar along the top of the status bar.
            let r = ui.min_rect();
            let w = r.width() * pc as f32 / 100.0;
            let bar = egui::Rect::from_min_size(r.left_top(), egui::vec2(w, 2.0));
            ui.painter().rect_filled(bar, 0.0, if pc >= 100 { kit::GREEN } else { p.accent });
        }
    }

    fn confirm_ui(&mut self, ctx: &egui::Context, p: &Palette) {
        let Some(what) = self.confirm.clone() else { return };
        let mut close = false;
        let mut go = false;
        let mut save_first = false;
        let r = egui::Modal::new(egui::Id::NULL.with("tb-md-confirm"))
            .frame(egui::Frame::new().fill(p.bg).stroke(Stroke::new(1.0, p.border)).corner_radius(10).inner_margin(18))
            .show(ctx, |ui| {
                ui.set_width(400.0_f32.min(ctx.content_rect().width() - 60.0).max(220.0));
                let title = match what {
                    Pending::Reload => t("Tải lại tệp từ đĩa?"),
                    Pending::Overwrite => t("Ghi đè tệp đã bị sửa bên ngoài?"),
                    _ => t("Bỏ các thay đổi chưa lưu?"),
                };
                ui.label(RichText::new(title).family(crate::theme::semibold()).size(15.0));
                ui.add_space(6.0);
                let msg = match what {
                    Pending::New => t("Tài liệu hiện tại có thay đổi chưa lưu. Tạo tài liệu mới sẽ bỏ chúng."),
                    Pending::Open | Pending::OpenPath(_) => t("Tài liệu hiện tại có thay đổi chưa lưu. Mở tệp khác sẽ bỏ chúng."),
                    Pending::Loaded => t("Tài liệu đã thay đổi trong lúc chọn tệp. Mở tệp đã chọn sẽ bỏ các thay đổi chưa lưu."),
                    Pending::Reload => t("Bản trên đĩa sẽ thay cho bản đang soạn; các thay đổi chưa lưu ở đây sẽ mất."),
                    Pending::Overwrite => t("Tệp đã bị chương trình khác sửa sau khi mở hoặc lưu ở đây. Ghi đè sẽ làm mất các thay đổi đó."),
                };
                ui.add(egui::Label::new(RichText::new(msg).color(p.fg2)).wrap());
                ui.add_space(14.0);
                // Saving first makes no sense when the disk copy is what is in question.
                let can_save = !matches!(what, Pending::Reload | Pending::Overwrite);
                let go_label = match what {
                    Pending::Reload => t("Tải lại"),
                    Pending::Overwrite => t("Ghi đè"),
                    _ => t("Bỏ thay đổi"),
                };
                ui.horizontal(|ui| {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if kit::danger_btn(ui, p, "", go_label).clicked() {
                            go = true;
                        }
                        if can_save && kit::btn(ui, p, "save", t("Lưu trước")).clicked() {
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
            self.incoming = None;
            self.after_save = None;
        }
    }
}

pub(crate) fn file_name(p: &Path) -> String {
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

/// The width `kit::btn` gives a button with an icon and `label` (30 px for an icon alone).
fn btn_width(ui: &egui::Ui, label: &str) -> f32 {
    if label.is_empty() {
        return 30.0;
    }
    ui.fonts_mut(|f| f.layout_no_wrap(label.to_string(), egui::FontId::proportional(13.0), Color32::WHITE).size().x) + 15.0 + 7.0 + 24.0
}

/// Room the "opens a menu" arrow takes in a button.
const CARET_W: f32 = 14.0;

/// `kit::btn` with an optional arrow (`caret`: it opens a menu) and an accent look while `on`. `tip`
/// is its tooltip, and its name for screen readers when it shows no label.
fn tool_btn(ui: &mut egui::Ui, p: &Palette, icon: &str, label: &str, tip: &str, caret: bool, on: bool) -> egui::Response {
    let font = egui::FontId::proportional(13.0);
    let tw = if label.is_empty() { 0.0 } else { ui.fonts_mut(|f| f.layout_no_wrap(label.to_string(), font.clone(), p.fg).size().x) };
    let iw = if icon.is_empty() { 0.0 } else { 15.0 };
    let gap = if iw > 0.0 && tw > 0.0 { 7.0 } else { 0.0 };
    let cw = if caret { CARET_W } else { 0.0 };
    let w = if tw == 0.0 { 30.0 } else { tw + iw + gap + 24.0 } + cw;
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(w, 30.0), Sense::click());
    let (h, d) = kit::anim(ui, &resp);
    let r = rect.translate(egui::vec2(0.0, d));
    let base = kit::mix(p.bg2, p.bg3, h.max(d));
    let fill = if on { kit::mix(base, p.accent, if p.dark { 0.22 } else { 0.13 }) } else { base };
    let line = kit::mix(crate::theme::border2(p), p.accent, if on { 0.7 } else { h * 0.7 });
    if !p.dark {
        ui.painter().rect_filled(r.translate(egui::vec2(0.0, 1.0)), 7.0, Color32::from_black_alpha((14.0 * (1.0 - d)) as u8));
    }
    ui.painter().rect(r, 7.0, fill, Stroke::new(1.0, line), egui::StrokeKind::Inside);
    let accent = crate::theme::readable(p.accent, fill, p.fg, 4.5);
    let (fg, ic) = if on { (accent, accent) } else { (p.fg, kit::mix(p.fg2, p.accent, h)) };
    let mut x = r.center().x - (iw + gap + tw + cw) / 2.0;
    if iw > 0.0 {
        crate::icons::paint(ui, egui::Rect::from_center_size(egui::pos2(x + iw / 2.0, r.center().y), egui::Vec2::splat(15.0)), icon, 15.0, ic);
        x += iw + gap;
    }
    if tw > 0.0 {
        ui.painter().text(egui::pos2(x, r.center().y), egui::Align2::LEFT_CENTER, label, font, fg);
        x += tw;
    }
    if caret {
        let c = egui::pos2(if iw + tw > 0.0 { x + 4.0 + 5.0 } else { r.right() - 11.0 }, r.center().y);
        crate::icons::paint(ui, egui::Rect::from_center_size(c, egui::Vec2::splat(11.0)), "chevron-down", 11.0, ic);
    }
    kit::focus_ring(ui, p, &resp, r, 7.0);
    let name = if label.is_empty() { tip.lines().next().unwrap_or("") } else { label };
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, name));
    resp.on_hover_text(tip)
}

/// A row of a menu: icon (in `tint` when given), name, and its shortcut at the right end.
fn menu_row(ui: &mut egui::Ui, p: &Palette, icon: &str, tint: Option<Color32>, label: &str, key: &str) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 28.0), Sense::click());
    let (h, _) = kit::anim(ui, &resp);
    if h > 0.0 {
        ui.painter().rect_filled(rect, 5.0, p.bg3.gamma_multiply(h));
    }
    let (fg, fg2) = if ui.is_enabled() { (p.fg, tint.unwrap_or(p.fg2)) } else { (p.fg3, p.fg3) };
    crate::icons::paint(ui, egui::Rect::from_center_size(egui::pos2(rect.left() + 16.0, rect.center().y), egui::Vec2::splat(15.0)), icon, 15.0, fg2);
    let kw = if key.is_empty() { 0.0 } else { ui.painter().text(rect.right_center() - egui::vec2(8.0, 0.0), egui::Align2::RIGHT_CENTER, key, egui::FontId::proportional(11.5), p.fg3).width() + 16.0 };
    let shown = kit::elide(ui, label, rect.width() - 32.0 - 8.0 - kw, 13.0);
    ui.painter().text(egui::pos2(rect.left() + 32.0, rect.center().y), egui::Align2::LEFT_CENTER, shown, egui::FontId::proportional(13.0), fg);
    kit::focus_ring(ui, p, &resp, rect, 5.0);
    let on = ui.is_enabled();
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, on, label));
    resp
}

/// The end of a bar over the editor: its fill carried on `bleed` px to the right, and the line
/// under it.
fn bar_edge(ui: &egui::Ui, p: &Palette, r: egui::Rect, bleed: f32) {
    if bleed > 0.0 {
        ui.painter().rect_filled(egui::Rect::from_min_max(r.right_top(), egui::pos2(r.right() + bleed, r.bottom())), 0.0, p.bg2);
    }
    ui.painter().hline(r.left()..=r.right() + bleed, r.bottom(), Stroke::new(1.0, p.border));
}

/// A 24 px square toggle with a short text instead of an icon (like `kit::icon_btn_on`).
fn text_toggle(ui: &mut egui::Ui, p: &Palette, text: &str, tip: &str, on: bool) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(24.0, 24.0), Sense::click());
    let (h, _) = kit::anim(ui, &resp);
    if on {
        ui.painter().rect_filled(rect, 6.0, kit::accent_bg(p));
    } else if h > 0.0 {
        ui.painter().rect_filled(rect, 6.0, p.bg3.gamma_multiply(h));
    }
    let fg = if on { p.accent } else { kit::mix(p.fg2, p.fg, h) };
    ui.painter().text(rect.center(), egui::Align2::CENTER_CENTER, text, egui::FontId::proportional(12.0), fg);
    resp.on_hover_text(tip)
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
        t("Ctrl+F: tìm · Ctrl+H: thay thế · F3 / Shift+F3: kết quả sau / trước"),
        t("Ctrl+Shift+T: căn thẳng bảng dưới con trỏ"),
        t("Enter trong danh sách / trích dẫn: thêm mục mới; Enter ở mục trống: kết thúc danh sách"),
        t("Tab / Shift+Tab: thụt vào / lùi ra các dòng đang chọn hoặc mục danh sách"),
        t("Alt+↑ / Alt+↓: chuyển các dòng đang chọn lên / xuống"),
        t("Alt+Shift+↑ / Alt+Shift+↓: nhân đôi các dòng đang chọn"),
        t("Ctrl+Shift+K: xoá các dòng đang chọn"),
        t("Ctrl+Enter: đánh dấu xong / chưa xong các việc đang chọn"),
        t("Enter sau ``` mở khối mã: tự thêm ``` đóng khối"),
        t("Dán các ô từ Excel / Google Sheets: tạo bảng Markdown"),
        t("Dán liên kết lên chữ đang chọn: tạo [chữ](liên kết)"),
        t("Dán ảnh chụp màn hình: lưu vào thư mục images cạnh tệp rồi chèn"),
        t("Gõ * _ ` ~ \" ( [ khi đang chọn chữ: bọc chữ đó lại (gõ * hai lần: đậm)"),
        t("Bấm ô việc trong khung xem để đánh dấu xong / chưa xong"),
        t("Kéo thả tệp .md để mở, ảnh để chèn"),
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
        let s = Saved { text: "# x".into(), path: Some(PathBuf::from("a.md")), clean: Some(5), view: View::Preview, toc: false, sync: false, split: 0.3, recent: vec![PathBuf::from("b.md")], goal: 500, find_case: true, crlf: true };
        let json = serde_json::to_string(&s).unwrap();
        assert_eq!(serde_json::from_str::<Saved>(&json).unwrap(), s);
        let d: Saved = serde_json::from_str("{}").unwrap();
        assert_eq!(d, Saved::default());
        let dir = std::env::temp_dir().join(format!("tb-md-test-{}", std::process::id()));
        let path = dir.join("native-tb-markdown.json");
        crate::theme::write_atomic(&path, &json).unwrap();
        assert_eq!(load_saved(&path).saved, s);
        assert_eq!(load_saved(&dir.join("missing.json")).saved, Saved::default());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn find_all_counts_case_and_vietnamese() {
        let t = "Việt việt VIỆT viet";
        assert_eq!(find_all(t, "việt", false), vec![(0, 4), (5, 9), (10, 14)]);
        assert_eq!(find_all(t, "việt", true), vec![(5, 9)]);
        assert_eq!(find_all("aaaa", "aa", true), vec![(0, 2), (2, 4)]);
        assert!(find_all("abc", "", false).is_empty());
        assert_eq!(char_ranges_to_bytes(t, &[(5, 9)]), vec![(t.find("việt").unwrap(), t.find(" VIỆT").unwrap())]);
    }

    #[test]
    fn next_match_wraps_both_ways() {
        let m = [(2, 4), (8, 10), (15, 17)];
        assert_eq!(next_match(&m, (0, 0), true), Some(0));
        assert_eq!(next_match(&m, (2, 4), true), Some(1));
        assert_eq!(next_match(&m, (15, 17), true), Some(0));
        assert_eq!(next_match(&m, (8, 10), false), Some(0));
        assert_eq!(next_match(&m, (2, 4), false), Some(2));
        assert_eq!(next_match(&[], (0, 0), true), None);
    }

    #[test]
    fn replace_one_then_all() {
        // Not on a match: only selects the next one.
        let e = replace_one("cat dog cat", (0, 0), "cat", "fox", true).unwrap();
        assert_eq!(e.text, "cat dog cat");
        assert_eq!(e.sel, (0, 3));
        let e = replace_one(&e.text, e.sel, "cat", "fox", true).unwrap();
        assert_eq!(e.text, "fox dog cat");
        assert_eq!(e.sel, (8, 11));
        assert!(replace_one("abc", (0, 0), "z", "y", true).is_none());
        assert_eq!(replace_all("Đá đá ĐÁ", "đá", "x", false), ("x x x".to_string(), 3));
        assert_eq!(replace_all("abc", "z", "y", false), ("abc".to_string(), 0));
    }

    #[test]
    fn mark_ranges_splits_sections() {
        let mut job = egui::text::LayoutJob::default();
        job.append("hello world", 0.0, egui::TextFormat::default());
        mark_ranges(&mut job, &[(0, 2), (6, 11)], Some(1), Color32::RED, Color32::BLUE);
        let r: Vec<_> = job.sections.iter().map(|s| (s.byte_range.start.0..s.byte_range.end.0, s.format.background)).collect();
        assert_eq!(r, vec![(0..2, Color32::RED), (2..6, Color32::TRANSPARENT), (6..11, Color32::BLUE)]);
    }

    #[test]
    fn format_table_aligns_columns() {
        let text = "intro\n\n|a|bb|\n|:-|-:|\n|long cell|1|\n| x |\n\nafter";
        let at = text.find("long").unwrap();
        let e = format_table(text, at).unwrap();
        assert_eq!(e.text, "intro\n\n| a         |  bb |\n| :-------- | --: |\n| long cell |   1 |\n| x         |     |\n\nafter");
        // The cursor stays on the same row, at its first cell.
        assert_eq!(sel_text(&Edited { text: e.text.clone(), sel: (e.sel.0, e.sel.0 + 4) }), "long");
        // Centered column and escaped pipes.
        let c = format_table("| h | i |\n|:-:|---|\n| a \\| b | c |", 0).unwrap();
        assert_eq!(c.text, "|   h    | i   |\n| :----: | --- |\n| a \\| b | c   |");
        assert!(format_table("no table", 0).is_none());
        assert!(format_table("| a |\n| b |", 0).is_none());
    }

    #[test]
    fn recent_list_dedupes_and_caps() {
        let mut v = vec![];
        for i in 0..12 {
            push_recent(&mut v, Path::new(&format!("f{i}.md")));
        }
        assert_eq!(v.len(), RECENT_MAX);
        assert_eq!(v[0], PathBuf::from("f11.md"));
        push_recent(&mut v, Path::new("f5.md"));
        assert_eq!(v[0], PathBuf::from("f5.md"));
        assert_eq!(v.iter().filter(|p| **p == PathBuf::from("f5.md")).count(), 1);
    }

    #[test]
    fn goal_percent() {
        assert_eq!(goal_pct(10, 0), None);
        assert_eq!(goal_pct(250, 500), Some(50));
        assert_eq!(goal_pct(900, 500), Some(100));
    }

    #[test]
    fn print_page_uses_print_css() {
        let d = html_page("# T\n\n[x](https://a.b)", "T", true);
        assert!(d.contains("@page"));
        assert!(!d.contains("prefers-color-scheme"));
        assert!(html_page("# T", "T", false).contains("prefers-color-scheme"));
    }

    #[test]
    fn old_crlf_drafts_become_lf_and_stay_clean() {
        let raw = "# A\r\nb\r\n".to_string();
        let s = Saved { clean: Some(hash_of(&raw)), text: raw, path: Some(PathBuf::from("a.md")), ..Saved::default() };
        let mut st = State::from_saved(s, PathBuf::from("unused.json"));
        assert_eq!(st.text, "# A\nb\n");
        assert!(st.crlf);
        assert!(!st.modified());
        assert_eq!(st.snapshot().crlf, true);
        // An LF draft keeps its line ends and its state.
        let st = State::from_saved(Saved { text: "a\n".into(), ..Saved::default() }, PathBuf::from("unused.json"));
        assert!(!st.crlf);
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

    fn caret(text: &str, at: &str) -> (usize, usize) {
        let c = text[..text.find(at).unwrap()].chars().count();
        (c, c)
    }

    #[test]
    fn enter_continues_lists_tasks_numbers_and_quotes() {
        let e = enter_list("- a", (3, 3)).unwrap();
        assert_eq!(e.text, "- a\n- ");
        assert_eq!(e.sel, (6, 6));
        let e = enter_list("  * [x] done", (12, 12)).unwrap();
        assert_eq!(e.text, "  * [x] done\n  * [ ] ");
        let e = enter_list("9. nine", (7, 7)).unwrap();
        assert_eq!(e.text, "9. nine\n10. ");
        let e = enter_list("1) x", (4, 4)).unwrap();
        assert_eq!(e.text, "1) x\n2) ");
        let e = enter_list("> quoted", (8, 8)).unwrap();
        assert_eq!(e.text, "> quoted\n> ");
        let e = enter_list("> - in quote", (12, 12)).unwrap();
        assert_eq!(e.text, "> - in quote\n> - ");
        // The rest of the line moves into the new item.
        let e = enter_list("- ab", (3, 3)).unwrap();
        assert_eq!(e.text, "- a\n- b");
        assert_eq!(e.sel, (6, 6));
        // Vietnamese text: char indices stay right.
        let e = enter_list("- việc", (6, 6)).unwrap();
        assert_eq!(e.text, "- việc\n- ");
        assert_eq!(e.sel, (9, 9));
    }

    #[test]
    fn enter_counts_the_following_items_up() {
        let at = |text: &str, at: &str| enter_list(text, caret(text, at)).unwrap().text;
        assert_eq!(at("1. a|\n2. b\n3. c", "|"), "1. a\n2. |\n3. b\n4. c");
        // Nested text and blank lines are passed over, another level is left alone.
        assert_eq!(at("1. a|\n   - x\n   1. y\n\n2. b\nmore\n3. c", "|"), "1. a\n2. |\n   - x\n   1. y\n\n3. b\nmore\n4. c");
        assert_eq!(at("1. a\n   1. x|\n   2. y\n2. b", "|"), "1. a\n   1. x\n   2. |\n   3. y\n2. b");
        assert_eq!(at("> 1) a|\n> 2) b\n\n2) c", "|"), "> 1) a\n> 2) |\n> 3) b\n\n2) c");
        // Up to a gap, another list or other text.
        assert_eq!(at("1. a|\n2. b\n7. c", "|"), "1. a\n2. |\n3. b\n7. c");
        assert_eq!(at("1. a|\n1. b\n1. c", "|"), "1. a\n2. |\n1. b\n1. c");
        assert_eq!(at("1. a|\n2) b", "|"), "1. a\n2. |\n2) b");
        assert_eq!(at("1. a|\n\ntext\n2. b", "|"), "1. a\n2. |\n\ntext\n2. b");
        // A longer number takes what is nested under it along.
        assert_eq!(at("8. a|\n9. b\n   - x\n10. c\n    - y", "|"), "8. a\n9. |\n10. b\n    - x\n11. c\n    - y");
        assert_eq!(at("- a|\n- b", "|"), "- a\n- |\n- b");
    }

    #[test]
    fn enter_on_empty_item_ends_the_list() {
        let e = enter_list("- a\n- ", (6, 6)).unwrap();
        assert_eq!(e.text, "- a\n");
        assert_eq!(e.sel, (4, 4));
        let e = enter_list("- a\n- [ ] ", (10, 10)).unwrap();
        assert_eq!(e.text, "- a\n");
        let e = enter_list("> - ", (4, 4)).unwrap();
        assert_eq!(e.text, "> ");
        let e = enter_list("> ", (2, 2)).unwrap();
        assert_eq!(e.text, "");
    }

    #[test]
    fn enter_leaves_other_cases_alone() {
        assert!(enter_list("plain", (5, 5)).is_none());
        assert!(enter_list("- a", (1, 1)).is_none(), "cursor inside the marker");
        assert!(enter_list("- a", (0, 3)).is_none(), "selection");
        assert!(enter_list("```\n- a", (7, 7)).is_none(), "code block");
        let closed = "```\nx\n```\n- a";
        assert!(enter_list(closed, caret(closed, "x")).is_none(), "plain line in a block");
        assert!(enter_list(closed, (13, 13)).is_some(), "after the block");
        assert!(enter_list("**bold**", (8, 8)).is_none());
        assert!(enter_list("-x", (2, 2)).is_none());
    }

    #[test]
    fn tab_nests_list_items_and_shift_tab_outdents() {
        let e = indent_lines("- a\n- b", (6, 6), false).unwrap();
        assert_eq!(e.text, "- a\n  - b");
        assert_eq!(e.sel, (8, 8));
        let e = indent_lines("1. a\n2. b", (8, 8), false).unwrap();
        assert_eq!(e.text, "1. a\n   2. b");
        let e = indent_lines("- a\n  - b", (8, 8), true).unwrap();
        assert_eq!(e.text, "- a\n- b");
        assert_eq!(e.sel, (6, 6));
        // A plain line: Tab types a tab (None), Shift+Tab still outdents.
        assert!(indent_lines("plain", (2, 2), false).is_none());
        let e = indent_lines("    plain", (6, 6), true).unwrap();
        assert_eq!(e.text, "plain");
        assert_eq!(e.sel, (2, 2));
        let e = indent_lines("\tx", (1, 1), true).unwrap();
        assert_eq!(e.text, "x");
        // Several lines: each one, blank lines kept, the block selected.
        let e = indent_lines("a\n\nb", (0, 4), false).unwrap();
        assert_eq!(e.text, "    a\n\n    b");
        assert_eq!(e.sel, (0, 12));
        // Outdent never takes more than there is.
        let e = indent_lines(" - a", (3, 3), true).unwrap();
        assert_eq!(e.text, "- a");
        assert_eq!(e.sel, (2, 2));
    }

    #[test]
    fn pasting_a_url_over_a_selection_makes_a_link() {
        let e = paste_link("see docs here", (4, 8), "https://x.y/z").unwrap();
        assert_eq!(e.text, "see [docs](https://x.y/z) here");
        assert_eq!(e.sel, (25, 25));
        assert!(paste_link("see docs", (4, 4), "https://x.y").is_none(), "nothing selected");
        assert!(paste_link("see docs", (4, 8), "not a url").is_none());
        assert!(paste_link("see docs", (4, 8), "https://a b").is_none());
        assert!(paste_link("a\nb", (0, 3), "https://x.y").is_none(), "several lines");
        assert!(paste_link("https://old", (0, 11), "https://x.y").is_none(), "replacing a URL");
        let e = paste_link("chữ", (0, 3), " https://x.y\n").unwrap();
        assert_eq!(e.text, "[chữ](https://x.y)");
    }

    #[test]
    fn heading_levels_set_and_toggle() {
        let e = set_heading("Title", (2, 2), 1);
        assert_eq!(e.text, "# Title");
        assert_eq!(e.sel, (7, 7));
        assert_eq!(set_heading("## Title", (0, 0), 3).text, "### Title");
        assert_eq!(set_heading("### Title", (0, 0), 3).text, "Title");
        assert_eq!(set_heading("## Title", (0, 0), 0).text, "Title");
        assert_eq!(set_heading("#hashtag", (0, 0), 2).text, "## #hashtag");
        let e = set_heading("a\n\nb", (0, 4), 2);
        assert_eq!(e.text, "## a\n\n## b");
        assert_eq!(set_heading("x", (0, 0), 9).text, "###### x");
    }

    #[test]
    fn task_clicks_toggle_the_right_box() {
        let t = "- [ ] one\n- [x] two\n\n```\n- [ ] code\n```\n* [X] three";
        assert_eq!(toggle_task(t, 0).unwrap(), t.replacen("- [ ] one", "- [x] one", 1));
        assert_eq!(toggle_task(t, 1).unwrap(), t.replacen("- [x] two", "- [ ] two", 1));
        assert_eq!(toggle_task(t, 2).unwrap(), t.replacen("* [X] three", "* [ ] three", 1));
        assert!(toggle_task(t, 3).is_none());
        // Front matter and a BOM shift the offsets but not the numbering.
        let fm = "\u{feff}---\ntitle: x\n---\n- [ ] a";
        assert_eq!(toggle_task(fm, 0).unwrap(), "\u{feff}---\ntitle: x\n---\n- [x] a");
        // Loose list items and nested ones count in source order.
        let nested = "- [ ] a\n  - [ ] b\n\n- [ ] c";
        assert_eq!(toggle_task(nested, 1).unwrap(), "- [ ] a\n  - [x] b\n\n- [ ] c");
    }

    #[test]
    fn dropped_images_become_markdown() {
        let dir = Path::new("/docs/notes");
        assert_eq!(image_markdown(Path::new("/docs/notes/img/a.png"), Some(dir)), "![a](img/a.png)");
        assert_eq!(image_markdown(Path::new("/pics/my pic.jpg"), Some(dir)), "![my pic](</pics/my pic.jpg>)");
        assert_eq!(image_markdown(Path::new("/pics/[x].gif"), None), "![x](/pics/[x].gif)");
        // A name with `#` or `%` still names the same file for the preview.
        let odd = image_markdown(Path::new("/docs/notes/C# 50%20.png"), Some(dir));
        assert_eq!(odd, "![C# 50%20](<C%23 50%2520.png>)");
        assert!(crate::preview::link_file(Some(dir), "C%23 50%2520.png").is_some_and(|f| f.ends_with("C# 50%20.png")));
        assert!(is_image_path(Path::new("a.PNG")) && !is_image_path(Path::new("a.md")));
        assert!(is_markdown_path(Path::new("a.Markdown")) && !is_markdown_path(Path::new("a.png")));
        let e = insert_text("ab", (1, 1), "![x](y)");
        assert_eq!(e.text, "a![x](y)b");
        assert_eq!(e.sel, (8, 8));
    }

    /// A fresh, empty folder under the system temp dir for one test.
    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("devsuite-tbmd-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn unreadable_draft_is_kept_aside() {
        let dir = temp_dir("bad");
        let f = dir.join("native-tb-markdown.json");
        let copy = |sfx: &str| PathBuf::from(format!("{}{sfx}", f.display()));
        std::fs::write(&f, "{\"text\": \"precious").unwrap();
        let l = load_saved(&f);
        assert!(l.writable && l.note.is_some());
        assert_eq!(l.saved, Saved::default());
        assert_eq!(std::fs::read_to_string(copy(".bad")).unwrap(), "{\"text\": \"precious");
        // Broken again later: the first copy stays, the new one goes next to it.
        std::fs::write(&f, "{\"text\": \"second").unwrap();
        assert!(load_saved(&f).writable);
        assert_eq!(std::fs::read_to_string(copy(".bad")).unwrap(), "{\"text\": \"precious");
        assert_eq!(std::fs::read_to_string(copy(".bad-2")).unwrap(), "{\"text\": \"second");
        // A missing or blank file is just the defaults, with no copy.
        let g = dir.join("missing.json");
        assert_eq!(load_saved(&g), Loaded { saved: Saved::default(), writable: true, note: None });
        std::fs::write(&g, " \n").unwrap();
        assert_eq!(load_saved(&g), Loaded { saved: Saved::default(), writable: true, note: None });
        assert!(!PathBuf::from(format!("{}.bad", g.display())).exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn draft_that_cannot_be_read_is_never_written() {
        let dir = temp_dir("locked");
        // A folder where the file should be: reading fails with something other than NotFound.
        let f = dir.join("native-tb-markdown.json");
        std::fs::create_dir_all(&f).unwrap();
        let l = load_saved(&f);
        assert!(!l.writable && l.note.is_some());
        let mut st = State::from_saved(l.saved, f.clone());
        st.store_ok = l.writable;
        st.text = "typed".into();
        st.dirty_at = Some(0.0);
        drop(st);
        assert!(f.is_dir());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn drop_writes_edits_the_autosave_has_not() {
        let dir = temp_dir("drop");
        let f = dir.join("native-tb-markdown.json");
        // Nothing pending: nothing written.
        drop(State::from_saved(Saved::default(), f.clone()));
        assert!(!f.exists());
        // Typed less than a second before closing.
        let mut st = State::from_saved(Saved::default(), f.clone());
        st.text = "last words".into();
        st.dirty_at = Some(0.0);
        drop(st);
        let l = load_saved(&f);
        assert!(l.writable);
        assert_eq!(l.saved.text, "last words");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn front_matter_is_not_a_heading_nor_words() {
        let text = "---\ntitle: Ghi chú\ntags: a\n---\n# Đầu\n\nhai từ\n";
        let hs = headings(text);
        assert_eq!(hs.len(), 1);
        assert_eq!(hs[0].title, "Đầu");
        assert_eq!(hs[0].at, text[..text.find("# Đầu").unwrap()].chars().count());
        assert_eq!(stats(text).words, 3);
        let html = html_body(text);
        assert!(html.starts_with("<pre><code class=\"language-yaml\">title: Ghi chú"), "{html}");
        assert!(!html.contains("<h2"), "{html}");
        assert!(html.contains("<h1 id=\"đầu\">"), "{html}");
    }

    #[test]
    fn contents_and_export_use_the_preview_anchors() {
        let text = "<h2>Intro</h2>\n\n## Intro\n";
        assert_eq!(headings(text)[0].slug, "intro-1");
        assert!(html_body(text).contains("<h2 id=\"intro-1\">"), "{}", html_body(text));
    }

    #[test]
    fn toc_nests_by_level() {
        let hs = headings("# A\n\n### B [x]\n\n## C\n\n# D\n");
        assert_eq!(toc_markdown(&hs), "- [A](#a)\n  - [B \\[x\\]](#b-x)\n  - [C](#c)\n- [D](#d)");
        assert_eq!(toc_markdown(&[]), "");
        // The links reach the headings: the list parses as links to #anchors.
        let e = insert_block("# A\n", (4, 4), &toc_markdown(&headings("# A\n")), "");
        assert!(e.text.contains("- [A](#a)"));
        // Marks in a title stay text in the link.
        let hs = headings("# Dùng `*` và snake_case\n");
        let toc = toc_markdown(&hs);
        assert_eq!(toc, "- [Dùng \\* và snake\\_case](#dùng--và-snake_case)");
        let shown: String = Parser::new_ext(&toc, md_options()).filter_map(|e| if let Event::Text(s) = e { Some(s.to_string()) } else { None }).collect();
        assert_eq!(shown, hs[0].title);
    }

    #[test]
    fn tab_separated_paste_becomes_a_table() {
        let t1 = tsv_table("Tên\tTuổi\r\nBình\t3\r\nAn | B\t12\r\n").unwrap();
        assert_eq!(t1, "| Tên     | Tuổi |\n| ------- | ---- |\n| Bình    | 3    |\n| An \\| B | 12   |");
        assert_eq!(tsv_table("a\tb"), None);
        assert_eq!(tsv_table("a\tb\nc"), None);
        assert_eq!(tsv_table("a\nb\n"), None);
        assert_eq!(tsv_table("\t\n\t\n"), None);
        // Tab-indented code is not a grid.
        assert_eq!(tsv_table("\tfoo()\n\tbar()\n"), None);
        let e = paste_table("x", (1, 1), "a\tb\n1\t2").unwrap();
        assert_eq!(e.text, "x\n\n| a   | b   |\n| --- | --- |\n| 1   | 2   |\n");
        assert_eq!(e.sel.0, e.text.chars().count() - 1);
        // Inside a code block the cells stay as they are.
        assert_eq!(paste_table("\x60\x60\x60\n", (4, 4), "a\tb\n1\t2"), None);
    }

    #[test]
    fn typing_a_pair_over_a_selection_wraps_it() {
        let e = wrap_typed("say hello now", (4, 9), "*").unwrap();
        assert_eq!(e.text, "say *hello* now");
        assert_eq!(sel_text(&e), "hello");
        // A second `*` makes it bold, the word still selected.
        let e = wrap_typed(&e.text, e.sel, "*").unwrap();
        assert_eq!(e.text, "say **hello** now");
        assert_eq!(sel_text(&e), "hello");
        assert_eq!(wrap_typed("chữ việt", (4, 8), "(").unwrap().text, "chữ (việt)");
        assert_eq!(wrap_typed("x", (0, 1), "[").unwrap().text, "[x]");
        assert_eq!(wrap_typed("ab", (1, 0), "`").unwrap().text, "`a`b");
        assert!(wrap_typed("abc", (1, 1), "*").is_none(), "no selection");
        assert!(wrap_typed("abc", (0, 2), "a").is_none(), "other characters replace");
        assert!(wrap_typed("a\nb", (0, 3), "*").is_none(), "several lines");
    }

    #[test]
    fn crlf_files_keep_their_line_ends() {
        let (t, crlf) = split_eol("# A\r\n\r\n- x\r\n".to_string());
        assert_eq!((t.as_str(), crlf), ("# A\n\n- x\n", true));
        // Edits made on the LF text are written back with CRLF everywhere.
        let e = enter_list(&t, (8, 8)).unwrap();
        assert_eq!(join_eol(&e.text, crlf), "# A\r\n\r\n- x\r\n- \r\n");
        let (t, crlf) = split_eol("a\nb".to_string());
        assert_eq!((t.as_str(), crlf), ("a\nb", false));
        assert_eq!(join_eol(&t, crlf), "a\nb");
    }

    #[test]
    fn link_check_finds_missing_anchors_and_files() {
        let text = "# Cài đặt\n\nSee [ok](#cài-đặt), [bad](#nope), [top](#) and [web](https://x.io).\n\n![img](img/a.png) [doc](other.md#x) [gone](missing.md)\n\n```\n[not](#a-link)\n```\n<a@b.vn>\n";
        let dir = Path::new("/docs");
        let r = check_links(text, Some(dir), |p| p.ends_with("img/a.png") || p.ends_with("other.md"));
        assert_eq!(r.checked, 6, "{r:?}");
        assert_eq!(r.unchecked, 0);
        assert_eq!(r.bad.len(), 2, "{r:?}");
        assert_eq!((r.bad[0].target.as_str(), r.bad[0].problem, r.bad[0].line), ("#nope", LinkProblem::NoAnchor, 3));
        assert_eq!(sel_text(&Edited { text: text.into(), sel: r.bad[0].range }), "[bad](#nope)");
        assert_eq!((r.bad[1].target.as_str(), r.bad[1].problem, r.bad[1].line), ("missing.md", LinkProblem::NoFile, 5));
        assert_eq!(sel_text(&Edited { text: text.into(), sel: r.bad[1].range }), "[gone](missing.md)");
        // Not saved yet: relative paths cannot be checked, anchors still are.
        let r = check_links(text, None, |_| false);
        assert_eq!((r.checked, r.unchecked, r.bad.len()), (3, 3, 1));
        // Front matter shifts the offsets but not the ranges.
        let fm = "---\nt: x\n---\n[a](#b)\n";
        let r = check_links(fm, None, |_| true);
        assert_eq!(sel_text(&Edited { text: fm.into(), sel: r.bad[0].range }), "[a](#b)");
        assert_eq!(r.bad[0].line, 4);
    }

    #[test]
    fn alt_arrows_move_lines() {
        let e = move_lines("a\nb\nc", (2, 2), true).unwrap();
        assert_eq!((e.text.as_str(), e.sel), ("b\na\nc", (0, 0)));
        let e = move_lines("a\nb\nc", (3, 3), false).unwrap();
        assert_eq!((e.text.as_str(), e.sel), ("a\nc\nb", (5, 5)));
        assert_eq!(move_lines("a\nb", (0, 1), true), None);
        assert_eq!(move_lines("a\nb", (2, 3), false), None);
        // Several lines, Vietnamese text: the selection moves with them.
        let e = move_lines("một\nhai\nba\nbốn", (4, 10), false).unwrap();
        assert_eq!(e.text, "một\nbốn\nhai\nba");
        assert_eq!(sel_text(&e), "hai\nba");
        let e = move_lines("một\nhai\nba", (4, 10), true).unwrap();
        assert_eq!(e.text, "hai\nba\nmột");
        assert_eq!(sel_text(&e), "hai\nba");
    }

    #[test]
    fn ctrl_enter_checks_and_unchecks_tasks() {
        let e = check_tasks("- [ ] a\n- [x] b", (0, 15)).unwrap();
        assert_eq!((e.text.as_str(), e.sel), ("- [x] a\n- [x] b", (0, 15)));
        assert_eq!(check_tasks(&e.text, e.sel).unwrap().text, "- [ ] a\n- [ ] b");
        assert_eq!(check_tasks("> 1. [ ] q", (0, 0)).unwrap().text, "> 1. [x] q");
        assert_eq!(check_tasks("- [ ]", (2, 2)).unwrap().text, "- [x]");
        assert_eq!(check_tasks("- [X] a\nplain", (0, 13)).unwrap().text, "- [ ] a\nplain");
        assert_eq!(check_tasks("abc", (1, 1)), None);
        assert_eq!(check_tasks("- [ ]x", (0, 0)), None);
        assert_eq!(check_tasks("```\n- [ ] x\n```", (0, 15)), None, "code block");
    }

    #[test]
    fn enter_after_an_open_fence_closes_it() {
        let e = enter_fence("```rust", (7, 7)).unwrap();
        assert_eq!((e.text.as_str(), e.sel), ("```rust\n\n```", (8, 8)));
        let e = enter_fence("  ~~~", (5, 5)).unwrap();
        assert_eq!((e.text.as_str(), e.sel), ("  ~~~\n  \n  ~~~", (8, 8)));
        let e = enter_fence("việt\n```", (8, 8)).unwrap();
        assert_eq!((e.text.as_str(), e.sel), ("việt\n```\n\n```", (9, 9)));
        assert_eq!(enter_fence("```\n```", (3, 3)), None, "already closed");
        assert_eq!(enter_fence("```\nx\n```", (9, 9)), None, "a closing fence");
        assert_eq!(enter_fence("```js", (3, 3)), None, "cursor inside the line");
        assert_eq!(enter_fence("``", (2, 2)), None);
        assert_eq!(enter_fence("``` a`b", (7, 7)), None);
        assert_eq!(enter_fence("plain", (5, 5)), None);
    }

    #[test]
    fn alt_shift_arrows_duplicate_lines() {
        let e = duplicate_lines("a\nb\nc", (2, 2), false);
        assert_eq!((e.text.as_str(), e.sel), ("a\nb\nb\nc", (4, 4)));
        let e = duplicate_lines("a\nb\nc", (2, 2), true);
        assert_eq!((e.text.as_str(), e.sel), ("a\nb\nb\nc", (2, 2)));
        let e = duplicate_lines("một\nhai", (0, 7), false);
        assert_eq!((e.text.as_str(), e.sel), ("một\nhai\nmột\nhai", (8, 15)));
        assert_eq!(sel_text(&e), "một\nhai");
    }

    #[test]
    fn status_items_drop_by_priority() {
        let (w, pr) = ([50.0, 50.0, 50.0], [255u8, 1, 2]);
        assert_eq!(fit_items(&w, &pr, 10.0, 200.0), [true, true, true]);
        assert_eq!(fit_items(&w, &pr, 10.0, 120.0), [true, false, true]);
        assert_eq!(fit_items(&w, &pr, 10.0, 50.0), [true, false, false]);
        assert_eq!(fit_items(&w, &pr, 10.0, 10.0), [true, false, false], "255 always stays");
        assert_eq!(fit_items(&[10.0, 10.0, 10.0], &[1, 1, 255], 0.0, 25.0), [false, true, true]);
    }

    #[test]
    fn scroll_sync_follows_the_headings() {
        let pts = sync_points(&[(0.0, 5.0), (100.0, 300.0), (200.0, 400.0), (990.0, 1200.0)], (900.0, 1000.0));
        // A heading at the very top, or past what a pane can scroll, is no point.
        assert_eq!(pts, [(0.0, 0.0), (100.0, 300.0), (200.0, 400.0), (900.0, 1000.0)]);
        assert_eq!(sync_map(50.0, &pts), 150.0);
        assert_eq!(sync_map(150.0, &pts), 350.0);
        assert_eq!(sync_map(900.0, &pts), 1000.0);
        assert_eq!(sync_map(2000.0, &pts), 1000.0);
        let back: Vec<(f32, f32)> = pts.iter().map(|&(a, b)| (b, a)).collect();
        assert_eq!(sync_map(350.0, &back), 150.0);
        // One pane does not scroll: nothing to follow.
        assert_eq!(sync_map(0.0, &sync_points(&[], (0.0, 500.0))), 0.0);
        assert_eq!(sync_map(40.0, &sync_points(&[(10.0, 10.0)], (80.0, 0.0))), 0.0);
    }

    #[test]
    fn ctrl_shift_k_deletes_lines() {
        let e = delete_lines("a\nb\nc", (2, 2)).unwrap();
        assert_eq!((e.text.as_str(), e.sel), ("a\nc", (2, 2)));
        let e = delete_lines("a\nb\nc", (4, 4)).unwrap();
        assert_eq!((e.text.as_str(), e.sel), ("a\nb", (2, 2)), "the last line: cursor on the line above");
        let e = delete_lines("a\nb\nc", (0, 3)).unwrap();
        assert_eq!((e.text.as_str(), e.sel), ("c", (0, 0)));
        let e = delete_lines("a\nb\nc", (0, 2)).unwrap();
        assert_eq!((e.text.as_str(), e.sel), ("b\nc", (0, 0)), "a selection ending at a line start leaves that line");
        let e = delete_lines("đ\nê", (1, 1)).unwrap();
        assert_eq!((e.text.as_str(), e.sel), ("ê", (0, 0)));
        let e = delete_lines("only", (2, 2)).unwrap();
        assert_eq!((e.text.as_str(), e.sel), ("", (0, 0)));
        let e = delete_lines("a\n", (2, 2)).unwrap();
        assert_eq!((e.text.as_str(), e.sel), ("a", (0, 0)));
        assert_eq!(delete_lines("", (0, 0)), None);
    }

    #[test]
    fn highlight_versions_follow_edits() {
        let mut v = HlVersions::<u64>::default();
        // Frames with no edit keep one version.
        assert_eq!(v.at(1), 1);
        assert_eq!(v.at(1), 1);
        // An edit inside the TextEdit: a fresh version, tied to the new gen afterwards.
        assert_eq!(v.fresh(), 2);
        v.settle(2);
        assert_eq!(v.at(2), 2);
        // An edit from outside (new gen, no layout in between): a new version.
        assert_eq!(v.at(3), 3);
        // A fresh version not settled is never reused.
        assert_eq!(v.fresh(), 4);
        assert_eq!(v.at(3), 5);
        // `settle` without a fresh version since `at` changes nothing.
        v.settle(9);
        assert_eq!(v.at(3), 5);
    }

    #[test]
    fn callouts_code_and_footnotes_insert() {
        let e = insert_callout("a\n", (2, 2), "TIP", "Nội dung");
        assert_eq!(e.text, "a\n\n> [!TIP]\n> Nội dung\n");
        assert_eq!(sel_text(&e), "Nội dung");
        // The selected lines go inside, whole.
        let e = insert_callout("một\nhai\n\nba\nbốn", (5, 10), "NOTE", "x");
        assert_eq!(e.text, "một\n\n> [!NOTE]\n> hai\n>\n> ba\n\nbốn");
        let e = insert_code_block("a", (1, 1));
        assert_eq!((e.text.as_str(), sel_text(&e).as_str()), ("a\n\n```\ncode\n```\n", "code"));
        let e = insert_code_block("```\nx\n```", (0, 9));
        assert_eq!(e.text, "````\n```\nx\n```\n````\n");
        let e = insert_footnote("Chữ đây.\n", (3, 3), "ghi");
        assert_eq!(e.text, "Chữ[^1] đây.\n\n[^1]: ghi\n");
        assert_eq!(sel_text(&e), "ghi");
        let e = insert_footnote(&e.text, (12, 12), "nữa");
        assert_eq!(e.text, "Chữ[^1] đây.[^2]\n\n[^1]: ghi\n[^2]: nữa\n");
        assert_eq!(sel_text(&e), "nữa");
    }

    #[test]
    fn labels_go_on_in_order_while_they_fit() {
        assert_eq!(fit_labels(&[40.0, 30.0, 50.0, 5.0], 80.0), [true, true, false, false]);
        assert_eq!(fit_labels(&[40.0], -1.0), [false]);
        assert_eq!(fit_labels(&[40.0, 40.0], 80.0), [true, true]);
    }

    #[test]
    fn export_writes_callouts_and_highlights() {
        let h = html_body("> [!TIP] Dùng **make**\n> Nhanh.\n");
        assert_eq!(h, "<blockquote class=\"markdown-alert markdown-alert-tip\">\n<p class=\"markdown-alert-title\">Dùng <strong>make</strong></p>\n<p>Nhanh.</p>\n</blockquote>\n");
        let h = html_body("> [!faq]- Sao?\n>\n> Vì thế.\n\n> thường\n");
        assert!(h.starts_with("<details class=\"markdown-alert markdown-alert-faq\">\n<summary class=\"markdown-alert-title\">Sao?</summary>\n"), "{h}");
        assert!(h.contains("<p>Vì thế.</p>\n</details>\n<blockquote>\n<p>thường</p>\n</blockquote>"), "{h}");
        // A bare GitHub alert gets a title; quotes in it close in the right order.
        let h = html_body("> [!NOTE]\n> a\n>\n> > b\n");
        assert!(h.starts_with("<blockquote class=\"markdown-alert markdown-alert-note\">\n<p class=\"markdown-alert-title\">"), "{h}");
        assert_eq!((h.matches("<blockquote").count(), h.matches("</blockquote>").count()), (2, 2));
        assert!(html_body("==sớm== `==x==`\n").contains("<mark>sớm</mark> <code>==x==</code>"));
        assert!(html_body("```\n==x==\n```\n").contains("==x=="));
    }

    #[test]
    fn code_marks_are_longer_than_the_ticks_inside() {
        // Inline: on, and off again with the text still selected.
        let e = toggle_code("x a`b y", (2, 5));
        assert_eq!((e.text.as_str(), sel_text(&e).as_str()), ("x ``a`b`` y", "a`b"));
        assert_eq!(toggle_code(&e.text, e.sel).text, "x a`b y");
        let e = toggle_code("`a` và `b`", (0, 10));
        assert_eq!((e.text.as_str(), sel_text(&e).as_str()), ("`` `a` và `b` ``", "`a` và `b`"));
        assert_eq!(toggle_code(&e.text, e.sel).text, "`a` và `b`");
        let n = e.text.chars().count();
        assert_eq!(toggle_code(&e.text, (0, n)).text, "`a` và `b`");
        // One code span selected with its marks is still taken apart.
        assert_eq!(toggle_code("`ab`", (0, 4)).text, "ab");
        // A block around text with a fence in it.
        let e = toggle_code("```\nx\n```", (0, 9));
        assert_eq!((e.text.as_str(), sel_text(&e).as_str()), ("````\n```\nx\n```\n````", "```\nx\n```"));
    }

    #[test]
    fn print_opens_what_folds() {
        let s = "> [!faq]- Sao?\n> Vì thế.\n\n<details><summary>S</summary>\n\nẩn\n\n</details>\n\n`<details>`\n";
        let p = html_page(s, "x", true);
        assert_eq!((p.matches("<details").count(), p.matches(" open").count()), (2, 2), "{p}");
        assert!(p.contains("<details class=\"markdown-alert markdown-alert-faq\" open>") && p.contains("<details open><summary>S"), "{p}");
        assert!(p.contains("<code>&lt;details&gt;</code>"));
        // A tag in the middle of a line too, and a callout in a list.
        assert!(html_page("Xem <details><summary>S</summary>ẩn</details>\n", "x", true).contains("<details open><summary>"));
        assert!(html_page("- > [!tip]- A\n  > x\n", "x", true).contains("markdown-alert-tip\" open>"));
        // On screen they stay folded.
        assert!(!html_page(s, "x", false).contains(" open"));
        assert_eq!(open_details("<DETAILS class=a>ẩ<detailsx>"), "<DETAILS open class=a>ẩ<detailsx>");
    }

    #[test]
    fn pictures_pasted_while_busy_wait_their_turn() {
        let dir = temp_dir("queue");
        let ctx = egui::Context::default();
        let img = || Arc::new(egui::ColorImage::filled([2, 1], Color32::RED));
        let mut st = State::from_saved(Saved { path: Some(dir.join("C# notes.md")), ..Default::default() }, dir.join("draft.json"));
        st.store_ok = false;
        st.busy = true;
        st.paste_image(&ctx, img());
        st.paste_image(&ctx, img());
        assert_eq!((st.paste_queue.len(), st.text.as_str()), (2, ""));
        // The running job ends; each picture then follows the one before.
        st.tx.send(Msg::Cancelled).unwrap();
        for _ in 0..500 {
            st.poll(&ctx, 0.0);
            if st.text.matches("![").count() == 2 && !st.busy {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(st.paste_queue.is_empty());
        assert!(st.text.contains("](images/C%23-notes-1.png)") && st.text.contains("](images/C%23-notes-2.png)"), "{}", st.text);
        // A save dialog opened for a picture and cancelled drops it.
        st.paste_queue.push_back(img());
        (st.busy, st.paste_asked) = (true, true);
        st.tx.send(Msg::Cancelled).unwrap();
        st.poll(&ctx, 0.0);
        assert!(st.paste_queue.is_empty() && !st.busy);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn export_carries_img_tags_within_its_limit() {
        let dir = temp_dir("imgtag");
        std::fs::write(dir.join("a b.png"), b"hi").unwrap();
        let body = |s: &str, room: &Room| html_body_with(s, false, |evs| embed_events(evs, Some(&dir), |_| None, room));
        let uri = "\"data:image/png;base64,aGk=\"";
        // A block over two lines, and a tag in a line of text.
        let room = Room::new(5);
        assert_eq!(body("<p><IMG width=30\n src='a%20b.png' alt=x></p>\n", &room), format!("<p><IMG width=30\n src={uri} alt=x></p>\n"));
        assert_eq!(body("Xem <img src=\"a%20b.png\"/>!", &room), format!("<p>Xem <img src={uri}/>!</p>\n"));
        // Four of five bytes are taken: the third stays a link, and is counted.
        assert!(body("![A](a%20b.png)", &room).contains("src=\"a%20b.png\""));
        assert_eq!((room.left.get(), room.skipped.get()), (1, 1));
        let _ = std::fs::remove_dir_all(&dir);
        let up = |s: &str| embed_img_tags(s, |u| Some(u.to_uppercase()));
        assert_eq!(up("<img src=a.png><img data-src='b' src = 'c&amp;d'>ệ"), "<img src=\"A.PNG\"><img data-src='b' src = \"C&D\">ệ");
        for same in ["<img src='a", "<img src=", "<img", "<image src='a'>", "<img = alt='src=x'>", "<b src='a'>"] {
            assert_eq!(up(same), same);
        }
    }

    #[test]
    fn exported_pages_run_no_scripts() {
        for print in [false, true] {
            let d = html_page("<script>x()</script>\n", "T", print);
            let policy = d.find("<meta http-equiv=\"Content-Security-Policy\" content=\"script-src 'none'\">").unwrap();
            assert!(policy < d.find("<title>").unwrap());
        }
    }

    #[test]
    fn copied_html_runs_nothing() {
        // What Markdown gives is copied as it is.
        let doc = "# A\n\n- [x] b <br/> `<script>`\n\n| a |\n|---|\n| [l](https://x.y/?a=1&b=2 \"JavaScript: t\") |\n\n> [!TIP] c\n\n![i](a.png)\n\n1 < 2 [^1]\n\n[^1]: n\n\n---\n";
        let html = html_body(doc);
        assert_eq!(clean_html(&html), html);
        let copy = |s: &str| clean_html(&html_body(s));
        assert_eq!(copy("a <SCRIPT>x('<b>')</script > b\n"), "<p>a  b</p>\n");
        assert_eq!(copy("[a](javascript:x)\n"), "<p><a>a</a></p>\n");
        for (from, to) in [
            ("<script src=x></script>y", "y"),
            ("<img src=\"a.png\" onerror=\"x()\" alt='q\"'>", "<img src=\"a.png\" alt=\"q&quot;\">"),
            ("<img/src=a.png/onerror=x>", "<img/src=a.png/onerror=x>"),
            ("<svg/onload=x>", "<svg>"),
            ("<br ONCLICK=x />", "<br />"),
            ("<a href=\" java\nscript:x\">", "<a>"),
            ("<a href=\"&#106;avascript:x\">", "<a>"),
            ("<a href=\"&#106avascript:x\">", "<a>"),
            ("<a href=\"javascript&colon;x\">", "<a>"),
            ("<a href=\"VBScript:x\">", "<a>"),
            ("<a href=\"R&amp;D.md?x=javascript:\">", "<a href=\"R&amp;D.md?x=javascript:\">"),
            ("<iframe srcdoc=\"<script>x</script>\">", "<iframe>"),
            // Pieces that only become a tag once something between them is gone.
            ("<<!-- -->script>x", "&lt;script>x"),
            ("<scr<script></script>ipt>x", "ipt>x"),
            // A tag hidden in an attribute of a tag that is only text to a browser.
            ("<style><a title=\"</style><img src=x onerror=y>\">", "<style><a title=\"&lt;/style&gt;&lt;img src=x onerror=y&gt;\">"),
            ("<!-- <img onerror=x> -->a", "a"),
            ("<!-- a", "&lt;!-- a"),
            ("<a href=\"x", "&lt;a href=\"x"),
            ("a < b </> <é", "a &lt; b  &lt;é"),
            ("<b></B >", "<b></B>"),
        ] {
            assert_eq!(clean_html(from), to, "{from}");
        }
    }

    #[test]
    fn only_text_that_is_not_kept_is_named_at_exit() {
        let dir = temp_dir("unsaved");
        let mut s = State::from_saved(Saved { text: "a".into(), ..Default::default() }, dir.join("d.json"));
        assert_eq!(s.unsaved(), None, "comes back as a draft");
        s.store_ok = false;
        assert!(s.unsaved().is_some());
        s.path = Some(dir.join("x.md"));
        assert_eq!(s.unsaved().as_deref(), Some("x.md"));
        s.clean = Some(hash_of("a"));
        assert_eq!(s.unsaved(), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn saving_asks_when_the_file_is_not_the_one_known() {
        let dir = temp_dir("conflict");
        let path = dir.join("a.md");
        // After a restart: no stamp, only the hash of what was read.
        let doc = Doc { text: "mine\n".into(), crlf: false, hash: hash_of("mine\n"), stamp: None, clean: Some(hash_of("old\n")) };
        let saved = |m: Msg| matches!(m, Msg::Saved(_, _, Ok(_)));
        let on_disk = || std::fs::read(&path).unwrap();
        for other in [&b"theirs\n"[..], b"\xff\xfe"] {
            std::fs::write(&path, other).unwrap();
            assert!(matches!(write_doc(path.clone(), &doc, false), Msg::Conflict));
            assert_eq!(on_disk(), other);
        }
        assert!(saved(write_doc(path.clone(), &doc, true)));
        assert_eq!(on_disk(), b"mine\n");
        // Unchanged since it was read, already the same text, or gone: written.
        std::fs::write(&path, "old\n").unwrap();
        assert!(saved(write_doc(path.clone(), &doc, false)));
        assert!(saved(write_doc(path.clone(), &doc, false)));
        std::fs::remove_file(&path).unwrap();
        assert!(saved(write_doc(path.clone(), &doc, false)));
        assert_eq!(on_disk(), b"mine\n");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_failed_draft_write_is_tried_again() {
        let dir = temp_dir("retry");
        let ctx = egui::Context::default();
        // A file where the draft's folder should be: writing fails.
        std::fs::write(dir.join("f"), "x").unwrap();
        let mut st = State::from_saved(Saved { text: "chữ".into(), ..Default::default() }, dir.join("f").join("draft.json"));
        st.changed(0.0);
        st.autosave(&ctx, 10.0);
        assert!(st.dirty_at.is_none() && st.saver.is_some());
        while !st.saver.as_ref().unwrap().is_finished() {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        st.autosave(&ctx, 11.0);
        assert!(st.dirty_at == Some(11.0 + SAVE_RETRY) && st.save_failed);
        // It fails again while the page goes away: written on the way out.
        st.autosave(&ctx, 60.0);
        assert!(st.dirty_at.is_none());
        st.store = dir.join("draft.json");
        st.flush();
        assert_eq!(load_saved(&st.store).saved.text, "chữ");
        drop(st);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn mixed_line_ends_stay_on_lines_not_edited() {
        let raw = "a\nb\r\nc\nd\n";
        let (s, crlf) = split_eol(raw.to_string());
        assert_eq!((s.as_str(), crlf), ("a\nb\nc\nd\n", false));
        assert_eq!(keep_eol(&s, Some(raw), crlf), raw);
        assert_eq!(keep_eol("a\nb\nc\nd\nmới\n", Some(raw), crlf), "a\nb\r\nc\nd\nmới\n");
        assert!(split_eol("a\r\nb\r\nc\n".to_string()).1);
        // One kind only, or no file: all lines alike.
        assert_eq!(keep_eol("a\nb\n", Some("a\r\n"), true), "a\r\nb\r\n");
        assert_eq!(keep_eol("a\nb", None, false), "a\nb");
    }

    #[test]
    fn export_carries_its_images_and_diagrams() {
        let dir = temp_dir("embed");
        std::fs::create_dir_all(dir.join("images")).unwrap();
        std::fs::write(dir.join("images").join("a.png"), b"hi").unwrap();
        let body = |s: &str| html_body_with(s, false, |evs| embed_events(evs, Some(&dir), |c| c.contains("graph").then(|| ("data:x".to_string(), 80)), &Room::new(EMBED_TOTAL)));
        assert_eq!(body("![A](images/a.png)"), "<p><img src=\"data:image/png;base64,aGk=\" alt=\"A\" /></p>\n");
        // Missing files and web images stay as written.
        assert!(body("![A](images/b.png)").contains("src=\"images/b.png\""));
        assert!(body("![A](https://x.io/a.png)").contains("src=\"https://x.io/a.png\""));
        assert_eq!(body("```mermaid\ngraph LR\n```"), "<p class=\"diagram\"><img src=\"data:x\" width=\"80\" alt=\"Mermaid\"></p>\n");
        assert_eq!(body("```mermaid\noops\n```"), html_body("```mermaid\noops\n```"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn pasted_pictures_never_replace_a_file() {
        let dir = temp_dir("paste");
        let img = egui::ColorImage::filled([2, 1], Color32::RED);
        let a = save_pasted(&dir, "bài viết", &img).unwrap();
        let b = save_pasted(&dir, "bài viết", &img).unwrap();
        assert_eq!(a, dir.join("images").join("bài-viết-1.png"));
        assert_eq!(b, dir.join("images").join("bài-viết-2.png"));
        assert!(std::fs::read(&a).unwrap().starts_with(b"\x89PNG"));
        assert_eq!(image_markdown(&a, Some(&dir)), "![bài-viết-1](images/bài-viết-1.png)");
        assert!(save_pasted(&dir, "x", &egui::ColorImage::filled([0, 0], Color32::RED)).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
