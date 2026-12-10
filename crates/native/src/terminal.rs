//! Terminal, native. Each tab is a shell in a ConPTY (portable-pty); its output goes through a
//! VT parser (vt100) and the character grid is drawn by egui. No xterm.js, no WebSocket.
//!
//! Shells: PowerShell 7, Windows PowerShell, Command Prompt, Git Bash, WSL (whichever exist).
//! Keys: Ctrl+C copies when text is selected and interrupts otherwise, Ctrl+V pastes,
//! Ctrl+Shift+C / Ctrl+Shift+V always copy / paste, Shift+PageUp/PageDown and the wheel scroll back.

use crate::theme::Palette;
use eframe::egui::{self, Color32, RichText};
use portable_pty::{native_pty_system, Child, CommandBuilder, MasterPty, PtySize};
use std::io::{Read, Write};
use std::num::NonZeroU16;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

#[derive(Clone)]
struct Profile {
    id: &'static str,
    name: String,
    exe: String,
    args: Vec<String>,
}

fn on_path(exe: &str) -> Option<PathBuf> {
    std::env::var_os("PATH").and_then(|p| std::env::split_paths(&p).map(|d| d.join(exe)).find(|f| f.is_file()))
}

/// AI coding agents with a CLI, shown as quick-launch buttons when found on PATH:
/// (command, label, accent colour).
const AGENTS: &[(&str, &str, [u8; 3])] = &[
    ("claude", "Claude", [0xd9, 0x77, 0x57]),
    ("codex", "Codex", [0x10, 0xa3, 0x7f]),
    ("gemini", "Gemini", [0x42, 0x85, 0xf4]),
    ("opencode", "OpenCode", [0x8b, 0x5c, 0xf6]),
    ("cursor-agent", "Cursor", [0x55, 0x55, 0x55]),
    ("aider", "Aider", [0x14, 0xb8, 0xa6]),
    ("qwen", "Qwen", [0x61, 0x5c, 0xed]),
    ("copilot", "Copilot", [0x6e, 0x40, 0xc9]),
];

/// The agents installed on this machine (looked up once: PATH plus the usual npm and
/// ~/.local/bin folders, as .exe, .cmd, .bat or .ps1).
fn agents() -> &'static [(&'static str, &'static str, [u8; 3])] {
    static FOUND: std::sync::OnceLock<Vec<(&'static str, &'static str, [u8; 3])>> = std::sync::OnceLock::new();
    FOUND.get_or_init(|| {
        let mut dirs: Vec<PathBuf> = std::env::var_os("PATH").map(|p| std::env::split_paths(&p).collect()).unwrap_or_default();
        if let Some(h) = dirs::home_dir() {
            dirs.push(h.join(".local").join("bin"));
            dirs.push(h.join(".bun").join("bin"));
        }
        if let Some(a) = std::env::var_os("APPDATA") {
            dirs.push(PathBuf::from(a).join("npm"));
        }
        AGENTS
            .iter()
            .copied()
            .filter(|(cmd, _, _)| dirs.iter().any(|d| ["exe", "cmd", "bat", "ps1"].iter().any(|e| d.join(format!("{cmd}.{e}")).is_file())))
            .collect()
    })
}

fn profiles() -> Vec<Profile> {
    let mut v = vec![];
    if let Some(p) = on_path("pwsh.exe") {
        v.push(Profile { id: "pwsh", name: "PowerShell 7".into(), exe: p.to_string_lossy().into_owned(), args: vec!["-NoLogo".into()] });
    }
    v.push(Profile { id: "powershell", name: "Windows PowerShell".into(), exe: "powershell.exe".into(), args: vec!["-NoLogo".into()] });
    v.push(Profile { id: "cmd", name: "Command Prompt".into(), exe: "cmd.exe".into(), args: vec![] });
    let bash = [r"C:\Program Files\Git\bin\bash.exe", r"C:\Program Files (x86)\Git\bin\bash.exe"].iter().map(PathBuf::from).find(|p| p.is_file());
    if let Some(b) = bash {
        v.push(Profile { id: "gitbash", name: "Git Bash".into(), exe: b.to_string_lossy().into_owned(), args: vec!["--login".into(), "-i".into()] });
    }
    let wsl = PathBuf::from(std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into())).join(r"System32\wsl.exe");
    if wsl.is_file() {
        v.push(Profile { id: "wsl", name: "WSL".into(), exe: wsl.to_string_lossy().into_owned(), args: vec![] });
    }
    v
}

/// Window title set by the shell (OSC 0/2), and answers owed to the shell.
#[derive(Default)]
struct Cb {
    title: String,
    /// Replies to queries. ConPTY asks for the cursor position (ESC[6n) when it starts and
    /// prints nothing until it gets an answer.
    replies: Vec<u8>,
}

impl vt100::Callbacks for Cb {
    fn set_window_title(&mut self, _: &mut vt100::Screen, title: &[u8]) {
        self.title = String::from_utf8_lossy(title).into_owned();
    }

    fn unhandled_csi(&mut self, screen: &mut vt100::Screen, i1: Option<u8>, _i2: Option<u8>, params: &[&[u16]], c: char) {
        let p0 = params.first().and_then(|p| p.first()).copied().unwrap_or(0);
        match (i1, c, p0) {
            (None, 'n', 6) => {
                let (r, col) = screen.cursor_position();
                self.replies.extend_from_slice(format!("\x1b[{};{}R", r + 1, col + 1).as_bytes());
            }
            (None, 'n', 5) => self.replies.extend_from_slice(b"\x1b[0n"),
            (None, 'c', 0) => self.replies.extend_from_slice(b"\x1b[?1;2c"),
            (Some(b'>'), 'c', 0) => self.replies.extend_from_slice(b"\x1b[>0;10;1c"),
            _ => {}
        }
    }
}

struct Session {
    profile: Profile,
    cwd: PathBuf,
    parser: Arc<Mutex<vt100::Parser<Cb>>>,
    writer: Arc<Mutex<Box<dyn Write + Send>>>,
    master: Box<dyn MasterPty + Send>,
    child: Box<dyn Child + Send + Sync>,
    done: Arc<AtomicBool>,
    size: (u16, u16),
    /// Selection in visible-screen cells: (anchor, head) as (row, col).
    sel: Option<((u16, u16), (u16, u16))>,
    id: u64,
}

