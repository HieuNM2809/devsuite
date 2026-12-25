//! Previews for Code: Markdown (pulldown-cmark, drawn with egui widgets, ```mermaid blocks drawn
//! by the Rust Mermaid renderer) and images (PNG, JPEG, GIF, WebP, BMP, ICO through `image`,
//! SVG through resvg). Decoding runs on worker threads; textures are cached by key.

use crate::syntax::{self, Lang};
use crate::theme::Palette;
use eframe::egui::{self, Color32, RichText};
use eframe::egui::text::{LayoutJob, TextFormat};
use pulldown_cmark::{Alignment, BlockQuoteKind, CodeBlockKind, Event, LinkType, Options, Parser, Tag, TagEnd};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::mpsc::{channel, Receiver};
use std::sync::Arc;

type Decoded = Result<(egui::ColorImage, egui::Vec2), String>;

/// Textures decoded in the background, by key.
#[derive(Default)]
pub struct Images {
    done: HashMap<u64, Result<(egui::TextureHandle, egui::Vec2), String>>,
    pending: HashMap<u64, Receiver<Decoded>>,
    /// Web images the user chose to download ("Tải ảnh"); nothing is fetched without it.
    allowed: HashSet<String>,
    /// Keys of downloaded web images: kept by `trim`, so they are not fetched again.
    keep: HashSet<u64>,
    /// `trim` calls so far, and the call count when each key was last asked for.
    tick: u64,
    used: HashMap<u64, u64>,
}

/// `trim` calls a picture is kept for after it was last asked for.
const TRIM_AGE: u64 = 16;

impl Images {
    /// The texture for `key`, decoding it with `make` on a worker thread the first time.
    /// `None` while it is being decoded.
    pub fn get<F>(&mut self, ctx: &egui::Context, key: u64, make: F) -> Option<Result<(egui::TextureHandle, egui::Vec2), String>>
    where
        F: FnOnce() -> Decoded + Send + 'static,
    {
        self.used.insert(key, self.tick);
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

    /// The natural size of a decoded image, without starting a decode.
    fn peek(&self, key: u64) -> Option<egui::Vec2> {
        match self.done.get(&key) {
            Some(Ok((_, size))) => Some(*size),
            _ => None,
        }
    }

    /// Drops cached textures (theme change, many files) once there are many, except the ones
    /// asked for since the last call (still on screen: dropping those would decode them again
    /// every frame) and downloaded web images. Call once per frame, after drawing.
    pub fn trim(&mut self) {
        let now = self.tick;
        self.tick += 1;
        // Several panes sharing one `Images` each call this, so "still wanted" is a few calls long:
        // else each pane would drop, and start again, what the other is waiting for.
        let (keep, used) = (&self.keep, &self.used);
        let wanted = |k: &u64| used.get(k).is_some_and(|at| now - at < TRIM_AGE);
        // A decode nobody waits for any more (a diagram whose source changed since) would keep its
        // finished picture for good.
        let before = self.pending.len();
        self.pending.retain(|k, _| keep.contains(k) || wanted(k));
        if self.done.len() <= 64 && self.pending.len() == before {
            return;
        }
        if self.done.len() > 64 {
            self.done.retain(|k, v| (keep.contains(k) && v.is_ok()) || wanted(k));
        }
        let (done, pending) = (&self.done, &self.pending);
        self.used.retain(|k, _| done.contains_key(k) || pending.contains_key(k));
    }

    /// Forgets one result (a failed download, to try again).
    fn forget(&mut self, key: u64) {
        self.done.remove(&key);
        self.keep.remove(&key);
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
    Ok(to_color_image(img))
}

fn to_color_image(img: image::DynamicImage) -> (egui::ColorImage, egui::Vec2) {
    let img = if img.width().max(img.height()) > 8000 { img.thumbnail(8000, 8000) } else { img };
    let rgba = img.to_rgba8();
    let (w, h) = (rgba.width() as usize, rgba.height() as usize);
    (egui::ColorImage::from_rgba_unmultiplied([w, h], rgba.as_raw()), egui::vec2(w as f32, h as f32))
}

/// Decodes image bytes (from the web or a `data:` URL); `svg` goes through resvg.
fn decode_bytes(bytes: &[u8], svg: bool) -> Decoded {
    if svg || looks_svg(bytes) {
        let s = std::str::from_utf8(bytes).map_err(|e| e.to_string())?;
        return crate::mermaid::svg_image(s, 2.0);
    }
    image::load_from_memory(bytes).map(to_color_image).map_err(|e| e.to_string())
}

fn looks_svg(bytes: &[u8]) -> bool {
    let head = String::from_utf8_lossy(&bytes[..bytes.len().min(512)]).to_ascii_lowercase();
    let head = head.trim_start_matches('\u{feff}').trim_start();
    head.starts_with("<svg") || (head.starts_with("<?xml") && head.contains("<svg"))
}

/// Largest web image that is downloaded.
const REMOTE_MAX: usize = 10 * 1024 * 1024;

/// The address actually fetched for an image URL: http(s) only (`//host` means https).
fn fetch_url(url: &str) -> Option<String> {
    let u = url.trim();
    if let Some(rest) = u.strip_prefix("//") {
        return Some(format!("https://{rest}"));
    }
    let lower = u.to_ascii_lowercase();
    (lower.starts_with("https://") || lower.starts_with("http://")).then(|| u.to_string())
}

/// Downloads and decodes a web image (worker thread): 10 MB at most, 20 s at most.
fn fetch_image(url: &str) -> Decoded {
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().map_err(|e| e.to_string())?;
    let (bytes, ctype) = rt.block_on(fetch_bytes(url))?;
    let path = url.split(['?', '#']).next().unwrap_or(url).to_ascii_lowercase();
    decode_bytes(&bytes, ctype.contains("svg") || path.ends_with(".svg"))
}

async fn fetch_bytes(url: &str) -> Result<(Vec<u8>, String), String> {
    let too_big = || crate::i18n::t("Ảnh lớn hơn 10 MB").to_string();
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(20))
        .connect_timeout(std::time::Duration::from_secs(8))
        .redirect(reqwest::redirect::Policy::limited(5))
        .user_agent("DevSuite")
        .build()
        .map_err(|e| e.to_string())?;
    let mut resp = client.get(url).header(reqwest::header::ACCEPT, "image/*,*/*;q=0.5").send().await.map_err(|e| e.to_string())?;
    if !resp.status().is_success() {
        return Err(format!("HTTP {}", resp.status().as_u16()));
    }
    if resp.content_length().is_some_and(|n| n > REMOTE_MAX as u64) {
        return Err(too_big());
    }
    let ctype = resp.headers().get(reqwest::header::CONTENT_TYPE).and_then(|v| v.to_str().ok()).unwrap_or("").to_ascii_lowercase();
    let mut buf = Vec::new();
    while let Some(chunk) = resp.chunk().await.map_err(|e| e.to_string())? {
        if buf.len() + chunk.len() > REMOTE_MAX {
            return Err(too_big());
        }
        buf.extend_from_slice(&chunk);
    }
    Ok((buf, ctype))
}

/// A `data:` image URL: (is SVG, bytes). Base64 or percent-encoded text.
fn data_url(url: &str) -> Option<(bool, Vec<u8>)> {
    let rest = url.trim().strip_prefix("data:")?;
    let (meta, body) = rest.split_once(',')?;
    let meta = meta.to_ascii_lowercase();
    let svg = meta.contains("svg");
    let bytes = if meta.ends_with(";base64") {
        use base64::Engine;
        let clean: String = body.chars().filter(|c| !c.is_whitespace()).collect();
        let clean = pct_decode(&clean);
        let b64 = &base64::engine::general_purpose::STANDARD;
        b64.decode(&clean).or_else(|_| base64::engine::general_purpose::STANDARD_NO_PAD.decode(clean.trim_end_matches('='))).ok()?
    } else {
        pct_decode(body).into_bytes()
    };
    Some((svg, bytes))
}

// ------------------------------------------------------------------ Markdown

/// Inline text in one style.
#[derive(Clone, Default, Debug, PartialEq)]
struct Run {
    text: String,
    strong: bool,
    italic: bool,
    strike: bool,
    code: bool,
    /// `$…$` math, already turned into readable text by `tex_pretty`.
    math: bool,
    /// Small raised text: footnote references, `<sup>` and `<sub>`.
    sup: bool,
    /// `==text==`: highlighted, as in Obsidian and Typora.
    mark: bool,
    link: Option<String>,
    image: Option<String>,
    /// `<img width>`, in points.
    width: Option<f32>,
    /// Image title: `Some` for Markdown images (`![alt](src "title")`, maybe empty) and
    /// `<img title>`; a lone image's caption comes from it (or from the alt text).
    title: Option<String>,
}

impl Run {
    /// True when text in `o`'s style can be appended to this run.
    fn same_style(&self, o: &Run) -> bool {
        self.image.is_none() && o.image.is_none() && (self.strong, self.italic, self.strike, self.code, self.math, self.sup) == (o.strong, o.italic, o.strike, o.code, o.math, o.sup) && self.link == o.link
    }
}

#[derive(Debug, PartialEq)]
struct Item {
    /// `Some(done)` in a task list.
    task: Option<bool>,
    /// The task's number among the document's task markers (in source order), for clicks.
    no: usize,
    blocks: Vec<Block>,
}

#[derive(Debug, PartialEq)]
enum Block {
    Heading { level: u8, runs: Vec<Run>, slug: String },
    Para(Vec<Run>),
    Code { lang: String, text: String },
    /// `$$…$$` or a ```math block: the TeX source and its readable text.
    Math { tex: String, text: String },
    /// `kind` is set for GitHub alerts (`> [!NOTE]` …).
    Quote { kind: Option<BlockQuoteKind>, blocks: Vec<Block> },
    /// A callout as Obsidian writes them: `> [!kind] Title`, any kind, `fold` for `[!kind]+` (open)
    /// and `[!kind]-` (closed). The five bare GitHub alerts stay `Quote`.
    /// `no`: its number among the document's callouts and `<details>`: what its open state goes by.
    Callout { no: usize, kind: String, title: Vec<Run>, fold: Option<bool>, blocks: Vec<Block> },
    /// `loose`: items were separated by blank lines, so they get paragraph spacing.
    List { start: Option<u64>, loose: bool, items: Vec<Item> },
    Rule,
    Table { align: Vec<Alignment>, head: Vec<Vec<Run>>, rows: Vec<Vec<Vec<Run>>> },
    /// HTML `align="center"` or `<center>`.
    Center(Vec<Block>),
    /// HTML `<details>` with its `<summary>`; `no` as in `Callout`.
    Details { no: usize, summary: Vec<Run>, open: bool, blocks: Vec<Block> },
    /// Footnote definitions by label, in the order they are first referenced (number = index + 1).
    Footnotes(Vec<(String, Vec<Block>)>),
    /// A definition list: each term with its definitions (`Term` then `: definition` lines).
    DefList(Vec<DefEntry>),
}

/// One term of a definition list and its definitions.
type DefEntry = (Vec<Run>, Vec<Vec<Block>>);

enum Frame {
    Root(Vec<Block>),
    Quote(Option<BlockQuoteKind>, Vec<Block>),
    /// A quote whose first line turned out to be a callout head: (number, kind, title, fold, blocks).
    Callout(usize, String, Vec<Run>, Option<bool>, Vec<Block>),
    List(Option<u64>, bool, Vec<Item>),
    Item(Option<bool>, usize, Vec<Block>),
    Note(String, Vec<Block>),
    Center(Vec<Block>),
    Details(usize, Vec<Run>, bool, Vec<Block>),
    DefList(Vec<DefEntry>),
    Def(Vec<Block>),
}

impl Frame {
    fn blocks(&mut self) -> Option<&mut Vec<Block>> {
        match self {
            Frame::Root(b) | Frame::Quote(_, b) | Frame::Callout(_, _, _, _, b) | Frame::Item(_, _, b) | Frame::Note(_, b) | Frame::Center(b) | Frame::Details(_, _, _, b) | Frame::Def(b) => Some(b),
            Frame::List(..) | Frame::DefList(_) => None,
        }
    }

    /// Frames opened by raw HTML rather than by Markdown.
    fn is_html(&self) -> bool {
        matches!(self, Frame::Center(_) | Frame::Details(..))
    }
}

#[derive(Default)]
struct Table {
    align: Vec<Alignment>,
    head: Vec<Vec<Run>>,
    rows: Vec<Vec<Vec<Run>>>,
    row: Vec<Vec<Run>>,
}

/// An open HTML element; it may span Markdown blocks (`<div align="center">` … `</div>`).
struct Open {
    name: String,
    /// Stack length when it opened: the index of its frame, if it has one.
    depth: usize,
    frame: bool,
    heading: Option<u8>,
}

/// pulldown-cmark events folded into blocks.
#[derive(Default)]
struct Parse {
    stack: Vec<Frame>,
    runs: Vec<Run>,
    style: Run,
    code: Option<(String, String)>,
    /// An image being read: (URL, alt text so far, title).
    image: Option<(String, String, String)>,
    table: Option<Table>,
    html: Vec<Open>,
    html_buf: Option<String>,
    pre: Option<String>,
    skip: Option<String>,
    in_summary: bool,
    in_heading: bool,
    notes: Vec<(String, Vec<Block>)>,
    refs: Vec<String>,
    slugs: HashMap<String, usize>,
    /// Task markers seen so far.
    tasks: usize,
    /// Callouts and `<details>` seen so far.
    folds: usize,
    /// Containers not opened because the nesting was already `MAX_NEST` deep (their content
    /// goes into the innermost container that was opened).
    flat: usize,
    /// For `headings`: the source offset of the Markdown heading being read, and the headings.
    head_at: Option<usize>,
    heads: Vec<HeadingRef>,
}

/// Deepest nesting of quotes, lists, items and the like that is kept: deeper levels are folded
/// into the last one, so a hostile file (`> > > > …` thousands deep) cannot overflow the stack
/// while it is drawn or dropped.
const MAX_NEST: usize = 32;

/// A Markdown heading of a document, as the preview shows and anchors it.
#[derive(Clone, Debug, PartialEq)]
pub struct HeadingRef {
    pub level: u8,
    /// The heading's text as shown (white space folded); may be empty.
    pub title: String,
    /// Its anchor (`#slug` links scroll to it), unique in the document.
    pub slug: String,
    /// Byte offset of the heading in the text.
    pub at: usize,
}

const HTML_CONTAINERS: &[&str] = &["p", "div", "center", "details", "section", "article", "header", "footer", "main", "nav", "aside", "figure", "blockquote", "h1", "h2", "h3", "h4", "h5", "h6"];
const HTML_BREAKS: &[&str] = &["ul", "ol", "li", "dl", "dt", "dd", "table", "thead", "tbody", "tfoot", "tr", "td", "th", "figcaption"];

impl Parse {
    fn push(&mut self, b: Block) {
        if let Some(v) = self.stack.last_mut().and_then(Frame::blocks) {
            v.push(b);
        }
    }

    /// The runs collected so far, bare URLs linked, outer white space trimmed.
    fn take_runs(&mut self) -> Vec<Run> {
        trim_runs(mark_runs(emojify_runs(autolink(std::mem::take(&mut self.runs)))))
    }

    /// At the end of a quote's first line: when it is a callout head (`[!kind] Title`), the quote
    /// becomes a callout and the line its title. True when it did.
    fn callout_line(&mut self) -> bool {
        if !matches!(self.stack.last(), Some(Frame::Quote(None, b)) if b.is_empty()) || self.in_heading || self.image.is_some() {
            return false;
        }
        let Some(first) = self.runs.first_mut().filter(|r| !r.code && !r.math && r.image.is_none()) else { return false };
        let Some((kind, fold, at)) = callout_head(&first.text) else { return false };
        first.text.drain(..at);
        let title = self.take_runs();
        if let Some(f) = self.stack.last_mut() {
            *f = Frame::Callout(self.folds, kind, title, fold, vec![]);
            self.folds += 1;
        }
        true
    }

    fn flush(&mut self) {
        let runs = self.take_runs();
        if !runs.is_empty() {
            self.push(Block::Para(runs));
        }
    }

    fn text(&mut self, t: &str) {
        if let Some((_, c)) = self.code.as_mut() {
            c.push_str(t);
        } else if let Some((_, alt, _)) = self.image.as_mut() {
            alt.push_str(t);
        } else {
            // pulldown-cmark splits text at delimiters: join pieces in the same style.
            let same = self.runs.last().is_some_and(|l| l.same_style(&self.style));
            if same {
                if let Some(l) = self.runs.last_mut() {
                    l.text.push_str(t);
                }
            } else {
                self.runs.push(Run { text: t.to_string(), ..self.style.clone() });
            }
        }
    }

    /// GitHub's heading anchor: lowercase, spaces to `-`, punctuation dropped, `-1`… on repeats.
    fn slug(&mut self, runs: &[Run]) -> String {
        let text: String = runs.iter().filter(|r| r.image.is_none()).map(|r| r.text.as_str()).collect();
        let base: String = text.trim().to_lowercase().chars().filter_map(|c| if c.is_alphanumeric() || c == '-' || c == '_' { Some(c) } else if c.is_whitespace() { Some('-') } else { None }).collect();
        let Some(&last) = self.slugs.get(&base) else {
            self.slugs.insert(base.clone(), 0);
            return base;
        };
        // "Step", "Step", "Step 1": the second one took `step-1`, so the third is `step-1-1`.
        let mut n = last + 1;
        while self.slugs.contains_key(&format!("{base}-{n}")) {
            n += 1;
        }
        let slug = format!("{base}-{n}");
        self.slugs.insert(base, n);
        self.slugs.insert(slug.clone(), 0);
        slug
    }

    fn event(&mut self, ev: Event<'_>) {
        // Raw HTML lines are collected and read when the block ends.
        if self.html_buf.is_some() {
            match &ev {
                Event::Html(h) | Event::Text(h) => {
                    if let Some(buf) = self.html_buf.as_mut() {
                        buf.push_str(h);
                    }
                    return;
                }
                Event::End(TagEnd::HtmlBlock) => {
                    let s = self.html_buf.take().unwrap_or_default();
                    self.html_block(&s);
                    return;
                }
                _ => {}
            }
        }
        match ev {
            Event::Start(t) => self.start(t),
            Event::End(t) => self.end(t),
            Event::Text(t) => self.text(&t),
            Event::Code(t) => {
                if let Some((_, alt, _)) = self.image.as_mut() {
                    alt.push_str(&t);
                } else {
                    self.runs.push(Run { text: t.to_string(), code: true, ..self.style.clone() });
                }
            }
            Event::InlineMath(t) => self.math_run(&t),
            Event::DisplayMath(t) => {
                // Display math is a block of its own, except where only inline text fits.
                if self.table.is_some() || self.in_heading || self.image.is_some() || self.in_summary {
                    self.math_run(&t);
                } else {
                    self.flush();
                    let tex = t.trim().to_string();
                    self.push(Block::Math { text: tex_pretty(&tex), tex });
                }
            }
            Event::SoftBreak | Event::HardBreak if self.callout_line() => {}
            Event::SoftBreak => self.text(" "),
            Event::HardBreak => self.text("\n"),
            Event::Rule => {
                self.flush();
                self.push(Block::Rule);
            }
            Event::TaskListMarker(done) => {
                if let Some(Frame::Item(task, no, _)) = self.stack.last_mut() {
                    *task = Some(done);
                    *no = self.tasks;
                }
                self.tasks += 1;
            }
            Event::FootnoteReference(label) => {
                let key = label.to_lowercase();
                let n = match self.refs.iter().position(|r| *r == key) {
                    Some(i) => i + 1,
                    None => {
                        self.refs.push(key.clone());
                        self.refs.len()
                    }
                };
                self.runs.push(Run { text: n.to_string(), sup: true, link: Some(format!("#fn-{key}")), ..Default::default() });
            }
            Event::InlineHtml(h) => self.html(&h, false),
            Event::Html(h) => self.html_block(&h),
        }
    }

    /// Whether a container may open: not past `MAX_NEST` (it is then counted in `flat`). An item
    /// (a definition) always opens in an open list (definition list), which has no blocks of
    /// its own to take the text.
    fn may_nest(&mut self, t: &Tag<'_>) -> bool {
        let filler = match (t, self.stack.last()) {
            (Tag::Item, Some(Frame::List(..))) | (Tag::DefinitionListDefinition, Some(Frame::DefList(_))) => true,
            _ => false,
        };
        if self.flat > 0 || (self.stack.len() > MAX_NEST && !filler) {
            self.flat += 1;
            self.flush();
            return false;
        }
        true
    }

    /// A container ends that `may_nest` did not open.
    fn unnest(&mut self) -> bool {
        if self.flat == 0 {
            return false;
        }
        self.flat -= 1;
        self.flush();
        true
    }

    fn start(&mut self, t: Tag<'_>) {
        if matches!(t, Tag::BlockQuote(_) | Tag::List(_) | Tag::Item | Tag::FootnoteDefinition(_) | Tag::DefinitionList | Tag::DefinitionListDefinition) && !self.may_nest(&t) {
            return;
        }
        match t {
            Tag::Paragraph => {
                self.flush();
                self.style = Run::default();
                // A paragraph straight inside a list item: the list is loose.
                let n = self.stack.len();
                if n >= 2 && matches!(self.stack[n - 1], Frame::Item(..)) {
                    if let Frame::List(_, loose, _) = &mut self.stack[n - 2] {
                        *loose = true;
                    }
                }
            }
            Tag::Heading { .. } => {
                self.flush();
                self.style = Run::default();
                self.in_heading = true;
            }
            Tag::BlockQuote(kind) => {
                self.flush();
                self.stack.push(Frame::Quote(kind, vec![]));
            }
            Tag::CodeBlock(kind) => {
                self.flush();
                let lang = match kind {
                    CodeBlockKind::Fenced(l) => l.split([' ', ',', '{']).next().unwrap_or("").to_string(),
                    CodeBlockKind::Indented => String::new(),
                };
                self.code = Some((lang, String::new()));
            }
            Tag::HtmlBlock => {
                self.flush();
                self.html_buf = Some(String::new());
            }
            Tag::List(start) => {
                self.flush();
                self.stack.push(Frame::List(start, false, vec![]));
            }
            Tag::Item => {
                self.flush();
                self.style = Run::default();
                self.stack.push(Frame::Item(None, 0, vec![]));
            }
            Tag::FootnoteDefinition(label) => {
                self.flush();
                self.stack.push(Frame::Note(label.to_lowercase(), vec![]));
            }
            Tag::Table(align) => {
                self.flush();
                self.table = Some(Table { align, ..Default::default() });
            }
            Tag::TableHead | Tag::TableRow => {
                if let Some(t) = self.table.as_mut() {
                    t.row.clear();
                }
            }
            Tag::TableCell => {
                self.runs.clear();
                self.style = Run::default();
            }
            Tag::Emphasis => self.style.italic = true,
            Tag::Strong => self.style.strong = true,
            Tag::Strikethrough => self.style.strike = true,
            // `<name@example.com>` comes without its scheme.
            Tag::Link { link_type: LinkType::Email, dest_url, .. } if !dest_url.to_ascii_lowercase().starts_with("mailto:") => self.style.link = Some(format!("mailto:{dest_url}")),
            Tag::Link { dest_url, .. } => self.style.link = Some(dest_url.to_string()),
            Tag::Image { dest_url, title, .. } => self.image = Some((dest_url.to_string(), String::new(), title.to_string())),
            Tag::DefinitionList => {
                self.flush();
                self.stack.push(Frame::DefList(vec![]));
            }
            Tag::DefinitionListTitle => {
                self.flush();
                self.style = Run::default();
            }
            Tag::DefinitionListDefinition => {
                self.flush();
                self.style = Run::default();
                self.stack.push(Frame::Def(vec![]));
            }
            _ => {}
        }
    }

