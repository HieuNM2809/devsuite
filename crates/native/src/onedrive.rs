//! OneDrive, native: lists the OneDrive folders with their Files On-Demand state, keeps files on
//! this device or frees up space, opens and reveals files. Uses devsuite_server::onedrive directly.

use crate::theme::Palette;
use crate::Action;
use devsuite_server::onedrive::{self as od, Entry};
use eframe::egui::{self, Color32, RichText, Sense};
use egui_extras::{Column, TableBuilder};
use std::collections::HashSet;
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, PartialEq)]
enum SortKey {
    Name,
    State,
    Modified,
    Size,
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
}

impl OneDrive {
    pub fn new(saved: Option<PathBuf>) -> Self {
        let roots = od::list_roots();
        let cwd = saved
            .filter(|p| p.is_dir() && roots.iter().any(|(_, r)| starts_with_ci(p, r)))
            .or_else(|| roots.first().map(|(_, p)| p.clone()));
        let mut me = Self { roots, cwd: None, items: vec![], filter: String::new(), selected: HashSet::new(), sort: (SortKey::Name, true), message: None, naming: None };
        if let Some(c) = cwd {
            me.go(c);
        }
        me
    }

    pub fn cwd(&self) -> Option<&Path> {
        self.cwd.as_deref()
    }

    pub fn reload(&mut self) {
        if let Some(c) = self.cwd.clone() {
            self.go(c);
        }
    }

