//! DevSuite with a native Rust UI: one GPU-drawn egui window, no WebView. Tools call the Rust
//! backend (devsuite_server) directly instead of going through HTTP and JavaScript.
//!
//! Phase 1 ports the shell (sidebar, shortcuts, background presets), OneDrive and the docked
//! Arke. The other tools still run in the WebView app until they are ported (docs/native-ui.md).

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod api;
mod backend;
mod mermaid;
mod terminal;
mod calendar;
mod database;
mod git;
mod linux;
mod onedrive;
mod theme;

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
            Tool::Database => "🗄",
            Tool::Api => "⇄",
            Tool::Code => "</>",
            Tool::Git => "⑂",
            Tool::Terminal => ">_",
            Tool::Calendar => "📅",
            Tool::Mermaid => "◇",
            Tool::Linux => "🐧",
            Tool::OneDrive => "☁",
            Tool::Arke => "📂",
        }
    }
    fn native(self) -> bool {
        matches!(self, Tool::OneDrive | Tool::Arke | Tool::Linux | Tool::Git | Tool::Calendar | Tool::Database | Tool::Api | Tool::Mermaid | Tool::Terminal)
    }
}

/// Things a tool asks the shell to do.
pub enum Action {
    OpenInArke(PathBuf),
    OpenTerminal(PathBuf),
}

#[derive(Serialize, Deserialize)]
struct Settings {
    preset: String,
    tool: Tool,
    onedrive_cwd: Option<PathBuf>,
}