    fn end(&mut self, t: TagEnd) {
        if matches!(t, TagEnd::BlockQuote(_) | TagEnd::List(_) | TagEnd::Item | TagEnd::FootnoteDefinition | TagEnd::DefinitionList | TagEnd::DefinitionListDefinition) && self.unnest() {
            return;
        }
        match t {
            TagEnd::Paragraph => {
                self.callout_line();
                self.flush();
            }
            TagEnd::Heading(level) => {
                self.in_heading = false;
                let runs = self.take_runs();
                let slug = self.slug(&runs);
                if let Some(at) = self.head_at.take() {
                    let title: String = runs.iter().filter(|r| r.image.is_none()).map(|r| r.text.as_str()).collect();
                    let title = title.split_whitespace().collect::<Vec<_>>().join(" ");
                    self.heads.push(HeadingRef { level: level as u8, title, slug: slug.clone(), at });
                }
                self.push(Block::Heading { level: level as u8, runs, slug });
            }
            TagEnd::BlockQuote(_) => {
                self.close_md();
                match self.pop_if(|f| matches!(f, Frame::Quote(..) | Frame::Callout(..))) {
                    Some(Frame::Quote(kind, blocks)) => self.push(Block::Quote { kind, blocks }),
                    Some(Frame::Callout(no, kind, title, fold, blocks)) => self.push(Block::Callout { no, kind, title, fold, blocks }),
                    _ => {}
                }
            }
            TagEnd::CodeBlock => {
                if let Some((lang, text)) = self.code.take() {
                    if lang.eq_ignore_ascii_case("math") {
                        let tex = text.trim().to_string();
                        self.push(Block::Math { text: tex_pretty(&tex), tex });
                    } else {
                        self.push(Block::Code { lang, text });
                    }
                }
            }
            TagEnd::Item => {
                self.close_md();
                if let Some(Frame::Item(task, no, blocks)) = self.pop_if(|f| matches!(f, Frame::Item(..))) {
                    if let Some(Frame::List(_, _, items)) = self.stack.last_mut() {
                        items.push(Item { task, no, blocks });
                    }
                }
            }
            TagEnd::List(_) => {
                self.close_md();
                if let Some(Frame::List(start, loose, items)) = self.pop_if(|f| matches!(f, Frame::List(..))) {
                    self.push(Block::List { start, loose, items });
                }
            }
            TagEnd::FootnoteDefinition => {
                self.close_md();
                if let Some(Frame::Note(label, blocks)) = self.pop_if(|f| matches!(f, Frame::Note(..))) {
                    self.notes.push((label, blocks));
                }
            }
            TagEnd::TableCell => {
                let runs = self.take_runs();
                if let Some(t) = self.table.as_mut() {
                    t.row.push(runs);
                }
            }
            TagEnd::TableHead => {
                if let Some(t) = self.table.as_mut() {
                    t.head = std::mem::take(&mut t.row);
                }
            }
            TagEnd::TableRow => {
                if let Some(t) = self.table.as_mut() {
                    let row = std::mem::take(&mut t.row);
                    t.rows.push(row);
                }
            }
            TagEnd::Table => {
                if let Some(t) = self.table.take() {
                    self.push(Block::Table { align: t.align, head: t.head, rows: t.rows });
                }
            }
            TagEnd::Emphasis => self.style.italic = false,
            TagEnd::Strong => self.style.strong = false,
            TagEnd::Strikethrough => self.style.strike = false,
            TagEnd::Link => self.style.link = None,
            TagEnd::Image => {
                if let Some((url, alt, title)) = self.image.take() {
                    self.runs.push(Run { text: alt, image: Some(url), link: self.style.link.clone(), title: Some(title), ..Default::default() });
                }
            }
            TagEnd::DefinitionListTitle => {
                let runs = self.take_runs();
                if let Some(Frame::DefList(entries)) = self.stack.last_mut() {
                    entries.push((runs, vec![]));
                } else if !runs.is_empty() {
                    self.push(Block::Para(runs));
                }
            }
            TagEnd::DefinitionListDefinition => {
                self.close_md();
                if let Some(Frame::Def(blocks)) = self.pop_if(|f| matches!(f, Frame::Def(_))) {
                    if let Some(Frame::DefList(entries)) = self.stack.last_mut() {
                        match entries.last_mut() {
                            Some((_, defs)) => defs.push(blocks),
                            None => entries.push((vec![], vec![blocks])),
                        }
                    }
                }
            }
            TagEnd::DefinitionList => {
                self.close_md();
                if let Some(Frame::DefList(entries)) = self.pop_if(|f| matches!(f, Frame::DefList(_))) {
                    if !entries.is_empty() {
                        self.push(Block::DefList(entries));
                    }
                }
            }
            _ => {}
        }
    }

    fn math_run(&mut self, t: &str) {
        if let Some((_, alt, _)) = self.image.as_mut() {
            alt.push_str(t);
        } else {
            self.runs.push(Run { text: tex_pretty(t.trim()), math: true, ..self.style.clone() });
        }
    }

    fn pop_if(&mut self, f: impl Fn(&Frame) -> bool) -> Option<Frame> {
        if self.stack.len() > 1 && self.stack.last().is_some_and(f) {
            self.stack.pop()
        } else {
            None
        }
    }

    /// Index of the innermost Markdown frame.
    fn md_top(&self) -> usize {
        self.stack.iter().rposition(|f| !f.is_html()).unwrap_or(0)
    }

    /// A Markdown container ends: close the HTML elements left open inside it.
    fn close_md(&mut self) {
        self.flush();
        let m = self.md_top();
        while self.html.last().is_some_and(|o| o.depth > m) {
            if let Some(o) = self.html.pop() {
                self.close_open(o);
            }
        }
    }

    fn html(&mut self, s: &str, block: bool) {
        for tok in html_tokens(s) {
            match tok {
                Tok::Text(t) => self.html_text(t),
                Tok::Tag(t) => self.html_tag(t, block),
            }
        }
    }

    /// A raw HTML block, like GitHub shows it: known tags are followed, other tags dropped, text kept.
    fn html_block(&mut self, s: &str) {
        self.html(s, true);
        if self.in_summary {
            self.end_summary();
        }
        if let Some(t) = self.pre.take() {
            self.push(Block::Code { lang: String::new(), text: t.trim_matches('\n').to_string() });
        }
        self.skip = None;
        self.flush();
        self.style = Run::default();
    }

    fn html_text(&mut self, t: &str) {
        if self.skip.is_some() {
            return;
        }
        let t = decode_entities(t);
        if let Some(pre) = self.pre.as_mut() {
            pre.push_str(&t);
            return;
        }
        // HTML folds runs of white space into one space (but keeps &nbsp;).
        let mut s = String::with_capacity(t.len());
        for c in t.chars() {
            if c.is_ascii_whitespace() {
                if !s.ends_with(' ') {
                    s.push(' ');
                }
            } else {
                s.push(c);
            }
        }
        self.text(&s);
    }

    fn html_tag(&mut self, inner: &str, block: bool) {
        let (name, closing, rest) = split_tag(inner);
        let name = name.as_str();
        if let Some(s) = &self.skip {
            if closing && name == s.as_str() {
                self.skip = None;
            }
            return;
        }
        if self.pre.is_some() {
            if closing && name == "pre" {
                if let Some(t) = self.pre.take() {
                    self.push(Block::Code { lang: String::new(), text: t.trim_matches('\n').to_string() });
                }
            }
            return;
        }
        let level = heading_level(name);
        match name {
            "script" | "style" | "title" | "head" | "template" if !closing => self.skip = Some(name.to_string()),
            "br" => self.text("\n"),
            "img" if !closing => self.html_img(rest),
            "a" => self.style.link = if closing { None } else { attr(rest, "href") },
            "b" | "strong" => self.style.strong = !closing,
            "i" | "em" | "cite" => self.style.italic = !closing,
            "s" | "del" | "strike" => self.style.strike = !closing,
            "code" | "kbd" | "tt" | "samp" => self.style.code = !closing,
            "sup" | "sub" => self.style.sup = !closing,
            _ if !block => {}
            _ if level.is_some() && self.in_summary => self.style.strong = !closing,
            "hr" => {
                self.flush();
                self.push(Block::Rule);
            }
            "pre" if !closing => {
                self.flush();
                self.pre = Some(String::new());
            }
            "summary" if closing => self.end_summary(),
            "summary" => {
                self.flush();
                self.in_summary = true;
            }
            _ if HTML_CONTAINERS.contains(&name) => {
                if closing {
                    self.html_close(name);
                } else {
                    self.html_open(name, rest, level);
                }
            }
            _ if HTML_BREAKS.contains(&name) => {
                self.flush();
                if name == "li" && !closing {
                    self.text("• ");
                }
            }
            _ => {}
        }
    }

    fn html_img(&mut self, rest: &str) {
        let at = attrs(rest);
        let get = |k: &str| at.iter().find(|(n, _)| n == k).map(|(_, v)| v.clone());
        let Some(src) = get("src") else { return };
        let width = get("width").filter(|w| !w.contains('%')).and_then(|w| w.trim().trim_end_matches(|c: char| !c.is_ascii_digit()).parse::<f32>().ok()).filter(|w| w.is_finite() && *w > 0.0);
        self.runs.push(Run { text: get("alt").unwrap_or_default(), image: Some(src), width, link: self.style.link.clone(), title: get("title"), ..Default::default() });
    }

    fn html_open(&mut self, name: &str, rest: &str, heading: Option<u8>) {
        self.flush();
        let center = name == "center" || attr(rest, "align").is_some_and(|v| v.eq_ignore_ascii_case("center"));
        let depth = self.stack.len();
        let frame = if depth > MAX_NEST {
            false
        } else if name == "details" {
            self.stack.push(Frame::Details(self.folds, vec![], attr(rest, "open").is_some(), vec![]));
            self.folds += 1;
            true
        } else if center {
            self.stack.push(Frame::Center(vec![]));
            true
        } else {
            false
        };
        self.html.push(Open { name: name.to_string(), depth, frame, heading });
    }

    fn html_close(&mut self, name: &str) {
        // Only elements opened inside the current Markdown container can close here.
        let m = self.md_top();
        match self.html.iter().rposition(|o| o.name == name && o.depth > m) {
            Some(k) => {
                while self.html.len() > k {
                    if let Some(o) = self.html.pop() {
                        self.close_open(o);
                    }
                }
            }
            None => self.flush(),
        }
    }

    fn close_open(&mut self, o: Open) {
        match o.heading {
            Some(level) => {
                let runs = self.take_runs();
                if !runs.is_empty() {
                    let slug = self.slug(&runs);
                    self.push(Block::Heading { level, runs, slug });
                }
            }
            None => self.flush(),
        }
        if o.frame && self.stack.len() > o.depth && self.stack.last().is_some_and(Frame::is_html) {
            match self.stack.pop() {
                Some(Frame::Center(b)) if !b.is_empty() => self.push(Block::Center(b)),
                Some(Frame::Details(no, summary, open, blocks)) => self.push(Block::Details { no, summary, open, blocks }),
                _ => {}
            }
        }
    }

    fn end_summary(&mut self) {
        self.in_summary = false;
        let runs = self.take_runs();
        if let Some(Frame::Details(_, summary, _, _)) = self.stack.last_mut() {
            *summary = runs;
        } else if !runs.is_empty() {
            self.push(Block::Para(runs));
        }
    }

    fn finish(mut self) -> Vec<Block> {
        if let Some(s) = self.html_buf.take() {
            self.html_block(&s);
        }
        self.flush();
        while let Some(o) = self.html.pop() {
            self.close_open(o);
        }
        // pulldown-cmark balances its events, so this only folds in strays.
        while self.stack.len() > 1 {
            let b = match self.stack.pop() {
                Some(Frame::Quote(kind, blocks)) => Block::Quote { kind, blocks },
                Some(Frame::Callout(no, kind, title, fold, blocks)) => Block::Callout { no, kind, title, fold, blocks },
                Some(Frame::List(start, loose, items)) => Block::List { start, loose, items },
                Some(Frame::Item(task, no, blocks)) => Block::List { start: None, loose: false, items: vec![Item { task, no, blocks }] },
                Some(Frame::Center(b)) => Block::Center(b),
                Some(Frame::Details(no, summary, open, blocks)) => Block::Details { no, summary, open, blocks },
                Some(Frame::Note(label, blocks)) => {
                    self.notes.push((label, blocks));
                    continue;
                }
                Some(Frame::DefList(entries)) => Block::DefList(entries),
                Some(Frame::Def(blocks)) => {
                    if let Some(Frame::DefList(entries)) = self.stack.last_mut() {
                        match entries.last_mut() {
                            Some((_, defs)) => defs.push(blocks),
                            None => entries.push((vec![], vec![blocks])),
                        }
                        continue;
                    }
                    Block::DefList(vec![(vec![], vec![blocks])])
                }
                Some(Frame::Root(_)) | None => break,
            };
            self.push(b);
        }
        // Footnotes go last, numbered by first reference; unreferenced ones are dropped, like GitHub.
        let mut notes = vec![];
        for r in std::mem::take(&mut self.refs) {
            if let Some(i) = self.notes.iter().position(|(l, _)| *l == r) {
                notes.push(self.notes.remove(i));
            }
        }
        if !notes.is_empty() {
            self.push(Block::Footnotes(notes));
        }
        match self.stack.pop() {
            Some(Frame::Root(b)) => b,
            _ => vec![],
        }
    }
}

/// The Markdown options the preview reads with (GFM, math, footnotes, definition lists…), for
/// callers that parse the same text and must see the same blocks.
pub fn options() -> Options {
    md_opts()
}

fn md_opts() -> Options {
    Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TASKLISTS | Options::ENABLE_FOOTNOTES | Options::ENABLE_GFM | Options::ENABLE_MATH | Options::ENABLE_DEFINITION_LIST
}

/// The part of `text` read as Markdown (BOM and front matter left out): its byte offset in
/// `text`, the front matter's YAML if any, and the body.
pub fn split_body(text: &str) -> (usize, Option<&str>, &str) {
    let t = text.strip_prefix('\u{feff}').unwrap_or(text);
    match front_matter(t) {
        Some((yaml, rest)) => (text.len() - rest.len(), Some(yaml), rest),
        None => (text.len() - t.len(), None, t),
    }
}

fn parse(text: &str) -> Vec<Block> {
    let mut p = Parse { stack: vec![Frame::Root(vec![])], ..Default::default() };
    let (_, yaml, body) = split_body(text);
    if let Some(yaml) = yaml {
        p.push(Block::Code { lang: "yaml".into(), text: yaml.to_string() });
    }
    for ev in Parser::new_ext(body, md_opts()) {
        p.event(ev);
    }
    p.finish()
}

/// The Markdown headings of `text` in source order (raw HTML headings left out), with the
/// titles and anchors the preview gives them. Headings with no text are included.
pub fn headings(text: &str) -> Vec<HeadingRef> {
    let mut p = Parse { stack: vec![Frame::Root(vec![])], ..Default::default() };
    let (off, _, body) = split_body(text);
    for (ev, r) in Parser::new_ext(body, md_opts()).into_offset_iter() {
        if matches!(ev, Event::Start(Tag::Heading { .. })) {
            p.head_at = Some(off + r.start);
        }
        p.event(ev);
    }
    std::mem::take(&mut p.heads)
}

/// The task list markers of `text` in source order, as the preview numbers them (`Click::Task`):
/// the byte range of each marker (it contains the `[ ]` or `[x]`) and whether it is checked.
pub fn task_markers(text: &str) -> Vec<(std::ops::Range<usize>, bool)> {
    let (off, _, body) = split_body(text);
    Parser::new_ext(body, md_opts())
        .into_offset_iter()
        .filter_map(|(ev, r)| match ev {
            Event::TaskListMarker(done) => Some((r.start + off..r.end + off, done)),
            _ => None,
        })
        .collect()
}

/// YAML front matter (`---` … `---` at the very top) and the text after it. Done here because
/// pulldown-cmark's metadata option also catches `---` pairs in the middle of a document.
fn front_matter(text: &str) -> Option<(&str, &str)> {
    let rest = text.strip_prefix("---\n").or_else(|| text.strip_prefix("---\r\n"))?;
    let mut pos = 0;
    for line in rest.split_inclusive('\n') {
        let l = line.trim_end();
        if pos == 0 && (l.is_empty() || l == "---") {
            return None;
        }
        if pos > 0 && (l == "---" || l == "...") {
            return Some((&rest[..pos], &rest[pos + line.len()..]));
        }
        pos += line.len();
    }
    None
}

/// Drops blank runs at both ends and trims the outer white space of the text left.
fn trim_runs(mut runs: Vec<Run>) -> Vec<Run> {
    let plain = |r: &Run| r.image.is_none() && !r.code && !r.math;
    let blank = |r: &Run| plain(r) && r.text.trim().is_empty();
    let lead = runs.iter().take_while(|r| blank(r)).count();
    runs.drain(..lead);
    while runs.last().is_some_and(blank) {
        runs.pop();
    }
    if let Some(r) = runs.first_mut().filter(|r| plain(r)) {
        r.text = r.text.trim_start().to_string();
    }
    if let Some(r) = runs.last_mut().filter(|r| plain(r)) {
        r.text = r.text.trim_end().to_string();
    }
    runs
}

/// Reads the head of a callout, `[!kind]`, `[!kind]+` or `[!kind]-`, at the start of a quote's first
/// line: the kind (lowercase), whether it folds and starts open, and where the title starts. None
/// for other text.
pub fn callout_head(s: &str) -> Option<(String, Option<bool>, usize)> {
    let rest = s.strip_prefix("[!")?;
    // Only as far as a kind can go: this runs again at every line of a quote.
    let end = rest.bytes().take(25).position(|b| b == b']')?;
    let kind = &rest[..end];
    if kind.is_empty() || !kind.bytes().all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_')) {
        return None;
    }
    let after = &rest[end + 1..];
    let fold = match after.as_bytes().first() {
        Some(b'+') => Some(true),
        Some(b'-') => Some(false),
        _ => None,
    };
    let after = if fold.is_some() { &after[1..] } else { after };
    let title = after.trim_start();
    // Something straight after the bracket is ordinary text ("[!note]s").
    if !after.is_empty() && title.len() == after.len() {
        return None;
    }
    Some((kind.to_ascii_lowercase(), fold, s.len() - title.len()))
}

/// Cuts `text` at its `==highlighted==` parts: (highlighted, text) pieces; None when there are
/// none. Like emphasis, the marks hug the text and stand apart from letters outside, so `a==b`
/// and `x == y` stay as they are.
pub fn mark_split(text: &str) -> Option<Vec<(bool, &str)>> {
    let mut out = vec![];
    let (mut last, mut from) = (0, 0);
    while let Some(i) = text[from..].find("==").map(|k| from + k) {
        let body = i + 2;
        let before = text[..i].chars().next_back();
        let opens = before.is_none_or(|c| !c.is_alphanumeric() && c != '=') && text[body..].chars().next().is_some_and(|c| !c.is_whitespace() && c != '=');
        let close = if opens {
            text[body..].match_indices("==").map(|(k, _)| body + k).find(|&k| {
                let after = text[k + 2..].chars().next();
                text[..k].chars().next_back().is_some_and(|c| !c.is_whitespace() && c != '=') && after.is_none_or(|c| !c.is_alphanumeric() && c != '=')
            })
        } else {
            None
        };
        // Whether a mark closes does not depend on where the text opened: none after this one means
        // none for the later ones, and looking again for each would be quadratic.
        if opens && close.is_none() {
            break;
        }
        match close {
            Some(k) => {
                if i > last {
                    out.push((false, &text[last..i]));
                }
                out.push((true, &text[body..k]));
                last = k + 2;
                from = last;
            }
            // Past the whole run of `=`.
            None => from = body + text[body..].len() - text[body..].trim_start_matches('=').len(),
        }
    }
    if out.is_empty() {
        return None;
    }
    if last < text.len() {
        out.push((false, &text[last..]));
    }
    Some(out)
}

/// `==text==` in plain text runs becomes highlighted text; code, math, images and links are left
/// alone.
fn mark_runs(runs: Vec<Run>) -> Vec<Run> {
    let mut out = Vec::with_capacity(runs.len());
    for r in runs {
        let plain = !r.code && !r.math && r.image.is_none() && r.link.is_none();
        match if plain { mark_split(&r.text) } else { None } {
            Some(parts) => out.extend(parts.into_iter().map(|(mark, t)| Run { text: t.to_string(), mark, ..r.clone() })),
            None => out.push(r),
        }
    }
    out
}

/// How many addresses that are not links after all are tried in one word: each try reads the rest
/// of the word, so without a limit `(http://(http://…` would take quadratic time.
const URL_TRIES: usize = 32;

/// Bare `http(s)://` and `www.` URLs in text become links, like GitHub's autolinks.
fn autolink(runs: Vec<Run>) -> Vec<Run> {
    let mut out = Vec::with_capacity(runs.len());
    for r in runs {
        if r.link.is_some() || r.code || r.math || r.image.is_some() || !(r.text.contains("http://") || r.text.contains("https://") || r.text.contains("www.")) {
            out.push(r);
            continue;
        }
        let t = r.text.as_str();
        let (mut last, mut i, mut tries) = (0, 0, 0);
        while i < t.len() {
            let rest = &t[i..];
            if rest.starts_with(char::is_whitespace) {
                tries = 0;
            }
            let starts = rest.starts_with("https://") || rest.starts_with("http://") || rest.starts_with("www.");
            let edge = t[..i].chars().next_back().is_none_or(|c| c.is_whitespace() || "*_~(\"'".contains(c));
            if starts && edge && tries < URL_TRIES {
                tries += 1;
                let end = rest.find(|c: char| c.is_whitespace() || c == '<').unwrap_or(rest.len());
                let mut url = &rest[..end];
                let mut extra = url.matches(')').count().saturating_sub(url.matches('(').count());
                loop {
                    let n = url.len();
                    url = url.trim_end_matches(['?', '!', '.', ',', ':', ';', '*', '_', '~', '\'', '"']);
                    if extra > 0 && url.ends_with(')') {
                        url = &url[..url.len() - 1];
                        extra -= 1;
                    }
                    if url.len() == n {
                        break;
                    }
                }
                let domain = url.trim_start_matches("https://").trim_start_matches("http://").split(['/', '?', '#']).next().unwrap_or("");
                if domain.contains('.') && !domain.starts_with('.') && !domain.ends_with('.') {
                    if i > last {
                        out.push(Run { text: t[last..i].to_string(), ..r.clone() });
                    }
                    let href = if url.starts_with("www.") { format!("http://{url}") } else { url.to_string() };
                    out.push(Run { text: url.to_string(), link: Some(href), ..r.clone() });
                    i += url.len();
                    last = i;
                    continue;
                }
            }
            i += rest.chars().next().map_or(1, char::len_utf8);
        }
        if last == 0 {
            out.push(r);
        } else if last < t.len() {
            let tail = t[last..].to_string();
            out.push(Run { text: tail, ..r });
        }
    }
    out
}

