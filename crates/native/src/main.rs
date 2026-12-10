//! DevSuite with a native Rust UI: one GPU-drawn egui window, no WebView. Tools call the Rust
//! backend (devsuite_server) directly instead of going through HTTP and JavaScript.
//!
//! Phase 1 ports the shell (sidebar, shortcuts, background presets), OneDrive and the docked
//! Arke. The other tools still run in the WebView app until they are ported (docs/native-ui.md).

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod api;
mod i18n;
mod backend;
mod code;
mod preview;
mod syntax;
mod mermaid;
mod terminal;
mod calendar;
mod database;
mod elastic;
mod git;
mod linux;
mod onedrive;
mod theme;
mod icons;
mod kit;
mod palette;

use eframe::egui::{self, Color32, RichText};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Debug)]
enum Tool {
    Database,
    Api,
    Code,
    Git,
    Terminal,
    Calendar,
    Mermaid,
    Linux,
    OneDrive,
    Arke,
}

impl Tool {
    const ALL: [Tool; 10] = [Tool::Database, Tool::Api, Tool::Code, Tool::Git, Tool::Terminal, Tool::Calendar, Tool::Mermaid, Tool::Linux, Tool::OneDrive, Tool::Arke];
    fn label(self) -> &'static str {
        match self {
            Tool::Database => "Database",
            Tool::Api => "API",
            Tool::Code => "Code",
            Tool::Git => "Git",
            Tool::Terminal => "Terminal",
            Tool::Calendar => "Calendar",
            Tool::Mermaid => "Mermaid",
            Tool::Linux => "Linux",
            Tool::OneDrive => "OneDrive",
            Tool::Arke => "Arke",
        }
    }
    fn icon(self) -> &'static str {
        match self {
            Tool::Database => "database",
            Tool::Api => "api",
            Tool::Code => "code",
            Tool::Git => "git",
            Tool::Terminal => "terminal",
            Tool::Calendar => "calendar",
            Tool::Mermaid => "mermaid",
            Tool::Linux => "linux",
            Tool::OneDrive => "onedrive",
            Tool::Arke => "arke",
        }
    }
    fn native(self) -> bool {
        matches!(self, Tool::OneDrive | Tool::Arke | Tool::Linux | Tool::Git | Tool::Calendar | Tool::Database | Tool::Api | Tool::Mermaid | Tool::Terminal | Tool::Code)
    }
}

/// Things a tool asks the shell to do.
pub enum Action {
    OpenInArke(PathBuf),
    OpenTerminal(PathBuf),
    OpenInGit(PathBuf),
    OpenInCode(PathBuf),
    OpenInMermaid(PathBuf),
    /// An ssh session in a Terminal tab: (tab title, ssh arguments).
    Ssh(String, Vec<String>),
}

/// App-wide settings (native.json): one language, background and accent for every tool.
#[derive(Serialize, Deserialize)]
struct Settings {
    preset: String,
    tool: Tool,
    onedrive_cwd: Option<PathBuf>,
    /// "vi" or "en".
    #[serde(default = "default_lang")]
    lang: String,
    /// The user's own background colour, over the preset.
    #[serde(default)]
    bg: Option<[u8; 3]>,
    #[serde(default)]
    accent: Option<[u8; 3]>,
    /// Database and API keep Strata's / Relay's colours (as in the WebView app).
    #[serde(default = "yes")]
    product_colors: bool,
}

fn default_lang() -> String {
    "vi".into()
}

fn yes() -> bool {
    true
}

impl Default for Settings {
    fn default() -> Self {
        Self { preset: "white".into(), tool: Tool::OneDrive, onedrive_cwd: None, lang: default_lang(), bg: None, accent: None, product_colors: true }
    }
}

impl Settings {
    /// The palette every tool uses: the preset with the custom background and accent.
    fn palette(&self) -> theme::Palette {
        theme::customize(theme::by_id(&self.preset), self.bg, self.accent)
    }
}

fn settings_path() -> PathBuf {
    devsuite_server::default_data_dir().join("native.json")
}

// ---------- Docked Arke ----------

