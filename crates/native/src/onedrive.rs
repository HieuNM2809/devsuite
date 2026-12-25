//! OneDrive, native: lists the OneDrive folders with their Files On-Demand state, keeps files on
//! this device or frees up space, opens and reveals files. Uses devsuite_server::onedrive directly.

use crate::theme::Palette;
use crate::Action;
use devsuite_server::onedrive::{self as od, Entry};
use eframe::egui::{self, Color32, RichText, Sense};
use egui_extras::{Column, TableBuilder};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender};
use std::sync::{Arc, Mutex};

/// A screenshot run: nothing is renamed, moved, deleted, pasted, pinned or created from it.
fn shot_run() -> bool {
    std::env::var_os("DEVSUITE_NATIVE_SHOT").is_some()
}

// What the page asks the disk goes through these, so a demo run never reaches it.

fn list_dir(dir: &Path) -> std::io::Result<Vec<Entry>> {
    if demo::on() { demo::list(dir) } else { od::list_dir(dir) }
}

/// Whether the item at `path` is a folder; None when nothing is there (links are not followed).
fn item_kind(path: &Path) -> Option<bool> {
    if demo::on() {
        return demo::find(path).map(|e| e.dir);
    }
    path.symlink_metadata().ok().map(|m| m.is_dir())
}

fn dir_exists(path: &Path) -> bool {
    if demo::on() { item_kind(path) == Some(true) } else { path.is_dir() }
}

fn has_git(dir: &Path) -> bool {
    !demo::on() && dir.join(".git").exists()
}

fn shell_open(path: &Path, reveal: bool) -> std::io::Result<()> {
    if demo::on() {
        return Err(std::io::Error::other("demo"));
    }
    od::open_in_shell(path, reveal)
}

/// `DEVSUITE_NATIVE_ONEDRIVE_DEMO=<state>`, honoured only together with DEVSUITE_NATIVE_SHOT,
/// shows made-up OneDrive folders. While it is on nothing is read from this PC: no folder, file,
/// drive or saved setting. The state names what the tab opens on (see `OneDrive::open_demo`).
mod demo {
    use super::*;
    use std::sync::OnceLock;

    pub fn state() -> Option<&'static str> {
        static STATE: OnceLock<Option<String>> = OnceLock::new();
        STATE
            .get_or_init(|| {
                std::env::var_os("DEVSUITE_NATIVE_SHOT")?;
                std::env::var("DEVSUITE_NATIVE_ONEDRIVE_DEMO").ok()
            })
            .as_deref()
    }

    pub fn on() -> bool {
        state().is_some()
    }

    pub const ROOT: &str = r"C:\Demo\OneDrive - Contoso Vietnam Trading";
    const ROOT2: &str = r"C:\Demo\OneDrive";
    /// 1 June 2025, 08:00 UTC: the items' dates count back from it.
    const DAY0: u64 = 1_748_764_800;

    /// (path under ROOT, folder, bytes, days before DAY0, state)
    const ITEMS: &[(&str, bool, u64, u64, &str)] = &[
        ("Archive 2023", true, 0, 520, "cloud"),
        ("Báo cáo", true, 0, 3, "local"),
        ("Empty folder", true, 0, 9, "local"),
        ("Photos", true, 0, 40, "local"),
        ("Projects", true, 0, 1, "pinned"),
        ("Báo cáo tổng hợp.docx", false, 482_113, 2, "local"),
        ("Budget 2025.xlsx", false, 91_402, 12, "cloud"),
        ("Demo recording.mp4", false, 734_003_200, 31, "cloud"),
        ("notes.md", false, 2_318, 0, "pinned"),
        ("Presentation with a very long file name that does not fit in a narrow column (final version 3).pptx", false, 18_874_368, 6, "local"),
        ("sunset.png", false, 3_460_301, 40, "local"),
        ("backup.zip", false, 209_715_200, 77, "local"),
        ("flow.mmd", false, 1_204, 5, "local"),
        (r"Báo cáo\Báo cáo tháng 5.docx", false, 301_220, 3, "local"),
        (r"Báo cáo\Báo cáo tháng 4.docx", false, 298_004, 33, "cloud"),
        (r"Báo cáo\Số liệu", true, 0, 33, "local"),
        (r"Báo cáo\Số liệu\bao cao quy 1.csv", false, 45_870, 60, "local"),
        (r"Photos\beach.jpg", false, 5_242_880, 41, "local"),
        (r"Photos\beach copy.jpg", false, 5_242_880, 41, "local"),
        (r"Photos\team.jpg", false, 4_194_304, 44, "cloud"),
        (r"Projects\backup.zip", false, 209_715_200, 77, "pinned"),
        (r"Projects\main.rs", false, 6_120, 1, "pinned"),
        (r"Projects\notes.md", false, 1_020, 8, "pinned"),
    ];

    pub fn roots() -> Vec<(String, PathBuf)> {
        [ROOT, ROOT2].iter().map(|r| (name_of(Path::new(r)), PathBuf::from(r))).collect()
    }

    pub fn at(rel: &str) -> PathBuf {
        Path::new(ROOT).join(rel)
    }

    fn all() -> Vec<Entry> {
        let mut v: Vec<Entry> = ITEMS
            .iter()
            .map(|&(rel, dir, size, days, state)| {
                let path = at(rel);
                Entry { name: name_of(&path), path, dir, size, mtime: DAY0 - days * 86_400 - days * 613, state }
            })
            .collect();
        v.extend(roots().into_iter().map(|(name, path)| Entry { name, path, dir: true, size: 0, mtime: DAY0, state: "local" }));
        v
    }

    pub fn find(path: &Path) -> Option<Entry> {
        all().into_iter().find(|e| eq_ci(&e.path, path))
    }

    pub fn list(dir: &Path) -> std::io::Result<Vec<Entry>> {
        if !find(dir).is_some_and(|e| e.dir) {
            return Err(std::io::ErrorKind::NotFound.into());
        }
        let mut v: Vec<Entry> = all().into_iter().filter(|e| inside(&e.path, Path::new(ROOT)) && e.path.parent().is_some_and(|d| eq_ci(d, dir))).collect();
        v.sort_by(|a, b| b.dir.cmp(&a.dir).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase())));
        Ok(v)
    }

    pub fn saved() -> Saved {
        Saved { favs: vec![at("Projects"), at(r"Báo cáo\Số liệu"), at("No longer there")], recent: vec![at("notes.md"), at(r"Projects\main.rs"), at("Budget 2025.xlsx")], ..Saved::default() }
    }

    /// A made-up picture: a sky over a sea.
    pub fn picture(px: u32) -> egui::ColorImage {
        let (w, h) = (px as usize, px as usize * 2 / 3);
        let pixels = (0..w * h)
            .map(|i| {
                let (x, y) = (i % w, i / w);
                let f = (y * 255 / h.max(1)) as u8;
                let (dx, dy) = (x as f32 - w as f32 * 0.7, y as f32 - h as f32 * 0.4);
                if dx.hypot(dy) < h as f32 * 0.14 {
                    Color32::from_rgb(255, 236, 170)
                } else if y > h * 2 / 3 {
                    Color32::from_rgb(20, 70 + f / 5, 110 + f / 5)
                } else {
                    Color32::from_rgb(235, 120 + f / 3, 90 + f / 4)
                }
            })
            .collect();
        egui::ColorImage::new([w, h], pixels)
    }

    pub const TEXT: &str = "# Notes\n\n- a made-up file for a screenshot\n- a line that is longer than the details panel is wide, so it has to scroll sideways\n\n1. first\n2. second\n";
}

#[derive(Clone, Copy, PartialEq, Debug, Serialize, Deserialize)]
enum SortKey {
    Name,
    State,
    Modified,
    Size,
    /// By extension, then by name (folders first, as always).
    Type,
}

/// The kind filter of the toolbar: which items of the folder (or the search) are shown.
#[derive(Clone, Copy, PartialEq, Debug, Default)]
enum Kind {
    #[default]
    All,
    Folder,
    Image,
    Doc,
    Media,
    Archive,
    Code,
}

const KINDS: [Kind; 7] = [Kind::All, Kind::Folder, Kind::Image, Kind::Doc, Kind::Media, Kind::Archive, Kind::Code];

/// The sync-state filter, in the same menu as the kind filter: what to keep on this device or
/// free up is easier to find when only those items are shown.
#[derive(Clone, Copy, PartialEq, Debug, Default)]
enum SyncFilter {
    #[default]
    All,
    Cloud,
    OnDevice,
    Pinned,
}

const SYNC_FILTERS: [SyncFilter; 4] = [SyncFilter::All, SyncFilter::Cloud, SyncFilter::OnDevice, SyncFilter::Pinned];

/// Subfolders listed at most in a breadcrumb dropdown.
const CRUMB_MENU_MAX: usize = 300;
/// A breadcrumb folder name wider than this ends in "…".
const CRUMB_MAX_W: f32 = 180.0;

/// Search results kept at most: the walk stops there.
const MAX_FOUND: usize = 1000;
/// Folders kept in the Back / Forward history.
const HISTORY: usize = 50;
const ROW_H: f32 = 36.0;
/// The list is never narrower than this because of a side panel.
const LIST_MIN_W: f32 = 380.0;
/// Grid tiles, the gap between them and the square the picture sits in.
const TILE_W: f32 = 112.0;
const TILE_H: f32 = 144.0;
const GRID_GAP: f32 = 8.0;
const THUMB_BOX: f32 = 68.0;
/// Thumbnails are decoded at twice the box (sharp on high-DPI screens); the details panel
/// preview larger. At most THUMB_CAP (more in a large grid) / PREVIEW_CAP are kept, THUMB_JOBS decoded at a time.
const THUMB_PX: u32 = 136;
const PREVIEW_PX: u32 = 480;
const THUMB_CAP: usize = 160;
const PREVIEW_CAP: usize = 8;
const THUMB_JOBS: usize = 3;
/// Pictures larger than this get the icon, not a thumbnail.
const THUMB_MAX_BYTES: u64 = 40 * 1024 * 1024;
/// Text shown in the details panel: the start of the file.
const TEXT_PREVIEW_BYTES: usize = 6 * 1024;
/// Files kept in "Mở gần đây" and folders in "Truy cập nhanh".
const RECENT_MAX: usize = 15;
const FAVS_MAX: usize = 30;
/// The large files report keeps the biggest LARGE_TOP; the duplicates report looks at most at
/// DUP_MAX_FILES files.
const LARGE_TOP: usize = 100;
const DUP_MAX_FILES: usize = 200_000;
/// Copying reads and writes this much at a time (progress, Stop), into "<name>.devsuite-part"
/// renamed over the target once whole.
const COPY_CHUNK: usize = 1 << 20;
const PART_SUFFIX: &str = ".devsuite-part";

/// The optional columns of the list (saved). The name is always shown.
#[derive(Clone, Copy, PartialEq, Debug, Serialize, Deserialize)]
#[serde(default)]
struct Cols {
    state: bool,
    kind: bool,
    modified: bool,
    size: bool,
}

impl Default for Cols {
    fn default() -> Self {
        Self { state: true, kind: false, modified: true, size: true }
    }
}

/// The columns drawn for a table `w` wide: the ones chosen, as many as fit (the state shrinks to
/// a glyph first, then Modified and Type drop out).
#[derive(Clone, Copy, PartialEq, Debug)]
struct ShownCols {
    state: bool,
    state_full: bool,
    kind: bool,
    modified: bool,
    size: bool,
}

/// Items copied or cut with Ctrl+C / Ctrl+X, waiting for Ctrl+V.
#[derive(Clone, Debug, PartialEq)]
struct Clip {
    paths: Vec<PathBuf>,
    cut: bool,
}

/// One item of a paste: where it comes from, where it goes, and whether something is there.
#[derive(Clone, Debug, PartialEq)]
struct PasteItem {
    src: PathBuf,
    dst: PathBuf,
    conflict: bool,
}

/// A paste waiting for "Overwrite / Skip / Cancel".
struct PastePending {
    items: Vec<PasteItem>,
    cut: bool,
}

/// How far a paste has gone (bytes and items), shared with its thread.
#[derive(Clone, Default, Debug)]
struct PasteProg {
    total: u64,
    done: u64,
    items: usize,
    items_done: usize,
    skipped: usize,
    current: String,
    errors: Vec<String>,
    finished: bool,
    stopped: bool,
}

/// A copy or move running on its own thread.
struct PasteJob {
    cancel: Arc<AtomicBool>,
    shared: Arc<Mutex<PasteProg>>,
    cut: bool,
    /// When it started: the speed and the time left.
    started: std::time::Instant,
}

/// The read-only reports of the "more" menu.
#[derive(Clone, Copy, PartialEq, Debug)]
enum ReportKind {
    Large,
    Dupes,
}

/// Files with the same contents (same size and SHA-256).
#[derive(Clone, Debug)]
struct DupGroup {
    size: u64,
    items: Vec<Entry>,
}

/// A report's counters, copied to the UI each frame.
#[derive(Clone, Copy, Default, Debug)]
struct ReportCounts {
    dirs: usize,
    files: usize,
    /// Folders not on this device (not listed), files online only (not compared).
    skipped: usize,
    cloud: usize,
    /// Duplicates: comparing contents, files compared so far and to compare.
    hashing: bool,
    hashed: usize,
    to_hash: usize,
    capped: bool,
    done: bool,
    stopped: bool,
}

#[derive(Default)]
struct ReportState {
    c: ReportCounts,
    large: Vec<Entry>,
    groups: Vec<DupGroup>,
}

/// A report running (or done) for folder `root` and everything under it.
struct Report {
    kind: ReportKind,
    root: PathBuf,
    cancel: Arc<AtomicBool>,
    shared: Arc<Mutex<ReportState>>,
    /// The results, taken from `shared` once done.
    result: Option<(Vec<Entry>, Vec<DupGroup>)>,
}

impl Drop for Report {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

/// What a folder walk reports: a file, or a folder read (with the subfolders left out because
/// their contents are not on this device). The callback returns false to stop.
enum Walk {
    File(Entry),
    Dir { skipped: usize },
}

#[derive(Clone, Copy, PartialEq, Debug, Default, Serialize, Deserialize)]
enum View {
    #[default]
    List,
    Grid,
}

/// What a click in the list, the grid, a menu or the details panel asks for; done once the
/// frame's widgets are drawn.
#[derive(Default)]
struct Reqs {
    open: Option<Entry>,
    locate: Option<PathBuf>,
    pin: Option<(Vec<PathBuf>, bool)>,
    del: Option<Vec<PathBuf>>,
    new_folder: bool,
    search: bool,
    size: Option<Vec<PathBuf>>,
    stop_size: bool,
    /// Several files opened at once (the selection bar).
    open_many: Vec<Entry>,
    clear_sel: bool,
    /// A folder from the sidebar, a file from "Mở gần đây".
    goto: Option<PathBuf>,
    open_path: Option<PathBuf>,
    /// Pin / unpin a folder in "Truy cập nhanh"; forget one recent file (or all of them: None).
    fav: Option<PathBuf>,
    forget_recent: Option<Option<PathBuf>>,
    /// Copy (false) or cut (true) these; paste into this folder.
    clip: Option<(Vec<PathBuf>, bool)>,
    paste_into: Option<PathBuf>,
    /// The Windows Properties sheet of this item (Alt+Enter).
    props: Option<PathBuf>,
}

/// A thumbnail: the file as it was (a changed file gets a new one) at a size in pixels.
#[derive(Clone, PartialEq, Eq, Hash, Debug)]
struct ThumbKey {
    path: PathBuf,
    mtime: u64,
    size: u64,
    px: u32,
}

/// Thumbnails made so far (`None`: could not be made), the least recently used dropped past
/// `cap`, and the ones being made, at most `jobs` at a time.
struct ThumbCache<V> {
    cap: usize,
    jobs: usize,
    tick: u64,
    done: HashMap<ThumbKey, (Option<V>, u64)>,
    pending: HashSet<ThumbKey>,
}

/// How many thumbnails to keep for a grid of `cols` by `rows` tiles: always more than are on
/// screen (two rows can show in part), or the ones in view push each other out and are decoded
/// again without end.
fn thumb_cap(cols: usize, rows: usize) -> usize {
    THUMB_CAP.max(2 * cols * (rows + 2))
}

impl<V: Clone> ThumbCache<V> {
    fn new(cap: usize, jobs: usize) -> Self {
        Self { cap: cap.max(1), jobs: jobs.max(1), tick: 0, done: HashMap::new(), pending: HashSet::new() }
    }

    /// `Some(Some(v))` when made, `Some(None)` when it could not be, `None` when not (yet).
    fn get(&mut self, k: &ThumbKey) -> Option<Option<V>> {
        self.tick += 1;
        let t = self.tick;
        self.done.get_mut(k).map(|(v, used)| {
            *used = t;
            v.clone()
        })
    }

    /// Whether to start making `k` now: not made, not being made, and a job is free.
    fn claim(&mut self, k: &ThumbKey) -> bool {
        if self.done.contains_key(k) || self.pending.contains(k) || self.pending.len() >= self.jobs {
            return false;
        }
        self.pending.insert(k.clone());
        true
    }

    /// Keeps what was made for `k` and drops the least recently used past the cap.
    fn finish(&mut self, k: ThumbKey, v: Option<V>) {
        self.pending.remove(&k);
        self.tick += 1;
        self.done.insert(k, (v, self.tick));
        while self.done.len() > self.cap {
            let Some(old) = self.done.iter().min_by_key(|(_, (_, used))| *used).map(|(k, _)| k.clone()) else { break };
            self.done.remove(&old);
        }
    }

    /// Forgets the failures, so they are tried again (after F5: a file may be on this device now).
    fn forget_failures(&mut self) {
        self.done.retain(|_, (v, _)| v.is_some());
    }
}

/// A folder's size so far: files on this device and online-only alike (their reported size,
/// nothing is downloaded). `skipped`: folders whose contents are not on this device (not
/// listed, so the total is a lower bound); `errors`: folders that could not be read.
#[derive(Clone, Copy, Default, Debug, PartialEq)]
struct SizeSum {
    bytes: u64,
    cloud_bytes: u64,
    files: u64,
    dirs: u64,
    skipped: u64,
    errors: u64,
    done: bool,
    stopped: bool,
}

/// A folder size being worked out on its own thread.
struct SizeJob {
    cancel: Arc<AtomicBool>,
    shared: Arc<Mutex<SizeSum>>,
}

impl Drop for SizeJob {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

/// An item of a folder, for the size walk.
struct Node {
    path: PathBuf,
    dir: bool,
    size: u64,
    /// Online only: counted by its reported size.
    cloud: bool,
    /// A folder whose contents are not on this device: listing it would fetch them.
    unpopulated: bool,
}

/// How far the subfolder search has gone.
#[derive(Clone, Copy, Default)]
struct Progress {
    /// Folders read, and folders left out because their contents are not on this device.
    dirs: usize,
    skipped: usize,
    done: bool,
    /// Stopped by the user, or at MAX_FOUND results.
    stopped: bool,
    capped: bool,
}

/// What the search thread has found so far.
#[derive(Default)]
struct Found {
    items: Vec<Entry>,
    progress: Progress,
}

/// A search of the current folder and every folder under it, on its own thread.
struct Search {
    /// The filter text it ran for: editing the text goes back to filtering the folder.
    query: String,
    cancel: Arc<AtomicBool>,
    shared: Arc<Mutex<Found>>,
    /// Results copied from `shared` (`seen` of them so far), less the ones deleted since.
    found: Vec<Entry>,
    seen: usize,
    progress: Progress,
}

impl Drop for Search {
    fn drop(&mut self) {
        // Leaving the results stops the walk.
        self.cancel.store(true, Ordering::Relaxed);
    }
}

#[derive(Clone, Copy)]
enum Move {
    Up,
    Down,
    PageUp,
    PageDown,
    Home,
    End,
}

pub struct OneDrive {
    roots: Vec<(String, PathBuf)>,
    cwd: Option<PathBuf>,
    items: Vec<Entry>,
    filter: String,
    selected: HashSet<PathBuf>,
    sort: (SortKey, bool),
    message: Option<(String, bool)>,
    /// The settings file could not be read (or a broken one could not be copied aside): saving
    /// would overwrite it, so settings changes stay in memory for this run.
    save_blocked: bool,
    /// The rename / new-folder dialog: (item being renamed or None for a new folder, name).
    naming: Option<(Option<PathBuf>, String)>,
    /// The row the keyboard is on and where a Shift range starts (paths, so they survive sorting).
    focus: Option<PathBuf>,
    anchor: Option<PathBuf>,
    /// Scroll the focused row into view on the next frame.
    reveal: bool,
    /// Rows that fit in the table (Page Up / Page Down).
    page: usize,
    /// Type-to-jump: the letters typed so far, when the last one came, and whether the next
    /// letter refines the current match (after a Backspace) instead of moving on.
    typed: String,
    typed_at: f64,
    refine: bool,
    /// Folders to go Back / Forward to (Alt+← / Alt+→, mouse side buttons).
    back: Vec<PathBuf>,
    fwd: Vec<PathBuf>,
    /// Items waiting for "Move to the Recycle Bin?".
    confirm_delete: Option<Vec<PathBuf>>,
    /// The Recycle Bin move running on its own thread: (items, result).
    deleting: Option<std::sync::mpsc::Receiver<(usize, Result<(), String>)>>,
    /// "Keep on this device" / "Free up space" at work: whether it keeps, then what failed.
    pinning: Option<(bool, std::sync::mpsc::Receiver<Vec<String>>)>,
    /// The search in subfolders for the text of the filter box (Enter).
    search: Option<Search>,
    /// List or grid, and the details panel (saved).
    view: View,
    details: bool,
    /// Tiles in a grid row (1 in the list): the arrow keys move by it.
    cols: usize,
    /// The grid's scroll offset and height last frame, to bring the keyboard tile into view.
    grid_scroll: f32,
    grid_view_h: f32,
    /// Grid thumbnails and the details panel preview, decoded on worker threads.
    thumbs: ThumbCache<egui::TextureHandle>,
    previews: ThumbCache<egui::TextureHandle>,
    thumb_tx: Sender<(ThumbKey, Option<egui::ColorImage>)>,
    thumb_rx: Receiver<(ThumbKey, Option<egui::ColorImage>)>,
    /// Folder sizes worked out on request ("Tính dung lượng"), by folder.
    sizes: HashMap<PathBuf, SizeJob>,
    /// The details panel's text preview and creation time, for the item last shown.
    text_cache: Option<(ThumbKey, Option<String>)>,
    created_cache: Option<(PathBuf, Option<u64>)>,
    /// The kind filter (not saved; a new folder shows everything again).
    kind: Kind,
    /// The sync-state filter (not saved either).
    sync: SyncFilter,
    /// The subfolders of the breadcrumb folder whose dropdown is open, read once per opening.
    crumb_menu: Option<(PathBuf, Vec<(String, PathBuf)>)>,
    /// Rename dialog: the name whose extension change the user was warned about (a second
    /// Enter renames), and how many characters to select when the dialog opens.
    rename_ext_ok: Option<String>,
    naming_sel: Option<usize>,
    /// Free / total bytes of the drive of the current OneDrive folder, read at most every 10 s.
    disk_cache: Option<(PathBuf, std::time::Instant, Option<(u64, u64)>)>,
    /// The list's optional columns, the sidebar, its pinned folders and recent files (saved).
    columns: Cols,
    sidebar: bool,
    favs: Vec<PathBuf>,
    recent: Vec<PathBuf>,
    /// Ctrl+C / Ctrl+X, the paste waiting for its overwrite question, the paste running.
    clip: Option<Clip>,
    paste_confirm: Option<PastePending>,
    pasting: Option<PasteJob>,
    /// The large files / duplicates report shown.
    report: Option<Report>,
    /// "Đi tới đường dẫn" (Ctrl+L): the text typed, and whether to select it all on opening.
    goto_input: Option<String>,
    goto_sel: bool,
    /// The demo state still to be opened, on the first frame.
    demo_todo: Option<&'static str>,
}

impl OneDrive {
    /// Goes on with work in progress while the page is not drawn.
    pub fn background(&mut self, ctx: &egui::Context) {
        self.poll_paste(ctx);
    }

    /// Work that closing DevSuite would cut off (see `ToolHooks` in main.rs).
    pub fn busy(&self) -> Option<String> {
        let g = self.pasting.as_ref()?.shared.lock().ok()?;
        (!g.finished).then(|| format!("{}/{}", g.items_done, g.items))
    }

    pub fn new(saved: Option<PathBuf>) -> Self {
        let roots = if demo::on() { demo::roots() } else { od::list_roots() };
        let cwd = saved
            .filter(|p| dir_exists(p) && root_for(&roots, p).is_some())
            .or_else(|| roots.first().map(|(_, p)| p.clone()));
        let LoadedSaved { saved, note, writable } = if demo::on() { LoadedSaved { saved: demo::saved(), note: None, writable: false } } else { load_saved_from(&saved_path(), !shot_run()) };
        let (thumb_tx, thumb_rx) = std::sync::mpsc::channel();
        let mut me = Self {
            roots,
            cwd: None,
            items: vec![],
            filter: String::new(),
            selected: HashSet::new(),
            sort: (saved.sort, saved.asc),
            message: None,
            save_blocked: !writable,
            naming: None,
            focus: None,
            anchor: None,
            reveal: false,
            page: 10,
            typed: String::new(),
            typed_at: 0.0,
            refine: false,
            back: vec![],
            fwd: vec![],
            confirm_delete: None,
            deleting: None,
            pinning: None,
            search: None,
            view: saved.view,
            details: saved.details,
            cols: 1,
            grid_scroll: 0.0,
            grid_view_h: 0.0,
            thumbs: ThumbCache::new(THUMB_CAP, THUMB_JOBS),
            previews: ThumbCache::new(PREVIEW_CAP, 1),
            thumb_tx,
            thumb_rx,
            sizes: HashMap::new(),
            text_cache: None,
            created_cache: None,
            kind: Kind::All,
            sync: SyncFilter::All,
            crumb_menu: None,
            rename_ext_ok: None,
            naming_sel: None,
            disk_cache: None,
            columns: saved.columns,
            sidebar: saved.sidebar,
            favs: saved.favs,
            recent: saved.recent,
            clip: None,
            paste_confirm: None,
            pasting: None,
            report: None,
            goto_input: None,
            goto_sel: false,
            demo_todo: demo::state(),
        };
        if let Some(c) = cwd {
            me.go(c);
        }
        // After `go`, which clears the message line.
        if let Some(n) = note {
            me.message = Some((n, true));
        }
        me
    }

    /// The state a screenshot asked for: list, grid, details, folder, many, sizes, side, search,
    /// nofind, empty, deep, message, delete, delete1, rename, ext, newfolder, goto, gotoerr, paste,
    /// pasting, large or dupes.
    fn open_demo(&mut self, ctx: &egui::Context, name: &str) {
        let long = self.items.iter().map(|e| e.path.clone()).max_by_key(|p| p.as_os_str().len()).unwrap_or_default();
        let several = vec![demo::at("Báo cáo"), demo::at("Budget 2025.xlsx"), long.clone()];
        match name {
            "grid" => self.view = View::Grid,
            "details" => {
                self.details = true;
                self.select_one(demo::at("notes.md"));
            }
            "folder" => self.details = true,
            "many" => {
                self.details = true;
                self.selected = several.into_iter().collect();
            }
            "sizes" => self.start_sizes(ctx, self.items.iter().filter(|e| e.dir).map(|e| e.path.clone()).collect()),
            "side" => self.sidebar = true,
            "search" | "nofind" => {
                self.filter = if name == "search" { "bao cao" } else { "zzz" }.into();
                self.start_search(ctx);
            }
            "empty" => self.go(demo::at("Empty folder")),
            "deep" => self.go(demo::at(r"Báo cáo\Số liệu")),
            "message" => self.message = Some((format!("{}: made-up error", long.display()), true)),
            "delete" => self.ask_delete(several),
            "delete1" => self.ask_delete(vec![long]),
            "rename" | "ext" => {
                self.start_rename(demo::at("notes.md"), if name == "ext" { "notes.txt" } else { "notes.md" }.into());
                self.rename_ext_ok = (name == "ext").then(|| "notes.txt".into());
            }
            "newfolder" => self.start_new_folder(),
            "goto" => self.start_goto(),
            "gotoerr" => {
                self.start_goto();
                if let Err(e) = self.goto_path(r"C:\Windows") {
                    ctx.data_mut(|d| d.insert_temp(egui::Id::NULL.with("od-goto-err"), e));
                }
            }
            "paste" => {
                self.clip = Some(Clip { paths: vec![demo::at(r"Projects\notes.md"), demo::at(r"Projects\backup.zip"), demo::at(r"Projects\main.rs")], cut: true });
                self.paste(ctx, PathBuf::from(demo::ROOT), None);
            }
            "pasting" => {
                let prog = PasteProg { total: 734_003_200, done: 251_658_240, items: 3, items_done: 1, current: name_of(&long), ..Default::default() };
                self.pasting = Some(PasteJob { cancel: Arc::new(AtomicBool::new(false)), shared: Arc::new(Mutex::new(prog)), cut: false, started: std::time::Instant::now() });
            }
            "large" | "dupes" => self.start_report(ctx, if name == "large" { ReportKind::Large } else { ReportKind::Dupes }, PathBuf::from(demo::ROOT)),
            _ => {}
        }
    }

    pub fn cwd(&self) -> Option<&Path> {
        self.cwd.as_deref()
    }

    /// Reads the folder again, keeping the filter, the search results and the selection of what
    /// is still there.
    pub fn reload(&mut self) {
        let Some(c) = self.cwd.clone() else { return };
        self.thumbs.forget_failures();
        self.previews.forget_failures();
        self.text_cache = None;
        self.created_cache = None;
        if self.load(c.clone()) {
            let gone = |p: &PathBuf| item_kind(p).is_none();
            self.selected.retain(|p| !gone(p));
            if let Some(s) = self.search.as_mut() {
                s.found.retain(|e| !gone(&e.path));
            }
            if self.focus.as_ref().is_some_and(gone) {
                self.focus = None;
            }
        } else if !dir_exists(&c) {
            // Deleted or renamed elsewhere: the stale list would act on paths that are gone.
            let up = self.root_of(&c).and_then(|(_, r)| nearest_existing(&c, r, &dir_exists));
            if let Some(up) = up {
                if self.enter(up) {
                    self.message = Some((crate::i18n::tf(format!("Thư mục “{}” không còn: đã mở thư mục cha", name_of(&c))), true));
                }
            }
        }
    }

    /// Reads folder `path` into the list; false (with the error shown) when it cannot be read.
    fn load(&mut self, path: PathBuf) -> bool {
        match list_dir(&path) {
            Ok(items) => {
                self.items = items;
                self.cwd = Some(path);
                true
            }
            Err(e) => {
                self.message = Some((format!("{}: {e}", path.display()), true));
                false
            }
        }
    }

    /// Opens folder `path` with a fresh view: no filter, search or selection.
    fn enter(&mut self, path: PathBuf) -> bool {
        if !self.load(path) {
            return false;
        }
        self.selected.clear();
        self.filter.clear();
        self.kind = Kind::All;
        self.sync = SyncFilter::All;
        self.search = None;
        self.focus = None;
        self.anchor = None;
        self.typed.clear();
        self.message = None;
        true
    }

    /// Opens folder `path` as a new step in the history.
    fn go(&mut self, path: PathBuf) {
        let prev = self.cwd.clone();
        if !self.enter(path) {
            return;
        }
        let moved = matches!((&prev, &self.cwd), (Some(a), Some(b)) if !eq_ci(a, b));
        if let (true, Some(prev)) = (moved, prev) {
            self.back.push(prev);
            if self.back.len() > HISTORY {
                self.back.remove(0);
            }
            self.fwd.clear();
        }
    }

    /// Back, or Forward with `forward`. A folder that can no longer be read drops out.
    fn history(&mut self, forward: bool) {
        let Some(cur) = self.cwd.clone() else { return };
        let Some(target) = (if forward { self.fwd.pop() } else { self.back.pop() }) else { return };
        if self.enter(target) {
            if forward {
                self.back.push(cur.clone());
            } else {
                self.fwd.push(cur.clone());
            }
            self.select_child(&cur);
        }
    }

    /// Selects `path` alone and puts the keyboard on it.
    fn select_one(&mut self, path: PathBuf) {
        self.selected = HashSet::from([path.clone()]);
        self.anchor = Some(path.clone());
        self.focus = Some(path);
        self.reveal = true;
    }

    /// After going up or back, selects the folder just left when it is in this one (as Explorer).
    fn select_child(&mut self, left: &Path) {
        if left.parent().zip(self.cwd.as_deref()).is_some_and(|(a, b)| eq_ci(a, b)) {
            self.select_one(left.to_path_buf());
        }
    }

    fn root_of(&self, p: &Path) -> Option<&(String, PathBuf)> {
        root_for(&self.roots, p)
    }

    fn up(&mut self) {
        let Some(c) = self.cwd.clone() else { return };
        if self.root_of(&c).is_some_and(|(_, r)| eq_ci(r, &c)) {
            return;
        }
        if let Some(parent) = c.parent() {
            self.go(parent.to_path_buf());
            self.select_child(&c);
        }
    }

    /// Double-click / Open: folders open here, diagrams in Mermaid, text and code in the Code
    /// tab; anything else (Office, PDF, media…) with its Windows app.
    fn open(&mut self, e: &Entry, actions: &mut Vec<Action>) {
        if e.dir {
            self.go(e.path.clone());
            return;
        }
        push_recent(&mut self.recent, e.path.clone(), RECENT_MAX);
        self.save();
        let ext = e.path.extension().and_then(|x| x.to_str()).unwrap_or("").to_ascii_lowercase();
        if matches!(ext.as_str(), "mmd" | "mermaid") {
            actions.push(Action::OpenInMermaid(e.path.clone()));
        } else if is_text_file(&e.path, &ext, e.size) {
            actions.push(Action::OpenInCode(e.path.clone()));
        } else if let Err(err) = shell_open(&e.path, false) {
            self.message = Some((err.to_string(), true));
        }
    }

    /// Keeps `paths` on this device or frees up their space, on its own thread: a big folder
    /// takes a while and the window froze meanwhile. One at a time.
    fn pin(&mut self, ctx: &egui::Context, paths: Vec<PathBuf>, keep: bool) {
        if shot_run() {
            self.message = Some((crate::i18n::t("Không ghi trong chế độ chụp màn hình.").into(), true));
            return;
        }
        if self.pinning.is_some() {
            crate::kit::toast(ctx, crate::kit::Kind::Info, crate::i18n::t("Đang đổi trạng thái đồng bộ: chờ xong lần trước đã."));
            return;
        }
        let (tx, rx) = std::sync::mpsc::channel();
        let cx = ctx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(od::set_pinned(&paths, keep));
            cx.request_repaint();
        });
        self.pinning = Some((keep, rx));
    }

    /// Picks up the result of `pin`.
    fn poll_pin(&mut self, ctx: &egui::Context) {
        let Some((keep, rx)) = self.pinning.as_ref() else { return };
        let keep = *keep;
        let errors = match rx.try_recv() {
            Ok(e) => e,
            Err(std::sync::mpsc::TryRecvError::Empty) => {
                ctx.request_repaint_after(std::time::Duration::from_millis(250));
                return;
            }
            Err(std::sync::mpsc::TryRecvError::Disconnected) => vec![crate::i18n::t("Không đổi được trạng thái đồng bộ.").to_string()],
        };
        self.pinning = None;
        // Read again first: it may have to leave a folder that is gone, which clears the message.
        self.reload();
        self.message = Some(if errors.is_empty() {
            (if keep { crate::i18n::t("Luôn giữ trên máy này: OneDrive đang tải về").into() } else { crate::i18n::t("Đã giải phóng dung lượng (chỉ giữ trên mạng)").into() }, false)
        } else {
            // A few are enough: hundreds would push the list out of the window.
            let more = if errors.len() > 5 { format!("\n{}", crate::i18n::tf(format!("… và {} mục khác", errors.len() - 5))) } else { String::new() };
            (errors[..errors.len().min(5)].join("\n") + &more, true)
        });
    }

    /// A click on row `i`: selects it alone; Ctrl toggles it; Shift selects the range from the
    /// anchor (Ctrl+Shift adds the range).
    fn click(&mut self, shown: &[Entry], i: usize, m: egui::Modifiers) {
        let path = shown[i].path.clone();
        if m.shift {
            let a = self.anchor.as_ref().and_then(|a| shown.iter().position(|e| &e.path == a)).unwrap_or(i);
            if !m.command {
                self.selected.clear();
            }
            self.selected.extend(shown[a.min(i)..=a.max(i)].iter().map(|e| e.path.clone()));
        } else if m.command {
            if !self.selected.remove(&path) {
                self.selected.insert(path.clone());
            }
            self.anchor = Some(path.clone());
        } else {
            self.selected = HashSet::from([path.clone()]);
            self.anchor = Some(path.clone());
        }
        self.focus = Some(path);
    }

    /// Opens the rename dialog for `path`, the name without its extension selected (as Explorer).
    fn start_rename(&mut self, path: PathBuf, name: String) {
        let dir = dir_exists(&path);
        self.naming_sel = Some(stem_chars(&name, dir));
        self.rename_ext_ok = None;
        self.naming = Some((Some(path), name));
    }

    /// Opens the new-folder dialog, the suggested name selected.
    fn start_new_folder(&mut self) {
        // A name not taken yet ("Thư mục mới (2)"…), as Explorer suggests.
        let cwd = self.cwd.clone();
        let name = free_name(crate::i18n::t("Thư mục mới"), &|n| cwd.as_ref().is_some_and(|c| item_kind(&c.join(n)).is_some()));
        self.naming_sel = Some(name.chars().count());
        self.rename_ext_ok = None;
        self.naming = Some((None, name));
    }

    pub fn ui(&mut self, ui: &mut egui::Ui, p: &Palette, actions: &mut Vec<Action>) {
        let (page_bg, card_bg) = surfaces(p);
        ui.painter().rect_filled(ui.max_rect(), 0.0, page_bg);
        if self.roots.is_empty() {
            let title = RichText::new(crate::i18n::t("Không tìm thấy OneDrive")).family(crate::theme::semibold()).size(15.0);
            crate::kit::empty_state(ui, p, "onedrive", title, crate::i18n::t("Không tìm thấy thư mục OneDrive trên máy này. Hãy cài và đăng nhập ứng dụng OneDrive của Windows, hoặc dùng OneDrive trên web."), |ui| {
                if ui.add(crate::kit::primary(crate::i18n::t("OneDrive trên web"), p).min_size(egui::vec2(0.0, 30.0))).clicked() {
                    let _ = std::process::Command::new("explorer.exe").arg("https://onedrive.live.com/").spawn();
                }
            });
            return;
        }
        let ctx = ui.ctx().clone();
        if let Some(name) = self.demo_todo.take() {
            self.open_demo(&ctx, name);
        }
        // Keys pressed while a dialog was open belong to the dialog, even in the frame it closes.
        let modal_before = self.modal_open();
        let cwd_before = self.cwd.clone();
        self.poll_delete(&ctx);
        self.poll_pin(&ctx);
        self.poll_paste(&ctx);
        self.poll_search(&ctx);
        self.poll_thumbs(&ctx);
        self.poll_sizes(&ctx);
        self.drops_ui(ui, p, modal_before);
        // Mouse side buttons: Back / Forward. Not under a dialog: "New folder" would then be made
        // in another folder than the one it was asked for.
        if !modal_before && ui.rect_contains_pointer(ui.max_rect()) {
            let (b, f) = ui.input(|i| (i.pointer.button_pressed(egui::PointerButton::Extra1), i.pointer.button_pressed(egui::PointerButton::Extra2)));
            if b {
                self.history(false);
            } else if f {
                self.history(true);
            }
        }
        let mut search_req = false;
        let mut to_list = false;
        let mut report_req: Option<ReportKind> = None;
        let mut goto_req = false;
        let width = ui.available_width();
        let (icons_only, two_rows) = toolbar_mode(width);
        let roomy = width >= 1000.0;
        // Too narrow for two whole rows: everything wraps.
        let compact = width < 650.0;
        // Side panels only while the list keeps LIST_MIN_W; short of room for both, one closes
        // the other.
        let (can_side, can_details) = (width >= LIST_MIN_W + 180.0, width >= LIST_MIN_W + 240.0);
        let one_panel = width < LIST_MIN_W + 440.0;
        // What is really on screen, for the sidebar button.
        let side_on = self.sidebar && can_side && !(one_panel && self.details && can_details);
        let too_narrow = crate::i18n::t("Tab quá hẹp để hiện bảng này");
        // Toolbar
        let bar = egui::Frame::new().fill(card_bg).inner_margin(egui::Margin::symmetric(14, 10)).show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            // One height (30 px) for the root picker, the buttons and the filter box.
            ui.spacing_mut().interact_size.y = 30.0;
            // Going around and filtering (`nav`), then the view and the tools: one row, two in a
            // medium tab, wrapped in a narrow one (never clipped at the right edge).
            let mut row = |ui: &mut egui::Ui, nav: bool, tools: bool| {
                if nav {
                    let r = ui.add_enabled(can_side, |ui: &mut egui::Ui| crate::kit::btn(ui, p, "menu", "").on_hover_text(crate::i18n::t("Thanh bên: Truy cập nhanh, Mở gần đây")).on_disabled_hover_text(too_narrow));
                    if side_on {
                        ui.painter().rect_stroke(r.rect, 7.0, egui::Stroke::new(1.5, p.accent), egui::StrokeKind::Inside);
                    }
                    if r.clicked() {
                        self.sidebar = !side_on;
                        if self.sidebar && one_panel {
                            self.details = false;
                        }
                        self.save();
                    }
                    crate::icons::show(ui, "onedrive", 18.0, brand_blue(p));
                    if roomy {
                        ui.label(RichText::new("OneDrive").family(crate::theme::semibold()).size(15.0));
                    }
                    let cur_root = self.cwd.as_deref().and_then(|c| self.root_of(c)).map(|(n, _)| n.clone()).unwrap_or_default();
                    let mut pick: Option<PathBuf> = None;
                    // Cut, not wrapped: in a wrapping toolbar a long account name ("OneDrive - Company")
                    // broke onto a second line and made the box taller than the buttons.
                    let root_tip = cur_root.clone();
                    let rw = if roomy { 190.0 } else { 140.0 };
                    // In a slot, as the kind filter below: it moves to the next line as a whole.
                    let cr = crate::tb_net::slot(ui, rw, egui::Layout::left_to_right(egui::Align::Center), |ui| egui::ComboBox::from_id_salt("od-root").selected_text(cur_root).width(rw).truncate().show_ui(ui, |ui| {
                        for (name, path) in &self.roots {
                            if ui.selectable_label(false, name).clicked() {
                                pick = Some(path.clone());
                            }
                        }
                    }));
                    cr.response.on_hover_text(root_tip);
                    if let Some(pth) = pick {
                        self.go(pth);
                    }
                    let (can_back, can_fwd) = (!self.back.is_empty(), !self.fwd.is_empty());
                    if ui.add_enabled(can_back, |ui: &mut egui::Ui| crate::kit::btn(ui, p, "chevron-left", "").on_hover_text(crate::i18n::t("Quay lại (Alt+←)"))).clicked() {
                        self.history(false);
                    }
                    if ui.add_enabled(can_fwd, |ui: &mut egui::Ui| crate::kit::btn(ui, p, "chevron-right", "").on_hover_text(crate::i18n::t("Tiến tới (Alt+→)"))).clicked() {
                        self.history(true);
                    }
                    let can_up = self.cwd.as_deref().is_some_and(|c| self.root_of(c).is_some_and(|(_, r)| !eq_ci(r, c)));
                    if ui.add_enabled(can_up, |ui: &mut egui::Ui| crate::kit::btn(ui, p, "push", "")).on_hover_text(crate::i18n::t("Lên thư mục cha (Backspace)")).clicked() {
                        self.up();
                    }
                    if crate::kit::btn(ui, p, "refresh", "").on_hover_text(crate::i18n::t("Làm mới (F5)")).clicked() {
                        self.reload();
                    }
                    // On its own row it takes what the search button leaves.
                    let fw = if compact {
                        150.0
                    } else if two_rows {
                        (ui.available_width() - 30.0 - ui.spacing().item_spacing.x).max(110.0)
                    } else {
                        220.0
                    };
                    let fr = ui
                        .add(egui::TextEdit::singleline(&mut self.filter).id(filter_id()).hint_text(crate::i18n::t("Lọc trong thư mục…")).desired_width(fw).min_size(egui::vec2(0.0, 30.0)).margin(egui::Margin { left: 10, right: 28, top: 5, bottom: 5 }).align(egui::Align2::LEFT_CENTER))
                        .on_hover_text(crate::i18n::t("Gõ để lọc thư mục này (Ctrl+F); Enter: tìm cả trong thư mục con"));
                    if fr.lost_focus() && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Enter)) {
                        search_req = true;
                    }
                    if fr.has_focus() && ui.input(|i| i.key_pressed(egui::Key::ArrowDown)) {
                        fr.surrender_focus();
                        to_list = true;
                    }
                    if !self.filter.is_empty() {
                        // Over the box's right end, which its margin keeps free of text.
                        let xr = egui::Rect::from_center_size(fr.rect.right_center() - egui::vec2(15.0, 0.0), egui::Vec2::splat(20.0));
                        let x = ui.interact(xr, filter_id().with("x"), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(crate::i18n::t("Xoá bộ lọc"));
                        crate::icons::paint(ui, xr, "x", 13.0, if x.hovered() { p.fg } else { p.fg3 });
                        if x.clicked() {
                            self.filter.clear();
                            self.search = None;
                        }
                    }
                    if crate::kit::btn(ui, p, "search", "").on_hover_text(crate::i18n::t("Tìm cả trong thư mục con (Enter)")).clicked() {
                        search_req = true;
                    }
                }
                if tools {
                    // The kind filter: folders, pictures, documents…
                    // …and the sync state, in the same menu.
                    let any = self.kind != Kind::All || self.sync != SyncFilter::All;
                    let flabel = filter_label(self.kind, self.sync);
                    let kind_txt = RichText::new(flabel.as_str()).color(if any { p.accent } else { p.fg2 });
                    let both = self.kind != Kind::All && self.sync != SyncFilter::All;
                    let kw = if both { if roomy { 190.0 } else { 150.0 } } else if roomy { 120.0 } else { 100.0 };
                    // In a slot: a combo box drawn straight into a wrapping row never moves to the next
                    // line, the right edge cut it.
                    let kr = crate::tb_net::slot(ui, kw, egui::Layout::left_to_right(egui::Align::Center), |ui| egui::ComboBox::from_id_salt("od-kind").selected_text(kind_txt).width(kw).truncate().show_ui(ui, |ui| {
                        for k in KINDS {
                            if ui.selectable_label(self.kind == k, kind_label(k)).clicked() {
                                self.kind = k;
                                self.reveal = true;
                            }
                        }
                        ui.separator();
                        for s in SYNC_FILTERS {
                            if ui.selectable_label(self.sync == s, sync_label(s)).clicked() {
                                self.sync = s;
                                self.reveal = true;
                            }
                        }
                    }));
                    let tip = crate::i18n::t("Chỉ hiện một loại mục hoặc một trạng thái đồng bộ");
                    kr.response.on_hover_text(if any { format!("{flabel}\n{tip}") } else { tip.to_string() });
                    if crate::kit::btn(ui, p, "new-folder", "").on_hover_text(crate::i18n::t("Thư mục mới… (Ctrl+Shift+N)")).clicked() {
                        self.start_new_folder();
                    }
                    crate::kit::tb_sep(ui, p);
                    let mut v = self.view;
                    if crate::kit::seg(ui, p, &mut v, &[(View::List, crate::i18n::t("Danh sách")), (View::Grid, crate::i18n::t("Lưới"))]) {
                        self.view = v;
                        self.reveal = true;
                        self.save();
                    }
                    let r = ui.add_enabled(can_details, |ui: &mut egui::Ui| crate::kit::btn(ui, p, "info", "").on_hover_text(crate::i18n::t("Bảng chi tiết")).on_disabled_hover_text(too_narrow));
                    if self.details && can_details {
                        ui.painter().rect_stroke(r.rect, 7.0, egui::Stroke::new(1.5, p.accent), egui::StrokeKind::Inside);
                    }
                    if r.clicked() {
                        self.details = !self.details;
                        if self.details && one_panel {
                            self.sidebar = false;
                        }
                        self.save();
                    }
                    let more = crate::kit::btn(ui, p, "more", "").on_hover_text(crate::i18n::t("Thêm: file lớn nhất, file trùng nhau, cột hiển thị"));
                    egui::Popup::menu(&more).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).show(|ui| {
                        let t = crate::i18n::t;
                        if ui.button(t("Đi tới đường dẫn…    Ctrl+L")).on_hover_text(t("Dán đường dẫn một thư mục hoặc file trong OneDrive để tới thẳng đó")).clicked() {
                            goto_req = true;
                            ui.close();
                        }
                        ui.separator();
                        if ui.button(t("File lớn nhất ở đây…")).on_hover_text(t("100 file lớn nhất trong thư mục này và mọi thư mục con. Chỉ đọc tên và kích thước, không tải gì về.")).clicked() {
                            report_req = Some(ReportKind::Large);
                            ui.close();
                        }
                        if ui.button(t("Tìm file trùng nhau…")).on_hover_text(t("So kích thước rồi nội dung (SHA-256) các file có trên máy này. Chỉ đọc, không xoá gì; file chỉ trên mạng không được so.")).clicked() {
                            report_req = Some(ReportKind::Dupes);
                            ui.close();
                        }
                        ui.separator();
                        self.cols_menu(ui);
                    });
                    if compact {
                        self.links(ui, p, actions, true, false);
                    } else {
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| self.links(ui, p, actions, icons_only, true));
                    }
                }
            };
            if compact {
                ui.horizontal_wrapped(|ui| row(ui, true, true));
            } else if two_rows {
                ui.horizontal(|ui| row(ui, true, false));
                ui.add_space(2.0);
                ui.horizontal(|ui| row(ui, false, true));
            } else {
                ui.horizontal(|ui| row(ui, true, true));
            }
        });
        // The line on the toolbar's own edge, and what follows right under it.
        ui.add_space(-ui.spacing().item_spacing.y);
        ui.painter().hline(ui.max_rect().x_range(), bar.response.rect.bottom() - 0.5, egui::Stroke::new(1.0, p.border));
        if search_req {
            if self.filter.trim().is_empty() {
                ctx.memory_mut(|m| m.request_focus(filter_id()));
            } else {
                self.start_search(&ctx);
            }
        }

        let shown: Vec<Entry> = self.sorted_filtered();
        if to_list {
            if let Some(first) = shown.first() {
                self.select_one(first.path.clone());
            }
        }
        let sizes = self.size_snapshot();
        let mut rq = Reqs::default();
        // Read again: the toolbar's buttons may just have changed them.
        let side_on = self.sidebar && can_side && !(one_panel && self.details && can_details);
        // Details side panel (hidden while the tab is too narrow for it). It leaves room for the
        // sidebar too, however wide it was dragged.
        let details_max = width - LIST_MIN_W - if side_on { 180.0 } else { 0.0 };
        if self.details && can_details {
            egui::Panel::right("od-details")
                .resizable(true)
                .default_size(300.0)
                .size_range(240.0..=details_max.clamp(240.0, 520.0))
                .frame(egui::Frame::new().fill(card_bg).stroke(egui::Stroke::new(1.0, p.border)).inner_margin(14))
                .show(ui, |ui| self.details_ui(ui, p, &shown, &sizes, &mut rq));
        }
        // Quick access sidebar (hidden while the tab is too narrow for it).
        let left = ui.available_width();
        if side_on {
            egui::Panel::left("od-side")
                .resizable(true)
                .default_size(220.0)
                .size_range(170.0..=(left - LIST_MIN_W).clamp(170.0, 380.0))
                .frame(egui::Frame::new().fill(card_bg).stroke(egui::Stroke::new(1.0, p.border)).inner_margin(egui::Margin::symmetric(8, 10)))
                .show(ui, |ui| self.sidebar_ui(ui, p, &mut rq));
        }

        // Breadcrumb + summary: the summary first (right), the breadcrumb clipped to what is left.
        let mut stop = false;
        let mut target: Option<PathBuf> = None;
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            ui.add_space(12.0);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.add_space(12.0);
                let small = |s: String, c: Color32| RichText::new(s).size(12.0).color(c);
                if let Some(s) = &self.search {
                    let pr = s.progress;
                    if !pr.done {
                        if ui.link(small(crate::i18n::t("Dừng").into(), p.accent)).clicked() {
                            stop = true;
                        }
                        ui.label(small(crate::i18n::tf(format!("Đang tìm trong thư mục con… {} kết quả · {} thư mục", s.found.len(), pr.dirs)), p.fg3));
                        ui.add(egui::Spinner::new().size(12.0).color(p.accent));
                    } else {
                        let mut txt = crate::i18n::tf(format!("{} kết quả trong thư mục con · đã xem {} thư mục", s.found.len(), pr.dirs));
                        if pr.capped {
                            txt += &crate::i18n::tf(format!(" · chỉ giữ {} kết quả đầu", MAX_FOUND));
                        } else if pr.stopped {
                            txt += crate::i18n::t(" · đã dừng");
                        }
                        if pr.skipped > 0 {
                            txt += &crate::i18n::tf(format!(" · bỏ qua {} thư mục chưa có trên máy", pr.skipped));
                        }
                        // Cut when long: from the right it ran over the left edge of a narrow tab.
                        ui.add(egui::Label::new(small(txt.clone(), p.fg3)).truncate()).on_hover_text(txt);
                    }
                } else {
                    let total: u64 = shown.iter().filter(|e| !e.dir).map(|e| e.size).sum();
                    let cloud = shown.iter().filter(|e| e.state == "cloud").count();
                    ui.label(small(crate::i18n::tf(format!("{} mục · {} · {} chỉ trên mạng", shown.len(), fmt_size(total), cloud)), p.fg3));
                }
                // Several: the selection bar says it.
                let picked: Vec<&Entry> = shown.iter().filter(|e| self.selected.contains(&e.path)).collect();
                if picked.len() == 1 && ui.available_width() > 320.0 {
                    let bytes: u64 = picked.iter().map(|e| entry_bytes(e, &sizes)).sum();
                    ui.label(small(crate::i18n::tf(format!("Đã chọn {} ({}) ·", picked.len(), fmt_size(bytes))), p.fg2));
                }
                if self.deleting.is_some() {
                    ui.label(small(crate::i18n::t("Đang chuyển vào Thùng rác…").into(), p.fg2));
                    ui.add(egui::Spinner::new().size(12.0).color(p.accent));
                }
                if self.pinning.is_some() {
                    ui.label(small(crate::i18n::t("Đang đổi trạng thái đồng bộ…").into(), p.fg2));
                    ui.add(egui::Spinner::new().size(12.0).color(p.accent));
                }
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    ui.set_clip_rect(ui.max_rect().intersect(ui.clip_rect()));
                    target = self.crumbs_ui(ui, p);
                });
            });
        });
        if let Some(t) = target {
            self.go(t);
        }
        if stop {
            if let Some(s) = &self.search {
                s.cancel.store(true, Ordering::Relaxed);
            }
        }
        ui.add_space(4.0);
        let mut close_message = false;
        if let Some((m, is_err)) = &self.message {
            let fg = if *is_err { crate::kit::bad_text(p) } else { ok_green(p) };
            egui::Frame::new()
                .fill(fg.gamma_multiply(0.10))
                .stroke(egui::Stroke::new(1.0, fg.gamma_multiply(0.45)))
                .corner_radius(10)
                .inner_margin(egui::Margin::symmetric(10, 6))
                .outer_margin(egui::Margin { left: 12, right: 12, top: 0, bottom: 6 })
                .show(ui, |ui| {
                    ui.horizontal_top(|ui| {
                        let (r, _) = ui.allocate_exact_size(egui::vec2(16.0, 24.0), Sense::hover());
                        crate::icons::paint(ui, r, if *is_err { "alert" } else { "check" }, 16.0, fg);
                        let w = (ui.available_width() - 24.0 - ui.spacing().item_spacing.x).max(40.0);
                        ui.vertical(|ui| {
                            ui.set_width(w);
                            ui.add_space(3.0);
                            ui.add(egui::Label::new(RichText::new(m).color(fg)).wrap());
                        });
                        close_message = crate::kit::icon_btn(ui, p, "x", crate::i18n::t("Đóng")).clicked();
                    });
                });
        }
        if close_message {
            self.message = None;
        }
        self.paste_bar(ui, p);
        self.selection_bar(ui, p, &shown, &sizes, &mut rq);

        let mut clear_filter = false;
        // Card with the list or the grid
        egui::Frame::new()
            .fill(card_bg)
            .stroke(egui::Stroke::new(1.0, p.border))
            .corner_radius(10)
            .inner_margin(egui::Margin::symmetric(4, 2))
            .outer_margin(egui::Margin { left: 12, right: 12, top: 0, bottom: 8 })
            .show(ui, |ui| {
                // A click on a name selects its row (selectable labels would take the click).
                ui.style_mut().interaction.selectable_labels = false;
                let avail = ui.available_height() - 40.0;
                // The card reaches the legend whatever the row count (the empty state sits in it).
                ui.set_min_height(avail.max(0.0));
                match self.view {
                    View::List => self.list_ui(ui, p, &shown, &sizes, avail, actions, &mut rq),
                    View::Grid => self.grid_ui(ui, p, &shown, &sizes, avail, actions, &mut rq),
                }
                if shown.is_empty() {
                    let title = |s: String| RichText::new(s).family(crate::theme::semibold()).size(15.0);
                    let filtering = self.kind != Kind::All || self.sync != SyncFilter::All;
                    let kind_hides = filtering && self.search.as_ref().is_none_or(|s| s.progress.done) && self.any_without_kind();
                    if kind_hides {
                        let mut all = false;
                        crate::kit::empty_state(ui, p, "filter", title(crate::i18n::tf(format!("Không có mục loại “{}”.", filter_label(self.kind, self.sync)))), crate::i18n::t("Bộ lọc loại đang ẩn các mục khác."), |ui| {
                            if ui.add(crate::kit::primary(crate::i18n::t("Hiện mọi loại"), p).min_size(egui::vec2(0.0, 30.0))).clicked() {
                                all = true;
                            }
                        });
                        if all {
                            self.kind = Kind::All;
                            self.sync = SyncFilter::All;
                        }
                    } else if let Some(s) = &self.search {
                        if s.progress.done {
                            crate::kit::empty_state(ui, p, "search", title(crate::i18n::tf(format!("Không tìm thấy “{}”", s.query.trim()))), crate::i18n::t("Đã tìm trong thư mục này và mọi thư mục con."), |ui| {
                                if crate::kit::btn(ui, p, "x", crate::i18n::t("Xoá bộ lọc")).clicked() {
                                    clear_filter = true;
                                }
                            });
                        } else {
                            ui.vertical_centered(|ui| {
                                ui.add_space(30.0);
                                ui.add(egui::Spinner::new().size(18.0).color(p.accent));
                                ui.label(RichText::new(crate::i18n::t("Đang tìm…")).color(p.fg2));
                            });
                        }
                    } else if !self.filter.is_empty() {
                        crate::kit::empty_state(ui, p, "filter", title(crate::i18n::t("Không có mục khớp.").into()), crate::i18n::t("Nhấn Enter trong ô lọc để tìm cả trong thư mục con."), |ui| {
                            if ui.add(crate::kit::primary(crate::i18n::t("Tìm trong thư mục con"), p).min_size(egui::vec2(0.0, 30.0))).clicked() {
                                rq.search = true;
                            }
                        });
                    } else {
                        let can_paste = self.clip.is_some();
                        let here = self.cwd.clone();
                        crate::kit::empty_state(ui, p, "folder", title(crate::i18n::t("Thư mục trống.").into()), crate::i18n::t("Chưa có file hay thư mục nào ở đây."), |ui| {
                            if ui.add(crate::kit::primary(crate::i18n::t("Thư mục mới…"), p).min_size(egui::vec2(0.0, 30.0))).clicked() {
                                rq.new_folder = true;
                            }
                            if can_paste {
                                ui.add_space(6.0);
                                if crate::kit::btn(ui, p, "copy", crate::i18n::t("Dán vào đây")).on_hover_text("Ctrl+V").clicked() {
                                    rq.paste_into = here.clone();
                                }
                            }
                        });
                    }
                }
            });

        if clear_filter {
            self.filter.clear();
            self.search = None;
        }

        // Legend: icons with the words on hover when they would not fit (too wide a row pushed
        // the whole list sideways).
        ui.horizontal(|ui| {
            ui.add_space(12.0);
            let full = ui.available_width() >= 480.0;
            for st in ["cloud", "local", "pinned"] {
                pill(ui, p, st, full);
            }
            ui.add(egui::Label::new(RichText::new(crate::i18n::t("Chuột phải: giữ trên máy / giải phóng dung lượng, mở bằng Code, Arke…")).size(12.0).color(p.fg2)).truncate())
                .on_hover_text(crate::i18n::t("Bàn phím: ↑ ↓ chọn (Shift: nhiều mục) · Enter mở · Backspace lên thư mục cha · Alt+← / Alt+→ quay lại / tiến tới · Del: Thùng rác · F2 đổi tên · Ctrl+A chọn hết · Ctrl+C / Ctrl+X / Ctrl+V sao chép, cắt, dán · Ctrl+Shift+C sao chép đường dẫn · Ctrl+Shift+N thư mục mới · Ctrl+F lọc · Ctrl+L đi tới đường dẫn · Esc bỏ chọn, huỷ cắt · gõ tên để nhảy tới"));
        });
        if let Some(path) = rq.goto.take() {
            let ok = dir_exists(&path) && self.roots.iter().any(|(_, r)| eq_ci(r, &path) || inside(&path, r));
            if ok {
                self.go(path);
            } else {
                crate::kit::toast(&ctx, crate::kit::Kind::Error, crate::i18n::tf(format!("Không còn tìm thấy thư mục {}", path.display())));
            }
        }
        if let Some(path) = rq.fav.take() {
            let on = toggle_fav(&mut self.favs, path.clone(), FAVS_MAX);
            self.save();
            let msg = if on { crate::i18n::tf(format!("Đã ghim {} vào Truy cập nhanh", name_of(&path))) } else { crate::i18n::tf(format!("Đã bỏ ghim {}", name_of(&path))) };
            crate::kit::toast(&ctx, crate::kit::Kind::Info, msg);
        }
        if let Some(which) = rq.forget_recent.take() {
            match which {
                Some(path) => self.recent.retain(|x| !eq_ci(x, &path)),
                None => self.recent.clear(),
            }
            self.save();
        }
        if let Some(path) = rq.open_path.take() {
            match entry_at(&path) {
                Some(e) => self.open(&e, actions),
                None => {
                    self.recent.retain(|x| !eq_ci(x, &path));
                    self.save();
                    crate::kit::toast(&ctx, crate::kit::Kind::Error, crate::i18n::tf(format!("Không còn tìm thấy {}", path.display())));
                }
            }
        }
        if let Some((paths, cut)) = rq.clip.take() {
            self.set_clip(&ctx, paths, cut);
        }
        if let Some(dest) = rq.paste_into.take() {
            self.paste(&ctx, dest, None);
        }
        if let Some(path) = rq.props.take() {
            properties(&ctx, &path);
        }
        if goto_req {
            self.start_goto();
        }
        if let (Some(kind), Some(root)) = (report_req, self.cwd.clone()) {
            self.start_report(&ctx, kind, root);
        }

        if let Some(e) = rq.open.take() {
            self.open(&e, actions);
        }
        for e in std::mem::take(&mut rq.open_many) {
            self.open(&e, actions);
        }
        if rq.clear_sel {
            self.selected.clear();
            self.anchor = None;
        }
        if let Some(item) = rq.locate.take() {
            if let Some(dir) = item.parent() {
                self.go(dir.to_path_buf());
                self.select_child(&item);
            }
        }
        // F2 renames the selected item.
        if !self.modal_open() && self.selected.len() == 1 && !ui.ctx().egui_wants_keyboard_input() && ui.input(|i| i.key_pressed(egui::Key::F2)) {
            // Only an item in view: one the filter hides would be renamed unseen.
            if let Some(e) = shown.iter().find(|e| self.selected.contains(&e.path)) {
                self.start_rename(e.path.clone(), e.name.clone());
            }
        }
        if rq.new_folder {
            self.start_new_folder();
        }
        self.naming_ui(ui.ctx(), p);
        self.goto_ui(ui.ctx(), p);
        self.delete_ui(ui.ctx(), p);
        self.paste_confirm_ui(ui.ctx(), p);
        if let Some(item) = self.report_ui(ui.ctx(), p) {
            self.report = None;
            if let Some(dir) = item.parent() {
                self.go(dir.to_path_buf());
                self.select_child(&item);
            }
        }
        if let Some((paths, keep)) = rq.pin.take() {
            self.pin(&ctx, paths, keep);
        }
        if let Some(paths) = rq.del.take() {
            self.ask_delete(paths);
        }
        if let Some(dirs) = rq.size.take() {
            self.start_sizes(&ctx, dirs);
        }
        if rq.stop_size {
            self.stop_sizes();
        }
        if rq.search && self.search.is_none() && !self.filter.trim().is_empty() {
            self.start_search(&ctx);
        }
        // Keyboard
        if !self.modal_open() && ui.input(|i| i.key_pressed(egui::Key::F5)) {
            self.reload();
        }
        let free = !modal_before && !self.modal_open() && self.cwd == cwd_before && !ctx.egui_wants_keyboard_input() && !ctx.any_popup_open();
        if free {
            self.keys(ui, &shown, actions);
        }
        if self.reveal {
            ctx.request_repaint();
        }
    }

    /// The buttons that open this folder elsewhere (Explorer, Arke, Terminal, Code, Git) and
    /// OneDrive on the web; icons only when the toolbar is short of room.
    fn links(&mut self, ui: &mut egui::Ui, p: &Palette, actions: &mut Vec<Action>, icons_only: bool, rtl: bool) {
        let Some(c) = self.cwd.clone() else { return };
        let t = crate::i18n::t;
        // In reading order; a right-to-left row adds them from the end.
        let mut items: Vec<(&str, &str, &str, u8)> = vec![
            ("folder", "Explorer", t("Mở thư mục này trong File Explorer"), 0),
            ("arke", "Arke", t("Mở thư mục này trong Arke"), 1),
            ("terminal", "Terminal", t("Mở Terminal tại đây"), 2),
            ("code", "Code", t("Mở thư mục này trong Code"), 3),
        ];
        if has_git(&c) {
            items.push(("git", "Git", t("Mở kho này trong Git"), 4));
        }
        items.push(("external", t("OneDrive trên web"), t("OneDrive trên web"), 5));
        if rtl {
            items.reverse();
        }
        for (icon, label, tip, k) in items {
            let r = if k == 5 && !icons_only {
                ui.add(crate::kit::primary(label, p).min_size(egui::vec2(0.0, 30.0)))
            } else if icons_only {
                crate::kit::btn(ui, p, icon, "").on_hover_text(tip)
            } else {
                crate::kit::flat_btn(ui, p, icon, label).on_hover_text(tip)
            };
            if r.clicked() {
                match k {
                    0 => {
                        let _ = shell_open(&c, false);
                    }
                    1 => actions.push(Action::OpenInArke(c.clone())),
                    2 => actions.push(Action::OpenTerminal(c.clone())),
                    3 => actions.push(Action::OpenInCode(c.clone())),
                    4 => actions.push(Action::OpenInGit(c.clone())),
                    _ => {
                        let _ = std::process::Command::new("explorer.exe").arg("https://onedrive.live.com/").spawn();
                    }
                }
            }
        }
    }

    /// The breadcrumb: the OneDrive folder, then the folders down to this one; the first ones
    /// fold into "…" when there is no room. Returns the folder clicked.
    /// Each "›" opens a dropdown of the folders in the folder before it, as in Explorer.
    fn crumbs_ui(&mut self, ui: &mut egui::Ui, p: &Palette) -> Option<PathBuf> {
        if !ui.ctx().any_popup_open() {
            // Read again on the next opening (folders may have come or gone).
            self.crumb_menu = None;
        }
        let c = self.cwd.clone()?;
        let (name, root) = self.root_of(&c).cloned()?;
        let mut target = None;
        if ui.link(RichText::new(&name).color(p.fg2)).clicked() {
            target = Some(root.clone());
        }
        // By components after the root's own (the case of the two may differ).
        let mut acc = root.clone();
        let segs: Vec<(String, PathBuf)> = c
            .components()
            .skip(root.components().count())
            .map(|s| {
                acc.push(s);
                (s.as_os_str().to_string_lossy().into_owned(), acc.clone())
            })
            .collect();
        let start = crumb_start(segs.len(), ui.available_width());
        // The folder before segment `i` (the OneDrive folder for the first).
        let parent_of = |i: usize| if i == 0 { root.clone() } else { segs[i - 1].1.clone() };
        if start > 0 {
            ui.label(RichText::new("›").color(p.fg3));
            let hidden = &segs[start - 1].1;
            if ui.link(RichText::new("…").color(p.fg2)).on_hover_text(hidden.display().to_string()).clicked() {
                target = Some(hidden.clone());
            }
        }
        for (i, (n, path)) in segs.iter().enumerate().skip(start) {
            self.crumb_sep(ui, p, &parent_of(i), Some(path), &mut target);
            // A long folder name ends in "…" (the whole name on hover), so the others keep room.
            let short = crate::kit::elide(ui, n, CRUMB_MAX_W, 14.0);
            let cut = short != *n;
            let mut txt = RichText::new(short).color(p.fg);
            if i + 1 == segs.len() {
                txt = txt.family(crate::theme::semibold());
            }
            let r = ui.link(txt);
            let r = if cut { r.on_hover_text(n.as_str()) } else { r };
            if r.clicked() {
                target = Some(path.clone());
            }
        }
        // A last "›": the folders in this one.
        self.crumb_sep(ui, p, &c, None, &mut target);
        target
    }

    /// A breadcrumb "›" that drops down the folders in `parent` (`current`: the one shown next,
    /// ticked). Sets `target` to the folder picked.
    fn crumb_sep(&mut self, ui: &mut egui::Ui, p: &Palette, parent: &Path, current: Option<&PathBuf>, target: &mut Option<PathBuf>) {
        ui.scope(|ui| {
            ui.spacing_mut().button_padding = egui::vec2(3.0, 1.0);
            ui.visuals_mut().button_frame = false;
            let r = ui.menu_button(RichText::new("›").color(p.fg3), |ui| {
                let (kids, more) = self.crumb_children(parent);
                if kids.is_empty() {
                    ui.label(RichText::new(crate::i18n::t("Không có thư mục con")).color(p.fg3));
                    return;
                }
                egui::ScrollArea::vertical().id_salt("od-crumb-menu").max_height(360.0).show(ui, |ui| {
                    for (n, path) in kids {
                        let on = current.is_some_and(|c| eq_ci(c, &path));
                        if ui.selectable_label(on, format!("📁  {n}")).clicked() {
                            *target = Some(path);
                            ui.close();
                        }
                    }
                    if more > 0 {
                        ui.label(RichText::new(crate::i18n::tf(format!("… và {} mục khác", more))).color(p.fg3));
                    }
                });
            });
            r.response.on_hover_text(crate::i18n::t("Các thư mục trong thư mục này"));
        });
    }

    /// The folders in `dir` for a breadcrumb dropdown (at most CRUMB_MENU_MAX, and how many more),
    /// read once while the dropdown is open. Names and attributes only, nothing is downloaded.
    fn crumb_children(&mut self, dir: &Path) -> (Vec<(String, PathBuf)>, usize) {
        if self.crumb_menu.as_ref().is_none_or(|(d, _)| !eq_ci(d, dir)) {
            let kids = list_dir(dir).map(|v| subfolders(&v)).unwrap_or_default();
            self.crumb_menu = Some((dir.to_path_buf(), kids));
        }
        let all = self.crumb_menu.as_ref().map(|(_, k)| k.as_slice()).unwrap_or_default();
        (all.iter().take(CRUMB_MENU_MAX).cloned().collect(), all.len().saturating_sub(CRUMB_MENU_MAX))
    }

    /// The bar shown while several items are selected: what can be done with all of them.
    fn selection_bar(&mut self, ui: &mut egui::Ui, p: &Palette, shown: &[Entry], sizes: &HashMap<PathBuf, SizeSum>, rq: &mut Reqs) {
        let picked: Vec<&Entry> = shown.iter().filter(|e| self.selected.contains(&e.path)).collect();
        if picked.len() < 2 {
            return;
        }
        let t = crate::i18n::t;
        let paths: Vec<PathBuf> = picked.iter().map(|e| e.path.clone()).collect();
        let files: Vec<Entry> = picked.iter().filter(|e| !e.dir).map(|e| (*e).clone()).collect();
        let dirs: Vec<PathBuf> = picked.iter().filter(|e| e.dir).map(|e| e.path.clone()).collect();
        let bytes: u64 = picked.iter().map(|e| entry_bytes(e, sizes)).sum();
        let cloud = picked.iter().filter(|e| e.state == "cloud").count();
        egui::Frame::new()
            .fill(crate::kit::accent_bg(p))
            .stroke(egui::Stroke::new(1.0, p.accent.gamma_multiply(0.45)))
            .corner_radius(10)
            .inner_margin(egui::Margin::symmetric(10, 6))
            .outer_margin(egui::Margin { left: 12, right: 12, top: 0, bottom: 6 })
            .show(ui, |ui| {
                ui.spacing_mut().interact_size.y = 30.0;
                ui.set_min_width(ui.available_width());
                ui.horizontal_wrapped(|ui| {
                    if crate::kit::btn(ui, p, "x", "").on_hover_text(t("Bỏ chọn (Esc)")).clicked() {
                        rq.clear_sel = true;
                    }
                    ui.label(RichText::new(crate::i18n::tf(format!("Đã chọn {} mục · {}", picked.len(), fmt_size(bytes)))).family(crate::theme::semibold()).color(p.fg));
                    if cloud > 0 {
                        ui.label(RichText::new(crate::i18n::tf(format!("· {} chỉ trên mạng", cloud))).size(12.0).color(p.fg3));
                    }
                    crate::kit::tb_sep(ui, p);
                    if !files.is_empty() {
                        let label = crate::i18n::tf(format!("Mở {} file", files.len().min(20)));
                        let tip = if files.len() > 20 { t("Mở 20 file đầu; thư mục không được mở") } else { t("Mở các file đã chọn; thư mục không được mở") };
                        if crate::kit::btn(ui, p, "external", &label).on_hover_text(tip).clicked() {
                            rq.open_many = files.iter().take(20).cloned().collect();
                        }
                    }
                    if crate::kit::btn(ui, p, "copy", t("Sao chép đường dẫn")).on_hover_text("Ctrl+Shift+C").clicked() {
                        ui.ctx().copy_text(paths.iter().map(|x| x.display().to_string()).collect::<Vec<_>>().join("\r\n"));
                        crate::kit::toast(ui.ctx(), crate::kit::Kind::Info, crate::i18n::tf(format!("Đã sao chép {} đường dẫn", paths.len())));
                    }
                    if crate::kit::btn(ui, p, "download", t("Giữ trên máy")).on_hover_text(t("Luôn giữ trên máy này")).clicked() {
                        rq.pin = Some((paths.clone(), true));
                    }
                    if crate::kit::btn(ui, p, "cloud", t("Giải phóng")).on_hover_text(t("Giải phóng dung lượng")).clicked() {
                        rq.pin = Some((paths.clone(), false));
                    }
                    if !dirs.is_empty() && crate::kit::btn(ui, p, "database", t("Tính dung lượng")).on_hover_text(t("Cộng kích thước mọi file trong thư mục, kể cả file chỉ trên mạng (không tải về)")).clicked() {
                        rq.size = Some(dirs.clone());
                    }
                    if crate::kit::btn(ui, p, "trash", t("Thùng rác")).on_hover_text(t("Chuyển vào Thùng rác (Del), có hỏi trước")).clicked() {
                        rq.del = Some(paths.clone());
                    }
                });
            });
    }

    /// The details panel with nothing selected: what this folder holds, by sync state, and the
    /// room left on the drive.
    fn folder_summary_ui(&mut self, ui: &mut egui::Ui, p: &Palette, shown: &[Entry]) {
        let t = crate::i18n::t;
        let b = breakdown(shown);
        let title = self.cwd.as_deref().map(name_of).unwrap_or_default();
        ui.horizontal(|ui| {
            crate::icons::show(ui, "folder", 18.0, folder_color(p));
            ui.add(egui::Label::new(RichText::new(title).family(crate::theme::semibold()).size(15.0)).truncate());
        });
        ui.add_space(8.0);
        let total = b.local + b.pinned + b.cloud;
        // A bar split by sync state (files only; folder contents are not counted).
        let (r, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 10.0), Sense::hover());
        ui.painter().rect_filled(r, 5.0, p.bg3);
        if total > 0 {
            // Whole and round in the last part's colour, each part square on top but for the
            // round left end of the first.
            let last = if b.cloud > 0 { "cloud" } else if b.local > 0 { "local" } else { "pinned" };
            ui.painter().rect_filled(r, 5.0, badge(last, p.dark).1);
            let mut x = r.left();
            for (bytes, st) in [(b.pinned, "pinned"), (b.local, "local"), (b.cloud, "cloud")] {
                let w = r.width() * share(bytes, total);
                if w > 0.0 && st != last {
                    let seg = egui::Rect::from_min_size(egui::pos2(x, r.top()), egui::vec2(w, r.height()));
                    let end = if x == r.left() { 5 } else { 0 };
                    ui.painter().rect_filled(seg, egui::CornerRadius { nw: end, sw: end, ne: 0, se: 0 }, badge(st, p.dark).1);
                }
                x += w;
            }
        }
        ui.add_space(8.0);
        egui::Grid::new("od-folder-sum").num_columns(2).spacing([12.0, 6.0]).show(ui, |ui| {
            field(ui, p, t("Nội dung"), crate::i18n::tf(format!("{} file · {} thư mục", b.files, b.dirs)));
            for (st, label, bytes) in [("local", t("Trên máy này"), b.local + b.pinned), ("pinned", t("Luôn giữ"), b.pinned), ("cloud", t("Chỉ trên mạng"), b.cloud)] {
                // The dot is the part's colour in the bar.
                ui.horizontal(|ui| {
                    let (d, _) = ui.allocate_exact_size(egui::vec2(8.0, 12.0), Sense::hover());
                    ui.painter().circle_filled(d.center(), 4.0, badge(st, p.dark).1);
                    ui.label(RichText::new(label).size(12.0).color(p.fg3));
                });
                ui.label(RichText::new(fmt_size(bytes)).color(p.fg));
                ui.end_row();
            }
            if let Some((free, all)) = self.disk_space() {
                field(ui, p, t("Ổ đĩa còn trống"), crate::i18n::tf(format!("{} / {}", fmt_size(free), fmt_size(all))));
            }
        });
        ui.add_space(4.0);
        ui.add(egui::Label::new(RichText::new(t("Chỉ tính các file đang hiện, không tính nội dung thư mục con.")).size(11.5).color(p.fg3)).wrap());
    }

    /// Free and total bytes of the drive holding the current folder, read at most every 10 s.
    fn disk_space(&mut self) -> Option<(u64, u64)> {
        let c = self.cwd.clone()?;
        let fresh = self.disk_cache.as_ref().is_some_and(|(d, at, _)| eq_ci(d, &c) && at.elapsed() < std::time::Duration::from_secs(10));
        if !fresh {
            self.disk_cache = Some((c.clone(), std::time::Instant::now(), if demo::on() { Some((31 << 30, 476 << 30)) } else { disk_free(&c) }));
        }
        self.disk_cache.as_ref().and_then(|(_, _, v)| *v)
    }

    /// The list view: a table with sortable columns; the narrower the tab, the fewer columns.
    #[allow(clippy::too_many_arguments)]
    fn list_ui(&mut self, ui: &mut egui::Ui, p: &Palette, shown: &[Entry], sizes: &HashMap<PathBuf, SizeSum>, avail: f32, actions: &mut Vec<Action>, rq: &mut Reqs) {
        self.page = ((avail.max(120.0) - 32.0) / ROW_H).floor().max(1.0) as usize;
        self.cols = 1;
        let sc = shown_cols(ui.available_width(), self.columns);
        let state_full = sc.state_full;
        let searching = self.search.is_some();
        let base = self.cwd.clone().unwrap_or_default();
        let focus_idx = self.focus.as_ref().and_then(|f| shown.iter().position(|e| &e.path == f));
        let cut: HashSet<PathBuf> = self.clip.as_ref().filter(|c| c.cut).map(|c| c.paths.iter().cloned().collect()).unwrap_or_default();
        let header = |ui: &mut egui::Ui, me: &mut Self, icon: &str, label: &str, key: SortKey| {
            let r = head_cell(ui, p, icon, label, (me.sort.0 == key).then_some(me.sort.1), key == SortKey::Size);
            let r = r.on_hover_text(crate::i18n::t("Bấm: sắp xếp · Chuột phải: chọn cột"));
            if r.clicked() {
                me.sort = (key, if me.sort.0 == key { !me.sort.1 } else { true });
                me.save();
            }
            r.context_menu(|ui| me.cols_menu(ui));
        };
        let mut table = TableBuilder::new(ui)
            .striped(false)
            .resizable(false)
            .sense(Sense::click())
            .cell_layout(egui::Layout::left_to_right(egui::Align::Center))
            // The header row is outside the scroll area: the body gets the rest, so the legend
            // under the card is not pushed off the bottom.
            .max_scroll_height((avail - 36.0).max(120.0));
        if std::mem::take(&mut self.reveal) {
            if let Some(i) = focus_idx {
                table = table.scroll_to_row(i, None);
            }
        }
        table = table.column(Column::exact(30.0)).column(Column::remainder().at_least(120.0).clip(true));
        if sc.state {
            table = table.column(Column::exact(if state_full { 190.0 } else { 44.0 }));
        }
        if sc.kind {
            table = table.column(Column::exact(90.0));
        }
        if sc.modified {
            table = table.column(Column::exact(140.0));
        }
        if sc.size {
            table = table.column(Column::exact(100.0));
        }
        table
            .header(32.0, |mut h| {
                // The icon column sorts by type (extension).
                h.col(|ui| {
                    let on = self.sort.0 == SortKey::Type;
                    // Marked only when the Type column is not there to say it.
                    let r = head_cell(ui, p, if on && !sc.kind { "" } else { "sort" }, "", (on && !sc.kind).then_some(self.sort.1), false);
                    let r = r.on_hover_text(crate::i18n::t("Sắp xếp theo loại · Chuột phải: chọn cột"));
                    if r.clicked() {
                        self.sort = (SortKey::Type, if on { !self.sort.1 } else { true });
                        self.save();
                    }
                    r.context_menu(|ui| self.cols_menu(ui));
                });
                h.col(|ui| header(ui, self, "", crate::i18n::t("Tên"), SortKey::Name));
                if sc.state {
                    h.col(|ui| header(ui, self, if state_full { "" } else { "cloud" }, if state_full { crate::i18n::t("Trạng thái") } else { "" }, SortKey::State));
                }
                if sc.kind {
                    h.col(|ui| header(ui, self, "", crate::i18n::t("Loại"), SortKey::Type));
                }
                if sc.modified {
                    h.col(|ui| header(ui, self, "", crate::i18n::t("Sửa đổi"), SortKey::Modified));
                }
                if sc.size {
                    h.col(|ui| {
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| header(ui, self, "", crate::i18n::t("Kích thước"), SortKey::Size));
                    });
                }
            })
            .body(|body| {
                body.rows(ROW_H, shown.len(), |mut row| {
                    let i = row.index();
                    let e = &shown[i];
                    let sel = self.selected.contains(&e.path);
                    row.set_selected(sel);
                    if focus_idx == Some(i) && !sel {
                        // The keyboard row, moved with Ctrl and not selected.
                        row.set_hovered(true);
                    }
                    row.col(|ui| {
                        let (r, _) = ui.allocate_exact_size(egui::vec2(18.0, 18.0), Sense::hover());
                        paint_icon(ui, r.center(), 18.0, e, p);
                    });
                    row.col(|ui| {
                        // Cut items are dimmed until pasted, as in Explorer.
                        let name_fg = if cut.contains(&e.path) { p.fg3 } else { p.fg };
                        // Long names end in "…", the whole name on hover.
                        let name = egui::Label::new(RichText::new(&e.name).family(crate::theme::semibold()).color(name_fg)).truncate();
                        let rel = if searching { rel_parent(&e.path, &base) } else { String::new() };
                        if rel.is_empty() {
                            ui.add(name);
                        } else {
                            // A long name leaves room for where the result is (it would take it all).
                            let avail = ui.available_width();
                            let rel_w = ui.painter().layout_no_wrap(rel.clone(), egui::FontId::proportional(11.5), p.fg3).size().x;
                            let name_w = name_room(avail, rel_w, ui.spacing().item_spacing.x);
                            ui.allocate_ui_with_layout(egui::vec2(name_w, ui.available_height()), egui::Layout::left_to_right(egui::Align::Center), |ui| ui.add(name));
                            ui.add(egui::Label::new(RichText::new(rel).size(11.5).color(p.fg3)).truncate());
                        }
                    });
                    if sc.state {
                        row.col(|ui| {
                            pill(ui, p, e.state, state_full);
                        });
                    }
                    if sc.kind {
                        row.col(|ui| {
                            ui.label(RichText::new(type_label(e)).color(p.fg2));
                        });
                    }
                    if sc.modified {
                        row.col(|ui| {
                            let shown = fmt_time(e.mtime);
                            let full = fmt_date(e.mtime);
                            let r = ui.label(RichText::new(&shown).color(p.fg2));
                            // "3 ngày trước", "Hôm qua 09:12": the exact date on hover.
                            if !full.is_empty() && full != shown {
                                r.on_hover_text(full);
                            }
                        });
                    }
                    if sc.size {
                        row.col(|ui| {
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                if !e.dir {
                                    ui.label(RichText::new(fmt_size(e.size)).color(p.fg2));
                                } else if let Some(s) = sizes.get(&e.path) {
                                    ui.label(RichText::new(size_label(s)).color(p.fg2)).on_hover_text(size_tip(s));
                                    if !s.done {
                                        ui.add(egui::Spinner::new().size(11.0).color(p.accent));
                                    }
                                }
                            });
                        });
                    }
                    let resp = row.response();
                    if resp.clicked() {
                        let m = resp.ctx.input(|i| i.modifiers);
                        self.click(shown, i, m);
                    }
                    if resp.double_clicked() {
                        rq.open = Some(e.clone());
                    }
                    resp.context_menu(|ui| self.item_menu(ui, p, e, shown, searching, actions, rq));
                });
            });
    }

    /// The grid view: tiles with an icon, or a thumbnail for pictures on this device.
    #[allow(clippy::too_many_arguments)]
    fn grid_ui(&mut self, ui: &mut egui::Ui, p: &Palette, shown: &[Entry], sizes: &HashMap<PathBuf, SizeSum>, avail: f32, actions: &mut Vec<Action>, rq: &mut Reqs) {
        // Sorting, as the list's column headers do. Between the two side panels the row wraps.
        let top = ui.cursor().top();
        ui.add_space(6.0);
        ui.horizontal_wrapped(|ui| {
            // One height for the label, the choices and the button, so they sit level.
            ui.spacing_mut().interact_size.y = 30.0;
            ui.add_space(8.0);
            ui.label(RichText::new(crate::i18n::t("Sắp xếp")).size(12.0).color(p.fg3));
            let mut k = self.sort.0;
            let keys = [(SortKey::Name, crate::i18n::t("Tên")), (SortKey::Modified, crate::i18n::t("Sửa đổi")), (SortKey::Size, crate::i18n::t("Kích thước")), (SortKey::Type, crate::i18n::t("Loại")), (SortKey::State, crate::i18n::t("Trạng thái"))];
            if crate::kit::seg(ui, p, &mut k, &keys) {
                self.sort = (k, true);
                self.save();
            }
            let (arrow, tip) = if self.sort.1 { ("arrow-up", crate::i18n::t("Tăng dần")) } else { ("arrow-down", crate::i18n::t("Giảm dần")) };
            if crate::kit::btn(ui, p, arrow, "").on_hover_text(tip).clicked() {
                self.sort.1 = !self.sort.1;
                self.save();
            }
        });
        ui.add_space(6.0);
        // Taken now: left set, it would repaint every frame while the grid is empty.
        let reveal = std::mem::take(&mut self.reveal);
        if shown.is_empty() {
            self.cols = 1;
            return;
        }
        let cols = grid_cols(ui.available_width() - 16.0, GRID_GAP);
        self.cols = cols;
        let stride = TILE_H + GRID_GAP;
        let h = (avail - (ui.cursor().top() - top).max(34.0)).max(120.0);
        self.page = ((h / stride).floor() as usize).max(1);
        self.thumbs.cap = thumb_cap(cols, self.page);
        let focus_idx = self.focus.as_ref().and_then(|f| shown.iter().position(|e| &e.path == f));
        let searching = self.search.is_some();
        let base = self.cwd.clone().unwrap_or_default();
        let mut sa = egui::ScrollArea::vertical().id_salt("od-grid").auto_shrink(false).max_height(h);
        if reveal {
            if let Some(off) = focus_idx.and_then(|i| reveal_offset(i / cols, stride, TILE_H, self.grid_scroll, self.grid_view_h)) {
                sa = sa.vertical_scroll_offset(off);
            }
        }
        let ctx = ui.ctx().clone();
        let out = ui
            .scope(|ui| {
                ui.spacing_mut().item_spacing = egui::vec2(GRID_GAP, GRID_GAP);
                sa.show_rows(ui, TILE_H, shown.len().div_ceil(cols), |ui, range| {
                    for r in range {
                        ui.horizontal(|ui| {
                            ui.add_space(4.0);
                            for i in r * cols..((r + 1) * cols).min(shown.len()) {
                                let e = &shown[i];
                                let sel = self.selected.contains(&e.path);
                                let resp = self.tile(ui, &ctx, p, e, sel, focus_idx == Some(i), sizes.get(&e.path));
                                let rel = if searching { rel_parent(&e.path, &base) } else { String::new() };
                                let resp = resp.on_hover_text(if rel.is_empty() { e.name.clone() } else { format!("{}\n{rel}", e.name) });
                                if resp.clicked() {
                                    let m = resp.ctx.input(|i| i.modifiers);
                                    self.click(shown, i, m);
                                }
                                if resp.double_clicked() {
                                    rq.open = Some(e.clone());
                                }
                                resp.context_menu(|ui| self.item_menu(ui, p, e, shown, searching, actions, rq));
                            }
                        });
                    }
                })
            })
            .inner;
        self.grid_scroll = out.state.clamped_offset().y;
        self.grid_view_h = out.inner_rect.height();
    }

    /// One tile of the grid: the picture (thumbnail or icon) with a sync-state dot, the name on
    /// up to two lines and the size.
    #[allow(clippy::too_many_arguments)]
    fn tile(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, p: &Palette, e: &Entry, sel: bool, focus: bool, size: Option<&SizeSum>) -> egui::Response {
        let (rect, resp) = ui.allocate_exact_size(egui::vec2(TILE_W, TILE_H), Sense::click());
        if !ui.is_rect_visible(rect) {
            return resp;
        }
        let tex = if thumb_ok(e) { self.thumb(ctx, e, THUMB_PX) } else { None };
        let painter = ui.painter();
        let fill = if sel {
            crate::kit::accent_bg(p)
        } else if resp.hovered() {
            p.fg.gamma_multiply(0.06)
        } else {
            Color32::TRANSPARENT
        };
        let stroke = if sel {
            egui::Stroke::new(1.0, p.accent.gamma_multiply(0.55))
        } else if focus {
            egui::Stroke::new(1.0, crate::theme::border2(p))
        } else {
            egui::Stroke::NONE
        };
        painter.rect(rect, 8.0, fill, stroke, egui::StrokeKind::Inside);
        let pic = egui::Rect::from_center_size(egui::pos2(rect.center().x, rect.top() + 10.0 + THUMB_BOX / 2.0), egui::vec2(THUMB_BOX, THUMB_BOX));
        if let Some(t) = &tex {
            let r = fit(t.resolution_vec2(), pic, 4.0);
            painter.image(t.id(), r, egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)), Color32::WHITE);
            painter.rect_stroke(r, 2.0, egui::Stroke::new(1.0, p.border), egui::StrokeKind::Outside);
        } else {
            paint_icon(ui, pic.center(), 48.0, e, p);
        }
        // The sync state: a small dot at the picture's corner.
        let (_, fg, bg) = badge(e.state, p.dark);
        let dot = pic.right_top() + egui::vec2(-2.0, 6.0);
        painter.circle_filled(dot, 9.0, surfaces(p).1);
        painter.circle_filled(dot, 9.0, bg);
        crate::icons::paint(ui, egui::Rect::from_center_size(dot, egui::Vec2::splat(12.0)), state_icon(e.state), 12.0, fg);
        let mut job = egui::text::LayoutJob::single_section(e.name.clone(), egui::TextFormat::simple(egui::FontId::proportional(12.5), p.fg));
        job.wrap = egui::text::TextWrapping { max_width: TILE_W - 12.0, max_rows: 2, break_anywhere: true, overflow_character: Some('…') };
        job.halign = egui::Align::Center;
        let g = painter.layout_job(job);
        // The size under the name, whether that takes one line or two.
        let meta_y = pic.bottom() + 8.0 + g.size().y + 9.0;
        painter.galley(egui::pos2(rect.center().x, pic.bottom() + 8.0), g, p.fg);
        let meta = if e.dir { size.map(size_label).unwrap_or_default() } else { fmt_size(e.size) };
        if !meta.is_empty() {
            painter.text(egui::pos2(rect.center().x, meta_y), egui::Align2::CENTER_CENTER, meta, egui::FontId::proportional(11.0), p.fg3);
        }
        resp
    }

    /// The right-click menu of an item (the selection, when the item is in it).
    #[allow(clippy::too_many_arguments)]
    fn item_menu(&mut self, ui: &mut egui::Ui, p: &Palette, e: &Entry, shown: &[Entry], searching: bool, actions: &mut Vec<Action>, rq: &mut Reqs) {
        if !self.selected.contains(&e.path) {
            self.selected = HashSet::from([e.path.clone()]);
            self.anchor = Some(e.path.clone());
            self.focus = Some(e.path.clone());
        }
        // What is selected and visible, in list order.
        let sel: Vec<PathBuf> = shown.iter().filter(|x| self.selected.contains(&x.path)).map(|x| x.path.clone()).collect();
        let n = if sel.len() > 1 { format!(" ({})", sel.len()) } else { String::new() };
        if ui.button(if e.dir { crate::i18n::t("Mở thư mục") } else { crate::i18n::t("Mở") }).clicked() {
            rq.open = Some(e.clone());
            ui.close();
        }
        if !e.dir && ui.button(crate::i18n::t("Mở bằng…")).on_hover_text(crate::i18n::t("Chọn ứng dụng để mở file này (hộp thoại của Windows)")).clicked() {
            open_with(e.path.clone());
            ui.close();
        }
        if searching && ui.button(crate::i18n::t("Mở thư mục chứa")).clicked() {
            rq.locate = Some(e.path.clone());
            ui.close();
        }
        if ui.button(if e.dir { crate::i18n::t("Mở trong Arke") } else { crate::i18n::t("Mở thư mục chứa trong Arke") }).clicked() {
            actions.push(Action::OpenInArke(e.path.clone()));
            ui.close();
        }
        if e.dir && has_git(&e.path) && ui.button(crate::i18n::t("Mở trong Git")).clicked() {
            actions.push(Action::OpenInGit(e.path.clone()));
            ui.close();
        }
        if e.path.extension().is_some_and(|x| x.eq_ignore_ascii_case("mmd")) && ui.button(crate::i18n::t("Mở trong Mermaid")).clicked() {
            actions.push(Action::OpenInMermaid(e.path.clone()));
            ui.close();
        }
        if ui.button(crate::i18n::t("Mở trong Code")).clicked() {
            actions.push(Action::OpenInCode(e.path.clone()));
            ui.close();
        }
        if ui.button(crate::i18n::t("Mở Terminal tại đây")).clicked() {
            let dir = if e.dir { e.path.clone() } else { e.path.parent().map(|d| d.to_path_buf()).unwrap_or_else(|| e.path.clone()) };
            actions.push(Action::OpenTerminal(dir));
            ui.close();
        }
        if ui.button(crate::i18n::t("Hiện trong Explorer")).clicked() {
            let _ = shell_open(&e.path, true);
            ui.close();
        }
        // Folder size, for the selected folders.
        let dirs: Vec<PathBuf> = shown.iter().filter(|x| x.dir && self.selected.contains(&x.path)).map(|x| x.path.clone()).collect();
        if !dirs.is_empty() {
            if dirs.iter().any(|d| self.size_running(d)) {
                if ui.button(crate::i18n::t("Dừng tính dung lượng")).clicked() {
                    rq.stop_size = true;
                    ui.close();
                }
            } else {
                let dn = if dirs.len() > 1 { format!(" ({})", dirs.len()) } else { String::new() };
                if ui.button(crate::i18n::tf(format!("Tính dung lượng{dn}"))).on_hover_text(crate::i18n::t("Cộng kích thước mọi file trong thư mục, kể cả file chỉ trên mạng (không tải về)")).clicked() {
                    rq.size = Some(dirs);
                    ui.close();
                }
            }
        }
        ui.separator();
        if ui.button(crate::i18n::tf(format!("Luôn giữ trên máy này{n}"))).clicked() {
            rq.pin = Some((sel.clone(), true));
            ui.close();
        }
        if ui.button(crate::i18n::tf(format!("Giải phóng dung lượng{n}"))).clicked() {
            rq.pin = Some((sel.clone(), false));
            ui.close();
        }
        ui.separator();
        if ui.button(crate::i18n::t("Sao chép đường dẫn")).clicked() {
            ui.ctx().copy_text(sel.iter().map(|x| x.display().to_string()).collect::<Vec<_>>().join("\r\n"));
            crate::kit::toast(ui.ctx(), crate::kit::Kind::Info, crate::i18n::tf(format!("Đã sao chép {} đường dẫn", sel.len())));
            ui.close();
        }
        if ui.button(crate::i18n::t("Sao chép tên")).clicked() {
            ui.ctx().copy_text(sel.iter().map(|x| name_of(x)).collect::<Vec<_>>().join("\r\n"));
            crate::kit::toast(ui.ctx(), crate::kit::Kind::Info, crate::i18n::t("Đã sao chép"));
            ui.close();
        }
        ui.separator();
        if ui.button(crate::i18n::tf(format!("Sao chép{n}    Ctrl+C"))).on_hover_text(crate::i18n::t("Sao chép để dán vào thư mục OneDrive khác (Ctrl+V)")).clicked() {
            rq.clip = Some((sel.clone(), false));
            ui.close();
        }
        if ui.button(crate::i18n::tf(format!("Cắt{n}    Ctrl+X"))).on_hover_text(crate::i18n::t("Cắt để chuyển sang thư mục OneDrive khác (Ctrl+V)")).clicked() {
            rq.clip = Some((sel.clone(), true));
            ui.close();
        }
        if let Some(c) = &self.clip {
            let into_dir = e.dir && sel.len() == 1;
            let label = if into_dir { crate::i18n::t("Dán vào thư mục này") } else { crate::i18n::t("Dán vào đây    Ctrl+V") };
            let tip = if c.cut { crate::i18n::tf(format!("Chuyển {} mục đã cắt", c.paths.len())) } else { crate::i18n::tf(format!("Dán {} mục đã sao chép", c.paths.len())) };
            if ui.button(label).on_hover_text(tip).clicked() {
                rq.paste_into = if into_dir { Some(e.path.clone()) } else { self.cwd.clone() };
                ui.close();
            }
        }
        if e.dir {
            let pinned = self.favs.iter().any(|f| eq_ci(f, &e.path));
            if ui.button(if pinned { crate::i18n::t("Bỏ ghim khỏi Truy cập nhanh") } else { crate::i18n::t("Ghim vào Truy cập nhanh") }).clicked() {
                rq.fav = Some(e.path.clone());
                ui.close();
            }
        }
        if ui.button(crate::i18n::t("Đổi tên…    F2")).clicked() {
            self.start_rename(e.path.clone(), e.name.clone());
            ui.close();
        }
        if ui.button(crate::i18n::t("Thuộc tính…    Alt+Enter")).clicked() {
            rq.props = Some(e.path.clone());
            ui.close();
        }
        if !e.dir && e.path.extension().and_then(|x| x.to_str()).is_some_and(|x| matches!(x.to_lowercase().as_str(), "md" | "markdown" | "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "ico" | "svg" | "mmd")) && ui.button(crate::i18n::t("Xem trước trong Code")).clicked() {
            actions.push(Action::OpenInCode(e.path.clone()));
            ui.close();
        }
        if ui.button(crate::i18n::t("Thư mục mới…")).clicked() {
            rq.new_folder = true;
            ui.close();
        }
        ui.separator();
        if ui.button(RichText::new(crate::i18n::tf(format!("Chuyển vào Thùng rác{n}…    Del"))).color(crate::kit::bad_text(p))).clicked() {
            rq.del = Some(sel.clone());
            ui.close();
        }
    }

    /// The details panel: the item the keyboard is on (or the one selected), with a preview of
    /// pictures and text files that are on this device; a summary for several items.
    fn details_ui(&mut self, ui: &mut egui::Ui, p: &Palette, shown: &[Entry], sizes: &HashMap<PathBuf, SizeSum>, rq: &mut Reqs) {
        let t = crate::i18n::t;
        ui.horizontal(|ui| {
            ui.label(RichText::new(t("Chi tiết")).family(crate::theme::semibold()).size(14.0));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if crate::kit::icon_btn(ui, p, "x", t("Đóng")).clicked() {
                    self.details = false;
                    self.save();
                }
            });
        });
        ui.add_space(8.0);
        let picked: Vec<&Entry> = shown.iter().filter(|e| self.selected.contains(&e.path)).collect();
        if picked.len() > 1 {
            let bytes: u64 = picked.iter().map(|e| entry_bytes(e, sizes)).sum();
            let dirs = picked.iter().filter(|e| e.dir).count();
            let cloud = picked.iter().filter(|e| e.state == "cloud").count();
            ui.label(RichText::new(crate::i18n::tf(format!("{} mục đã chọn", picked.len()))).family(crate::theme::semibold()).size(15.0));
            ui.add_space(6.0);
            egui::Grid::new("od-details-many").num_columns(2).spacing([12.0, 6.0]).show(ui, |ui| {
                field(ui, p, t("Kích thước"), fmt_size(bytes));
                field(ui, p, t("Thư mục"), dirs.to_string());
                field(ui, p, t("Chỉ trên mạng"), cloud.to_string());
            });
            if dirs > 0 {
                ui.add_space(6.0);
                ui.add(egui::Label::new(RichText::new(t("Kích thước thư mục chỉ được cộng khi đã tính dung lượng.")).size(11.5).color(p.fg3)).wrap());
            }
            return;
        }
        let cur = self.focus.as_ref().and_then(|f| picked.iter().find(|e| &e.path == f)).or(picked.first()).map(|e| (*e).clone());
        let Some(e) = cur else {
            self.folder_summary_ui(ui, p, shown);
            ui.add_space(24.0);
            ui.vertical_centered(|ui| {
                crate::icons::show(ui, "info", 22.0, p.fg3);
                ui.add_space(4.0);
                ui.label(RichText::new(t("Chọn một mục để xem chi tiết.")).size(12.0).color(p.fg3));
            });
            return;
        };
        let ctx = ui.ctx().clone();
        egui::ScrollArea::vertical().id_salt("od-details-scroll").auto_shrink(false).show(ui, |ui| {
            // Preview box
            let w = ui.available_width();
            let (r, _) = ui.allocate_exact_size(egui::vec2(w, (w * 0.66).clamp(120.0, 260.0)), Sense::hover());
            ui.painter().rect_filled(r, 8.0, p.bg3);
            let tex = if thumb_ok(&e) { self.thumb(&ctx, &e, PREVIEW_PX) } else { None };
            if let Some(tex) = tex {
                let ir = fit(tex.resolution_vec2(), r.shrink(10.0), 1.0);
                ui.painter().image(tex.id(), ir, egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)), Color32::WHITE);
            } else {
                paint_icon(ui, r.center(), 64.0, &e, p);
                if e.state == "cloud" && is_image_ext(&ext_of(&e.path)) {
                    ui.painter().text(egui::pos2(r.center().x, r.bottom() - 14.0), egui::Align2::CENTER_CENTER, t("Chưa có trên máy này: không xem trước"), egui::FontId::proportional(11.0), p.fg3);
                }
            }
            ui.add_space(10.0);
            ui.add(egui::Label::new(RichText::new(&e.name).family(crate::theme::semibold()).size(15.0)).wrap());
            ui.add_space(4.0);
            pill(ui, p, e.state, true);
            ui.add_space(10.0);
            let created = self.created_of(&e.path);
            egui::Grid::new("od-details-grid").num_columns(2).spacing([12.0, 6.0]).show(ui, |ui| {
                if e.dir {
                    ui.label(RichText::new(t("Kích thước")).size(12.0).color(p.fg3));
                    match sizes.get(&e.path) {
                        Some(s) => {
                            ui.horizontal(|ui| {
                                ui.label(RichText::new(size_label(s)).color(p.fg)).on_hover_text(size_tip(s));
                                if !s.done {
                                    ui.add(egui::Spinner::new().size(11.0).color(p.accent));
                                    if ui.link(RichText::new(t("Dừng")).size(12.0).color(p.accent)).clicked() {
                                        rq.stop_size = true;
                                    }
                                }
                            });
                        }
                        None => {
                            if ui.link(RichText::new(t("Tính dung lượng")).color(p.accent)).on_hover_text(t("Cộng kích thước mọi file trong thư mục, kể cả file chỉ trên mạng (không tải về)")).clicked() {
                                rq.size = Some(vec![e.path.clone()]);
                            }
                        }
                    }
                    ui.end_row();
                    if let Some(s) = sizes.get(&e.path) {
                        field(ui, p, t("Nội dung"), crate::i18n::tf(format!("{} file · {} thư mục", s.files, s.dirs)));
                    }
                } else {
                    field(ui, p, t("Kích thước"), crate::i18n::tf(format!("{} ({} byte)", fmt_size(e.size), crate::tb_net::group_digits(e.size.into()))));
                }
                field(ui, p, t("Sửa đổi"), fmt_date(e.mtime));
                if let Some(c) = created {
                    field(ui, p, t("Tạo lúc"), fmt_date(c));
                }
                field(ui, p, t("Đồng bộ"), sync_text(e.state).to_string());
            });
            ui.add_space(10.0);
            ui.label(RichText::new(t("Đường dẫn")).size(12.0).color(p.fg3));
            ui.add(egui::Label::new(RichText::new(e.path.display().to_string()).size(12.0).color(p.fg2)).wrap());
            if !e.dir {
                if let Some(text) = self.text_preview(&e) {
                    ui.add_space(10.0);
                    ui.label(RichText::new(t("Xem trước")).size(12.0).color(p.fg3));
                    egui::Frame::new().fill(p.bg3).corner_radius(6).inner_margin(8).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        egui::ScrollArea::both().id_salt("od-details-text").max_height(260.0).show(ui, |ui| {
                            ui.add(egui::Label::new(RichText::new(text).monospace().size(11.5).color(p.fg)).extend());
                        });
                    });
                }
            }
            ui.add_space(12.0);
            ui.horizontal_wrapped(|ui| {
                if crate::kit::btn(ui, p, "external", if e.dir { t("Mở thư mục") } else { t("Mở") }).clicked() {
                    rq.open = Some(e.clone());
                }
                if crate::kit::btn(ui, p, "copy", t("Sao chép đường dẫn")).clicked() {
                    ui.ctx().copy_text(e.path.display().to_string());
                    crate::kit::toast(ui.ctx(), crate::kit::Kind::Info, crate::i18n::tf(format!("Đã sao chép {} đường dẫn", 1)));
                }
                if crate::kit::btn(ui, p, "folder", t("Hiện trong Explorer")).clicked() {
                    let _ = shell_open(&e.path, true);
                }
            });
        });
    }

    /// Keys for the list while no text field, dialog or menu has the keyboard: arrows, Page Up /
    /// Down, Home / End (Shift extends, Ctrl moves without selecting), Enter, Delete, Esc,
    /// Ctrl+A, Ctrl+Space, Ctrl+Shift+C, Ctrl+F, Backspace / Alt+↑, Alt+← / Alt+→, and typing
    /// the start of a name to jump to it.
    fn keys(&mut self, ui: &egui::Ui, shown: &[Entry], actions: &mut Vec<Action>) {
        use egui::Key;
        let ctx = ui.ctx().clone();
        let (m, now) = ui.input(|i| (i.modifiers, i.time));
        let key = |k: Key| ui.input(|i| i.key_pressed(k));
        if m.alt {
            if key(Key::ArrowLeft) {
                self.history(false);
            } else if key(Key::ArrowRight) {
                self.history(true);
            } else if key(Key::ArrowUp) {
                self.up();
            } else if key(Key::Enter) {
                // As Explorer: the item the keyboard is on, else the first selected, else this folder.
                let one = self.focus.clone().filter(|f| self.selected.contains(f)).or_else(|| shown.iter().find(|e| self.selected.contains(&e.path)).map(|e| e.path.clone())).or_else(|| self.cwd.clone());
                if let Some(path) = one {
                    properties(&ctx, &path);
                }
            }
            return;
        }
        // Copy / cut / paste: egui turns Ctrl+C / Ctrl+X / Ctrl+V into these events (Ctrl+V only
        // when the system clipboard holds something; Ctrl+C / X put the paths there).
        let (copy, cut, paste) = ui.input(|i| {
            let mut r = (false, false, None::<String>);
            for e in &i.events {
                match e {
                    egui::Event::Copy => r.0 = true,
                    egui::Event::Cut => r.1 = true,
                    egui::Event::Paste(t) => r.2 = Some(t.clone()),
                    egui::Event::PasteImage(_) => r.2 = Some(String::new()),
                    _ => {}
                }
            }
            r
        });
        if copy || cut {
            let paths: Vec<PathBuf> = shown.iter().filter(|e| self.selected.contains(&e.path)).map(|e| e.path.clone()).collect();
            self.set_clip(&ctx, paths, cut);
            return;
        }
        if let Some(text) = paste {
            if let Some(dest) = self.cwd.clone() {
                self.paste(&ctx, dest, Some(&text));
            }
            return;
        }
        if key(Key::Backspace) {
            if !self.typed.is_empty() && now - self.typed_at < 1.0 {
                // A correction while typing a name (Gõ Việt sends one before a toned letter).
                self.typed.pop();
                self.typed_at = now;
                self.refine = true;
            } else {
                self.up();
                return;
            }
        }
        let cur = self.focus.as_ref().and_then(|f| shown.iter().position(|e| &e.path == f));
        // In the grid ← → move by one tile and ↑ ↓ by a row; Page Up / Down by the rows in view.
        let moves = if self.view == View::Grid {
            let c = self.cols.max(1);
            vec![(Key::ArrowLeft, Move::Up, 1), (Key::ArrowRight, Move::Down, 1), (Key::ArrowUp, Move::PageUp, c), (Key::ArrowDown, Move::PageDown, c), (Key::PageUp, Move::PageUp, c * self.page), (Key::PageDown, Move::PageDown, c * self.page), (Key::Home, Move::Home, 1), (Key::End, Move::End, 1)]
        } else {
            vec![(Key::ArrowUp, Move::Up, 1), (Key::ArrowDown, Move::Down, 1), (Key::PageUp, Move::PageUp, self.page), (Key::PageDown, Move::PageDown, self.page), (Key::Home, Move::Home, 1), (Key::End, Move::End, 1)]
        };
        if let Some((mv, by)) = moves.iter().find(|(k, _, _)| key(*k)).map(|(_, mv, by)| (*mv, *by)) {
            let Some(i) = step(cur, shown.len(), mv, by) else { return };
            let path = shown[i].path.clone();
            if m.shift {
                let a = self.anchor.as_ref().and_then(|a| shown.iter().position(|e| &e.path == a)).or(cur).unwrap_or(i);
                self.selected = shown[a.min(i)..=a.max(i)].iter().map(|e| e.path.clone()).collect();
                self.anchor = Some(shown[a].path.clone());
            } else if !m.command {
                self.selected = HashSet::from([path.clone()]);
                self.anchor = Some(path.clone());
            }
            self.focus = Some(path);
            self.reveal = true;
            return;
        }
        let picked: Vec<&Entry> = shown.iter().filter(|e| self.selected.contains(&e.path)).collect();
        if m.command {
            if m.shift && key(Key::N) {
                // New folder, as Ctrl+Shift+N in Explorer.
                self.start_new_folder();
            } else if key(Key::A) {
                self.selected = shown.iter().map(|e| e.path.clone()).collect();
            } else if key(Key::Space) {
                if let Some(f) = self.focus.clone() {
                    if !self.selected.remove(&f) {
                        self.selected.insert(f.clone());
                    }
                    self.anchor = Some(f);
                }
            } else if m.shift && key(Key::C) && !picked.is_empty() {
                // Copy as path, as Ctrl+Shift+C in Explorer.
                ctx.copy_text(picked.iter().map(|e| e.path.display().to_string()).collect::<Vec<_>>().join("\r\n"));
                crate::kit::toast(&ctx, crate::kit::Kind::Info, crate::i18n::tf(format!("Đã sao chép {} đường dẫn", picked.len())));
            } else if key(Key::F) {
                ctx.memory_mut(|mem| mem.request_focus(filter_id()));
            } else if !m.shift && key(Key::L) {
                // Go to a path, as Ctrl+L (the address bar) in Explorer.
                self.start_goto();
            }
            return;
        }
        if key(Key::Enter) {
            let picked: Vec<Entry> = picked.into_iter().cloned().collect();
            match picked.as_slice() {
                [] => {}
                [one] => self.open(one, actions),
                // Several: the files, as Explorer does (a folder would replace the view).
                many => {
                    for e in many.iter().filter(|e| !e.dir).take(20) {
                        self.open(e, actions);
                    }
                }
            }
            return;
        }
        if key(Key::Delete) && !m.shift {
            let paths: Vec<PathBuf> = picked.iter().map(|e| e.path.clone()).collect();
            self.ask_delete(paths);
            return;
        }
        if key(Key::Escape) {
            if self.search.is_some() {
                self.search = None;
            } else if !self.selected.is_empty() {
                self.selected.clear();
                self.anchor = None;
            } else if self.clip.as_ref().is_some_and(|c| c.cut) {
                // As in Explorer: Esc ends a cut (the items are no longer dimmed).
                self.clip = None;
                crate::kit::toast(&ctx, crate::kit::Kind::Info, crate::i18n::t("Đã huỷ cắt"));
            } else {
                self.filter.clear();
            }
            return;
        }
        // Type-to-jump.
        let text: String = ui.input(|i| i.events.iter().filter_map(|e| if let egui::Event::Text(t) = e { Some(t.as_str()) } else { None }).collect());
        if text.is_empty() {
            return;
        }
        if now - self.typed_at > 1.0 {
            self.typed.clear();
            self.refine = false;
        }
        if self.typed.is_empty() && text.trim().is_empty() {
            return;
        }
        self.typed.push_str(&text);
        self.typed_at = now;
        let names: Vec<String> = shown.iter().map(|e| fold(&e.name)).collect();
        let refine = std::mem::take(&mut self.refine);
        if let Some(i) = jump(&names, &fold(&self.typed), cur, refine) {
            self.select_one(shown[i].path.clone());
        }
    }

    /// The folder's items (or the search results) the filter text keeps, before the kind filter.
    fn text_filtered(&self) -> impl Iterator<Item = &Entry> {
        // Search results are already matched; the folder is filtered by every word, marks ignored.
        let (src, w) = match &self.search {
            Some(s) => (&s.found, vec![]),
            None => (&self.items, words(&self.filter)),
        };
        src.iter().filter(move |e| w.is_empty() || matches_words(&fold(&e.name), &w))
    }

    /// Something would be shown without the kind filter.
    fn any_without_kind(&self) -> bool {
        self.text_filtered().next().is_some()
    }

    fn sorted_filtered(&self) -> Vec<Entry> {
        let (kind, sync) = (self.kind, self.sync);
        let mut v: Vec<Entry> = self.text_filtered().filter(|e| kind_matches(kind, e) && sync_matches(sync, e)).cloned().collect();
        let (k, asc) = self.sort;
        // Folders sort by the size worked out for them, if any.
        let sizes = if k == SortKey::Size { self.size_snapshot() } else { HashMap::new() };
        v.sort_by(|a, b| cmp_entries(a, b, k, asc, &sizes));
        v
    }

    /// Searches the current folder and every folder under it for the filter text, on its own
    /// thread; results come in while it runs.
    fn start_search(&mut self, ctx: &egui::Context) {
        let w = words(&self.filter);
        let Some(root) = self.cwd.clone() else { return };
        if w.is_empty() {
            return;
        }
        let cancel = Arc::new(AtomicBool::new(false));
        let shared = Arc::new(Mutex::new(Found::default()));
        let (c, s, cx) = (cancel.clone(), shared.clone(), ctx.clone());
        std::thread::spawn(move || {
            // A panic in the walk still ends the search (no spinner, no repaints forever).
            let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| walk(root, &w, &c, &s, &cx)));
            if r.is_err() {
                let mut g = s.lock().unwrap_or_else(|e| e.into_inner());
                g.progress.done = true;
                g.progress.stopped = true;
                cx.request_repaint();
            }
        });
        self.search = Some(Search { query: self.filter.clone(), cancel, shared, found: vec![], seen: 0, progress: Progress::default() });
        self.selected.clear();
        self.focus = None;
        self.anchor = None;
    }

    fn poll_search(&mut self, ctx: &egui::Context) {
        if self.search.as_ref().is_some_and(|s| s.query != self.filter) {
            // The text changed: back to filtering this folder.
            self.search = None;
        }
        let Some(s) = self.search.as_mut() else { return };
        {
            // A poisoned lock (the walk panicked) still holds what was found and "done".
            let g = s.shared.lock().unwrap_or_else(|e| e.into_inner());
            if g.items.len() > s.seen {
                s.found.extend_from_slice(&g.items[s.seen..]);
                s.seen = g.items.len();
            }
            s.progress = g.progress;
        }
        if !s.progress.done {
            ctx.request_repaint_after(std::time::Duration::from_millis(150));
        }
    }

    /// Asks before moving `paths` to the Recycle Bin: only items inside a OneDrive folder, never
    /// a OneDrive folder itself, and one move at a time.
    fn ask_delete(&mut self, paths: Vec<PathBuf>) {
        if self.deleting.is_some() {
            return;
        }
        let paths: Vec<PathBuf> = paths.into_iter().filter(|p| self.roots.iter().any(|(_, r)| inside(p, r))).collect();
        // From search results: an item goes with its folder (on its own Windows would no longer
        // find it, and stop there).
        let paths = outermost(paths);
        if !paths.is_empty() {
            self.confirm_delete = Some(paths);
        }
    }

    /// "Move to the Recycle Bin?" for the items in `confirm_delete`.
    fn delete_ui(&mut self, ctx: &egui::Context, p: &Palette) {
        let Some(paths) = self.confirm_delete.as_ref() else { return };
        let mut ok = false;
        let mut cancel = false;
        egui::Modal::new(egui::Id::NULL.with("od-delete"))
            .frame(egui::Frame::new().fill(p.bg2).stroke(egui::Stroke::new(1.0, p.border)).corner_radius(10).inner_margin(18))
            .show(ctx, |ui| {
                ui.set_width(modal_w(ctx, 420.0));
                ui.horizontal(|ui| {
                    crate::icons::show(ui, "trash", 18.0, crate::kit::bad_text(p));
                    let title = match paths.as_slice() {
                        [one] => crate::i18n::tf(format!("Chuyển “{}” vào Thùng rác?", name_of(one))),
                        many => crate::i18n::tf(format!("Chuyển {} mục vào Thùng rác?", many.len())),
                    };
                    ui.add(egui::Label::new(RichText::new(title).family(crate::theme::semibold()).size(15.0)).wrap());
                });
                if paths.len() > 1 {
                    ui.add_space(6.0);
                    for q in paths.iter().take(6) {
                        ui.add(egui::Label::new(RichText::new(format!("•  {}", name_of(q))).color(p.fg2)).truncate());
                    }
                    if paths.len() > 6 {
                        ui.label(RichText::new(crate::i18n::tf(format!("… và {} mục khác", paths.len() - 6))).color(p.fg3));
                    }
                }
                ui.add_space(8.0);
                ui.add(egui::Label::new(RichText::new(crate::i18n::t("Khôi phục được từ Thùng rác của Windows. OneDrive cũng xoá bản trên mạng và trên các máy khác; bản đó vẫn khôi phục được từ Thùng rác của OneDrive trên web.")).size(12.5).color(p.fg2)).wrap());
                ui.add_space(12.0);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if crate::kit::danger_btn(ui, p, "trash", crate::i18n::t("Chuyển vào Thùng rác")).clicked() {
                        ok = true;
                    }
                    if crate::kit::btn(ui, p, "", crate::i18n::t("Huỷ")).clicked() {
                        cancel = true;
                    }
                });
                if ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) {
                    cancel = true;
                }
                if ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Enter)) {
                    ok = true;
                }
            });
        if cancel {
            self.confirm_delete = None;
        } else if ok {
            let paths = self.confirm_delete.take().unwrap_or_default();
            let (tx, rx) = std::sync::mpsc::channel();
            let cx = ctx.clone();
            // The shell blocks while it works (and may show its progress or a warning).
            std::thread::spawn(move || {
                let r = if shot_run() { Err(crate::i18n::t("Không ghi trong chế độ chụp màn hình.").to_string()) } else { recycle(&paths) };
                let _ = tx.send((paths.len(), r));
                cx.request_repaint();
            });
            self.deleting = Some(rx);
        }
    }

    /// Picks up the result of the Recycle Bin move.
    fn poll_delete(&mut self, ctx: &egui::Context) {
        let Some(rx) = self.deleting.as_ref() else { return };
        let (n, r) = match rx.try_recv() {
            Ok(res) => res,
            Err(std::sync::mpsc::TryRecvError::Empty) => {
                ctx.request_repaint_after(std::time::Duration::from_millis(250));
                return;
            }
            Err(std::sync::mpsc::TryRecvError::Disconnected) => (0, Err(crate::i18n::t("Không chuyển được vào Thùng rác.").to_string())),
        };
        self.deleting = None;
        match r {
            Ok(()) => crate::kit::toast(ctx, crate::kit::Kind::Ok, crate::i18n::tf(format!("Đã chuyển {n} mục vào Thùng rác"))),
            Err(e) => crate::kit::toast(ctx, crate::kit::Kind::Error, e),
        }
        self.reload();
    }
}

/// Page and card colours: the toolbar and the table card sit above the page (lighter or equal)
/// in light and dark themes alike.
fn surfaces(p: &Palette) -> (Color32, Color32) {
    if p.dark { (p.bg, p.bg2) } else { (p.bg2, p.bg) }
}

/// A dialog's width: `want`, narrower in a small window so it never runs off the screen.
fn modal_w(ctx: &egui::Context, want: f32) -> f32 {
    want.min(ctx.content_rect().width() - 80.0).max(240.0)
}

/// A Files On-Demand state pill: a 20 px tinted capsule with the state's icon and name, centred
/// in its row; the icon alone (the name on hover) when not `full`.
fn pill(ui: &mut egui::Ui, p: &Palette, state: &str, full: bool) -> egui::Response {
    let (txt, fg, bg) = badge(state, p.dark);
    let g = full.then(|| ui.painter().layout_no_wrap(state_name(txt).to_string(), egui::FontId::proportional(12.0), fg));
    let w = g.as_ref().map_or(28.0, |g| g.size().x + 36.0);
    let (r, resp) = ui.allocate_exact_size(egui::vec2(w, 20.0), Sense::hover());
    // On the card's colour first: the tint alone faded into a selected row.
    ui.painter().rect_filled(r, 10.0, surfaces(p).1);
    ui.painter().rect_filled(r, 10.0, bg);
    let ix = if full { r.left() + 15.0 } else { r.center().x };
    crate::icons::paint(ui, egui::Rect::from_center_size(egui::pos2(ix, r.center().y), egui::Vec2::splat(13.0)), state_icon(state), 13.0, fg);
    match g {
        Some(g) => {
            ui.painter().galley(egui::pos2(r.left() + 26.0, r.center().y - g.size().y / 2.0), g, fg);
            resp
        }
        None => resp.on_hover_text(state_name(txt)),
    }
}

/// The sync state's icon.
fn state_icon(state: &str) -> &'static str {
    match state {
        "cloud" => "cloud",
        "pinned" => "pin",
        _ => "check",
    }
}

/// A badge text without the glyph it starts with (an icon is drawn instead).
fn state_name(badge: &str) -> &str {
    badge.trim_start_matches(['☁', '●', '✓', ' '])
}

/// A column header: an icon or a label, and a chevron when the list is sorted by it (before the
/// label in a right-aligned column, so the label stays over its numbers).
fn head_cell(ui: &mut egui::Ui, p: &Palette, icon: &str, label: &str, sorted: Option<bool>, right: bool) -> egui::Response {
    let g = ui.painter().layout_no_wrap(label.to_string(), egui::FontId::new(13.0, crate::theme::semibold()), Color32::PLACEHOLDER);
    let main = if icon.is_empty() { g.size().x } else { 16.0 };
    let gap = if sorted.is_some() && main > 0.0 { 4.0 } else { 0.0 };
    let mark = if sorted.is_some() { 13.0 } else { 0.0 };
    let (r, resp) = ui.allocate_exact_size(egui::vec2((main + gap + mark).max(16.0), 24.0), Sense::click());
    let fg = if resp.hovered() { p.fg } else if icon == "sort" { p.fg3 } else { p.fg2 };
    let (x, mark_x) = if right { (r.right() - main, r.left()) } else { (r.left(), r.left() + main + gap) };
    if icon.is_empty() {
        ui.painter().galley(egui::pos2(x, r.center().y - g.size().y / 2.0), g, fg);
    } else {
        crate::icons::paint(ui, egui::Rect::from_center_size(egui::pos2(x + 8.0, r.center().y), egui::Vec2::splat(15.0)), icon, 15.0, fg);
    }
    if let Some(asc) = sorted {
        crate::icons::paint(ui, egui::Rect::from_center_size(egui::pos2(mark_x + 6.5, r.center().y), egui::Vec2::splat(13.0)), if asc { "chevron-up" } else { "chevron-down" }, 13.0, p.accent);
    }
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, label));
    resp
}

/// What the sync state means, for the details panel.
fn sync_text(state: &str) -> &'static str {
    match state {
        "cloud" => crate::i18n::t("Chỉ trên mạng: mở file sẽ tải về máy này."),
        "pinned" => crate::i18n::t("Luôn giữ trên máy này, kể cả khi thiếu chỗ."),
        _ => crate::i18n::t("Có trên máy này; OneDrive có thể giải phóng khi thiếu chỗ."),
    }
}

/// The OneDrive blue, lighter on dark themes.
fn brand_blue(p: &Palette) -> Color32 {
    if p.dark { Color32::from_rgb(0x4c, 0xa4, 0xf0) } else { Color32::from_rgb(0x0f, 0x6c, 0xbd) }
}

/// The folder icon's amber, a light/dark pair as in Code, nudged toward the text colour where a
/// theme still needs it, so the icon keeps 3:1 (non-text contrast) on both the page and the card.
fn folder_color(p: &Palette) -> Color32 {
    let base = if p.dark { Color32::from_rgb(0xdc, 0xb6, 0x4f) } else { Color32::from_rgb(0xc0, 0x8a, 0x10) };
    let (page, card) = surfaces(p);
    crate::theme::readable(crate::theme::readable(base, page, p.fg, 3.0), card, p.fg, 3.0)
}

/// The colour of a success message, readable on light and dark pages.
fn ok_green(p: &Palette) -> Color32 {
    if p.dark { Color32::from_rgb(0x7e, 0xe2, 0xa0) } else { Color32::from_rgb(0x1f, 0x7a, 0x45) }
}

/// A label / value row of a details grid.
fn field(ui: &mut egui::Ui, p: &Palette, label: &str, value: String) {
    ui.label(RichText::new(label).size(12.0).color(p.fg3));
    ui.add(egui::Label::new(RichText::new(value).color(p.fg)).wrap());
    ui.end_row();
}

/// The toolbar for a tab `w` wide: (the "open elsewhere" buttons as icons only, those buttons on
/// a second row).
fn toolbar_mode(w: f32) -> (bool, bool) {
    if w >= 1600.0 {
        (false, false)
    } else if w >= 1240.0 {
        (true, false)
    } else {
        (w < 960.0, true)
    }
}

/// The first of `n` breadcrumb folders shown in `width` (about 110 px each); the ones
/// before fold into "…". At least the last one stays.
fn crumb_start(n: usize, width: f32) -> usize {
    let keep = (((width - 140.0) / 110.0).floor().max(1.0) as usize).min(8);
    n.saturating_sub(keep)
}

/// Tiles in a grid row `w` wide.
fn grid_cols(w: f32, gap: f32) -> usize {
    (((w + gap) / (TILE_W + gap)).floor() as usize).max(1)
}

/// The scroll offset that brings grid row `row` into view (`None`: it already is).
fn reveal_offset(row: usize, stride: f32, tile_h: f32, scroll: f32, view_h: f32) -> Option<f32> {
    let top = row as f32 * stride;
    if top < scroll {
        Some(top)
    } else if view_h > 0.0 && top + tile_h > scroll + view_h {
        Some(top + tile_h - view_h)
    } else {
        None
    }
}

/// A picture `size` fitted in `r`, centred, keeping its shape, enlarged at most `max_scale`.
fn fit(size: egui::Vec2, r: egui::Rect, max_scale: f32) -> egui::Rect {
    if size.x <= 0.0 || size.y <= 0.0 {
        return egui::Rect::from_center_size(r.center(), egui::Vec2::ZERO);
    }
    let s = (r.width() / size.x).min(r.height() / size.y).min(max_scale);
    egui::Rect::from_center_size(r.center(), size * s)
}

/// An item's size in bytes: a file's own, a folder's as worked out (0 when not).
fn entry_bytes(e: &Entry, sizes: &HashMap<PathBuf, SizeSum>) -> u64 {
    if e.dir { sizes.get(&e.path).map_or(0, |s| s.bytes) } else { e.size }
}

/// A folder size as shown: "≥" when it is only a lower bound (stopped, or with folders not on
/// this device or not readable).
fn size_label(s: &SizeSum) -> String {
    let partial = s.done && (s.stopped || s.skipped > 0 || s.errors > 0);
    if partial { format!("≥ {}", fmt_size(s.bytes)) } else { fmt_size(s.bytes) }
}

fn size_tip(s: &SizeSum) -> String {
    let mut t = crate::i18n::tf(format!("{} file · {} thư mục · {} chỉ trên mạng (không tải về)", s.files, s.dirs, fmt_size(s.cloud_bytes)));
    if s.skipped > 0 {
        t += &crate::i18n::tf(format!(" · bỏ qua {} thư mục chưa có trên máy", s.skipped));
    }
    if s.errors > 0 {
        t += &crate::i18n::tf(format!(" · {} thư mục không đọc được", s.errors));
    }
    if s.stopped {
        t += crate::i18n::t(" · đã dừng");
    }
    t
}

fn ext_of(p: &Path) -> String {
    p.extension().and_then(|x| x.to_str()).unwrap_or("").to_ascii_lowercase()
}

fn is_image_ext(ext: &str) -> bool {
    matches!(ext, "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp")
}

/// A picture that can get a thumbnail: on this device (as listed) and not too large.
fn thumb_ok(e: &Entry) -> bool {
    !e.dir && e.state != "cloud" && e.size > 0 && e.size <= THUMB_MAX_BYTES && is_image_ext(&ext_of(&e.path))
}

/// Files On-Demand attributes of a file whose contents are on this device: reading it fetches
/// nothing.
fn attrs_on_device(attrs: u32) -> bool {
    const OFFLINE: u32 = 0x1000;
    const RECALL_ON_OPEN: u32 = 0x40000;
    const RECALL_ON_DATA_ACCESS: u32 = 0x400000;
    attrs & (OFFLINE | RECALL_ON_OPEN | RECALL_ON_DATA_ACCESS) == 0
}

/// The file's contents are on this device, checked again just before reading them.
fn on_device(path: &Path) -> bool {
    if demo::on() {
        return demo::find(path).is_some_and(|e| !e.dir && e.state != "cloud");
    }
    let Ok(m) = path.symlink_metadata() else { return false };
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        m.is_file() && attrs_on_device(m.file_attributes())
    }
    #[cfg(not(windows))]
    {
        m.is_file()
    }
}

/// A thumbnail at most `px` square, for a picture on this device (never one online only).
fn decode_thumb(path: &Path, px: u32) -> Option<egui::ColorImage> {
    if !on_device(path) {
        return None;
    }
    if demo::on() {
        return Some(demo::picture(px));
    }
    let img = image::ImageReader::open(path).ok()?.with_guessed_format().ok()?.decode().ok()?;
    let t = img.thumbnail(px, px).to_rgba8();
    Some(egui::ColorImage::from_rgba_unmultiplied([t.width() as usize, t.height() as usize], t.as_raw()))
}

/// The start of a text file on this device (`None`: online only, unreadable or binary), cut at
/// the last whole line.
fn read_head(path: &Path, n: usize) -> Option<String> {
    use std::io::Read;
    if !on_device(path) {
        return None;
    }
    if demo::on() {
        return Some(demo::TEXT.to_string());
    }
    let mut buf = Vec::with_capacity(n);
    std::fs::File::open(path).ok()?.take(n as u64).read_to_end(&mut buf).ok()?;
    text_head(&buf, n)
}

/// `buf` (read up to `n` bytes) as text: `None` when binary; cut at the last line break when
/// the file goes on.
fn text_head(buf: &[u8], n: usize) -> Option<String> {
    if buf.contains(&0) {
        return None;
    }
    let mut end = buf.len();
    if buf.len() >= n {
        if let Some(i) = buf.iter().rposition(|&b| b == b'\n') {
            end = i;
        }
    }
    // Cut at the limit inside a character (a long line): drop the partial character, not "�".
    if end == buf.len() && buf.len() >= n {
        if let Err(e) = std::str::from_utf8(&buf[..end]) {
            if e.error_len().is_none() {
                end = e.valid_up_to();
            }
        }
    }
    let s = String::from_utf8_lossy(&buf[..end]);
    Some(s.trim_start_matches('\u{feff}').trim_end().to_string())
}

/// Adds up the size of folder `start` and everything under it, listing folders with `list`.
/// Files count by their reported size (online-only ones too: nothing is read or downloaded);
/// folders whose contents are not on this device are left out and counted in `skipped`.
/// `report` gets the running total after each folder; stops when `cancel` is set.
fn sum_tree(start: Node, list: &mut dyn FnMut(&Path) -> std::io::Result<Vec<Node>>, cancel: &AtomicBool, report: &mut dyn FnMut(&SizeSum)) -> SizeSum {
    let mut s = SizeSum::default();
    let mut stack = Vec::new();
    if start.unpopulated {
        s.skipped += 1;
    } else {
        stack.push(start.path);
    }
    while let Some(dir) = stack.pop() {
        if cancel.load(Ordering::Relaxed) {
            s.stopped = true;
            break;
        }
        match list(&dir) {
            Ok(nodes) => {
                for n in nodes {
                    if n.dir {
                        s.dirs += 1;
                        if n.unpopulated {
                            s.skipped += 1;
                        } else {
                            stack.push(n.path);
                        }
                    } else {
                        s.files += 1;
                        s.bytes += n.size;
                        if n.cloud {
                            s.cloud_bytes += n.size;
                        }
                    }
                }
            }
            Err(_) => s.errors += 1,
        }
        report(&s);
    }
    s.done = true;
    s
}

/// A folder's items for the size walk: names and attributes only. Links and junctions are not
/// followed (they list as files of size 0).
fn list_nodes(dir: &Path) -> std::io::Result<Vec<Node>> {
    Ok(list_dir(dir)?
        .into_iter()
        .map(|e| Node { unpopulated: e.dir && unpopulated(&e.path), cloud: e.state == "cloud", dir: e.dir, size: e.size, path: e.path })
        .collect())
}

/// The full date and time ("" when unknown: 0, or past what a date can hold).
fn fmt_date(secs: u64) -> String {
    use chrono::{Local, TimeZone};
    if secs == 0 {
        return String::new();
    }
    // A time past what a date can hold (a broken attribute) shows nothing, not 1969.
    let Ok(secs) = i64::try_from(secs) else { return String::new() };
    Local.timestamp_opt(secs, 0).single().map(|t| t.format("%d/%m/%Y %H:%M").to_string()).unwrap_or_default()
}

fn badge(state: &str, dark: bool) -> (&'static str, Color32, Color32) {
    match (state, dark) {
        ("cloud", false) => (crate::i18n::t("☁ Chỉ trên mạng"), Color32::from_rgb(0x2b, 0x6c, 0xb0), Color32::from_rgba_unmultiplied(49, 130, 206, 30)),
        ("cloud", true) => (crate::i18n::t("☁ Chỉ trên mạng"), Color32::from_rgb(0x8c, 0xc4, 0xff), Color32::from_rgba_unmultiplied(88, 166, 255, 40)),
        // A deeper tint than "on this device": same family, stronger.
        ("pinned", false) => (crate::i18n::t("● Luôn giữ trên máy này"), Color32::from_rgb(0x11, 0x63, 0x29), Color32::from_rgba_unmultiplied(46, 160, 67, 70)),
        ("pinned", true) => (crate::i18n::t("● Luôn giữ trên máy này"), Color32::from_rgb(0xa8, 0xf0, 0xbc), Color32::from_rgba_unmultiplied(63, 185, 80, 85)),
        (_, false) => (crate::i18n::t("✓ Có trên máy này"), Color32::from_rgb(0x1f, 0x7a, 0x45), Color32::from_rgba_unmultiplied(46, 160, 67, 30)),
        (_, true) => (crate::i18n::t("✓ Có trên máy này"), Color32::from_rgb(0x7e, 0xe2, 0xa0), Color32::from_rgba_unmultiplied(63, 185, 80, 40)),
    }
}

/// An item's line icon and its colour, by type (readable on the page and the card).
fn icon(e: &Entry, p: &Palette) -> (&'static str, Color32) {
    if e.dir {
        return ("folder", folder_color(p));
    }
    let (name, rgb) = match ext_of(&e.path).as_str() {
        "pdf" => ("file", 0xd1_3b_3b),
        "doc" | "docx" | "odt" | "rtf" => ("file", 0x2b_7c_d3),
        "xls" | "xlsx" | "xlsm" | "csv" | "ods" => ("table", 0x1f_9d_57),
        "ppt" | "pptx" | "odp" => ("file", 0xd3_5a_30),
        _ => match kind_of(e) {
            Kind::Archive => ("stash", 0x9a_7b_3c),
            Kind::Image => ("image", 0x8e_5b_d0),
            Kind::Media => ("play", 0xc2_47_8f),
            Kind::Code => ("code", 0x0e_8f_9c),
            _ => ("file", 0x6b_8a_b8),
        },
    };
    let c = Color32::from_rgb((rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8);
    let (page, card) = surfaces(p);
    (name, crate::theme::readable_on(c, &[page, card], p.fg, 3.0))
}

/// Draws `e`'s icon `size` px square around `c`; folders and pages lightly filled, so the two
/// tell apart at a glance.
fn paint_icon(ui: &egui::Ui, c: egui::Pos2, size: f32, e: &Entry, p: &Palette) {
    let (name, color) = icon(e, p);
    let u = size / 24.0;
    let at = |x: f32, y: f32| c + egui::vec2((x - 12.0) * u, (y - 12.0) * u);
    let part = |a: egui::Pos2, b: egui::Pos2| {
        ui.painter().rect_filled(egui::Rect::from_two_pos(a, b), 0.0, color.gamma_multiply(if e.dir { 0.35 } else { 0.12 }));
    };
    match name {
        "folder" => {
            part(at(3.0, 6.0), at(10.0, 8.0));
            part(at(3.0, 8.0), at(21.0, 19.0));
        }
        "file" => {
            part(at(6.0, 3.0), at(14.0, 7.0));
            part(at(6.0, 7.0), at(18.0, 21.0));
        }
        _ => {}
    }
    crate::icons::paint(ui, egui::Rect::from_center_size(c, egui::Vec2::splat(size)), name, size, color);
}

pub fn fmt_size(n: u64) -> String {
    const U: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut v = n as f64;
    let mut i = 0;
    while v >= 1024.0 && i < U.len() - 1 {
        v /= 1024.0;
        i += 1;
    }
    if i == 0 { format!("{n} B") } else { format!("{v:.1} {}", U[i]) }
}

fn fmt_time(secs: u64) -> String {
    fmt_time_at(secs, chrono::Local::now())
}

/// A modified time as the list shows it, by calendar day (23:00 yesterday is "Hôm qua", not
/// "Hôm nay"); a time in the future, or a week or more ago, as the full date; "" when unknown
/// (0: the file system gave none, not 1970).
fn fmt_time_at(secs: u64, now: chrono::DateTime<chrono::Local>) -> String {
    use chrono::{Local, TimeZone};
    if secs == 0 {
        return String::new();
    }
    let Some(t) = Local.timestamp_opt(secs.min(i64::MAX as u64) as i64, 0).single() else { return String::new() };
    let days = (now.date_naive() - t.date_naive()).num_days();
    match days {
        0 if t <= now + chrono::Duration::minutes(5) => t.format(crate::i18n::t("Hôm nay %H:%M")).to_string(),
        1 => t.format(crate::i18n::t("Hôm qua %H:%M")).to_string(),
        2..=6 => crate::i18n::tf(format!("{days} ngày trước")),
        _ => t.format("%d/%m/%Y %H:%M").to_string(),
    }
}

/// The same path as Windows sees it: case ignored (Vietnamese letters too, as `inside` does),
/// `/` as `\`, a trailing `\` ignored.
fn eq_ci(a: &Path, b: &Path) -> bool {
    if a.as_os_str().eq_ignore_ascii_case(b.as_os_str()) {
        return true;
    }
    path_key(a).trim_end_matches('\\') == path_key(b).trim_end_matches('\\')
}

/// A path as Windows compares it: capitals, `/` as `\`. Not `to_lowercase`, which makes one name
/// of ß and ẞ, of K and the Kelvin sign, of Ω and the Ohm sign: those are different files.
fn path_key(p: &Path) -> String {
    p.to_string_lossy()
        .chars()
        .map(|c| match c {
            '/' => '\\',
            _ if c.is_ascii() => c.to_ascii_uppercase(),
            _ => {
                let mut up = c.to_uppercase();
                match (up.next(), up.next()) {
                    // Only a real pair (đ / Đ), one letter each way.
                    (Some(u), None) if u.to_lowercase().eq([c]) => u,
                    _ => c,
                }
            }
        })
        .collect()
}

/// Renames `old` to `new` and never replaces anything (`std::fs::rename` does): another item of
/// that name is an AlreadyExists error, decided by Windows itself in one step. A change of case
/// only is the same item and goes through.
#[cfg(windows)]
fn rename_new(old: &Path, new: &Path) -> std::io::Result<()> {
    use windows::Win32::Storage::FileSystem::{MoveFileExW, MOVE_FILE_FLAGS};
    // Past MAX_PATH only the \\?\ form works.
    let wide = |p: &Path| {
        let s = p.to_string_lossy();
        if s.chars().count() < 240 || s.starts_with(r"\\?\") {
            return windows::core::HSTRING::from(p.as_os_str());
        }
        let mut long = std::ffi::OsString::from(if s.starts_with(r"\\") { r"\\?\UNC\" } else { r"\\?\" });
        long.push(s.strip_prefix(r"\\").unwrap_or(&s).replace('/', "\\"));
        windows::core::HSTRING::from(long.as_os_str())
    };
    // The Win32 code inside the HRESULT, for the message and the kind of the error.
    unsafe { MoveFileExW(&wide(old), &wide(new), MOVE_FILE_FLAGS(0)) }.map_err(|e| std::io::Error::from_raw_os_error(e.code().0 & 0xFFFF))
}

#[cfg(not(windows))]
fn rename_new(old: &Path, new: &Path) -> std::io::Result<()> {
    if new.symlink_metadata().is_ok() {
        return Err(std::io::ErrorKind::AlreadyExists.into());
    }
    std::fs::rename(old, new)
}

/// The OneDrive folder `p` is in (or is): whole folder names only, so "OneDrive - Contoso" is not
/// taken for "OneDrive"; the longest one when they nest.
fn root_for<'a>(roots: &'a [(String, PathBuf)], p: &Path) -> Option<&'a (String, PathBuf)> {
    roots.iter().filter(|(_, r)| eq_ci(p, r) || inside(p, r)).max_by_key(|(_, r)| r.as_os_str().len())
}

/// `p` is strictly under `root` (never `root` itself), compared without case as Windows does.
fn inside(p: &Path, root: &Path) -> bool {
    let (p, r) = (path_key(p), path_key(root));
    let r = r.trim_end_matches('\\');
    !r.is_empty() && p.len() > r.len() + 1 && p.starts_with(r) && p[r.len()..].starts_with('\\')
}

/// `paths` without those inside another of them.
fn outermost(paths: Vec<PathBuf>) -> Vec<PathBuf> {
    let key = |p: &Path| path_key(p).trim_end_matches('\\').to_string();
    let all: HashSet<String> = paths.iter().map(|p| key(p)).collect();
    paths.into_iter().filter(|p| !p.ancestors().skip(1).any(|a| all.contains(&key(a)))).collect()
}

/// The folder to show once `cwd` is gone: its nearest parent still there (`is_dir`), never above
/// the OneDrive folder `root`; `None` when even that is gone.
fn nearest_existing(cwd: &Path, root: &Path, is_dir: &dyn Fn(&Path) -> bool) -> Option<PathBuf> {
    let mut at = cwd.parent();
    while let Some(d) = at {
        if !(eq_ci(d, root) || inside(d, root)) {
            return None;
        }
        if is_dir(d) {
            return Some(d.to_path_buf());
        }
        at = d.parent();
    }
    None
}

fn name_of(p: &Path) -> String {
    p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| p.display().to_string())
}

/// Where a search result is, relative to the folder searched ("" when directly in it).
fn rel_parent(path: &Path, base: &Path) -> String {
    path.parent().and_then(|d| d.strip_prefix(base).ok()).map(|r| r.display().to_string()).unwrap_or_default()
}

fn filter_id() -> egui::Id {
    egui::Id::NULL.with("od-filter")
}

/// Lower case without Vietnamese marks (composed or combining), so "bao cao" finds "Báo cáo".
fn fold(s: &str) -> String {
    s.chars()
        .flat_map(char::to_lowercase)
        .filter(|c| !('\u{300}'..='\u{36f}').contains(c))
        .map(|c| match c {
            'à' | 'á' | 'ả' | 'ã' | 'ạ' | 'ă' | 'ằ' | 'ắ' | 'ẳ' | 'ẵ' | 'ặ' | 'â' | 'ầ' | 'ấ' | 'ẩ' | 'ẫ' | 'ậ' => 'a',
            'è' | 'é' | 'ẻ' | 'ẽ' | 'ẹ' | 'ê' | 'ề' | 'ế' | 'ể' | 'ễ' | 'ệ' => 'e',
            'ì' | 'í' | 'ỉ' | 'ĩ' | 'ị' => 'i',
            'ò' | 'ó' | 'ỏ' | 'õ' | 'ọ' | 'ô' | 'ồ' | 'ố' | 'ổ' | 'ỗ' | 'ộ' | 'ơ' | 'ờ' | 'ớ' | 'ở' | 'ỡ' | 'ợ' => 'o',
            'ù' | 'ú' | 'ủ' | 'ũ' | 'ụ' | 'ư' | 'ừ' | 'ứ' | 'ử' | 'ữ' | 'ự' => 'u',
            'ỳ' | 'ý' | 'ỷ' | 'ỹ' | 'ỵ' => 'y',
            'đ' => 'd',
            c => c,
        })
        .collect()
}

/// The words of a filter or search, folded.
fn words(q: &str) -> Vec<String> {
    fold(q).split_whitespace().map(String::from).collect()
}

/// A folded name holds every word, in any order.
fn matches_words(name: &str, words: &[String]) -> bool {
    words.iter().all(|w| name.contains(w.as_str()))
}

/// The row the keyboard moves to from `cur` among `len` rows.
fn step(cur: Option<usize>, len: usize, mv: Move, page: usize) -> Option<usize> {
    let last = len.checked_sub(1)?;
    let page = page.max(1);
    Some(match (cur.map(|c| c.min(last)), mv) {
        (_, Move::Home) => 0,
        (_, Move::End) => last,
        (None, _) => 0,
        (Some(c), Move::Up) => c.saturating_sub(1),
        (Some(c), Move::Down) => (c + 1).min(last),
        (Some(c), Move::PageUp) => c.saturating_sub(page),
        (Some(c), Move::PageDown) => (c + page).min(last),
    })
}

/// Type-to-jump over folded `names`: the first row from `cur` whose name starts with `typed`.
/// One letter moves on to the next match and the same letter again cycles through them (as in
/// Explorer); more letters refine the match from the current row, as does `refine`.
fn jump(names: &[String], typed: &str, cur: Option<usize>, refine: bool) -> Option<usize> {
    let first = typed.chars().next()?;
    let n = names.len();
    if n == 0 {
        return None;
    }
    let count = typed.chars().count();
    let repeat = count > 1 && typed.chars().all(|c| c == first);
    let prefix = if repeat { first.to_string() } else { typed.to_string() };
    let start = match cur {
        Some(c) if refine || (count > 1 && !repeat) => c,
        Some(c) => c + 1,
        None => 0,
    };
    (0..n).map(|k| (start + k) % n).find(|&i| names[i].starts_with(&prefix))
}

/// Folders the search does not go into: tool folders full of files nobody looks for.
fn is_heavy(name: &str) -> bool {
    name.eq_ignore_ascii_case("node_modules") || name.eq_ignore_ascii_case(".git")
}

/// A folder whose contents are not on this device yet: listing it would fetch it from the cloud.
fn unpopulated(path: &Path) -> bool {
    if demo::on() {
        return demo::find(path).is_some_and(|e| e.dir && e.state == "cloud");
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const RECALL_ON_OPEN: u32 = 0x40000;
        path.symlink_metadata().is_ok_and(|m| m.file_attributes() & RECALL_ON_OPEN != 0)
    }
    #[cfg(not(windows))]
    {
        let _ = path;
        false
    }
}

/// The search thread: reads the folders under `root` breadth-first (nearer results first) and
/// keeps the entries whose name holds every word. Reads names and attributes only, never file
/// contents (nothing online-only is downloaded); stops when cancelled or at MAX_FOUND results.
fn walk(root: PathBuf, words: &[String], cancel: &AtomicBool, out: &Mutex<Found>, ctx: &egui::Context) {
    let mut queue = std::collections::VecDeque::from([root]);
    while let Some(dir) = queue.pop_front() {
        if cancel.load(Ordering::Relaxed) {
            if let Ok(mut g) = out.lock() {
                g.progress.stopped = true;
            }
            break;
        }
        let Ok(list) = list_dir(&dir) else { continue };
        let mut hits = Vec::new();
        let mut skipped = 0;
        for e in list {
            if e.dir && !is_heavy(&e.name) {
                if unpopulated(&e.path) {
                    skipped += 1;
                } else {
                    queue.push_back(e.path.clone());
                }
            }
            if matches_words(&fold(&e.name), words) {
                hits.push(e);
            }
        }
        let Ok(mut g) = out.lock() else { return };
        g.progress.dirs += 1;
        g.progress.skipped += skipped;
        let room = MAX_FOUND.saturating_sub(g.items.len());
        if hits.len() > room {
            hits.truncate(room);
            g.progress.capped = true;
        }
        g.items.extend(hits);
        if g.progress.capped {
            break;
        }
    }
    if let Ok(mut g) = out.lock() {
        g.progress.done = true;
    }
    ctx.request_repaint();
}

/// `C:\…` (not a bare drive) or `\\server\share\…`, with backslashes only.
fn full_path(s: &str) -> bool {
    let b = s.as_bytes();
    let drive = b.len() > 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && b[2] == b'\\';
    let unc = s.len() > 2 && s.starts_with(r"\\");
    (drive || unc) && !s.contains('/')
}

/// The `pFrom` list for SHFileOperationW: each path ends with a NUL and the list with one more.
/// Only full, plain paths: the shell ignores FOF_ALLOWUNDO for a relative path (it would delete
/// it for good) and expands wildcards.
#[cfg_attr(not(windows), allow(dead_code))]
fn shell_list(paths: &[PathBuf]) -> Result<Vec<u16>, String> {
    let mut out = Vec::new();
    for p in paths {
        let ok = |s: &&str| full_path(s) && !s.contains(['*', '?', '\0']) && !s.starts_with(r"\\?\") && !s.split('\\').any(|c| c == "." || c == "..");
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

/// Moves `paths` to the Recycle Bin through the Windows shell, as Delete does in Explorer.
/// FOF_ALLOWUNDO recycles; when Windows cannot recycle an item (Recycle Bin turned off, or too
/// small for it) FOF_WANTNUKEWARNING makes Windows ask before deleting it for good, so this
/// never deletes permanently on its own.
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
    // The shell's progress and warning dialogs want a single-threaded apartment.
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

/// What the tab keeps between runs (native-onedrive.json): the sort column and direction, list
/// or grid, the details panel, the list columns, the sidebar with its pinned folders and the
/// files opened lately.
#[derive(Serialize, Deserialize)]
struct Saved {
    sort: SortKey,
    asc: bool,
    #[serde(default)]
    view: View,
    #[serde(default)]
    details: bool,
    #[serde(default)]
    columns: Cols,
    #[serde(default)]
    sidebar: bool,
    #[serde(default)]
    favs: Vec<PathBuf>,
    #[serde(default)]
    recent: Vec<PathBuf>,
}

impl Default for Saved {
    fn default() -> Self {
        Self { sort: SortKey::Name, asc: true, view: View::List, details: false, columns: Cols::default(), sidebar: false, favs: vec![], recent: vec![] }
    }
}

fn saved_path() -> PathBuf {
    devsuite_server::default_data_dir().join("native-onedrive.json")
}

/// What `load_saved_from` found: the settings, a warning for the user, and whether the file may
/// be written.
struct LoadedSaved {
    saved: Saved,
    note: Option<String>,
    writable: bool,
}

/// Reads the settings at `path`. Missing or blank is the defaults. A file that does not parse is
/// copied aside first (when `backup`), so the defaults saved later never replace the only copy;
/// when it cannot be read, or copied, saving is refused for this run.
fn load_saved_from(path: &Path, backup: bool) -> LoadedSaved {
    use crate::i18n::tf;
    let fine = |saved: Saved| LoadedSaved { saved, note: None, writable: true };
    let text = match std::fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return fine(Saved::default()),
        Err(e) => {
            return LoadedSaved { saved: Saved::default(), note: Some(tf(format!("Không đọc được cài đặt OneDrive ({e}); thay đổi cài đặt sẽ không được lưu lần này"))), writable: false };
        }
    };
    let body = text.trim_start_matches('\u{feff}');
    if body.trim().is_empty() {
        return fine(Saved::default());
    }
    match serde_json::from_str::<Saved>(body) {
        Ok(s) => fine(s),
        Err(_) if !backup => LoadedSaved { saved: Saved::default(), note: None, writable: false },
        Err(_) => {
            let ms = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis());
            let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            let bak = path.with_file_name(format!("{name}.bad-{ms}"));
            match std::fs::copy(path, &bak) {
                Ok(_) => LoadedSaved { saved: Saved::default(), note: Some(tf(format!("Cài đặt OneDrive bị hỏng, đã dùng mặc định. Bản gốc được giữ ở {}", bak.display()))), writable: true },
                Err(e) => LoadedSaved { saved: Saved::default(), note: Some(tf(format!("Cài đặt OneDrive bị hỏng và không sao lưu được ({e}); thay đổi cài đặt sẽ không được lưu lần này"))), writable: false },
            }
        }
    }
}

fn save_saved(s: &Saved) {
    // A screenshot run never writes the user's settings.
    if std::env::var_os("DEVSUITE_NATIVE_SHOT").is_some() {
        return;
    }
    if let Ok(t) = serde_json::to_string(s) {
        let _ = crate::theme::write_atomic(&saved_path(), &t);
    }
}

impl OneDrive {
    fn save(&self) {
        if self.save_blocked {
            return;
        }
        save_saved(&Saved { sort: self.sort.0, asc: self.sort.1, view: self.view, details: self.details, columns: self.columns, sidebar: self.sidebar, favs: self.favs.clone(), recent: self.recent.clone() });
    }

    /// The thumbnail of picture `e` at `px`, decoding it on a worker thread the first time
    /// (`None` meanwhile, or when it cannot be made).
    fn thumb(&mut self, ctx: &egui::Context, e: &Entry, px: u32) -> Option<egui::TextureHandle> {
        if !thumb_ok(e) {
            return None;
        }
        let key = ThumbKey { path: e.path.clone(), mtime: e.mtime, size: e.size, px };
        let cache = if px == THUMB_PX { &mut self.thumbs } else { &mut self.previews };
        if let Some(v) = cache.get(&key) {
            return v;
        }
        if cache.claim(&key) {
            let (tx, cx) = (self.thumb_tx.clone(), ctx.clone());
            std::thread::spawn(move || {
                let img = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| decode_thumb(&key.path, key.px))).ok().flatten();
                let _ = tx.send((key, img));
                cx.request_repaint();
            });
        }
        None
    }

    /// Takes the thumbnails decoded since last frame.
    fn poll_thumbs(&mut self, ctx: &egui::Context) {
        while let Ok((k, img)) = self.thumb_rx.try_recv() {
            let tex = img.map(|i| ctx.load_texture(format!("od-thumb-{}-{}", k.px, k.path.display()), i, egui::TextureOptions::LINEAR));
            if k.px == THUMB_PX {
                self.thumbs.finish(k, tex);
            } else {
                self.previews.finish(k, tex);
            }
        }
    }

    /// The folder sizes as they stand.
    fn size_snapshot(&self) -> HashMap<PathBuf, SizeSum> {
        self.sizes.iter().map(|(k, j)| (k.clone(), j.shared.lock().map(|g| *g).unwrap_or_default())).collect()
    }

    fn size_running(&self, dir: &Path) -> bool {
        self.sizes.get(dir).is_some_and(|j| j.shared.lock().is_ok_and(|g| !g.done))
    }

    /// Works out the size of `dirs` one after the other on a thread (one already running is left
    /// alone; a finished one is worked out again).
    fn start_sizes(&mut self, ctx: &egui::Context, dirs: Vec<PathBuf>) {
        let mut batch = Vec::new();
        for d in dirs {
            if self.size_running(&d) {
                continue;
            }
            let job = SizeJob { cancel: Arc::new(AtomicBool::new(false)), shared: Arc::new(Mutex::new(SizeSum::default())) };
            batch.push((d.clone(), job.cancel.clone(), job.shared.clone()));
            self.sizes.insert(d, job);
        }
        if batch.is_empty() {
            return;
        }
        let cx = ctx.clone();
        std::thread::spawn(move || {
            for (dir, cancel, shared) in batch {
                let start = Node { unpopulated: unpopulated(&dir), path: dir, dir: true, size: 0, cloud: false };
                let mut last = std::time::Instant::now();
                let sum = sum_tree(start, &mut list_nodes, &cancel, &mut |s| {
                    if last.elapsed() > std::time::Duration::from_millis(120) {
                        if let Ok(mut g) = shared.lock() {
                            *g = *s;
                        }
                        last = std::time::Instant::now();
                    }
                });
                if let Ok(mut g) = shared.lock() {
                    *g = sum;
                }
                cx.request_repaint();
            }
        });
    }

    fn stop_sizes(&mut self) {
        for j in self.sizes.values() {
            j.cancel.store(true, Ordering::Relaxed);
        }
    }

    fn poll_sizes(&mut self, ctx: &egui::Context) {
        if self.sizes.values().any(|j| j.shared.lock().is_ok_and(|g| !g.done)) {
            ctx.request_repaint_after(std::time::Duration::from_millis(200));
        }
    }

    /// The start of text file `e` for the details panel, read once per file (only when on this
    /// device; nothing is downloaded).
    fn text_preview(&mut self, e: &Entry) -> Option<String> {
        let key = ThumbKey { path: e.path.clone(), mtime: e.mtime, size: e.size, px: 0 };
        if self.text_cache.as_ref().map(|(k, _)| k) != Some(&key) {
            let ok = e.state != "cloud" && e.size > 0 && is_text_ext(&ext_of(&e.path));
            self.text_cache = Some((key, if ok { read_head(&e.path, TEXT_PREVIEW_BYTES) } else { None }));
        }
        self.text_cache.as_ref().and_then(|(_, v)| v.clone())
    }

    /// When `path` was created (from its attributes), read once per item.
    fn created_of(&mut self, path: &Path) -> Option<u64> {
        if self.created_cache.as_ref().map(|(p, _)| p.as_path()) != Some(path) {
            let c = if demo::on() { demo::find(path).map(|e| e.mtime - 3_600) } else { path.symlink_metadata().and_then(|m| m.created()).ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_secs()) };
            self.created_cache = Some((path.to_path_buf(), c));
        }
        self.created_cache.as_ref().and_then(|(_, c)| *c)
    }

    /// The rename / new-folder dialog.
    fn naming_ui(&mut self, ctx: &egui::Context, p: &Palette) {
        let sel = self.naming_sel.take();
        let warned = self.rename_ext_ok.clone();
        let Some((target, name)) = self.naming.as_mut() else { return };
        let mut done = false;
        let mut cancel = false;
        let edit_id = egui::Id::NULL.with("od-naming-edit");
        if let Some(n) = sel {
            // Opening: the name without its extension selected, as Explorer does.
            let mut st = egui::TextEdit::load_state(ctx, edit_id).unwrap_or_default();
            st.cursor.set_char_range(Some(egui::text::CCursorRange::two(egui::text::CCursor::new(0), egui::text::CCursor::new(n))));
            egui::TextEdit::store_state(ctx, edit_id, st);
        }
        egui::Modal::new(egui::Id::NULL.with("od-naming"))
            .frame(egui::Frame::new().fill(p.bg2).stroke(egui::Stroke::new(1.0, p.border)).corner_radius(10).inner_margin(18))
            .show(ctx, |ui| {
                ui.set_width(modal_w(ctx, 380.0));
                ui.label(RichText::new(if target.is_some() { crate::i18n::t("Đổi tên") } else { crate::i18n::t("Thư mục mới") }).family(crate::theme::semibold()).size(15.0));
                ui.add_space(6.0);
                let r = ui.add(egui::TextEdit::singleline(name).id(edit_id).desired_width(f32::INFINITY).min_size(egui::vec2(0.0, 30.0)).align(egui::Align2::LEFT_CENTER));
                // On opening, and when nothing has it (a refused Enter): Tab still reaches the buttons.
                if sel.is_some() || (!r.lost_focus() && ui.memory(|m| m.focused().is_none())) {
                    r.request_focus();
                }
                if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    done = true;
                }
                // What is wrong with the name, as it is typed; the extension warning once asked.
                let trimmed = name.trim();
                if let Some(problem) = name_problem(trimmed) {
                    ui.add_space(4.0);
                    ui.add(egui::Label::new(RichText::new(problem).size(12.0).color(crate::kit::bad_text(p))).wrap());
                } else if warned.as_deref() == Some(trimmed) {
                    let old = target.as_deref().map(name_of).unwrap_or_default();
                    ui.add_space(4.0);
                    ui.add(egui::Label::new(RichText::new(crate::i18n::tf(format!("Đổi phần mở rộng “{}” thành “{}”? File có thể không mở được nữa. Nhấn Đổi tên lần nữa để xác nhận.", ext_label(&old), ext_label(trimmed)))).size(12.0).color(warn_amber(p))).wrap());
                }
                ui.add_space(10.0);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.add(crate::kit::primary(if target.is_some() { crate::i18n::t("Đổi tên") } else { crate::i18n::t("Tạo") }, p).min_size(egui::vec2(0.0, 30.0))).clicked() {
                        done = true;
                    }
                    if crate::kit::btn(ui, p, "", crate::i18n::t("Huỷ")).clicked() || ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                        cancel = true;
                    }
                });
            });
        if cancel {
            self.naming = None;
            self.rename_ext_ok = None;
            return;
        }
        if !done {
            return;
        }
        let (target, name) = self.naming.take().unwrap();
        let name = name.trim().to_string();
        if let Some(problem) = name_problem(&name) {
            crate::kit::toast(ctx, crate::kit::Kind::Error, problem);
            self.naming = Some((target, name));
            return;
        }
        if let Some(old) = &target {
            let old_name = name_of(old);
            if old_name == name {
                // Nothing changed.
                self.rename_ext_ok = None;
                return;
            }
            // A file whose extension changes: asked once in the dialog, renamed on the second try.
            if ext_changed(&old_name, &name, dir_exists(old)) && self.rename_ext_ok.as_deref() != Some(name.as_str()) {
                self.rename_ext_ok = Some(name.clone());
                self.naming = Some((target, name));
                return;
            }
        }
        self.rename_ext_ok = None;
        let Some(cwd) = self.cwd.clone() else { return };
        let result = match &target {
            _ if shot_run() => Err(crate::i18n::t("Không ghi trong chế độ chụp màn hình.").to_string()),
            Some(old) => {
                rename_new(old, &old.with_file_name(&name)).map_err(|e| if e.kind() == std::io::ErrorKind::AlreadyExists { crate::i18n::tf(format!("{name} đã tồn tại")) } else { e.to_string() })
            }
            None => std::fs::create_dir(cwd.join(&name)).map_err(|e| e.to_string()),
        };
        match result {
            Ok(()) => {
                crate::kit::toast(ctx, crate::kit::Kind::Ok, if target.is_some() { crate::i18n::tf(format!("Đã đổi tên thành {name}")) } else { crate::i18n::tf(format!("Đã tạo {name}")) });
                let new_path = target.as_ref().map_or_else(|| cwd.join(&name), |old| old.with_file_name(&name));
                if let Some(old) = target.as_ref() {
                    // Pinned folders, recent files, history and a pending cut follow the rename.
                    self.follow_rename(old, &new_path);
                }
                if let (Some(old), Some(s)) = (target.as_ref(), self.search.as_mut()) {
                    // Renamed from the search results: they stay, with the new name.
                    for e in s.found.iter_mut().filter(|e| &e.path == old) {
                        e.path = new_path.clone();
                        e.name = name.clone();
                    }
                    self.reload();
                } else {
                    // The filter stays (renaming several filtered files one after the other),
                    // unless it would hide the item just named.
                    self.search = None;
                    self.message = None;
                    self.reload();
                    if !self.sorted_filtered().iter().any(|e| eq_ci(&e.path, &new_path)) {
                        self.filter.clear();
                        self.kind = Kind::All;
                        self.sync = SyncFilter::All;
                    }
                }
                self.select_one(new_path);
            }
            Err(e) => crate::kit::toast(ctx, crate::kit::Kind::Error, e),
        }
    }
}

impl OneDrive {
    /// A dialog has the keyboard: rename, Recycle Bin, overwrite question or a report.
    fn modal_open(&self) -> bool {
        self.naming.is_some() || self.confirm_delete.is_some() || self.paste_confirm.is_some() || self.report.is_some() || self.goto_input.is_some()
    }

    fn in_onedrive(&self, p: &Path) -> bool {
        self.roots.iter().any(|(_, r)| inside(p, r))
    }

    /// After `old` was renamed to `new`: the pinned folders, recent files, Back / Forward
    /// history, a pending copy or cut and the search results under it point to the new name.
    fn follow_rename(&mut self, old: &Path, new: &Path) {
        let fix = |v: &mut Vec<PathBuf>| {
            let mut changed = false;
            for p in v.iter_mut() {
                if let Some(n) = rebase(p, old, new) {
                    *p = n;
                    changed = true;
                }
            }
            changed
        };
        let saved = fix(&mut self.favs) | fix(&mut self.recent);
        fix(&mut self.back);
        fix(&mut self.fwd);
        if let Some(c) = self.clip.as_mut() {
            fix(&mut c.paths);
        }
        if let Some(s) = self.search.as_mut() {
            for e in s.found.iter_mut() {
                if let Some(n) = rebase(&e.path, old, new) {
                    if eq_ci(&e.path, old) {
                        e.name = name_of(new);
                    }
                    e.path = n;
                }
            }
        }
        if saved {
            self.save();
        }
    }

    /// Opens "Đi tới đường dẫn" with the current folder's path, all selected.
    fn start_goto(&mut self) {
        self.goto_input = Some(self.cwd.as_ref().map(|c| c.display().to_string()).unwrap_or_default());
        self.goto_sel = true;
    }

    /// Goes to the path typed (or pasted): a folder opens, a file opens its folder with the file
    /// selected. Only inside the OneDrive folders. `Err`: why not (the dialog stays open).
    fn goto_path(&mut self, input: &str) -> Result<(), String> {
        let t = crate::i18n::t;
        let Some(path) = parse_goto(input, self.cwd.as_deref()) else {
            return Err(t("Đường dẫn không hợp lệ: dán đường dẫn đầy đủ (C:\\…) hoặc tên thư mục con.").into());
        };
        if !self.roots.iter().any(|(_, r)| eq_ci(r, &path) || inside(&path, r)) {
            return Err(t("Chỉ đi tới được thư mục hoặc file trong OneDrive.").into());
        }
        let Some(dir) = item_kind(&path) else {
            return Err(crate::i18n::tf(format!("Không tìm thấy {}", path.display())));
        };
        if dir {
            self.go(path);
        } else if let Some(dir) = path.parent() {
            self.go(dir.to_path_buf());
            self.select_child(&path);
        }
        Ok(())
    }

    /// The "Đi tới đường dẫn" dialog.
    fn goto_ui(&mut self, ctx: &egui::Context, p: &Palette) {
        let Some(text) = self.goto_input.as_mut() else { return };
        let edit_id = egui::Id::NULL.with("od-goto-edit");
        let opening = std::mem::take(&mut self.goto_sel);
        if opening {
            let mut st = egui::TextEdit::load_state(ctx, edit_id).unwrap_or_default();
            let n = text.chars().count();
            st.cursor.set_char_range(Some(egui::text::CCursorRange::two(egui::text::CCursor::new(0), egui::text::CCursor::new(n))));
            egui::TextEdit::store_state(ctx, edit_id, st);
        }
        let err_id = egui::Id::NULL.with("od-goto-err");
        let mut err: Option<String> = ctx.data(|d| d.get_temp(err_id));
        let (mut go, mut cancel) = (false, false);
        egui::Modal::new(egui::Id::NULL.with("od-goto"))
            .frame(egui::Frame::new().fill(p.bg2).stroke(egui::Stroke::new(1.0, p.border)).corner_radius(10).inner_margin(18))
            .show(ctx, |ui| {
                ui.set_width(modal_w(ctx, 480.0));
                ui.label(RichText::new(crate::i18n::t("Đi tới đường dẫn")).family(crate::theme::semibold()).size(15.0));
                ui.add_space(6.0);
                let r = ui.add(egui::TextEdit::singleline(text).id(edit_id).hint_text(r"C:\Users\…\OneDrive\…").desired_width(f32::INFINITY).min_size(egui::vec2(0.0, 30.0)).align(egui::Align2::LEFT_CENTER));
                if opening || (!r.lost_focus() && ui.memory(|m| m.focused().is_none())) {
                    r.request_focus();
                }
                if r.changed() {
                    err = None;
                }
                if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    go = true;
                }
                ui.add_space(4.0);
                match &err {
                    Some(e) => {
                        ui.add(egui::Label::new(RichText::new(e).size(12.0).color(crate::kit::bad_text(p))).wrap());
                    }
                    None => {
                        ui.add(egui::Label::new(RichText::new(crate::i18n::t("Thư mục: mở ra. File: mở thư mục chứa và chọn file đó. Tên không có ổ đĩa được tìm trong thư mục đang xem.")).size(12.0).color(p.fg3)).wrap());
                    }
                }
                ui.add_space(10.0);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.add(crate::kit::primary(crate::i18n::t("Đi tới"), p).min_size(egui::vec2(0.0, 30.0))).clicked() {
                        go = true;
                    }
                    if crate::kit::btn(ui, p, "", crate::i18n::t("Huỷ")).clicked() || ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                        cancel = true;
                    }
                });
            });
        if go {
            let input = self.goto_input.clone().unwrap_or_default();
            match self.goto_path(&input) {
                Ok(()) => cancel = true,
                Err(e) => err = Some(e),
            }
        }
        if cancel {
            self.goto_input = None;
            err = None;
        }
        ctx.data_mut(|d| match err {
            Some(e) => {
                d.insert_temp(err_id, e);
            }
            None => {
                d.remove::<String>(err_id);
            }
        });
    }

    /// The column chooser (header right-click, the "more" menu).
    fn cols_menu(&mut self, ui: &mut egui::Ui) {
        let t = crate::i18n::t;
        ui.label(RichText::new(t("Cột trong danh sách")).size(12.0).weak());
        let mut c = self.columns;
        ui.checkbox(&mut c.state, t("Trạng thái"));
        ui.checkbox(&mut c.kind, t("Loại"));
        ui.checkbox(&mut c.modified, t("Sửa đổi"));
        ui.checkbox(&mut c.size, t("Kích thước"));
        if c != Cols::default() && ui.button(t("Về mặc định")).clicked() {
            c = Cols::default();
        }
        if c != self.columns {
            self.columns = c;
            self.save();
        }
    }

    /// The sidebar: the OneDrive folders, the pinned folders and the files opened lately.
    fn sidebar_ui(&mut self, ui: &mut egui::Ui, p: &Palette, rq: &mut Reqs) {
        let t = crate::i18n::t;
        let cwd = self.cwd.clone();
        let is_cwd = |x: &Path| cwd.as_deref().is_some_and(|c| eq_ci(c, x));
        let hint = |ui: &mut egui::Ui, s: &str| {
            ui.add(egui::Label::new(RichText::new(s).size(11.5).color(p.fg3)).wrap());
        };
        egui::ScrollArea::vertical().id_salt("od-side-scroll").auto_shrink(false).show(ui, |ui| {
            let (open, _) = crate::kit::section(ui, p, "od-side-roots", "OneDrive", self.roots.len(), true, None);
            if open {
                for (name, path) in &self.roots {
                    if crate::kit::tree_row(ui, p, "cloud", name, "", false, is_cwd(path)).on_hover_text(path.display().to_string()).clicked() {
                        rq.goto = Some(path.clone());
                    }
                }
            }
            ui.add_space(8.0);
            let can_pin = cwd.as_ref().is_some_and(|c| !self.favs.iter().any(|f| eq_ci(f, c)));
            let (open, add) = crate::kit::section(ui, p, "od-side-favs", t("Truy cập nhanh"), self.favs.len(), true, can_pin.then_some(t("Ghim thư mục đang xem vào Truy cập nhanh")));
            if add {
                rq.fav = cwd.clone();
            }
            if open {
                if self.favs.is_empty() {
                    hint(ui, t("Bấm + hoặc chuột phải một thư mục để ghim vào đây."));
                }
                for f in &self.favs {
                    let there = dir_exists(f);
                    let extra = if there { "" } else { t("(không còn)") };
                    let r = crate::kit::tree_row(ui, p, "star", &name_of(f), extra, false, is_cwd(f)).on_hover_text(f.display().to_string());
                    if r.clicked() {
                        rq.goto = Some(f.clone());
                    }
                    r.context_menu(|ui| {
                        if there && ui.button(t("Mở thư mục")).clicked() {
                            rq.goto = Some(f.clone());
                            ui.close();
                        }
                        if ui.button(t("Bỏ ghim khỏi Truy cập nhanh")).clicked() {
                            rq.fav = Some(f.clone());
                            ui.close();
                        }
                    });
                }
            }
            ui.add_space(8.0);
            let (open, _) = crate::kit::section(ui, p, "od-side-recent", t("Mở gần đây"), self.recent.len(), true, None);
            if open {
                if self.recent.is_empty() {
                    hint(ui, t("Các file mở từ tab này sẽ hiện ở đây."));
                }
                for f in &self.recent {
                    let r = crate::kit::tree_row(ui, p, "history", &name_of(f), "", false, false).on_hover_text(f.display().to_string());
                    if r.clicked() {
                        rq.open_path = Some(f.clone());
                    }
                    r.context_menu(|ui| {
                        if ui.button(t("Mở")).clicked() {
                            rq.open_path = Some(f.clone());
                            ui.close();
                        }
                        if ui.button(t("Mở thư mục chứa")).clicked() {
                            rq.locate = Some(f.clone());
                            ui.close();
                        }
                        if ui.button(t("Sao chép đường dẫn")).clicked() {
                            ui.ctx().copy_text(f.display().to_string());
                            crate::kit::toast(ui.ctx(), crate::kit::Kind::Info, crate::i18n::tf(format!("Đã sao chép {} đường dẫn", 1)));
                            ui.close();
                        }
                        ui.separator();
                        if ui.button(t("Bỏ khỏi danh sách")).clicked() {
                            rq.forget_recent = Some(Some(f.clone()));
                            ui.close();
                        }
                        if ui.button(t("Xoá cả danh sách gần đây")).on_hover_text(t("Chỉ xoá danh sách, không xoá file")).clicked() {
                            rq.forget_recent = Some(None);
                            ui.close();
                        }
                    });
                }
            }
        });
    }

    /// Ctrl+C / Ctrl+X: keeps the items (inside a OneDrive folder) for Ctrl+V, and puts their
    /// paths on the system clipboard (so Ctrl+V arrives, and other apps get the paths). A copy
    /// also puts the files themselves there, for Explorer, mail and chat; a cut does not: another
    /// app would only copy them, and the cut would look done.
    fn set_clip(&mut self, ctx: &egui::Context, paths: Vec<PathBuf>, cut: bool) {
        let mut paths: Vec<PathBuf> = paths.into_iter().filter(|p| self.in_onedrive(p)).collect();
        if paths.is_empty() {
            return;
        }
        if cut {
            // An item cut with its folder moves inside it, not out of it.
            paths = outermost(paths);
        }
        let text = paths.iter().map(|x| x.display().to_string()).collect::<Vec<_>>().join("\r\n");
        // Not both: `copy_text` runs at the end of the frame and empties the clipboard first.
        if cut || demo::on() || shot_run() || !clip_files::put(&paths, &text) {
            ctx.copy_text(text);
        }
        let n = paths.len();
        self.clip = Some(Clip { paths, cut });
        let msg = if cut { crate::i18n::tf(format!("Đã cắt {n} mục: mở thư mục đích rồi Ctrl+V")) } else { crate::i18n::tf(format!("Đã sao chép {n} mục: mở thư mục đích rồi Ctrl+V")) };
        crate::kit::toast(ctx, crate::kit::Kind::Info, msg);
    }

    /// Ctrl+V into `dest`: what was copied or cut (or full paths on the clipboard), inside the
    /// OneDrive folders only. Asks first when something of the same name is there.
    fn paste(&mut self, ctx: &egui::Context, dest: PathBuf, text: Option<&str>) {
        let err = |s: String| crate::kit::toast(ctx, crate::kit::Kind::Error, s);
        if self.pasting.is_some() {
            crate::kit::toast(ctx, crate::kit::Kind::Info, crate::i18n::t("Đang dán: chờ xong lần trước đã."));
            return;
        }
        let Some((srcs, cut)) = paste_sources(text, self.clip.as_ref()) else {
            crate::kit::toast(ctx, crate::kit::Kind::Info, crate::i18n::t("Chưa có gì để dán: chọn mục rồi Ctrl+C hoặc Ctrl+X."));
            return;
        };
        if !self.can_paste_into(&dest) {
            return err(crate::i18n::t("Chỉ dán được vào một thư mục OneDrive.").into());
        }
        let srcs: Vec<PathBuf> = srcs.into_iter().filter(|s| self.in_onedrive(s) && item_kind(s).is_some()).collect();
        if srcs.is_empty() {
            return err(crate::i18n::t("Các mục đã sao chép không còn, hoặc không nằm trong OneDrive.").into());
        }
        self.follow_plan(ctx, plan_paste(&srcs, &dest, cut, &item_kind), cut);
    }

    /// A folder that is there, inside a OneDrive folder or the OneDrive folder itself.
    fn can_paste_into(&self, dest: &Path) -> bool {
        dir_exists(dest) && self.roots.iter().any(|(_, r)| eq_ci(r, dest) || inside(dest, r))
    }

    /// Starts a planned paste, or asks first when something of the same name is there.
    fn follow_plan(&mut self, ctx: &egui::Context, plan: Result<Vec<PasteItem>, String>, cut: bool) {
        match plan {
            Err(e) => crate::kit::toast(ctx, crate::kit::Kind::Error, e),
            Ok(items) if items.is_empty() => crate::kit::toast(ctx, crate::kit::Kind::Info, if cut { crate::i18n::t("Không có gì để chuyển: các mục đã ở thư mục này.") } else { crate::i18n::t("Không có gì để sao chép: các mục đã ở thư mục này.") }),
            Ok(items) if items.iter().any(|i| i.conflict) => self.paste_confirm = Some(PastePending { items, cut }),
            Ok(items) => self.start_paste(ctx, items, cut, false),
        }
    }

    /// Files dragged over the page from Explorer: a hint naming the folder they would go to; once
    /// dropped they are copied into it (never moved). `blocked`: a dialog is open.
    fn drops_ui(&mut self, ui: &egui::Ui, p: &Palette, blocked: bool) {
        let ctx = ui.ctx();
        let (hovering, dropping) = ctx.input(|i| (!i.raw.hovered_files.is_empty(), !i.raw.dropped_files.is_empty()));
        if !hovering && !dropping {
            return;
        }
        if hovering {
            // The pointer sends no events while another app drags: the hint has to follow it.
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
        }
        let area = ui.max_rect();
        // In a split window files dropped on the other tool are not for this page.
        if drag_pos(ctx).is_some_and(|q| !area.contains(q)) {
            return;
        }
        let Some(dest) = self.cwd.clone() else { return };
        if dropping {
            // Taken: a tool drawn after this one must not open them as well.
            let files: Vec<PathBuf> = ctx.input_mut(|i| std::mem::take(&mut i.raw.dropped_files)).iter().map(|f| f.path().to_path_buf()).filter(|f| !f.as_os_str().is_empty()).collect();
            if files.is_empty() {
                return;
            }
            let say = |kind, s: &str| crate::kit::toast(ctx, kind, s);
            if blocked {
                say(crate::kit::Kind::Info, crate::i18n::t("Chưa sao chép: đóng hộp thoại đang mở rồi thả lại."));
            } else if self.pasting.is_some() {
                say(crate::kit::Kind::Info, crate::i18n::t("Đang dán: chờ xong lần trước đã."));
            } else if !self.can_paste_into(&dest) {
                say(crate::kit::Kind::Error, crate::i18n::t("Chỉ dán được vào một thư mục OneDrive."));
            } else {
                self.follow_plan(ctx, plan_drop(&files, &dest, &item_kind), false);
            }
            return;
        }
        if blocked {
            return;
        }
        let r = area.shrink(8.0);
        let painter = ctx.layer_painter(egui::LayerId::new(egui::Order::Foreground, ui.scope_id().with("od-drop"))).with_clip_rect(area);
        painter.rect(r, 10.0, crate::kit::mix(p.bg, p.accent, 0.08).gamma_multiply(0.94), egui::Stroke::new(2.0, p.accent), egui::StrokeKind::Inside);
        let (title, note) = if self.pasting.is_some() {
            (crate::i18n::t("Đang dán: chờ xong lần trước đã.").to_string(), "")
        } else {
            // The folder's name gives way in a narrow tab, not the words around it.
            let name = crate::kit::elide(ui, &name_of(&dest), (r.width() - 240.0).max(60.0), 15.0);
            (crate::i18n::tf(format!("Thả để sao chép vào “{name}”")), crate::i18n::t("Bản gốc giữ nguyên chỗ cũ"))
        };
        painter.text(r.center() - egui::vec2(0.0, 10.0), egui::Align2::CENTER_CENTER, title, egui::FontId::new(15.0, crate::theme::semibold()), p.fg);
        painter.text(r.center() + egui::vec2(0.0, 14.0), egui::Align2::CENTER_CENTER, note, egui::FontId::proportional(12.5), p.fg2);
    }

    /// Runs a paste on its own thread (`overwrite`: replace files and merge folders of the same
    /// name; otherwise those are skipped).
    fn start_paste(&mut self, ctx: &egui::Context, items: Vec<PasteItem>, cut: bool, overwrite: bool) {
        if shot_run() {
            return crate::kit::toast(ctx, crate::kit::Kind::Error, crate::i18n::t("Không ghi trong chế độ chụp màn hình."));
        }
        let cancel = Arc::new(AtomicBool::new(false));
        let shared = Arc::new(Mutex::new(PasteProg::default()));
        let (c, s, cx) = (cancel.clone(), shared.clone(), ctx.clone());
        std::thread::spawn(move || {
            // A panic still finishes the paste: otherwise no other paste could ever start.
            if std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| run_paste(&items, cut, overwrite, &s, &c))).is_err() {
                let mut g = s.lock().unwrap_or_else(|e| e.into_inner());
                g.errors.push(crate::i18n::t("lỗi không mong đợi khi dán").to_string());
                g.finished = true;
            }
            cx.request_repaint();
        });
        self.pasting = Some(PasteJob { cancel, shared, cut, started: std::time::Instant::now() });
    }

    /// Picks up a finished paste: a toast, the folder read again, a cut forgotten once moved.
    fn poll_paste(&mut self, ctx: &egui::Context) {
        let Some(j) = &self.pasting else { return };
        let g = j.shared.lock().unwrap_or_else(|e| e.into_inner()).clone();
        if !g.finished {
            ctx.request_repaint_after(std::time::Duration::from_millis(150));
            return;
        }
        let cut = j.cut;
        self.pasting = None;
        let mut msg = if cut { crate::i18n::tf(format!("Đã chuyển {} mục", g.items_done)) } else { crate::i18n::tf(format!("Đã sao chép {} mục", g.items_done)) };
        if g.skipped > 0 {
            msg += &crate::i18n::tf(format!(" · bỏ qua {} mục trùng tên", g.skipped));
        }
        if g.stopped {
            msg += crate::i18n::t(" · đã dừng");
        }
        if let Some(first) = g.errors.first() {
            msg += &crate::i18n::tf(format!(" · {} lỗi: {}", g.errors.len(), first));
            crate::kit::toast(ctx, crate::kit::Kind::Error, msg);
        } else {
            crate::kit::toast(ctx, if g.stopped { crate::kit::Kind::Info } else { crate::kit::Kind::Ok }, msg);
        }
        if cut && g.errors.is_empty() && !g.stopped {
            self.clip = None;
        }
        self.reload();
    }

    /// The bar shown while a paste runs: items and bytes so far, the item being copied, Stop.
    fn paste_bar(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let Some(j) = &self.pasting else { return };
        let g = j.shared.lock().map(|g| g.clone()).unwrap_or_default();
        let cut = j.cut;
        let elapsed = j.started.elapsed().as_secs_f64();
        let mut stop = false;
        egui::Frame::new()
            .fill(crate::kit::accent_bg(p))
            .stroke(egui::Stroke::new(1.0, p.accent.gamma_multiply(0.45)))
            .corner_radius(10)
            .inner_margin(egui::Margin::symmetric(10, 6))
            .outer_margin(egui::Margin { left: 12, right: 12, top: 0, bottom: 6 })
            .show(ui, |ui| {
                ui.spacing_mut().interact_size.y = 30.0;
                ui.horizontal(|ui| {
                    // Stop first (from the right), so a narrow tab clips the details, never Stop.
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if crate::kit::btn(ui, p, "stop", crate::i18n::t("Dừng")).on_hover_text(crate::i18n::t("Dừng sau phần đang sao chép; file sao chép dở được bỏ đi")).clicked() {
                            stop = true;
                        }
                        ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                            ui.set_clip_rect(ui.max_rect().intersect(ui.clip_rect()));
                            ui.add(egui::Spinner::new().size(14.0).color(p.accent));
                            let n = (g.items_done + 1).min(g.items.max(1));
                            let label = if cut { crate::i18n::tf(format!("Đang chuyển {}/{} mục", n, g.items)) } else { crate::i18n::tf(format!("Đang sao chép {}/{} mục", n, g.items)) };
                            ui.label(RichText::new(label).family(crate::theme::semibold()).color(p.fg));
                            let bar_w = (ui.available_width() * 0.3).clamp(60.0, 180.0);
                            ui.add(egui::ProgressBar::new(share(g.done, g.total)).desired_width(bar_w).desired_height(8.0).fill(p.accent));
                            ui.label(RichText::new(format!("{} / {}", fmt_size(g.done), fmt_size(g.total))).size(12.0).color(p.fg2));
                            if let Some((speed, left)) = paste_eta(g.done, g.total, elapsed) {
                                ui.label(RichText::new(crate::i18n::tf(format!("{}/s · còn khoảng {}", fmt_size(speed), fmt_dur(left)))).size(12.0).color(p.fg3));
                            }
                            let w = ui.available_width() - 8.0;
                            if w > 40.0 {
                                ui.label(RichText::new(crate::kit::elide(ui, &g.current, w, 12.0)).size(12.0).color(p.fg3)).on_hover_text(g.current.as_str());
                            }
                        });
                    });
                });
            });
        if stop {
            j.cancel.store(true, Ordering::Relaxed);
        }
    }

    /// "Something of the same name is there": overwrite, skip those, or cancel.
    fn paste_confirm_ui(&mut self, ctx: &egui::Context, p: &Palette) {
        let Some(pend) = self.paste_confirm.as_ref() else { return };
        let conflicts: Vec<&PasteItem> = pend.items.iter().filter(|i| i.conflict).collect();
        let fresh = pend.items.len() - conflicts.len();
        // None: undecided; Some(None): cancel; Some(Some(overwrite)).
        let mut choice: Option<Option<bool>> = None;
        egui::Modal::new(egui::Id::NULL.with("od-paste-confirm"))
            .frame(egui::Frame::new().fill(p.bg2).stroke(egui::Stroke::new(1.0, p.border)).corner_radius(10).inner_margin(18))
            .show(ctx, |ui| {
                ui.set_width(modal_w(ctx, 440.0));
                ui.horizontal(|ui| {
                    crate::icons::show(ui, "alert", 18.0, warn_amber(p));
                    let title = match conflicts.as_slice() {
                        [one] => crate::i18n::tf(format!("“{}” đã có ở thư mục đích", name_of(&one.dst))),
                        many => crate::i18n::tf(format!("{} mục đã có ở thư mục đích", many.len())),
                    };
                    ui.add(egui::Label::new(RichText::new(title).family(crate::theme::semibold()).size(15.0)).wrap());
                });
                if conflicts.len() > 1 {
                    ui.add_space(6.0);
                    for c in conflicts.iter().take(6) {
                        ui.add(egui::Label::new(RichText::new(format!("•  {}", name_of(&c.dst))).color(p.fg2)).truncate());
                    }
                    if conflicts.len() > 6 {
                        ui.label(RichText::new(crate::i18n::tf(format!("… và {} mục khác", conflicts.len() - 6))).color(p.fg3));
                    }
                }
                ui.add_space(8.0);
                ui.add(egui::Label::new(RichText::new(crate::i18n::t("Ghi đè: file cùng tên được thay bằng bản dán, thư mục cùng tên được gộp. Bỏ qua: chỉ dán những mục chưa có.")).size(12.5).color(p.fg2)).wrap());
                if pend.cut {
                    ui.add_space(4.0);
                    ui.add(egui::Label::new(RichText::new(crate::i18n::t("Khi không đổi chỗ thẳng được (gộp thư mục, khác ổ đĩa), bản gốc được chuyển vào Thùng rác sau khi sao chép xong.")).size(12.0).color(p.fg3)).wrap());
                }
                ui.add_space(12.0);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if crate::kit::danger_btn(ui, p, "", crate::i18n::t("Ghi đè")).clicked() {
                        choice = Some(Some(true));
                    }
                    let skip = crate::i18n::tf(format!("Bỏ qua mục trùng ({} mục còn lại)", fresh));
                    if ui.add_enabled(fresh > 0, |ui: &mut egui::Ui| crate::kit::btn(ui, p, "", &skip)).clicked() {
                        choice = Some(Some(false));
                    }
                    if crate::kit::btn(ui, p, "", crate::i18n::t("Huỷ")).clicked() {
                        choice = Some(None);
                    }
                });
                if ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) {
                    choice = Some(None);
                }
            });
        match choice {
            None => {}
            Some(None) => self.paste_confirm = None,
            Some(Some(overwrite)) => {
                if let Some(pend) = self.paste_confirm.take() {
                    self.start_paste(ctx, pend.items, pend.cut, overwrite);
                }
            }
        }
    }

    /// Starts a report on the current folder and everything under it, on its own thread.
    fn start_report(&mut self, ctx: &egui::Context, kind: ReportKind, root: PathBuf) {
        let cancel = Arc::new(AtomicBool::new(false));
        let shared = Arc::new(Mutex::new(ReportState::default()));
        let (c, s, cx, r) = (cancel.clone(), shared.clone(), ctx.clone(), root.clone());
        std::thread::spawn(move || {
            let mut list = list_dir;
            let unpop = |e: &Entry| unpopulated(&e.path);
            let ok = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| match kind {
                ReportKind::Large => large_report(&r, &mut list, &unpop, &c, &s),
                ReportKind::Dupes => dupes_report(&r, &mut list, &unpop, &|p: &Path| on_device(p), &c, &s),
            }))
            .is_ok();
            // Done even after a panic (shown as stopped), so the window never spins forever.
            let mut g = s.lock().unwrap_or_else(|e| e.into_inner());
            g.c.done = true;
            g.c.stopped |= !ok;
            drop(g);
            cx.request_repaint();
        });
        self.report = Some(Report { kind, root, cancel, shared, result: None });
    }

    /// The report window: progress while it runs, then the files (largest first) or the groups
    /// of duplicates (most space wasted first). Read only. Returns the file to show in the list.
    fn report_ui(&mut self, ctx: &egui::Context, p: &Palette) -> Option<PathBuf> {
        let t = crate::i18n::t;
        let rep = self.report.as_mut()?;
        let (c, partial) = match rep.shared.lock() {
            Ok(mut g) => {
                if g.c.done && rep.result.is_none() {
                    rep.result = Some((std::mem::take(&mut g.large), std::mem::take(&mut g.groups)));
                }
                (g.c, if rep.result.is_none() { g.large.clone() } else { vec![] })
            }
            Err(_) => (ReportCounts { done: true, ..Default::default() }, vec![]),
        };
        if !c.done {
            ctx.request_repaint_after(std::time::Duration::from_millis(200));
        }
        let (large, groups): (&[Entry], &[DupGroup]) = match &rep.result {
            Some((l, g)) => (l, g),
            None => (&partial, &[]),
        };
        let kind = rep.kind;
        let base = rep.root.clone();
        let mut close = false;
        let mut stop = false;
        let mut locate: Option<PathBuf> = None;
        egui::Modal::new(egui::Id::NULL.with("od-report"))
            .frame(egui::Frame::new().fill(p.bg2).stroke(egui::Stroke::new(1.0, p.border)).corner_radius(10).inner_margin(18))
            .show(ctx, |ui| {
                ui.set_width(modal_w(ctx, 720.0));
                ui.horizontal(|ui| {
                    crate::icons::show(ui, if kind == ReportKind::Large { "database" } else { "copy" }, 18.0, p.accent);
                    let title = if kind == ReportKind::Large { t("File lớn nhất") } else { t("File trùng nhau") };
                    ui.label(RichText::new(title).family(crate::theme::semibold()).size(15.0));
                    // Cut before the close button, which a long folder name pushed out of the window.
                    let room = (ui.available_width() - 44.0).max(40.0);
                    ui.label(RichText::new(crate::kit::elide(ui, &format!("· {}", name_of(&base)), room, 14.0)).size(14.0).color(p.fg2));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if crate::kit::icon_btn(ui, p, "x", t("Đóng (Esc)")).clicked() {
                            close = true;
                        }
                    });
                });
                ui.add_space(6.0);
                // Progress, then the summary.
                ui.horizontal_wrapped(|ui| {
                    let small = |s: String, col: Color32| RichText::new(s).size(12.0).color(col);
                    if c.done {
                        // The notes start with their own " · ".
                        ui.spacing_mut().item_spacing.x = 0.0;
                    }
                    if !c.done {
                        ui.add(egui::Spinner::new().size(12.0).color(p.accent));
                        let s = if c.hashing { crate::i18n::tf(format!("Đang so nội dung… {}/{} file", c.hashed, c.to_hash)) } else { crate::i18n::tf(format!("Đang đọc… {} thư mục · {} file", c.dirs, c.files)) };
                        ui.label(small(s, p.fg2));
                        if ui.link(small(t("Dừng").into(), p.accent)).clicked() {
                            stop = true;
                        }
                    } else {
                        let s = match kind {
                            ReportKind::Large => crate::i18n::tf(format!("{} file lớn nhất trong {} file · {} thư mục", large.len(), c.files, c.dirs)),
                            ReportKind::Dupes => {
                                let wasted: u64 = groups.iter().map(dup_wasted).sum();
                                crate::i18n::tf(format!("{} nhóm trùng · thừa {} · đã xem {} file", groups.len(), fmt_size(wasted), c.files))
                            }
                        };
                        ui.label(small(s, p.fg2));
                    }
                    let mut notes = String::new();
                    if c.stopped {
                        notes += t(" · đã dừng");
                    }
                    if c.capped {
                        notes += &crate::i18n::tf(format!(" · chỉ xem {} file đầu", DUP_MAX_FILES));
                    }
                    if c.skipped > 0 {
                        notes += &crate::i18n::tf(format!(" · bỏ qua {} thư mục chưa có trên máy", c.skipped));
                    }
                    if c.cloud > 0 {
                        notes += &crate::i18n::tf(format!(" · {} file chỉ trên mạng không được so", c.cloud));
                    }
                    if !notes.is_empty() {
                        ui.label(small(notes, p.fg3));
                    }
                });
                ui.add(egui::Label::new(RichText::new(t("Chỉ đọc: không xoá hay đổi gì. Bấm một dòng để tới file đó trong danh sách.")).size(11.5).color(p.fg3)).wrap());
                ui.add_space(8.0);
                egui::Frame::new().fill(p.bg).stroke(egui::Stroke::new(1.0, p.border)).corner_radius(8).inner_margin(4).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    // A short window keeps the buttons under the list on screen.
                    let list_h = (ctx.content_rect().height() - 320.0).clamp(140.0, 420.0);
                    egui::ScrollArea::vertical().id_salt("od-report-scroll").max_height(list_h).min_scrolled_height(list_h.min(240.0)).auto_shrink([false, true]).show(ui, |ui| {
                        let empty = match kind {
                            ReportKind::Large => large.is_empty(),
                            ReportKind::Dupes => groups.is_empty(),
                        };
                        if empty {
                            ui.vertical_centered(|ui| {
                                ui.add_space(40.0);
                                if c.done {
                                    let s = if c.stopped { t("Đã dừng trước khi tìm thấy gì.") } else if kind == ReportKind::Large { t("Không có file nào ở đây.") } else { t("Không có file trùng nhau.") };
                                    ui.label(RichText::new(s).color(p.fg2));
                                } else {
                                    ui.add(egui::Spinner::new().size(18.0).color(p.accent));
                                }
                                ui.add_space(40.0);
                            });
                            return;
                        }
                        let mut row = |ui: &mut egui::Ui, e: &Entry, right: String, state: bool| {
                            let r = report_row(ui, p, e, &base, &right, state).on_hover_text(e.path.display().to_string());
                            if r.clicked() {
                                locate = Some(e.path.clone());
                            }
                            r.context_menu(|ui| {
                                if ui.button(t("Tới file này")).clicked() {
                                    locate = Some(e.path.clone());
                                    ui.close();
                                }
                                if ui.button(t("Sao chép đường dẫn")).clicked() {
                                    ui.ctx().copy_text(e.path.display().to_string());
                                    crate::kit::toast(ui.ctx(), crate::kit::Kind::Info, crate::i18n::tf(format!("Đã sao chép {} đường dẫn", 1)));
                                    ui.close();
                                }
                            });
                        };
                        match kind {
                            ReportKind::Large => {
                                for e in large {
                                    row(ui, e, fmt_size(e.size), true);
                                }
                            }
                            ReportKind::Dupes => {
                                for (gi, g) in groups.iter().enumerate() {
                                    if gi > 0 {
                                        ui.add_space(6.0);
                                    }
                                    let head = crate::i18n::tf(format!("{} bản · mỗi bản {} · thừa {}", g.items.len(), fmt_size(g.size), fmt_size(dup_wasted(g))));
                                    ui.horizontal(|ui| {
                                        ui.add_space(8.0);
                                        ui.label(RichText::new(head).size(12.0).family(crate::theme::semibold()).color(p.fg2));
                                    });
                                    for e in &g.items {
                                        row(ui, e, fmt_time(e.mtime), false);
                                    }
                                }
                            }
                        }
                    });
                });
                ui.add_space(12.0);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if crate::kit::btn(ui, p, "", t("Đóng")).clicked() {
                        close = true;
                    }
                    let has = !large.is_empty() || !groups.is_empty();
                    if c.done && has && crate::kit::btn(ui, p, "copy", t("Sao chép báo cáo")).on_hover_text(t("Sao chép danh sách dạng văn bản")).clicked() {
                        ui.ctx().copy_text(report_text(kind, large, groups));
                        crate::kit::toast(ui.ctx(), crate::kit::Kind::Info, t("Đã sao chép báo cáo"));
                    }
                    if c.done && crate::kit::btn(ui, p, "refresh", t("Chạy lại")).clicked() {
                        stop = true;
                    }
                });
                if ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) {
                    close = true;
                }
            });
        let done = c.done;
        if close {
            self.report = None;
        } else if stop {
            if done {
                // "Chạy lại": the same report again, on the same folder.
                self.start_report(ctx, kind, base);
            } else if let Some(r) = &self.report {
                r.cancel.store(true, Ordering::Relaxed);
            }
        }
        locate
    }
}

/// A row of a report: the icon, the name (and where it is under `base`), `right` at the end
/// and after it, with `state`, the sync state's icon.
fn report_row(ui: &mut egui::Ui, p: &Palette, e: &Entry, base: &Path, right: &str, state: bool) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 30.0), Sense::click());
    if !ui.is_rect_visible(rect) {
        return resp;
    }
    if resp.hovered() {
        ui.painter().rect_filled(rect, 6.0, p.fg.gamma_multiply(0.06));
    }
    let cy = rect.center().y;
    let right_g = ui.painter().layout_no_wrap(right.to_string(), egui::FontId::proportional(12.5), p.fg2);
    // The icon has a place of its own, so the sizes line up.
    let state_w = if state { 22.0 } else { 0.0 };
    let right_w = right_g.size().x + state_w;
    let avail = (rect.width() - 30.0 - right_w - 24.0).max(40.0);
    let name = crate::kit::elide(ui, &e.name, (avail * 0.6).max(60.0), 13.0);
    let rel = rel_parent(&e.path, base);
    let painter = ui.painter();
    paint_icon(ui, egui::pos2(rect.left() + 15.0, cy), 16.0, e, p);
    if state {
        crate::icons::paint(ui, egui::Rect::from_center_size(egui::pos2(rect.right() - 15.0, cy), egui::Vec2::splat(14.0)), state_icon(e.state), 14.0, badge(e.state, p.dark).1);
    }
    painter.galley(egui::pos2(rect.right() - 8.0 - right_w, cy - right_g.size().y / 2.0), right_g, p.fg2);
    let name_g = painter.layout_no_wrap(name, egui::FontId::new(13.0, crate::theme::semibold()), p.fg);
    let name_w = name_g.size().x;
    painter.galley(egui::pos2(rect.left() + 30.0, cy - name_g.size().y / 2.0), name_g, p.fg);
    let rest = avail - name_w - 10.0;
    if !rel.is_empty() && rest > 30.0 {
        let rel = crate::kit::elide(ui, &rel, rest, 11.5);
        ui.painter().text(egui::pos2(rect.left() + 30.0 + name_w + 10.0, cy), egui::Align2::LEFT_CENTER, rel, egui::FontId::proportional(11.5), p.fg3);
    }
    resp
}

/// The columns drawn for a list `w` wide with `c` chosen.
fn shown_cols(w: f32, c: Cols) -> ShownCols {
    // Icon and the narrowest name always.
    let mut left = w - 30.0 - 160.0;
    if c.size {
        left -= 100.0;
    }
    let state_full = c.state && left >= 190.0;
    if c.state {
        left -= if state_full { 190.0 } else { 36.0 };
    }
    let modified = c.modified && left >= 140.0;
    if modified {
        left -= 140.0;
    }
    let kind = c.kind && left >= 90.0;
    ShownCols { state: c.state, state_full, kind, modified, size: c.size }
}

/// The Type column: "Thư mục", the extension in capitals, or "File".
fn type_label(e: &Entry) -> String {
    if e.dir {
        return crate::i18n::t("Thư mục").into();
    }
    let x = ext_of(&e.path);
    if x.is_empty() { crate::i18n::t("File").into() } else { x.to_uppercase() }
}

/// Puts `p` first in the recent files (once, case ignored), keeping at most `max`.
fn push_recent(list: &mut Vec<PathBuf>, p: PathBuf, max: usize) {
    list.retain(|x| !eq_ci(x, &p));
    list.insert(0, p);
    list.truncate(max);
}

/// Pins `p` (at the end) or unpins it when already there; true when it is pinned now. At most
/// `max`: pinning past that drops the oldest.
fn toggle_fav(list: &mut Vec<PathBuf>, p: PathBuf, max: usize) -> bool {
    let before = list.len();
    list.retain(|x| !eq_ci(x, &p));
    if list.len() != before {
        return false;
    }
    list.push(p);
    while list.len() > max {
        list.remove(0);
    }
    true
}

/// `base`, or "base (2)", "base (3)"… : the first name `taken` says is free.
fn free_name(base: &str, taken: &dyn Fn(&str) -> bool) -> String {
    if !taken(base) {
        return base.to_string();
    }
    (2..10_000).map(|n| format!("{base} ({n})")).find(|n| !taken(n)).unwrap_or_else(|| base.to_string())
}

/// `p` once `old` is renamed to `new`: `new` for `old` itself, `new\rest` for what is under it
/// (folder names compared without case, as Windows does); `None` when `p` is elsewhere.
fn rebase(p: &Path, old: &Path, new: &Path) -> Option<PathBuf> {
    let (pc, oc): (Vec<_>, Vec<_>) = (p.components().collect(), old.components().collect());
    if oc.is_empty() || pc.len() < oc.len() || !pc.iter().zip(&oc).all(|(a, b)| eq_ci(Path::new(a.as_os_str()), Path::new(b.as_os_str()))) {
        return None;
    }
    let mut out = new.to_path_buf();
    for c in &pc[oc.len()..] {
        out.push(c.as_os_str());
    }
    Some(out)
}

/// The path typed in "Đi tới đường dẫn": quotes and spaces around it dropped, `/` read as `\`,
/// a trailing `\` dropped. A full path (`C:\…`, `\\server\share\…`) as is; anything else is a
/// name or `sub\folder` under `cwd`. `None` when empty, or with `.` / `..` / wildcards.
fn parse_goto(input: &str, cwd: Option<&Path>) -> Option<PathBuf> {
    let s = input.trim().trim_matches('"').trim().replace('/', "\\");
    let s = s.trim_end_matches('\\');
    if s.is_empty() || s.contains(['*', '?', '<', '>', '|', '\0']) || s.starts_with(r"\\?\") {
        return None;
    }
    let parts = s.trim_start_matches('\\');
    if parts.split('\\').any(|c| c == "." || c == "..") {
        return None;
    }
    if full_path(s) {
        return Some(PathBuf::from(s));
    }
    // A bare drive ("C:"), a drive-relative or rooted path: not inside a folder we know.
    if s.contains(':') || s.starts_with('\\') {
        return None;
    }
    Some(cwd?.join(s))
}

/// An item as listed, from its attributes (nothing is read or downloaded).
fn entry_at(path: &Path) -> Option<Entry> {
    if demo::on() {
        return demo::find(path);
    }
    let m = path.metadata().ok()?;
    let mtime = m.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs());
    Some(Entry { name: name_of(path), path: path.to_path_buf(), dir: m.is_dir(), size: m.len(), mtime, state: "local" })
}

/// What Ctrl+V pastes: the copied / cut items when the clipboard still holds their paths (or
/// nothing usable as text); otherwise full paths on the clipboard, one per line, as a copy.
fn paste_sources(text: Option<&str>, clip: Option<&Clip>) -> Option<(Vec<PathBuf>, bool)> {
    let lines: Vec<&str> = text.unwrap_or("").lines().map(|l| l.trim().trim_matches('"')).filter(|l| !l.is_empty()).collect();
    if let Some(c) = clip {
        let same = lines.is_empty() || (lines.len() == c.paths.len() && lines.iter().zip(&c.paths).all(|(l, p)| eq_ci(Path::new(l), p)));
        if same {
            return Some((c.paths.clone(), c.cut));
        }
    }
    // Plain full paths only: "..\" or ".\" could name a pasted item's own folder under another
    // spelling (copied onto itself, then the "original" recycled).
    let plain = |l: &&str| full_path(l) && !l.split('\\').any(|c| c == "." || c == "..");
    if !lines.is_empty() && lines.iter().all(plain) {
        return Some((lines.iter().map(PathBuf::from).collect(), false));
    }
    // Something else was copied since: a copy still pastes, a cut is over (as in Explorer), so
    // a later Ctrl+V of unrelated text never moves the cut items.
    clip.filter(|c| !c.cut).map(|c| (c.paths.clone(), false))
}

/// The name of a copy pasted into its own folder: "a - Copy.txt", then "a - Copy (2).txt"…
fn copy_name(name: &str, dir: bool, n: usize) -> String {
    let (stem, ext) = match name.rfind('.') {
        Some(i) if i > 0 && !dir => (&name[..i], &name[i..]),
        _ => (name, ""),
    };
    if n <= 1 { format!("{stem} - Copy{ext}") } else { format!("{stem} - Copy ({n}){ext}") }
}

/// Where each of `srcs` goes when pasted into `dest`. `probe` says whether a path exists (and is
/// a folder). Into its own folder a copy gets a new name and a cut stays (left out); a folder
/// never goes into itself. `conflict`: something of that name is there already.
fn plan_paste(srcs: &[PathBuf], dest: &Path, cut: bool, probe: &dyn Fn(&Path) -> Option<bool>) -> Result<Vec<PasteItem>, String> {
    let mut out: Vec<PasteItem> = Vec::new();
    for (i, s) in srcs.iter().enumerate() {
        // The same item twice (two spellings of one path): once.
        if srcs[..i].iter().any(|x| eq_ci(x, s)) {
            continue;
        }
        if eq_ci(s, dest) || inside(dest, s) {
            return Err(crate::i18n::tf(format!("Không dán được “{}” vào chính nó.", name_of(s))));
        }
        let same = s.parent().is_some_and(|d| eq_ci(d, dest));
        if same && cut {
            continue;
        }
        let taken = |p: &Path, out: &[PasteItem]| probe(p).is_some() || out.iter().any(|i| eq_ci(&i.dst, p));
        let name = name_of(s);
        let dst = if same {
            let dir = probe(s).unwrap_or(false);
            (1..10_000).map(|n| dest.join(copy_name(&name, dir, n))).find(|p| !taken(p, &out)).ok_or_else(|| crate::i18n::tf(format!("{name} đã tồn tại")))?
        } else {
            dest.join(&name)
        };
        // Two items of one name from different folders: overwriting would replace the first
        // with the second (and a cut first is then gone for good).
        if !same && out.iter().any(|i| eq_ci(&i.dst, &dst)) {
            return Err(crate::i18n::tf(format!("Có hai mục cùng tên “{name}”: dán từng mục một.")));
        }
        let conflict = !same && taken(&dst, &out);
        out.push(PasteItem { src: s.clone(), dst, conflict });
    }
    // `X\a\a` pasted into `X`: replacing `X\a` would write over the item while it is read.
    if let Some(s) = srcs.iter().find(|s| out.iter().any(|i| i.conflict && inside(s, &i.dst))) {
        return Err(format!("{}: {}", name_of(s), in_the_way()));
    }
    Ok(out)
}

/// Where files dropped from another app go when copied into `dest`: a paste of a copy, from any
/// folder. Those already in `dest` are left out (a drop on their own folder makes no "- Copy").
fn plan_drop(srcs: &[PathBuf], dest: &Path, probe: &dyn Fn(&Path) -> Option<bool>) -> Result<Vec<PasteItem>, String> {
    // A whole drive has no name to copy it under; something else may be gone by now.
    if let Some(bad) = srcs.iter().find(|s| s.file_name().is_none() || probe(s).is_none()) {
        return Err(crate::i18n::tf(format!("Không sao chép được “{}”: chỉ nhận file và thư mục còn trên máy.", name_of(bad))));
    }
    let from_elsewhere: Vec<PathBuf> = srcs.iter().filter(|s| !s.parent().is_some_and(|d| eq_ci(d, dest))).cloned().collect();
    plan_paste(&from_elsewhere, dest, false, probe)
}

/// Where the mouse is in this window, also while another app drags files over it (egui gets no
/// pointer events then). None when it cannot be told.
fn drag_pos(ctx: &egui::Context) -> Option<egui::Pos2> {
    #[cfg(windows)]
    if let Some(win) = ctx.input(|i| i.viewport().inner_rect) {
        let mut pt = windows::Win32::Foundation::POINT::default();
        if unsafe { windows::Win32::UI::WindowsAndMessaging::GetCursorPos(&mut pt) }.is_ok() {
            return Some(in_window(pt.x, pt.y, win, ctx.pixels_per_point()));
        }
    }
    ctx.input(|i| i.pointer.latest_pos())
}

/// A screen position in pixels as a position in the window whose content is `win` (screen points).
#[cfg_attr(not(windows), allow(dead_code))]
fn in_window(x: i32, y: i32, win: egui::Rect, ppp: f32) -> egui::Pos2 {
    (egui::pos2(x as f32 / ppp, y as f32 / ppp) - win.min).to_pos2()
}

/// The CF_HDROP clipboard block for `paths`: a DROPFILES header (20 bytes: where the list starts,
/// a point, two flags), then the paths in UTF-16, each ending with a NUL, and one more NUL.
#[cfg(windows)]
fn hdrop_block(paths: &[PathBuf]) -> Vec<u8> {
    use std::os::windows::ffi::OsStrExt;
    let mut out = Vec::new();
    // pFiles, pt.x, pt.y, fNC, fWide (the paths are UTF-16).
    for v in [20u32, 0, 0, 0, 1] {
        out.extend_from_slice(&v.to_le_bytes());
    }
    for p in paths {
        // The shell takes only "\".
        for c in p.as_os_str().encode_wide().map(|c| if c == u16::from(b'/') { u16::from(b'\\') } else { c }) {
            out.extend_from_slice(&c.to_le_bytes());
        }
        out.extend_from_slice(&[0, 0]);
    }
    out.extend_from_slice(&[0, 0]);
    out
}

/// Files and text on the system clipboard at once, which egui cannot do. Declared by hand: these
/// parts of the `windows` crate are not turned on.
#[cfg(windows)]
mod clip_files {
    use std::ffi::c_void;
    use std::path::PathBuf;

    const CF_UNICODETEXT: u32 = 13;
    const CF_HDROP: u32 = 15;
    const GMEM_MOVEABLE: u32 = 2;

    #[link(name = "user32")]
    extern "system" {
        fn OpenClipboard(owner: *mut c_void) -> i32;
        fn EmptyClipboard() -> i32;
        fn SetClipboardData(format: u32, mem: *mut c_void) -> *mut c_void;
        fn CloseClipboard() -> i32;
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn GlobalAlloc(flags: u32, bytes: usize) -> *mut c_void;
        fn GlobalLock(mem: *mut c_void) -> *mut c_void;
        fn GlobalUnlock(mem: *mut c_void) -> i32;
        fn GlobalFree(mem: *mut c_void) -> *mut c_void;
    }

    /// A global memory block, freed unless the clipboard took it.
    struct Block(*mut c_void);

    impl Block {
        fn new(data: &[u8]) -> Option<Block> {
            // SAFETY: the block is as long as `data`, and written only while locked.
            unsafe {
                let b = Block(GlobalAlloc(GMEM_MOVEABLE, data.len()));
                if b.0.is_null() {
                    return None;
                }
                let to = GlobalLock(b.0);
                if to.is_null() {
                    return None;
                }
                std::ptr::copy_nonoverlapping(data.as_ptr(), to.cast::<u8>(), data.len());
                GlobalUnlock(b.0);
                Some(b)
            }
        }

        /// Hands the block to the open clipboard.
        fn give(mut self, format: u32) -> bool {
            // SAFETY: a block of this struct; once taken it belongs to Windows and is not freed here.
            let ok = !unsafe { SetClipboardData(format, self.0) }.is_null();
            if ok {
                self.0 = std::ptr::null_mut();
            }
            ok
        }
    }

    impl Drop for Block {
        fn drop(&mut self) {
            if !self.0.is_null() {
                // SAFETY: allocated by `new` and not taken by the clipboard.
                unsafe { GlobalFree(self.0) };
            }
        }
    }

    /// Replaces the clipboard with `paths` as files and `text`. False when either is missing
    /// there: the caller then copies the text alone.
    pub fn put(paths: &[PathBuf], text: &str) -> bool {
        let utf16: Vec<u8> = text.encode_utf16().chain([0]).flat_map(u16::to_le_bytes).collect();
        // Both made before the clipboard is emptied.
        let (Some(files), Some(text)) = (Block::new(&super::hdrop_block(paths)), Block::new(&utf16)) else { return false };
        // SAFETY: called on the UI thread; the window handle is its own active window, or null.
        unsafe {
            let owner = windows::Win32::UI::Input::KeyboardAndMouse::GetActiveWindow().0;
            // Another app may hold the clipboard for a moment.
            let open = (0..5).any(|n| {
                if n > 0 {
                    std::thread::sleep(std::time::Duration::from_millis(5));
                }
                OpenClipboard(owner) != 0
            });
            if !open {
                return false;
            }
            let ok = EmptyClipboard() != 0 && files.give(CF_HDROP) && text.give(CF_UNICODETEXT);
            CloseClipboard();
            ok
        }
    }
}

#[cfg(not(windows))]
mod clip_files {
    pub fn put(_paths: &[std::path::PathBuf], _text: &str) -> bool {
        false
    }
}

/// Bytes under `p` (a file's own size; links are not followed).
fn tree_bytes(p: &Path) -> u64 {
    let Ok(m) = p.symlink_metadata() else { return 0 };
    if m.file_type().is_symlink() {
        return 0;
    }
    if m.is_dir() {
        std::fs::read_dir(p).map(|rd| rd.flatten().map(|c| tree_bytes(&c.path())).sum()).unwrap_or(0)
    } else {
        m.len()
    }
}

/// Where a file is written while it is copied.
fn part_path(dst: &Path) -> PathBuf {
    let mut s = dst.as_os_str().to_os_string();
    s.push(PART_SUFFIX);
    PathBuf::from(s)
}

/// Creates a new part file for `dst`: `part_path(dst)`, or a numbered one when a file of that
/// name is there (a user's file, or one left by a crash), never truncating anything.
fn create_part(dst: &Path) -> std::io::Result<(PathBuf, std::fs::File)> {
    let first = part_path(dst);
    for n in 1..100 {
        let p = if n == 1 {
            first.clone()
        } else {
            let mut s = first.as_os_str().to_os_string();
            s.push(n.to_string());
            PathBuf::from(s)
        };
        match std::fs::OpenOptions::new().write(true).create_new(true).open(&p) {
            Ok(f) => return Ok((p, f)),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    Err(std::io::Error::new(std::io::ErrorKind::AlreadyExists, name_of(&first)))
}

/// The real path of `p` (links, junctions and 8.3 names resolved), or of its folder joined
/// with its name when `p` is not there yet.
fn real_path(p: &Path) -> Option<PathBuf> {
    std::fs::canonicalize(p).ok().or_else(|| Some(std::fs::canonicalize(p.parent()?).ok()?.join(p.file_name()?)))
}

/// `dst` is `src` itself or inside it under another spelling (a short name, a junction): a
/// paste would copy a folder into itself forever, or (a cut) recycle what it just merged into.
fn same_or_inside(src: &Path, dst: &Path) -> bool {
    match (real_path(src), real_path(dst)) {
        (Some(a), Some(b)) => eq_ci(&a, &b) || inside(&b, &a),
        _ => false,
    }
}

/// Why an item inside the very folder it would be merged into is refused.
fn in_the_way() -> &'static str {
    crate::i18n::t("đang nằm trong thư mục cùng tên sẽ bị ghi đè; hãy đổi tên một trong hai trước")
}

/// Puts `from` at `to`. Without `replace` nothing there is ever replaced, not even a file that
/// came in a moment ago: an AlreadyExists error, decided by Windows in one step.
fn put(from: &Path, to: &Path, replace: bool) -> std::io::Result<()> {
    if replace {
        return std::fs::rename(from, to);
    }
    rename_new(from, to).map_err(|e| if e.kind() == std::io::ErrorKind::AlreadyExists { taken_err(to) } else { e })
}

fn taken_err(p: &Path) -> std::io::Error {
    let name = name_of(p);
    std::io::Error::new(std::io::ErrorKind::AlreadyExists, crate::i18n::tf(format!("{name} đã tồn tại")))
}

fn stopped_err() -> std::io::Error {
    std::io::Error::new(std::io::ErrorKind::Interrupted, crate::i18n::t("đã dừng"))
}

/// Copies file `src` to `dst` through `<dst>.devsuite-part` (renamed over `dst` once whole, so
/// a stopped copy never leaves half a file in place of the old one), keeping its modified time.
/// A file at `dst` is replaced only with `replace` (see `put`).
fn copy_file(src: &Path, dst: &Path, replace: bool, prog: &Mutex<PasteProg>, cancel: &AtomicBool) -> std::io::Result<()> {
    use std::io::{Read, Write};
    if !replace && dst.symlink_metadata().is_ok() {
        return Err(taken_err(dst));
    }
    let mut r = std::fs::File::open(src)?;
    let (part, mut w) = create_part(dst)?;
    let res = (|| {
        let mtime = r.metadata().ok().and_then(|m| m.modified().ok());
        let mut buf = vec![0u8; COPY_CHUNK];
        loop {
            if cancel.load(Ordering::Relaxed) {
                return Err(stopped_err());
            }
            let n = r.read(&mut buf)?;
            if n == 0 {
                break;
            }
            w.write_all(&buf[..n])?;
            if let Ok(mut g) = prog.lock() {
                g.done += n as u64;
            }
        }
        w.flush()?;
        if let Some(t) = mtime {
            let _ = w.set_modified(t);
        }
        if dst.exists() {
            // On the disk before the old file goes: a power cut must not leave neither.
            w.sync_all()?;
        }
        drop(w);
        put(&part, dst, replace)
    })();
    if res.is_err() {
        // Only the part file this copy created (never one that was there).
        let _ = std::fs::remove_file(&part);
    }
    res
}

/// Copies `src` (a file, or a folder and everything in it) to `dst`, merging into a folder that
/// is there; files there are replaced only with `replace`. Links are not copied.
fn copy_tree(src: &Path, dst: &Path, replace: bool, prog: &Mutex<PasteProg>, cancel: &AtomicBool) -> std::io::Result<()> {
    if cancel.load(Ordering::Relaxed) {
        return Err(stopped_err());
    }
    let m = src.symlink_metadata()?;
    if m.file_type().is_symlink() {
        return Err(std::io::Error::other(crate::i18n::tf(format!("bỏ qua liên kết {}", name_of(src)))));
    }
    if m.is_dir() {
        if dst.is_file() {
            return Err(std::io::Error::other(crate::i18n::tf(format!("đã có file tên {}", name_of(dst)))));
        }
        std::fs::create_dir_all(dst)?;
        for c in std::fs::read_dir(src)? {
            let c = c?;
            copy_tree(&c.path(), &dst.join(c.file_name()), replace, prog, cancel)?;
        }
        Ok(())
    } else {
        if dst.is_dir() {
            return Err(std::io::Error::other(crate::i18n::tf(format!("đã có thư mục tên {}", name_of(dst)))));
        }
        copy_file(src, dst, replace, prog, cancel)
    }
}

/// Moves `it`: a rename when nothing is in the way (or a file replaces a file); otherwise (a
/// folder merged, another drive) a copy, then the original goes to the Recycle Bin (never
/// deleted for good). Without `replace` nothing at the target is replaced or merged into.
fn move_item(it: &PasteItem, replace: bool, prog: &Mutex<PasteProg>, cancel: &AtomicBool) -> std::io::Result<()> {
    let bytes = tree_bytes(&it.src);
    let src_dir = it.src.is_dir();
    let dst_meta = it.dst.symlink_metadata().ok();
    if dst_meta.as_ref().is_none_or(|m| !src_dir && m.is_file()) {
        match put(&it.src, &it.dst, replace) {
            Ok(()) => {
                if let Ok(mut g) = prog.lock() {
                    g.done += bytes;
                }
                return Ok(());
            }
            Err(e) if !replace && e.kind() == std::io::ErrorKind::AlreadyExists => return Err(e),
            // Another drive, most often: copied below.
            Err(_) => {}
        }
    }
    if !replace && it.dst.symlink_metadata().is_ok() {
        return Err(taken_err(&it.dst));
    }
    copy_tree(&it.src, &it.dst, replace, prog, cancel)?;
    recycle(std::slice::from_ref(&it.src)).map_err(std::io::Error::other)
}

/// The paste thread: copies or moves `items` (conflicting ones only with `overwrite`), item by
/// item, reporting into `prog`; stops between pieces when `cancel` is set.
fn run_paste(items: &[PasteItem], cut: bool, overwrite: bool, prog: &Mutex<PasteProg>, cancel: &AtomicBool) {
    let todo: Vec<&PasteItem> = items.iter().filter(|i| overwrite || !i.conflict).collect();
    let total: u64 = todo.iter().map(|i| tree_bytes(&i.src)).sum();
    if let Ok(mut g) = prog.lock() {
        g.items = todo.len();
        g.skipped = items.len() - todo.len();
        g.total = total;
    }
    for it in todo {
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        if let Ok(mut g) = prog.lock() {
            g.current = name_of(&it.src);
        }
        // Something of that name came in since the paste was planned (OneDrive synced it): left
        // alone. "Replace" was agreed to only for the items the question named.
        let replace = overwrite && it.conflict;
        if !replace && it.dst.symlink_metadata().is_ok() {
            if let Ok(mut g) = prog.lock() {
                g.skipped += 1;
            }
            continue;
        }
        let r = if same_or_inside(&it.src, &it.dst) {
            Err(std::io::Error::other(crate::i18n::t("không dán được vào chính nó")))
        } else if it.src.is_dir() && same_or_inside(&it.dst, &it.src) {
            // As in `plan_paste`, for another spelling of the path (a junction, a short name).
            Err(std::io::Error::other(in_the_way()))
        } else if cut {
            move_item(it, replace, prog, cancel)
        } else {
            copy_tree(&it.src, &it.dst, replace, prog, cancel)
        };
        if let Ok(mut g) = prog.lock() {
            match r {
                Ok(()) => g.items_done += 1,
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                // The file came in while this one was being copied: skipped, as above.
                Err(e) if !replace && e.kind() == std::io::ErrorKind::AlreadyExists && it.src.is_file() => g.skipped += 1,
                Err(e) => g.errors.push(format!("{}: {e}", name_of(&it.src))),
            }
        }
    }
    if let Ok(mut g) = prog.lock() {
        g.stopped = cancel.load(Ordering::Relaxed);
        g.finished = true;
    }
}

/// Walks the files under `root` (depth first), never into folders whose contents are not on
/// this device (`unpop`), nor `node_modules` / `.git` with `skip_heavy`. `on` gets each file
/// and each folder read, and returns false to stop. Returns true when cancelled.
fn walk_files(root: &Path, list: &mut dyn FnMut(&Path) -> std::io::Result<Vec<Entry>>, unpop: &dyn Fn(&Entry) -> bool, skip_heavy: bool, cancel: &AtomicBool, on: &mut dyn FnMut(Walk) -> bool) -> bool {
    let mut stack = vec![root.to_path_buf()];
    while let Some(d) = stack.pop() {
        if cancel.load(Ordering::Relaxed) {
            return true;
        }
        let mut skipped = 0;
        for e in list(&d).unwrap_or_default() {
            if e.dir {
                if skip_heavy && is_heavy(&e.name) {
                    continue;
                }
                if unpop(&e) {
                    skipped += 1;
                } else {
                    stack.push(e.path);
                }
            } else if !on(Walk::File(e)) {
                return false;
            }
        }
        if !on(Walk::Dir { skipped }) {
            return false;
        }
    }
    false
}

/// Keeps the `n` largest files of `v` (largest first, ties by path).
fn finish_top(v: &mut Vec<Entry>, n: usize) {
    v.sort_by(|a, b| b.size.cmp(&a.size).then_with(|| a.path.cmp(&b.path)));
    v.truncate(n);
}

/// Adds `e` to the running top `n`, trimming it now and then.
fn push_top(v: &mut Vec<Entry>, e: Entry, n: usize) {
    v.push(e);
    if v.len() >= n.max(1) * 2 {
        finish_top(v, n);
    }
}

/// The large files report: the LARGE_TOP largest files (by their reported size: online-only
/// files count, nothing is downloaded).
fn large_report(root: &Path, list: &mut dyn FnMut(&Path) -> std::io::Result<Vec<Entry>>, unpop: &dyn Fn(&Entry) -> bool, cancel: &AtomicBool, st: &Mutex<ReportState>) {
    let mut top = Vec::new();
    let mut last = std::time::Instant::now();
    let stopped = walk_files(root, list, unpop, false, cancel, &mut |w| {
        match w {
            Walk::File(e) => {
                push_top(&mut top, e, LARGE_TOP);
                if let Ok(mut g) = st.lock() {
                    g.c.files += 1;
                }
            }
            Walk::Dir { skipped } => {
                let show = last.elapsed() > std::time::Duration::from_millis(150);
                if let Ok(mut g) = st.lock() {
                    g.c.dirs += 1;
                    g.c.skipped += skipped;
                    if show {
                        let mut s = top.clone();
                        finish_top(&mut s, LARGE_TOP);
                        g.large = s;
                    }
                }
                if show {
                    last = std::time::Instant::now();
                }
            }
        }
        true
    });
    finish_top(&mut top, LARGE_TOP);
    if let Ok(mut g) = st.lock() {
        g.large = top;
        g.c.stopped = stopped;
    }
}

/// Files that may be duplicates: those on this device in groups of the same size (2 or more,
/// not empty), largest first; and how many were left out for being online only.
fn size_groups(files: Vec<Entry>) -> (Vec<Vec<Entry>>, usize) {
    let mut by: HashMap<u64, Vec<Entry>> = HashMap::new();
    let mut cloud = 0;
    for e in files {
        if e.dir || e.size == 0 {
            continue;
        }
        if e.state == "cloud" {
            cloud += 1;
            continue;
        }
        by.entry(e.size).or_default().push(e);
    }
    let mut v: Vec<Vec<Entry>> = by.into_values().filter(|g| g.len() > 1).collect();
    v.sort_by(|a, b| b[0].size.cmp(&a[0].size).then_with(|| a[0].path.cmp(&b[0].path)));
    (v, cloud)
}

/// Files with the same hash, in groups of 2 or more (paths sorted).
fn group_by_hash(items: Vec<(Entry, [u8; 32])>) -> Vec<DupGroup> {
    let mut by: HashMap<[u8; 32], Vec<Entry>> = HashMap::new();
    for (e, h) in items {
        by.entry(h).or_default().push(e);
    }
    by.into_values()
        .filter(|g| g.len() > 1)
        .map(|mut g| {
            g.sort_by(|a, b| a.path.cmp(&b.path));
            DupGroup { size: g[0].size, items: g }
        })
        .collect()
}

/// Space the extra copies take.
fn dup_wasted(g: &DupGroup) -> u64 {
    g.size.saturating_mul(g.items.len().saturating_sub(1) as u64)
}

/// The SHA-256 of a file (`None`: unreadable, or stopped).
fn hash_file(path: &Path, cancel: &AtomicBool) -> Option<[u8; 32]> {
    if demo::on() {
        // Made-up files of one size are copies of each other.
        return Some([1; 32]);
    }
    use sha2::{Digest, Sha256};
    use std::io::Read;
    let mut f = std::fs::File::open(path).ok()?;
    let mut h = Sha256::new();
    let mut buf = vec![0u8; COPY_CHUNK];
    loop {
        if cancel.load(Ordering::Relaxed) {
            return None;
        }
        let n = f.read(&mut buf).ok()?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Some(h.finalize().into())
}

/// The duplicates report: files of the same size, then the same SHA-256. Only files on this
/// device are read (`local`, checked again just before); online-only ones are counted, not read.
/// Stopped while comparing, it keeps the groups found so far.
fn dupes_report(root: &Path, list: &mut dyn FnMut(&Path) -> std::io::Result<Vec<Entry>>, unpop: &dyn Fn(&Entry) -> bool, local: &dyn Fn(&Path) -> bool, cancel: &AtomicBool, st: &Mutex<ReportState>) {
    let mut files = Vec::new();
    let mut capped = false;
    let stopped = walk_files(root, list, unpop, true, cancel, &mut |w| {
        match w {
            Walk::File(e) => {
                files.push(e);
                if let Ok(mut g) = st.lock() {
                    g.c.files += 1;
                }
                if files.len() >= DUP_MAX_FILES {
                    capped = true;
                    return false;
                }
            }
            Walk::Dir { skipped } => {
                if let Ok(mut g) = st.lock() {
                    g.c.dirs += 1;
                    g.c.skipped += skipped;
                }
            }
        }
        true
    });
    if stopped {
        if let Ok(mut g) = st.lock() {
            g.c.stopped = true;
        }
        return;
    }
    let (groups, mut cloud) = size_groups(files);
    if let Ok(mut g) = st.lock() {
        g.c.capped = capped;
        g.c.hashing = true;
        g.c.to_hash = groups.iter().map(Vec::len).sum();
        g.c.cloud = cloud;
    }
    let mut out = Vec::new();
    for group in groups {
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        let mut hashed = Vec::new();
        for e in group {
            if cancel.load(Ordering::Relaxed) {
                break;
            }
            if !local(&e.path) {
                cloud += 1;
            } else if let Some(h) = hash_file(&e.path, cancel) {
                hashed.push((e, h));
            }
            if let Ok(mut g) = st.lock() {
                g.c.hashed += 1;
                g.c.cloud = cloud;
            }
        }
        out.extend(group_by_hash(hashed));
    }
    out.sort_by(|a, b| dup_wasted(b).cmp(&dup_wasted(a)).then_with(|| a.items[0].path.cmp(&b.items[0].path)));
    if let Ok(mut g) = st.lock() {
        g.groups = out;
        g.c.stopped = cancel.load(Ordering::Relaxed);
    }
}

/// A report as text (Copy báo cáo): "size<TAB>path" lines, or the groups of duplicates.
fn report_text(kind: ReportKind, large: &[Entry], groups: &[DupGroup]) -> String {
    match kind {
        ReportKind::Large => large.iter().map(|e| format!("{}\t{}", fmt_size(e.size), e.path.display())).collect::<Vec<_>>().join("\r\n"),
        ReportKind::Dupes => groups
            .iter()
            .map(|g| {
                let mut s = format!("# {} × {}", g.items.len(), fmt_size(g.size));
                for e in &g.items {
                    s += "\r\n";
                    s += &e.path.display().to_string();
                }
                s
            })
            .collect::<Vec<_>>()
            .join("\r\n\r\n"),
    }
}

/// A warning colour (extension change), readable on light and dark pages.
fn warn_amber(p: &Palette) -> Color32 {
    if p.dark { Color32::from_rgb(0xf0, 0xb4, 0x50) } else { Color32::from_rgb(0x9a, 0x5b, 0x00) }
}

/// The kind of an item, for the kind filter.
fn kind_of(e: &Entry) -> Kind {
    if e.dir {
        return Kind::Folder;
    }
    let ext = ext_of(&e.path);
    match ext.as_str() {
        x if is_image_ext(x) => Kind::Image,
        "svg" | "ico" | "heic" | "heif" | "tif" | "tiff" | "avif" | "psd" => Kind::Image,
        "pdf" | "doc" | "docx" | "xls" | "xlsx" | "xlsm" | "csv" | "ppt" | "pptx" | "odt" | "ods" | "odp" | "rtf" | "txt" | "md" | "markdown" | "one" | "epub" => Kind::Doc,
        "mp4" | "mov" | "mkv" | "avi" | "webm" | "wmv" | "m4v" | "mp3" | "wav" | "flac" | "m4a" | "aac" | "ogg" | "wma" => Kind::Media,
        "zip" | "rar" | "7z" | "tar" | "gz" | "tgz" | "bz2" | "xz" | "zst" | "cab" | "iso" => Kind::Archive,
        x if is_text_ext(x) => Kind::Code,
        _ => Kind::All,
    }
}

/// `e` is shown under kind filter `k` (`All` shows everything; files of no known kind only there).
fn kind_matches(k: Kind, e: &Entry) -> bool {
    k == Kind::All || kind_of(e) == k
}

/// `e` is shown under sync filter `f` ("on this device" includes the pinned ones).
fn sync_matches(f: SyncFilter, e: &Entry) -> bool {
    match f {
        SyncFilter::All => true,
        SyncFilter::Cloud => e.state == "cloud",
        SyncFilter::OnDevice => e.state != "cloud",
        SyncFilter::Pinned => e.state == "pinned",
    }
}

fn sync_label(f: SyncFilter) -> &'static str {
    let t = crate::i18n::t;
    match f {
        SyncFilter::All => t("Mọi trạng thái"),
        SyncFilter::Cloud => t("Chỉ trên mạng"),
        SyncFilter::OnDevice => t("Có trên máy này"),
        SyncFilter::Pinned => t("Luôn giữ trên máy này"),
    }
}

/// The text of the kind / sync filter menu: the kind, the sync state, or both.
fn filter_label(k: Kind, s: SyncFilter) -> String {
    match (k == Kind::All, s == SyncFilter::All) {
        (_, true) => kind_label(k).to_string(),
        (true, false) => sync_label(s).to_string(),
        (false, false) => format!("{} · {}", kind_label(k), sync_label(s)),
    }
}

fn kind_label(k: Kind) -> &'static str {
    let t = crate::i18n::t;
    match k {
        Kind::All => t("Mọi loại"),
        Kind::Folder => t("Thư mục"),
        Kind::Image => t("Ảnh"),
        Kind::Doc => t("Tài liệu"),
        Kind::Media => t("Video, nhạc"),
        Kind::Archive => t("File nén"),
        Kind::Code => t("Mã, cấu hình"),
    }
}

/// The list order: folders first, then by `k` (`asc` or not); ties by name for Type.
fn cmp_entries(a: &Entry, b: &Entry, k: SortKey, asc: bool, sizes: &HashMap<PathBuf, SizeSum>) -> std::cmp::Ordering {
    // As Explorer: "file2" before "file10"; equal keys by name, so the order never jumps.
    let name = || natural_cmp(&a.name, &b.name);
    let o = match k {
        SortKey::Name => name(),
        SortKey::State => a.state.cmp(b.state).then_with(name),
        SortKey::Modified => a.mtime.cmp(&b.mtime).then_with(name),
        SortKey::Size => entry_bytes(a, sizes).cmp(&entry_bytes(b, sizes)).then_with(name),
        SortKey::Type => {
            let ty = |e: &Entry| if e.dir { String::new() } else { ext_of(&e.path) };
            ty(a).cmp(&ty(b)).then_with(name)
        }
    };
    b.dir.cmp(&a.dir).then(if asc { o } else { o.reverse() })
}

/// Names compared as Explorer does: case ignored, runs of digits by their value ("2" < "10",
/// "007" = "7" then the shorter first); fully equal ones by their exact text.
fn natural_cmp(a: &str, b: &str) -> std::cmp::Ordering {
    use std::cmp::Ordering;
    // Lower-cased as it goes, not into two new strings: this runs for every pair of a sort, and
    // the list is sorted again each frame.
    fn low(s: &str) -> impl Iterator<Item = char> + '_ {
        s.chars().flat_map(char::to_lowercase)
    }
    fn run(it: &mut std::iter::Peekable<impl Iterator<Item = char>>) -> String {
        let mut s = String::new();
        while let Some(c) = it.next_if(char::is_ascii_digit) {
            s.push(c);
        }
        s
    }
    let (mut x, mut y) = (low(a).peekable(), low(b).peekable());
    loop {
        match (x.peek().copied(), y.peek().copied()) {
            (None, None) => return low(a).cmp(low(b)).then_with(|| a.cmp(b)),
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(c), Some(d)) if c.is_ascii_digit() && d.is_ascii_digit() => {
                let (ra, rb) = (run(&mut x), run(&mut y));
                let (ta, tb) = (ra.trim_start_matches('0'), rb.trim_start_matches('0'));
                let o = ta.len().cmp(&tb.len()).then_with(|| ta.cmp(tb)).then_with(|| ra.len().cmp(&rb.len()));
                if o != Ordering::Equal {
                    return o;
                }
            }
            (Some(c), Some(d)) => {
                if c != d {
                    return c.cmp(&d);
                }
                x.next();
                y.next();
            }
        }
    }
}

/// The folders among `items` as (name, path), sorted by name as the list does.
fn subfolders(items: &[Entry]) -> Vec<(String, PathBuf)> {
    let mut v: Vec<(String, PathBuf)> = items.iter().filter(|e| e.dir).map(|e| (e.name.clone(), e.path.clone())).collect();
    v.sort_by(|(a, _), (b, _)| natural_cmp(a, b));
    v
}

/// What a folder's listed items hold, by sync state (files only).
#[derive(Clone, Copy, Default, Debug, PartialEq)]
struct Breakdown {
    files: u64,
    dirs: u64,
    local: u64,
    pinned: u64,
    cloud: u64,
}

fn breakdown(items: &[Entry]) -> Breakdown {
    let mut b = Breakdown::default();
    for e in items {
        if e.dir {
            b.dirs += 1;
            continue;
        }
        b.files += 1;
        match e.state {
            "cloud" => b.cloud += e.size,
            "pinned" => b.pinned += e.size,
            _ => b.local += e.size,
        }
    }
    b
}

/// `part` of `total` as 0..=1 (0 when total is 0).
fn share(part: u64, total: u64) -> f32 {
    if total == 0 { 0.0 } else { (part as f64 / total as f64).clamp(0.0, 1.0) as f32 }
}

/// The most a search result's name may take of `avail` so its folder (`rel_w` wide, after a
/// `gap`) still shows: all but the folder, the folder taking at most 45%.
fn name_room(avail: f32, rel_w: f32, gap: f32) -> f32 {
    if !avail.is_finite() || avail <= 0.0 {
        return 0.0;
    }
    let rel = if rel_w.is_finite() { rel_w.max(0.0) } else { avail };
    (avail - rel.min(avail * 0.45) - gap.max(0.0)).max(0.0)
}

/// The speed (bytes a second) and the seconds left of a paste `done` of `total` bytes after
/// `secs`: `None` for the first second or before anything is copied (too early to tell).
fn paste_eta(done: u64, total: u64, secs: f64) -> Option<(u64, u64)> {
    if secs.is_nan() || secs < 1.0 || done == 0 || total == 0 {
        return None;
    }
    let speed = done as f64 / secs;
    let left = total.saturating_sub(done) as f64 / speed;
    Some((speed.round() as u64, left.ceil().min(u64::MAX as f64) as u64))
}

/// A duration as "0:42", "12:05" or "1:02:03".
fn fmt_dur(secs: u64) -> String {
    let (h, m, s) = (secs / 3600, secs / 60 % 60, secs % 60);
    if h > 0 { format!("{h}:{m:02}:{s:02}") } else { format!("{m}:{s:02}") }
}

/// Characters selected when renaming `name`: all but the extension of a file (".gitignore" and
/// folders: all of it).
fn stem_chars(name: &str, dir: bool) -> usize {
    let n = name.chars().count();
    if dir {
        return n;
    }
    match name.rfind('.') {
        Some(i) if i > 0 => name[..i].chars().count(),
        _ => n,
    }
}

/// The extension of a file name, lower case ("" when none; ".gitignore" has none).
fn name_ext(name: &str) -> String {
    match name.rfind('.') {
        Some(i) if i > 0 => name[i + 1..].to_lowercase(),
        _ => String::new(),
    }
}

/// Renaming file `old` to `new` changes its extension (case does not count; folders never).
fn ext_changed(old: &str, new: &str, dir: bool) -> bool {
    !dir && name_ext(old) != name_ext(new)
}

/// An extension as shown in the warning: ".pdf", or "(không có)" when there is none.
fn ext_label(name: &str) -> String {
    let e = name_ext(name);
    if e.is_empty() { crate::i18n::t("(không có)").to_string() } else { format!(".{e}") }
}

/// Why Windows would refuse `name` (already trimmed) as a file or folder name, if it would.
fn name_problem(name: &str) -> Option<&'static str> {
    if name.is_empty() || name.contains(['\\', '/', ':', '*', '?', '"', '<', '>', '|']) || name.chars().any(|c| (c as u32) < 32) {
        return Some(crate::i18n::t("Tên không hợp lệ: trống hoặc có một trong các ký tự \\ / : * ? \" < > |"));
    }
    if name == "." || name == ".." || name.ends_with('.') {
        return Some(crate::i18n::t("Tên không được kết thúc bằng dấu chấm."));
    }
    if name.encode_utf16().count() > 255 {
        return Some(crate::i18n::t("Tên quá dài (tối đa 255 ký tự)."));
    }
    // CON, PRN, AUX, NUL, COM1–9, LPT1–9, with or without an extension.
    let base = name.split('.').next().unwrap_or("").trim_end().to_ascii_uppercase();
    let reserved = matches!(base.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || (base.len() == 4 && (base.starts_with("COM") || base.starts_with("LPT")) && base.as_bytes()[3].is_ascii_digit() && base.as_bytes()[3] != b'0');
    if reserved {
        return Some(crate::i18n::t("Windows dành riêng tên này (CON, PRN, AUX, NUL, COM1…, LPT1…)."));
    }
    None
}

/// The Windows "Open with" dialog for file `path` (on its own thread: the dialog is modal).
#[cfg(windows)]
fn open_with(path: PathBuf) {
    std::thread::spawn(move || {
        use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED};
        use windows::Win32::UI::Shell::{SHOpenWithDialog, OAIF_ALLOW_REGISTRATION, OAIF_EXEC, OPENASINFO};
        let wide: Vec<u16> = path.as_os_str().to_string_lossy().encode_utf16().chain(std::iter::once(0)).collect();
        let info = OPENASINFO { pcszFile: windows::core::PCWSTR(wide.as_ptr()), pcszClass: windows::core::PCWSTR::null(), oaifInFlags: OAIF_EXEC | OAIF_ALLOW_REGISTRATION };
        let com = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.is_ok();
        let _ = unsafe { SHOpenWithDialog(None, &info) };
        if com {
            unsafe { CoUninitialize() };
        }
    });
}

#[cfg(not(windows))]
fn open_with(_path: PathBuf) {}

/// The Windows Properties sheet of `path` (sharing, security, previous versions…); a toast when
/// Windows cannot show it. The sheet runs on the shell's own thread, so this returns at once.
fn properties(ctx: &egui::Context, path: &Path) {
    if !show_properties(path) {
        crate::kit::toast(ctx, crate::kit::Kind::Error, crate::i18n::t("Không mở được hộp thoại Thuộc tính của Windows."));
    }
}

#[cfg(windows)]
fn show_properties(path: &Path) -> bool {
    use windows::Win32::UI::Shell::{SHObjectProperties, SHOP_FILEPATH};
    let h = windows::core::HSTRING::from(path.as_os_str());
    unsafe { SHObjectProperties(None, SHOP_FILEPATH, &h, windows::core::PCWSTR::null()) }.as_bool()
}

#[cfg(not(windows))]
fn show_properties(_path: &Path) -> bool {
    false
}

/// Free and total bytes of the drive holding `path`.
#[cfg(windows)]
fn disk_free(path: &Path) -> Option<(u64, u64)> {
    use windows::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
    let h = windows::core::HSTRING::from(path.as_os_str());
    let (mut free, mut total) = (0u64, 0u64);
    unsafe { GetDiskFreeSpaceExW(&h, Some(&mut free as *mut u64), Some(&mut total as *mut u64), None) }.ok()?;
    (total > 0).then_some((free, total))
}

#[cfg(not(windows))]
fn disk_free(_path: &Path) -> Option<(u64, u64)> {
    None
}

/// Files the Code tab edits: known text / code / image-preview extensions, or a small file with
/// no NUL byte in its first 8 KB.
/// Text and code extensions (the details panel shows the start of these files).
const TEXT_EXT: &[&str] = &[
    "txt", "md", "markdown", "log", "csv", "tsv", "json", "jsonc", "yaml", "yml", "toml", "ini", "cfg", "conf", "env", "xml", "html", "htm", "css", "scss", "less",
    "js", "mjs", "cjs", "ts", "tsx", "jsx", "vue", "svelte", "rs", "go", "py", "rb", "php", "java", "kt", "kts", "c", "h", "cpp", "hpp", "cc", "cs", "swift", "dart",
    "sql", "sh", "bash", "zsh", "ps1", "psm1", "bat", "cmd", "lua", "r", "pl", "gradle", "properties", "dockerfile", "gitignore", "editorconfig", "ovpn", "pem", "pub", "svg", "mmd",
];

fn is_text_ext(ext: &str) -> bool {
    TEXT_EXT.contains(&ext)
}

fn is_text_file(path: &std::path::Path, ext: &str, size: u64) -> bool {
    const TEXT: &[&str] = &[
        "txt", "md", "markdown", "log", "csv", "tsv", "json", "jsonc", "yaml", "yml", "toml", "ini", "cfg", "conf", "env", "xml", "html", "htm", "css", "scss", "less",
        "js", "mjs", "cjs", "ts", "tsx", "jsx", "vue", "svelte", "rs", "go", "py", "rb", "php", "java", "kt", "kts", "c", "h", "cpp", "hpp", "cc", "cs", "swift", "dart",
        "sql", "sh", "bash", "zsh", "ps1", "psm1", "bat", "cmd", "lua", "r", "pl", "gradle", "properties", "dockerfile", "gitignore", "editorconfig", "ovpn", "pem", "pub",
        "svg", "png", "jpg", "jpeg", "gif", "webp", "bmp", "ico",
    ];
    if TEXT.contains(&ext) {
        return true;
    }
    // One that is online only is not read here: that would download it on the UI thread.
    if !ext.is_empty() || size > 2 * 1024 * 1024 || demo::on() || !on_device(path) {
        return false;
    }
    use std::io::Read;
    let mut buf = [0u8; 8192];
    std::fs::File::open(path).and_then(|mut f| f.read(&mut buf)).is_ok_and(|n| !buf[..n].contains(&0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn demo_folders_hold_together() {
        assert!(!demo::on());
        let root = Path::new(demo::ROOT);
        let top = demo::list(root).unwrap();
        // Folders first, then by name; nothing from the second OneDrive folder.
        assert_eq!(top.iter().filter(|e| e.dir).count(), 5);
        assert!(top[..5].iter().all(|e| e.dir) && top[5..].iter().all(|e| !e.dir));
        assert!(demo::list(&demo::at("Empty folder")).unwrap().is_empty());
        assert!(demo::list(&demo::at("notes.md")).is_err() && demo::list(Path::new(r"C:\Windows")).is_err());
        assert_eq!(demo::find(&demo::at(r"projects\MAIN.rs")).map(|e| e.dir), Some(false));
        // The paste shown asks about two items and has one new one.
        let srcs = [demo::at(r"Projects\notes.md"), demo::at(r"Projects\backup.zip"), demo::at(r"Projects\main.rs")];
        let plan = plan_paste(&srcs, root, true, &|p: &Path| demo::find(p).map(|e| e.dir)).unwrap();
        assert_eq!(plan.iter().map(|i| i.conflict).collect::<Vec<_>>(), [true, true, false]);
        assert_eq!(demo::picture(30).resolution(), [30, 20]);
    }

    #[test]
    fn fold_drops_marks_and_case() {
        assert_eq!(fold("Báo Cáo Tháng"), "bao cao thang");
        assert_eq!(fold("ĐƯỜNG"), "duong");
        assert_eq!(fold("Nguyễn Thị Hằng"), "nguyen thi hang");
        assert_eq!(fold("Résumé.PDF"), "resume.pdf");
        // Combining marks (names written on a Mac).
        assert_eq!(fold("a\u{301}o\u{31b}\u{300}"), "ao");
        assert_eq!(fold("plain-123"), "plain-123");
    }

    #[test]
    fn words_match_in_any_order() {
        let name = fold("Báo cáo tháng 3 2024.xlsx");
        assert!(matches_words(&name, &words("bao 2024")));
        assert!(matches_words(&name, &words("  CAO   bao ")));
        assert!(matches_words(&name, &words("báo cáo")));
        assert!(!matches_words(&name, &words("bao 2023")));
        assert!(words("   ").is_empty());
        assert!(matches_words(&name, &[]));
    }

    #[test]
    fn step_moves_and_clamps() {
        assert_eq!(step(None, 0, Move::Down, 10), None);
        assert_eq!(step(None, 5, Move::Down, 10), Some(0));
        assert_eq!(step(None, 5, Move::Up, 10), Some(0));
        assert_eq!(step(None, 5, Move::End, 10), Some(4));
        assert_eq!(step(Some(2), 5, Move::Down, 10), Some(3));
        assert_eq!(step(Some(4), 5, Move::Down, 10), Some(4));
        assert_eq!(step(Some(0), 5, Move::Up, 10), Some(0));
        assert_eq!(step(Some(1), 50, Move::PageDown, 10), Some(11));
        assert_eq!(step(Some(45), 50, Move::PageDown, 10), Some(49));
        assert_eq!(step(Some(5), 50, Move::PageUp, 10), Some(0));
        assert_eq!(step(Some(30), 50, Move::Home, 10), Some(0));
        // A row past the end (the list got shorter) counts as the last one.
        assert_eq!(step(Some(9), 5, Move::Up, 10), Some(3));
        assert_eq!(step(Some(3), 5, Move::Down, 0), Some(4));
    }

    #[test]
    fn jump_like_explorer() {
        let names: Vec<String> = ["apple", "apricot", "banana", "cherry", "avocado"].iter().map(|s| s.to_string()).collect();
        assert_eq!(jump(&names, "a", None, false), Some(0));
        // One letter moves on from the current row, the same letter again cycles.
        assert_eq!(jump(&names, "a", Some(0), false), Some(1));
        assert_eq!(jump(&names, "aa", Some(1), false), Some(4));
        assert_eq!(jump(&names, "aaa", Some(4), false), Some(0));
        // More letters refine from the current row.
        assert_eq!(jump(&names, "ap", Some(0), false), Some(0));
        assert_eq!(jump(&names, "apr", Some(0), false), Some(1));
        assert_eq!(jump(&names, "b", Some(3), false), Some(2));
        assert_eq!(jump(&names, "a", Some(0), true), Some(0));
        assert_eq!(jump(&names, "z", Some(0), false), None);
        assert_eq!(jump(&names, "", None, false), None);
        assert_eq!(jump(&[], "a", None, false), None);
    }

    #[test]
    fn inside_is_strict_and_ignores_case() {
        let root = Path::new(r"C:\Users\a\OneDrive");
        assert!(inside(Path::new(r"C:\Users\a\OneDrive\x.txt"), root));
        assert!(inside(Path::new(r"c:\users\A\onedrive\Docs\y"), root));
        assert!(inside(Path::new(r"C:\Users\a\OneDrive\x.txt"), Path::new(r"C:\Users\a\OneDrive\")));
        assert!(!inside(root, root));
        assert!(!inside(Path::new(r"C:\Users\a\OneDrive\"), root));
        assert!(!inside(Path::new(r"C:\Users\a\OneDrive2\x.txt"), root));
        assert!(!inside(Path::new(r"C:\Users\a"), root));
        assert!(!inside(Path::new(r"C:\x"), Path::new("")));
    }

    #[test]
    fn shell_list_is_double_nul_and_refuses_unsafe_paths() {
        let v = shell_list(&[PathBuf::from(r"C:\a\b.txt"), PathBuf::from(r"D:\c d")]).unwrap();
        let want: Vec<u16> = "C:\\a\\b.txt\0D:\\c d\0\0".encode_utf16().collect();
        assert_eq!(v, want);
        assert!(shell_list(&[PathBuf::from(r"\\server\share\x.docx")]).is_ok());
        assert!(shell_list(&[]).is_err());
        // Relative (the shell would delete it for good), bare drive, wildcards, \\?\ and dot parts.
        for bad in ["b.txt", r"a\b", r"C:", r"C:\", r"C:\a\*.txt", r"C:\a\?", r"\\?\C:\a", r"C:\a\..\b", r"C:\a\.\b", "C:/a/b"] {
            assert!(shell_list(&[PathBuf::from(bad)]).is_err(), "{bad}");
        }
        // One bad path refuses the whole list.
        assert!(shell_list(&[PathBuf::from(r"C:\a\ok.txt"), PathBuf::from("rel.txt")]).is_err());
    }

    #[test]
    fn nested_selections_keep_the_outer_item() {
        let v = |l: &[&str]| l.iter().map(PathBuf::from).collect::<Vec<_>>();
        if cfg!(windows) {
            assert_eq!(outermost(v(&[r"C:\OD\a\x.txt", r"C:\OD\A", r"C:\OD\ab.txt", r"C:\OD\a\b\y"])), v(&[r"C:\OD\A", r"C:\OD\ab.txt"]));
        }
        assert_eq!(outermost(v(&["od/a", "od/ab", "od/b/c"])), v(&["od/a", "od/ab", "od/b/c"]));
        assert!(outermost(vec![]).is_empty());
    }

    #[test]
    fn a_folder_is_never_pasted_over_the_folder_it_lies_in() {
        let d = temp_dir("nested");
        let (outer, src) = (d.join("X").join("a"), d.join("X").join("a").join("a"));
        std::fs::create_dir_all(src.join("a")).unwrap();
        std::fs::write(src.join("f.txt"), "one").unwrap();
        std::fs::write(src.join("a").join("f.txt"), "two").unwrap();
        let probe = |p: &Path| p.symlink_metadata().ok().map(|m| m.is_dir());
        for cut in [false, true] {
            assert!(plan_paste(&[src.clone()], &d.join("X"), cut, &probe).is_err());
            // Past the plan (another spelling of the path): refused on disk too.
            let it = PasteItem { src: src.clone(), dst: outer.clone(), conflict: true };
            let prog = Mutex::new(PasteProg::default());
            run_paste(&[it], cut, true, &prog, &AtomicBool::new(false));
            let g = prog.lock().unwrap().clone();
            assert_eq!((g.items_done, g.skipped, g.errors.len(), g.finished), (0, 0, 1, true));
            assert_eq!(std::fs::read_to_string(src.join("f.txt")).unwrap(), "one");
            assert_eq!(std::fs::read_to_string(src.join("a").join("f.txt")).unwrap(), "two");
            assert!(!outer.join("f.txt").exists());
        }
        // Without a folder of that name in the way it is an ordinary paste.
        assert_eq!(plan_paste(&[src.join("f.txt")], &d.join("X"), false, &probe).unwrap().len(), 1);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn replace_covers_only_the_items_the_question_named() {
        let d = temp_dir("named");
        let (from, dst) = (d.join("from"), d.join("dst"));
        std::fs::create_dir_all(&from).unwrap();
        std::fs::create_dir_all(&dst).unwrap();
        let probe = |p: &Path| p.symlink_metadata().ok().map(|m| m.is_dir());
        let read = |p: PathBuf| std::fs::read_to_string(p).unwrap();
        for cut in [false, true] {
            std::fs::write(from.join("a.txt"), "new a").unwrap();
            std::fs::write(from.join("b.txt"), "new b").unwrap();
            std::fs::write(dst.join("a.txt"), "old a").unwrap();
            let _ = std::fs::remove_file(dst.join("b.txt"));
            let items = plan_paste(&[from.join("a.txt"), from.join("b.txt")], &dst, cut, &probe).unwrap();
            assert_eq!(items.iter().map(|i| i.conflict).collect::<Vec<_>>(), [true, false]);
            // b.txt is synced in while the question about a.txt is open.
            std::fs::write(dst.join("b.txt"), "synced").unwrap();
            let prog = Mutex::new(PasteProg::default());
            run_paste(&items, cut, true, &prog, &AtomicBool::new(false));
            let g = prog.lock().unwrap().clone();
            assert_eq!((g.items_done, g.skipped, g.errors.len()), (1, 1, 0));
            assert_eq!((read(dst.join("a.txt")), read(dst.join("b.txt"))), ("new a".to_string(), "synced".to_string()));
            assert_eq!(read(from.join("b.txt")), "new b");
        }
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_file_that_comes_in_during_the_copy_is_not_replaced() {
        let d = temp_dir("during");
        let (a, b) = (d.join("a.txt"), d.join("b.txt"));
        std::fs::write(&a, "mine").unwrap();
        std::fs::write(&b, "synced").unwrap();
        let no = AtomicBool::new(false);
        let exists = std::io::ErrorKind::AlreadyExists;
        // The closing step, with the file already there.
        assert_eq!(put(&a, &b, false).unwrap_err().kind(), exists);
        assert_eq!(copy_file(&a, &b, false, &Mutex::new(PasteProg::default()), &no).unwrap_err().kind(), exists);
        let it = PasteItem { src: a.clone(), dst: b.clone(), conflict: false };
        assert_eq!(move_item(&it, false, &Mutex::new(PasteProg::default()), &no).unwrap_err().kind(), exists);
        assert_eq!((std::fs::read_to_string(&a).unwrap(), std::fs::read_to_string(&b).unwrap()), ("mine".to_string(), "synced".to_string()));
        assert!(!part_path(&b).exists());
        put(&a, &b, true).unwrap();
        assert_eq!(std::fs::read_to_string(&b).unwrap(), "mine");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn paste_leaves_a_file_that_came_in_after_the_question() {
        let d = temp_dir("late");
        std::fs::create_dir_all(d.join("dst")).unwrap();
        for cut in [false, true] {
            std::fs::write(d.join("a.txt"), "mine").unwrap();
            let _ = std::fs::remove_file(d.join("dst").join("a.txt"));
            let probe = |p: &Path| p.symlink_metadata().ok().map(|m| m.is_dir());
            let items = plan_paste(&[d.join("a.txt")], &d.join("dst"), cut, &probe).unwrap();
            assert!(!items[0].conflict);
            std::fs::write(d.join("dst").join("a.txt"), "synced").unwrap();
            let prog = Mutex::new(PasteProg::default());
            run_paste(&items, cut, false, &prog, &AtomicBool::new(false));
            let g = prog.lock().unwrap().clone();
            assert_eq!((g.items_done, g.skipped, g.errors.len(), g.finished), (0, 1, 0, true));
            assert_eq!(std::fs::read_to_string(d.join("dst").join("a.txt")).unwrap(), "synced");
            assert_eq!(std::fs::read_to_string(d.join("a.txt")).unwrap(), "mine");
        }
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn rel_parent_of_results() {
        let base = Path::new(r"C:\od");
        assert_eq!(rel_parent(&base.join("x.txt"), base), "");
        assert_eq!(rel_parent(&base.join("Docs").join("x.txt"), base), "Docs");
        assert_eq!(rel_parent(Path::new(r"D:\elsewhere\x.txt"), base), "");
    }

    #[test]
    fn saved_settings_round_trip() {
        let t = serde_json::to_string(&Saved { sort: SortKey::Modified, asc: false, view: View::Grid, details: true, ..Default::default() }).unwrap();
        let s: Saved = serde_json::from_str(&t).unwrap();
        assert_eq!((s.sort, s.asc, s.view, s.details), (SortKey::Modified, false, View::Grid, true));
        assert!(serde_json::from_str::<Saved>(r#"{"sort":"Nope","asc":true}"#).is_err());
        // A file from before the grid: list view, no details panel.
        let old: Saved = serde_json::from_str(r#"{"sort":"Size","asc":true}"#).unwrap();
        assert_eq!((old.sort, old.view, old.details), (SortKey::Size, View::List, false));
    }

    fn key(name: &str, px: u32) -> ThumbKey {
        ThumbKey { path: PathBuf::from(name), mtime: 1, size: 10, px }
    }

    #[test]
    fn thumb_cache_claims_once_and_limits_jobs() {
        let mut c: ThumbCache<u32> = ThumbCache::new(10, 2);
        assert_eq!(c.get(&key("a", 1)), None);
        assert!(c.claim(&key("a", 1)));
        // Being made: not claimed again.
        assert!(!c.claim(&key("a", 1)));
        assert!(c.claim(&key("b", 1)));
        // Two jobs running: the third waits.
        assert!(!c.claim(&key("c", 1)));
        c.finish(key("a", 1), Some(7));
        assert_eq!(c.get(&key("a", 1)), Some(Some(7)));
        assert!(!c.claim(&key("a", 1)));
        assert!(c.claim(&key("c", 1)));
        // A failure is kept (not retried every frame) until forgotten.
        c.finish(key("b", 1), None);
        assert_eq!(c.get(&key("b", 1)), Some(None));
        assert!(!c.claim(&key("b", 1)));
        c.forget_failures();
        assert_eq!(c.get(&key("b", 1)), None);
        assert_eq!(c.get(&key("a", 1)), Some(Some(7)));
        // Another size, or a changed file, is another thumbnail.
        assert_eq!(c.get(&key("a", 2)), None);
        let changed = ThumbKey { mtime: 2, ..key("a", 1) };
        assert_eq!(c.get(&changed), None);
    }

    #[test]
    fn thumb_cache_drops_the_least_recently_used() {
        let mut c: ThumbCache<u32> = ThumbCache::new(3, 1);
        for (i, n) in ["a", "b", "c"].iter().enumerate() {
            assert!(c.claim(&key(n, 1)));
            c.finish(key(n, 1), Some(i as u32));
        }
        // "a" used again: "b" is now the oldest.
        assert_eq!(c.get(&key("a", 1)), Some(Some(0)));
        c.claim(&key("d", 1));
        c.finish(key("d", 1), Some(3));
        assert_eq!(c.done.len(), 3);
        assert_eq!(c.get(&key("b", 1)), None);
        assert_eq!(c.get(&key("a", 1)), Some(Some(0)));
        assert_eq!(c.get(&key("c", 1)), Some(Some(2)));
        assert_eq!(c.get(&key("d", 1)), Some(Some(3)));
        assert!(c.pending.is_empty());
    }

    #[test]
    fn thumbnails_only_for_pictures_on_this_device() {
        let e = |name: &str, state: &'static str, size: u64, dir: bool| Entry { name: name.into(), path: PathBuf::from(name), dir, size, mtime: 0, state };
        assert!(thumb_ok(&e("a.PNG", "local", 100, false)));
        assert!(thumb_ok(&e("a.jpeg", "pinned", 100, false)));
        assert!(thumb_ok(&e("a.webp", "local", 100, false)));
        assert!(!thumb_ok(&e("a.png", "cloud", 100, false)));
        assert!(!thumb_ok(&e("a.png", "local", 0, false)));
        assert!(!thumb_ok(&e("a.png", "local", THUMB_MAX_BYTES + 1, false)));
        assert!(!thumb_ok(&e("a.png", "local", 100, true)));
        assert!(!thumb_ok(&e("a.txt", "local", 100, false)));
        assert!(!thumb_ok(&e("a.svg", "local", 100, false)));
        // The attributes checked again before reading: any recall or offline bit means online only.
        assert!(attrs_on_device(0x20));
        assert!(attrs_on_device(0x80000 | 0x20));
        assert!(!attrs_on_device(0x400000));
        assert!(!attrs_on_device(0x40000));
        assert!(!attrs_on_device(0x1000));
        assert!(!attrs_on_device(0x80000 | 0x400000));
    }

    /// A fake tree: folder path -> items.
    fn tree() -> HashMap<PathBuf, Vec<(&'static str, bool, u64, bool, bool)>> {
        // (name, dir, size, cloud, unpopulated)
        HashMap::from([
            (PathBuf::from("r"), vec![("a.txt", false, 100, false, false), ("big.mp4", false, 5000, true, false), ("sub", true, 0, false, false), ("online", true, 0, true, true)]),
            (PathBuf::from("r").join("sub"), vec![("b.bin", false, 20, false, false), ("deep", true, 0, false, false), ("broken", true, 0, false, false)]),
            (PathBuf::from("r").join("sub").join("deep"), vec![("c.png", false, 3, true, false)]),
        ])
    }

    fn lister(t: &HashMap<PathBuf, Vec<(&'static str, bool, u64, bool, bool)>>, listed: &mut Vec<PathBuf>, dir: &Path) -> std::io::Result<Vec<Node>> {
        listed.push(dir.to_path_buf());
        let items = t.get(dir).ok_or_else(|| std::io::Error::other("unreadable"))?;
        Ok(items.iter().map(|&(n, dir_, size, cloud, unpop)| Node { path: dir.join(n), dir: dir_, size, cloud, unpopulated: unpop }).collect())
    }

    fn root_node(unpopulated: bool) -> Node {
        Node { path: PathBuf::from("r"), dir: true, size: 0, cloud: false, unpopulated }
    }

    #[test]
    fn folder_size_counts_online_files_without_entering_online_folders() {
        let t = tree();
        let mut listed = Vec::new();
        let mut reports = 0;
        let s = sum_tree(root_node(false), &mut |d| lister(&t, &mut listed, d), &AtomicBool::new(false), &mut |_| reports += 1);
        assert_eq!(s.bytes, 100 + 5000 + 20 + 3);
        assert_eq!(s.cloud_bytes, 5000 + 3);
        assert_eq!(s.files, 4);
        assert_eq!(s.dirs, 4);
        // The online-only folder is never listed (that would fetch it); the unreadable one is an error.
        assert_eq!(s.skipped, 1);
        assert_eq!(s.errors, 1);
        assert!(!listed.iter().any(|d| d.ends_with("online")));
        assert!(s.done && !s.stopped);
        assert_eq!(reports, listed.len());
        assert_eq!(size_label(&s), format!("≥ {}", fmt_size(s.bytes)));
    }

    #[test]
    fn folder_size_stops_and_skips_an_online_root() {
        let t = tree();
        let mut listed = Vec::new();
        let s = sum_tree(root_node(false), &mut |d| lister(&t, &mut listed, d), &AtomicBool::new(true), &mut |_| {});
        assert!(s.stopped && s.done);
        assert!(listed.is_empty());
        assert_eq!(s.bytes, 0);
        // A folder whose contents are online only is not listed at all.
        let s = sum_tree(root_node(true), &mut |d| lister(&t, &mut listed, d), &AtomicBool::new(false), &mut |_| {});
        assert!(listed.is_empty());
        assert_eq!((s.skipped, s.bytes, s.done), (1, 0, true));
        // Cancelled midway (from the report, as the UI thread would): keeps what it has.
        let cancel = AtomicBool::new(false);
        let s = sum_tree(root_node(false), &mut |d| lister(&t, &mut listed, d), &cancel, &mut |_| cancel.store(true, Ordering::Relaxed));
        assert!(s.stopped);
        assert_eq!(s.bytes, 5100);
    }

    #[test]
    fn folder_size_labels() {
        let mut s = SizeSum { bytes: 2048, ..Default::default() };
        // Still running: the total so far, no "≥".
        assert_eq!(size_label(&s), "2.0 KB");
        s.done = true;
        assert_eq!(size_label(&s), "2.0 KB");
        s.stopped = true;
        assert_eq!(size_label(&s), "≥ 2.0 KB");
        let folder = Entry { name: "d".into(), path: PathBuf::from("d"), dir: true, size: 0, mtime: 0, state: "local" };
        let file = Entry { name: "f".into(), path: PathBuf::from("f"), dir: false, size: 9, mtime: 0, state: "cloud" };
        let sizes = HashMap::from([(PathBuf::from("d"), s)]);
        assert_eq!(entry_bytes(&folder, &sizes), 2048);
        assert_eq!(entry_bytes(&folder, &HashMap::new()), 0);
        assert_eq!(entry_bytes(&file, &sizes), 9);
    }

    #[test]
    fn layout_helpers() {
        assert_eq!(grid_cols(0.0, 8.0), 1);
        assert_eq!(grid_cols(TILE_W, 8.0), 1);
        assert_eq!(grid_cols(TILE_W * 2.0 + 8.0, 8.0), 2);
        assert_eq!(grid_cols(TILE_W * 2.0 + 7.0, 8.0), 1);
        // Row 3 of 140 px rows (132 px tiles) in a 300 px view.
        assert_eq!(reveal_offset(3, 140.0, 132.0, 0.0, 300.0), Some(420.0 + 132.0 - 300.0));
        assert_eq!(reveal_offset(1, 140.0, 132.0, 0.0, 300.0), None);
        assert_eq!(reveal_offset(0, 140.0, 132.0, 200.0, 300.0), Some(0.0));
        assert_eq!(reveal_offset(5, 140.0, 132.0, 0.0, 0.0), None);
        let d = Cols::default();
        let c = |w: f32| { let s = shown_cols(w, d); (s.state_full, s.modified) };
        assert_eq!(c(1000.0), (true, true));
        assert_eq!(c(500.0), (true, false));
        assert_eq!(c(400.0), (false, false));
        assert_eq!(crumb_start(10, 2000.0), 2);
        assert_eq!(crumb_start(3, 2000.0), 0);
        assert_eq!(crumb_start(5, 100.0), 4);
        assert_eq!(crumb_start(0, 100.0), 0);
        assert_eq!(toolbar_mode(1600.0), (false, false));
        assert_eq!(toolbar_mode(1599.0), (true, false));
        assert_eq!(toolbar_mode(1300.0), (true, false));
        assert_eq!(toolbar_mode(1200.0), (false, true));
        assert_eq!(toolbar_mode(800.0).1, true);
        assert_eq!(toolbar_mode(960.0), (false, true));
        assert_eq!(toolbar_mode(959.0), (true, true));
        // The badge texts lose the glyph an icon stands for, in any language.
        assert_eq!(state_name("☁ Chỉ trên mạng"), "Chỉ trên mạng");
        assert_eq!(state_name("● Always on this device"), "Always on this device");
        assert_eq!(state_name("On this device"), "On this device");
        let r = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(100.0, 50.0));
        let f = fit(egui::vec2(400.0, 100.0), r, 1.0);
        assert_eq!((f.width(), f.height(), f.center()), (100.0, 25.0, r.center()));
        assert_eq!(fit(egui::vec2(10.0, 10.0), r, 2.0).size(), egui::vec2(20.0, 20.0));
        assert_eq!(fit(egui::vec2(0.0, 10.0), r, 2.0).size(), egui::Vec2::ZERO);
    }

    #[test]
    fn text_head_cuts_at_a_line_and_refuses_binary() {
        assert_eq!(text_head(b"a\nb\nc", 100).as_deref(), Some("a\nb\nc"));
        // Read up to the limit: the partial last line goes.
        assert_eq!(text_head(b"line1\nline2\npart", 16).as_deref(), Some("line1\nline2"));
        assert_eq!(text_head(b"\xef\xbb\xbfhello\n", 100).as_deref(), Some("hello"));
        assert_eq!(text_head(b"ab\0cd", 100), None);
        assert!(is_text_ext("rs") && is_text_ext("md") && !is_text_ext("png"));
    }

    #[test]
    fn surfaces_put_the_card_above_the_page() {
        let lum = |c: Color32| c.r() as u32 + c.g() as u32 + c.b() as u32;
        for p in crate::theme::PRESETS {
            let (page, card) = surfaces(p);
            assert!(lum(card) >= lum(page), "{}", p.id);
        }
    }

    #[test]
    fn folder_icon_keeps_3_to_1_in_every_theme() {
        for p in crate::theme::PRESETS {
            let c = folder_color(p);
            let (page, card) = surfaces(p);
            for bg in [page, card] {
                assert!(crate::theme::contrast(c, bg) >= 3.0, "{}: {:.2}", p.id, crate::theme::contrast(c, bg));
            }
        }
    }

    #[test]
    fn settings_loader_keeps_a_broken_file_aside() {
        let d = temp_dir("bad");
        let f = d.join("native-onedrive.json");
        // Missing and blank: defaults, writable, nothing copied.
        let r = load_saved_from(&f, true);
        assert!(r.writable && r.note.is_none());
        std::fs::write(&f, "  \n").unwrap();
        assert!(load_saved_from(&f, true).writable);
        // Good: read as is.
        std::fs::write(&f, r#"{"sort":"Size","asc":false}"#).unwrap();
        let r = load_saved_from(&f, true);
        assert!(r.writable && r.note.is_none() && !r.saved.asc && r.saved.sort == SortKey::Size);
        // Broken: defaults, and the original is copied next to it before anything is saved.
        std::fs::write(&f, "{\"sort\":\"Size\",").unwrap();
        let r = load_saved_from(&f, true);
        assert!(r.writable && r.note.is_some() && r.saved.asc);
        let copies: Vec<_> = std::fs::read_dir(&d).unwrap().flatten().filter(|e| e.file_name().to_string_lossy().starts_with("native-onedrive.json.bad-")).collect();
        assert_eq!(copies.len(), 1);
        assert_eq!(std::fs::read_to_string(copies[0].path()).unwrap(), "{\"sort\":\"Size\",");
        // Without backups (screenshot runs): nothing copied, and nothing may be written.
        let r = load_saved_from(&f, false);
        assert!(!r.writable);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn settings_loader_refuses_to_save_over_an_unreadable_file() {
        let d = temp_dir("dir");
        // A folder where the file should be: reading fails with something other than NotFound.
        let f = d.join("native-onedrive.json");
        std::fs::create_dir_all(&f).unwrap();
        let r = load_saved_from(&f, true);
        assert!(!r.writable && r.note.is_some());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn fmt_size_units() {
        assert_eq!(fmt_size(0), "0 B");
        assert_eq!(fmt_size(1023), "1023 B");
        assert_eq!(fmt_size(1536), "1.5 KB");
        assert_eq!(fmt_size(5 * 1024 * 1024), "5.0 MB");
    }

    fn ent(name: &str, dir: bool, size: u64, mtime: u64, state: &'static str) -> Entry {
        Entry { name: name.into(), path: PathBuf::from(r"C:\od").join(name), dir, size, mtime, state }
    }

    #[test]
    fn kinds_of_items() {
        assert_eq!(kind_of(&ent("Docs", true, 0, 0, "local")), Kind::Folder);
        assert_eq!(kind_of(&ent("a.JPG", false, 1, 0, "local")), Kind::Image);
        assert_eq!(kind_of(&ent("icon.svg", false, 1, 0, "local")), Kind::Image);
        assert_eq!(kind_of(&ent("Báo cáo.docx", false, 1, 0, "cloud")), Kind::Doc);
        assert_eq!(kind_of(&ent("notes.md", false, 1, 0, "local")), Kind::Doc);
        assert_eq!(kind_of(&ent("clip.MP4", false, 1, 0, "local")), Kind::Media);
        assert_eq!(kind_of(&ent("x.tar.gz", false, 1, 0, "local")), Kind::Archive);
        assert_eq!(kind_of(&ent("main.rs", false, 1, 0, "local")), Kind::Code);
        assert_eq!(kind_of(&ent("blob.xyz", false, 1, 0, "local")), Kind::All);
        // A folder named like a file is still a folder.
        assert_eq!(kind_of(&ent("photos.jpg", true, 0, 0, "local")), Kind::Folder);
        assert!(kind_matches(Kind::All, &ent("blob.xyz", false, 1, 0, "local")));
        assert!(!kind_matches(Kind::Image, &ent("blob.xyz", false, 1, 0, "local")));
        assert!(kind_matches(Kind::Code, &ent("a.toml", false, 1, 0, "local")));
        assert_eq!(KINDS.len(), 7);
        assert_eq!(KINDS[0], Kind::All);
    }

    #[test]
    fn sort_by_type_keeps_folders_first_and_ties_by_name() {
        let mut v = vec![ent("b.txt", false, 1, 0, "local"), ent("Zeta", true, 0, 0, "local"), ent("a.pdf", false, 1, 0, "local"), ent("c.TXT", false, 1, 0, "local"), ent("alpha", true, 0, 0, "local"), ent("README", false, 1, 0, "local")];
        let none = HashMap::new();
        v.sort_by(|a, b| cmp_entries(a, b, SortKey::Type, true, &none));
        let names: Vec<&str> = v.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, ["alpha", "Zeta", "README", "a.pdf", "b.txt", "c.TXT"]);
        v.sort_by(|a, b| cmp_entries(a, b, SortKey::Type, false, &none));
        let names: Vec<&str> = v.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, ["Zeta", "alpha", "c.TXT", "b.txt", "a.pdf", "README"]);
        // The other keys are unchanged: by size, folders still first.
        v.sort_by(|a, b| cmp_entries(a, b, SortKey::Name, true, &none));
        assert_eq!(v[0].name, "alpha");
        let t = serde_json::to_string(&Saved { sort: SortKey::Type, asc: true, view: View::List, details: false, ..Default::default() }).unwrap();
        assert_eq!(serde_json::from_str::<Saved>(&t).unwrap().sort, SortKey::Type);
    }

    #[test]
    fn subfolders_for_the_breadcrumb_menu() {
        let items = vec![ent("b", true, 0, 0, "local"), ent("x.txt", false, 1, 0, "local"), ent("A", true, 0, 0, "cloud"), ent("c", true, 0, 0, "local")];
        let s = subfolders(&items);
        let names: Vec<&str> = s.iter().map(|(n, _)| n.as_str()).collect();
        assert_eq!(names, ["A", "b", "c"]);
        assert_eq!(s[0].1, PathBuf::from(r"C:\od\A"));
        assert!(subfolders(&[]).is_empty());
    }

    #[test]
    fn breakdown_by_state() {
        let items = vec![ent("d", true, 0, 0, "local"), ent("a", false, 100, 0, "local"), ent("b", false, 50, 0, "pinned"), ent("c", false, 1000, 0, "cloud"), ent("e", false, 5, 0, "cloud")];
        let b = breakdown(&items);
        assert_eq!(b, Breakdown { files: 4, dirs: 1, local: 100, pinned: 50, cloud: 1005 });
        assert_eq!(breakdown(&[]), Breakdown::default());
        assert_eq!(share(0, 0), 0.0);
        assert_eq!(share(1, 4), 0.25);
        assert_eq!(share(9, 4), 1.0);
    }

    #[test]
    fn rename_selects_the_stem_and_spots_extension_changes() {
        assert_eq!(stem_chars("report.final.pdf", false), "report.final".len());
        assert_eq!(stem_chars("Báo cáo.xlsx", false), 7);
        assert_eq!(stem_chars(".gitignore", false), 10);
        assert_eq!(stem_chars("README", false), 6);
        assert_eq!(stem_chars("my.folder", true), 9);
        assert!(ext_changed("a.pdf", "a.txt", false));
        assert!(ext_changed("a.pdf", "a", false));
        assert!(ext_changed("README", "README.md", false));
        assert!(!ext_changed("a.pdf", "b.PDF", false));
        assert!(!ext_changed("a.pdf", "b.pdf", false));
        assert!(!ext_changed("v1.0", "v2.5", true));
        assert!(!ext_changed(".env", ".envrc", false));
        assert_eq!(ext_label("x.PDF"), ".pdf");
        assert_eq!(name_ext(".gitignore"), "");
    }

    #[test]
    fn names_windows_refuses() {
        for ok in ["a.txt", "Báo cáo tháng 3", ".gitignore", "icon.txt", "COM0", "LPT", "console.log", "nul_file"] {
            assert_eq!(name_problem(ok), None, "{ok}");
        }
        for bad in ["", "a/b", "a\\b", "x:y", "q?", "a*", "\"q\"", "<a>", "a|b", "tab\there", "a.", ".", "..", "CON", "con.txt", "Aux", "NUL.tar.gz", "COM1", "lpt9.doc", "PRN "] {
            assert!(name_problem(bad).is_some(), "{bad}");
        }
        assert!(name_problem(&"a".repeat(256)).is_some());
        assert!(name_problem(&"a".repeat(255)).is_none());
    }

    #[test]
    fn columns_chosen_and_fitted() {
        let all = Cols { state: true, kind: true, modified: true, size: true };
        let s = shown_cols(2000.0, all);
        assert_eq!(s, ShownCols { state: true, state_full: true, kind: true, modified: true, size: true });
        // Narrower: Type goes first, then Modified, then the state becomes a glyph.
        assert!(!shown_cols(30.0 + 160.0 + 100.0 + 190.0 + 140.0 + 50.0, all).kind);
        assert!(shown_cols(30.0 + 160.0 + 100.0 + 190.0 + 140.0 + 50.0, all).modified);
        let off = Cols { state: false, kind: false, modified: false, size: false };
        assert_eq!(shown_cols(2000.0, off), ShownCols { state: false, state_full: false, kind: false, modified: false, size: false });
        // Without the size column there is room for the rest sooner.
        let no_size = Cols { size: false, ..Cols::default() };
        assert!(shown_cols(30.0 + 160.0 + 190.0 + 140.0, no_size).modified);
        assert_eq!(type_label(&ent("a.tar.GZ", false, 1, 0, "local")), "GZ");
        assert_eq!(type_label(&ent("Makefile", false, 1, 0, "local")), crate::i18n::t("File"));
        assert_eq!(type_label(&ent("d", true, 0, 0, "local")), crate::i18n::t("Thư mục"));
    }

    #[test]
    fn recent_and_favourites_lists() {
        let mut r = vec![];
        for n in ["a", "b", "c", "B"] {
            push_recent(&mut r, PathBuf::from(n), 3);
        }
        // "B" replaces "b" (case ignored), newest first, at most 3.
        assert_eq!(r, vec![PathBuf::from("B"), PathBuf::from("c"), PathBuf::from("a")]);
        push_recent(&mut r, PathBuf::from("d"), 3);
        assert_eq!(r.len(), 3);
        assert_eq!(r[0], PathBuf::from("d"));
        let mut f = vec![];
        assert!(toggle_fav(&mut f, PathBuf::from(r"C:\od\A"), 2));
        assert!(toggle_fav(&mut f, PathBuf::from(r"C:\od\B"), 2));
        assert!(!toggle_fav(&mut f, PathBuf::from(r"c:\OD\a"), 2));
        assert_eq!(f, vec![PathBuf::from(r"C:\od\B")]);
        assert!(toggle_fav(&mut f, PathBuf::from(r"C:\od\C"), 2));
        assert!(toggle_fav(&mut f, PathBuf::from(r"C:\od\D"), 2));
        assert_eq!(f, vec![PathBuf::from(r"C:\od\C"), PathBuf::from(r"C:\od\D")]);
    }

    #[test]
    fn saved_keeps_columns_sidebar_favourites_and_recent() {
        let s = Saved { columns: Cols { kind: true, size: false, ..Cols::default() }, sidebar: true, favs: vec![PathBuf::from(r"C:\od\x")], recent: vec![PathBuf::from(r"C:\od\y.txt")], ..Default::default() };
        let back: Saved = serde_json::from_str(&serde_json::to_string(&s).unwrap()).unwrap();
        assert_eq!((back.columns, back.sidebar, back.favs, back.recent), (s.columns, true, s.favs.clone(), s.recent.clone()));
        // An older file: default columns, no sidebar, empty lists; a partial columns object too.
        let old: Saved = serde_json::from_str(r#"{"sort":"Name","asc":true,"columns":{"kind":true}}"#).unwrap();
        assert_eq!(old.columns, Cols { kind: true, ..Cols::default() });
        assert!(!old.sidebar && old.favs.is_empty() && old.recent.is_empty());
    }

    #[test]
    fn paste_takes_the_clip_or_full_paths() {
        let clip = Clip { paths: vec![PathBuf::from(r"C:\od\a.txt"), PathBuf::from(r"C:\od\b")], cut: true };
        // The clipboard still holds our paths (egui sends "\n"), or nothing usable: the clip.
        assert_eq!(paste_sources(Some("C:\\od\\a.txt\nc:\\OD\\b\n"), Some(&clip)), Some((clip.paths.clone(), true)));
        assert_eq!(paste_sources(Some(""), Some(&clip)), Some((clip.paths.clone(), true)));
        assert_eq!(paste_sources(None, Some(&clip)), Some((clip.paths.clone(), true)));
        // Other full paths: copied (never moved).
        assert_eq!(paste_sources(Some("\"C:\\od\\z.png\"\r\n"), Some(&clip)), Some((vec![PathBuf::from(r"C:\od\z.png")], false)));
        // Text that is not paths: something else was copied since. A cut is over (never moved
        // by a later Ctrl+V), a copy still pastes.
        assert_eq!(paste_sources(Some("hello"), Some(&clip)), None);
        let copy = Clip { cut: false, ..clip.clone() };
        assert_eq!(paste_sources(Some("hello"), Some(&copy)), Some((copy.paths.clone(), false)));
        // ".." spellings are not taken as paths.
        assert_eq!(paste_sources(Some(r"C:\od\x\..\a.txt"), None), None);
        assert_eq!(paste_sources(Some("hello"), None), None);
        assert_eq!(paste_sources(Some("rel\\x.txt"), None), None);
        assert_eq!(paste_sources(None, None), None);
    }

    #[test]
    fn copy_names_and_paste_plans() {
        assert_eq!(copy_name("a.txt", false, 1), "a - Copy.txt");
        assert_eq!(copy_name("a.tar.gz", false, 3), "a.tar - Copy (3).gz");
        assert_eq!(copy_name(".env", false, 1), ".env - Copy");
        assert_eq!(copy_name("v1.0", true, 2), "v1.0 - Copy (2)");
        let od = PathBuf::from(r"C:\od");
        let there: HashSet<PathBuf> = [r"C:\od\a.txt", r"C:\od\a - Copy.txt", r"C:\od\Docs", r"C:\od\Docs\a.txt", r"C:\od\Docs\b.txt", r"C:\od\b.txt"].iter().map(PathBuf::from).collect();
        let probe = |p: &Path| there.iter().find(|x| eq_ci(x, p)).map(|x| !x.to_string_lossy().ends_with(".txt"));
        // Copy into its own folder: a new name, no conflict.
        let v = plan_paste(&[od.join("a.txt")], &od, false, &probe).unwrap();
        assert_eq!(v, vec![PasteItem { src: od.join("a.txt"), dst: od.join("a - Copy (2).txt"), conflict: false }]);
        // A cut into its own folder does nothing.
        assert!(plan_paste(&[od.join("a.txt")], &od, true, &probe).unwrap().is_empty());
        // Into Docs: a.txt is there (conflict), b.txt too, a folder is free.
        let v = plan_paste(&[od.join("a.txt"), od.join("new")], &od.join("Docs"), false, &probe).unwrap();
        assert_eq!(v.iter().map(|i| i.conflict).collect::<Vec<_>>(), [true, false]);
        assert_eq!(v[1].dst, od.join("Docs").join("new"));
        // Two items of the same name from different folders: refused (one would replace the other).
        assert!(plan_paste(&[od.join("x").join("n.md"), od.join("y").join("n.md")], &od.join("Docs"), true, &probe).is_err());
        // The same item twice (another spelling): pasted once.
        let v = plan_paste(&[od.join("new"), PathBuf::from(r"c:\OD\NEW\")], &od.join("Docs"), false, &probe).unwrap();
        assert_eq!(v.len(), 1);
        // Never a folder into itself or under itself.
        assert!(plan_paste(&[od.join("Docs")], &od.join("Docs"), false, &probe).is_err());
        assert!(plan_paste(&[od.join("Docs")], &od.join("docs").join("Sub"), true, &probe).is_err());
    }

    /// A fresh folder under the system temp folder, for the tests that write files.
    fn temp_dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("devsuite-od-test-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn dropped_files_are_copied_and_never_replace_unasked() {
        let d = temp_dir("drop");
        let (from, dst) = (d.join("Downloads"), d.join("od"));
        std::fs::create_dir_all(from.join("sub")).unwrap();
        std::fs::create_dir_all(&dst).unwrap();
        std::fs::write(from.join("a.txt"), "new").unwrap();
        std::fs::write(from.join("b.txt"), "b").unwrap();
        std::fs::write(from.join("sub").join("c.txt"), "c").unwrap();
        std::fs::write(dst.join("a.txt"), "old").unwrap();
        let probe = |p: &Path| p.symlink_metadata().ok().map(|m| m.is_dir());
        let items = plan_drop(&[from.join("a.txt"), from.join("b.txt"), from.join("sub")], &dst, &probe).unwrap();
        assert_eq!(items.iter().map(|i| i.conflict).collect::<Vec<_>>(), [true, false, false]);
        // "Skip": the file there stays, the others are copied, the originals stay too.
        let prog = Mutex::new(PasteProg::default());
        run_paste(&items, false, false, &prog, &AtomicBool::new(false));
        let g = prog.lock().unwrap().clone();
        assert_eq!((g.items_done, g.skipped, g.errors.len()), (2, 1, 0));
        assert_eq!(std::fs::read_to_string(dst.join("a.txt")).unwrap(), "old");
        assert_eq!(std::fs::read_to_string(dst.join("b.txt")).unwrap(), "b");
        assert_eq!(std::fs::read_to_string(dst.join("sub").join("c.txt")).unwrap(), "c");
        assert!(from.join("a.txt").is_file() && from.join("b.txt").is_file() && from.join("sub").join("c.txt").is_file());
        // Dropped on the folder they are in: nothing to do, no "- Copy".
        assert!(plan_drop(&[dst.join("a.txt"), dst.join("b.txt")], &dst, &probe).unwrap().is_empty());
        // A folder into itself, something gone, a path without a name: refused.
        assert!(plan_drop(&[from.clone()], &from.join("sub"), &probe).is_err());
        assert!(plan_drop(&[from.join("b.txt"), from.join("gone.txt")], &dst, &probe).is_err());
        assert!(plan_drop(&[d.ancestors().last().unwrap().to_path_buf()], &dst, &probe).is_err());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_drag_is_placed_in_its_window() {
        // At 150 %, a window whose content starts at pixel (300, 150).
        let win = egui::Rect::from_min_size(egui::pos2(200.0, 100.0), egui::vec2(800.0, 600.0));
        assert_eq!(in_window(450, 300, win, 1.5), egui::pos2(100.0, 100.0));
        // On a screen to the left of the main one.
        let win = egui::Rect::from_min_size(egui::pos2(-1000.0, 0.0), egui::vec2(800.0, 600.0));
        assert_eq!(in_window(-990, 20, win, 1.0), egui::pos2(10.0, 20.0));
    }

    #[cfg(windows)]
    #[test]
    fn hdrop_block_is_a_header_and_a_double_nul_list() {
        let b = hdrop_block(&[PathBuf::from(r"C:\od\Báo cáo.txt"), PathBuf::from("C:/od/b")]);
        let head: Vec<u32> = b[..20].chunks_exact(4).map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect();
        assert_eq!(head, [20, 0, 0, 0, 1]);
        let list: Vec<u16> = b[20..].chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
        assert_eq!(String::from_utf16(&list).unwrap(), "C:\\od\\Báo cáo.txt\0C:\\od\\b\0\0");
    }

    #[test]
    fn paste_copies_overwrites_skips_and_moves_in_a_temp_folder() {
        let d = temp_dir("paste");
        let (src, dst) = (d.join("src"), d.join("dst"));
        std::fs::create_dir_all(src.join("sub")).unwrap();
        std::fs::create_dir_all(&dst).unwrap();
        std::fs::write(src.join("a.txt"), "new a").unwrap();
        std::fs::write(src.join("sub").join("b.txt"), "bbb").unwrap();
        std::fs::write(dst.join("a.txt"), "old").unwrap();
        let probe = |p: &Path| p.symlink_metadata().ok().map(|m| m.is_dir());
        let items = plan_paste(&[src.join("a.txt"), src.join("sub")], &dst, false, &probe).unwrap();
        assert!(items[0].conflict && !items[1].conflict);
        // Skip: the old a.txt stays, the folder is copied.
        let prog = Mutex::new(PasteProg::default());
        run_paste(&items, false, false, &prog, &AtomicBool::new(false));
        let g = prog.lock().unwrap().clone();
        assert!(g.finished && !g.stopped && g.errors.is_empty());
        assert_eq!((g.items, g.items_done, g.skipped, g.total, g.done), (1, 1, 1, 3, 3));
        assert_eq!(std::fs::read_to_string(dst.join("a.txt")).unwrap(), "old");
        assert_eq!(std::fs::read_to_string(dst.join("sub").join("b.txt")).unwrap(), "bbb");
        // Overwrite with that plan: sub was not there when it was asked about, so it is left alone.
        std::fs::write(dst.join("sub").join("b.txt"), "own").unwrap();
        let prog = Mutex::new(PasteProg::default());
        run_paste(&items, false, true, &prog, &AtomicBool::new(false));
        let g = prog.lock().unwrap().clone();
        assert_eq!((g.items_done, g.skipped, g.errors.len()), (1, 1, 0));
        assert_eq!(std::fs::read_to_string(dst.join("sub").join("b.txt")).unwrap(), "own");
        // Pasted again, now asked about both: a.txt replaced, sub merged; no part file left.
        let items = plan_paste(&[src.join("a.txt"), src.join("sub")], &dst, false, &probe).unwrap();
        assert!(items[0].conflict && items[1].conflict);
        let prog = Mutex::new(PasteProg::default());
        run_paste(&items, false, true, &prog, &AtomicBool::new(false));
        assert_eq!(prog.lock().unwrap().items_done, 2);
        assert_eq!(std::fs::read_to_string(dst.join("sub").join("b.txt")).unwrap(), "bbb");
        assert_eq!(std::fs::read_to_string(dst.join("a.txt")).unwrap(), "new a");
        assert!(!part_path(&dst.join("a.txt")).exists());
        assert!(src.join("a.txt").exists());
        // Move (a rename on the same drive): gone from src.
        let items = plan_paste(&[src.join("a.txt")], &dst.join("sub"), true, &probe).unwrap();
        let prog = Mutex::new(PasteProg::default());
        run_paste(&items, true, false, &prog, &AtomicBool::new(false));
        assert!(prog.lock().unwrap().errors.is_empty());
        assert!(!src.join("a.txt").exists());
        assert_eq!(std::fs::read_to_string(dst.join("sub").join("a.txt")).unwrap(), "new a");
        // Stopped before it starts: nothing copied.
        let items = plan_paste(&[src.join("sub")], &d, false, &probe).unwrap();
        let prog = Mutex::new(PasteProg::default());
        run_paste(&items, false, false, &prog, &AtomicBool::new(true));
        let g = prog.lock().unwrap().clone();
        assert!(g.stopped && g.finished && g.items_done == 0);
        assert!(!d.join("sub").exists());
        // A stopped file copy leaves the old file whole and no part file.
        let r = copy_file(&src.join("sub").join("b.txt"), &dst.join("a.txt"), true, &Mutex::new(PasteProg::default()), &AtomicBool::new(true));
        assert_eq!(r.unwrap_err().kind(), std::io::ErrorKind::Interrupted);
        assert_eq!(std::fs::read_to_string(dst.join("a.txt")).unwrap(), "new a");
        assert!(!part_path(&dst.join("a.txt")).exists());
        // A part file of that name that was there already is kept, not truncated or removed.
        std::fs::write(part_path(&dst.join("c.txt")), "mine").unwrap();
        copy_file(&src.join("sub").join("b.txt"), &dst.join("c.txt"), true, &Mutex::new(PasteProg::default()), &AtomicBool::new(false)).unwrap();
        assert_eq!(std::fs::read_to_string(dst.join("c.txt")).unwrap(), "bbb");
        assert_eq!(std::fs::read_to_string(part_path(&dst.join("c.txt"))).unwrap(), "mine");
        let r = copy_file(&src.join("sub").join("b.txt"), &dst.join("c.txt"), true, &Mutex::new(PasteProg::default()), &AtomicBool::new(true));
        assert!(r.is_err());
        assert_eq!(std::fs::read_to_string(part_path(&dst.join("c.txt"))).unwrap(), "mine");
        // Into itself under another spelling (resolved on disk): refused, the source kept.
        assert!(same_or_inside(&src.join("sub"), &src.join(".").join("sub").join("x")));
        assert!(!same_or_inside(&src.join("sub"), &dst.join("sub")));
        let it = PasteItem { src: dst.join("sub"), dst: dst.join(".").join("sub"), conflict: true };
        let prog = Mutex::new(PasteProg::default());
        run_paste(&[it], true, true, &prog, &AtomicBool::new(false));
        assert_eq!(prog.lock().unwrap().errors.len(), 1);
        assert!(dst.join("sub").join("b.txt").exists());
        // A file never replaces a folder.
        assert!(copy_tree(&dst.join("a.txt"), &dst.join("sub"), true, &Mutex::new(PasteProg::default()), &AtomicBool::new(false)).is_err());
        let _ = std::fs::remove_dir_all(&d);
    }

    /// A fake folder tree for the reports: folder -> (name, dir, size, state).
    fn fake_tree() -> HashMap<PathBuf, Vec<(&'static str, bool, u64, &'static str)>> {
        let r = PathBuf::from(r"C:\od");
        HashMap::from([
            (r.clone(), vec![("big.mp4", false, 900, "cloud"), ("a.txt", false, 10, "local"), ("sub", true, 0, "local"), ("online", true, 0, "cloud"), ("node_modules", true, 0, "local")]),
            (r.join("sub"), vec![("b.bin", false, 500, "local"), ("c.png", false, 10, "local")]),
            (r.join("node_modules"), vec![("dep.js", false, 10, "local")]),
        ])
    }

    fn fake_list(t: &HashMap<PathBuf, Vec<(&'static str, bool, u64, &'static str)>>, d: &Path) -> std::io::Result<Vec<Entry>> {
        let items = t.get(d).ok_or_else(|| std::io::Error::other("unreadable"))?;
        Ok(items.iter().map(|&(n, dir, size, state)| Entry { name: n.into(), path: d.join(n), dir, size, mtime: 0, state }).collect())
    }

    #[test]
    fn large_files_report_keeps_the_top_without_entering_online_folders() {
        let t = fake_tree();
        let st = Mutex::new(ReportState::default());
        let unpop = |e: &Entry| e.state == "cloud";
        large_report(Path::new(r"C:\od"), &mut |d| fake_list(&t, d), &unpop, &AtomicBool::new(false), &st);
        let g = st.lock().unwrap();
        let names: Vec<&str> = g.large.iter().map(|e| e.name.as_str()).collect();
        // node_modules counts here; the online-only folder is never listed.
        assert_eq!(names, ["big.mp4", "b.bin", "a.txt", "dep.js", "c.png"]);
        assert_eq!((g.c.files, g.c.dirs, g.c.skipped, g.c.stopped), (5, 3, 1, false));
        let mut v: Vec<Entry> = (0..10).map(|i| ent(&format!("f{i}"), false, i, 0, "local")).collect();
        let mut top = Vec::new();
        for e in v.drain(..) {
            push_top(&mut top, e, 3);
        }
        finish_top(&mut top, 3);
        assert_eq!(top.iter().map(|e| e.size).collect::<Vec<_>>(), [9, 8, 7]);
        // Cancelled: stops at once.
        let st = Mutex::new(ReportState::default());
        large_report(Path::new(r"C:\od"), &mut |d| fake_list(&t, d), &unpop, &AtomicBool::new(true), &st);
        assert!(st.lock().unwrap().c.stopped);
    }

    #[test]
    fn rename_never_replaces_another_file() {
        let d = temp_dir("rename");
        // Names Windows keeps apart although their lower case is the same.
        for (a, b) in [("stra\u{1E9E}e.txt", "stra\u{DF}e.txt"), ("\u{212A}.txt", "K.txt"), ("\u{2126}.txt", "\u{3A9}.txt")] {
            std::fs::write(d.join(a), "one").unwrap();
            std::fs::write(d.join(b), "two").unwrap();
            assert!(!eq_ci(&d.join(a), &d.join(b)));
            assert_eq!(rename_new(&d.join(a), &d.join(b)).unwrap_err().kind(), std::io::ErrorKind::AlreadyExists);
            assert_eq!(std::fs::read_to_string(d.join(a)).unwrap(), "one");
            assert_eq!(std::fs::read_to_string(d.join(b)).unwrap(), "two");
        }
        // A change of case only, Vietnamese letters too, and a new name.
        std::fs::write(d.join("đơn.txt"), "x").unwrap();
        assert!(eq_ci(&d.join("đơn.txt"), &d.join("ĐƠN.TXT")));
        rename_new(&d.join("đơn.txt"), &d.join("Đơn.txt")).unwrap();
        assert!(std::fs::read_dir(&d).unwrap().flatten().any(|e| e.file_name() == "Đơn.txt"));
        rename_new(&d.join("Đơn.txt"), &d.join("khác.txt")).unwrap();
        assert_eq!(std::fs::read_to_string(d.join("khác.txt")).unwrap(), "x");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_large_grid_decodes_each_picture_once() {
        assert_eq!(thumb_cap(5, 4), THUMB_CAP);
        // 4K: 30 x 13 tiles in view, each asked for in every frame.
        let mut c: ThumbCache<u32> = ThumbCache::new(thumb_cap(30, 13), 3);
        let keys: Vec<ThumbKey> = (0..30 * 13).map(|i| key(&format!("p{i}"), 1)).collect();
        let mut made = 0;
        for _ in 0..200 {
            let todo: Vec<ThumbKey> = keys.iter().filter(|k| c.get(k).is_none() && c.claim(k)).cloned().collect();
            made += todo.len();
            for k in todo {
                c.finish(k, Some(0));
            }
        }
        assert_eq!(made, keys.len());
    }

    #[test]
    fn a_stopped_duplicates_report_keeps_what_it_found() {
        let d = temp_dir("dupes-stop");
        for (n, body) in [("a.txt", "a long body"), ("b.txt", "a long body"), ("c.txt", "short"), ("d.txt", "short")] {
            std::fs::write(d.join(n), body).unwrap();
        }
        let mut list = |dir: &Path| -> std::io::Result<Vec<Entry>> {
            Ok(std::fs::read_dir(dir)?.flatten().map(|c| Entry { name: c.file_name().to_string_lossy().into_owned(), path: c.path(), dir: false, size: c.metadata().unwrap().len(), mtime: 0, state: "local" }).collect())
        };
        // Stopped at the first small file: the large pair was compared by then.
        let cancel = AtomicBool::new(false);
        let local = |p: &Path| {
            if matches!(name_of(p).as_str(), "c.txt" | "d.txt") {
                cancel.store(true, Ordering::Relaxed);
            }
            true
        };
        let st = Mutex::new(ReportState::default());
        dupes_report(&d, &mut list, &|_: &Entry| false, &local, &cancel, &st);
        let g = st.lock().unwrap();
        assert!(g.c.stopped);
        assert_eq!(g.groups.len(), 1);
        assert_eq!(g.groups[0].items.iter().map(|e| e.name.as_str()).collect::<Vec<_>>(), ["a.txt", "b.txt"]);
        drop(g);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn duplicates_by_size_then_contents_in_a_temp_folder() {
        let d = temp_dir("dupes");
        std::fs::create_dir_all(d.join("sub")).unwrap();
        std::fs::create_dir_all(d.join(".git")).unwrap();
        for (n, body) in [("a.txt", "same body"), ("sub/b.txt", "same body"), ("c.txt", "diff body"), ("d.txt", "x"), ("e.txt", ""), ("f.txt", ""), (".git/g.txt", "same body")] {
            std::fs::write(d.join(n), body).unwrap();
        }
        // The real files, listed with their sizes; one more "online only" of the same size.
        let list = |dir: &Path| -> std::io::Result<Vec<Entry>> {
            let mut v: Vec<Entry> = std::fs::read_dir(dir)?
                .flatten()
                .map(|c| {
                    let m = c.metadata().unwrap();
                    Entry { name: c.file_name().to_string_lossy().into_owned(), path: c.path(), dir: m.is_dir(), size: m.len(), mtime: 0, state: "local" }
                })
                .collect();
            if dir == d.as_path() {
                v.push(Entry { name: "cloud.txt".into(), path: dir.join("cloud.txt"), dir: false, size: 9, mtime: 0, state: "cloud" });
            }
            Ok(v)
        };
        let mut list = list;
        let st = Mutex::new(ReportState::default());
        dupes_report(&d, &mut list, &|_| false, &|p: &Path| p.exists(), &AtomicBool::new(false), &st);
        let g = st.lock().unwrap();
        assert_eq!(g.groups.len(), 1);
        let grp = &g.groups[0];
        assert_eq!(grp.size, 9);
        let mut names: Vec<String> = grp.items.iter().map(|e| e.name.clone()).collect();
        names.sort();
        assert_eq!(names, ["a.txt", "b.txt"]);
        assert_eq!(dup_wasted(grp), 9);
        // c.txt has the same size, other contents (hashed, not grouped); .git is not walked;
        // empty files never count; the online-only file is counted, never read.
        assert_eq!(g.c.to_hash, 3);
        assert_eq!(g.c.cloud, 1);
        assert!(!g.c.done && !g.c.stopped);
        let txt = report_text(ReportKind::Dupes, &[], &g.groups);
        assert!(txt.starts_with("# 2 × 9 B\r\n"));
        drop(g);
        assert_eq!(hash_file(&d.join("a.txt"), &AtomicBool::new(false)), hash_file(&d.join("sub").join("b.txt"), &AtomicBool::new(false)));
        assert_ne!(hash_file(&d.join("a.txt"), &AtomicBool::new(false)), hash_file(&d.join("c.txt"), &AtomicBool::new(false)));
        assert_eq!(hash_file(&d.join("a.txt"), &AtomicBool::new(true)), None);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn size_groups_and_hash_groups() {
        let files = vec![ent("a", false, 5, 0, "local"), ent("b", false, 5, 0, "pinned"), ent("c", false, 5, 0, "cloud"), ent("d", false, 7, 0, "local"), ent("e", false, 0, 0, "local"), ent("f", false, 0, 0, "local"), ent("g", false, 9, 0, "local"), ent("h", false, 9, 0, "local")];
        let (g, cloud) = size_groups(files);
        assert_eq!(cloud, 1);
        assert_eq!(g.iter().map(|x| (x[0].size, x.len())).collect::<Vec<_>>(), [(9, 2), (5, 2)]);
        let h = |b: u8| [b; 32];
        let groups = group_by_hash(vec![(ent("b", false, 5, 0, "local"), h(1)), (ent("a", false, 5, 0, "local"), h(1)), (ent("c", false, 5, 0, "local"), h(2))]);
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].items.iter().map(|e| e.name.as_str()).collect::<Vec<_>>(), ["a", "b"]);
        let large = vec![ent("x.iso", false, 2048, 0, "local")];
        assert_eq!(report_text(ReportKind::Large, &large, &[]), format!("2.0 KB\t{}", PathBuf::from(r"C:\od\x.iso").display()));
    }

    /// The pure helpers never touch the disk; this one only reads a temp folder's drive.
    #[test]
    fn disk_free_of_the_temp_drive() {
        let dir = std::env::temp_dir();
        if let Some((free, total)) = disk_free(&dir) {
            assert!(total > 0 && free <= total);
        }
    }

    #[test]
    fn root_matches_whole_folder_names_only() {
        let roots = vec![("OneDrive".to_string(), PathBuf::from(r"C:\Users\a\OneDrive")), ("OneDrive - Contoso".to_string(), PathBuf::from(r"C:\Users\a\OneDrive - Contoso"))];
        let name = |p: &str| root_for(&roots, Path::new(p)).map(|(n, _)| n.as_str());
        // The business folder starts with the personal one's text: never taken for it.
        assert_eq!(name(r"C:\Users\a\OneDrive - Contoso"), Some("OneDrive - Contoso"));
        assert_eq!(name(r"C:\Users\a\OneDrive - Contoso\Docs\x.txt"), Some("OneDrive - Contoso"));
        assert_eq!(name(r"c:\users\A\onedrive\Docs"), Some("OneDrive"));
        assert_eq!(name(r"C:\Users\a\OneDrive"), Some("OneDrive"));
        assert_eq!(name(r"C:\Users\a\OneDriveTemp\x"), None);
        assert_eq!(name(r"C:\Users\a"), None);
        // Nested roots: the nearest one.
        let nested = vec![("outer".to_string(), PathBuf::from(r"C:\od")), ("inner".to_string(), PathBuf::from(r"C:\od\shared"))];
        assert_eq!(root_for(&nested, Path::new(r"C:\od\shared\x")).map(|(n, _)| n.as_str()), Some("inner"));
        assert_eq!(root_for(&nested, Path::new(r"C:\od\sharedx")).map(|(n, _)| n.as_str()), Some("outer"));
    }

    #[test]
    fn modified_times_by_calendar_day() {
        use chrono::{Local, TimeZone};
        let at = |d: u32, h: u32, m: u32| Local.with_ymd_and_hms(2026, 3, d, h, m, 0).single().unwrap();
        let now = at(10, 0, 30);
        let secs = |t: chrono::DateTime<Local>| t.timestamp() as u64;
        assert_eq!(fmt_time_at(secs(at(10, 0, 10)), now), at(10, 0, 10).format(crate::i18n::t("Hôm nay %H:%M")).to_string());
        // Half an hour ago, but yesterday: not "today".
        assert_eq!(fmt_time_at(secs(at(9, 23, 59)), now), at(9, 23, 59).format(crate::i18n::t("Hôm qua %H:%M")).to_string());
        assert_eq!(fmt_time_at(secs(at(7, 12, 0)), now), crate::i18n::tf(format!("{} ngày trước", 3)));
        assert_eq!(fmt_time_at(secs(at(4, 1, 0)), now), crate::i18n::tf(format!("{} ngày trước", 6)));
        assert_eq!(fmt_time_at(secs(at(3, 23, 0)), now), "03/03/2026 23:00");
        // Later today (a clock ahead) and tomorrow: the full date.
        assert_eq!(fmt_time_at(secs(at(10, 9, 0)), now), "10/03/2026 09:00");
        assert_eq!(fmt_time_at(secs(at(11, 9, 0)), now), "11/03/2026 09:00");
        assert_eq!(fmt_time_at(u64::MAX, now), "");
        // No time from the file system: blank, not 01/01/1970.
        assert_eq!(fmt_time_at(0, now), "");
        assert_eq!(fmt_date(0), "");
        assert_eq!(fmt_date(u64::MAX), "");
        assert_eq!(fmt_date(secs(at(3, 23, 0))), "03/03/2026 23:00");
    }

    #[test]
    fn search_names_leave_room_for_their_folder() {
        // A short folder: the name gets all the rest.
        assert_eq!(name_room(400.0, 60.0, 8.0), 332.0);
        // A long folder takes at most 45%.
        assert_eq!(name_room(400.0, 1000.0, 8.0), 212.0);
        assert_eq!(name_room(400.0, f32::INFINITY, 8.0), 212.0);
        assert_eq!(name_room(400.0, f32::NAN, 0.0), 220.0);
        assert_eq!(name_room(0.0, 50.0, 8.0), 0.0);
        assert_eq!(name_room(f32::NAN, 50.0, 8.0), 0.0);
        assert_eq!(name_room(5.0, 50.0, 8.0), 0.0);
    }

    #[test]
    fn names_sort_naturally() {
        use std::cmp::Ordering::*;
        assert_eq!(natural_cmp("file2", "file10"), Less);
        assert_eq!(natural_cmp("File10", "file9"), Greater);
        assert_eq!(natural_cmp("a", "B"), Less);
        assert_eq!(natural_cmp("x007", "x7"), Greater);
        assert_eq!(natural_cmp("x7", "x007"), Less);
        assert_eq!(natural_cmp("Báo cáo 2", "báo cáo 12"), Less);
        assert_eq!(natural_cmp("abc", "abc"), Equal);
        assert_eq!(natural_cmp("ab", "abc"), Less);
        assert_ne!(natural_cmp("ABC", "abc"), Equal);
        // Digit runs longer than any integer.
        assert_eq!(natural_cmp("v99999999999999999999999", "v100000000000000000000000"), Less);
        let mut v = vec![ent("img10.png", false, 5, 1, "local"), ent("img2.png", false, 5, 1, "local"), ent("img1.png", false, 5, 1, "local"), ent("d10", true, 0, 0, "local"), ent("d9", true, 0, 0, "local")];
        let none = HashMap::new();
        v.sort_by(|a, b| cmp_entries(a, b, SortKey::Name, true, &none));
        let names: Vec<&str> = v.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, ["d9", "d10", "img1.png", "img2.png", "img10.png"]);
        // Equal sizes / times fall back to the name.
        v.sort_by(|a, b| cmp_entries(a, b, SortKey::Size, true, &none));
        let names: Vec<&str> = v.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, ["d9", "d10", "img1.png", "img2.png", "img10.png"]);
        v.reverse();
        v.sort_by(|a, b| cmp_entries(a, b, SortKey::Modified, true, &none));
        assert_eq!(v[2].name, "img1.png");
    }

    #[test]
    fn new_folder_names_are_free() {
        let there = ["Thư mục mới", "Thư mục mới (2)", "x"];
        let taken = |n: &str| there.iter().any(|t| t.to_lowercase() == n.to_lowercase());
        assert_eq!(free_name("Thư mục mới", &taken), "Thư mục mới (3)");
        assert_eq!(free_name("New", &taken), "New");
        assert_eq!(free_name("X", &taken), "X (2)");
        // Everything taken: the base name (the create then reports the clash).
        assert_eq!(free_name("a", &|_| true), "a");
    }

    #[test]
    fn rename_rebases_paths_under_it() {
        let old = Path::new(r"C:\od\Docs");
        let new = Path::new(r"C:\od\Papers");
        assert_eq!(rebase(Path::new(r"C:\od\Docs"), old, new), Some(PathBuf::from(r"C:\od\Papers")));
        assert_eq!(rebase(Path::new(r"c:\OD\docs\a\b.txt"), old, new), Some(PathBuf::from(r"C:\od\Papers\a\b.txt")));
        assert_eq!(rebase(Path::new(r"C:\od\Docs\"), old, new), Some(PathBuf::from(r"C:\od\Papers")));
        // Only whole folder names: "Docs2" is not under "Docs".
        assert_eq!(rebase(Path::new(r"C:\od\Docs2\x"), old, new), None);
        assert_eq!(rebase(Path::new(r"C:\od"), old, new), None);
        assert_eq!(rebase(Path::new(r"D:\Docs"), old, new), None);
        assert_eq!(rebase(Path::new(r"C:\od\Báo cáo\x"), Path::new(r"C:\od\BÁO CÁO"), new), Some(PathBuf::from(r"C:\od\Papers\x")));
        assert_eq!(rebase(Path::new("x"), Path::new(""), new), None);
    }

    #[test]
    fn go_to_path_input() {
        let cwd = Path::new(r"C:\od\Docs");
        assert_eq!(parse_goto(r#"  "C:\od\a b\x.txt"  "#, Some(cwd)), Some(PathBuf::from(r"C:\od\a b\x.txt")));
        assert_eq!(parse_goto("C:/od/Docs/", Some(cwd)), Some(PathBuf::from(r"C:\od\Docs")));
        assert_eq!(parse_goto(r"\\server\share\x", None), Some(PathBuf::from(r"\\server\share\x")));
        // A name or sub\folder: under the folder shown.
        assert_eq!(parse_goto(r"Sub\Báo cáo", Some(cwd)), Some(PathBuf::from(r"C:\od\Docs\Sub\Báo cáo")));
        assert_eq!(parse_goto("Sub", None), None);
        for bad in ["", "   ", "\"\"", r"C:\od\..\x", r"..\x", r".\x", r"C:\od\*.txt", "C:", r"C:x", r"\od\x", r"\\?\C:\od", "a|b"] {
            assert_eq!(parse_goto(bad, Some(cwd)), None, "{bad}");
        }
    }

    #[test]
    fn text_head_never_ends_in_half_a_character() {
        // "é" is 2 bytes: a 5-byte limit cuts the third one in half.
        let buf = "éééé".as_bytes();
        assert_eq!(text_head(&buf[..5], 5).as_deref(), Some("éé"));
        // Invalid bytes in the middle still show as "�" (not a cut).
        assert_eq!(text_head(b"a\xffb", 100).as_deref(), Some("a\u{fffd}b"));
        assert_eq!(fmt_date(u64::MAX), "");
        // 0 means "no time" (it would show as 1970), so it shows nothing; a real time shows a date.
        assert_eq!(fmt_date(0), "");
        assert!(!fmt_date(1_700_000_000).is_empty());
    }

    #[test]
    fn paste_speed_and_time_left() {
        assert_eq!(paste_eta(0, 100, 5.0), None);
        assert_eq!(paste_eta(50, 100, 0.5), None);
        assert_eq!(paste_eta(50, 0, 5.0), None);
        assert_eq!(paste_eta(50, 100, f64::NAN), None);
        assert_eq!(paste_eta(100, 400, 2.0), Some((50, 6)));
        assert_eq!(paste_eta(400, 400, 2.0), Some((200, 0)));
        // Done past the total (a file grew while copied): nothing left, never negative.
        assert_eq!(paste_eta(500, 400, 1.0), Some((500, 0)));
        assert_eq!(fmt_dur(0), "0:00");
        assert_eq!(fmt_dur(42), "0:42");
        assert_eq!(fmt_dur(725), "12:05");
        assert_eq!(fmt_dur(3723), "1:02:03");
    }

    #[test]
    fn a_gone_folder_falls_back_to_its_nearest_parent_in_onedrive() {
        let root = Path::new(r"C:\od");
        let there = [r"C:\od", r"C:\od\A", r"C:\"];
        let is_dir = |d: &Path| there.iter().any(|t| eq_ci(d, Path::new(t)));
        assert_eq!(nearest_existing(Path::new(r"C:\od\A\B\C"), root, &is_dir), Some(PathBuf::from(r"C:\od\A")));
        assert_eq!(nearest_existing(Path::new(r"C:\od\X"), root, &is_dir), Some(PathBuf::from(r"C:\od")));
        // Case as Windows: "c:\OD\a" is "C:\od\A".
        assert_eq!(nearest_existing(Path::new(r"c:\OD\a\gone"), root, &is_dir), Some(PathBuf::from(r"c:\OD\a")));
        // Never above the OneDrive folder, even when its parent is there.
        assert_eq!(nearest_existing(Path::new(r"C:\od\X"), root, &|d: &Path| eq_ci(d, Path::new(r"C:\"))), None);
        assert_eq!(nearest_existing(root, root, &is_dir), None);
        assert_eq!(nearest_existing(Path::new(r"D:\elsewhere\x"), root, &|_: &Path| true), None);
    }

    #[test]
    fn sync_filter_by_state() {
        let all = [ent("a.txt", false, 1, 0, "cloud"), ent("b.txt", false, 1, 0, "local"), ent("Docs", true, 0, 0, "pinned")];
        let keep = |f: SyncFilter| all.iter().filter(|e| sync_matches(f, e)).map(|e| e.name.as_str()).collect::<Vec<_>>();
        assert_eq!(keep(SyncFilter::All), ["a.txt", "b.txt", "Docs"]);
        assert_eq!(keep(SyncFilter::Cloud), ["a.txt"]);
        assert_eq!(keep(SyncFilter::OnDevice), ["b.txt", "Docs"]);
        assert_eq!(keep(SyncFilter::Pinned), ["Docs"]);
        assert_eq!(SYNC_FILTERS[0], SyncFilter::All);
        assert_eq!(filter_label(Kind::All, SyncFilter::All), kind_label(Kind::All));
        assert_eq!(filter_label(Kind::Image, SyncFilter::All), kind_label(Kind::Image));
        assert_eq!(filter_label(Kind::All, SyncFilter::Cloud), sync_label(SyncFilter::Cloud));
        assert_eq!(filter_label(Kind::Doc, SyncFilter::Pinned), format!("{} · {}", kind_label(Kind::Doc), sync_label(SyncFilter::Pinned)));
    }
}
