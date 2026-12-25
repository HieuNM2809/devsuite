//! Toolbox page "Ảnh": open, paste or drop an image, look at it (zoom, pan, a checkerboard under
//! transparent pixels, a colour picker), resize, crop, rotate and flip it, adjust brightness,
//! contrast and saturation (grayscale, invert) with a live preview, convert and save it (PNG, JPEG
//! with a quality, lossless WebP, BMP, GIF, ICO with several sizes for app icons), write a web
//! favicon pack (favicon.ico, PNGs, site.webmanifest),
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
use image::{DynamicImage, GenericImage, GenericImageView, ImageDecoder, ImageFormat, RgbaImage};
use serde::{Deserialize, Serialize};
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{mpsc, Arc, Mutex, OnceLock};

/// The largest side of the preview texture (GPU limit); bigger images are shown scaled down.
const MAX_TEX: u32 = 8192;
/// The largest side the tools produce (resize, SVG).
pub const MAX_DIM: u32 = 16384;
/// The sizes offered for an ICO file.
pub const ICO_PRESETS: [u32; 7] = [16, 24, 32, 48, 64, 128, 256];
/// Width presets of the resize section.
const WIDTH_PRESETS: [u32; 8] = [64, 128, 256, 512, 800, 1024, 1280, 1920];
const UNDO_MAX: usize = 8;
/// The most memory the undo and redo steps may hold each (a 16k image is 1 GB).
const UNDO_BYTES: u64 = 768 << 20;
/// The largest side an SVG is rasterised at when it is opened at its own (huge) size.
const SVG_AUTO_MAX: u32 = 8192;
/// The largest side of the copy the adjustment preview is drawn from.
const ADJ_PREVIEW: u32 = 720;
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

/// The crop rectangle between two screen points over an image of w×h drawn in `rect` (a drag on
/// the preview): its edges snap to the nearest pixel lines inside the image, and it is at least
/// 1×1 px.
pub fn crop_between(a: Pos2, b: Pos2, rect: Rect, w: u32, h: u32) -> Option<(u32, u32, u32, u32)> {
    if w == 0 || h == 0 || rect.width() <= 0.0 || rect.height() <= 0.0 {
        return None;
    }
    let to = |q: Pos2| (((q.x - rect.left()) / rect.width() * w as f32).clamp(0.0, w as f32), ((q.y - rect.top()) / rect.height() * h as f32).clamp(0.0, h as f32));
    let ((ax, ay), (bx, by)) = (to(a), to(b));
    let x0 = (ax.min(bx).round() as u32).min(w - 1);
    let y0 = (ay.min(by).round() as u32).min(h - 1);
    let x1 = (ax.max(bx).round() as u32).min(w);
    let y1 = (ay.max(by).round() as u32).min(h);
    Some((x0, y0, x1.saturating_sub(x0).clamp(1, w - x0), y1.saturating_sub(y0).clamp(1, h - y0)))
}

/// The largest `rw`:`rh` rectangle centred in a w×h image: (x, y, width, height).
pub fn center_crop(w: u32, h: u32, rw: u32, rh: u32) -> (u32, u32, u32, u32) {
    let (w, h, rw, rh) = (w.max(1) as u64, h.max(1) as u64, rw.max(1) as u64, rh.max(1) as u64);
    let (cw, ch) = if w * rh <= h * rw { (w, (w * rh + rw / 2) / rw) } else { ((h * rw + rh / 2) / rh, h) };
    let (cw, ch) = (cw.clamp(1, w), ch.clamp(1, h));
    (((w - cw) / 2) as u32, ((h - ch) / 2) as u32, cw as u32, ch as u32)
}

/// The aspect ratios offered for a centred crop.
const CROP_RATIOS: [(u32, u32); 7] = [(1, 1), (4, 3), (3, 2), (16, 9), (3, 4), (2, 3), (9, 16)];

/// `data:<mime>;base64,<payload>`.
pub fn to_data_uri(mime: &str, bytes: &[u8]) -> String {
    format!("data:{mime};base64,{}", base64::engine::general_purpose::STANDARD.encode(bytes))
}

/// Reads a data URI, or bare base64, back into bytes: also takes the text wrapped in quotes or in
/// CSS `url(…)`, with line breaks, and URL-safe or unpadded base64. Returns (mime, bytes).
pub fn parse_data_uri(s: &str) -> Result<(Option<String>, Vec<u8>), String> {
    let mut s = uri_inside(s.trim());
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
                // An SVG in CSS is usually written as (percent-encoded) text.
                if mime.eq_ignore_ascii_case("image/svg+xml") && !data.trim().is_empty() {
                    return Ok((Some("image/svg+xml".into()), percent_decode(data.trim())));
                }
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

/// The data URI inside a CSS rule or an HTML tag (`background: url("data:…") no-repeat;`,
/// `<img src="data:…">`): up to the quote or bracket that opened it. Other text is left alone.
fn uri_inside(s: &str) -> &str {
    let Some(at) = s.find("data:").filter(|at| *at > 0) else { return s };
    let end = match s[..at].chars().next_back() {
        Some('"') => '"',
        Some('\'') => '\'',
        Some('(') => ')',
        _ => return s,
    };
    let rest = &s[at..];
    &rest[..rest.find(end).unwrap_or(rest.len())]
}

/// `%XX` turned back into bytes; a stray `%` stays.
fn percent_decode(s: &str) -> Vec<u8> {
    let b = s.as_bytes();
    let hex = |i: usize| b.get(i).and_then(|c| (*c as char).to_digit(16));
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        match (b[i], hex(i + 1), hex(i + 2)) {
            (b'%', Some(h), Some(l)) => {
                out.push((h * 16 + l) as u8);
                i += 3;
            }
            (c, _, _) => {
                out.push(c);
                i += 1;
            }
        }
    }
    out
}

/// A data URI as copied by the Base64 tab: 0 the URI, 1 the bare base64, 2 a CSS
/// `background-image`, 3 an `<img>` tag.
pub fn uri_snippet(uri: &str, kind: usize) -> String {
    match kind {
        1 => uri.split_once(',').map_or("", |x| x.1).to_string(),
        2 => format!("background-image: url(\"{uri}\");"),
        3 => format!("<img src=\"{uri}\" alt=\"\">"),
        _ => uri.to_string(),
    }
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

/// Colour adjustments: brightness, contrast and saturation in -100..=100 (0 = unchanged), a
/// grayscale switch and an invert switch.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Hash)]
pub struct Adjust {
    pub brightness: i32,
    pub contrast: i32,
    pub saturation: i32,
    pub gray: bool,
    pub invert: bool,
}

impl Adjust {
    pub fn is_identity(&self) -> bool {
        *self == Adjust::default()
    }
}

/// The brightness and contrast curve, the same for R, G and B.
pub fn adjust_lut(a: &Adjust) -> [u8; 256] {
    let b = a.brightness.clamp(-100, 100) as f32 * 2.55;
    let c = a.contrast.clamp(-100, 100) as f32 * 2.55;
    // The usual contrast factor: 1 at 0, 0 at -255, very steep near +255.
    let f = (259.0 * (c + 255.0)) / (255.0 * (259.0 - c));
    let mut lut = [0u8; 256];
    for (i, v) in lut.iter_mut().enumerate() {
        *v = (f * (i as f32 + b - 128.0) + 128.0).round().clamp(0.0, 255.0) as u8;
    }
    lut
}

/// One pixel adjusted (alpha kept).
pub fn adjust_px(px: [u8; 4], a: &Adjust, lut: &[u8; 256]) -> [u8; 4] {
    let mut c = [lut[px[0] as usize] as f32, lut[px[1] as usize] as f32, lut[px[2] as usize] as f32];
    let s = if a.gray { 0.0 } else { 1.0 + a.saturation.clamp(-100, 100) as f32 / 100.0 };
    if s != 1.0 {
        let y = 0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2];
        for v in &mut c {
            *v = y + (*v - y) * s;
        }
    }
    let mut out = [0u8; 4];
    for i in 0..3 {
        let v = c[i].round().clamp(0.0, 255.0) as u8;
        out[i] = if a.invert { 255 - v } else { v };
    }
    out[3] = px[3];
    out
}

/// The image with `a` applied (as 8-bit RGBA).
pub fn apply_adjust(img: &DynamicImage, a: Adjust) -> RgbaImage {
    let mut out = img.to_rgba8();
    if a.is_identity() {
        return out;
    }
    let lut = adjust_lut(&a);
    for px in out.pixels_mut() {
        px.0 = adjust_px(px.0, &a, &lut);
    }
    out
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
    Adjust(Adjust),
    /// Paints the area solid black: nothing of it is left in the picture.
    Cover(u32, u32, u32, u32),
    /// Makes the area coarse squares. Text can sometimes be guessed from them.
    Pixelate(u32, u32, u32, u32),
}

/// The side of the squares an area of w×h px is pixelated with: about three over its short side,
/// so a line of text does not stay readable.
pub fn pixel_block(w: u32, h: u32) -> u32 {
    w.min(h).div_ceil(3).clamp(8, 96)
}

/// Hides (x, y, w, h) of the picture, in its own pixel format. The mean of a square is weighted by
/// alpha, so the colour hidden in transparent pixels does not come out.
pub fn hide_area(img: &DynamicImage, x: u32, y: u32, w: u32, h: u32, pixelate: bool) -> DynamicImage {
    let mut out = img.clone();
    let (iw, ih) = img.dimensions();
    let Some((x, y, w, h)) = clamp_crop(x, y, w, h, iw, ih) else { return out };
    let block = if pixelate { pixel_block(w, h) } else { w.max(h) };
    for by in (y..y + h).step_by(block as usize) {
        for bx in (x..x + w).step_by(block as usize) {
            let (ex, ey) = ((bx + block).min(x + w), (by + block).min(y + h));
            let mut fill = image::Rgba([0, 0, 0, 255]);
            if pixelate {
                let (mut sum, mut alpha) = ([0u64; 3], 0u64);
                for py in by..ey {
                    for px in bx..ex {
                        let c = img.get_pixel(px, py).0;
                        for (s, v) in sum.iter_mut().zip(c) {
                            *s += v as u64 * c[3] as u64;
                        }
                        alpha += c[3] as u64;
                    }
                }
                let n = (ex - bx) as u64 * (ey - by) as u64;
                let mean = |s: u64| (s + alpha / 2).checked_div(alpha).unwrap_or(0) as u8;
                fill = image::Rgba([mean(sum[0]), mean(sum[1]), mean(sum[2]), ((alpha + n / 2) / n) as u8]);
            }
            for py in by..ey {
                for px in bx..ex {
                    out.put_pixel(px, py, fill);
                }
            }
        }
    }
    out
}

/// Resizes without halos: colours are weighted by their alpha, so the (usually black) colour hidden
/// in transparent pixels does not bleed into the edges of a logo.
pub fn resize_img(img: &DynamicImage, w: u32, h: u32, filter: FilterType) -> DynamicImage {
    let float = matches!(img.color(), image::ColorType::Rgb32F | image::ColorType::Rgba32F);
    if float || !img.color().has_alpha() {
        return img.resize_exact(w, h, filter);
    }
    // Most screenshots are RGBA but opaque: seen without a 16-bit copy (twice the memory).
    if let DynamicImage::ImageRgba8(b) = img {
        if b.pixels().all(|c| c[3] == u8::MAX) {
            return img.resize_exact(w, h, filter);
        }
    }
    let deep = matches!(img.color(), image::ColorType::La16 | image::ColorType::Rgba16);
    let mut px = img.to_rgba16();
    if px.pixels().all(|c| c[3] == u16::MAX) {
        return img.resize_exact(w, h, filter);
    }
    for c in px.pixels_mut() {
        let a = c[3] as u32;
        for v in &mut c.0[..3] {
            *v = ((*v as u32 * a + 32767) / 65535) as u16;
        }
    }
    let mut out = image::imageops::resize(&px, w, h, filter);
    drop(px);
    for c in out.pixels_mut() {
        let a = c[3] as u32;
        for v in &mut c.0[..3] {
            *v = if a == 0 { 0 } else { ((*v as u32 * 65535 + a / 2) / a).min(65535) as u16 };
        }
    }
    let out = DynamicImage::ImageRgba16(out);
    if deep { out } else { DynamicImage::ImageRgba8(out.into_rgba8()) }
}

pub fn apply_op(img: &DynamicImage, op: Op) -> DynamicImage {
    match op {
        Op::Resize(w, h, hq) => resize_img(img, w, h, if hq { FilterType::Lanczos3 } else { FilterType::Triangle }),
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
        // The usual ones without a second copy of a big photo.
        Op::Orient(Orientation::Rotate90) => img.rotate90(),
        Op::Orient(Orientation::Rotate180) => img.rotate180(),
        Op::Orient(Orientation::Rotate270) => img.rotate270(),
        Op::Orient(o) => {
            let mut i = img.clone();
            i.apply_orientation(o);
            i
        }
        Op::Adjust(a) => DynamicImage::ImageRgba8(apply_adjust(img, a)),
        Op::Cover(x, y, w, h) => hide_area(img, x, y, w, h, false),
        Op::Pixelate(x, y, w, h) => hide_area(img, x, y, w, h, true),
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

/// The size of a w×h image inside an s×s square, its ratio kept.
fn square_dims(w: u32, h: u32, s: u32) -> (u32, u32) {
    let (nw, nh) = if w >= h { resize_dims(w, h, Resize::Width(s)) } else { resize_dims(w, h, Resize::Height(s)) };
    (nw.min(s), nh.min(s))
}

/// The image scaled to fit an s×s square (keeping its ratio) and centred on a transparent canvas.
pub fn square_fit(img: &DynamicImage, s: u32) -> RgbaImage {
    let (w, h) = img.dimensions();
    let (nw, nh) = square_dims(w, h, s);
    let scaled = resize_img(img, nw, nh, FilterType::Lanczos3).to_rgba8();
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
        if let Some(e) = too_big_to_resize(img.dimensions(), square_dims(img.width(), img.height(), s)) {
            return Err(e);
        }
        let sq = square_fit(img, s);
        frames.push(image::codecs::ico::IcoFrame::as_png(sq.as_raw(), s, s, image::ExtendedColorType::Rgba8).map_err(|e| e.to_string())?);
    }
    let mut out = Vec::new();
    image::codecs::ico::IcoEncoder::new(&mut out).encode_images(&frames).map_err(|e| e.to_string())?;
    Ok(out)
}

/// Why a picture of `w`×`h` is not made (resize, SVG), if it is not: running out of memory ends the
/// whole app, and a file that big could not be opened here again.
pub fn too_big_to_make(w: u32, h: u32) -> Option<String> {
    (w as u64 * h as u64 > DECODE_MEM / 4).then(|| tf(format!("Ảnh {} × {} px quá lớn để tạo: cần hơn {} bộ nhớ", w, h, human_size(DECODE_MEM))))
}

/// The most memory the resampler's working copy may take.
const RESIZE_MEM: u64 = 2 << 30;

/// Why an image of `from` pixels is not resized to `to`, if it is not: `image` first makes a copy of
/// the old width by the new height at 16 bytes a pixel, which for a wide picture is gigabytes even
/// when both ends fit.
pub fn too_big_to_resize(from: (u32, u32), to: (u32, u32)) -> Option<String> {
    (from != to && from.0 as u64 * to.1 as u64 > RESIZE_MEM / 16)
        .then(|| tf(format!("Đổi kích thước {} × {} px thành {} × {} px cần hơn {} bộ nhớ: hãy chọn chiều cao nhỏ hơn hoặc cắt bớt chiều rộng trước", from.0, from.1, to.0, to.1, human_size(RESIZE_MEM))))
}

/// The colour profile `icc` when a file of `fmt` made from an image of `color` can carry it: PNG,
/// JPEG and WebP hold one, and it must describe the pixels written (not the CMYK a JPEG was stored
/// in, nor grey for a picture written as RGB).
pub fn icc_for(icc: Option<&[u8]>, color: image::ColorType, fmt: OutFmt) -> Option<&[u8]> {
    /// What JPEG's 255 chunks hold.
    const JPEG_MAX: usize = 255 * (65533 - 14);
    let icc = icc.filter(|b| b.get(36..40) == Some(b"acsp".as_slice()))?;
    let rgb = match fmt {
        OutFmt::Png => color.has_color(),
        // Always written as RGB / RGBA.
        OutFmt::Jpeg if icc.len() > JPEG_MAX => return None,
        OutFmt::Jpeg | OutFmt::WebP => true,
        OutFmt::Bmp | OutFmt::Gif | OutFmt::Ico => return None,
    };
    let want: &[u8] = if rgb { b"RGB " } else { b"GRAY" };
    (icc.get(16..20) == Some(want)).then_some(icc)
}

/// Whether `icc` calls itself sRGB: viewers take a file without a profile as sRGB, so nothing is
/// lost with it.
fn icc_is_srgb(icc: &[u8]) -> bool {
    let u32_at = |i: usize| icc.get(i..i + 4).map(|b| u32::from_be_bytes([b[0], b[1], b[2], b[3]]) as usize);
    let n = u32_at(128).unwrap_or(0).min(100);
    let desc = (0..n).map(|i| 132 + i * 12).find(|&at| icc.get(at..at + 4) == Some(b"desc".as_slice())).and_then(|at| {
        let from = u32_at(at + 4)?;
        icc.get(from..from.checked_add(u32_at(at + 8)?)?)
    });
    // ASCII (version 2) or UTF-16 (version 4): without the zero bytes both read the same.
    let name: String = desc.unwrap_or_default().iter().filter(|b| **b != 0).map(|b| b.to_ascii_lowercase() as char).collect();
    name.contains("srgb") && !name.contains("linear")
}

/// Whether saving as `fmt` drops a colour profile that matters (the colours will look different).
pub fn icc_lost(icc: Option<&[u8]>, color: image::ColorType, fmt: OutFmt) -> bool {
    icc.is_some_and(|b| !icc_is_srgb(b)) && icc_for(icc, color, fmt).is_none()
}

/// Encodes the image. `quality` is JPEG's 1..=100; `ico` the ICO sizes; `icc` the colour profile of
/// its pixels, kept in the file when the format can hold it (see [`icc_for`]).
pub fn encode(img: &DynamicImage, fmt: OutFmt, quality: u8, ico: &[u32], icc: Option<&[u8]>) -> Result<Vec<u8>, String> {
    use image::ImageEncoder as _;
    let mut out = Cursor::new(Vec::new());
    let e = |e: image::ImageError| e.to_string();
    let icc = icc_for(icc, img.color(), fmt).map(<[u8]>::to_vec);
    // These three take a profile: the error is for encoders that do not.
    match fmt {
        OutFmt::Png => {
            let mut enc = image::codecs::png::PngEncoder::new(&mut out);
            if let Some(b) = icc {
                enc.set_icc_profile(b).map_err(|e| e.to_string())?;
            }
            img.write_with_encoder(enc).map_err(e)?
        }
        OutFmt::Jpeg => {
            let mut enc = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, quality.clamp(1, 100));
            if let Some(b) = icc {
                enc.set_icc_profile(b).map_err(|e| e.to_string())?;
            }
            DynamicImage::ImageRgb8(flatten_white(img)).write_with_encoder(enc).map_err(e)?
        }
        OutFmt::WebP => {
            let mut enc = image::codecs::webp::WebPEncoder::new_lossless(&mut out);
            if let Some(b) = icc {
                enc.set_icc_profile(b).map_err(|e| e.to_string())?;
            }
            DynamicImage::ImageRgba8(img.to_rgba8()).write_with_encoder(enc).map_err(e)?
        }
        OutFmt::Bmp => DynamicImage::ImageRgba8(img.to_rgba8()).write_to(&mut out, ImageFormat::Bmp).map_err(e)?,
        OutFmt::Gif => DynamicImage::ImageRgba8(img.to_rgba8()).write_to(&mut out, ImageFormat::Gif).map_err(e)?,
        OutFmt::Ico => return encode_ico(img, ico),
    }
    Ok(out.into_inner())
}

/// The PNG files of a favicon pack and their sides.
pub const FAVICON_PNGS: [(&str, u32); 5] = [
    ("favicon-16x16.png", 16),
    ("favicon-32x32.png", 32),
    ("apple-touch-icon.png", 180),
    ("android-chrome-192x192.png", 192),
    ("android-chrome-512x512.png", 512),
];

/// Every file name a favicon pack writes.
pub fn favicon_names() -> Vec<&'static str> {
    let mut v = vec!["favicon.ico"];
    v.extend(FAVICON_PNGS.iter().map(|f| f.0));
    v.push("site.webmanifest");
    v
}

/// The `<head>` tags that use a favicon pack served from the site's root.
pub const FAVICON_HTML: &str = "<link rel=\"icon\" href=\"/favicon.ico\" sizes=\"48x48\">\n<link rel=\"icon\" type=\"image/png\" sizes=\"32x32\" href=\"/favicon-32x32.png\">\n<link rel=\"icon\" type=\"image/png\" sizes=\"16x16\" href=\"/favicon-16x16.png\">\n<link rel=\"apple-touch-icon\" sizes=\"180x180\" href=\"/apple-touch-icon.png\">\n<link rel=\"manifest\" href=\"/site.webmanifest\">";

/// The web app manifest naming the Android icons.
pub fn webmanifest(name: &str) -> String {
    let v = serde_json::json!({
        "name": name,
        "short_name": name,
        "icons": [
            { "src": "/android-chrome-192x192.png", "sizes": "192x192", "type": "image/png" },
            { "src": "/android-chrome-512x512.png", "sizes": "512x512", "type": "image/png" }
        ],
        "theme_color": "#ffffff",
        "background_color": "#ffffff",
        "display": "standalone"
    });
    serde_json::to_string_pretty(&v).unwrap_or_default()
}

/// A favicon pack: favicon.ico (16, 32, 48), PNGs for browsers, iOS (opaque, on white) and
/// Android, and site.webmanifest. Returns (file name, bytes).
pub fn favicon_files(img: &DynamicImage, name: &str, icc: Option<&[u8]>) -> Result<Vec<(String, Vec<u8>)>, String> {
    let mut out = vec![("favicon.ico".to_string(), encode_ico(img, &[16, 32, 48])?)];
    for (file, s) in FAVICON_PNGS {
        if let Some(e) = too_big_to_resize(img.dimensions(), square_dims(img.width(), img.height(), s)) {
            return Err(e);
        }
        let sq = DynamicImage::ImageRgba8(square_fit(img, s));
        // iOS fills transparency with black: the touch icon goes on white.
        let sq = if file.starts_with("apple") { DynamicImage::ImageRgb8(flatten_white(&sq)) } else { sq };
        out.push((file.to_string(), encode(&sq, OutFmt::Png, 90, &[], icc)?));
    }
    out.push(("site.webmanifest".to_string(), webmanifest(name).into_bytes()));
    Ok(out)
}

/// Writes a favicon pack into `dir` (existing files of the same names are replaced: the caller
/// asks first). Returns the number of files and bytes written.
fn write_favicons(img: &DynamicImage, name: &str, dir: &Path, icc: Option<&[u8]>) -> Result<(usize, u64), String> {
    let files = favicon_files(img, name, icc)?;
    let mut bytes = 0;
    for (f, b) in &files {
        write_bytes_atomic(&dir.join(f), b).map_err(|e| format!("{f}: {e}"))?;
        bytes += b.len() as u64;
    }
    Ok((files.len(), bytes))
}

