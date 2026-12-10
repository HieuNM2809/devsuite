//! Previews for Code: Markdown (pulldown-cmark, drawn with egui widgets, ```mermaid blocks drawn
//! by the Rust Mermaid renderer) and images (PNG, JPEG, GIF, WebP, BMP, ICO through `image`,
//! SVG through resvg). Decoding runs on worker threads; textures are cached by key.

use crate::syntax::{self, Lang};
use crate::theme::Palette;
use eframe::egui::{self, Color32, RichText};
use pulldown_cmark::{CodeBlockKind, Event, HeadingLevel, Options, Parser, Tag, TagEnd};
use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver};

type Decoded = Result<(egui::ColorImage, egui::Vec2), String>;

/// Textures decoded in the background, by key.
#[derive(Default)]
pub struct Images {
    done: HashMap<u64, Result<(egui::TextureHandle, egui::Vec2), String>>,
    pending: HashMap<u64, Receiver<Decoded>>,
}

impl Images {
    /// The texture for `key`, decoding it with `make` on a worker thread the first time.
    /// `None` while it is being decoded.
    pub fn get<F>(&mut self, ctx: &egui::Context, key: u64, make: F) -> Option<Result<(egui::TextureHandle, egui::Vec2), String>>
    where
        F: FnOnce() -> Decoded + Send + 'static,
    {
        if let Some(r) = self.done.get(&key) {
            return Some(r.clone());
        }
        if let Some(rx) = self.pending.get(&key) {
            if let Ok(r) = rx.try_recv() {
                self.pending.remove(&key);
                let r = r.map(|(img, size)| (ctx.load_texture(format!("pv-{key}"), img, egui::TextureOptions::LINEAR), size));
                self.done.insert(key, r.clone());
                return Some(r);
            }
            return None;
        }
        let (tx, rx) = channel();
        let c = ctx.clone();
        std::thread::spawn(move || {
            let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(make)).unwrap_or_else(|_| Err("could not decode".into()));
            let _ = tx.send(r);
            c.request_repaint();
        });
        self.pending.insert(key, rx);
        None
    }

    /// Drops cached textures (theme change, many files).
    pub fn trim(&mut self) {
        if self.done.len() > 64 {
            self.done.clear();
        }
    }
}

pub fn key_of(parts: impl Hash) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    parts.hash(&mut h);
    h.finish()
}

/// Decodes an image file. SVG is drawn at 2x for sharpness; the size returned is its natural size.
pub fn load_image(path: &Path) -> Decoded {
    let ext = path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    if ext == "svg" {
        let s = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
        return crate::mermaid::svg_image(&s, 2.0);
    }
    let img = image::ImageReader::open(path).map_err(|e| e.to_string())?.with_guessed_format().map_err(|e| e.to_string())?.decode().map_err(|e| e.to_string())?;
    let img = if img.width().max(img.height()) > 8000 { img.thumbnail(8000, 8000) } else { img };
    let rgba = img.to_rgba8();
    let (w, h) = (rgba.width() as usize, rgba.height() as usize);
    Ok((egui::ColorImage::from_rgba_unmultiplied([w, h], rgba.as_raw()), egui::vec2(w as f32, h as f32)))
}

// ------------------------------------------------------------------ Markdown

#[derive(Clone, Default)]
struct Run {
    text: String,
    strong: bool,
    italic: bool,
    strike: bool,
    code: bool,
    link: Option<String>,
    image: Option<String>,
}

enum Block {
    Heading(u8, Vec<Run>),
    Para(Vec<Run>),
    Code(String, String),
    Quote(Vec<Block>),
    List(Option<u64>, Vec<(Option<bool>, Vec<Block>)>),
    Rule,
    Table(Vec<Vec<Run>>, Vec<Vec<Vec<Run>>>),
}

enum Frame {
    Root(Vec<Block>),
    Quote(Vec<Block>),
    List(Option<u64>, Vec<(Option<bool>, Vec<Block>)>),
    Item(Option<bool>, Vec<Block>),
}

impl Frame {
    fn blocks(&mut self) -> Option<&mut Vec<Block>> {
        match self {
            Frame::Root(b) | Frame::Quote(b) | Frame::Item(_, b) => Some(b),
            Frame::List(..) => None,
        }
    }
}