/// GitHub's most used emoji shortcodes (`:tada:` → 🎉).
const EMOJI: &[(&str, &str)] = &[
    ("+1", "👍"), ("-1", "👎"), ("thumbsup", "👍"), ("thumbsdown", "👎"), ("ok_hand", "👌"), ("clap", "👏"), ("wave", "👋"), ("raised_hands", "🙌"),
    ("pray", "🙏"), ("muscle", "💪"), ("point_right", "👉"), ("point_left", "👈"), ("point_up", "☝️"), ("point_down", "👇"), ("v", "✌️"), ("handshake", "🤝"),
    ("fist", "✊"), ("punch", "👊"), ("writing_hand", "✍️"), ("eyes", "👀"), ("brain", "🧠"), ("smile", "😄"), ("smiley", "😃"), ("grinning", "😀"),
    ("grin", "😁"), ("laughing", "😆"), ("joy", "😂"), ("rofl", "🤣"), ("wink", "😉"), ("blush", "😊"), ("innocent", "😇"), ("heart_eyes", "😍"),
    ("star_struck", "🤩"), ("kissing_heart", "😘"), ("yum", "😋"), ("stuck_out_tongue", "😛"), ("sunglasses", "😎"), ("nerd_face", "🤓"), ("thinking", "🤔"), ("neutral_face", "😐"),
    ("expressionless", "😑"), ("no_mouth", "😶"), ("smirk", "😏"), ("unamused", "😒"), ("roll_eyes", "🙄"), ("grimacing", "😬"), ("relieved", "😌"), ("pensive", "😔"),
    ("sleepy", "😪"), ("sleeping", "😴"), ("mask", "😷"), ("face_with_head_bandage", "🤕"), ("nauseated_face", "🤢"), ("exploding_head", "🤯"), ("cowboy_hat_face", "🤠"), ("partying_face", "🥳"),
    ("confused", "😕"), ("worried", "😟"), ("slightly_frowning_face", "🙁"), ("slightly_smiling_face", "🙂"), ("upside_down_face", "🙃"), ("open_mouth", "😮"), ("astonished", "😲"), ("flushed", "😳"),
    ("pleading_face", "🥺"), ("cry", "😢"), ("sob", "😭"), ("scream", "😱"), ("confounded", "😖"), ("disappointed", "😞"), ("sweat", "😓"), ("sweat_smile", "😅"),
    ("weary", "😩"), ("tired_face", "😫"), ("triumph", "😤"), ("rage", "😡"), ("angry", "😠"), ("skull", "💀"), ("poop", "💩"), ("hankey", "💩"),
    ("clown_face", "🤡"), ("ghost", "👻"), ("alien", "👽"), ("robot", "🤖"), ("smiley_cat", "😺"), ("see_no_evil", "🙈"), ("hear_no_evil", "🙉"), ("speak_no_evil", "🙊"),
    ("heart", "❤️"), ("orange_heart", "🧡"), ("yellow_heart", "💛"), ("green_heart", "💚"), ("blue_heart", "💙"), ("purple_heart", "💜"), ("black_heart", "🖤"), ("broken_heart", "💔"),
    ("sparkling_heart", "💖"), ("two_hearts", "💕"), ("100", "💯"), ("boom", "💥"), ("collision", "💥"), ("dizzy", "💫"), ("zzz", "💤"), ("speech_balloon", "💬"),
    ("tada", "🎉"), ("confetti_ball", "🎊"), ("balloon", "🎈"), ("gift", "🎁"), ("trophy", "🏆"), ("medal_sports", "🏅"), ("1st_place_medal", "🥇"), ("crown", "👑"),
    ("rocket", "🚀"), ("airplane", "✈️"), ("car", "🚗"), ("ship", "🚢"), ("construction", "🚧"), ("rotating_light", "🚨"), ("vertical_traffic_light", "🚦"), ("checkered_flag", "🏁"),
    ("triangular_flag_on_post", "🚩"), ("white_flag", "🏳️"), ("sparkles", "✨"), ("star", "⭐"), ("star2", "🌟"), ("fire", "🔥"), ("zap", "⚡"), ("snowflake", "❄️"),
    ("sunny", "☀️"), ("cloud", "☁️"), ("umbrella", "☔"), ("rainbow", "🌈"), ("ocean", "🌊"), ("earth_americas", "🌎"), ("earth_asia", "🌏"), ("globe_with_meridians", "🌐"),
    ("crescent_moon", "🌙"), ("seedling", "🌱"), ("herb", "🌿"), ("evergreen_tree", "🌲"), ("deciduous_tree", "🌳"), ("cactus", "🌵"), ("cherry_blossom", "🌸"), ("rose", "🌹"),
    ("sunflower", "🌻"), ("four_leaf_clover", "🍀"), ("maple_leaf", "🍁"), ("mushroom", "🍄"), ("bug", "🐛"), ("beetle", "🪲"), ("ant", "🐜"), ("bee", "🐝"),
    ("honeybee", "🐝"), ("butterfly", "🦋"), ("snail", "🐌"), ("snake", "🐍"), ("turtle", "🐢"), ("octopus", "🐙"), ("crab", "🦀"), ("whale", "🐳"),
    ("dolphin", "🐬"), ("fish", "🐟"), ("penguin", "🐧"), ("bird", "🐦"), ("owl", "🦉"), ("eagle", "🦅"), ("unicorn", "🦄"), ("horse", "🐴"),
    ("dog", "🐶"), ("cat", "🐱"), ("mouse", "🐭"), ("rabbit", "🐰"), ("fox_face", "🦊"), ("bear", "🐻"), ("panda_face", "🐼"), ("koala", "🐨"),
    ("tiger", "🐯"), ("lion", "🦁"), ("cow", "🐮"), ("pig", "🐷"), ("monkey", "🐒"), ("elephant", "🐘"), ("dragon", "🐉"), ("sauropod", "🦕"),
    ("coffee", "☕"), ("tea", "🍵"), ("beer", "🍺"), ("beers", "🍻"), ("wine_glass", "🍷"), ("cocktail", "🍸"), ("pizza", "🍕"), ("hamburger", "🍔"),
    ("fries", "🍟"), ("cake", "🍰"), ("birthday", "🎂"), ("cookie", "🍪"), ("doughnut", "🍩"), ("apple", "🍎"), ("banana", "🍌"), ("strawberry", "🍓"),
    ("lemon", "🍋"), ("avocado", "🥑"), ("hot_pepper", "🌶️"), ("popcorn", "🍿"), ("computer", "💻"), ("desktop_computer", "🖥️"), ("keyboard", "⌨️"), ("computer_mouse", "🖱️"),
    ("iphone", "📱"), ("phone", "☎️"), ("telephone", "☎️"), ("battery", "🔋"), ("electric_plug", "🔌"), ("floppy_disk", "💾"), ("cd", "💿"), ("dvd", "📀"),
    ("camera", "📷"), ("movie_camera", "🎥"), ("tv", "📺"), ("radio", "📻"), ("bulb", "💡"), ("flashlight", "🔦"), ("wrench", "🔧"), ("hammer", "🔨"),
    ("hammer_and_wrench", "🛠️"), ("gear", "⚙️"), ("nut_and_bolt", "🔩"), ("link", "🔗"), ("paperclip", "📎"), ("pushpin", "📌"), ("round_pushpin", "📍"), ("scissors", "✂️"),
    ("lock", "🔒"), ("unlock", "🔓"), ("key", "🔑"), ("old_key", "🗝️"), ("shield", "🛡️"), ("mag", "🔍"), ("mag_right", "🔎"), ("microscope", "🔬"),
    ("telescope", "🔭"), ("test_tube", "🧪"), ("dna", "🧬"), ("pill", "💊"), ("syringe", "💉"), ("package", "📦"), ("mailbox", "📫"), ("email", "📧"),
    ("envelope", "✉️"), ("inbox_tray", "📥"), ("outbox_tray", "📤"), ("memo", "📝"), ("pencil", "📝"), ("pencil2", "✏️"), ("black_nib", "✒️"), ("page_facing_up", "📄"),
    ("page_with_curl", "📃"), ("bookmark_tabs", "📑"), ("bookmark", "🔖"), ("label", "🏷️"), ("book", "📖"), ("open_book", "📖"), ("books", "📚"), ("notebook", "📓"),
    ("clipboard", "📋"), ("calendar", "📆"), ("date", "📅"), ("card_index", "📇"), ("file_folder", "📁"), ("open_file_folder", "📂"), ("card_index_dividers", "🗂️"), ("wastebasket", "🗑️"),
    ("chart_with_upwards_trend", "📈"), ("chart_with_downwards_trend", "📉"), ("bar_chart", "📊"), ("straight_ruler", "📏"), ("triangular_ruler", "📐"), ("hourglass", "⌛"), ("hourglass_flowing_sand", "⏳"), ("watch", "⌚"),
    ("alarm_clock", "⏰"), ("stopwatch", "⏱️"), ("timer_clock", "⏲️"), ("bell", "🔔"), ("no_bell", "🔕"), ("loudspeaker", "📢"), ("mega", "📣"), ("speaker", "🔈"),
    ("mute", "🔇"), ("musical_note", "🎵"), ("notes", "🎶"), ("art", "🎨"), ("video_game", "🎮"), ("dart", "🎯"), ("game_die", "🎲"), ("jigsaw", "🧩"),
    ("money_with_wings", "💸"), ("moneybag", "💰"), ("dollar", "💵"), ("credit_card", "💳"), ("gem", "💎"), ("house", "🏠"), ("office", "🏢"), ("building_construction", "🏗️"),
    ("factory", "🏭"), ("hospital", "🏥"), ("school", "🏫"), ("bank", "🏦"), ("world_map", "🗺️"), ("compass", "🧭"), ("mountain", "⛰️"), ("volcano", "🌋"),
    ("white_check_mark", "✅"), ("heavy_check_mark", "✔️"), ("ballot_box_with_check", "☑️"), ("x", "❌"), ("negative_squared_cross_mark", "❎"), ("heavy_multiplication_x", "✖️"), ("heavy_plus_sign", "➕"), ("heavy_minus_sign", "➖"),
    ("warning", "⚠️"), ("no_entry", "⛔"), ("no_entry_sign", "🚫"), ("stop_sign", "🛑"), ("exclamation", "❗"), ("heavy_exclamation_mark", "❗"), ("question", "❓"), ("grey_question", "❔"),
    ("grey_exclamation", "❕"), ("bangbang", "‼️"), ("interrobang", "⁉️"), ("information_source", "ℹ️"), ("bookmark_tabs", "📑"), ("recycle", "♻️"), ("copyright", "©️"), ("registered", "®️"),
    ("tm", "™️"), ("new", "🆕"), ("free", "🆓"), ("up", "🆙"), ("cool", "🆒"), ("ok", "🆗"), ("sos", "🆘"), ("soon", "🔜"),
    ("top", "🔝"), ("back", "🔙"), ("end", "🔚"), ("on", "🔛"), ("arrow_up", "⬆️"), ("arrow_down", "⬇️"), ("arrow_left", "⬅️"), ("arrow_right", "➡️"),
    ("arrow_upper_right", "↗️"), ("arrow_lower_right", "↘️"), ("arrows_counterclockwise", "🔄"), ("arrows_clockwise", "🔃"), ("leftwards_arrow_with_hook", "↩️"), ("arrow_right_hook", "↪️"), ("twisted_rightwards_arrows", "🔀"), ("repeat", "🔁"),
    ("heavy_dollar_sign", "💲"), ("red_circle", "🔴"), ("orange_circle", "🟠"), ("yellow_circle", "🟡"), ("green_circle", "🟢"), ("large_blue_circle", "🔵"), ("blue_circle", "🔵"), ("purple_circle", "🟣"),
    ("black_circle", "⚫"), ("white_circle", "⚪"), ("red_square", "🟥"), ("green_square", "🟩"), ("large_orange_diamond", "🔶"), ("large_blue_diamond", "🔷"), ("small_orange_diamond", "🔸"), ("small_blue_diamond", "🔹"),
    ("radio_button", "🔘"), ("one", "1️⃣"), ("two", "2️⃣"), ("three", "3️⃣"), ("four", "4️⃣"), ("five", "5️⃣"), ("keycap_ten", "🔟"), ("hash", "#️⃣"),
    ("lipstick", "💄"), ("art_palette", "🎨"), ("goal_net", "🥅"), ("soccer", "⚽"), ("basketball", "🏀"), ("tennis", "🎾"), ("runner", "🏃"), ("running", "🏃"),
    ("walking", "🚶"), ("dancer", "💃"), ("man_technologist", "👨‍💻"), ("woman_technologist", "👩‍💻"), ("technologist", "🧑‍💻"), ("construction_worker", "👷"), ("detective", "🕵️"), ("ninja", "🥷"),
    ("superhero", "🦸"), ("mage", "🧙"), ("busts_in_silhouette", "👥"), ("bust_in_silhouette", "👤"), ("family", "👪"), ("baby", "👶"), ("vietnam", "🇻🇳"), ("us", "🇺🇸"),
    ("jp", "🇯🇵"), ("cn", "🇨🇳"), ("kr", "🇰🇷"), ("fr", "🇫🇷"), ("de", "🇩🇪"), ("gb", "🇬🇧"), ("uk", "🇬🇧"), ("pirate_flag", "🏴‍☠️"),
    ("lady_beetle", "🐞"), ("adhesive_bandage", "🩹"), ("ambulance", "🚑"), ("fire_engine", "🚒"), ("police_car", "🚓"), ("bike", "🚲"), ("train", "🚋"), ("bus", "🚌"),
    ("rewind", "⏪"), ("fast_forward", "⏩"), ("arrow_forward", "▶️"), ("pause_button", "⏸️"), ("stop_button", "⏹️"), ("record_button", "⏺️"), ("arrow_double_up", "⏫"), ("arrow_double_down", "⏬"),
    ("heavy_check_mark_box", "✅"), ("thought_balloon", "💭"), ("left_speech_bubble", "🗨️"), ("bookmark_tab", "📑"), ("chart", "💹"), ("abacus", "🧮"), ("toolbox", "🧰"), ("magnet", "🧲"),
    ("bricks", "🧱"), ("broom", "🧹"), ("basket", "🧺"), ("soap", "🧼"), ("sponge", "🧽"), ("fire_extinguisher", "🧯"), ("shopping_cart", "🛒"), ("satellite", "📡"),
    ("crystal_ball", "🔮"), ("candle", "🕯️"), ("hourglass_done", "⌛"), ("pound", "💷"), ("yen", "💴"), ("euro", "💶"), ("handbag", "👜"), ("briefcase", "💼"),
    ("mortar_board", "🎓"), ("tophat", "🎩"), ("eyeglasses", "👓"), ("dark_sunglasses", "🕶️"), ("necktie", "👔"), ("shirt", "👕"), ("jeans", "👖"), ("athletic_shoe", "👟"),
    ("sweat_drops", "💦"), ("droplet", "💧"), ("dash", "💨"), ("anger", "💢"), ("hole", "🕳️"), ("bomb", "💣"), ("knife", "🔪"), ("dagger", "🗡️"),
    ("crossed_swords", "⚔️"), ("gun", "🔫"), ("bow_and_arrow", "🏹"), ("chains", "⛓️"), ("pick", "⛏️"), ("axe", "🪓"), ("scales", "⚖️"), ("balance_scale", "⚖️"),
];

fn emoji(name: &str) -> Option<&'static str> {
    static MAP: std::sync::OnceLock<HashMap<&'static str, &'static str>> = std::sync::OnceLock::new();
    MAP.get_or_init(|| EMOJI.iter().copied().collect()).get(name).copied()
}

/// `:shortcode:` → emoji in plain text; unknown codes (and times like 10:30:45) stay as they are.
fn emojify(s: &str) -> std::borrow::Cow<'_, str> {
    if !s.contains(':') {
        return s.into();
    }
    let b = s.as_bytes();
    let mut out = String::with_capacity(s.len());
    let (mut last, mut i) = (0, 0);
    while i < b.len() {
        if b[i] == b':' {
            let start = i + 1;
            let mut j = start;
            while j < b.len() && (b[j].is_ascii_lowercase() || b[j].is_ascii_digit() || matches!(b[j], b'_' | b'+' | b'-')) {
                j += 1;
            }
            if j > start && j < b.len() && b[j] == b':' {
                if let Some(e) = emoji(&s[start..j]) {
                    out.push_str(&s[last..i]);
                    out.push_str(e);
                    i = j + 1;
                    last = i;
                    continue;
                }
                // `a:b:tada:` — the closing colon may open the next code.
                i = j;
                continue;
            }
        }
        i += 1;
    }
    if last == 0 {
        return s.into();
    }
    out.push_str(&s[last..]);
    out.into()
}

/// Emoji shortcodes in text runs; code, math, images and bare URLs are left alone.
fn emojify_runs(mut runs: Vec<Run>) -> Vec<Run> {
    for r in &mut runs {
        if r.code || r.math || r.image.is_some() || r.link.as_deref() == Some(r.text.as_str()) {
            continue;
        }
        if let std::borrow::Cow::Owned(s) = emojify(&r.text) {
            r.text = s;
        }
    }
    runs
}

/// TeX commands shown as Unicode symbols.
const TEX_SYMBOLS: &[(&str, &str)] = &[
    ("alpha", "α"), ("beta", "β"), ("gamma", "γ"), ("delta", "δ"), ("epsilon", "ε"), ("varepsilon", "ε"), ("zeta", "ζ"), ("eta", "η"),
    ("theta", "θ"), ("vartheta", "ϑ"), ("iota", "ι"), ("kappa", "κ"), ("lambda", "λ"), ("mu", "μ"), ("nu", "ν"), ("xi", "ξ"),
    ("pi", "π"), ("varpi", "ϖ"), ("rho", "ρ"), ("sigma", "σ"), ("tau", "τ"), ("upsilon", "υ"), ("phi", "φ"), ("varphi", "φ"),
    ("chi", "χ"), ("psi", "ψ"), ("omega", "ω"), ("Gamma", "Γ"), ("Delta", "Δ"), ("Theta", "Θ"), ("Lambda", "Λ"), ("Xi", "Ξ"),
    ("Pi", "Π"), ("Sigma", "Σ"), ("Phi", "Φ"), ("Psi", "Ψ"), ("Omega", "Ω"), ("sum", "∑"), ("prod", "∏"), ("int", "∫"),
    ("iint", "∬"), ("oint", "∮"), ("partial", "∂"), ("nabla", "∇"), ("infty", "∞"), ("pm", "±"), ("mp", "∓"), ("times", "×"),
    ("div", "÷"), ("cdot", "·"), ("ast", "∗"), ("star", "⋆"), ("circ", "∘"), ("bullet", "•"), ("leq", "≤"), ("le", "≤"),
    ("geq", "≥"), ("ge", "≥"), ("neq", "≠"), ("ne", "≠"), ("approx", "≈"), ("sim", "∼"), ("simeq", "≃"), ("cong", "≅"),
    ("equiv", "≡"), ("propto", "∝"), ("ll", "≪"), ("gg", "≫"), ("to", "→"), ("rightarrow", "→"), ("leftarrow", "←"), ("gets", "←"),
    ("leftrightarrow", "↔"), ("Rightarrow", "⇒"), ("Leftarrow", "⇐"), ("Leftrightarrow", "⇔"), ("implies", "⟹"), ("iff", "⟺"), ("mapsto", "↦"), ("uparrow", "↑"),
    ("downarrow", "↓"), ("in", "∈"), ("notin", "∉"), ("ni", "∋"), ("subset", "⊂"), ("supset", "⊃"), ("subseteq", "⊆"), ("supseteq", "⊇"),
    ("cup", "∪"), ("cap", "∩"), ("setminus", "∖"), ("emptyset", "∅"), ("varnothing", "∅"), ("forall", "∀"), ("exists", "∃"), ("nexists", "∄"),
    ("neg", "¬"), ("lnot", "¬"), ("land", "∧"), ("wedge", "∧"), ("lor", "∨"), ("vee", "∨"), ("oplus", "⊕"), ("otimes", "⊗"),
    ("perp", "⊥"), ("parallel", "∥"), ("angle", "∠"), ("triangle", "△"), ("degree", "°"), ("prime", "′"), ("ldots", "…"), ("dots", "…"),
    ("cdots", "⋯"), ("vdots", "⋮"), ("ddots", "⋱"), ("hbar", "ℏ"), ("ell", "ℓ"), ("Re", "ℜ"), ("Im", "ℑ"), ("aleph", "ℵ"),
    ("langle", "⟨"), ("rangle", "⟩"), ("lfloor", "⌊"), ("rfloor", "⌋"), ("lceil", "⌈"), ("rceil", "⌉"), ("vert", "|"), ("mid", "∣"),
    ("lim", "lim"), ("max", "max"), ("min", "min"), ("sup", "sup"), ("inf", "inf"), ("log", "log"), ("ln", "ln"), ("exp", "exp"),
    ("sin", "sin"), ("cos", "cos"), ("tan", "tan"), ("det", "det"), ("deg", "deg"), ("gcd", "gcd"), ("mod", "mod"), ("bmod", "mod"),
    ("quad", "  "), ("qquad", "    "), ("cdotp", "·"), ("colon", ":"), ("lbrace", "{"), ("rbrace", "}"), ("backslash", "\\"), ("dagger", "†"),
];

fn tex_symbol(name: &str) -> Option<&'static str> {
    TEX_SYMBOLS.iter().find(|(n, _)| *n == name).map(|(_, v)| *v)
}

fn sup_char(c: char) -> Option<char> {
    Some(match c {
        '0' => '⁰', '1' => '¹', '2' => '²', '3' => '³', '4' => '⁴', '5' => '⁵', '6' => '⁶', '7' => '⁷', '8' => '⁸', '9' => '⁹',
        '+' => '⁺', '-' | '−' => '⁻', '=' => '⁼', '(' => '⁽', ')' => '⁾', 'n' => 'ⁿ', 'i' => 'ⁱ', 'T' => 'ᵀ', 'x' => 'ˣ', 'k' => 'ᵏ', '′' => '′',
        _ => return None,
    })
}

fn sub_char(c: char) -> Option<char> {
    Some(match c {
        '0' => '₀', '1' => '₁', '2' => '₂', '3' => '₃', '4' => '₄', '5' => '₅', '6' => '₆', '7' => '₇', '8' => '₈', '9' => '₉',
        '+' => '₊', '-' | '−' => '₋', '=' => '₌', '(' => '₍', ')' => '₎', 'a' => 'ₐ', 'e' => 'ₑ', 'i' => 'ᵢ', 'j' => 'ⱼ', 'k' => 'ₖ',
        'n' => 'ₙ', 'm' => 'ₘ', 'o' => 'ₒ', 'r' => 'ᵣ', 'x' => 'ₓ', 't' => 'ₜ', 's' => 'ₛ', 'p' => 'ₚ',
        _ => return None,
    })
}

/// One argument of a TeX command: a `{group}`, a `\command` or one character. Returns it and
/// the index after it.
fn tex_arg(c: &[char], mut i: usize) -> (String, usize) {
    while i < c.len() && c[i] == ' ' {
        i += 1;
    }
    match c.get(i) {
        Some('{') => {
            let (mut depth, st) = (0usize, i + 1);
            while i < c.len() {
                match c[i] {
                    '\\' => i += 1,
                    '{' => depth += 1,
                    '}' => {
                        depth -= 1;
                        if depth == 0 {
                            return (c[st..i].iter().collect(), i + 1);
                        }
                    }
                    _ => {}
                }
                i += 1;
            }
            (c[st.min(c.len())..].iter().collect(), c.len())
        }
        Some('\\') => {
            let st = i;
            i += 1;
            while i < c.len() && c[i].is_ascii_alphabetic() {
                i += 1;
            }
            if i == st + 1 && i < c.len() {
                i += 1;
            }
            (c[st..i].iter().collect(), i)
        }
        Some(&ch) => (ch.to_string(), i + 1),
        None => (String::new(), i),
    }
}

/// `x` as is when it is one symbol, else in brackets (for `a/b`, `√x`, `x^(…)`).
fn tex_wrap(x: &str) -> String {
    if x.chars().count() <= 1 || x.chars().all(|c| c.is_alphanumeric() || c == '.') {
        x.to_string()
    } else {
        format!("({x})")
    }
}

/// TeX math as readable text, not typeset: Greek letters and operators become Unicode, simple
/// powers and indices become ²/₁, `\frac{a}{b}` becomes a/b, `\sqrt{x}` √x. Anything it does not
/// know stays as written.
fn tex_pretty(tex: &str) -> String {
    tex_pretty_at(tex, 0)
}

/// `tex_pretty` of an argument `depth` groups deep: past 24 the TeX stays as written, so deeply
/// nested `\frac{\frac{…` cannot overflow the stack.
fn tex_pretty_at(tex: &str, depth: usize) -> String {
    if depth > 24 {
        return tex.to_string();
    }
    let c: Vec<char> = tex.chars().collect();
    let mut out = String::with_capacity(tex.len());
    let mut i = 0;
    while i < c.len() {
        let ch = c[i];
        match ch {
            '\\' => {
                let st = i + 1;
                let mut j = st;
                while j < c.len() && c[j].is_ascii_alphabetic() {
                    j += 1;
                }
                if j == st {
                    // `\{`, `\,`, `\\` …
                    match c.get(st) {
                        Some('\\') => out.push('\n'),
                        Some(',' | ';' | ':' | '!' | ' ') => out.push(' '),
                        Some(&o) => out.push(o),
                        None => out.push('\\'),
                    }
                    i = st + 1;
                    continue;
                }
                let name: String = c[st..j].iter().collect();
                i = j;
                match name.as_str() {
                    "frac" | "dfrac" | "tfrac" => {
                        let (a, k) = tex_arg(&c, i);
                        let (b, k) = tex_arg(&c, k);
                        out.push_str(&format!("{}/{}", tex_wrap(&tex_pretty_at(&a, depth + 1)), tex_wrap(&tex_pretty_at(&b, depth + 1))));
                        i = k;
                    }
                    "sqrt" => {
                        let (a, k) = tex_arg(&c, i);
                        out.push('√');
                        out.push_str(&tex_wrap(&tex_pretty_at(&a, depth + 1)));
                        i = k;
                    }
                    "mathbb" => {
                        let (a, k) = tex_arg(&c, i);
                        for x in a.chars() {
                            out.push(match x {
                                'R' => 'ℝ',
                                'N' => 'ℕ',
                                'Z' => 'ℤ',
                                'Q' => 'ℚ',
                                'C' => 'ℂ',
                                'P' => 'ℙ',
                                o => o,
                            });
                        }
                        i = k;
                    }
                    "text" | "textrm" | "textbf" | "textit" | "mathrm" | "mathbf" | "mathit" | "mathsf" | "mathtt" | "mathcal" | "operatorname" | "boldsymbol" | "bm" => {
                        let (a, k) = tex_arg(&c, i);
                        out.push_str(&if name.starts_with("text") { a } else { tex_pretty_at(&a, depth + 1) });
                        i = k;
                    }
                    "left" | "right" | "big" | "Big" | "bigg" | "Bigg" | "displaystyle" | "limits" | "nolimits" => {}
                    _ => match tex_symbol(&name) {
                        Some(s) => out.push_str(s),
                        None => {
                            out.push('\\');
                            out.push_str(&name);
                        }
                    },
                }
            }
            '^' | '_' => {
                let (a, k) = tex_arg(&c, i + 1);
                let a = tex_pretty_at(&a, depth + 1);
                let map = if ch == '^' { sup_char } else { sub_char };
                let small: Option<String> = if a.is_empty() { None } else { a.chars().map(map).collect() };
                match small {
                    Some(s) => out.push_str(&s),
                    None if a.chars().count() > 1 => out.push_str(&format!("{ch}({a})")),
                    None => {
                        out.push(ch);
                        out.push_str(&a);
                    }
                }
                i = k;
            }
            '{' | '}' => i += 1,
            '~' => {
                out.push(' ');
                i += 1;
            }
            _ => {
                out.push(ch);
                i += 1;
            }
        }
    }
    out
}