    fn go(&mut self, path: PathBuf) {
        match od::list_dir(&path) {
            Ok(items) => {
                self.items = items;
                self.cwd = Some(path);
                self.selected.clear();
                self.filter.clear();
                self.message = None;
            }
            Err(e) => self.message = Some((format!("{}: {e}", path.display()), true)),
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

    pub fn ui(&mut self, ui: &mut egui::Ui, p: &Palette, actions: &mut Vec<Action>) {
        if self.roots.is_empty() {
            ui.centered_and_justified(|ui| {
                ui.label(RichText::new(crate::i18n::t("Không tìm thấy thư mục OneDrive trên máy này. Hãy cài và đăng nhập ứng dụng OneDrive của Windows, hoặc dùng OneDrive trên web.")).color(p.fg2));
            });
            return;
        }
        // Toolbar
        egui::Frame::new().fill(p.bg).inner_margin(egui::Margin::symmetric(14, 10)).show(ui, |ui| {
            ui.horizontal(|ui| {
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
                if crate::kit::btn(ui, p, "chevron-left", "").on_hover_text(crate::i18n::t("Lên thư mục cha (Backspace)")).clicked() {
                    self.up();
                }
                if crate::kit::btn(ui, p, "refresh", "").on_hover_text(crate::i18n::t("Làm mới (F5)")).clicked() {
                    self.reload();
                }
                ui.add(egui::TextEdit::singleline(&mut self.filter).hint_text(crate::i18n::t("Lọc trong thư mục…")).desired_width(220.0));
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

        // Breadcrumb + summary
        let shown: Vec<Entry> = self.sorted_filtered();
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
                let total: u64 = shown.iter().filter(|e| !e.dir).map(|e| e.size).sum();
                let cloud = shown.iter().filter(|e| e.state == "cloud").count();
                ui.label(RichText::new(crate::i18n::tf(format!("{} mục · {} · {} chỉ trên mạng", shown.len(), fmt_size(total), cloud))).size(12.0).color(p.fg3));
            });
        });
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
        egui::Frame::new()
            .fill(p.bg)
            .stroke(egui::Stroke::new(1.0, p.border))
            .corner_radius(10)
            .inner_margin(egui::Margin::symmetric(4, 2))
            .outer_margin(egui::Margin { left: 12, right: 12, top: 0, bottom: 8 })
            .show(ui, |ui| {
                let avail = ui.available_height() - 40.0;
                let header = |ui: &mut egui::Ui, me: &mut Self, label: &str, key: SortKey| {
                    let arrow = if me.sort.0 == key { if me.sort.1 { " ▲" } else { " ▼" } } else { "" };
                    if ui.add(egui::Label::new(RichText::new(format!("{label}{arrow}")).family(crate::theme::semibold()).color(p.fg2)).sense(Sense::click())).clicked() {
                        me.sort = (key, if me.sort.0 == key { !me.sort.1 } else { true });
                    }
                };
                TableBuilder::new(ui)
                    .striped(false)
                    .resizable(false)
                    .sense(Sense::click())
                    .cell_layout(egui::Layout::left_to_right(egui::Align::Center))
                    .max_scroll_height(avail.max(120.0))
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
                        body.rows(36.0, shown.len(), |mut row| {
                            let e = &shown[row.index()];
                            let sel = self.selected.contains(&e.path);
                            row.set_selected(sel);
                            row.col(|ui| {
                                let (g, c) = icon(e);
                                ui.label(RichText::new(g).size(16.0).color(c));
                            });
                            row.col(|ui| {
                                ui.label(RichText::new(&e.name).family(crate::theme::semibold()));
                            });
                            row.col(|ui| {
                                let (txt, fg, bg) = badge(e.state, p.dark);
                                egui::Frame::new().fill(bg).corner_radius(10).inner_margin(egui::Margin::symmetric(8, 2)).show(ui, |ui| {
                                    ui.label(RichText::new(txt).size(12.0).color(fg));
                                });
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
                                let ctrl = resp.ctx.input(|i| i.modifiers.ctrl);
                                if ctrl {
                                    if !self.selected.remove(&e.path) {
                                        self.selected.insert(e.path.clone());
                                    }
                                } else {
                                    self.selected = HashSet::from([e.path.clone()]);
                                }
                            }
                            if resp.double_clicked() {
                                open = Some(e.clone());
                            }
                            resp.context_menu(|ui| {
                                if !self.selected.contains(&e.path) {
                                    self.selected = HashSet::from([e.path.clone()]);
                                }
                                let sel: Vec<PathBuf> = self.selected.iter().cloned().collect();
                                let n = if sel.len() > 1 { format!(" ({})", sel.len()) } else { String::new() };
                                if ui.button(if e.dir { crate::i18n::t("Mở thư mục") } else { crate::i18n::t("Mở") }).clicked() {
                                    open = Some(e.clone());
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
                                    ui.ctx().copy_text(e.path.display().to_string());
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
                            });
                        });
                    });
                if shown.is_empty() {
                    ui.add_space(30.0);
                    ui.vertical_centered(|ui| ui.label(RichText::new(if self.filter.is_empty() { crate::i18n::t("Thư mục trống.") } else { crate::i18n::t("Không có mục khớp.") }).color(p.fg3)));
                }
            });

        // Legend
        ui.horizontal(|ui| {
            ui.add_space(12.0);
            for st in ["cloud", "local", "pinned"] {
                let (txt, fg, bg) = badge(st, p.dark);
                egui::Frame::new().fill(bg).corner_radius(10).inner_margin(egui::Margin::symmetric(8, 2)).show(ui, |ui| {
                    ui.label(RichText::new(txt).size(12.0).color(fg));
                });
            }
            ui.label(RichText::new(crate::i18n::t("Chuột phải: giữ trên máy / giải phóng dung lượng, mở bằng Code, Arke…")).size(12.0).color(p.fg3));
        });

        if let Some(e) = open {
            self.open(&e, actions);
        }
        // F2 renames the selected item.
        if self.naming.is_none() && self.selected.len() == 1 && !ui.ctx().egui_wants_keyboard_input() && ui.input(|i| i.key_pressed(egui::Key::F2)) {
            let path = self.selected.iter().next().cloned().unwrap();
            let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            self.naming = Some((Some(path), name));
        }
        self.naming_ui(ui.ctx(), p);
        if let Some((paths, keep)) = pin_req {
            self.pin(paths, keep);
        }
        // Keyboard
        let (back, f5) = ui.input(|i| (i.key_pressed(egui::Key::Backspace), i.key_pressed(egui::Key::F5)));
        if back && !ui.ctx().egui_wants_keyboard_input() {
            self.up();
        }
        if f5 {
            self.reload();
        }
    }

    fn sorted_filtered(&self) -> Vec<Entry> {
        let f = self.filter.to_lowercase();
        let mut v: Vec<Entry> = self.items.iter().filter(|e| f.is_empty() || e.name.to_lowercase().contains(&f)).cloned().collect();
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
}

fn badge(state: &str, dark: bool) -> (&'static str, Color32, Color32) {
    match (state, dark) {
        ("cloud", false) => (crate::i18n::t("☁ Chỉ trên mạng"), Color32::from_rgb(0x2b, 0x6c, 0xb0), Color32::from_rgba_unmultiplied(49, 130, 206, 30)),
        ("cloud", true) => (crate::i18n::t("☁ Chỉ trên mạng"), Color32::from_rgb(0x8c, 0xc4, 0xff), Color32::from_rgba_unmultiplied(88, 166, 255, 40)),
        ("pinned", _) => (crate::i18n::t("● Luôn giữ trên máy này"), Color32::WHITE, Color32::from_rgb(0x2e, 0xa0, 0x43)),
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
                self.go(cwd.clone());
                self.selected = HashSet::from([cwd.join(&name)]);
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