/// Arke docking runs on its own thread: starting Arke can take seconds and must not block drawing.
struct ArkeDock {
    exe: Option<PathBuf>,
    tx: Sender<devsuite_server::arke_dock::DockReq>,
    /// Status for the user; empty while Arke is docked and fine.
    status: Arc<Mutex<String>>,
    /// Arke's window is docked (as far as the last request knows).
    docked: Arc<Mutex<bool>>,
    shown: bool,
    last: Option<egui::Rect>,
    pending: Option<PathBuf>,
}

impl ArkeDock {
    fn new() -> Self {
        let exe = devsuite_server::arke::find_arke(&devsuite_server::default_data_dir());
        let (tx, rx): (Sender<devsuite_server::arke_dock::DockReq>, Receiver<_>) = channel();
        let status = Arc::new(Mutex::new(String::new()));
        let docked = Arc::new(Mutex::new(false));
        let (st, dk, exe2) = (status.clone(), docked.clone(), exe.clone());
        std::thread::spawn(move || {
            loop {
                let mut req = match rx.recv_timeout(std::time::Duration::from_millis(500)) {
                    Ok(r) => r,
                    Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                        devsuite_server::arke_dock::tick();
                        continue;
                    }
                    Err(_) => break,
                };
                // Only the latest position matters.
                while let Ok(next) = rx.try_recv() {
                    if req.action == "show" && next.action == "bounds" {
                        req.x = next.x;
                        req.y = next.y;
                        req.w = next.w;
                        req.h = next.h;
                    } else {
                        req = next;
                    }
                }
                let Some(exe) = exe2.as_ref() else {
                    *st.lock().unwrap() = crate::i18n::t("Chưa cài Arke. Hãy tải Arke ở tab Arke của bản WebView.").into();
                    continue;
                };
                if req.action == "show" {
                    *st.lock().unwrap() = crate::i18n::t("Đang mở Arke…").into();
                }
                match devsuite_server::arke_dock::dock(exe, &req) {
                    Ok(v) => {
                        if req.action == "show" {
                            *dk.lock().unwrap() = true;
                            st.lock().unwrap().clear();
                        } else if v.get("docked") == Some(&serde_json::Value::Bool(false)) {
                            *dk.lock().unwrap() = false;
                            *st.lock().unwrap() = crate::i18n::t("Arke đã đóng.").into();
                        } else if req.action == "close" || req.action == "release" {
                            *dk.lock().unwrap() = false;
                        }
                    }
                    Err(e) => {
                        *dk.lock().unwrap() = false;
                        *st.lock().unwrap() = e;
                    }
                }
            }
        });
        Self { exe, tx, status, docked, shown: false, last: None, pending: None }
    }

    fn send(&self, action: &str, rect: Option<egui::Rect>, ppp: f32, path: Option<PathBuf>) {
        let r = rect.unwrap_or(egui::Rect::NOTHING);
        let _ = self.tx.send(devsuite_server::arke_dock::DockReq {
            action: action.into(),
            path: path.map(|p| p.display().to_string()),
            x: (r.min.x * ppp) as f64,
            y: (r.min.y * ppp) as f64,
            w: (r.width() * ppp) as f64,
            h: (r.height() * ppp) as f64,
        });
    }

    fn hide(&mut self) {
        if self.shown {
            self.send("hide", None, 1.0, None);
            self.shown = false;
            self.last = None;
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, p: &theme::Palette) {
        let ppp = ui.ctx().pixels_per_point();
        // Toolbar
        let mut redock = false;
        let mut popout = false;
        egui::Frame::new().fill(p.bg).inner_margin(egui::Margin::symmetric(14, 8)).show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new("Arke").family(crate::theme::semibold()).size(15.0));
                if let Some(e) = &self.exe {
                    ui.label(RichText::new(e.display().to_string()).small().color(p.fg3));
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    if kit::btn(ui, p, "external", crate::i18n::t("Tách ra")).on_hover_text(crate::i18n::t("Trả Arke về cửa sổ riêng")).clicked() {
                        popout = true;
                    }
                    if kit::btn(ui, p, "refresh", crate::i18n::t("Gắn lại")).on_hover_text(crate::i18n::t("Tách rồi gắn Arke lại")).clicked() {
                        redock = true;
                    }
                });
            });
        });
        let rect = ui.available_rect_before_wrap();
        // Shown under Arke's window, so only visible when Arke is not docked.
        let status = self.status.lock().unwrap().clone();
        let docked = *self.docked.lock().unwrap();
        let mut start = false;
        ui.scope_builder(egui::UiBuilder::new().max_rect(rect), |ui| {
            ui.vertical_centered(|ui| {
                ui.add_space(rect.height() / 2.0 - 30.0);
                if !docked {
                    ui.label(RichText::new(if status.is_empty() { crate::i18n::t("Arke chưa được gắn vào.") } else { &status }).color(p.fg2));
                    if !status.starts_with("Starting") && ui.button("Start Arke").clicked() {
                        start = true;
                    }
                }
            });
        });
        if popout {
            self.send("release", None, ppp, None);
            self.shown = false;
            return;
        }
        if redock {
            self.send("release", None, ppp, None);
            self.shown = false;
        }
        let path = self.pending.take();
        if !self.shown || start || path.is_some() {
            self.send("show", Some(rect), ppp, path);
            self.shown = true;
            self.last = Some(rect);
        } else if self.last != Some(rect) {
            self.send("bounds", Some(rect), ppp, None);
            self.last = Some(rect);
        }
        if !docked {
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(300));
        }
    }
}

