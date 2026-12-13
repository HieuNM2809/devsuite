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

/// Subfolders listed at most in a breadcrumb dropdown.
const CRUMB_MENU_MAX: usize = 300;

/// Search results kept at most: the walk stops there.
const MAX_FOUND: usize = 1000;
/// Folders kept in the Back / Forward history.
const HISTORY: usize = 50;
const ROW_H: f32 = 36.0;
/// Grid tiles, the gap between them and the square the picture sits in.
const TILE_W: f32 = 112.0;
const TILE_H: f32 = 132.0;
const GRID_GAP: f32 = 8.0;
const THUMB_BOX: f32 = 68.0;
/// Thumbnails are decoded at twice the box (sharp on high-DPI screens); the details panel
/// preview larger. At most THUMB_CAP / PREVIEW_CAP are kept, THUMB_JOBS decoded at a time.
const THUMB_PX: u32 = 136;
const PREVIEW_PX: u32 = 480;
const THUMB_CAP: usize = 160;
const PREVIEW_CAP: usize = 8;
const THUMB_JOBS: usize = 3;
/// Pictures larger than this get the icon, not a thumbnail.
const THUMB_MAX_BYTES: u64 = 40 * 1024 * 1024;
/// Text shown in the details panel: the start of the file.
const TEXT_PREVIEW_BYTES: usize = 6 * 1024;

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
    /// The subfolders of the breadcrumb folder whose dropdown is open, read once per opening.
    crumb_menu: Option<(PathBuf, Vec<(String, PathBuf)>)>,
    /// Rename dialog: the name whose extension change the user was warned about (a second
    /// Enter renames), and how many characters to select when the dialog opens.
    rename_ext_ok: Option<String>,
    naming_sel: Option<usize>,
    /// Free / total bytes of the drive of the current OneDrive folder, read at most every 10 s.
    disk_cache: Option<(PathBuf, std::time::Instant, Option<(u64, u64)>)>,
}

impl OneDrive {
    pub fn new(saved: Option<PathBuf>) -> Self {
        let roots = od::list_roots();
        let cwd = saved
            .filter(|p| p.is_dir() && roots.iter().any(|(_, r)| starts_with_ci(p, r)))
            .or_else(|| roots.first().map(|(_, p)| p.clone()));
        let saved = load_saved();
        let (thumb_tx, thumb_rx) = std::sync::mpsc::channel();
        let mut me = Self {
            roots,
            cwd: None,
            items: vec![],
            filter: String::new(),
            selected: HashSet::new(),
            sort: (saved.sort, saved.asc),
            message: None,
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
            crumb_menu: None,
            rename_ext_ok: None,
            naming_sel: None,
            disk_cache: None,
        };
        if let Some(c) = cwd {
            me.go(c);
        }
        me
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
        if self.load(c) {
            let gone = |p: &PathBuf| p.symlink_metadata().is_err();
            self.selected.retain(|p| !gone(p));
            if let Some(s) = self.search.as_mut() {
                s.found.retain(|e| !gone(&e.path));
            }
            if self.focus.as_ref().is_some_and(gone) {
                self.focus = None;
            }
        }
    }

