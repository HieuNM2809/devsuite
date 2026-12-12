//! Calendar: Google Calendar, Tasks and Keep. Google renders these pages only in a browser engine
//! (a native port would need Google API keys), so this tab, and only this tab, hosts one WebView2
//! child window. It is created when the tab is first opened, hidden when you leave, and freed
//! after a few minutes hidden. Sign-ins are kept in its own profile folder.
//!
//! The webview is a native window on top of egui: egui cannot draw over it, and the screenshot
//! switch (DEVSUITE_NATIVE_SHOT) reads only egui's own frame. So egui draws every state itself
//! (loading, errors, the screenshot placeholder) while the webview is hidden, and the webview is
//! shown only when its page has loaded, the tab was drawn this pass and no egui menu, dialog or
//! panel is over it (checked at the end of each pass, see `end_pass`).
//!
//! While the page has the keyboard, egui sees no keys. The app's own shortcuts (Ctrl+1..9, Ctrl+K,
//! Ctrl+Tab, F1…) are taken from WebView2's AcceleratorKeyPressed event and handed to egui at the
//! start of the next pass (`begin_pass`); every other key stays with the page. Ctrl+= / Ctrl+- /
//! Ctrl+0 zoom the page, from either side, and the zoom is remembered.

use crate::theme::Palette;
use eframe::egui::{self, RichText};
use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use wry::{dpi, NewWindowResponse, PageLoadEvent, Rect, WebContext, WebView, WebViewBuilder};

const PAGES: [(&str, &str); 3] = [
    ("Calendar", "https://calendar.google.com/calendar/u/0/r"),
    ("Tasks", "https://tasks.google.com/tasks/"),
    ("Keep", "https://keep.google.com/"),
];
/// A hidden webview is freed after this long.
const FREE_AFTER: Duration = Duration::from_secs(180);
/// Past this, the loading state offers Retry and the browser.
const SLOW: Duration = Duration::from_secs(8);
/// Past this without a finished load the page is shown anyway: it may be usable.
const REVEAL_AFTER: Duration = Duration::from_secs(20);
/// How long a loaded page waits for the error-page check before it is shown.
const PROBE_WAIT: Duration = Duration::from_millis(1500);
/// Tells WebView2's own error page (chrome-error://) from a real page, and whether we are offline.
const PROBE_JS: &str = "location.protocol + '|' + navigator.onLine";
// Results of the check.
const PENDING: u8 = 0;
const OK: u8 = 1;
const FAILED: u8 = 2;
const OFFLINE: u8 = 3;

/// What the webview's callbacks report. They run on this thread, from the message loop.
#[derive(Default)]
struct Nav {
    busy: Cell<bool>,
    /// Finished loads so far: `ui` checks each new one.
    done: Cell<u64>,
    url: RefCell<String>,
    /// Links that asked for a new window, for `ui` to open in the browser.
    popups: RefCell<Vec<String>>,
    /// The page's zoom factor, as WebView2 last reported it (Ctrl+wheel changes it too).
    zoom: Cell<f64>,
    /// The page has the keyboard: hiding it must hand the keyboard back to the app.
    focused: Cell<bool>,
}

/// The webview and what the end-of-pass hook needs to show or hide it.
struct Live {
    view: WebView,
    nav: Rc<Nav>,
    /// The area in points (for the overlap test) and the physical bounds last applied.
    rect: Cell<egui::Rect>,
    phys: Cell<(i32, i32, u32, u32)>,
    /// The pass in which the tab was last drawn.
    drawn: Cell<u64>,
    /// The page may be seen: loaded, and not an error page.
    ready: Cell<bool>,
    shown: Cell<bool>,
    /// Hidden since the tab was left; freed after `FREE_AFTER`.
    left: Cell<Option<Instant>>,
}

thread_local! {
    /// The webview, for the end-of-pass hook: a `WebView` is not `Send`, the hook must be.
    static LIVE: RefCell<Weak<Live>> = RefCell::new(Weak::new());
    /// App shortcuts pressed in the page, for `begin_pass` to hand to egui.
    static FORWARD: RefCell<Vec<(egui::Key, egui::Modifiers)>> = const { RefCell::new(Vec::new()) };
}

/// The last chosen page and the page zoom, kept across restarts.
#[derive(serde::Serialize, serde::Deserialize)]
struct Saved {
    #[serde(default)]
    page: String,
    #[serde(default = "one")]
    zoom: f64,
}

impl Default for Saved {
    fn default() -> Self {
        Self { page: String::new(), zoom: 1.0 }
    }
}

fn one() -> f64 {
    1.0
}

/// What a key pressed in the page does instead of reaching it.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Shortcut {
    /// An app shortcut: handed to egui as this key press.
    App(egui::Key, egui::Modifiers),
    Zoom(Zoom),
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Zoom {
    In,
    Out,
    Reset,
}

/// The zoom steps of Ctrl+= / Ctrl+- (Chrome's, so they feel the same as in the browser).
const ZOOMS: [f64; 15] = [0.25, 0.33, 0.5, 0.67, 0.75, 0.8, 0.9, 1.0, 1.1, 1.25, 1.5, 1.75, 2.0, 2.5, 3.0];

