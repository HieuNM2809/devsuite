//! Mermaid, native: editor on the left, diagram on the right. Drawn entirely in Rust:
//! mermaid-rs-renderer turns the text into SVG, resvg turns the SVG into pixels, egui shows them.
//! No browser, no JavaScript. Rendering runs on a worker thread; the last good diagram stays
//! visible while the text has an error.

use crate::theme::Palette;
use eframe::egui::{self, Color32, RichText};
use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

const TEMPLATES: [(&str, &str); 12] = [
    ("Flowchart", "flowchart LR\n    A[Người dùng] -->|HTTP| B(API Gateway)\n    B --> C{Đã đăng nhập?}\n    C -->|Có| D[Service]\n    C -->|Không| E[Trang login]\n    D --> F[(Database)]\n"),
    ("Sequence", "sequenceDiagram\n    autonumber\n    actor U as Người dùng\n    participant W as Web\n    participant A as API\n    participant D as DB\n    U->>W: Bấm \"Đặt hàng\"\n    W->>A: POST /orders\n    A->>D: INSERT order\n    D-->>A: id = 42\n    A-->>W: 201 Created\n    W-->>U: Hiện mã đơn #42\n"),
    ("Class", "classDiagram\n    class Order {\n      +int id\n      +Date createdAt\n      +total() decimal\n    }\n    class OrderItem {\n      +int qty\n      +decimal price\n    }\n    Order \"1\" *-- \"many\" OrderItem\n    Customer \"1\" --> \"many\" Order\n"),
    ("State", "stateDiagram-v2\n    [*] --> Draft\n    Draft --> Review: submit\n    Review --> Approved: approve\n    Review --> Draft: request changes\n    Approved --> Merged: merge\n    Merged --> [*]\n"),
    ("ER", "erDiagram\n    CUSTOMER ||--o{ ORDER : places\n    ORDER ||--|{ ORDER_ITEM : contains\n    PRODUCT ||--o{ ORDER_ITEM : \"ordered in\"\n    CUSTOMER {\n      int id PK\n      string name\n      string email\n    }\n    ORDER {\n      int id PK\n      int customer_id FK\n      date created_at\n    }\n"),
    ("Gantt", "gantt\n    title Kế hoạch phát hành\n    dateFormat YYYY-MM-DD\n    section Phát triển\n    Thiết kế        :a1, 2026-01-05, 7d\n    Code            :a2, after a1, 14d\n    section Kiểm thử\n    Review code     :b1, after a2, 3d\n    QA              :b2, after b1, 5d\n    section Phát hành\n    Deploy          :milestone, after b2, 0d\n"),
    ("Pie", "pie title Thời gian trong tuần\n    \"Code\" : 45\n    \"Review\" : 20\n    \"Họp\" : 15\n    \"Debug\" : 20\n"),
    ("Mindmap", "mindmap\n  root((DevSuite))\n    Database\n      MySQL\n      PostgreSQL\n      Elasticsearch\n    API\n    Code\n    Git\n      Review\n      Blame\n    Linux Admin\n"),
    ("Git graph", "gitGraph\n    commit\n    branch feature\n    checkout feature\n    commit\n    commit\n    checkout main\n    merge feature\n    commit\n"),
    ("Timeline", "timeline\n    title Lịch sử dự án\n    2024 : Ý tưởng\n    2025 : Bản beta : Người dùng đầu tiên\n    2026 : Phát hành 1.0\n"),
    ("Architecture", "flowchart TB\n    subgraph Client\n      UI[Web UI]\n    end\n    subgraph Server\n      API[Axum API] --> GIT[git engine]\n      API --> DB[(SQLite)]\n    end\n    UI -- WebSocket --> API\n"),
    ("Journey", "journey\n    title Mua hàng online\n    section Tìm\n      Tìm sản phẩm: 4: Khách\n      Xem đánh giá: 3: Khách\n    section Mua\n      Thanh toán: 2: Khách, Hệ thống\n      Nhận hàng: 5: Khách\n"),
];

#[derive(serde::Serialize, serde::Deserialize, Default)]
struct Saved {
    code: String,
    path: Option<PathBuf>,
    #[serde(default)]
    split: Option<f32>,
}