// ---------- App ----------

struct App {
    /// Test switch DEVSUITE_NATIVE_SHOT=<file.bmp>: render off-screen, save a screenshot, quit.
    /// Set when the tool changes: the new tool fades in.
    fade: bool,
    shot: Option<(PathBuf, std::time::Instant, bool, Arc<std::sync::atomic::AtomicBool>)>,
    settings: Settings,
    palette: theme::Palette,
    onedrive: Option<onedrive::OneDrive>,
    linux: Option<linux::Linux>,
    git: Option<git::Git>,
    calendar: Option<calendar::Calendar>,
    database: Option<database::Database>,
    api: Option<api::Api>,
    mermaid: Option<mermaid::Mermaid>,
    terminal: Option<terminal::Terminal>,
    code: Option<code::Code>,
    arke: ArkeDock,
    palette_ui: palette::PaletteUi,
}

impl App {
    fn new(cc: &eframe::CreationContext<'_>) -> Self {
        theme::install_fonts(&cc.egui_ctx);
        let settings: Settings = std::fs::read_to_string(settings_path()).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
        let palette = settings.palette();
        crate::i18n::set_english(settings.lang == "en");
        theme::set_product_colors(settings.product_colors);
        theme::apply(&cc.egui_ctx, &palette);
        let shot = std::env::var_os("DEVSUITE_NATIVE_SHOT").map(|p| (PathBuf::from(p), std::time::Instant::now(), false, Arc::new(std::sync::atomic::AtomicBool::new(false))));
        let mut settings = settings;
        if let Some(t) = std::env::var("DEVSUITE_NATIVE_TOOL").ok().and_then(|t| Tool::ALL.into_iter().find(|x| x.label().eq_ignore_ascii_case(&t))) {
            settings.tool = t;
        }
        Self { fade: false, shot, settings, palette, onedrive: None, linux: None, git: None, calendar: None, database: None, api: None, mermaid: None, terminal: None, code: None, arke: ArkeDock::new(), palette_ui: palette::PaletteUi::new(std::env::var_os("DEVSUITE_NATIVE_PALETTE").is_some()) }
    }

    fn save_settings(&self) {
        if let Ok(s) = serde_json::to_string_pretty(&self.settings) {
            let _ = std::fs::create_dir_all(settings_path().parent().unwrap());
            let _ = std::fs::write(settings_path(), s);
        }
    }

    fn select(&mut self, t: Tool) {
        if self.settings.tool != t {
            self.fade = true;
            if self.settings.tool == Tool::Arke {
                self.arke.hide();
            }
            if let Some(c) = self.calendar.as_mut() {
                c.hide();
            }
            self.settings.tool = t;
            self.save_settings();
        }
    }

