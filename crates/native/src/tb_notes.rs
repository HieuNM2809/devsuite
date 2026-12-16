//! Toolbox page "Ghi chú": quick Markdown notes and a todo list, kept in native-tb-notes.json.
//!
//! Notes: a list (pinned first, then the latest edit), search across titles, contents and tags
//! that ignores case and Vietnamese marks ("#tag" and the tag chips filter by tag), a Markdown
//! editor with a rendered view whose checkboxes can be ticked and whose `[[title]]` links open (or
//! create) another note (renaming a note updates the links to it), backlinks, a word count, a sort menu (latest edit / newest / title), duplicate (Ctrl+D), the matching line shown
//! (highlighted) in the list while searching, and export of a note to a .md file. Todo: tasks with a due date and a priority, a done toggle, filters (all / today /
//! overdue / done) and reordering by drag or the up/down buttons. Deleting moves notes and tasks
//! to "Thùng rác", where they can be restored, deleted one by one or emptied for good (each
//! after a confirmation); right after a delete a "Hoàn tác" bar (or Ctrl+Z) puts it back. Markdown
//! files import as notes, and every note exports to a folder as .md files (never over a file
//! already there). A failed write is retried and the data is written again on close.
//!
//! Every change is saved after a short pause by a writer thread: the JSON goes to a temp file
//! which is then renamed over the real one, so a crash never leaves half a file behind.

use crate::i18n::{t, tf};
use crate::icons;
use crate::kit;
use crate::theme::Palette;
use chrono::{Datelike, NaiveDate, TimeZone};
use eframe::egui::{self, Color32, RichText, Sense, Stroke, Vec2};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};

/// Seconds of quiet after the last edit before the data is written.
const SAVE_DELAY: f64 = 0.6;
/// Below this width the notes view shows either the list or the editor, not both.
const NARROW: f32 = 560.0;
/// The height of the status bar.
const STATUS_H: f32 = 24.0;

/// The fields of a note have ids of their own: with one id for every note, Ctrl+Z after switching
/// notes put the text of the note left behind into the open one.
fn title_id(note: u64) -> egui::Id {
    egui::Id::NULL.with(("tb-notes-title", note))
}

fn body_id(note: u64) -> egui::Id {
    egui::Id::NULL.with(("tb-notes-body", note))
}