fn saved_path() -> PathBuf {
    devsuite_server::default_data_dir().join("native-mermaid.json")
}

/// System fonts, loaded once (the first load takes ~100 ms).
fn fontdb() -> Arc<usvg::fontdb::Database> {
    static DB: OnceLock<Arc<usvg::fontdb::Database>> = OnceLock::new();
    DB.get_or_init(|| {
        let mut db = usvg::fontdb::Database::new();
        db.load_system_fonts();
        db.set_sans_serif_family("Segoe UI");
        Arc::new(db)
    })
    .clone()
}

struct Job {
    seq: u64,
    /// Ok((svg, image, natural size)) or the error text.
    result: Result<(String, egui::ColorImage, egui::Vec2), String>,
}

#[derive(Clone, Copy, PartialEq)]
struct Look {
    dark: bool,
    bg: [u8; 3],
}

impl Look {
    fn rgba(self) -> Option<[u8; 4]> {
        Some([self.bg[0], self.bg[1], self.bg[2], 255])
    }
}

fn theme(look: Look) -> mermaid_rs_renderer::Theme {
    let dark = look.dark;
    let mut t = if dark { mermaid_rs_renderer::Theme::dark() } else { mermaid_rs_renderer::Theme::modern() };
    t.font_family = "Segoe UI, sans-serif".into();
    t.background = format!("#{:02x}{:02x}{:02x}", look.bg[0], look.bg[1], look.bg[2]);
    t
}

fn to_svg(code: &str, look: Look) -> Result<String, String> {
    let opts = mermaid_rs_renderer::RenderOptions { theme: theme(look), layout: Default::default() };
    // The parser can panic on odd input; keep that inside this job.
    let code = code.to_string();
    std::panic::catch_unwind(move || mermaid_rs_renderer::render_with_options(&code, opts))
        .map_err(|_| "The diagram could not be drawn (renderer error)".to_string())?
        .map_err(|e| format!("{e:#}"))
}

/// SVG to pixels at `scale` (1.0 = natural size), with the diagram's background.
fn raster(svg: &str, scale: f32, bg: Option<[u8; 4]>) -> Result<(egui::ColorImage, egui::Vec2), String> {
    let (pm, n) = pixmap(svg, scale, bg)?;
    Ok((egui::ColorImage::from_rgba_premultiplied([pm.width() as usize, pm.height() as usize], pm.data()), n))
}

fn pixmap(svg: &str, scale: f32, bg: Option<[u8; 4]>) -> Result<(resvg::tiny_skia::Pixmap, egui::Vec2), String> {
    let mut opt = usvg::Options { font_family: "Segoe UI".into(), ..Default::default() };
    opt.fontdb = fontdb();
    let tree = usvg::Tree::from_str(svg, &opt).map_err(|e| e.to_string())?;
    let size = tree.size();
    // Keep the texture within GPU limits.
    let scale = scale.min(8000.0 / size.width().max(size.height()).max(1.0)).max(0.05);
    let (w, h) = ((size.width() * scale).ceil() as u32, (size.height() * scale).ceil() as u32);
    let mut pm = resvg::tiny_skia::Pixmap::new(w.max(1), h.max(1)).ok_or("diagram too large")?;
    if let Some([r, g, b, a]) = bg {
        pm.fill(resvg::tiny_skia::Color::from_rgba8(r, g, b, a));
    }
    resvg::render(&tree, resvg::tiny_skia::Transform::from_scale(scale, scale), &mut pm.as_mut());
    Ok((pm, egui::vec2(size.width(), size.height())))
}