// Windows virtual-key codes used below.
const VK_TAB: u32 = 0x09;
const VK_0: u32 = 0x30;
const VK_9: u32 = 0x39;
const VK_K: u32 = 0x4B;
const VK_L: u32 = 0x4C;
const VK_N: u32 = 0x4E;
const VK_NUMPAD0: u32 = 0x60;
const VK_ADD: u32 = 0x6B;
const VK_SUBTRACT: u32 = 0x6D;
const VK_F1: u32 = 0x70;
const VK_OEM_PLUS: u32 = 0xBB;
const VK_OEM_MINUS: u32 = 0xBD;
const VK_OEM_2: u32 = 0xBF;

/// egui's modifiers for these keys, as egui-winit reports them on Windows (Ctrl is also Command).
fn mods(ctrl: bool, shift: bool, alt: bool) -> egui::Modifiers {
    egui::Modifiers { alt, ctrl, shift, mac_cmd: false, command: ctrl }
}

/// The keys the page gives up: the app shortcuts handled in `main.rs` (tools, command palette,
/// shortcut sheet, notifications, lock) and the page zoom. Anything else, including AltGr
/// (Ctrl+Alt) characters, stays with the page.
fn shortcut_for(vk: u32, ctrl: bool, shift: bool, alt: bool) -> Option<Shortcut> {
    use egui::Key;
    let app = |k: Key| Some(Shortcut::App(k, mods(ctrl, shift, alt)));
    if alt {
        // Ctrl+Alt+L locks the app; other Ctrl+Alt keys may be AltGr characters.
        return if ctrl && !shift && vk == VK_L { app(Key::L) } else { None };
    }
    if !ctrl {
        return if !shift && vk == VK_F1 { app(Key::F1) } else { None };
    }
    match (vk, shift) {
        (VK_OEM_PLUS | VK_ADD, _) => Some(Shortcut::Zoom(Zoom::In)),
        (VK_OEM_MINUS | VK_SUBTRACT, false) => Some(Shortcut::Zoom(Zoom::Out)),
        (VK_0 | VK_NUMPAD0, false) => Some(Shortcut::Zoom(Zoom::Reset)),
        (VK_TAB, _) => app(Key::Tab),
        (0x31..=VK_9, false) => app([Key::Num1, Key::Num2, Key::Num3, Key::Num4, Key::Num5, Key::Num6, Key::Num7, Key::Num8, Key::Num9][(vk - 0x31) as usize]),
        (VK_K, false) => app(Key::K),
        (VK_N, true) => app(Key::N),
        (VK_OEM_2, true) => app(Key::Slash),
        _ => None,
    }
}

/// The next zoom factor from `cur` (which may be off the steps, after Ctrl+wheel).
fn zoom_step(cur: f64, z: Zoom) -> f64 {
    const EPS: f64 = 0.005;
    match z {
        Zoom::Reset => 1.0,
        Zoom::In => ZOOMS.iter().copied().find(|s| *s > cur + EPS).unwrap_or(ZOOMS[ZOOMS.len() - 1]),
        Zoom::Out => ZOOMS.iter().rev().copied().find(|s| *s < cur - EPS).unwrap_or(ZOOMS[0]),
    }
}

/// A saved zoom, kept to what WebView2 accepts and to something readable.
fn sane_zoom(z: f64) -> f64 {
    if z.is_finite() { z.clamp(ZOOMS[0], ZOOMS[ZOOMS.len() - 1]) } else { 1.0 }
}

/// The part of `rect` the webview may cover while toasts show in `toast`: all of it when they do
/// not meet, the part above them when that keeps at least half the page, else nothing (hidden).
fn clip_for_toast(rect: egui::Rect, toast: Option<egui::Rect>) -> Option<egui::Rect> {
    let Some(t) = toast.filter(|t| t.intersects(rect)) else { return Some(rect) };
    let top = t.top() - 8.0;
    (top - rect.top() >= rect.height() / 2.0).then(|| egui::Rect::from_min_max(rect.min, egui::pos2(rect.right(), top)))
}

/// "110%".
fn zoom_label(z: f64) -> String {
    format!("{}%", (z * 100.0).round() as i64)
}

fn saved_path() -> std::path::PathBuf {
    devsuite_server::default_data_dir().join("native-calendar.json")
}

pub struct Calendar {
    page: usize,
    /// The page zoom last saved.
    zoom: f64,
    web_ctx: WebContext,
    live: Option<Rc<Live>>,
    nav: Rc<Nav>,
    probe: Arc<AtomicU8>,
    /// The `Nav::done` count last checked, and when that check was sent.
    probed: u64,
    probe_at: Option<Instant>,
    /// When the current first load began (creation or Retry).
    opened: Instant,
    /// The first page has loaded (or took too long): the webview may be shown.
    ready: bool,
    /// The loading state was drawn once: building the webview blocks this thread for a moment.
    armed: bool,
    /// The webview could not be created; tried again only on Retry.
    error: Option<String>,
    /// Screenshot run: the webview would not be in the picture, draw a placeholder instead.
    shot: bool,
}

impl Calendar {
    pub fn new() -> Self {
        let dir = devsuite_server::default_data_dir().join("native-webview");
        let saved: Saved = std::fs::read_to_string(saved_path()).ok().and_then(|t| serde_json::from_str(t.trim_start_matches('\u{feff}')).ok()).unwrap_or_default();
        let page = PAGES.iter().position(|(l, _)| l.eq_ignore_ascii_case(&saved.page)).unwrap_or(0);
        Self {
            page,
            zoom: sane_zoom(saved.zoom),
            web_ctx: WebContext::new(Some(dir)),
            live: None,
            nav: Rc::default(),
            probe: Arc::default(),
            probed: 0,
            probe_at: None,
            opened: Instant::now(),
            ready: false,
            armed: false,
            error: None,
            shot: std::env::var_os("DEVSUITE_NATIVE_SHOT").is_some(),
        }
    }