impl Session {
    fn spawn(ctx: &egui::Context, profile: &Profile, cwd: &Path, size: (u16, u16), id: u64) -> Result<Self, String> {
        let pair = native_pty_system().openpty(PtySize { rows: size.0, cols: size.1, pixel_width: 0, pixel_height: 0 }).map_err(|e| e.to_string())?;
        let mut cmd = CommandBuilder::new(&profile.exe);
        cmd.args(&profile.args);
        cmd.cwd(cwd);
        cmd.env("TERM", "xterm-256color");
        cmd.env("COLORTERM", "truecolor");
        let child = pair.slave.spawn_command(cmd).map_err(|e| e.to_string())?;
        drop(pair.slave);
        let mut reader = pair.master.try_clone_reader().map_err(|e| e.to_string())?;
        let writer: Arc<Mutex<Box<dyn Write + Send>>> = Arc::new(Mutex::new(pair.master.take_writer().map_err(|e| e.to_string())?));
        let parser = Arc::new(Mutex::new(vt100::Parser::new_with_callbacks(nz(size.0), nz(size.1), 5000, Cb::default())));
        let done = Arc::new(AtomicBool::new(false));
        {
            let (parser, done, ctx, writer) = (parser.clone(), done.clone(), ctx.clone(), writer.clone());
            std::thread::Builder::new()
                .name("pty-read".into())
                .spawn(move || {
                    let mut buf = vec![0u8; 64 * 1024];
                    loop {
                        match reader.read(&mut buf) {
                            Ok(0) | Err(_) => break,
                            Ok(n) => {
                                let replies = {
                                    let mut p = parser.lock().unwrap();
                                    p.process(&buf[..n]);
                                    std::mem::take(&mut p.callbacks_mut().replies)
                                };
                                if !replies.is_empty() {
                                    let mut w = writer.lock().unwrap();
                                    let _ = w.write_all(&replies);
                                    let _ = w.flush();
                                }
                                ctx.request_repaint();
                            }
                        }
                    }
                    done.store(true, Ordering::SeqCst);
                    ctx.request_repaint();
                })
                .map_err(|e| e.to_string())?;
        }
        Ok(Self { profile: profile.clone(), cwd: cwd.to_path_buf(), parser, writer, master: pair.master, child, done, size, sel: None, id })
    }

    fn send(&mut self, b: &[u8]) {
        let mut w = self.writer.lock().unwrap();
        let _ = w.write_all(b);
        let _ = w.flush();
    }

    fn paste(&mut self, text: &str) {
        let text = text.replace("\r\n", "\r").replace('\n', "\r");
        let bracketed = self.parser.lock().unwrap().screen().bracketed_paste();
        if bracketed {
            self.send(b"\x1b[200~");
        }
        self.send(text.as_bytes());
        if bracketed {
            self.send(b"\x1b[201~");
        }
    }

    fn resize(&mut self, rows: u16, cols: u16) {
        if (rows, cols) != self.size && rows > 1 && cols > 1 {
            self.size = (rows, cols);
            self.parser.lock().unwrap().screen_mut().set_size(nz(rows), nz(cols));
            let _ = self.master.resize(PtySize { rows, cols, pixel_width: 0, pixel_height: 0 });
            self.sel = None;
        }
    }

    fn title(&self) -> String {
        if self.profile.id == "agent" {
            return self.profile.name.clone();
        }
        let t = self.parser.lock().unwrap().callbacks().title.clone();
        let t = t.trim();
        if t.is_empty() {
            self.profile.name.to_string()
        } else {
            // Shells often put the full exe path in the title.
            t.rsplit(['\\', '/']).next().unwrap_or(t).to_string()
        }
    }

    fn selected_text(&self) -> Option<String> {
        let (a, b) = self.sel?;
        let (s, e) = if a <= b { (a, b) } else { (b, a) };
        if s == e {
            return None;
        }
        let p = self.parser.lock().unwrap();
        Some(p.screen().contents_between(s.0, s.1, e.0, e.1 + 1)).filter(|t| !t.is_empty())
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        let _ = self.child.kill();
    }
}

fn nz(v: u16) -> NonZeroU16 {
    NonZeroU16::new(v.max(1)).unwrap()
}

#[derive(serde::Serialize, serde::Deserialize)]
struct Saved {
    font: f32,
    profile: String,
}

fn saved_path() -> PathBuf {
    devsuite_server::default_data_dir().join("native-terminal.json")
}

pub struct Terminal {
    tabs: Vec<Session>,
    active: usize,
    profiles: Vec<Profile>,
    font: f32,
    default_profile: String,
    error: Option<String>,
    next_id: u64,
    /// The first frame after opening asks for keyboard focus.
    want_focus: bool,
    /// Test switch DEVSUITE_NATIVE_TERM_RUN=<command>: typed into the first tab once.
    demo: Option<String>,
    /// Set when this terminal lives in Code's bottom panel: new tabs start here and the global
    /// shortcuts (Ctrl+Shift+T, Ctrl+=/-) are left to the editor.
    embedded: Option<PathBuf>,
    /// Find in the output (Ctrl+Shift+F): the query, the matching line numbers (0 = oldest line
    /// of the scrollback) and the current match.
    find: Option<Find>,
}

#[derive(Default)]
struct Find {
    query: String,
    case: bool,
    hits: Vec<usize>,
    cur: usize,
    focus: bool,
    searched: Option<(String, bool, u64)>,
}

impl Terminal {
    pub fn new() -> Self {
        let s: Option<Saved> = std::fs::read_to_string(saved_path()).ok().and_then(|t| serde_json::from_str(t.trim_start_matches('\u{feff}')).ok());
        let profiles = profiles();
        let default_profile = s.as_ref().map(|s| s.profile.clone()).filter(|id| profiles.iter().any(|p| p.id == id)).unwrap_or_else(|| profiles[0].id.to_string());
        Self {
            tabs: vec![],
            active: 0,
            profiles,
            font: s.map(|s| s.font).unwrap_or(13.5).clamp(9.0, 28.0),
            default_profile,
            error: None,
            next_id: 1,
            want_focus: true,
            demo: std::env::var("DEVSUITE_NATIVE_TERM_RUN").ok(),
            embedded: None,
            find: std::env::var("DEVSUITE_NATIVE_TERM_FIND").ok().map(|query| Find { query, ..Default::default() }),
        }
    }

    /// A terminal for Code's bottom panel, starting in `dir`.
    pub fn embedded(dir: PathBuf) -> Self {
        let mut t = Self::new();
        t.embedded = Some(dir);
        t.next_id = 1 << 20;
        t.demo = None;
        t
    }

    pub fn is_empty(&self) -> bool {
        self.tabs.is_empty()
    }

