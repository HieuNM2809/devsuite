//! OneDrive, native: lists the OneDrive folders with their Files On-Demand state, keeps files on
//! this device or frees up space, opens and reveals files. Uses devsuite_server::onedrive directly.

use crate::theme::Palette;
use crate::Action;
use devsuite_server::onedrive::{self as od, Entry};
use eframe::egui::{self, Color32, RichText, Sense};
use egui_extras::{Column, TableBuilder};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

#[derive(Clone, Copy, PartialEq, Debug, Serialize, Deserialize)]
enum SortKey {
    Name,
    State,
    Modified,
    Size,
}

/// Search results kept at most: the walk stops there.
const MAX_FOUND: usize = 1000;
/// Folders kept in the Back / Forward history.
const HISTORY: usize = 50;
const ROW_H: f32 = 36.0;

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
}

impl OneDrive {
    pub fn new(saved: Option<PathBuf>) -> Self {
        let roots = od::list_roots();
        let cwd = saved
            .filter(|p| p.is_dir() && roots.iter().any(|(_, r)| starts_with_ci(p, r)))
            .or_else(|| roots.first().map(|(_, p)| p.clone()));
        let mut me = Self { roots, cwd: None, items: vec![], filter: String::new(), selected: HashSet::new(), sort: load_sort(), message: None, naming: None, focus: None, anchor: None, reveal: false, page: 10, typed: String::new(), typed_at: 0.0, refine: false, back: vec![], fwd: vec![], confirm_delete: None, deleting: None, search: None };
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

    pub fn ui(&mut self, ui: &mut egui::Ui, p: &Palette, actions: &mut Vec<Action>) {
        let (page_bg, card_bg) = surfaces(p);
        ui.painter().rect_filled(ui.max_rect(), 0.0, page_bg);
        if self.roots.is_empty() {
            ui.centered_and_justified(|ui| {
                ui.label(RichText::new(crate::i18n::t("Không tìm thấy thư mục OneDrive trên máy này. Hãy cài và đăng nhập ứng dụng OneDrive của Windows, hoặc dùng OneDrive trên web.")).color(p.fg2));
            });
            return;
        }
        let ctx = ui.ctx().clone();
        // Keys pressed while a dialog was open belong to the dialog, even in the frame it closes.
        let modal_before = self.naming.is_some() || self.confirm_delete.is_some();
        let cwd_before = self.cwd.clone();
        self.poll_delete(&ctx);
        self.poll_search(&ctx);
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
        // Toolbar
        egui::Frame::new().fill(card_bg).inner_margin(egui::Margin::symmetric(14, 10)).show(ui, |ui| {
            ui.horizontal(|ui| {
                // One height (30 px) for the root picker, the buttons and the filter box.
                ui.spacing_mut().interact_size.y = 30.0;
                ui.label(RichText::new("☁").size(18.0).color(Color32::from_rgb(0x0f, 0x6c, 0xbd)));
                ui.label(RichText::new("OneDrive").family(crate::theme::semibold()).size(15.0));
                let cur_root = self.cwd.as_deref().and_then(|c| self.root_of(c)).map(|(n, _)| n.clone()).unwrap_or_default();
                let mut pick: Option<PathBuf> = None;
                egui::ComboBox::from_id_salt("od-root").selected_text(cur_root).width(190.0).show_ui(ui, |ui| {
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
                let fr = ui
                    .add(egui::TextEdit::singleline(&mut self.filter).id(filter_id()).hint_text(crate::i18n::t("Lọc trong thư mục…")).desired_width(220.0).min_size(egui::vec2(0.0, 30.0)).align(egui::Align2::LEFT_CENTER))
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
                if crate::kit::btn(ui, p, "new-folder", "").on_hover_text(crate::i18n::t("Thư mục mới…")).clicked() {
                    self.naming = Some((None, crate::i18n::t("Thư mục mới").into()));
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.add(crate::kit::primary(crate::i18n::t("OneDrive trên web"), p)).clicked() {
                        let _ = std::process::Command::new("explorer.exe").arg("https://onedrive.live.com/").spawn();
                    }
                    if let Some(c) = self.cwd.clone() {
                        if c.join(".git").exists() && crate::kit::flat_btn(ui, p, "git", "Git").on_hover_text("Open this repository in Git").clicked() {
                            actions.push(Action::OpenInGit(c.clone()));
                        }
                        if crate::kit::flat_btn(ui, p, "code", "Code").on_hover_text(crate::i18n::t("Mở thư mục này trong Code")).clicked() {
                            actions.push(Action::OpenInCode(c.clone()));
                        }
                        if crate::kit::flat_btn(ui, p, "terminal", "Terminal").on_hover_text(crate::i18n::t("Mở Terminal tại đây")).clicked() {
                            actions.push(Action::OpenTerminal(c.clone()));
                        }
                        if crate::kit::flat_btn(ui, p, "arke", "Arke").on_hover_text(crate::i18n::t("Mở thư mục này trong Arke")).clicked() {
                            actions.push(Action::OpenInArke(c.clone()));
                        }
                        if crate::kit::flat_btn(ui, p, "folder", "Explorer").on_hover_text(crate::i18n::t("Mở thư mục này trong File Explorer")).clicked() {
                            let _ = od::open_in_shell(&c, false);
                        }
                    }
                });
            });
        });
        ui.painter().hline(ui.max_rect().x_range(), ui.cursor().top(), egui::Stroke::new(1.0, p.border));
        if search_req {
            if self.filter.trim().is_empty() {
                ctx.memory_mut(|m| m.request_focus(filter_id()));
            } else {
                self.start_search(&ctx);
            }
        }

        // Breadcrumb + summary
        let shown: Vec<Entry> = self.sorted_filtered();
        if to_list {
            if let Some(first) = shown.first() {
                self.select_one(first.path.clone());
            }
        }
        let mut stop = false;
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            ui.add_space(12.0);
            if let Some(c) = self.cwd.clone() {
                if let Some((name, root)) = self.root_of(&c).cloned() {
                    let mut target: Option<PathBuf> = None;
                    if ui.link(RichText::new(&name).color(p.fg2)).clicked() {
                        target = Some(root.clone());
                    }
                    let rel = c.strip_prefix(&root).map(Path::to_path_buf).unwrap_or_default();
                    let mut acc = root.clone();
                    for seg in rel.components() {
                        acc.push(seg);
                        ui.label(RichText::new("›").color(p.fg3));
                        if ui.link(RichText::new(seg.as_os_str().to_string_lossy()).color(p.fg)).clicked() {
                            target = Some(acc.clone());
                        }
                    }
                    if let Some(t) = target {
                        self.go(t);
                    }
                }
            }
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
                    ui.label(RichText::new(crate::i18n::tf(format!("{} mục · {} · {} chỉ trên mạng", shown.len(), fmt_size(total), cloud))).size(12.0).color(p.fg3));
                }
                let picked: Vec<&Entry> = shown.iter().filter(|e| self.selected.contains(&e.path)).collect();
                if !picked.is_empty() {
                    let bytes: u64 = picked.iter().filter(|e| !e.dir).map(|e| e.size).sum();
                    ui.label(small(crate::i18n::tf(format!("Đã chọn {} ({}) ·", picked.len(), fmt_size(bytes))), p.fg2));
                }
                if self.deleting.is_some() {
                    ui.label(small(crate::i18n::t("Đang chuyển vào Thùng rác…").into(), p.fg2));
                    ui.add(egui::Spinner::new().size(12.0).color(p.accent));
                }
            });
        });
        if stop {
            if let Some(s) = &self.search {
                s.cancel.store(true, Ordering::Relaxed);
            }
        }
        if let Some((m, is_err)) = &self.message {
            ui.horizontal(|ui| {
                ui.add_space(12.0);
                ui.label(RichText::new(m).color(if *is_err { Color32::from_rgb(0xcf, 0x22, 0x2e) } else { Color32::from_rgb(0x1f, 0x7a, 0x45) }));
            });
        }
        ui.add_space(4.0);

        // Card with the table
        let mut open: Option<Entry> = None;
        let mut pin_req: Option<(Vec<PathBuf>, bool)> = None;
        let mut del_req: Option<Vec<PathBuf>> = None;
        let mut locate: Option<PathBuf> = None;
        let mut new_folder = false;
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
                self.page = ((avail.max(120.0) - 32.0) / ROW_H).floor().max(1.0) as usize;
                let searching = self.search.is_some();
                let base = self.cwd.clone().unwrap_or_default();
                let focus_idx = self.focus.as_ref().and_then(|f| shown.iter().position(|e| &e.path == f));
                let header = |ui: &mut egui::Ui, me: &mut Self, label: &str, key: SortKey| {
                    let arrow = if me.sort.0 == key { if me.sort.1 { " ▲" } else { " ▼" } } else { "" };
                    if ui.add(egui::Label::new(RichText::new(format!("{label}{arrow}")).family(crate::theme::semibold()).color(p.fg2)).sense(Sense::click())).clicked() {
                        me.sort = (key, if me.sort.0 == key { !me.sort.1 } else { true });
                        save_sort(me.sort);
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
                table
                    .column(Column::exact(30.0))
                    .column(Column::remainder().at_least(200.0).clip(true))
                    .column(Column::exact(190.0))
                    .column(Column::exact(140.0))
                    .column(Column::exact(100.0))
                    .header(32.0, |mut h| {
                        h.col(|_| {});
                        h.col(|ui| header(ui, self, crate::i18n::t("Tên"), SortKey::Name));
                        h.col(|ui| header(ui, self, crate::i18n::t("Trạng thái"), SortKey::State));
                        h.col(|ui| header(ui, self, crate::i18n::t("Sửa đổi"), SortKey::Modified));
                        h.col(|ui| header(ui, self, crate::i18n::t("Kích thước"), SortKey::Size));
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
                                pill(ui, txt, fg, bg);
                            });
                            row.col(|ui| {
                                ui.label(RichText::new(fmt_time(e.mtime)).color(p.fg2));
                            });
                            row.col(|ui| {
                                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                    ui.label(RichText::new(if e.dir { String::new() } else { fmt_size(e.size) }).color(p.fg2));
                                });
                            });
                            let resp = row.response();
                            if resp.clicked() {
                                let m = resp.ctx.input(|i| i.modifiers);
                                self.click(&shown, i, m);
                            }
                            if resp.double_clicked() {
                                open = Some(e.clone());
                            }
                            resp.context_menu(|ui| {
                                if !self.selected.contains(&e.path) {
                                    self.selected = HashSet::from([e.path.clone()]);
                                    self.anchor = Some(e.path.clone());
                                    self.focus = Some(e.path.clone());
                                }
                                // What is selected and visible, in list order.
                                let sel: Vec<PathBuf> = shown.iter().filter(|x| self.selected.contains(&x.path)).map(|x| x.path.clone()).collect();
                                let n = if sel.len() > 1 { format!(" ({})", sel.len()) } else { String::new() };
                                if ui.button(if e.dir { crate::i18n::t("Mở thư mục") } else { crate::i18n::t("Mở") }).clicked() {
                                    open = Some(e.clone());
                                    ui.close();
                                }
                                if searching && ui.button(crate::i18n::t("Mở thư mục chứa")).clicked() {
                                    locate = Some(e.path.clone());
                                    ui.close();
                                }
                                if ui.button(if e.dir { crate::i18n::t("Mở trong Arke") } else { crate::i18n::t("Mở thư mục chứa trong Arke") }).clicked() {
                                    actions.push(Action::OpenInArke(e.path.clone()));
                                    ui.close();
                                }
                                if e.dir && e.path.join(".git").exists() && ui.button("Open in Git").clicked() {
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
                                ui.separator();
                                if ui.button(crate::i18n::tf(format!("Luôn giữ trên máy này{n}"))).clicked() {
                                    pin_req = Some((sel.clone(), true));
                                    ui.close();
                                }
                                if ui.button(crate::i18n::tf(format!("Giải phóng dung lượng{n}"))).clicked() {
                                    pin_req = Some((sel.clone(), false));
                                    ui.close();
                                }
                                ui.separator();
                                if ui.button(crate::i18n::t("Copy đường dẫn")).clicked() {
                                    ui.ctx().copy_text(sel.iter().map(|x| x.display().to_string()).collect::<Vec<_>>().join("\r\n"));
                                    ui.close();
                                }
                                if ui.button(crate::i18n::t("Đổi tên…    F2")).clicked() {
                                    self.naming = Some((Some(e.path.clone()), e.name.clone()));
                                    ui.close();
                                }
                                if !e.dir && e.path.extension().and_then(|x| x.to_str()).is_some_and(|x| matches!(x.to_lowercase().as_str(), "md" | "markdown" | "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "ico" | "svg" | "mmd")) && ui.button(crate::i18n::t("Xem trước trong Code")).clicked() {
                                    actions.push(Action::OpenInCode(e.path.clone()));
                                    ui.close();
                                }
                                if ui.button(crate::i18n::t("Thư mục mới…")).clicked() {
                                    self.naming = Some((None, crate::i18n::t("Thư mục mới").into()));
                                    ui.close();
                                }
                                ui.separator();
                                if ui.button(RichText::new(crate::i18n::tf(format!("Chuyển vào Thùng rác{n}…    Del"))).color(crate::kit::RED)).clicked() {
                                    del_req = Some(sel.clone());
                                    ui.close();
                                }
                            });
                        });
                    });
                if shown.is_empty() {
                    let title = |s: String| RichText::new(s).family(crate::theme::semibold()).size(15.0);
                    if let Some(s) = &self.search {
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
                            if ui.add(crate::kit::primary(crate::i18n::t("Tìm trong thư mục con"), p)).clicked() {
                                search_req = true;
                            }
                        });
                    } else {
                        crate::kit::empty_state(ui, p, "folder", title(crate::i18n::t("Thư mục trống.").into()), crate::i18n::t("Chưa có file hay thư mục nào ở đây."), |ui| {
                            if ui.add(crate::kit::primary(crate::i18n::t("Thư mục mới…"), p)).clicked() {
                                new_folder = true;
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
            ui.label(RichText::new(crate::i18n::t("Chuột phải: giữ trên máy / giải phóng dung lượng, mở bằng Code, Arke…")).size(12.0).color(p.fg2))
                .on_hover_text(crate::i18n::t("Bàn phím: ↑ ↓ chọn (Shift: nhiều mục) · Enter mở · Backspace lên thư mục cha · Alt+← / Alt+→ quay lại / tiến tới · Del: Thùng rác · F2 đổi tên · Ctrl+A chọn hết · Ctrl+Shift+C copy đường dẫn · Ctrl+F lọc · gõ tên để nhảy tới"));
        });

        if let Some(e) = open {
            self.open(&e, actions);
        }
        if let Some(item) = locate {
            if let Some(dir) = item.parent() {
                self.go(dir.to_path_buf());
                self.select_child(&item);
            }
        }
        // F2 renames the selected item.
        if self.naming.is_none() && self.confirm_delete.is_none() && self.selected.len() == 1 && !ui.ctx().egui_wants_keyboard_input() && ui.input(|i| i.key_pressed(egui::Key::F2)) {
            let path = self.selected.iter().next().cloned().unwrap();
            let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            self.naming = Some((Some(path), name));
        }
        if new_folder {
            self.naming = Some((None, crate::i18n::t("Thư mục mới").into()));
        }
        self.naming_ui(ui.ctx(), p);
        self.delete_ui(ui.ctx(), p);
        if let Some((paths, keep)) = pin_req {
            self.pin(paths, keep);
        }
        if let Some(paths) = del_req {
            self.ask_delete(paths);
        }
        if search_req && self.search.is_none() && !self.filter.trim().is_empty() {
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
        let moves = [(Key::ArrowUp, Move::Up), (Key::ArrowDown, Move::Down), (Key::PageUp, Move::PageUp), (Key::PageDown, Move::PageDown), (Key::Home, Move::Home), (Key::End, Move::End)];
        if let Some(mv) = moves.iter().find(|(k, _)| key(*k)).map(|(_, mv)| *mv) {
            let Some(i) = step(cur, shown.len(), mv, self.page) else { return };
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

    fn sorted_filtered(&self) -> Vec<Entry> {
        // Search results are already matched; the folder is filtered by every word, marks ignored.
        let (src, w) = match &self.search {
            Some(s) => (&s.found, vec![]),
            None => (&self.items, words(&self.filter)),
        };
        let mut v: Vec<Entry> = src.iter().filter(|e| w.is_empty() || matches_words(&fold(&e.name), &w)).cloned().collect();
        let (k, asc) = self.sort;
        v.sort_by(|a, b| {
            let o = match k {
                SortKey::Name => a.name.to_lowercase().cmp(&b.name.to_lowercase()),
                SortKey::State => a.state.cmp(b.state),
                SortKey::Modified => a.mtime.cmp(&b.mtime),
                SortKey::Size => a.size.cmp(&b.size),
            };
            b.dir.cmp(&a.dir).then(if asc { o } else { o.reverse() })
        });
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
                    let b = egui::Button::new(RichText::new(crate::i18n::t("Chuyển vào Thùng rác")).color(Color32::WHITE)).fill(crate::kit::RED).stroke(egui::Stroke::new(1.0, crate::kit::RED)).corner_radius(5);
                    if ui.add(b).clicked() {
                        ok = true;
                    }
                    if ui.button(crate::i18n::t("Huỷ")).clicked() {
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
fn pill(ui: &mut egui::Ui, text: &str, fg: Color32, bg: Color32) {
    let g = ui.painter().layout_no_wrap(text.to_string(), egui::FontId::proportional(12.0), fg);
    let (r, _) = ui.allocate_exact_size(egui::vec2(g.size().x + 16.0, 20.0), Sense::hover());
    ui.painter().rect_filled(r, 10.0, bg);
    ui.painter().galley(r.center() - g.size() / 2.0, g, fg);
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
    egui::Id::new("od-filter")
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

/// What the tab keeps between runs (native-onedrive.json): the sort column and direction.
#[derive(Serialize, Deserialize)]
struct Saved {
    sort: SortKey,
    asc: bool,
}

fn saved_path() -> PathBuf {
    devsuite_server::default_data_dir().join("native-onedrive.json")
}

fn load_sort() -> (SortKey, bool) {
    std::fs::read_to_string(saved_path()).ok().and_then(|t| serde_json::from_str::<Saved>(t.trim_start_matches('\u{feff}')).ok()).map_or((SortKey::Name, true), |s| (s.sort, s.asc))
}

fn save_sort(sort: (SortKey, bool)) {
    // A screenshot run never writes the user's settings.
    if std::env::var_os("DEVSUITE_NATIVE_SHOT").is_some() {
        return;
    }
    if let Ok(t) = serde_json::to_string(&Saved { sort: sort.0, asc: sort.1 }) {
        let _ = std::fs::write(saved_path(), t);
    }
}

impl OneDrive {
    /// The rename / new-folder dialog.
    fn naming_ui(&mut self, ctx: &egui::Context, p: &Palette) {
        let Some((target, name)) = self.naming.as_mut() else { return };
        let mut done = false;
        let mut cancel = false;
        egui::Modal::new(egui::Id::NULL.with("od-naming"))
            .frame(egui::Frame::new().fill(p.bg2).stroke(egui::Stroke::new(1.0, p.border)).corner_radius(10).inner_margin(18))
            .show(ctx, |ui| {
                ui.set_width(380.0);
                ui.label(RichText::new(if target.is_some() { crate::i18n::t("Đổi tên") } else { crate::i18n::t("Thư mục mới") }).family(crate::theme::semibold()).size(15.0));
                ui.add_space(6.0);
                let r = ui.add(egui::TextEdit::singleline(name).desired_width(f32::INFINITY));
                if !r.has_focus() && !r.lost_focus() {
                    r.request_focus();
                }
                if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    done = true;
                }
                ui.add_space(10.0);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.add(crate::kit::primary(if target.is_some() { crate::i18n::t("Đổi tên") } else { crate::i18n::t("Tạo") }, p)).clicked() {
                        done = true;
                    }
                    if ui.button(crate::i18n::t("Huỷ")).clicked() || ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                        cancel = true;
                    }
                });
            });
        if cancel {
            self.naming = None;
            return;
        }
        if !done {
            return;
        }
        let (target, name) = self.naming.take().unwrap();
        let name = name.trim().to_string();
        let bad = name.is_empty() || name.contains(['\\', '/', ':', '*', '?', '"', '<', '>', '|']);
        if bad {
            crate::kit::toast(ctx, crate::kit::Kind::Error, crate::i18n::t("Tên không hợp lệ: trống hoặc có một trong các ký tự \\ / : * ? \" < > |"));
            self.naming = Some((target, name));
            return;
        }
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

/// Files the Code tab edits: known text / code / image-preview extensions, or a small file with
/// no NUL byte in its first 8 KB.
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
    fn saved_sort_round_trips() {
        let t = serde_json::to_string(&Saved { sort: SortKey::Modified, asc: false }).unwrap();
        let s: Saved = serde_json::from_str(&t).unwrap();
        assert_eq!((s.sort, s.asc), (SortKey::Modified, false));
        assert!(serde_json::from_str::<Saved>(r#"{"sort":"Nope","asc":true}"#).is_err());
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
}