fn push(stack: &mut [Frame], b: Block) {
    if let Some(v) = stack.last_mut().and_then(Frame::blocks) {
        v.push(b);
    }
}

fn flush(stack: &mut [Frame], runs: &mut Vec<Run>) {
    if runs.iter().any(|r| !r.text.trim().is_empty() || r.image.is_some()) {
        push(stack, Block::Para(std::mem::take(runs)));
    }
    runs.clear();
}

fn parse(text: &str) -> Vec<Block> {
    let opts = Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TASKLISTS;
    let mut stack = vec![Frame::Root(vec![])];
    let mut runs: Vec<Run> = vec![];
    let mut style = Run::default();
    let mut code: Option<(String, String)> = None;
    let mut image: Option<(String, String)> = None;
    // table: head, rows, current row, in head
    let mut table: Option<(Vec<Vec<Run>>, Vec<Vec<Vec<Run>>>, Vec<Vec<Run>>)> = None;
    for ev in Parser::new_ext(text, opts) {
        match ev {
            Event::Start(t) => match t {
                Tag::Paragraph | Tag::Heading { .. } => flush(&mut stack, &mut runs),
                Tag::BlockQuote(_) => {
                    flush(&mut stack, &mut runs);
                    stack.push(Frame::Quote(vec![]));
                }
                Tag::CodeBlock(kind) => {
                    flush(&mut stack, &mut runs);
                    let lang = match kind {
                        CodeBlockKind::Fenced(l) => l.split([' ', ',', '{']).next().unwrap_or("").to_string(),
                        CodeBlockKind::Indented => String::new(),
                    };
                    code = Some((lang, String::new()));
                }
                Tag::List(start) => {
                    flush(&mut stack, &mut runs);
                    stack.push(Frame::List(start, vec![]));
                }
                Tag::Item => stack.push(Frame::Item(None, vec![])),
                Tag::Table(_) => table = Some((vec![], vec![], vec![])),
                Tag::TableHead | Tag::TableRow => {
                    if let Some(t) = table.as_mut() {
                        t.2.clear();
                    }
                }
                Tag::TableCell => runs.clear(),
                Tag::Emphasis => style.italic = true,
                Tag::Strong => style.strong = true,
                Tag::Strikethrough => style.strike = true,
                Tag::Link { dest_url, .. } => style.link = Some(dest_url.to_string()),
                Tag::Image { dest_url, .. } => image = Some((dest_url.to_string(), String::new())),
                _ => {}
            },
            Event::End(t) => match t {
                TagEnd::Paragraph => flush(&mut stack, &mut runs),
                TagEnd::Heading(level) => {
                    let l = match level {
                        HeadingLevel::H1 => 1,
                        HeadingLevel::H2 => 2,
                        HeadingLevel::H3 => 3,
                        HeadingLevel::H4 => 4,
                        HeadingLevel::H5 => 5,
                        HeadingLevel::H6 => 6,
                    };
                    push(&mut stack, Block::Heading(l, std::mem::take(&mut runs)));
                }
                TagEnd::BlockQuote(_) => {
                    flush(&mut stack, &mut runs);
                    if let Some(Frame::Quote(b)) = stack.pop() {
                        push(&mut stack, Block::Quote(b));
                    }
                }
                TagEnd::CodeBlock => {
                    if let Some((lang, text)) = code.take() {
                        push(&mut stack, Block::Code(lang, text));
                    }
                }
                TagEnd::Item => {
                    flush(&mut stack, &mut runs);
                    if let Some(Frame::Item(task, b)) = stack.pop() {
                        if let Some(Frame::List(_, items)) = stack.last_mut() {
                            items.push((task, b));
                        }
                    }
                }
                TagEnd::List(_) => {
                    if let Some(Frame::List(start, items)) = stack.pop() {
                        push(&mut stack, Block::List(start, items));
                    }
                }
                TagEnd::TableCell => {
                    if let Some(t) = table.as_mut() {
                        t.2.push(std::mem::take(&mut runs));
                    }
                }
                TagEnd::TableHead => {
                    if let Some(t) = table.as_mut() {
                        t.0 = std::mem::take(&mut t.2);
                    }
                }
                TagEnd::TableRow => {
                    if let Some(t) = table.as_mut() {
                        let row = std::mem::take(&mut t.2);
                        t.1.push(row);
                    }
                }
                TagEnd::Table => {
                    if let Some((h, rows, _)) = table.take() {
                        push(&mut stack, Block::Table(h, rows));
                    }
                }
                TagEnd::Emphasis => style.italic = false,
                TagEnd::Strong => style.strong = false,
                TagEnd::Strikethrough => style.strike = false,
                TagEnd::Link => style.link = None,
                TagEnd::Image => {
                    if let Some((url, alt)) = image.take() {
                        runs.push(Run { text: alt, image: Some(url), ..Default::default() });
                    }
                }
                _ => {}
            },
            Event::Text(t) => {
                if let Some((_, c)) = code.as_mut() {
                    c.push_str(&t);
                } else if let Some((_, alt)) = image.as_mut() {
                    alt.push_str(&t);
                } else {
                    runs.push(Run { text: t.to_string(), ..style.clone() });
                }
            }
            Event::Code(t) => runs.push(Run { text: t.to_string(), code: true, ..style.clone() }),
            Event::SoftBreak => runs.push(Run { text: " ".into(), ..style.clone() }),
            Event::HardBreak => runs.push(Run { text: "\n".into(), ..style.clone() }),
            Event::Rule => {
                flush(&mut stack, &mut runs);
                push(&mut stack, Block::Rule);
            }
            Event::TaskListMarker(done) => {
                if let Some(Frame::Item(task, _)) = stack.last_mut() {
                    *task = Some(done);
                }
            }
            Event::Html(h) | Event::InlineHtml(h) => {
                let h = h.trim();
                if !h.starts_with("<!--") && !h.is_empty() {
                    runs.push(Run { text: h.to_string(), code: true, ..Default::default() });
                }
            }
            _ => {}
        }
    }
    flush(&mut stack, &mut runs);
    while stack.len() > 1 {
        let f = stack.pop().unwrap();
        if let Frame::Quote(b) | Frame::Item(_, b) = f {
            push(&mut stack, Block::Quote(b));
        }
    }
    match stack.pop() {
        Some(Frame::Root(b)) => b,
        _ => vec![],
    }
}