    pub fn close_active(&mut self) {
        if !self.tabs.is_empty() {
            self.tabs.remove(self.active.min(self.tabs.len() - 1));
            self.active = self.active.min(self.tabs.len().saturating_sub(1));
        }
    }

    fn persist(&self) {
        let s = Saved { font: self.font, profile: self.default_profile.clone() };
        if let Ok(t) = serde_json::to_string(&s) {
            let _ = std::fs::write(saved_path(), t);
        }
    }

    /// Opens a new tab in `dir` (used by "Open terminal here" in other tools).
    pub fn open_in(&mut self, ctx: &egui::Context, dir: &Path) {
        let id = self.default_profile.clone();
        self.new_tab(ctx, &id, dir.to_path_buf());
    }

    fn new_tab(&mut self, ctx: &egui::Context, profile_id: &str, cwd: PathBuf) {
        let Some(p) = self.profiles.iter().find(|p| p.id == profile_id).or(self.profiles.first()).cloned() else { return };
        self.spawn_profile(ctx, p, cwd);
    }

    /// Opens an ssh session in a new tab (from the Linux tool). The password, if any, is typed
    /// by the user in the terminal.
    pub fn open_ssh(&mut self, ctx: &egui::Context, title: String, args: Vec<String>) {
        let exe = on_path("ssh.exe").map(|p| p.to_string_lossy().into_owned()).unwrap_or_else(|| {
            PathBuf::from(std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into())).join(r"System32\OpenSSH\ssh.exe").to_string_lossy().into_owned()
        });
        let p = Profile { id: "ssh", name: title, exe, args };
        self.spawn_profile(ctx, p, Self::home());
    }

    fn spawn_profile(&mut self, ctx: &egui::Context, p: Profile, cwd: PathBuf) {
        let size = self.tabs.get(self.active).map(|t| t.size).unwrap_or((30, 100));
        match Session::spawn(ctx, &p, &cwd, size, self.next_id) {
            Ok(s) => {
                self.next_id += 1;
                self.tabs.push(s);
                self.active = self.tabs.len() - 1;
                self.error = None;
                self.want_focus = true;
            }
            Err(e) => self.error = Some(crate::i18n::tf(format!("Không mở được {}: {e}", p.name))),
        }
    }

    fn home() -> PathBuf {
        dirs::home_dir().unwrap_or_else(|| PathBuf::from("C:\\"))
    }

    pub fn ui(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let ctx = ui.ctx().clone();
        if self.tabs.is_empty() && self.error.is_none() {
            let id = self.default_profile.clone();
            let dir = self.embedded.clone().unwrap_or_else(Self::home);
            self.new_tab(&ctx, &id, dir);
        }
        self.toolbar(ui, p, &ctx);
        if let Some(e) = &self.error {
            ui.label(RichText::new(e).color(Color32::from_rgb(0xcf, 0x22, 0x2e)));
        }
        if self.tabs.is_empty() {
            return;
        }
        self.active = self.active.min(self.tabs.len() - 1);
        if let Some(cmd) = self.demo.take() {
            let t = &mut self.tabs[self.active];
            t.send(format!("{cmd}\r").as_bytes());
        }
        if ui.input_mut(|i| i.consume_key(egui::Modifiers::CTRL | egui::Modifiers::SHIFT, egui::Key::F)) {
            let f = self.find.get_or_insert_with(Find::default);
            f.focus = true;
            f.searched = None;
        }
        self.find_bar(ui, p);
        let rect = ui.available_rect_before_wrap();
        ui.allocate_rect(rect, egui::Sense::hover());
        let (bg, fg) = (term_bg(p), p.fg);
        ui.painter().rect_filled(rect, 0.0, bg);
        let font = egui::FontId::monospace(self.font);
        let (cw, rh) = ui.fonts_mut(|f| (f.glyph_width(&font, 'M'), f.row_height(&font)));
        let pad = egui::vec2(14.0, 10.0);
        let area = rect.shrink2(pad);
        let rows = ((area.height() / rh).floor() as u16).max(2);
        let cols = ((area.width() / cw).floor() as u16).max(10);
        let want_focus = std::mem::take(&mut self.want_focus);
        let restart = {
            let t = &mut self.tabs[self.active];
            t.resize(rows, cols);
            let id = egui::Id::NULL.with(("term", t.id));
            let resp = ui.interact(area.expand2(pad), id, egui::Sense::click_and_drag());
            if (want_focus && self.find.as_ref().is_none_or(|f| !f.focus)) || resp.clicked() || resp.drag_started() {
                resp.request_focus();
            }
            let focused = resp.has_focus();
            if focused {
                ui.memory_mut(|m| m.set_focus_lock_filter(id, egui::EventFilter { tab: true, horizontal_arrows: true, vertical_arrows: true, escape: true }));
            }
            let cell_at = |pos: egui::Pos2| {
                let r = ((pos.y - area.top()) / rh).floor().clamp(0.0, (rows - 1) as f32) as u16;
                let c = ((pos.x - area.left()) / cw).floor().clamp(0.0, (cols - 1) as f32) as u16;
                (r, c)
            };
            // Mouse selection.
            if resp.drag_started() {
                if let Some(pos) = resp.interact_pointer_pos() {
                    let c = cell_at(pos);
                    t.sel = Some((c, c));
                }
            } else if resp.dragged() {
                if let (Some(pos), Some(s)) = (resp.interact_pointer_pos(), t.sel.as_mut()) {
                    s.1 = cell_at(pos);
                }
            } else if resp.clicked() {
                t.sel = None;
            }
            if resp.double_clicked() {
                if let Some(pos) = resp.interact_pointer_pos() {
                    let (r, c) = cell_at(pos);
                    let p = t.parser.lock().unwrap();
                    let s = p.screen();
                    let word = |c: u16| s.cell(r, c).map(|x| x.contents()).is_some_and(|x| !x.is_empty() && !x.chars().all(char::is_whitespace));
                    if word(c) {
                        let (mut a, mut b) = (c, c);
                        while a > 0 && word(a - 1) {
                            a -= 1;
                        }
                        while b + 1 < cols && word(b + 1) {
                            b += 1;
                        }
                        drop(p);
                        t.sel = Some(((r, a), (r, b)));
                    }
                }
            }
            if resp.secondary_clicked() {
                // Right click: copy the selection, or paste when there is none (like Windows Terminal).
                match t.selected_text() {
                    Some(s) => {
                        ctx.copy_text(s);
                        t.sel = None;
                    }
                    None => ui.ctx().send_viewport_cmd(egui::ViewportCommand::RequestPaste),
                }
            }
            // Wheel: scrollback, or arrow keys in full-screen apps (less, vim, htop).
            if resp.hovered() {
                let dy = ui.input(|i| i.smooth_scroll_delta.y);
                if dy.abs() > 0.5 {
                    let lines = (dy / rh).round() as i32;
                    if lines != 0 {
                        let mut p = t.parser.lock().unwrap();
                        if p.screen().alternate_screen() {
                            let app = p.screen().application_cursor();
                            drop(p);
                            let key: &[u8] = match (lines > 0, app) {
                                (true, true) => b"\x1bOA",
                                (true, false) => b"\x1b[A",
                                (false, true) => b"\x1bOB",
                                (false, false) => b"\x1b[B",
                            };
                            for _ in 0..lines.unsigned_abs().min(10) {
                                t.send(key);
                            }
                        } else {
                            let cur = p.screen().scrollback() as i32;
                            p.screen_mut().set_scrollback((cur + lines).max(0) as usize);
                        }
                    }
                }
            }
            if focused {
                keyboard(ui, t, &ctx);
            }
            // Draw.
            let done = t.done.load(Ordering::SeqCst);
            let sel = t.sel.map(|(a, b)| if a <= b { (a, b) } else { (b, a) });
            {
                let guard = t.parser.lock().unwrap();
                let s = guard.screen();
                draw_grid(ui, s, area, cw, rh, &font, ansi_colors(p.dark), fg, bg, sel, ui.visuals().selection.bg_fill);
                if let Some(f) = self.find.as_ref().filter(|f| !f.query.is_empty() && !f.hits.is_empty()) {
                    // Highlight the matches on screen; the current one stronger.
                    let first = line_of_top(s);
                    let (rows_n, cols_n) = s.size();
                    let needle = if f.case { f.query.clone() } else { f.query.to_lowercase() };
                    for (r, text) in s.rows(0, cols_n.get()).enumerate().take(rows_n.get() as usize) {
                        let line = first + r;
                        if f.hits.binary_search(&line).is_err() {
                            continue;
                        }
                        let hay = if f.case { text.clone() } else { text.to_lowercase() };
                        let current = f.hits.get(f.cur) == Some(&line);
                        let mut from = 0;
                        while let Some(i) = hay[from..].find(&needle) {
                            let col = hay[..from + i].chars().count();
                            let w = needle.chars().count();
                            let rr = egui::Rect::from_min_size(egui::pos2(area.left() + col as f32 * cw, area.top() + r as f32 * rh), egui::vec2(w as f32 * cw, rh));
                            ui.painter().rect_filled(rr, 2.0, Color32::from_rgba_unmultiplied(0xf2, 0xc0, 0x37, if current { 150 } else { 70 }));
                            from += i + needle.len().max(1);
                        }
                    }
                }
                let (cr, cc) = s.cursor_position();
                if !s.hide_cursor() && s.scrollback() == 0 && !done {
                    let r = egui::Rect::from_min_size(egui::pos2(area.left() + cc as f32 * cw, area.top() + cr as f32 * rh), egui::vec2(cw, rh));
                    let blink = (ui.input(|i| i.time) * 1.9) as i64 % 2 == 0;
                    if focused {
                        if blink {
                            ui.painter().rect_filled(r, 1.0, fg.gamma_multiply(0.75));
                            if let Some(ch) = s.cell(cr, cc).map(|c| c.contents().to_string()).filter(|c| !c.is_empty()) {
                                ui.painter().text(r.left_top(), egui::Align2::LEFT_TOP, ch, font.clone(), bg);
                            }
                        }
                        ctx.request_repaint_after(std::time::Duration::from_millis(530));
                    } else {
                        ui.painter().rect_stroke(r, 1.0, egui::Stroke::new(1.0, fg.gamma_multiply(0.6)), egui::StrokeKind::Inside);
                    }
                }
                if s.scrollback() > 0 {
                    let label = crate::i18n::tf(format!("↑ lùi {} dòng", s.scrollback()));
                    let at = egui::pos2(rect.right() - 16.0, rect.top() + 12.0);
                    let galley = ui.painter().layout_no_wrap(label, egui::FontId::proportional(12.0), Color32::WHITE);
                    let r = egui::Rect::from_min_size(at - egui::vec2(galley.size().x + 16.0, 0.0), galley.size() + egui::vec2(16.0, 8.0));
                    ui.painter().rect_filled(r, 6.0, Color32::from_black_alpha(170));
                    ui.painter().galley(r.min + egui::vec2(8.0, 4.0), galley, Color32::WHITE);
                }
            }
            let mut restart = false;
            if done {
                let r = egui::Rect::from_center_size(egui::pos2(rect.center().x, rect.bottom() - 40.0), egui::vec2(360.0, 40.0));
                let mut child = ui.new_child(egui::UiBuilder::new().max_rect(r));
                egui::Frame::new().fill(p.bg2).stroke(egui::Stroke::new(1.0, p.border)).corner_radius(8).inner_margin(egui::Margin::symmetric(12, 6)).show(&mut child, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(crate::i18n::t("Tiến trình đã kết thúc.")).color(p.fg2));
                        if ui.button(crate::i18n::t("Chạy lại")).clicked() {
                            restart = true;
                        }
                    });
                });
            }
            restart
        };
        if restart {
            let t = self.tabs.remove(self.active);
            let (prof, cwd) = (t.profile.clone(), t.cwd.clone());
            drop(t);
            let i = self.active;
            self.spawn_profile(&ctx, prof, cwd);
            let s = self.tabs.pop().unwrap();
            self.tabs.insert(i.min(self.tabs.len()), s);
            self.active = i.min(self.tabs.len() - 1);
        }
    }

    /// The find bar over the output: matching lines, previous/next (Enter, Shift+Enter), case.
    fn find_bar(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let Some(t) = self.tabs.get(self.active) else { return };
        let Some(f) = self.find.as_mut() else { return };
        let mut close = false;
        let mut step: i32 = 0;
        crate::kit::toolbar_frame(p).show(ui, |ui| {
            ui.horizontal(|ui| {
                crate::icons::show(ui, "search", 14.0, p.fg3);
                let r = ui.add(egui::TextEdit::singleline(&mut f.query).hint_text(crate::i18n::t("Tìm trong output")).desired_width(260.0));
                if std::mem::take(&mut f.focus) {
                    r.request_focus();
                }
                if r.has_focus() {
                    let (enter, shift, esc) = ui.input(|i| (i.key_pressed(egui::Key::Enter), i.modifiers.shift, i.key_pressed(egui::Key::Escape)));
                    if enter {
                        step = if shift { -1 } else { 1 };
                        r.request_focus();
                    }
                    if esc {
                        close = true;
                    }
                } else if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    step = if ui.input(|i| i.modifiers.shift) { -1 } else { 1 };
                    r.request_focus();
                }
                if crate::kit::icon_btn_on(ui, p, "filter", crate::i18n::t("Phân biệt hoa/thường"), f.case).clicked() {
                    f.case = !f.case;
                }
                let label = if f.query.is_empty() { String::new() } else if f.hits.is_empty() { crate::i18n::t("Không có kết quả").into() } else { format!("{} / {}", f.cur + 1, f.hits.len()) };
                ui.label(RichText::new(label).size(12.0).color(p.fg2));
                if crate::kit::icon_btn(ui, p, "chevron-down", crate::i18n::t("Kết quả sau (Enter)")).clicked() {
                    step = 1;
                }
                if crate::kit::icon_btn(ui, p, "collapse", crate::i18n::t("Kết quả trước (Shift+Enter)")).clicked() {
                    step = -1;
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if crate::kit::icon_btn(ui, p, "x", crate::i18n::t("Đóng (Esc)")).clicked() {
                        close = true;
                    }
                });
            });
        });
        if close {
            self.find = None;
            self.want_focus = true;
            let mut g = t.parser.lock().unwrap();
            g.screen_mut().set_scrollback(0);
            return;
        }
        // Search again when the query changes or new output arrived.
        let mut g = t.parser.lock().unwrap();
        let max = max_scrollback(&mut g);
        TOTAL_SB.store(max, Ordering::Relaxed);
        let stamp = (g.screen().contents().len() + max) as u64;
        let key = (f.query.clone(), f.case, stamp);
        if f.searched.as_ref() != Some(&key) {
            let lines = all_lines(&mut g);
            let needle = if f.case { f.query.clone() } else { f.query.to_lowercase() };
            let new_query = f.hits.is_empty() || f.searched.as_ref().is_none_or(|k| k.0 != f.query || k.1 != f.case);
            f.hits = if needle.is_empty() { vec![] } else { lines.iter().enumerate().filter(|(_, l)| if f.case { l.contains(&needle) } else { l.to_lowercase().contains(&needle) }).map(|(i, _)| i).collect() };
            f.searched = Some(key);
            if new_query && !f.hits.is_empty() {
                // Start from the newest match, like a terminal's search.
                f.cur = f.hits.len() - 1;
                step = 0;
                reveal(&mut g, f.hits[f.cur]);
            }
            f.cur = f.cur.min(f.hits.len().saturating_sub(1));
        }
        if step != 0 && !f.hits.is_empty() {
            let n = f.hits.len() as i32;
            f.cur = ((f.cur as i32 + step).rem_euclid(n)) as usize;
            reveal(&mut g, f.hits[f.cur]);
        }
    }

    fn toolbar(&mut self, ui: &mut egui::Ui, p: &Palette, ctx: &egui::Context) {
        let mut close = None;
        let mut new: Option<String> = None;
        let mut launch: Option<(&str, &str)> = None;
        // Tab strip like the WebView app's: flat tabs, the active one in the terminal's colour.
        egui::Frame::new().fill(p.panel).inner_margin(egui::Margin { left: 8, right: 10, top: 6, bottom: 6 }).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                for (i, t) in self.tabs.iter().enumerate() {
                    let on = i == self.active;
                    let done = t.done.load(Ordering::SeqCst);
                    let agent = t.profile.id == "agent";
                    let (icon, tint) = match t.profile.id {
                        "agent" => (agent_icon(&t.profile.name), agent_rgb(&t.profile.name)),
                        "ssh" => ("remote", p.accent),
                        "cmd" => ("terminal", p.fg2),
                        "gitbash" => ("git", Color32::from_rgb(0xf0, 0x50, 0x33)),
                        "wsl" => ("linux", Color32::from_rgb(0xe9, 0x54, 0x20)),
                        _ => ("term", Color32::from_rgb(0x2f, 0x6f, 0xe4)),
                    };
                    let title = t.title();
                    let title: String = if title.chars().count() > 26 { title.chars().take(25).chain(['…']).collect() } else { title };
                    let font = if on { egui::FontId::new(13.0, crate::theme::semibold()) } else { egui::FontId::proportional(13.0) };
                    let tcol = if done { p.fg3 } else if on { p.fg } else { p.fg2 };
                    let galley = ui.painter().layout_no_wrap(title, font, tcol);
                    let (rect, b) = ui.allocate_exact_size(egui::vec2(galley.size().x + 62.0, 30.0), egui::Sense::click());
                    let (h, _) = crate::kit::anim(ui, &b);
                    if on {
                        ui.painter().rect_filled(rect.translate(egui::vec2(0.0, 1.0)), 7.0, Color32::from_black_alpha(if p.dark { 50 } else { 14 }));
                        ui.painter().rect(rect, 7.0, term_bg(p), egui::Stroke::new(1.0, p.border), egui::StrokeKind::Inside);
                    } else if h > 0.0 {
                        ui.painter().rect_filled(rect, 7.0, p.bg3.gamma_multiply(h));
                    }
                    let ic = egui::Rect::from_center_size(egui::pos2(rect.left() + 17.0, rect.center().y), egui::vec2(15.0, 15.0));
                    crate::icons::paint(ui, ic, icon, 15.0, if on || agent { tint } else { crate::kit::mix(p.fg3, tint, h) });
                    if done {
                        ui.painter().circle_filled(egui::pos2(ic.right(), ic.bottom()), 3.0, p.fg3);
                    }
                    ui.painter().galley(egui::pos2(rect.left() + 31.0, rect.center().y - galley.size().y / 2.0), galley, tcol);
                    let b = b.on_hover_text(format!("{} — {}", t.profile.name, t.cwd.display()));
                    if b.clicked() {
                        self.active = i;
                        self.want_focus = true;
                    }
                    if b.middle_clicked() {
                        close = Some(i);
                    }
                    let xr = egui::Rect::from_center_size(egui::pos2(rect.right() - 15.0, rect.center().y), egui::vec2(18.0, 18.0));
                    let xb = ui.interact(xr, egui::Id::NULL.with(("term-close", t.id)), egui::Sense::click());
                    if xb.hovered() {
                        ui.painter().rect_filled(xr, 5.0, crate::theme::bg4(p));
                    }
                    if on || b.hovered() || xb.hovered() {
                        crate::icons::paint(ui, xr, "x", 12.0, if xb.hovered() { p.fg } else { p.fg3 });
                    }
                    if xb.on_hover_text(crate::i18n::t("Đóng tab (Ctrl+Shift+W)")).clicked() {
                        close = Some(i);
                    }
                }
                ui.add_space(4.0);
                if crate::kit::icon_btn(ui, p, "plus", crate::i18n::t("Terminal mới (Ctrl+Shift+T)")).clicked() {
                    new = Some(self.default_profile.clone());
                }
                let more = crate::kit::icon_btn(ui, p, "chevron-down", crate::i18n::t("Chọn shell"));
                egui::Popup::menu(&more).show(|ui| {
                    ui.set_min_width(210.0);
                    for pr in &self.profiles {
                        let mark = if pr.id == self.default_profile { crate::i18n::t("  ✓ mặc định") } else { "" };
                        if ui.button(format!("{}{mark}", pr.name)).clicked() {
                            new = Some(pr.id.to_string());
                            ui.close();
                        }
                    }
                    ui.separator();
                    ui.label(RichText::new(crate::i18n::t("Mặc định cho tab mới")).size(11.5).color(p.fg3));
                    for pr in &self.profiles {
                        if ui.radio(pr.id == self.default_profile, pr.name.as_str()).clicked() {
                            self.default_profile = pr.id.to_string();
                            self.persist();
                        }
                    }
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if self.embedded.is_none() {
                        crate::kit::icon_btn(ui, p, "info", "").on_hover_text(crate::i18n::t("Ctrl+Shift+T tab mới · Ctrl+Shift+W đóng · Ctrl+= / Ctrl+- cỡ chữ · chuột phải: copy/dán"));
                    }
                    if let Some(t) = self.tabs.get_mut(self.active) {
                        if crate::kit::icon_btn(ui, p, "trash", crate::i18n::t("Xoá màn hình và lịch sử cuộn")).clicked() {
                            t.parser.lock().unwrap().screen_mut().clear_scrollback();
                            let cmd: &[u8] = if t.profile.id == "cmd" { b"cls\r" } else { b"clear\r" };
                            t.send(cmd);
                            self.want_focus = true;
                        }
                        if crate::kit::icon_btn(ui, p, "search", crate::i18n::t("Tìm trong output (Ctrl+Shift+F)")).clicked() {
                            self.find.get_or_insert_with(Find::default).focus = true;
                        }
                    }
                    // Quick launch for AI coding agents: each opens in a new tab, in the current tab's folder.
                    if !agents().is_empty() && self.embedded.is_none() {
                        crate::kit::tb_sep(ui, p);
                        for (cmd, label, rgb) in agents().iter().rev() {
                            if agent_btn(ui, p, label, Color32::from_rgb(rgb[0], rgb[1], rgb[2])).on_hover_text(crate::i18n::tf(format!("Mở {label} ({cmd}) trong tab mới"))).clicked() {
                                launch = Some((cmd, label));
                            }
                        }
                        ui.label(RichText::new("AI").size(11.0).family(crate::theme::semibold()).color(p.fg3));
                    }
                });
            });
        });
        let close_key = self.embedded.is_none() && ui.input(|i| i.modifiers.ctrl && i.modifiers.shift && i.key_pressed(egui::Key::W));
        if close_key && !self.tabs.is_empty() {
            close = Some(self.active);
        }
        let (shift_t, zoom_in, zoom_out) = ui.input(|i| {
            let cs = i.modifiers.ctrl && i.modifiers.shift;
            (cs && i.key_pressed(egui::Key::T), i.modifiers.ctrl && (i.key_pressed(egui::Key::Equals) || i.key_pressed(egui::Key::Plus)), i.modifiers.ctrl && i.key_pressed(egui::Key::Minus))
        });
        let (shift_t, zoom_in, zoom_out) = if self.embedded.is_some() { (false, false, false) } else { (shift_t, zoom_in, zoom_out) };
        if shift_t {
            new = Some(self.default_profile.clone());
        }
        if zoom_in || zoom_out {
            self.font = (self.font + if zoom_in { 1.0 } else { -1.0 }).clamp(9.0, 28.0);
            self.persist();
        }
        if let Some(i) = close {
            self.tabs.remove(i);
            self.active = self.active.min(self.tabs.len().saturating_sub(1));
            if self.tabs.is_empty() {
                self.error = Some(crate::i18n::t("Không có terminal nào đang mở. Bấm + để mở.").into());
            }
        }
        if let Some(id) = new {
            let cwd = self.tabs.get(self.active).map(|t| t.cwd.clone()).unwrap_or_else(Self::home);
            self.new_tab(ctx, &id, cwd);
        }
        if let Some((cmd, label)) = launch {
            self.launch_agent(ctx, cmd, label);
        }
    }

    /// Runs an agent CLI in a new tab through PowerShell, which stays open when the agent exits.
    fn launch_agent(&mut self, ctx: &egui::Context, cmd: &str, label: &str) {
        let cwd = self.tabs.get(self.active).map(|t| t.cwd.clone()).unwrap_or_else(Self::home);
        let shell = self.profiles.iter().find(|p| p.id == "pwsh").map(|p| p.exe.clone()).unwrap_or_else(|| "powershell.exe".into());
        let p = Profile { id: "agent", name: label.to_string(), exe: shell, args: vec!["-NoLogo".into(), "-NoExit".into(), "-Command".into(), cmd.to_string()] };
        self.spawn_profile(ctx, p, cwd);
    }
}