    /// Reads folder `path` into the list; false (with the error shown) when it cannot be read.
    fn load(&mut self, path: PathBuf) -> bool {
        match od::list_dir(&path) {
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
        self.roots.iter().find(|(_, r)| starts_with_ci(p, r))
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
        let ext = e.path.extension().and_then(|x| x.to_str()).unwrap_or("").to_ascii_lowercase();
        if matches!(ext.as_str(), "mmd" | "mermaid") {
            actions.push(Action::OpenInMermaid(e.path.clone()));
        } else if is_text_file(&e.path, &ext, e.size) {
            actions.push(Action::OpenInCode(e.path.clone()));
        } else if let Err(err) = od::open_in_shell(&e.path, false) {
            self.message = Some((err.to_string(), true));
        }
    }

    fn pin(&mut self, paths: Vec<PathBuf>, keep: bool) {
        let errors = od::set_pinned(&paths, keep);
        self.message = Some(if errors.is_empty() {
            (if keep { crate::i18n::t("Luôn giữ trên máy này: OneDrive đang tải về").into() } else { crate::i18n::t("Đã giải phóng dung lượng (chỉ giữ trên mạng)").into() }, false)
        } else {
            (errors.join("\n"), true)
        });
        self.reload();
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
        let dir = path.is_dir();
        self.naming_sel = Some(stem_chars(&name, dir));
        self.rename_ext_ok = None;
        self.naming = Some((Some(path), name));
    }

    /// Opens the new-folder dialog, the suggested name selected.
    fn start_new_folder(&mut self) {
        let name: String = crate::i18n::t("Thư mục mới").into();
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
        // Keys pressed while a dialog was open belong to the dialog, even in the frame it closes.
        let modal_before = self.naming.is_some() || self.confirm_delete.is_some();
        let cwd_before = self.cwd.clone();
        self.poll_delete(&ctx);
        self.poll_search(&ctx);
        self.poll_thumbs(&ctx);
        self.poll_sizes(&ctx);
        // Mouse side buttons: Back / Forward.
        if ui.rect_contains_pointer(ui.max_rect()) {
            let (b, f) = ui.input(|i| (i.pointer.button_pressed(egui::PointerButton::Extra1), i.pointer.button_pressed(egui::PointerButton::Extra2)));
            if b {
                self.history(false);
            } else if f {
                self.history(true);
            }
        }
        let mut search_req = false;
        let mut to_list = false;
        let width = ui.available_width();
        let (icons_only, two_rows) = toolbar_mode(width);
        let roomy = width >= 1000.0;
        // Toolbar
        egui::Frame::new().fill(card_bg).inner_margin(egui::Margin::symmetric(14, 10)).show(ui, |ui| {
            // One height (30 px) for the root picker, the buttons and the filter box.
            ui.spacing_mut().interact_size.y = 30.0;
            ui.horizontal(|ui| {
                crate::icons::show(ui, "onedrive", 18.0, brand_blue(p));
                if roomy {
                    ui.label(RichText::new("OneDrive").family(crate::theme::semibold()).size(15.0));
                }
                let cur_root = self.cwd.as_deref().and_then(|c| self.root_of(c)).map(|(n, _)| n.clone()).unwrap_or_default();
                let mut pick: Option<PathBuf> = None;
                egui::ComboBox::from_id_salt("od-root").selected_text(cur_root).width(if roomy { 190.0 } else { 140.0 }).show_ui(ui, |ui| {
                    for (name, path) in &self.roots {
                        if ui.selectable_label(false, name).clicked() {
                            pick = Some(path.clone());
                        }
                    }
                });
                if let Some(pth) = pick {
                    self.go(pth);
                }
                let (can_back, can_fwd) = (!self.back.is_empty(), !self.fwd.is_empty());
                if ui.add_enabled_ui(can_back, |ui| crate::kit::btn(ui, p, "chevron-left", "").on_hover_text(crate::i18n::t("Quay lại (Alt+←)"))).inner.clicked() {
                    self.history(false);
                }
                if ui.add_enabled_ui(can_fwd, |ui| crate::kit::btn(ui, p, "chevron-right", "").on_hover_text(crate::i18n::t("Tiến tới (Alt+→)"))).inner.clicked() {
                    self.history(true);
                }
                if crate::kit::btn(ui, p, "push", "").on_hover_text(crate::i18n::t("Lên thư mục cha (Backspace)")).clicked() {
                    self.up();
                }
                if crate::kit::btn(ui, p, "refresh", "").on_hover_text(crate::i18n::t("Làm mới (F5)")).clicked() {
                    self.reload();
                }
                let fw = if roomy { 220.0 } else { (width - 600.0).clamp(110.0, 220.0) };
                let fr = ui
                    .add(egui::TextEdit::singleline(&mut self.filter).id(filter_id()).hint_text(crate::i18n::t("Lọc trong thư mục…")).desired_width(fw).min_size(egui::vec2(0.0, 30.0)).align(egui::Align2::LEFT_CENTER))
                    .on_hover_text(crate::i18n::t("Gõ để lọc thư mục này (Ctrl+F); Enter: tìm cả trong thư mục con"));
                if fr.lost_focus() && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Enter)) {
                    search_req = true;
                }
                if fr.has_focus() && ui.input(|i| i.key_pressed(egui::Key::ArrowDown)) {
                    fr.surrender_focus();
                    to_list = true;
                }
                if crate::kit::btn(ui, p, "search", "").on_hover_text(crate::i18n::t("Tìm cả trong thư mục con (Enter)")).clicked() {
                    search_req = true;
                }
                // The kind filter: folders, pictures, documents…
                let kind_txt = RichText::new(kind_label(self.kind)).color(if self.kind == Kind::All { p.fg2 } else { p.accent });
                egui::ComboBox::from_id_salt("od-kind").selected_text(kind_txt).width(if roomy { 120.0 } else { 100.0 }).show_ui(ui, |ui| {
                    for k in KINDS {
                        if ui.selectable_label(self.kind == k, kind_label(k)).clicked() {
                            self.kind = k;
                            self.reveal = true;
                        }
                    }
                })
                .response
                .on_hover_text(crate::i18n::t("Chỉ hiện một loại mục"));
                if crate::kit::btn(ui, p, "new-folder", "").on_hover_text(crate::i18n::t("Thư mục mới…")).clicked() {
                    self.start_new_folder();
                }
                crate::kit::tb_sep(ui, p);
                let mut v = self.view;
                if crate::kit::seg(ui, p, &mut v, &[(View::List, crate::i18n::t("Danh sách")), (View::Grid, crate::i18n::t("Lưới"))]) {
                    self.view = v;
                    self.reveal = true;
                    self.save();
                }
                let r = crate::kit::btn(ui, p, "info", "").on_hover_text(crate::i18n::t("Bảng chi tiết"));
                if self.details {
                    ui.painter().rect_stroke(r.rect, 7.0, egui::Stroke::new(1.5, p.accent), egui::StrokeKind::Inside);
                }
                if r.clicked() {
                    self.details = !self.details;
                    self.save();
                }
                if !two_rows {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| self.links(ui, p, actions, icons_only, true));
                }
            });
            if two_rows {
                ui.add_space(6.0);
                ui.horizontal(|ui| self.links(ui, p, actions, width < 600.0, false));
            }
        });
        ui.painter().hline(ui.max_rect().x_range(), ui.cursor().top(), egui::Stroke::new(1.0, p.border));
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
        // Details side panel (hidden while the tab is too narrow for it).
        if self.details && width >= 560.0 {
            egui::Panel::right("od-details")
                .resizable(true)
                .default_size(300.0)
                .size_range(240.0..=520.0)
                .frame(egui::Frame::new().fill(card_bg).stroke(egui::Stroke::new(1.0, p.border)).inner_margin(14))
                .show(ui, |ui| self.details_ui(ui, p, &shown, &sizes, &mut rq));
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
                        ui.label(small(txt, p.fg3));
                    }
                } else {
                    let total: u64 = shown.iter().filter(|e| !e.dir).map(|e| e.size).sum();
                    let cloud = shown.iter().filter(|e| e.state == "cloud").count();
                    ui.label(small(crate::i18n::tf(format!("{} mục · {} · {} chỉ trên mạng", shown.len(), fmt_size(total), cloud)), p.fg3));
                }
                let picked: Vec<&Entry> = shown.iter().filter(|e| self.selected.contains(&e.path)).collect();
                if !picked.is_empty() {
                    let bytes: u64 = picked.iter().map(|e| entry_bytes(e, &sizes)).sum();
                    ui.label(small(crate::i18n::tf(format!("Đã chọn {} ({}) ·", picked.len(), fmt_size(bytes))), p.fg2));
                }
                if self.deleting.is_some() {
                    ui.label(small(crate::i18n::t("Đang chuyển vào Thùng rác…").into(), p.fg2));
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
        if let Some((m, is_err)) = &self.message {
            ui.horizontal(|ui| {
                ui.add_space(12.0);
                ui.add(egui::Label::new(RichText::new(m).color(if *is_err { crate::kit::RED } else { ok_green(p) })).wrap());
            });
        }
        ui.add_space(4.0);
        self.selection_bar(ui, p, &shown, &sizes, &mut rq);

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
                match self.view {
                    View::List => self.list_ui(ui, p, &shown, &sizes, avail, actions, &mut rq),
                    View::Grid => self.grid_ui(ui, p, &shown, &sizes, avail, actions, &mut rq),
                }
                if shown.is_empty() {
                    let title = |s: String| RichText::new(s).family(crate::theme::semibold()).size(15.0);
                    let kind_hides = self.kind != Kind::All && self.search.as_ref().is_none_or(|s| s.progress.done) && self.any_without_kind();
                    if kind_hides {
                        let mut all = false;
                        crate::kit::empty_state(ui, p, "filter", title(crate::i18n::tf(format!("Không có mục loại “{}”.", kind_label(self.kind)))), crate::i18n::t("Bộ lọc loại đang ẩn các mục khác."), |ui| {
                            if ui.add(crate::kit::primary(crate::i18n::t("Hiện mọi loại"), p).min_size(egui::vec2(0.0, 30.0))).clicked() {
                                all = true;
                            }
                        });
                        if all {
                            self.kind = Kind::All;
                        }
                    } else if let Some(s) = &self.search {
                        if s.progress.done {
                            crate::kit::empty_state(ui, p, "search", title(crate::i18n::tf(format!("Không tìm thấy “{}”", s.query.trim()))), crate::i18n::t("Đã tìm trong thư mục này và mọi thư mục con."), |_| {});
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
                        crate::kit::empty_state(ui, p, "folder", title(crate::i18n::t("Thư mục trống.").into()), crate::i18n::t("Chưa có file hay thư mục nào ở đây."), |ui| {
                            if ui.add(crate::kit::primary(crate::i18n::t("Thư mục mới…"), p).min_size(egui::vec2(0.0, 30.0))).clicked() {
                                rq.new_folder = true;
                            }
                        });
                    }
                }
            });

        // Legend
        ui.horizontal(|ui| {
            ui.add_space(12.0);
            for st in ["cloud", "local", "pinned"] {
                let (txt, fg, bg) = badge(st, p.dark);
                pill(ui, txt, fg, bg);
            }
            ui.add(egui::Label::new(RichText::new(crate::i18n::t("Chuột phải: giữ trên máy / giải phóng dung lượng, mở bằng Code, Arke…")).size(12.0).color(p.fg2)).truncate())
                .on_hover_text(crate::i18n::t("Bàn phím: ↑ ↓ chọn (Shift: nhiều mục) · Enter mở · Backspace lên thư mục cha · Alt+← / Alt+→ quay lại / tiến tới · Del: Thùng rác · F2 đổi tên · Ctrl+A chọn hết · Ctrl+Shift+C copy đường dẫn · Ctrl+F lọc · gõ tên để nhảy tới"));
        });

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
        if self.naming.is_none() && self.confirm_delete.is_none() && self.selected.len() == 1 && !ui.ctx().egui_wants_keyboard_input() && ui.input(|i| i.key_pressed(egui::Key::F2)) {
            let path = self.selected.iter().next().cloned().unwrap();
            let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            self.start_rename(path, name);
        }
        if rq.new_folder {
            self.start_new_folder();
        }
        self.naming_ui(ui.ctx(), p);
        self.delete_ui(ui.ctx(), p);
        if let Some((paths, keep)) = rq.pin.take() {
            self.pin(paths, keep);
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
        if ui.input(|i| i.key_pressed(egui::Key::F5)) {
            self.reload();
        }
        let free = !modal_before && self.naming.is_none() && self.confirm_delete.is_none() && self.cwd == cwd_before && !ctx.egui_wants_keyboard_input() && !ctx.any_popup_open();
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
        if c.join(".git").exists() {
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
                        let _ = od::open_in_shell(&c, false);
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
        let rel = c.strip_prefix(&root).map(Path::to_path_buf).unwrap_or_default();
        let mut acc = root.clone();
        let segs: Vec<(String, PathBuf)> = rel
            .components()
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
            let mut txt = RichText::new(n).color(p.fg);
            if i + 1 == segs.len() {
                txt = txt.family(crate::theme::semibold());
            }
            if ui.link(txt).clicked() {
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
            let kids = od::list_dir(dir).map(|v| subfolders(&v)).unwrap_or_default();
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
                    if crate::kit::btn(ui, p, "copy", t("Copy đường dẫn")).on_hover_text("Ctrl+Shift+C").clicked() {
                        ui.ctx().copy_text(paths.iter().map(|x| x.display().to_string()).collect::<Vec<_>>().join("\r\n"));
                        crate::kit::toast(ui.ctx(), crate::kit::Kind::Info, crate::i18n::tf(format!("Đã copy {} đường dẫn", paths.len())));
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
            crate::icons::show(ui, "folder", 18.0, Color32::from_rgb(0xe8, 0xa9, 0x3a));
            ui.add(egui::Label::new(RichText::new(title).family(crate::theme::semibold()).size(15.0)).truncate());
        });
        ui.add_space(8.0);
        let total = b.local + b.pinned + b.cloud;
        // A bar split by sync state (files only; folder contents are not counted).
        let (r, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 10.0), Sense::hover());
        ui.painter().rect_filled(r, 5.0, p.bg3);
        if total > 0 {
            let mut x = r.left();
            for (bytes, st) in [(b.pinned, "pinned"), (b.local, "local"), (b.cloud, "cloud")] {
                let w = r.width() * share(bytes, total);
                if w > 0.0 {
                    let seg = egui::Rect::from_min_size(egui::pos2(x, r.top()), egui::vec2(w, r.height()));
                    ui.painter().with_clip_rect(r).rect_filled(seg, 0.0, badge(st, p.dark).1);
                    x += w;
                }
            }
        }
        ui.add_space(8.0);
        egui::Grid::new("od-folder-sum").num_columns(2).spacing([12.0, 6.0]).show(ui, |ui| {
            field(ui, p, t("Nội dung"), crate::i18n::tf(format!("{} file · {} thư mục", b.files, b.dirs)));
            field(ui, p, t("Trên máy này"), fmt_size(b.local + b.pinned));
            field(ui, p, t("Luôn giữ"), fmt_size(b.pinned));
            field(ui, p, t("Chỉ trên mạng"), fmt_size(b.cloud));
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
            self.disk_cache = Some((c.clone(), std::time::Instant::now(), disk_free(&c)));
        }
        self.disk_cache.as_ref().and_then(|(_, _, v)| *v)
    }

    /// The list view: a table with sortable columns; the narrower the tab, the fewer columns.
    #[allow(clippy::too_many_arguments)]
    fn list_ui(&mut self, ui: &mut egui::Ui, p: &Palette, shown: &[Entry], sizes: &HashMap<PathBuf, SizeSum>, avail: f32, actions: &mut Vec<Action>, rq: &mut Reqs) {
        self.page = ((avail.max(120.0) - 32.0) / ROW_H).floor().max(1.0) as usize;
        self.cols = 1;
        let (state_full, show_mod) = table_cols(ui.available_width());
        let searching = self.search.is_some();
        let base = self.cwd.clone().unwrap_or_default();
        let focus_idx = self.focus.as_ref().and_then(|f| shown.iter().position(|e| &e.path == f));
        let header = |ui: &mut egui::Ui, me: &mut Self, label: &str, key: SortKey| {
            let arrow = if me.sort.0 == key { if me.sort.1 { " ▲" } else { " ▼" } } else { "" };
            if ui.add(egui::Label::new(RichText::new(format!("{label}{arrow}")).family(crate::theme::semibold()).color(p.fg2)).sense(Sense::click())).clicked() {
                me.sort = (key, if me.sort.0 == key { !me.sort.1 } else { true });
                me.save();
            }
        };
        let mut table = TableBuilder::new(ui)
            .striped(false)
            .resizable(false)
            .sense(Sense::click())
            .cell_layout(egui::Layout::left_to_right(egui::Align::Center))
            .max_scroll_height(avail.max(120.0));
        if std::mem::take(&mut self.reveal) {
            if let Some(i) = focus_idx {
                table = table.scroll_to_row(i, None);
            }
        }
        table = table.column(Column::exact(30.0)).column(Column::remainder().at_least(120.0).clip(true)).column(Column::exact(if state_full { 190.0 } else { 36.0 }));
        if show_mod {
            table = table.column(Column::exact(140.0));
        }
        table
            .column(Column::exact(100.0))
            .header(32.0, |mut h| {
                // The icon column sorts by type (extension).
                h.col(|ui| {
                    let on = self.sort.0 == SortKey::Type;
                    let txt = if on { if self.sort.1 { "▲" } else { "▼" } } else { "◇" };
                    let r = ui.add(egui::Label::new(RichText::new(txt).family(crate::theme::semibold()).color(if on { p.fg2 } else { p.fg3 })).sense(Sense::click()));
                    if r.on_hover_text(crate::i18n::t("Sắp xếp theo loại")).clicked() {
                        self.sort = (SortKey::Type, if on { !self.sort.1 } else { true });
                        self.save();
                    }
                });
                h.col(|ui| header(ui, self, crate::i18n::t("Tên"), SortKey::Name));
                h.col(|ui| header(ui, self, if state_full { crate::i18n::t("Trạng thái") } else { "☁" }, SortKey::State));
                if show_mod {
                    h.col(|ui| header(ui, self, crate::i18n::t("Sửa đổi"), SortKey::Modified));
                }
                h.col(|ui| {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| header(ui, self, crate::i18n::t("Kích thước"), SortKey::Size));
                });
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
                        let (g, c) = icon(e);
                        ui.label(RichText::new(g).size(16.0).color(c));
                    });
                    row.col(|ui| {
                        ui.label(RichText::new(&e.name).family(crate::theme::semibold()));
                        if searching {
                            let rel = rel_parent(&e.path, &base);
                            if !rel.is_empty() {
                                ui.label(RichText::new(rel).size(11.5).color(p.fg3));
                            }
                        }
                    });
                    row.col(|ui| {
                        let (txt, fg, bg) = badge(e.state, p.dark);
                        if state_full {
                            pill(ui, txt, fg, bg);
                        } else {
                            pill(ui, state_glyph(e.state), fg, bg).on_hover_text(txt);
                        }
                    });
                    if show_mod {
                        row.col(|ui| {
                            ui.label(RichText::new(fmt_time(e.mtime)).color(p.fg2));
                        });
                    }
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
                    let resp = row.response();
                    if resp.clicked() {
                        let m = resp.ctx.input(|i| i.modifiers);
                        self.click(shown, i, m);
                    }
                    if resp.double_clicked() {
                        rq.open = Some(e.clone());
                    }
                    resp.context_menu(|ui| self.item_menu(ui, e, shown, searching, actions, rq));
                });
            });
    }

    /// The grid view: tiles with an icon, or a thumbnail for pictures on this device.
    #[allow(clippy::too_many_arguments)]
    fn grid_ui(&mut self, ui: &mut egui::Ui, p: &Palette, shown: &[Entry], sizes: &HashMap<PathBuf, SizeSum>, avail: f32, actions: &mut Vec<Action>, rq: &mut Reqs) {
        // Sorting, as the list's column headers do.
        ui.horizontal(|ui| {
            ui.add_space(6.0);
            ui.label(RichText::new(crate::i18n::t("Sắp xếp")).size(12.0).color(p.fg3));
            let mut k = self.sort.0;
            let keys = [(SortKey::Name, crate::i18n::t("Tên")), (SortKey::Modified, crate::i18n::t("Sửa đổi")), (SortKey::Size, crate::i18n::t("Kích thước")), (SortKey::Type, crate::i18n::t("Loại")), (SortKey::State, crate::i18n::t("Trạng thái"))];
            if crate::kit::seg(ui, p, &mut k, &keys) {
                self.sort = (k, true);
                self.save();
            }
            let (arrow, tip) = if self.sort.1 { ("▲", crate::i18n::t("Tăng dần")) } else { ("▼", crate::i18n::t("Giảm dần")) };
            if crate::kit::btn(ui, p, "", arrow).on_hover_text(tip).clicked() {
                self.sort.1 = !self.sort.1;
                self.save();
            }
        });
        ui.add_space(6.0);
        if shown.is_empty() {
            self.cols = 1;
            return;
        }
        let cols = grid_cols(ui.available_width() - 16.0, GRID_GAP);
        self.cols = cols;
        let stride = TILE_H + GRID_GAP;
        let h = (avail - 34.0).max(120.0);
        self.page = ((h / stride).floor() as usize).max(1);
        let focus_idx = self.focus.as_ref().and_then(|f| shown.iter().position(|e| &e.path == f));
        let searching = self.search.is_some();
        let base = self.cwd.clone().unwrap_or_default();
        let mut sa = egui::ScrollArea::vertical().id_salt("od-grid").auto_shrink(false).max_height(h);
        if std::mem::take(&mut self.reveal) {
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
                                resp.context_menu(|ui| self.item_menu(ui, e, shown, searching, actions, rq));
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
            let (g, c) = icon(e);
            painter.text(pic.center(), egui::Align2::CENTER_CENTER, g, egui::FontId::proportional(40.0), c);
        }
        // The sync state: a small dot at the picture's corner.
        let (_, fg, bg) = badge(e.state, p.dark);
        let dot = pic.right_top() + egui::vec2(-2.0, 6.0);
        painter.circle_filled(dot, 9.0, surfaces(p).1);
        painter.circle_filled(dot, 9.0, bg);
        painter.text(dot, egui::Align2::CENTER_CENTER, state_glyph(e.state), egui::FontId::proportional(10.5), fg);
        let mut job = egui::text::LayoutJob::single_section(e.name.clone(), egui::TextFormat::simple(egui::FontId::proportional(12.5), p.fg));
        job.wrap = egui::text::TextWrapping { max_width: TILE_W - 12.0, max_rows: 2, break_anywhere: true, overflow_character: Some('…') };
        job.halign = egui::Align::Center;
        let g = painter.layout_job(job);
        painter.galley(egui::pos2(rect.center().x, pic.bottom() + 8.0), g, p.fg);
        let meta = if e.dir { size.map(size_label).unwrap_or_default() } else { fmt_size(e.size) };
        if !meta.is_empty() {
            painter.text(egui::pos2(rect.center().x, rect.bottom() - 10.0), egui::Align2::CENTER_CENTER, meta, egui::FontId::proportional(11.0), p.fg3);
        }
        resp
    }

    /// The right-click menu of an item (the selection, when the item is in it).
    fn item_menu(&mut self, ui: &mut egui::Ui, e: &Entry, shown: &[Entry], searching: bool, actions: &mut Vec<Action>, rq: &mut Reqs) {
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
        if e.dir && e.path.join(".git").exists() && ui.button(crate::i18n::t("Mở trong Git")).clicked() {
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
            let _ = od::open_in_shell(&e.path, true);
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
        if ui.button(crate::i18n::t("Copy đường dẫn")).clicked() {
            ui.ctx().copy_text(sel.iter().map(|x| x.display().to_string()).collect::<Vec<_>>().join("\r\n"));
            ui.close();
        }
        if ui.button(crate::i18n::t("Copy tên")).clicked() {
            ui.ctx().copy_text(sel.iter().map(|x| name_of(x)).collect::<Vec<_>>().join("\r\n"));
            ui.close();
        }
        if ui.button(crate::i18n::t("Đổi tên…    F2")).clicked() {
            self.start_rename(e.path.clone(), e.name.clone());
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
        if ui.button(RichText::new(crate::i18n::tf(format!("Chuyển vào Thùng rác{n}…    Del"))).color(crate::kit::RED)).clicked() {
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
                let (g, c) = icon(&e);
                ui.painter().text(r.center(), egui::Align2::CENTER_CENTER, g, egui::FontId::proportional(56.0), c);
                if e.state == "cloud" && is_image_ext(&ext_of(&e.path)) {
                    ui.painter().text(egui::pos2(r.center().x, r.bottom() - 14.0), egui::Align2::CENTER_CENTER, t("Chưa có trên máy này: không xem trước"), egui::FontId::proportional(11.0), p.fg3);
                }
            }
            ui.add_space(10.0);
            ui.add(egui::Label::new(RichText::new(&e.name).family(crate::theme::semibold()).size(15.0)).wrap());
            ui.add_space(4.0);
            let (txt, fg, bg) = badge(e.state, p.dark);
            pill(ui, txt, fg, bg);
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
                    field(ui, p, t("Kích thước"), crate::i18n::tf(format!("{} ({} byte)", fmt_size(e.size), e.size)));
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
                if crate::kit::btn(ui, p, "copy", t("Copy đường dẫn")).clicked() {
                    ui.ctx().copy_text(e.path.display().to_string());
                    crate::kit::toast(ui.ctx(), crate::kit::Kind::Info, crate::i18n::tf(format!("Đã copy {} đường dẫn", 1)));
                }
                if crate::kit::btn(ui, p, "folder", t("Hiện trong Explorer")).clicked() {
                    let _ = od::open_in_shell(&e.path, true);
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
            if key(Key::A) {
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
                crate::kit::toast(&ctx, crate::kit::Kind::Info, crate::i18n::tf(format!("Đã copy {} đường dẫn", picked.len())));
            } else if key(Key::F) {
                ctx.memory_mut(|mem| mem.request_focus(filter_id()));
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
        let kind = self.kind;
        let mut v: Vec<Entry> = self.text_filtered().filter(|e| kind_matches(kind, e)).cloned().collect();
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
        std::thread::spawn(move || walk(root, &w, &c, &s, &cx));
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
        if let Ok(g) = s.shared.lock() {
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
                ui.set_width(420.0);
                ui.horizontal(|ui| {
                    crate::icons::show(ui, "trash", 18.0, crate::kit::RED);
                    let title = match paths.as_slice() {
                        [one] => crate::i18n::tf(format!("Chuyển “{}” vào Thùng rác?", name_of(one))),
                        many => crate::i18n::tf(format!("Chuyển {} mục vào Thùng rác?", many.len())),
                    };
                    ui.add(egui::Label::new(RichText::new(title).family(crate::theme::semibold()).size(15.0)).wrap());
                });
                if paths.len() > 1 {
                    ui.add_space(6.0);
                    for q in paths.iter().take(6) {
                        ui.label(RichText::new(format!("•  {}", name_of(q))).color(p.fg2));
                    }
                    if paths.len() > 6 {
                        ui.label(RichText::new(crate::i18n::tf(format!("… và {} mục khác", paths.len() - 6))).color(p.fg3));
                    }
                }
                ui.add_space(8.0);
                ui.add(egui::Label::new(RichText::new(crate::i18n::t("Khôi phục được từ Thùng rác của Windows. OneDrive cũng xoá bản trên mạng và trên các máy khác; bản đó vẫn khôi phục được từ Thùng rác của OneDrive trên web.")).size(12.5).color(p.fg2)).wrap());
                ui.add_space(12.0);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let b = egui::Button::new(RichText::new(crate::i18n::t("Chuyển vào Thùng rác")).color(Color32::WHITE)).fill(crate::kit::RED).stroke(egui::Stroke::new(1.0, crate::kit::RED)).corner_radius(5).min_size(egui::vec2(0.0, 30.0));
                    if ui.add(b).clicked() {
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
                let r = recycle(&paths);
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

/// A Files On-Demand state pill: a 20 px tinted capsule with coloured text, centred in its row.
fn pill(ui: &mut egui::Ui, text: &str, fg: Color32, bg: Color32) -> egui::Response {
    let g = ui.painter().layout_no_wrap(text.to_string(), egui::FontId::proportional(12.0), fg);
    let (r, resp) = ui.allocate_exact_size(egui::vec2((g.size().x + 16.0).max(20.0), 20.0), Sense::hover());
    ui.painter().rect_filled(r, 10.0, bg);
    ui.painter().galley(r.center() - g.size() / 2.0, g, fg);
    resp
}

/// The sync state as one glyph (narrow list, grid tiles).
fn state_glyph(state: &str) -> &'static str {
    match state {
        "cloud" => "☁",
        "pinned" => "●",
        _ => "✓",
    }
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
        (false, true)
    }
}

/// The list's optional columns for a table `w` wide: (the state as a pill rather than a glyph,
/// the Modified column).
fn table_cols(w: f32) -> (bool, bool) {
    // Icon, size and the narrowest name.
    let fixed = 30.0 + 100.0 + 160.0;
    (w >= fixed + 190.0, w >= fixed + 190.0 + 140.0)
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
    Ok(od::list_dir(dir)?
        .into_iter()
        .map(|e| Node { unpopulated: e.dir && unpopulated(&e.path), cloud: e.state == "cloud", dir: e.dir, size: e.size, path: e.path })
        .collect())
}

fn fmt_date(secs: u64) -> String {
    use chrono::{Local, TimeZone};
    Local.timestamp_opt(secs as i64, 0).single().map(|t| t.format("%d/%m/%Y %H:%M").to_string()).unwrap_or_default()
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

fn icon(e: &Entry) -> (&'static str, Color32) {
    if e.dir {
        return ("📁", Color32::from_rgb(0xe8, 0xa9, 0x3a));
    }
    let g = match e.path.extension().and_then(|x| x.to_str()).map(str::to_ascii_lowercase).as_deref() {
        Some("pdf") => "📕",
        Some("doc" | "docx") => "📘",
        Some("xls" | "xlsx" | "csv") => "📗",
        Some("ppt" | "pptx") => "📙",
        Some("zip" | "rar" | "7z") => "🗜",
        Some("png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp") => "🖼",
        Some("mp4" | "mov" | "mkv" | "avi") => "🎞",
        Some("mp3" | "wav" | "flac") => "🎵",
        _ => "📄",
    };
    (g, Color32::from_rgb(0x6b, 0x8a, 0xb8))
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
    use chrono::{Local, TimeZone};
    let Some(t) = Local.timestamp_opt(secs as i64, 0).single() else { return String::new() };
    let days = (Local::now() - t).num_days();
    if days == 0 {
        t.format(crate::i18n::t("Hôm nay %H:%M")).to_string()
    } else if (1..7).contains(&days) {
        crate::i18n::tf(format!("{days} ngày trước"))
    } else {
        t.format("%d/%m/%Y %H:%M").to_string()
    }
}

fn eq_ci(a: &Path, b: &Path) -> bool {
    a.as_os_str().eq_ignore_ascii_case(b.as_os_str())
}
fn starts_with_ci(p: &Path, root: &Path) -> bool {
    p.to_string_lossy().to_lowercase().starts_with(&root.to_string_lossy().to_lowercase())
}

/// `p` is strictly under `root` (never `root` itself), compared without case as Windows does.
fn inside(p: &Path, root: &Path) -> bool {
    let p = p.to_string_lossy().to_lowercase().replace('/', "\\");
    let r = root.to_string_lossy().to_lowercase().replace('/', "\\");
    let r = r.trim_end_matches('\\');
    !r.is_empty() && p.len() > r.len() + 1 && p.starts_with(r) && p[r.len()..].starts_with('\\')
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
        let Ok(list) = od::list_dir(&dir) else { continue };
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
/// or grid, and the details panel.
#[derive(Serialize, Deserialize)]
struct Saved {
    sort: SortKey,
    asc: bool,
    #[serde(default)]
    view: View,
    #[serde(default)]
    details: bool,
}

impl Default for Saved {
    fn default() -> Self {
        Self { sort: SortKey::Name, asc: true, view: View::List, details: false }
    }
}

fn saved_path() -> PathBuf {
    devsuite_server::default_data_dir().join("native-onedrive.json")
}

fn load_saved() -> Saved {
    std::fs::read_to_string(saved_path()).ok().and_then(|t| serde_json::from_str::<Saved>(t.trim_start_matches('\u{feff}')).ok()).unwrap_or_default()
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
        save_saved(&Saved { sort: self.sort.0, asc: self.sort.1, view: self.view, details: self.details });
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
            let c = path.symlink_metadata().and_then(|m| m.created()).ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_secs());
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
                ui.set_width(380.0);
                ui.label(RichText::new(if target.is_some() { crate::i18n::t("Đổi tên") } else { crate::i18n::t("Thư mục mới") }).family(crate::theme::semibold()).size(15.0));
                ui.add_space(6.0);
                let r = ui.add(egui::TextEdit::singleline(name).id(edit_id).desired_width(f32::INFINITY).min_size(egui::vec2(0.0, 30.0)).align(egui::Align2::LEFT_CENTER));
                if !r.has_focus() && !r.lost_focus() {
                    r.request_focus();
                }
                if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    done = true;
                }
                // What is wrong with the name, as it is typed; the extension warning once asked.
                let trimmed = name.trim();
                if let Some(problem) = name_problem(trimmed) {
                    ui.add_space(4.0);
                    ui.add(egui::Label::new(RichText::new(problem).size(12.0).color(crate::kit::RED)).wrap());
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
            if ext_changed(&old_name, &name, old.is_dir()) && self.rename_ext_ok.as_deref() != Some(name.as_str()) {
                self.rename_ext_ok = Some(name.clone());
                self.naming = Some((target, name));
                return;
            }
        }
        self.rename_ext_ok = None;
        let Some(cwd) = self.cwd.clone() else { return };
        let result = match &target {
            Some(old) => {
                let new = old.with_file_name(&name);
                if new.exists() && !new.to_string_lossy().eq_ignore_ascii_case(&old.to_string_lossy()) {
                    Err(crate::i18n::tf(format!("{name} đã tồn tại")))
                } else {
                    std::fs::rename(old, &new).map_err(|e| e.to_string())
                }
            }
            None => std::fs::create_dir(cwd.join(&name)).map_err(|e| e.to_string()),
        };
        match result {
            Ok(()) => {
                crate::kit::toast(ctx, crate::kit::Kind::Ok, if target.is_some() { crate::i18n::tf(format!("Đã đổi tên thành {name}")) } else { crate::i18n::tf(format!("Đã tạo {name}")) });
                let new_path = target.as_ref().map_or_else(|| cwd.join(&name), |old| old.with_file_name(&name));
                if let (Some(old), Some(s)) = (target.as_ref(), self.search.as_mut()) {
                    // Renamed from the search results: they stay, with the new name.
                    for e in s.found.iter_mut().filter(|e| &e.path == old) {
                        e.path = new_path.clone();
                        e.name = name.clone();
                    }
                    self.reload();
                } else {
                    self.go(cwd.clone());
                }
                self.select_one(new_path);
            }
            Err(e) => crate::kit::toast(ctx, crate::kit::Kind::Error, e),
        }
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
    let name = || a.name.to_lowercase().cmp(&b.name.to_lowercase());
    let o = match k {
        SortKey::Name => name(),
        SortKey::State => a.state.cmp(b.state),
        SortKey::Modified => a.mtime.cmp(&b.mtime),
        SortKey::Size => entry_bytes(a, sizes).cmp(&entry_bytes(b, sizes)),
        SortKey::Type => {
            let ty = |e: &Entry| if e.dir { String::new() } else { ext_of(&e.path) };
            ty(a).cmp(&ty(b)).then_with(name)
        }
    };
    b.dir.cmp(&a.dir).then(if asc { o } else { o.reverse() })
}

/// The folders among `items` as (name, path), sorted by name as the list does.
fn subfolders(items: &[Entry]) -> Vec<(String, PathBuf)> {
    let mut v: Vec<(String, PathBuf)> = items.iter().filter(|e| e.dir).map(|e| (e.name.clone(), e.path.clone())).collect();
    v.sort_by_key(|(n, _)| n.to_lowercase());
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
    if !ext.is_empty() || size > 2 * 1024 * 1024 {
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
    fn rel_parent_of_results() {
        let base = Path::new(r"C:\od");
        assert_eq!(rel_parent(&base.join("x.txt"), base), "");
        assert_eq!(rel_parent(&base.join("Docs").join("x.txt"), base), "Docs");
        assert_eq!(rel_parent(Path::new(r"D:\elsewhere\x.txt"), base), "");
    }

    #[test]
    fn saved_settings_round_trip() {
        let t = serde_json::to_string(&Saved { sort: SortKey::Modified, asc: false, view: View::Grid, details: true }).unwrap();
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
        assert_eq!(table_cols(1000.0), (true, true));
        assert_eq!(table_cols(500.0), (true, false));
        assert_eq!(table_cols(400.0), (false, false));
        assert_eq!(crumb_start(10, 2000.0), 2);
        assert_eq!(crumb_start(3, 2000.0), 0);
        assert_eq!(crumb_start(5, 100.0), 4);
        assert_eq!(crumb_start(0, 100.0), 0);
        assert_eq!(toolbar_mode(1600.0), (false, false));
        assert_eq!(toolbar_mode(1599.0), (true, false));
        assert_eq!(toolbar_mode(1300.0), (true, false));
        assert_eq!(toolbar_mode(1200.0), (false, true));
        assert_eq!(toolbar_mode(800.0).1, true);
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
        let t = serde_json::to_string(&Saved { sort: SortKey::Type, asc: true, view: View::List, details: false }).unwrap();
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

    /// The pure helpers never touch the disk; this one only reads a temp folder's drive.
    #[test]
    fn disk_free_of_the_temp_drive() {
        let dir = std::env::temp_dir();
        if let Some((free, total)) = disk_free(&dir) {
            assert!(total > 0 && free <= total);
        }
    }
}