impl Default for Settings {
    fn default() -> Self {
        Self { preset: "white".into(), tool: Tool::OneDrive, onedrive_cwd: None }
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
            while let Ok(mut req) = rx.recv() {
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
                    *st.lock().unwrap() = "Arke is not installed. Use the Arke tab of the WebView app to download it.".into();
                    continue;
                };
                if req.action == "show" {
                    *st.lock().unwrap() = "Starting Arke…".into();
                }
                match devsuite_server::arke_dock::dock(exe, &req) {
                    Ok(v) => {
                        if req.action == "show" {
                            *dk.lock().unwrap() = true;
                            st.lock().unwrap().clear();
                        } else if v.get("docked") == Some(&serde_json::Value::Bool(false)) {
                            *dk.lock().unwrap() = false;
                            *st.lock().unwrap() = "Arke was closed.".into();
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
                ui.label(RichText::new("Arke").strong().size(15.0));
                if let Some(e) = &self.exe {
                    ui.label(RichText::new(e.display().to_string()).small().color(p.fg3));
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.button("Pop out").on_hover_text("Give Arke back as a normal window").clicked() {
                        popout = true;
                    }
                    if ui.button("↻ Re-dock").on_hover_text("Undock and dock Arke again").clicked() {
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
                    ui.label(RichText::new(if status.is_empty() { "Arke is not docked." } else { &status }).color(p.fg2));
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
    arke: ArkeDock,
}

impl App {
    fn new(cc: &eframe::CreationContext<'_>) -> Self {
        theme::install_fonts(&cc.egui_ctx);
        let settings: Settings = std::fs::read_to_string(settings_path()).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
        let palette = theme::by_id(&settings.preset);
        theme::apply(&cc.egui_ctx, &palette);
        let shot = std::env::var_os("DEVSUITE_NATIVE_SHOT").map(|p| (PathBuf::from(p), std::time::Instant::now(), false, Arc::new(std::sync::atomic::AtomicBool::new(false))));
        let mut settings = settings;
        if let Some(t) = std::env::var("DEVSUITE_NATIVE_TOOL").ok().and_then(|t| Tool::ALL.into_iter().find(|x| x.label().eq_ignore_ascii_case(&t))) {
            settings.tool = t;
        }
        Self { fade: false, shot, settings, palette, onedrive: None, linux: None, git: None, calendar: None, database: None, api: None, mermaid: None, terminal: None, arke: ArkeDock::new() }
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
        egui::Panel::left("sidebar").resizable(false).exact_size(68.0).frame(egui::Frame::new().fill(p.panel).inner_margin(egui::Margin::symmetric(6, 10))).show(ui, |ui| {
            ui.vertical_centered(|ui| {
                let (logo, _) = ui.allocate_exact_size(egui::vec2(34.0, 34.0), egui::Sense::hover());
                ui.painter().rect_filled(logo, 9.0, p.accent);
                ui.painter().text(logo.center(), egui::Align2::CENTER_CENTER, "</>", egui::FontId::proportional(14.0), Color32::WHITE);
                ui.add_space(10.0);
                let ctx = ui.ctx().clone();
                // The active pill slides to the selected tool; it is painted under the buttons.
                let pill_layer = ui.painter().clone();
                let pill_slot = pill_layer.add(egui::Shape::Noop);
                let mut active_y = None;
                for (i, t) in Tool::ALL.iter().copied().enumerate() {
                    let on = self.settings.tool == t;
                    let (rect, resp) = ui.allocate_exact_size(egui::vec2(56.0, 50.0), egui::Sense::click());
                    if on {
                        active_y = Some(rect.top());
                    }
                    let hover = ctx.animate_bool_with_time(resp.id.with("hover"), resp.hovered() && !on, 0.15);
                    if hover > 0.0 {
                        ui.painter().rect_filled(rect.shrink(2.0 * (1.0 - hover)), 9.0, p.bg3.gamma_multiply(hover));
                    }
                    let press = ctx.animate_bool_with_time(resp.id.with("press"), resp.is_pointer_button_down_on(), 0.08);
                    let lift = 2.0 * hover - 1.0 * press;
                    let fg = if on { p.accent } else { lerp_color(p.fg2, p.fg, hover) };
                    ui.painter().text(rect.center() - egui::vec2(0.0, 7.0 + lift), egui::Align2::CENTER_CENTER, t.icon(), egui::FontId::proportional(17.0 + 2.0 * hover), fg);
                    ui.painter().text(rect.center() + egui::vec2(0.0, 13.0), egui::Align2::CENTER_CENTER, t.label(), egui::FontId::proportional(10.5), fg);
                    let key = if i == 9 { 0 } else { i + 1 };
                    let resp = resp.on_hover_text(format!("{} (Ctrl+{key}){}", t.label(), if t.native() { "" } else { " — not ported yet" }));
                    if resp.clicked() {
                        self.select(t);
                    }
                }
                if let Some(y) = active_y {
                    let y = ctx.animate_value_with_time(egui::Id::NULL.with("nav-pill"), y, 0.22);
                    let left = ui.max_rect().center().x - 28.0;
                    let pill = egui::Rect::from_min_size(egui::pos2(left, y), egui::vec2(56.0, 50.0));
                    let bar = egui::Rect::from_min_size(egui::pos2(left - 6.0, y + 10.0), egui::vec2(3.0, 30.0));
                    pill_layer.set(
                        pill_slot,
                        egui::Shape::Vec(vec![
                            egui::Shape::rect_filled(pill, 9.0, p.sel),
                            egui::Shape::rect_filled(bar, 2.0, p.accent),
                        ]),
                    );
                }
                ui.with_layout(egui::Layout::bottom_up(egui::Align::Center), |ui| {
                    let btn = ui.add(egui::Button::new(RichText::new(if p.dark { "☾" } else { "☀" }).size(17.0)).frame(false)).on_hover_text("Appearance");
                    egui::Popup::menu(&btn).show(|ui| {
                        for preset in theme::PRESETS {
                            let mark = if preset.id == self.settings.preset { "✓ " } else { "    " };
                            if ui.button(format!("{mark}{}", preset.label)).clicked() {
                                self.settings.preset = preset.id.into();
                                self.palette = *preset;
                                theme::apply(ui.ctx(), preset);
                                self.save_settings();
                                ui.close();
                            }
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

    fn placeholder(&self, ui: &mut egui::Ui, t: Tool) {
        let p = self.palette;
        ui.vertical_centered(|ui| {
            ui.add_space(ui.available_height() / 2.0 - 90.0);
            ui.label(RichText::new(t.icon()).size(40.0).color(p.fg3));
            ui.label(RichText::new(format!("{} is not ported to the native UI yet", t.label())).size(18.0).strong());
            ui.label(RichText::new("It still runs in the WebView app. See docs/native-ui.md for the order the tools are ported in.").color(p.fg2));
            ui.add_space(12.0);
            let exe = std::env::current_exe().ok().and_then(|e| e.parent().map(|d| d.join("devsuite.exe"))).filter(|p| p.is_file());
            if let Some(exe) = exe {
                if ui.button("Open the WebView app").clicked() {
                    let _ = std::process::Command::new(exe).spawn();
                }
            }
        });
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
                self.git.get_or_insert_with(|| git::Git::new(&ctx)).ui(ui, &p);
            }
            Tool::Linux => {
                let ctx = ui.ctx().clone();
                self.linux.get_or_insert_with(|| linux::Linux::new(&ctx)).ui(ui, &p);
            }
            t => self.placeholder(ui, t),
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
        for a in actions {
            match a {
                Action::OpenTerminal(dir) => {
                    self.terminal.get_or_insert_with(terminal::Terminal::new).open_in(&ctx, &dir);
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