/// A small pill button with a coloured dot, for the agent quick-launch row.
fn agent_btn(ui: &mut egui::Ui, p: &Palette, label: &str, dot: Color32) -> egui::Response {
    let font = egui::FontId::new(12.0, crate::theme::semibold());
    let tw = ui.fonts_mut(|f| f.layout_no_wrap(label.to_string(), font.clone(), p.fg).size().x);
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(tw + 34.0, 26.0), egui::Sense::click());
    let (h, d) = crate::kit::anim(ui, &resp);
    let r = rect.shrink2(egui::vec2(1.0, 1.0)).translate(egui::vec2(0.0, d));
    let fill = crate::kit::mix(p.panel, dot, 0.10 * h + 0.04 * d);
    let stroke = crate::kit::mix(p.border, dot, 0.55 * h);
    ui.painter().rect(r, 7.0, fill, egui::Stroke::new(1.0, stroke), egui::StrokeKind::Inside);
    let icon = agent_icon(label);
    crate::icons::paint(ui, egui::Rect::from_center_size(egui::pos2(r.left() + 14.0, r.center().y), egui::vec2(14.0 + h, 14.0 + h)), icon, 15.0, dot);
    ui.painter().text(egui::pos2(r.left() + 25.0, r.center().y), egui::Align2::LEFT_CENTER, label, font, crate::kit::mix(p.fg2, p.fg, h));
    resp
}