enum Tok<'a> {
    Text(&'a str),
    /// What is between `<` and `>`.
    Tag(&'a str),
}

/// Splits raw HTML into text and tags; comments and `<!…>` are dropped.
fn html_tokens(s: &str) -> Vec<Tok<'_>> {
    let b = s.as_bytes();
    let mut out = vec![];
    let mut i = 0;
    // Tags that never end: each was read to the end of the text, so after some the rest is text.
    let mut open = 0;
    while i < b.len() {
        if b[i] == b'<' && open < 64 {
            if s[i..].starts_with("<!--") {
                i = s[i + 4..].find("-->").map_or(b.len(), |k| i + 4 + k + 3);
                continue;
            }
            let next = b.get(i + 1).copied().unwrap_or(b' ');
            if next.is_ascii_alphabetic() || next == b'/' || next == b'!' || next == b'?' {
                let (mut q, mut j) = (0u8, i + 1);
                while j < b.len() {
                    let c = b[j];
                    if q != 0 {
                        if c == q {
                            q = 0;
                        }
                    } else if c == b'"' || c == b'\'' {
                        q = c;
                    } else if c == b'>' {
                        break;
                    }
                    j += 1;
                }
                if j < b.len() {
                    if next.is_ascii_alphabetic() || next == b'/' {
                        out.push(Tok::Tag(&s[i + 1..j]));
                    }
                    i = j + 1;
                    continue;
                }
                open += 1;
            }
        }
        let j = s[i..].char_indices().skip(1).find(|&(_, c)| c == '<').map_or(s.len(), |(k, _)| i + k);
        out.push(Tok::Text(&s[i..j]));
        i = j;
    }
    out
}

/// Tag name (lowercase), whether it closes, and the attribute text.
fn split_tag(inner: &str) -> (String, bool, &str) {
    let (closing, rest) = match inner.strip_prefix('/') {
        Some(r) => (true, r.trim_start()),
        None => (false, inner),
    };
    let n = rest.find(|c: char| c.is_ascii_whitespace() || c == '/').unwrap_or(rest.len());
    (rest[..n].to_ascii_lowercase(), closing, &rest[n..])
}

/// Attributes as (lowercase name, decoded value); a bare attribute has an empty value.
fn attrs(s: &str) -> Vec<(String, String)> {
    let b = s.as_bytes();
    let mut out = vec![];
    let mut i = 0;
    while i < b.len() {
        if b[i].is_ascii_whitespace() || b[i] == b'/' {
            i += 1;
            continue;
        }
        let st = i;
        while i < b.len() && !b[i].is_ascii_whitespace() && b[i] != b'=' && b[i] != b'/' {
            i += 1;
        }
        if i == st {
            i += 1;
            continue;
        }
        let name = s[st..i].to_ascii_lowercase();
        while i < b.len() && b[i].is_ascii_whitespace() {
            i += 1;
        }
        let mut val = String::new();
        if i < b.len() && b[i] == b'=' {
            i += 1;
            while i < b.len() && b[i].is_ascii_whitespace() {
                i += 1;
            }
            if i < b.len() && (b[i] == b'"' || b[i] == b'\'') {
                let q = b[i];
                let vs = i + 1;
                i = vs;
                while i < b.len() && b[i] != q {
                    i += 1;
                }
                val = decode_entities(&s[vs..i]);
                i += 1;
            } else {
                let vs = i;
                while i < b.len() && !b[i].is_ascii_whitespace() {
                    i += 1;
                }
                val = decode_entities(s[vs..i].trim_end_matches('/'));
            }
        }
        out.push((name, val));
    }
    out
}

fn attr(s: &str, key: &str) -> Option<String> {
    attrs(s).into_iter().find(|(k, _)| k == key).map(|(_, v)| v)
}

pub fn decode_entities(s: &str) -> String {
    if !s.contains('&') {
        return s.to_string();
    }
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        let tail = &rest[i..];
        let end = tail.char_indices().take(12).find(|&(_, c)| c == ';').map(|(k, _)| k);
        match end.and_then(|e| entity(&tail[1..e]).map(|c| (c, e))) {
            Some((c, e)) => {
                out.push(c);
                rest = &tail[e + 1..];
            }
            None => {
                out.push('&');
                rest = &tail[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

fn entity(name: &str) -> Option<char> {
    if let Some(num) = name.strip_prefix('#') {
        let n = match num.strip_prefix(['x', 'X']) {
            Some(h) => u32::from_str_radix(h, 16).ok()?,
            None => num.parse().ok()?,
        };
        return char::from_u32(n);
    }
    Some(match name {
        "amp" => '&',
        "lt" => '<',
        "gt" => '>',
        "quot" => '"',
        "apos" => '\'',
        "nbsp" => '\u{a0}',
        "copy" => '©',
        "reg" => '®',
        "trade" => '™',
        "mdash" => '—',
        "ndash" => '–',
        "hellip" => '…',
        "middot" => '·',
        "bull" => '•',
        "rarr" => '→',
        "larr" => '←',
        "times" => '×',
        "deg" => '°',
        "laquo" => '«',
        "raquo" => '»',
        _ => return None,
    })
}

fn heading_level(name: &str) -> Option<u8> {
    match name.as_bytes() {
        [b'h', d @ b'1'..=b'6'] => Some(d - b'0'),
        _ => None,
    }
}

/// What a click in the preview asks for.
pub enum Click {
    Link(String),
    /// A task checkbox: its number among `task_markers` (only from `markdown_tasks`).
    Task(usize),
}

pub struct Env<'a> {
    pub p: &'a Palette,
    pub base: Option<PathBuf>,
    pub images: &'a mut Images,
    pub click: Option<Click>,
    pub size: f32,
}

/// Drawing state handed down the block tree.
#[derive(Clone, Copy)]
struct Cx {
    fg: Color32,
    size: f32,
    /// List nesting, for bullet and number styles.
    depth: usize,
    center: bool,
    /// Inside a tight list item: blocks sit close together.
    tight: bool,
}

/// A parsed document, and the heights its top-level blocks had at `geom` (width, font size).
struct Doc {
    key: u64,
    blocks: Rc<Vec<Block>>,
    outline: Rc<Outline>,
    heights: Vec<f32>,
    geom: [f32; 2],
    /// Room left above the first block for the floating buttons (0 when they have their own).
    pad: f32,
    long: Rc<LongMap>,
}

/// Tables and lists with this many rows skip the ones out of view.
const LONG_ROWS: usize = 40;

/// What a long table or list measured when it was drawn: its columns (a table's natural widths, a
/// list's number column) and the height of each row (0: not drawn yet), and what they hold for.
#[derive(Default)]
struct Long {
    cols: Vec<f32>,
    cols_for: Vec<f32>,
    rows: Vec<f32>,
    rows_for: Vec<f32>,
}

/// By the address of the rows, which stay where they are as long as the document's blocks live.
type LongMap = RefCell<HashMap<usize, Long>>;

/// The measures of the long table or list `rows` of the document being drawn; put back with
/// `long_put`. None for a short one.
fn long_take<T>(rows: &[T]) -> Option<Long> {
    if rows.len() < LONG_ROWS {
        return None;
    }
    LONG.with_borrow(|m| m.as_ref().map(|m| m.borrow_mut().remove(&(rows.as_ptr() as usize)).unwrap_or_default()))
}

fn long_put<T>(rows: &[T], l: Option<Long>) {
    let Some(l) = l else { return };
    LONG.with_borrow(|m| m.as_ref().map(|m| m.borrow_mut().insert(rows.as_ptr() as usize, l)));
}

impl Long {
    /// Forgets the row heights when they were measured for something else; one per row after this.
    fn rows_for(&mut self, what: &[f32], n: usize) {
        if self.rows_for != what || self.rows.len() != n {
            self.rows_for = what.to_vec();
            self.rows = vec![0.0; n];
        }
    }
}

/// Text size and the width of a sample at it: another one once the fonts or the zoom change.
fn text_scale(ui: &egui::Ui, size: f32) -> [f32; 2] {
    [size, ui.fonts_mut(|f| f.layout_no_wrap("Ag漢ệ→".to_string(), egui::FontId::proportional(size), Color32::WHITE).size().x)]
}

thread_local! {
    // Parsed documents, most recent last: parsing runs once per text, not every frame.
    static DOCS: RefCell<Vec<Doc>> = const { RefCell::new(Vec::new()) };
    // Highlighted code blocks, by text, language, theme and size.
    static CODE_JOBS: RefCell<HashMap<u64, Arc<LayoutJob>>> = RefCell::new(HashMap::new());
    // The long tables and lists of the document being drawn.
    static LONG: RefCell<Option<Rc<LongMap>>> = const { RefCell::new(None) };
}

thread_local! {
    // Set while `markdown_tasks` draws: task checkboxes take clicks.
    static TASK_CLICKS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// `markdown` with clickable task checkboxes: a click sets `env.click` to `Click::Task(n)`,
/// the caller toggles marker `n` of `task_markers` in its source. No floating contents button:
/// the caller has its own.
pub fn markdown_tasks(ui: &mut egui::Ui, text: &str, env: &mut Env) {
    TASK_CLICKS.with(|c| c.set(true));
    draw(ui, text, env, false);
    TASK_CLICKS.with(|c| c.set(false));
}

/// Draws Markdown `text` as a column of readable width, centred in the scroll area.
pub fn markdown(ui: &mut egui::Ui, text: &str, env: &mut Env) {
    draw(ui, text, env, true);
}

fn draw(ui: &mut egui::Ui, text: &str, env: &mut Env, toc: bool) {
    let size = env.size;
    let key = key_of(text);
    // Centre in the scroll area's width, whatever margins the caller left.
    let clip = ui.clip_rect();
    let area = ui.stack().iter().find(|s| s.kind() == Some(egui::UiKind::ScrollArea)).map_or(ui.max_rect(), |s| s.max_rect);
    let (l, r) = (area.left().max(clip.left()), area.right().min(clip.right()));
    let w = (r - l - 48.0).min((size * 62.0).round()).max(160.0).round();
    let left = ((l + r - w) / 2.0).round();
    let geom = [w, size];
    let (blocks, outline, mut heights, long) = DOCS.with_borrow_mut(|docs| {
        let mut doc = match docs.iter().position(|d| d.key == key) {
            Some(i) => docs.remove(i),
            None => {
                let blocks = parse(text);
                let outline = Rc::new(outline(&blocks));
                // An edit changes one block or a few: the blocks before and after it keep the
                // heights the last document drawn at this size gave them, so the next frame
                // still skips what is off screen instead of laying out the whole text again.
                let heights = docs.last().filter(|d| d.geom == geom).map_or_else(Vec::new, |d| carry_heights(&d.blocks, &d.heights, &blocks));
                Doc { key, blocks: Rc::new(blocks), outline, heights, geom, pad: 0.0, long: Default::default() }
            }
        };
        let heights = if doc.geom == geom { std::mem::take(&mut doc.heights) } else { vec![] };
        let (blocks, outline, long) = (doc.blocks.clone(), doc.outline.clone(), doc.long.clone());
        docs.push(doc);
        if docs.len() > 8 {
            docs.remove(0);
        }
        (blocks, outline, heights, long)
    });
    heights.resize(blocks.len(), 0.0);
    // When the column reaches under the floating buttons, the text starts below them.
    let doc_top = ui.cursor().top();
    let bar_w = toolbar_width(ui, &outline, env, toc);
    let under = bar_w > 0.0 && left + w > r - 18.0 - bar_w - 8.0;
    let pad = if under { 34.0 } else { 0.0 };
    ui.add_space(pad);
    let top = ui.cursor().top();
    let rect = egui::Rect::from_min_size(egui::pos2(left, top), egui::vec2(w, ui.available_height().max(1.0)));
    ui.scope_builder(egui::UiBuilder::new().max_rect(rect), |ui| {
        ui.spacing_mut().item_spacing = egui::Vec2::ZERO;
        let cx = Cx { fg: env.p.fg, size, depth: 0, center: false, tight: false };
        LONG.set(Some(long));
        blocks_ui(ui, &blocks, env, cx, Some(&mut heights));
        LONG.set(None);
    });
    DOCS.with_borrow_mut(|docs| {
        if let Some(d) = docs.iter_mut().find(|d| d.key == key) {
            d.heights = heights;
            d.geom = geom;
            d.pad = pad;
        }
    });
    // Floating over the top-right corner of the visible part: contents and web images. Where
    // they would cover the text they scroll away with it, and come back while the pointer is at
    // the top of the view (or their menu is open).
    let mut view = egui::Rect::from_x_y_ranges(l..=r, clip.y_range());
    let strip = egui::Rect::from_min_max(view.min, egui::pos2(view.right(), view.top() + 56.0));
    if under && !ui.rect_contains_pointer(strip) && !egui::Popup::is_any_open(ui.ctx()) {
        view.min.y = view.top().min(doc_top - 18.0);
    }
    toolbar_ui(ui, &outline, env, view, toc);
    let ctx = ui.ctx().clone();
    // A bare `#` link goes back to the top of the document, as in a browser.
    if pending_anchor(&ctx).is_some_and(|a| a.is_empty()) {
        ctx.data_mut(|d| d.remove::<(String, u64)>(anchor_id()));
        ui.scroll_to_rect(egui::Rect::from_min_size(egui::pos2(left, top), egui::vec2(w, 1.0)).expand2(egui::vec2(0.0, 40.0)), Some(egui::Align::TOP));
    }
    // An anchor clicked in an earlier pass matched nothing: forget it.
    let pass = ctx.cumulative_pass_nr();
    if ctx.data(|d| d.get_temp::<(String, u64)>(anchor_id())).is_some_and(|(_, at)| at < pass) {
        ctx.data_mut(|d| d.remove::<(String, u64)>(anchor_id()));
    }
}

/// Where the headings of `text` sat when it was last drawn: (slug, distance from the top of the
/// document), top level only, in order. Empty when it was not drawn.
pub fn heading_tops(text: &str) -> Vec<(String, f32)> {
    let key = key_of(text);
    DOCS.with_borrow(|docs| docs.iter().rfind(|d| d.key == key).map_or_else(Vec::new, |d| tops(&d.blocks, &d.heights, d.geom[1], d.pad)))
}

fn tops(blocks: &[Block], heights: &[f32], size: f32, pad: f32) -> Vec<(String, f32)> {
    let cx = Cx { fg: Color32::BLACK, size, depth: 0, center: false, tight: false };
    let mut out = vec![];
    let mut y = pad;
    for (i, b) in blocks.iter().enumerate() {
        if i > 0 {
            y += gap(&blocks[i - 1], b, cx);
        }
        if let Block::Heading { slug, .. } = b {
            out.push((slug.clone(), y));
        }
        y += heights.get(i).copied().unwrap_or(0.0);
    }
    out
}

/// Heights for the blocks of `new` known from an older parse: the blocks the two share at the
/// start and at the end (equal blocks lay out the same); 0 (not known, drawn) for the rest.
fn carry_heights(old: &[Block], old_h: &[f32], new: &[Block]) -> Vec<f32> {
    let mut out = vec![0.0; new.len()];
    if old_h.len() != old.len() {
        return out;
    }
    let head = old.iter().zip(new).take_while(|(a, b)| a == b).count();
    out[..head].copy_from_slice(&old_h[..head]);
    let room = old.len().min(new.len()) - head;
    let tail = old.iter().rev().zip(new.iter().rev()).take(room).take_while(|(a, b)| a == b).count();
    out[new.len() - tail..].copy_from_slice(&old_h[old.len() - tail..]);
    out
}

/// What the toolbar needs from a document: its headings and its web images.
#[derive(Default, Debug, PartialEq)]
struct Outline {
    /// (level, text, slug) of the headings a click can scroll to.
    toc: Vec<(u8, String, String)>,
    /// Web image URLs (as fetched), each once.
    web: Vec<String>,
}

fn outline(blocks: &[Block]) -> Outline {
    let mut o = Outline::default();
    outline_into(blocks, &mut o, true);
    o
}

fn outline_into(blocks: &[Block], o: &mut Outline, toc: bool) {
    let runs = |o: &mut Outline, rs: &[Run]| {
        for r in rs {
            if let Some(f) = r.image.as_deref().filter(|u| is_remote(u) && !is_data(u)).and_then(fetch_url) {
                if !o.web.contains(&f) {
                    o.web.push(f);
                }
            }
        }
    };
    for b in blocks {
        match b {
            Block::Heading { level, runs: rs, slug } => {
                if toc {
                    let text: String = rs.iter().filter(|r| r.image.is_none()).map(|r| r.text.as_str()).collect();
                    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
                    if !text.is_empty() {
                        o.toc.push((*level, text, slug.clone()));
                    }
                }
                runs(o, rs);
            }
            Block::Para(rs) => runs(o, rs),
            Block::Quote { blocks, .. } | Block::Center(blocks) => outline_into(blocks, o, toc),
            Block::Callout { title, blocks, fold, .. } => {
                runs(o, title);
                // A folded callout may be closed: nothing in it to scroll to.
                outline_into(blocks, o, toc && fold.is_none());
            }
            Block::List { items, .. } => items.iter().for_each(|it| outline_into(&it.blocks, o, toc)),
            // Collapsed sections cannot be scrolled to.
            Block::Details { summary, blocks, .. } => {
                runs(o, summary);
                outline_into(blocks, o, false);
            }
            Block::Table { head, rows, .. } => head.iter().chain(rows.iter().flatten()).for_each(|c| runs(o, c)),
            Block::Footnotes(notes) => notes.iter().for_each(|(_, b)| outline_into(b, o, false)),
            Block::DefList(entries) => {
                for (term, defs) in entries {
                    runs(o, term);
                    defs.iter().for_each(|d| outline_into(d, o, toc));
                }
            }
            Block::Code { .. } | Block::Math { .. } | Block::Rule => {}
        }
    }
}

/// Width of the buttons `toolbar_ui` draws (0 when there are none).
fn toolbar_width(ui: &egui::Ui, outline: &Outline, env: &Env, toc: bool) -> f32 {
    let n = outline.web.iter().filter(|u| !env.images.allowed.contains(*u)).count();
    let toc_w = if toc && outline.toc.len() >= 2 { 30.0 } else { 0.0 };
    if n == 0 {
        return toc_w;
    }
    // As `kit::btn` measures a button with an icon and a label.
    let label = load_label(n);
    let w = ui.fonts_mut(|f| f.layout_no_wrap(label, egui::FontId::proportional(13.0), Color32::WHITE).size().x) + 46.0;
    if toc_w > 0.0 { w + 6.0 + toc_w } else { w }
}

/// The label of the button that loads `n` web images.
fn load_label(n: usize) -> String {
    if n == 1 { crate::i18n::t("Tải ảnh").to_string() } else { crate::i18n::tf(format!("Tải {n} ảnh")).to_string() }
}

/// The floating buttons at the top right of the preview: "Tải N ảnh" (web images not loaded yet)
/// and, with `toc`, the table of contents.
fn toolbar_ui(ui: &mut egui::Ui, outline: &Outline, env: &mut Env, view: egui::Rect, toc: bool) {
    let p = env.p;
    let pending: Vec<&String> = outline.web.iter().filter(|u| !env.images.allowed.contains(*u)).collect();
    let toc = toc && outline.toc.len() >= 2;
    if !toc && pending.is_empty() {
        return;
    }
    let rect = egui::Rect::from_min_max(egui::pos2(view.left() + 8.0, view.top() + 10.0), egui::pos2(view.right() - 18.0, view.top() + 40.0));
    let mut bar = ui.new_child(egui::UiBuilder::new().max_rect(rect).id_salt("md-toolbar").layout(egui::Layout::right_to_left(egui::Align::Center)));
    bar.spacing_mut().item_spacing = egui::vec2(6.0, 0.0);
    if toc {
        let b = crate::kit::btn(&mut bar, p, "list", "").on_hover_text(crate::i18n::t("Mục lục"));
        toc_popup(&b, &outline.toc, p);
    }
    if !pending.is_empty() {
        let label = load_label(pending.len());
        let b = crate::kit::btn(&mut bar, p, "image", &label).on_hover_text(crate::i18n::t("Tải các ảnh trên mạng của trang này (mỗi ảnh tối đa 10 MB)"));
        if b.clicked() {
            for u in pending {
                env.images.allowed.insert(u.clone());
            }
        }
    }
}

fn toc_popup(button: &egui::Response, toc: &[(u8, String, String)], p: &Palette) {
    egui::Popup::menu(button).align(egui::RectAlign::BOTTOM_END).gap(4.0).width(300.0).show(|ui| {
        ui.set_width(300.0);
        ui.add_space(2.0);
        ui.horizontal(|ui| {
            ui.add_space(8.0);
            ui.label(RichText::new(crate::i18n::t("Mục lục")).size(12.0).family(crate::theme::semibold()).color(p.fg3));
        });
        ui.add_space(4.0);
        let top = toc.iter().map(|t| t.0).min().unwrap_or(1);
        egui::ScrollArea::vertical().max_height(420.0).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            for (level, text, slug) in toc {
                let depth = level.saturating_sub(top).min(4) as f32;
                let (rect, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 28.0), egui::Sense::click());
                let (h, _) = crate::kit::anim(ui, &resp);
                if h > 0.0 {
                    ui.painter().rect_filled(rect, 5.0, p.bg3.gamma_multiply(h));
                }
                let (size, family, color) = match depth as u8 {
                    0 => (13.5, crate::theme::semibold(), p.fg),
                    1 => (13.0, egui::FontFamily::Proportional, p.fg),
                    _ => (12.5, egui::FontFamily::Proportional, p.fg2),
                };
                let x = rect.left() + 8.0 + depth * 14.0;
                let shown = crate::kit::elide(ui, text, rect.right() - x - 8.0, size);
                ui.painter().text(egui::pos2(x, rect.center().y), egui::Align2::LEFT_CENTER, shown, egui::FontId::new(size, family), crate::theme::mix(color, p.accent, h * 0.6));
                let resp = if resp.hovered() { resp.on_hover_text(text) } else { resp };
                if resp.clicked() {
                    goto_anchor(&resp.ctx, slug);
                }
            }
        });
    });
}

/// Draws a Mermaid diagram (a .mmd preview).
pub fn mermaid(ui: &mut egui::Ui, code: &str, env: &mut Env) {
    let cx = Cx { fg: env.p.fg, size: env.size, depth: 0, center: false, tight: false };
    diagram_ui(ui, code, env, cx, key_of(("mmd-file", code)));
}

/// `heights` (top level only): last frame's block heights, so blocks far off screen are skipped.
fn blocks_ui(ui: &mut egui::Ui, blocks: &[Block], env: &mut Env, cx: Cx, mut heights: Option<&mut Vec<f32>>) {
    // While a link is scrolling to an anchor, draw everything so the target is found.
    let cull = heights.is_some() && pending_anchor(ui.ctx()).is_none();
    let view = ui.clip_rect().expand2(egui::vec2(0.0, 300.0));
    for (i, b) in blocks.iter().enumerate() {
        if i > 0 {
            ui.add_space(gap(&blocks[i - 1], b, cx));
        }
        let top = ui.cursor().top();
        match heights.as_deref_mut() {
            Some(hs) => {
                if cull && hs[i] > 0.0 && (top > view.bottom() || top + hs[i] < view.top()) {
                    ui.add_space(hs[i]);
                    continue;
                }
                block_ui(ui, b, i, env, cx);
                hs[i] = ui.cursor().top() - top;
            }
            None => block_ui(ui, b, i, env, cx),
        }
    }
}

/// Space between two blocks, after GitHub's margins (1em, 1.5em before headings and rules).
fn gap(prev: &Block, cur: &Block, cx: Cx) -> f32 {
    let k = if cx.tight {
        // A nested list keeps the spacing its items have.
        if matches!(cur, Block::List { .. }) { 0.25 } else { 0.15 }
    } else {
        match (prev, cur) {
            (_, Block::Footnotes(_)) => 2.0,
            (_, Block::Heading { .. }) | (Block::Rule, _) | (_, Block::Rule) => 1.5,
            _ => 1.0,
        }
    };
    (cx.size * k).round()
}

fn block_ui(ui: &mut egui::Ui, b: &Block, i: usize, env: &mut Env, cx: Cx) {
    let p = env.p;
    let lh = (cx.size * 1.5).round();
    let side = if cx.center { 0.5 } else { 0.0 };
    match b {
        Block::Heading { level, runs, slug } => heading_ui(ui, *level, runs, slug, env, cx),
        Block::Para(runs) => match figure_caption(runs).filter(|_| runs.iter().any(|r| r.image.as_deref().is_some_and(|u| !matches!(source(u, env), Source::Text { .. })))) {
            Some(caption) => figure_ui(ui, runs, &caption, env, cx, lh, side),
            None => inline_ui(ui, runs, env, cx, lh, false, side),
        },
        Block::Code { lang, text } if lang.eq_ignore_ascii_case("mermaid") => diagram_ui(ui, text, env, cx, key_of(("mmd-code", text, i, cx.depth))),
        Block::Math { tex, text } => math_block_ui(ui, tex, text, env, cx, key_of(("math", tex, i, cx.depth))),
        Block::Code { lang, text } => code_ui(ui, lang, text, env, cx, key_of(("code", text, lang, i, cx.depth))),
        Block::Quote { kind, blocks } => quote_ui(ui, *kind, blocks, env, cx),
        Block::Callout { no, kind, title, fold, blocks } => callout_ui(ui, callout_style(kind, p.dark, p.fg2), title, *fold, blocks, env, cx, key_of(("callout", kind, blocks.len(), no))),
        Block::List { start, loose, items } => list_ui(ui, *start, *loose, items, env, cx),
        Block::Rule => {
            let (r, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), (cx.size * 0.25).round()), egui::Sense::hover());
            ui.painter().rect_filled(r, 2.0, p.border);
        }
        Block::Table { align, head, rows } => {
            let names: Vec<&str> = head.iter().flatten().map(|r| r.text.as_str()).collect();
            table_ui(ui, align, head, rows, env, cx, key_of(("table", names, rows.len(), i, cx.depth)));
        }
        Block::Center(inner) => blocks_ui(ui, inner, env, Cx { center: true, tight: false, ..cx }, None),
        Block::Details { no, summary, open, blocks } => details_ui(ui, summary, *open, blocks, env, cx, key_of(("details", no))),
        Block::Footnotes(notes) => footnotes_ui(ui, notes, env, cx),
        Block::DefList(entries) => deflist_ui(ui, entries, env, cx),
    }
}