    /// Called when another tab is shown.
    pub fn hide(&mut self) {
        if let Some(l) = &self.live {
            l.drawn.set(0);
            if l.shown.replace(false) {
                set_hidden(l);
            }
            if l.left.get().is_none() {
                l.left.set(Some(Instant::now()));
            }
        }
    }

    /// Called every frame: frees the webview once it has been hidden long enough.
    pub fn tick(&mut self, ctx: &egui::Context) {
        let Some(t) = self.live.as_ref().and_then(|l| l.left.get()) else { return };
        if t.elapsed() >= FREE_AFTER {
            self.live = None;
            self.ready = false;
            self.armed = false;
        } else {
            ctx.request_repaint_after(FREE_AFTER - t.elapsed() + Duration::from_millis(50));
        }
    }

    fn save(&self) {
        if self.shot {
            return;
        }
        if let Ok(t) = serde_json::to_string_pretty(&Saved { page: PAGES[self.page].0.to_string(), zoom: self.zoom }) {
            let _ = std::fs::create_dir_all(devsuite_server::default_data_dir());
            let _ = std::fs::write(saved_path(), t);
        }
    }

    /// The page to open in the browser: the one shown, unless it is Google's sign-in.
    fn browser_url(&self) -> String {
        let home = PAGES[self.page].1.to_string();
        match self.live.as_ref().map(|l| l.view.url()) {
            Some(Ok(u)) if u.starts_with("https://") && !u.contains("accounts.google.com") => u,
            _ => home,
        }
    }

    /// Loads `url` as a first load again: hidden behind the loading state until it is checked.
    fn restart(&mut self, url: &str) {
        self.ready = false;
        self.opened = Instant::now();
        self.probe.store(PENDING, Ordering::Relaxed);
        self.probe_at = None;
        self.probed = self.nav.done.get();
        self.nav.busy.set(true);
        if let Some(l) = &self.live {
            l.ready.set(false);
            let _ = l.view.load_url(url);
        }
    }

    fn build(&mut self, frame: &eframe::Frame, ctx: &egui::Context, rect: egui::Rect, phys: (i32, i32, u32, u32)) -> wry::Result<Rc<Live>> {
        let nav = Rc::new(Nav::default());
        nav.busy.set(true);
        nav.zoom.set(self.zoom);
        let (n1, c1) = (nav.clone(), ctx.clone());
        let (n2, c2) = (nav.clone(), ctx.clone());
        let view = WebViewBuilder::new_with_web_context(&mut self.web_ctx)
            .with_url(PAGES[self.page].1)
            .with_bounds(bounds(phys))
            // Hidden until its page has loaded: a new WebView2 is a white page meanwhile.
            .with_visible(false)
            // The keyboard stays with egui (app shortcuts); a click in the page moves it there.
            .with_focused(false)
            .with_on_page_load_handler(move |ev, url| {
                match ev {
                    PageLoadEvent::Started => n1.busy.set(true),
                    PageLoadEvent::Finished => {
                        n1.busy.set(false);
                        n1.done.set(n1.done.get() + 1);
                        *n1.url.borrow_mut() = url;
                    }
                }
                c1.request_repaint();
            })
            // Links that want a new window (Meet, Drive, attachments) go to the browser; without a
            // handler WebView2 would drop them.
            .with_new_window_req_handler(move |url, _| {
                if url.starts_with("https://") || url.starts_with("http://") {
                    n2.popups.borrow_mut().push(url);
                    c2.request_repaint();
                }
                NewWindowResponse::Deny
            })
            .build_as_child(frame)?;
        if (self.zoom - 1.0).abs() > 1e-3 {
            let _ = view.zoom(self.zoom);
        }
        #[cfg(windows)]
        win::attach(&view, &nav, ctx);
        self.nav = nav.clone();
        self.probed = 0;
        self.probe_at = None;
        self.probe.store(PENDING, Ordering::Relaxed);
        self.ready = false;
        let live = Rc::new(Live { view, nav, rect: Cell::new(rect), phys: Cell::new(phys), drawn: Cell::new(0), ready: Cell::new(false), shown: Cell::new(false), left: Cell::new(None) });
        LIVE.with(|l| *l.borrow_mut() = Rc::downgrade(&live));
        Ok(live)
    }