/// Sends keyboard input to the shell.
fn keyboard(ui: &egui::Ui, t: &mut Session, ctx: &egui::Context) {
    let events = ui.input(|i| i.events.clone());
    let app = t.parser.lock().unwrap().screen().application_cursor();
    for e in events {
        match e {
            egui::Event::Text(s) => {
                t.sel = None;
                scroll_to_bottom(t);
                t.send(s.as_bytes());
            }
            egui::Event::Paste(s) => {
                scroll_to_bottom(t);
                t.paste(&s);
            }
            egui::Event::Copy => match t.selected_text() {
                Some(s) => {
                    ctx.copy_text(s);
                    t.sel = None;
                }
                None => t.send(b"\x03"),
            },
            egui::Event::Cut => t.send(b"\x18"),
            egui::Event::Key { key, pressed: true, modifiers: m, .. } => {
                use egui::Key as K;
                // Ctrl+Shift+C / V: always copy / paste.
                if m.ctrl && m.shift && key == K::C {
                    if let Some(s) = t.selected_text() {
                        ctx.copy_text(s);
                    }
                    continue;
                }
                if m.ctrl && m.shift && key == K::V {
                    ctx.send_viewport_cmd(egui::ViewportCommand::RequestPaste);
                    continue;
                }
                if m.shift && matches!(key, K::PageUp | K::PageDown) {
                    let mut p = t.parser.lock().unwrap();
                    let page = p.screen().size().0.get() as i32 - 1;
                    let cur = p.screen().scrollback() as i32;
                    p.screen_mut().set_scrollback((cur + if key == K::PageUp { page } else { -page }).max(0) as usize);
                    continue;
                }
                let arrow = |c: char| if app { format!("\x1bO{c}") } else { format!("\x1b[{c}") };
                let modded = |c: char| {
                    let n = 1 + u8::from(m.shift) + 2 * u8::from(m.alt) + 4 * u8::from(m.ctrl);
                    if n > 1 { Some(format!("\x1b[1;{n}{c}")) } else { None }
                };
                let seq: Option<String> = match key {
                    K::Enter => Some("\r".into()),
                    K::Tab => Some(if m.shift { "\x1b[Z".into() } else { "\t".into() }),
                    K::Backspace => Some(if m.ctrl { "\x08".into() } else if m.alt { "\x1b\x7f".into() } else { "\x7f".into() }),
                    K::Escape => Some("\x1b".into()),
                    K::ArrowUp => Some(modded('A').unwrap_or_else(|| arrow('A'))),
                    K::ArrowDown => Some(modded('B').unwrap_or_else(|| arrow('B'))),
                    K::ArrowRight => Some(modded('C').unwrap_or_else(|| arrow('C'))),
                    K::ArrowLeft => Some(modded('D').unwrap_or_else(|| arrow('D'))),
                    K::Home => Some(modded('H').unwrap_or_else(|| arrow('H'))),
                    K::End => Some(modded('F').unwrap_or_else(|| arrow('F'))),
                    K::PageUp => Some("\x1b[5~".into()),
                    K::PageDown => Some("\x1b[6~".into()),
                    K::Insert => Some("\x1b[2~".into()),
                    K::Delete => Some("\x1b[3~".into()),
                    K::F1 => Some("\x1bOP".into()),
                    K::F2 => Some("\x1bOQ".into()),
                    K::F3 => Some("\x1bOR".into()),
                    K::F4 => Some("\x1bOS".into()),
                    K::F5 => Some("\x1b[15~".into()),
                    K::F6 => Some("\x1b[17~".into()),
                    K::F7 => Some("\x1b[18~".into()),
                    K::F8 => Some("\x1b[19~".into()),
                    K::F9 => Some("\x1b[20~".into()),
                    K::F10 => Some("\x1b[21~".into()),
                    K::F11 => Some("\x1b[23~".into()),
                    K::F12 => Some("\x1b[24~".into()),
                    // Ctrl+letter; C, V and X arrive as Copy / Paste / Cut events instead.
                    k if m.ctrl && !m.shift && !matches!(k, K::C | K::V | K::X) => {
                        let name = k.name();
                        let ch = name.chars().next().filter(|_| name.len() == 1);
                        match ch {
                            Some(c) if c.is_ascii_alphabetic() => Some(((c.to_ascii_uppercase() as u8 - b'A' + 1) as char).to_string()),
                            _ if k == K::Space => Some("\0".into()),
                            _ if k == K::OpenBracket => Some("\x1b".into()),
                            _ if k == K::Backslash => Some("\x1c".into()),
                            _ if k == K::CloseBracket => Some("\x1d".into()),
                            _ => None,
                        }
                    }
                    // Alt+letter: ESC prefix (readline word moves etc.).
                    k if m.alt && !m.ctrl => {
                        let name = k.name();
                        name.chars().next().filter(|c| name.len() == 1 && c.is_ascii_alphanumeric()).map(|c| format!("\x1b{}", if m.shift { c } else { c.to_ascii_lowercase() }))
                    }
                    _ => None,
                };
                if let Some(s) = seq {
                    t.sel = None;
                    scroll_to_bottom(t);
                    t.send(s.as_bytes());
                }
            }
            _ => {}
        }
    }
}

