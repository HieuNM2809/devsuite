//! Calendar: Google Calendar, Tasks and Keep. Google renders these pages only in a browser engine
//! (a native port would need Google API keys), so this tab, and only this tab, hosts one WebView2
//! child window. It is created when the tab is first opened, hidden when you leave, and freed
//! after a few minutes hidden. Sign-ins are kept in its own profile folder.

use crate::theme::Palette;
use eframe::egui::{self, RichText};
use std::time::{Duration, Instant};
use wry::{dpi, Rect, WebContext, WebView, WebViewBuilder};

const PAGES: [(&str, &str); 3] = [
    ("Calendar", "https://calendar.google.com/calendar/u/0/r"),
    ("Tasks", "https://tasks.google.com/tasks/"),
    ("Keep", "https://keep.google.com/"),
];
/// A hidden webview is freed after this long.
const FREE_AFTER: Duration = Duration::from_secs(180);

pub struct Calendar {
    page: usize,
    web_ctx: WebContext,
    view: Option<WebView>,
    last: Option<egui::Rect>,
    hidden_since: Option<Instant>,
    error: Option<String>,
}

impl Calendar {
    pub fn new() -> Self {
        let dir = devsuite_server::default_data_dir().join("native-webview");
        Self { page: 0, web_ctx: WebContext::new(Some(dir)), view: None, last: None, hidden_since: None, error: None }
    }

    /// Called when another tab is shown.
    pub fn hide(&mut self) {
        if let Some(v) = &self.view {
            if self.hidden_since.is_none() {
                let _ = v.set_visible(false);
                self.hidden_since = Some(Instant::now());
                self.last = None;
            }
        }
    }

    /// Called every frame: frees the webview once it has been hidden long enough.
    pub fn tick(&mut self, ctx: &egui::Context) {
        if let Some(t) = self.hidden_since {
            if t.elapsed() >= FREE_AFTER {
                self.view = None;
                self.hidden_since = None;
            } else {
                ctx.request_repaint_after(FREE_AFTER - t.elapsed() + Duration::from_millis(50));
            }
        }
    }

    pub fn ui(&mut self, ui: &mut egui::Ui, p: &Palette, frame: &eframe::Frame) {
        let mut go: Option<usize> = None;
        let mut reload = false;
        egui::Frame::new().fill(p.bg).inner_margin(egui::Margin::symmetric(12, 8)).show(ui, |ui| {
            ui.horizontal(|ui| {
                let labels: Vec<&str> = PAGES.iter().map(|(l, _)| *l).collect();
                if let Some(i) = crate::kit::segmented(ui, p, "calendar-pages", self.page, &labels) {
                    go = Some(i);
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    if crate::kit::btn(ui, p, "external", crate::i18n::t("Mở trong trình duyệt")).clicked() {
                        let _ = std::process::Command::new("explorer.exe").arg(PAGES[self.page].1).spawn();
                    }
                    if crate::kit::btn(ui, p, "home", crate::i18n::t("Trang chủ")).on_hover_text(crate::i18n::t("Về trang đầu")).clicked() {
                        go = Some(self.page);
                    }
                    if crate::kit::btn(ui, p, "refresh", "").on_hover_text(crate::i18n::t("Tải lại")).clicked() {
                        reload = true;
                    }
                });
            });
        });
        let rect = ui.available_rect_before_wrap();
        ui.allocate_rect(rect, egui::Sense::hover());
        let ppp = ui.ctx().pixels_per_point();
        let bounds = Rect {
            position: dpi::Position::Physical(dpi::PhysicalPosition::new((rect.min.x * ppp).round() as i32, (rect.min.y * ppp).round() as i32)),
            size: dpi::Size::Physical(dpi::PhysicalSize::new((rect.width() * ppp).round() as u32, (rect.height() * ppp).round() as u32)),
        };
        if self.view.is_none() {
            let built = WebViewBuilder::new_with_web_context(&mut self.web_ctx).with_url(PAGES[self.page].1).with_bounds(bounds).build_as_child(frame);
            match built {
                Ok(v) => {
                    self.view = Some(v);
                    self.error = None;
                    self.last = Some(rect);
                }
                Err(e) => self.error = Some(crate::i18n::tf(format!("Không khởi động được WebView2: {e}"))),
            }
        }
        let Some(view) = &self.view else {
            ui.label(RichText::new(self.error.clone().unwrap_or_default()).color(p.fg2));
            return;
        };
        if self.hidden_since.take().is_some() {
            let _ = view.set_visible(true);
        }
        if self.last != Some(rect) {
            let _ = view.set_bounds(bounds);
            self.last = Some(rect);
        }
        if let Some(i) = go {
            self.page = i;
            let _ = view.load_url(PAGES[i].1);
        }
        if reload {
            let _ = view.reload();
        }
    }
}