// ------------------------------------------------------------------ data

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
#[serde(default)]
pub struct Note {
    pub id: u64,
    pub title: String,
    pub body: String,
    pub pinned: bool,
    pub created: i64,
    pub updated: i64,
    /// Without the leading '#'.
    pub tags: Vec<String>,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
pub enum Prio {
    Low,
    #[default]
    Normal,
    High,
}

impl Prio {
    fn next(self) -> Prio {
        match self {
            Prio::Low => Prio::Normal,
            Prio::Normal => Prio::High,
            Prio::High => Prio::Low,
        }
    }
    fn label(self) -> &'static str {
        match self {
            Prio::Low => t("Thấp"),
            Prio::Normal => t("Vừa"),
            Prio::High => t("Cao"),
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
#[serde(default)]
pub struct Task {
    pub id: u64,
    pub text: String,
    /// "YYYY-MM-DD" (chrono here is built without serde).
    pub due: Option<String>,
    pub prio: Prio,
    pub done: bool,
    pub created: i64,
}

impl Task {
    fn due_date(&self) -> Option<NaiveDate> {
        self.due.as_deref().and_then(parse_iso)
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum Trashed {
    Note(Note),
    Task(Task),
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct TrashItem {
    /// When it was deleted (ms).
    pub at: i64,
    #[serde(flatten)]
    pub item: Trashed,
}

/// The order of the note list (pinned notes always come first).
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
pub enum NoteSort {
    /// Latest edit first.
    #[default]
    Updated,
    /// Newest first.
    Created,
    /// A to Z, marks ignored.
    Title,
}

impl NoteSort {
    fn label(self) -> &'static str {
        match self {
            NoteSort::Updated => t("Sửa gần nhất"),
            NoteSort::Created => t("Tạo gần nhất"),
            NoteSort::Title => t("Tiêu đề A–Z"),
        }
    }
}

/// Note ids in list order: pinned first, then by `sort`.
pub fn sort_notes(notes: &[Note], sort: NoteSort) -> Vec<u64> {
    let mut v: Vec<(&Note, String)> = notes.iter().map(|n| (n, if sort == NoteSort::Title { fold(&display_title(n)) } else { String::new() })).collect();
    v.sort_by(|(a, ka), (b, kb)| {
        let by = match sort {
            NoteSort::Updated => b.updated.cmp(&a.updated),
            NoteSort::Created => b.created.cmp(&a.created),
            NoteSort::Title => ka.cmp(kb),
        };
        b.pinned.cmp(&a.pinned).then(by).then(b.id.cmp(&a.id))
    });
    v.into_iter().map(|(n, _)| n.id).collect()
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
#[serde(default)]
pub struct Data {
    pub version: u32,
    pub notes: Vec<Note>,
    pub tasks: Vec<Task>,
    pub trash: Vec<TrashItem>,
    pub next_id: u64,
    pub sort: NoteSort,
}

impl Data {
    fn new_id(&mut self) -> u64 {
        self.next_id = self.next_id.max(1);
        let id = self.next_id;
        self.next_id += 1;
        id
    }

    /// Makes `next_id` larger than every id in the file (a hand-edited file may be off).
    fn fix_ids(&mut self) {
        let max = self
            .notes
            .iter()
            .map(|n| n.id)
            .chain(self.tasks.iter().map(|t| t.id))
            .chain(self.trash.iter().map(|t| match &t.item {
                Trashed::Note(n) => n.id,
                Trashed::Task(t) => t.id,
            }))
            .max()
            .unwrap_or(0);
        self.next_id = self.next_id.max(max + 1);
        self.version = 1;
    }

    /// Moves a note to the trash.
    fn trash_note(&mut self, id: u64, now: i64) {
        if let Some(i) = self.notes.iter().position(|n| n.id == id) {
            let n = self.notes.remove(i);
            self.trash.push(TrashItem { at: now, item: Trashed::Note(n) });
        }
    }

    fn trash_task(&mut self, id: u64, now: i64) {
        if let Some(i) = self.tasks.iter().position(|t| t.id == id) {
            let t = self.tasks.remove(i);
            self.trash.push(TrashItem { at: now, item: Trashed::Task(t) });
        }
    }

    /// Puts the trash entry `i` back where it came from.
    fn restore(&mut self, i: usize) {
        if i >= self.trash.len() {
            return;
        }
        match self.trash.remove(i).item {
            Trashed::Note(n) => self.notes.push(n),
            Trashed::Task(t) => self.tasks.push(t),
        }
    }

    /// Undoes a delete: takes the trash entries of `items` (id, the task's index before the delete)
    /// back out, notes to the list and tasks to their old places. Entries no longer in the trash
    /// (restored or purged since) are skipped. Returns how many came back.
    fn untrash(&mut self, items: &[(u64, usize)]) -> usize {
        let mut items = items.to_vec();
        // Inserting from the lowest old index up puts every task back exactly where it was.
        items.sort_by_key(|x| x.1);
        let mut n = 0;
        for (id, at) in items {
            let Some(i) = self.trash.iter().rposition(|t| trashed_id(&t.item) == id) else { continue };
            match self.trash.remove(i).item {
                Trashed::Note(x) => self.notes.push(x),
                Trashed::Task(x) => {
                    let at = at.min(self.tasks.len());
                    self.tasks.insert(at, x);
                }
            }
            n += 1;
        }
        n
    }
}

fn trashed_id(t: &Trashed) -> u64 {
    match t {
        Trashed::Note(n) => n.id,
        Trashed::Task(t) => t.id,
    }
}

// ------------------------------------------------------------------ persistence

fn data_path() -> PathBuf {
    devsuite_server::default_data_dir().join("native-tb-notes.json")
}

fn no_write() -> bool {
    std::env::var_os("DEVSUITE_NATIVE_SHOT").is_some()
}

/// Reads the file: `Ok(None)` when there is none yet, `Err` when it cannot be read or parsed.
pub fn load_from(path: &Path) -> Result<Option<Data>, String> {
    let text = match std::fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.to_string()),
    };
    let mut d: Data = serde_json::from_str(text.trim_start_matches('\u{feff}')).map_err(|e| e.to_string())?;
    d.fix_ids();
    Ok(Some(d))
}

/// Writes `text` to a temp file next to `path`, then renames it over `path`.
pub fn write_atomic(path: &Path, text: &str) -> std::io::Result<()> {
    crate::theme::write_atomic(path, text).map_err(std::io::Error::other)
}

/// Copies a file that could not be loaded next to it as "….json.bad-<date>-<time>" (with
/// "-2", "-3"… added when that name is taken), never writing over an earlier copy.
/// `Ok(None)` when there is no file to keep; `Err` when the copy could not be made, and then
/// the file must not be written over.
pub(crate) fn copy_aside(path: &Path) -> std::io::Result<Option<PathBuf>> {
    use std::io::Write;
    let bytes = match std::fs::read(path) {
        Ok(b) => b,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("json").to_string();
    let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S").to_string();
    for n in 1..1000 {
        let name = if n == 1 { format!("{}.bad-{}", ext, stamp) } else { format!("{}.bad-{}-{}", ext, stamp, n) };
        let bak = path.with_extension(name);
        match std::fs::OpenOptions::new().write(true).create_new(true).open(&bak) {
            Ok(mut f) => {
                if let Err(e) = f.write_all(&bytes).and_then(|_| f.sync_all()) {
                    drop(f);
                    let _ = std::fs::remove_file(&bak);
                    return Err(e);
                }
                return Ok(Some(bak));
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    Err(std::io::Error::other("no free backup name"))
}

/// Before the first write over a file that could not be loaded: copies it aside. `Ok` means
/// writing is allowed; on `Err`, `bad` stays set (and writes stay blocked) until a copy is made.
fn keep_bad_file(path: &Path, bad: &mut bool) -> Result<(), String> {
    if !*bad {
        return Ok(());
    }
    copy_aside(path).map_err(|e| e.to_string())?;
    *bad = false;
    Ok(())
}

/// The writer thread: always writes the newest snapshot waiting in the queue. `result` holds
/// how the last write went (`Ok` or the error) until the page reads it.
struct Saver {
    tx: Option<mpsc::Sender<(PathBuf, String)>>,
    handle: Option<std::thread::JoinHandle<()>>,
    result: Arc<Mutex<Option<Result<(), String>>>>,
}

impl Saver {
    fn start() -> Saver {
        let (tx, rx) = mpsc::channel::<(PathBuf, String)>();
        let result = Arc::new(Mutex::new(None));
        let err = result.clone();
        let handle = std::thread::Builder::new()
            .name("tb-notes-save".into())
            .spawn(move || {
                while let Ok(mut job) = rx.recv() {
                    while let Ok(newer) = rx.try_recv() {
                        job = newer;
                    }
                    let r = write_atomic(&job.0, &job.1).map_err(|e| e.to_string());
                    if let Ok(mut g) = err.lock() {
                        *g = Some(r);
                    }
                }
            })
            .ok();
        Saver { tx: Some(tx), handle, result }
    }

    /// Queues a write; gives the text back when the writer thread is not running.
    fn send(&self, path: PathBuf, text: String) -> Result<(), String> {
        match &self.tx {
            Some(tx) => tx.send((path, text)).map_err(|e| (e.0).1),
            None => Err(text),
        }
    }

    /// Lets the queue drain and waits for the thread.
    fn finish(&mut self) {
        self.tx = None;
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

// ------------------------------------------------------------------ undo bar

/// How long the "Hoàn tác" bar stays after a delete, in seconds.
pub(crate) const UNDO_SECS: f64 = 10.0;

/// What the undo bar asks for this frame.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum UndoAct {
    Keep,
    Undo,
    Close,
}

/// When the undo bar closes, given the pointer is on it now or not: never within 2 s of the
/// pointer leaving it, so it does not vanish while the user reaches for "Hoàn tác".
pub(crate) fn undo_until(until: f64, now: f64, hovered: bool) -> f64 {
    if hovered {
        until.max(now + 2.0)
    } else {
        until
    }
}

/// A small floating bar at the bottom centre of `area` with `msg` and a "Hoàn tác" button, until
/// egui time `until` (pushed back while the pointer is on the bar). Ctrl+Z undoes too while no
/// text field has the focus (a focused field keeps its own undo). Shared by the notes, snippets
/// and cheat sheet pages.
pub(crate) fn undo_bar(ctx: &egui::Context, p: &Palette, area: egui::Rect, key: &str, msg: &str, until: &mut f64) -> UndoAct {
    let now = ctx.input(|i| i.time);
    if now >= *until {
        return UndoAct::Close;
    }
    let mut act = UndoAct::Keep;
    if ctx.memory(|m| m.focused()).is_none() && ctx.input_mut(|i| i.consume_shortcut(&egui::KeyboardShortcut::new(egui::Modifiers::COMMAND, egui::Key::Z))) {
        act = UndoAct::Undo;
    }
    let text_w = (area.width() - 200.0).clamp(80.0, 380.0);
    let shown_bar = egui::Area::new(egui::Id::NULL.with(("tb-undo-bar", key)))
        .order(egui::Order::Foreground)
        .pivot(egui::Align2::CENTER_BOTTOM)
        .fixed_pos(egui::pos2(area.center().x, area.bottom() - 12.0))
        .show(ctx, |ui| {
            egui::Frame::new()
                .fill(p.bg)
                .stroke(Stroke::new(1.0, crate::theme::border2(p)))
                .corner_radius(8)
                // A shadow lifts the bar off a page of the same colour.
                .shadow(egui::epaint::Shadow { offset: [0, 4], blur: 16, spread: 0, color: Color32::from_black_alpha(if p.dark { 100 } else { 32 }) })
                .inner_margin(egui::Margin { left: 12, right: 6, top: 5, bottom: 5 }).show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    let shown = kit::elide(ui, msg, text_w, 13.0);
                    let r = ui.label(RichText::new(&shown).size(13.0).color(p.fg));
                    if shown != msg {
                        r.on_hover_text(msg);
                    }
                    if kit::btn(ui, p, "history", t("Hoàn tác")).on_hover_text("Ctrl+Z").clicked() {
                        act = UndoAct::Undo;
                    }
                    if kit::icon_btn(ui, p, "close", t("Đóng")).clicked() && act == UndoAct::Keep {
                        act = UndoAct::Close;
                    }
                });
            });
        });
    let hovered = ctx.pointer_hover_pos().is_some_and(|pos| shown_bar.response.rect.contains(pos));
    *until = undo_until(*until, now, hovered);
    if act == UndoAct::Keep {
        ctx.request_repaint_after(std::time::Duration::from_secs_f64((*until - now).max(0.05)));
    }
    act
}

// ------------------------------------------------------------------ shared widgets

/// Cuts text with "…" to `width` as drawn in the semibold face: `kit::elide` measures the regular
/// one, which is narrower, so a long bold title ran up to whatever comes after it.
pub(crate) fn elide_semibold(ui: &egui::Ui, text: &str, width: f32, size: f32) -> String {
    let font = egui::FontId::new(size, crate::theme::semibold());
    kit::elide_with(text, width, |s| ui.fonts_mut(|f| f.layout_no_wrap(s.to_string(), font.clone(), Color32::WHITE).size().x))
}

/// A frameless 30 px title field. While it has no focus a title too long for it ends in "…" (the
/// whole title on hover) instead of being cut through a letter.
pub(crate) fn title_edit(ui: &mut egui::Ui, p: &Palette, id: egui::Id, text: &mut String, size: f32, width: f32) -> egui::Response {
    let focused = ui.memory(|m| m.has_focus(id));
    let font = egui::FontId::new(size, crate::theme::semibold());
    let full = text.clone();
    let mut cut = false;
    let mut lay = |ui: &egui::Ui, buf: &dyn egui::TextBuffer, width: f32| {
        let mut job = egui::text::LayoutJob::simple_singleline(buf.as_str().to_string(), font.clone(), p.fg);
        if !focused {
            job.wrap = egui::text::TextWrapping::truncate_at_width(width);
        }
        let g = ui.fonts_mut(|f| f.layout_job(job));
        cut = g.elided;
        g
    };
    let te = egui::TextEdit::singleline(text)
        .id(id)
        .hint_text(t("Tiêu đề"))
        .font(font.clone())
        .frame(egui::Frame::NONE)
        .desired_width(width)
        .min_size(egui::vec2(0.0, 30.0))
        .align(egui::Align2::LEFT_CENTER)
        .layouter(&mut lay);
    let r = ui.add(te);
    if cut { r.on_hover_text(full) } else { r }
}

/// How many chips of these `widths` fit in `rows` rows `width` wide, the first one at x `start`.
/// When not all do, room for a closing "+N" chip `more` wide is kept.
pub(crate) fn chips_that_fit(widths: &[f32], start: f32, width: f32, gap: f32, rows: usize, more: f32) -> usize {
    let fits = |n: usize, tail: Option<f32>| {
        let (mut x, mut row) = (start, 1);
        for w in widths[..n].iter().copied().chain(tail) {
            if x > 0.0 && x + w > width {
                row += 1;
                x = 0.0;
            }
            x += w + gap;
        }
        row <= rows
    };
    if fits(widths.len(), None) {
        return widths.len();
    }
    (0..widths.len()).take_while(|&n| fits(n, Some(more))).last().unwrap_or(0)
}

// ------------------------------------------------------------------ text helpers

/// Lower case without Vietnamese marks (composed or combining): "Báo cáo" → "bao cao".
pub fn fold(s: &str) -> String {
    s.chars().filter(|c| !('\u{300}'..='\u{36f}').contains(c)).map(crate::palette::fold).collect()
}

/// True when every word of `query` is somewhere in the title, the body or the tags. A word
/// starting with '#' must be the start of one of the note's tags ("#vi" finds "#việc").
pub fn note_matches(n: &Note, query: &str) -> bool {
    let q = fold(query);
    let words: Vec<&str> = q.split_whitespace().collect();
    if words.is_empty() {
        return true;
    }
    let tags: Vec<String> = n.tags.iter().map(|t| fold(t)).collect();
    let hay = fold(&format!("{}\n{}\n{}", n.title, n.body, n.tags.join(" ")));
    words.iter().all(|w| match w.strip_prefix('#') {
        Some(tag) if !tag.is_empty() => tags.iter().any(|t| t.starts_with(tag)),
        _ => hay.contains(w),
    })
}

/// A tag as stored: trimmed, without leading '#', inner whitespace made '-'.
pub fn clean_tag(s: &str) -> String {
    s.trim().trim_start_matches('#').split_whitespace().collect::<Vec<_>>().join("-")
}

/// Adds the tags typed in `input` (split on ',' and spaces) that the note does not have yet
/// (case-insensitive). Returns whether any was added.
pub fn add_tags(tags: &mut Vec<String>, input: &str) -> bool {
    let mut added = false;
    for part in input.split([',', ' ']) {
        let tg = clean_tag(part);
        if !tg.is_empty() && !tags.iter().any(|x| x.to_lowercase() == tg.to_lowercase()) {
            tags.push(tg);
            added = true;
        }
    }
    added
}

/// Every tag in use with how many notes carry it: most used first, then by name.
pub fn tag_counts(notes: &[Note]) -> Vec<(String, usize)> {
    let mut out: Vec<(String, usize)> = Vec::new();
    for tg in notes.iter().flat_map(|n| n.tags.iter()) {
        match out.iter_mut().find(|x| x.0.to_lowercase() == tg.to_lowercase()) {
            Some(x) => x.1 += 1,
            None => out.push((tg.clone(), 1)),
        }
    }
    out.sort_by(|a, b| b.1.cmp(&a.1).then(fold(&a.0).cmp(&fold(&b.0))));
    out
}

pub fn has_tag(n: &Note, tag: &str) -> bool {
    n.tags.iter().any(|x| x.to_lowercase() == tag.to_lowercase())
}

/// A note as a Markdown file: the title as a heading, the tags, then the body.
pub fn note_markdown(n: &Note) -> String {
    let mut s = String::new();
    if !n.title.trim().is_empty() {
        s.push_str(&format!("# {}\n\n", n.title.trim()));
    }
    if !n.tags.is_empty() {
        s.push_str(&n.tags.iter().map(|t| format!("#{t}")).collect::<Vec<_>>().join(" "));
        s.push_str("\n\n");
    }
    s.push_str(n.body.trim_end());
    s.push('\n');
    s
}

/// A file name for exporting a note: its title without characters Windows refuses, ".md".
pub fn md_file_name(n: &Note) -> String {
    let title = if n.title.trim().is_empty() && n.body.trim().is_empty() { String::new() } else { display_title(n) };
    let clean: String = title.chars().map(|c| if c.is_control() || "<>:\"/\\|?*".contains(c) { ' ' } else { c }).collect();
    let mut name = clean.split_whitespace().collect::<Vec<_>>().join(" ");
    name = name.trim_matches(['.', ' ']).chars().take(80).collect::<String>().trim_end_matches(['.', ' ']).to_string();
    if name.is_empty() {
        name = "ghi-chu".into();
    }
    // Windows keeps device names for itself whatever the extension ("Con.md" is the console):
    // a note titled "Con" (a common Vietnamese word) would fail to export.
    // Only the part before the first dot counts ("nul.tar", "Con .x"), so "_" goes right after it.
    let head = name.split('.').next().unwrap_or_default().trim_end().len();
    let upper = name[..head].to_ascii_uppercase();
    let device = matches!(upper.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || (upper.len() == 4 && (upper.starts_with("COM") || upper.starts_with("LPT")) && upper.as_bytes()[3].is_ascii_digit());
    if device {
        name.insert(head, '_');
    }
    format!("{name}.md")
}

/// A note read from a Markdown file, in the shape `note_markdown` writes: a first "# " line is
/// the title and a line of only #tags right after it the tags; the rest is the body. A file
/// without such a heading takes its file name (`stem`, without ".md") as the title.
/// Returns (title, tags, body).
pub fn note_from_markdown(stem: &str, text: &str) -> (String, Vec<String>, String) {
    let text = text.trim_start_matches('\u{feff}').replace("\r\n", "\n");
    let mut lines = text.lines().peekable();
    while lines.peek().is_some_and(|l| l.trim().is_empty()) {
        lines.next();
    }
    let mut title = stem.trim().to_string();
    if let Some(h) = lines.peek().and_then(|l| l.trim_end().strip_prefix("# ")) {
        title = h.trim().to_string();
        lines.next();
        while lines.peek().is_some_and(|l| l.trim().is_empty()) {
            lines.next();
        }
    }
    let mut tags = Vec::new();
    let is_tag_line = |l: &str| {
        let words: Vec<&str> = l.split_whitespace().collect();
        // "#!" is a shebang ("#!/bin/sh"), not a tag.
        !words.is_empty() && words.iter().all(|w| w.starts_with('#') && w.chars().nth(1).is_some_and(|c| c != '#' && c != '!'))
    };
    if lines.peek().is_some_and(|l| is_tag_line(l)) {
        add_tags(&mut tags, lines.next().unwrap_or_default());
        while lines.peek().is_some_and(|l| l.trim().is_empty()) {
            lines.next();
        }
    }
    let body = lines.collect::<Vec<_>>().join("\n").trim_end().to_string();
    (title, tags, body)
}

/// A file name not in `taken` (compared ignoring case, as Windows does): `name`, else
/// "stem (2).ext", "stem (3).ext"… The name returned is added to `taken`.
pub fn unique_name(name: &str, taken: &mut std::collections::HashSet<String>) -> String {
    let (stem, ext) = match name.rfind('.') {
        Some(i) if i > 0 => (&name[..i], &name[i..]),
        _ => (name, ""),
    };
    let mut out = name.to_string();
    let mut n = 2;
    while taken.contains(&out.to_lowercase()) {
        out = format!("{stem} ({n}){ext}");
        n += 1;
    }
    taken.insert(out.to_lowercase());
    out
}

/// A line of Markdown without its leading marks ("# ", "- [ ] ", "> ").
fn plain_line(l: &str) -> String {
    let mut s = l.trim();
    loop {
        let before = s;
        s = s.trim_start_matches('#').trim_start_matches('>').trim_start();
        for m in ["- [ ] ", "- [x] ", "- [X] ", "* [ ] ", "* [x] ", "- ", "* ", "+ "] {
            if let Some(r) = s.strip_prefix(m) {
                s = r;
            }
        }
        if s == before {
            break;
        }
    }
    s.replace("**", "").replace('`', "")
}

/// The title shown for a note: its own, else the first line of the body.
pub fn display_title(n: &Note) -> String {
    let t = n.title.trim();
    if !t.is_empty() {
        return t.to_string();
    }
    n.body.lines().map(plain_line).find(|l| !l.is_empty()).unwrap_or_else(|| t_untitled().to_string())
}

fn t_untitled() -> &'static str {
    t("Không tiêu đề")
}

/// A line of the body for the list (the first one that is not the shown title).
fn snippet(n: &Note) -> String {
    let title = display_title(n);
    n.body.lines().map(plain_line).find(|l| !l.is_empty() && *l != title).unwrap_or_default()
}

/// While searching: the first body line holding a search word (marks and case ignored; "#tag"
/// words are left out), shortened to start a little before the match so the match stays in view.
/// `None` when no body line matches (the title or the tags did).
pub fn search_line(n: &Note, query: &str) -> Option<String> {
    let q = query.split_whitespace().filter(|w| !w.starts_with('#')).collect::<Vec<_>>().join(" ");
    if q.is_empty() {
        return None;
    }
    // Only for a body that has every word, as the search itself asks; a line then shows where
    // the first of them is.
    if q.split_whitespace().any(|w| crate::tb_snippets::match_ranges(&n.body, w).is_empty()) {
        return None;
    }
    for line in n.body.lines() {
        let l = plain_line(line);
        let Some(r) = crate::tb_snippets::match_ranges(&l, &q).into_iter().next() else { continue };
        let before = l[..r.start].chars().count();
        if before <= 24 {
            return Some(l);
        }
        let rest: String = l.chars().skip(before - 12).collect();
        return Some(format!("…{}", rest.trim_start()));
    }
    None
}

/// A copy of a note: new id, " (bản sao)" after the shown title, not pinned, made `now`.
pub fn duplicate_of(n: &Note, id: u64, now: i64) -> Note {
    Note { id, title: format!("{}{}", display_title(n), t(" (bản sao)")), body: n.body.clone(), pinned: false, created: now, updated: now, tags: n.tags.clone() }
}

fn local(ms: i64) -> Option<chrono::DateTime<chrono::Local>> {
    chrono::Local.timestamp_millis_opt(ms).single()
}

/// "14:05" today, "Hôm qua", else "03/12" (with the year when it is another year).
pub fn when(ms: i64, now: i64) -> String {
    let (Some(d), Some(n)) = (local(ms), local(now)) else { return String::new() };
    let (dd, nd) = (d.date_naive(), n.date_naive());
    if dd == nd {
        d.format("%H:%M").to_string()
    } else if nd.pred_opt() == Some(dd) {
        t("Hôm qua").to_string()
    } else if dd.year() == nd.year() {
        d.format("%d/%m").to_string()
    } else {
        d.format("%d/%m/%Y").to_string()
    }
}

fn parse_iso(s: &str) -> Option<NaiveDate> {
    let mut it = s.trim().splitn(3, '-');
    let y = it.next()?.parse().ok()?;
    let m = it.next()?.parse().ok()?;
    let d = it.next()?.parse().ok()?;
    NaiveDate::from_ymd_opt(y, m, d)
}

fn iso(d: NaiveDate) -> String {
    d.format("%Y-%m-%d").to_string()
}

/// A due date as typed: "hôm nay"/"today", "mai"/"tomorrow", "+3" (days from today),
/// "dd/mm", "dd/mm/yyyy" or "yyyy-mm-dd". `Some(None)` for an empty text (no due date),
/// `None` when it cannot be read.
pub fn parse_due(s: &str, today: NaiveDate) -> Option<Option<NaiveDate>> {
    let f = fold(s.trim());
    let f = f.trim();
    if f.is_empty() {
        return Some(None);
    }
    let day = |n: i64| today.checked_add_signed(chrono::Duration::days(n));
    match f {
        "hom nay" | "nay" | "today" => return Some(Some(today)),
        "mai" | "ngay mai" | "tomorrow" => return Some(day(1)),
        "mot" | "ngay mot" => return Some(day(2)),
        "hom qua" | "qua" | "yesterday" => return Some(day(-1)),
        _ => {}
    }
    if let Some(n) = f.strip_prefix('+') {
        return n.trim().parse::<i64>().ok().filter(|n| (0..=3650).contains(n)).and_then(day).map(Some);
    }
    if f.contains('-') {
        return parse_iso(f).map(Some);
    }
    let parts: Vec<&str> = f.split(['/', '.']).collect();
    let num = |i: usize| parts.get(i).and_then(|p| p.trim().parse::<u32>().ok());
    match parts.len() {
        2 => NaiveDate::from_ymd_opt(today.year(), num(1)?, num(0)?).map(Some),
        3 => {
            let mut y = num(2)? as i32;
            if y < 100 {
                y += 2000;
            }
            NaiveDate::from_ymd_opt(y, num(1)?, num(0)?).map(Some)
        }
        _ => None,
    }
}

/// A new task from the quick-add line: "@mai", "@25/12" or "@+3" sets the due date, a lone
/// "!" makes it high priority. Words it cannot read stay in the text.
pub fn quick_task(line: &str, today: NaiveDate) -> (String, Option<NaiveDate>, Prio) {
    let mut words = vec![];
    let mut due = None;
    let mut prio = Prio::Normal;
    let toks: Vec<&str> = line.split_whitespace().collect();
    let mut i = 0;
    while i < toks.len() {
        let w = toks[i];
        if w == "!" || w == "!!" {
            prio = Prio::High;
        } else if let Some(d) = w.strip_prefix('@').filter(|d| !d.is_empty()) {
            // "@hôm nay" / "@ngày mai": two words.
            let two = toks.get(i + 1).map(|n| format!("{d} {n}"));
            if let Some(Some(v)) = two.as_deref().and_then(|t| parse_due(t, today)).filter(|_| matches!(fold(d).as_str(), "hom" | "ngay")) {
                due = Some(v);
                i += 1;
            } else if let Some(Some(v)) = parse_due(d, today) {
                due = Some(v);
            } else {
                words.push(w);
            }
        } else {
            words.push(w);
        }
        i += 1;
    }
    (words.join(" "), due, prio)
}

/// How a due date reads in a chip.
fn due_label(d: NaiveDate, today: NaiveDate) -> String {
    let diff = (d - today).num_days();
    match diff {
        0 => t("Hôm nay").to_string(),
        1 => t("Mai").to_string(),
        -1 => t("Hôm qua").to_string(),
        _ if d.year() == today.year() => d.format("%d/%m").to_string(),
        _ => d.format("%d/%m/%Y").to_string(),
    }
}

// ------------------------------------------------------------------ todo logic

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Filter {
    #[default]
    All,
    Today,
    Overdue,
    Done,
}

pub fn task_visible(t: &Task, f: Filter, today: NaiveDate) -> bool {
    match f {
        Filter::All => true,
        Filter::Today => !t.done && t.due_date() == Some(today),
        Filter::Overdue => !t.done && t.due_date().is_some_and(|d| d < today),
        Filter::Done => t.done,
    }
}

/// Indexes of the tasks the filter shows, in list order.
pub fn visible(tasks: &[Task], f: Filter, today: NaiveDate) -> Vec<usize> {
    tasks.iter().enumerate().filter(|(_, t)| task_visible(t, f, today)).map(|(i, _)| i).collect()
}

/// Moves task `id` just before (or after, with `after`) task `target`.
pub fn move_to(tasks: &mut Vec<Task>, id: u64, target: u64, after: bool) -> bool {
    if id == target {
        return false;
    }
    let Some(from) = tasks.iter().position(|t| t.id == id) else { return false };
    let before = tasks.iter().map(|t| t.id).collect::<Vec<_>>();
    let t = tasks.remove(from);
    let Some(to) = tasks.iter().position(|x| x.id == target) else {
        tasks.insert(from, t);
        return false;
    };
    tasks.insert(if after { to + 1 } else { to }, t);
    tasks.iter().map(|t| t.id).collect::<Vec<_>>() != before
}

// ------------------------------------------------------------------ Markdown

#[derive(Clone, Default, Debug, PartialEq)]
pub struct Span {
    pub text: String,
    pub strong: bool,
    pub italic: bool,
    pub strike: bool,
    pub code: bool,
    pub link: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Marker {
    Bullet,
    Num(u64),
    /// Done, and the byte offset of the char inside "[ ]" in the source.
    Task(bool, usize),
}

#[derive(Clone, Debug, PartialEq)]
pub enum Blk {
    Heading(u8, Vec<Span>),
    Para(Vec<Span>, bool),
    Item(usize, Marker, Vec<Span>),
    Code(String),
    Rule,
}

/// A small Markdown reader for the rendered view: headings, paragraphs and quotes, nested
/// lists (bullets, numbers, checkboxes), code, links, bold, italic and strikethrough.
pub fn parse_md(text: &str) -> Vec<Blk> {
    use pulldown_cmark::{Event, Options, Parser, Tag, TagEnd};
    let mut out = vec![];
    let mut spans: Vec<Span> = vec![];
    let mut style = Span::default();
    let mut lists: Vec<Option<u64>> = vec![];
    let mut item: Option<(usize, Marker)> = None;
    let mut code: Option<String> = None;
    let mut quote = 0usize;
    let mut heading = 0u8;
    fn take(spans: &mut Vec<Span>) -> Vec<Span> {
        let mut v = std::mem::take(spans);
        while v.last().is_some_and(|s| s.text.trim().is_empty() && !s.code) {
            v.pop();
        }
        v
    }
    let emit_item = |out: &mut Vec<Blk>, item: &mut Option<(usize, Marker)>, spans: &mut Vec<Span>| {
        if let Some((d, m)) = item.take() {
            out.push(Blk::Item(d, m, take(spans)));
        }
    };
    for (ev, range) in Parser::new_ext(text, Options::ENABLE_TASKLISTS | Options::ENABLE_STRIKETHROUGH).into_offset_iter() {
        match ev {
            Event::Start(tag) => match tag {
                Tag::Heading { level, .. } => heading = level as u8,
                Tag::BlockQuote(_) => quote += 1,
                Tag::CodeBlock(_) => code = Some(String::new()),
                Tag::List(start) => {
                    emit_item(&mut out, &mut item, &mut spans);
                    lists.push(start);
                }
                Tag::Item => {
                    emit_item(&mut out, &mut item, &mut spans);
                    let depth = lists.len().saturating_sub(1);
                    let marker = match lists.last_mut() {
                        Some(Some(n)) => {
                            *n += 1;
                            Marker::Num(*n - 1)
                        }
                        _ => Marker::Bullet,
                    };
                    item = Some((depth, marker));
                }
                Tag::Paragraph => {
                    if item.is_some() && !spans.is_empty() {
                        spans.push(Span { text: " ".into(), ..Default::default() });
                    }
                }
                Tag::Emphasis => style.italic = true,
                Tag::Strong => style.strong = true,
                Tag::Strikethrough => style.strike = true,
                Tag::Link { dest_url, .. } => style.link = Some(dest_url.to_string()),
                _ => {}
            },
            Event::End(tag) => match tag {
                TagEnd::Heading(_) => {
                    out.push(Blk::Heading(heading.max(1), take(&mut spans)));
                    heading = 0;
                }
                TagEnd::Paragraph => {
                    if item.is_none() && !spans.is_empty() {
                        out.push(Blk::Para(take(&mut spans), quote > 0));
                    }
                }
                TagEnd::BlockQuote(_) => quote = quote.saturating_sub(1),
                TagEnd::CodeBlock => {
                    if let Some(c) = code.take() {
                        out.push(Blk::Code(c.trim_end_matches('\n').to_string()));
                    }
                }
                TagEnd::Item => {
                    emit_item(&mut out, &mut item, &mut spans);
                    if !spans.is_empty() {
                        out.push(Blk::Para(take(&mut spans), quote > 0));
                    }
                }
                TagEnd::List(_) => {
                    lists.pop();
                }
                TagEnd::Emphasis => style.italic = false,
                TagEnd::Strong => style.strong = false,
                TagEnd::Strikethrough => style.strike = false,
                TagEnd::Link => style.link = None,
                _ => {}
            },
            Event::Text(s) => match code.as_mut() {
                Some(c) => c.push_str(&s),
                None => spans.push(Span { text: s.to_string(), ..style.clone() }),
            },
            Event::Code(s) => spans.push(Span { text: s.to_string(), code: true, ..style.clone() }),
            Event::SoftBreak => spans.push(Span { text: " ".into(), ..style.clone() }),
            Event::HardBreak => spans.push(Span { text: "\n".into(), ..style.clone() }),
            Event::Html(s) | Event::InlineHtml(s) => {
                let s = s.trim();
                if !s.is_empty() && !s.starts_with("<!--") {
                    spans.push(Span { text: s.to_string(), code: true, ..Default::default() });
                }
            }
            Event::Rule => out.push(Blk::Rule),
            Event::TaskListMarker(done) => {
                if let Some((_, m)) = item.as_mut() {
                    if let Some(off) = text.get(range.clone()).and_then(|s| s.find('[')) {
                        *m = Marker::Task(done, range.start + off + 1);
                    }
                }
            }
            _ => {}
        }
    }
    emit_item(&mut out, &mut item, &mut spans);
    if !spans.is_empty() {
        out.push(Blk::Para(take(&mut spans), false));
    }
    wiki_blocks(out)
}

/// Splits text at `[[title]]` links: (text, None) pieces and (shown title, Some(title)) links.
/// A link needs a non-empty title on one line without brackets.
pub fn split_wiki(text: &str) -> Vec<(String, Option<String>)> {
    let mut out: Vec<(String, Option<String>)> = vec![];
    let mut rest = text;
    let mut plain = String::new();
    while let Some(s) = rest.find("[[") {
        let after = &rest[s + 2..];
        let Some(e) = after.find("]]") else { break };
        let inner = &after[..e];
        if inner.trim().is_empty() || inner.contains(['[', ']', '\n']) {
            // Not a link: keep "[" and look again from the next char.
            plain.push_str(&rest[..s + 1]);
            rest = &rest[s + 1..];
            continue;
        }
        plain.push_str(&rest[..s]);
        if !plain.is_empty() {
            out.push((std::mem::take(&mut plain), None));
        }
        out.push((inner.trim().to_string(), Some(inner.trim().to_string())));
        rest = &after[e + 2..];
    }
    plain.push_str(rest);
    if !plain.is_empty() {
        out.push((plain, None));
    }
    out
}

/// The titles a body links to with `[[title]]`, each once (marks and case ignored).
pub fn wiki_targets(body: &str) -> Vec<String> {
    let mut out: Vec<String> = vec![];
    for (_, l) in split_wiki(body) {
        if let Some(l) = l {
            if !out.iter().any(|x| fold(x) == fold(&l)) {
                out.push(l);
            }
        }
    }
    out
}

/// The note a `[[title]]` link opens: same shown title, marks and case ignored.
pub fn find_note(notes: &[Note], title: &str) -> Option<u64> {
    let want = fold(title.trim());
    notes.iter().find(|n| fold(&display_title(n)) == want).map(|n| n.id)
}

/// Notes (other than `id`) whose body links to note `id`, in list order of `notes`.
pub fn backlinks(notes: &[Note], id: u64) -> Vec<u64> {
    let Some(me) = notes.iter().find(|n| n.id == id) else { return vec![] };
    let mine = fold(&display_title(me));
    notes.iter().filter(|n| n.id != id && wiki_targets(&n.body).iter().any(|t| fold(t) == mine)).map(|n| n.id).collect()
}

/// The body with every `[[old]]` link (marks and case ignored) pointing at `new` instead, or
/// `None` when it has no such link. Other text, other links and their spacing stay as written.
pub fn rename_links(body: &str, old: &str, new: &str) -> Option<String> {
    let (want, new) = (fold(old.trim()), new.trim());
    if want.is_empty() || new.is_empty() || new.contains(['[', ']', '\n']) {
        return None;
    }
    let mut out = String::with_capacity(body.len());
    let mut rest = body;
    let mut hit = false;
    while let Some(s) = rest.find("[[") {
        let after = &rest[s + 2..];
        let Some(e) = after.find("]]") else { break };
        let inner = &after[..e];
        if inner.trim().is_empty() || inner.contains(['[', ']', '\n']) {
            out.push_str(&rest[..s + 1]);
            rest = &rest[s + 1..];
            continue;
        }
        out.push_str(&rest[..s]);
        if fold(inner.trim()) == want {
            out.push_str("[[");
            out.push_str(new);
            out.push_str("]]");
            hit = true;
        } else {
            out.push_str(&rest[s..s + 2 + e + 2]);
        }
        rest = &after[e + 2..];
    }
    out.push_str(rest);
    hit.then_some(out)
}

/// How many words a text has (runs of letters or digits; Markdown marks do not count).
pub fn word_count(s: &str) -> usize {
    s.split(|c: char| !(c.is_alphanumeric() || c == '\'' || ('\u{300}'..='\u{36f}').contains(&c))).filter(|w| w.chars().any(char::is_alphanumeric)).count()
}

/// Joins neighbouring plain spans of the same style (the Markdown reader splits text at
/// brackets), then turns `[[title]]` into links to "note:title".
fn wiki_spans(spans: Vec<Span>) -> Vec<Span> {
    let mut merged: Vec<Span> = vec![];
    for s in spans {
        match merged.last_mut() {
            Some(l) if !l.code && !s.code && l.link.is_none() && s.link.is_none() && l.strong == s.strong && l.italic == s.italic && l.strike == s.strike => l.text.push_str(&s.text),
            _ => merged.push(s),
        }
    }
    let mut out = vec![];
    for s in merged {
        if s.code || s.link.is_some() || !s.text.contains("[[") {
            out.push(s);
            continue;
        }
        for (text, link) in split_wiki(&s.text) {
            out.push(Span { text, link: link.map(|l| format!("note:{l}")), ..s.clone() });
        }
    }
    out
}

fn wiki_blocks(blocks: Vec<Blk>) -> Vec<Blk> {
    blocks
        .into_iter()
        .map(|b| match b {
            Blk::Heading(l, s) => Blk::Heading(l, wiki_spans(s)),
            Blk::Para(s, q) => Blk::Para(wiki_spans(s), q),
            Blk::Item(d, m, s) => Blk::Item(d, m, wiki_spans(s)),
            other => other,
        })
        .collect()
}

/// Ticks or unticks the checkbox whose mark is at byte `off` ("[ ]" ↔ "[x]").
pub fn toggle_task(text: &mut String, off: usize) -> bool {
    let Some(c) = text.get(off..off + 1) else { return false };
    let new = match c {
        " " => "x",
        "x" | "X" => " ",
        _ => return false,
    };
    if text.get(off.wrapping_sub(1)..off) != Some("[") {
        return false;
    }
    text.replace_range(off..off + 1, new);
    true
}

/// A key the note body handles itself before its text field sees it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum BodyKey {
    /// Enter: continues a list, task list or quote; on an empty item it ends the list.
    Enter,
    /// Ctrl+B: `**…**` around the selection, or off again.
    Bold,
    /// Ctrl+I: `*…*` around the selection, or off again.
    Italic,
}

/// The body after `key` with the selection `sel` (char indexes), or None when the key should do
/// what it always does (Enter outside a list). Same rules as the Markdown page.
pub fn body_edit(body: &str, sel: (usize, usize), key: BodyKey) -> Option<crate::tb_markdown::Edited> {
    use crate::tb_markdown::{enter_list, wrap_inline};
    match key {
        BodyKey::Enter => enter_list(body, sel),
        BodyKey::Bold => Some(wrap_inline(body, sel, "**", t("chữ đậm"))),
        BodyKey::Italic => Some(wrap_inline(body, sel, "*", t("chữ nghiêng"))),
    }
}

/// Enter in a list and Ctrl+B / Ctrl+I while the body has the focus, done before the field sees
/// the key. Returns whether the body changed.
fn body_keys(ctx: &egui::Context, id: egui::Id, body: &mut String) -> bool {
    use egui::{Key, KeyboardShortcut, Modifiers};
    if !ctx.memory(|m| m.has_focus(id)) {
        return false;
    }
    let Some(sel) = egui::TextEdit::load_state(ctx, id).and_then(|s| s.cursor.char_range()).map(|r| {
        let (a, b) = (r.primary.index.0, r.secondary.index.0);
        (a.min(b), a.max(b))
    }) else {
        return false;
    };
    // Enter only when nothing else was typed this frame: the edit is made on the text as it is now.
    let typing = ctx.input(|i| i.events.iter().any(|e| matches!(e, egui::Event::Text(_) | egui::Event::Ime(_) | egui::Event::Paste(_))));
    let key = if ctx.input_mut(|i| i.consume_shortcut(&KeyboardShortcut::new(Modifiers::COMMAND, Key::B))) {
        BodyKey::Bold
    } else if ctx.input_mut(|i| i.consume_shortcut(&KeyboardShortcut::new(Modifiers::COMMAND, Key::I))) {
        BodyKey::Italic
    } else if !typing && ctx.input(|i| i.key_pressed(Key::Enter) && i.modifiers.is_none()) {
        BodyKey::Enter
    } else {
        return false;
    };
    let Some(e) = body_edit(body, sel, key) else { return false };
    if key == BodyKey::Enter {
        ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Enter));
    }
    *body = e.text;
    let mut st = egui::TextEdit::load_state(ctx, id).unwrap_or_default();
    st.cursor.set_char_range(Some(egui::text::CCursorRange::two(egui::text::CCursor::new(e.sel.0), egui::text::CCursor::new(e.sel.1))));
    st.store(ctx, id);
    true
}

/// `[[title]]` links in the rendered view: which titles exist, and the one clicked.
struct Links<'a> {
    exists: &'a dyn Fn(&str) -> bool,
    open: Option<String>,
}

/// Draws the rendered note. Returns the checkbox offset to toggle, if one was clicked.
fn md_ui(ui: &mut egui::Ui, p: &Palette, blocks: &[Blk], lk: &mut Links) -> Option<usize> {
    let mut toggle = None;
    for (i, b) in blocks.iter().enumerate() {
        match b {
            Blk::Heading(l, s) => {
                ui.add_space(if i == 0 { 0.0 } else { 8.0 });
                let size = match l {
                    1 => 22.0,
                    2 => 18.5,
                    3 => 16.0,
                    _ => 14.5,
                };
                spans_ui(ui, p, lk, s, size, true);
                if *l <= 2 {
                    let y = ui.cursor().top() + 2.0;
                    ui.painter().hline(ui.max_rect().x_range(), y, Stroke::new(1.0, p.border));
                    ui.add_space(6.0);
                }
                ui.add_space(2.0);
            }
            Blk::Para(s, quote) => {
                if *quote {
                    let r = ui.horizontal(|ui| {
                        ui.add_space(12.0);
                        ui.vertical(|ui| spans_ui(ui, p, lk, s, 14.0, false));
                    });
                    let rr = r.response.rect;
                    ui.painter().rect_filled(egui::Rect::from_min_size(rr.min, egui::vec2(3.0, rr.height())), 1.5, p.border);
                } else {
                    spans_ui(ui, p, lk, s, 14.0, false);
                }
                ui.add_space(6.0);
            }
            Blk::Item(depth, m, s) => {
                ui.horizontal_top(|ui| {
                    ui.add_space(4.0 + *depth as f32 * 20.0);
                    match m {
                        Marker::Bullet => {
                            let (r, _) = ui.allocate_exact_size(egui::vec2(16.0, 20.0), Sense::hover());
                            let c = egui::pos2(r.center().x, r.top() + 10.0);
                            if *depth == 0 {
                                ui.painter().circle_filled(c, 2.6, p.fg2);
                            } else {
                                ui.painter().circle_stroke(c, 2.6, Stroke::new(1.2, p.fg2));
                            }
                        }
                        Marker::Num(n) => {
                            ui.add_sized(egui::vec2(22.0, 20.0), egui::Label::new(RichText::new(format!("{n}.")).size(14.0).color(p.fg2)));
                        }
                        Marker::Task(done, off) => {
                            let (r, resp) = ui.allocate_exact_size(egui::vec2(20.0, 20.0), Sense::click());
                            check_box(ui, p, egui::Rect::from_center_size(r.center(), Vec2::splat(15.0)), *done, resp.hovered());
                            if resp.on_hover_text(t("Đánh dấu xong / chưa xong")).clicked() {
                                toggle = Some(*off);
                            }
                        }
                    }
                    ui.vertical(|ui| {
                        let done = matches!(m, Marker::Task(true, _));
                        if done {
                            let s: Vec<Span> = s.iter().map(|x| Span { strike: true, ..x.clone() }).collect();
                            ui.scope(|ui| {
                                ui.visuals_mut().override_text_color = Some(p.fg3);
                                spans_ui(ui, p, lk, &s, 14.0, false);
                            });
                        } else {
                            spans_ui(ui, p, lk, s, 14.0, false);
                        }
                    });
                });
                ui.add_space(2.0);
            }
            Blk::Code(c) => {
                egui::Frame::new().fill(p.bg2).stroke(Stroke::new(1.0, p.border)).corner_radius(6).inner_margin(10).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal_top(|ui| {
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Min), |ui| {
                            if kit::icon_btn(ui, p, "copy", t("Chép")).clicked() {
                                ui.ctx().copy_text(c.clone());
                                kit::toast(ui.ctx(), kit::Kind::Ok, t("Đã chép"));
                            }
                            ui.with_layout(egui::Layout::left_to_right(egui::Align::Min), |ui| {
                                ui.add(egui::Label::new(RichText::new(c).monospace().size(12.5).color(p.fg)).wrap());
                            });
                        });
                    });
                });
                ui.add_space(6.0);
            }
            Blk::Rule => {
                ui.add_space(4.0);
                let y = ui.cursor().top();
                ui.painter().hline(ui.max_rect().x_range(), y, Stroke::new(1.0, p.border));
                ui.add_space(8.0);
            }
        }
    }
    toggle
}