fn scroll_to_bottom(t: &Session) {
    let mut p = t.parser.lock().unwrap();
    if p.screen().scrollback() > 0 {
        p.screen_mut().set_scrollback(0);
    }
}

fn term_bg(p: &Palette) -> Color32 {
    if p.dark {
        p.bg
    } else {
        Color32::from_rgb(0xfb, 0xfb, 0xfc)
    }
}

/// The 16 ANSI colors (VS Code's terminal themes).
fn ansi_colors(dark: bool) -> [Color32; 16] {
    let h = |v: u32| Color32::from_rgb((v >> 16) as u8, (v >> 8) as u8, v as u8);
    let d = [0x000000, 0xcd3131, 0x0dbc79, 0xe5e510, 0x2472c8, 0xbc3fbc, 0x11a8cd, 0xe5e5e5, 0x666666, 0xf14c4c, 0x23d18b, 0xf5f543, 0x3b8eea, 0xd670d6, 0x29b8db, 0xffffff];
    let l = [0x000000, 0xcd3131, 0x00bc00, 0x949800, 0x0451a5, 0xbc05bc, 0x0598bc, 0x555555, 0x666666, 0xcd3131, 0x14ce14, 0xb5ba00, 0x0451a5, 0xbc05bc, 0x0598bc, 0xa5a5a5];
    let src = if dark { d } else { l };
    std::array::from_fn(|i| h(src[i]))
}

