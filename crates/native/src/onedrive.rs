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
}

impl OneDrive {
    pub fn new(saved: Option<PathBuf>) -> Self {
        let roots = od::list_roots();
        let cwd = saved
            .filter(|p| p.is_dir() && roots.iter().any(|(_, r)| starts_with_ci(p, r)))
            .or_else(|| roots.first().map(|(_, p)| p.clone()));
        let mut me = Self { roots, cwd: None, items: vec![], filter: String::new(), selected: HashSet::new(), sort: (SortKey::Name, true), message: None };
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

    fn open(&mut self, e: &Entry, actions: &mut Vec<Action>) {
        if e.dir {
            self.go(e.path.clone());
        } else if let Err(err) = od::open_in_shell(&e.path, false) {
            self.message = Some((err.to_string(), true));
        }
        let _ = actions;
    }

    fn pin(&mut self, paths: Vec<PathBuf>, keep: bool) {
        let errors = od::set_pinned(&paths, keep);
        self.message = Some(if errors.is_empty() {
            (if keep { "Always kept on this device: OneDrive downloads it now".into() } else { "Space freed: online-only now".into() }, false)
        } else {
            (errors.join("\n"), true)
        });
        self.reload();
    }

    pub fn ui(&mut self, ui: &mut egui::Ui, p: &Palette, actions: &mut Vec<Action>) {
        if self.roots.is_empty() {
            ui.centered_and_justified(|ui| {
                ui.label(RichText::new("No OneDrive folder on this PC. Install and sign in to the OneDrive app, or use OneDrive on the web.").color(p.fg2));
            });
            return;
        }
        // Toolbar
        egui::Frame::new().fill(p.bg).inner_margin(egui::Margin::symmetric(14, 10)).show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new("☁").size(18.0).color(Color32::from_rgb(0x0f, 0x6c, 0xbd)));
                ui.label(RichText::new("OneDrive").strong().size(15.0));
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
                if ui.button("↑").on_hover_text("Parent folder (Backspace)").clicked() {
                    self.up();
                }
                if ui.button("↻").on_hover_text("Refresh (F5)").clicked() {
                    self.reload();
                }
                ui.add(egui::TextEdit::singleline(&mut self.filter).hint_text("🔍  Filter this folder…").desired_width(220.0));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.add(egui::Button::new(RichText::new("OneDrive on the web").color(Color32::WHITE)).fill(p.accent)).clicked() {
                        let _ = std::process::Command::new("explorer.exe").arg("https://onedrive.live.com/").spawn();
                    }
                    if let Some(c) = self.cwd.clone() {
                        if ui.button("Code").on_hover_text("Open this folder in Code").clicked() {
                            actions.push(Action::OpenInCode(c.clone()));
                        }
                        if ui.button("Terminal").on_hover_text("Open a terminal in this folder").clicked() {
                            actions.push(Action::OpenTerminal(c.clone()));
                        }
                        if ui.button("Arke").on_hover_text("Open this folder in Arke").clicked() {
                            actions.push(Action::OpenInArke(c.clone()));
                        }
                        if ui.button("Explorer").on_hover_text("Open this folder in File Explorer").clicked() {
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
                ui.label(RichText::new(format!("{} items · {} · {} online-only", shown.len(), fmt_size(total), cloud)).size(12.0).color(p.fg3));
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
                    if ui.add(egui::Label::new(RichText::new(format!("{label}{arrow}")).strong().color(p.fg2)).sense(Sense::click())).clicked() {
                        me.sort = (key, if me.sort.0 == key { !me.sort.1 } else { true });
                    }
                };
                TableBuilder::new(ui)
                    .striped(false)
                    .resizable(false)
                    .sense(Sense::click())
                    .max_scroll_height(avail.max(120.0))
                    .column(Column::exact(30.0))
                    .column(Column::remainder().at_least(200.0).clip(true))
                    .column(Column::exact(190.0))
                    .column(Column::exact(140.0))
                    .column(Column::exact(100.0))
                    .header(32.0, |mut h| {
                        h.col(|_| {});
                        h.col(|ui| header(ui, self, "Name", SortKey::Name));
                        h.col(|ui| header(ui, self, "Status", SortKey::State));
                        h.col(|ui| header(ui, self, "Modified", SortKey::Modified));
                        h.col(|ui| header(ui, self, "Size", SortKey::Size));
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
                                ui.label(RichText::new(&e.name).strong());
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
                                if ui.button(if e.dir { "Open folder" } else { "Open" }).clicked() {
                                    open = Some(e.clone());
                                    ui.close();
                                }
                                if ui.button(if e.dir { "Open in Arke" } else { "Open containing folder in Arke" }).clicked() {
                                    actions.push(Action::OpenInArke(e.path.clone()));
                                    ui.close();
                                }
                                if ui.button("Open in Code").clicked() {
                                    actions.push(Action::OpenInCode(e.path.clone()));
                                    ui.close();
                                }
                                if ui.button("Open terminal here").clicked() {
                                    let dir = if e.dir { e.path.clone() } else { e.path.parent().map(|d| d.to_path_buf()).unwrap_or_else(|| e.path.clone()) };
                                    actions.push(Action::OpenTerminal(dir));
                                    ui.close();
                                }
                                if ui.button("Show in Explorer").clicked() {
                                    let _ = od::open_in_shell(&e.path, true);
                                    ui.close();
                                }
                                ui.separator();
                                if ui.button(format!("Always keep on this device{n}")).clicked() {
                                    pin_req = Some((sel.clone(), true));
                                    ui.close();
                                }
                                if ui.button(format!("Free up space{n}")).clicked() {
                                    pin_req = Some((sel.clone(), false));
                                    ui.close();
                                }
                                ui.separator();
                                if ui.button("Copy path").clicked() {
                                    ui.ctx().copy_text(e.path.display().to_string());
                                    ui.close();
                                }
                            });
                        });
                    });
                if shown.is_empty() {
                    ui.add_space(30.0);
                    ui.vertical_centered(|ui| ui.label(RichText::new(if self.filter.is_empty() { "This folder is empty." } else { "Nothing matches." }).color(p.fg3)));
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
            ui.label(RichText::new("Right-click: keep on device / free up space, open in Arke…").size(12.0).color(p.fg3));
        });

        if let Some(e) = open {
            self.open(&e, actions);
        }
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
        ("cloud", false) => ("☁ Online-only", Color32::from_rgb(0x2b, 0x6c, 0xb0), Color32::from_rgba_unmultiplied(49, 130, 206, 30)),
        ("cloud", true) => ("☁ Online-only", Color32::from_rgb(0x8c, 0xc4, 0xff), Color32::from_rgba_unmultiplied(88, 166, 255, 40)),
        ("pinned", _) => ("● Always on this device", Color32::WHITE, Color32::from_rgb(0x2e, 0xa0, 0x43)),
        (_, false) => ("✓ On this device", Color32::from_rgb(0x1f, 0x7a, 0x45), Color32::from_rgba_unmultiplied(46, 160, 67, 30)),
        (_, true) => ("✓ On this device", Color32::from_rgb(0x7e, 0xe2, 0xa0), Color32::from_rgba_unmultiplied(63, 185, 80, 40)),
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
        t.format("Today %H:%M").to_string()
    } else if (1..7).contains(&days) {
        format!("{days} days ago")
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