    pub fn ui(&mut self, ui: &mut egui::Ui, p: &Palette, frame: &eframe::Frame) {
        let ctx = ui.ctx().clone();
        hook(&ctx);
        let mut go: Option<usize> = None;
        // R, F5 or Ctrl+R reload while egui has the keyboard (a click in the page takes it).
        let mut reload = !ctx.text_edit_focused() && ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::R) || i.consume_key(egui::Modifiers::NONE, egui::Key::F5) || i.consume_key(egui::Modifiers::NONE, egui::Key::R));
        let mut open = false;
        let busy = self.ready && self.live.is_some() && self.nav.busy.get();
        let signin = self.ready && self.live.is_some() && self.nav.url.borrow().contains("accounts.google.com");
        // The page zoom, from Ctrl+= / Ctrl+- / Ctrl+0 or Ctrl+wheel: remembered.
        if self.live.is_some() {
            let z = sane_zoom(self.nav.zoom.get());
            if (z - self.zoom).abs() > 1e-3 {
                self.zoom = z;
                self.save();
            }
        }
        let mut zoom_reset = false;
        crate::kit::app_header(ui, p, "calendar", crate::i18n::t("Lịch"), egui::Color32::from_rgb(0x1e, 0x88, 0xe5), |ui| {
            {
                let mut page = self.page;
                let items: Vec<(usize, &str)> = PAGES.iter().enumerate().map(|(i, (l, _))| (i, *l)).collect();
                if crate::kit::seg(ui, p, &mut page, &items) {
                    go = Some(page);
                }
                // Kept the width of the spinner, so the row does not shift while pages load.
                let (r, _) = ui.allocate_exact_size(egui::vec2(18.0, 18.0), egui::Sense::hover());
                if busy {
                    ui.put(r, egui::Spinner::new().size(14.0).color(p.accent));
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    if crate::kit::btn(ui, p, "external", crate::i18n::t("Mở trong trình duyệt")).clicked() {
                        open = true;
                    }
                    let home = crate::kit::btn(ui, p, "home", crate::i18n::t("Trang chủ"));
                    tip(&home, crate::i18n::t("Về trang đầu"));
                    if home.clicked() {
                        go = Some(self.page);
                    }
                    // Labelled like its neighbours, so its icon and height match theirs.
                    let r = crate::kit::btn(ui, p, "refresh", crate::i18n::t("Tải lại"));
                    tip(&r, crate::i18n::t("Phím tắt: R hoặc F5"));
                    if r.clicked() {
                        reload = true;
                    }
                    if (self.zoom - 1.0).abs() > 1e-3 {
                        let z = crate::kit::btn(ui, p, "", &zoom_label(self.zoom));
                        tip(&z, crate::i18n::t("Thu phóng trang. Bấm hoặc Ctrl+0 để về 100%"));
                        if z.clicked() {
                            zoom_reset = true;
                        }
                    }
                    if signin {
                        ui.add_space(6.0);
                        ui.add(egui::Label::new(RichText::new(crate::i18n::t("Đăng nhập Google ở khung bên dưới; phiên được lưu riêng cho DevSuite.")).color(p.fg2)).truncate());
                    }
                });
            }
        });
        // Keep the header's bottom line clear of the webview.
        ui.add_space(1.0);
        if zoom_reset {
            if let Some(l) = &self.live {
                set_zoom(l, 1.0);
            } else {
                self.zoom = 1.0;
                self.save();
            }
        }
        if open {
            ctx.open_url(egui::OpenUrl::new_tab(self.browser_url()));
        }
        for u in self.nav.popups.take() {
            ctx.open_url(egui::OpenUrl::new_tab(u));
        }
        let failed = self.probe.load(Ordering::Relaxed) >= FAILED;
        if let Some(i) = go {
            if i != self.page {
                self.page = i;
                self.save();
            }
        }
        if go.is_some() || reload {
            if self.error.is_some() {
                self.error = None;
                self.armed = false;
            } else if self.live.is_some() {
                if failed || !self.ready {
                    self.restart(PAGES[self.page].1);
                } else if let Some(l) = &self.live {
                    self.nav.busy.set(true);
                    let _ = if go.is_some() { l.view.load_url(PAGES[self.page].1) } else { l.view.reload() };
                }
            }
        }

        let rect = ui.available_rect_before_wrap();
        let mut area = ui.new_child(egui::UiBuilder::new().max_rect(rect).layout(egui::Layout::top_down(egui::Align::Min)));
        ui.allocate_rect(rect, egui::Sense::hover());
        let phys = phys_rect(rect, ctx.pixels_per_point());
        let name = format!("Google {}", PAGES[self.page].0);

        if self.shot {
            crate::kit::empty_state(&mut area, p, "calendar", crate::i18n::t("Nội dung web không có trong ảnh chụp"), crate::i18n::t("Google Calendar, Tasks và Keep hiện trong một cửa sổ WebView2 riêng mà ảnh chụp thử nghiệm không chụp được."), |_| {});
            return;
        }
        if self.live.is_none() && self.error.is_none() {
            if !self.armed {
                // Paint the loading state first: the build below blocks for a moment.
                self.armed = true;
                self.opened = Instant::now();
                crate::kit::loading(&mut area, p, &crate::i18n::tf(format!("Đang mở {name}…")));
                ctx.request_repaint();
                return;
            }
            match self.build(frame, &ctx, rect, phys) {
                Ok(l) => self.live = Some(l),
                Err(e) => self.error = Some(crate::i18n::tf(format!("Không khởi động được WebView2: {e}"))),
            }
        }
        if let Some(e) = self.error.clone() {
            let (mut retry, mut open) = (false, false);
            crate::kit::empty_state(&mut area, p, "alert", crate::i18n::t("Không hiện được trang web"), &e, |ui| {
                ui.label(RichText::new(crate::i18n::t("Cài Microsoft Edge WebView2 Runtime rồi bấm Thử lại, hoặc mở trong trình duyệt.")).color(p.fg2));
                ui.add_space(12.0);
                (retry, open) = actions(ui, p);
            });
            if retry {
                self.error = None;
                self.armed = false;
                ctx.request_repaint();
            }
            if open {
                ctx.open_url(egui::OpenUrl::new_tab(PAGES[self.page].1));
            }
            return;
        }
        let Some(live) = self.live.clone() else { return };

        // Check each finished load for WebView2's error page.
        let done = self.nav.done.get();
        if done != self.probed {
            self.probed = done;
            self.probe_at = Some(Instant::now());
            self.probe.store(PENDING, Ordering::Relaxed);
            let (flag, c) = (self.probe.clone(), ctx.clone());
            let sent = live.view.evaluate_script_with_callback(PROBE_JS, move |r| {
                let v = if !r.contains("chrome-error") { OK } else if r.contains("false") { OFFLINE } else { FAILED };
                flag.store(v, Ordering::Relaxed);
                c.request_repaint();
            });
            if sent.is_err() {
                self.probe.store(OK, Ordering::Relaxed);
            }
        }
        let probe = self.probe.load(Ordering::Relaxed);
        let failed = probe >= FAILED;
        if !self.ready {
            let checked = self.probe_at.is_some_and(|t| probe != PENDING || t.elapsed() >= PROBE_WAIT);
            if checked || self.opened.elapsed() >= REVEAL_AFTER {
                self.ready = true;
            } else if self.probe_at.is_some() {
                ctx.request_repaint_after(Duration::from_millis(100));
            }
        }

        // The bounds are applied in `end_pass`, once this pass's toasts are known.
        live.rect.set(rect);
        live.drawn.set(ctx.cumulative_pass_nr());
        live.left.set(None);
        live.ready.set(self.ready && !failed);

        let (mut retry, mut open) = (false, false);
        if failed {
            let help = if probe == OFFLINE { crate::i18n::t("Không có kết nối mạng.") } else { crate::i18n::t("Không kết nối được tới Google. Kiểm tra mạng, proxy hoặc tường lửa.") };
            crate::kit::empty_state(&mut area, p, "alert", crate::i18n::tf(format!("Không tải được {name}")), help, |ui| (retry, open) = actions(ui, p));
        } else if !self.ready {
            crate::kit::loading(&mut area, p, &crate::i18n::tf(format!("Đang mở {name}…")));
            if self.opened.elapsed() >= SLOW {
                area.add_space(14.0);
                area.vertical_centered(|ui| {
                    ui.label(RichText::new(crate::i18n::t("Trang tải lâu hơn bình thường. Kiểm tra mạng, hoặc mở trong trình duyệt.")).color(p.fg2));
                    ui.add_space(10.0);
                    (retry, open) = actions(ui, p);
                });
            }
        }
        if retry {
            self.restart(PAGES[self.page].1);
        }
        if open {
            ctx.open_url(egui::OpenUrl::new_tab(self.browser_url()));
        }
    }
}

