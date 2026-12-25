//! Toolbox page "Ghi chú": quick Markdown notes and a todo list, kept in native-tb-notes.json.
//!
//! Notes: a list (pinned first, then the latest edit), search across titles, contents and tags
//! that ignores case and Vietnamese marks ("#tag" and the tag chips filter by tag), a Markdown
//! editor with a rendered view whose checkboxes can be ticked and whose `[[title]]` links open (or
//! create) another note (renaming a note updates the links to it), backlinks, a word count, a sort menu (latest edit / newest / title), duplicate (Ctrl+D), the matching line shown
//! (highlighted) in the list while searching, and export of a note to a .md file. Todo: tasks with a due date and a priority, a done toggle, filters (all / today /
//! overdue / done), a search (Ctrl+F) and reordering by drag or the up/down buttons. A task can repeat (every day / working day / week / month): ticking it moves its due date to the next one. Deleting moves notes and tasks
//! to "Thùng rác", where they can be restored, deleted one by one or emptied for good (each
//! after a confirmation); right after a delete a "Hoàn tác" bar (or Ctrl+Z) puts it back. Markdown
//! files import as notes, and every note exports to a folder as .md files (never over a file
//! already there). A failed write is retried and the data is written again on close.
//!
//! Every change goes to a writer thread (`AutoSave`) in the frame it is made. The thread waits for
//! a short pause, then writes the JSON to a temp file which is renamed over the real one, so a
//! crash never leaves half a file behind. The page itself is not needed for that: switching to
//! another tool or hiding the window right after typing loses nothing.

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
use std::time::{Duration, Instant};

/// The quiet after the last edit before the data is written.
const SAVE_DELAY: Duration = Duration::from_millis(600);
/// Somebody typing without a pause still gets a write this often.
const SAVE_MAX: Duration = Duration::from_secs(3);
/// The wait before a failed write is tried again.
const SAVE_RETRY: Duration = Duration::from_secs(4);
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
            Prio::Normal => t("Thường"),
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
    /// Only with a due date.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub repeat: Option<Repeat>,
    /// The day a monthly task is meant for while its due date is an earlier one: 31 on 28/02, so
    /// the next one is 31/03. 0: the due date's own day.
    #[serde(skip_serializing_if = "is_zero")]
    pub month_day: u32,
}

fn is_zero(n: &u32) -> bool {
    *n == 0
}

impl Task {
    fn due_date(&self) -> Option<NaiveDate> {
        self.due.as_deref().and_then(parse_iso)
    }

    /// Sets the due date; without one a task cannot repeat.
    fn set_due(&mut self, due: Option<String>) {
        if self.due != due {
            self.due = due;
            self.month_day = 0;
        }
        if self.due.is_none() {
            self.repeat = None;
        }
    }

    /// Sets how the task repeats. One without a due date starts today (a working-day one on the
    /// next working day), one already done is open again.
    fn set_repeat(&mut self, every: Option<Repeat>, today: NaiveDate) {
        if self.repeat == every {
            return;
        }
        self.repeat = every;
        self.month_day = 0;
        if let Some(every) = every {
            self.done = false;
            if self.due_date().is_none() {
                self.due = if every == Repeat::Workday { workday_from(today) } else { Some(today) }.map(iso);
            }
        }
    }

    /// The done box was clicked. An open repeating task stays open and moves to its next day,
    /// which is returned.
    fn tick(&mut self, today: NaiveDate) -> Option<NaiveDate> {
        if let (false, Some(every), Some(due)) = (self.done, self.repeat, self.due_date()) {
            let day = self.month_day.max(due.day());
            if let Some(next) = next_due(due, every, day, today) {
                self.due = Some(iso(next));
                self.month_day = if every == Repeat::Month && next.day() < day { day } else { 0 };
                return Some(next);
            }
        }
        self.done ^= true;
        None
    }
}

/// How often a task comes back.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Repeat {
    Day,
    /// Monday to Friday.
    Workday,
    Week,
    Month,
}

impl Repeat {
    const ALL: [Repeat; 4] = [Repeat::Day, Repeat::Workday, Repeat::Week, Repeat::Month];

    fn label(self) -> &'static str {
        match self {
            Repeat::Day => t("Mỗi ngày"),
            Repeat::Workday => t("Mỗi ngày làm việc"),
            Repeat::Week => t("Mỗi tuần"),
            Repeat::Month => t("Mỗi tháng"),
        }
    }

    /// As typed after "@" in the quick-add line, folded.
    fn read(s: &str) -> Option<Repeat> {
        Some(match s {
            "moi ngay" | "hang ngay" | "every day" | "daily" => Repeat::Day,
            "moi ngay lam viec" | "ngay lam viec" | "every workday" | "every weekday" | "workdays" | "weekdays" => Repeat::Workday,
            "moi tuan" | "hang tuan" | "every week" | "weekly" => Repeat::Week,
            "moi thang" | "hang thang" | "every month" | "monthly" => Repeat::Month,
            _ => return None,
        })
    }
}

/// `d`, or the Monday after when it is a weekend day.
fn workday_from(mut d: NaiveDate) -> Option<NaiveDate> {
    while d.weekday().num_days_from_monday() >= 5 {
        d = d.succ_opt()?;
    }
    Some(d)
}