pub struct Mermaid {
    code: String,
    path: Option<PathBuf>,
    dirty: bool,
    split: f32,
    /// Text changed at; rendering waits 250 ms after the last key.
    changed_at: Option<Instant>,
    seq: u64,
    rx: Option<Receiver<Job>>,
    svg: String,
    natural: egui::Vec2,
    tex: Option<egui::TextureHandle>,
    tex_scale: f32,
    error: Option<String>,
    zoom: f32,
    fit: bool,
    look: Option<Look>,
    status: Option<(String, bool)>,
    status_at: Option<Instant>,
    dialog: Option<Receiver<(&'static str, Option<PathBuf>)>>,
    pan: egui::Vec2,
}

impl Mermaid {
    pub fn new() -> Self {
        let s: Saved = std::fs::read_to_string(saved_path()).ok().and_then(|t| serde_json::from_str(t.trim_start_matches('\u{feff}')).ok()).unwrap_or_default();
        let code = if s.code.trim().is_empty() { TEMPLATES[0].1.to_string() } else { s.code };
        let code = std::env::var("DEVSUITE_NATIVE_MERMAID").ok().and_then(|n| TEMPLATES.iter().find(|(k, _)| k.eq_ignore_ascii_case(&n)).map(|(_, c)| c.to_string())).unwrap_or(code);
        Self {
            code,
            path: s.path,
            dirty: false,
            split: s.split.unwrap_or(0.4),
            changed_at: Some(Instant::now() - Duration::from_secs(1)),
            seq: 0,
            rx: None,
            svg: String::new(),
            natural: egui::Vec2::ZERO,
            tex: None,
            tex_scale: 1.0,
            error: None,
            zoom: 1.0,
            fit: true,
            look: None,
            status: None,
            status_at: None,
            dialog: None,
            pan: egui::Vec2::ZERO,
        }
    }

    fn persist(&self) {
        let s = Saved { code: self.code.clone(), path: self.path.clone(), split: Some(self.split) };
        if let Ok(t) = serde_json::to_string(&s) {
            let _ = std::fs::write(saved_path(), t);
        }
    }

    pub fn on_exit(&self) {
        self.persist();
    }