fn spans_ui(ui: &mut egui::Ui, p: &Palette, lk: &mut Links, spans: &[Span], size: f32, heading: bool) {
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = egui::vec2(0.0, 2.0);
        for s in spans {
            let mut rt = RichText::new(&s.text).size(if s.code { size * 0.92 } else { size });
            if s.strong || heading {
                rt = rt.family(crate::theme::semibold());
            }
            if s.italic {
                rt = rt.italics();
            }
            if s.strike {
                rt = rt.strikethrough();
            }
            if s.code {
                rt = rt.monospace().background_color(p.bg2).color(if p.dark { Color32::from_rgb(0xce, 0x91, 0x78) } else { Color32::from_rgb(0xa3, 0x15, 0x15) });
            } else if heading {
                rt = rt.color(p.fg);
            }
            match &s.link {
                Some(url) if url.starts_with("note:") => {
                    let title = &url[5..];
                    let found = (lk.exists)(title);
                    let rt = if found { rt.color(p.accent) } else { rt.color(p.fg3).italics() };
                    let tip = if found { tf(format!("Mở ghi chú \"{}\"", title)) } else { tf(format!("Chưa có ghi chú \"{}\" — bấm để tạo", title)) };
                    if ui.link(rt).on_hover_text(tip).clicked() {
                        lk.open = Some(title.to_string());
                    }
                }
                Some(url) => {
                    let r = ui.link(rt.color(p.accent)).on_hover_text(url);
                    if r.clicked() && (url.starts_with("http://") || url.starts_with("https://") || url.starts_with("mailto:")) {
                        ui.ctx().open_url(egui::OpenUrl::new_tab(url));
                    }
                }
                None => {
                    ui.label(rt);
                }
            }
        }
    });
}

/// A 15 px rounded checkbox: accent filled with a tick when done.
fn check_box(ui: &egui::Ui, p: &Palette, r: egui::Rect, done: bool, hover: bool) {
    if done {
        ui.painter().rect_filled(r, 4.0, p.accent);
        icons::paint(ui, r.shrink(1.0), "check", 13.0, Color32::WHITE);
    } else {
        ui.painter().rect(r, 4.0, if hover { p.bg3 } else { p.bg }, Stroke::new(1.3, if hover { p.accent } else { crate::theme::border2(p) }), egui::StrokeKind::Inside);
    }
}

/// A 24 px button with a chevron pointing up or down (there is no up icon in the set).
fn arrow_btn(ui: &mut egui::Ui, p: &Palette, up: bool, enabled: bool, tip: &str) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(24.0), if enabled { Sense::click() } else { Sense::hover() });
    let (h, _) = if enabled { kit::anim(ui, &resp) } else { (0.0, 0.0) };
    if h > 0.0 {
        ui.painter().rect_filled(rect, 6.0, p.bg3.gamma_multiply(h));
    }
    let c = rect.center();
    let s = if up { -1.0 } else { 1.0 };
    let col = if enabled { kit::mix(p.fg2, p.fg, h) } else { p.fg3.gamma_multiply(0.45) };
    let pts = vec![c + egui::vec2(-4.5, -2.2 * s), c + egui::vec2(0.0, 2.3 * s), c + egui::vec2(4.5, -2.2 * s)];
    ui.painter().add(egui::Shape::line(pts, Stroke::new(1.7, col)));
    if enabled { resp.on_hover_text(tip) } else { resp }
}

/// How many checkboxes of a note are ticked, and how many there are (those in code do not count).
pub fn checklist(body: &str) -> (usize, usize) {
    // Parsed only when there can be one: this runs on every frame.
    if !body.contains("[ ]") && !body.contains("[x]") && !body.contains("[X]") {
        return (0, 0);
    }
    parse_md(body).iter().fold((0, 0), |(d, n), b| match b {
        Blk::Item(_, Marker::Task(done, _), _) => (d + usize::from(*done), n + 1),
        _ => (d, n),
    })
}

/// The width of a `chip`.
fn chip_width(ui: &egui::Ui, text: &str) -> f32 {
    ui.fonts_mut(|f| f.layout_no_wrap(text.to_string(), egui::FontId::proportional(11.5), Color32::WHITE).size().x) + 16.0
}

/// A small rounded chip (priority, due date). Returns its response.
fn chip(ui: &mut egui::Ui, p: &Palette, text: &str, fg: Color32, tip: &str) -> egui::Response {
    let font = egui::FontId::proportional(11.5);
    let w = chip_width(ui, text);
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(w, 22.0), Sense::click());
    let (h, _) = kit::anim(ui, &resp);
    let fill = kit::mix(fg.gamma_multiply(if p.dark { 0.18 } else { 0.11 }), fg.gamma_multiply(0.26), h);
    ui.painter().rect_filled(rect, 11.0, fill);
    ui.painter().text(rect.center(), egui::Align2::CENTER_CENTER, text, font, fg);
    resp.on_hover_text(tip)
}

/// Asks where to save a note as Markdown and writes it there.
fn export_note(ctx: &egui::Context, n: &Note) {
    let Some(path) = rfd::FileDialog::new().set_title(t("Xuất ghi chú")).set_file_name(md_file_name(n)).add_filter("Markdown", &["md"]).save_file() else { return };
    match write_atomic(&path, &note_markdown(n)) {
        Ok(()) => kit::toast(ctx, kit::Kind::Ok, tf(format!("Đã xuất ra {}", path.display()))),
        Err(e) => kit::toast(ctx, kit::Kind::Error, tf(format!("Không xuất được: {}", e))),
    }
}