/// What a click in the preview asks for.
pub enum Click {
    Link(String),
}

pub struct Env<'a> {
    pub p: &'a Palette,
    pub base: Option<PathBuf>,
    pub images: &'a mut Images,
    pub click: Option<Click>,
    pub size: f32,
}

/// Draws Markdown `text`.
pub fn markdown(ui: &mut egui::Ui, text: &str, env: &mut Env) {
    let blocks = parse(text);
    blocks_ui(ui, &blocks, env, 0);
}

/// Draws a Mermaid diagram (a .mmd preview).
pub fn mermaid(ui: &mut egui::Ui, code: &str, env: &mut Env) {
    diagram_ui(ui, code, env);
}

fn blocks_ui(ui: &mut egui::Ui, blocks: &[Block], env: &mut Env, depth: usize) {
    let p = env.p;
    for (i, b) in blocks.iter().enumerate() {
        if i > 0 {
            ui.add_space(env.size * 0.6);
        }
        match b {
            Block::Heading(l, runs) => {
                let size = env.size * [2.0, 1.55, 1.3, 1.12, 1.0, 0.92][(*l as usize - 1).min(5)];
                if i > 0 {
                    ui.add_space(env.size * 0.5);
                }
                runs_ui(ui, runs, env, size, true);
                if *l <= 2 {
                    ui.add_space(2.0);
                    let r = ui.available_rect_before_wrap();
                    ui.painter().hline(r.x_range(), r.top(), egui::Stroke::new(1.0, p.border));
                    ui.add_space(4.0);
                }
            }
            Block::Para(runs) => runs_ui(ui, runs, env, env.size, false),
            Block::Code(lang, code) if lang.eq_ignore_ascii_case("mermaid") => diagram_ui(ui, code, env),
            Block::Code(lang, code) => {
                let l = lang_of(lang);
                egui::Frame::new().fill(p.bg2).corner_radius(6).inner_margin(egui::Margin::symmetric(12, 10)).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    egui::ScrollArea::horizontal().id_salt(key_of((code, i, depth))).show(ui, |ui| {
                        let text = code.trim_end_matches('\n');
                        let font = egui::FontId::monospace(env.size * 0.9);
                        let job = syntax::job(text, l, &syntax::Colors::new(p.dark, p.fg), &font);
                        ui.add(egui::Label::new(job).extend());
                    });
                });
            }
            Block::Quote(inner) => {
                let r = egui::Frame::new().inner_margin(egui::Margin { left: 14, right: 0, top: 2, bottom: 2 }).show(ui, |ui| {
                    ui.visuals_mut().override_text_color = Some(p.fg2);
                    blocks_ui(ui, inner, env, depth + 1);
                });
                let rr = r.response.rect;
                ui.painter().vline(rr.left() + 3.0, rr.y_range(), egui::Stroke::new(3.0, p.border));
            }
            Block::List(start, items) => {
                for (k, (task, item)) in items.iter().enumerate() {
                    ui.horizontal_top(|ui| {
                        ui.add_space(6.0 + depth as f32 * 2.0);
                        let marker = match (task, start) {
                            (Some(true), _) => "☑".to_string(),
                            (Some(false), _) => "☐".to_string(),
                            (None, Some(n)) => format!("{}.", n + k as u64),
                            (None, None) => ["•", "◦", "▪"][depth.min(2)].to_string(),
                        };
                        ui.add_sized(egui::vec2(env.size * 1.6, env.size * 1.3), egui::Label::new(RichText::new(marker).size(env.size).color(if task.is_some() { p.accent } else { p.fg2 })));
                        ui.vertical(|ui| blocks_ui(ui, item, env, depth + 1));
                    });
                }
            }
            Block::Rule => {
                let r = ui.available_rect_before_wrap();
                ui.painter().hline(r.x_range(), r.top() + 4.0, egui::Stroke::new(1.0, p.border));
                ui.add_space(8.0);
            }
            Block::Table(head, rows) => {
                egui::Frame::new().stroke(egui::Stroke::new(1.0, p.border)).corner_radius(6).inner_margin(6).show(ui, |ui| {
                    egui::ScrollArea::horizontal().id_salt(key_of(("tbl", i, depth, rows.len()))).show(ui, |ui| {
                        egui::Grid::new(key_of(("grid", i, depth, head.len()))).striped(false).spacing(egui::vec2(18.0, 6.0)).show(ui, |ui| {
                            for c in head {
                                cell_ui(ui, c, env, env.size, true);
                            }
                            ui.end_row();
                            for row in rows {
                                for c in row {
                                    cell_ui(ui, c, env, env.size, false);
                                }
                                ui.end_row();
                            }
                        });
                    });
                });
            }
        }
    }
}