    /// Starts drawing the current text (and pixels at `scale`) on a worker thread.
    fn render(&mut self, ctx: &egui::Context, look: Look, scale: f32) {
        self.seq += 1;
        let seq = self.seq;
        let code = self.code.clone();
        let (tx, rx) = channel();
        self.rx = Some(rx);
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let result = to_svg(&code, look).and_then(|svg| {
                let bg = look.rgba();
                raster(&svg, scale, bg).map(|(img, n)| (svg, img, n))
            });
            let _ = tx.send(Job { seq, result });
            ctx.request_repaint();
        });
    }

    /// Re-rasterizes the current SVG at a new scale (zoom change), keeping the text as is.
    fn reraster(&mut self, ctx: &egui::Context, look: Look, scale: f32) {
        if self.svg.is_empty() {
            return;
        }
        self.seq += 1;
        let seq = self.seq;
        let svg = self.svg.clone();
        let (tx, rx) = channel();
        self.rx = Some(rx);
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let bg = look.rgba();
            let result = raster(&svg, scale, bg).map(|(img, n)| (svg, img, n));
            let _ = tx.send(Job { seq, result });
            ctx.request_repaint();
        });
        self.tex_scale = scale;
    }

    fn set_code(&mut self, code: &str, as_new: bool) {
        self.code = code.to_string();
        if as_new {
            self.path = None;
        }
        self.dirty = as_new;
        self.fit = true;
        self.pan = egui::Vec2::ZERO;
        self.changed_at = Some(Instant::now() - Duration::from_secs(1));
        self.persist();
    }

    fn ask(&mut self, kind: &'static str, name: String) {
        if self.dialog.is_some() {
            return;
        }
        let (tx, rx) = channel();
        self.dialog = Some(rx);
        let start = self.path.as_ref().and_then(|p| p.parent().map(|d| d.to_path_buf()));
        std::thread::spawn(move || {
            let mut d = rfd::FileDialog::new();
            if let Some(s) = start {
                d = d.set_directory(s);
            }
            let p = match kind {
                "open" => d.set_title("Open Mermaid file").add_filter("Mermaid", &["mmd", "mermaid", "md", "txt"]).add_filter("All files", &["*"]).pick_file(),
                "svg" => d.set_title("Export SVG").set_file_name(&name).add_filter("SVG", &["svg"]).save_file(),
                "png" => d.set_title("Export PNG").set_file_name(&name).add_filter("PNG", &["png"]).save_file(),
                _ => d.set_title("Save as").set_file_name(&name).add_filter("Mermaid", &["mmd"]).save_file(),
            };
            let _ = tx.send((kind, p));
        });
    }

    fn base_name(&self) -> String {
        self.path.as_ref().and_then(|p| p.file_stem()).map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "diagram".into())
    }

    fn save_to(&mut self, p: PathBuf) {
        match std::fs::write(&p, &self.code) {
            Ok(()) => {
                self.status = Some((format!("Saved {}", p.display()), false));
                self.path = Some(p);
                self.dirty = false;
                self.persist();
            }
            Err(e) => self.status = Some((format!("Could not save: {e}"), true)),
        }
    }

    fn dialog_done(&mut self, kind: &str, p: PathBuf, look: Look) {
        match kind {
            "open" => match std::fs::read_to_string(&p) {
                Ok(t) => {
                    self.set_code(&t, false);
                    self.path = Some(p);
                    self.dirty = false;
                    self.persist();
                }
                Err(e) => self.status = Some((format!("Could not open: {e}"), true)),
            },
            "svg" => {
                self.status = Some(match std::fs::write(&p, &self.svg) {
                    Ok(()) => (format!("Exported {}", p.display()), false),
                    Err(e) => (format!("Could not export: {e}"), true),
                })
            }
            "png" => {
                let r = pixmap(&self.svg, 2.0, look.rgba()).and_then(|(pm, _)| pm.save_png(&p).map_err(|e| e.to_string()));
                self.status = Some(match r {
                    Ok(()) => (format!("Exported {}", p.display()), false),
                    Err(e) => (format!("Could not export: {e}"), true),
                });
            }
            _ => self.save_to(p),
        }
    }

    pub fn ui(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let ctx = ui.ctx().clone();
        let ppp = ctx.pixels_per_point();
        let dark = p.dark;
        let look = Look { dark, bg: [p.bg.r(), p.bg.g(), p.bg.b()] };
        // Results from the worker.
        if let Some(j) = self.rx.as_ref().and_then(|r| r.try_recv().ok()) {
            if j.seq == self.seq {
                self.rx = None;
                match j.result {
                    Ok((svg, img, natural)) => {
                        self.svg = svg;
                        self.natural = natural;
                        self.tex = Some(ctx.load_texture("mermaid", img, egui::TextureOptions::LINEAR));
                        self.error = None;
                    }
                    Err(e) => self.error = Some(e),
                }
            }
        }
        if let Some((kind, path)) = self.dialog.as_ref().and_then(|r| r.try_recv().ok()) {
            self.dialog = None;
            if let Some(path) = path {
                self.dialog_done(kind, path, look);
            }
        }
        if self.look != Some(look) {
            self.look = Some(look);
            self.changed_at = Some(Instant::now() - Duration::from_secs(1));
        }
        if let Some(t) = self.changed_at {
            let wait = Duration::from_millis(250).saturating_sub(t.elapsed());
            if wait.is_zero() {
                self.changed_at = None;
                self.tex_scale = (self.zoom * ppp).clamp(0.25, 4.0);
                self.render(&ctx, look, self.tex_scale);
            } else {
                ctx.request_repaint_after(wait);
            }
        }
        if ui.input(|i| i.modifiers.ctrl && i.key_pressed(egui::Key::S)) {
            match self.path.clone() {
                Some(p) => self.save_to(p),
                None => self.ask("save", format!("{}.mmd", self.base_name())),
            }
        }

        // Toolbar
        egui::Frame::new().fill(p.panel).inner_margin(egui::Margin { left: 14, right: 12, top: 8, bottom: 8 }).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                ui.label(RichText::new("◇").size(18.0).color(p.accent));
                ui.label(RichText::new("Mermaid").strong().size(16.0).color(p.fg));
                let title = self.path.as_ref().and_then(|p| p.file_name()).map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "Untitled.mmd".into());
                let chip = egui::Frame::new().fill(p.bg2).stroke(egui::Stroke::new(1.0, p.border)).corner_radius(10).inner_margin(egui::Margin::symmetric(9, 2)).show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 4.0;
                        if self.dirty {
                            ui.label(RichText::new("●").size(9.0).color(Color32::from_rgb(0xd2, 0x99, 0x22)));
                        }
                        ui.label(RichText::new(title).size(12.5).color(p.fg2));
                    });
                });
                if let Some(pth) = &self.path {
                    chip.response.on_hover_text(pth.display().to_string());
                }
                ui.add_space(10.0);
                let mut pick = None;
                ui.menu_button(RichText::new("✨ Templates ▾"), |ui| {
                    ui.set_min_width(160.0);
                    for (k, c) in TEMPLATES {
                        if ui.button(k).clicked() {
                            pick = Some(c);
                            ui.close();
                        }
                    }
                });
                if let Some(c) = pick {
                    self.set_code(c, true);
                }
                ui.separator();
                if ui.button("🗋 New").clicked() {
                    self.set_code("flowchart TD\n    A[Bắt đầu] --> B[Kết thúc]\n", true);
                }
                if ui.button("🗁 Open…").clicked() {
                    self.ask("open", String::new());
                }
                if ui.button("💾 Save").on_hover_text("Ctrl+S").clicked() {
                    match self.path.clone() {
                        Some(p) => self.save_to(p),
                        None => self.ask("save", format!("{}.mmd", self.base_name())),
                    }
                }
                if ui.button("Save as…").clicked() {
                    self.ask("save", format!("{}.mmd", self.base_name()));
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let has = !self.svg.is_empty();
                    if ui.add_enabled(has, egui::Button::new(RichText::new("⬇ Export PNG").strong().color(Color32::WHITE)).fill(p.accent).corner_radius(6)).clicked() {
                        self.ask("png", format!("{}.png", self.base_name()));
                    }
                    if ui.add_enabled(has, egui::Button::new("Export SVG")).clicked() {
                        self.ask("svg", format!("{}.svg", self.base_name()));
                    }
                    if ui.add_enabled(has, egui::Button::new("🗐 Copy SVG")).clicked() {
                        ctx.copy_text(self.svg.clone());
                        self.status = Some(("SVG copied to the clipboard".into(), false));
                    }
                });
            });
        });
        let line = ui.cursor().min.y;
        ui.painter().hline(ui.max_rect().x_range(), line, egui::Stroke::new(1.0, p.border));

        // Editor | preview
        let avail = ui.available_rect_before_wrap();
        let ed_w = (avail.width() * self.split).round();
        let ed_rect = egui::Rect::from_min_size(avail.min, egui::vec2(ed_w, avail.height()));
        let split_rect = egui::Rect::from_min_size(egui::pos2(avail.min.x + ed_w - 3.0, avail.min.y), egui::vec2(7.0, avail.height()));
        let pv_rect = egui::Rect::from_min_max(egui::pos2(avail.min.x + ed_w + 1.0, avail.min.y), avail.max);
        ui.allocate_rect(avail, egui::Sense::hover());

        // Editor: line numbers + highlighted text, no wrapping.
        ui.painter().rect_filled(ed_rect, 0.0, p.bg);
        let mut ed = ui.new_child(egui::UiBuilder::new().max_rect(ed_rect));
        let font = egui::FontId::monospace(13.0);
        let row_h = ed.fonts_mut(|f| f.row_height(&font));
        let lines = self.code.lines().count().max(1) + usize::from(self.code.ends_with('\n'));
        let gutter_w = 14.0 + 8.0 * lines.to_string().len().max(2) as f32;
        egui::ScrollArea::both().id_salt("mm-code").auto_shrink(false).show(&mut ed, |ui| {
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = 0.0;
                let (g, _) = ui.allocate_exact_size(egui::vec2(gutter_w, (lines as f32 * row_h + 20.0).max(ed_rect.height())), egui::Sense::hover());
                ui.painter().rect_filled(g, 0.0, p.bg2);
                let mut layouter = |ui: &egui::Ui, buf: &dyn egui::TextBuffer, _wrap: f32| {
                    let mut job = mmd_job(buf.as_str(), p);
                    job.wrap.max_width = f32::INFINITY;
                    ui.fonts_mut(|f| f.layout_job(job))
                };
                let out = (
                    egui::TextEdit::multiline(&mut self.code)
                        .font(egui::TextStyle::Monospace)
                        .code_editor()
                        .frame(egui::Frame::NONE)
                        .margin(egui::Margin { left: 12, right: 12, top: 10, bottom: 10 })
                        .desired_width((ed_rect.width() - gutter_w - 14.0).max(100.0))
                        .min_size(egui::vec2(0.0, ed_rect.height()))
                        .lock_focus(true)
                        .layouter(&mut layouter)
                )
                    .show(ui);
                let cur_row = out.cursor_range.map(|c| out.galley.layout_from_cursor(c.primary).row);
                for (i, row) in out.galley.rows.iter().enumerate() {
                    let y = out.galley_pos.y + row.rect().center().y;
                    let c = if Some(i) == cur_row { p.fg } else { p.fg3 };
                    ui.painter().text(egui::pos2(g.max.x - 10.0, y), egui::Align2::RIGHT_CENTER, (i + 1).to_string(), egui::FontId::monospace(11.5), c);
                }
                if out.response.changed() {
                    self.dirty = true;
                    self.changed_at = Some(Instant::now());
                    self.persist();
                }
            });
        });

        // Splitter: 1 px line, wider grab area.
        let sr = ui.interact(split_rect, ui.make_persistent_id("mm-split"), egui::Sense::drag());
        let active = sr.hovered() || sr.dragged();
        ui.painter().vline(split_rect.center().x, split_rect.y_range(), egui::Stroke::new(if active { 2.0 } else { 1.0 }, if active { p.accent } else { p.border }));
        if active {
            ctx.set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
        }
        if let Some(pos) = sr.interact_pointer_pos().filter(|_| sr.dragged()) {
            self.split = ((pos.x - avail.min.x) / avail.width()).clamp(0.15, 0.8);
        }
        if sr.drag_stopped() {
            self.persist();
        }

        // Preview: dotted canvas, diagram on a card.
        let canvas = if dark { p.bg2 } else { p.panel };
        let painter = ui.painter_at(pv_rect);
        painter.rect_filled(pv_rect, 0.0, canvas);
        let dot = if dark { Color32::from_white_alpha(14) } else { Color32::from_black_alpha(22) };
        let step = 18.0;
        let ox = self.pan.x.rem_euclid(step);
        let oy = self.pan.y.rem_euclid(step);
        let mut y = pv_rect.min.y + oy;
        while y < pv_rect.max.y {
            let mut x = pv_rect.min.x + ox;
            while x < pv_rect.max.x {
                painter.circle_filled(egui::pos2(x, y), 1.0, dot);
                x += step;
            }
            y += step;
        }
        let resp = ui.interact(pv_rect, ui.make_persistent_id("mm-preview"), egui::Sense::click_and_drag());
        if self.fit && self.natural.x > 0.0 {
            self.zoom = ((pv_rect.width() - 80.0) / self.natural.x).min((pv_rect.height() - 110.0) / self.natural.y).clamp(0.1, 1.0);
        }
        if resp.hovered() {
            let (scroll, ctrl) = ui.input(|i| (i.smooth_scroll_delta, i.modifiers.ctrl));
            if ctrl && scroll.y != 0.0 {
                self.zoom = (self.zoom * (1.0 + scroll.y * 0.002)).clamp(0.1, 4.0);
                self.fit = false;
            } else if scroll != egui::Vec2::ZERO {
                self.pan += scroll;
            }
        }
        if resp.dragged() {
            self.pan += resp.drag_delta();
            ctx.set_cursor_icon(egui::CursorIcon::Grabbing);
        } else if resp.hovered() {
            ctx.set_cursor_icon(egui::CursorIcon::Grab);
        }
        if resp.double_clicked() {
            self.fit = true;
            self.pan = egui::Vec2::ZERO;
        }
        // Keep the pixels sharp at the current zoom.
        let want = (self.zoom * ppp).clamp(0.25, 4.0);
        if self.rx.is_none() && self.changed_at.is_none() && !(0.9..=1.12).contains(&(want / self.tex_scale)) {
            self.reraster(&ctx, look, want);
        }
        if let Some(tex) = &self.tex {
            let size = self.natural * self.zoom;
            let rect = egui::Rect::from_center_size(pv_rect.center() - egui::vec2(0.0, 16.0) + self.pan, size);
            let card = rect.expand(14.0);
            let shadow = egui::epaint::Shadow { offset: [0, 4], blur: 18, spread: 0, color: Color32::from_black_alpha(if dark { 90 } else { 28 }) };
            painter.add(shadow.as_shape(card, 10));
            let bg = p.bg;
            painter.rect(card, 10, bg, egui::Stroke::new(1.0, p.border), egui::StrokeKind::Inside);
            painter.image(tex.id(), rect, egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)), Color32::WHITE);
        } else if self.error.is_none() {
            painter.text(pv_rect.center(), egui::Align2::CENTER_CENTER, "Drawing…", egui::FontId::proportional(14.0), p.fg2);
        }

        // Floating zoom bar, bottom right.
        let zb = egui::Rect::from_min_size(pv_rect.right_bottom() - egui::vec2(262.0, 52.0), egui::vec2(248.0, 38.0));
        let mut zui = ui.new_child(egui::UiBuilder::new().max_rect(zb));
        egui::Frame::new()
            .fill(p.bg)
            .stroke(egui::Stroke::new(1.0, p.border))
            .corner_radius(19)
            .shadow(egui::epaint::Shadow { offset: [0, 2], blur: 10, spread: 0, color: Color32::from_black_alpha(if dark { 80 } else { 22 }) })
            .inner_margin(egui::Margin::symmetric(10, 4))
            .show(&mut zui, |ui| {
                ui.horizontal_centered(|ui| {
                    ui.spacing_mut().item_spacing.x = 2.0;
                    let flat = |t: &str| egui::Button::new(RichText::new(t).size(14.0)).frame(false).min_size(egui::vec2(28.0, 26.0));
                    if ui.add(flat("−")).on_hover_text("Zoom out (Ctrl+wheel)").clicked() {
                        self.zoom = (self.zoom / 1.2).max(0.1);
                        self.fit = false;
                    }
                    ui.add_sized([46.0, 26.0], egui::Label::new(RichText::new(format!("{}%", (self.zoom * 100.0).round())).size(12.5).color(p.fg2)));
                    if ui.add(flat("+")).on_hover_text("Zoom in (Ctrl+wheel)").clicked() {
                        self.zoom = (self.zoom * 1.2).min(4.0);
                        self.fit = false;
                    }
                    ui.separator();
                    if ui.add(egui::Button::selectable(self.fit, RichText::new("Fit").size(12.5))).on_hover_text("Fit to the window (double-click the canvas)").clicked() {
                        self.fit = true;
                        self.pan = egui::Vec2::ZERO;
                    }
                    if ui.add(egui::Button::new(RichText::new("1:1").size(12.5)).frame(false)).on_hover_text("Actual size").clicked() {
                        self.zoom = 1.0;
                        self.fit = false;
                        self.pan = egui::Vec2::ZERO;
                    }
                });
            });

        // Error banner (the last good diagram stays visible).
        if let Some(e) = &self.error {
            let r = egui::Rect::from_min_max(egui::pos2(pv_rect.min.x + 14.0, pv_rect.min.y + 14.0), egui::pos2(pv_rect.max.x - 14.0, pv_rect.min.y + 60.0));
            let mut child = ui.new_child(egui::UiBuilder::new().max_rect(r));
            let (fill, stroke, text) = if dark {
                (Color32::from_rgb(0x3d, 0x1d, 0x20), Color32::from_rgb(0x8e, 0x2f, 0x35), Color32::from_rgb(0xff, 0xa1, 0x98))
            } else {
                (Color32::from_rgb(0xff, 0xeb, 0xe9), Color32::from_rgb(0xf5, 0xb5, 0xb0), Color32::from_rgb(0x82, 0x07, 0x1e))
            };
            egui::Frame::new().fill(fill).stroke(egui::Stroke::new(1.0, stroke)).corner_radius(8).inner_margin(egui::Margin::symmetric(12, 8)).show(&mut child, |ui| {
                ui.set_width(r.width() - 24.0);
                ui.horizontal(|ui| {
                    ui.label(RichText::new("⚠").color(text));
                    ui.label(RichText::new(e.lines().next().unwrap_or(e)).monospace().size(12.0).color(text));
                });
            });
        }

        // Status toast, bottom left, gone after 4 s.
        if let Some((m, err)) = self.status.clone() {
            let at = *self.status_at.get_or_insert_with(Instant::now);
            if at.elapsed().as_secs_f32() > 4.0 {
                self.status = None;
                self.status_at = None;
            } else {
                ctx.request_repaint_after(Duration::from_millis(250));
                let r = egui::Rect::from_min_size(pv_rect.left_bottom() + egui::vec2(14.0, -52.0), egui::vec2((pv_rect.width() - 300.0).max(160.0), 38.0));
                let mut child = ui.new_child(egui::UiBuilder::new().max_rect(r));
                egui::Frame::new().fill(if err { Color32::from_rgb(0xcf, 0x22, 0x2e) } else { p.fg }).corner_radius(8).inner_margin(egui::Margin::symmetric(12, 8)).show(&mut child, |ui| {
                    ui.label(RichText::new(m).size(12.5).color(if err { Color32::WHITE } else { p.bg }));
                });
            }
        } else {
            self.status_at = None;
        }
    }
}