/// The next day of a task due on `due`: after that day and after today, so a late tick never gives
/// a day already past. `day`: the day of the month a monthly one is meant for (the last day of a
/// shorter month).
pub fn next_due(due: NaiveDate, every: Repeat, day: u32, today: NaiveDate) -> Option<NaiveDate> {
    let after = due.max(today);
    match every {
        Repeat::Day => after.succ_opt(),
        Repeat::Workday => workday_from(after.succ_opt()?),
        Repeat::Week => due.checked_add_signed(chrono::Duration::days(((after - due).num_days() / 7 + 1) * 7)),
        Repeat::Month => {
            let month = |d: NaiveDate| d.year() * 12 + d.month0() as i32;
            let from = month(after).max(month(due) + 1);
            (from..from + 2).find_map(|k| {
                let (y, m) = (k.div_euclid(12), k.rem_euclid(12) as u32 + 1);
                (28..=day.clamp(28, 31)).rev().find_map(|last| NaiveDate::from_ymd_opt(y, m, day.min(last))).filter(|d| *d > after)
            })
        }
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

    /// Makes ids unique and `next_id` larger than every id in the file (a hand-edited file may be
    /// off): with two notes under one id, deleting one could take the other with it.
    fn fix_ids(&mut self) {
        const TOP: u64 = 1 << 53;
        let mut next = 1;
        let mut seen = std::collections::HashSet::new();
        for pass in 0..2 {
            let ids = self.notes.iter_mut().map(|n| &mut n.id).chain(self.tasks.iter_mut().map(|t| &mut t.id)).chain(self.trash.iter_mut().map(|t| match &mut t.item {
                Trashed::Note(n) => &mut n.id,
                Trashed::Task(t) => &mut t.id,
            }));
            for id in ids {
                if pass == 0 {
                    // The first user of a good id keeps it; the others are marked with 0.
                    if *id == 0 || *id >= TOP || !seen.insert(*id) {
                        *id = 0;
                    }
                    next = next.max(*id + 1);
                } else if *id == 0 {
                    *id = next;
                    next += 1;
                }
            }
        }
        if self.next_id >= TOP {
            self.next_id = 0;
        }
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

    /// Takes the note `id` out of the list when it has neither a title nor a body. If it was
    /// written in before (`before`: its longest version since it was opened), that version goes to
    /// the trash: emptying a note and clicking another one must not lose the text for good.
    /// Returns whether something went to the trash.
    fn drop_blank(&mut self, id: u64, before: Option<Note>, now: i64) -> bool {
        let Some(i) = self.notes.iter().position(|n| n.id == id && is_blank(n)) else { return false };
        let gone = self.notes.remove(i);
        match before.filter(|b| b.id == id && !is_blank(b)) {
            Some(b) => {
                self.trash.push(TrashItem { at: now, item: Trashed::Note(Note { pinned: gone.pinned, tags: gone.tags, ..b }) });
                true
            }
            None => false,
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

/// Neither a title nor a body.
fn is_blank(n: &Note) -> bool {
    n.title.trim().is_empty() && n.body.trim().is_empty()
}

/// Keeps in `longest` the longest version of the open note seen since it was opened.
fn keep_longest(longest: &mut Option<Note>, n: &Note) {
    let len = |x: &Note| x.title.len() + x.body.len();
    if longest.as_ref().is_none_or(|l| l.id != n.id || len(n) >= len(l)) {
        *longest = Some(n.clone());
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

/// Makes the text of a snapshot, on the writer thread.
type Render = Box<dyn FnOnce() -> Result<String, String> + Send>;

/// Why the data is not on disk.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum SaveError {
    /// The unreadable file could not be copied aside, so it was not written over.
    Backup(String),
    Write(String),
}

#[derive(Default)]
struct SaveStatus {
    /// The number of the last snapshot dealt with.
    done: u64,
    /// The last write failed; it is being tried again.
    err: Option<SaveError>,
    /// The file on disk could not be read and has not been copied aside yet.
    bad: bool,
}

/// Saves a library in the background. Snapshots are sent in the frame of the change; the thread
/// writes the newest one after a pause, tries again while writing fails, and writes what is left
/// when this is dropped. Shared by the notes and snippets pages.
pub(crate) struct AutoSave {
    path: PathBuf,
    tx: Option<mpsc::Sender<(u64, Render)>>,
    handle: Option<std::thread::JoinHandle<()>>,
    status: Arc<Mutex<SaveStatus>>,
    sent: u64,
}

fn save_once(path: &Path, text: &Result<String, String>, bad: &mut bool) -> Result<(), SaveError> {
    let text = text.as_ref().map_err(|e| SaveError::Write(e.clone()))?;
    keep_bad_file(path, bad).map_err(SaveError::Backup)?;
    write_atomic(path, text).map_err(|e| SaveError::Write(e.to_string()))
}

fn save_loop(path: &Path, rx: &mpsc::Receiver<(u64, Render)>, status: &Mutex<SaveStatus>, wake: &dyn Fn()) {
    use mpsc::RecvTimeoutError::Timeout;
    let mut closing = false;
    while !closing {
        let Ok((mut seq, mut render)) = rx.recv() else { return };
        let first = Instant::now();
        while first.elapsed() < SAVE_MAX {
            match rx.recv_timeout(SAVE_DELAY.min(SAVE_MAX.saturating_sub(first.elapsed()))) {
                Ok(newer) => (seq, render) = newer,
                Err(e) => {
                    closing = e != Timeout;
                    break;
                }
            }
        }
        let mut text = render();
        loop {
            let mut bad = status.lock().unwrap_or_else(|e| e.into_inner()).bad;
            let r = save_once(path, &text, &mut bad);
            let failed = r.is_err();
            {
                let mut st = status.lock().unwrap_or_else(|e| e.into_inner());
                *st = SaveStatus { done: seq, err: r.err(), bad };
            }
            if !closing {
                wake();
            }
            if !failed || closing {
                break;
            }
            match rx.recv_timeout(SAVE_RETRY) {
                Ok(newer) => {
                    seq = newer.0;
                    text = newer.1();
                }
                // Closing: one last try.
                Err(e) => closing = e != Timeout,
            }
        }
    }
}

impl AutoSave {
    /// `bad`: the file at `path` could not be read and must be copied aside before the first
    /// write. `wake` is called after every write.
    pub(crate) fn start(path: PathBuf, bad: bool, wake: impl Fn() + Send + 'static) -> AutoSave {
        let (tx, rx) = mpsc::channel::<(u64, Render)>();
        let status = Arc::new(Mutex::new(SaveStatus { bad, ..Default::default() }));
        let (st, to) = (status.clone(), path.clone());
        let handle = std::thread::Builder::new().name("tb-autosave".into()).spawn(move || save_loop(&to, &rx, &st, &wake)).ok();
        AutoSave { path, tx: Some(tx), handle, status, sent: 0 }
    }

    /// Hands over a snapshot to be written.
    pub(crate) fn send(&mut self, render: impl FnOnce() -> Result<String, String> + Send + 'static) {
        self.sent += 1;
        let left = match &self.tx {
            Some(tx) => tx.send((self.sent, Box::new(render))).err().map(|e| e.0 .1),
            None => None,
        };
        // The writer thread could not start (or died): write here instead of dropping the change.
        if let Some(render) = left {
            let mut st = self.status.lock().unwrap_or_else(|e| e.into_inner());
            let mut bad = st.bad;
            let r = save_once(&self.path, &render(), &mut bad);
            *st = SaveStatus { done: self.sent, err: r.err(), bad };
        }
    }

    /// Something is not on disk yet.
    pub(crate) fn busy(&self) -> bool {
        self.status.lock().unwrap_or_else(|e| e.into_inner()).done < self.sent
    }

    pub(crate) fn error(&self) -> Option<SaveError> {
        self.status.lock().unwrap_or_else(|e| e.into_inner()).err.clone()
    }

    /// Writes what is waiting and ends the thread. Returns (everything is on disk, the unreadable
    /// file still has no copy).
    pub(crate) fn finish(&mut self) -> (bool, bool) {
        self.tx = None;
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
        let st = self.status.lock().unwrap_or_else(|e| e.into_inner());
        (st.err.is_none() && st.done >= self.sent, st.bad)
    }
}

impl Drop for AutoSave {
    fn drop(&mut self) {
        self.finish();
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

/// `when` in the middle of a sentence: "hôm qua".
fn when_inline(ms: i64, now: i64) -> String {
    when(ms, now).to_lowercase()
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
/// "dd/mm", "dd/mm/yyyy" (also with "." or "-") or "yyyy-mm-dd". Without a year, a date more than half
/// a year back is next year's: "05/01" typed in December. `Some(None)` for an empty text (no due date),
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
    // A year first has four digits: "25-12-26" is not the year 25.
    if f.split_once('-').is_some_and(|(y, _)| y.len() == 4) {
        return parse_iso(f).filter(|d| d.year() >= 1000).map(Some);
    }
    let parts: Vec<&str> = f.split(['/', '.', '-']).collect();
    let num = |i: usize| parts.get(i).and_then(|p| p.trim().parse::<u32>().ok());
    match parts.len() {
        2 => {
            let (m, d) = (num(1)?, num(0)?);
            let this = NaiveDate::from_ymd_opt(today.year(), m, d);
            match this {
                Some(x) if (today - x).num_days() <= 180 => Some(this),
                _ => NaiveDate::from_ymd_opt(today.year() + 1, m, d).map(Some),
            }
        }
        3 => {
            let mut y = num(2)? as i32;
            if y < 100 {
                y += 2000;
            } else if y < 1000 {
                return None;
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

/// Takes "@mỗi tuần", "@hằng ngày", "@every month"… out of a quick-add line: the rest, and how
/// often the task repeats.
pub fn take_repeat(line: &str) -> (String, Option<Repeat>) {
    let toks: Vec<&str> = line.split_whitespace().collect();
    for (i, _) in toks.iter().enumerate().filter(|(_, w)| w.starts_with('@')) {
        // The longest reading first: "@mỗi ngày làm việc" is not "@mỗi ngày".
        for n in (1..=(toks.len() - i).min(4)).rev() {
            if let Some(every) = Repeat::read(&fold(&toks[i..i + n].join(" ")[1..])) {
                return ([&toks[..i], &toks[i + n..]].concat().join(" "), Some(every));
            }
        }
    }
    (line.to_string(), None)
}

/// The open tasks due today and those overdue, read from the file: for a reminder without the
/// page. `None` when there is no file or it cannot be read. Writes nothing.
#[allow(dead_code)]
pub fn due_today() -> Option<(usize, usize)> {
    due_counts(&std::fs::read_to_string(data_path()).ok()?, today())
}

fn due_counts(json: &str, today: NaiveDate) -> Option<(usize, usize)> {
    /// The notes are skipped unread.
    #[derive(Deserialize, Default)]
    #[serde(default)]
    struct OnlyTasks {
        tasks: Vec<Task>,
    }
    let d: OnlyTasks = serde_json::from_str(json.trim_start_matches('\u{feff}')).ok()?;
    Some((visible(&d.tasks, Filter::Today, today).len(), visible(&d.tasks, Filter::Overdue, today).len()))
}

/// The days the due date menu offers: today, tomorrow, next Monday.
fn due_choices(today: NaiveDate) -> Vec<(&'static str, NaiveDate)> {
    let to_monday = 7 - i64::from(today.weekday().num_days_from_monday());
    [(t("Hôm nay"), 0), (t("Ngày mai"), 1), (t("Thứ Hai tuần sau"), to_monday)]
        .into_iter()
        .filter_map(|(name, n)| today.checked_add_signed(chrono::Duration::days(n)).map(|d| (name, d)))
        .collect()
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

/// True when every word of `query` is in the task's text, marks and case ignored.
pub fn task_matches(t: &Task, query: &str) -> bool {
    if query.trim().is_empty() {
        return true;
    }
    let hay = fold(&t.text);
    fold(query).split_whitespace().all(|w| hay.contains(w))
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
    /// Rows of cells, the header row first.
    Table(Vec<Vec<Vec<Span>>>),
    Rule,
}

/// A small Markdown reader for the rendered view: headings, paragraphs and quotes, nested
/// lists (bullets, numbers, checkboxes), tables, code, links, bold, italic and strikethrough.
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
    let mut table: Vec<Vec<Vec<Span>>> = vec![];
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
    for (ev, range) in Parser::new_ext(text, Options::ENABLE_TASKLISTS | Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TABLES).into_offset_iter() {
        match ev {
            Event::Start(tag) => match tag {
                // Inside a list item these come after the item's own text.
                Tag::Heading { level, .. } => {
                    emit_item(&mut out, &mut item, &mut spans);
                    heading = level as u8;
                }
                Tag::BlockQuote(_) => {
                    emit_item(&mut out, &mut item, &mut spans);
                    quote += 1;
                }
                Tag::CodeBlock(_) => {
                    emit_item(&mut out, &mut item, &mut spans);
                    code = Some(String::new());
                }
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
                Tag::Table(_) => {
                    emit_item(&mut out, &mut item, &mut spans);
                    table.clear();
                }
                Tag::TableHead | Tag::TableRow => table.push(vec![]),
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
                // Its text went into the heading after it.
                TagEnd::HtmlBlock => {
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
                TagEnd::TableCell => {
                    if let Some(row) = table.last_mut() {
                        row.push(take(&mut spans));
                    }
                }
                TagEnd::Table => out.push(Blk::Table(std::mem::take(&mut table))),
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
            Event::Rule => {
                emit_item(&mut out, &mut item, &mut spans);
                out.push(Blk::Rule);
            }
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

/// The id after (`down`) or before `cur` in `ids`, staying at the ends; the first one when `cur` is
/// not listed.
pub fn step(ids: &[u64], cur: Option<u64>, down: bool) -> Option<u64> {
    let at = match cur.and_then(|c| ids.iter().position(|x| *x == c)) {
        Some(i) if down => (i + 1).min(ids.len() - 1),
        Some(i) => i.saturating_sub(1),
        None => 0,
    };
    ids.get(at).copied()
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
            Blk::Table(rows) => Blk::Table(rows.into_iter().map(|r| r.into_iter().map(wiki_spans).collect()).collect()),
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
    /// Tab: nests the list item or indents the selected lines; elsewhere it types a tab.
    Indent,
    /// Shift+Tab: the other way.
    Outdent,
}

/// The body after `key` with the selection `sel` (char indexes), or None when the key should do
/// what it always does (Enter outside a list). Same rules as the Markdown page.
pub fn body_edit(body: &str, sel: (usize, usize), key: BodyKey) -> Option<crate::tb_markdown::Edited> {
    use crate::tb_markdown::{enter_list, indent_lines, wrap_inline};
    match key {
        BodyKey::Enter => enter_list(body, sel),
        BodyKey::Bold => Some(wrap_inline(body, sel, "**", t("chữ đậm"))),
        BodyKey::Italic => Some(wrap_inline(body, sel, "*", t("chữ nghiêng"))),
        BodyKey::Indent => indent_lines(body, sel, false),
        BodyKey::Outdent => indent_lines(body, sel, true),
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
    } else if !typing && ctx.input(|i| i.key_pressed(Key::Tab) && i.modifiers.is_none()) {
        BodyKey::Indent
    } else if !typing && ctx.input(|i| i.key_pressed(Key::Tab) && i.modifiers.shift_only()) {
        BodyKey::Outdent
    } else {
        return false;
    };
    let Some(e) = body_edit(body, sel, key) else { return false };
    match key {
        BodyKey::Enter => ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Enter)),
        BodyKey::Indent => ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Tab)),
        BodyKey::Outdent => ctx.input_mut(|i| i.consume_key(Modifiers::SHIFT, Key::Tab)),
        BodyKey::Bold | BodyKey::Italic => true,
    };
    if e.text == *body {
        return false;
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
    // Rows as tall as their text, set before any row starts: with a control-high first row the
    // text sat lower than its bullet or box, and list items stood far apart.
    ui.spacing_mut().interact_size.y = 0.0;
    let line_h = ui.fonts_mut(|f| f.row_height(&egui::FontId::proportional(14.0)));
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
                    // Every marker takes 20 px (a long number more), so the texts of a level line up.
                    match m {
                        Marker::Bullet => {
                            let (r, _) = ui.allocate_exact_size(egui::vec2(20.0, line_h), Sense::hover());
                            let c = r.center();
                            if *depth == 0 {
                                ui.painter().circle_filled(c, 2.6, p.fg2);
                            } else {
                                ui.painter().circle_stroke(c, 2.6, Stroke::new(1.2, p.fg2));
                            }
                        }
                        Marker::Num(n) => {
                            let g = ui.painter().layout_no_wrap(format!("{n}."), egui::FontId::proportional(14.0), p.fg2);
                            let (r, _) = ui.allocate_exact_size(egui::vec2(g.size().x.max(20.0), line_h), Sense::hover());
                            ui.painter().galley(r.center() - g.size() / 2.0, g, p.fg2);
                        }
                        Marker::Task(done, off) => {
                            let (r, resp) = ui.allocate_exact_size(egui::vec2(20.0, line_h), Sense::click());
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
            Blk::Table(rows) => {
                table_ui(ui, p, lk, rows, i);
                ui.add_space(8.0);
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

/// Column widths for a table `avail` wide: as wide as their content when that fits, else wide
/// columns give way first, down to `min`.
fn fit_columns(want: &[f32], avail: f32, min: f32) -> Vec<f32> {
    if want.iter().sum::<f32>() <= avail {
        return want.to_vec();
    }
    // The cap under which the columns fill the width: the narrow ones keep what they want.
    let mut sorted = want.to_vec();
    sorted.sort_by(f32::total_cmp);
    let (mut left, mut n) = (avail, sorted.len() as f32);
    let mut cap = min;
    for w in sorted {
        cap = left / n;
        if w > cap {
            break;
        }
        left -= w;
        n -= 1.0;
    }
    want.iter().map(|w| w.min(cap.max(min))).collect()
}

/// A table of the rendered note: cells wrap, and a table with too many columns scrolls sideways.
fn table_ui(ui: &mut egui::Ui, p: &Palette, lk: &mut Links, rows: &[Vec<Vec<Span>>], salt: usize) {
    const PAD: egui::Vec2 = egui::vec2(10.0, 6.0);
    let cols = rows.iter().map(Vec::len).max().unwrap_or(0);
    if cols == 0 {
        return;
    }
    let mut want = vec![48.0_f32; cols];
    for row in rows {
        for (c, cell) in row.iter().enumerate() {
            let text: String = cell.iter().map(|s| s.text.as_str()).collect();
            // Measured in the wider semibold face, with a little room for code spans.
            let w = ui.fonts_mut(|f| f.layout_no_wrap(text, egui::FontId::new(13.5, crate::theme::semibold()), p.fg).size().x);
            want[c] = want[c].max(w * 1.08 + 2.0 * PAD.x + 2.0);
        }
    }
    let widths = fit_columns(&want, ui.available_width() - 2.0, 80.0);
    let total: f32 = widths.iter().sum();
    egui::ScrollArea::horizontal().id_salt(("tb-notes-table", salt)).auto_shrink([false, true]).show(ui, |ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        let top = ui.cursor().min;
        for (r, row) in rows.iter().enumerate() {
            let at = ui.cursor().min;
            // The band goes under the text, whose height is known only once it is laid out.
            let band = ui.painter().add(egui::Shape::Noop);
            let mut h: f32 = 20.0;
            let mut x = at.x;
            for (c, w) in widths.iter().enumerate() {
                if let Some(cell) = row.get(c).filter(|c| !c.is_empty()) {
                    let area = egui::Rect::from_min_size(egui::pos2(x + PAD.x, at.y + PAD.y), egui::vec2((w - 2.0 * PAD.x).max(8.0), 100_000.0));
                    let mut ui = ui.new_child(egui::UiBuilder::new().max_rect(area).layout(egui::Layout::top_down(egui::Align::Min)));
                    spans_ui(&mut ui, p, lk, cell, 13.5, r == 0);
                    h = h.max(ui.min_rect().height());
                }
                x += w;
            }
            let (rect, _) = ui.allocate_exact_size(egui::vec2(total, h + 2.0 * PAD.y), Sense::hover());
            if r == 0 {
                ui.painter().set(band, egui::Shape::rect_filled(rect, 0.0, p.bg2));
            }
            ui.painter().hline(rect.x_range(), rect.bottom() - 0.5, Stroke::new(1.0, p.border));
        }
        let all = egui::Rect::from_min_max(top, egui::pos2(top.x + total, ui.cursor().top()));
        let mut x = all.left();
        for w in &widths[..cols - 1] {
            x += w;
            ui.painter().vline(x, all.y_range(), Stroke::new(1.0, p.border));
        }
        ui.painter().rect_stroke(all, 0.0, Stroke::new(1.0, p.border), egui::StrokeKind::Inside);
    });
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

/// The width of a `kit::btn` with an icon.
fn btn_width(ui: &egui::Ui, label: &str) -> f32 {
    if label.is_empty() {
        return 30.0;
    }
    ui.fonts_mut(|f| f.layout_no_wrap(label.to_string(), egui::FontId::proportional(13.0), Color32::WHITE).size().x) + 46.0
}

/// The width `kit::seg` takes for these labels when it has the room.
fn seg_width(ui: &egui::Ui, labels: &[&str]) -> f32 {
    let font = egui::FontId::new(12.5, crate::theme::semibold());
    labels.iter().map(|l| ui.fonts_mut(|f| f.layout_no_wrap(l.to_string(), font.clone(), Color32::WHITE).size().x) + 22.0).sum::<f32>() + 6.0
}

/// A `kit::btn`, or only its icon (the label on hover) where there is no room.
fn fit_btn(ui: &mut egui::Ui, p: &Palette, icon: &str, label: &str, wide: bool) -> egui::Response {
    if wide { kit::btn(ui, p, icon, label) } else { kit::icon_btn(ui, p, icon, label) }
}

/// The width of a `chip`.
fn chip_width(ui: &egui::Ui, text: &str) -> f32 {
    ui.fonts_mut(|f| f.layout_no_wrap(text.to_string(), egui::FontId::proportional(11.5), Color32::WHITE).size().x) + 16.0
}

/// A small rounded chip (priority, due date). Returns its response.
fn chip(ui: &mut egui::Ui, p: &Palette, text: &str, fg: Color32, tip: &str) -> egui::Response {
    chip_min(ui, p, text, fg, tip, 0.0, "")
}

/// A `chip` at least `min` wide, for chips under each other in a column, with an icon before the
/// text unless `icon` is empty.
fn chip_min(ui: &mut egui::Ui, p: &Palette, text: &str, fg: Color32, tip: &str, min: f32, icon: &str) -> egui::Response {
    let font = egui::FontId::proportional(11.5);
    let icon_w = if icon.is_empty() { 0.0 } else { 15.0 };
    let full = chip_width(ui, text) + icon_w;
    let w = full.max(min);
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(w, 22.0), Sense::click());
    let (h, _) = kit::anim(ui, &resp);
    let fill = kit::mix(fg.gamma_multiply(if p.dark { 0.18 } else { 0.11 }), fg.gamma_multiply(0.26), h);
    ui.painter().rect_filled(rect, 11.0, fill);
    ui.painter().text(rect.center() + egui::vec2(icon_w / 2.0, 0.0), egui::Align2::CENTER_CENTER, text, font, fg);
    if !icon.is_empty() {
        let c = egui::pos2(rect.center().x - full / 2.0 + 13.5, rect.center().y);
        icons::paint(ui, egui::Rect::from_center_size(c, Vec2::splat(11.0)), icon, 11.0, fg);
    }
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

/// What the editor shows about the open note. Kept until the data changes: worked out on every frame,
/// a note of a few MB could freeze the page.
struct NoteFacts {
    /// The note and `State::rev` it was made for.
    key: (u64, u64),
    words: usize,
    /// See `checklist`.
    checks: (usize, usize),
    /// See `backlinks`.
    back: Vec<u64>,
    /// The parsed body, once the reading view asks for it.
    blocks: std::sync::OnceLock<Vec<Blk>>,
}

pub struct State {
    data: Data,
    loaded: bool,
    /// Where the data lives (tests point it elsewhere).
    path: PathBuf,
    /// The file could not be read: it is copied aside before the first write.
    bad_file: bool,
    /// Why it could not be read: the page shows this (try again / start a new notebook) instead of
    /// an empty list that looks as if every note were gone.
    load_error: Option<String>,
    /// The open note at its longest since it was opened (see `Data::drop_blank`).
    longest: Option<Note>,
    /// Scroll the list to the open note (it was picked with the arrow keys).
    scroll_sel: bool,
    /// The open note was picked with the arrow keys since the search last changed.
    picked: bool,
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
    task_search: String,
    focus_task_search: bool,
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
    /// Notes whose links the last rename changed, until the toast says so.
    relinked: usize,
    /// Moves whenever the data changed (at the end of that frame).
    rev: u64,
    facts: Option<Arc<NoteFacts>>,
    /// The last write failed: it is tried again, and the data is written when the page closes.
    save_failed: bool,
    /// The last delete, for the "Hoàn tác" bar: its message, the trashed ids with each task's
    /// index before the delete, and until when (egui time) the bar shows.
    undo: Option<(String, Vec<(u64, usize)>, f64)>,
    /// The bar undoes the tick of this repeating task (as it was before) instead of a delete.
    undo_tick: Option<Task>,
    /// Changed since the last snapshot went to the writer thread.
    dirty: bool,
    saver: Option<AutoSave>,
}

impl Default for State {
    fn default() -> Self {
        State {
            data: Data::default(),
            loaded: false,
            path: data_path(),
            bad_file: false,
            load_error: None,
            longest: None,
            scroll_sel: false,
            picked: false,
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
            task_search: String::new(),
            focus_task_search: false,
            edit_task: None,
            edit_due: None,
            drag: None,
            confirm_empty: false,
            purge_one: None,
            rename_from: None,
            relinked: 0,
            rev: 0,
            facts: None,
            save_failed: false,
            undo: None,
            undo_tick: None,
            dirty: false,
            saver: None,
        }
    }
}

impl Drop for State {
    fn drop(&mut self) {
        // A task or a due date still in its field, and a note just emptied, count too.
        self.commit_edits();
        self.commit_tag();
        self.apply_rename();
        if let Some(id) = self.sel {
            self.dirty |= self.data.drop_blank(id, self.longest.take(), now_ms());
        }
        if let Some(mut s) = self.saver.take() {
            let (saved, bad) = s.finish();
            self.save_failed = !saved;
            self.bad_file = bad;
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
    fn ensure_loaded(&mut self) {
        if self.loaded {
            return;
        }
        self.loaded = true;
        self.rev += 1;
        self.bad_file = false;
        self.load_error = None;
        match load_from(&self.path) {
            Ok(Some(mut d)) => {
                // Notes left empty (the app closed right after Ctrl+N) are not kept.
                d.notes.retain(|n| !is_blank(n));
                self.data = d;
            }
            Ok(None) => self.data.fix_ids(),
            Err(e) => {
                self.bad_file = true;
                self.data.fix_ids();
                self.load_error = Some(tf(format!("Không đọc được ghi chú đã lưu: {}", e)));
            }
        }
        self.sel = self.sorted_notes().first().copied();
        // Screenshot runs can open the other views.
        if no_write() {
            match std::env::var("DEVSUITE_NATIVE_NOTES_VIEW").as_deref() {
                Ok("todo") => self.view = View::Todo,
                Ok("trash") => self.view = View::Trash,
                Ok("read") => self.rendered = true,
                Ok("purge") => {
                    self.view = View::Trash;
                    self.purge_one = self.data.trash.first().map(|t| trashed_id(&t.item));
                }
                _ => {}
            }
        }
    }

    /// Marks the data changed: a snapshot goes to the writer thread at the end of this frame.
    fn touch(&mut self, ctx: &egui::Context) {
        self.dirty = true;
        ctx.request_repaint();
    }

    /// Hands a changed library to the writer thread and tells when it cannot be written.
    fn save_tick(&mut self, ctx: &egui::Context) {
        self.rev += u64::from(self.dirty);
        if std::mem::take(&mut self.dirty) && !no_write() {
            let (path, bad, wake) = (self.path.clone(), self.bad_file, ctx.clone());
            let data = self.data.clone();
            self.saver.get_or_insert_with(|| AutoSave::start(path, bad, move || wake.request_repaint())).send(move || serde_json::to_string_pretty(&data).map_err(|e| e.to_string()));
        }
        let err = self.saver.as_ref().and_then(|s| s.error());
        // Shown once per run of failures.
        if !self.save_failed {
            match &err {
                Some(SaveError::Backup(e)) => kit::toast(ctx, kit::Kind::Error, tf(format!("Không sao lưu được tệp ghi chú bị lỗi nên chưa lưu thay đổi: {}", e))),
                Some(SaveError::Write(e)) => kit::toast(ctx, kit::Kind::Error, tf(format!("Không lưu được ghi chú: {}", e))),
                None => {}
            }
        }
        self.save_failed = err.is_some();
    }

    /// Keeps what is typed in a task's text or due date field (when it can be read) and closes the
    /// field. Switching views or rows used to throw it away.
    fn commit_edits(&mut self) {
        if let Some((id, text)) = self.edit_task.take() {
            if let Some(x) = self.data.tasks.iter_mut().find(|x| x.id == id).filter(|x| !text.trim().is_empty() && x.text != text.trim()) {
                x.text = text.trim().to_string();
                self.dirty = true;
            }
        }
        if let Some((id, text)) = self.edit_due.take() {
            if let (Some(d), Some(x)) = (parse_due(&text, today()), self.data.tasks.iter_mut().find(|x| x.id == id)) {
                let d = d.map(iso);
                if x.due != d {
                    x.set_due(d);
                    self.dirty = true;
                }
            }
        }
    }

    /// Gives the open note the tag still in the "+ thẻ" field.
    fn commit_tag(&mut self) {
        let text = std::mem::take(&mut self.tag_input);
        if let Some(i) = self.note_idx(self.sel) {
            if add_tags(&mut self.data.notes[i].tags, &text) {
                self.dirty = true;
            }
        }
    }

    /// Note ids in list order: pinned first, then by the chosen sort.
    fn sorted_notes(&self) -> Vec<u64> {
        sort_notes(&self.data.notes, self.data.sort)
    }

    /// The notes the search and the tag filter leave, in list order.
    fn listed(&self) -> Vec<u64> {
        self.sorted_notes()
            .into_iter()
            .filter(|id| self.note_idx(Some(*id)).is_some_and(|i| note_matches(&self.data.notes[i], &self.search) && self.tag_filter.as_ref().is_none_or(|f| has_tag(&self.data.notes[i], f))))
            .collect()
    }

    fn note_idx(&self, id: Option<u64>) -> Option<usize> {
        id.and_then(|id| self.data.notes.iter().position(|n| n.id == id))
    }

    /// The facts of note number `idx`.
    fn facts(&mut self, idx: usize) -> Arc<NoteFacts> {
        let n = &self.data.notes[idx];
        let key = (n.id, self.rev);
        // `rev` moves at the end of a frame: after a change in this one the facts are made again.
        if let Some(f) = self.facts.as_ref().filter(|f| f.key == key && !self.dirty) {
            return f.clone();
        }
        let f = Arc::new(NoteFacts { key, words: word_count(&n.body), checks: checklist(&n.body), back: backlinks(&self.data.notes, n.id), blocks: Default::default() });
        self.facts = Some(f.clone());
        f
    }

    /// Selects a note, dropping the one left behind if it was never written in.
    fn select(&mut self, id: Option<u64>) {
        self.commit_edits();
        if self.sel != id {
            self.commit_tag();
            // Ctrl+N with the caret still in a changed title: the new note's title takes its place.
            self.apply_rename();
            if let Some(old) = self.sel {
                self.dirty |= self.data.drop_blank(old, self.longest.take(), now_ms());
            }
        }
        self.sel = id;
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
        // The neighbour in the list as shown: one outside the search or tag filter must not open.
        let mut order = self.listed();
        if !order.contains(&id) {
            order = self.sorted_notes();
        }
        let pos = order.iter().position(|x| *x == id);
        let empty = self.note_idx(Some(id)).is_some_and(|i| is_blank(&self.data.notes[i]));
        if empty {
            if self.data.drop_blank(id, self.longest.take(), now_ms()) {
                self.set_undo(ctx, t("Đã chuyển ghi chú vào Thùng rác").to_string(), vec![(id, 0)]);
            }
        } else {
            self.data.trash_note(id, now_ms());
            self.set_undo(ctx, t("Đã chuyển ghi chú vào Thùng rác").to_string(), vec![(id, 0)]);
        }
        let order: Vec<u64> = order.into_iter().filter(|x| *x != id).collect();
        if self.sel == Some(id) {
            self.tag_input.clear();
            self.sel = pos.and_then(|p| order.get(p.min(order.len().saturating_sub(1))).copied());
            self.narrow_editor = false;
        }
        self.touch(ctx);
    }

    /// Offers to undo a delete for a few seconds (the bar replaces the plain toast).
    fn set_undo(&mut self, ctx: &egui::Context, msg: String, items: Vec<(u64, usize)>) {
        let now = ctx.input(|i| i.time);
        self.undo = Some((msg, items, now + UNDO_SECS));
        self.undo_tick = None;
    }

    /// The done box of task number `i` was clicked. A repeating one moves on, which can be undone.
    fn tick_task(&mut self, ctx: &egui::Context, i: usize, today: NaiveDate) {
        let before = self.data.tasks[i].clone();
        if let Some(next) = self.data.tasks[i].tick(today) {
            self.set_undo(ctx, tf(format!("Đã xong · lần tới: {}", due_label(next, today))), vec![]);
            self.undo_tick = Some(before);
        }
    }

    /// Puts back what the last delete moved to the trash, or the day of a task ticked last.
    fn undo_delete(&mut self, ctx: &egui::Context) {
        let Some((_, items, _)) = self.undo.take() else { return };
        if let Some(old) = self.undo_tick.take() {
            if let Some(x) = self.data.tasks.iter_mut().find(|x| x.id == old.id) {
                (x.due, x.month_day, x.repeat) = (old.due, old.month_day, old.repeat);
                self.touch(ctx);
            }
            return;
        }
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
        let typing = self.rename_from.as_ref().is_some_and(|(id, _)| self.sel == Some(*id) && self.view == View::Notes && ctx.memory(|m| m.has_focus(title_id(*id))));
        if !typing {
            self.apply_rename();
        }
        let n = std::mem::take(&mut self.relinked);
        if n > 0 {
            kit::toast(ctx, kit::Kind::Ok, tf(format!("Đã cập nhật liên kết trong {} ghi chú", n)));
            ctx.request_repaint();
        }
    }

    /// Points the links at the new title now (`finish_rename` waits for the title to lose focus).
    fn apply_rename(&mut self) {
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
        self.dirty |= n > 0;
        self.relinked += n;
    }

    pub fn ui(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let ctx = ui.ctx().clone();
        self.ensure_loaded();
        if let Some(err) = self.load_error.clone() {
            self.load_error_ui(ui, p, &err);
            return;
        }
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

    /// The notes file could not be read: try again (it may only be locked), or start over.
    fn load_error_ui(&mut self, ui: &mut egui::Ui, p: &Palette, err: &str) {
        let (mut retry, mut fresh) = (false, false);
        let help = format!("{err}\n{}", tf(format!("Tệp vẫn được giữ nguyên: {}", self.path.display())));
        kit::empty_state(ui, p, "alert", RichText::new(t("Không mở được sổ ghi chú")).size(15.0).family(crate::theme::semibold()), &help, |ui| {
            kit::centered_row(ui, |ui| {
                retry = kit::btn(ui, p, "refresh", t("Thử lại")).clicked();
                fresh = kit::btn(ui, p, "plus", t("Bắt đầu sổ mới")).on_hover_text(t("Mở một sổ trống. Tệp cũ được chép sang một bản sao trước lần lưu đầu tiên; không chép được thì không ghi đè.")).clicked();
            });
        });
        if retry {
            self.loaded = false;
            self.ensure_loaded();
            if let Some(e) = &self.load_error {
                kit::toast(ui.ctx(), kit::Kind::Error, e.clone());
            }
        } else if fresh {
            // `bad_file` stays set: the writer copies the old file aside first.
            self.load_error = None;
        }
    }

    fn shortcuts(&mut self, ui: &mut egui::Ui) {
        // Not behind a question.
        if self.confirm_empty || self.purge_one.is_some() {
            return;
        }
        use egui::{Key, KeyboardShortcut, Modifiers};
        let ctx = ui.ctx().clone();
        if ctx.input_mut(|i| i.consume_shortcut(&KeyboardShortcut::new(Modifiers::COMMAND, Key::N))) {
            self.new_note(&ctx);
        }
        if ctx.input_mut(|i| i.consume_shortcut(&KeyboardShortcut::new(Modifiers::COMMAND, Key::F))) {
            if self.view == View::Todo {
                self.focus_task_search = !self.data.tasks.is_empty();
            } else {
                self.view = View::Notes;
                self.narrow_editor = false;
                self.focus_search = true;
            }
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
            let done = self.data.tasks.iter().filter(|t| t.done).count();
            let done_label = tf(format!("Dọn {} việc đã xong", done));
            // The buttons used to run over the tabs in a split view: when they do not fit they
            // become icons, then the tabs drop their counts, then the lesser ones go into a menu.
            let (full, icons_w, least) = match self.view {
                View::Notes => (btn_width(ui, t("Ghi chú mới")) + 3.0 * 32.0, 4.0 * 24.0 + 3.0 * 8.0, 2.0 * 24.0 + 8.0),
                View::Todo if done > 0 => (btn_width(ui, &done_label), 24.0, 24.0),
                View::Trash if !self.data.trash.is_empty() => (btn_width(ui, t("Dọn sạch thùng rác")), 24.0, 24.0),
                _ => (0.0, 0.0, 0.0),
            };
            let room = ui.available_width() - 8.0;
            let mut labels = [t("Sổ ghi chú"), todo_label.as_str(), trash_label.as_str()];
            if room - seg_width(ui, &labels) < least {
                labels = [t("Sổ ghi chú"), t("Việc cần làm"), t("Thùng rác")];
            }
            let left = room - seg_width(ui, &labels);
            let (wide, menu) = (left >= full, left < icons_w);
            let mut v = self.view;
            if kit::seg(ui, p, &mut v, &[(View::Notes, labels[0]), (View::Todo, labels[1]), (View::Trash, labels[2])]) {
                self.view = v;
                self.commit_edits();
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| match self.view {
                View::Notes if menu => {
                    let ctx = ui.ctx().clone();
                    let more = kit::icon_btn(ui, p, "more", t("Thao tác khác"));
                    egui::Popup::menu(&more).show(|ui| {
                        if ui.button(t("Nhập tệp Markdown (.md) thành ghi chú…")).clicked() {
                            ui.close();
                            self.import_md(&ctx);
                        }
                        if ui.add_enabled(!self.data.notes.is_empty(), egui::Button::new(t("Xuất mọi ghi chú ra thư mục (mỗi ghi chú một tệp .md)…"))).clicked() {
                            ui.close();
                            self.export_all(&ctx);
                        }
                    });
                    if kit::icon_btn(ui, p, "plus", &format!("{} (Ctrl+N)", t("Ghi chú mới"))).clicked() {
                        self.new_note(&ctx);
                    }
                }
                View::Notes => {
                    kit::icon_btn(ui, p, "keyboard", t("Phím tắt:\nCtrl+N — ghi chú mới\nCtrl+F — tìm ghi chú (gõ #thẻ để lọc theo thẻ)\nCtrl+E — chuyển Soạn / Xem trước\nCtrl+Shift+P — ghim / bỏ ghim\nCtrl+Shift+S — xuất ghi chú ra tệp .md\nCtrl+D — nhân bản ghi chú\nCtrl+B / Ctrl+I khi soạn — in đậm / in nghiêng\nEnter trong danh sách — thêm mục (Enter ở mục trống để kết thúc)\nTab / Shift+Tab trong danh sách — thụt vào / lùi ra\n↑ / ↓ — chọn ghi chú trước / sau\nEsc trong ô tìm — xoá tìm kiếm\n\n[[tiêu đề]] trong nội dung — liên kết tới ghi chú khác (bấm ở chế độ Xem trước để mở; chưa có thì tạo mới)"));
                    let new = if wide { kit::btn(ui, p, "plus", t("Ghi chú mới")).on_hover_text("Ctrl+N") } else { kit::icon_btn(ui, p, "plus", &format!("{} (Ctrl+N)", t("Ghi chú mới"))) };
                    if new.clicked() {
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
                    if done > 0 && fit_btn(ui, p, "trash", &done_label, wide).clicked() {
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
                    if !self.data.trash.is_empty() && fit_btn(ui, p, "trash", t("Dọn sạch thùng rác"), wide).clicked() {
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
        } else if self.dirty || self.saver.as_ref().is_some_and(|s| s.busy()) {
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
            // Up / down walk the listed notes, from the search box or with no field focused.
            let focused = ui.memory(|m| m.focused());
            if (focused.is_none() || focused == Some(id)) && !egui::Popup::is_any_open(&ctx) {
                let (up, down) = ui.input_mut(|i| (i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowUp), i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowDown)));
                if up || down {
                    let next = step(&self.listed(), self.sel, down);
                    if next.is_some() {
                        self.select(next);
                        self.scroll_sel = true;
                        self.picked = true;
                    }
                }
            }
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
            if r.changed() {
                self.picked = false;
            }
            // egui takes the focus away on Escape before the field is drawn.
            if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                self.search.clear();
                self.picked = false;
            }
            // Enter opens the note picked, else the first match.
            if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                let ids = self.listed();
                let first = self.sel.filter(|s| self.picked && ids.contains(s)).or(ids.first().copied());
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
        let order = self.listed();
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
                if sel && std::mem::take(&mut self.scroll_sel) {
                    resp.scroll_to_me(None);
                }
                // Rows out of view only take their room.
                if !ui.is_rect_visible(rect) {
                    continue;
                }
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

    /// The open note's buttons, right to left.
    fn note_actions(&mut self, ui: &mut egui::Ui, p: &Palette, idx: usize, delete: &mut bool) {
        let ctx = ui.ctx().clone();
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
            // Not an edit: the note keeps its place by time, as with the shortcut and the menu.
            self.data.notes[idx].pinned ^= true;
            self.touch(&ctx);
        }
        let mut r = self.rendered;
        if kit::seg(ui, p, &mut r, &[(false, t("Soạn")), (true, t("Xem trước"))]) {
            self.rendered = r;
        }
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
            // The body is drawn later in this pass: it would type the same Enter as a new line.
            ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Enter));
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
        if self.longest.as_ref().map(|l| l.id) != self.sel {
            keep_longest(&mut self.longest, &self.data.notes[idx]);
        }
        let facts = self.facts(idx);
        let back = &facts.back;
        // Header: back (narrow), title, view switch, pin, copy, delete.
        egui::Frame::new().inner_margin(egui::Margin { left: 12, right: 10, top: 8, bottom: 4 }).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().interact_size.y = 30.0;
            let n = &self.data.notes[idx];
            let now = now_ms();
            // In a small pane the buttons left the title a few letters: they go to the line below.
            let compact = ui.available_width() < 520.0;
            let mut info = tf(format!("Sửa lúc {} · tạo lúc {} · {} từ", when_inline(n.updated, now), when_inline(n.created, now), facts.words));
            let (done, total) = facts.checks;
            if total > 0 {
                info = format!("{info} · {}", tf(format!("{}/{} mục đã xong", done, total)));
            }
            // Beside the buttons there is room for the time and the length; the rest shows on hover.
            let short = format!("{} · {}", when(n.updated, now), tf(format!("{} từ", facts.words)));
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                if narrow && kit::icon_btn(ui, p, "chevron-left", t("Danh sách ghi chú")).clicked() {
                    self.narrow_editor = false;
                }
                if compact {
                    changed |= self.title_ui(ui, p, idx);
                } else {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        self.note_actions(ui, p, idx, &mut delete);
                        ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| changed |= self.title_ui(ui, p, idx));
                    });
                }
            });
            if compact {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        self.note_actions(ui, p, idx, &mut delete);
                        ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| ui.add(egui::Label::new(RichText::new(short).size(11.0).color(p.fg3)).truncate()).on_hover_text(info));
                    });
                });
            } else {
                ui.label(RichText::new(info).size(11.0).color(p.fg3));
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
                let r = ui.add(egui::TextEdit::singleline(&mut self.tag_input).id(egui::Id::NULL.with("tb-notes-tag")).hint_text(t("+ thẻ")).desired_width(if compact { 76.0 } else { 110.0 }).min_size(egui::vec2(0.0, 24.0)).align(egui::Align2::LEFT_CENTER));
                let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                    self.tag_input.clear();
                }
                // Clicking elsewhere keeps the tag as well.
                if r.lost_focus() || self.tag_input.contains([',', ' ']) {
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
            let blocks = facts.blocks.get_or_init(|| parse_md(&self.data.notes[idx].body));
            let titles: Vec<String> = self.data.notes.iter().map(|n| fold(&display_title(n))).collect();
            let exists = |t: &str| titles.contains(&fold(t.trim()));
            let mut lk = Links { exists: &exists, open: None };
            let mut toggle = None;
            egui::ScrollArea::vertical().id_salt(("tb-notes-view", self.sel)).auto_shrink([false; 2]).show(ui, |ui| {
                // The same left edge as the title and the editor.
                egui::Frame::new().inner_margin(egui::Margin::symmetric(12, 12)).show(ui, |ui| {
                    // Lines of a readable length on a wide screen.
                    ui.set_width(ui.available_width().min(900.0));
                    if blocks.is_empty() {
                        ui.label(RichText::new(t("Ghi chú trống. Chuyển sang Soạn để viết.")).color(p.fg3).italics());
                    }
                    toggle = md_ui(ui, p, blocks, &mut lk);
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
            keep_longest(&mut self.longest, &self.data.notes[idx]);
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
        let today = today();
        let (line, every) = take_repeat(&self.new_task);
        let (text, due, prio) = quick_task(&line, today);
        if text.trim().is_empty() {
            return;
        }
        let id = self.data.new_id();
        let mut x = Task { id, text, due: due.map(iso), prio, created: now_ms(), ..Default::default() };
        x.set_repeat(every, today);
        // A new task is never hidden by the filter or the search.
        if !task_visible(&x, self.filter, today) {
            self.filter = Filter::All;
        }
        if !task_matches(&x, &self.task_search) {
            self.task_search.clear();
        }
        self.data.tasks.insert(0, x);
        self.new_task.clear();
        self.focus_new_task = true;
        self.touch(ctx);
    }

    /// The search field of the task list.
    fn task_search_ui(&mut self, ui: &mut egui::Ui, width: f32) {
        let r = ui.add(
            egui::TextEdit::singleline(&mut self.task_search)
                .id(egui::Id::NULL.with("tb-notes-tasksearch"))
                .hint_text(t("Tìm việc… (Ctrl+F)"))
                .desired_width(width)
                .min_size(egui::vec2(0.0, 30.0))
                .align(egui::Align2::LEFT_CENTER),
        );
        if std::mem::take(&mut self.focus_task_search) {
            r.request_focus();
        }
        // egui takes the focus away on Escape before the field is drawn.
        if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Escape)) {
            self.task_search.clear();
        }
    }

    fn todo_ui(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let ctx = ui.ctx().clone();
        let today = today();
        egui::Frame::new().inner_margin(egui::Margin { left: 12, right: 12, top: 10, bottom: 6 }).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().interact_size.y = 30.0;
            ui.horizontal(|ui| {
                // The button's own width, so it is never clipped; in a small pane only its icon.
                let add_label = if ui.available_width() < 420.0 { "" } else { t("Thêm việc") };
                let bw = btn_width(ui, add_label);
                let r = ui.add(
                    egui::TextEdit::singleline(&mut self.new_task).align(egui::Align2::LEFT_CENTER)
                        .id(egui::Id::NULL.with("tb-notes-newtask"))
                        .hint_text(t("Thêm việc… (Enter) — @mai, @25/12, @mỗi tuần; ! ưu tiên cao"))
                        .desired_width((ui.available_width() - bw - ui.spacing().item_spacing.x - 1.0).max(80.0))
                        .min_size(egui::vec2(0.0, 30.0))
                        .align(egui::Align2::LEFT_CENTER),
                );
                if self.focus_new_task {
                    self.focus_new_task = false;
                    r.request_focus();
                }
                let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                if kit::btn(ui, p, "plus", add_label).on_hover_text(t("Thêm việc")).clicked() || enter {
                    self.add_task(&ctx);
                }
            });
            ui.add_space(6.0);
            let count = |f: Filter| self.data.tasks.iter().filter(|x| task_visible(x, f, today) && task_matches(x, &self.task_search)).count();
            let labels = [
                (Filter::All, tf(format!("Tất cả ({})", count(Filter::All)))),
                (Filter::Today, tf(format!("Hôm nay ({})", count(Filter::Today)))),
                (Filter::Overdue, tf(format!("Quá hạn ({})", count(Filter::Overdue)))),
                (Filter::Done, tf(format!("Đã xong ({})", count(Filter::Done)))),
            ];
            let items: Vec<(Filter, &str)> = labels.iter().map(|(f, s)| (*f, s.as_str())).collect();
            let names: Vec<&str> = labels.iter().map(|(_, s)| s.as_str()).collect();
            // The search goes beside the filters, or under them in a small pane.
            let beside = (ui.available_width() - seg_width(ui, &names) - 16.0).min(280.0);
            let searchable = !self.data.tasks.is_empty();
            let mut f = self.filter;
            let picked = if searchable && beside >= 160.0 {
                ui.horizontal(|ui| {
                    let picked = kit::seg(ui, p, &mut f, &items);
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| self.task_search_ui(ui, beside));
                    picked
                })
                .inner
            } else {
                let picked = ui.horizontal_wrapped(|ui| kit::seg(ui, p, &mut f, &items)).inner;
                if searchable {
                    self.task_search_ui(ui, ui.available_width());
                }
                picked
            };
            if picked {
                self.filter = f;
                self.commit_edits();
            }
        });

        let mut vis = visible(&self.data.tasks, self.filter, today);
        vis.retain(|i| task_matches(&self.data.tasks[*i], &self.task_search));
        if vis.is_empty() && !self.data.tasks.is_empty() && !self.task_search.trim().is_empty() {
            let mut clear = false;
            kit::empty_state(ui, p, "search", t("Không tìm thấy"), t("Không có việc nào khớp."), |ui| {
                clear = kit::btn(ui, p, "close", t("Bỏ lọc")).clicked();
            });
            if clear {
                self.task_search.clear();
                self.filter = Filter::All;
            }
            return;
        }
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
        let repeats = vis.iter().any(|i| self.data.tasks[*i].repeat.is_some());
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
                        self.commit_edits();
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
                        self.tick_task(&ctx, ti, today);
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
                        // With room, the chips of every row form two columns.
                        let (prio_w, due_w) = if row_w >= 420.0 { (62.0, if repeats { 98.0 } else { 84.0 }) } else { (0.0, 0.0) };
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
                                        self.data.tasks[ti].set_due(d.map(iso));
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
                            // The usual days are one click away; any other is typed.
                            let tip = task.repeat.map_or(t("Đặt hạn").to_string(), |e| format!("{} · {}", t("Đặt hạn"), e.label()));
                            let r = chip_min(ui, p, &label, color, &tip, due_w, if task.repeat.is_some() { "refresh" } else { "" });
                            let (mut set, mut typed, mut every) = (None, false, task.repeat);
                            egui::Popup::menu(&r).show(|ui| {
                                ui.set_min_width(170.0);
                                for (name, d) in due_choices(today) {
                                    let b = egui::Button::selectable(task.due_date() == Some(d), name).shortcut_text(d.format("%d/%m").to_string());
                                    if ui.add(b).clicked() {
                                        set = Some(Some(iso(d)));
                                        ui.close();
                                    }
                                }
                                ui.separator();
                                if ui.button(t("Ngày khác…")).on_hover_text(t("Đặt hạn: dd/mm, dd/mm/yyyy, hôm nay, mai, +3 (để trống để bỏ hạn)")).clicked() {
                                    typed = true;
                                    ui.close();
                                }
                                if task.due.is_some() && ui.button(t("Bỏ hạn")).clicked() {
                                    set = Some(None);
                                    ui.close();
                                }
                                ui.separator();
                                ui.menu_button(t("Lặp lại"), |ui| {
                                    for e in std::iter::once(None).chain(Repeat::ALL.map(Some)) {
                                        if ui.selectable_label(task.repeat == e, e.map_or(t("Không lặp"), Repeat::label)).clicked() {
                                            every = e;
                                            ui.close();
                                        }
                                    }
                                });
                            });
                            if let Some(due) = set {
                                changed |= task.due != due;
                                self.data.tasks[ti].set_due(due);
                            } else if every != task.repeat {
                                self.data.tasks[ti].set_repeat(every, today);
                                changed = true;
                            }
                            if typed {
                                let cur = task.due_date().map(|d| d.format("%d/%m/%Y").to_string()).unwrap_or_default();
                                self.commit_edits();
                                self.edit_due = Some((id, cur));
                            }
                        }
                        let pc = match task.prio {
                            Prio::High => kit::bad_text(p),
                            Prio::Normal => p.accent,
                            Prio::Low => p.fg3,
                        };
                        if chip_min(ui, p, task.prio.label(), if task.done { p.fg3 } else { pc }, t("Mức ưu tiên (nhấn để đổi)"), prio_w, "").clicked() {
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
                                    self.commit_edits();
                                    self.edit_task = Some((id, task.text.clone()));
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
            self.commit_edits();
            self.data.trash_task(id, now_ms());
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
                            ui.label(RichText::new(tf(format!("{} · xoá lúc {}", kind, when_inline(it.at, now)))).size(11.0).color(p.fg3));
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
        data.tasks.push(Task { id: b, text: "Việc".into(), due: Some("2026-12-24".into()), prio: Prio::High, done: false, created: 3, ..Default::default() });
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
    fn due_dates_without_a_year_or_with_dashes() {
        let today = d(2026, 12, 25);
        assert_eq!(parse_due("05/01", today), Some(Some(d(2027, 1, 5))));
        assert_eq!(parse_due("20/12", today), Some(Some(d(2026, 12, 20))), "a few days ago stays this year");
        assert_eq!(parse_due("29/02", d(2027, 12, 25)), Some(Some(d(2028, 2, 29))));
        assert_eq!(quick_task("Gọi khách @05/01", today), ("Gọi khách".into(), Some(d(2027, 1, 5)), Prio::Normal));
        for s in ["25-12-26", "25-12-2026", "2026-12-25", "25-12", "25.12.26"] {
            assert_eq!(parse_due(s, today), Some(Some(today)), "{s}");
        }
        assert_eq!(parse_due("0025-12-26", today), None);
        assert_eq!(parse_due("25/12/202", today), None);
    }

    #[test]
    fn deleting_opens_the_next_note_of_the_filtered_list() {
        let ctx = egui::Context::default();
        let mk = |id: u64, tag: &str| Note { id, tags: vec![tag.into()], updated: 10 - id as i64, ..note(&format!("n{id}"), "x") };
        // Not loaded, so nothing is written.
        let mut s = State::default();
        s.data.notes = vec![mk(1, "old"), mk(2, "keep"), mk(3, "old")];
        s.tag_filter = Some("old".into());
        s.sel = Some(1);
        assert_eq!(s.listed(), [1, 3]);
        s.delete_note(&ctx, 1);
        assert_eq!(s.sel, Some(3));
        s.delete_note(&ctx, 3);
        assert_eq!(s.sel, None);
        assert_eq!(s.data.notes.iter().map(|n| n.id).collect::<Vec<_>>(), [2]);
    }

    #[test]
    fn leaving_a_renamed_note_updates_the_links() {
        let mut s = State::default();
        s.data.notes = vec![Note { id: 1, ..note("Plan 2027", "") }, Note { id: 2, ..note("X", "see [[Plan]]") }];
        s.sel = Some(1);
        s.rename_from = Some((1, "Plan".into()));
        s.select(Some(1));
        assert_eq!(s.data.notes[1].body, "see [[Plan]]", "still in the same note");
        // As Ctrl+N and Ctrl+D do, the caret still in the title.
        s.select(Some(2));
        assert_eq!(s.data.notes[1].body, "see [[Plan 2027]]");
        assert!(s.dirty && s.relinked == 1 && s.rename_from.is_none());
    }

    #[test]
    fn closing_with_the_caret_in_the_title_updates_the_links() {
        let dir = std::env::temp_dir().join(format!("tb-notes-rename-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("notes.json");
        let mut s = State::default();
        s.path = path.clone();
        s.loaded = true;
        s.data.notes = vec![Note { id: 1, ..note("Plan 2027", "") }, Note { id: 2, ..note("X", "see [[Plan]]") }];
        s.sel = Some(1);
        s.rename_from = Some((1, "Plan".into()));
        drop(s);
        assert_eq!(load_from(&path).unwrap().unwrap().notes[1].body, "see [[Plan 2027]]");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn note_facts_are_kept_until_the_data_changes() {
        let mut s = State::default();
        s.data.notes = vec![Note { id: 1, ..note("a", "- [ ] một hai") }, Note { id: 2, ..note("b", "[[a]]") }];
        let f = s.facts(0);
        assert_eq!((f.words, f.checks, f.back.as_slice()), (2, (0, 1), [2].as_slice()));
        assert!(Arc::ptr_eq(&f, &s.facts(0)));
        // Seen at once in the frame of the change, and after it (`save_tick` moves `rev`).
        s.data.notes[0].body = "- [x] một".into();
        s.dirty = true;
        assert_eq!((s.facts(0).words, s.facts(0).checks), (2, (1, 1)), "the x counts as a word");
        s.data.notes[0].body = "một".into();
        s.rev += 1;
        s.dirty = false;
        assert_eq!((s.facts(0).words, s.facts(0).checks), (1, (0, 0)));
        assert_eq!(s.facts(1).key.0, 2);
    }

    #[test]
    fn the_due_menu_offers_the_next_monday() {
        // 12/12/2026 is a Saturday, 14/12/2026 a Monday.
        let days = |t| due_choices(t).into_iter().map(|x| x.1).collect::<Vec<_>>();
        assert_eq!(days(d(2026, 12, 12)), [d(2026, 12, 12), d(2026, 12, 13), d(2026, 12, 14)]);
        assert_eq!(days(d(2026, 12, 14)), [d(2026, 12, 14), d(2026, 12, 15), d(2026, 12, 21)]);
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
    fn blocks_inside_a_list_item_come_after_its_text() {
        let b = parse_md("1. chạy lệnh\n\n   ```\n   ls\n   ```\n2. xong\n");
        assert!(matches!(&b[0], Blk::Item(0, Marker::Num(1), s) if s[0].text == "chạy lệnh"), "{b:?}");
        assert!(matches!(&b[1], Blk::Code(c) if c == "ls"), "{b:?}");
        assert!(matches!(&b[2], Blk::Item(0, Marker::Num(2), _)), "{b:?}");
        let b = parse_md("<hr>\n\n# Tiêu đề\n");
        assert!(matches!(&b[0], Blk::Para(s, false) if s[0].text == "<hr>"), "{b:?}");
        assert!(matches!(&b[1], Blk::Heading(1, s) if s.len() == 1 && s[0].text == "Tiêu đề"), "{b:?}");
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
    fn repeating_tasks_move_to_a_day_ahead() {
        let next = |due: NaiveDate, every, today| next_due(due, every, due.day(), today).unwrap();
        // 12/12/2026 is a Saturday.
        let sat = d(2026, 12, 12);
        assert_eq!(next(sat, Repeat::Day, sat), d(2026, 12, 13));
        assert_eq!(next(d(2026, 12, 1), Repeat::Day, sat), d(2026, 12, 13), "a late tick");
        assert_eq!(next(d(2026, 12, 20), Repeat::Day, sat), d(2026, 12, 21), "an early tick");
        assert_eq!(next(d(2026, 12, 11), Repeat::Workday, d(2026, 12, 11)), d(2026, 12, 14));
        assert_eq!(next(d(2026, 12, 9), Repeat::Workday, d(2026, 12, 9)), d(2026, 12, 10));
        // Weekly keeps its weekday: Tuesday 01/12, ticked on the 12th or on the 15th itself.
        assert_eq!(next(d(2026, 12, 1), Repeat::Week, sat), d(2026, 12, 15));
        assert_eq!(next(d(2026, 12, 1), Repeat::Week, d(2026, 12, 15)), d(2026, 12, 22));
        assert_eq!(next(d(2026, 12, 5), Repeat::Month, sat), d(2027, 1, 5));
        assert_eq!(next(d(2026, 9, 20), Repeat::Month, sat), d(2026, 12, 20));
        assert_eq!(next(d(2027, 1, 31), Repeat::Month, sat), d(2027, 2, 28));
        assert_eq!(next(d(2028, 1, 31), Repeat::Month, sat), d(2028, 2, 29));
        assert!(next_due(NaiveDate::MAX, Repeat::Day, 31, sat).is_none());
    }

    #[test]
    fn ticking_a_monthly_task_keeps_its_day_and_can_be_undone() {
        let today = d(2027, 1, 31);
        let mut x = Task { repeat: Some(Repeat::Month), ..task(1, Some("2027-01-31"), false) };
        for want in ["2027-02-28", "2027-03-31", "2027-04-30", "2027-05-31"] {
            assert!(x.tick(today).is_some());
            assert_eq!((x.due.as_deref(), x.done), (Some(want), false));
        }
        // A day set by hand counts from then on.
        x.tick(today);
        x.set_due(Some("2027-06-15".into()));
        x.tick(today);
        assert_eq!(x.due.as_deref(), Some("2027-07-15"));
        // No due date, no repeat: an ordinary tick.
        x.set_due(None);
        assert_eq!((x.repeat, x.tick(today), x.done), (None, None, true));
        // Made repeating again: open, from today (a Sunday, so a working-day one on Monday).
        x.set_repeat(Some(Repeat::Workday), today);
        assert_eq!((x.due.as_deref(), x.done), (Some("2027-02-01"), false));

        let ctx = egui::Context::default();
        let mut s = State::default();
        s.data.tasks = vec![Task { repeat: Some(Repeat::Month), ..task(1, Some("2027-01-31"), false) }, task(2, None, false)];
        let before = s.data.tasks.clone();
        s.tick_task(&ctx, 0, today);
        assert_eq!(s.data.tasks[0].due.as_deref(), Some("2027-02-28"));
        s.undo_delete(&ctx);
        assert_eq!(s.data.tasks, before);
        assert!(s.undo.is_none() && s.undo_tick.is_none());
        s.tick_task(&ctx, 1, today);
        assert!(s.data.tasks[1].done && s.undo.is_none(), "a plain tick needs no undo bar");
        // Not loaded, so closing this state writes nothing.
        assert!(!s.loaded);
    }

    #[test]
    fn quick_add_reads_how_a_task_repeats() {
        let r = |s: &str| take_repeat(s);
        assert_eq!(r("Nộp báo cáo @mỗi tuần !"), ("Nộp báo cáo !".into(), Some(Repeat::Week)));
        assert_eq!(r("@hằng ngày họp"), ("họp".into(), Some(Repeat::Day)));
        assert_eq!(r("Chấm công @mỗi ngày làm việc @mai"), ("Chấm công @mai".into(), Some(Repeat::Workday)));
        assert_eq!(r("Rent @every month @31/12"), ("Rent @31/12".into(), Some(Repeat::Month)));
        assert_eq!(r("Hỏi @team mỗi tuần"), ("Hỏi @team mỗi tuần".into(), None));
        assert_eq!(r("@"), ("@".into(), None));
    }

    #[test]
    fn repeats_are_saved_and_older_files_still_load() {
        let old: Task = serde_json::from_str(r#"{"id":1,"text":"a","due":"2026-12-24","prio":"high","done":false,"created":3}"#).unwrap();
        assert_eq!((old.repeat, old.month_day), (None, 0));
        let text = serde_json::to_string(&old).unwrap();
        assert!(!text.contains("repeat") && !text.contains("month_day"));
        let x = Task { repeat: Some(Repeat::Month), month_day: 31, ..old };
        assert_eq!(serde_json::from_str::<Task>(&serde_json::to_string(&x).unwrap()).unwrap(), x);
    }

    #[test]
    fn task_search_ignores_marks_and_needs_every_word() {
        let x = Task { text: "Gửi báo giá cho khách".into(), ..Default::default() };
        assert!(task_matches(&x, "") && task_matches(&x, "  ") && task_matches(&x, "BAO khach"));
        assert!(!task_matches(&x, "bao cao"));
    }

    #[test]
    fn a_new_task_is_never_hidden() {
        let ctx = egui::Context::default();
        let mut s = State::default();
        s.filter = Filter::Overdue;
        s.task_search = "xyz".into();
        s.new_task = "Mua sữa @mỗi ngày".into();
        s.add_task(&ctx);
        assert_eq!((s.filter, s.task_search.as_str()), (Filter::All, ""));
        let x = &s.data.tasks[0];
        assert_eq!((x.text.as_str(), x.repeat, x.due_date().is_some()), ("Mua sữa", Some(Repeat::Day), true));
        assert!(!s.loaded);
    }

    #[test]
    fn due_tasks_are_counted_from_the_file_text() {
        let today = d(2026, 12, 12);
        let tasks = vec![task(1, Some("2026-12-12"), false), task(2, Some("2026-12-01"), false), task(3, Some("2026-12-02"), false), task(4, Some("2026-12-12"), true), task(5, None, false)];
        let json = serde_json::to_string(&Data { tasks, notes: vec![note("a", "b")], ..Default::default() }).unwrap();
        assert_eq!(due_counts(&json, today), Some((1, 2)));
        assert_eq!(due_counts("{}", today), Some((0, 0)));
        assert_eq!(due_counts("{", today), None);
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
        let e = body_edit("- a\n- b", (7, 7), BodyKey::Indent).unwrap();
        assert_eq!((e.text.as_str(), e.sel), ("- a\n  - b", (9, 9)));
        let e = body_edit(&e.text, e.sel, BodyKey::Outdent).unwrap();
        assert_eq!((e.text.as_str(), e.sel), ("- a\n- b", (7, 7)));
        assert!(body_edit("chữ", (1, 1), BodyKey::Indent).is_none(), "outside a list Tab types a tab");
    }

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("tb-notes-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn autosave_writes_the_newest_snapshot_without_the_page() {
        let dir = temp("auto");
        let path = dir.join("n.json");
        std::fs::write(&path, "{broken").unwrap();
        let (tx, rx) = mpsc::channel();
        let mut s = AutoSave::start(path.clone(), true, move || {
            let _ = tx.send(());
        });
        s.send(|| Ok("one".into()));
        s.send(|| Ok("two".into()));
        assert!(s.busy());
        rx.recv_timeout(Duration::from_secs(20)).unwrap();
        assert!(!s.busy());
        assert_eq!(s.error(), None);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "two");
        // Dropped before the pause is over: written all the same.
        s.send(|| Ok("three".into()));
        drop(s);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "three");
        // The unreadable file was copied aside once, not before every write.
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn autosave_reports_a_failed_write() {
        let dir = temp("autofail");
        // A directory where the file should be: it cannot be replaced.
        let path = dir.join("n.json");
        std::fs::create_dir_all(path.join("x")).unwrap();
        let mut s = AutoSave::start(path.clone(), false, || {});
        s.send(|| Ok("text".into()));
        let (saved, _) = s.finish();
        assert!(!saved);
        assert!(matches!(s.error(), Some(SaveError::Write(_))));
        assert!(path.is_dir());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_emptied_note_goes_to_the_trash_with_its_text() {
        let mut d = Data { notes: vec![note("Việc", "dài hơn")], ..Default::default() };
        let mut longest = None;
        keep_longest(&mut longest, &d.notes[0]);
        d.notes[0].title.clear();
        d.notes[0].body = " ".into();
        keep_longest(&mut longest, &d.notes[0]);
        assert_eq!(longest.as_ref().unwrap().body, "dài hơn");
        assert!(d.drop_blank(1, longest.clone(), 5));
        assert!(d.notes.is_empty());
        assert!(matches!(&d.trash[0].item, Trashed::Note(n) if n.title == "Việc" && n.body == "dài hơn"));
        // Never written in: nothing to keep. A note with text is left alone.
        d.notes = vec![note("", ""), Note { id: 2, ..note("a", "") }];
        assert!(!d.drop_blank(1, None, 6));
        assert!(!d.drop_blank(2, longest, 6));
        assert_eq!((d.notes.len(), d.trash.len()), (1, 1));
    }

    #[test]
    fn repeated_ids_are_made_unique() {
        let mut d = Data { notes: vec![note("a", ""), note("b", ""), Note { id: u64::MAX, ..note("c", "") }], tasks: vec![task(4, None, false), task(0, None, false)], ..Default::default() };
        d.fix_ids();
        assert_eq!(d.notes.iter().map(|n| n.id).collect::<Vec<_>>(), [1, 5, 6]);
        assert_eq!(d.tasks.iter().map(|t| t.id).collect::<Vec<_>>(), [4, 7]);
        assert_eq!(d.next_id, 8);
    }

    #[test]
    fn typed_task_text_and_dates_survive_leaving_the_row() {
        let mut s = State::default();
        s.data.tasks = vec![task(1, None, false), task(2, Some("2026-01-02"), false)];
        s.edit_task = Some((1, " mới ".into()));
        s.edit_due = Some((2, "không phải ngày".into()));
        s.commit_edits();
        assert_eq!(s.data.tasks[0].text, "mới");
        assert_eq!(s.data.tasks[1].due.as_deref(), Some("2026-01-02"), "an unreadable date changes nothing");
        assert!(s.dirty && s.edit_task.is_none() && s.edit_due.is_none());
        // Not loaded, so closing this state writes nothing.
        assert!(!s.loaded);
    }

    #[test]
    fn arrows_walk_the_listed_notes() {
        assert_eq!(step(&[5, 3, 9], Some(3), true), Some(9));
        assert_eq!(step(&[5, 3, 9], Some(9), true), Some(9));
        assert_eq!(step(&[5, 3, 9], Some(5), false), Some(5));
        assert_eq!(step(&[5, 3, 9], Some(7), true), Some(5));
        assert_eq!(step(&[], Some(7), true), None);
    }

    #[test]
    fn tables_are_read_and_columns_fit() {
        let b = parse_md("| A | B |\n|---|---|\n| [[x]] | **đậm** |\n| một |\n");
        let [Blk::Table(rows)] = &b[..] else { panic!("{b:?}") };
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0][1][0].text, "B");
        assert_eq!(rows[1][0][0].link.as_deref(), Some("note:x"));
        assert!(rows[1][1][0].strong);
        assert_eq!(fit_columns(&[50.0, 60.0], 200.0, 40.0), [50.0, 60.0]);
        assert_eq!(fit_columns(&[50.0, 400.0, 100.0], 300.0, 40.0), [50.0, 150.0, 100.0]);
        assert_eq!(fit_columns(&[100.0, 100.0], 60.0, 40.0), [40.0, 40.0]);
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
