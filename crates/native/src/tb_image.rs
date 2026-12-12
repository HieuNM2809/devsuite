//! Toolbox page "Ảnh": open, paste or drop an image, look at it (zoom, pan, a checkerboard under
//! transparent pixels, a colour picker), resize, crop, rotate and flip it, convert and save it
//! (PNG, JPEG with a quality, lossless WebP, BMP, GIF, ICO with several sizes for app icons),
//! turn it into a base64 data URI and back, and rasterise SVG at a chosen size with resvg.
//!
//! Decoding, editing, encoding and rasterising run on a worker thread; the UI only uploads the
//! finished texture. The source file is never overwritten without asking.

use crate::i18n::{t, tf};
use crate::kit;
use crate::theme::Palette;
use base64::Engine as _;
use eframe::egui::{self, Color32, Pos2, Rect, RichText, Sense, Stroke, Vec2};
use image::imageops::FilterType;
use image::metadata::Orientation;
use image::{DynamicImage, GenericImageView, ImageDecoder, ImageFormat, RgbaImage};
use serde::{Deserialize, Serialize};
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::{mpsc, Arc, OnceLock};

/// The largest side of the preview texture (GPU limit); bigger images are shown scaled down.
const MAX_TEX: u32 = 8192;
/// The largest side the tools produce (resize, SVG).
pub const MAX_DIM: u32 = 16384;
/// The sizes offered for an ICO file.
pub const ICO_PRESETS: [u32; 7] = [16, 24, 32, 48, 64, 128, 256];
/// Width presets of the resize section.
const WIDTH_PRESETS: [u32; 8] = [64, 128, 256, 512, 800, 1024, 1280, 1920];
const UNDO_MAX: usize = 8;
const SIDE_W: f32 = 310.0;
const CTRL_H: f32 = 30.0;

// ---------------------------------------------------------------------------------------------
// Pure logic (unit tested)
// ---------------------------------------------------------------------------------------------

/// How to resize.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Resize {
    Percent(f32),
    Width(u32),
    Height(u32),
    Exact(u32, u32),
}

/// The new size for `spec`, keeping the ratio for a percentage, a width or a height alone. Every
/// side stays within 1..=MAX_DIM.
pub fn resize_dims(w: u32, h: u32, spec: Resize) -> (u32, u32) {
    let (w, h) = (w.max(1) as f64, h.max(1) as f64);
    let r = |v: f64| (v.round().max(1.0) as u32).min(MAX_DIM);
    match spec {
        Resize::Percent(pc) => {
            let k = pc.max(0.0) as f64 / 100.0;
            (r(w * k), r(h * k))
        }
        Resize::Width(nw) => {
            let nw = nw.clamp(1, MAX_DIM);
            (nw, r(h * nw as f64 / w))
        }
        Resize::Height(nh) => {
            let nh = nh.clamp(1, MAX_DIM);
            (r(w * nh as f64 / h), nh)
        }
        Resize::Exact(a, b) => (a.clamp(1, MAX_DIM), b.clamp(1, MAX_DIM)),
    }
}

/// A crop rectangle cut to the image: None when it starts outside or is empty.
pub fn clamp_crop(x: u32, y: u32, w: u32, h: u32, iw: u32, ih: u32) -> Option<(u32, u32, u32, u32)> {
    if x >= iw || y >= ih || w == 0 || h == 0 {
        return None;
    }
    Some((x, y, w.min(iw - x), h.min(ih - y)))
}

/// `data:<mime>;base64,<payload>`.
pub fn to_data_uri(mime: &str, bytes: &[u8]) -> String {
    format!("data:{mime};base64,{}", base64::engine::general_purpose::STANDARD.encode(bytes))
}

/// Reads a data URI, or bare base64, back into bytes: also takes the text wrapped in quotes or in
/// CSS `url(…)`, with line breaks, and URL-safe or unpadded base64. Returns (mime, bytes).
pub fn parse_data_uri(s: &str) -> Result<(Option<String>, Vec<u8>), String> {
    let mut s = s.trim();
    if let Some(r) = s.strip_prefix("url(").and_then(|r| r.strip_suffix(')')) {
        s = r.trim();
    }
    for q in ['"', '\''] {
        if let Some(r) = s.strip_prefix(q).and_then(|r| r.strip_suffix(q)) {
            s = r.trim();
        }
    }
    let (mime, payload) = match s.strip_prefix("data:") {
        Some(rest) => {
            let (head, data) = rest.split_once(',').ok_or_else(|| t("Data URI thiếu dấu phẩy trước dữ liệu").to_string())?;
            let mut parts = head.split(';');
            let mime = parts.next().unwrap_or("").trim().to_string();
            if !head.split(';').any(|p| p.trim().eq_ignore_ascii_case("base64")) {
                return Err(t("Chỉ hỗ trợ data URI dạng base64").into());
            }
            ((!mime.is_empty()).then_some(mime), data)
        }
        None => (None, s),
    };
    let clean: String = payload.chars().filter(|c| !c.is_whitespace()).collect();
    if clean.is_empty() {
        return Err(t("Không có dữ liệu base64").into());
    }
    use base64::engine::general_purpose::{STANDARD, STANDARD_NO_PAD, URL_SAFE, URL_SAFE_NO_PAD};
    let bare = clean.trim_end_matches('=');
    STANDARD
        .decode(&clean)
        .or_else(|_| URL_SAFE.decode(&clean))
        .or_else(|_| STANDARD_NO_PAD.decode(bare))
        .or_else(|_| URL_SAFE_NO_PAD.decode(bare))
        .map(|b| (mime, b))
        .map_err(|_| t("Dữ liệu base64 không hợp lệ").into())
}

/// The sizes an ICO is written with: 1..=256, sorted, no repeats.
pub fn ico_sizes(sel: &[u32]) -> Vec<u32> {
    let mut v: Vec<u32> = sel.iter().copied().filter(|s| (1..=256).contains(s)).collect();
    v.sort_unstable();
    v.dedup();
    v
}

/// `#rrggbb`, or `#rrggbbaa` when the pixel is not opaque.
pub fn hex(c: [u8; 4]) -> String {
    if c[3] == 255 {
        format!("#{:02x}{:02x}{:02x}", c[0], c[1], c[2])
    } else {
        format!("#{:02x}{:02x}{:02x}{:02x}", c[0], c[1], c[2], c[3])
    }
}

pub fn human_size(n: u64) -> String {
    if n < 1024 {
        format!("{n} B")
    } else if n < 1024 * 1024 {
        format!("{:.1} KB", n as f64 / 1024.0)
    } else {
        format!("{:.2} MB", n as f64 / (1024.0 * 1024.0))
    }
}

/// The zoom that shows the whole image in `area` (never above 100 %).
pub fn fit_zoom(img: Vec2, area: Vec2) -> f32 {
    if img.x <= 0.0 || img.y <= 0.0 {
        return 1.0;
    }
    ((area.x - 24.0).max(1.0) / img.x).min((area.y - 24.0).max(1.0) / img.y).min(1.0)
}

/// The image pixel under a screen position, for an image of w×h drawn in `rect`.
pub fn screen_to_px(pos: Pos2, rect: Rect, w: u32, h: u32) -> Option<(u32, u32)> {
    if !rect.contains(pos) || rect.width() <= 0.0 || rect.height() <= 0.0 {
        return None;
    }
    let x = ((pos.x - rect.left()) / rect.width() * w as f32).floor() as i64;
    let y = ((pos.y - rect.top()) / rect.height() * h as f32).floor() as i64;
    (x >= 0 && y >= 0 && x < w as i64 && y < h as i64).then_some((x as u32, y as u32))
}

/// Where an image centred at `center` goes when zoomed by `k` about `anchor`.
pub fn zoom_about(center: Pos2, anchor: Pos2, k: f32) -> Pos2 {
    anchor + (center - anchor) * k
}

/// An edit of the image.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Op {
    Resize(u32, u32, bool),
    Crop(u32, u32, u32, u32),
    RotL,
    RotR,
    Rot180,
    FlipH,
    FlipV,
    Orient(Orientation),
}

pub fn apply_op(img: &DynamicImage, op: Op) -> DynamicImage {
    match op {
        Op::Resize(w, h, hq) => img.resize_exact(w, h, if hq { FilterType::Lanczos3 } else { FilterType::Triangle }),
        Op::Crop(x, y, w, h) => {
            let (iw, ih) = img.dimensions();
            match clamp_crop(x, y, w, h, iw, ih) {
                Some((x, y, w, h)) => img.crop_imm(x, y, w, h),
                None => img.clone(),
            }
        }
        Op::RotL => img.rotate270(),
        Op::RotR => img.rotate90(),
        Op::Rot180 => img.rotate180(),
        Op::FlipH => img.fliph(),
        Op::FlipV => img.flipv(),
        Op::Orient(o) => {
            let mut i = img.clone();
            i.apply_orientation(o);
            i
        }
    }
}

/// The output formats.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub enum OutFmt {
    Png,
    Jpeg,
    WebP,
    Bmp,
    Gif,
    Ico,
}

impl OutFmt {
    pub const ALL: [OutFmt; 6] = [OutFmt::Png, OutFmt::Jpeg, OutFmt::WebP, OutFmt::Bmp, OutFmt::Gif, OutFmt::Ico];
    pub fn label(self) -> &'static str {
        match self {
            OutFmt::Png => "PNG",
            OutFmt::Jpeg => "JPEG",
            OutFmt::WebP => "WebP",
            OutFmt::Bmp => "BMP",
            OutFmt::Gif => "GIF",
            OutFmt::Ico => "ICO",
        }
    }
    pub fn ext(self) -> &'static str {
        match self {
            OutFmt::Png => "png",
            OutFmt::Jpeg => "jpg",
            OutFmt::WebP => "webp",
            OutFmt::Bmp => "bmp",
            OutFmt::Gif => "gif",
            OutFmt::Ico => "ico",
        }
    }
    pub fn mime(self) -> &'static str {
        match self {
            OutFmt::Png => "image/png",
            OutFmt::Jpeg => "image/jpeg",
            OutFmt::WebP => "image/webp",
            OutFmt::Bmp => "image/bmp",
            OutFmt::Gif => "image/gif",
            OutFmt::Ico => "image/x-icon",
        }
    }
}

/// The image on a white background, for formats without alpha (JPEG).
pub fn flatten_white(img: &DynamicImage) -> image::RgbImage {
    let rgba = img.to_rgba8();
    let (w, h) = rgba.dimensions();
    let mut out = image::RgbImage::new(w, h);
    for (o, i) in out.pixels_mut().zip(rgba.pixels()) {
        let a = i[3] as u32;
        for c in 0..3 {
            o[c] = ((i[c] as u32 * a + 255 * (255 - a) + 127) / 255) as u8;
        }
    }
    out
}