/// Runs as wrapping text. `align` (0 left, 0.5 centre, 1 right) applies to the lines that fit.
fn inline_ui(ui: &mut egui::Ui, runs: &[Run], env: &mut Env, cx: Cx, lh: f32, strong: bool, align: f32) {
    if align <= 0.0 {
        row_ui(ui, runs, env, cx, lh, strong, 0.0);
        return;
    }
    for line in split_lines(runs) {
        if line.is_empty() {
            ui.add_space(lh);
            continue;
        }
        let w = runs_width(ui, &line, env, cx, lh, strong);
        let room = ui.available_width();
        // One run of plain text longer than the room (a table cell): egui aligns each of its lines.
        if let [r] = line.as_slice() {
            if w > room && !r.code && !r.math && !r.sup && r.link.is_none() && r.image.is_none() {
                let job = run_job(r, &r.text, env.p, cx, lh, strong);
                let side = if align >= 1.0 { egui::Align::Max } else { egui::Align::Center };
                ui.with_layout(egui::Layout::top_down(side), |ui| ui.add(egui::Label::new(job).wrap()));
                continue;
            }
        }
        row_ui(ui, &line, env, cx, lh, strong, if w < room { ((room - w) * align).floor() } else { 0.0 });
    }
}

fn row_ui(ui: &mut egui::Ui, runs: &[Run], env: &mut Env, cx: Cx, lh: f32, strong: bool, pad: f32) {
    // A wrapped layout's first row is at least `interact_size.y` tall: make it one text line.
    let old = ui.spacing().interact_size.y;
    ui.spacing_mut().interact_size.y = lh;
    ui.horizontal_wrapped(|ui| {
        if pad > 0.0 {
            ui.add_space(pad);
        }
        for (i, r) in runs.iter().enumerate() {
            run_ui(ui, r, env, cx, lh, strong);
            let g = italic_gap(r, runs.get(i + 1), cx.size);
            if g > 0.0 {
                ui.add_space(g);
            }
        }
    });
    ui.spacing_mut().interact_size.y = old;
}

/// Room after a slanted run whose last letter leans over the upright one that follows with no
/// space between ("*nghiêng*,").
fn italic_gap(r: &Run, next: Option<&Run>, size: f32) -> f32 {
    let slanted = |r: &Run| r.italic && !r.math && r.image.is_none();
    match next {
        Some(n) if slanted(r) && !slanted(n) && n.image.is_none() && !r.text.ends_with(char::is_whitespace) && !n.text.starts_with(char::is_whitespace) => (size * 0.12).round(),
        _ => 0.0,
    }
}

/// Runs cut at line breaks (for aligned text, aligned line by line).
fn split_lines(runs: &[Run]) -> Vec<Vec<Run>> {
    let mut lines = vec![vec![]];
    for r in runs {
        if r.image.is_some() || !r.text.contains('\n') {
            if let Some(l) = lines.last_mut() {
                l.push(r.clone());
            }
            continue;
        }
        for (k, part) in r.text.split('\n').enumerate() {
            if k > 0 {
                lines.push(vec![]);
            }
            if let Some(l) = lines.last_mut().filter(|_| !part.is_empty()) {
                l.push(Run { text: part.to_string(), ..r.clone() });
            }
        }
    }
    lines
}

fn run_ui(ui: &mut egui::Ui, r: &Run, env: &mut Env, cx: Cx, lh: f32, strong: bool) {
    if let Some(url) = &r.image {
        image_ui(ui, url, r, env, cx);
        return;
    }
    let job = run_job(r, &r.text, env.p, cx, lh, strong);
    let Some(url) = &r.link else {
        let resp = ui.add(egui::Label::new(job));
        pill_end(ui, r, resp.rect, lh);
        return;
    };
    let mut resp = ui.add(egui::Link::new(job));
    pill_end(ui, r, resp.rect, lh);
    if !url.starts_with('#') {
        resp = resp.on_hover_text(url.as_str());
    }
    // A footnote's "↩" scrolls back to its reference.
    if let Some(label) = url.strip_prefix("#fn-") {
        reveal(ui, &format!("fnref-{label}"), resp.rect, egui::Align::Center);
    }
    if resp.clicked() {
        follow(ui, url, env);
    }
}

/// A code or math pill that went on to another line ends at its last letter for the layout, not
/// at its right margin: leave that room, so the pill does not run into the next word.
fn pill_end(ui: &mut egui::Ui, r: &Run, rect: egui::Rect, lh: f32) {
    if (r.code || r.math) && rect.height() > lh * 1.5 {
        ui.add_space(if r.math { 3.0 } else { 4.0 });
    }
}

fn inline_code_bg(p: &Palette) -> Color32 {
    crate::theme::mix(p.bg, p.fg, if p.dark { 0.1 } else { 0.07 })
}

/// Behind `==highlighted==` text: a marker's yellow that the text still reads on.
fn mark_bg(p: &Palette) -> Color32 {
    crate::theme::mix(p.bg, Color32::from_rgb(0xff, 0xd3, 0x3d), if p.dark { 0.3 } else { 0.5 })
}

/// Math spans: a faint accent tint, so they read apart from `code`.
fn math_bg(p: &Palette) -> Color32 {
    crate::theme::mix(p.bg, p.accent, if p.dark { 0.13 } else { 0.07 })
}

fn math_fg(p: &Palette, fg: Color32) -> Color32 {
    crate::theme::mix(fg, p.accent, if p.dark { 0.3 } else { 0.4 })
}

/// `$$…$$`: the readable text centred in a tinted box, scrolling sideways when long; the copy
/// button copies the TeX.
fn math_block_ui(ui: &mut egui::Ui, tex: &str, text: &str, env: &mut Env, cx: Cx, salt: u64) {
    let p = env.p;
    let size = (cx.size * 1.05).round();
    let font = egui::FontId::monospace(size);
    let color = math_fg(p, cx.fg);
    let r = egui::Frame::new().fill(math_bg(p)).corner_radius(6).inner_margin(egui::Margin::symmetric(16, 12)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        let room = ui.available_width();
        egui::ScrollArea::horizontal().id_salt(("md-math", salt)).show(ui, |ui| {
            let mut job = LayoutJob::default();
            job.append(text, 0.0, TextFormat { font_id: font.clone(), color, line_height: Some((size * 1.5).round()), ..Default::default() });
            job.halign = egui::Align::Center;
            let w = ui.fonts_mut(|f| f.layout_job(job.clone())).size().x;
            ui.horizontal(|ui| {
                ui.add_space(((room - w) / 2.0).max(0.0).floor());
                ui.add(egui::Label::new(job).extend()).on_hover_text(tex);
            });
        });
    });
    copy_button(ui, r.response.rect, tex, salt, p);
}

/// One run as a layout job: a single font, colour and decoration.
fn run_job(r: &Run, text: &str, p: &Palette, cx: Cx, lh: f32, strong: bool) -> LayoutJob {
    let color = if r.link.is_some() { p.accent } else { cx.fg };
    let mut f = TextFormat { color, italics: r.italic, line_height: Some(lh), valign: egui::Align::Center, ..Default::default() };
    if r.math {
        f.font_id = egui::FontId::monospace((cx.size * 0.92 * 10.0).round() / 10.0);
        f.color = math_fg(p, color);
        f.italics = false;
        f.background = math_bg(p);
        f.background_margin = egui::Margin { left: 3, right: 3, top: 1, bottom: 1 };
        f.background_corner_radius = egui::CornerRadius::same(4);
        f.expand_bg = 0.0;
    } else if r.code {
        f.font_id = egui::FontId::monospace((cx.size * 0.87 * 10.0).round() / 10.0);
        f.background = inline_code_bg(p);
        // Side margins take layout room, so the pill never covers its neighbours.
        f.background_margin = egui::Margin { left: 4, right: 4, top: 1, bottom: 1 };
        f.background_corner_radius = egui::CornerRadius::same(4);
        f.expand_bg = 0.0;
    } else {
        let family = if r.strong || strong { crate::theme::semibold() } else { egui::FontFamily::Proportional };
        f.font_id = egui::FontId::new(if r.sup { (cx.size * 0.75).round() } else { cx.size }, family);
        if r.mark {
            f.background = mark_bg(p);
        }
    }
    if r.sup {
        // Without a line height the text keeps to the top of the row: raised.
        f.line_height = None;
        f.valign = egui::Align::TOP;
    }
    if r.strike {
        f.strikethrough = egui::Stroke::new(1.0, color);
    }
    // The rows a pill wraps onto start with its left margin too, not outside the column.
    let wrap_indent = if r.math || r.code { f32::from(f.background_margin.left) } else { 0.0 };
    let mut job = LayoutJob::single_section(text.to_string(), f);
    if let Some(s) = job.sections.first_mut() {
        s.wrap_indent = wrap_indent;
    }
    job
}

/// Width of runs laid out without wrapping (widest line), images at their drawn size.
fn runs_width(ui: &egui::Ui, runs: &[Run], env: &Env, cx: Cx, lh: f32, strong: bool) -> f32 {
    let (mut widest, mut line) = (0.0f32, 0.0f32);
    for (i, r) in runs.iter().enumerate() {
        if let Some(url) = &r.image {
            line += image_width(ui, r, url, env, cx);
            continue;
        }
        for (k, part) in r.text.split('\n').enumerate() {
            if k > 0 {
                widest = widest.max(line);
                line = 0.0;
            }
            if !part.is_empty() {
                let job = run_job(r, part, env.p, cx, lh, strong);
                line += ui.fonts_mut(|f| f.layout_job(job)).size().x;
            }
        }
        line += italic_gap(r, runs.get(i + 1), cx.size);
    }
    widest.max(line)
}

fn heading_ui(ui: &mut egui::Ui, level: u8, runs: &[Run], slug: &str, env: &mut Env, cx: Cx) {
    let p = env.p;
    let k = [2.0, 1.5, 1.25, 1.0, 0.875, 0.85][(level.clamp(1, 6) - 1) as usize];
    let size = (cx.size * k).round();
    let hx = Cx { size, fg: if level >= 6 { p.fg2 } else { cx.fg }, ..cx };
    let top = ui.cursor().top();
    inline_ui(ui, runs, env, hx, (size * 1.25).round(), true, if cx.center { 0.5 } else { 0.0 });
    if level <= 2 {
        ui.add_space((size * 0.3).round());
        let (r, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 1.0), egui::Sense::hover());
        ui.painter().hline(r.x_range(), r.center().y, egui::Stroke::new(1.0, crate::theme::mix(p.bg, p.border, 0.75)));
    }
    let rect = egui::Rect::from_x_y_ranges(ui.max_rect().x_range(), top..=ui.cursor().top());
    reveal(ui, slug, rect.expand(8.0), egui::Align::TOP);
    if !slug.is_empty() {
        let line = egui::Rect::from_min_size(egui::pos2(rect.left(), top), egui::vec2(rect.width(), (size * 1.25).round()));
        anchor_button(ui, line, slug, p);
    }
}

/// The text a heading's link button copies: its `#anchor`, as a link inside the document.
fn anchor_link(slug: &str) -> String {
    format!("#{slug}")
}

/// A "link" icon left of a heading, shown while the heading is hovered: copies `#slug` and
/// scrolls the heading to the top (as on GitHub).
fn anchor_button(ui: &mut egui::Ui, line: egui::Rect, slug: &str, p: &Palette) {
    let id = egui::Id::NULL.with(("md-anchor-link", slug));
    let now = ui.input(|i| i.time);
    let copied = ui.ctx().data(|d| d.get_temp::<f64>(id)).is_some_and(|t| now - t < 1.5);
    let r = egui::Rect::from_center_size(egui::pos2(line.left() - 13.0, line.center().y), egui::vec2(22.0, 22.0));
    let zone = egui::Rect::from_min_max(egui::pos2(r.left(), line.top()), line.max);
    if !copied && !ui.rect_contains_pointer(zone) {
        return;
    }
    let resp = ui.interact(r, id, egui::Sense::click());
    let (h, _) = crate::kit::anim(ui, &resp);
    if h > 0.0 {
        ui.painter().rect_filled(r, 5.0, p.bg3.gamma_multiply(h));
    }
    let (icon, color) = if copied { ("check", crate::kit::GREEN) } else { ("link", crate::theme::mix(p.fg3, p.accent, h)) };
    crate::icons::paint(ui, r, icon, 14.0, color);
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    let resp = resp.on_hover_text(if copied { crate::i18n::t("Đã chép liên kết") } else { crate::i18n::t("Chép liên kết tới mục này") });
    if resp.clicked() {
        ui.ctx().copy_text(anchor_link(slug));
        ui.ctx().data_mut(|d| d.insert_temp(id, now));
        goto_anchor(ui.ctx(), slug);
    }
    if copied {
        ui.ctx().request_repaint_after(std::time::Duration::from_millis(250));
    }
}

fn code_ui(ui: &mut egui::Ui, lang: &str, code: &str, env: &mut Env, cx: Cx, salt: u64) {
    let p = env.p;
    let size = (cx.size * 0.87 * 10.0).round() / 10.0;
    let text = code.trim_end_matches('\n');
    let job = code_job(text, lang, p, size, (size * 1.45).round());
    let r = egui::Frame::new().fill(p.bg2).corner_radius(6).inner_margin(egui::Margin::symmetric(14, 12)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        // Long lines scroll sideways instead of wrapping.
        egui::ScrollArea::horizontal().id_salt(("md-code", salt)).show(ui, |ui| {
            ui.add(egui::Label::new(job).extend());
        });
    });
    let frame = r.response.rect;
    if let Some(name) = lang_display(lang) {
        // The language in the top-right corner, moved left while the copy button shows.
        let hovered = ui.rect_contains_pointer(frame);
        let right = if hovered { frame.right() - 42.0 } else { frame.right() - 10.0 };
        let font = egui::FontId::proportional((cx.size * 0.72).round());
        let galley = ui.painter().layout_no_wrap(name, font, p.fg3);
        let pill = egui::Rect::from_min_size(egui::pos2(right - galley.size().x - 12.0, frame.top() + 7.0), egui::vec2(galley.size().x + 12.0, galley.size().y + 4.0));
        ui.painter().rect_filled(pill, 4.0, p.bg2);
        ui.painter().galley(pill.min + egui::vec2(6.0, 2.0), galley, p.fg3);
    }
    copy_button(ui, frame, text, salt, p);
}

/// The name shown on a code block for its fence language: well-known names spelled out, other
/// fences as written (cut to 20 characters); none for a bare fence.
fn lang_display(lang: &str) -> Option<String> {
    let l = lang.trim();
    if l.is_empty() {
        return None;
    }
    let name = match l.to_ascii_lowercase().as_str() {
        "rs" | "rust" => "Rust",
        "js" | "javascript" | "mjs" | "cjs" | "node" => "JavaScript",
        "ts" | "typescript" | "mts" | "cts" => "TypeScript",
        "jsx" => "JSX",
        "tsx" => "TSX",
        "py" | "python" | "python3" => "Python",
        "go" | "golang" => "Go",
        "sh" | "bash" | "shell" | "zsh" | "console" | "shell-session" => "Shell",
        "ps" | "ps1" | "powershell" | "pwsh" => "PowerShell",
        "bat" | "cmd" | "batch" => "Batch",
        "json" | "jsonc" | "json5" => "JSON",
        "yaml" | "yml" => "YAML",
        "toml" => "TOML",
        "ini" | "cfg" | "conf" => "INI",
        "html" | "htm" => "HTML",
        "xml" | "svg" => "XML",
        "css" => "CSS",
        "scss" | "sass" => "SCSS",
        "sql" | "mysql" | "pgsql" | "postgresql" | "sqlite" => "SQL",
        "md" | "markdown" => "Markdown",
        "c" | "h" => "C",
        "cpp" | "c++" | "cc" | "cxx" | "hpp" => "C++",
        "cs" | "csharp" | "c#" => "C#",
        "java" => "Java",
        "kt" | "kotlin" => "Kotlin",
        "swift" => "Swift",
        "rb" | "ruby" => "Ruby",
        "php" => "PHP",
        "lua" => "Lua",
        "dart" => "Dart",
        "vue" => "Vue",
        "graphql" | "gql" => "GraphQL",
        "dockerfile" | "docker" => "Dockerfile",
        "makefile" | "make" => "Makefile",
        "diff" | "patch" => "Diff",
        "mermaid" | "mmd" => "Mermaid",
        "txt" | "text" | "plain" | "plaintext" => "Text",
        _ => return Some(l.chars().take(20).collect()),
    };
    Some(name.to_string())
}

fn code_job(text: &str, lang: &str, p: &Palette, size: f32, lh: f32) -> Arc<LayoutJob> {
    let key = key_of((text, lang, p.dark, p.fg.to_array(), size.to_bits()));
    CODE_JOBS.with_borrow_mut(|jobs| {
        if let Some(j) = jobs.get(&key) {
            return j.clone();
        }
        if jobs.len() > 256 {
            jobs.clear();
        }
        let font = egui::FontId::monospace(size);
        let mut job = match lang.to_ascii_lowercase().as_str() {
            "diff" | "patch" => diff_job(text, p, &font),
            _ => syntax::job(text, lang_of(lang), &syntax::Colors::new(p.dark, p.fg), &font),
        };
        for s in &mut job.sections {
            s.format.line_height = Some(lh);
        }
        let job = Arc::new(job);
        jobs.insert(key, job.clone());
        job
    })
}

/// ```diff blocks: added lines green, removed red, hunk headers blue (as on GitHub).
fn diff_job(text: &str, p: &Palette, font: &egui::FontId) -> LayoutJob {
    let rgb = |l: u32, d: u32| {
        let v = if p.dark { d } else { l };
        Color32::from_rgb((v >> 16) as u8, (v >> 8) as u8, v as u8)
    };
    let (add, del, hunk) = (rgb(0x116329, 0x3fb950), rgb(0x82071e, 0xf85149), rgb(0x0550ae, 0x79c0ff));
    let mut job = LayoutJob::default();
    for line in text.split_inclusive('\n') {
        let color = if line.starts_with("+++") || line.starts_with("---") {
            p.fg2
        } else if line.starts_with('+') {
            add
        } else if line.starts_with('-') {
            del
        } else if line.starts_with("@@") {
            hunk
        } else {
            p.fg
        };
        job.append(line, 0.0, TextFormat::simple(font.clone(), color));
    }
    job
}

/// A copy button in the top-right corner of a code block, shown on hover.
fn copy_button(ui: &mut egui::Ui, frame: egui::Rect, text: &str, salt: u64, p: &Palette) {
    let id = egui::Id::NULL.with(("md-copy", salt));
    let now = ui.input(|i| i.time);
    let copied = ui.ctx().data(|d| d.get_temp::<f64>(id)).is_some_and(|t| now - t < 1.5);
    if !copied && !ui.rect_contains_pointer(frame) {
        return;
    }
    let r = egui::Rect::from_min_size(egui::pos2(frame.right() - 34.0, frame.top() + 6.0), egui::vec2(28.0, 28.0));
    // `interact`, not `allocate`: the button floats over the block without moving the layout.
    let resp = ui.interact(r, id, egui::Sense::click());
    let (h, _) = crate::kit::anim(ui, &resp);
    ui.painter().rect(r, 6.0, crate::theme::mix(p.bg2, p.bg3, h), egui::Stroke::new(1.0, p.border), egui::StrokeKind::Inside);
    let (icon, color) = if copied { ("check", crate::kit::GREEN) } else { ("copy", crate::theme::mix(p.fg2, p.fg, h)) };
    crate::icons::paint(ui, r, icon, 16.0, color);
    let resp = resp.on_hover_text(if copied { crate::i18n::t("Đã chép") } else { crate::i18n::t("Chép") });
    if resp.clicked() {
        ui.ctx().copy_text(text.to_string());
        ui.ctx().data_mut(|d| d.insert_temp(id, now));
    }
    if copied {
        ui.ctx().request_repaint_after(std::time::Duration::from_millis(250));
    }
}

/// GitHub's alert colour (light, dark), icon and title.
fn alert_style(k: BlockQuoteKind, dark: bool) -> (Color32, &'static str, String) {
    let c = |l: u32, d: u32| {
        let v = if dark { d } else { l };
        Color32::from_rgb((v >> 16) as u8, (v >> 8) as u8, v as u8)
    };
    match k {
        BlockQuoteKind::Note => (c(0x0969da, 0x4493f8), "info", crate::i18n::t("Ghi chú").to_string()),
        BlockQuoteKind::Tip => (c(0x1a7f37, 0x3fb950), "ok", crate::i18n::t("Mẹo").to_string()),
        BlockQuoteKind::Important => (c(0x8250df, 0xab7df8), "bell", crate::i18n::t("Quan trọng").to_string()),
        BlockQuoteKind::Warning => (c(0x9a6700, 0xd29922), "alert", crate::i18n::t("Cảnh báo").to_string()),
        BlockQuoteKind::Caution => (c(0xd1242f, 0xf85149), "alert", crate::i18n::t("Thận trọng").to_string()),
    }
}

/// An alert's background: its colour faintly over the page (a little stronger in dark themes).
fn alert_fill(color: Color32, bg: Color32, dark: bool) -> Color32 {
    crate::theme::mix(bg, color, if dark { 0.12 } else { 0.07 })
}

fn quote_ui(ui: &mut egui::Ui, kind: Option<BlockQuoteKind>, blocks: &[Block], env: &mut Env, cx: Cx) {
    let p = env.p;
    if let Some(k) = kind {
        callout_ui(ui, alert_style(k, p.dark), &[], None, blocks, env, cx, 0);
        return;
    }
    let bar = (cx.size * 0.25).round();
    let left = (bar + cx.size).round().min(120.0) as i8;
    let r = egui::Frame::new().inner_margin(egui::Margin { left, ..Default::default() }).show(ui, |ui| {
        ui.set_width(ui.available_width());
        // Plain quotes are muted.
        blocks_ui(ui, blocks, env, Cx { fg: p.fg2, tight: false, ..cx }, None);
    });
    let rr = r.response.rect;
    ui.painter().rect_filled(egui::Rect::from_min_max(rr.left_top(), egui::pos2(rr.left() + bar, rr.bottom())), 0.0, p.border);
}

/// The kinds of Obsidian callout (with their other names) as (colour, icon, title); a kind of the
/// user's own looks like a note and is titled by its name. `muted` is the colour of a quote.
fn callout_style(kind: &str, dark: bool, muted: Color32) -> (Color32, &'static str, String) {
    use crate::i18n::t;
    let (note, tip, important, warning, caution) = (BlockQuoteKind::Note, BlockQuoteKind::Tip, BlockQuoteKind::Important, BlockQuoteKind::Warning, BlockQuoteKind::Caution);
    let (like, icon, title) = match kind {
        "note" => return alert_style(note, dark),
        "tip" | "hint" => return alert_style(tip, dark),
        "important" => return alert_style(important, dark),
        "warning" | "attention" => return alert_style(warning, dark),
        "caution" => return alert_style(caution, dark),
        "info" => (note, "info", t("Thông tin")),
        "todo" => (note, "check", t("Việc cần làm")),
        "abstract" | "summary" | "tldr" => (note, "list", t("Tóm tắt")),
        "success" | "check" | "done" => (tip, "ok", t("Thành công")),
        "question" | "help" | "faq" => (warning, "help", t("Câu hỏi")),
        "failure" | "fail" | "missing" => (caution, "x", t("Thất bại")),
        "danger" => (caution, "zap", t("Nguy hiểm")),
        "error" | "bug" => (caution, "alert", t("Lỗi")),
        "example" => (important, "list", t("Ví dụ")),
        "quote" | "cite" => return (muted, "note", t("Trích dẫn").to_string()),
        own => {
            let mut c = own.chars();
            let name = c.next().map_or_else(String::new, |f| f.to_uppercase().chain(c).collect());
            return (alert_style(note, dark).0, "info", name);
        }
    };
    (alert_style(like, dark).0, icon, title.to_string())
}