    fn sidebar(&mut self, ui: &mut egui::Ui) {
        let p = self.palette;
        egui::Panel::left("sidebar").resizable(false).exact_size(64.0).frame(egui::Frame::new().fill(p.panel).inner_margin(egui::Margin::symmetric(4, 8))).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 2.0;
            ui.vertical_centered(|ui| {
                let (logo, logo_resp) = ui.allocate_exact_size(egui::vec2(30.0, 30.0), egui::Sense::click());
                ui.painter().rect_filled(logo, 7.0, p.accent);
                icons::paint(ui, logo, "brackets", 18.0, Color32::WHITE);
                if logo_resp.on_hover_text(crate::i18n::t("Bảng lệnh (Ctrl+K)")).clicked() {
                    self.palette_ui.open = true;
                }
                ui.add_space(10.0);
                let ctx = ui.ctx().clone();
                // The active pill slides to the selected tool; it is painted under the buttons.
                let pill_layer = ui.painter().clone();
                let pill_slot = pill_layer.add(egui::Shape::Noop);
                let mut active_y = None;
                for (i, t) in Tool::ALL.iter().copied().enumerate() {
                    let on = self.settings.tool == t;
                    let (rect, resp) = ui.allocate_exact_size(egui::vec2(56.0, 48.0), egui::Sense::click());
                    if on {
                        active_y = Some(rect.top());
                    }
                    let hover = ctx.animate_bool_with_time(resp.id.with("hover"), resp.hovered() && !on, 0.12);
                    if hover > 0.0 {
                        ui.painter().rect_filled(rect, 8.0, p.bg3.gamma_multiply(hover));
                    }
                    let press = ctx.animate_bool_with_time(resp.id.with("press"), resp.is_pointer_button_down_on(), 0.08);
                    let fg = if on { p.fg } else { lerp_color(p.fg3, p.fg, hover) };
                    let ic = egui::Rect::from_center_size(rect.center() - egui::vec2(0.0, 7.0 - press), egui::vec2(22.0, 22.0));
                    icons::paint(ui, ic, t.icon(), 22.0, fg);
                    ui.painter().text(rect.center() + egui::vec2(0.0, 13.5), egui::Align2::CENTER_CENTER, if t == Tool::Calendar { crate::i18n::t("Lịch") } else { t.label() }, egui::FontId::proportional(10.5), fg);
                    let key = if i == 9 { 0 } else { i + 1 };
                    let resp = resp.on_hover_text(format!("{} (Ctrl+{key}){}", t.label(), if t.native() { "" } else { crate::i18n::t(" — chưa có trong bản native") }));
                    if resp.clicked() {
                        self.select(t);
                    }
                }
                if let Some(y) = active_y {
                    let y = ctx.animate_value_with_time(egui::Id::NULL.with("nav-pill"), y, 0.22);
                    let left = ui.max_rect().center().x - 28.0;
                    let pill = egui::Rect::from_min_size(egui::pos2(left, y), egui::vec2(56.0, 48.0));
                    let bar = egui::Rect::from_min_size(egui::pos2(left - 4.0, y + 10.0), egui::vec2(3.0, 28.0));
                    pill_layer.set(
                        pill_slot,
                        egui::Shape::Vec(vec![
                            egui::Shape::rect_filled(pill, 8.0, kit::accent_bg(&p)),
                            egui::Shape::rect_filled(bar, 2.0, p.accent),
                        ]),
                    );
                }
                ui.with_layout(egui::Layout::bottom_up(egui::Align::Center), |ui| {
                    ui.add_space(4.0);
                    let btn = kit::icon_btn(ui, &p, "settings", crate::i18n::t("Cài đặt: ngôn ngữ, giao diện, nền"));
                    egui::Popup::menu(&btn).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).show(|ui| {
                        ui.set_min_width(250.0);
                        let mut changed = false;
                        let head = |ui: &mut egui::Ui, t: &str| {
                            ui.add_space(4.0);
                            ui.label(RichText::new(t).size(11.0).family(theme::semibold()).color(p.fg3));
                        };
                        head(ui, crate::i18n::t("Ngôn ngữ"));
                        ui.horizontal(|ui| {
                            for (id, label) in [("vi", "Tiếng Việt"), ("en", "English")] {
                                if ui.selectable_label(self.settings.lang == id, label).clicked() && self.settings.lang != id {
                                    self.settings.lang = id.into();
                                    crate::i18n::set_english(id == "en");
                                    changed = true;
                                }
                            }
                        });
                        ui.separator();
                        head(ui, crate::i18n::t("Giao diện"));
                        for preset in theme::PRESETS {
                            let on = preset.id == self.settings.preset;
                            ui.horizontal(|ui| {
                                let (r, _) = ui.allocate_exact_size(egui::vec2(14.0, 14.0), egui::Sense::hover());
                                ui.painter().rect(r, 3.0, preset.bg, egui::Stroke::new(1.0, preset.border), egui::StrokeKind::Inside);
                                ui.painter().circle_filled(r.center(), 2.5, preset.accent);
                                if ui.selectable_label(on, preset.label).clicked() && !on {
                                    self.settings.preset = preset.id.into();
                                    self.settings.bg = None;
                                    changed = true;
                                }
                            });
                        }
                        ui.separator();
                        head(ui, crate::i18n::t("Nền"));
                        ui.horizontal(|ui| {
                            let mut c = self.settings.bg.unwrap_or_else(|| { let b = theme::by_id(&self.settings.preset).bg; [b.r(), b.g(), b.b()] });
                            if egui::color_picker::color_edit_button_srgb(ui, &mut c).changed() {
                                self.settings.bg = Some(c);
                                changed = true;
                            }
                            ui.label(crate::i18n::t("Màu nền tuỳ chỉnh"));
                        });
                        ui.horizontal(|ui| {
                            let mut c = self.settings.accent.unwrap_or_else(|| { let a = theme::by_id(&self.settings.preset).accent; [a.r(), a.g(), a.b()] });
                            if egui::color_picker::color_edit_button_srgb(ui, &mut c).changed() {
                                self.settings.accent = Some(c);
                                changed = true;
                            }
                            ui.label(crate::i18n::t("Màu nhấn"));
                        });
                        if (self.settings.bg.is_some() || self.settings.accent.is_some()) && ui.button(crate::i18n::t("Bỏ màu tuỳ chỉnh")).clicked() {
                            self.settings.bg = None;
                            self.settings.accent = None;
                            changed = true;
                        }
                        let mut shared = !self.settings.product_colors;
                        if ui.checkbox(&mut shared, crate::i18n::t("Dùng nền chung cho mọi tool")).on_hover_text(crate::i18n::t("Database và API dùng màu riêng (giống bản web)")).changed() {
                            self.settings.product_colors = !shared;
                            theme::set_product_colors(self.settings.product_colors);
                            changed = true;
                        }
                        if changed {
                            self.palette = self.settings.palette();
                            theme::apply(ui.ctx(), &self.palette);
                            self.save_settings();
                            ui.ctx().request_repaint();
                        }
                    });
                });
            });
        });
    }

    fn take_shot(&mut self, ctx: &egui::Context) {
        let Some((path, start, asked, done)) = self.shot.as_mut() else { return };
        if done.load(std::sync::atomic::Ordering::SeqCst) {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        } else if !*asked && start.elapsed().as_secs_f32() > 5.0 {
            *asked = true;
            let (path, done) = (path.clone(), done.clone());
            ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(egui::ScreenshotCallback::new(move |img| {
                let _ = save_bmp(&path, &img);
                done.store(true, std::sync::atomic::Ordering::SeqCst);
            })));
        }
        ctx.request_repaint_after(std::time::Duration::from_millis(200));
    }

}
impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.take_shot(&ctx);
        if let Some(c) = self.calendar.as_mut() {
            c.tick(&ctx);
        }
        // Ctrl+1..9, Ctrl+0
        let pick = ctx.input(|i| {
            if !i.modifiers.ctrl {
                return None;
            }
            const KEYS: [egui::Key; 10] = [egui::Key::Num1, egui::Key::Num2, egui::Key::Num3, egui::Key::Num4, egui::Key::Num5, egui::Key::Num6, egui::Key::Num7, egui::Key::Num8, egui::Key::Num9, egui::Key::Num0];
            KEYS.iter().position(|k| i.key_pressed(*k)).map(|n| Tool::ALL[n])
        });
        if let Some(t) = pick {
            self.select(t);
        }
        self.sidebar(ui);
        let p = self.palette;
        let mut actions = Vec::new();
        egui::CentralPanel::default().frame(egui::Frame::new().fill(if self.settings.tool == Tool::OneDrive { p.bg2 } else { p.bg })).show(ui, |ui| match self.settings.tool {
            Tool::OneDrive => {
                let od = self.onedrive.get_or_insert_with(|| onedrive::OneDrive::new(self.settings.onedrive_cwd.clone()));
                od.ui(ui, &p, &mut actions);
                let cwd = od.cwd().map(|c| c.to_path_buf());
                if cwd != self.settings.onedrive_cwd {
                    self.settings.onedrive_cwd = cwd;
                    self.save_settings();
                }
            }
            Tool::Arke => self.arke.ui(ui, &p),
            Tool::Code => {
                let ctx = ui.ctx().clone();
                self.code.get_or_insert_with(|| code::Code::new(&ctx)).ui(ui, &p, &mut actions);
            }
            Tool::Terminal => self.terminal.get_or_insert_with(terminal::Terminal::new).ui(ui, &p),
            Tool::Mermaid => self.mermaid.get_or_insert_with(mermaid::Mermaid::new).ui(ui, &p),
            Tool::Api => {
                let ctx = ui.ctx().clone();
                self.api.get_or_insert_with(|| api::Api::new(&ctx)).ui(ui, &p);
            }
            Tool::Database => {
                let ctx = ui.ctx().clone();
                self.database.get_or_insert_with(|| database::Database::new(&ctx)).ui(ui, &p);
            }
            Tool::Calendar => {
                self.calendar.get_or_insert_with(calendar::Calendar::new).ui(ui, &p, frame);
            }
            Tool::Git => {
                let ctx = ui.ctx().clone();
                self.git.get_or_insert_with(|| git::Git::new(&ctx)).ui(ui, &p, &mut actions);
            }
            Tool::Linux => {
                let ctx = ui.ctx().clone();
                self.linux.get_or_insert_with(|| linux::Linux::new(&ctx)).ui(ui, &p, &mut actions);
            }
        });
        if std::mem::take(&mut self.fade) {
            ctx.animate_value_with_time(egui::Id::NULL.with("tool-fade"), 0.85, 0.0);
        }
        let fade = ctx.animate_value_with_time(egui::Id::NULL.with("tool-fade"), 0.0, 0.18);
        if fade > 0.001 {
            let r = ui.ctx().content_rect();
            let r = egui::Rect::from_min_max(egui::pos2(r.min.x + 68.0, r.min.y), r.max);
            ctx.layer_painter(egui::LayerId::new(egui::Order::Foreground, egui::Id::NULL.with("fade")))
                .rect_filled(r, 0.0, p.bg.gamma_multiply(fade));
        }
        // Ctrl+K command palette (not in Terminal, where Ctrl+K belongs to the shell).
        let hotkey = self.settings.tool != Tool::Terminal || self.palette_ui.open;
        if hotkey || self.palette_ui.open {
            let mut items: Vec<palette::Item> = Tool::ALL
                .iter()
                .enumerate()
                .map(|(i, t)| palette::Item::new(t.icon(), crate::i18n::tf(format!("Mở {}", t.label())), "", format!("Ctrl+{}", (i + 1) % 10), format!("tool:{}", t.label())))
                .collect();
            items.push(palette::Item::new("folder", crate::i18n::t("Code: Mở thư mục…"), "", "", "code:open"));
            items.push(palette::Item::new("git", crate::i18n::t("Git: Mở repository…"), "", "", "git:open"));
            items.push(palette::Item::new("terminal", crate::i18n::t("Terminal: Tab mới"), "", "", "term:new"));
            items.extend(palette::theme_items(&self.settings.preset));
            let picked = if hotkey { self.palette_ui.ui(&ctx, &p, &items) } else { None };
            if let Some(id) = picked {
                if let Some(t) = id.strip_prefix("tool:").and_then(|l| Tool::ALL.into_iter().find(|t| t.label() == l)) {
                    self.select(t);
                } else if let Some(preset) = id.strip_prefix("theme:").map(theme::by_id) {
                    self.settings.preset = preset.id.into();
                    self.settings.bg = None;
                    self.palette = self.settings.palette();
                    theme::apply(&ctx, &self.palette);
                    self.save_settings();
                } else if id == "code:open" {
                    if let Some(dir) = rfd::FileDialog::new().pick_folder() {
                        actions.push(Action::OpenInCode(dir));
                    }
                } else if id == "git:open" {
                    if let Some(dir) = rfd::FileDialog::new().pick_folder() {
                        actions.push(Action::OpenInGit(dir));
                    }
                } else if id == "term:new" {
                    let dir = dirs::home_dir().unwrap_or_default();
                    actions.push(Action::OpenTerminal(dir));
                }
            }
        }
        kit::toasts_ui(&ctx, &p);
        for a in actions {
            match a {
                Action::OpenTerminal(dir) => {
                    self.terminal.get_or_insert_with(terminal::Terminal::new).open_in(&ctx, &dir);
                    self.select(Tool::Terminal);
                }
                Action::OpenInGit(path) => {
                    self.git.get_or_insert_with(|| git::Git::new(&ctx)).open_folder(&ctx, &path.to_string_lossy());
                    self.select(Tool::Git);
                }
                Action::OpenInCode(path) => {
                    self.code.get_or_insert_with(|| code::Code::new(&ctx)).open_path(&ctx, &path);
                    self.select(Tool::Code);
                }
                Action::OpenInMermaid(path) => {
                    self.mermaid.get_or_insert_with(mermaid::Mermaid::new).open_file(path);
                    self.select(Tool::Mermaid);
                }
                Action::Ssh(title, args) => {
                    self.terminal.get_or_insert_with(terminal::Terminal::new).open_ssh(&ctx, title, args);
                    self.select(Tool::Terminal);
                }
                Action::OpenInArke(path) => {
                    let dir = if path.is_dir() { path } else { path.parent().map(|d| d.to_path_buf()).unwrap_or(path) };
                    self.arke.pending = Some(dir);
                    self.select(Tool::Arke);
                }
            }
        }
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        // Give Arke's window back before this window goes away.
        devsuite_server::arke_dock::shutdown();
        if let Some(m) = &self.mermaid {
            m.on_exit();
        }
        if let Some(c) = &self.code {
            c.on_exit();
        }
    }
}