fn color(c: vt100::Color, ansi: &[Color32; 16], default: Color32, bold: bool) -> Color32 {
    match c {
        vt100::Color::Default => default,
        vt100::Color::Idx(i) if i < 16 => ansi[if bold && i < 8 { i as usize + 8 } else { i as usize }],
        vt100::Color::Idx(i) if i < 232 => {
            let i = i - 16;
            let v = |x: u8| if x == 0 { 0 } else { 55 + x * 40 };
            Color32::from_rgb(v(i / 36), v((i / 6) % 6), v(i % 6))
        }
        vt100::Color::Idx(i) => {
            let g = 8 + (i - 232) * 10;
            Color32::from_rgb(g, g, g)
        }
        vt100::Color::Rgb(r, g, b) => Color32::from_rgb(r, g, b),
    }
}

/// Paints the visible grid: backgrounds first, then runs of text with the same style.
#[allow(clippy::too_many_arguments)]
fn draw_grid(ui: &egui::Ui, s: &vt100::Screen, area: egui::Rect, cw: f32, rh: f32, font: &egui::FontId, ansi: [Color32; 16], fg0: Color32, bg0: Color32, sel: Option<((u16, u16), (u16, u16))>, sel_bg: Color32) {
    let painter = ui.painter_at(area.expand(8.0));
    let (rows, cols) = s.size();
    let (rows, cols) = (rows.get(), cols.get());
    let in_sel = |r: u16, c: u16| sel.is_some_and(|(a, b)| (r, c) >= a && (r, c) <= b);
    for r in 0..rows {
        let y = area.top() + r as f32 * rh;
        let mut run = String::new();
        let mut run_x = 0.0;
        let mut run_fmt: Option<(Color32, bool, bool)> = None;
        let flush = |run: &mut String, x: f32, fmt: Option<(Color32, bool, bool)>| {
            if let Some((c, italic, underline)) = fmt {
                if !run.trim().is_empty() {
                    let mut job = egui::text::LayoutJob::single_section(std::mem::take(run), egui::TextFormat { font_id: font.clone(), color: c, italics: italic, underline: if underline { egui::Stroke::new(1.0, c) } else { egui::Stroke::NONE }, ..Default::default() });
                    job.wrap.max_width = f32::INFINITY;
                    let g = painter.layout_job(job);
                    painter.galley(egui::pos2(x, y), g, c);
                }
            }
            run.clear();
        };
        let mut c = 0;
        while c < cols {
            let Some(cell) = s.cell(r, c) else { break };
            if cell.is_wide_continuation() {
                c += 1;
                continue;
            }
            let width = if cell.is_wide() { 2 } else { 1 };
            let bold = cell.bold();
            let mut fg = color(cell.fgcolor(), &ansi, fg0, bold);
            let mut bg = color(cell.bgcolor(), &ansi, bg0, false);
            if cell.inverse() {
                std::mem::swap(&mut fg, &mut bg);
            }
            if cell.dim() {
                fg = fg.gamma_multiply(0.6);
            }
            let x = area.left() + c as f32 * cw;
            if in_sel(r, c) {
                bg = sel_bg;
            }
            if bg != bg0 {
                painter.rect_filled(egui::Rect::from_min_size(egui::pos2(x, y), egui::vec2(cw * width as f32 + 0.5, rh)), 0.0, bg);
            }
            let text = cell.contents();
            let fmt = (fg, cell.italic(), cell.underline());
            // Wide glyphs are drawn on their own so the grid stays aligned.
            if width == 2 || run_fmt != Some(fmt) {
                flush(&mut run, run_x, run_fmt);
                run_x = x;
                run_fmt = Some(fmt);
            }
            if text.is_empty() {
                run.push(' ');
            } else {
                run.push_str(text);
            }
            if width == 2 {
                flush(&mut run, run_x, run_fmt);
                run_fmt = None;
                run_x = x + cw * 2.0;
            }
            c += width;
        }
        flush(&mut run, run_x, run_fmt);
    }
}