// ------------------------------------------------------------------ state

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
enum View {
    #[default]
    Notes,
    Todo,
    Trash,
}

pub struct State {
    data: Data,
    loaded: bool,
    /// Where the data lives (tests point it elsewhere).
    path: PathBuf,
    /// The file could not be read: it is copied aside before the first write.
    bad_file: bool,
    view: View,
    sel: Option<u64>,
    rendered: bool,
    search: String,
    /// Only notes with this tag are listed.
    tag_filter: Option<String>,
    /// Every tag chip is shown, not only the first two rows.
    all_tags: bool,
    /// The "+ thẻ" field of the open note.
    tag_input: String,
    focus_search: bool,
    focus_title: bool,
    /// At narrow widths: the editor instead of the list.
    narrow_editor: bool,
    filter: Filter,
    new_task: String,
    focus_new_task: bool,
    /// Task whose text is being edited, and the text.
    edit_task: Option<(u64, String)>,
    /// Task whose due date is being edited, and the typed text.
    edit_due: Option<(u64, String)>,
    drag: Option<u64>,
    confirm_empty: bool,
    /// The id of a trash entry to delete for good, after a confirmation (by id, so an undo or a
    /// restore meanwhile can never make it delete another entry).
    purge_one: Option<u64>,
    /// The note whose title is being edited and its shown title before: when the field loses
    /// focus, [[links]] to the old title are pointed at the new one.
    rename_from: Option<(u64, String)>,
    /// The last write failed: it is tried again, and the data is written when the page closes.
    save_failed: bool,
    /// The last delete, for the "Hoàn tác" bar: its message, the trashed ids with each task's
    /// index before the delete, and until when (egui time) the bar shows.
    undo: Option<(String, Vec<(u64, usize)>, f64)>,
    dirty: bool,
    last_change: f64,
    saving: bool,
    saver: Option<Saver>,
}

impl Default for State {
    fn default() -> Self {
        State {
            data: Data::default(),
            loaded: false,
            path: data_path(),
            bad_file: false,
            view: View::Notes,
            sel: None,
            rendered: false,
            search: String::new(),
            tag_filter: None,
            all_tags: false,
            tag_input: String::new(),
            focus_search: false,
            focus_title: false,
            narrow_editor: false,
            filter: Filter::All,
            new_task: String::new(),
            focus_new_task: false,
            edit_task: None,
            edit_due: None,
            drag: None,
            confirm_empty: false,
            purge_one: None,
            rename_from: None,
            save_failed: false,
            undo: None,
            dirty: false,
            last_change: 0.0,
            saving: false,
            saver: None,
        }
    }
}

impl Drop for State {
    fn drop(&mut self) {
        if let Some(mut s) = self.saver.take() {
            s.finish();
            // The last background write failed and the page never read it: write once more.
            if matches!(s.result.lock().ok().and_then(|mut g| g.take()), Some(Err(_))) {
                self.save_failed = true;
            }
        }
        if (self.dirty || self.save_failed) && self.loaded && !no_write() {
            // An unreadable file is only written over once a copy of it has been kept.
            if keep_bad_file(&self.path, &mut self.bad_file).is_err() {
                return;
            }
            if let Ok(text) = serde_json::to_string_pretty(&self.data) {
                let _ = write_atomic(&self.path, &text);
            }
        }
    }
}

fn now_ms() -> i64 {
    chrono::Local::now().timestamp_millis()
}

fn today() -> NaiveDate {
    chrono::Local::now().date_naive()
}

impl State {
    fn ensure_loaded(&mut self, ctx: &egui::Context) {
        if self.loaded {
            return;
        }
        self.loaded = true;
        match load_from(&self.path) {
            Ok(Some(mut d)) => {
                // Notes left empty (the app closed right after Ctrl+N) are not kept.
                d.notes.retain(|n| !(n.title.trim().is_empty() && n.body.trim().is_empty()));
                self.data = d;
            }
            Ok(None) => self.data.fix_ids(),
            Err(e) => {
                self.bad_file = true;
                self.data.fix_ids();
                kit::toast(ctx, kit::Kind::Error, tf(format!("Không đọc được ghi chú đã lưu: {}", e)));
            }
        }
        self.sel = self.sorted_notes().first().copied();
        // Screenshot runs can open the other views.
        if no_write() {
            match std::env::var("DEVSUITE_NATIVE_NOTES_VIEW").as_deref() {
                Ok("todo") => self.view = View::Todo,
                Ok("trash") => self.view = View::Trash,
                Ok("read") => self.rendered = true,
                _ => {}
            }
        }
    }

    /// Marks the data changed: it is written after a short pause.
    fn touch(&mut self, ctx: &egui::Context) {
        self.dirty = true;
        self.last_change = ctx.input(|i| i.time);
        ctx.request_repaint_after(std::time::Duration::from_secs_f64(SAVE_DELAY + 0.05));
    }

    fn save_tick(&mut self, ctx: &egui::Context) {
        let now = ctx.input(|i| i.time);
        let result = self.saver.as_ref().and_then(|s| s.result.lock().ok().and_then(|mut g| g.take()));
        match result {
            Some(Ok(())) => {
                self.save_failed = false;
                self.saving = false;
            }
            Some(Err(e)) => {
                // Shown once per run of failures; the data stays marked changed and is
                // written again a few seconds later (and when the page closes).
                if !self.save_failed {
                    kit::toast(ctx, kit::Kind::Error, tf(format!("Không lưu được ghi chú: {}", e)));
                }
                self.save_failed = true;
                self.saving = false;
                if !self.dirty {
                    self.dirty = true;
                    self.last_change = now + 4.0;
                }
            }
            None => {}
        }
        if !self.dirty {
            if self.saving {
                // Waiting for the writer thread.
                ctx.request_repaint_after(std::time::Duration::from_millis(200));
            }
            return;
        }
        let wait = SAVE_DELAY - (now - self.last_change);
        if wait > 0.0 {
            ctx.request_repaint_after(std::time::Duration::from_secs_f64(wait + 0.02));
            return;
        }
        self.dirty = false;
        if no_write() {
            return;
        }
        // Keep the unreadable file for the user instead of writing over it; until the copy
        // succeeds nothing is written, and the copy is tried again a few seconds later.
        if let Err(e) = keep_bad_file(&self.path, &mut self.bad_file) {
            if !self.save_failed {
                kit::toast(ctx, kit::Kind::Error, tf(format!("Không sao lưu được tệp ghi chú bị lỗi nên chưa lưu thay đổi: {}", e)));
            }
            self.save_failed = true;
            self.dirty = true;
            self.last_change = now + 4.0;
            return;
        }
        let Ok(text) = serde_json::to_string_pretty(&self.data) else { return };
        let saver = self.saver.get_or_insert_with(Saver::start);
        match saver.send(self.path.clone(), text) {
            Ok(()) => self.saving = true,
            // The writer thread could not start (or died): write here instead of dropping the change.
            Err(text) => {
                self.saving = false;
                match write_atomic(&self.path, &text) {
                    Ok(()) => self.save_failed = false,
                    Err(e) => {
                        if !self.save_failed {
                            kit::toast(ctx, kit::Kind::Error, tf(format!("Không lưu được ghi chú: {}", e)));
                        }
                        self.save_failed = true;
                        self.dirty = true;
                        self.last_change = now + 4.0;
                    }
                }
            }
        }
    }

    /// Note ids in list order: pinned first, then by the chosen sort.
    fn sorted_notes(&self) -> Vec<u64> {
        sort_notes(&self.data.notes, self.data.sort)
    }

    fn note_idx(&self, id: Option<u64>) -> Option<usize> {
        id.and_then(|id| self.data.notes.iter().position(|n| n.id == id))
    }

    /// Selects a note, dropping the one left behind if it was never written in.
    fn select(&mut self, id: Option<u64>) {
        if self.sel != id {
            if let Some(i) = self.note_idx(self.sel) {
                let n = &self.data.notes[i];
                if n.title.trim().is_empty() && n.body.trim().is_empty() {
                    self.data.notes.remove(i);
                }
            }
        }
        if self.sel != id {
            self.tag_input.clear();
        }
        self.sel = id;
        self.edit_task = None;
    }

    fn new_note(&mut self, ctx: &egui::Context) {
        let now = now_ms();
        let id = self.data.new_id();
        // Under a tag filter the new note takes the tag, so it stays in the filtered list.
        let tags = self.tag_filter.iter().cloned().collect();
        self.data.notes.push(Note { id, created: now, updated: now, tags, ..Default::default() });
        self.select(Some(id));
        self.view = View::Notes;
        self.rendered = false;
        self.search.clear();
        self.focus_title = true;
        self.narrow_editor = true;
        self.touch(ctx);
    }

    /// Makes a copy of a note and opens it with the focus in its title.
    fn duplicate_note(&mut self, ctx: &egui::Context, id: u64) {
        let Some(i) = self.note_idx(Some(id)) else { return };
        let new_id = self.data.new_id();
        let copy = duplicate_of(&self.data.notes[i], new_id, now_ms());
        self.data.notes.push(copy);
        self.select(Some(new_id));
        self.view = View::Notes;
        self.rendered = false;
        self.focus_title = true;
        self.narrow_editor = true;
        kit::toast(ctx, kit::Kind::Ok, t("Đã nhân bản ghi chú"));
        self.touch(ctx);
    }

    /// A clicked [[title]] link: opens that note, or makes a new one with that title.
    fn open_link(&mut self, ctx: &egui::Context, title: &str) {
        if let Some(id) = find_note(&self.data.notes, title) {
            self.select(Some(id));
            self.narrow_editor = true;
            return;
        }
        self.new_note(ctx);
        if let Some(i) = self.note_idx(self.sel) {
            self.data.notes[i].title = title.trim().to_string();
        }
        self.focus_title = false;
        self.rendered = false;
        kit::toast(ctx, kit::Kind::Ok, tf(format!("Đã tạo ghi chú \"{}\"", title.trim())));
    }

    fn delete_note(&mut self, ctx: &egui::Context, id: u64) {
        let order = self.sorted_notes();
        let pos = order.iter().position(|x| *x == id);
        let empty = self.note_idx(Some(id)).is_some_and(|i| {
            let n = &self.data.notes[i];
            n.title.trim().is_empty() && n.body.trim().is_empty()
        });
        if empty {
            self.data.notes.retain(|n| n.id != id);
        } else {
            self.data.trash_note(id, now_ms());
            self.set_undo(ctx, t("Đã chuyển ghi chú vào Thùng rác").to_string(), vec![(id, 0)]);
        }
        let order: Vec<u64> = order.into_iter().filter(|x| *x != id).collect();
        if self.sel == Some(id) {
            self.sel = pos.and_then(|p| order.get(p.min(order.len().saturating_sub(1))).copied());
            self.narrow_editor = false;
        }
        self.touch(ctx);
    }

    /// Offers to undo a delete for a few seconds (the bar replaces the plain toast).
    fn set_undo(&mut self, ctx: &egui::Context, msg: String, items: Vec<(u64, usize)>) {
        let now = ctx.input(|i| i.time);
        self.undo = Some((msg, items, now + UNDO_SECS));
    }

    /// Puts back what the last delete moved to the trash.
    fn undo_delete(&mut self, ctx: &egui::Context) {
        let Some((_, items, _)) = self.undo.take() else { return };
        let n = self.data.untrash(&items);
        if n == 0 {
            return;
        }
        // A single note comes back selected.
        if let [(id, _)] = items[..] {
            if self.note_idx(Some(id)).is_some() {
                self.view = View::Notes;
                self.select(Some(id));
            }
        }
        kit::toast(ctx, kit::Kind::Ok, t("Đã khôi phục"));
        self.touch(ctx);
    }

    /// Asks for Markdown files and imports each as a new note (the same title and text as a note
    /// already there is skipped).
    fn import_md(&mut self, ctx: &egui::Context) {
        let Some(files) = rfd::FileDialog::new().set_title(t("Nhập ghi chú từ tệp Markdown")).add_filter("Markdown", &["md", "markdown", "txt"]).pick_files() else { return };
        let (mut added, mut same, mut failed) = (0usize, 0usize, 0usize);
        let mut first = None;
        let now = now_ms();
        for f in files {
            let text = match std::fs::metadata(&f) {
                Ok(m) if m.len() > 8 * 1024 * 1024 => Err(()),
                _ => std::fs::read(&f).map(|b| String::from_utf8_lossy(&b).into_owned()).map_err(|_| ()),
            };
            let Ok(text) = text else {
                failed += 1;
                continue;
            };
            let stem = f.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
            let (title, tags, body) = note_from_markdown(&stem, &text);
            if title.trim().is_empty() && body.trim().is_empty() {
                failed += 1;
                continue;
            }
            if self.data.notes.iter().any(|n| n.title.trim() == title.trim() && n.body.trim_end() == body) {
                same += 1;
                continue;
            }
            let id = self.data.new_id();
            self.data.notes.push(Note { id, title, body, tags, created: now, updated: now, pinned: false });
            first.get_or_insert(id);
            added += 1;
        }
        if let Some(id) = first {
            self.view = View::Notes;
            self.search.clear();
            self.tag_filter = None;
            self.select(Some(id));
            self.touch(ctx);
        }
        let mut msg = tf(format!("Đã nhập {} ghi chú", added));
        if same > 0 {
            msg.push_str(&tf(format!(", bỏ qua {} ghi chú đã có", same)));
        }
        if failed > 0 {
            msg.push_str(&tf(format!(", {} tệp không đọc được", failed)));
        }
        kit::toast(ctx, if added == 0 && failed > 0 { kit::Kind::Error } else { kit::Kind::Ok }, msg);
    }

    /// Writes every note as a .md file into a folder the user picks; files already there are
    /// never written over (a new note takes "name (2).md").
    fn export_all(&mut self, ctx: &egui::Context) {
        if self.data.notes.is_empty() {
            return;
        }
        let Some(dir) = rfd::FileDialog::new().set_title(t("Chọn thư mục để xuất mọi ghi chú")).pick_folder() else { return };
        let mut taken: std::collections::HashSet<String> = std::fs::read_dir(&dir).map(|it| it.flatten().map(|e| e.file_name().to_string_lossy().to_lowercase()).collect()).unwrap_or_default();
        let (mut ok, mut err) = (0usize, None);
        for id in self.sorted_notes() {
            let Some(i) = self.note_idx(Some(id)) else { continue };
            let n = &self.data.notes[i];
            if n.title.trim().is_empty() && n.body.trim().is_empty() {
                continue;
            }
            let name = unique_name(&md_file_name(n), &mut taken);
            match write_atomic(&dir.join(&name), &note_markdown(n)) {
                Ok(()) => ok += 1,
                Err(e) => {
                    err.get_or_insert(e.to_string());
                }
            }
        }
        match err {
            None => kit::toast(ctx, kit::Kind::Ok, tf(format!("Đã xuất {} ghi chú ra {}", ok, dir.display()))),
            Some(e) => kit::toast(ctx, kit::Kind::Error, tf(format!("Đã xuất {} ghi chú; có tệp không ghi được: {}", ok, e))),
        }
    }

    /// Once the title field of a renamed note loses focus: `[[old title]]` links in other notes
    /// now point at the new title (like Obsidian), unless another note still has the old title.
    fn finish_rename(&mut self, ctx: &egui::Context) {
        let Some((id, _)) = &self.rename_from else { return };
        let title_focused = ctx.memory(|m| m.has_focus(title_id(*id)));
        if title_focused && self.sel == Some(*id) && self.view == View::Notes {
            return;
        }
        let Some((id, old)) = self.rename_from.take() else { return };
        let Some(i) = self.note_idx(Some(id)) else { return };
        let new = display_title(&self.data.notes[i]);
        if old == t_untitled() || new == t_untitled() || fold(&old) == fold(&new) || find_note(&self.data.notes, &old).is_some() {
            return;
        }
        let mut n = 0;
        for note in self.data.notes.iter_mut().filter(|x| x.id != id) {
            if let Some(body) = rename_links(&note.body, &old, &new) {
                note.body = body;
                n += 1;
            }
        }
        if n > 0 {
            kit::toast(ctx, kit::Kind::Ok, tf(format!("Đã cập nhật liên kết trong {} ghi chú", n)));
            self.touch(ctx);
        }
    }

    pub fn ui(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let ctx = ui.ctx().clone();
        self.ensure_loaded(&ctx);
        self.finish_rename(&ctx);
        self.shortcuts(ui);

        let gap_y = ui.spacing().item_spacing.y;
        ui.spacing_mut().item_spacing.y = 0.0;
        egui::Frame::new().fill(p.panel).inner_margin(egui::Margin::symmetric(10, 6)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            // 30 px controls from the start: a 26 px row put each taller widget lower than the last.
            ui.spacing_mut().interact_size.y = 30.0;
            self.toolbar(ui, p);
        });
        // The strips touch: the style's row gap let the page show through as white bands.
        let y = ui.cursor().top() + 0.5;
        ui.painter().hline(ui.max_rect().x_range(), y, Stroke::new(1.0, p.border));
        ui.add_space(1.0);