/// The image scaled to fit an s×s square (keeping its ratio) and centred on a transparent canvas.
pub fn square_fit(img: &DynamicImage, s: u32) -> RgbaImage {
    let (w, h) = img.dimensions();
    let (nw, nh) = if w >= h { resize_dims(w, h, Resize::Width(s)) } else { resize_dims(w, h, Resize::Height(s)) };
    let (nw, nh) = (nw.min(s), nh.min(s));
    let scaled = img.resize_exact(nw, nh, FilterType::Lanczos3).to_rgba8();
    let mut canvas = RgbaImage::new(s, s);
    image::imageops::overlay(&mut canvas, &scaled, ((s - nw) / 2) as i64, ((s - nh) / 2) as i64);
    canvas
}

pub fn encode_ico(img: &DynamicImage, sizes: &[u32]) -> Result<Vec<u8>, String> {
    let sizes = ico_sizes(sizes);
    if sizes.is_empty() {
        return Err(t("Chọn ít nhất một kích thước ICO").into());
    }
    let mut frames = Vec::new();
    for s in sizes {
        let sq = square_fit(img, s);
        frames.push(image::codecs::ico::IcoFrame::as_png(sq.as_raw(), s, s, image::ExtendedColorType::Rgba8).map_err(|e| e.to_string())?);
    }
    let mut out = Vec::new();
    image::codecs::ico::IcoEncoder::new(&mut out).encode_images(&frames).map_err(|e| e.to_string())?;
    Ok(out)
}

/// Encodes the image. `quality` is JPEG's 1..=100; `ico` the ICO sizes.
pub fn encode(img: &DynamicImage, fmt: OutFmt, quality: u8, ico: &[u32]) -> Result<Vec<u8>, String> {
    let mut out = Cursor::new(Vec::new());
    let e = |e: image::ImageError| e.to_string();
    match fmt {
        OutFmt::Png => img.write_to(&mut out, ImageFormat::Png).map_err(e)?,
        OutFmt::Jpeg => {
            let enc = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, quality.clamp(1, 100));
            DynamicImage::ImageRgb8(flatten_white(img)).write_with_encoder(enc).map_err(e)?
        }
        OutFmt::WebP => DynamicImage::ImageRgba8(img.to_rgba8()).write_to(&mut out, ImageFormat::WebP).map_err(e)?,
        OutFmt::Bmp => DynamicImage::ImageRgba8(img.to_rgba8()).write_to(&mut out, ImageFormat::Bmp).map_err(e)?,
        OutFmt::Gif => DynamicImage::ImageRgba8(img.to_rgba8()).write_to(&mut out, ImageFormat::Gif).map_err(e)?,
        OutFmt::Ico => return encode_ico(img, ico),
    }
    Ok(out.into_inner())
}

/// System fonts for SVG text, loaded once (only for SVGs that have text).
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

/// Rasterises an SVG at w×h (0 for its own size) on an optional background. Returns the image and
/// the SVG's own size.
pub fn rasterise_svg(data: &[u8], w: u32, h: u32, bg: Option<[u8; 4]>) -> Result<(DynamicImage, (f32, f32)), String> {
    let mut opt = usvg::Options::default();
    if data.windows(5).any(|x| x == b"<text") {
        opt.fontdb = fontdb();
    }
    let tree = usvg::Tree::from_data(data, &opt).map_err(|e| tf(format!("SVG không hợp lệ: {e}")))?;
    let size = tree.size();
    let (nw, nh) = (size.width(), size.height());
    let (w, h) = if w == 0 || h == 0 { ((nw.ceil() as u32).max(1), (nh.ceil() as u32).max(1)) } else { (w, h) };
    if w > MAX_DIM || h > MAX_DIM {
        return Err(tf(format!("Kích thước quá lớn (tối đa {MAX_DIM} px)")));
    }
    let mut pm = resvg::tiny_skia::Pixmap::new(w, h).ok_or_else(|| t("Không tạo được ảnh").to_string())?;
    if let Some([r, g, b, a]) = bg {
        pm.fill(resvg::tiny_skia::Color::from_rgba8(r, g, b, a));
    }
    resvg::render(&tree, resvg::tiny_skia::Transform::from_scale(w as f32 / nw.max(0.001), h as f32 / nh.max(0.001)), &mut pm.as_mut());
    let mut px = pm.take();
    // tiny-skia keeps premultiplied alpha.
    for c in px.chunks_exact_mut(4) {
        let a = c[3] as u32;
        if a > 0 && a < 255 {
            for v in &mut c[..3] {
                *v = ((*v as u32 * 255 + a / 2) / a).min(255) as u8;
            }
        }
    }
    let img = RgbaImage::from_raw(w, h, px).ok_or_else(|| t("Không tạo được ảnh").to_string())?;
    Ok((DynamicImage::ImageRgba8(img), (nw, nh)))
}

fn looks_like_svg(bytes: &[u8], name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    if lower.ends_with(".svg") || lower.ends_with(".svgz") {
        return true;
    }
    let head = String::from_utf8_lossy(&bytes[..bytes.len().min(512)]).trim_start_matches('\u{feff}').trim_start().to_ascii_lowercase();
    head.starts_with("<svg") || (head.starts_with("<?xml") && head.contains("<svg")) || (head.starts_with("<!--") && head.contains("<svg"))
}

/// A friendly name of a pixel layout.
fn color_label(ct: image::ColorType) -> String {
    use image::ColorType as C;
    match ct {
        C::L8 => "Gray 8-bit".into(),
        C::La8 => "Gray + Alpha 8-bit".into(),
        C::Rgb8 => "RGB 8-bit".into(),
        C::Rgba8 => "RGBA 8-bit".into(),
        C::L16 => "Gray 16-bit".into(),
        C::La16 => "Gray + Alpha 16-bit".into(),
        C::Rgb16 => "RGB 16-bit".into(),
        C::Rgba16 => "RGBA 16-bit".into(),
        C::Rgb32F => "RGB 32-bit float".into(),
        C::Rgba32F => "RGBA 32-bit float".into(),
        other => format!("{other:?}"),
    }
}

fn orientation_label(o: Orientation) -> &'static str {
    match o {
        Orientation::NoTransforms => t("Bình thường (1)"),
        Orientation::FlipHorizontal => t("Lật ngang (2)"),
        Orientation::Rotate180 => t("Xoay 180° (3)"),
        Orientation::FlipVertical => t("Lật dọc (4)"),
        Orientation::Rotate90FlipH => t("Xoay 90° + lật (5)"),
        Orientation::Rotate90 => t("Xoay 90° (6)"),
        Orientation::Rotate270FlipH => t("Xoay 270° + lật (7)"),
        Orientation::Rotate270 => t("Xoay 270° (8)"),
    }
}

// ---------------------------------------------------------------------------------------------
// Worker jobs
// ---------------------------------------------------------------------------------------------

#[derive(Clone)]
struct Info {
    name: String,
    path: Option<PathBuf>,
    format: String,
    mime: String,
    file_size: Option<u64>,
    color: String,
    orientation: Option<Orientation>,
    /// The original (decoded) size.
    orig: (u32, u32),
    gif: bool,
}

struct Opened {
    img: DynamicImage,
    color: egui::ColorImage,
    info: Info,
    bytes: Option<Arc<Vec<u8>>>,
    svg: Option<(String, (f32, f32))>,
}

enum Msg {
    Opened(Result<Opened, String>),
    /// The new image, its texture, and whether the old one goes on the undo stack.
    Edited(Result<(Arc<DynamicImage>, egui::ColorImage), String>, bool),
    Saved(Result<(PathBuf, u64), String>),
    Uri(Result<String, String>),
    Copy(egui::ColorImage),
}

/// The texture of an image, scaled down past the GPU limit.
fn display_image(img: &DynamicImage) -> egui::ColorImage {
    let (w, h) = img.dimensions();
    let rgba = if w.max(h) > MAX_TEX { img.resize(MAX_TEX, MAX_TEX, FilterType::Triangle).to_rgba8() } else { img.to_rgba8() };
    egui::ColorImage::from_rgba_unmultiplied([rgba.width() as usize, rgba.height() as usize], rgba.as_raw())
}

fn full_color_image(img: &DynamicImage) -> egui::ColorImage {
    let rgba = img.to_rgba8();
    egui::ColorImage::from_rgba_unmultiplied([rgba.width() as usize, rgba.height() as usize], rgba.as_raw())
}

fn from_color_image(c: &egui::ColorImage) -> DynamicImage {
    let mut buf = Vec::with_capacity(c.pixels().len() * 4);
    for px in c.pixels() {
        buf.extend_from_slice(&px.to_srgba_unmultiplied());
    }
    let img = RgbaImage::from_raw(c.width() as u32, c.height() as u32, buf).unwrap_or_default();
    DynamicImage::ImageRgba8(img)
}

fn decode_bytes(bytes: Vec<u8>, name: String, path: Option<PathBuf>) -> Result<Opened, String> {
    let size = bytes.len() as u64;
    if looks_like_svg(&bytes, &name) {
        let (img, nat) = rasterise_svg(&bytes, 0, 0, None)?;
        let text = String::from_utf8_lossy(&bytes).into_owned();
        let (w, h) = img.dimensions();
        let info = Info { name, path, format: "SVG".into(), mime: "image/svg+xml".into(), file_size: Some(size), color: "RGBA 8-bit".into(), orientation: None, orig: (w, h), gif: false };
        let color = display_image(&img);
        return Ok(Opened { img, color, info, bytes: Some(Arc::new(bytes)), svg: Some((text, nat)) });
    }
    let reader = image::ImageReader::new(Cursor::new(&bytes)).with_guessed_format().map_err(|e| e.to_string())?;
    let fmt = reader.format().ok_or_else(|| t("Không nhận ra định dạng ảnh").to_string())?;
    let mut dec = reader.into_decoder().map_err(|e| e.to_string())?;
    let orientation = dec.orientation().ok().filter(|o| *o != Orientation::NoTransforms);
    let ct = dec.color_type();
    let img = DynamicImage::from_decoder(dec).map_err(|e| e.to_string())?;
    let info = Info {
        name,
        path,
        format: format!("{fmt:?}").to_uppercase(),
        mime: fmt.to_mime_type().to_string(),
        file_size: Some(size),
        color: color_label(ct),
        orientation,
        orig: img.dimensions(),
        gif: fmt == ImageFormat::Gif,
    };
    let color = display_image(&img);
    Ok(Opened { img, color, info, bytes: Some(Arc::new(bytes)), svg: None })
}