fn lang_of(l: &str) -> Lang {
    let l = l.to_lowercase();
    match l.as_str() {
        "rs" | "rust" => Lang::Rust,
        "js" | "javascript" | "jsx" | "mjs" => Lang::JavaScript,
        "ts" | "typescript" | "tsx" => Lang::TypeScript,
        "py" | "python" => Lang::Python,
        "sh" | "bash" | "shell" | "zsh" | "console" => Lang::Shell,
        "ps" | "ps1" | "powershell" | "pwsh" => Lang::PowerShell,
        "bat" | "cmd" | "batch" => Lang::Batch,
        "json" | "jsonc" => Lang::Json,
        "yaml" | "yml" => Lang::Yaml,
        "toml" => Lang::Toml,
        "ini" => Lang::Ini,
        "sql" => Lang::Sql,
        "html" | "vue" => Lang::Html,
        "xml" | "svg" => Lang::Xml,
        "css" | "scss" => Lang::Css,
        "go" => Lang::Go,
        "java" => Lang::Java,
        "kotlin" | "kt" => Lang::Kotlin,
        "c" => Lang::C,
        "cpp" | "c++" => Lang::Cpp,
        "cs" | "csharp" | "c#" => Lang::CSharp,
        "php" => Lang::Php,
        "rb" | "ruby" => Lang::Ruby,
        "lua" => Lang::Lua,
        "md" | "markdown" => Lang::Markdown,
        "dockerfile" => Lang::Dockerfile,
        _ => Lang::Plain,
    }
}

fn runs_ui(ui: &mut egui::Ui, runs: &[Run], env: &mut Env, size: f32, strong: bool) {
    ui.horizontal_wrapped(|ui| runs_inline(ui, runs, env, size, strong));
}