/// How many lines of scrollback the screen holds right now.
fn max_scrollback(p: &mut vt100::Parser<Cb>) -> usize {
    let cur = p.screen().scrollback();
    p.screen_mut().set_scrollback(usize::MAX);
    let max = p.screen().scrollback();
    p.screen_mut().set_scrollback(cur);
    max
}

/// Line number (0 = oldest line kept) of the top row shown now.
fn line_of_top(s: &vt100::Screen) -> usize {
    // The caller holds the lock; vt100 has no direct getter for the scrollback length, so it is
    // cached per frame by `reveal`/`all_lines`.
    TOTAL_SB.load(Ordering::Relaxed).saturating_sub(s.scrollback())
}

static TOTAL_SB: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// All lines: the scrollback (oldest first) then the screen, as plain text.
fn all_lines(p: &mut vt100::Parser<Cb>) -> Vec<String> {
    let cur = p.screen().scrollback();
    let max = max_scrollback(p);
    TOTAL_SB.store(max, Ordering::Relaxed);
    let (rows, cols) = p.screen().size();
    let rows = rows.get() as usize;
    let mut out = Vec::with_capacity(max + rows);
    let mut sb = max;
    loop {
        p.screen_mut().set_scrollback(sb);
        let first = max - sb;
        for (r, line) in p.screen().rows(0, cols.get()).enumerate() {
            if first + r == out.len() {
                out.push(line);
            }
        }
        if sb == 0 {
            break;
        }
        sb = sb.saturating_sub(rows);
    }
    p.screen_mut().set_scrollback(cur);
    out
}

/// Scrolls so line `i` is in view, a third from the top.
fn reveal(p: &mut vt100::Parser<Cb>, i: usize) {
    let max = max_scrollback(p);
    TOTAL_SB.store(max, Ordering::Relaxed);
    let rows = p.screen().size().0.get() as usize;
    let top = i.saturating_sub(rows / 3);
    p.screen_mut().set_scrollback(max.saturating_sub(top).min(max));
}

fn agent_icon(label: &str) -> &'static str {
    match label {
        "Claude" => "ai-claude",
        "Codex" => "ai-codex",
        "Gemini" => "ai-gemini",
        "Copilot" => "ai-copilot",
        _ => "ai-agent",
    }
}

fn agent_rgb(label: &str) -> Color32 {
    AGENTS.iter().find(|a| a.1 == label).map(|a| Color32::from_rgb(a.2[0], a.2[1], a.2[2])).unwrap_or(Color32::GRAY)
}