        let status_h = STATUS_H;
        let body = ui.available_rect_before_wrap();
        let body = egui::Rect::from_min_max(body.min, egui::pos2(body.max.x, (body.max.y - status_h).max(body.min.y)));
        ui.scope_builder(egui::UiBuilder::new().max_rect(body).layout(egui::Layout::top_down(egui::Align::Min)), |ui| {
            ui.set_clip_rect(body.intersect(ui.clip_rect()));
            ui.spacing_mut().item_spacing.y = gap_y;
            match self.view {
                View::Notes => self.notes_ui(ui, p, body),
                View::Todo => self.todo_ui(ui, p),
                View::Trash => self.trash_ui(ui, p),
            }
        });
        ui.allocate_rect(body, Sense::hover());
        self.status_ui(ui, p);
        let asking = self.confirm_empty || self.purge_one.is_some();
        if let Some((msg, _, until)) = self.undo.as_mut().filter(|_| !asking) {
            let msg = msg.clone();
            match undo_bar(&ctx, p, body, "notes", &msg, until) {
                UndoAct::Undo => self.undo_delete(&ctx),
                UndoAct::Close => self.undo = None,
                UndoAct::Keep => {}
            }
        }
        self.confirm_ui(&ctx, p);
        self.save_tick(&ctx);
    }

    fn shortcuts(&mut self, ui: &mut egui::Ui) {
        use egui::{Key, KeyboardShortcut, Modifiers};
        let ctx = ui.ctx().clone();
        if ctx.input_mut(|i| i.consume_shortcut(&KeyboardShortcut::new(Modifiers::COMMAND, Key::N))) {
            self.new_note(&ctx);
        }
        if ctx.input_mut(|i| i.consume_shortcut(&KeyboardShortcut::new(Modifiers::COMMAND, Key::F))) {
            self.view = View::Notes;
            self.narrow_editor = false;
            self.focus_search = true;
        }
        if self.view == View::Notes && self.sel.is_some() && ctx.input_mut(|i| i.consume_shortcut(&KeyboardShortcut::new(Modifiers::COMMAND, Key::E))) {
            self.rendered = !self.rendered;
        }
        if self.view == View::Notes && ctx.input_mut(|i| i.consume_shortcut(&KeyboardShortcut::new(Modifiers::COMMAND | Modifiers::SHIFT, Key::P))) {
            if let Some(i) = self.note_idx(self.sel) {
                self.data.notes[i].pinned ^= true;
                self.touch(&ctx);
            }
        }
        if self.view == View::Notes && self.note_idx(self.sel).is_some() && ctx.input_mut(|i| i.consume_shortcut(&KeyboardShortcut::new(Modifiers::COMMAND, Key::D))) {
            if let Some(id) = self.sel {
                self.duplicate_note(&ctx, id);
            }
        }
        if self.view == View::Notes && ctx.input_mut(|i| i.consume_shortcut(&KeyboardShortcut::new(Modifiers::COMMAND | Modifiers::SHIFT, Key::S))) {
            if let Some(i) = self.note_idx(self.sel) {
                export_note(&ctx, &self.data.notes[i]);
            }
        }
    }

    fn toolbar(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let trash_label = if self.data.trash.is_empty() { t("Thùng rác").to_string() } else { tf(format!("Thùng rác ({})", self.data.trash.len())) };
        let todo_open = self.data.tasks.iter().filter(|t| !t.done).count();
        let todo_label = if todo_open == 0 { t("Việc cần làm").to_string() } else { tf(format!("Việc cần làm ({})", todo_open)) };
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            let mut v = self.view;
            if kit::seg(ui, p, &mut v, &[(View::Notes, t("Sổ ghi chú")), (View::Todo, &todo_label), (View::Trash, &trash_label)]) {
                self.view = v;
                self.edit_task = None;
                self.edit_due = None;
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| match self.view {
                View::Notes => {
                    kit::icon_btn(ui, p, "keyboard", t("Phím tắt:\nCtrl+N — ghi chú mới\nCtrl+F — tìm ghi chú (gõ #thẻ để lọc theo thẻ)\nCtrl+E — chuyển Soạn / Xem\nCtrl+Shift+P — ghim / bỏ ghim\nCtrl+Shift+S — xuất ghi chú ra tệp .md\nCtrl+D — nhân bản ghi chú\nCtrl+B / Ctrl+I khi soạn — in đậm / in nghiêng\nEnter trong danh sách — thêm mục (Enter ở mục trống để kết thúc)\nEsc trong ô tìm — xoá tìm kiếm\n\n[[tiêu đề]] trong nội dung — liên kết tới ghi chú khác (bấm ở chế độ Xem để mở; chưa có thì tạo mới)"));
                    if kit::btn(ui, p, "plus", t("Ghi chú mới")).on_hover_text("Ctrl+N").clicked() {
                        let ctx = ui.ctx().clone();
                        self.new_note(&ctx);
                    }
                    let has_notes = self.data.notes.iter().any(|n| !(n.title.trim().is_empty() && n.body.trim().is_empty()));
                    let r = ui.add_enabled(has_notes, |ui: &mut egui::Ui| kit::icon_btn(ui, p, "export", t("Xuất mọi ghi chú ra thư mục (mỗi ghi chú một tệp .md)…")));
                    if !has_notes {
                        r.on_disabled_hover_text(t("Chưa có ghi chú để xuất"));
                    } else if r.clicked() {
                        let ctx = ui.ctx().clone();
                        self.export_all(&ctx);
                    }
                    if kit::icon_btn(ui, p, "import", t("Nhập tệp Markdown (.md) thành ghi chú…")).clicked() {
                        let ctx = ui.ctx().clone();
                        self.import_md(&ctx);
                    }
                }
                View::Todo => {
                    let done = self.data.tasks.iter().filter(|t| t.done).count();
                    if done > 0 && kit::btn(ui, p, "trash", &tf(format!("Dọn {} việc đã xong", done))).clicked() {
                        let now = now_ms();
                        let items: Vec<(u64, usize)> = self.data.tasks.iter().enumerate().filter(|(_, t)| t.done).map(|(i, t)| (t.id, i)).collect();
                        for (id, _) in &items {
                            self.data.trash_task(*id, now);
                        }
                        let ctx = ui.ctx().clone();
                        self.set_undo(&ctx, tf(format!("Đã chuyển {} việc vào Thùng rác", done)), items);
                        self.touch(&ctx);
                    }
                }
                View::Trash => {
                    if !self.data.trash.is_empty() && kit::btn(ui, p, "trash", t("Dọn sạch thùng rác")).clicked() {
                        self.confirm_empty = true;
                    }
                }
            });
        });
    }

    fn status_ui(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let open = self.data.tasks.iter().filter(|t| !t.done).count();
        let overdue = self.data.tasks.iter().filter(|x| task_visible(x, Filter::Overdue, today())).count();
        let mut left = vec![tf(format!("{} ghi chú", self.data.notes.len())), tf(format!("{} việc chưa xong", open))];
        if overdue > 0 {
            left.push(tf(format!("{} việc quá hạn", overdue)));
        }
        let right = if no_write() {
            t("Chế độ chụp màn hình: không lưu").to_string()
        } else if self.save_failed {
            t("Chưa lưu được — sẽ thử lại").to_string()
        } else if self.dirty || self.saving {
            t("Đang lưu…").to_string()
        } else if self.saver.is_some() {
            t("Đã lưu").to_string()
        } else {
            String::new()
        };
        let y = ui.cursor().top() + 0.5;
        // `STATUS_H` less the bar's padding; the default 26 px row ran below the window.
        ui.spacing_mut().interact_size.y = STATUS_H - 6.0;
        kit::status_bar(ui, p, &left, &[right]);
        ui.painter().hline(ui.max_rect().x_range(), y, Stroke::new(1.0, p.border));
    }

    fn confirm_ui(&mut self, ctx: &egui::Context, p: &Palette) {
        // The entry to delete may have left the trash (undone, restored) since it was picked.
        let purge_at = self.purge_one.and_then(|id| self.data.trash.iter().position(|t| trashed_id(&t.item) == id));
        if purge_at.is_none() {
            self.purge_one = None;
        }
        if !self.confirm_empty && self.purge_one.is_none() {
            return;
        }
        let n = self.data.trash.len();
        let one = purge_at.map(|i| match &self.data.trash[i].item {
            Trashed::Note(x) => display_title(x),
            Trashed::Task(x) => x.text.clone(),
        });
        let (title, msg) = match &one {
            Some(name) => (t("Xoá vĩnh viễn?").to_string(), tf(format!("\"{}\" sẽ bị xoá vĩnh viễn và không thể khôi phục.", name))),
            None => (t("Dọn sạch thùng rác?").to_string(), tf(format!("{} mục sẽ bị xoá vĩnh viễn và không thể khôi phục.", n))),
        };
        let mut close = false;
        let r = egui::Modal::new(egui::Id::NULL.with("tb-notes-empty"))
            .frame(egui::Frame::new().fill(p.bg).stroke(Stroke::new(1.0, p.border)).corner_radius(10).inner_margin(18))
            .show(ctx, |ui| {
                ui.set_width(380.0_f32.min(ctx.content_rect().width() - 60.0));
                ui.label(RichText::new(title.as_str()).family(crate::theme::semibold()).size(15.0));
                ui.add_space(6.0);
                ui.add(egui::Label::new(RichText::new(msg.as_str()).color(p.fg2)).wrap());
                ui.add_space(14.0);
                ui.horizontal(|ui| {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let del = kit::danger_btn(ui, p, "trash", t("Xoá vĩnh viễn"));
                        if del.clicked() {
                            match purge_at {
                                Some(i) => {
                                    self.data.trash.remove(i);
                                    kit::toast(ctx, kit::Kind::Ok, t("Đã xoá vĩnh viễn"));
                                }
                                None => {
                                    self.data.trash.clear();
                                    kit::toast(ctx, kit::Kind::Ok, t("Đã dọn sạch thùng rác"));
                                }
                            }
                            close = true;
                            // What the bar would bring back may be gone now.
                            self.undo = None;
                            self.touch(ctx);
                        }
                        if kit::btn(ui, p, "", t("Huỷ")).clicked() {
                            close = true;
                        }
                    });
                });
            });
        if close || r.should_close() {
            self.confirm_empty = false;
            self.purge_one = None;
        }
    }

    // ---------------------------------------------------------------- notes

    fn notes_ui(&mut self, ui: &mut egui::Ui, p: &Palette, body: egui::Rect) {
        let narrow = body.width() < NARROW;
        if narrow {
            if self.narrow_editor && self.note_idx(self.sel).is_some() {
                self.editor_ui(ui, p, true);
            } else {
                self.list_ui(ui, p, body.width(), true);
            }
            return;
        }
        let list_w = (body.width() * 0.32).clamp(220.0, 320.0);
        let left = egui::Rect::from_min_size(body.min, egui::vec2(list_w, body.height()));
        let right = egui::Rect::from_min_max(egui::pos2(left.right() + 1.0, body.top()), body.max);
        ui.painter().rect_filled(left, 0.0, p.panel);
        ui.painter().vline(left.right(), body.y_range(), Stroke::new(1.0, p.border));
        ui.scope_builder(egui::UiBuilder::new().max_rect(left).layout(egui::Layout::top_down(egui::Align::Min)), |ui| {
            ui.set_clip_rect(left);
            self.list_ui(ui, p, list_w, false);
        });
        ui.scope_builder(egui::UiBuilder::new().max_rect(right).layout(egui::Layout::top_down(egui::Align::Min)), |ui| {
            ui.set_clip_rect(right);
            if self.note_idx(self.sel).is_some() {
                self.editor_ui(ui, p, false);
            } else if self.data.notes.is_empty() {
                self.no_notes_ui(ui, p);
            } else {
                let mut add = false;
                kit::empty_state(ui, p, "edit", t("Chưa chọn ghi chú"), t("Chọn một ghi chú bên trái hoặc tạo ghi chú mới (Ctrl+N)."), |ui| {
                    add = kit::btn(ui, p, "plus", t("Ghi chú mới")).clicked();
                });
                if add {
                    let ctx = ui.ctx().clone();
                    self.new_note(&ctx);
                }
            }
        });
    }

    /// The empty state of a library without notes.
    fn no_notes_ui(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let mut add = false;
        kit::empty_state(ui, p, "edit", t("Chưa có ghi chú"), t("Ghi lại ý tưởng, đoạn lệnh hay việc cần nhớ. Hỗ trợ Markdown."), |ui| {
            add = kit::primary_btn(ui, p, "plus", t("Ghi chú mới")).clicked();
        });
        if add {
            let ctx = ui.ctx().clone();
            self.new_note(&ctx);
        }
    }

    fn list_ui(&mut self, ui: &mut egui::Ui, p: &Palette, width: f32, narrow: bool) {
        let ctx = ui.ctx().clone();
        egui::Frame::new().inner_margin(egui::Margin { left: 8, right: 8, top: 8, bottom: 6 }).show(ui, |ui| {
            ui.set_width(width - 16.0);
            ui.spacing_mut().interact_size.y = 30.0;
            let id = egui::Id::NULL.with("tb-notes-search");
            let r = ui
                .horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let b = kit::icon_btn_on(ui, p, "sort", &tf(format!("Sắp xếp: {}", self.data.sort.label())), self.data.sort != NoteSort::Updated);
                        egui::Popup::menu(&b).show(|ui| {
                            for s in [NoteSort::Updated, NoteSort::Created, NoteSort::Title] {
                                if ui.selectable_label(self.data.sort == s, s.label()).clicked() {
                                    if self.data.sort != s {
                                        self.data.sort = s;
                                        self.touch(&ctx);
                                    }
                                    ui.close();
                                }
                            }
                        });
                        ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                            ui.add(
                                egui::TextEdit::singleline(&mut self.search)
                                    .id(id)
                                    .hint_text(t("Tìm ghi chú… (Ctrl+F)"))
                                    .desired_width(ui.available_width())
                                    .min_size(egui::vec2(0.0, 30.0))
                                    .align(egui::Align2::LEFT_CENTER),
                            )
                        })
                        .inner
                    })
                    .inner
                })
                .inner;
            if self.focus_search {
                self.focus_search = false;
                r.request_focus();
            }
            if r.has_focus() && ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                self.search.clear();
            }
            // Enter opens the first match.
            if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                let first = self.sorted_notes().into_iter().find(|id| self.note_idx(Some(*id)).is_some_and(|i| note_matches(&self.data.notes[i], &self.search)));
                if first.is_some() {
                    self.select(first);
                    self.narrow_editor = true;
                }
            }
        });
        // Tag filter chips.
        let tags = tag_counts(&self.data.notes);
        if self.tag_filter.as_ref().is_some_and(|f| !tags.iter().any(|(t, _)| t.to_lowercase() == f.to_lowercase())) {
            self.tag_filter = None;
        }
        if !tags.is_empty() {
            egui::Frame::new().inner_margin(egui::Margin { left: 8, right: 8, top: 0, bottom: 6 }).show(ui, |ui| {
                ui.set_width(width - 16.0);
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = egui::vec2(4.0, 4.0);
                    // Two rows of tags; the rest behind a "+N" chip, so the list keeps its room.
                    let widths: Vec<f32> = tags.iter().map(|(tg, n)| chip_width(ui, &format!("#{tg} {n}"))).collect();
                    let more = chip_width(ui, &format!("+{}", tags.len()));
                    let fit = chips_that_fit(&widths, 0.0, width - 16.0, 4.0, 2, more);
                    for (k, (tg, n)) in tags.iter().enumerate() {
                        let on = self.tag_filter.as_ref().is_some_and(|f| f.to_lowercase() == tg.to_lowercase());
                        // The tag in use always shows.
                        if k >= fit && !self.all_tags && !on {
                            continue;
                        }
                        let fg = if on { p.accent } else { p.fg2 };
                        let r = chip(ui, p, &format!("#{tg} {n}"), fg, if on { t("Bỏ lọc theo thẻ") } else { t("Chỉ hiện ghi chú có thẻ này") });
                        if on {
                            ui.painter().rect_stroke(r.rect, 11.0, Stroke::new(1.0, p.accent), egui::StrokeKind::Inside);
                        }
                        if r.clicked() {
                            self.tag_filter = if on { None } else { Some(tg.clone()) };
                        }
                    }
                    if fit < tags.len() {
                        let (text, tip) = if self.all_tags { (t("Thu gọn").to_string(), t("Chỉ hiện các thẻ dùng nhiều nhất")) } else { (format!("+{}", tags.len() - fit), t("Hiện tất cả thẻ")) };
                        if chip(ui, p, &text, p.accent, tip).clicked() {
                            self.all_tags ^= true;
                        }
                    }
                });
            });
        }
        let tag_filter = self.tag_filter.clone();
        let order: Vec<u64> = self
            .sorted_notes()
            .into_iter()
            .filter(|id| self.note_idx(Some(*id)).is_some_and(|i| note_matches(&self.data.notes[i], &self.search) && tag_filter.as_ref().is_none_or(|f| has_tag(&self.data.notes[i], f))))
            .collect();
        if self.data.notes.is_empty() {
            if narrow {
                self.no_notes_ui(ui, p);
            } else {
                // The pane beside the list holds the whole empty state; one button is enough.
                ui.vertical_centered(|ui| {
                    ui.add_space(16.0);
                    ui.label(RichText::new(t("Chưa có ghi chú")).size(12.0).color(p.fg3));
                });
            }
            return;
        }
        if order.is_empty() {
            let mut clear = false;
            kit::empty_state(ui, p, "search", t("Không tìm thấy"), t("Không có ghi chú nào khớp. Tìm không phân biệt dấu: \"bao cao\" khớp \"Báo cáo\"."), |ui| {
                clear = kit::btn(ui, p, "close", t("Bỏ lọc")).clicked();
            });
            if clear {
                self.search.clear();
                self.tag_filter = None;
            }
            return;
        }
        let now = now_ms();
        let mut pick = None;
        let mut action: Option<(u64, u8)> = None; // (id, 0 = pin toggle / 1 = delete / 2 = duplicate)
        let searching = !self.search.trim().is_empty();
        egui::ScrollArea::vertical().id_salt("tb-notes-list").auto_shrink([false; 2]).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            for id in order {
                let Some(i) = self.note_idx(Some(id)) else { continue };
                let n = &self.data.notes[i];
                let (rect, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 50.0), Sense::click());
                let sel = self.sel == Some(id);
                let (h, _) = kit::anim(ui, &resp);
                let row = rect.shrink2(egui::vec2(6.0, 2.0));
                if sel {
                    ui.painter().rect_filled(row, 7.0, p.sel);
                } else if h > 0.0 {
                    ui.painter().rect_filled(row, 7.0, p.bg3.gamma_multiply(h));
                }
                let x = row.left() + 10.0;
                let mut right = row.right() - 8.0;
                if n.pinned {
                    icons::paint(ui, egui::Rect::from_center_size(egui::pos2(right - 6.0, row.top() + 14.0), Vec2::splat(12.0)), "pin", 12.0, p.accent);
                    right -= 16.0;
                }
                let stamp = when(if self.data.sort == NoteSort::Created { n.created } else { n.updated }, now);
                let sw = ui.fonts_mut(|f| f.layout_no_wrap(stamp.clone(), egui::FontId::proportional(11.0), p.fg3).size().x);
                ui.painter().text(egui::pos2(right, row.top() + 14.0), egui::Align2::RIGHT_CENTER, &stamp, egui::FontId::proportional(11.0), p.fg3);
                let full = display_title(n);
                let title = elide_semibold(ui, &full, (right - sw - 10.0 - x).max(0.0), 13.0);
                let cut = title != full;
                let tcol = if n.title.trim().is_empty() && n.body.trim().is_empty() { p.fg3 } else { p.fg };
                ui.painter().text(egui::pos2(x, row.top() + 14.0), egui::Align2::LEFT_CENTER, title, egui::FontId::new(13.0, crate::theme::semibold()), tcol);
                let mut sx = row.right() - 8.0;
                if !n.tags.is_empty() {
                    let tg = kit::elide(ui, &n.tags.iter().map(|t| format!("#{t}")).collect::<Vec<_>>().join(" "), ((row.width() - 20.0) * 0.45).max(0.0), 11.0);
                    let tw = ui.fonts_mut(|f| f.layout_no_wrap(tg.clone(), egui::FontId::proportional(11.0), p.accent).size().x);
                    ui.painter().text(egui::pos2(sx, row.top() + 33.0), egui::Align2::RIGHT_CENTER, tg, egui::FontId::proportional(11.0), p.accent);
                    sx -= tw + 8.0;
                }
                // While searching, the line that matched (highlighted) instead of the first one.
                let hit = if searching { search_line(n, &self.search) } else { None };
                let sn = kit::elide(ui, hit.as_deref().unwrap_or(&snippet(n)), (sx - x).max(0.0), 12.0);
                let mut job = egui::text::LayoutJob::single_section(sn.clone(), egui::TextFormat { font_id: egui::FontId::proportional(12.0), color: p.fg2, ..Default::default() });
                if hit.is_some() {
                    let q = self.search.split_whitespace().filter(|w| !w.starts_with('#')).collect::<Vec<_>>().join(" ");
                    let bg = Color32::from_rgb(0xf2, 0xc9, 0x4c).gamma_multiply(if p.dark { 0.38 } else { 0.55 });
                    crate::tb_snippets::mark_job(&mut job, &crate::tb_snippets::match_ranges(&sn, &q), bg);
                }
                let g = ui.painter().layout_job(job);
                ui.painter().galley(egui::pos2(x, row.top() + 33.0 - g.size().y / 2.0), g, p.fg2);
                if resp.clicked() {
                    pick = Some(id);
                }
                let pinned = n.pinned;
                let resp = if cut { resp.on_hover_text(full) } else { resp };
                resp.context_menu(|ui| {
                    if ui.button(if pinned { t("Bỏ ghim") } else { t("Ghim lên đầu") }).clicked() {
                        action = Some((id, 0));
                        ui.close();
                    }
                    if ui.button(t("Nhân bản (Ctrl+D)")).clicked() {
                        action = Some((id, 2));
                        ui.close();
                    }
                    if ui.button(t("Chuyển vào Thùng rác")).clicked() {
                        action = Some((id, 1));
                        ui.close();
                    }
                });
            }
        });
        if let Some(id) = pick {
            self.select(Some(id));
            self.narrow_editor = true;
        }
        match action {
            Some((id, 1)) => self.delete_note(&ctx, id),
            Some((id, 2)) => self.duplicate_note(&ctx, id),
            Some((id, _)) => {
                if let Some(i) = self.note_idx(Some(id)) {
                    self.data.notes[i].pinned ^= true;
                    self.touch(&ctx);
                }
            }
            None => {}
        }
    }

    /// The open note's buttons, right to left. Returns whether the note changed.
    fn note_actions(&mut self, ui: &mut egui::Ui, p: &Palette, idx: usize, delete: &mut bool) -> bool {
        let ctx = ui.ctx().clone();
        let mut changed = false;
        if kit::icon_btn(ui, p, "trash", t("Chuyển vào Thùng rác")).clicked() {
            *delete = true;
        }
        if kit::icon_btn(ui, p, "save", t("Xuất ra tệp .md… (Ctrl+Shift+S)")).clicked() {
            export_note(&ctx, &self.data.notes[idx]);
        }
        if kit::icon_btn(ui, p, "copy", t("Chép nội dung Markdown")).clicked() {
            ctx.copy_text(note_markdown(&self.data.notes[idx]));
            kit::toast(&ctx, kit::Kind::Ok, t("Đã chép ghi chú"));
        }
        let pinned = self.data.notes[idx].pinned;
        if kit::icon_btn_on(ui, p, "pin", if pinned { t("Bỏ ghim (Ctrl+Shift+P)") } else { t("Ghim lên đầu (Ctrl+Shift+P)") }, pinned).clicked() {
            self.data.notes[idx].pinned ^= true;
            changed = true;
        }
        let mut r = self.rendered;
        if kit::seg(ui, p, &mut r, &[(false, t("Soạn")), (true, t("Xem"))]) {
            self.rendered = r;
        }
        changed
    }

    /// The open note's title field, as wide as the room left. Returns whether it changed.
    fn title_ui(&mut self, ui: &mut egui::Ui, p: &Palette, idx: usize) -> bool {
        let note_id = self.data.notes[idx].id;
        let shown_before = display_title(&self.data.notes[idx]);
        let width = (ui.available_width() - 4.0).max(40.0);
        let r = title_edit(ui, p, title_id(note_id), &mut self.data.notes[idx].title, 17.0, width);
        if self.focus_title {
            self.focus_title = false;
            r.request_focus();
        }
        // Remember the title before editing, to update [[links]] afterwards.
        if r.has_focus() && self.rename_from.as_ref().map(|x| x.0) != Some(note_id) {
            self.rename_from = Some((note_id, shown_before));
        }
        // Enter in the title moves on to the body.
        if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
            self.rendered = false;
            ui.memory_mut(|m| m.request_focus(body_id(note_id)));
        }
        r.changed()
    }

    fn editor_ui(&mut self, ui: &mut egui::Ui, p: &Palette, narrow: bool) {
        let ctx = ui.ctx().clone();
        let Some(idx) = self.note_idx(self.sel) else { return };
        let mut changed = false;
        let mut delete = false;
        let mut open_link: Option<String> = None;
        let mut open_back: Option<u64> = None;
        let back = backlinks(&self.data.notes, self.data.notes[idx].id);
        // Header: back (narrow), title, view switch, pin, copy, delete.
        egui::Frame::new().inner_margin(egui::Margin { left: 12, right: 10, top: 8, bottom: 4 }).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().interact_size.y = 30.0;
            let n = &self.data.notes[idx];
            let now = now_ms();
            let mut info = tf(format!("Sửa lúc {} · tạo lúc {} · {} từ", when(n.updated, now), when(n.created, now), word_count(&n.body)));
            let (done, total) = checklist(&n.body);
            if total > 0 {
                info = format!("{info} · {}", tf(format!("{}/{} mục đã xong", done, total)));
            }
            let info = RichText::new(info).size(11.0).color(p.fg3);
            // In a small pane the buttons left the title a few letters: they go to the line below.
            let compact = ui.available_width() < 520.0;
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                if narrow && kit::icon_btn(ui, p, "chevron-left", t("Danh sách ghi chú")).clicked() {
                    self.narrow_editor = false;
                }
                if compact {
                    changed |= self.title_ui(ui, p, idx);
                } else {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        changed |= self.note_actions(ui, p, idx, &mut delete);
                        ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| changed |= self.title_ui(ui, p, idx));
                    });
                }
            });
            if compact {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        changed |= self.note_actions(ui, p, idx, &mut delete);
                        ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| ui.add(egui::Label::new(info).truncate()));
                    });
                });
            } else {
                ui.label(info);
            }
            // The chip rows below are lower than the buttons.
            ui.spacing_mut().interact_size.y = 24.0;
            // Tags: chips with a × and a field to add more.
            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = egui::vec2(4.0, 4.0);
                let mut remove = None;
                for (k, tg) in self.data.notes[idx].tags.iter().enumerate() {
                    if chip(ui, p, &format!("#{tg}  ×"), p.accent, t("Bỏ thẻ")).clicked() {
                        remove = Some(k);
                    }
                }
                if let Some(k) = remove {
                    self.data.notes[idx].tags.remove(k);
                    changed = true;
                }
                // Before the edit: Backspace may have just removed the field's last char.
                let was_empty = self.tag_input.is_empty();
                let r = ui.add(egui::TextEdit::singleline(&mut self.tag_input).id(egui::Id::NULL.with("tb-notes-tag")).hint_text(t("+ thẻ")).desired_width(110.0).min_size(egui::vec2(0.0, 24.0)).align(egui::Align2::LEFT_CENTER));
                let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                if enter || self.tag_input.contains([',', ' ']) {
                    if add_tags(&mut self.data.notes[idx].tags, &self.tag_input) {
                        changed = true;
                    }
                    self.tag_input.clear();
                    if enter {
                        r.request_focus();
                    }
                }
                if r.has_focus() && was_empty && self.tag_input.is_empty() && ui.input(|i| i.key_pressed(egui::Key::Backspace)) && self.data.notes[idx].tags.pop().is_some() {
                    changed = true;
                }
                r.on_hover_text(t("Thêm thẻ: gõ rồi Enter, dấu phẩy hoặc khoảng trắng. Backspace khi trống để bỏ thẻ cuối."));
            });
            // Notes linking here with [[title]].
            if !back.is_empty() {
                ui.add_space(4.0);
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = egui::vec2(4.0, 4.0);
                    ui.label(RichText::new(t("Liên kết đến đây:")).size(11.5).color(p.fg3));
                    for id in back.iter().take(12) {
                        let Some(n) = self.data.notes.iter().find(|n| n.id == *id) else { continue };
                        let name = kit::elide(ui, &display_title(n), 180.0, 11.5);
                        if chip(ui, p, &name, p.fg2, t("Mở ghi chú này")).clicked() {
                            open_back = Some(*id);
                        }
                    }
                });
            }
        });
        let y = ui.cursor().top();
        ui.painter().hline(ui.max_rect().x_range(), y, Stroke::new(1.0, p.border));

        if self.rendered {
            let blocks = parse_md(&self.data.notes[idx].body);
            let titles: Vec<String> = self.data.notes.iter().map(|n| fold(&display_title(n))).collect();
            let exists = |t: &str| titles.contains(&fold(t.trim()));
            let mut lk = Links { exists: &exists, open: None };
            let mut toggle = None;
            egui::ScrollArea::vertical().id_salt(("tb-notes-view", self.sel)).auto_shrink([false; 2]).show(ui, |ui| {
                egui::Frame::new().inner_margin(egui::Margin::symmetric(16, 12)).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    if blocks.is_empty() {
                        ui.label(RichText::new(t("Ghi chú trống. Chuyển sang Soạn để viết.")).color(p.fg3).italics());
                    }
                    toggle = md_ui(ui, p, &blocks, &mut lk);
                });
            });
            if let Some(off) = toggle {
                if toggle_task(&mut self.data.notes[idx].body, off) {
                    changed = true;
                }
            }
            open_link = lk.open;
        } else {
            let bid = body_id(self.data.notes[idx].id);
            if body_keys(&ctx, bid, &mut self.data.notes[idx].body) {
                changed = true;
            }
            egui::ScrollArea::vertical().id_salt(("tb-notes-edit", self.sel)).auto_shrink([false; 2]).show(ui, |ui| {
                egui::Frame::new().inner_margin(egui::Margin::symmetric(12, 8)).show(ui, |ui| {
                    let h = ui.available_height().max(120.0);
                    let r = ui.add(
                        egui::TextEdit::multiline(&mut self.data.notes[idx].body)
                            .id(bid)
                            .font(egui::FontId::monospace(13.0))
                            .frame(egui::Frame::NONE)
                            .hint_text(t("Viết bằng Markdown: # tiêu đề, - danh sách, - [ ] việc, **đậm**, *nghiêng*, `mã`, [liên kết](https://…), [[ghi chú khác]]"))
                            .desired_width(f32::INFINITY)
                            .min_size(egui::vec2(0.0, h))
                            .lock_focus(true),
                    );
                    if r.changed() {
                        changed = true;
                    }
                });
            });
        }
        if changed {
            self.data.notes[idx].updated = now_ms();
            self.touch(&ctx);
        }
        if let Some(title) = open_link.filter(|_| !delete) {
            self.open_link(&ctx, &title);
            return;
        }
        if let Some(id) = open_back.filter(|_| !delete) {
            self.select(Some(id));
            self.narrow_editor = true;
            return;
        }
        if delete {
            let id = self.data.notes[idx].id;
            self.delete_note(&ctx, id);
        }
    }

    // ---------------------------------------------------------------- todo

    fn add_task(&mut self, ctx: &egui::Context) {
        let (text, due, prio) = quick_task(&self.new_task, today());
        if text.trim().is_empty() {
            return;
        }
        let id = self.data.new_id();
        self.data.tasks.insert(0, Task { id, text, due: due.map(iso), prio, done: false, created: now_ms() });
        self.new_task.clear();
        self.focus_new_task = true;
        self.touch(ctx);
    }

    fn todo_ui(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let ctx = ui.ctx().clone();
        let today = today();
        egui::Frame::new().inner_margin(egui::Margin { left: 12, right: 12, top: 10, bottom: 6 }).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().interact_size.y = 30.0;
            ui.horizontal(|ui| {
                // The "Thêm" button's own width (as kit::btn sizes it), so it is never clipped.
                let bw = ui.fonts_mut(|f| f.layout_no_wrap(t("Thêm").to_string(), egui::FontId::proportional(13.0), p.fg).size().x) + 46.0;
                let r = ui.add(
                    egui::TextEdit::singleline(&mut self.new_task).align(egui::Align2::LEFT_CENTER)
                        .id(egui::Id::NULL.with("tb-notes-newtask"))
                        .hint_text(t("Thêm việc… (Enter) — @mai, @25/12, @+3 đặt hạn; ! ưu tiên cao"))
                        .desired_width((ui.available_width() - bw - ui.spacing().item_spacing.x - 1.0).max(80.0))
                        .min_size(egui::vec2(0.0, 30.0))
                        .align(egui::Align2::LEFT_CENTER),
                );
                if self.focus_new_task {
                    self.focus_new_task = false;
                    r.request_focus();
                }
                let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                if kit::btn(ui, p, "plus", t("Thêm")).clicked() || enter {
                    self.add_task(&ctx);
                }
            });
            ui.add_space(6.0);
            let count = |f: Filter| self.data.tasks.iter().filter(|x| task_visible(x, f, today)).count();
            let labels = [
                (Filter::All, tf(format!("Tất cả ({})", count(Filter::All)))),
                (Filter::Today, tf(format!("Hôm nay ({})", count(Filter::Today)))),
                (Filter::Overdue, tf(format!("Quá hạn ({})", count(Filter::Overdue)))),
                (Filter::Done, tf(format!("Đã xong ({})", count(Filter::Done)))),
            ];
            let items: Vec<(Filter, &str)> = labels.iter().map(|(f, s)| (*f, s.as_str())).collect();
            ui.horizontal_wrapped(|ui| {
                let mut f = self.filter;
                if kit::seg(ui, p, &mut f, &items) {
                    self.filter = f;
                    self.edit_task = None;
                    self.edit_due = None;
                }
            });
        });

        let vis = visible(&self.data.tasks, self.filter, today);
        if vis.is_empty() {
            let (title, help) = match self.filter {
                _ if self.data.tasks.is_empty() => (t("Chưa có việc nào"), t("Gõ việc cần làm vào ô phía trên rồi nhấn Enter.")),
                Filter::Today => (t("Không có việc hạn hôm nay"), t("Việc có hạn hôm nay và chưa xong sẽ hiện ở đây.")),
                Filter::Overdue => (t("Không có việc quá hạn"), t("Mọi việc đều đúng hạn.")),
                Filter::Done => (t("Chưa xong việc nào"), t("Đánh dấu một việc là xong để thấy nó ở đây.")),
                Filter::All => (t("Chưa có việc nào"), ""),
            };
            kit::empty_state(ui, p, "check", title, help, |_| {});
            return;
        }
        let ids: Vec<u64> = vis.iter().map(|i| self.data.tasks[*i].id).collect();
        let mut rects: Vec<egui::Rect> = vec![];
        let mut changed = false;
        let mut trash: Option<u64> = None;
        let mut mv: Option<(u64, u64, bool)> = None;
        let mut drop_now = false;
        egui::ScrollArea::vertical().id_salt("tb-notes-tasks").auto_shrink([false; 2]).show(ui, |ui| {
            egui::Frame::new().inner_margin(egui::Margin { left: 8, right: 10, top: 0, bottom: 8 }).show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 2.0;
                for (k, &id) in ids.iter().enumerate() {
                    let Some(ti) = self.data.tasks.iter().position(|x| x.id == id) else { continue };
                    let row_w = ui.available_width();
                    let (rect, _) = ui.allocate_exact_size(egui::vec2(row_w, 36.0), Sense::hover());
                    rects.push(rect);
                    let dragging = self.drag == Some(id);
                    if dragging {
                        ui.painter().rect_filled(rect, 7.0, kit::accent_bg(p));
                    } else if ui.rect_contains_pointer(rect) {
                        ui.painter().rect_filled(rect, 7.0, p.bg2);
                    }
                    let task = self.data.tasks[ti].clone();
                    if task.prio == Prio::High && !task.done {
                        ui.painter().rect_filled(egui::Rect::from_min_size(rect.min + egui::vec2(0.0, 7.0), egui::vec2(3.0, 22.0)), 1.5, kit::RED);
                    }
                    let mut row = ui.new_child(egui::UiBuilder::new().max_rect(rect.shrink2(egui::vec2(6.0, 3.0))).layout(egui::Layout::left_to_right(egui::Align::Center)));
                    let ui = &mut row;
                    ui.spacing_mut().item_spacing.x = 6.0;
                    // Drag handle: six dots.
                    let (hr, hresp) = ui.allocate_exact_size(egui::vec2(14.0, 28.0), Sense::drag());
                    let hc = if hresp.hovered() || dragging { p.fg2 } else { p.fg3.gamma_multiply(0.7) };
                    for dx in [-2.5, 2.5] {
                        for dy in [-5.0, 0.0, 5.0] {
                            ui.painter().circle_filled(hr.center() + egui::vec2(dx, dy), 1.3, hc);
                        }
                    }
                    if hresp.hovered() {
                        ui.ctx().set_cursor_icon(egui::CursorIcon::Grab);
                    }
                    if hresp.drag_started() {
                        self.drag = Some(id);
                        self.edit_task = None;
                        self.edit_due = None;
                    }
                    if hresp.dragged() {
                        ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
                    }
                    if hresp.drag_stopped() {
                        drop_now = true;
                    }
                    // Done box.
                    let (cr, cresp) = ui.allocate_exact_size(egui::vec2(20.0, 28.0), Sense::click());
                    check_box(ui, p, egui::Rect::from_center_size(cr.center(), Vec2::splat(16.0)), task.done, cresp.hovered());
                    if cresp.on_hover_text(if task.done { t("Đánh dấu chưa xong") } else { t("Đánh dấu đã xong") }).clicked() {
                        self.data.tasks[ti].done ^= true;
                        changed = true;
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 4.0;
                        if kit::icon_btn(ui, p, "trash", t("Chuyển vào Thùng rác")).clicked() {
                            trash = Some(id);
                        }
                        // On a narrow row the text keeps the room; the handle still drags.
                        if row_w >= 420.0 {
                            if arrow_btn(ui, p, false, k + 1 < ids.len(), t("Chuyển xuống")).clicked() {
                                mv = Some((id, ids[k + 1], true));
                            }
                            if arrow_btn(ui, p, true, k > 0, t("Chuyển lên")).clicked() {
                                mv = Some((id, ids[k - 1], false));
                            }
                        }
                        // Due date: a chip, or a small field while editing.
                        let editing_due = self.edit_due.as_ref().is_some_and(|e| e.0 == id);
                        if editing_due {
                            let mut apply = false;
                            let mut cancel = false;
                            if let Some((_, text)) = self.edit_due.as_mut() {
                                let r = ui.add(egui::TextEdit::singleline(text).id(egui::Id::NULL.with(("tb-due", id))).hint_text(t("dd/mm, mai, +3")).desired_width(104.0).min_size(egui::vec2(0.0, 26.0)).align(egui::Align2::LEFT_CENTER));
                                if !r.has_focus() && !r.lost_focus() && !r.gained_focus() {
                                    r.request_focus();
                                }
                                if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                                    cancel = true;
                                } else if r.lost_focus() {
                                    apply = true;
                                }
                                if parse_due(text, today).is_none() {
                                    ui.painter().rect_stroke(r.rect, 4.0, Stroke::new(1.0, kit::RED), egui::StrokeKind::Outside);
                                }
                            }
                            if cancel {
                                self.edit_due = None;
                            } else if apply {
                                let text = self.edit_due.take().map(|e| e.1).unwrap_or_default();
                                match parse_due(&text, today) {
                                    Some(d) => {
                                        self.data.tasks[ti].due = d.map(iso);
                                        changed = true;
                                    }
                                    None => kit::toast(&ctx, kit::Kind::Error, tf(format!("Không hiểu ngày \"{}\"", text.trim()))),
                                }
                            }
                        } else {
                            let (label, color) = match task.due_date() {
                                Some(d) => {
                                    let c = if task.done {
                                        p.fg3
                                    } else if d < today {
                                        kit::bad_text(p)
                                    } else if d == today {
                                        kit::warn_text(p)
                                    } else {
                                        p.fg2
                                    };
                                    (due_label(d, today), c)
                                }
                                None => (t("+ Hạn").to_string(), p.fg3),
                            };
                            if chip(ui, p, &label, color, t("Đặt hạn: dd/mm, dd/mm/yyyy, hôm nay, mai, +3 (để trống để bỏ hạn)")).clicked() {
                                let cur = task.due_date().map(|d| d.format("%d/%m/%Y").to_string()).unwrap_or_default();
                                self.edit_due = Some((id, cur));
                                self.edit_task = None;
                            }
                        }
                        let pc = match task.prio {
                            Prio::High => kit::bad_text(p),
                            Prio::Normal => p.accent,
                            Prio::Low => p.fg3,
                        };
                        if chip(ui, p, task.prio.label(), if task.done { p.fg3 } else { pc }, t("Mức ưu tiên (nhấn để đổi)")).clicked() {
                            self.data.tasks[ti].prio = task.prio.next();
                            changed = true;
                        }
                        // The text fills what is left.
                        ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                            let editing = self.edit_task.as_ref().is_some_and(|e| e.0 == id);
                            if editing {
                                let mut done_edit = None;
                                if let Some((_, text)) = self.edit_task.as_mut() {
                                    let r = ui.add(egui::TextEdit::singleline(text).id(egui::Id::NULL.with(("tb-task", id))).desired_width(ui.available_width()).min_size(egui::vec2(0.0, 26.0)).align(egui::Align2::LEFT_CENTER));
                                    if !r.has_focus() && !r.lost_focus() && !r.gained_focus() {
                                        r.request_focus();
                                    }
                                    if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                                        done_edit = Some(false);
                                    } else if r.lost_focus() {
                                        done_edit = Some(true);
                                    }
                                }
                                match done_edit {
                                    Some(true) => {
                                        let text = self.edit_task.take().map(|e| e.1).unwrap_or_default();
                                        if !text.trim().is_empty() && text.trim() != task.text {
                                            self.data.tasks[ti].text = text.trim().to_string();
                                            changed = true;
                                        }
                                    }
                                    Some(false) => self.edit_task = None,
                                    None => {}
                                }
                            } else {
                                let w = ui.available_width().max(0.0);
                                let (tr, tresp) = ui.allocate_exact_size(egui::vec2(w, 28.0), Sense::click());
                                let shown = kit::elide(ui, &task.text, w, 13.5);
                                let mut job = egui::text::LayoutJob::default();
                                let mut fmt = egui::TextFormat { font_id: egui::FontId::proportional(13.5), color: if task.done { p.fg3 } else { p.fg }, ..Default::default() };
                                if task.done {
                                    fmt.strikethrough = Stroke::new(1.0, p.fg3);
                                }
                                job.append(&shown, 0.0, fmt);
                                let g = ui.painter().layout_job(job);
                                ui.painter().galley(egui::pos2(tr.left(), tr.center().y - g.size().y / 2.0), g, p.fg);
                                let tresp = if shown != task.text { tresp.on_hover_text(&task.text) } else { tresp.on_hover_text(t("Nhấn đúp để sửa")) };
                                if tresp.double_clicked() {
                                    self.edit_task = Some((id, task.text.clone()));
                                    self.edit_due = None;
                                }
                            }
                        });
                    });
                }
            });
        });
        // Drag: a line where the task will land, then the move on release.
        if let Some(did) = self.drag.filter(|d| ids.contains(d)) {
            if let Some(py) = ctx.pointer_interact_pos().map(|p| p.y) {
                let slot = rects.iter().position(|r| py < r.center().y).unwrap_or(rects.len());
                if let (Some(first), Some(last)) = (rects.first(), rects.last()) {
                    let y = if slot < rects.len() { rects[slot].top() - 1.0 } else { last.bottom() + 1.0 };
                    let x = first.x_range();
                    ui.painter().with_clip_rect(ui.clip_rect()).hline(x, y, Stroke::new(2.0, p.accent));
                }
                if drop_now {
                    mv = if slot < ids.len() { Some((did, ids[slot], false)) } else { ids.last().map(|l| (did, *l, true)) };
                }
            }
            ctx.request_repaint();
        }
        if drop_now || !ctx.input(|i| i.pointer.any_down()) {
            self.drag = None;
        }
        if let Some((id, target, after)) = mv {
            if move_to(&mut self.data.tasks, id, target, after) {
                changed = true;
            }
        }
        if let Some(id) = trash {
            let at = self.data.tasks.iter().position(|x| x.id == id).unwrap_or(0);
            self.data.trash_task(id, now_ms());
            self.edit_task = None;
            self.edit_due = None;
            self.set_undo(&ctx, t("Đã chuyển việc vào Thùng rác").to_string(), vec![(id, at)]);
            changed = true;
        }
        if changed {
            self.touch(&ctx);
        }
    }

    // ---------------------------------------------------------------- trash

    fn trash_ui(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let ctx = ui.ctx().clone();
        if self.data.trash.is_empty() {
            kit::empty_state(ui, p, "trash", t("Thùng rác trống"), t("Ghi chú và việc bị xoá nằm ở đây cho đến khi bạn dọn sạch."), |_| {});
            return;
        }
        let now = now_ms();
        let mut restore = None;
        let mut purge = None;
        egui::ScrollArea::vertical().id_salt("tb-notes-trash").auto_shrink([false; 2]).show(ui, |ui| {
            egui::Frame::new().inner_margin(egui::Margin::symmetric(10, 8)).show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 2.0;
                // Newest first.
                for i in (0..self.data.trash.len()).rev() {
                    let it = &self.data.trash[i];
                    let (icon, kind, name) = match &it.item {
                        Trashed::Note(n) => ("file", t("Ghi chú"), display_title(n)),
                        Trashed::Task(x) => ("check", t("Việc"), x.text.clone()),
                    };
                    let (rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 46.0), Sense::hover());
                    if ui.rect_contains_pointer(rect) {
                        ui.painter().rect_filled(rect, 7.0, p.bg2);
                    }
                    let mut row = ui.new_child(egui::UiBuilder::new().max_rect(rect.shrink2(egui::vec2(8.0, 4.0))).layout(egui::Layout::left_to_right(egui::Align::Center)));
                    icons::show(&mut row, icon, 15.0, p.fg3);
                    row.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if kit::btn(ui, p, "history", t("Khôi phục")).clicked() {
                            restore = Some(i);
                        }
                        if kit::icon_btn(ui, p, "trash", t("Xoá vĩnh viễn…")).clicked() {
                            purge = Some(trashed_id(&it.item));
                        }
                        ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| {
                            let w = ui.available_width();
                            let shown = kit::elide(ui, &name, w, 13.0);
                            let r = ui.label(RichText::new(&shown).size(13.0).color(p.fg));
                            if shown != name {
                                r.on_hover_text(&name);
                            }
                            ui.label(RichText::new(tf(format!("{} · xoá lúc {}", kind, when(it.at, now)))).size(11.0).color(p.fg3));
                        });
                    });
                }
            });
        });
        if purge.is_some() {
            self.purge_one = purge;
        }
        if let Some(i) = restore {
            self.data.restore(i);
            kit::toast(&ctx, kit::Kind::Ok, t("Đã khôi phục"));
            self.touch(&ctx);
        }
    }
}