/// Table cells: one line, no wrapping.
fn cell_ui(ui: &mut egui::Ui, runs: &[Run], env: &mut Env, size: f32, strong: bool) {
    ui.horizontal(|ui| runs_inline(ui, runs, env, size, strong));
}

fn runs_inline(ui: &mut egui::Ui, runs: &[Run], env: &mut Env, size: f32, strong: bool) {
    let p = env.p;
    {
        ui.spacing_mut().item_spacing = egui::vec2(0.0, 2.0);
        for r in runs {
            if let Some(url) = &r.image {
                image_ui(ui, url, &r.text, env);
                continue;
            }
            let mut t = RichText::new(&r.text).size(if r.code { size * 0.92 } else { size });
            if r.strong || strong {
                t = t.family(crate::theme::semibold());
            }
            if r.italic {
                t = t.italics();
            }
            if r.strike {
                t = t.strikethrough();
            }
            if r.code {
                t = t.monospace().background_color(p.bg2).color(if p.dark { Color32::from_rgb(0xce, 0x91, 0x78) } else { Color32::from_rgb(0xa3, 0x15, 0x15) });
            } else if strong {
                t = t.color(p.fg);
            }
            match &r.link {
                Some(url) => {
                    let resp = ui.link(t.color(p.accent)).on_hover_text(url);
                    if resp.clicked() {
                        env.click = Some(Click::Link(url.clone()));
                    }
                }
                None => {
                    ui.label(t);
                }
            }
        }
    }
}

fn image_ui(ui: &mut egui::Ui, url: &str, alt: &str, env: &mut Env) {
    let p = env.p;
    let local = if url.starts_with("http://") || url.starts_with("https://") || url.starts_with("data:") {
        None
    } else {
        let rel = url.split(['?', '#']).next().unwrap_or(url).replace('/', "\\");
        let path = PathBuf::from(&rel);
        Some(if path.is_absolute() { path } else { env.base.clone().unwrap_or_default().join(rel) })
    };
    let Some(path) = local.filter(|p| p.is_file()) else {
        // Remote images are not fetched: show the alt text as a link.
        let resp = ui.link(RichText::new(format!("🖼 {}", if alt.is_empty() { url } else { alt })).color(p.accent)).on_hover_text(url);
        if resp.clicked() {
            env.click = Some(Click::Link(url.to_string()));
        }
        return;
    };
    let mtime = std::fs::metadata(&path).and_then(|m| m.modified()).ok();
    let key = key_of(("img", &path, mtime));
    let pc = path.clone();
    match env.images.get(ui.ctx(), key, move || load_image(&pc)) {
        None => {
            ui.spinner();
        }
        Some(Ok((tex, size))) => {
            let w = size.x.min(ui.available_width().max(40.0));
            ui.add(egui::Image::new(&tex).fit_to_exact_size(egui::vec2(w, w * size.y / size.x.max(1.0)))).on_hover_text(alt);
        }
        Some(Err(e)) => {
            ui.label(RichText::new(format!("🖼 {alt} ({e})")).color(p.fg3));
        }
    }
}

fn diagram_ui(ui: &mut egui::Ui, code: &str, env: &mut Env) {
    let p = env.p;
    let bg = p.bg;
    let key = key_of(("mmd", code, p.dark, bg.to_array()));
    let (code2, dark) = (code.to_string(), p.dark);
    match env.images.get(ui.ctx(), key, move || crate::mermaid::render_image(&code2, dark, [bg.r(), bg.g(), bg.b()], 2.0)) {
        None => {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(RichText::new(crate::i18n::t("Đang vẽ sơ đồ…")).color(p.fg3));
            });
        }
        Some(Ok((tex, size))) => {
            let w = size.x.min(ui.available_width());
            ui.vertical_centered(|ui| {
                ui.add(egui::Image::new(&tex).fit_to_exact_size(egui::vec2(w, w * size.y / size.x.max(1.0))));
            });
        }
        Some(Err(e)) => {
            egui::Frame::new().fill(p.bg2).corner_radius(6).inner_margin(10).show(ui, |ui| {
                ui.label(RichText::new(format!("Mermaid: {e}")).color(Color32::from_rgb(0xe5, 0x53, 0x4b)));
            });
        }
    }
}