/// Registers the end-of-pass hook, once.
fn hook(ctx: &egui::Context) {
    static ON: AtomicBool = AtomicBool::new(false);
    if !ON.swap(true, Ordering::Relaxed) {
        ctx.on_begin_pass("calendar-keys", Arc::new(|ui: &mut egui::Ui| begin_pass(ui.ctx())));
        ctx.on_end_pass("calendar-webview", Arc::new(|ui: &mut egui::Ui| end_pass(ui.ctx())));
    }
}

/// Before the app reads its shortcuts: hands it the ones pressed in the page, as if pressed in
/// egui. While the tab is on screen and egui has the keyboard, Ctrl+= / Ctrl+- / Ctrl+0 zoom the
/// page instead of the app (so here Ctrl+0 is not the tenth tool).
fn begin_pass(ctx: &egui::Context) {
    if ctx.viewport_id() != egui::ViewportId::ROOT {
        return;
    }
    let keys = FORWARD.with(|f| f.take());
    if !keys.is_empty() {
        ctx.input_mut(|i| {
            for (key, modifiers) in keys {
                i.modifiers = i.modifiers | modifiers;
                i.events.push(egui::Event::Key { key, physical_key: Some(key), pressed: true, repeat: false, modifiers });
            }
        });
    }
    let Some(live) = LIVE.with(|l| l.borrow().upgrade()) else { return };
    if live.drawn.get() + 1 != ctx.cumulative_pass_nr() || ctx.text_edit_focused() {
        return;
    }
    let ops = ctx.input_mut(|i| {
        let mut ops = Vec::new();
        i.events.retain(|e| {
            let egui::Event::Key { key, pressed: true, modifiers, .. } = e else { return true };
            if !modifiers.command || modifiers.alt {
                return true;
            }
            let op = match (key, modifiers.shift) {
                (egui::Key::Equals | egui::Key::Plus, _) => Zoom::In,
                (egui::Key::Minus, false) => Zoom::Out,
                (egui::Key::Num0, false) => Zoom::Reset,
                _ => return true,
            };
            ops.push(op);
            false
        });
        ops
    });
    for op in ops {
        set_zoom(&live, zoom_step(live.nav.zoom.get(), op));
    }
}

/// Sets the page zoom; `ui` saves it when it sees the change.
fn set_zoom(live: &Live, z: f64) {
    live.nav.zoom.set(z);
    let _ = live.view.zoom(z);
}

/// Hides the webview, handing the keyboard back to the app if the page had it (a hidden window
/// keeps the focus, and then no key would reach anything).
fn set_hidden(live: &Live) {
    let _ = live.view.set_visible(false);
    if live.nav.focused.replace(false) {
        let _ = live.view.focus_parent();
    }
}