fn from_pixels(img: DynamicImage, name: &str, format: &str) -> Opened {
    let info = Info { name: name.into(), path: None, format: format.into(), mime: "image/png".into(), file_size: None, color: color_label(img.color()), orientation: None, orig: img.dimensions(), gif: false };
    let color = display_image(&img);
    Opened { img, color, info, bytes: None, svg: None }
}

fn same_file(a: &Path, b: &Path) -> bool {
    match (a.canonicalize(), b.canonicalize()) {
        (Ok(x), Ok(y)) => x == y,
        _ => false,
    }
}

// ---------------------------------------------------------------------------------------------
// Settings (native-tb-image.json)
// ---------------------------------------------------------------------------------------------

#[derive(Serialize, Deserialize)]
struct Saved {
    fmt: OutFmt,
    quality: u8,
    ico: Vec<u32>,
    keep: bool,
    hq: bool,
}

fn saved_path() -> PathBuf {
    devsuite_server::default_data_dir().join("native-tb-image.json")
}

fn load_saved() -> Option<Saved> {
    let t = std::fs::read_to_string(saved_path()).ok()?;
    serde_json::from_str(t.trim_start_matches('\u{feff}')).ok()
}

// ---------------------------------------------------------------------------------------------
// State
// ---------------------------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq)]
enum Tab {
    Info,
    Edit,
    Export,
    Base64,
    Svg,
}

/// The data URI's encoding: the file's own bytes, or a re-encode.
#[derive(Clone, Copy, PartialEq)]
enum UriFmt {
    Original,
    Png,
    Jpeg,
    WebP,
}

struct Doc {
    img: Arc<DynamicImage>,
    info: Info,
    bytes: Option<Arc<Vec<u8>>>,
    edited: bool,
    tex: egui::TextureHandle,
    undo: Vec<Arc<DynamicImage>>,
    original: Arc<DynamicImage>,
}

pub struct State {
    doc: Option<Doc>,
    tx: mpsc::Sender<Msg>,
    rx: mpsc::Receiver<Msg>,
    busy: Option<String>,
    tab: Tab,
    // view
    zoom: Option<f32>,
    pan: Vec2,
    view: Rect,
    picking: bool,
    hover: Option<(u32, u32, [u8; 4])>,
    swatches: Vec<String>,
    checker: Option<(bool, egui::TextureHandle)>,
    // edit
    rw: u32,
    rh: u32,
    keep: bool,
    hq: bool,
    crop: (u32, u32, u32, u32),
    // export
    fmt: OutFmt,
    quality: u8,
    ico: [bool; ICO_PRESETS.len()],
    confirm_over: Option<PathBuf>,
    // base64
    uri_fmt: UriFmt,
    uri: String,
    uri_in: String,
    // svg
    svg_text: String,
    svg_nat: Option<(f32, f32)>,
    svg_w: u32,
    svg_h: u32,
    svg_keep: bool,
    svg_white: bool,
}

impl Default for State {
    fn default() -> Self {
        let (tx, rx) = mpsc::channel();
        let saved = load_saved();
        let mut ico = [false; ICO_PRESETS.len()];
        let sel = saved.as_ref().map(|s| s.ico.clone()).unwrap_or_else(|| vec![16, 32, 48, 256]);
        for (i, s) in ICO_PRESETS.iter().enumerate() {
            ico[i] = sel.contains(s);
        }
        State {
            doc: None,
            tx,
            rx,
            busy: None,
            tab: Tab::Info,
            zoom: None,
            pan: Vec2::ZERO,
            view: Rect::NOTHING,
            picking: false,
            hover: None,
            swatches: Vec::new(),
            checker: None,
            rw: 0,
            rh: 0,
            keep: saved.as_ref().is_none_or(|s| s.keep),
            hq: saved.as_ref().is_none_or(|s| s.hq),
            crop: (0, 0, 0, 0),
            fmt: saved.as_ref().map_or(OutFmt::Png, |s| s.fmt),
            quality: saved.as_ref().map_or(85, |s| s.quality.clamp(1, 100)),
            ico,
            confirm_over: None,
            uri_fmt: UriFmt::Original,
            uri: String::new(),
            uri_in: String::new(),
            svg_text: String::new(),
            svg_nat: None,
            svg_w: 0,
            svg_h: 0,
            svg_keep: true,
            svg_white: false,
        }
    }
}

fn tex_opts() -> egui::TextureOptions {
    // Crisp pixels when zoomed in, smooth when zoomed out.
    egui::TextureOptions { magnification: egui::TextureFilter::Nearest, minification: egui::TextureFilter::Linear, wrap_mode: egui::TextureWrapMode::ClampToEdge, mipmap_mode: Some(egui::TextureFilter::Linear) }
}

fn heading(ui: &mut egui::Ui, p: &Palette, text: &str) {
    ui.add_space(6.0);
    ui.label(RichText::new(text).size(12.0).font(egui::FontId::new(12.0, crate::theme::semibold())).color(p.fg));
    ui.add_space(2.0);
}

fn note(ui: &mut egui::Ui, p: &Palette, text: &str) {
    ui.label(RichText::new(text).size(11.5).color(p.fg3));
}

/// A label and a u32 field.
fn num(ui: &mut egui::Ui, label: &str, v: &mut u32, range: std::ops::RangeInclusive<u32>) -> bool {
    ui.label(label);
    ui.add_sized([72.0, CTRL_H], egui::DragValue::new(v).range(range).speed(1.0)).changed()
}

impl State {
    fn ico_selected(&self) -> Vec<u32> {
        ICO_PRESETS.iter().zip(self.ico).filter(|(_, on)| *on).map(|(s, _)| *s).collect()
    }

    fn save_settings(&self) {
        // A screenshot run never writes the user's settings.
        if std::env::var_os("DEVSUITE_NATIVE_SHOT").is_some() {
            return;
        }
        let s = Saved { fmt: self.fmt, quality: self.quality, ico: self.ico_selected(), keep: self.keep, hq: self.hq };
        if let Ok(text) = serde_json::to_string(&s) {
            let _ = std::fs::write(saved_path(), text);
        }
    }