/// Writes `data` to a temporary file next to `path`, then renames it over `path`: a failed or
/// interrupted save never leaves a half-written image (and never damages the file it replaces).
pub(crate) fn write_bytes_atomic(path: &Path, data: &[u8]) -> Result<(), String> {
    use std::io::Write;
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let tmp = path.with_file_name(format!(".{name}.tmp-{}-{:?}", std::process::id(), std::thread::current().id()).replace(['(', ')'], ""));
    let res = (|| {
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(data)?;
        f.sync_all()?;
        drop(f);
        std::fs::rename(&tmp, path)
    })();
    if res.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    res.map_err(|e| e.to_string())
}

/// The largest file opened as an image: a bigger one is refused before it is read (a video or
/// disk image dropped by mistake must not fill the memory).
pub const MAX_FILE_BYTES: u64 = 256 << 20;
/// The most memory one decoded image may take (the image crate's limit, made explicit).
pub const DECODE_MEM: u64 = 512 << 20;

/// Why a file of `len` bytes is not opened as an image, if it is not.
pub fn file_size_problem(len: u64) -> Option<String> {
    if len == 0 {
        Some(t("File rỗng (0 byte)").to_string())
    } else if len > MAX_FILE_BYTES {
        Some(tf(format!("File quá lớn ({}), tối đa {}", human_size(len), human_size(MAX_FILE_BYTES))))
    } else {
        None
    }
}

/// Reads an image file, refusing empty and oversized files before reading them.
pub(crate) fn read_image_file(path: &Path) -> Result<Vec<u8>, String> {
    let len = std::fs::metadata(path).map_err(|e| e.to_string())?.len();
    if let Some(e) = file_size_problem(len) {
        return Err(e);
    }
    std::fs::read(path).map_err(|e| e.to_string())
}

/// Why a picture of `dims` needing `bytes` of memory is not decoded, if it is not.
pub fn too_big_to_decode(dims: (u32, u32), bytes: u64) -> Option<String> {
    (bytes > DECODE_MEM).then(|| tf(format!("Ảnh {} × {} px quá lớn để mở: cần hơn {} bộ nhớ", dims.0, dims.1, human_size(DECODE_MEM))))
}

/// A decoding error in words a user can act on.
pub fn decode_error(e: image::ImageError) -> String {
    use image::error::LimitErrorKind;
    use image::ImageError as E;
    match &e {
        E::Limits(l) => match l.kind() {
            LimitErrorKind::DimensionError => t("Ảnh có kích thước quá lớn để mở").to_string(),
            _ => tf(format!("Ảnh quá lớn để mở: cần hơn {} bộ nhớ", human_size(DECODE_MEM))),
        },
        E::Unsupported(_) => tf(format!("Định dạng ảnh không được hỗ trợ: {e}")),
        E::Decoding(_) => tf(format!("File ảnh bị hỏng hoặc không đầy đủ: {e}")),
        _ => e.to_string(),
    }
}

/// An image reader for `bytes` with the format guessed from the content and the memory limit set.
fn reader(bytes: &[u8]) -> Result<image::ImageReader<Cursor<&[u8]>>, String> {
    if bytes.is_empty() {
        return Err(t("File rỗng (0 byte)").into());
    }
    let mut r = image::ImageReader::new(Cursor::new(bytes)).with_guessed_format().map_err(|e| e.to_string())?;
    let mut limits = image::Limits::default();
    limits.max_alloc = Some(DECODE_MEM);
    r.limits(limits);
    if r.format().is_none() {
        return Err(t("Không nhận ra định dạng ảnh").into());
    }
    Ok(r)
}

/// Decodes raster image bytes (PNG, JPEG, GIF, WebP, BMP, ICO) with the memory limit and readable
/// errors; also used by the QR scanner.
pub(crate) fn decode_image(bytes: &[u8]) -> Result<DynamicImage, String> {
    reader(bytes)?.decode().map_err(decode_error)
}

/// The size an SVG of natural size `nat` is drawn at to be scanned: its longest side between
/// 800 and 2000 px, so a QR code saved as a small SVG still has several pixels per module.
pub fn svg_scan_size(nat: (f32, f32)) -> (u32, u32) {
    // f32::max drops a NaN, so a broken size must be caught before it becomes 0.
    if !nat.0.is_finite() || !nat.1.is_finite() {
        return (800, 800);
    }
    let (w, h) = (nat.0.max(0.0), nat.1.max(0.0));
    let long = w.max(h);
    if long < 0.001 {
        return (800, 800);
    }
    let k = long.clamp(800.0, 2000.0) / long;
    (((w * k).round() as u32).max(1), ((h * k).round() as u32).max(1))
}

/// Decodes a picture to scan (QR): raster formats with the memory limit, SVG/SVGZ drawn on white.
pub(crate) fn decode_picture(bytes: &[u8], name: &str) -> Result<DynamicImage, String> {
    if !bytes.is_empty() && looks_like_svg(bytes, name) {
        let (_, nat) = rasterise_svg(bytes, 1, 1, None)?;
        let (w, h) = svg_scan_size(nat);
        return rasterise_svg(bytes, w, h, Some([255, 255, 255, 255])).map(|(img, _)| img);
    }
    decode_image(bytes)
}

/// The most an SVGZ may unpack to: a few MB of it can hold gigabytes, and running out of memory
/// ends the whole app.
const SVGZ_MAX: usize = 64 << 20;

/// The SVG text in `bytes`: an SVGZ (gzip) is unpacked, up to `max` bytes.
fn svg_xml(bytes: &[u8], max: usize) -> Result<std::borrow::Cow<'_, [u8]>, String> {
    if !bytes.starts_with(&[0x1f, 0x8b]) {
        return Ok(std::borrow::Cow::Borrowed(bytes));
    }
    crate::tb_encode::gunzip(bytes, max).map(std::borrow::Cow::Owned).map_err(|e| tf(format!("SVG không hợp lệ: {e}")))
}

/// The bytes a data URI of the original file holds: an SVGZ is unpacked, as browsers do not
/// gunzip a data URI (its gzip bytes labelled image/svg+xml show nothing).
fn uri_bytes<'a>(bytes: &'a [u8], mime: &str) -> std::borrow::Cow<'a, [u8]> {
    if mime == "image/svg+xml" && bytes.starts_with(&[0x1f, 0x8b]) {
        if let Ok(d) = svg_xml(bytes, SVGZ_MAX) {
            return d;
        }
    }
    std::borrow::Cow::Borrowed(bytes)
}

/// How many of the oldest undo steps to drop so that at most `max_n` steps and `max_bytes` bytes
/// stay (`sizes` oldest first). The newest step is always kept.
pub fn undo_overflow(sizes: &[u64], max_n: usize, max_bytes: u64) -> usize {
    let mut drop = sizes.len().saturating_sub(max_n.max(1));
    let mut total: u64 = sizes[drop..].iter().sum();
    while drop + 1 < sizes.len() && total > max_bytes {
        total -= sizes[drop];
        drop += 1;
    }
    drop
}

/// The small copy the live adjustment preview is drawn from (made on the worker thread).
fn adjust_proxy(img: &DynamicImage) -> Arc<DynamicImage> {
    let (w, h) = img.dimensions();
    Arc::new(if w.max(h) > ADJ_PREVIEW { img.thumbnail(ADJ_PREVIEW, ADJ_PREVIEW) } else { img.clone() })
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
    let xml = svg_xml(data, SVGZ_MAX)?;
    let data: &[u8] = &xml;
    let mut opt = usvg::Options::default();
    // A picture inside the SVG can be an SVGZ too.
    let load = usvg::ImageHrefResolver::default_data_resolver();
    opt.image_href_resolver.resolve_data = Box::new(move |mime: &str, data: Arc<Vec<u8>>, o: &usvg::Options| {
        let data = if data.starts_with(&[0x1f, 0x8b]) { Arc::new(svg_xml(&data, SVGZ_MAX).ok()?.into_owned()) } else { data };
        load(mime, data, o)
    });
    if data.windows(5).any(|x| x == b"<text") {
        opt.fontdb = fontdb();
    }
    let tree = usvg::Tree::from_data(data, &opt).map_err(|e| tf(format!("SVG không hợp lệ: {e}")))?;
    let size = tree.size();
    let (nw, nh) = (size.width(), size.height());
    // At its own size, a huge viewBox is scaled down to fit instead of failing.
    let (w, h) = if w == 0 || h == 0 { fit_within((nw.ceil().min(1e6) as u32).max(1), (nh.ceil().min(1e6) as u32).max(1), SVG_AUTO_MAX) } else { (w, h) };
    if w > MAX_DIM || h > MAX_DIM {
        return Err(tf(format!("Kích thước quá lớn (tối đa {MAX_DIM} px)")));
    }
    if let Some(e) = too_big_to_make(w, h) {
        return Err(e);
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
// EXIF (a small TIFF reader: only the fields shown in the Info tab)
// ---------------------------------------------------------------------------------------------

struct Tiff<'a> {
    d: &'a [u8],
    le: bool,
}

impl Tiff<'_> {
    fn u16(&self, at: usize) -> Option<u16> {
        let b = self.d.get(at..at + 2)?;
        Some(if self.le { u16::from_le_bytes([b[0], b[1]]) } else { u16::from_be_bytes([b[0], b[1]]) })
    }
    fn u32(&self, at: usize) -> Option<u32> {
        let b = self.d.get(at..at + 4)?;
        let a = [b[0], b[1], b[2], b[3]];
        Some(if self.le { u32::from_le_bytes(a) } else { u32::from_be_bytes(a) })
    }
    /// The entries of the IFD at `off`: tag → (type, count, value bytes).
    fn ifd(&self, off: usize) -> Vec<(u16, u16, u32, &[u8])> {
        let mut out = Vec::new();
        let Some(n) = self.u16(off) else { return out };
        for i in 0..n.min(512) as usize {
            let e = off + 2 + i * 12;
            let (Some(tag), Some(ty), Some(count)) = (self.u16(e), self.u16(e + 2), self.u32(e + 4)) else { break };
            let unit = match ty {
                1 | 2 | 6 | 7 => 1,
                3 | 8 => 2,
                4 | 9 | 11 => 4,
                5 | 10 | 12 => 8,
                _ => continue,
            };
            let len = unit * count as usize;
            if len > 1 << 16 {
                continue;
            }
            let data = if len <= 4 { self.d.get(e + 8..e + 8 + len) } else { self.u32(e + 8).and_then(|o| self.d.get(o as usize..o as usize + len)) };
            if let Some(data) = data {
                out.push((tag, ty, count, data));
            }
        }
        out
    }
    fn rational(&self, b: &[u8], i: usize) -> Option<f64> {
        let rd = |at: usize| -> Option<u32> {
            let x = b.get(at..at + 4)?;
            let a = [x[0], x[1], x[2], x[3]];
            Some(if self.le { u32::from_le_bytes(a) } else { u32::from_be_bytes(a) })
        };
        let (n, d) = (rd(i * 8)?, rd(i * 8 + 4)?);
        (d != 0).then(|| n as f64 / d as f64)
    }
    fn number(&self, ty: u16, b: &[u8]) -> Option<f64> {
        match ty {
            3 => b.get(0..2).map(|x| if self.le { u16::from_le_bytes([x[0], x[1]]) } else { u16::from_be_bytes([x[0], x[1]]) } as f64),
            4 => b.get(0..4).map(|x| if self.le { u32::from_le_bytes([x[0], x[1], x[2], x[3]]) } else { u32::from_be_bytes([x[0], x[1], x[2], x[3]]) } as f64),
            5 => self.rational(b, 0),
            _ => None,
        }
    }
}

fn ascii(b: &[u8]) -> Option<String> {
    let s: String = String::from_utf8_lossy(b).trim_matches(|c: char| c == '\0' || c.is_whitespace()).to_string();
    (!s.is_empty()).then_some(s)
}

/// Trims a number to at most `dp` decimals ("2.80" → "2.8").
fn trim_num(x: f64, dp: usize) -> String {
    let s = format!("{x:.dp$}");
    if s.contains('.') {
        s.trim_end_matches('0').trim_end_matches('.').to_string()
    } else {
        s
    }
}

/// An EXIF date "2026:08:02 10:20:30" as "2026-08-02 10:20:30"; other text unchanged.
fn plain_date(s: String) -> String {
    let b = s.as_bytes();
    let date = b.len() == 19 && b.iter().enumerate().all(|(i, c)| match i {
        4 | 7 | 13 | 16 => *c == b':',
        10 => *c == b' ',
        _ => c.is_ascii_digit(),
    });
    if date { format!("{}-{}-{}", &s[..4], &s[5..7], &s[8..]) } else { s }
}

/// The interesting EXIF fields of a raw EXIF chunk (TIFF header, optionally after "Exif\0\0"):
/// camera, lens, software, dates, exposure, aperture, ISO, focal length, author, copyright, GPS.
pub fn parse_exif(chunk: &[u8]) -> Vec<(&'static str, String)> {
    let d = chunk.strip_prefix(b"Exif\0\0").unwrap_or(chunk);
    let le = match d.get(0..4) {
        Some([b'I', b'I', 42, 0]) => true,
        Some([b'M', b'M', 0, 42]) => false,
        _ => return Vec::new(),
    };
    let tf = Tiff { d, le };
    let Some(ifd0) = tf.u32(4) else { return Vec::new() };
    let mut out: Vec<(&'static str, String)> = Vec::new();
    let mut exif_ptr = None;
    let mut gps_ptr = None;
    let (mut make, mut model) = (None, None);
    for (tag, ty, _, b) in tf.ifd(ifd0 as usize) {
        match tag {
            0x010F => make = ascii(b),
            0x0110 => model = ascii(b),
            0x0131 => out.extend(ascii(b).map(|s| (t("Phần mềm"), s))),
            0x0132 => out.extend(ascii(b).map(|s| (t("Ngày sửa"), s))),
            0x013B => out.extend(ascii(b).map(|s| (t("Tác giả"), s))),
            0x8298 => out.extend(ascii(b).map(|s| (t("Bản quyền"), s))),
            0x8769 => exif_ptr = tf.number(ty, b),
            0x8825 => gps_ptr = tf.number(ty, b),
            _ => {}
        }
    }
    let camera = match (make, model) {
        (Some(a), Some(b)) if b.starts_with(&a) => Some(b),
        (Some(a), Some(b)) => Some(format!("{a} {b}")),
        (a, b) => a.or(b),
    };
    if let Some(c) = camera {
        out.insert(0, (t("Máy ảnh"), c));
    }
    if let Some(p) = exif_ptr {
        for (tag, ty, _, b) in tf.ifd(p as usize) {
            match tag {
                0x9003 => out.push((t("Ngày chụp"), ascii(b).unwrap_or_default())),
                0x829A => {
                    if let Some(v) = tf.rational(b, 0).filter(|v| *v > 0.0) {
                        let s = if v < 1.0 { format!("1/{} s", (1.0 / v).round()) } else { format!("{} s", trim_num(v, 1)) };
                        out.push((t("Phơi sáng"), s));
                    }
                }
                0x829D => out.extend(tf.rational(b, 0).map(|v| (t("Khẩu độ"), format!("f/{}", trim_num(v, 1))))),
                0x8827 => out.extend(tf.number(ty, b).map(|v| ("ISO", format!("{v}")))),
                0x920A => out.extend(tf.rational(b, 0).map(|v| (t("Tiêu cự"), format!("{} mm", trim_num(v, 1))))),
                0xA434 => out.extend(ascii(b).map(|s| (t("Ống kính"), s))),
                _ => {}
            }
        }
    }
    if let Some(p) = gps_ptr {
        let (mut lat, mut lon, mut lat_ref, mut lon_ref) = (None, None, b'N', b'E');
        for (tag, _, count, b) in tf.ifd(p as usize) {
            let dms = || -> Option<f64> { (count >= 3).then(|| Some(tf.rational(b, 0)? + tf.rational(b, 1)? / 60.0 + tf.rational(b, 2)? / 3600.0)).flatten() };
            match tag {
                1 => lat_ref = b.first().copied().unwrap_or(b'N'),
                2 => lat = dms(),
                3 => lon_ref = b.first().copied().unwrap_or(b'E'),
                4 => lon = dms(),
                _ => {}
            }
        }
        if let (Some(la), Some(lo)) = (lat, lon) {
            let la = if lat_ref == b'S' { -la } else { la };
            let lo = if lon_ref == b'W' { -lo } else { lo };
            out.push(("GPS", format!("{la:.6}, {lo:.6}")));
        }
    }
    out.retain(|(_, v)| !v.is_empty());
    out
}

// ---------------------------------------------------------------------------------------------
// Batch convert
// ---------------------------------------------------------------------------------------------

/// The size of a `w`×`h` image fitted inside a `max`×`max` box (never enlarged; 0 = no limit).
pub fn fit_within(w: u32, h: u32, max: u32) -> (u32, u32) {
    if max == 0 || (w <= max && h <= max) {
        return (w, h);
    }
    if w >= h {
        resize_dims(w, h, Resize::Width(max))
    } else {
        resize_dims(w, h, Resize::Height(max))
    }
}

/// `dir/stem.ext`, or `dir/stem-2.ext` … when that name is taken: files are never overwritten.
pub fn unique_out(dir: &Path, stem: &str, ext: &str, exists: impl Fn(&Path) -> bool) -> PathBuf {
    let first = dir.join(format!("{stem}.{ext}"));
    if !exists(&first) {
        return first;
    }
    (2..).map(|k| dir.join(format!("{stem}-{k}.{ext}"))).find(|p| !exists(p)).unwrap()
}

/// `path` ending in `.ext` (or one of `also`, case ignored): the extension is added when the name
/// has none or another one, so a file's name always matches its bytes ("logo.v2" → "logo.v2.png",
/// "photo.png" saved as JPEG → "photo.png.jpg").
pub fn ensure_ext(path: PathBuf, ext: &str, also: &[&str]) -> PathBuf {
    let ok = path.extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case(ext) || also.iter().any(|a| e.eq_ignore_ascii_case(a)));
    if ok {
        return path;
    }
    let mut s = path.into_os_string();
    s.push(".");
    s.push(ext);
    PathBuf::from(s)
}

/// Where a file picked in a save dialog is written: with the right extension, and when adding it
/// gives the name of a file that already exists (the dialog never asked about that one), a free
/// "-2" name beside it instead of replacing it.
pub(crate) fn save_target(picked: PathBuf, ext: &str, also: &[&str]) -> PathBuf {
    let fixed = ensure_ext(picked.clone(), ext, also);
    if fixed == picked || !fixed.exists() {
        return fixed;
    }
    let dir = fixed.parent().map(Path::to_path_buf).unwrap_or_default();
    let stem = fixed.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "image".into());
    unique_out(&dir, &stem, ext, |p| p.exists())
}

/// The image extensions the page opens.
const IMAGE_EXTS: [&str; 9] = ["png", "jpg", "jpeg", "gif", "webp", "bmp", "ico", "svg", "svgz"];

/// The images directly in `dir`, by name.
fn images_in(dir: &Path) -> Vec<PathBuf> {
    let is_image = |p: &PathBuf| p.extension().and_then(|e| e.to_str()).is_some_and(|e| IMAGE_EXTS.iter().any(|x| e.eq_ignore_ascii_case(x)));
    let mut v: Vec<PathBuf> = std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| is_image(p) && p.is_file()).collect();
    v.sort();
    v
}

/// Opens Explorer on `path`: a folder itself, or a file's folder with the file selected.
fn reveal(path: &Path) {
    let mut c = std::process::Command::new("explorer");
    if path.is_dir() {
        c.arg(path);
    } else {
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            // explorer wants /select,"path" as one raw argument; Rust's quoting would wrap it all.
            c.raw_arg(format!("/select,\"{}\"", path.display()));
        }
    }
    let _ = c.spawn();
}

/// A batch convert running on a worker thread.
struct Batch {
    total: usize,
    done: Arc<AtomicUsize>,
    cancel: Arc<AtomicBool>,
    /// The file being converted.
    current: Arc<Mutex<String>>,
    /// (files written, bytes written, folder, errors, files that lost their colour profile) at the
    /// end.
    rx: mpsc::Receiver<(usize, u64, PathBuf, Vec<String>, usize)>,
}

/// Converts one file: decode, fit inside `max`, encode, write to a free name in `dir`. Returns the
/// bytes written and whether a colour profile that matters was lost.
fn convert_one(src: &Path, dir: &Path, fmt: OutFmt, quality: u8, ico: &[u32], max: u32) -> Result<(u64, bool), String> {
    let bytes = read_image_file(src)?;
    let name = src.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let o = decode_bytes(bytes, name, None)?;
    let (img, icc) = (o.img, o.info.icc);
    let (w, h) = img.dimensions();
    let (nw, nh) = fit_within(w, h, max);
    if let Some(e) = too_big_to_resize((w, h), (nw, nh)) {
        return Err(e);
    }
    let img = if (nw, nh) != (w, h) { resize_img(&img, nw, nh, FilterType::Lanczos3) } else { img };
    let out = encode(&img, fmt, quality, ico, bytes_of(&icc))?;
    let stem = src.file_stem().map(|s| s.to_string_lossy().into_owned()).filter(|s| !s.is_empty()).unwrap_or_else(|| "image".into());
    let path = unique_out(dir, &stem, fmt.ext(), |p| p.exists());
    write_bytes_atomic(&path, &out)?;
    Ok((out.len() as u64, icc_lost(bytes_of(&icc), img.color(), fmt)))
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
    /// The EXIF orientation the image was turned by when it was opened.
    orientation: Option<Orientation>,
    /// The original (decoded) size.
    orig: (u32, u32),
    gif: bool,
    /// EXIF fields worth showing (label, value).
    meta: Vec<(&'static str, String)>,
    /// The embedded colour profile: the pixels are in its colours, so it goes with them into the
    /// saved file.
    icc: Option<Arc<Vec<u8>>>,
}

fn bytes_of(icc: &Option<Arc<Vec<u8>>>) -> Option<&[u8]> {
    icc.as_ref().map(|b| b.as_slice())
}

struct Opened {
    img: DynamicImage,
    color: egui::ColorImage,
    /// The small copy for the adjustment preview.
    proxy: Arc<DynamicImage>,
    info: Info,
    bytes: Option<Arc<Vec<u8>>>,
    svg: Option<(String, (f32, f32))>,
}

enum Msg {
    Opened(Result<Opened, String>),
    /// The new image, its texture, its adjustment-preview copy, and whether the old one goes on
    /// the undo stack.
    Edited(Result<(Arc<DynamicImage>, egui::ColorImage, Arc<DynamicImage>), String>, bool),
    Saved(Result<(PathBuf, u64), String>),
    Uri(Result<String, String>),
    Copy(egui::ColorImage),
    /// The encoded size for the export settings with this key.
    Estimate(u64, Result<u64, String>),
    /// The highest JPEG quality under the size limit and its size; None when even quality 1 is over.
    Quality(Result<Option<(u8, u64)>, String>),
    /// A favicon pack written: (folder, files, bytes).
    Favicon(Result<(PathBuf, usize, u64), String>),
    /// A QR code looked for in the image: its text, or None when none could be read.
    Qr(Option<String>),
}

/// The texture of an image, scaled down past the GPU limit (`thumbnail`: `resize` would need a
/// float copy of gigabytes for the pictures that get here).
fn display_image(img: &DynamicImage) -> egui::ColorImage {
    let (w, h) = img.dimensions();
    let rgba = if w.max(h) > MAX_TEX { img.thumbnail(MAX_TEX, MAX_TEX).to_rgba8() } else { img.to_rgba8() };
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
        let xml = svg_xml(&bytes, SVGZ_MAX)?;
        let (img, nat) = rasterise_svg(&xml, 0, 0, None)?;
        let text = String::from_utf8_lossy(&xml).into_owned();
        let (w, h) = img.dimensions();
        let info = Info { name, path, format: "SVG".into(), mime: "image/svg+xml".into(), file_size: Some(size), color: "RGBA 8-bit".into(), orientation: None, orig: (w, h), gif: false, meta: Vec::new(), icc: None };
        let color = display_image(&img);
        let proxy = adjust_proxy(&img);
        return Ok(Opened { img, color, proxy, info, bytes: Some(Arc::new(bytes)), svg: Some((text, nat)) });
    }
    let reader = reader(&bytes)?;
    let fmt = reader.format().ok_or_else(|| t("Không nhận ra định dạng ảnh").to_string())?;
    let mut dec = reader.into_decoder().map_err(decode_error)?;
    // `into_decoder` checks the sides only: a small file that claims a huge picture (a
    // decompression bomb) would otherwise allocate gigabytes and abort the app.
    if let Some(e) = too_big_to_decode(dec.dimensions(), dec.total_bytes()) {
        return Err(e);
    }
    let meta = dec.exif_metadata().ok().flatten().map(|c| parse_exif(&c)).unwrap_or_default().into_iter().map(|(k, v)| (k, plain_date(v))).collect();
    let icc = dec.icc_profile().ok().flatten().filter(|v| !v.is_empty()).map(Arc::new);
    let orientation = dec.orientation().ok().filter(|o| *o != Orientation::NoTransforms);
    let ct = dec.color_type();
    let img = DynamicImage::from_decoder(dec).map_err(decode_error)?;
    // Turned upright at once, as every viewer does: saved files carry no EXIF, so a phone photo
    // converted as it is stored came out lying on its side.
    let img = match orientation {
        Some(o) => apply_op(&img, Op::Orient(o)),
        None => img,
    };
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
        meta,
        icc,
    };
    let color = display_image(&img);
    let proxy = adjust_proxy(&img);
    Ok(Opened { img, color, proxy, info, bytes: Some(Arc::new(bytes)), svg: None })
}