/// Shows the webview only if the tab was drawn in this pass, its page is ready and no egui menu,
/// dialog or panel is over it. Hides it otherwise: a native child window covers whatever egui
/// draws there, even the lock screen, which does not draw the tools (nor call `hide`). Toasts
/// shorten it from below, or hide it when that would leave too little of the page.
fn end_pass(ctx: &egui::Context) {
    if ctx.viewport_id() != egui::ViewportId::ROOT {
        return;
    }
    let Some(live) = LIVE.with(|l| l.borrow().upgrade()) else { return };
    let drawn = live.drawn.get() == ctx.cumulative_pass_nr();
    if !drawn && live.left.get().is_none() {
        live.left.set(Some(Instant::now()));
    }
    let rect = live.rect.get();
    let covered = drawn && live.ready.get() && covered(ctx, rect);
    let toast = if drawn { crate::kit::toast_area(ctx) } else { None };
    let area = clip_for_toast(rect, toast);
    let show = drawn && live.ready.get() && !covered && area.is_some();
    if let Some(a) = area.filter(|_| drawn) {
        let phys = phys_rect(a, ctx.pixels_per_point());
        if live.phys.get() != phys {
            let _ = live.view.set_bounds(bounds(phys));
            live.phys.set(phys);
        }
    }
    if show != live.shown.get() {
        if show {
            let _ = live.view.set_visible(true);
        } else {
            set_hidden(&live);
        }
        live.shown.set(show);
    }
    if covered || toast.is_some() {
        // Shown again (full size) once the overlay or the toasts are gone.
        ctx.request_repaint_after(Duration::from_millis(100));
    }
}

/// An egui menu, dialog, panel or window over `rect`, this pass or the last. Tooltips and
/// toasts do not count: hiding the page for each of them would flicker.
fn covered(ctx: &egui::Context, rect: egui::Rect) -> bool {
    let layers = ctx.memory(|m| m.areas().visible_layer_ids());
    layers.into_iter().any(|l| matches!(l.order, egui::Order::Middle | egui::Order::Foreground) && egui::AreaState::load(ctx, l.id).is_some_and(|s| s.rect().intersects(rect)))
}

/// A tooltip beside the button: one below it would fall under the webview.
fn tip(resp: &egui::Response, text: &str) {
    let mut t = egui::Tooltip::for_enabled(resp);
    t.popup = t.popup.align(egui::RectAlign::LEFT);
    let _ = t.show(|ui| ui.label(text));
}

/// Retry and "Open in browser", centred. Returns (retry, open).
fn actions(ui: &mut egui::Ui, p: &Palette) -> (bool, bool) {
    let (retry, open) = (crate::i18n::t("Thử lại"), crate::i18n::t("Mở trong trình duyệt"));
    let font = egui::FontId::proportional(13.0);
    // kit::btn is its text plus 46 px (icon, gap, padding).
    let w: f32 = [retry, open].iter().map(|s| ui.fonts_mut(|f| f.layout_no_wrap(s.to_string(), font.clone(), p.fg).size().x) + 46.0).sum::<f32>() + 8.0;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        ui.add_space(((ui.available_width() - w) / 2.0).max(0.0));
        let r = crate::kit::btn(ui, p, "refresh", retry).clicked();
        let o = crate::kit::btn(ui, p, "external", open).clicked();
        (r, o)
    })
    .inner
}

/// `rect` in physical pixels of the window's client area. The edges are rounded, not the size,
/// so the webview meets the toolbar without a gap at any scale; recomputed every frame, so a
/// move to a monitor with another DPI or a zoom change also moves the webview.
fn phys_rect(rect: egui::Rect, ppp: f32) -> (i32, i32, u32, u32) {
    let (x0, y0) = ((rect.min.x * ppp).round() as i32, (rect.min.y * ppp).round() as i32);
    let (x1, y1) = ((rect.max.x * ppp).round() as i32, (rect.max.y * ppp).round() as i32);
    (x0, y0, (x1 - x0).max(0) as u32, (y1 - y0).max(0) as u32)
}

fn bounds((x, y, w, h): (i32, i32, u32, u32)) -> Rect {
    Rect { position: dpi::Position::Physical(dpi::PhysicalPosition::new(x, y)), size: dpi::Size::Physical(dpi::PhysicalSize::new(w, h)) }
}

/// WebView2 events wry does not expose: keys the page gives back, zoom and focus changes. All
/// of them run on this (the UI) thread, from the message loop.
#[cfg(windows)]
mod win {
    use super::{shortcut_for, zoom_step, Nav, Shortcut, FORWARD};
    use eframe::egui;
    use std::rc::Rc;
    use webview2_com::Microsoft::Web::WebView2::Win32::{COREWEBVIEW2_KEY_EVENT_KIND, COREWEBVIEW2_KEY_EVENT_KIND_KEY_DOWN, COREWEBVIEW2_KEY_EVENT_KIND_SYSTEM_KEY_DOWN, COREWEBVIEW2_PHYSICAL_KEY_STATUS};
    use webview2_com::{AcceleratorKeyPressedEventHandler, FocusChangedEventHandler, ZoomFactorChangedEventHandler};
    use windows::Win32::UI::Input::KeyboardAndMouse::{GetKeyState, VK_CONTROL, VK_MENU, VK_SHIFT};
    use wry::WebViewExtWindows;