    /// Runs `f` on a worker thread; one job at a time.
    fn spawn(&mut self, ctx: &egui::Context, label: &str, f: impl FnOnce() -> Msg + Send + 'static) -> bool {
        if self.busy.is_some() {
            return false;
        }
        self.busy = Some(label.to_string());
        let tx = self.tx.clone();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let m = std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)).unwrap_or_else(|_| Msg::Opened(Err(t("Lỗi khi xử lý ảnh").into())));
            let _ = tx.send(m);
            ctx.request_repaint();
        });
        true
    }

    fn open_path(&mut self, ctx: &egui::Context, path: PathBuf) {
        self.spawn(ctx, t("Đang mở ảnh…"), move || {
            let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            Msg::Opened(std::fs::read(&path).map_err(|e| e.to_string()).and_then(|b| decode_bytes(b, name, Some(path))))
        });
    }

    fn open_dialog(&mut self, ctx: &egui::Context) {
        if self.busy.is_some() {
            return;
        }
        let mut d = rfd::FileDialog::new().set_title(t("Mở ảnh")).add_filter(t("Ảnh"), &["png", "jpg", "jpeg", "gif", "webp", "bmp", "ico", "svg", "svgz"]).add_filter(t("Tất cả file"), &["*"]);
        if let Some(dir) = self.doc.as_ref().and_then(|d| d.info.path.as_ref()).and_then(|p| p.parent()) {
            d = d.set_directory(dir);
        }
        if let Some(path) = d.pick_file() {
            self.open_path(ctx, path);
        }
    }

    fn open_bytes(&mut self, ctx: &egui::Context, bytes: Vec<u8>, name: String) {
        self.spawn(ctx, t("Đang mở ảnh…"), move || Msg::Opened(decode_bytes(bytes, name, None)));
    }

    fn edit(&mut self, ctx: &egui::Context, op: Op) {
        let Some(doc) = &self.doc else { return };
        let img = doc.img.clone();
        self.spawn(ctx, t("Đang xử lý…"), move || {
            let out = apply_op(&img, op);
            let color = display_image(&out);
            Msg::Edited(Ok((Arc::new(out), color)), true)
        });
    }

    /// Shows `img` without touching the undo stack (undo, revert).
    fn restore(&mut self, ctx: &egui::Context, img: Arc<DynamicImage>) {
        self.spawn(ctx, t("Đang xử lý…"), move || {
            let color = display_image(&img);
            Msg::Edited(Ok((img, color)), false)
        });
    }

    fn undo(&mut self, ctx: &egui::Context) {
        if self.busy.is_some() {
            return;
        }
        let Some(prev) = self.doc.as_mut().and_then(|d| d.undo.pop()) else { return };
        self.restore(ctx, prev);
    }

    fn revert(&mut self, ctx: &egui::Context) {
        if self.busy.is_some() {
            return;
        }
        let Some(doc) = &mut self.doc else { return };
        let orig = doc.original.clone();
        let cur = doc.img.clone();
        doc.undo.push(cur);
        if doc.undo.len() > UNDO_MAX {
            doc.undo.remove(0);
        }
        self.restore(ctx, orig);
    }

    fn copy_image(&mut self, ctx: &egui::Context) {
        let Some(doc) = &self.doc else { return };
        let img = doc.img.clone();
        self.spawn(ctx, t("Đang sao chép…"), move || Msg::Copy(full_color_image(&img)));
    }

    fn default_name(&self, ext: &str) -> String {
        let stem = self.doc.as_ref().map(|d| Path::new(&d.info.name).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()).filter(|s| !s.is_empty()).unwrap_or_else(|| "image".into());
        format!("{stem}.{ext}")
    }

    fn save_dialog(&mut self, ctx: &egui::Context) {
        if self.busy.is_some() || self.doc.is_none() {
            return;
        }
        self.save_settings();
        let fmt = self.fmt;
        let mut d = rfd::FileDialog::new().set_title(t("Lưu ảnh")).set_file_name(self.default_name(fmt.ext())).add_filter(fmt.label(), &[fmt.ext()]);
        let src = self.doc.as_ref().and_then(|d| d.info.path.clone());
        if let Some(dir) = src.as_ref().and_then(|p| p.parent()) {
            d = d.set_directory(dir);
        }
        let Some(path) = d.save_file() else { return };
        if src.as_ref().is_some_and(|s| same_file(s, &path)) {
            // Never overwrite the source without asking.
            self.confirm_over = Some(path);
        } else {
            self.save_to(ctx, path);
        }
    }

    fn save_to(&mut self, ctx: &egui::Context, path: PathBuf) {
        let Some(doc) = &self.doc else { return };
        let (img, fmt, q, ico) = (doc.img.clone(), self.fmt, self.quality, self.ico_selected());
        self.spawn(ctx, t("Đang lưu…"), move || {
            Msg::Saved(encode(&img, fmt, q, &ico).and_then(|b| {
                std::fs::write(&path, &b).map_err(|e| e.to_string())?;
                Ok((path, b.len() as u64))
            }))
        });
    }

    fn make_uri(&mut self, ctx: &egui::Context) {
        let Some(doc) = &self.doc else { return };
        let original = (self.uri_fmt == UriFmt::Original && !doc.edited).then(|| doc.bytes.clone().map(|b| (b, doc.info.mime.clone()))).flatten();
        let (img, fmt, q) = (doc.img.clone(), self.uri_fmt, self.quality);
        self.spawn(ctx, t("Đang mã hoá…"), move || {
            if let Some((b, mime)) = original {
                return Msg::Uri(Ok(to_data_uri(&mime, &b)));
            }
            let f = match fmt {
                UriFmt::Jpeg => OutFmt::Jpeg,
                UriFmt::WebP => OutFmt::WebP,
                _ => OutFmt::Png,
            };
            Msg::Uri(encode(&img, f, q, &[]).map(|b| to_data_uri(f.mime(), &b)))
        });
    }

    fn decode_uri(&mut self, ctx: &egui::Context, text: String) {
        self.spawn(ctx, t("Đang giải mã…"), move || {
            Msg::Opened(parse_data_uri(&text).and_then(|(mime, b)| {
                let name = if mime.as_deref() == Some("image/svg+xml") { "data-uri.svg" } else { "data-uri" };
                decode_bytes(b, name.into(), None).map(|mut o| {
                    o.info.format = format!("{} (data URI)", o.info.format);
                    o
                })
            }))
        });
    }

    fn render_svg(&mut self, ctx: &egui::Context) {
        let data = self.svg_text.clone().into_bytes();
        let (w, h) = (self.svg_w, self.svg_h);
        let bg = self.svg_white.then_some([255, 255, 255, 255]);
        let size = data.len() as u64;
        self.spawn(ctx, t("Đang chuyển SVG…"), move || {
            Msg::Opened(rasterise_svg(&data, w, h, bg).map(|(img, nat)| {
                let mut o = from_pixels(img, "svg.png", "SVG");
                o.info.file_size = Some(size);
                o.svg = Some((String::from_utf8_lossy(&data).into_owned(), nat));
                o
            }))
        });
    }

    fn set_dims_fields(&mut self) {
        if let Some(d) = &self.doc {
            let (w, h) = d.img.dimensions();
            self.rw = w;
            self.rh = h;
            self.crop = (0, 0, w, h);
        }
    }

    fn poll(&mut self, ctx: &egui::Context) {
        while let Ok(m) = self.rx.try_recv() {
            self.busy = None;
            match m {
                Msg::Opened(Ok(o)) => {
                    if let Some((text, nat)) = &o.svg {
                        self.svg_text = text.clone();
                        self.svg_nat = Some(*nat);
                        (self.svg_w, self.svg_h) = o.img.dimensions();
                    }
                    let tex = ctx.load_texture("tb-image", o.color, tex_opts());
                    let img = Arc::new(o.img);
                    self.doc = Some(Doc { original: img.clone(), img, info: o.info, bytes: o.bytes, edited: false, tex, undo: Vec::new() });
                    self.zoom = None;
                    self.pan = Vec2::ZERO;
                    self.uri.clear();
                    self.hover = None;
                    self.set_dims_fields();
                }
                Msg::Opened(Err(e)) => kit::toast(ctx, kit::Kind::Error, e),
                Msg::Edited(Ok((img, color)), push) => {
                    let Some(doc) = &mut self.doc else { continue };
                    let old = std::mem::replace(&mut doc.img, img);
                    if old.dimensions() != doc.img.dimensions() {
                        self.zoom = None;
                        self.pan = Vec2::ZERO;
                    }
                    if push {
                        doc.undo.push(old);
                        if doc.undo.len() > UNDO_MAX {
                            doc.undo.remove(0);
                        }
                    }
                    doc.edited = !Arc::ptr_eq(&doc.img, &doc.original);
                    doc.tex.set(color, tex_opts());
                    self.uri.clear();
                    self.set_dims_fields();
                }
                Msg::Edited(Err(e), _) => kit::toast(ctx, kit::Kind::Error, e),
                Msg::Saved(Ok((path, n))) => {
                    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                    kit::toast(ctx, kit::Kind::Ok, tf(format!("Đã lưu {name} ({})", human_size(n))));
                }
                Msg::Saved(Err(e)) => kit::toast(ctx, kit::Kind::Error, tf(format!("Không lưu được: {e}"))),
                Msg::Uri(Ok(u)) => self.uri = u,
                Msg::Uri(Err(e)) => kit::toast(ctx, kit::Kind::Error, e),
                Msg::Copy(c) => {
                    ctx.copy_image(c);
                    kit::toast(ctx, kit::Kind::Ok, t("Đã sao chép ảnh"));
                }
            }
        }
    }

    /// Paste, drop and shortcuts.
    fn input(&mut self, ctx: &egui::Context) {
        let typing = ctx.egui_wants_keyboard_input();
        let (events, dropped) = ctx.input(|i| (i.events.clone(), i.raw.dropped_files.clone()));
        if let Some(f) = dropped.into_iter().next() {
            let name = f.path().file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            let path = f.path().to_path_buf();
            self.spawn(ctx, t("Đang mở ảnh…"), move || {
                let path = path.is_absolute().then_some(path);
                Msg::Opened(f.bytes().and_then(|b| decode_bytes(b, name, path)))
            });
        }
        for e in events {
            match e {
                egui::Event::PasteImage(c) => {
                    self.spawn(ctx, t("Đang mở ảnh…"), move || Msg::Opened(Ok(from_pixels(from_color_image(&c), "clipboard.png", "Clipboard"))));
                }
                egui::Event::Paste(s) if !typing => self.paste_text(ctx, s),
                _ => {}
            }
        }
        if typing {
            return;
        }
        use egui::{Key, Modifiers};
        let (open, save, undo, fit, one, zin, zout) = ctx.input_mut(|i| {
            (
                i.consume_key(Modifiers::COMMAND, Key::O),
                i.consume_key(Modifiers::COMMAND, Key::S),
                i.consume_key(Modifiers::COMMAND, Key::Z),
                i.consume_key(Modifiers::NONE, Key::Num0),
                i.consume_key(Modifiers::NONE, Key::Num1),
                i.consume_key(Modifiers::NONE, Key::Plus) || i.consume_key(Modifiers::NONE, Key::Equals),
                i.consume_key(Modifiers::NONE, Key::Minus),
            )
        });
        if open {
            self.open_dialog(ctx);
        }
        if save {
            self.save_dialog(ctx);
        }
        if undo {
            self.undo(ctx);
        }
        if fit {
            self.zoom = None;
            self.pan = Vec2::ZERO;
        }
        if one && self.doc.is_some() {
            self.set_zoom(1.0, None);
        }
        if zin {
            self.zoom_by(1.25, None);
        }
        if zout {
            self.zoom_by(0.8, None);
        }
    }

    /// Pasted text: a data URI, SVG markup or a path to an image.
    fn paste_text(&mut self, ctx: &egui::Context, s: String) {
        let s = s.trim().trim_matches('"').to_string();
        if s.starts_with("data:") {
            self.decode_uri(ctx, s);
        } else if s.starts_with("<svg") || (s.starts_with("<?xml") && s.contains("<svg")) {
            self.svg_text = s;
            self.tab = Tab::Svg;
            self.svg_w = 0;
            self.svg_h = 0;
            self.render_svg(ctx);
        } else if !s.contains('\n') && Path::new(&s).is_file() {
            self.open_path(ctx, PathBuf::from(s));
        }
    }

    fn cur_zoom(&self) -> f32 {
        let Some(doc) = &self.doc else { return 1.0 };
        let (w, h) = doc.img.dimensions();
        self.zoom.unwrap_or_else(|| fit_zoom(Vec2::new(w as f32, h as f32), self.view.size()))
    }

    fn set_zoom(&mut self, z: f32, anchor: Option<Pos2>) {
        let k = z / self.cur_zoom();
        self.zoom_by(k, anchor);
    }

    fn zoom_by(&mut self, k: f32, anchor: Option<Pos2>) {
        if self.doc.is_none() || !self.view.is_positive() {
            return;
        }
        let z = self.cur_zoom();
        let z2 = (z * k).clamp(0.01, 64.0);
        let k = z2 / z;
        let c = self.view.center();
        let nc = zoom_about(c + self.pan, anchor.unwrap_or(c), k);
        self.pan = nc - c;
        self.zoom = Some(z2);
    }

    // -----------------------------------------------------------------------------------------
    // UI
    // -----------------------------------------------------------------------------------------

    pub fn ui(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let ctx = ui.ctx().clone();
        self.poll(&ctx);
        self.input(&ctx);
        self.toolbar(ui, p);
        ui.add_space(6.0);
        let avail = ui.available_rect_before_wrap();
        let narrow = avail.width() < 640.0;
        let (view, tools) = if narrow {
            let h = (avail.height() * 0.5).max(220.0).min(avail.height());
            (Rect::from_min_size(avail.min, Vec2::new(avail.width(), h)), Rect::from_min_max(Pos2::new(avail.left(), avail.top() + h + 8.0), avail.max))
        } else {
            let split = avail.right() - SIDE_W;
            (Rect::from_min_max(avail.min, Pos2::new(split - 10.0, avail.bottom())), Rect::from_min_max(Pos2::new(split, avail.top()), avail.max))
        };
        ui.scope_builder(egui::UiBuilder::new().max_rect(view), |ui| self.preview_ui(ui, p));
        if tools.height() > 40.0 {
            ui.scope_builder(egui::UiBuilder::new().max_rect(tools), |ui| self.tools_ui(ui, p));
        }
        ui.advance_cursor_after_rect(avail);
        self.overwrite_modal(&ctx, p);
    }

    fn toolbar(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let ctx = ui.ctx().clone();
        let has = self.doc.is_some();
        let idle = self.busy.is_none();
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            if kit::btn(ui, p, "folder", t("Mở ảnh…")).on_hover_text(t("Mở ảnh (Ctrl+O) — hoặc dán (Ctrl+V), kéo thả file")).clicked() {
                self.open_dialog(&ctx);
            }
            ui.add_enabled_ui(has && idle, |ui| {
                if kit::btn(ui, p, "save", t("Lưu thành…")).on_hover_text(t("Lưu ảnh với định dạng ở tab Xuất (Ctrl+S)")).clicked() {
                    self.save_dialog(&ctx);
                }
                if kit::btn(ui, p, "copy", "").on_hover_text(t("Sao chép ảnh vào clipboard")).clicked() {
                    self.copy_image(&ctx);
                }
            });
            kit::tb_sep(ui, p);
            let can_undo = self.doc.as_ref().is_some_and(|d| !d.undo.is_empty());
            ui.add_enabled_ui(can_undo && idle, |ui| {
                if kit::btn(ui, p, "history", "").on_hover_text(t("Hoàn tác (Ctrl+Z)")).clicked() {
                    self.undo(&ctx);
                }
            });
            let edited = self.doc.as_ref().is_some_and(|d| d.edited);
            ui.add_enabled_ui(edited && idle, |ui| {
                if kit::btn(ui, p, "refresh", "").on_hover_text(t("Khôi phục ảnh gốc")).clicked() {
                    self.revert(&ctx);
                }
            });
            kit::tb_sep(ui, p);
            ui.add_enabled_ui(has, |ui| {
                if kit::btn(ui, p, "minus", "").on_hover_text(t("Thu nhỏ (−)")).clicked() {
                    self.zoom_by(0.8, None);
                }
                let label = format!("{:.0}%", self.cur_zoom() * 100.0);
                let (r, resp) = ui.allocate_exact_size(Vec2::new(52.0, CTRL_H), Sense::click());
                ui.painter().text(r.center(), egui::Align2::CENTER_CENTER, label, egui::FontId::monospace(12.5), p.fg2);
                if resp.on_hover_text(t("Bấm để về 100% (phím 1)")).clicked() {
                    self.set_zoom(1.0, None);
                }
                if kit::btn(ui, p, "plus", "").on_hover_text(t("Phóng to (+)")).clicked() {
                    self.zoom_by(1.25, None);
                }
                if kit::btn(ui, p, "collapse", t("Vừa khung")).on_hover_text(t("Vừa khung (phím 0, hoặc nhấp đúp vào ảnh)")).clicked() {
                    self.zoom = None;
                    self.pan = Vec2::ZERO;
                }
                kit::tb_sep(ui, p);
                let r = kit::icon_btn_on(ui, p, "droplet", t("Chọn màu: bấm vào ảnh để sao chép mã hex"), self.picking);
                if r.clicked() {
                    self.picking = !self.picking;
                }
            });
            if let Some(b) = &self.busy {
                ui.add_space(6.0);
                ui.add(egui::Spinner::new().size(14.0).color(p.accent));
                ui.label(RichText::new(b.as_str()).color(p.fg2));
            }
        });
    }

    fn checker(&mut self, ctx: &egui::Context, dark: bool) -> egui::TextureId {
        if let Some((d, tex)) = &self.checker {
            if *d == dark {
                return tex.id();
            }
        }
        let (a, b) = if dark { (Color32::from_gray(0x3a), Color32::from_gray(0x2c)) } else { (Color32::WHITE, Color32::from_gray(0xe3)) };
        let img = egui::ColorImage::new([2, 2], vec![a, b, b, a]);
        let opts = egui::TextureOptions { magnification: egui::TextureFilter::Nearest, minification: egui::TextureFilter::Nearest, wrap_mode: egui::TextureWrapMode::Repeat, mipmap_mode: None };
        let tex = ctx.load_texture("tb-image-checker", img, opts);
        let id = tex.id();
        self.checker = Some((dark, tex));
        id
    }

    fn preview_ui(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let ctx = ui.ctx().clone();
        let full = ui.available_rect_before_wrap();
        let area = Rect::from_min_max(full.min, Pos2::new(full.right(), full.bottom() - 26.0));
        self.view = area;
        let hovering_files = ctx.input(|i| !i.raw.hovered_files.is_empty());
        let Some((doc_img, tex_id)) = self.doc.as_ref().map(|d| (d.img.clone(), d.tex.id())) else {
            ui.scope_builder(egui::UiBuilder::new().max_rect(full), |ui| {
                if let Some(b) = &self.busy {
                    kit::loading(ui, p, b);
                } else {
                    let mut open = false;
                    kit::empty_state(ui, p, "image", RichText::new(t("Chưa có ảnh")).size(15.0).color(p.fg), t("Mở một ảnh, dán ảnh hoặc data URI (Ctrl+V), hoặc kéo thả file vào đây"), |ui| {
                        if ui.add(kit::primary(t("Mở ảnh…"), p).min_size(Vec2::new(0.0, CTRL_H))).clicked() {
                            open = true;
                        }
                        ui.add_space(6.0);
                        note(ui, p, "PNG · JPEG · GIF · WebP · BMP · ICO · SVG");
                    });
                    if open {
                        self.open_dialog(&ctx);
                    }
                }
            });
            if hovering_files {
                drop_overlay(ui, p, full);
            }
            return;
        };
        let (w, h) = doc_img.dimensions();
        let resp = ui.interact(area, ui.scope_id().with("tb-image-view"), Sense::click_and_drag());
        let painter = ui.painter_at(area);
        painter.rect_filled(area, 8.0, if p.dark { p.bg } else { p.bg2 });
        // Zoom with the wheel about the pointer, pan by dragging.
        if resp.hovered() {
            let (scroll, zd, hp) = ui.input(|i| (i.smooth_scroll_delta.y, i.zoom_delta(), i.pointer.hover_pos()));
            let f = zd * (scroll * 0.0018).exp();
            if (f - 1.0).abs() > 1e-4 {
                self.zoom_by(f, hp);
            }
        }
        if resp.dragged() && (!self.picking || resp.dragged_by(egui::PointerButton::Middle) || resp.dragged_by(egui::PointerButton::Secondary)) {
            self.pan += resp.drag_delta();
        }
        if resp.double_clicked() {
            self.zoom = None;
            self.pan = Vec2::ZERO;
        }
        let z = self.cur_zoom();
        let img_rect = Rect::from_center_size(area.center() + self.pan, Vec2::new(w as f32 * z, h as f32 * z));
        let checker = self.checker(&ctx, p.dark);
        let cell = 16.0;
        let uv = Rect::from_min_max(Pos2::ZERO, Pos2::new(img_rect.width() / cell, img_rect.height() / cell));
        painter.image(checker, img_rect, uv, Color32::WHITE);
        painter.image(tex_id, img_rect, Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)), Color32::WHITE);
        painter.rect_stroke(img_rect, 0.0, Stroke::new(1.0, p.border), egui::StrokeKind::Outside);
        // The crop rectangle, while the Edit tab is open.
        if self.tab == Tab::Edit {
            if let Some((cx, cy, cw, ch)) = clamp_crop(self.crop.0, self.crop.1, self.crop.2, self.crop.3, w, h) {
                if (cx, cy, cw, ch) != (0, 0, w, h) {
                    let r = Rect::from_min_size(img_rect.min + Vec2::new(cx as f32 * z, cy as f32 * z), Vec2::new(cw as f32 * z, ch as f32 * z));
                    let shade = Color32::from_black_alpha(110);
                    for s in [
                        Rect::from_min_max(img_rect.min, Pos2::new(img_rect.right(), r.top())),
                        Rect::from_min_max(Pos2::new(img_rect.left(), r.bottom()), img_rect.max),
                        Rect::from_min_max(Pos2::new(img_rect.left(), r.top()), Pos2::new(r.left(), r.bottom())),
                        Rect::from_min_max(Pos2::new(r.right(), r.top()), Pos2::new(img_rect.right(), r.bottom())),
                    ] {
                        painter.rect_filled(s, 0.0, shade);
                    }
                    painter.rect_stroke(r, 0.0, Stroke::new(1.5, p.accent), egui::StrokeKind::Outside);
                }
            }
        }
        // The pixel under the pointer, and the picker.
        self.hover = resp.hover_pos().and_then(|pos| screen_to_px(pos, img_rect, w, h)).map(|(x, y)| (x, y, doc_img.get_pixel(x, y).0));
        if self.picking && resp.hovered() {
            ctx.set_cursor_icon(egui::CursorIcon::Crosshair);
        } else if resp.dragged() {
            ctx.set_cursor_icon(egui::CursorIcon::Grabbing);
        } else if resp.hovered() {
            ctx.set_cursor_icon(egui::CursorIcon::Grab);
        }
        if self.picking && resp.clicked() {
            if let Some((_, _, c)) = self.hover {
                let hx = hex(c);
                ctx.copy_text(hx.clone());
                kit::toast(&ctx, kit::Kind::Ok, tf(format!("Đã sao chép {hx}")));
                self.swatches.retain(|s| *s != hx);
                self.swatches.insert(0, hx);
                self.swatches.truncate(12);
            }
        }
        if hovering_files {
            drop_overlay(ui, p, area);
        }
        // Status line.
        let status = Rect::from_min_max(Pos2::new(full.left(), area.bottom()), full.max);
        ui.scope_builder(egui::UiBuilder::new().max_rect(status.shrink2(Vec2::new(4.0, 0.0))), |ui| {
            ui.horizontal_centered(|ui| {
                ui.spacing_mut().item_spacing.x = 10.0;
                let fg = p.fg2;
                ui.label(RichText::new(format!("{w} × {h} px")).size(12.0).color(fg));
                ui.label(RichText::new(format!("{:.0}%", z * 100.0)).size(12.0).color(p.fg3));
                if let Some((x, y, c)) = self.hover {
                    ui.label(RichText::new(format!("x {x}, y {y}")).size(12.0).monospace().color(fg));
                    let (r, _) = ui.allocate_exact_size(Vec2::new(14.0, 14.0), Sense::hover());
                    ui.painter().rect_filled(r, 3.0, Color32::from_rgba_unmultiplied(c[0], c[1], c[2], c[3]));
                    ui.painter().rect_stroke(r, 3.0, Stroke::new(1.0, p.border), egui::StrokeKind::Inside);
                    ui.label(RichText::new(hex(c)).size(12.0).monospace().color(p.fg));
                    ui.label(RichText::new(format!("rgba({}, {}, {}, {})", c[0], c[1], c[2], c[3])).size(12.0).monospace().color(p.fg3));
                } else if self.picking {
                    ui.label(RichText::new(t("Bấm vào ảnh để lấy màu")).size(12.0).color(p.fg3));
                }
            });
        });
    }

    fn tools_ui(&mut self, ui: &mut egui::Ui, p: &Palette) {
        egui::Frame::new().fill(p.panel).stroke(Stroke::new(1.0, p.border)).corner_radius(8).inner_margin(10).show(ui, |ui| {
            ui.set_min_size(ui.available_size());
            let mut tab = self.tab;
            kit::seg_fill(ui, p, &mut tab, &[(Tab::Info, t("Thông tin")), (Tab::Edit, t("Sửa")), (Tab::Export, t("Xuất")), (Tab::Base64, "Base64"), (Tab::Svg, "SVG")]);
            self.tab = tab;
            ui.add_space(6.0);
            egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                ui.spacing_mut().interact_size.y = CTRL_H;
                ui.spacing_mut().button_padding.y = 6.0;
                match self.tab {
                    Tab::Info => self.info_tab(ui, p),
                    Tab::Edit => self.edit_tab(ui, p),
                    Tab::Export => self.export_tab(ui, p),
                    Tab::Base64 => self.base64_tab(ui, p),
                    Tab::Svg => self.svg_tab(ui, p),
                }
            });
        });
    }

    fn need_doc(&self, ui: &mut egui::Ui, p: &Palette) -> bool {
        if self.doc.is_none() {
            ui.add_space(12.0);
            note(ui, p, t("Mở hoặc dán một ảnh để dùng các công cụ này."));
            return false;
        }
        true
    }

    fn info_tab(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let ctx = ui.ctx().clone();
        if !self.need_doc(ui, p) {
            self.swatch_list(ui, p);
            return;
        }
        let doc = self.doc.as_ref().unwrap();
        let info = doc.info.clone();
        let (w, h) = doc.img.dimensions();
        let alpha = doc.img.color().has_alpha();
        let edited = doc.edited;
        let mut apply_orient = None;
        egui::Grid::new("tb-image-info").num_columns(2).spacing([12.0, 8.0]).show(ui, |ui| {
            let row = |ui: &mut egui::Ui, k: &str, v: String| {
                ui.label(RichText::new(k).color(p.fg2));
                ui.label(RichText::new(v).color(p.fg));
                ui.end_row();
            };
            row(ui, t("Tên"), if info.name.is_empty() { "—".into() } else { info.name.clone() });
            row(ui, t("Định dạng"), info.format.clone());
            row(ui, t("Kích thước"), format!("{} × {} px", info.orig.0, info.orig.1));
            if edited || (w, h) != info.orig {
                row(ui, t("Hiện tại"), format!("{w} × {h} px"));
            }
            row(ui, t("Dung lượng"), info.file_size.map_or_else(|| "—".into(), |n| format!("{} ({n} B)", human_size(n))));
            row(ui, t("Kiểu màu"), info.color.clone());
            row(ui, t("Trong suốt"), if alpha { t("Có kênh alpha").into() } else { t("Không").into() });
            if info.gif {
                row(ui, "GIF", t("Chỉ khung hình đầu").into());
            }
            ui.label(RichText::new(t("Hướng EXIF")).color(p.fg2));
            match info.orientation {
                Some(o) => {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(orientation_label(o));
                        if ui.small_button(t("Áp dụng")).on_hover_text(t("Xoay / lật điểm ảnh theo thẻ EXIF")).clicked() {
                            apply_orient = Some(o);
                        }
                    });
                }
                None => {
                    ui.label(RichText::new(t("Không có")).color(p.fg3));
                }
            }
            ui.end_row();
        });
        if let Some(path) = &info.path {
            ui.add_space(8.0);
            ui.label(RichText::new(t("Đường dẫn")).color(p.fg2));
            ui.horizontal(|ui| {
                let s = path.display().to_string();
                let width = ui.available_width() - 36.0;
                ui.label(RichText::new(kit::elide(ui, &s, width, 12.0)).size(12.0).color(p.fg)).on_hover_text(&s);
                if kit::icon_btn(ui, p, "copy", t("Sao chép đường dẫn")).clicked() {
                    ctx.copy_text(s);
                }
            });
        }
        if let Some(o) = apply_orient {
            self.edit(&ctx, Op::Orient(o));
            if let Some(d) = &mut self.doc {
                d.info.orientation = None;
            }
        }
        self.swatch_list(ui, p);
    }

    fn swatch_list(&mut self, ui: &mut egui::Ui, p: &Palette) {
        ui.add_space(6.0);
        heading(ui, p, t("Màu đã chọn"));
        if self.swatches.is_empty() {
            note(ui, p, t("Bật công cụ chọn màu trên thanh công cụ rồi bấm vào ảnh."));
            return;
        }
        let ctx = ui.ctx().clone();
        ui.horizontal_wrapped(|ui| {
            for s in &self.swatches {
                let c = parse_hex(s);
                let (r, resp) = ui.allocate_exact_size(Vec2::new(86.0, 26.0), Sense::click());
                let (hv, _) = kit::anim(ui, &resp);
                ui.painter().rect(r, 6.0, kit::mix(p.bg2, p.bg3, hv), Stroke::new(1.0, p.border), egui::StrokeKind::Inside);
                let sw = Rect::from_center_size(Pos2::new(r.left() + 13.0, r.center().y), Vec2::splat(14.0));
                ui.painter().rect_filled(sw, 3.0, c);
                ui.painter().text(Pos2::new(r.left() + 25.0, r.center().y), egui::Align2::LEFT_CENTER, s, egui::FontId::monospace(11.5), p.fg);
                if resp.on_hover_text(t("Sao chép")).clicked() {
                    ctx.copy_text(s.clone());
                    kit::toast(&ctx, kit::Kind::Ok, tf(format!("Đã sao chép {s}")));
                }
            }
        });
    }

    fn edit_tab(&mut self, ui: &mut egui::Ui, p: &Palette) {
        if !self.need_doc(ui, p) {
            return;
        }
        let ctx = ui.ctx().clone();
        let (w, h) = self.doc.as_ref().unwrap().img.dimensions();
        let idle = self.busy.is_none();

        heading(ui, p, t("Đổi kích thước"));
        ui.horizontal_wrapped(|ui| {
            if num(ui, "W", &mut self.rw, 1..=MAX_DIM) && self.keep {
                self.rh = resize_dims(w, h, Resize::Width(self.rw)).1;
            }
            if num(ui, "H", &mut self.rh, 1..=MAX_DIM) && self.keep {
                self.rw = resize_dims(w, h, Resize::Height(self.rh)).0;
            }
        });
        ui.horizontal_wrapped(|ui| {
            if ui.checkbox(&mut self.keep, t("Giữ tỉ lệ")).changed() && self.keep {
                self.rh = resize_dims(w, h, Resize::Width(self.rw)).1;
            }
        });
        ui.horizontal_wrapped(|ui| {
            for (label, pc) in [("25%", 25.0), ("50%", 50.0), ("200%", 200.0)] {
                if kit::btn(ui, p, "", label).clicked() {
                    (self.rw, self.rh) = resize_dims(w, h, Resize::Percent(pc));
                }
            }
            egui::ComboBox::from_id_salt("tb-image-wpreset").selected_text(t("Rộng…")).width(80.0).show_ui(ui, |ui| {
                for pw in WIDTH_PRESETS {
                    if ui.selectable_label(false, format!("{pw} px")).clicked() {
                        (self.rw, self.rh) = if self.keep { resize_dims(w, h, Resize::Width(pw)) } else { (pw, self.rh) };
                    }
                }
            });
        });
        ui.horizontal(|ui| {
            ui.label(RichText::new(t("Bộ lọc")).color(p.fg2));
            let mut hq = self.hq;
            kit::seg(ui, p, &mut hq, &[(false, t("Nhanh")), (true, t("Đẹp (Lanczos)"))]);
            self.hq = hq;
        });
        ui.add_space(4.0);
        let changed = (self.rw, self.rh) != (w, h);
        if ui.add_enabled(idle && changed, kit::primary(tf(format!("Đổi thành {} × {}", self.rw, self.rh)), p).min_size(Vec2::new(0.0, CTRL_H))).clicked() {
            self.edit(&ctx, Op::Resize(self.rw, self.rh, self.hq));
        }

        ui.add_space(8.0);
        ui.separator();
        heading(ui, p, t("Cắt ảnh"));
        let (mut x, mut y, mut cw, mut ch) = self.crop;
        x = x.min(w - 1);
        y = y.min(h - 1);
        ui.horizontal_wrapped(|ui| {
            num(ui, "X", &mut x, 0..=w - 1);
            num(ui, "Y", &mut y, 0..=h - 1);
        });
        cw = cw.clamp(1, w - x);
        ch = ch.clamp(1, h - y);
        ui.horizontal_wrapped(|ui| {
            num(ui, "W", &mut cw, 1..=w - x);
            num(ui, "H", &mut ch, 1..=h - y);
        });
        self.crop = (x, y, cw, ch);
        ui.horizontal_wrapped(|ui| {
            if kit::btn(ui, p, "", t("Toàn ảnh")).clicked() {
                self.crop = (0, 0, w, h);
            }
            if kit::btn(ui, p, "", t("Vuông ở giữa")).on_hover_text(t("Ô vuông lớn nhất ở giữa ảnh")).clicked() {
                let s = w.min(h);
                self.crop = ((w - s) / 2, (h - s) / 2, s, s);
            }
        });
        ui.add_space(4.0);
        let cropping = self.crop != (0, 0, w, h);
        if ui.add_enabled(idle && cropping, kit::primary(tf(format!("Cắt {} × {}", self.crop.2, self.crop.3)), p).min_size(Vec2::new(0.0, CTRL_H))).clicked() {
            let (x, y, cw, ch) = self.crop;
            self.edit(&ctx, Op::Crop(x, y, cw, ch));
        }
        note(ui, p, t("Vùng cắt hiện trên ảnh xem trước."));

        ui.add_space(8.0);
        ui.separator();
        heading(ui, p, t("Xoay và lật"));
        ui.add_enabled_ui(idle, |ui| {
            ui.horizontal_wrapped(|ui| {
                for (label, op) in [(t("Xoay trái"), Op::RotL), (t("Xoay phải"), Op::RotR), ("180°", Op::Rot180), (t("Lật ngang"), Op::FlipH), (t("Lật dọc"), Op::FlipV)] {
                    if kit::btn(ui, p, "", label).clicked() {
                        self.edit(&ctx, op);
                    }
                }
            });
        });
    }

    fn export_tab(&mut self, ui: &mut egui::Ui, p: &Palette) {
        if !self.need_doc(ui, p) {
            return;
        }
        let ctx = ui.ctx().clone();
        heading(ui, p, t("Định dạng"));
        let mut fmt = self.fmt;
        let items: Vec<(OutFmt, &str)> = OutFmt::ALL.iter().map(|f| (*f, f.label())).collect();
        kit::seg_fill(ui, p, &mut fmt, &items);
        self.fmt = fmt;
        ui.add_space(6.0);
        match self.fmt {
            OutFmt::Jpeg => {
                ui.horizontal(|ui| {
                    ui.label(t("Chất lượng"));
                    ui.add(egui::Slider::new(&mut self.quality, 1..=100));
                });
                note(ui, p, t("JPEG không có alpha: vùng trong suốt thành nền trắng."));
            }
            OutFmt::WebP => note(ui, p, t("WebP được lưu dạng lossless (không mất chất lượng).")),
            OutFmt::Gif => note(ui, p, t("GIF tối đa 256 màu, lưu một khung hình.")),
            OutFmt::Bmp => note(ui, p, t("BMP không nén, file lớn.")),
            OutFmt::Png => note(ui, p, t("PNG không mất chất lượng, giữ độ trong suốt.")),
            OutFmt::Ico => {
                ui.label(RichText::new(t("Các kích thước trong file ICO")).color(p.fg2));
                ui.horizontal_wrapped(|ui| {
                    for (i, s) in ICO_PRESETS.iter().enumerate() {
                        ui.checkbox(&mut self.ico[i], format!("{s}"));
                    }
                });
                ui.horizontal_wrapped(|ui| {
                    if ui.small_button(t("Biểu tượng app")).on_hover_text("16, 24, 32, 48, 64, 128, 256").clicked() {
                        self.ico = [true; ICO_PRESETS.len()];
                    }
                    if ui.small_button("favicon").on_hover_text("16, 32, 48").clicked() {
                        self.ico = ICO_PRESETS.map(|s| matches!(s, 16 | 32 | 48));
                    }
                });
                note(ui, p, t("Ảnh không vuông được đặt giữa nền trong suốt."));
            }
        }
        ui.add_space(8.0);
        let ok = self.busy.is_none() && (self.fmt != OutFmt::Ico || self.ico.iter().any(|b| *b));
        ui.horizontal_wrapped(|ui| {
            if ui.add_enabled(ok, kit::primary(tf(format!("Lưu {}…", self.fmt.label())), p).min_size(Vec2::new(0.0, CTRL_H))).clicked() {
                self.save_dialog(&ctx);
            }
            if kit::btn(ui, p, "copy", t("Sao chép ảnh")).clicked() {
                self.copy_image(&ctx);
            }
        });
        note(ui, p, tf(format!("Tên gợi ý: {}", self.default_name(self.fmt.ext()))).as_str());
        if self.doc.as_ref().is_some_and(|d| d.info.path.is_some()) {
            note(ui, p, t("File gốc không bị ghi đè nếu bạn chưa xác nhận."));
        }
    }

    fn base64_tab(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let ctx = ui.ctx().clone();
        heading(ui, p, t("Ảnh → data URI"));
        if self.doc.is_some() {
            let mut f = self.uri_fmt;
            if kit::seg_fill(ui, p, &mut f, &[(UriFmt::Original, t("Gốc")), (UriFmt::Png, "PNG"), (UriFmt::Jpeg, "JPEG"), (UriFmt::WebP, "WebP")]) {
                self.uri.clear();
            }
            self.uri_fmt = f;
            let doc = self.doc.as_ref().unwrap();
            if self.uri_fmt == UriFmt::Original && (doc.edited || doc.bytes.is_none()) {
                note(ui, p, t("Ảnh đã sửa hoặc không có file gốc: dùng PNG."));
            }
            ui.add_space(4.0);
            if ui.add_enabled(self.busy.is_none(), kit::primary(t("Tạo data URI"), p).min_size(Vec2::new(0.0, CTRL_H))).clicked() {
                self.make_uri(&ctx);
            }
            if !self.uri.is_empty() {
                ui.add_space(6.0);
                note(ui, p, tf(format!("{} ký tự", self.uri.len())).as_str());
                let shown: String = self.uri.chars().take(600).collect();
                egui::Frame::new().fill(p.bg).stroke(Stroke::new(1.0, p.border)).corner_radius(6).inner_margin(8).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    let more = if self.uri.len() > 600 { "…" } else { "" };
                    ui.add(egui::Label::new(RichText::new(format!("{shown}{more}")).monospace().size(11.0).color(p.fg2)).wrap());
                });
                ui.add_space(4.0);
                ui.horizontal_wrapped(|ui| {
                    let b64 = self.uri.split_once(',').map(|x| x.1).unwrap_or("");
                    let copies = [
                        (t("Sao chép URI"), self.uri.clone()),
                        ("Base64", b64.to_string()),
                        ("CSS", format!("background-image: url(\"{}\");", self.uri)),
                        ("<img>", format!("<img src=\"{}\" alt=\"\">", self.uri)),
                    ];
                    for (label, text) in copies {
                        if kit::btn(ui, p, "copy", label).clicked() {
                            ctx.copy_text(text);
                            kit::toast(&ctx, kit::Kind::Ok, t("Đã sao chép"));
                        }
                    }
                });
            }
        } else {
            note(ui, p, t("Mở hoặc dán một ảnh trước."));
        }
        ui.add_space(8.0);
        ui.separator();
        heading(ui, p, t("Data URI → ảnh"));
        ui.add(egui::TextEdit::multiline(&mut self.uri_in).font(egui::TextStyle::Monospace).desired_rows(5).desired_width(f32::INFINITY).hint_text("data:image/png;base64,iVBORw0KGgo…"));
        ui.add_space(4.0);
        ui.horizontal_wrapped(|ui| {
            let ok = self.busy.is_none() && !self.uri_in.trim().is_empty();
            if ui.add_enabled(ok, kit::primary(t("Giải mã thành ảnh"), p).min_size(Vec2::new(0.0, CTRL_H))).clicked() {
                let text = self.uri_in.clone();
                self.decode_uri(&ctx, text);
            }
            if !self.uri_in.is_empty() && kit::btn(ui, p, "close", t("Xoá")).clicked() {
                self.uri_in.clear();
            }
        });
        note(ui, p, t("Nhận data URI, base64 thuần, hoặc url(\"…\") của CSS."));
    }

    fn svg_tab(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let ctx = ui.ctx().clone();
        heading(ui, p, t("SVG → PNG"));
        ui.horizontal_wrapped(|ui| {
            if kit::btn(ui, p, "folder", t("Mở file SVG…")).clicked() {
                if let Some(path) = rfd::FileDialog::new().set_title(t("Mở SVG")).add_filter("SVG", &["svg", "svgz"]).pick_file() {
                    // Opened through the worker: it reads, rasterises and fills this tab.
                    self.svg_text.clear();
                    self.svg_w = 0;
                    self.svg_h = 0;
                    self.open_path(&ctx, path);
                }
            }
            if !self.svg_text.is_empty() && kit::btn(ui, p, "close", t("Xoá")).clicked() {
                self.svg_text.clear();
                self.svg_nat = None;
            }
        });
        ui.add_space(4.0);
        egui::ScrollArea::vertical().id_salt("tb-image-svg-src").max_height(180.0).show(ui, |ui| {
            ui.add(egui::TextEdit::multiline(&mut self.svg_text).font(egui::TextStyle::Monospace).desired_rows(7).desired_width(f32::INFINITY).hint_text("<svg xmlns=\"http://www.w3.org/2000/svg\" …>"));
        });
        ui.add_space(6.0);
        if let Some((nw, nh)) = self.svg_nat {
            note(ui, p, tf(format!("Kích thước gốc: {nw:.0} × {nh:.0}")).as_str());
        }
        let ratio = self.svg_nat.map(|(w, h)| ((w.ceil() as u32).max(1), (h.ceil() as u32).max(1)));
        ui.horizontal_wrapped(|ui| {
            if num(ui, "W", &mut self.svg_w, 0..=MAX_DIM) && self.svg_keep {
                if let Some((nw, nh)) = ratio {
                    self.svg_h = resize_dims(nw, nh, Resize::Width(self.svg_w.max(1))).1;
                }
            }
            if num(ui, "H", &mut self.svg_h, 0..=MAX_DIM) && self.svg_keep {
                if let Some((nw, nh)) = ratio {
                    self.svg_w = resize_dims(nw, nh, Resize::Height(self.svg_h.max(1))).0;
                }
            }
        });
        ui.horizontal_wrapped(|ui| {
            ui.checkbox(&mut self.svg_keep, t("Giữ tỉ lệ"));
            ui.checkbox(&mut self.svg_white, t("Nền trắng"));
        });
        ui.horizontal_wrapped(|ui| {
            if let Some((nw, nh)) = ratio {
                for (label, k) in [("1×", 100.0), ("2×", 200.0), ("4×", 400.0)] {
                    if kit::btn(ui, p, "", label).clicked() {
                        (self.svg_w, self.svg_h) = resize_dims(nw, nh, Resize::Percent(k));
                    }
                }
            }
            egui::ComboBox::from_id_salt("tb-image-svg-size").selected_text(t("Cạnh…")).width(70.0).show_ui(ui, |ui| {
                for s in [16u32, 32, 48, 64, 128, 256, 512, 1024, 2048] {
                    if ui.selectable_label(false, format!("{s} px")).clicked() {
                        (self.svg_w, self.svg_h) = match ratio {
                            Some((nw, nh)) if self.svg_keep => {
                                if nw >= nh {
                                    resize_dims(nw, nh, Resize::Width(s))
                                } else {
                                    resize_dims(nw, nh, Resize::Height(s))
                                }
                            }
                            _ => (s, s),
                        };
                    }
                }
            });
        });
        note(ui, p, t("Để 0 để dùng kích thước gốc của SVG."));
        ui.add_space(4.0);
        let ok = self.busy.is_none() && !self.svg_text.trim().is_empty();
        if ui.add_enabled(ok, kit::primary(t("Chuyển thành ảnh"), p).min_size(Vec2::new(0.0, CTRL_H))).clicked() {
            self.render_svg(&ctx);
        }
        note(ui, p, t("Kết quả hiện ở khung xem; lưu PNG ở tab Xuất."));
    }

    fn overwrite_modal(&mut self, ctx: &egui::Context, p: &Palette) {
        let Some(path) = self.confirm_over.clone() else { return };
        let mut answer = None;
        egui::Modal::new(egui::Id::NULL.with("tb-image-overwrite"))
            .frame(egui::Frame::new().fill(p.bg2).stroke(Stroke::new(1.0, p.border)).corner_radius(10).inner_margin(18))
            .show(ctx, |ui| {
                ui.set_max_width(420.0);
                ui.label(RichText::new(t("Ghi đè file gốc?")).size(15.0).strong().color(p.fg));
                ui.add_space(6.0);
                ui.label(RichText::new(path.display().to_string()).size(12.0).color(p.fg2));
                ui.add_space(4.0);
                ui.label(RichText::new(t("Ảnh gốc sẽ bị thay bằng ảnh đã sửa. Không thể hoàn tác.")).color(p.fg2));
                ui.add_space(12.0);
                ui.horizontal(|ui| {
                    if ui.add(egui::Button::new(RichText::new(t("Ghi đè")).color(Color32::WHITE)).fill(kit::RED).min_size(Vec2::new(0.0, CTRL_H))).clicked() {
                        answer = Some(true);
                    }
                    if ui.add(egui::Button::new(t("Huỷ")).min_size(Vec2::new(0.0, CTRL_H))).clicked() || ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                        answer = Some(false);
                    }
                });
            });
        match answer {
            Some(true) => {
                self.confirm_over = None;
                self.save_to(ctx, path);
            }
            Some(false) => self.confirm_over = None,
            None => {}
        }
    }
}