/// Mermaid syntax colors: keywords, arrows, |labels| and strings, %% comments, brackets.
fn mmd_job(s: &str, p: &Palette) -> egui::text::LayoutJob {
    let font = egui::FontId::monospace(13.0);
    let (kw, arrow, string, comment, punct) = if p.dark {
        (Color32::from_rgb(0xc5, 0x86, 0xc0), Color32::from_rgb(0x4f, 0xc1, 0xff), Color32::from_rgb(0xce, 0x91, 0x78), Color32::from_rgb(0x6a, 0x99, 0x55), Color32::from_rgb(0xd7, 0xba, 0x7d))
    } else {
        (Color32::from_rgb(0xaf, 0x00, 0xdb), Color32::from_rgb(0x00, 0x70, 0xc1), Color32::from_rgb(0xa3, 0x15, 0x15), Color32::from_rgb(0x00, 0x80, 0x00), Color32::from_rgb(0x79, 0x5e, 0x26))
    };
    const KEYWORDS: [&str; 30] = [
        "flowchart", "graph", "sequenceDiagram", "classDiagram", "stateDiagram-v2", "stateDiagram", "erDiagram", "gantt", "pie", "mindmap", "gitGraph", "timeline", "journey", "subgraph", "end", "participant", "actor", "autonumber", "class", "section", "title", "dateFormat", "loop", "alt", "else", "opt", "note", "commit", "branch", "checkout",
    ];
    let fmt = |c: Color32| egui::TextFormat { font_id: font.clone(), color: c, ..Default::default() };
    let mut job = egui::text::LayoutJob::default();
    for line in s.split_inclusive('\n') {
        if line.trim_start().starts_with("%%") {
            job.append(line, 0.0, fmt(comment));
            continue;
        }
        let b = line.as_bytes();
        let mut i = 0;
        while i < b.len() {
            let c = b[i];
            if c == b'"' || c == b'|' {
                let st = i;
                i += 1;
                while i < b.len() && b[i] != c && b[i] != b'\n' {
                    i += 1;
                }
                i = (i + 1).min(b.len());
                job.append(&line[st..i], 0.0, fmt(string));
            } else if b"-=.<".contains(&c) && i + 1 < b.len() && b"-=.>".contains(&b[i + 1]) {
                let st = i;
                while i < b.len() && b"-=.<>xo".contains(&b[i]) && i - st < 6 {
                    if (b[i] == b'x' || b[i] == b'o') && i + 1 < b.len() && b[i + 1].is_ascii_alphanumeric() {
                        break;
                    }
                    i += 1;
                }
                job.append(&line[st..i], 0.0, fmt(arrow));
            } else if b"[](){}:;".contains(&c) {
                job.append(&line[i..i + 1], 0.0, fmt(punct));
                i += 1;
            } else if c.is_ascii_alphabetic() {
                let st = i;
                while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'_' || (b[i] == b'-' && i + 1 < b.len() && b[i + 1].is_ascii_alphanumeric())) {
                    i += 1;
                }
                let w = &line[st..i];
                job.append(w, 0.0, fmt(if KEYWORDS.contains(&w) { kw } else { p.fg }));
            } else {
                let st = i;
                i += 1;
                while i < b.len() && !line.is_char_boundary(i) {
                    i += 1;
                }
                job.append(&line[st..i], 0.0, fmt(p.fg));
            }
        }
    }
    job
}