// ------------------------------------------------------------------ tests

#[cfg(test)]
mod tests {
    use super::*;

    fn d(y: i32, m: u32, day: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(y, m, day).unwrap()
    }

    fn note(title: &str, body: &str) -> Note {
        Note { id: 1, title: title.into(), body: body.into(), ..Default::default() }
    }

    fn task(id: u64, due: Option<&str>, done: bool) -> Task {
        Task { id, text: format!("t{id}"), due: due.map(String::from), done, ..Default::default() }
    }

    #[test]
    fn fold_drops_marks_and_case() {
        assert_eq!(fold("Báo Cáo Tuần"), "bao cao tuan");
        assert_eq!(fold("Đường đi"), "duong di");
        assert_eq!(fold("THUỞ"), "thuo");
        // Decomposed: "e" + combining acute.
        assert_eq!(fold("cafe\u{301}"), "cafe");
    }

    #[test]
    fn search_ignores_marks_and_needs_every_word() {
        let n = note("Báo cáo tuần", "Gửi cho **Hiếu** trước thứ Sáu");
        assert!(note_matches(&n, "bao cao"));
        assert!(note_matches(&n, "BÁO"));
        assert!(note_matches(&n, "hieu thu sau"));
        assert!(note_matches(&n, "  "));
        assert!(!note_matches(&n, "bao thang"));
        // Typed with marks matches text written without them too.
        let plain = note("bao cao", "");
        assert!(note_matches(&plain, "báo cáo"));
    }