fn from_pixels(img: DynamicImage, name: &str, format: &str) -> Opened {
    let info = Info { name: name.into(), path: None, format: format.into(), mime: "image/png".into(), file_size: None, color: color_label(img.color()), orientation: None, orig: img.dimensions(), gif: false, meta: Vec::new(), icc: None };
    let color = display_image(&img);
    let proxy = adjust_proxy(&img);
    Opened { img, color, proxy, info, bytes: None, svg: None }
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
    /// Batch: the longest side (0 = keep the size).
    #[serde(default)]
    batch_max: u32,
}

fn saved_path() -> PathBuf {
    devsuite_server::default_data_dir().join("native-tb-image.json")
}

// Settings are read with `theme::load_or_keep`: a file that cannot be read or parsed is kept (a
// `.bad-<ms>` copy is made of a broken one), is never written in this run, and its problem is
// shown once as a toast.
static LOAD_PROBLEMS: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

/// Loads `path` with [`crate::theme::load_or_keep`]; `keep` is set while the file must not be
/// written. No copy is made in tests or screenshot runs.
fn load_kept<T: serde::de::DeserializeOwned + Default>(path: &std::path::Path, keep: &std::sync::atomic::AtomicBool) -> T {
    let k = crate::theme::load_or_keep::<T>(path, !cfg!(test) && std::env::var_os("DEVSUITE_NATIVE_SHOT").is_none());
    keep.store(k.blocked, std::sync::atomic::Ordering::Relaxed);
    if let Some(m) = k.problem {
        LOAD_PROBLEMS.lock().unwrap_or_else(|e| e.into_inner()).push(m);
    }
    k.value
}

/// Shows (once) what went wrong loading the settings.
fn show_load_problems(ctx: &egui::Context) {
    let list = std::mem::take(&mut *LOAD_PROBLEMS.lock().unwrap_or_else(|e| e.into_inner()));
    for m in list {
        kit::toast(ctx, kit::Kind::Error, m);
    }
}

/// Set while the settings file could not be read or parsed: it is not written in this run.
static KEEP_SAVED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn load_saved() -> Option<Saved> {
    load_kept(&saved_path(), &KEEP_SAVED)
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
    Batch,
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
    /// The picture as opened, for "hold to see the original".
    tex0: egui::TextureHandle,
    undo: Vec<Arc<DynamicImage>>,
    /// Steps taken back with undo (Ctrl+Y / Ctrl+Shift+Z brings them back); a new edit clears it.
    redo: Vec<Arc<DynamicImage>>,
    original: Arc<DynamicImage>,
    /// Changed since it was opened or last saved (opening another image asks first).
    dirty: bool,
}

impl Doc {
    /// Edits that would be lost if another image replaced this one.
    fn unsaved(&self) -> bool {
        self.edited && self.dirty
    }
}

/// Pushes `img` on an undo or redo stack, then drops the oldest steps past the count and memory
/// limits.
fn push_step(stack: &mut Vec<Arc<DynamicImage>>, img: Arc<DynamicImage>) {
    stack.push(img);
    let sizes: Vec<u64> = stack.iter().map(|i| i.as_bytes().len() as u64).collect();
    let n = undo_overflow(&sizes, UNDO_MAX, UNDO_BYTES);
    stack.drain(..n);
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
    /// The ratio the crop keeps while it is drawn or resized; None: free.
    crop_ratio: Option<(u32, u32)>,
    /// Dragging on the preview (Edit tab) draws the crop instead of panning; Shift does it too.
    crop_drag: bool,
    /// Where the crop drag started (screen position).
    crop_anchor: Option<Pos2>,
    /// The crop being moved or resized by its edges: which edges, the crop at the start, and where
    /// the button went down.
    crop_grab: Option<(CropEdges, (u32, u32, u32, u32), Pos2)>,
    // export
    fmt: OutFmt,
    quality: u8,
    /// The size limit (KB) for "find the quality" (JPEG).
    max_kb: u32,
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
    /// The source was typed in since it was last drawn: `svg_nat` may be another picture's size.
    svg_changed: bool,
    // export size estimate: settings key and size
    estimate: Option<(u64, Result<u64, String>)>,
    // batch
    batch_files: Vec<PathBuf>,
    batch_max: u32,
    batch: Option<Batch>,
    /// The errors of the last batch run, one line per file that failed.
    batch_errors: Vec<String>,
    // adjustments: the sliders, a small copy of the image (for the live preview) and its
    // adjusted texture, keyed by the image and the settings
    adj: Adjust,
    adj_proxy: Option<(usize, Arc<DynamicImage>)>,
    adj_tex: Option<(usize, Adjust, egui::TextureHandle)>,
    /// The original is shown while the "compare" button is held.
    adj_peek: bool,
    /// The picture as opened is shown while the toolbar's eye is held.
    peek: bool,
    // favicon pack: the folder waiting for a yes, and the files there that would be replaced
    fav_confirm: Option<(PathBuf, Vec<String>)>,
    /// An image opened while the current one has unsaved edits: it waits for a yes.
    pending_open: Option<Box<Opened>>,
    /// The QR code found in the current image (Info tab): its text, or None when there is none.
    qr: Option<Option<String>>,
    /// The last file, or folder of files, written on this page ("open containing folder").
    last_saved: Option<PathBuf>,
    /// The export settings as last seen (JSON), and when they changed without being written yet:
    /// they are saved ~0.6 s after a change, not only when a file is saved.
    settings_seen: Option<String>,
    settings_dirty: Option<std::time::Instant>,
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
            crop_drag: false,
            crop_anchor: None,
            crop_grab: None,
            fmt: saved.as_ref().map_or(OutFmt::Png, |s| s.fmt),
            quality: saved.as_ref().map_or(85, |s| s.quality.clamp(1, 100)),
            max_kb: 500,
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
            estimate: None,
            batch_files: Vec::new(),
            batch_max: saved.as_ref().map_or(0, |s| s.batch_max.min(MAX_DIM)),
            batch: None,
            batch_errors: Vec::new(),
            adj: Adjust::default(),
            adj_proxy: None,
            adj_tex: None,
            adj_peek: false,
            peek: false,
            last_saved: None,
            crop_ratio: None,
            svg_changed: false,
            fav_confirm: None,
            pending_open: None,
            qr: None,
            settings_seen: None,
            settings_dirty: None,
        }
    }
}

impl Drop for State {
    fn drop(&mut self) {
        // A setting changed just before the page went away is not lost.
        if self.settings_dirty.is_some() {
            self.save_settings();
        }
    }
}

/// The highest quality (1..=100) whose size is at most `limit`, with that size; None when even
/// quality 1 is over it. `size` encodes at a quality; sizes grow with it, so a binary search is
/// enough (at most 8 encodes).
pub fn best_quality(limit: u64, mut size: impl FnMut(u8) -> Result<u64, String>) -> Result<Option<(u8, u64)>, String> {
    let first = size(1)?;
    if first > limit {
        return Ok(None);
    }
    let (mut best, mut lo, mut hi) = ((1u8, first), 2u8, 100u8);
    while lo <= hi {
        let mid = lo + (hi - lo) / 2;
        let n = size(mid)?;
        if n <= limit {
            best = (mid, n);
            lo = mid + 1;
        } else {
            hi = mid - 1;
        }
    }
    Ok(Some(best))
}

fn tex_opts() -> egui::TextureOptions {
    // Crisp pixels when zoomed in, smooth when zoomed out.
    egui::TextureOptions { magnification: egui::TextureFilter::Nearest, minification: egui::TextureFilter::Linear, wrap_mode: egui::TextureWrapMode::ClampToEdge, mipmap_mode: Some(egui::TextureFilter::Linear) }
}

/// The sides of the crop a drag moves: left, top, right, bottom. None of them: the whole crop.
#[derive(Clone, Copy, PartialEq, Debug, Default)]
struct CropEdges {
    l: bool,
    t: bool,
    r: bool,
    b: bool,
}

impl CropEdges {
    fn cursor(self) -> egui::CursorIcon {
        use egui::CursorIcon as C;
        match (self.l || self.r, self.t || self.b) {
            (false, false) => C::Move,
            (true, false) => C::ResizeHorizontal,
            (false, true) => C::ResizeVertical,
            (true, true) if self.l == self.t => C::ResizeNwSe,
            _ => C::ResizeNeSw,
        }
    }
}

/// What a press at `pos` takes of the crop drawn at `rect`: the edges within `reach` of it, the
/// whole crop when it is well inside, None outside.
fn crop_edges(pos: Pos2, rect: Rect, reach: f32) -> Option<CropEdges> {
    if !rect.expand(reach).contains(pos) {
        return None;
    }
    // On a tiny crop both sides are in reach: the nearer one counts.
    let side = |a: f32, b: f32| {
        let (da, db) = (a.abs(), b.abs());
        (da <= reach && da <= db, db <= reach && db < da)
    };
    let (l, r) = side(pos.x - rect.left(), pos.x - rect.right());
    let (t, b) = side(pos.y - rect.top(), pos.y - rect.bottom());
    Some(CropEdges { l, t, r, b })
}

/// The crop `from` after its `edges` moved by (dx, dy) image pixels, kept inside a `w`×`h` image
/// and at least one pixel a side.
fn crop_dragged(edges: CropEdges, from: (u32, u32, u32, u32), dx: i64, dy: i64, w: u32, h: u32) -> (u32, u32, u32, u32) {
    let axis = |start: u32, len: u32, d: i64, first: bool, last: bool, max: u32| {
        let (mut a, mut b, max) = (start as i64, start as i64 + len as i64, max as i64);
        if first {
            a = (a + d).clamp(0, b - 1);
        } else if last {
            b = (b + d).clamp(a + 1, max.max(a + 1));
        } else {
            a = (a + d).clamp(0, (max - len as i64).max(0));
            b = a + len as i64;
        }
        (a as u32, (b - a) as u32)
    };
    let whole = edges == CropEdges::default();
    let (x, cw) = if whole || edges.l || edges.r { axis(from.0, from.2, dx, edges.l, edges.r, w) } else { (from.0, from.2) };
    let (y, ch) = if whole || edges.t || edges.b { axis(from.1, from.3, dy, edges.t, edges.b, h) } else { (from.1, from.3) };
    (x, y, cw, ch)
}

/// The crop `c` made `rw`:`rh` again after its `edges` moved: the sides that did not move stay
/// where they are, and it is made smaller when the image (`w`×`h`) has no room for it.
fn crop_with_ratio(edges: CropEdges, c: (u32, u32, u32, u32), (rw, rh): (u32, u32), w: u32, h: u32) -> (u32, u32, u32, u32) {
    let (x, y, cw, ch) = c;
    let k = rw.max(1) as f64 / rh.max(1) as f64;
    let (wide, tall) = (edges.l || edges.r, edges.t || edges.b);
    let want = match (wide, tall) {
        (true, true) => (cw as f64).max(ch as f64 * k),
        (true, false) => cw as f64,
        _ => ch as f64 * k,
    };
    let max_w = if edges.l { x + cw } else { w.saturating_sub(x) }.max(1);
    let max_h = if edges.t { y + ch } else { h.saturating_sub(y) }.max(1);
    let nw = want.min(max_w as f64).min(max_h as f64 * k);
    let nh = ((nw / k).round() as u32).clamp(1, max_h);
    let nw = (nw.round() as u32).clamp(1, max_w);
    (if edges.l { x + cw - nw } else { x }, if edges.t { y + ch - nh } else { y }, nw, nh)
}

/// The crop (image pixels) as drawn on an image shown at `img` with zoom `z`.
fn crop_screen(c: (u32, u32, u32, u32), img: Rect, z: f32) -> Rect {
    Rect::from_min_size(img.min + Vec2::new(c.0 as f32 * z, c.1 as f32 * z), Vec2::new(c.2 as f32 * z, c.3 as f32 * z))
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
    if label.len() == 1 {
        // X over W: letters of different widths, but their boxes line up.
        let (r, _) = ui.allocate_exact_size(Vec2::new(12.0, CTRL_H), Sense::hover());
        ui.painter().text(Pos2::new(r.left(), r.center().y), egui::Align2::LEFT_CENTER, label, egui::FontId::proportional(13.0), ui.visuals().text_color());
    } else {
        ui.label(label);
    }
    // Pairs (W and H, X and Y) share the panel's width.
    let w = if label.len() == 1 { ((ui.max_rect().width() - 12.0 * 2.0 - ui.spacing().item_spacing.x * 3.0 - 1.0) / 2.0).floor().clamp(60.0, 124.0) } else { 72.0 };
    ui.add_sized([w, CTRL_H], egui::DragValue::new(v).range(range).speed(1.0)).changed()
}

const ICC_LOST: &str = "Hồ sơ màu (ICC) của ảnh không giữ được ở định dạng này: màu có thể khác ảnh gốc.";
const ICC_FORMATS: &str = "BMP, GIF và ICO không giữ hồ sơ màu (ICC): ảnh Display P3 hoặc Adobe RGB sẽ lệch màu.";

impl State {
    /// Whether the open image saved as `fmt` loses a colour profile that matters.
    fn loses_icc(&self, fmt: OutFmt) -> bool {
        self.doc.as_ref().is_some_and(|d| icc_lost(bytes_of(&d.info.icc), d.img.color(), fmt))
    }

    fn ico_selected(&self) -> Vec<u32> {
        ICO_PRESETS.iter().zip(self.ico).filter(|(_, on)| *on).map(|(s, _)| *s).collect()
    }

    fn save_settings(&self) {
        // A screenshot run never writes the user's settings, nor is a broken file written over.
        if std::env::var_os("DEVSUITE_NATIVE_SHOT").is_some() || KEEP_SAVED.load(std::sync::atomic::Ordering::Relaxed) {
            return;
        }
        let text = self.settings_text();
        if !text.is_empty() {
            let _ = crate::theme::write_atomic(&saved_path(), &text);
        }
    }

    fn settings_text(&self) -> String {
        let s = Saved { fmt: self.fmt, quality: self.quality, ico: self.ico_selected(), keep: self.keep, hq: self.hq, batch_max: self.batch_max };
        serde_json::to_string(&s).unwrap_or_default()
    }

    /// Writes the settings a moment after they change (a slider drag is not written every frame).
    fn autosave_settings(&mut self, ctx: &egui::Context) {
        let now = self.settings_text();
        match &self.settings_seen {
            // The first frame only notes what was loaded.
            None => self.settings_seen = Some(now),
            Some(seen) if *seen != now => {
                self.settings_seen = Some(now);
                self.settings_dirty = Some(std::time::Instant::now());
            }
            _ => {}
        }
        if let Some(at) = self.settings_dirty {
            let wait = std::time::Duration::from_millis(600);
            if at.elapsed() >= wait {
                self.settings_dirty = None;
                self.save_settings();
            } else {
                ctx.request_repaint_after(wait - at.elapsed());
            }
        }
    }