/// The colour, icon and title of the callouts of `kind`, for a menu that inserts them.
pub fn callout_look(kind: &str, p: &Palette) -> (Color32, &'static str, String) {
    callout_style(kind, p.dark, p.fg2)
}

/// The title a callout of `kind` has when it gives none.
pub fn callout_title(kind: &str) -> String {
    callout_style(kind, false, Color32::GRAY).2
}

/// A tinted box with a coloured bar, an icon and a title (`title`, else the style's own). With
/// `fold` a click on the title opens and closes it.
#[allow(clippy::too_many_arguments)]
fn callout_ui(ui: &mut egui::Ui, style: (Color32, &'static str, String), title: &[Run], fold: Option<bool>, blocks: &[Block], env: &mut Env, cx: Cx, salt: u64) {
    let p = env.p;
    let (color, icon, name) = style;
    let bar = (cx.size * 0.25).round();
    let (v, right) = ((cx.size * 0.6).round().min(40.0) as i8, (cx.size * 0.8).round().min(60.0) as i8);
    let id = egui::Id::NULL.with(("md-callout", salt));
    let open = fold.is_none_or(|start| ui.ctx().data(|d| d.get_temp(id)).unwrap_or(start));
    // The bar squares off the left side.
    let frame = egui::Frame::new()
        .inner_margin(egui::Margin { left: (bar + cx.size).round().min(120.0) as i8, right, top: v, bottom: v })
        .fill(alert_fill(color, p.bg, p.dark))
        .corner_radius(egui::CornerRadius { nw: 0, sw: 0, ne: 6, se: 6 });
    let r = frame.show(ui, |ui| {
        // As wide as the column whatever the text: a short callout is not a small box.
        ui.set_width(ui.available_width());
        let lh = (cx.size * 1.5).round();
        let top = ui.cursor().top();
        ui.horizontal_top(|ui| {
            let (ir, _) = ui.allocate_exact_size(egui::vec2(16.0, lh), egui::Sense::hover());
            crate::icons::paint(ui, ir, icon, 16.0, color);
            ui.add_space(8.0);
            ui.vertical(|ui| {
                // Room for the arrow at the right end.
                let w = ui.available_width() - if fold.is_some() { 24.0 } else { 0.0 };
                ui.set_max_width(w.max(40.0));
                let own = [Run { text: name, ..Default::default() }];
                inline_ui(ui, if title.is_empty() { &own } else { title }, env, Cx { fg: color, center: false, ..cx }, lh, true, 0.0);
            });
        });
        if fold.is_some() {
            let line = egui::Rect::from_x_y_ranges(ui.max_rect().x_range(), top..=ui.cursor().top());
            let arrow = egui::Rect::from_min_size(egui::pos2(line.right() - 18.0, top), egui::vec2(18.0, lh));
            crate::icons::paint(ui, arrow, if open { "chevron-down" } else { "chevron-right" }, 16.0, color);
            // A title with a link in it keeps the link's clicks: only the arrow folds then.
            let hit = if title.iter().any(|r| r.link.is_some()) { arrow } else { line };
            let resp = ui.interact(hit, id, egui::Sense::click());
            if resp.hovered() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            }
            if resp.clicked() {
                ui.ctx().data_mut(|d| d.insert_temp(id, !open));
            }
        }
        if open && !blocks.is_empty() {
            ui.add_space((cx.size * 0.4).round());
            blocks_ui(ui, blocks, env, Cx { tight: false, ..cx }, None);
        }
    });
    let rr = r.response.rect;
    ui.painter().rect_filled(egui::Rect::from_min_max(rr.left_top(), egui::pos2(rr.left() + bar, rr.bottom())), 0.0, color);
}

/// Item numbers by nesting, like GitHub: 1. then i. then a.
fn ordinal(n: u64, depth: usize) -> String {
    match depth {
        0 => n.to_string(),
        1 => roman(n),
        _ => alpha(n),
    }
}

fn roman(mut n: u64) -> String {
    if n == 0 || n >= 4000 {
        return n.to_string();
    }
    let mut s = String::new();
    for (v, r) in [(1000, "m"), (900, "cm"), (500, "d"), (400, "cd"), (100, "c"), (90, "xc"), (50, "l"), (40, "xl"), (10, "x"), (9, "ix"), (5, "v"), (4, "iv"), (1, "i")] {
        while n >= v {
            s.push_str(r);
            n -= v;
        }
    }
    s
}

fn alpha(mut n: u64) -> String {
    if n == 0 {
        return "0".into();
    }
    let mut s = vec![];
    while n > 0 {
        n -= 1;
        s.push(b'a' + (n % 26) as u8);
        n /= 26;
    }
    s.reverse();
    String::from_utf8(s).unwrap_or_default()
}

fn list_ui(ui: &mut egui::Ui, start: Option<u64>, loose: bool, items: &[Item], env: &mut Env, cx: Cx) {
    let p = env.p;
    let size = cx.size;
    let lh = (size * 1.5).round();
    let font = egui::FontId::proportional(size);
    let mark = |k: usize| start.map(|n| format!("{}.", ordinal(n + k as u64, cx.depth)));
    let mut long = long_take(items);
    let scale = text_scale(ui, size);
    // Numbers are right-aligned in a column wide enough for the longest one.
    let widest = match &long {
        Some(l) if l.cols_for == scale => l.cols[0],
        _ => (0..items.len()).filter_map(mark).map(|m| ui.fonts_mut(|f| f.layout_no_wrap(m, font.clone(), p.fg).size().x)).fold(0.0, f32::max),
    };
    if let Some(l) = &mut long {
        (l.cols, l.cols_for) = (vec![widest], scale.to_vec());
        l.rows_for(&[scale[0], scale[1], ui.available_width()], items.len());
    }
    // As in `blocks_ui`: what is out of view is a space of its height.
    let cull = pending_anchor(ui.ctx()).is_none();
    let view = ui.clip_rect().expand2(egui::vec2(0.0, 300.0));
    let col = (size * 1.6).max(widest + size * 0.5).round();
    let inner = Cx { depth: cx.depth + 1, tight: !loose, center: false, ..cx };
    for (k, it) in items.iter().enumerate() {
        if k > 0 {
            ui.add_space(if loose { size.round() } else { (size * 0.25).round() });
        }
        let top = ui.cursor().top();
        let h = long.as_ref().map_or(0.0, |l| l.rows[k]);
        if cull && h > 0.0 && (top > view.bottom() || top + h < view.top()) {
            ui.add_space(h);
            ui.skip_ahead_auto_ids(1);
            continue;
        }
        ui.horizontal_top(|ui| {
            let (r, _) = ui.allocate_exact_size(egui::vec2(col, lh), egui::Sense::hover());
            match (it.task, mark(k)) {
                (Some(done), _) => {
                    checkbox(ui, r, done, size, p);
                    if TASK_CLICKS.with(|c| c.get()) {
                        let b = egui::Rect::from_center_size(check_center(r, size), egui::Vec2::splat(size.round() + 6.0));
                        let resp = ui.interact(b, ui.scope_id().with(("md-task", it.no)), egui::Sense::click());
                        if resp.hovered() {
                            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                            ui.painter().rect_stroke(b.shrink(3.0), 3.0, egui::Stroke::new(1.0, p.accent), egui::StrokeKind::Outside);
                        }
                        if resp.on_hover_text(crate::i18n::t("Bấm để đánh dấu xong / chưa xong")).clicked() {
                            env.click = Some(Click::Task(it.no));
                        }
                    }
                }
                (None, Some(m)) => {
                    ui.painter().text(egui::pos2(r.right() - size * 0.4, r.center().y), egui::Align2::RIGHT_CENTER, m, font.clone(), cx.fg);
                }
                (None, None) => bullet(ui, r, cx.depth, size, cx.fg),
            }
            ui.vertical(|ui| blocks_ui(ui, &it.blocks, env, inner, None));
        });
        if let Some(l) = &mut long {
            l.rows[k] = ui.cursor().top() - top;
        }
    }
    long_put(items, long);
}

/// Disc, circle, then square, by nesting.
fn bullet(ui: &egui::Ui, r: egui::Rect, depth: usize, size: f32, color: Color32) {
    let c = egui::pos2(r.right() - size * 0.6, r.center().y);
    let rad = (size * 0.16).max(2.0);
    match depth {
        0 => {
            ui.painter().circle_filled(c, rad, color);
        }
        1 => {
            ui.painter().circle_stroke(c, rad, egui::Stroke::new(1.0, color));
        }
        _ => {
            ui.painter().rect_filled(egui::Rect::from_center_size(c, egui::Vec2::splat(rad * 1.8)), 0.0, color);
        }
    }
}

/// Centre of a task's box in its marker column `r`: half an em of room before the text.
fn check_center(r: egui::Rect, size: f32) -> egui::Pos2 {
    egui::pos2(r.right() - size, r.center().y)
}

fn checkbox(ui: &egui::Ui, r: egui::Rect, done: bool, size: f32, p: &Palette) {
    let b = egui::Rect::from_center_size(check_center(r, size), egui::Vec2::splat(size.round()));
    if done {
        ui.painter().rect_filled(b, 3.0, p.accent);
        crate::icons::paint(ui, b, "check", (size * 0.85).round(), Color32::WHITE);
    } else {
        ui.painter().rect_stroke(b, 3.0, egui::Stroke::new(1.0, p.fg3), egui::StrokeKind::Inside);
    }
}

/// Column widths: natural widths when they fit in `room`; otherwise narrow columns keep theirs
/// and the wide ones share the rest, never below `min` (the table then scrolls).
fn fit_columns(natural: &[f32], room: f32, min: f32) -> Vec<f32> {
    if natural.iter().sum::<f32>() <= room {
        return natural.to_vec();
    }
    let mut w = natural.to_vec();
    let mut fixed = vec![false; w.len()];
    loop {
        let free = fixed.iter().filter(|f| !**f).count();
        if free == 0 {
            break;
        }
        let used: f32 = w.iter().zip(&fixed).filter(|(_, f)| **f).map(|(x, _)| x).sum();
        let share = ((room - used) / free as f32).max(min);
        let mut changed = false;
        for (i, f) in fixed.iter_mut().enumerate() {
            if !*f && natural[i] <= share {
                *f = true;
                changed = true;
            }
        }
        if !changed {
            for (x, f) in w.iter_mut().zip(&fixed) {
                if !*f {
                    *x = share.floor();
                }
            }
            break;
        }
    }
    w
}

#[derive(Debug, PartialEq, Clone, Copy)]
enum Shade {
    Head,
    Stripe,
    Plain,
}

/// Fill of table row `r` (0 is the header row): a header shade, then zebra stripes on every
/// second body row.
fn row_shade(r: usize, has_head: bool) -> Shade {
    match r {
        0 if has_head => Shade::Head,
        0 => Shade::Plain,
        _ if r % 2 == 0 => Shade::Stripe,
        _ => Shade::Plain,
    }
}

/// A GitHub-style table: cell borders, bold header, shaded even rows, column alignment; wider
/// than the column, it scrolls sideways.
fn table_ui(ui: &mut egui::Ui, align: &[Alignment], head: &[Vec<Run>], rows: &[Vec<Vec<Run>>], env: &mut Env, cx: Cx, salt: u64) {
    let p = env.p;
    let lh = (cx.size * 1.5).round();
    let cols = rows.iter().map(Vec::len).chain([head.len()]).max().unwrap_or(0);
    if cols == 0 {
        return;
    }
    let (px, py) = ((cx.size * 0.85).round(), (cx.size * 0.4).round());
    let all: Vec<&[Vec<Run>]> = std::iter::once(head).chain(rows.iter().map(Vec::as_slice)).collect();
    let mut long = long_take(rows);
    let scale = text_scale(ui, cx.size);
    let natural = match &long {
        Some(l) if l.cols_for == scale => l.cols.clone(),
        _ => {
            let mut natural = vec![0.0f32; cols];
            for (r, row) in all.iter().enumerate() {
                for (c, cell) in row.iter().enumerate() {
                    natural[c] = natural[c].max(runs_width(ui, cell, env, cx, lh, r == 0).ceil());
                }
            }
            natural
        }
    };
    let chrome = cols as f32 * (2.0 * px + 1.0) + 1.0;
    let widths = fit_columns(&natural, ui.available_width() - chrome, (cx.size * 5.0).round());
    let total = widths.iter().sum::<f32>() + chrome;
    if let Some(l) = &mut long {
        // Pictures get their width only once decoded: a table with some is measured every time.
        if l.cols_for != scale && !all.iter().flat_map(|row| row.iter()).flatten().any(|r| r.image.is_some()) {
            (l.cols, l.cols_for) = (natural, scale.to_vec());
        }
        l.rows_for(&[&scale[..], &widths[..]].concat(), all.len());
    }
    // As in `blocks_ui`: rows out of view only take their height.
    let cull = pending_anchor(ui.ctx()).is_none();
    let view = ui.clip_rect().expand2(egui::vec2(0.0, 300.0));
    let stripe = crate::theme::mix(p.bg, p.bg2, 0.75);
    let head_fill = crate::theme::mix(p.bg2, p.border, if p.dark { 0.3 } else { 0.25 });
    let stroke = egui::Stroke::new(1.0, p.border);
    egui::ScrollArea::horizontal().id_salt(("md-table", salt)).show(ui, |ui| {
        let o = ui.cursor().min;
        // Row shading goes under the text: reserve its place in the paint list first.
        let bg = ui.painter().add(egui::Shape::Noop);
        let mut fills = vec![];
        let mut lines = vec![o.y];
        let mut y = o.y + 1.0;
        for (r, row) in all.iter().enumerate() {
            let known = long.as_ref().map_or(0.0, |l| l.rows[r]);
            if cull && known > 0.0 && (y > view.bottom() || y + known < view.top()) {
                y += known + 1.0;
                ui.skip_ahead_auto_ids(row.len());
                continue;
            }
            let mut h = lh;
            let mut x = o.x + 1.0;
            for (c, w) in widths.iter().enumerate() {
                if let Some(cell) = row.get(c) {
                    let rect = egui::Rect::from_min_size(egui::pos2(x + px, y + py), egui::vec2(*w, lh));
                    let mut cell_ui = ui.new_child(egui::UiBuilder::new().max_rect(rect).id_salt(("md-cell", r, c)).layout(egui::Layout::top_down(egui::Align::Min)));
                    let a = match align.get(c) {
                        Some(Alignment::Center) => 0.5,
                        Some(Alignment::Right) => 1.0,
                        _ => 0.0,
                    };
                    inline_ui(&mut cell_ui, cell, env, cx, lh, r == 0, a);
                    h = h.max(cell_ui.min_rect().height());
                }
                x += w + 2.0 * px + 1.0;
            }
            let rh = (h + 2.0 * py).round();
            let fill = match row_shade(r, !head.is_empty()) {
                Shade::Head => Some(head_fill),
                Shade::Stripe => Some(stripe),
                Shade::Plain => None,
            };
            if let Some(c) = fill {
                fills.push(egui::Shape::rect_filled(egui::Rect::from_min_size(egui::pos2(o.x, y), egui::vec2(total, rh)), 0.0, c));
            }
            if let Some(l) = &mut long {
                l.rows[r] = rh;
            }
            y += rh + 1.0;
            lines.push(y - 1.0);
        }
        ui.painter().set(bg, egui::Shape::Vec(fills));
        let right = o.x + total;
        for &ly in &lines {
            ui.painter().hline(o.x..=right, ly + 0.5, stroke);
        }
        let mut x = o.x;
        ui.painter().vline(x + 0.5, o.y..=y, stroke);
        for w in &widths {
            x += w + 2.0 * px + 1.0;
            ui.painter().vline(x + 0.5, o.y..=y, stroke);
        }
        ui.allocate_rect(egui::Rect::from_min_max(o, egui::pos2(right, y)), egui::Sense::hover());
    });
    long_put(rows, long);
}

/// The caption of a paragraph that is one Markdown image and nothing else (not a link): its
/// title, else its alt text. HTML `<img>` gets one only from a `title` attribute.
fn figure_caption(runs: &[Run]) -> Option<String> {
    let mut it = runs.iter().filter(|r| r.image.is_some() || !r.text.trim().is_empty());
    let r = it.next()?;
    if it.next().is_some() || r.image.is_none() || r.link.is_some() {
        return None;
    }
    let title = r.title.as_deref()?.trim();
    let caption = if title.is_empty() { r.text.trim() } else { title };
    (!caption.is_empty()).then(|| caption.to_string())
}

/// A lone image with its caption underneath, small and muted, aligned like the image.
fn figure_ui(ui: &mut egui::Ui, runs: &[Run], caption: &str, env: &mut Env, cx: Cx, lh: f32, align: f32) {
    inline_ui(ui, runs, env, cx, lh, false, align);
    ui.add_space((cx.size * 0.35).round());
    let size = (cx.size * 0.85).round();
    let run = [Run { text: caption.to_string(), italic: true, ..Default::default() }];
    inline_ui(ui, &run, env, Cx { fg: env.p.fg3, size, ..cx }, (size * 1.45).round(), false, align);
}

/// A definition list: each term in semibold, its definitions indented under it.
fn deflist_ui(ui: &mut egui::Ui, entries: &[DefEntry], env: &mut Env, cx: Cx) {
    let lh = (cx.size * 1.5).round();
    let indent = (cx.size * 1.25).round();
    let inner = Cx { center: false, tight: true, ..cx };
    for (k, (term, defs)) in entries.iter().enumerate() {
        if k > 0 {
            ui.add_space((cx.size * 0.75).round());
        }
        if !term.is_empty() {
            inline_ui(ui, term, env, cx, lh, true, 0.0);
        }
        for (d, blocks) in defs.iter().enumerate() {
            ui.add_space(if d == 0 { (cx.size * 0.2).round() } else { (cx.size * 0.4).round() });
            ui.horizontal_top(|ui| {
                ui.add_space(indent);
                ui.vertical(|ui| blocks_ui(ui, blocks, env, inner, None));
            });
        }
    }
}

fn details_ui(ui: &mut egui::Ui, summary: &[Run], open: bool, blocks: &[Block], env: &mut Env, cx: Cx, salt: u64) {
    let title: String = summary.iter().map(|r| r.text.as_str()).collect();
    let title = if title.trim().is_empty() { "…".to_string() } else { title.trim().to_string() };
    // The block's place goes in the id too: two sections with the same title open apart.
    let salt = ("md-details", key_of(&title), salt);
    egui::CollapsingHeader::new(RichText::new(title).size(cx.size).color(cx.fg)).id_salt(salt).default_open(open).show(ui, |ui| {
        ui.add_space((cx.size * 0.5).round());
        blocks_ui(ui, blocks, env, Cx { tight: false, center: false, ..cx }, None);
    });
}

/// Footnotes at the end: a line, then a small numbered list, each with a "↩" back link.
fn footnotes_ui(ui: &mut egui::Ui, notes: &[(String, Vec<Block>)], env: &mut Env, cx: Cx) {
    let p = env.p;
    let (r, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 1.0), egui::Sense::hover());
    ui.painter().hline(r.x_range(), r.center().y, egui::Stroke::new(1.0, p.border));
    ui.add_space(cx.size.round());
    let fx = Cx { fg: p.fg2, size: (cx.size * 0.86).round(), depth: 0, center: false, tight: false };
    let lh = (fx.size * 1.5).round();
    let font = egui::FontId::proportional(fx.size);
    for (k, (label, blocks)) in notes.iter().enumerate() {
        if k > 0 {
            ui.add_space((fx.size * 0.5).round());
        }
        let top = ui.cursor().top();
        ui.horizontal_top(|ui| {
            let (r, _) = ui.allocate_exact_size(egui::vec2((fx.size * 2.0).round(), lh), egui::Sense::hover());
            ui.painter().text(egui::pos2(r.right() - fx.size * 0.4, r.center().y), egui::Align2::RIGHT_CENTER, format!("{}.", k + 1), font.clone(), fx.fg);
            ui.vertical(|ui| {
                let back = [Run { text: " ".into(), ..Default::default() }, Run { text: "↩".into(), link: Some(format!("#fnref-{label}")), ..Default::default() }];
                match blocks.split_last() {
                    Some((Block::Para(runs), rest)) => {
                        blocks_ui(ui, rest, env, fx, None);
                        if !rest.is_empty() {
                            ui.add_space(fx.size.round());
                        }
                        let all: Vec<Run> = runs.iter().cloned().chain(back).collect();
                        inline_ui(ui, &all, env, fx, lh, false, 0.0);
                    }
                    _ => {
                        blocks_ui(ui, blocks, env, fx, None);
                        inline_ui(ui, &back, env, fx, lh, false, 0.0);
                    }
                }
            });
        });
        let rect = egui::Rect::from_x_y_ranges(ui.max_rect().x_range(), top..=ui.cursor().top());
        reveal(ui, &format!("fn-{label}"), rect, egui::Align::Center);
    }
}

fn anchor_id() -> egui::Id {
    egui::Id::NULL.with("md-preview-anchor")
}

/// The `#anchor` a link asked to scroll to, not reached yet.
fn pending_anchor(ctx: &egui::Context) -> Option<String> {
    ctx.data(|d| d.get_temp::<(String, u64)>(anchor_id())).map(|a| a.0)
}

/// Asks the preview to scroll to an anchor (a heading slug, a footnote) on the next pass.
pub fn goto_anchor(ctx: &egui::Context, name: &str) {
    let pass = ctx.cumulative_pass_nr();
    ctx.data_mut(|d| d.insert_temp(anchor_id(), (name.to_string(), pass)));
    ctx.request_repaint();
}

/// Scrolls `rect` into view when it is the pending anchor.
fn reveal(ui: &egui::Ui, name: &str, rect: egui::Rect, align: egui::Align) {
    // The empty anchor (`#`) is the top of the document (`markdown`), not a heading with no text.
    if !name.is_empty() && pending_anchor(ui.ctx()).as_deref() == Some(name) {
        ui.ctx().data_mut(|d| d.remove::<(String, u64)>(anchor_id()));
        ui.scroll_to_rect(rect, Some(align));
    }
}

/// A clicked link: `#anchor` scrolls the preview; web links and files go to the caller, files
/// as absolute paths so it can open them in the editor.
fn follow(ui: &egui::Ui, url: &str, env: &mut Env) {
    if let Some(anchor) = link_anchor(url) {
        goto_anchor(ui.ctx(), &anchor);
        return;
    }
    let target = match file_url(url) {
        Some(p) => p.to_string_lossy().into_owned(),
        None if is_remote(url) => url.to_string(),
        None => resolve(env.base.as_deref(), url).map_or_else(|| url.to_string(), |p| p.to_string_lossy().into_owned()),
    };
    env.click = Some(Click::Link(target));
}

/// The anchor a `#…` link scrolls to in the preview (decoded, lowercase); None for other links.
pub fn link_anchor(url: &str) -> Option<String> {
    url.strip_prefix('#').map(|frag| pct_decode(frag).to_lowercase())
}

/// The local file a link or image points at, as the preview resolves it (`file://` URLs, paths
/// relative to `base`, `/…` from the repository root); None for web and `data:` addresses, empty
/// links, `#anchors`, and relative paths without a `base`.
pub fn link_file(base: Option<&Path>, url: &str) -> Option<PathBuf> {
    let url = url.trim();
    if url.is_empty() || url.starts_with('#') || is_data(url) {
        return None;
    }
    if let Some(p) = file_url(url) {
        return Some(p);
    }
    if is_remote(url) {
        return None;
    }
    resolve(base, url)
}

/// Every anchor the preview of `text` can scroll to: heading slugs (raw HTML headings too) and
/// footnotes (`fn-…`, `fnref-…`).
pub fn anchors(text: &str) -> HashSet<String> {
    fn walk(bs: &[Block], out: &mut HashSet<String>) {
        for b in bs {
            match b {
                Block::Heading { slug, .. } => {
                    out.insert(slug.clone());
                }
                Block::Quote { blocks, .. } | Block::Callout { blocks, .. } | Block::Center(blocks) | Block::Details { blocks, .. } => walk(blocks, out),
                Block::List { items, .. } => items.iter().for_each(|it| walk(&it.blocks, out)),
                Block::Footnotes(notes) => {
                    for (label, blocks) in notes {
                        out.insert(format!("fn-{label}"));
                        out.insert(format!("fnref-{label}"));
                        walk(blocks, out);
                    }
                }
                Block::DefList(entries) => entries.iter().flat_map(|(_, defs)| defs).for_each(|d| walk(d, out)),
                Block::Para(_) | Block::Code { .. } | Block::Math { .. } | Block::Rule | Block::Table { .. } => {}
            }
        }
    }
    let mut out = HashSet::new();
    walk(&parse(text), &mut out);
    out
}