    #[test]
    fn tags_clean_add_count_and_search() {
        assert_eq!(clean_tag("  #Việc nhà "), "Việc-nhà");
        let mut tags = vec!["git".to_string()];
        assert!(add_tags(&mut tags, "#Docker, GIT  sql"));
        assert_eq!(tags, vec!["git", "Docker", "sql"]);
        assert!(!add_tags(&mut tags, " , # "));
        let mut a = note("A", "x");
        a.tags = vec!["việc".into(), "git".into()];
        let mut b = note("B", "y");
        b.tags = vec!["Git".into()];
        assert_eq!(tag_counts(&[a.clone(), b.clone()]), vec![("git".to_string(), 2), ("việc".to_string(), 1)]);
        assert!(has_tag(&b, "GIT") && !has_tag(&b, "viec"));
        // "#vi" finds the tag "việc" (marks ignored, prefix); plain words search tags too.
        assert!(note_matches(&a, "#vi"));
        assert!(note_matches(&a, "#VIEC x"));
        assert!(!note_matches(&b, "#viec"));
        assert!(note_matches(&b, "git"));
        assert!(note_matches(&b, ""));
    }

    #[test]
    fn markdown_export_text_and_file_name() {
        let mut n = note(" Kế hoạch ", "- [ ] a\n\n");
        n.tags = vec!["việc".into(), "q4".into()];
        assert_eq!(note_markdown(&n), "# Kế hoạch\n\n#việc #q4\n\n- [ ] a\n");
        assert_eq!(note_markdown(&note("", "chỉ nội dung")), "chỉ nội dung\n");
        assert_eq!(md_file_name(&n), "Kế hoạch.md");
        assert_eq!(md_file_name(&note("a/b: c?*", "")), "a b c.md");
        assert_eq!(md_file_name(&note("", "")), "ghi-chu.md");
        assert_eq!(md_file_name(&note("...", "")), "ghi-chu.md");
        // Windows device names get a "_" (a note titled "Con" is common in Vietnamese).
        assert_eq!(md_file_name(&note("Con", "")), "Con_.md");
        assert_eq!(md_file_name(&note("nul.tar", "")), "nul_.tar.md");
        assert_eq!(md_file_name(&note("com1", "")), "com1_.md");
        assert_eq!(md_file_name(&note("Con mèo", "")), "Con mèo.md");
        assert_eq!(md_file_name(&note("COM", "")), "COM.md");
        assert_eq!(md_file_name(&note("Comá", "")), "Comá.md");
        assert_eq!(md_file_name(&note(&"x".repeat(200), "")).chars().count(), 83);
    }

    #[test]
    fn titles_fall_back_to_the_body() {
        assert_eq!(display_title(&note("  Hello ", "x")), "Hello");
        assert_eq!(display_title(&note("", "\n# Kế hoạch\nnội dung")), "Kế hoạch");
        assert_eq!(display_title(&note("", "- [ ] mua sữa")), "mua sữa");
        assert_eq!(snippet(&note("", "# Kế hoạch\n\nnội dung")), "nội dung");
    }