    /// Runs `f` on a worker thread; one job at a time.
    fn spawn(&mut self, ctx: &egui::Context, label: &str, f: impl FnOnce() -> Msg + Send + 'static) -> bool {
        if self.busy.is_some() {
            // Never drop a request silently (a drop or paste while a job runs).
            kit::toast(ctx, kit::Kind::Info, t("Đang bận — đợi việc hiện tại xong rồi thử lại"));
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
            Msg::Opened(read_image_file(&path).and_then(|b| decode_bytes(b, name, Some(path))))
        });
    }

    fn open_dialog(&mut self, ctx: &egui::Context) {
        if self.busy.is_some() {
            return;
        }
        let mut d = rfd::FileDialog::new().set_title(t("Mở ảnh")).add_filter(t("Ảnh"), &IMAGE_EXTS).add_filter(t("Tất cả file"), &["*"]);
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

    /// Runs an edit on the worker; false when it was not started (no image, or busy).
    fn edit(&mut self, ctx: &egui::Context, op: Op) -> bool {
        let Some(doc) = &self.doc else { return false };
        let img = doc.img.clone();
        self.spawn(ctx, t("Đang xử lý…"), move || {
            if let Some(e) = match op {
                Op::Resize(w, h, _) => too_big_to_make(w, h).or_else(|| too_big_to_resize(img.dimensions(), (w, h))),
                _ => None,
            } {
                return Msg::Edited(Err(e), true);
            }
            let out = apply_op(&img, op);
            let color = display_image(&out);
            let proxy = adjust_proxy(&out);
            Msg::Edited(Ok((Arc::new(out), color, proxy)), true)
        })
    }

    /// Shows `img` without touching the undo stack (undo, redo, revert).
    fn restore(&mut self, ctx: &egui::Context, img: Arc<DynamicImage>) {
        self.spawn(ctx, t("Đang xử lý…"), move || {
            let color = display_image(&img);
            let proxy = adjust_proxy(&img);
            Msg::Edited(Ok((img, color, proxy)), false)
        });
    }

    fn undo(&mut self, ctx: &egui::Context) {
        if self.busy.is_some() {
            return;
        }
        let Some(doc) = &mut self.doc else { return };
        let Some(prev) = doc.undo.pop() else { return };
        push_step(&mut doc.redo, doc.img.clone());
        self.restore(ctx, prev);
    }

    fn redo(&mut self, ctx: &egui::Context) {
        if self.busy.is_some() {
            return;
        }
        let Some(doc) = &mut self.doc else { return };
        let Some(next) = doc.redo.pop() else { return };
        push_step(&mut doc.undo, doc.img.clone());
        self.restore(ctx, next);
    }

    fn revert(&mut self, ctx: &egui::Context) {
        if self.busy.is_some() {
            return;
        }
        let Some(doc) = &mut self.doc else { return };
        let orig = doc.original.clone();
        push_step(&mut doc.undo, doc.img.clone());
        doc.redo.clear();
        self.restore(ctx, orig);
    }

    /// Colour sliders moved but not applied are only a preview: say so before the image leaves.
    fn warn_pending_adjust(&self, ctx: &egui::Context) {
        if !self.adj.is_identity() {
            kit::toast(ctx, kit::Kind::Info, t("Chỉnh màu chưa áp dụng không có trong ảnh này — bấm Áp dụng ở tab Sửa để giữ"));
        }
    }

    fn copy_image(&mut self, ctx: &egui::Context) {
        let Some(doc) = &self.doc else { return };
        self.warn_pending_adjust(ctx);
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
        if self.fmt == OutFmt::Ico && self.ico_selected().is_empty() {
            // Ctrl+S reaches here without the Export tab's check.
            kit::toast(ctx, kit::Kind::Error, t("Chọn ít nhất một kích thước ICO"));
            self.tab = Tab::Export;
            return;
        }
        self.save_settings();
        self.warn_pending_adjust(ctx);
        let fmt = self.fmt;
        let mut d = rfd::FileDialog::new().set_title(t("Lưu ảnh")).set_file_name(self.default_name(fmt.ext())).add_filter(fmt.label(), &[fmt.ext()]);
        let src = self.doc.as_ref().and_then(|d| d.info.path.clone());
        if let Some(dir) = src.as_ref().and_then(|p| p.parent()) {
            d = d.set_directory(dir);
        }
        let Some(path) = d.save_file() else { return };
        let also: &[&str] = if fmt == OutFmt::Jpeg { &["jpeg", "jpe", "jfif"] } else { &[] };
        let path = save_target(path, fmt.ext(), also);
        if src.as_ref().is_some_and(|s| same_file(s, &path)) {
            // Never overwrite the source without asking.
            self.confirm_over = Some(path);
        } else {
            self.save_to(ctx, path);
        }
    }

    fn save_to(&mut self, ctx: &egui::Context, path: PathBuf) {
        let Some(doc) = &self.doc else { return };
        let (img, fmt, q, ico, icc) = (doc.img.clone(), self.fmt, self.quality, self.ico_selected(), doc.info.icc.clone());
        self.spawn(ctx, t("Đang lưu…"), move || {
            Msg::Saved(encode(&img, fmt, q, &ico, bytes_of(&icc)).and_then(|b| {
                write_bytes_atomic(&path, &b)?;
                Ok((path, b.len() as u64))
            }))
        });
    }

    fn make_uri(&mut self, ctx: &egui::Context) {
        let Some(doc) = &self.doc else { return };
        let original = (self.uri_fmt == UriFmt::Original && !doc.edited).then(|| doc.bytes.clone().map(|b| (b, doc.info.mime.clone()))).flatten();
        let (img, fmt, q, icc) = (doc.img.clone(), self.uri_fmt, self.quality, doc.info.icc.clone());
        self.spawn(ctx, t("Đang mã hoá…"), move || {
            if let Some((b, mime)) = original {
                return Msg::Uri(Ok(to_data_uri(&mime, &uri_bytes(&b, &mime))));
            }
            let f = match fmt {
                UriFmt::Jpeg => OutFmt::Jpeg,
                UriFmt::WebP => OutFmt::WebP,
                _ => OutFmt::Png,
            };
            Msg::Uri(encode(&img, f, q, &[], bytes_of(&icc)).map(|b| to_data_uri(f.mime(), &b)))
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
        let refit = self.svg_changed && self.svg_keep && w > 0;
        self.spawn(ctx, t("Đang chuyển SVG…"), move || {
            // Another SVG was typed over the last one: the height still has the old one's ratio.
            let h = match refit.then(|| rasterise_svg(&data, 1, 1, None)) {
                Some(Ok((_, (nw, nh)))) => resize_dims((nw.ceil() as u32).max(1), (nh.ceil() as u32).max(1), Resize::Width(w)).1,
                _ => h,
            };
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
            self.crop_ratio = None;
        }
    }

    fn poll(&mut self, ctx: &egui::Context) {
        while let Ok(m) = self.rx.try_recv() {
            self.busy = None;
            match m {
                Msg::Opened(Ok(o)) if o.img.width() == 0 || o.img.height() == 0 => {
                    // An empty picture (a 0×0 clipboard image) would break the crop and zoom maths.
                    kit::toast(ctx, kit::Kind::Error, t("Ảnh rỗng (0 điểm ảnh)"));
                }
                Msg::Opened(Ok(o)) if self.doc.as_ref().is_some_and(|d| d.unsaved()) => {
                    // Edits not saved yet are never thrown away by a drop or paste without asking.
                    self.pending_open = Some(Box::new(o));
                }
                Msg::Opened(Ok(o)) => self.install(ctx, o),
                Msg::Opened(Err(e)) => kit::toast(ctx, kit::Kind::Error, e),
                Msg::Favicon(Ok((dir, n, bytes))) => {
                    kit::toast(ctx, kit::Kind::Ok, tf(format!("Đã lưu {n} file favicon ({}) vào {}", human_size(bytes), dir.display())));
                    self.last_saved = Some(dir);
                }
                Msg::Favicon(Err(e)) => kit::toast(ctx, kit::Kind::Error, tf(format!("Không lưu được: {e}"))),
                Msg::Edited(Ok((img, color, proxy)), push) => {
                    let Some(doc) = &mut self.doc else { continue };
                    let old = std::mem::replace(&mut doc.img, img);
                    if old.dimensions() != doc.img.dimensions() {
                        self.zoom = None;
                        self.pan = Vec2::ZERO;
                    }
                    if push {
                        push_step(&mut doc.undo, old);
                        doc.redo.clear();
                    }
                    doc.edited = !Arc::ptr_eq(&doc.img, &doc.original);
                    doc.dirty = true;
                    self.qr = None;
                    // Its key holds the image's address, which a freed image can hand on.
                    self.estimate = None;
                    if !doc.edited {
                        doc.tex = doc.tex0.clone();
                    } else if doc.tex.id() == doc.tex0.id() {
                        doc.tex = ctx.load_texture("tb-image-edited", color, tex_opts());
                    } else {
                        doc.tex.set(color, tex_opts());
                    }
                    self.uri.clear();
                    self.adj_proxy = Some((Arc::as_ptr(&doc.img) as usize, proxy));
                    self.adj_tex = None;
                    self.set_dims_fields();
                }
                Msg::Edited(Err(e), _) => kit::toast(ctx, kit::Kind::Error, e),
                Msg::Saved(Ok((path, n))) => {
                    // One job at a time: the image saved is the one shown.
                    if let Some(d) = &mut self.doc {
                        d.dirty = false;
                    }
                    // "Save, then open": the image that waited comes in now.
                    if let Some(o) = self.pending_open.take() {
                        self.install(ctx, *o);
                    }
                    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                    kit::toast(ctx, kit::Kind::Ok, tf(format!("Đã lưu {name} ({})", human_size(n))));
                    self.last_saved = Some(path);
                }
                Msg::Saved(Err(e)) => kit::toast(ctx, kit::Kind::Error, tf(format!("Không lưu được: {e}"))),
                Msg::Uri(Ok(u)) => self.uri = u,
                Msg::Uri(Err(e)) => kit::toast(ctx, kit::Kind::Error, e),
                Msg::Copy(c) => {
                    ctx.copy_image(c);
                    kit::toast(ctx, kit::Kind::Ok, t("Đã sao chép ảnh"));
                }
                Msg::Estimate(key, r) => self.estimate = Some((key, r)),
                Msg::Quality(Ok(Some((q, n)))) => {
                    self.quality = q;
                    if self.fmt == OutFmt::Jpeg {
                        self.estimate = Some((self.estimate_key(), Ok(n)));
                    }
                    kit::toast(ctx, kit::Kind::Ok, tf(format!("Chất lượng {q}: {}", human_size(n))));
                }
                Msg::Quality(Ok(None)) => kit::toast(ctx, kit::Kind::Error, t("Không nén được xuống mức này — hãy thu nhỏ ảnh trước (tab Sửa)")),
                Msg::Quality(Err(e)) => kit::toast(ctx, kit::Kind::Error, e),
                Msg::Qr(r) => {
                    match &r {
                        Some(_) => kit::toast(ctx, kit::Kind::Ok, t("Đã đọc được mã QR")),
                        None => kit::toast(ctx, kit::Kind::Info, t("Không tìm thấy mã QR đọc được trong ảnh")),
                    }
                    self.qr = Some(r);
                }
            }
        }
    }

    /// Shows a newly opened image in place of the current one.
    fn install(&mut self, ctx: &egui::Context, o: Opened) {
        if let Some((text, nat)) = &o.svg {
            self.svg_text = text.clone();
            self.svg_nat = Some(*nat);
            (self.svg_w, self.svg_h) = o.img.dimensions();
            self.svg_changed = false;
        }
        let tex = ctx.load_texture("tb-image", o.color, tex_opts());
        let img = Arc::new(o.img);
        self.adj_proxy = Some((Arc::as_ptr(&img) as usize, o.proxy));
        self.doc = Some(Doc { original: img.clone(), img, info: o.info, bytes: o.bytes, edited: false, tex0: tex.clone(), tex, undo: Vec::new(), redo: Vec::new(), dirty: false });
        self.zoom = None;
        self.pan = Vec2::ZERO;
        self.uri.clear();
        self.hover = None;
        self.adj = Adjust::default();
        self.adj_tex = None;
        self.qr = None;
        self.estimate = None;
        // A question about the image just replaced must not write this one over its file.
        self.confirm_over = None;
        self.fav_confirm = None;
        self.crop_grab = None;
        self.set_dims_fields();
        // Screenshot runs: DEVSUITE_NATIVE_IMAGE_CROP=x,y,w,h selects a crop on the opened image.
        if std::env::var_os("DEVSUITE_NATIVE_SHOT").is_some() {
            let v: Vec<u32> = std::env::var("DEVSUITE_NATIVE_IMAGE_CROP").unwrap_or_default().split(',').filter_map(|s| s.trim().parse().ok()).collect();
            if let [x, y, w, h] = v[..] {
                self.crop = (x, y, w, h);
            }
            let path = self.doc.as_ref().and_then(|d| d.info.path.clone()).unwrap_or_default();
            match std::env::var("DEVSUITE_NATIVE_IMAGE_SHOW").as_deref() {
                Ok("overwrite") => self.confirm_over = Some(path),
                Ok("favicon") => self.fav_confirm = Some((path.parent().map(Path::to_path_buf).unwrap_or_default(), favicon_names().into_iter().map(String::from).collect())),
                _ => {}
            }
        }
    }

    /// The picture with edits not saved: closing DevSuite would lose them.
    #[allow(dead_code)] // For Toolbox::unsaved, which is wired in separately.
    pub fn unsaved(&self) -> Option<String> {
        let d = self.doc.as_ref().filter(|d| d.unsaved())?;
        Some(if d.info.name.is_empty() { t("(không tên)").to_string() } else { d.info.name.clone() })
    }

    /// The crop selected on a `w`×`h` image; None when it is the whole image.
    fn crop_of(&self, w: u32, h: u32) -> Option<(u32, u32, u32, u32)> {
        clamp_crop(self.crop.0, self.crop.1, self.crop.2, self.crop.3, w, h).filter(|c| *c != (0, 0, w, h))
    }

    /// Looks for a QR code in the current image on the worker (Info tab).
    fn find_qr(&mut self, ctx: &egui::Context) {
        let Some(doc) = &self.doc else { return };
        let img = doc.img.clone();
        self.spawn(ctx, t("Đang tìm mã QR…"), move || Msg::Qr(crate::tb_qr::scan::scan_image(&img).ok()));
    }

    /// Asks before an image opened by a drop, paste or dialog replaces unsaved edits.
    fn replace_modal(&mut self, ctx: &egui::Context, p: &Palette) {
        let Some(name) = self.pending_open.as_ref().map(|o| o.info.name.clone()) else { return };
        if self.busy.is_some() || self.confirm_over.is_some() {
            // "Save, then open" is at work: this question comes back only if the save fails.
            return;
        }
        let mut answer = None;
        let mut save = false;
        egui::Modal::new(egui::Id::NULL.with("tb-image-replace"))
            .frame(egui::Frame::new().fill(p.bg2).stroke(Stroke::new(1.0, p.border)).corner_radius(10).inner_margin(18))
            .show(ctx, |ui| {
                ui.set_max_width(420.0);
                ui.label(RichText::new(t("Bỏ các chỉnh sửa chưa lưu?")).size(15.0).strong().color(p.fg));
                ui.add_space(6.0);
                if !name.is_empty() {
                    ui.label(RichText::new(kit::elide(ui, &name, 380.0, 12.0)).size(12.0).color(p.fg2)).on_hover_text(&name);
                    ui.add_space(4.0);
                }
                ui.label(RichText::new(t("Ảnh hiện tại đã được sửa nhưng chưa lưu. Mở ảnh mới sẽ bỏ các chỉnh sửa và lịch sử hoàn tác.")).color(p.fg2));
                ui.add_space(12.0);
                ui.horizontal_wrapped(|ui| {
                    if kit::danger_btn(ui, p, "folder", t("Mở ảnh mới")).clicked() {
                        answer = Some(true);
                    }
                    if kit::btn(ui, p, "save", t("Lưu rồi mở…")).on_hover_text(t("Lưu ảnh đang sửa ra file, xong thì mở ảnh mới")).clicked() {
                        save = true;
                    }
                    if kit::btn(ui, p, "", t("Giữ ảnh đang sửa")).clicked() || ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                        answer = Some(false);
                    }
                });
            });
        match answer {
            Some(true) => {
                if let Some(o) = self.pending_open.take() {
                    self.install(ctx, *o);
                }
            }
            Some(false) => self.pending_open = None,
            None => {}
        }
        if save {
            self.save_dialog(ctx);
        }
    }

    /// Paste, drop and shortcuts.
    fn input(&mut self, ctx: &egui::Context) {
        let typing = ctx.egui_wants_keyboard_input();
        let (events, mut dropped) = ctx.input(|i| (i.events.clone(), i.raw.dropped_files.clone()));
        if !dropped.is_empty() && (self.tab == Tab::Batch || dropped.len() > 1 || dropped[0].path().is_dir()) {
            // On the batch tab, dropped files join the list instead of opening. So do several files,
            // or a folder, dropped anywhere: only one image can be open.
            let mut paths = Vec::new();
            for f in dropped.drain(..) {
                let f = f.path();
                if f.is_dir() {
                    paths.extend(images_in(f));
                } else if f.is_file() {
                    paths.push(f.to_path_buf());
                }
            }
            if paths.is_empty() {
                kit::toast(ctx, kit::Kind::Info, t("Không có ảnh nào trong thư mục này"));
            } else {
                self.add_batch_files(paths);
                self.tab = Tab::Batch;
            }
        }
        if let Some(f) = dropped.into_iter().next() {
            let name = f.path().file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            let path = f.path().to_path_buf();
            self.spawn(ctx, t("Đang mở ảnh…"), move || {
                // A huge file is refused before it is read.
                if let Some(e) = std::fs::metadata(&path).ok().and_then(|m| file_size_problem(m.len())) {
                    return Msg::Opened(Err(e));
                }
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
        // A question on screen (overwrite, favicon, replace) holds the shortcuts: Ctrl+Z behind
        // "overwrite the original?" would change the image about to be saved.
        if typing || self.confirm_over.is_some() || self.fav_confirm.is_some() || self.pending_open.is_some() {
            return;
        }
        use egui::{Key, Modifiers};
        // Alt+1 … Alt+6 switch the tool tabs (before the plain digits below, which ignore Alt).
        let keys = [Key::Num1, Key::Num2, Key::Num3, Key::Num4, Key::Num5, Key::Num6];
        if let Some(i) = ctx.input_mut(|inp| keys.iter().position(|k| inp.consume_key(Modifiers::ALT, *k))) {
            self.tab = TAB_ORDER[i];
        }
        // The Shift chords first: a plain Ctrl+Z check would also take Ctrl+Shift+Z.
        let (redo, copy) = ctx.input_mut(|i| {
            (
                i.consume_key(Modifiers::COMMAND | Modifiers::SHIFT, Key::Z) || i.consume_key(Modifiers::COMMAND, Key::Y),
                i.consume_key(Modifiers::COMMAND | Modifiers::SHIFT, Key::C),
            )
        });
        if redo {
            self.redo(ctx);
        }
        if copy && self.doc.is_some() {
            self.copy_image(ctx);
        }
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
        // R turns right, Shift+R left (Shift+R first: a plain R check ignores Shift).
        let (rot_l, rot_r) = ctx.input_mut(|i| {
            let l = i.consume_key(Modifiers::SHIFT, Key::R);
            (l, !l && i.consume_key(Modifiers::NONE, Key::R))
        });
        if self.doc.is_some() && (rot_l || rot_r) {
            self.edit(ctx, if rot_l { Op::RotL } else { Op::RotR });
        }
        // On the Edit tab Enter cuts the selected crop and Esc drops it; Esc also ends the colour
        // picker. Enter on a focused button belongs to that button.
        let crop = self.doc.as_ref().map(|d| d.img.dimensions()).filter(|_| self.tab == Tab::Edit).and_then(|(w, h)| self.crop_of(w, h));
        if self.picking && ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape)) {
            self.picking = false;
        } else if let Some((x, y, w, h)) = crop {
            if ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape)) {
                self.crop_grab = None;
                self.crop_anchor = None;
                if let Some(d) = &self.doc {
                    self.crop = (0, 0, d.img.width(), d.img.height());
                }
            } else if ctx.memory(|m| m.focused().is_none()) && ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Enter)) {
                self.edit(ctx, Op::Crop(x, y, w, h));
            }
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
        // SVG first: its own text may hold a data URI (an embedded picture).
        if looks_like_svg(s.as_bytes(), "") || (s.starts_with("<?xml") && s.contains("<svg")) {
            self.svg_text = s;
            self.tab = Tab::Svg;
            self.svg_w = 0;
            self.svg_h = 0;
            self.render_svg(ctx);
        } else if uri_inside(&s).starts_with("data:") {
            self.decode_uri(ctx, s);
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
        show_load_problems(&ctx);
        if self.settings_seen.is_none() && std::env::var_os("DEVSUITE_NATIVE_SHOT").is_some() {
            self.shot_content(&ctx);
        }
        self.poll(&ctx);
        self.poll_batch(&ctx);
        self.input(&ctx);
        // No gap between the bar and the line under it.
        let gap = std::mem::replace(&mut ui.spacing_mut().item_spacing.y, 0.0);
        self.toolbar(ui, p);
        ui.spacing_mut().item_spacing.y = gap;
        let avail = ui.available_rect_before_wrap();
        // The panes keep off the page's edges (the tool panel's border was cut at the right and
        // at the bottom).
        let body = avail.shrink2(Vec2::new(10.0, 10.0).min(avail.size() * 0.5).max(Vec2::ZERO));
        let narrow = body.width() < 640.0;
        let (view, tools) = if narrow {
            // With no image the preview only holds a hint and a button: the tools get the room.
            let h = if self.doc.is_some() { (body.height() * 0.5).max(220.0) } else { 190.0 }.min(body.height());
            (Rect::from_min_size(body.min, Vec2::new(body.width(), h)), Rect::from_min_max(Pos2::new(body.left(), body.top() + h + 8.0), body.max))
        } else {
            let split = body.right() - SIDE_W;
            (Rect::from_min_max(body.min, Pos2::new(split - 10.0, body.bottom())), Rect::from_min_max(Pos2::new(split, body.top()), body.max))
        };
        ui.scope_builder(egui::UiBuilder::new().max_rect(view), |ui| self.preview_ui(ui, p));
        if tools.height() > 40.0 {
            ui.scope_builder(egui::UiBuilder::new().max_rect(tools), |ui| self.tools_ui(ui, p));
        }
        ui.advance_cursor_after_rect(avail);
        self.overwrite_modal(&ctx, p);
        self.favicon_modal(&ctx, p);
        self.replace_modal(&ctx, p);
        self.autosave_settings(&ctx);
    }

    /// Screenshot runs: DEVSUITE_NATIVE_IMAGE_OPEN opens a file and DEVSUITE_NATIVE_IMAGE_TAB
    /// (1 … 6, as Alt+1 … Alt+6) picks the tab, so the page can be seen with an image on it.
    /// DEVSUITE_NATIVE_IMAGE_BATCH (a folder) fills the batch list; DEVSUITE_NATIVE_IMAGE_SHOW opens
    /// a question ("overwrite", "favicon").
    fn shot_content(&mut self, ctx: &egui::Context) {
        if let Some(i) = std::env::var("DEVSUITE_NATIVE_IMAGE_TAB").ok().and_then(|s| s.parse::<usize>().ok()) {
            self.tab = TAB_ORDER[i.clamp(1, TAB_ORDER.len()) - 1];
        }
        if let Some(path) = std::env::var_os("DEVSUITE_NATIVE_IMAGE_OPEN") {
            self.open_path(ctx, PathBuf::from(path));
        }
        if let Some(dir) = std::env::var_os("DEVSUITE_NATIVE_IMAGE_BATCH") {
            self.add_batch_files(images_in(Path::new(&dir)));
        }
    }

    fn toolbar(&mut self, ui: &mut egui::Ui, p: &Palette) {
        kit::toolbar_frame(p).inner_margin(egui::Margin::symmetric(10, 6)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            self.toolbar_row(ui, p);
        });
        ui.painter().hline(ui.max_rect().x_range(), ui.min_rect().bottom() - 0.5, Stroke::new(1.0, p.border));
    }

    fn toolbar_row(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let ctx = ui.ctx().clone();
        let has = self.doc.is_some();
        let idle = self.busy.is_none();
        // In a narrow pane Save and Fit are icons (their words are in the tooltips): one row.
        let words = ui.available_width() >= 740.0;
        // Where the row wraps, a separator could be left alone at the end of a line.
        let seps = ui.available_width() >= 540.0;
        ui.spacing_mut().interact_size.y = CTRL_H;
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = Vec2::new(if words { 6.0 } else { 5.0 }, 6.0);
            if kit::btn(ui, p, "folder", if words { t("Mở ảnh…") } else { t("Mở") }).on_hover_text(t("Mở ảnh (Ctrl+O) — hoặc dán (Ctrl+V), kéo thả file")).clicked() {
                self.open_dialog(&ctx);
            }
            // `add_enabled`, not `add_enabled_ui`: buttons in a nested ui wrap inside it, into a
            // column at the right edge. The tooltip says what a disabled button is, too.
            let tool = |ui: &mut egui::Ui, on: bool, icon: &'static str, label: &'static str, tip: &'static str| ui.add_enabled(on, |ui: &mut egui::Ui| kit::btn(ui, p, icon, label)).on_hover_text(tip).on_disabled_hover_text(tip).clicked();
            if tool(ui, has && idle, "save", if words { t("Lưu thành…") } else { "" }, t("Lưu ảnh với định dạng ở tab Xuất (Ctrl+S)")) {
                self.save_dialog(&ctx);
            }
            if tool(ui, has && idle, "copy", "", t("Sao chép ảnh vào clipboard (Ctrl+Shift+C)")) {
                self.copy_image(&ctx);
            }
            if seps {
                kit::tb_sep(ui, p);
            }
            let can_undo = self.doc.as_ref().is_some_and(|d| !d.undo.is_empty());
            if turn_btn(ui, p, can_undo && idle, false, t("Hoàn tác (Ctrl+Z)")) {
                self.undo(&ctx);
            }
            let can_redo = self.doc.as_ref().is_some_and(|d| !d.redo.is_empty());
            if turn_btn(ui, p, can_redo && idle, true, t("Làm lại (Ctrl+Y hoặc Ctrl+Shift+Z)")) {
                self.redo(&ctx);
            }
            let edited = self.doc.as_ref().is_some_and(|d| d.edited);
            if tool(ui, edited && idle, "refresh", "", t("Khôi phục ảnh gốc")) {
                self.revert(&ctx);
            }
            let eye = ui.add_enabled(edited, |ui: &mut egui::Ui| kit::btn(ui, p, "eye", "")).on_hover_text(t("Giữ chuột để xem ảnh lúc mới mở")).on_disabled_hover_text(t("Giữ chuột để xem ảnh lúc mới mở"));
            self.peek = edited && eye.is_pointer_button_down_on();
            if seps {
                kit::tb_sep(ui, p);
            }
            if tool(ui, has, "minus", "", t("Thu nhỏ (−)")) {
                self.zoom_by(0.8, None);
            }
            let label = format!("{:.0}%", self.cur_zoom() * 100.0);
            let pct = ui.add_enabled(has, |ui: &mut egui::Ui| {
                let (r, resp) = ui.allocate_exact_size(Vec2::new(52.0, CTRL_H), Sense::click());
                ui.painter().text(r.center(), egui::Align2::CENTER_CENTER, label, egui::FontId::monospace(12.5), p.fg2);
                resp
            });
            if pct.on_hover_text(t("Bấm để về 100% (phím 1)")).clicked() {
                self.set_zoom(1.0, None);
            }
            if tool(ui, has, "plus", "", t("Phóng to (+)")) {
                self.zoom_by(1.25, None);
            }
            if tool(ui, has, "collapse", if words { t("Vừa khung") } else { "" }, t("Vừa khung (phím 0, hoặc nhấp đúp vào ảnh)")) {
                self.zoom = None;
                self.pan = Vec2::ZERO;
            }
            if seps {
                kit::tb_sep(ui, p);
            }
            let picking = self.picking;
            let tip = t("Chọn màu: bấm vào ảnh để sao chép mã hex");
            let r = ui.add_enabled(has, |ui: &mut egui::Ui| kit::btn(ui, p, "droplet", "")).on_hover_text(tip).on_disabled_hover_text(tip);
            if picking && has {
                ui.painter().rect(r.rect, 7.0, kit::accent_bg(p), Stroke::new(1.0, p.accent), egui::StrokeKind::Inside);
                crate::icons::paint(ui, Rect::from_center_size(r.rect.center(), Vec2::splat(15.0)), "droplet", 15.0, p.accent);
            }
            if r.clicked() {
                self.picking = !self.picking;
            }
            // The page's keyboard shortcuts.
            crate::icons::show(ui, "keyboard", 16.0, p.fg3).on_hover_text(t("Phím tắt\nCtrl+O  mở ảnh · Ctrl+V  dán ảnh, data URI hoặc SVG\nCtrl+S  lưu thành… · Ctrl+Shift+C  sao chép ảnh\nCtrl+Z  hoàn tác · Ctrl+Y / Ctrl+Shift+Z  làm lại\n0  vừa khung · 1  100% · + / −  phóng to, thu nhỏ\nR / Shift+R  xoay phải, xoay trái\nEnter  cắt vùng đang chọn (tab Sửa) · Esc  bỏ vùng cắt, tắt chọn màu\nAlt+1 … Alt+6  đổi tab công cụ"));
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
        let hovering = ctx.input(|i| i.raw.hovered_files.len());
        let Some((doc_img, tex_id)) = self.doc.as_ref().map(|d| (d.img.clone(), d.tex.id())) else {
            ui.scope_builder(egui::UiBuilder::new().max_rect(full), |ui| {
                if let Some(b) = &self.busy {
                    kit::loading(ui, p, b);
                } else if full.height() < 270.0 {
                    // The full empty state is ~250 px tall: its button and formats were cut off.
                    let mut open = false;
                    ui.vertical_centered(|ui| {
                        ui.add_space(((full.height() - 146.0) / 2.0).max(2.0));
                        crate::icons::show(ui, "image", 28.0, p.accent);
                        ui.label(RichText::new(t("Chưa có ảnh")).size(15.0).color(p.fg));
                        ui.label(RichText::new(t("Mở một ảnh, dán ảnh hoặc data URI (Ctrl+V), hoặc kéo thả file vào đây")).color(p.fg2));
                        ui.add_space(4.0);
                        open = ui.add(kit::primary(t("Mở ảnh…"), p)).clicked();
                        note(ui, p, "PNG · JPEG · GIF · WebP · BMP · ICO · SVG");
                    });
                    if open {
                        self.open_dialog(&ctx);
                    }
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
            if hovering > 0 {
                drop_overlay(ui, p, full, self.tab == Tab::Batch || hovering > 1);
            }
            return;
        };
        let (w, h) = doc_img.dimensions();
        let resp = ui.interact(area, ui.scope_id().with("tb-image-view"), Sense::click_and_drag());
        let painter = ui.painter_at(area);
        painter.rect_filled(area, 8.0, p.bg2);
        // Zoom with the wheel about the pointer, pan by dragging.
        if resp.hovered() {
            let (scroll, zd, hp) = ui.input(|i| (i.smooth_scroll_delta.y, i.zoom_delta(), i.pointer.hover_pos()));
            let f = zd * (scroll * 0.0018).exp();
            if (f - 1.0).abs() > 1e-4 {
                self.zoom_by(f, hp);
            }
        }
        // A drag that starts on the selected crop moves it, or its edge; Shift always draws a new one.
        let shift = ui.input(|i| i.modifiers.shift);
        let grabbable = if self.tab == Tab::Edit && !self.picking && !shift && self.crop_anchor.is_none() { self.crop_of(w, h) } else { None };
        if let (Some(c), true) = (grabbable, resp.drag_started_by(egui::PointerButton::Primary)) {
            let z = self.cur_zoom();
            let img = Rect::from_center_size(area.center() + self.pan, Vec2::new(w as f32 * z, h as f32 * z));
            self.crop_grab = ui.input(|i| i.pointer.press_origin()).and_then(|at| crop_edges(at, crop_screen(c, img, z), CROP_REACH).map(|e| (e, c, at)));
        }
        if let Some((edges, from, at)) = self.crop_grab {
            if resp.dragged_by(egui::PointerButton::Primary) {
                if let Some(pos) = resp.interact_pointer_pos() {
                    let d = (pos - at) / self.cur_zoom();
                    self.crop = crop_dragged(edges, from, d.x.round() as i64, d.y.round() as i64, w, h);
                    if let Some(k) = self.crop_ratio.filter(|_| edges != CropEdges::default()) {
                        self.crop = crop_with_ratio(edges, self.crop, k, w, h);
                    }
                }
            } else {
                self.crop_grab = None;
            }
        }
        let grabbed = self.crop_grab;
        let crop_mode = self.tab == Tab::Edit && !self.picking && grabbed.is_none() && (self.crop_drag || shift || self.crop_anchor.is_some());
        if resp.dragged() && grabbed.is_none() && (!(self.picking || crop_mode) || resp.dragged_by(egui::PointerButton::Middle) || resp.dragged_by(egui::PointerButton::Secondary)) {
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
        // On the Edit tab, unapplied adjustments show on a preview texture.
        let img_key = Arc::as_ptr(&doc_img) as usize;
        let adjusted = (self.tab == Tab::Edit && !self.adj.is_identity() && !self.adj_peek)
            .then(|| self.adj_tex.as_ref().filter(|(k, a, _)| *k == img_key && *a == self.adj).map(|x| x.2.id()))
            .flatten();
        painter.image(adjusted.unwrap_or(tex_id), img_rect, Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)), Color32::WHITE);
        painter.rect_stroke(img_rect, 0.0, Stroke::new(1.0, p.border), egui::StrokeKind::Outside);
        // "Hold to see the original": in the same place, or fitted when the edits changed its size.
        let original = self.doc.as_ref().filter(|_| self.peek).map(|d| (d.tex0.id(), d.original.dimensions()));
        if let Some((id, (ow, oh))) = original {
            let size = Vec2::new(ow as f32, oh as f32);
            let r = if (ow, oh) == (w, h) { img_rect } else { Rect::from_center_size(area.center(), size * fit_zoom(size, area.size())) };
            painter.rect_filled(area, 8.0, p.bg2);
            painter.image(checker, r, Rect::from_min_max(Pos2::ZERO, Pos2::new(r.width() / cell, r.height() / cell)), Color32::WHITE);
            painter.image(id, r, Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)), Color32::WHITE);
            painter.rect_stroke(r, 0.0, Stroke::new(1.0, p.border), egui::StrokeKind::Outside);
        }
        if original.is_some() || (self.tab == Tab::Edit && !self.adj.is_identity()) {
            let text = if adjusted.is_some() && original.is_none() { t("Xem trước — chưa áp dụng") } else { t("Ảnh gốc") };
            let font = egui::FontId::proportional(11.5);
            let galley = painter.layout_no_wrap(text.to_string(), font, Color32::WHITE);
            let r = Rect::from_min_size(area.min + Vec2::new(10.0, 10.0), galley.size() + Vec2::new(16.0, 8.0));
            painter.rect_filled(r, 6.0, Color32::from_black_alpha(160));
            painter.galley(r.min + Vec2::new(8.0, 4.0), galley, Color32::WHITE);
        }
        // A primary drag in crop mode draws the crop rectangle.
        if crop_mode && resp.drag_started_by(egui::PointerButton::Primary) {
            self.crop_anchor = ui.input(|i| i.pointer.press_origin());
        }
        if let Some(a) = self.crop_anchor {
            if resp.dragged_by(egui::PointerButton::Primary) {
                if let Some((b, c)) = resp.interact_pointer_pos().and_then(|b| Some((b, crop_between(a, b, img_rect, w, h)?))) {
                    let edges = CropEdges { l: b.x < a.x, r: b.x >= a.x, t: b.y < a.y, b: b.y >= a.y };
                    self.crop = self.crop_ratio.map_or(c, |k| crop_with_ratio(edges, c, k, w, h));
                }
            } else {
                self.crop_anchor = None;
            }
        }
        // The crop rectangle, while the Edit tab is open.
        if self.tab == Tab::Edit && original.is_none() {
            if let Some(c) = self.crop_of(w, h) {
                let r = crop_screen(c, img_rect, z);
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
                // Handles on the corners and, when there is room, in the middle of the sides.
                let m = r.center();
                let mut at = vec![r.left_top(), r.right_top(), r.left_bottom(), r.right_bottom()];
                if r.width() >= 40.0 {
                    at.extend([Pos2::new(m.x, r.top()), Pos2::new(m.x, r.bottom())]);
                }
                if r.height() >= 40.0 {
                    at.extend([Pos2::new(r.left(), m.y), Pos2::new(r.right(), m.y)]);
                }
                for q in at {
                    painter.rect(Rect::from_center_size(q, Vec2::splat(8.0)), 2.0, Color32::WHITE, Stroke::new(1.5, p.accent), egui::StrokeKind::Inside);
                }
            }
        }
        // The pixel under the pointer, and the picker.
        self.hover = resp.hover_pos().and_then(|pos| screen_to_px(pos, img_rect, w, h)).map(|(x, y)| (x, y, doc_img.get_pixel(x, y).0));
        let over_crop = grabbed.map(|g| g.0).or_else(|| resp.hover_pos().zip(grabbable).and_then(|(q, c)| crop_edges(q, crop_screen(c, img_rect, z), CROP_REACH)));
        if let Some(e) = over_crop {
            ctx.set_cursor_icon(e.cursor());
        } else if (self.picking || crop_mode) && resp.hovered() {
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
        if hovering > 0 {
            drop_overlay(ui, p, area, self.tab == Tab::Batch || hovering > 1);
        }
        // Status line.
        let status = Rect::from_min_max(Pos2::new(full.left(), area.bottom()), full.max);
        ui.scope_builder(egui::UiBuilder::new().max_rect(status.shrink2(Vec2::new(4.0, 0.0))), |ui| {
            ui.horizontal_centered(|ui| {
                ui.spacing_mut().item_spacing.x = 10.0;
                let fg = p.fg2;
                // What is running: here, so the toolbar never changes its height.
                if let Some(b) = &self.busy {
                    ui.add(egui::Spinner::new().size(14.0).color(p.accent));
                    ui.label(RichText::new(b.as_str()).size(12.0).color(fg));
                }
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
            // Six named tabs do not fit 310 px in one row: they take two rows of three there.
            let items = [
                (Tab::Info, "info", t("Thông tin")),
                (Tab::Edit, "sliders", t("Sửa")),
                (Tab::Export, "download", t("Xuất")),
                (Tab::Base64, "code", "Base64"),
                (Tab::Svg, "image", "SVG"),
                (Tab::Batch, "list", t("Hàng loạt")),
            ];
            let words = icon_tabs(ui, p, &mut tab, &items);
            self.tab = tab;
            if !words {
                if let Some((_, _, name)) = items.iter().find(|i| i.0 == self.tab) {
                    ui.add_space(6.0);
                    ui.label(RichText::new(*name).size(13.0).font(egui::FontId::new(13.0, crate::theme::semibold())).color(p.fg));
                }
            }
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
                    Tab::Batch => self.batch_tab(ui, p),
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
        // One label column for both lists; a value gets the rest.
        let fixed = [t("Tên"), t("Định dạng"), t("Kích thước"), t("Hiện tại"), t("Dung lượng tệp"), t("Kiểu màu"), t("Trong suốt"), t("Hồ sơ màu"), t("Hướng EXIF")];
        let body = egui::TextStyle::Body.resolve(ui.style());
        let label_w = fixed.into_iter().chain(info.meta.iter().map(|m| m.0)).map(|s| ui.fonts_mut(|f| f.layout_no_wrap(s.to_string(), body.clone(), p.fg).size().x)).fold(0.0, f32::max).ceil();
        let val_w = (ui.available_width() - label_w - 14.0).max(80.0);
        egui::Grid::new("tb-image-info").num_columns(2).min_col_width(label_w).min_row_height(20.0).spacing([12.0, 8.0]).show(ui, |ui| {
            let row = |ui: &mut egui::Ui, k: &str, v: String| {
                ui.label(RichText::new(k).color(p.fg2));
                // A long file name is cut to the panel, in full on hover.
                let short = kit::elide(ui, &v, val_w, 13.0);
                let r = ui.label(RichText::new(&short).color(p.fg));
                if short != v {
                    r.on_hover_text(&v);
                }
                ui.end_row();
            };
            row(ui, t("Tên"), if info.name.is_empty() { "—".into() } else { info.name.clone() });
            row(ui, t("Định dạng"), info.format.clone());
            row(ui, t("Kích thước"), format!("{} × {} px", info.orig.0, info.orig.1));
            if edited || (w, h) != info.orig {
                row(ui, t("Hiện tại"), format!("{w} × {h} px"));
            }
            row(ui, t("Dung lượng tệp"), info.file_size.map_or_else(|| "—".into(), |n| if n < 1024 { human_size(n) } else { format!("{} ({n} B)", human_size(n)) }));
            row(ui, t("Kiểu màu"), info.color.clone());
            row(ui, t("Trong suốt"), if alpha { t("Có kênh alpha").into() } else { t("Không").into() });
            if info.gif {
                row(ui, "GIF", t("Chỉ khung hình đầu").into());
            }
            row(ui, t("Hồ sơ màu"), info.icc.as_ref().map_or_else(|| t("Không có").to_string(), |b| format!("ICC ({})", human_size(b.len() as u64))));
            ui.label(RichText::new(t("Hướng EXIF")).color(p.fg2));
            match info.orientation {
                Some(o) => {
                    ui.label(RichText::new(orientation_label(o)).color(p.fg)).on_hover_text(t("Ảnh đã được xoay / lật theo thẻ EXIF khi mở"));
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
        ui.add_space(6.0);
        heading(ui, p, t("Siêu dữ liệu EXIF"));
        if info.meta.is_empty() {
            note(ui, p, t("Ảnh không có EXIF (máy ảnh, ngày chụp, GPS…)."));
        } else {
            egui::Grid::new("tb-image-exif").num_columns(2).min_col_width(label_w).min_row_height(20.0).spacing([12.0, 6.0]).show(ui, |ui| {
                for (k, v) in &info.meta {
                    ui.label(RichText::new(*k).color(p.fg2));
                    // A grid cell never wraps: a long value (a lens name) ran past the panel.
                    let short = kit::elide(ui, v, val_w, 13.0);
                    let r = ui.add(egui::Label::new(RichText::new(&short).color(p.fg)).sense(Sense::click()));
                    let tip = if short == *v { t("Bấm để sao chép").to_string() } else { format!("{v}\n{}", t("Bấm để sao chép")) };
                    if r.on_hover_text(tip).clicked() {
                        ctx.copy_text(v.clone());
                        kit::toast(&ctx, kit::Kind::Ok, tf(format!("Đã sao chép {v}")));
                    }
                    ui.end_row();
                }
            });
            ui.horizontal_wrapped(|ui| {
                if kit::btn(ui, p, "copy", t("Sao chép tất cả")).clicked() {
                    let all: String = info.meta.iter().map(|(k, v)| format!("{k}: {v}\n")).collect();
                    ctx.copy_text(all);
                    kit::toast(&ctx, kit::Kind::Ok, t("Đã sao chép"));
                }
            });
            if info.meta.iter().any(|(k, _)| *k == "GPS") {
                note(ui, p, t("Ảnh có toạ độ GPS. Ảnh lưu lại bằng công cụ này không giữ EXIF."));
            } else {
                note(ui, p, t("Ảnh lưu lại bằng công cụ này không giữ EXIF."));
            }
        }
        self.qr_section(ui, p);
        self.swatch_list(ui, p);
    }

    /// Reads a QR code in the image with the Toolbox's own scanner.
    fn qr_section(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let ctx = ui.ctx().clone();
        ui.add_space(6.0);
        heading(ui, p, t("Mã QR trong ảnh"));
        let idle = self.busy.is_none();
        ui.horizontal_wrapped(|ui| {
            let r = ui.add_enabled(idle, |ui: &mut egui::Ui| kit::btn(ui, p, "qr", t("Tìm mã QR")));
            let r = if idle { r.on_hover_text(t("Đọc mã QR trong ảnh (ngay trên máy này)")) } else { r.on_disabled_hover_text(t("Đang bận — đợi việc hiện tại xong")) };
            if r.clicked() {
                self.find_qr(&ctx);
            }
        });
        match &self.qr {
            None => {}
            Some(None) => note(ui, p, t("Không tìm thấy mã QR đọc được. Hãy cắt sát mã hoặc dùng ảnh rõ hơn.")),
            Some(Some(text)) => {
                let shown: String = if text.chars().count() > 400 { text.chars().take(400).chain("…".chars()).collect() } else { text.clone() };
                egui::Frame::new().fill(p.bg).stroke(Stroke::new(1.0, p.border)).corner_radius(6).inner_margin(8).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.add(egui::Label::new(RichText::new(shown).monospace().size(11.5).color(p.fg)).wrap().selectable(true));
                });
                if kit::btn(ui, p, "copy", t("Sao chép nội dung")).clicked() {
                    ctx.copy_text(text.clone());
                    kit::toast(&ctx, kit::Kind::Ok, t("Đã sao chép nội dung"));
                }
            }
        }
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
        if ui.available_width() >= 540.0 {
            // A short, wide panel (narrow window): two columns, so the crop is not scrolled away.
            ui.columns(2, |c| {
                self.resize_section(&mut c[0], p);
                c[0].add_space(8.0);
                self.turn_section(&mut c[0], p);
                self.crop_section(&mut c[1], p);
            });
        } else {
            self.resize_section(ui, p);
            ui.add_space(8.0);
            ui.separator();
            self.crop_section(ui, p);
            ui.add_space(8.0);
            ui.separator();
            self.turn_section(ui, p);
        }
        ui.add_space(8.0);
        ui.separator();
        self.adjust_section(ui, p);
    }

    fn resize_section(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let Some((w, h)) = self.doc.as_ref().map(|d| d.img.dimensions()) else { return };
        let ctx = ui.ctx().clone();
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
        if ui.add_enabled(idle && changed, kit::primary(tf(format!("Đổi thành {} × {}", self.rw, self.rh)), p).min_size(Vec2::new(0.0, CTRL_H))).on_disabled_hover_text(if idle { t("Nhập kích thước khác với ảnh hiện tại") } else { t("Đang bận — đợi việc hiện tại xong") }).clicked() {
            self.edit(&ctx, Op::Resize(self.rw, self.rh, self.hq));
        }
    }

    fn crop_section(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let Some((w, h)) = self.doc.as_ref().map(|d| d.img.dimensions()) else { return };
        let ctx = ui.ctx().clone();
        let idle = self.busy.is_none();
        heading(ui, p, t("Cắt hoặc che một vùng"));
        let was = self.crop_drag;
        kit::seg(ui, p, &mut self.crop_drag, &[(false, t("Kéo để dời ảnh")), (true, t("Kéo để chọn vùng"))]);
        if self.crop_drag && !was {
            self.picking = false;
        }
        ui.add_space(2.0);
        let (mut x, mut y, mut cw, mut ch) = self.crop;
        x = x.min(w - 1);
        y = y.min(h - 1);
        ui.horizontal_wrapped(|ui| {
            num(ui, "X", &mut x, 0..=w - 1);
            num(ui, "Y", &mut y, 0..=h - 1);
        });
        // Moved against the right or bottom side the crop shrinks, and keeps its ratio.
        let cut = cw > w - x || ch > h - y;
        cw = cw.clamp(1, w - x);
        ch = ch.clamp(1, h - y);
        ui.horizontal_wrapped(|ui| {
            let wide = num(ui, "W", &mut cw, 1..=w - x);
            let tall = num(ui, "H", &mut ch, 1..=h - y);
            if let Some(k) = self.crop_ratio.filter(|_| wide || tall || cut) {
                (x, y, cw, ch) = crop_with_ratio(CropEdges { r: !tall, b: tall, ..Default::default() }, (x, y, cw, ch), k, w, h);
            }
        });
        self.crop = (x, y, cw, ch);
        ui.horizontal_wrapped(|ui| {
            if kit::btn(ui, p, "", t("Toàn ảnh")).clicked() {
                self.crop_ratio = None;
                self.crop = (0, 0, w, h);
            }
            if kit::btn(ui, p, "", t("Vuông ở giữa")).on_hover_text(t("Ô vuông lớn nhất ở giữa ảnh")).clicked() {
                self.crop_ratio = Some((1, 1));
                self.crop = center_crop(w, h, 1, 1);
            }
            let shown = self.crop_ratio.map_or_else(|| t("Tỉ lệ…").to_string(), |(a, b)| format!("{a}:{b}"));
            egui::ComboBox::from_id_salt("tb-image-crop-ratio").selected_text(shown).width(70.0).show_ui(ui, |ui| {
                if ui.selectable_label(self.crop_ratio.is_none(), t("Tự do")).on_hover_text(t("Kéo cạnh nào đổi cạnh đó")).clicked() {
                    self.crop_ratio = None;
                }
                for (rw, rh) in CROP_RATIOS {
                    if ui.selectable_label(self.crop_ratio == Some((rw, rh)), format!("{rw}:{rh}")).on_hover_text(t("Vùng lớn nhất theo tỉ lệ này; kéo cạnh vẫn giữ tỉ lệ")).clicked() {
                        self.crop_ratio = Some((rw, rh));
                        self.crop = center_crop(w, h, rw, rh);
                    }
                }
            });
        });
        ui.add_space(4.0);
        let cropping = self.crop != (0, 0, w, h);
        if ui.add_enabled(idle && cropping, kit::primary(tf(format!("Cắt {} × {}", self.crop.2, self.crop.3)), p).min_size(Vec2::new(0.0, CTRL_H))).on_hover_text("Enter").on_disabled_hover_text(if idle { t("Chọn một vùng nhỏ hơn ảnh trước") } else { t("Đang bận — đợi việc hiện tại xong") }).clicked() {
            let (x, y, cw, ch) = self.crop;
            self.edit(&ctx, Op::Crop(x, y, cw, ch));
        }
        ui.horizontal_wrapped(|ui| {
            let (x, y, cw, ch) = self.crop;
            for (icon, label, tip, op) in [
                ("eye-off", t("Che kín vùng"), t("Tô đen vùng đã chọn: chắc chắn nhất để giấu mật khẩu, số điện thoại, tên. Ảnh lưu hoặc chép sau đó không còn gì ở vùng này (Ctrl+Z để hoàn tác)"), Op::Cover(x, y, cw, ch)),
                ("droplet", t("Làm mờ ô vuông"), t("Biến vùng đã chọn thành các ô màu lớn. Chữ làm mờ đôi khi vẫn đoán lại được: thứ cần giấu thật thì dùng Che kín vùng"), Op::Pixelate(x, y, cw, ch)),
            ] {
                let r = ui.add_enabled(idle && cropping, |ui: &mut egui::Ui| kit::btn(ui, p, icon, label));
                if r.on_hover_text(tip).on_disabled_hover_text(if idle { t("Chọn một vùng nhỏ hơn ảnh trước") } else { t("Đang bận — đợi việc hiện tại xong") }).clicked() {
                    self.edit(&ctx, op);
                }
            }
        });
        ui.add_space(2.0);
        note(ui, p, t("Kéo trong vùng để dời, kéo cạnh hoặc góc để đổi cỡ; Shift + kéo để vẽ vùng mới. Enter để cắt, Esc để bỏ vùng."));
    }

    fn turn_section(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let ctx = ui.ctx().clone();
        let idle = self.busy.is_none();
        heading(ui, p, t("Xoay và lật"));
        ui.add_enabled_ui(idle, |ui| {
            ui.horizontal_wrapped(|ui| {
                for (label, tip, op) in [(t("Xoay trái"), "Shift+R", Op::RotL), (t("Xoay phải"), "R", Op::RotR), ("180°", "", Op::Rot180), (t("Lật ngang"), "", Op::FlipH), (t("Lật dọc"), "", Op::FlipV)] {
                    let r = kit::btn(ui, p, "", label);
                    let r = if tip.is_empty() { r } else { r.on_hover_text(tf(format!("Phím tắt: {tip}"))) };
                    if r.clicked() {
                        self.edit(&ctx, op);
                    }
                }
            });
        });
    }

    fn adjust_section(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let ctx = ui.ctx().clone();
        let idle = self.busy.is_none();
        heading(ui, p, t("Điều chỉnh màu"));
        let mut a = self.adj;
        ui.spacing_mut().slider_width = (ui.available_width() - 145.0).clamp(100.0, 220.0);
        egui::Grid::new("tb-image-adjust").num_columns(2).spacing([10.0, 6.0]).show(ui, |ui| {
            let gray = a.gray;
            for (label, v, on) in [(t("Độ sáng"), &mut a.brightness, true), (t("Tương phản"), &mut a.contrast, true), (t("Bão hoà"), &mut a.saturation, !gray)] {
                ui.label(RichText::new(label).color(p.fg2));
                let r = ui.add_enabled(on, egui::Slider::new(v, -100..=100));
                if r.on_hover_text(t("Nhấp đúp vào số để gõ; chuột phải để về 0")).secondary_clicked() {
                    *v = 0;
                }
                ui.end_row();
            }
        });
        ui.horizontal_wrapped(|ui| {
            ui.checkbox(&mut a.gray, t("Trắng đen"));
            ui.checkbox(&mut a.invert, t("Đảo màu"));
        });
        self.adj = a;
        let has_adj = !self.adj.is_identity();
        if has_adj {
            self.update_adjust_preview(&ctx);
        }
        ui.add_space(4.0);
        ui.horizontal_wrapped(|ui| {
            if ui.add_enabled(idle && has_adj, kit::primary(t("Áp dụng"), p).min_size(Vec2::new(0.0, CTRL_H))).on_hover_text(t("Sửa ảnh thật theo các chỉnh này (Ctrl+Z để hoàn tác)")).clicked() {
                if self.edit(&ctx, Op::Adjust(self.adj)) {
                    self.adj = Adjust::default();
                }
            }
            if ui.add_enabled(has_adj, |ui: &mut egui::Ui| kit::btn(ui, p, "refresh", t("Đặt lại"))).clicked() {
                self.adj = Adjust::default();
            }
            let peek = ui.add_enabled(has_adj, |ui: &mut egui::Ui| kit::btn(ui, p, "eye", t("Giữ để xem gốc"))).on_hover_text(t("Giữ chuột trên nút để so với ảnh gốc"));
            self.adj_peek = peek.is_pointer_button_down_on();
        });
        ui.add_space(2.0);
        note(ui, p, t("Xem trước trên bản thu nhỏ; chỉ khi bấm Áp dụng ảnh mới bị sửa."));
    }

    /// The preview texture of the current adjustments, made from a copy at most ADJ_PREVIEW px.
    fn update_adjust_preview(&mut self, ctx: &egui::Context) {
        let Some(img) = self.doc.as_ref().map(|d| d.img.clone()) else { return };
        let key = Arc::as_ptr(&img) as usize;
        if self.adj_tex.as_ref().is_some_and(|(k, a, _)| *k == key && *a == self.adj) {
            return;
        }
        // The small copy is made on the worker with every new image; never scale a big image here.
        let Some(proxy) = self.adj_proxy.as_ref().filter(|(k, _)| *k == key).map(|(_, s)| s.clone()) else { return };
        let out = apply_adjust(&proxy, self.adj);
        let ci = egui::ColorImage::from_rgba_unmultiplied([out.width() as usize, out.height() as usize], out.as_raw());
        match &mut self.adj_tex {
            Some((k, a, tex)) => {
                tex.set(ci, tex_opts());
                *k = key;
                *a = self.adj;
            }
            None => self.adj_tex = Some((key, self.adj, ctx.load_texture("tb-image-adjust", ci, tex_opts()))),
        }
        ctx.request_repaint();
    }

    fn export_tab(&mut self, ui: &mut egui::Ui, p: &Palette) {
        if !self.need_doc(ui, p) {
            return;
        }
        if ui.available_width() >= 540.0 {
            ui.columns(2, |c| {
                self.export_section(&mut c[0], p);
                self.favicon_section(&mut c[1], p);
            });
        } else {
            self.export_section(ui, p);
            ui.add_space(8.0);
            ui.separator();
            self.favicon_section(ui, p);
        }
    }

    fn export_section(&mut self, ui: &mut egui::Ui, p: &Palette) {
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
                ui.horizontal_wrapped(|ui| {
                    ui.label(t("Tối đa"));
                    ui.add_sized([84.0, CTRL_H], egui::DragValue::new(&mut self.max_kb).range(1..=100_000).speed(5.0).suffix(" KB"));
                    let idle = self.busy.is_none();
                    let r = ui.add_enabled(idle, |ui: &mut egui::Ui| kit::btn(ui, p, "search", t("Tìm chất lượng")));
                    if r.on_hover_text(t("Tìm chất lượng cao nhất mà file không vượt dung lượng này")).on_disabled_hover_text(t("Đang bận — đợi việc hiện tại xong")).clicked() {
                        self.find_quality(&ctx);
                    }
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
        if self.loses_icc(self.fmt) {
            ui.label(RichText::new(t(ICC_LOST)).size(11.5).color(kit::warn_text(p)));
        }
        ui.add_space(6.0);
        let key = self.estimate_key();
        ui.horizontal_wrapped(|ui| {
            let ok = self.busy.is_none() && (self.fmt != OutFmt::Ico || self.ico.iter().any(|b| *b));
            if ui.add_enabled(ok, egui::Button::new(t("Ước tính dung lượng")).min_size(Vec2::new(0.0, CTRL_H))).on_hover_text(t("Mã hoá thử với các thiết lập này (không ghi file)")).clicked() {
                self.estimate(&ctx, key);
            }
            match &self.estimate {
                Some((k, Ok(n))) if *k == key => {
                    let orig = self.doc.as_ref().and_then(|d| d.info.file_size);
                    let mut s = format!("≈ {}", human_size(*n));
                    if let Some(o) = orig.filter(|o| *o > 0) {
                        s.push_str(&format!("  ({:+.0}%)", (*n as f64 / o as f64 - 1.0) * 100.0));
                    }
                    ui.label(RichText::new(s).monospace().color(p.fg)).on_hover_text(t("So với file gốc"));
                }
                Some((k, Err(e))) if *k == key => {
                    ui.label(RichText::new(e).size(11.5).color(kit::RED));
                }
                _ => {}
            }
        });
        ui.add_space(8.0);
        let ok = self.busy.is_none() && (self.fmt != OutFmt::Ico || self.ico.iter().any(|b| *b));
        ui.horizontal_wrapped(|ui| {
            let why = if self.busy.is_some() { t("Đang bận — đợi việc hiện tại xong") } else { t("Chọn ít nhất một kích thước ICO") };
            if ui.add_enabled(ok, kit::primary(tf(format!("Lưu {}…", self.fmt.label())), p).min_size(Vec2::new(0.0, CTRL_H))).on_disabled_hover_text(why).clicked() {
                self.save_dialog(&ctx);
            }
            if kit::btn(ui, p, "copy", t("Sao chép ảnh")).clicked() {
                self.copy_image(&ctx);
            }
        });
        ui.add_space(2.0);
        note(ui, p, tf(format!("Tên gợi ý: {}", self.default_name(self.fmt.ext()))).as_str());
        if self.doc.as_ref().is_some_and(|d| d.info.path.is_some()) {
            note(ui, p, t("File gốc không bị ghi đè nếu bạn chưa xác nhận."));
        }
        self.saved_row(ui, p);
    }

    fn favicon_section(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let ctx = ui.ctx().clone();
        heading(ui, p, t("Bộ favicon cho web"));
        note(ui, p, t("favicon.ico (16, 32, 48), PNG 16 và 32, apple-touch-icon 180, Android 192 và 512, site.webmanifest."));
        if let Some(d) = &self.doc {
            let (w, h) = d.img.dimensions();
            if w != h {
                note(ui, p, t("Ảnh không vuông được đặt giữa nền trong suốt."));
            }
            if w.max(h) < 512 {
                ui.label(RichText::new(tf(format!("Ảnh chỉ {}px: bản 512 px sẽ bị phóng to và mờ.", w.max(h)))).size(11.5).color(kit::RED));
            }
        }
        if self.loses_icc(OutFmt::Ico) {
            note(ui, p, t(ICC_FORMATS));
        }
        ui.add_space(4.0);
        ui.horizontal_wrapped(|ui| {
            if ui.add_enabled(self.busy.is_none(), |ui: &mut egui::Ui| kit::btn(ui, p, "download", t("Lưu bộ favicon…"))).on_hover_text(t("Chọn thư mục; nếu đã có file cùng tên sẽ hỏi trước khi thay")).clicked() {
                self.favicon_dialog(&ctx);
            }
            if kit::btn(ui, p, "copy", t("Thẻ HTML")).on_hover_text(t("Sao chép các thẻ <link> để dán vào <head>")).clicked() {
                ctx.copy_text(FAVICON_HTML.to_string());
                kit::toast(&ctx, kit::Kind::Ok, t("Đã sao chép thẻ HTML"));
            }
        });
    }

    /// The last file or folder written, with a button that shows it in Explorer.
    fn saved_row(&self, ui: &mut egui::Ui, p: &Palette) {
        let Some(path) = &self.last_saved else { return };
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            crate::icons::show(ui, "ok", 14.0, kit::ok_text(p));
            let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| path.display().to_string());
            let w = ui.available_width() - 40.0;
            ui.label(RichText::new(kit::elide(ui, &name, w, 12.0)).size(12.0).color(p.fg2)).on_hover_text(path.display().to_string());
            if kit::icon_btn(ui, p, "folder", t("Mở thư mục chứa")).clicked() {
                reveal(path);
            }
        });
    }

    fn favicon_dialog(&mut self, ctx: &egui::Context) {
        if self.busy.is_some() || self.doc.is_none() {
            return;
        }
        let mut d = rfd::FileDialog::new().set_title(t("Chọn thư mục lưu favicon"));
        if let Some(dir) = self.doc.as_ref().and_then(|d| d.info.path.as_ref()).and_then(|p| p.parent()) {
            d = d.set_directory(dir);
        }
        let Some(dir) = d.pick_folder() else { return };
        let taken: Vec<String> = favicon_names().into_iter().filter(|n| dir.join(n).exists()).map(String::from).collect();
        if taken.is_empty() {
            self.write_favicons(ctx, dir);
        } else {
            // Never replace files without asking.
            self.fav_confirm = Some((dir, taken));
        }
    }

    fn write_favicons(&mut self, ctx: &egui::Context, dir: PathBuf) {
        let Some(doc) = &self.doc else { return };
        let img = doc.img.clone();
        let icc = doc.info.icc.clone();
        let name = Path::new(&doc.info.name).file_stem().map(|s| s.to_string_lossy().into_owned()).filter(|s| !s.is_empty()).unwrap_or_else(|| "App".into());
        self.spawn(ctx, t("Đang tạo favicon…"), move || Msg::Favicon(write_favicons(&img, &name, &dir, bytes_of(&icc)).map(|(n, b)| (dir, n, b))));
    }

    fn favicon_modal(&mut self, ctx: &egui::Context, p: &Palette) {
        let Some((dir, taken)) = self.fav_confirm.clone() else { return };
        let mut answer = None;
        egui::Modal::new(egui::Id::NULL.with("tb-image-favicon-over"))
            .frame(egui::Frame::new().fill(p.bg2).stroke(Stroke::new(1.0, p.border)).corner_radius(10).inner_margin(18))
            .show(ctx, |ui| {
                ui.set_max_width(440.0);
                ui.label(RichText::new(t("Thay các file đã có?")).size(15.0).strong().color(p.fg));
                ui.add_space(6.0);
                ui.label(RichText::new(dir.display().to_string()).size(12.0).color(p.fg2));
                ui.add_space(4.0);
                ui.label(RichText::new(tf(format!("{} file sẽ bị thay: {}", taken.len(), taken.join(", ")))).color(p.fg2));
                ui.label(RichText::new(t("Không thể hoàn tác.")).color(p.fg2));
                ui.add_space(12.0);
                ui.horizontal(|ui| {
                    if kit::danger_btn(ui, p, "swap", t("Thay")).clicked() {
                        answer = Some(true);
                    }
                    if kit::btn(ui, p, "", t("Huỷ")).clicked() || ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                        answer = Some(false);
                    }
                });
            });
        match answer {
            Some(true) => {
                self.fav_confirm = None;
                self.write_favicons(ctx, dir);
            }
            Some(false) => self.fav_confirm = None,
            None => {}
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
                    // The text is built only on a click: a big image's URI is many megabytes, too
                    // much to copy four times every frame.
                    for (i, label) in [t("Sao chép URI"), "Base64", "CSS", "<img>"].into_iter().enumerate() {
                        if kit::btn(ui, p, "copy", label).clicked() {
                            ctx.copy_text(uri_snippet(&self.uri, i));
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
        // A pasted URI is thousands of lines long: it scrolls, so the button under it stays in view.
        egui::ScrollArea::vertical().id_salt("tb-image-uri-in").max_height(150.0).show(ui, |ui| {
            let id = egui::Id::NULL.with("tb-image-uri-edit");
            crate::tb_encode::take_big_paste(&ctx, id, &mut self.uri_in);
            if crate::tb_encode::too_long_to_edit(&self.uri_in) {
                return crate::tb_encode::long_text(ui, p, &self.uri_in, 0.0);
            }
            ui.add(egui::TextEdit::multiline(&mut self.uri_in).id(id).font(egui::TextStyle::Monospace).desired_rows(5).desired_width(f32::INFINITY).hint_text("data:image/png;base64,iVBORw0KGgo…"));
        });
        ui.add_space(4.0);
        ui.horizontal_wrapped(|ui| {
            let ok = self.busy.is_none() && !self.uri_in.trim().is_empty();
            if ui.add_enabled(ok, kit::primary(t("Giải mã thành ảnh"), p).min_size(Vec2::new(0.0, CTRL_H))).clicked() {
                let text = self.uri_in.clone();
                self.decode_uri(&ctx, text);
            }
            if !self.uri_in.is_empty() && kit::btn(ui, p, "close", t("Xoá hết")).clicked() {
                self.uri_in.clear();
            }
        });
        ui.add_space(2.0);
        note(ui, p, t("Nhận data URI, base64 thuần, url(\"…\") của CSS hoặc thẻ <img>."));
    }

    fn svg_tab(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let ctx = ui.ctx().clone();
        heading(ui, p, t("SVG → PNG"));
        ui.horizontal_wrapped(|ui| {
            if kit::btn(ui, p, "folder", t("Mở file SVG…")).clicked() {
                if let Some(path) = rfd::FileDialog::new().set_title(t("Mở SVG")).add_filter("SVG", &["svg", "svgz"]).pick_file() {
                    // Opened through the worker: it reads, rasterises and fills this tab. What is
                    // typed here stays until then (a file that does not open used to erase it).
                    self.open_path(&ctx, path);
                }
            }
            if !self.svg_text.is_empty() && kit::btn(ui, p, "close", t("Xoá hết")).clicked() {
                self.svg_text.clear();
                self.svg_nat = None;
            }
        });
        ui.add_space(4.0);
        egui::ScrollArea::vertical().id_salt("tb-image-svg-src").max_height(180.0).show(ui, |ui| {
            let id = egui::Id::NULL.with("tb-image-svg-edit");
            if crate::tb_encode::take_big_paste(&ctx, id, &mut self.svg_text) {
                self.svg_changed = true;
            }
            if crate::tb_encode::too_long_to_edit(&self.svg_text) {
                return crate::tb_encode::long_text(ui, p, &self.svg_text, 0.0);
            }
            if ui.add(egui::TextEdit::multiline(&mut self.svg_text).id(id).font(egui::TextStyle::Monospace).desired_rows(7).desired_width(f32::INFINITY).hint_text("<svg xmlns=\"http://www.w3.org/2000/svg\" …>")).changed() {
                self.svg_changed = true;
            }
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
        ui.add_space(2.0);
        note(ui, p, t("Để 0 để dùng kích thước gốc của SVG."));
        ui.add_space(4.0);
        let ok = self.busy.is_none() && !self.svg_text.trim().is_empty();
        if ui.add_enabled(ok, kit::primary(t("Chuyển thành ảnh"), p).min_size(Vec2::new(0.0, CTRL_H))).clicked() {
            self.render_svg(&ctx);
        }
        ui.add_space(2.0);
        note(ui, p, t("Kết quả hiện ở khung xem; lưu PNG ở tab Xuất."));
    }

    /// What the size estimate depends on: the image and the export settings.
    fn estimate_key(&self) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        let img = self.doc.as_ref().map_or(0, |d| Arc::as_ptr(&d.img) as usize);
        (img, self.fmt.label(), self.quality, self.ico_selected()).hash(&mut h);
        h.finish()
    }

    fn estimate(&mut self, ctx: &egui::Context, key: u64) {
        let Some(doc) = &self.doc else { return };
        let (img, fmt, q, ico, icc) = (doc.img.clone(), self.fmt, self.quality, self.ico_selected(), doc.info.icc.clone());
        self.spawn(ctx, t("Đang ước tính…"), move || Msg::Estimate(key, encode(&img, fmt, q, &ico, bytes_of(&icc)).map(|b| b.len() as u64)));
    }

    /// Finds the best JPEG quality under `max_kb` on the worker.
    fn find_quality(&mut self, ctx: &egui::Context) {
        let Some(doc) = &self.doc else { return };
        let (img, limit, icc) = (doc.img.clone(), self.max_kb as u64 * 1024, doc.info.icc.clone());
        self.spawn(ctx, t("Đang tìm chất lượng…"), move || {
            Msg::Quality(best_quality(limit, |q| encode(&img, OutFmt::Jpeg, q, &[], bytes_of(&icc)).map(|b| b.len() as u64)))
        });
    }

    fn add_batch_files(&mut self, paths: Vec<PathBuf>) {
        for p in paths {
            if !self.batch_files.contains(&p) {
                self.batch_files.push(p);
            }
        }
    }

    fn poll_batch(&mut self, ctx: &egui::Context) {
        let Some(b) = &self.batch else { return };
        match b.rx.try_recv() {
            Ok((n, bytes, dir, errors, lost)) => {
                let stopped = b.cancel.load(Ordering::Relaxed);
                self.batch = None;
                let head = if stopped { tf(format!("Đã dừng: {n} ảnh ({}) trong {}", human_size(bytes), dir.display())) } else { tf(format!("Đã chuyển {n} ảnh ({}) vào {}", human_size(bytes), dir.display())) };
                if errors.is_empty() {
                    kit::toast(ctx, kit::Kind::Ok, head);
                } else {
                    kit::toast(ctx, kit::Kind::Error, tf(format!("{head} · {} lỗi: {}", errors.len(), errors[0])));
                }
                if lost > 0 {
                    kit::toast(ctx, kit::Kind::Info, tf(format!("{} ảnh mất hồ sơ màu (ICC) khi lưu {}: màu có thể khác ảnh gốc", lost, self.fmt.label())));
                }
                if n > 0 {
                    self.last_saved = Some(dir);
                }
                // Every failure stays listed on the batch tab (a toast shows only the first).
                self.batch_errors = errors;
            }
            Err(mpsc::TryRecvError::Empty) => ctx.request_repaint_after(std::time::Duration::from_millis(80)),
            Err(mpsc::TryRecvError::Disconnected) => self.batch = None,
        }
    }

    fn start_batch(&mut self, ctx: &egui::Context) {
        if self.batch.is_some() || self.batch_files.is_empty() {
            return;
        }
        let mut d = rfd::FileDialog::new().set_title(t("Chọn thư mục lưu ảnh"));
        if let Some(dir) = self.batch_files.first().and_then(|p| p.parent()) {
            d = d.set_directory(dir);
        }
        let Some(dir) = d.pick_folder() else { return };
        self.save_settings();
        let files = self.batch_files.clone();
        let (fmt, q, ico, max) = (self.fmt, self.quality, self.ico_selected(), self.batch_max);
        let total = files.len();
        let done = Arc::new(AtomicUsize::new(0));
        let cancel = Arc::new(AtomicBool::new(false));
        let current = Arc::new(Mutex::new(String::new()));
        let (tx, rx) = mpsc::channel();
        let (d2, c2, cur2, ctx2) = (done.clone(), cancel.clone(), current.clone(), ctx.clone());
        std::thread::spawn(move || {
            let (mut n, mut bytes, mut errors, mut lost) = (0usize, 0u64, Vec::new(), 0usize);
            for f in &files {
                if c2.load(Ordering::Relaxed) {
                    break;
                }
                let name = f.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                *cur2.lock().unwrap() = name.clone();
                ctx2.request_repaint();
                let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| convert_one(f, &dir, fmt, q, &ico, max))).unwrap_or_else(|_| Err(t("Lỗi khi xử lý ảnh").into()));
                match r {
                    Ok((b, no_icc)) => {
                        n += 1;
                        bytes += b;
                        lost += no_icc as usize;
                    }
                    Err(e) => errors.push(format!("{name}: {e}")),
                }
                d2.fetch_add(1, Ordering::Relaxed);
            }
            let _ = tx.send((n, bytes, dir, errors, lost));
            ctx2.request_repaint();
        });
        self.batch = Some(Batch { total, done, cancel, current, rx });
    }

    fn batch_tab(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let ctx = ui.ctx().clone();
        heading(ui, p, t("Chuyển đổi hàng loạt"));
        note(ui, p, t("Đổi định dạng và thu nhỏ nhiều ảnh một lúc; file gốc không bị sửa."));
        let running = self.batch.is_some();
        ui.add_enabled_ui(!running, |ui| {
            ui.horizontal_wrapped(|ui| {
                if kit::btn(ui, p, "folder", t("Thêm ảnh…")).on_hover_text(t("Chọn nhiều ảnh, hoặc kéo thả file vào đây")).clicked() {
                    if let Some(paths) = rfd::FileDialog::new().set_title(t("Chọn ảnh")).add_filter(t("Ảnh"), &IMAGE_EXTS).pick_files() {
                        self.add_batch_files(paths);
                    }
                }
                if !self.batch_files.is_empty() && kit::btn(ui, p, "close", t("Xoá danh sách")).clicked() {
                    self.batch_files.clear();
                }
            });
        });
        if self.batch_files.is_empty() {
            ui.add_space(4.0);
            note(ui, p, t("Chưa có ảnh nào. Kéo thả file vào trang khi đang ở tab này."));
        } else {
            ui.add_space(4.0);
            let mut remove = None;
            egui::Frame::new().fill(p.bg).stroke(Stroke::new(1.0, p.border)).corner_radius(6).inner_margin(6).show(ui, |ui| {
                ui.set_width(ui.available_width());
                egui::ScrollArea::vertical().id_salt("tb-image-batch-list").max_height(150.0).show(ui, |ui| {
                    for (i, f) in self.batch_files.iter().enumerate() {
                        ui.horizontal(|ui| {
                            let name = f.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                            let w = ui.available_width() - 30.0;
                            ui.label(RichText::new(kit::elide(ui, &name, w, 12.0)).size(12.0).color(p.fg)).on_hover_text(f.display().to_string());
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                if !running && kit::icon_btn(ui, p, "x", t("Bỏ khỏi danh sách")).clicked() {
                                    remove = Some(i);
                                }
                            });
                        });
                    }
                });
            });
            if let Some(i) = remove {
                self.batch_files.remove(i);
            }
            note(ui, p, tf(format!("{} ảnh", self.batch_files.len())).as_str());
        }
        ui.add_space(6.0);
        ui.add_enabled_ui(!running, |ui| {
            heading(ui, p, t("Định dạng"));
            let mut fmt = self.fmt;
            let items: Vec<(OutFmt, &str)> = OutFmt::ALL.iter().map(|f| (*f, f.label())).collect();
            kit::seg_fill(ui, p, &mut fmt, &items);
            self.fmt = fmt;
            if self.fmt == OutFmt::Jpeg {
                ui.horizontal(|ui| {
                    ui.label(t("Chất lượng"));
                    ui.add(egui::Slider::new(&mut self.quality, 1..=100));
                });
            }
            if self.fmt == OutFmt::Ico {
                // The same sizes as the Export tab (they are one setting).
                ui.label(RichText::new(t("Các kích thước trong file ICO")).color(p.fg2));
                ui.horizontal_wrapped(|ui| {
                    for (i, s) in ICO_PRESETS.iter().enumerate() {
                        ui.checkbox(&mut self.ico[i], format!("{s}"));
                    }
                });
            }
            if matches!(self.fmt, OutFmt::Bmp | OutFmt::Gif | OutFmt::Ico) {
                note(ui, p, t(ICC_FORMATS));
            }
            ui.horizontal_wrapped(|ui| {
                num(ui, t("Cạnh dài tối đa"), &mut self.batch_max, 0..=MAX_DIM);
                ui.label(RichText::new("px").color(p.fg3));
            });
            ui.horizontal_wrapped(|ui| {
                for m in [0u32, 1024, 1920, 2560] {
                    let label = if m == 0 { t("Giữ nguyên").to_string() } else { format!("{m}") };
                    if kit::btn(ui, p, "", &label).clicked() {
                        self.batch_max = m;
                    }
                }
            });
            ui.add_space(2.0);
            note(ui, p, t("0 = giữ kích thước; ảnh nhỏ hơn không bị phóng to. Trùng tên thì thêm số, không ghi đè."));
        });
        ui.add_space(6.0);
        match &self.batch {
            Some(b) => {
                let done = b.done.load(Ordering::Relaxed);
                ui.add(egui::ProgressBar::new(done as f32 / b.total.max(1) as f32).desired_height(8.0).fill(p.accent));
                let cur = b.current.lock().map(|s| s.clone()).unwrap_or_default();
                let mut stop = false;
                ui.horizontal(|ui| {
                    ui.label(RichText::new(tf(format!("{done} / {}", b.total))).monospace().size(12.0).color(p.fg2));
                    if kit::btn(ui, p, "stop", t("Dừng")).clicked() {
                        stop = true;
                    }
                });
                let w = ui.available_width();
                note(ui, p, &kit::elide(ui, &cur, w, 11.5));
                if stop {
                    b.cancel.store(true, Ordering::Relaxed);
                }
            }
            None => {
                let ok = !self.batch_files.is_empty() && (self.fmt != OutFmt::Ico || self.ico.iter().any(|b| *b));
                let label = tf(format!("Chuyển {} ảnh sang {}…", self.batch_files.len(), self.fmt.label()));
                let why = if self.batch_files.is_empty() { t("Chưa có ảnh nào trong danh sách") } else { t("Chọn ít nhất một kích thước ICO") };
                if ui.add_enabled(ok, kit::primary(label, p).min_size(Vec2::new(0.0, CTRL_H))).on_hover_text(t("Chọn thư mục đích rồi bắt đầu")).on_disabled_hover_text(why).clicked() {
                    self.start_batch(&ctx);
                }
                self.saved_row(ui, p);
            }
        }
        if self.batch.is_none() && !self.batch_errors.is_empty() {
            ui.add_space(8.0);
            ui.horizontal_wrapped(|ui| {
                crate::icons::show(ui, "alert", 14.0, kit::RED);
                ui.label(RichText::new(tf(format!("Lần chạy trước: {} file lỗi", self.batch_errors.len()))).size(12.0).color(p.fg2));
                if kit::icon_btn(ui, p, "copy", t("Sao chép danh sách lỗi")).clicked() {
                    ctx.copy_text(self.batch_errors.join("\n"));
                    kit::toast(&ctx, kit::Kind::Ok, t("Đã sao chép"));
                }
                if kit::icon_btn(ui, p, "x", t("Ẩn")).clicked() {
                    self.batch_errors.clear();
                }
            });
            egui::ScrollArea::vertical().id_salt("tb-image-batch-errors").max_height(110.0).show(ui, |ui| {
                for e in &self.batch_errors {
                    ui.add(egui::Label::new(RichText::new(e).size(11.5).color(p.fg3)).wrap());
                }
            });
        }
    }

    fn overwrite_modal(&mut self, ctx: &egui::Context, p: &Palette) {
        let Some(path) = self.confirm_over.clone() else { return };
        let (gif, exif) = self.doc.as_ref().map_or((false, false), |d| (d.info.gif, !d.info.meta.is_empty()));
        let icc = self.loses_icc(self.fmt);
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
                // What the original has and the new file will not.
                if gif {
                    ui.label(RichText::new(t("Nếu GIF gốc là ảnh động, chỉ khung hình đầu được giữ.")).color(p.fg2));
                }
                if exif {
                    ui.label(RichText::new(t("Ảnh lưu lại bằng công cụ này không giữ EXIF.")).color(p.fg2));
                }
                if icc {
                    ui.label(RichText::new(t(ICC_LOST)).color(p.fg2));
                }
                ui.add_space(12.0);
                ui.horizontal(|ui| {
                    if kit::danger_btn(ui, p, "save", t("Ghi đè")).clicked() {
                        answer = Some(true);
                    }
                    if kit::btn(ui, p, "", t("Huỷ")).clicked() || ui.input(|i| i.key_pressed(egui::Key::Escape)) {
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

/// How near an edge of the crop a press takes that edge, in points.
const CROP_REACH: f32 = 7.0;

/// The tool tabs, in order (Alt+1 … Alt+6).
const TAB_ORDER: [Tab; 6] = [Tab::Info, Tab::Edit, Tab::Export, Tab::Base64, Tab::Svg, Tab::Batch];

/// Whether a row of `n` equal cells `w` wide has room for an icon and the widest word.
pub fn tab_words_fit(w: f32, n: usize, widest_word: f32) -> bool {
    let cell = (w - 6.0) / n.max(1) as f32;
    widest_word + 15.0 + 6.0 + 8.0 <= cell
}

/// How `n` tabs sit in `w`: (rows, whether the words show). One row when every word fits, else two
/// rows, and icons alone only when even half as many do not fit.
fn tab_layout(w: f32, n: usize, widest_word: f32) -> (usize, bool) {
    if tab_words_fit(w, n, widest_word) {
        (1, true)
    } else if tab_words_fit(w, n.div_ceil(2), widest_word) {
        (2, true)
    } else {
        (1, false)
    }
}

/// Equal tabs across the width, styled like kit's segmented control: an icon and a word each, in
/// one row or two (icons only when not even two rows have room; the word, and its Alt+number,
/// show on hover). Returns whether the words are shown.
fn icon_tabs<T: PartialEq + Copy>(ui: &mut egui::Ui, p: &Palette, value: &mut T, items: &[(T, &str, &str)]) -> bool {
    let w = ui.available_width();
    let (h, inset) = (CTRL_H, 3.0);
    let font = egui::FontId::new(12.5, crate::theme::semibold());
    let measure = |s: &str| ui.fonts_mut(|f| f.layout_no_wrap(s.to_string(), font.clone(), p.fg).size().x);
    let widths: Vec<f32> = items.iter().map(|i| measure(i.2)).collect();
    let (rows, words) = tab_layout(w, items.len(), widths.iter().copied().fold(0.0, f32::max));
    let per_row = items.len().div_ceil(rows).max(1);
    let cell_w = (w - inset * 2.0) / per_row as f32;
    let cell_h = h - inset * 2.0;
    let (track, _) = ui.allocate_exact_size(Vec2::new(w, cell_h * rows as f32 + inset * 2.0), Sense::hover());
    let track_fill = if p.dark { p.bg3 } else { kit::mix(p.bg3, Color32::from_rgb(0xe6, 0xe8, 0xec), 0.6) };
    ui.painter().rect_filled(track, 9.0, track_fill);
    let cell = |i: usize| Rect::from_min_size(Pos2::new(track.left() + inset + cell_w * (i % per_row) as f32, track.top() + inset + cell_h * (i / per_row) as f32), Vec2::new(cell_w, cell_h));
    let sel = items.iter().position(|i| i.0 == *value);
    let id = ui.scope_id().with("tb-image-tabs");
    if let Some(s) = sel {
        let r = cell(s);
        let l = ui.ctx().animate_value_with_time(id.with("l"), r.left(), 0.2);
        let y = ui.ctx().animate_value_with_time(id.with("y"), r.top() - track.top(), 0.2);
        let pill = Rect::from_min_size(Pos2::new(l, track.top() + y), r.size());
        ui.painter().rect_filled(pill.translate(Vec2::new(0.0, 1.0)), 7.0, Color32::from_black_alpha(if p.dark { 60 } else { 18 }));
        ui.painter().rect_filled(pill, 7.0, if p.dark { crate::theme::bg4(p) } else { Color32::WHITE });
    }
    for (i, (v, icon, label)) in items.iter().enumerate() {
        let r = cell(i);
        let resp = ui.interact(r, id.with(i), Sense::click());
        let (hv, _) = kit::anim(ui, &resp);
        let on = sel == Some(i);
        let fg = if on { p.accent } else { kit::mix(p.fg2, p.fg, hv) };
        if words {
            // In two rows the icons of a column stand under each other.
            let widest = widths.iter().skip(i % per_row).step_by(per_row).copied().fold(0.0, f32::max);
            let x0 = r.center().x - (21.0 + widest) / 2.0;
            crate::icons::paint(ui, Rect::from_center_size(Pos2::new(x0 + 7.5, r.center().y), Vec2::splat(15.0)), icon, 15.0, fg);
            ui.painter().text(Pos2::new(x0 + 21.0, r.center().y), egui::Align2::LEFT_CENTER, *label, font.clone(), fg);
        } else {
            crate::icons::paint(ui, Rect::from_center_size(r.center(), Vec2::splat(16.0)), icon, 16.0, fg);
        }
        if resp.has_focus() {
            ui.painter().rect_stroke(r, 7.0, Stroke::new(2.0, p.accent), egui::StrokeKind::Inside);
        }
        if resp.on_hover_text(format!("{label}  (Alt+{})", i + 1)).clicked() && !on {
            *value = *v;
        }
    }
    words
}

/// Undo and redo as a matching pair of curved arrows (the icon set has none).
fn turn_btn(ui: &mut egui::Ui, p: &Palette, on: bool, redo: bool, tip: &str) -> bool {
    let r = ui.add_enabled(on, |ui: &mut egui::Ui| kit::btn(ui, p, "", "")).on_hover_text(tip).on_disabled_hover_text(tip);
    let fg = if !on {
        kit::disabled_fg(p)
    } else if r.hovered() {
        p.accent
    } else {
        p.fg2
    };
    let at = |x: f32, y: f32| r.rect.center() + Vec2::new(if redo { 12.0 - x } else { x - 12.0 }, y - 12.0) * (15.0 / 24.0);
    let mut line = vec![at(4.0, 9.0), at(14.5, 9.0)];
    line.extend((1..=10).map(|i| {
        let a = std::f32::consts::PI * i as f32 / 10.0;
        at(14.5 + 5.5 * a.sin(), 14.5 - 5.5 * a.cos())
    }));
    line.push(at(11.0, 20.0));
    let stroke = Stroke::new(1.3, fg);
    ui.painter().line(line, stroke);
    ui.painter().line(vec![at(9.0, 4.0), at(4.0, 9.0), at(9.0, 14.0)], stroke);
    r.clicked()
}

/// What a drop does: on the batch tab the files join the list, elsewhere the first one opens.
fn drop_overlay(ui: &egui::Ui, p: &Palette, r: Rect, batch: bool) {
    let painter = ui.painter_at(r);
    painter.rect(r.shrink(2.0), 10.0, kit::accent_bg(p), Stroke::new(2.0, p.accent), egui::StrokeKind::Inside);
    let text = if batch { t("Thả để thêm vào danh sách chuyển đổi") } else { t("Thả để mở ảnh") };
    painter.text(r.center(), egui::Align2::CENTER_CENTER, text, egui::FontId::proportional(16.0), p.accent);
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
    fn a_hidden_area_leaves_nothing_of_it_and_the_rest_alone() {
        let img = DynamicImage::ImageRgba8(RgbaImage::from_fn(40, 30, |x, y| image::Rgba([x as u8, y as u8, 200, 128])));
        let out = apply_op(&img, Op::Cover(10, 5, 20, 100));
        assert_eq!(out.dimensions(), (40, 30));
        for (x, y, c) in out.pixels() {
            let inside = (10..30).contains(&x) && y >= 5;
            assert_eq!(c.0, if inside { [0, 0, 0, 255] } else { [x as u8, y as u8, 200, 128] });
        }
        // Outside the picture: nothing happens. The pixel format stays.
        assert_eq!(apply_op(&img, Op::Cover(40, 0, 5, 5)).as_bytes(), img.as_bytes());
        let gray = DynamicImage::ImageLuma8(image::GrayImage::from_pixel(9, 9, image::Luma([90])));
        assert!(matches!(apply_op(&gray, Op::Cover(1, 1, 2, 2)), DynamicImage::ImageLuma8(_)));
    }

    #[test]
    fn pixelated_squares_are_flat_and_ignore_transparent_colours() {
        assert_eq!((pixel_block(200, 20), pixel_block(300, 120), pixel_block(5000, 4000)), (8, 40, 96));
        // One 8×8 square: half opaque 100, half fully transparent white.
        let img = DynamicImage::ImageRgba8(RgbaImage::from_fn(16, 8, |x, _| if x < 4 { image::Rgba([100, 100, 100, 255]) } else { image::Rgba([255, 255, 255, 0]) }));
        let out = apply_op(&img, Op::Pixelate(0, 0, 8, 8));
        for (x, _, c) in out.pixels() {
            assert_eq!(c.0, if x < 8 { [100, 100, 100, 128] } else { [255, 255, 255, 0] });
        }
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
        let png = encode(&img, OutFmt::Png, 90, &[], None).unwrap();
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
            let b = encode(&img, f, 80, &[16], None).unwrap_or_else(|e| panic!("{f:?}: {e}"));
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

    /// A little-endian EXIF chunk: IFD0 (make, model, software, Exif and GPS pointers), an Exif
    /// IFD (date, exposure, f-number, ISO, focal length) and a GPS IFD.
    fn sample_exif(big_endian: bool) -> Vec<u8> {
        let mut d: Vec<u8> = Vec::new();
        let w16 = |d: &mut Vec<u8>, v: u16| d.extend(if big_endian { v.to_be_bytes() } else { v.to_le_bytes() });
        let w32 = |d: &mut Vec<u8>, v: u32| d.extend(if big_endian { v.to_be_bytes() } else { v.to_le_bytes() });
        d.extend(if big_endian { *b"MM\0*" } else { *b"II*\0" });
        w32(&mut d, 8);
        // IFD0 at 8: 5 entries → ends at 8 + 2 + 60 + 4 = 74; data area from 74.
        let data0 = 74u32;
        w16(&mut d, 5);
        let entry = |d: &mut Vec<u8>, tag: u16, ty: u16, count: u32, val: u32| {
            w16(d, tag);
            w16(d, ty);
            w32(d, count);
            w32(d, val);
        };
        entry(&mut d, 0x010F, 2, 6, data0); // "Canon\0"
        entry(&mut d, 0x0110, 2, 12, data0 + 6); // "Canon EOS R\0"
        let sw = u32::from_le_bytes(*b"GIM\0");
        entry(&mut d, 0x0131, 2, 4, if big_endian { u32::from_be_bytes(*b"GIM\0") } else { sw });
        entry(&mut d, 0x8769, 4, 1, 100);
        entry(&mut d, 0x8825, 4, 1, 220);
        w32(&mut d, 0);
        assert_eq!(d.len(), 74);
        d.extend(b"Canon\0Canon EOS R\0");
        d.resize(100, 0);
        // Exif IFD at 100: 5 entries → data from 100 + 2 + 60 + 4 = 166.
        w16(&mut d, 5);
        entry(&mut d, 0x9003, 2, 20, 166);
        entry(&mut d, 0x829A, 5, 1, 186);
        entry(&mut d, 0x829D, 5, 1, 194);
        let iso = if big_endian { 400u32 << 16 } else { 400 };
        entry(&mut d, 0x8827, 3, 1, iso);
        entry(&mut d, 0x920A, 5, 1, 202);
        w32(&mut d, 0);
        assert_eq!(d.len(), 166);
        d.extend(b"2024:05:01 10:20:30\0");
        w32(&mut d, 1);
        w32(&mut d, 250);
        w32(&mut d, 28);
        w32(&mut d, 10);
        w32(&mut d, 35);
        w32(&mut d, 1);
        assert_eq!(d.len(), 210);
        d.resize(220, 0);
        // GPS IFD at 220: 4 entries → data from 220 + 2 + 48 + 4 = 274.
        w16(&mut d, 4);
        let s_ref = if big_endian { u32::from_be_bytes(*b"S\0\0\0") } else { u32::from_le_bytes(*b"S\0\0\0") };
        let e_ref = if big_endian { u32::from_be_bytes(*b"E\0\0\0") } else { u32::from_le_bytes(*b"E\0\0\0") };
        entry(&mut d, 1, 2, 2, s_ref);
        entry(&mut d, 2, 5, 3, 274);
        entry(&mut d, 3, 2, 2, e_ref);
        entry(&mut d, 4, 5, 3, 298);
        w32(&mut d, 0);
        assert_eq!(d.len(), 274);
        for (n, den) in [(10u32, 1u32), (30, 1), (0, 1), (106, 1), (45, 1), (36, 1)] {
            w32(&mut d, n);
            w32(&mut d, den);
        }
        d
    }

    #[test]
    fn exif_fields() {
        for be in [false, true] {
            let m = parse_exif(&sample_exif(be));
            let get = |k: &str| m.iter().find(|(a, _)| *a == k).map(|x| x.1.clone());
            assert_eq!(get(t("Máy ảnh")).as_deref(), Some("Canon EOS R"), "{m:?}");
            assert_eq!(get(t("Phần mềm")).as_deref(), Some("GIM"));
            assert_eq!(get(t("Ngày chụp")).as_deref(), Some("2024:05:01 10:20:30"));
            assert_eq!(get(t("Phơi sáng")).as_deref(), Some("1/250 s"));
            assert_eq!(get(t("Khẩu độ")).as_deref(), Some("f/2.8"));
            assert_eq!(get("ISO").as_deref(), Some("400"));
            assert_eq!(get(t("Tiêu cự")).as_deref(), Some("35 mm"));
            assert_eq!(get("GPS").as_deref(), Some("-10.500000, 106.760000"));
        }
        // With the JPEG APP1 prefix too; junk and truncation never panic.
        let mut pre = b"Exif\0\0".to_vec();
        pre.extend(sample_exif(false));
        assert!(!parse_exif(&pre).is_empty());
        assert!(parse_exif(b"nope").is_empty());
        let full = sample_exif(false);
        for cut in 0..full.len() {
            let _ = parse_exif(&full[..cut]);
        }
        assert_eq!(trim_num(2.80, 1), "2.8");
        assert_eq!(trim_num(35.0, 1), "35");
    }

    #[test]
    fn batch_sizes_and_names() {
        assert_eq!(fit_within(4000, 3000, 1920), (1920, 1440));
        assert_eq!(fit_within(3000, 4000, 1920), (1440, 1920));
        assert_eq!(fit_within(800, 600, 1920), (800, 600));
        assert_eq!(fit_within(800, 600, 0), (800, 600));
        let dir = Path::new("out");
        let taken = [dir.join("a.webp"), dir.join("a-2.webp")];
        assert_eq!(unique_out(dir, "a", "webp", |p| taken.iter().any(|t| t == p)), dir.join("a-3.webp"));
        assert_eq!(unique_out(dir, "b", "webp", |p| taken.iter().any(|t| t == p)), dir.join("b.webp"));
    }

    #[test]
    fn batch_converts_into_a_temp_folder() {
        let base = std::env::temp_dir().join(format!("devsuite-tb-image-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let src = base.join("pic.png");
        let img = DynamicImage::ImageRgba8(RgbaImage::from_pixel(300, 100, image::Rgba([10, 20, 30, 255])));
        std::fs::write(&src, encode(&img, OutFmt::Png, 90, &[], None).unwrap()).unwrap();
        let out = base.join("out");
        std::fs::create_dir_all(&out).unwrap();
        let n1 = convert_one(&src, &out, OutFmt::Jpeg, 80, &[], 150).unwrap();
        let n2 = convert_one(&src, &out, OutFmt::Jpeg, 80, &[], 150).unwrap();
        assert!(n1.0 > 0 && n2.0 > 0 && !n1.1);
        let a = image::open(out.join("pic.jpg")).unwrap();
        assert_eq!(a.dimensions(), (150, 50));
        assert!(out.join("pic-2.jpg").is_file(), "the second run never overwrites");
        assert!(convert_one(&base.join("missing.png"), &out, OutFmt::Png, 80, &[], 0).is_err());
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn adjustments() {
        let id = Adjust::default();
        assert!(id.is_identity());
        let lut = adjust_lut(&id);
        assert!(lut.iter().enumerate().all(|(i, v)| *v as usize == i));
        assert_eq!(adjust_px([10, 200, 30, 77], &id, &lut), [10, 200, 30, 77]);
        // Brightness shifts, contrast -100 flattens to mid-grey, +100 pushes to the ends.
        let b = Adjust { brightness: 20, ..id };
        assert_eq!(adjust_px([100, 0, 250, 255], &b, &adjust_lut(&b)), [151, 51, 255, 255]);
        let flat = Adjust { contrast: -100, ..id };
        assert_eq!(adjust_px([0, 90, 255, 10], &flat, &adjust_lut(&flat)), [128, 128, 128, 10]);
        let hard = Adjust { contrast: 100, ..id };
        assert_eq!(adjust_px([100, 160, 128, 255], &hard, &adjust_lut(&hard)), [0, 255, 128, 255]);
        // Grayscale gives equal channels; -100 saturation does too; invert flips; alpha stays.
        let g = Adjust { gray: true, ..id };
        let px = adjust_px([255, 0, 0, 200], &g, &adjust_lut(&g));
        assert!(px[0] == px[1] && px[1] == px[2] && px[3] == 200);
        assert_eq!(px[0], 54);
        let s = Adjust { saturation: -100, ..id };
        assert_eq!(adjust_px([255, 0, 0, 200], &s, &adjust_lut(&s)), px);
        let inv = Adjust { invert: true, ..id };
        assert_eq!(adjust_px([0, 100, 255, 5], &inv, &adjust_lut(&inv)), [255, 155, 0, 5]);
        // On a whole image, through the edit op.
        let img = DynamicImage::ImageRgba8(RgbaImage::from_pixel(3, 2, image::Rgba([10, 20, 30, 255])));
        let out = apply_op(&img, Op::Adjust(inv));
        assert_eq!(out.dimensions(), (3, 2));
        assert_eq!(out.get_pixel(2, 1).0, [245, 235, 225, 255]);
        assert_eq!(apply_adjust(&img, id).get_pixel(0, 0).0, [10, 20, 30, 255]);
    }

    #[test]
    fn favicon_pack() {
        let img = DynamicImage::ImageRgba8(RgbaImage::from_pixel(64, 40, image::Rgba([0, 120, 255, 255])));
        let files = favicon_files(&img, "My App", None).unwrap();
        let names: Vec<&str> = files.iter().map(|f| f.0.as_str()).collect();
        assert_eq!(names, favicon_names());
        for (name, bytes) in &files {
            if let Some((_, s)) = FAVICON_PNGS.iter().find(|f| f.0 == name) {
                let png = image::load_from_memory(bytes).unwrap();
                assert_eq!(png.dimensions(), (*s, *s), "{name}");
                // Padded top: transparent, except the iOS icon, which sits on white.
                let top = png.to_rgba8().get_pixel(*s / 2, 0).0;
                if name.starts_with("apple") {
                    assert_eq!(top, [255, 255, 255, 255]);
                } else {
                    assert_eq!(top[3], 0, "{name}");
                }
            }
        }
        let ico = &files[0].1;
        assert_eq!(&ico[0..6], &[0, 0, 1, 0, 3, 0]);
        let manifest: serde_json::Value = serde_json::from_slice(&files.last().unwrap().1).unwrap();
        assert_eq!(manifest["name"], "My App");
        assert_eq!(manifest["icons"][1]["sizes"], "512x512");
        for n in favicon_names() {
            assert!(n == "site.webmanifest" || FAVICON_HTML.contains(n) || n.starts_with("android"), "{n}");
        }
    }

    #[test]
    fn favicons_are_written_to_a_temp_folder() {
        let dir = std::env::temp_dir().join(format!("devsuite-tb-image-fav-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let img = DynamicImage::ImageRgba8(RgbaImage::from_pixel(32, 32, image::Rgba([1, 2, 3, 255])));
        let (n, bytes) = write_favicons(&img, "x", &dir, None).unwrap();
        assert_eq!(n, favicon_names().len());
        assert!(bytes > 0);
        assert!(favicon_names().iter().all(|f| dir.join(f).is_file()));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn tab_labels_fit_only_when_wide() {
        // The side panel (310 px less padding) is too narrow for six words; a wide one is not.
        assert!(!tab_words_fit(288.0, 6, 60.0));
        assert!(tab_words_fit(700.0, 6, 60.0));
        assert_eq!(TAB_ORDER.len(), 6);
        // In the side panel the names stay, in two rows of three.
        assert_eq!(tab_layout(288.0, 6, 60.0), (2, true));
        assert_eq!(tab_layout(700.0, 6, 60.0), (1, true));
        assert_eq!(tab_layout(120.0, 6, 60.0), (1, false));
    }

    #[test]
    fn a_press_takes_the_crop_or_its_edge() {
        let r = Rect::from_min_size(Pos2::new(100.0, 100.0), Vec2::new(200.0, 100.0));
        let e = |l, t, r, b| Some(CropEdges { l, t, r, b });
        assert_eq!(crop_edges(Pos2::new(200.0, 150.0), r, 7.0), e(false, false, false, false));
        assert_eq!(crop_edges(Pos2::new(97.0, 150.0), r, 7.0), e(true, false, false, false));
        assert_eq!(crop_edges(Pos2::new(302.0, 198.0), r, 7.0), e(false, false, true, true));
        assert_eq!(crop_edges(Pos2::new(80.0, 150.0), r, 7.0), None);
        // Both sides in reach on a tiny crop: only the nearer one.
        let tiny = Rect::from_min_size(Pos2::new(0.0, 0.0), Vec2::new(4.0, 4.0));
        assert_eq!(crop_edges(Pos2::new(3.0, 1.0), tiny, 7.0), e(false, true, true, false));
    }

    #[test]
    fn a_dragged_crop_stays_in_the_image() {
        let from = (10, 20, 30, 40);
        let all = CropEdges::default();
        assert_eq!(crop_dragged(all, from, 5, -5, 100, 100), (15, 15, 30, 40));
        assert_eq!(crop_dragged(all, from, -500, 500, 100, 100), (0, 60, 30, 40));
        let left = CropEdges { l: true, ..all };
        assert_eq!(crop_dragged(left, from, -4, 99, 100, 100), (6, 20, 34, 40));
        // An edge never crosses the one facing it, nor leaves the image.
        assert_eq!(crop_dragged(left, from, 500, 0, 100, 100), (39, 20, 1, 40));
        let corner = CropEdges { r: true, b: true, ..all };
        assert_eq!(crop_dragged(corner, from, 500, -500, 100, 100), (10, 20, 90, 1));
    }

    #[test]
    fn old_settings_load_without_batch_fields() {
        let s: Saved = serde_json::from_str("{\"fmt\":\"Png\",\"quality\":80,\"ico\":[16],\"keep\":true,\"hq\":false}").unwrap();
        assert_eq!(s.batch_max, 0);
    }

    #[test]
    fn undo_keeps_the_count_and_memory_limits() {
        // Under both limits: nothing dropped.
        assert_eq!(undo_overflow(&[10, 10, 10], 8, 100), 0);
        // Over the count: the oldest go.
        assert_eq!(undo_overflow(&[1; 10], 8, 100), 2);
        // Over the memory: oldest first, until it fits.
        assert_eq!(undo_overflow(&[50, 50, 50], 8, 100), 1);
        // One step bigger than the budget is still kept (the newest).
        assert_eq!(undo_overflow(&[500, 900], 8, 100), 1);
        assert_eq!(undo_overflow(&[], 8, 100), 0);
        // The stack helper applies it.
        let mut stack = Vec::new();
        for _ in 0..12 {
            push_step(&mut stack, Arc::new(DynamicImage::new_rgba8(4, 4)));
        }
        assert_eq!(stack.len(), UNDO_MAX);
    }

    #[test]
    fn atomic_write_replaces_and_leaves_no_temp_file() {
        let dir = std::env::temp_dir().join(format!("devsuite-tb-image-atomic-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("a.png");
        write_bytes_atomic(&f, b"one").unwrap();
        write_bytes_atomic(&f, b"two!").unwrap();
        assert_eq!(std::fs::read(&f).unwrap(), b"two!");
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
        // A folder that does not exist: an error, nothing written.
        assert!(write_bytes_atomic(&dir.join("missing").join("b.png"), b"x").is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn huge_svg_opens_scaled_down_and_the_preview_copy_is_small() {
        let svg = br##"<svg xmlns="http://www.w3.org/2000/svg" width="40000" height="20000"><rect width="40000" height="20000" fill="#00ff00"/></svg>"##;
        let (img, nat) = rasterise_svg(svg, 0, 0, None).unwrap();
        assert_eq!(nat, (40000.0, 20000.0));
        assert_eq!(img.dimensions(), (SVG_AUTO_MAX, SVG_AUTO_MAX / 2));
        let proxy = adjust_proxy(&img);
        assert!(proxy.width().max(proxy.height()) <= ADJ_PREVIEW);
        let small = DynamicImage::new_rgba8(10, 5);
        assert_eq!(adjust_proxy(&small).dimensions(), (10, 5));
    }
}

#[cfg(test)]
mod limit_tests {
    use super::*;

    #[test]
    fn empty_and_oversized_files_are_refused_before_reading() {
        assert!(file_size_problem(0).is_some());
        assert!(file_size_problem(1).is_none());
        assert!(file_size_problem(MAX_FILE_BYTES).is_none());
        assert!(file_size_problem(MAX_FILE_BYTES + 1).is_some());
        let dir = std::env::temp_dir().join(format!("devsuite-tbimg-limit-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let empty = dir.join("empty.png");
        std::fs::write(&empty, b"").unwrap();
        assert!(read_image_file(&empty).is_err());
        assert!(read_image_file(&dir.join("missing.png")).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn decode_refuses_bombs_and_garbage_with_a_message() {
        assert!(too_big_to_decode((100_000, 100_000), 100_000 * 100_000 * 4).is_some());
        assert!(too_big_to_decode((1000, 1000), 4_000_000).is_none());
        assert!(decode_image(b"").is_err());
        assert!(decode_image(b"definitely not an image").is_err());
        // A PNG cut short is reported, not a panic.
        let mut png = Vec::new();
        DynamicImage::new_rgb8(64, 64).write_to(&mut Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
        assert_eq!(decode_image(&png).unwrap().dimensions(), (64, 64));
        assert!(decode_image(&png[..png.len() / 2]).is_err());
    }

    #[test]
    fn svgs_are_scanned_at_a_readable_size_on_white() {
        assert_eq!(svg_scan_size((100.0, 50.0)), (800, 400));
        assert_eq!(svg_scan_size((1000.0, 1000.0)), (1000, 1000));
        assert_eq!(svg_scan_size((10_000.0, 5000.0)), (2000, 1000));
        assert_eq!(svg_scan_size((0.0, 0.0)), (800, 800));
        assert_eq!(svg_scan_size((f32::NAN, 3.0)), (800, 800));
        let svg = br##"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><rect x="5" width="5" height="10" fill="#000"/></svg>"##;
        let img = decode_picture(svg, "code.svg").unwrap().to_rgba8();
        assert_eq!(img.dimensions(), (800, 800));
        // The empty half is white, not transparent black.
        assert_eq!(img.get_pixel(10, 400).0, [255, 255, 255, 255]);
        assert_eq!(img.get_pixel(790, 400).0[..3], [0, 0, 0]);
        assert!(decode_picture(b"<svg", "bad.svg").is_err());
        assert!(decode_picture(b"", "empty.svg").is_err());
    }

    #[test]
    fn svg_text_is_unpacked_up_to_a_limit() {
        let svg = "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"4\" height=\"4\"/>";
        assert_eq!(&*svg_xml(svg.as_bytes(), 10).unwrap(), svg.as_bytes());
        // Bytes that only look like gzip are an error.
        assert!(svg_xml(&[0x1f, 0x8b, b'x'], 100).is_err());
    }
}

#[cfg(test)]
mod pass9_tests {
    use super::*;

    #[test]
    fn drag_crop_is_held_inside_the_image() {
        // A 100×50 image drawn at 2× in a 200×100 rect at (10, 10).
        let r = Rect::from_min_size(Pos2::new(10.0, 10.0), Vec2::new(200.0, 100.0));
        assert_eq!(crop_between(Pos2::new(30.0, 30.0), Pos2::new(70.0, 50.0), r, 100, 50), Some((10, 10, 20, 10)));
        // Backwards and past the edges.
        assert_eq!(crop_between(Pos2::new(500.0, 500.0), Pos2::new(-50.0, -50.0), r, 100, 50), Some((0, 0, 100, 50)));
        // A click without movement is still 1×1, even at the far edge.
        assert_eq!(crop_between(Pos2::new(210.0, 110.0), Pos2::new(210.0, 110.0), r, 100, 50), Some((99, 49, 1, 1)));
        assert_eq!(crop_between(Pos2::ZERO, Pos2::ZERO, Rect::NOTHING, 100, 50), None);
        assert_eq!(crop_between(Pos2::ZERO, Pos2::ZERO, r, 0, 50), None);
    }

    #[test]
    fn centred_crops_keep_the_ratio() {
        assert_eq!(center_crop(1000, 500, 1, 1), (250, 0, 500, 500));
        assert_eq!(center_crop(1920, 1080, 16, 9), (0, 0, 1920, 1080));
        assert_eq!(center_crop(1000, 1000, 16, 9), (0, 218, 1000, 563));
        assert_eq!(center_crop(1000, 1000, 9, 16), (218, 0, 563, 1000));
        assert_eq!(center_crop(1, 1, 16, 9), (0, 0, 1, 1));
        for (rw, rh) in CROP_RATIOS {
            let (x, y, w, h) = center_crop(37, 1013, rw, rh);
            assert!(x + w <= 37 && y + h <= 1013 && w >= 1 && h >= 1);
        }
    }

    #[test]
    fn saved_names_get_the_format_extension() {
        let p = |s: &str| PathBuf::from(s);
        assert_eq!(ensure_ext(p("a/x.png"), "png", &[]), p("a/x.png"));
        assert_eq!(ensure_ext(p("a/x.PNG"), "png", &[]), p("a/x.PNG"));
        assert_eq!(ensure_ext(p("a/x"), "png", &[]), p("a/x.png"));
        assert_eq!(ensure_ext(p("a/logo.v2"), "png", &[]), p("a/logo.v2.png"));
        assert_eq!(ensure_ext(p("a/photo.png"), "jpg", &["jpeg"]), p("a/photo.png.jpg"));
        assert_eq!(ensure_ext(p("a/photo.JPEG"), "jpg", &["jpeg"]), p("a/photo.JPEG"));
        // A name that would replace a file the dialog never asked about gets a free one instead.
        let dir = std::env::temp_dir().join(format!("devsuite-tbimg-ext-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("x.png"), b"keep").unwrap();
        assert_eq!(save_target(dir.join("x"), "png", &[]), dir.join("x-2.png"));
        assert_eq!(save_target(dir.join("x.png"), "png", &[]), dir.join("x.png"));
        assert_eq!(save_target(dir.join("y"), "png", &[]), dir.join("y.png"));
        assert_eq!(std::fs::read(dir.join("x.png")).unwrap(), b"keep");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn uri_snippets() {
        let u = "data:image/png;base64,QUJD";
        assert_eq!(uri_snippet(u, 0), u);
        assert_eq!(uri_snippet(u, 1), "QUJD");
        assert_eq!(uri_snippet(u, 2), "background-image: url(\"data:image/png;base64,QUJD\");");
        assert_eq!(uri_snippet(u, 3), "<img src=\"data:image/png;base64,QUJD\" alt=\"\">");
        assert_eq!(uri_snippet("no-comma", 1), "");
    }
}

#[cfg(test)]
mod pass12_tests {
    use super::*;

    #[test]
    fn best_quality_is_the_highest_under_the_limit() {
        let mut tries = 0;
        let r = best_quality(5_000, |q| {
            tries += 1;
            Ok(q as u64 * 100)
        });
        assert_eq!(r, Ok(Some((50, 5_000))));
        assert!(tries <= 8, "{tries}");
        assert_eq!(best_quality(99, |q| Ok(q as u64 * 100)), Ok(None));
        assert_eq!(best_quality(100, |q| Ok(q as u64 * 100)), Ok(Some((1, 100))));
        assert_eq!(best_quality(u64::MAX, |q| Ok(q as u64)), Ok(Some((100, 100))));
        assert_eq!(best_quality(10, |_| Err("x".into())), Err("x".into()));
    }
}

#[cfg(test)]
mod pass10_tests {
    use super::*;

    /// `data` as a gzip file with one stored (uncompressed) deflate block.
    fn gzip_stored(data: &[u8]) -> Vec<u8> {
        let mut crc = 0xFFFF_FFFFu32;
        for &b in data {
            crc ^= b as u32;
            for _ in 0..8 {
                crc = if crc & 1 != 0 { (crc >> 1) ^ 0xEDB8_8320 } else { crc >> 1 };
            }
        }
        let n = data.len() as u16;
        let mut g = vec![0x1f, 0x8b, 8, 0, 0, 0, 0, 0, 0, 0xff, 1];
        g.extend(n.to_le_bytes());
        g.extend((!n).to_le_bytes());
        g.extend(data);
        g.extend((!crc).to_le_bytes());
        g.extend((data.len() as u32).to_le_bytes());
        g
    }

    #[test]
    fn svgz_data_uris_hold_the_svg_text() {
        let svg = br##"<svg xmlns="http://www.w3.org/2000/svg" width="4" height="2"/>"##;
        let gz = gzip_stored(svg);
        assert_eq!(&*uri_bytes(&gz, "image/svg+xml"), &svg[..]);
        // Other files, and bytes that only look like gzip, are kept as they are.
        assert_eq!(&*uri_bytes(&gz, "image/png"), &gz[..]);
        assert_eq!(&*uri_bytes(&[0x1f, 0x8b, 1], "image/svg+xml"), &[0x1f, 0x8b, 1][..]);
        assert_eq!(&*uri_bytes(svg, "image/svg+xml"), &svg[..]);
        // Past the limit it is refused, not unpacked.
        assert_eq!(&*svg_xml(&gz, svg.len()).unwrap(), &svg[..]);
        assert!(svg_xml(&gz, svg.len() - 1).is_err());
        // The SVGZ itself opens.
        assert_eq!(rasterise_svg(&gz, 0, 0, None).unwrap().0.dimensions(), (4, 2));
    }

    #[test]
    fn svg_text_uris_and_uris_inside_code() {
        let svg = "data:image/svg+xml,%3Csvg xmlns='http://www.w3.org/2000/svg'/%3E";
        let want = b"<svg xmlns='http://www.w3.org/2000/svg'/>".to_vec();
        assert_eq!(parse_data_uri(svg).unwrap(), (Some("image/svg+xml".to_string()), want.clone()));
        assert_eq!(parse_data_uri(&format!("background: url(\"{svg}\") no-repeat;")).unwrap().1, want);
        assert_eq!(parse_data_uri("<img alt=\"\" src=\"data:image/png;base64,QUJD\">").unwrap(), (Some("image/png".to_string()), b"ABC".to_vec()));
        assert_eq!(parse_data_uri("url(data:image/png;base64,QUJD)").unwrap().1, b"ABC".to_vec());
        assert_eq!(uri_inside("ảnh data: không phải"), "ảnh data: không phải");
        assert_eq!(percent_decode("100%é%4"), "100%é%4".as_bytes().to_vec());
    }

    #[test]
    fn resizing_keeps_hidden_colours_out_of_the_edges() {
        // Left half opaque red, right half transparent black.
        let img = DynamicImage::ImageRgba8(RgbaImage::from_fn(8, 8, |x, _| if x < 4 { image::Rgba([255, 0, 0, 255]) } else { image::Rgba([0, 0, 0, 0]) }));
        let out = resize_img(&img, 3, 3, FilterType::Triangle).to_rgba8();
        assert!(out.pixels().any(|c| c[3] > 0 && c[3] < 255), "the edge is half transparent");
        for c in out.pixels().filter(|c| c[3] > 8) {
            assert!(c[0] >= 250 && c[1] == 0 && c[2] == 0, "{c:?}");
        }
        assert_eq!(resize_img(&img, 3, 3, FilterType::Triangle).color(), image::ColorType::Rgba8);
    }

    #[test]
    fn pictures_too_big_to_make_are_refused() {
        // 512 MB is 134,217,728 pixels of 4 bytes: 16384 × 8192 exactly.
        assert!(too_big_to_make(16384, 8192).is_none());
        assert!(too_big_to_make(16384, 8193).is_some());
        assert!(too_big_to_make(u32::MAX, u32::MAX).is_some());
        let svg = b"<svg xmlns='http://www.w3.org/2000/svg' width='4' height='4'/>";
        assert!(rasterise_svg(svg, MAX_DIM, MAX_DIM, None).is_err());
    }

    #[test]
    fn a_locked_crop_keeps_its_ratio() {
        let e = |l, t, r, b| CropEdges { l, t, r, b };
        // The right edge leads the height; the left side stays.
        assert_eq!(crop_with_ratio(e(false, false, true, false), (10, 10, 80, 5), (16, 9), 200, 200), (10, 10, 80, 45));
        // The bottom edge leads the width.
        assert_eq!(crop_with_ratio(e(false, false, false, true), (0, 0, 7, 90), (16, 9), 200, 200), (0, 0, 160, 90));
        // The left top corner: the right bottom corner (100, 100) stays.
        assert_eq!(crop_with_ratio(e(true, true, false, false), (60, 80, 40, 20), (1, 1), 200, 200), (60, 60, 40, 40));
        // No room below: smaller, still 1:1 and inside.
        assert_eq!(crop_with_ratio(e(false, false, true, false), (0, 90, 60, 10), (1, 1), 100, 100), (0, 90, 10, 10));
        assert_eq!(crop_with_ratio(e(true, true, false, false), (0, 0, 1, 1), (9, 16), 1, 1), (0, 0, 1, 1));
    }

    #[test]
    fn a_folder_gives_its_images() {
        let dir = std::env::temp_dir().join(format!("devsuite-tb-image-folder-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("sub.png")).unwrap();
        for n in ["b.JPG", "a.png", "notes.txt"] {
            std::fs::write(dir.join(n), b"x").unwrap();
        }
        assert_eq!(images_in(&dir), vec![dir.join("a.png"), dir.join("b.JPG")]);
        assert!(images_in(&dir.join("missing")).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A profile header and a description tag: enough for what is read here.
    fn icc(space: &[u8; 4], name: &str) -> Vec<u8> {
        let mut b = vec![0u8; 128];
        b[16..20].copy_from_slice(space);
        b[36..40].copy_from_slice(b"acsp");
        b.extend(1u32.to_be_bytes());
        b.extend(b"desc");
        b.extend(144u32.to_be_bytes());
        // As version 4 profiles have it: UTF-16.
        let text: Vec<u8> = name.encode_utf16().flat_map(u16::to_be_bytes).collect();
        b.extend((text.len() as u32).to_be_bytes());
        b.extend(text);
        b
    }

    #[test]
    fn colour_profiles_go_with_the_pixels() {
        let p3 = icc(b"RGB ", "Display P3");
        let rgb = DynamicImage::ImageRgb8(image::RgbImage::from_pixel(4, 3, image::Rgb([200, 30, 40])));
        for f in [OutFmt::Png, OutFmt::Jpeg, OutFmt::WebP] {
            let b = encode(&rgb, f, 90, &[], Some(&p3)).unwrap();
            let o = decode_bytes(b, "x".into(), None).unwrap();
            assert_eq!(o.info.icc.as_deref(), Some(&p3), "{f:?}");
            assert_eq!(o.img.dimensions(), (4, 3));
            assert!(!icc_lost(Some(&p3), rgb.color(), f));
        }
        for f in [OutFmt::Bmp, OutFmt::Gif, OutFmt::Ico] {
            assert!(icc_lost(Some(&p3), rgb.color(), f), "{f:?}");
            assert!(!icc_lost(Some(&icc(b"RGB ", "sRGB IEC61966-2.1")), rgb.color(), f));
            assert!(!icc_lost(None, rgb.color(), f));
        }
        // A profile of other pixels than those written is left out: CMYK, and grey in RGB files.
        let (cmyk, grey) = (icc(b"CMYK", "Coated FOGRA39"), icc(b"GRAY", "Dot Gain 20%"));
        assert_eq!(icc_for(Some(&cmyk), rgb.color(), OutFmt::Jpeg), None);
        assert!(icc_lost(Some(&cmyk), rgb.color(), OutFmt::Png));
        assert_eq!(icc_for(Some(&grey), image::ColorType::L8, OutFmt::Png), Some(&grey[..]));
        assert_eq!(icc_for(Some(&grey), image::ColorType::L8, OutFmt::Jpeg), None);
        assert_eq!(icc_for(Some(b"junk"), rgb.color(), OutFmt::Png), None);
        assert!(!icc_is_srgb(b"junk"));
    }

    #[test]
    fn a_resize_that_needs_gigabytes_is_refused() {
        // Both ends are allowed; the copy between them (40000 × 16384 × 16 bytes) is not.
        assert!(too_big_to_make(8192, 16384).is_none());
        assert!(too_big_to_resize((40000, 4000), (8192, 16384)).is_some());
        assert!(too_big_to_resize((13000, 13000), (12870, 12870)).is_some());
        assert!(too_big_to_resize((13000, 13000), (1920, 1920)).is_none());
        assert!(too_big_to_resize((8064, 6048), (4032, 3024)).is_none());
        // Nothing is made for the same size.
        assert!(too_big_to_resize((20000, 8000), (20000, 8000)).is_none());
    }

    #[test]
    fn a_phone_photo_opens_upright() {
        // A 4×2 JPEG with "turn right" (6) in its EXIF.
        let jpg = encode(&DynamicImage::ImageRgba8(RgbaImage::new(4, 2)), OutFmt::Jpeg, 90, &[], None).unwrap();
        let mut tiff = b"Exif\0\0II*\0\x08\0\0\0\x01\0".to_vec();
        tiff.extend([0x12, 0x01, 3, 0, 1, 0, 0, 0, 6, 0, 0, 0, 0, 0, 0, 0]);
        let mut b = jpg[..2].to_vec();
        b.extend([0xff, 0xe1]);
        b.extend(((tiff.len() + 2) as u16).to_be_bytes());
        b.extend(&tiff);
        b.extend(&jpg[2..]);
        let o = decode_bytes(b, "p.jpg".into(), None).unwrap();
        assert_eq!(o.info.orientation, Some(Orientation::Rotate90));
        assert_eq!(o.img.dimensions(), (2, 4));
    }
}