/// Whether `url` is not a path: it has a scheme (`https:`, `mailto:`, `tel:`, `vscode:` … two
/// letters at least, so `C:\…` stays a path) or starts with `//`.
fn is_remote(url: &str) -> bool {
    if url.starts_with("//") {
        return true;
    }
    let Some(colon) = url.find(':') else { return false };
    let scheme = &url[..colon];
    scheme.len() >= 2 && scheme.starts_with(|c: char| c.is_ascii_alphabetic()) && scheme.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
}

/// The local file a `file://` URL names (`file:///C:/a%20b.md` → `C:/a b.md`). None for a file on
/// another machine (`file://server/share/…`, `file:////server/…`): a network path is never read
/// by the preview (opening it would send the Windows login to that server).
fn file_url(url: &str) -> Option<PathBuf> {
    let rest = url.get(..7).filter(|s| s.eq_ignore_ascii_case("file://")).map(|_| &url[7..])?;
    let rest = rest.split(['?', '#']).next().unwrap_or(rest);
    // The host: empty or `localhost` only.
    let (host, raw) = rest.find('/').map_or((rest, ""), |i| rest.split_at(i));
    // `file://C:/…` (one slash short) still names a drive.
    let drive = host.len() == 2 && host.ends_with(':') && host.starts_with(|c: char| c.is_ascii_alphabetic());
    if !(host.is_empty() || drive || host.eq_ignore_ascii_case("localhost")) {
        return None;
    }
    let path = pct_decode(if drive { rest } else { raw });
    // `file:///C:/…`: the slash before a drive letter is not part of the path.
    let b = path.as_bytes();
    let path = if b.len() >= 3 && b[0] == b'/' && b[1].is_ascii_alphabetic() && b[2] == b':' { path[1..].to_string() } else { path };
    let sep = |c: char| c == '/' || c == '\\';
    let mut cs = path.chars();
    if cs.next().is_some_and(sep) && cs.next().is_some_and(sep) {
        return None;
    }
    (!path.is_empty()).then(|| PathBuf::from(path))
}

/// The file a relative link or image points at: relative to the Markdown file's folder, or to the
/// repository root when it starts with `/` (as on GitHub).
fn resolve(base: Option<&Path>, url: &str) -> Option<PathBuf> {
    let path = pct_decode(url.split(['?', '#']).next().unwrap_or(url));
    if path.is_empty() {
        return None;
    }
    let full = if path.starts_with(['/', '\\']) {
        // Every leading slash goes: joining what is left of `/\\server\share` would give a network
        // path, and reading it would send the Windows login to that server.
        repo_root(base?).join(path.trim_start_matches(['/', '\\']))
    } else if Path::new(&path).is_absolute() {
        PathBuf::from(&path)
    } else {
        base?.join(&path)
    };
    Some(normalize(&full))
}

fn repo_root(dir: &Path) -> PathBuf {
    dir.ancestors().find(|d| d.join(".git").exists()).unwrap_or(dir).to_path_buf()
}

/// Folds `.` and `..` so the editor sees the same path as when the file is opened from the tree.
fn normalize(p: &Path) -> PathBuf {
    use std::path::Component;
    let mut out = PathBuf::new();
    for c in p.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => {
                if !out.pop() {
                    out.push("..");
                }
            }
            c => out.push(c.as_os_str()),
        }
    }
    out
}