    #[test]
    fn persistence_round_trip() {
        let dir = std::env::temp_dir().join(format!("tb-notes-test-{}-{}", std::process::id(), now_ms()));
        let path = dir.join("native-tb-notes.json");
        assert_eq!(load_from(&path), Ok(None));
        let mut data = Data::default();
        data.fix_ids();
        let a = data.new_id();
        data.notes.push(Note { id: a, title: "Tiếng Việt có dấu".into(), body: "- [x] xong\n`code`".into(), pinned: true, created: 1, updated: 2, tags: vec!["việc".into()] });
        let b = data.new_id();
        data.tasks.push(Task { id: b, text: "Việc".into(), due: Some("2026-12-24".into()), prio: Prio::High, done: false, created: 3 });
        let c = data.new_id();
        data.tasks.push(Task { id: c, text: "Xóa".into(), ..Default::default() });
        data.trash_task(c, 99);
        write_atomic(&path, &serde_json::to_string_pretty(&data).unwrap()).unwrap();
        // Overwriting an existing file works too (rename over it).
        write_atomic(&path, &serde_json::to_string_pretty(&data).unwrap()).unwrap();
        let back = load_from(&path).unwrap().unwrap();
        assert_eq!(back, data);
        assert!(back.next_id > c);
        // No temp files left behind.
        let left: Vec<_> = std::fs::read_dir(&dir).unwrap().flatten().map(|e| e.file_name()).collect();
        assert_eq!(left.len(), 1, "{left:?}");
        // Restore brings the task back.
        let mut back = back;
        back.restore(0);
        assert!(back.trash.is_empty() && back.tasks.iter().any(|t| t.id == c));
        // A broken file is an error, not empty data.
        std::fs::write(&path, "{ not json").unwrap();
        assert!(load_from(&path).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn old_or_partial_files_load_with_defaults() {
        let d: Data = serde_json::from_str(r#"{"notes":[{"id":7,"title":"x"}],"tasks":[{"id":9,"text":"y","prio":"low"}]}"#).unwrap();
        let mut d = d;
        d.fix_ids();
        assert_eq!(d.notes[0].body, "");
        assert_eq!(d.tasks[0].prio, Prio::Low);
        assert_eq!(d.next_id, 10);
        assert_eq!(d.new_id(), 10);
    }

    #[test]
    fn todo_filters() {
        let today = d(2026, 12, 12);
        let tasks = vec![
            task(1, Some("2026-12-12"), false), // today
            task(2, Some("2026-12-01"), false), // overdue
            task(3, Some("2026-12-01"), true),  // done (was overdue)
            task(4, None, false),               // no date
            task(5, Some("2026-12-20"), false), // later
            task(6, Some("2026-12-12"), true),  // done today
        ];
        assert_eq!(visible(&tasks, Filter::All, today), vec![0, 1, 2, 3, 4, 5]);
        assert_eq!(visible(&tasks, Filter::Today, today), vec![0]);
        assert_eq!(visible(&tasks, Filter::Overdue, today), vec![1]);
        assert_eq!(visible(&tasks, Filter::Done, today), vec![2, 5]);
    }

    #[test]
    fn reorder_moves_before_or_after() {
        let ids = |v: &Vec<Task>| v.iter().map(|t| t.id).collect::<Vec<_>>();
        let mut v: Vec<Task> = (1..=4).map(|i| task(i, None, false)).collect();
        assert!(move_to(&mut v, 4, 1, false));
        assert_eq!(ids(&v), vec![4, 1, 2, 3]);
        assert!(move_to(&mut v, 4, 3, true));
        assert_eq!(ids(&v), vec![1, 2, 3, 4]);
        assert!(move_to(&mut v, 2, 3, true));
        assert_eq!(ids(&v), vec![1, 3, 2, 4]);
        assert!(!move_to(&mut v, 2, 2, false));
        assert!(!move_to(&mut v, 3, 2, false), "already just before");
        assert!(!move_to(&mut v, 9, 2, false));
        assert_eq!(ids(&v), vec![1, 3, 2, 4]);
    }

    #[test]
    fn due_dates_read_many_forms() {
        let today = d(2026, 12, 12);
        assert_eq!(parse_due("", today), Some(None));
        assert_eq!(parse_due("Hôm nay", today), Some(Some(today)));
        assert_eq!(parse_due("mai", today), Some(Some(d(2026, 12, 13))));
        assert_eq!(parse_due("+20", today), Some(Some(d(2027, 1, 1))));
        assert_eq!(parse_due("25/12", today), Some(Some(d(2026, 12, 25))));
        assert_eq!(parse_due("1/2/27", today), Some(Some(d(2027, 2, 1))));
        assert_eq!(parse_due("2027-03-04", today), Some(Some(d(2027, 3, 4))));
        assert_eq!(parse_due("31/02", today), None);
        assert_eq!(parse_due("soon", today), None);
    }

    #[test]
    fn quick_add_reads_due_and_priority() {
        let today = d(2026, 12, 12);
        assert_eq!(quick_task("Mua sữa @mai !", today), ("Mua sữa".into(), Some(d(2026, 12, 13)), Prio::High));
        assert_eq!(quick_task("Gọi @ngày mai", today), ("Gọi".into(), Some(d(2026, 12, 13)), Prio::Normal));
        assert_eq!(quick_task("Email a@b.com", today), ("Email a@b.com".into(), None, Prio::Normal));
        assert_eq!(quick_task("Hỏi @team về @25/12", today), ("Hỏi @team về".into(), Some(d(2026, 12, 25)), Prio::Normal));
    }

    #[test]
    fn markdown_blocks_and_checkbox_toggle() {
        let src = "# Tiêu đề\n\nĐoạn **đậm** và *nghiêng* với [link](https://x.y).\n\n- a\n  - b\n- [ ] việc\n- [x] xong\n\n1. một\n2. hai\n\n```\nlet x = 1;\n```\n";
        let b = parse_md(src);
        assert!(matches!(&b[0], Blk::Heading(1, s) if s[0].text == "Tiêu đề"));
        let Blk::Para(s, false) = &b[1] else { panic!("{:?}", b[1]) };
        assert!(s.iter().any(|x| x.strong && x.text == "đậm"));
        assert!(s.iter().any(|x| x.italic && x.text == "nghiêng"));
        assert!(s.iter().any(|x| x.link.as_deref() == Some("https://x.y")));
        assert!(matches!(&b[2], Blk::Item(0, Marker::Bullet, _)));
        assert!(matches!(&b[3], Blk::Item(1, Marker::Bullet, _)));
        let Blk::Item(0, Marker::Task(false, off), _) = b[4] else { panic!("{:?}", b[4]) };
        assert!(matches!(b[5], Blk::Item(0, Marker::Task(true, _), _)));
        assert!(matches!(b[6], Blk::Item(0, Marker::Num(1), _)));
        assert!(matches!(b[7], Blk::Item(0, Marker::Num(2), _)));
        assert!(matches!(&b[8], Blk::Code(c) if c == "let x = 1;"));
        let mut text = src.to_string();
        assert!(toggle_task(&mut text, off));
        assert!(text.contains("- [x] việc"));
        assert!(toggle_task(&mut text, off));
        assert_eq!(text, src);
        assert!(!toggle_task(&mut text, 0));
    }

    #[test]
    fn times_read_relative_to_now() {
        use chrono::TimeZone;
        let at = |y, m, d, h, mi| chrono::Local.with_ymd_and_hms(y, m, d, h, mi, 0).single().unwrap().timestamp_millis();
        let now = at(2026, 12, 12, 15, 0);
        assert_eq!(when(at(2026, 12, 12, 9, 5), now), "09:05");
        assert_eq!(when(at(2026, 12, 11, 9, 5), now), "Hôm qua");
        assert_eq!(when(at(2026, 3, 1, 9, 5), now), "01/03");
        assert_eq!(when(at(2025, 3, 1, 9, 5), now), "01/03/2025");
    }

    #[test]
    fn sort_orders_keep_pinned_first() {
        let mk = |id: u64, title: &str, created: i64, updated: i64, pinned: bool| Note { id, title: title.into(), created, updated, pinned, ..Default::default() };
        let notes = vec![mk(1, "Bò", 10, 50, false), mk(2, "an", 30, 20, false), mk(3, "Cá", 20, 40, false), mk(4, "Zeta", 5, 5, true)];
        assert_eq!(sort_notes(&notes, NoteSort::Updated), vec![4, 1, 3, 2]);
        assert_eq!(sort_notes(&notes, NoteSort::Created), vec![4, 2, 3, 1]);
        assert_eq!(sort_notes(&notes, NoteSort::Title), vec![4, 2, 1, 3], "marks and case ignored");
        // Old files have no sort and load as "latest edit".
        let d: Data = serde_json::from_str(r#"{"notes":[]}"#).unwrap();
        assert_eq!(d.sort, NoteSort::Updated);
        let d: Data = serde_json::from_str(r#"{"sort":"title"}"#).unwrap();
        assert_eq!(d.sort, NoteSort::Title);
    }

    #[test]
    fn wiki_links_split_find_and_backlink() {
        assert_eq!(
            split_wiki("xem [[Kế hoạch]] và [[ a ]]."),
            vec![("xem ".to_string(), None), ("Kế hoạch".to_string(), Some("Kế hoạch".to_string())), (" và ".to_string(), None), ("a".to_string(), Some("a".to_string())), (".".to_string(), None)]
        );
        assert_eq!(split_wiki("[[ ]] [[a\nb]] [[x"), vec![("[[ ]] [[a\nb]] [[x".to_string(), None)]);
        assert_eq!(split_wiki("[[[a]]"), vec![("[".to_string(), None), ("a".to_string(), Some("a".to_string()))]);
        assert_eq!(wiki_targets("[[A]] [[a]] [[Ă]] [[b]]"), vec!["A".to_string(), "b".to_string()]);
        let mut a = note("Kế hoạch", "");
        a.id = 1;
        let mut b = note("", "# Nhật ký\nxem [[ke hoach]]");
        b.id = 2;
        let mut c = note("C", "[[Không có]]");
        c.id = 3;
        let notes = vec![a, b, c];
        assert_eq!(find_note(&notes, " KẾ HOẠCH "), Some(1));
        assert_eq!(find_note(&notes, "nhat ky"), Some(2), "a title from the body counts");
        assert_eq!(find_note(&notes, "Không có"), None);
        assert_eq!(backlinks(&notes, 1), vec![2]);
        assert!(backlinks(&notes, 2).is_empty());
    }

    #[test]
    fn renaming_rewrites_only_matching_links() {
        let body = "xem [[Kế hoạch]], [[ ke hoach ]] và [[Khác]] [[ ]] `[[x]]` [[Kế";
        assert_eq!(rename_links(body, "kế hoạch", " Kế hoạch 2027 ").as_deref(), Some("xem [[Kế hoạch 2027]], [[Kế hoạch 2027]] và [[Khác]] [[ ]] `[[x]]` [[Kế"));
        assert_eq!(rename_links(body, "Không có", "Mới"), None);
        assert_eq!(rename_links("[[a]]", "a", ""), None, "an empty new title changes nothing");
        assert_eq!(rename_links("[[a]]", "a", "b]]c"), None, "a title that cannot be a link");
        assert_eq!(rename_links("[[[a]]", "a", "b").as_deref(), Some("[[[b]]"));
        // The renamed links still lead to the note under its new title.
        let mut n = note("Kế hoạch 2027", "");
        n.id = 5;
        let back = rename_links(body, "Kế hoạch", "Kế hoạch 2027").unwrap();
        assert!(wiki_targets(&back).iter().any(|t| find_note(std::slice::from_ref(&n), t) == Some(5)));
    }

    #[test]
    fn words_are_counted_without_markdown_marks() {
        assert_eq!(word_count(""), 0);
        assert_eq!(word_count("# Tiêu đề\n\n- [ ] mua **sữa** ở `chợ`, 2 hộp — xong!"), 9);
        assert_eq!(word_count("it's cafe\u{301} ---"), 2);
    }

    #[test]
    fn rendered_view_turns_wiki_links_into_note_links() {
        let b = parse_md("Xem [[Kế hoạch]] nhé, và `[[mã]]` thì không.");
        let Blk::Para(s, _) = &b[0] else { panic!("{:?}", b) };
        let links: Vec<&str> = s.iter().filter_map(|x| x.link.as_deref()).collect();
        assert_eq!(links, vec!["note:Kế hoạch"]);
        assert!(s.iter().any(|x| x.link.is_some() && x.text == "Kế hoạch"));
        assert!(s.iter().any(|x| x.code && x.text == "[[mã]]"));
        let b = parse_md("- [ ] gọi [[Hiếu]]");
        let Blk::Item(_, Marker::Task(false, _), s) = &b[0] else { panic!("{:?}", b) };
        assert!(s.iter().any(|x| x.link.as_deref() == Some("note:Hiếu")));
    }
    /// A page with unsaved edits over a file that could not be loaded.
    fn closing_state(path: &Path) -> State {
        let mut s = State::default();
        s.path = path.to_path_buf();
        s.loaded = true;
        s.dirty = true;
        s.bad_file = true;
        s
    }

    #[test]
    fn bad_file_is_copied_aside_before_it_is_written_over() {
        let dir = std::env::temp_dir().join(format!("tb-notes-bad-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("notes.json");
        // Nothing there: nothing to keep.
        assert!(copy_aside(&path).unwrap().is_none());
        std::fs::write(&path, "{broken").unwrap();
        let a = copy_aside(&path).unwrap().unwrap();
        std::fs::write(&path, "{other").unwrap();
        let b = copy_aside(&path).unwrap().unwrap();
        assert_ne!(a, b, "an earlier copy is never overwritten");
        assert!(a.file_name().unwrap().to_string_lossy().starts_with("notes.json.bad-"));
        assert_eq!(std::fs::read_to_string(&a).unwrap(), "{broken");
        assert_eq!(std::fs::read_to_string(&b).unwrap(), "{other");

        // Closing the page with edits over a corrupt file: the original is kept first.
        std::fs::write(&path, "{corrupt").unwrap();
        let before = std::fs::read_dir(&dir).unwrap().count();
        drop(closing_state(&path));
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), before + 1);
        assert!(load_from(&path).unwrap().is_some(), "the new data was written");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn undo_puts_notes_and_tasks_back_where_they_were() {
        let mut d = Data::default();
        d.fix_ids();
        for i in 1..=5 {
            let id = d.new_id();
            d.tasks.push(Task { id, text: format!("t{i}"), done: i % 2 == 1, ..Default::default() });
        }
        let n = d.new_id();
        d.notes.push(Note { id: n, title: "Ghi chú".into(), ..Default::default() });
        let before = d.tasks.clone();
        // "Dọn việc đã xong": tasks 1, 3, 5 (indexes 0, 2, 4) go to the trash together.
        let items: Vec<(u64, usize)> = d.tasks.iter().enumerate().filter(|(_, t)| t.done).map(|(i, t)| (t.id, i)).collect();
        for (id, _) in &items {
            d.trash_task(*id, 1);
        }
        d.trash_note(n, 2);
        assert_eq!(d.tasks.len(), 2);
        assert_eq!(d.untrash(&items), 3);
        assert_eq!(d.tasks, before, "same order as before the delete");
        assert_eq!(d.untrash(&[(n, 0)]), 1);
        assert!(d.trash.is_empty() && d.notes.iter().any(|x| x.id == n));
        // Already restored (or purged): nothing happens.
        assert_eq!(d.untrash(&[(n, 0)]), 0);
        // An old index past the end lands at the end.
        let id = d.tasks[0].id;
        d.trash_task(id, 3);
        assert_eq!(d.untrash(&[(id, 99)]), 1);
        assert_eq!(d.tasks.last().map(|t| t.id), Some(id));
    }

    #[test]
    fn markdown_files_import_as_notes() {
        let mut n = note("Kế hoạch C#", "- [ ] a\n\n## Phần 2\nxong");
        n.tags = vec!["việc".into(), "q4".into()];
        // What export writes reads back the same.
        assert_eq!(note_from_markdown("tep", &note_markdown(&n)), ("Kế hoạch C#".to_string(), n.tags.clone(), n.body.clone()));
        // No heading: the file name is the title; CRLF, BOM and blank lines are handled.
        assert_eq!(note_from_markdown(" Nhật ký ", "\u{feff}\r\n\r\ndòng 1\r\ndòng 2\r\n\r\n"), ("Nhật ký".to_string(), vec![], "dòng 1\ndòng 2".to_string()));
        // "## x" is not the title; "#tag" alone after the title is the tags; "# x" in a tag line is not.
        assert_eq!(note_from_markdown("a", "## Mục\nx"), ("a".to_string(), vec![], "## Mục\nx".to_string()));
        assert_eq!(note_from_markdown("a", "# T\n#một #hai\n\nbody"), ("T".to_string(), vec!["một".to_string(), "hai".to_string()], "body".to_string()));
        assert_eq!(note_from_markdown("a", "# T\n#một ## hai\nbody"), ("T".to_string(), vec![], "#một ## hai\nbody".to_string()));
        assert_eq!(note_from_markdown("", ""), (String::new(), vec![], String::new()));
        assert_eq!(note_from_markdown("run", "#!/bin/sh\necho"), ("run".to_string(), vec![], "#!/bin/sh\necho".to_string()));
    }

    #[test]
    fn undo_bar_stays_while_the_pointer_is_on_it() {
        assert_eq!(undo_until(10.0, 5.0, false), 10.0);
        assert_eq!(undo_until(10.0, 5.0, true), 10.0, "never shortened");
        assert_eq!(undo_until(10.0, 9.5, true), 11.5);
        // Pointer gone: the pushed-back time stands, then the bar closes.
        assert_eq!(undo_until(11.5, 10.0, false), 11.5);
    }

    #[test]
    fn exported_file_names_never_clash() {
        let mut taken: std::collections::HashSet<String> = ["a.md".to_string(), "b (2).md".to_string()].into_iter().collect();
        assert_eq!(unique_name("A.md", &mut taken), "A (2).md", "case is ignored, as on Windows");
        assert_eq!(unique_name("a.md", &mut taken), "a (3).md");
        assert_eq!(unique_name("b.md", &mut taken), "b.md");
        assert_eq!(unique_name("b.md", &mut taken), "b (3).md");
        assert_eq!(unique_name("Kế hoạch.md", &mut taken), "Kế hoạch.md");
        assert_eq!(unique_name("noext", &mut taken), "noext");
        assert_eq!(unique_name("noext", &mut taken), "noext (2)");
    }

    #[test]
    fn search_line_shows_the_matching_line_near_its_match() {
        let n = note("Kế hoạch", "# Kế hoạch\n- [ ] gọi **Hiếu** về báo cáo\n\nmột dòng rất dài ở đây với nhiều chữ trước khi tới chỗ cần tìm là Docker compose");
        assert_eq!(search_line(&n, "hieu").as_deref(), Some("gọi Hiếu về báo cáo"));
        let far = search_line(&n, "docker").unwrap();
        assert!(far.starts_with('…') && far.contains("Docker compose"), "{far}");
        assert!(far.chars().count() < 40, "{far}");
        assert_eq!(search_line(&n, "khong co"), None);
        assert_eq!(search_line(&n, "#viec"), None, "tag words are not searched in the body");
        assert_eq!(search_line(&n, "  "), None);
        // A line of only marks and an empty body never panic.
        assert_eq!(search_line(&note("", ""), "a"), None);
        assert_eq!(search_line(&note("", "\u{301}\u{301}x"), "x").as_deref(), Some("\u{301}\u{301}x"));
    }

    #[test]
    fn duplicates_copy_text_and_tags_but_not_the_pin() {
        let mut n = note("", "# Nhật ký\nnội dung");
        n.pinned = true;
        n.tags = vec!["việc".into()];
        let d = duplicate_of(&n, 9, 123);
        assert_eq!((d.id, d.created, d.updated, d.pinned), (9, 123, 123, false));
        assert!(d.title.starts_with("Nhật ký") && d.title.len() > "Nhật ký".len());
        assert_eq!((d.body.as_str(), d.tags.clone()), (n.body.as_str(), n.tags.clone()));
    }

    #[test]
    fn checklist_counts_ticked_boxes_outside_code() {
        assert_eq!(checklist("no boxes [link](x)"), (0, 0));
        assert_eq!(checklist("- [ ] a\n- [x] b\n- [X] c\n- d"), (2, 3));
        assert_eq!(checklist("```\n- [x] code\n```\n\n- [ ] a"), (0, 1));
    }

    #[test]
    fn chips_fill_whole_rows_and_leave_room_for_the_rest() {
        // Three 30 px chips with 5 px gaps fill a 100 px row exactly.
        assert_eq!(chips_that_fit(&[30.0; 6], 0.0, 100.0, 5.0, 2, 20.0), 6);
        // A seventh does not fit in two rows: the last place goes to the "+N" chip.
        assert_eq!(chips_that_fit(&[30.0; 7], 0.0, 100.0, 5.0, 2, 20.0), 5);
        // The first row may start part way; a chip wider than a row still takes one.
        assert_eq!(chips_that_fit(&[30.0; 2], 80.0, 100.0, 5.0, 1, 20.0), 0);
        assert_eq!(chips_that_fit(&[300.0], 0.0, 100.0, 5.0, 1, 20.0), 1);
        assert_eq!(chips_that_fit(&[], 0.0, 100.0, 5.0, 2, 20.0), 0);
    }

    #[test]
    fn body_keys_continue_lists_and_wrap_the_selection() {
        let e = body_edit("- [ ] mua sữa", (13, 13), BodyKey::Enter).unwrap();
        assert_eq!((e.text.as_str(), e.sel), ("- [ ] mua sữa\n- [ ] ", (20, 20)));
        let e = body_edit("- a\n- ", (6, 6), BodyKey::Enter).unwrap();
        assert_eq!((e.text.as_str(), e.sel), ("- a\n", (4, 4)), "an empty item ends the list");
        assert!(body_edit("chữ thường", (10, 10), BodyKey::Enter).is_none(), "a plain line keeps its Enter");
        let e = body_edit("say hello now", (4, 9), BodyKey::Bold).unwrap();
        assert_eq!((e.text.as_str(), e.sel), ("say **hello** now", (6, 11)));
        let e = body_edit(&e.text, e.sel, BodyKey::Bold).unwrap();
        assert_eq!(e.text, "say hello now", "a second Ctrl+B takes it off");
        let e = body_edit("một từ", (4, 6), BodyKey::Italic).unwrap();
        assert_eq!((e.text.as_str(), e.sel), ("một *từ*", (5, 7)));
    }

    #[test]
    fn writes_stay_blocked_while_the_copy_fails() {
        let dir = std::env::temp_dir().join(format!("tb-notes-lock-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        // A directory in place of the file: it can neither be read nor copied.
        let path = dir.join("notes.json");
        std::fs::create_dir_all(&path).unwrap();
        let mut bad = true;
        assert!(keep_bad_file(&path, &mut bad).is_err());
        assert!(bad, "still blocked");
        drop(closing_state(&path));
        assert!(path.is_dir(), "nothing was written over it");
        let mut ok = false;
        assert!(keep_bad_file(&path, &mut ok).is_ok(), "a good file needs no copy");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