    fn down(vk: windows::Win32::UI::Input::KeyboardAndMouse::VIRTUAL_KEY) -> bool {
        // SAFETY: reads this thread's keyboard state, which WebView2 keeps in step for this event.
        unsafe { GetKeyState(vk.0 as i32) < 0 }
    }

    pub(super) fn attach(view: &wry::WebView, nav: &Rc<Nav>, ctx: &egui::Context) {
        let controller = view.controller();
        let mut token = 0i64;
        let (n, c) = (nav.clone(), ctx.clone());
        let keys = AcceleratorKeyPressedEventHandler::create(Box::new(move |controller, args| {
            let Some(args) = args else { return Ok(()) };
            let mut kind = COREWEBVIEW2_KEY_EVENT_KIND::default();
            let mut vk = 0u32;
            let mut status = COREWEBVIEW2_PHYSICAL_KEY_STATUS::default();
            // SAFETY: out-pointers to locals, on the thread that owns the webview.
            unsafe {
                args.KeyEventKind(&mut kind)?;
                if kind != COREWEBVIEW2_KEY_EVENT_KIND_KEY_DOWN && kind != COREWEBVIEW2_KEY_EVENT_KIND_SYSTEM_KEY_DOWN {
                    return Ok(());
                }
                args.VirtualKey(&mut vk)?;
                args.PhysicalKeyStatus(&mut status)?;
            }
            let Some(s) = shortcut_for(vk, down(VK_CONTROL), down(VK_SHIFT), down(VK_MENU)) else { return Ok(()) };
            // SAFETY: as above.
            unsafe { args.SetHandled(true)? };
            match s {
                // A held key repeats: the app takes one press.
                Shortcut::App(key, mods) => {
                    if !status.WasKeyDown.as_bool() {
                        FORWARD.with(|f| f.borrow_mut().push((key, mods)));
                    }
                }
                Shortcut::Zoom(z) => {
                    let next = zoom_step(n.zoom.get(), z);
                    n.zoom.set(next);
                    if let Some(controller) = controller {
                        // SAFETY: the controller this event came from.
                        unsafe { controller.SetZoomFactor(next)? };
                    }
                }
            }
            c.request_repaint();
            Ok(())
        }));
        let (n, c) = (nav.clone(), ctx.clone());
        let zoom = ZoomFactorChangedEventHandler::create(Box::new(move |controller, _| {
            let mut z = 1.0f64;
            if let Some(controller) = controller {
                // SAFETY: out-pointer to a local.
                if unsafe { controller.ZoomFactor(&mut z) }.is_ok() {
                    n.zoom.set(z);
                    c.request_repaint();
                }
            }
            Ok(())
        }));
        let n = nav.clone();
        let got = FocusChangedEventHandler::create(Box::new(move |_, _| {
            n.focused.set(true);
            Ok(())
        }));
        let n = nav.clone();
        let lost = FocusChangedEventHandler::create(Box::new(move |_, _| {
            n.focused.set(false);
            Ok(())
        }));
        // SAFETY: COM calls on the controller wry created, on its own thread. The handlers live as
        // long as the controller (it holds them); failures only lose the feature.
        unsafe {
            let _ = controller.add_AcceleratorKeyPressed(&keys, &mut token);
            let _ = controller.add_ZoomFactorChanged(&zoom, &mut token);
            let _ = controller.add_GotFocus(&got, &mut token);
            let _ = controller.add_LostFocus(&lost, &mut token);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::Key;

    const CTRL: (bool, bool, bool) = (true, false, false);

    fn sc(vk: u32, (c, s, a): (bool, bool, bool)) -> Option<Shortcut> {
        shortcut_for(vk, c, s, a)
    }

    #[test]
    fn tools_palette_and_tabs_go_to_the_app() {
        let ctrl = mods(true, false, false);
        assert_eq!(sc(0x31, CTRL), Some(Shortcut::App(Key::Num1, ctrl)));
        assert_eq!(sc(0x35, CTRL), Some(Shortcut::App(Key::Num5, ctrl)));
        assert_eq!(sc(0x39, CTRL), Some(Shortcut::App(Key::Num9, ctrl)));
        assert_eq!(sc(VK_K, CTRL), Some(Shortcut::App(Key::K, ctrl)));
        assert_eq!(sc(VK_TAB, CTRL), Some(Shortcut::App(Key::Tab, ctrl)));
        assert_eq!(sc(VK_TAB, (true, true, false)), Some(Shortcut::App(Key::Tab, mods(true, true, false))));
        assert_eq!(sc(VK_F1, (false, false, false)), Some(Shortcut::App(Key::F1, egui::Modifiers::NONE)));
        assert_eq!(sc(VK_N, (true, true, false)), Some(Shortcut::App(Key::N, mods(true, true, false))));
        assert_eq!(sc(VK_OEM_2, (true, true, false)), Some(Shortcut::App(Key::Slash, mods(true, true, false))));
        assert_eq!(sc(VK_L, (true, false, true)), Some(Shortcut::App(Key::L, mods(true, false, true))));
    }

    #[test]
    fn forwarded_keys_match_the_apps_checks() {
        // main.rs: consume_key(CTRL, …) / consume_key(CTRL | ALT, L) / i.modifiers.ctrl.
        let Some(Shortcut::App(_, m)) = sc(VK_K, CTRL) else { panic!() };
        assert!(m.ctrl && m.command && m.matches_logically(egui::Modifiers::CTRL));
        let Some(Shortcut::App(_, m)) = sc(VK_L, (true, false, true)) else { panic!() };
        assert!(m.matches_logically(egui::Modifiers::CTRL | egui::Modifiers::ALT));
    }

    #[test]
    fn zoom_keys() {
        for vk in [VK_OEM_PLUS, VK_ADD] {
            assert_eq!(sc(vk, CTRL), Some(Shortcut::Zoom(Zoom::In)));
        }
        assert_eq!(sc(VK_OEM_PLUS, (true, true, false)), Some(Shortcut::Zoom(Zoom::In)));
        for vk in [VK_OEM_MINUS, VK_SUBTRACT] {
            assert_eq!(sc(vk, CTRL), Some(Shortcut::Zoom(Zoom::Out)));
        }
        for vk in [VK_0, VK_NUMPAD0] {
            assert_eq!(sc(vk, CTRL), Some(Shortcut::Zoom(Zoom::Reset)));
        }
    }

    #[test]
    fn other_keys_stay_with_the_page() {
        // Plain typing, the page's own Ctrl shortcuts, AltGr characters, F-keys but F1.
        assert_eq!(sc(VK_K, (false, false, false)), None);
        assert_eq!(sc(0x31, (false, false, false)), None);
        assert_eq!(sc(0x43, CTRL), None); // Ctrl+C
        assert_eq!(sc(0x56, CTRL), None); // Ctrl+V
        assert_eq!(sc(0x5A, CTRL), None); // Ctrl+Z
        assert_eq!(sc(0x46, CTRL), None); // Ctrl+F
        assert_eq!(sc(0x31, (true, true, false)), None); // Ctrl+Shift+1
        assert_eq!(sc(VK_K, (true, true, false)), None);
        assert_eq!(sc(0x45, (true, false, true)), None); // AltGr+E (€)
        assert_eq!(sc(VK_L, (true, true, true)), None);
        assert_eq!(sc(VK_F1, (true, false, false)), None);
        assert_eq!(sc(VK_F1, (false, true, false)), None);
        assert_eq!(sc(0x74, (false, false, false)), None); // F5: the page reloads itself
        assert_eq!(sc(VK_TAB, (false, false, false)), None);
        assert_eq!(sc(VK_TAB, (false, true, false)), None);
        assert_eq!(sc(VK_OEM_MINUS, (true, true, false)), None);
        assert_eq!(sc(VK_0, (true, true, false)), None);
    }

    #[test]
    fn zoom_steps() {
        assert_eq!(zoom_step(1.0, Zoom::In), 1.1);
        assert_eq!(zoom_step(1.0, Zoom::Out), 0.9);
        assert_eq!(zoom_step(1.73, Zoom::Reset), 1.0);
        // Off the steps (Ctrl+wheel): to the next step each way.
        assert_eq!(zoom_step(1.04, Zoom::In), 1.1);
        assert_eq!(zoom_step(1.04, Zoom::Out), 1.0);
        assert_eq!(zoom_step(0.6666, Zoom::In), 0.75);
        // Ends stay put.
        assert_eq!(zoom_step(3.0, Zoom::In), 3.0);
        assert_eq!(zoom_step(0.25, Zoom::Out), 0.25);
        let mut z = 1.0;
        for _ in 0..30 {
            z = zoom_step(z, Zoom::In);
        }
        assert_eq!(z, 3.0);
    }

    #[test]
    fn saved_zoom() {
        assert_eq!(sane_zoom(1.25), 1.25);
        assert_eq!(sane_zoom(9.0), 3.0);
        assert_eq!(sane_zoom(0.0), 0.25);
        assert_eq!(sane_zoom(f64::NAN), 1.0);
        let s: Saved = serde_json::from_str(r#"{"page":"Tasks"}"#).unwrap();
        assert_eq!((s.page.as_str(), s.zoom), ("Tasks", 1.0));
        let s: Saved = serde_json::from_str(r#"{"page":"Keep","zoom":1.5}"#).unwrap();
        assert_eq!(s.zoom, 1.5);
        assert_eq!(zoom_label(1.1), "110%");
        assert_eq!(zoom_label(0.67), "67%");
    }

    #[test]
    fn toasts_shorten_or_hide_the_page() {
        let page = egui::Rect::from_min_max(egui::pos2(60.0, 50.0), egui::pos2(1200.0, 850.0));
        assert_eq!(clip_for_toast(page, None), Some(page));
        // Elsewhere (another monitor area, or above the page): untouched.
        let away = egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(40.0, 40.0));
        assert_eq!(clip_for_toast(page, Some(away)), Some(page));
        // One toast at the bottom right: the page ends 8 pt above it.
        let low = egui::Rect::from_min_max(egui::pos2(780.0, 780.0), egui::pos2(1184.0, 830.0));
        assert_eq!(clip_for_toast(page, Some(low)), Some(egui::Rect::from_min_max(page.min, egui::pos2(1200.0, 772.0))));
        // A stack reaching past the middle: hidden.
        let tall = egui::Rect::from_min_max(egui::pos2(780.0, 300.0), egui::pos2(1184.0, 830.0));
        assert_eq!(clip_for_toast(page, Some(tall)), None);
    }

    #[test]
    fn phys_rect_rounds_edges() {
        assert_eq!(phys_rect(egui::Rect::from_min_max(egui::pos2(10.2, 20.6), egui::pos2(100.4, 200.5)), 1.5), (15, 31, 136, 270));
    }
}