fn drop_overlay(ui: &egui::Ui, p: &Palette, r: Rect) {
    let painter = ui.painter_at(r);
    painter.rect(r.shrink(2.0), 10.0, kit::accent_bg(p), Stroke::new(2.0, p.accent), egui::StrokeKind::Inside);
    painter.text(r.center(), egui::Align2::CENTER_CENTER, t("Thả để mở ảnh"), egui::FontId::proportional(16.0), p.accent);
}

fn parse_hex(s: &str) -> Color32 {
    let v = |i: usize| s.get(i..i + 2).and_then(|x| u8::from_str_radix(x, 16).ok());
    match (v(1), v(3), v(5)) {
        (Some(r), Some(g), Some(b)) => Color32::from_rgba_unmultiplied(r, g, b, v(7).unwrap_or(255)),
        _ => Color32::TRANSPARENT,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resize_math() {
        assert_eq!(resize_dims(1000, 500, Resize::Percent(50.0)), (500, 250));
        assert_eq!(resize_dims(1000, 500, Resize::Percent(200.0)), (2000, 1000));
        assert_eq!(resize_dims(1000, 500, Resize::Width(300)), (300, 150));
        assert_eq!(resize_dims(1000, 500, Resize::Height(100)), (200, 100));
        assert_eq!(resize_dims(3, 2, Resize::Width(1)), (1, 1)); // never 0
        assert_eq!(resize_dims(1920, 1080, Resize::Width(1280)), (1280, 720));
        assert_eq!(resize_dims(10, 10, Resize::Percent(0.0)), (1, 1));
        assert_eq!(resize_dims(10, 10, Resize::Exact(0, 99999)), (1, MAX_DIM));
        assert_eq!(resize_dims(100, 10, Resize::Percent(100000.0)).0, MAX_DIM);
        assert_eq!(resize_dims(333, 222, Resize::Percent(100.0)), (333, 222));
    }

    #[test]
    fn crop_bounds() {
        assert_eq!(clamp_crop(0, 0, 10, 10, 10, 10), Some((0, 0, 10, 10)));
        assert_eq!(clamp_crop(5, 5, 100, 100, 10, 10), Some((5, 5, 5, 5)));
        assert_eq!(clamp_crop(10, 0, 1, 1, 10, 10), None);
        assert_eq!(clamp_crop(0, 10, 1, 1, 10, 10), None);
        assert_eq!(clamp_crop(0, 0, 0, 5, 10, 10), None);
        assert_eq!(clamp_crop(9, 9, 1, 1, 10, 10), Some((9, 9, 1, 1)));
        let img = DynamicImage::ImageRgba8(RgbaImage::new(10, 8));
        assert_eq!(apply_op(&img, Op::Crop(4, 4, 100, 100)).dimensions(), (6, 4));
        assert_eq!(apply_op(&img, Op::Crop(50, 0, 1, 1)).dimensions(), (10, 8));
    }

    #[test]
    fn ops_dims() {
        let img = DynamicImage::ImageRgba8(RgbaImage::new(10, 4));
        assert_eq!(apply_op(&img, Op::RotL).dimensions(), (4, 10));
        assert_eq!(apply_op(&img, Op::RotR).dimensions(), (4, 10));
        assert_eq!(apply_op(&img, Op::Rot180).dimensions(), (10, 4));
        assert_eq!(apply_op(&img, Op::Resize(5, 2, true)).dimensions(), (5, 2));
        assert_eq!(apply_op(&img, Op::Orient(Orientation::Rotate90)).dimensions(), (4, 10));
    }

    #[test]
    fn data_uri_round_trip() {
        let bytes: Vec<u8> = (0..=255u8).collect();
        let uri = to_data_uri("image/png", &bytes);
        assert!(uri.starts_with("data:image/png;base64,"));
        let (mime, back) = parse_data_uri(&uri).unwrap();
        assert_eq!(mime.as_deref(), Some("image/png"));
        assert_eq!(back, bytes);
        // Wrapped, quoted, in CSS url(), with line breaks.
        let wrapped = format!("url(\"{}\")", uri.replace("base64,", "base64,\n  "));
        assert_eq!(parse_data_uri(&wrapped).unwrap().1, bytes);
        // Bare base64, unpadded, URL-safe.
        let b64 = base64::engine::general_purpose::STANDARD.encode(&bytes);
        assert_eq!(parse_data_uri(&b64).unwrap(), (None, bytes.clone()));
        assert_eq!(parse_data_uri(b64.trim_end_matches('=')).unwrap().1, bytes);
        let url = base64::engine::general_purpose::URL_SAFE.encode(&bytes);
        assert_eq!(parse_data_uri(&url).unwrap().1, bytes);
        // Errors.
        assert!(parse_data_uri("data:image/png,abc").is_err());
        assert!(parse_data_uri("data:image/png;base64").is_err());
        assert!(parse_data_uri("   ").is_err());
        assert!(parse_data_uri("not base64 !!").is_err());
    }

    #[test]
    fn image_data_uri_round_trip() {
        let mut img = RgbaImage::new(3, 2);
        img.put_pixel(1, 1, image::Rgba([10, 20, 30, 128]));
        let img = DynamicImage::ImageRgba8(img);
        let png = encode(&img, OutFmt::Png, 90, &[]).unwrap();
        let uri = to_data_uri(OutFmt::Png.mime(), &png);
        let (_, back) = parse_data_uri(&uri).unwrap();
        let o = decode_bytes(back, "x".into(), None).unwrap();
        assert_eq!(o.info.format, "PNG");
        assert_eq!(o.img.dimensions(), (3, 2));
        assert_eq!(o.img.get_pixel(1, 1).0, [10, 20, 30, 128]);
    }

    #[test]
    fn ico_size_list() {
        assert_eq!(ico_sizes(&[256, 16, 32, 16, 0, 512, 48]), vec![16, 32, 48, 256]);
        assert!(ico_sizes(&[]).is_empty());
        assert_eq!(ico_sizes(&ICO_PRESETS), ICO_PRESETS.to_vec());
        let img = DynamicImage::ImageRgba8(RgbaImage::from_pixel(40, 20, image::Rgba([255, 0, 0, 255])));
        let ico = encode_ico(&img, &[32, 16, 256]).unwrap();
        // ICONDIR: reserved 0, type 1, count 3.
        assert_eq!(&ico[0..6], &[0, 0, 1, 0, 3, 0]);
        // Entries sorted; 256 is written as 0.
        assert_eq!((ico[6], ico[22], ico[38]), (16, 32, 0));
        assert!(encode_ico(&img, &[]).is_err());
        let sq = square_fit(&img, 16);
        assert_eq!(sq.dimensions(), (16, 16));
        assert_eq!(sq.get_pixel(8, 0)[3], 0); // padded top
        assert_eq!(sq.get_pixel(8, 8)[3], 255);
    }

    #[test]
    fn encoders() {
        let img = DynamicImage::ImageRgba8(RgbaImage::from_pixel(4, 4, image::Rgba([0, 0, 0, 0])));
        for f in OutFmt::ALL {
            let b = encode(&img, f, 80, &[16]).unwrap_or_else(|e| panic!("{f:?}: {e}"));
            assert!(!b.is_empty());
            if f != OutFmt::Ico {
                assert_eq!(image::load_from_memory(&b).unwrap().dimensions(), (4, 4), "{f:?}");
            }
        }
        // JPEG flattens transparency onto white.
        assert_eq!(flatten_white(&img).get_pixel(0, 0).0, [255, 255, 255]);
    }

    #[test]
    fn hex_and_sizes() {
        assert_eq!(hex([255, 0, 16, 255]), "#ff0010");
        assert_eq!(hex([255, 0, 16, 128]), "#ff001080");
        assert_eq!(parse_hex("#ff0010"), Color32::from_rgb(255, 0, 16));
        assert_eq!(human_size(10), "10 B");
        assert_eq!(human_size(2048), "2.0 KB");
        assert_eq!(human_size(3 * 1024 * 1024), "3.00 MB");
    }

    #[test]
    fn view_math() {
        let r = Rect::from_min_size(Pos2::new(100.0, 100.0), Vec2::new(200.0, 100.0));
        assert_eq!(screen_to_px(Pos2::new(100.0, 100.0), r, 20, 10), Some((0, 0)));
        assert_eq!(screen_to_px(Pos2::new(299.9, 199.9), r, 20, 10), Some((19, 9)));
        assert_eq!(screen_to_px(Pos2::new(99.0, 150.0), r, 20, 10), None);
        assert_eq!(fit_zoom(Vec2::new(100.0, 100.0), Vec2::new(1000.0, 1000.0)), 1.0);
        assert!((fit_zoom(Vec2::new(2000.0, 1000.0), Vec2::new(1024.0, 1024.0)) - 0.5).abs() < 1e-6);
        // The point under the anchor stays put.
        let c = zoom_about(Pos2::new(0.0, 0.0), Pos2::new(10.0, 10.0), 2.0);
        assert_eq!(c, Pos2::new(-10.0, -10.0));
    }

    #[test]
    fn svg_rasterise() {
        let svg = br##"<svg xmlns="http://www.w3.org/2000/svg" width="20" height="10"><rect width="20" height="10" fill="#ff0000"/></svg>"##;
        let (img, nat) = rasterise_svg(svg, 0, 0, None).unwrap();
        assert_eq!(nat, (20.0, 10.0));
        assert_eq!(img.dimensions(), (20, 10));
        assert_eq!(img.get_pixel(5, 5).0, [255, 0, 0, 255]);
        let (img, _) = rasterise_svg(svg, 80, 40, None).unwrap();
        assert_eq!(img.dimensions(), (80, 40));
        assert!(rasterise_svg(b"<svg", 0, 0, None).is_err());
        assert!(rasterise_svg(svg, MAX_DIM + 1, 10, None).is_err());
        assert!(looks_like_svg(b"<?xml version=\"1.0\"?><svg/>", "a"));
        assert!(looks_like_svg(b"", "icon.SVG"));
        assert!(!looks_like_svg(b"\x89PNG", "a.png"));
        let o = decode_bytes(svg.to_vec(), "a.svg".into(), None).unwrap();
        assert_eq!(o.info.format, "SVG");
        assert!(o.svg.is_some());
    }
}
