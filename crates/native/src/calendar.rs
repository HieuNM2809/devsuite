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
}

/// The webview and what the end-of-pass hook needs to show or hide it.
struct Live {
    view: WebView,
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
}

/// The last chosen page, kept across restarts.
#[derive(serde::Serialize, serde::Deserialize, Default)]
struct Saved {
    #[serde(default)]
    page: String,
}

fn saved_path() -> std::path::PathBuf {
    devsuite_server::default_data_dir().join("native-calendar.json")
}

pub struct Calendar {
    page: usize,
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
                let _ = l.view.set_visible(false);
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
        if let Ok(t) = serde_json::to_string_pretty(&Saved { page: PAGES[self.page].0.to_string() }) {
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
        self.nav = nav;
        self.probed = 0;
        self.probe_at = None;
        self.probe.store(PENDING, Ordering::Relaxed);
        self.ready = false;
        let live = Rc::new(Live { view, rect: Cell::new(rect), phys: Cell::new(phys), drawn: Cell::new(0), ready: Cell::new(false), shown: Cell::new(false), left: Cell::new(None) });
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
        egui::Frame::new().fill(p.bg).inner_margin(egui::Margin::symmetric(12, 8)).show(ui, |ui| {
            ui.horizontal(|ui| {
                let labels: Vec<&str> = PAGES.iter().map(|(l, _)| *l).collect();
                if let Some(i) = crate::kit::segmented(ui, p, "calendar-pages", self.page, &labels) {
                    go = Some(i);
                }
                if busy {
                    ui.add_space(4.0);
                    ui.add(egui::Spinner::new().size(14.0).color(p.accent));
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
                    if signin {
                        ui.add_space(6.0);
                        ui.add(egui::Label::new(RichText::new(crate::i18n::t("Đăng nhập Google ở khung bên dưới; phiên được lưu riêng cho DevSuite.")).color(p.fg2)).truncate());
                    }
                });
            });
        });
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

        if live.phys.get() != phys {
            let _ = live.view.set_bounds(bounds(phys));
            live.phys.set(phys);
        }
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
        ctx.on_end_pass("calendar-webview", Arc::new(|ui: &mut egui::Ui| end_pass(ui.ctx())));
    }
}

/// Shows the webview only if the tab was drawn in this pass, its page is ready and no egui menu,
/// dialog or panel is over it. Hides it otherwise: a native child window covers whatever egui
/// draws there, even the lock screen, which does not draw the tools (nor call `hide`).
fn end_pass(ctx: &egui::Context) {
    if ctx.viewport_id() != egui::ViewportId::ROOT {
        return;
    }
    let Some(live) = LIVE.with(|l| l.borrow().upgrade()) else { return };
    let drawn = live.drawn.get() == ctx.cumulative_pass_nr();
    if !drawn && live.left.get().is_none() {
        live.left.set(Some(Instant::now()));
    }
    let covered = drawn && live.ready.get() && covered(ctx, live.rect.get());
    let show = drawn && live.ready.get() && !covered;
    if show != live.shown.get() {
        let _ = live.view.set_visible(show);
        live.shown.set(show);
    }
    if covered {
        // Shown again once the overlay is gone (it counts as visible for one more pass).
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