fn save_bmp(path: &std::path::Path, img: &egui::ColorImage) -> std::io::Result<()> {
    let (w, h) = (img.resolution()[0] as u32, img.resolution()[1] as u32);
    let row = w * 4;
    let mut out = Vec::with_capacity(54 + (row * h) as usize);
    out.extend_from_slice(b"BM");
    out.extend_from_slice(&(54u32 + row * h).to_le_bytes());
    out.extend_from_slice(&[0; 4]);
    out.extend_from_slice(&54u32.to_le_bytes());
    out.extend_from_slice(&40u32.to_le_bytes());
    out.extend_from_slice(&(w as i32).to_le_bytes());
    out.extend_from_slice(&(-(h as i32)).to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&32u16.to_le_bytes());
    out.extend_from_slice(&[0; 24]);
    for c in img.pixels() {
        out.extend_from_slice(&[c.b(), c.g(), c.r(), 255]);
    }
    std::fs::write(path, out)
}

fn main() -> eframe::Result {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default().with_title("DevSuite").with_inner_size([1400.0, 900.0]).with_min_inner_size([900.0, 560.0])
            .with_position(if std::env::var_os("DEVSUITE_NATIVE_SHOT").is_some() { egui::pos2(-4000.0, 100.0) } else { egui::pos2(80.0, 40.0) }),
        ..Default::default()
    };
    eframe::run_native("DevSuite", options, Box::new(|cc| Ok(Box::new(App::new(cc)))))
}

fn lerp_color(a: Color32, b: Color32, t: f32) -> Color32 {
    let l = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
    Color32::from_rgba_unmultiplied(l(a.r(), b.r()), l(a.g(), b.g()), l(a.b(), b.b()), l(a.a(), b.a()))
}