fn pct_decode(s: &str) -> String {
    if !s.contains('%') {
        return s.to_string();
    }
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() && b[i + 1].is_ascii_hexdigit() && b[i + 2].is_ascii_hexdigit() {
            if let Ok(v) = u8::from_str_radix(std::str::from_utf8(&b[i + 1..i + 3]).unwrap_or(""), 16) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn lang_of(l: &str) -> Lang {
    Lang::from_fence(l)
}

/// What stands for an image that is not shown, after its icon (`image_icon`).
fn image_label(url: &str, alt: &str) -> String {
    if alt.is_empty() { url } else { alt }.to_string()
}

/// `image_label`, saying so when the file is not there.
fn text_label(url: &str, alt: &str, missing: bool) -> String {
    let l = image_label(url, alt);
    if missing { format!("{l} ({})", crate::i18n::t("không tìm thấy tệp")) } else { l }
}

/// The picture icon before `image_label`: the width it takes, its gap included.
fn image_icon_w(size: f32) -> f32 {
    size.round() + 4.0
}

fn image_icon(ui: &mut egui::Ui, size: f32, color: Color32) {
    crate::icons::show(ui, "image", size.round(), color);
    ui.add_space(4.0);
}

fn image_key(path: &Path) -> u64 {
    let mtime = std::fs::metadata(path).and_then(|m| m.modified()).ok();
    key_of(("img", path, mtime))
}

fn web_key(fetch: &str) -> u64 {
    key_of(("web", fetch))
}

fn is_data(url: &str) -> bool {
    url.trim_start().get(..5).is_some_and(|s| s.eq_ignore_ascii_case("data:"))
}

/// The "Tải ảnh" pill after a web image's alt text: its size.
fn pill_size(ui: &egui::Ui, size: f32) -> egui::Vec2 {
    let font = egui::FontId::proportional((size * 0.8).round());
    let tw = ui.fonts_mut(|f| f.layout_no_wrap(crate::i18n::t("Tải ảnh").to_string(), font, Color32::WHITE).size().x);
    egui::vec2((tw + 13.0 + 5.0 + 16.0).round(), (size * 1.35).round())
}

/// A small outlined button that fits a text line: download icon and "Tải ảnh".
fn load_pill(ui: &mut egui::Ui, p: &Palette, size: f32) -> egui::Response {
    let s = pill_size(ui, size);
    let (rect, resp) = ui.allocate_exact_size(s, egui::Sense::click());
    let (h, d) = crate::kit::anim(ui, &resp);
    let r = rect.translate(egui::vec2(0.0, d));
    let stroke = crate::theme::mix(crate::theme::border2(p), p.accent, h * 0.7);
    ui.painter().rect(r, 5.0, crate::theme::mix(p.bg2, p.bg3, h), egui::Stroke::new(1.0, stroke), egui::StrokeKind::Inside);
    let fg = crate::theme::mix(p.fg2, p.fg, h);
    let ic = egui::Rect::from_center_size(egui::pos2(r.left() + 8.0 + 6.5, r.center().y), egui::Vec2::splat(13.0));
    crate::icons::paint(ui, ic, "download", 13.0, crate::theme::mix(fg, p.accent, h));
    ui.painter().text(egui::pos2(ic.right() + 5.0, r.center().y), egui::Align2::LEFT_CENTER, crate::i18n::t("Tải ảnh"), egui::FontId::proportional((size * 0.8).round()), fg);
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    resp.on_hover_text(crate::i18n::t("Tải ảnh này từ mạng (tối đa 10 MB)"))
}

/// What an image run shows: a local file, a `data:` URL, a web image the user let load, or
/// (web, not loaded) the alt text as a link with a "Tải ảnh" button.
enum Source {
    File(PathBuf),
    Data,
    Web(String),
    /// Not loadable: a missing file (`missing`), another scheme, a web image not allowed yet.
    Text { web: Option<String>, missing: bool },
}

fn source(url: &str, env: &Env) -> Source {
    if is_data(url) {
        return Source::Data;
    }
    if let Some(p) = file_url(url) {
        return if p.is_file() { Source::File(p) } else { Source::Text { web: None, missing: true } };
    }
    if is_remote(url) {
        return match fetch_url(url) {
            Some(f) if env.images.allowed.contains(&f) => Source::Web(f),
            f => Source::Text { web: f, missing: false },
        };
    }
    match resolve(env.base.as_deref(), url) {
        Some(p) if p.is_file() => Source::File(p),
        // Without a folder to look in (a document not saved yet) nothing is known to be missing.
        found => Source::Text { web: None, missing: found.is_some() },
    }
}

/// Drawn width of an image run (for centring and table columns).
fn image_width(ui: &egui::Ui, r: &Run, url: &str, env: &Env, cx: Cx) -> f32 {
    let key = match source(url, env) {
        Source::File(path) => Some(image_key(&path)),
        Source::Data => Some(key_of(("data", url))),
        Source::Web(f) => Some(web_key(&f)),
        Source::Text { web, missing } => {
            let job = run_job(&Run { link: Some(String::new()), ..Default::default() }, &text_label(url, &r.text, missing), env.p, cx, (cx.size * 1.5).round(), false);
            let pill = if web.is_some() { 4.0 + pill_size(ui, cx.size).x } else { 0.0 };
            return image_icon_w(cx.size) + ui.fonts_mut(|f| f.layout_job(job)).size().x + pill;
        }
    };
    r.width.or_else(|| key.and_then(|k| env.images.peek(k)).map(|s| s.x)).unwrap_or(cx.size)
}

fn image_ui(ui: &mut egui::Ui, url: &str, r: &Run, env: &mut Env, cx: Cx) {
    let p = env.p;
    let alt = r.text.as_str();
    let ctx = ui.ctx().clone();
    let (key, res) = match source(url, env) {
        Source::File(path) => {
            let key = image_key(&path);
            (key, env.images.get(&ctx, key, move || load_image(&path)))
        }
        Source::Data => {
            let key = key_of(("data", url));
            let u = url.to_string();
            (key, env.images.get(&ctx, key, move || data_url(&u).ok_or_else(|| "data URL".to_string()).and_then(|(svg, b)| decode_bytes(&b, svg))))
        }
        Source::Web(fetch) => {
            let key = web_key(&fetch);
            // From the start: a download scrolled out of view goes on.
            env.images.keep.insert(key);
            let res = env.images.get(&ctx, key, move || fetch_image(&fetch));
            (key, res)
        }
        Source::Text { missing: true, .. } if r.link.is_none() => {
            // Not a link: there is nothing to open. The tooltip says where it was looked for.
            let job = run_job(&Run::default(), &text_label(url, alt, true), p, Cx { fg: p.fg3, ..cx }, (cx.size * 1.5).round(), false);
            image_icon(ui, cx.size, p.fg3);
            let place = link_file(env.base.as_deref(), url).map_or_else(|| url.to_string(), |f| f.display().to_string());
            ui.add(egui::Label::new(job)).on_hover_text(place);
            return;
        }
        Source::Text { web, missing } => {
            // Web images load only when asked: the alt text links to the target meanwhile.
            let target = r.link.as_deref().unwrap_or(url);
            let job = run_job(&Run { link: Some(target.to_string()), ..Default::default() }, &text_label(url, alt, missing), p, cx, (cx.size * 1.5).round(), false);
            image_icon(ui, cx.size, p.accent);
            let resp = ui.add(egui::Link::new(job)).on_hover_text(target);
            if resp.clicked() {
                follow(ui, target, env);
            }
            if let Some(f) = web {
                ui.add_space(4.0);
                if load_pill(ui, p, cx.size).clicked() {
                    env.images.allowed.insert(f);
                }
            }
            return;
        }
    };
    match res {
        None => {
            let s = (cx.size * 1.2).round();
            ui.add(egui::Spinner::new().size(s).color(p.fg3));
        }
        Some(Ok((tex, size))) => {
            // Natural size (or `<img width>`), never wider than the column.
            let w = r.width.unwrap_or(size.x).min(ui.available_width().max(40.0));
            let mut img = egui::Image::new(&tex).fit_to_exact_size(egui::vec2(w, w * size.y / size.x.max(1.0)));
            if r.link.is_some() {
                img = img.sense(egui::Sense::click());
            }
            let mut resp = ui.add(img);
            if !alt.is_empty() {
                resp = resp.on_hover_text(alt);
            }
            if let Some(link) = &r.link {
                if resp.hovered() {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                }
                if resp.clicked() {
                    follow(ui, link, env);
                }
            }
        }
        Some(Err(e)) => {
            let web = is_remote(url) && !is_data(url);
            image_icon(ui, cx.size, p.fg3);
            let text = RichText::new(format!("{} ({e})", image_label(url, alt))).size(cx.size).color(p.fg3);
            if web {
                // A failed download can be tried again.
                let resp = ui.add(egui::Label::new(text).sense(egui::Sense::click())).on_hover_text(crate::i18n::t("Bấm để tải lại"));
                if resp.hovered() {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                }
                if resp.clicked() {
                    env.images.forget(key);
                }
            } else {
                ui.label(text);
            }
        }
    }
}

fn diagram_ui(ui: &mut egui::Ui, code: &str, env: &mut Env, cx: Cx, salt: u64) {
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
            // Not drawable: the source as code, with the reason above it.
            let (red, _, _) = alert_style(BlockQuoteKind::Caution, p.dark);
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                crate::icons::show(ui, "alert", 14.0, red);
                ui.label(RichText::new(crate::i18n::tf(format!("Không vẽ được sơ đồ Mermaid: {e}"))).size((cx.size * 0.9).round()).color(red));
            });
            ui.add_space((cx.size * 0.4).round());
            code_ui(ui, "mermaid", code, env, cx, salt);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(t: &str) -> Run {
        Run { text: t.into(), ..Default::default() }
    }

    fn para(t: &str) -> Block {
        Block::Para(vec![run(t)])
    }

    fn item(blocks: Vec<Block>) -> Item {
        Item { task: None, no: 0, blocks }
    }

    fn text(runs: &[Run]) -> String {
        runs.iter().map(|r| r.text.as_str()).collect()
    }

    #[test]
    fn alerts_become_typed_quotes() {
        let b = parse("> [!NOTE]\n> Read this.\n\n> [!WARNING]\n> Hot.\n\n> Plain quote.\n");
        assert_eq!(
            b,
            vec![
                Block::Quote { kind: Some(BlockQuoteKind::Note), blocks: vec![para("Read this.")] },
                Block::Quote { kind: Some(BlockQuoteKind::Warning), blocks: vec![para("Hot.")] },
                Block::Quote { kind: None, blocks: vec![para("Plain quote.")] },
            ]
        );
    }

    #[test]
    fn footnotes_are_numbered_by_first_reference() {
        let b = parse("Alpha[^a] beta[^b] gamma[^a].\n\n[^b]: Second note.\n[^a]: First note.\n");
        let fref = |n: &str, l: &str| Run { text: n.into(), sup: true, link: Some(format!("#fn-{l}")), ..Default::default() };
        assert_eq!(
            b,
            vec![
                Block::Para(vec![run("Alpha"), fref("1", "a"), run(" beta"), fref("2", "b"), run(" gamma"), fref("1", "a"), run(".")]),
                Block::Footnotes(vec![("a".into(), vec![para("First note.")]), ("b".into(), vec![para("Second note.")])]),
            ]
        );
    }

    #[test]
    fn strikethrough_runs() {
        let b = parse("a ~~b~~ c\n");
        assert_eq!(b, vec![Block::Para(vec![run("a "), Run { text: "b".into(), strike: true, ..Default::default() }, run(" c")])]);
    }

    #[test]
    fn table_keeps_column_alignment() {
        let b = parse("| a | b | c | d |\n|:--|:-:|--:|---|\n| 1 | 2 | 3 | 4 |\n");
        assert_eq!(b.len(), 1);
        let Block::Table { align, head, rows } = &b[0] else { panic!("{:?}", b[0]) };
        assert_eq!(align, &vec![Alignment::Left, Alignment::Center, Alignment::Right, Alignment::None]);
        assert_eq!(head.iter().map(|c| text(c)).collect::<Vec<_>>(), ["a", "b", "c", "d"]);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].iter().map(|c| text(c)).collect::<Vec<_>>(), ["1", "2", "3", "4"]);
    }

    #[test]
    fn nested_lists_keep_structure_and_start() {
        let b = parse("1. one\n2. two\n   - x\n   - y\n3. three\n");
        assert_eq!(
            b,
            vec![Block::List {
                start: Some(1),
                loose: false,
                items: vec![
                    item(vec![para("one")]),
                    item(vec![para("two"), Block::List { start: None, loose: false, items: vec![item(vec![para("x")]), item(vec![para("y")])] }]),
                    item(vec![para("three")]),
                ],
            }]
        );
        let b = parse("3. c\n4. d\n");
        assert!(matches!(&b[0], Block::List { start: Some(3), .. }));
    }

    #[test]
    fn task_lists_and_loose_lists() {
        let b = parse("- [x] done\n- [ ] todo\n");
        assert_eq!(
            b,
            vec![Block::List {
                start: None,
                loose: false,
                items: vec![Item { task: Some(true), no: 0, blocks: vec![para("done")] }, Item { task: Some(false), no: 1, blocks: vec![para("todo")] }],
            }]
        );
        let b = parse("- a\n\n- b\n");
        assert!(matches!(&b[0], Block::List { loose: true, items, .. } if items.len() == 2));
    }

    #[test]
    fn heading_slugs_are_unique() {
        let slugs = |s: &str| headings(s).into_iter().map(|h| h.slug).collect::<Vec<_>>();
        assert_eq!(slugs("# Step\n\n# Step\n\n# Step 1\n\n# Step\n"), ["step", "step-1", "step-1-1", "step-2"]);
        assert_eq!(slugs("# Step 1\n\n# Step\n\n# Step\n"), ["step-1", "step", "step-2"]);
    }

    /// Unfinished decodes nobody asks for are let go; one another pane still waits for is not.
    #[test]
    fn trim_drops_decodes_nobody_waits_for() {
        let mut im = Images::default();
        let mut tx = vec![];
        for k in 0..3u64 {
            let (t, rx) = channel();
            tx.push(t);
            im.pending.insert(k, rx);
            im.used.insert(k, 0);
        }
        // 2: a download the user asked for.
        im.keep.insert(2);
        for _ in 0..TRIM_AGE + 4 {
            // Two panes, a trim each; only the first shows picture 1.
            im.used.insert(1, im.tick);
            im.trim();
            im.trim();
        }
        let mut left: Vec<u64> = im.pending.keys().copied().collect();
        left.sort();
        assert_eq!(left, [1, 2]);
        assert!(!im.used.contains_key(&0));
        // The worker of a dropped one just fails to send.
        assert!(tx[0].send(Err("x".into())).is_err());
    }

    /// The second frame of a long table or list draws what is in view, at the same height.
    #[test]
    fn long_tables_and_lists_draw_only_what_is_in_view() {
        let p = crate::theme::PRESETS[0];
        let table = format!("| A | B |\n|---|---|\n{}", (0..1000).map(|i| format!("| hàng {i} | x |\n")).collect::<String>());
        let list = (0..1000).map(|i| format!("1. mục {i}\n")).collect::<String>();
        for text in [table, list] {
            let ctx = egui::Context::default();
            crate::theme::install_fonts(&ctx);
            let mut images = Images::default();
            let mut frame = || {
                let mut h = 0.0;
                let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 600.0))), ..Default::default() };
                let mut out = ctx.run_ui(input, |ui| {
                    let mut env = Env { p: &p, base: None, images: &mut images, click: None, size: 14.0 };
                    h = egui::ScrollArea::vertical().show(ui, |ui| markdown(ui, &text, &mut env)).content_size.y;
                });
                out.textures_delta.clear();
                let words = out.shapes.iter().filter(|s| matches!(s.shape, egui::Shape::Text(_))).count();
                (h, words)
            };
            let first = frame();
            let mut last = first;
            for _ in 0..3 {
                last = frame();
            }
            assert!(first.0 > 10_000.0 && (first.0 - last.0).abs() < 1.0, "{first:?} {last:?}");
            assert!(last.1 > 10 && last.1 < 400, "{first:?} {last:?}");
        }
    }

    #[test]
    fn heading_slugs_like_github() {
        let b = parse("# Hello World\n\n## Hello World\n\n### Cài đặt nhanh!\n");
        let slugs: Vec<&str> = b
            .iter()
            .filter_map(|b| match b {
                Block::Heading { slug, .. } => Some(slug.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(slugs, ["hello-world", "hello-world-1", "cài-đặt-nhanh"]);
    }

    #[test]
    fn html_centres_headings_and_images() {
        let b = parse("<p align=\"center\">\n  <img src=\"logo.png\" alt=\"Logo\" width=\"120\">\n</p>\n\nText\n");
        assert_eq!(
            b,
            vec![
                Block::Center(vec![Block::Para(vec![Run { text: "Logo".into(), image: Some("logo.png".into()), width: Some(120.0), ..Default::default() }])]),
                para("Text"),
            ]
        );
        let b = parse("<h1 align=\"center\">My App</h1>\n");
        assert_eq!(b, vec![Block::Center(vec![Block::Heading { level: 1, runs: vec![run("My App")], slug: "my-app".into() }])]);
    }

    #[test]
    fn html_div_wraps_markdown() {
        let b = parse("<div align=\"center\">\n\n# Title\n\n</div>\n\nAfter\n");
        assert_eq!(b, vec![Block::Center(vec![Block::Heading { level: 1, runs: vec![run("Title")], slug: "title".into() }]), para("After")]);
    }

    #[test]
    fn html_details_and_comments() {
        let b = parse("<!-- hidden -->\n\n<details>\n<summary>More</summary>\n\nHidden text\n\n</details>\n");
        assert_eq!(b, vec![Block::Details { no: 0, summary: vec![run("More")], open: false, blocks: vec![para("Hidden text")] }]);
    }

    #[test]
    fn inline_html_and_html_text() {
        let b = parse("Press <kbd>Ctrl</kbd>+<kbd>C</kbd><br>now\n");
        let Block::Para(runs) = &b[0] else { panic!("{:?}", b[0]) };
        assert_eq!(text(runs), "Press Ctrl+C\nnow");
        assert!(runs.iter().any(|r| r.code && r.text == "Ctrl"));
        let b = parse("<div>\nSome <b>bold</b> text\n</div>\n");
        assert_eq!(b, vec![Block::Para(vec![run("Some "), Run { text: "bold".into(), strong: true, ..Default::default() }, run(" text")])]);
    }

    #[test]
    fn bare_urls_become_links() {
        let b = parse("Visit https://example.com/a_(b). Or www.rust-lang.org!\n");
        let Block::Para(runs) = &b[0] else { panic!("{:?}", b[0]) };
        let links: Vec<(&str, &str)> = runs.iter().filter_map(|r| Some((r.text.as_str(), r.link.as_deref()?))).collect();
        assert_eq!(links, [("https://example.com/a_(b)", "https://example.com/a_(b)"), ("www.rust-lang.org", "http://www.rust-lang.org")]);
        assert_eq!(text(runs), "Visit https://example.com/a_(b). Or www.rust-lang.org!");
    }

    #[test]
    fn front_matter_is_a_yaml_block() {
        let b = parse("---\ntitle: Hi\n---\n# Doc\n");
        assert_eq!(b, vec![Block::Code { lang: "yaml".into(), text: "title: Hi\n".into() }, Block::Heading { level: 1, runs: vec![run("Doc")], slug: "doc".into() }]);
    }

    #[test]
    fn helpers() {
        assert_eq!(ordinal(4, 0), "4");
        assert_eq!(ordinal(4, 1), "iv");
        assert_eq!(ordinal(28, 2), "ab");
        assert_eq!(pct_decode("a%20b%C3%A0"), "a bà");
        assert_eq!(decode_entities("&lt;a&gt; &amp; &#233;&#x41; &bogus;"), "<a> & éA &bogus;");
        assert_eq!(fit_columns(&[50.0, 400.0, 300.0], 400.0, 60.0), vec![50.0, 175.0, 175.0]);
        assert_eq!(fit_columns(&[50.0, 60.0], 400.0, 60.0), vec![50.0, 60.0]);
    }
    #[test]
    fn emoji_shortcodes() {
        assert_eq!(emojify("Done :tada: :rocket:!"), "Done 🎉 🚀!");
        assert_eq!(emojify(":white_check_mark: ok :+1: :-1:"), "✅ ok 👍 👎");
        assert_eq!(emojify("at 10:30:45 and :not_a_code: stay"), "at 10:30:45 and :not_a_code: stay");
        assert_eq!(emojify("a:b:tada:"), "a:b🎉");
        assert_eq!(emojify("::"), "::");
        assert!(matches!(emojify("no colons"), std::borrow::Cow::Borrowed(_)));
        assert!(EMOJI.len() >= 200);
        // Code spans and URLs keep their colons.
        let b = parse("Ship it :rocket: `:rocket:` https://x.io/:tada:\n");
        let Block::Para(runs) = &b[0] else { panic!("{:?}", b[0]) };
        assert_eq!(runs[0].text, "Ship it 🚀 ");
        assert!(runs.iter().any(|r| r.code && r.text == ":rocket:"));
        assert!(text(runs).ends_with("https://x.io/:tada:"));
    }

    #[test]
    fn math_spans_are_detected() {
        let b = parse("Energy $E = mc^2$ costs $5 and $10.\n");
        let Block::Para(runs) = &b[0] else { panic!("{:?}", b[0]) };
        let math: Vec<&str> = runs.iter().filter(|r| r.math).map(|r| r.text.as_str()).collect();
        assert_eq!(math, ["E = mc²"]);
        assert!(text(runs).ends_with(" costs $5 and $10."));
        // Code keeps dollars; display math is a block.
        let b = parse("`$x$` and\n\n$$\n\\frac{a}{b} \\leq \\sqrt{x}\n$$\n");
        assert!(matches!(&b[0], Block::Para(r) if r.iter().all(|r| !r.math)));
        assert_eq!(b[1], Block::Math { tex: "\\frac{a}{b} \\leq \\sqrt{x}".into(), text: "a/b ≤ √x".into() });
        let b = parse("```math\n\\alpha_1 + \\beta^{n+1}\n```\n");
        assert_eq!(b, vec![Block::Math { tex: "\\alpha_1 + \\beta^{n+1}".into(), text: "α₁ + βⁿ⁺¹".into() }]);
        // In a table cell, display math stays inline.
        let b = parse("| a |\n|---|\n| $$x^2$$ |\n");
        let Block::Table { rows, .. } = &b[0] else { panic!("{:?}", b[0]) };
        assert!(rows[0][0].iter().any(|r| r.math && r.text == "x²"));
    }

    #[test]
    fn tex_to_text() {
        assert_eq!(tex_pretty("\\sum_{i=1}^{n} x_i"), "∑ᵢ₌₁ⁿ xᵢ");
        assert_eq!(tex_pretty("\\frac{a+b}{2}"), "(a+b)/2");
        assert_eq!(tex_pretty("x^{ab}"), "x^(ab)");
        assert_eq!(tex_pretty("\\mathbb{R}^3 \\to \\mathbb{R}"), "ℝ³ → ℝ");
        assert_eq!(tex_pretty("\\text{if } x \\neq 0"), "if  x ≠ 0");
        assert_eq!(tex_pretty("\\unknown{x}"), "\\unknownx");
        assert_eq!(tex_pretty("\\left( a \\right)"), "( a )");
    }

    #[test]
    fn image_paths_resolve() {
        let base = Path::new("C:/repo/docs");
        assert_eq!(resolve(Some(base), "img/a.png"), Some(PathBuf::from("C:/repo/docs/img/a.png")));
        assert_eq!(resolve(Some(base), "./img/a%20b.png?raw=true#x"), Some(PathBuf::from("C:/repo/docs/img/a b.png")));
        assert_eq!(resolve(Some(base), "../assets/logo.svg"), Some(PathBuf::from("C:/repo/assets/logo.svg")));
        assert_eq!(resolve(None, "img/a.png"), None);
        assert_eq!(resolve(Some(base), ""), None);
        // A leading "/" is the repository root, as on GitHub.
        let root = std::env::temp_dir().join(format!("devsuite-preview-test-{}", std::process::id()));
        let docs = root.join("docs");
        std::fs::create_dir_all(root.join(".git")).unwrap();
        std::fs::create_dir_all(&docs).unwrap();
        assert_eq!(resolve(Some(&docs), "/assets/x.png"), Some(normalize(&root.join("assets/x.png"))));
        let _ = std::fs::remove_dir_all(&root);
        // Web addresses: only http(s) is ever fetched.
        assert_eq!(fetch_url("//img.shields.io/badge.svg"), Some("https://img.shields.io/badge.svg".into()));
        assert_eq!(fetch_url("HTTPS://x.io/a.png"), Some("HTTPS://x.io/a.png".into()));
        assert_eq!(fetch_url("ftp://x.io/a.png"), None);
        assert!(is_data("DATA:image/png;base64,AAAA") && !is_data("img/data:x.png"));
    }

    #[test]
    fn data_urls_decode() {
        assert_eq!(data_url("data:image/png;base64,aGk="), Some((false, b"hi".to_vec())));
        assert_eq!(data_url("data:image/png;base64,aGk"), Some((false, b"hi".to_vec())));
        assert_eq!(data_url("data:image/svg+xml;utf8,%3Csvg%3E"), Some((true, b"<svg>".to_vec())));
        assert_eq!(data_url("data:nocomma"), None);
        assert!(looks_svg(b"\xef\xbb\xbf<?xml version=\"1.0\"?>\n<svg xmlns=\"\"/>"));
        assert!(!looks_svg(b"\x89PNG\r\n"));
    }

    #[test]
    fn outline_lists_headings_and_web_images() {
        let b = parse("# Title\n\n![b](https://x.io/b.svg) ![l](local.png)\n\n## Install  now\n\n<details><summary>S</summary>\n\n### Hidden\n\n</details>\n\n- ![c](//x.io/c.png)\n- ![b](https://x.io/b.svg)\n");
        let o = outline(&b);
        assert_eq!(o.toc, vec![(1, "Title".to_string(), "title".to_string()), (2, "Install now".to_string(), "install--now".to_string())]);
        assert_eq!(o.web, vec!["https://x.io/b.svg".to_string(), "https://x.io/c.png".to_string()]);
    }

    #[test]
    fn definition_lists_pair_terms_with_definitions() {
        let b = parse("Apple\n: Red fruit\n: Also green\n\nPear\n\n: Soft\n");
        let Some(Block::DefList(entries)) = b.first() else { panic!("{b:?}") };
        assert_eq!(b.len(), 1);
        assert_eq!(entries.len(), 2);
        assert_eq!(text(&entries[0].0), "Apple");
        assert_eq!(entries[0].1, vec![vec![para("Red fruit")], vec![para("Also green")]]);
        assert_eq!(text(&entries[1].0), "Pear");
        assert_eq!(entries[1].1, vec![vec![para("Soft")]]);
    }

    #[test]
    fn definition_terms_keep_inline_styles() {
        let b = parse("*Term* here\n: def\n");
        let Some(Block::DefList(entries)) = b.first() else { panic!("{b:?}") };
        assert!(entries[0].0[0].italic);
        assert_eq!(text(&entries[0].0), "Term here");
    }

    #[test]
    fn markdown_images_keep_their_title() {
        let b = parse("![A cat](cat.png \"Our cat\")\n\n![Dog](dog.png)\n");
        let img = |alt: &str, url: &str, title: &str| Run { text: alt.into(), image: Some(url.into()), title: Some(title.into()), ..Default::default() };
        assert_eq!(b, vec![Block::Para(vec![img("A cat", "cat.png", "Our cat")]), Block::Para(vec![img("Dog", "dog.png", "")])]);
    }

    #[test]
    fn captions_come_from_lone_images() {
        let img = |alt: &str, title: Option<&str>| Run { text: alt.into(), image: Some("a.png".into()), title: title.map(String::from), ..Default::default() };
        assert_eq!(figure_caption(&[img("Alt", Some("Title"))]), Some("Title".into()));
        assert_eq!(figure_caption(&[img("Alt", Some(""))]), Some("Alt".into()));
        assert_eq!(figure_caption(&[run(" "), img("Alt", Some("")), run("\n")]), Some("Alt".into()));
        // HTML <img> without a title, an empty alt, text beside it, or a linked image: no caption.
        assert_eq!(figure_caption(&[img("Alt", None)]), None);
        assert_eq!(figure_caption(&[img("", Some(""))]), None);
        assert_eq!(figure_caption(&[img("Alt", Some("T")), run("more")]), None);
        assert_eq!(figure_caption(&[img("Alt", Some("T")), img("B", Some("U"))]), None);
        assert_eq!(figure_caption(&[Run { link: Some("https://x.io".into()), ..img("Alt", Some("T")) }]), None);
        assert_eq!(figure_caption(&[run("just text")]), None);
    }

    #[test]
    fn html_img_title_is_kept() {
        let b = parse("<p><img src=\"a.png\" alt=\"A\" title=\"Shot\"></p>\n");
        let found = format!("{b:?}");
        assert!(found.contains("title: Some(\"Shot\")"), "{found}");
    }

    #[test]
    fn code_languages_have_display_names() {
        assert_eq!(lang_display(""), None);
        assert_eq!(lang_display("  "), None);
        assert_eq!(lang_display("rs").as_deref(), Some("Rust"));
        assert_eq!(lang_display("TS").as_deref(), Some("TypeScript"));
        assert_eq!(lang_display("c++").as_deref(), Some("C++"));
        assert_eq!(lang_display("yml").as_deref(), Some("YAML"));
        assert_eq!(lang_display("zig").as_deref(), Some("zig"));
        assert_eq!(lang_display("averyveryverylongfencelanguage").map(|s| s.chars().count()), Some(20));
    }

    #[test]
    fn table_rows_are_shaded_header_then_zebra() {
        assert_eq!(row_shade(0, true), Shade::Head);
        assert_eq!(row_shade(0, false), Shade::Plain);
        assert_eq!(row_shade(1, true), Shade::Plain);
        assert_eq!(row_shade(2, true), Shade::Stripe);
        assert_eq!(row_shade(3, true), Shade::Plain);
        assert_eq!(row_shade(4, true), Shade::Stripe);
    }

    #[test]
    fn alert_fill_is_a_faint_tint() {
        let (bg, blue) = (Color32::from_rgb(255, 255, 255), Color32::from_rgb(9, 105, 218));
        let light = alert_fill(blue, bg, false);
        assert_ne!(light, bg);
        assert!(light.r() > 230 && light.b() > 240, "{light:?}");
        let dark_bg = Color32::from_rgb(13, 17, 23);
        let dark = alert_fill(Color32::from_rgb(68, 147, 248), dark_bg, true);
        assert!(dark.b() > dark_bg.b() && dark.b() < 60, "{dark:?}");
    }

    #[test]
    fn heading_tops_add_up_heights_and_gaps() {
        let h = |s: &str| Block::Heading { level: 2, runs: vec![run(s)], slug: s.into() };
        let blocks = [h("a"), para("x"), h("b")];
        // Gaps at size 10: 10 before the paragraph, 15 before the heading.
        assert_eq!(tops(&blocks, &[20.0, 30.0, 20.0], 10.0, 0.0), [("a".to_string(), 0.0), ("b".to_string(), 75.0)]);
        assert_eq!(tops(&blocks, &[20.0, 30.0, 20.0], 10.0, 34.0)[1].1, 109.0);
        assert!(heading_tops("never drawn").is_empty());
    }

    #[test]
    fn italic_runs_leave_room_before_upright_letters() {
        let it = Run { italic: true, ..run("nghiêng") };
        assert_eq!(italic_gap(&it, Some(&run(",")), 14.5), 2.0);
        assert_eq!(italic_gap(&it, Some(&run(" và")), 14.5), 0.0);
        assert_eq!(italic_gap(&it, Some(&it), 14.5), 0.0);
        assert_eq!(italic_gap(&it, None, 14.5), 0.0);
        assert_eq!(italic_gap(&run("a"), Some(&run("b")), 14.5), 0.0);
    }

    #[test]
    fn heading_links_copy_the_anchor() {
        assert_eq!(anchor_link("install--now"), "#install--now");
    }

    #[test]
    fn task_markers_number_like_the_preview() {
        let t = "\u{feff}---\na: 1\n---\n- [ ] a\n  - [x] b\n\n```\n- [ ] no\n```\n1. [X] c\n";
        let m = task_markers(t);
        assert_eq!(m.len(), 3);
        let boxes: Vec<&str> = m.iter().map(|(r, _)| t[r.clone()].trim()).collect();
        assert_eq!(boxes, ["[ ]", "[x]", "[X]"]);
        assert_eq!(m.iter().map(|x| x.1).collect::<Vec<_>>(), [false, true, true]);
        // The parsed items carry the same numbers.
        let b = parse(t);
        let mut nos = vec![];
        fn walk(bs: &[Block], out: &mut Vec<(usize, bool)>) {
            for b in bs {
                if let Block::List { items, .. } = b {
                    for it in items {
                        if let Some(d) = it.task {
                            out.push((it.no, d));
                        }
                        walk(&it.blocks, out);
                    }
                }
            }
        }
        walk(&b, &mut nos);
        nos.sort();
        assert_eq!(nos, [(0, false), (1, true), (2, true)]);
    }

    #[test]
    fn percent_decoding_needs_two_hex_digits() {
        assert_eq!(pct_decode("a%20b"), "a b");
        assert_eq!(pct_decode("%+1x"), "%+1x");
        assert_eq!(pct_decode("100%"), "100%");
        assert_eq!(pct_decode("%C3%A9"), "é");
    }

    #[test]
    fn trim_keeps_what_is_on_screen() {
        let mut im = Images::default();
        for k in 0..100u64 {
            im.done.insert(k, Err("x".into()));
        }
        // Keys asked for since the last trim (as `get` marks them) survive.
        for k in 0..10u64 {
            im.used.insert(k, im.tick);
        }
        im.trim();
        assert_eq!(im.done.len(), 10);
        assert!((0..10).all(|k| im.done.contains_key(&k)));
        // Below the limit nothing is dropped.
        im.trim();
        assert_eq!(im.done.len(), 10);
    }

    #[test]
    fn email_autolinks_get_mailto() {
        let b = parse("Write to <a@b.vn> or [me](mailto:x@y.z).\n");
        let Block::Para(runs) = &b[0] else { panic!("{b:?}") };
        let links: Vec<&str> = runs.iter().filter_map(|r| r.link.as_deref()).collect();
        assert_eq!(links, ["mailto:a@b.vn", "mailto:x@y.z"]);
    }

    /// Nesting depth of quotes and lists in blocks.
    fn depth(bs: &[Block]) -> usize {
        bs.iter()
            .map(|b| match b {
                Block::Quote { blocks, .. } => 1 + depth(blocks),
                Block::List { items, .. } => 1 + items.iter().map(|it| depth(&it.blocks)).max().unwrap_or(0),
                _ => 0,
            })
            .max()
            .unwrap_or(0)
    }

    fn all_text(bs: &[Block], out: &mut String) {
        for b in bs {
            match b {
                Block::Para(r) => out.push_str(&text(r)),
                Block::Quote { blocks, .. } => all_text(blocks, out),
                Block::List { items, .. } => items.iter().for_each(|it| all_text(&it.blocks, out)),
                _ => {}
            }
        }
    }

    #[test]
    fn hostile_nesting_is_folded_not_lost() {
        let quotes = format!("{}deep\n", "> ".repeat(3000));
        let b = parse(&quotes);
        assert!(depth(&b) <= MAX_NEST + 1, "{}", depth(&b));
        let mut s = String::new();
        all_text(&b, &mut s);
        assert_eq!(s, "deep");
        let lists = format!("{}x\n", "- ".repeat(2000));
        let b = parse(&lists);
        assert!(depth(&b) <= MAX_NEST + 1);
        let mut s = String::new();
        all_text(&b, &mut s);
        assert_eq!(s, "x");
        // Shallow documents are untouched, and text after a deep part goes on as normal.
        let b = parse(&format!("{}a\n\nafter\n", "> ".repeat(100)));
        assert!(matches!(b.last(), Some(Block::Para(r)) if text(r) == "after"));
    }

    #[test]
    fn deep_tex_stays_as_written() {
        let tex = "\\frac{".repeat(5000);
        let out = tex_pretty(&tex);
        assert!(out.contains("\\frac"));
        assert_eq!(tex_pretty("\\frac{\\frac{1}{2}}{3}"), "(1/2)/3");
    }

    #[test]
    fn headings_match_the_preview_anchors() {
        let text = "---\ntitle: Không phải tiêu đề\n---\n<h2>Intro</h2>\n\n## Intro\n\n# :tada: Ra mắt ![logo](a.png)\n\n##\n";
        let hs = headings(text);
        assert_eq!(hs.len(), 3, "{hs:?}");
        assert_eq!((hs[0].level, hs[0].title.as_str(), hs[0].slug.as_str()), (2, "Intro", "intro-1"));
        assert_eq!(hs[0].at, text.find("## Intro").unwrap());
        assert_eq!(hs[1].title, "🎉 Ra mắt");
        assert_eq!(hs[2].title, "");
        // The same slugs as the drawn headings.
        let mut drawn = vec![];
        for b in parse(text) {
            if let Block::Heading { slug, .. } = b {
                drawn.push(slug);
            }
        }
        assert_eq!(drawn[1..], hs.iter().map(|h| h.slug.clone()).collect::<Vec<_>>()[..]);
    }

    #[test]
    fn edits_keep_the_heights_of_unchanged_blocks() {
        let old = parse("# A\n\none\n\ntwo\n\nthree\n");
        let hs = [10.0, 20.0, 30.0, 40.0];
        // The middle paragraph edited: the first two and the last keep their heights.
        assert_eq!(carry_heights(&old, &hs, &parse("# A\n\none\n\ntwo!\n\nthree\n")), vec![10.0, 20.0, 0.0, 40.0]);
        // A block inserted: the ones after it move along with their heights.
        assert_eq!(carry_heights(&old, &hs, &parse("# A\n\nnew\n\none\n\ntwo\n\nthree\n")), vec![10.0, 0.0, 20.0, 30.0, 40.0]);
        // A block removed, all blocks changed, heights not known yet.
        assert_eq!(carry_heights(&old, &hs, &parse("# A\n\none\n\nthree\n")), vec![10.0, 20.0, 40.0]);
        assert_eq!(carry_heights(&old, &hs, &parse("x\n")), vec![0.0]);
        assert_eq!(carry_heights(&old, &[], &old), vec![0.0; 4]);
        // The same document: every height (prefix and suffix never overlap).
        assert_eq!(carry_heights(&old, &hs, &old), hs.to_vec());
    }

    #[test]
    fn link_helpers_match_the_preview() {
        assert_eq!(link_anchor("#C%C3%A0i-%C4%91%E1%BA%B7t"), Some("cài-đặt".into()));
        assert_eq!(link_anchor("a.md#x"), None);
        let base = Path::new("C:/repo/docs");
        assert_eq!(link_file(Some(base), "img/a%20b.png?raw=1"), Some(PathBuf::from("C:/repo/docs/img/a b.png")));
        assert_eq!(link_file(Some(base), "file:///C:/x.md"), Some(PathBuf::from("C:/x.md")));
        for u in ["https://x.io/a.png", "mailto:a@b", "data:image/png;base64,AA", "#top", "", "  "] {
            assert_eq!(link_file(Some(base), u), None, "{u}");
        }
        assert_eq!(link_file(None, "img/a.png"), None);
        let a = anchors("# Một\n\n<h2>Html</h2>\n\n> ## Trong\n\nx[^n]\n\n[^n]: note\n");
        for k in ["một", "html", "trong", "fn-n", "fnref-n"] {
            assert!(a.contains(k), "{k} in {a:?}");
        }
    }

    #[test]
    fn schemes_and_file_urls() {
        for u in ["https://x.y", "mailto:a@b", "tel:+84123", "vscode://file/x", "//cdn.x/y.png"] {
            assert!(is_remote(u), "{u}");
        }
        for u in ["C:/docs/a.md", "C:\\a.md", "docs/a.md", "a.md#x:y", "../a b.md"] {
            assert!(!is_remote(u), "{u}");
        }
        assert_eq!(file_url("file:///C:/a%20b/c.md"), Some(PathBuf::from("C:/a b/c.md")));
        assert_eq!(file_url("FILE://localhost/C:/x.png"), Some(PathBuf::from("C:/x.png")));
        assert_eq!(file_url("file:///home/u/x.md#top"), Some(PathBuf::from("/home/u/x.md")));
        assert_eq!(file_url("https://x"), None);
        assert_eq!(file_url("file://"), None);
        assert_eq!(file_url("file://C:/x.md"), Some(PathBuf::from("C:/x.md")));
        // Network paths are never read.
        for u in ["file://server/share/x.png", "file:////server/share/x.png", "file:///%5C%5Cserver/x.png", "file://localhost//server/x", "file:///\\\\server\\x"] {
            assert_eq!(file_url(u), None, "{u}");
        }
    }

    #[test]
    fn callout_heads() {
        assert_eq!(callout_head("[!TIP] Mẹo"), Some(("tip".into(), None, 7)));
        assert_eq!(callout_head("[!faq]- Sao?"), Some(("faq".into(), Some(false), 8)));
        assert_eq!(callout_head("[!my-kind]+"), Some(("my-kind".into(), Some(true), 11)));
        for s in ["[!note]s", "[!]", "[!a b] x", "[note]", "", "[!ghi chú]", "[!note"] {
            assert_eq!(callout_head(s), None, "{s}");
        }
    }

    #[test]
    fn obsidian_callouts_have_titles_and_fold() {
        let b = parse("> [!TIP] Dùng **make**\n> Nhanh hơn.\n\n> [!question]- Vì sao?\n>\n> Vì thế.\n\n> [!info]\n> Chữ\n\n> Chữ [!note] giữa câu\n");
        assert_eq!(
            b,
            vec![
                Block::Callout { no: 0, kind: "tip".into(), title: vec![run("Dùng "), Run { strong: true, ..run("make") }], fold: None, blocks: vec![para("Nhanh hơn.")] },
                Block::Callout { no: 1, kind: "question".into(), title: vec![run("Vì sao?")], fold: Some(false), blocks: vec![para("Vì thế.")] },
                Block::Callout { no: 2, kind: "info".into(), title: vec![], fold: None, blocks: vec![para("Chữ")] },
                Block::Quote { kind: None, blocks: vec![para("Chữ [!note] giữa câu")] },
            ]
        );
        // Headings inside keep their anchors.
        assert!(anchors("> [!info] A\n> ## Trong\n").contains("trong"));
    }

    #[test]
    fn every_fold_has_a_number_of_its_own() {
        fn walk(bs: &[Block], out: &mut Vec<usize>) {
            for b in bs {
                match b {
                    Block::Callout { no, blocks, .. } | Block::Details { no, blocks, .. } => {
                        out.push(*no);
                        walk(blocks, out);
                    }
                    Block::Quote { blocks, .. } | Block::Center(blocks) => walk(blocks, out),
                    Block::List { items, .. } => items.iter().for_each(|it| walk(&it.blocks, out)),
                    _ => {}
                }
            }
        }
        // The same callout in two items, in a quote and in another callout.
        let b = parse("- > [!tip]- A\n  > x\n- > [!tip]- A\n  > x\n\n> > [!tip]- A\n> > x\n\n> [!note]- B\n>\n> > [!tip]- A\n> > x\n\n<details><summary>A</summary>\n\nx\n\n</details>\n");
        let mut nos = vec![];
        walk(&b, &mut nos);
        nos.sort();
        assert_eq!(nos, [0, 1, 2, 3, 4, 5]);
    }

    #[test]
    fn hostile_text_is_read_in_linear_time() {
        let t0 = std::time::Instant::now();
        let n = 20_000;
        // Marks that never close, after one that does.
        let s = format!("==a== {}", "==b ".repeat(n));
        assert_eq!(mark_split(&s).map(|v| v.len()), Some(2));
        // Addresses that are no links, brackets after one that is.
        assert_eq!(autolink(vec![run(&"(http://".repeat(n))]).len(), 1);
        let v = autolink(vec![run(&format!("http://a.vn/x{}", ")".repeat(n)))]);
        assert_eq!((v[0].text.as_str(), v.len()), ("http://a.vn/x", 2));
        // Tags that never end; a callout head that never ends.
        assert_eq!(html_tokens(&"<a ".repeat(n)).len(), n);
        assert_eq!(parse(&format!("> [!a\n{}", "> b\n".repeat(n))).len(), 1);
        assert!(t0.elapsed().as_secs() < 10, "{:?}", t0.elapsed());
    }

    #[test]
    fn a_failed_address_does_not_hide_the_next() {
        let v = autolink(vec![run("(http://x(http://y.vn/a_(b)) và www.z.vn).")]);
        let links: Vec<&str> = v.iter().filter_map(|r| r.link.as_deref()).collect();
        assert_eq!(links, ["http://y.vn/a_(b)", "http://www.z.vn"]);
    }

    #[test]
    fn highlighted_text() {
        assert_eq!(mark_split("nộp ==trước thứ Sáu==!"), Some(vec![(false, "nộp "), (true, "trước thứ Sáu"), (false, "!")]));
        assert_eq!(mark_split("==a== ==b=="), Some(vec![(true, "a"), (false, " "), (true, "b")]));
        for s in ["a==b và c==d", "x == y && z == t", "====", "==mở", "", "=== a ==="] {
            assert_eq!(mark_split(s), None, "{s}");
        }
        let b = parse("Nộp ==sớm== và `==mã==`\n");
        assert_eq!(b, vec![Block::Para(vec![run("Nộp "), Run { mark: true, ..run("sớm") }, run(" và "), Run { code: true, ..run("==mã==") }])]);
    }

    #[test]
    fn image_paths_never_reach_the_network() {
        let base = Path::new("C:/repo/docs");
        for u in ["/\\\\server\\share\\x.png", "/%2F%2Fserver/share/x.png", "%5C%5Cserver%5Cshare%5Cx.png", "\\\\\\server\\share\\x.png"] {
            let p = resolve(Some(base), u).unwrap();
            assert!(p.starts_with("C:/"), "{u} -> {}", p.display());
        }
    }
}
