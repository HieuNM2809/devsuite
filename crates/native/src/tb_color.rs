//! Toolbox page "Màu sắc": a colour picker (HSV square, hue and alpha strips), an input that reads
//! hex / rgb() / hsl() / hsv() / oklch() / CSS names, every format with a copy button, a WCAG
//! contrast checker with the nearest passing colour, a palette generator, a colour-blindness
//! simulation of a palette, a CSS gradient builder, saved swatches (native-tb-color.json) and a
//! screen eyedropper that only reads the one pixel under the cursor.

use crate::i18n::{t, tf};
use crate::kit;
use crate::theme::Palette;
use eframe::egui::{self, pos2, vec2, Color32, Rect, RichText, Sense, Stroke, Vec2};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

// ==== model start: pure colour maths, no egui (unit-tested below) ====

/// A colour in sRGB (gamma-encoded), each channel and alpha in 0..=1.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rgba {
    pub r: f64,
    pub g: f64,
    pub b: f64,
    pub a: f64,
}

pub const WHITE: Rgba = Rgba { r: 1.0, g: 1.0, b: 1.0, a: 1.0 };
pub const BLACK: Rgba = Rgba { r: 0.0, g: 0.0, b: 0.0, a: 1.0 };

fn clamp01(x: f64) -> f64 {
    if x.is_nan() { 0.0 } else { x.clamp(0.0, 1.0) }
}

impl Rgba {
    pub fn new(r: f64, g: f64, b: f64, a: f64) -> Self {
        Rgba { r: clamp01(r), g: clamp01(g), b: clamp01(b), a: clamp01(a) }
    }
    pub fn from_u8(r: u8, g: u8, b: u8, a: u8) -> Self {
        Rgba { r: r as f64 / 255.0, g: g as f64 / 255.0, b: b as f64 / 255.0, a: a as f64 / 255.0 }
    }
    pub fn to_u8(self) -> [u8; 4] {
        let q = |x: f64| (clamp01(x) * 255.0).round() as u8;
        [q(self.r), q(self.g), q(self.b), q(self.a)]
    }
    /// The colour snapped to 8 bits per channel (what is shown and saved).
    pub fn quantized(self) -> Self {
        let [r, g, b, a] = self.to_u8();
        Rgba::from_u8(r, g, b, a)
    }
    pub fn with_alpha(self, a: f64) -> Self {
        Rgba { a: clamp01(a), ..self }
    }
    /// Source-over compositing in sRGB, as browsers blend.
    pub fn over(self, bg: Rgba) -> Rgba {
        let a = self.a + bg.a * (1.0 - self.a);
        if a <= 0.0 {
            return Rgba { r: 0.0, g: 0.0, b: 0.0, a: 0.0 };
        }
        let ch = |f: f64, b: f64| (f * self.a + b * bg.a * (1.0 - self.a)) / a;
        Rgba::new(ch(self.r, bg.r), ch(self.g, bg.g), ch(self.b, bg.b), a)
    }
}

/// HSV(A) as the picker holds it: hue in degrees 0..=360, the rest 0..=1.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Hsva {
    pub h: f64,
    pub s: f64,
    pub v: f64,
    pub a: f64,
}

impl Hsva {
    pub fn to_rgba(self) -> Rgba {
        let (r, g, b) = hsv_to_rgb(self.h, self.s, self.v);
        Rgba::new(r, g, b, self.a)
    }
    /// The HSV of `c`, keeping `prev`'s hue (and saturation) where `c` has none: greys and black.
    pub fn from_rgba(c: Rgba, prev: Option<Hsva>) -> Hsva {
        let (h, s, v) = rgb_to_hsv(c.r, c.g, c.b);
        match prev {
            Some(p) if v <= 1e-9 => Hsva { h: p.h, s: p.s, v: 0.0, a: c.a },
            Some(p) if s <= 1e-9 => Hsva { h: p.h, s: 0.0, v, a: c.a },
            _ => Hsva { h, s, v, a: c.a },
        }
    }
}

fn norm_hue(h: f64) -> f64 {
    let h = h % 360.0;
    if h < 0.0 { h + 360.0 } else { h }
}

/// The hue (degrees) of an RGB triple, 0 for greys.
fn hue_of(r: f64, g: f64, b: f64) -> f64 {
    let max = r.max(g).max(b);
    let d = max - r.min(g).min(b);
    if d <= 0.0 {
        return 0.0;
    }
    let h = if max == r {
        60.0 * (((g - b) / d) % 6.0)
    } else if max == g {
        60.0 * ((b - r) / d + 2.0)
    } else {
        60.0 * ((r - g) / d + 4.0)
    };
    norm_hue(h)
}

pub fn rgb_to_hsv(r: f64, g: f64, b: f64) -> (f64, f64, f64) {
    let max = r.max(g).max(b);
    let d = max - r.min(g).min(b);
    let s = if max <= 0.0 { 0.0 } else { d / max };
    (hue_of(r, g, b), s, max)
}

pub fn hsv_to_rgb(h: f64, s: f64, v: f64) -> (f64, f64, f64) {
    let h = norm_hue(h);
    let (s, v) = (clamp01(s), clamp01(v));
    let f = |n: f64| {
        let k = (n + h / 60.0) % 6.0;
        v - v * s * k.min(4.0 - k).clamp(0.0, 1.0)
    };
    (f(5.0), f(3.0), f(1.0))
}

pub fn rgb_to_hsl(r: f64, g: f64, b: f64) -> (f64, f64, f64) {
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let d = max - min;
    let l = (max + min) / 2.0;
    let s = if d <= 0.0 { 0.0 } else { d / (1.0 - (2.0 * l - 1.0).abs()) };
    (hue_of(r, g, b), clamp01(s), l)
}

pub fn hsl_to_rgb(h: f64, s: f64, l: f64) -> (f64, f64, f64) {
    let h = norm_hue(h);
    let (s, l) = (clamp01(s), clamp01(l));
    let a = s * l.min(1.0 - l);
    let f = |n: f64| {
        let k = (n + h / 30.0) % 12.0;
        l - a * (k - 3.0).min(9.0 - k).clamp(-1.0, 1.0)
    };
    (f(0.0), f(8.0), f(4.0))
}

fn to_linear(c: f64) -> f64 {
    if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
}

fn from_linear(c: f64) -> f64 {
    if c <= 0.0031308 { c * 12.92 } else { 1.055 * c.powf(1.0 / 2.4) - 0.055 }
}

/// sRGB to OKLab (Björn Ottosson's matrices).
pub fn rgb_to_oklab(c: Rgba) -> (f64, f64, f64) {
    linear_to_oklab((to_linear(c.r), to_linear(c.g), to_linear(c.b)))
}

/// OKLab to linear sRGB (not clamped: may be outside 0..1).
fn oklab_to_linear(l: f64, a: f64, b: f64) -> (f64, f64, f64) {
    let l_ = (l + 0.3963377774 * a + 0.2158037573 * b).powi(3);
    let m_ = (l - 0.1055613458 * a - 0.0638541728 * b).powi(3);
    let s_ = (l - 0.0894841775 * a - 1.2914855480 * b).powi(3);
    (
        4.0767416621 * l_ - 3.3077115913 * m_ + 0.2309699292 * s_,
        -1.2684380046 * l_ + 2.6097574011 * m_ - 0.3413193965 * s_,
        -0.0041960863 * l_ - 0.7034186147 * m_ + 1.7076147010 * s_,
    )
}

/// (L 0..1, C, H degrees). Greys get hue 0.
pub fn rgb_to_oklch(c: Rgba) -> (f64, f64, f64) {
    let (l, a, b) = rgb_to_oklab(c);
    let ch = (a * a + b * b).sqrt();
    let h = if ch < 1e-4 { 0.0 } else { norm_hue(b.atan2(a).to_degrees()) };
    (l, if ch < 1e-6 { 0.0 } else { ch }, h)
}

/// Linear sRGB to OKLab.
fn linear_to_oklab((r, g, b): (f64, f64, f64)) -> (f64, f64, f64) {
    let l = (0.4122214708 * r + 0.5363325363 * g + 0.0514459929 * b).cbrt();
    let m = (0.2119034982 * r + 0.6806995451 * g + 0.1073969566 * b).cbrt();
    let s = (0.0883024619 * r + 0.2817188376 * g + 0.6299787005 * b).cbrt();
    (
        0.2104542553 * l + 0.7936177850 * m - 0.0040720468 * s,
        1.9779984951 * l - 2.4285922050 * m + 0.4505937099 * s,
        0.0259040371 * l + 0.7827717662 * m - 0.8086757660 * s,
    )
}

/// OKLCH to sRGB. Colours outside sRGB keep their lightness and hue and lose chroma until they fit,
/// by the CSS Color 4 gamut-mapping algorithm: a colour whose clipped version is less than a just
/// noticeable difference (ΔEOK 0.02) away is clipped, so a colour that lies on the sRGB edge
/// (pure blue written as oklch() with rounded numbers) comes back as itself, not a greyer one.
pub fn oklch_to_rgba(l: f64, c: f64, h: f64, alpha: f64) -> Rgba {
    const JND: f64 = 0.02;
    const EPS: f64 = 0.0001;
    let l = clamp01(l);
    let c = c.max(0.0);
    let (cs, sn) = (h.to_radians().cos(), h.to_radians().sin());
    let lin = |c: f64| oklab_to_linear(l, c * cs, c * sn);
    let fits = |(r, g, b): (f64, f64, f64)| [r, g, b].iter().all(|x| (-1e-7..=1.0 + 1e-7).contains(x));
    let clip = |(r, g, b): (f64, f64, f64)| (clamp01(r), clamp01(g), clamp01(b));
    // ΔEOK of the colour with chroma `ch` and its clipped version.
    let de = |ch: f64, clipped: (f64, f64, f64)| {
        let (l2, a2, b2) = linear_to_oklab(clipped);
        ((l - l2).powi(2) + (ch * cs - a2).powi(2) + (ch * sn - b2).powi(2)).sqrt()
    };
    let out = |rgb: (f64, f64, f64)| Rgba::new(from_linear(clamp01(rgb.0)), from_linear(clamp01(rgb.1)), from_linear(clamp01(rgb.2)), alpha);
    // CSS Color 4: lightness at either end is white or black whatever the chroma.
    if l >= 1.0 {
        return WHITE.with_alpha(alpha);
    }
    if l <= 0.0 {
        return BLACK.with_alpha(alpha);
    }
    let origin = lin(c);
    if fits(origin) {
        return out(origin);
    }
    let mut clipped = clip(origin);
    if de(c, clipped) < JND {
        return out(clipped);
    }
    let (mut lo, mut hi, mut lo_in_gamut) = (0.0, c, true);
    while hi - lo > EPS {
        let mid = (lo + hi) / 2.0;
        let cur = lin(mid);
        if lo_in_gamut && fits(cur) {
            lo = mid;
            continue;
        }
        clipped = clip(cur);
        let e = de(mid, clipped);
        if e < JND {
            if JND - e < EPS {
                return out(clipped);
            }
            lo_in_gamut = false;
            lo = mid;
        } else {
            hi = mid;
        }
    }
    // Still in gamut at `lo`: that colour itself (the last clip may be of an older, wider chroma).
    if lo_in_gamut { out(lin(lo)) } else { out(clipped) }
}

/// The CSS named colours (CSS Color 4), plus their hex value.
pub const NAMES: &[(&str, u32)] = &[
    ("aliceblue", 0xf0f8ff), ("antiquewhite", 0xfaebd7), ("aqua", 0x00ffff), ("aquamarine", 0x7fffd4),
    ("azure", 0xf0ffff), ("beige", 0xf5f5dc), ("bisque", 0xffe4c4), ("black", 0x000000),
    ("blanchedalmond", 0xffebcd), ("blue", 0x0000ff), ("blueviolet", 0x8a2be2), ("brown", 0xa52a2a),
    ("burlywood", 0xdeb887), ("cadetblue", 0x5f9ea0), ("chartreuse", 0x7fff00), ("chocolate", 0xd2691e),
    ("coral", 0xff7f50), ("cornflowerblue", 0x6495ed), ("cornsilk", 0xfff8dc), ("crimson", 0xdc143c),
    ("cyan", 0x00ffff), ("darkblue", 0x00008b), ("darkcyan", 0x008b8b), ("darkgoldenrod", 0xb8860b),
    ("darkgray", 0xa9a9a9), ("darkgreen", 0x006400), ("darkgrey", 0xa9a9a9), ("darkkhaki", 0xbdb76b),
    ("darkmagenta", 0x8b008b), ("darkolivegreen", 0x556b2f), ("darkorange", 0xff8c00), ("darkorchid", 0x9932cc),
    ("darkred", 0x8b0000), ("darksalmon", 0xe9967a), ("darkseagreen", 0x8fbc8f), ("darkslateblue", 0x483d8b),
    ("darkslategray", 0x2f4f4f), ("darkslategrey", 0x2f4f4f), ("darkturquoise", 0x00ced1), ("darkviolet", 0x9400d3),
    ("deeppink", 0xff1493), ("deepskyblue", 0x00bfff), ("dimgray", 0x696969), ("dimgrey", 0x696969),
    ("dodgerblue", 0x1e90ff), ("firebrick", 0xb22222), ("floralwhite", 0xfffaf0), ("forestgreen", 0x228b22),
    ("fuchsia", 0xff00ff), ("gainsboro", 0xdcdcdc), ("ghostwhite", 0xf8f8ff), ("gold", 0xffd700),
    ("goldenrod", 0xdaa520), ("gray", 0x808080), ("green", 0x008000), ("greenyellow", 0xadff2f),
    ("grey", 0x808080), ("honeydew", 0xf0fff0), ("hotpink", 0xff69b4), ("indianred", 0xcd5c5c),
    ("indigo", 0x4b0082), ("ivory", 0xfffff0), ("khaki", 0xf0e68c), ("lavender", 0xe6e6fa),
    ("lavenderblush", 0xfff0f5), ("lawngreen", 0x7cfc00), ("lemonchiffon", 0xfffacd), ("lightblue", 0xadd8e6),
    ("lightcoral", 0xf08080), ("lightcyan", 0xe0ffff), ("lightgoldenrodyellow", 0xfafad2), ("lightgray", 0xd3d3d3),
    ("lightgreen", 0x90ee90), ("lightgrey", 0xd3d3d3), ("lightpink", 0xffb6c1), ("lightsalmon", 0xffa07a),
    ("lightseagreen", 0x20b2aa), ("lightskyblue", 0x87cefa), ("lightslategray", 0x778899), ("lightslategrey", 0x778899),
    ("lightsteelblue", 0xb0c4de), ("lightyellow", 0xffffe0), ("lime", 0x00ff00), ("limegreen", 0x32cd32),
    ("linen", 0xfaf0e6), ("magenta", 0xff00ff), ("maroon", 0x800000), ("mediumaquamarine", 0x66cdaa),
    ("mediumblue", 0x0000cd), ("mediumorchid", 0xba55d3), ("mediumpurple", 0x9370db), ("mediumseagreen", 0x3cb371),
    ("mediumslateblue", 0x7b68ee), ("mediumspringgreen", 0x00fa9a), ("mediumturquoise", 0x48d1cc), ("mediumvioletred", 0xc71585),
    ("midnightblue", 0x191970), ("mintcream", 0xf5fffa), ("mistyrose", 0xffe4e1), ("moccasin", 0xffe4b5),
    ("navajowhite", 0xffdead), ("navy", 0x000080), ("oldlace", 0xfdf5e6), ("olive", 0x808000),
    ("olivedrab", 0x6b8e23), ("orange", 0xffa500), ("orangered", 0xff4500), ("orchid", 0xda70d6),
    ("palegoldenrod", 0xeee8aa), ("palegreen", 0x98fb98), ("paleturquoise", 0xafeeee), ("palevioletred", 0xdb7093),
    ("papayawhip", 0xffefd5), ("peachpuff", 0xffdab9), ("peru", 0xcd853f), ("pink", 0xffc0cb),
    ("plum", 0xdda0dd), ("powderblue", 0xb0e0e6), ("purple", 0x800080), ("rebeccapurple", 0x663399),
    ("red", 0xff0000), ("rosybrown", 0xbc8f8f), ("royalblue", 0x4169e1), ("saddlebrown", 0x8b4513),
    ("salmon", 0xfa8072), ("sandybrown", 0xf4a460), ("seagreen", 0x2e8b57), ("seashell", 0xfff5ee),
    ("sienna", 0xa0522d), ("silver", 0xc0c0c0), ("skyblue", 0x87ceeb), ("slateblue", 0x6a5acd),
    ("slategray", 0x708090), ("slategrey", 0x708090), ("snow", 0xfffafa), ("springgreen", 0x00ff7f),
    ("steelblue", 0x4682b4), ("tan", 0xd2b48c), ("teal", 0x008080), ("thistle", 0xd8bfd8),
    ("tomato", 0xff6347), ("turquoise", 0x40e0d0), ("violet", 0xee82ee), ("wheat", 0xf5deb3),
    ("white", 0xffffff), ("whitesmoke", 0xf5f5f5), ("yellow", 0xffff00), ("yellowgreen", 0x9acd32),
];

fn from_hex24(v: u32) -> Rgba {
    Rgba::from_u8((v >> 16) as u8, (v >> 8) as u8, v as u8, 255)
}

/// The CSS name of exactly this opaque colour, if it has one (the first of aliases: "aqua", "gray").
pub fn name_of(c: Rgba) -> Option<&'static str> {
    let [r, g, b, a] = c.to_u8();
    if a != 255 {
        return None;
    }
    let v = (r as u32) << 16 | (g as u32) << 8 | b as u32;
    NAMES.iter().find(|n| n.1 == v).map(|n| n.0)
}

/// The CSS name closest to `c` by OKLab distance.
pub fn nearest_name(c: Rgba) -> &'static str {
    let (l, a, b) = rgb_to_oklab(c);
    let mut best = ("black", f64::MAX);
    for (n, v) in NAMES {
        let (l2, a2, b2) = rgb_to_oklab(from_hex24(*v));
        let d = (l - l2).powi(2) + (a - a2).powi(2) + (b - b2).powi(2);
        if d < best.1 {
            best = (n, d);
        }
    }
    best.0
}

/// The CSS names that hold what is being typed (those that start with it first), at most `max`.
/// Nothing under two letters, for anything but letters, or when only the full name is left.
pub fn name_matches(typed: &str, max: usize) -> Vec<(&'static str, Rgba)> {
    let q: String = typed.trim().to_ascii_lowercase();
    if q.len() < 2 || !q.chars().all(|c| c.is_ascii_lowercase()) {
        return Vec::new();
    }
    let mut v: Vec<_> = NAMES.iter().filter(|n| n.0.starts_with(&q)).collect();
    v.extend(NAMES.iter().filter(|n| !n.0.starts_with(&q) && n.0.contains(&q)));
    if v.len() == 1 && v[0].0 == q {
        return Vec::new();
    }
    v.into_iter().take(max).map(|n| (n.0, from_hex24(n.1))).collect()
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Unit {
    None,
    Percent,
    Deg,
    Rad,
    Grad,
    Turn,
}

fn parse_num(tok: &str) -> Option<(f64, Unit)> {
    if tok == "none" {
        return Some((0.0, Unit::None));
    }
    // "grad" before "rad": both end in "rad".
    let units = [("%", Unit::Percent), ("deg", Unit::Deg), ("grad", Unit::Grad), ("rad", Unit::Rad), ("turn", Unit::Turn)];
    let (num, unit) = units.iter().find_map(|(s, u)| tok.strip_suffix(s).map(|n| (n, *u))).unwrap_or((tok, Unit::None));
    let v: f64 = num.trim().parse().ok()?;
    v.is_finite().then_some((v, unit))
}

/// An angle in degrees: a bare number or deg / rad / grad / turn.
fn angle(tok: &str) -> Option<f64> {
    let (v, u) = parse_num(tok)?;
    Some(match u {
        Unit::None | Unit::Deg => v,
        Unit::Rad => v.to_degrees(),
        Unit::Grad => v * 0.9,
        Unit::Turn => v * 360.0,
        Unit::Percent => return None,
    })
}

/// A 0..1 fraction written as a percentage (or a bare number meaning percent, as CSS allows).
fn percent(tok: &str) -> Option<f64> {
    match parse_num(tok)? {
        (v, Unit::Percent | Unit::None) => Some(clamp01(v / 100.0)),
        _ => None,
    }
}

fn alpha(tok: Option<&str>) -> Option<f64> {
    match tok {
        None => Some(1.0),
        Some(t) => match parse_num(t)? {
            (v, Unit::Percent) => Some(clamp01(v / 100.0)),
            (v, Unit::None) => Some(clamp01(v)),
            _ => None,
        },
    }
}

fn channel(tok: &str) -> Option<f64> {
    match parse_num(tok)? {
        (v, Unit::Percent) => Some(clamp01(v / 100.0)),
        (v, Unit::None) => Some(clamp01(v / 255.0)),
        _ => None,
    }
}

/// Splits "a, b, c / d" or "a b c d" (legacy comma form with a fourth value) into three
/// arguments and the alpha.
fn split_args(inner: &str) -> Option<([&str; 3], Option<&str>)> {
    let (main, slash) = match inner.split_once('/') {
        Some((m, a)) => (m, Some(a.trim())),
        None => (inner, None),
    };
    let parts: Vec<&str> = main.split(|c: char| c == ',' || c.is_whitespace()).filter(|s| !s.is_empty()).collect();
    match (parts.len(), slash) {
        (3, s) => Some(([parts[0], parts[1], parts[2]], s.filter(|s| !s.is_empty()))),
        (4, None) => Some(([parts[0], parts[1], parts[2]], Some(parts[3]))),
        _ => None,
    }
}

fn parse_hex(h: &str) -> Option<Rgba> {
    if !h.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    let d: Vec<u8> = h.chars().map(|c| c.to_digit(16).unwrap() as u8).collect();
    let (r, g, b, a) = match d.len() {
        3 => (d[0] * 17, d[1] * 17, d[2] * 17, 255),
        4 => (d[0] * 17, d[1] * 17, d[2] * 17, d[3] * 17),
        6 => (d[0] * 16 + d[1], d[2] * 16 + d[3], d[4] * 16 + d[5], 255),
        8 => (d[0] * 16 + d[1], d[2] * 16 + d[3], d[4] * 16 + d[5], d[6] * 16 + d[7]),
        _ => return None,
    };
    Some(Rgba::from_u8(r, g, b, a))
}

/// A code after "0x": RRGGBB, or AARRGGBB with the alpha first (Android, Flutter, Compose).
fn parse_0x(h: &str) -> Option<Rgba> {
    let h = h.trim();
    match h.len() {
        6 => parse_hex(h),
        8 if h.is_ascii() => parse_hex(&format!("{}{}", &h[2..], &h[..2])),
        _ => None,
    }
}

/// Reads a colour as CSS writes it: #rgb, #rgba, #rrggbb, #rrggbbaa (the # may be left out),
/// rgb()/rgba(), hsl()/hsla(), hsv()/hsb(), oklch(), a CSS name, `transparent`, or three bare
/// numbers ("255, 128, 0") as RGB. Case and a trailing ";" do not matter. Also 0xRRGGBB,
/// 0xAARRGGBB and Color(0xAARRGGBB) as Android / Flutter / Compose write them, and GLSL
/// vec3(r, g, b) / vec4(r, g, b, a) with 0..1 channels.
pub fn parse(s: &str) -> Option<Rgba> {
    let s = s.trim().trim_end_matches([';', ',']).trim().to_ascii_lowercase();
    if s.is_empty() {
        return None;
    }
    if s == "transparent" {
        return Some(Rgba { r: 0.0, g: 0.0, b: 0.0, a: 0.0 });
    }
    if let Some((_, v)) = NAMES.iter().find(|n| n.0 == s) {
        return Some(from_hex24(*v));
    }
    if let Some(h) = s.strip_prefix('#') {
        return parse_hex(h.trim());
    }
    if let Some(h) = s.strip_prefix("0x") {
        return parse_0x(h);
    }
    if let Some(open) = s.find('(') {
        let name = s[..open].trim();
        let inner = s[open + 1..].trim_end().strip_suffix(')')?;
        // Flutter / Compose: Color(0xAARRGGBB), as code writes it ("const Color(…),").
        if name.strip_prefix("const ").unwrap_or(name).trim() == "color" {
            return parse_0x(inner.trim().strip_prefix("0x")?);
        }
        let ([x, y, z], a) = split_args(inner)?;
        let a = alpha(a)?;
        return match name {
            "rgb" | "rgba" => Some(Rgba::new(channel(x)?, channel(y)?, channel(z)?, a)),
            "vec3" | "vec4" => Some(Rgba::new(unit_channel(x)?, unit_channel(y)?, unit_channel(z)?, a)),
            "hsl" | "hsla" => {
                let (r, g, b) = hsl_to_rgb(angle(x)?, percent(y)?, percent(z)?);
                Some(Rgba::new(r, g, b, a))
            }
            "hsv" | "hsva" | "hsb" | "hsba" => {
                let (r, g, b) = hsv_to_rgb(angle(x)?, percent(y)?, percent(z)?);
                Some(Rgba::new(r, g, b, a))
            }
            "oklch" => {
                let l = match parse_num(x)? {
                    (v, Unit::Percent) => v / 100.0,
                    // A bare lightness above 1 can only mean percent.
                    (v, Unit::None) => if v > 1.0 { v / 100.0 } else { v },
                    _ => return None,
                };
                let c = match parse_num(y)? {
                    (v, Unit::Percent) => v / 100.0 * 0.4,
                    (v, Unit::None) => v,
                    _ => return None,
                };
                Some(oklch_to_rgba(l, c, angle(z)?, a))
            }
            _ => None,
        };
    }
    if let Some(c) = parse_hex(&s) {
        return Some(c);
    }
    let ([x, y, z], a) = split_args(&s)?;
    Some(Rgba::new(channel(x)?, channel(y)?, channel(z)?, alpha(a)?))
}

/// A number with at most `dp` decimals, trailing zeros dropped ("0.5", "12", never "-0").
pub fn num(x: f64, dp: usize) -> String {
    let s = format!("{:.*}", dp, x);
    let s = if s.contains('.') { s.trim_end_matches('0').trim_end_matches('.').to_string() } else { s };
    if s == "-0" { "0".into() } else { s }
}

/// A hue rounded for display: 359.96 shows as 0, not 360.
fn hue_str(h: f64) -> String {
    hue_str_dp(h, 1)
}

/// A hue with at most `dp` decimals, never "360".
fn hue_str_dp(h: f64, dp: usize) -> String {
    let s = num(norm_hue(h), dp);
    if s == "360" { "0".into() } else { s }
}

fn alpha_str(a: f64) -> String {
    num(a, 3)
}

pub fn fmt_hex(c: Rgba) -> String {
    let [r, g, b, a] = c.to_u8();
    if a == 255 { format!("#{r:02x}{g:02x}{b:02x}") } else { format!("#{r:02x}{g:02x}{b:02x}{a:02x}") }
}

/// Always eight digits (what the saved swatches keep).
pub fn fmt_hex8(c: Rgba) -> String {
    let [r, g, b, a] = c.to_u8();
    format!("#{r:02x}{g:02x}{b:02x}{a:02x}")
}

pub fn fmt_rgb(c: Rgba) -> String {
    let [r, g, b, a] = c.to_u8();
    if a == 255 { format!("rgb({r}, {g}, {b})") } else { format!("rgba({r}, {g}, {b}, {})", alpha_str(c.a)) }
}

pub fn fmt_hsl(c: Rgba) -> String {
    let q = c.quantized();
    let (h, s, l) = rgb_to_hsl(q.r, q.g, q.b);
    let body = format!("{}, {}%, {}%", hue_str(h), num(s * 100.0, 1), num(l * 100.0, 1));
    if q.a < 1.0 { format!("hsla({body}, {})", alpha_str(q.a)) } else { format!("hsl({body})") }
}

pub fn fmt_hsv(c: Rgba) -> String {
    let q = c.quantized();
    let (h, s, v) = rgb_to_hsv(q.r, q.g, q.b);
    let body = format!("{}, {}%, {}%", hue_str(h), num(s * 100.0, 1), num(v * 100.0, 1));
    if q.a < 1.0 { format!("hsva({body}, {})", alpha_str(q.a)) } else { format!("hsv({body})") }
}

pub fn fmt_oklch(c: Rgba) -> String {
    let q = c.quantized();
    let (l, ch, h) = rgb_to_oklch(q);
    let body = format!("{}% {} {}", num(l * 100.0, 2), num(ch, 5), hue_str_dp(h, 2));
    if q.a < 1.0 { format!("oklch({body} / {})", alpha_str(q.a)) } else { format!("oklch({body})") }
}

/// WCAG 2.x relative luminance of an opaque sRGB colour.
pub fn luminance(c: Rgba) -> f64 {
    let lin = |x: f64| if x <= 0.03928 { x / 12.92 } else { ((x + 0.055) / 1.055).powf(2.4) };
    0.2126 * lin(c.r) + 0.7152 * lin(c.g) + 0.0722 * lin(c.b)
}

/// WCAG contrast ratio (1..=21) of text `fg` on `bg`: a see-through background sits on white and
/// see-through text on that background, as a page would show them.
pub fn contrast(fg: Rgba, bg: Rgba) -> f64 {
    let bg = bg.over(WHITE);
    let fg = fg.over(bg);
    let (a, b) = (luminance(fg), luminance(bg));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

/// Whether white text reads better than black on `c` (a see-through `c` sits on white for both).
pub fn white_reads_better(c: Rgba) -> bool {
    contrast(WHITE, c) >= contrast(BLACK, c)
}

/// A contrast ratio for display, cut to two decimals: 4.497 rounded to "4.5" beside a failed 4.5:1.
pub fn ratio_str(x: f64) -> String {
    num((x * 100.0 + 1e-6).floor() / 100.0, 2)
}

/// APCA lightness contrast (Lc, APCA-W3 0.0.98G-4g, the candidate for WCAG 3) of text `fg` on
/// `bg`, see-through colours composited as in [`contrast`]. Positive for dark text on a light
/// background, negative for light on dark; about -108..=106, 0 when too close to tell.
pub fn apca(fg: Rgba, bg: Rgba) -> f64 {
    let bg = bg.over(WHITE);
    let fg = fg.over(bg);
    let y = |c: Rgba| {
        let y = 0.2126729 * c.r.powf(2.4) + 0.7151522 * c.g.powf(2.4) + 0.0721750 * c.b.powf(2.4);
        // Soft clamp near black.
        if y < 0.022 { y + (0.022 - y).powf(1.414) } else { y }
    };
    let (yt, yb) = (y(fg), y(bg));
    if (yb - yt).abs() < 0.0005 {
        return 0.0;
    }
    let lc = if yb > yt {
        let s = (yb.powf(0.56) - yt.powf(0.57)) * 1.14;
        if s < 0.1 { 0.0 } else { s - 0.027 }
    } else {
        let s = (yb.powf(0.65) - yt.powf(0.62)) * 1.14;
        if s > -0.1 { 0.0 } else { s + 0.027 }
    };
    lc * 100.0
}

/// What an APCA Lc (its size, either polarity) is enough for, from the APCA bronze guidelines.
pub fn apca_use(lc: f64) -> &'static str {
    match lc.abs() {
        x if x >= 90.0 => crate::i18n::t("Mọi cỡ chữ, kể cả đoạn văn dài"),
        x if x >= 75.0 => crate::i18n::t("Chữ đoạn văn (từ 18px, hoặc 14px đậm)"),
        x if x >= 60.0 => crate::i18n::t("Chữ nội dung từ 24px, hoặc 16px đậm"),
        x if x >= 45.0 => crate::i18n::t("Tiêu đề lớn (từ 36px, hoặc 24px đậm)"),
        x if x >= 30.0 => crate::i18n::t("Chữ phụ, nhãn, biểu tượng"),
        x if x >= 15.0 => crate::i18n::t("Chỉ đường viền, vật trang trí"),
        _ => crate::i18n::t("Không đủ để đọc"),
    }
}

/// Android XML: `#AARRGGBB` (alpha first), upper case.
pub fn fmt_android(c: Rgba) -> String {
    let [r, g, b, a] = c.to_u8();
    format!("#{a:02X}{r:02X}{g:02X}{b:02X}")
}

/// Flutter and Jetpack Compose: `Color(0xAARRGGBB)`.
pub fn fmt_flutter(c: Rgba) -> String {
    let [r, g, b, a] = c.to_u8();
    format!("Color(0x{a:02X}{r:02X}{g:02X}{b:02X})")
}

/// SwiftUI: `Color(red: 0.118, green: 0.565, blue: 1)`, with `opacity:` when see-through.
pub fn fmt_swiftui(c: Rgba) -> String {
    let q = c.quantized();
    let body = format!("red: {}, green: {}, blue: {}", num(q.r, 3), num(q.g, 3), num(q.b, 3));
    if q.a < 1.0 { format!("Color({body}, opacity: {})", alpha_str(q.a)) } else { format!("Color({body})") }
}

/// GLSL / shaders: `vec3(0.118, 0.565, 1.0)`, or `vec4(…)` when see-through. Channels 0..1,
/// always with a decimal point so the literal is a float in every shading language.
pub fn fmt_glsl(c: Rgba) -> String {
    let q = c.quantized();
    let f = |x: f64| {
        let s = num(x, 3);
        if s.contains('.') { s } else { format!("{s}.0") }
    };
    if q.a < 1.0 { format!("vec4({}, {}, {}, {})", f(q.r), f(q.g), f(q.b), f(q.a)) } else { format!("vec3({}, {}, {})", f(q.r), f(q.g), f(q.b)) }
}

/// A 0..1 float channel (GLSL vec3 / vec4).
fn unit_channel(tok: &str) -> Option<f64> {
    match parse_num(tok)? {
        (v, Unit::None) => Some(clamp01(v)),
        _ => None,
    }
}

/// The colour nearest to `fg` (smallest OKLCH lightness change, same hue and chroma where sRGB
/// allows) whose contrast on `bg` reaches `target`. None if `fg` already passes.
pub fn suggest(fg: Rgba, bg: Rgba, target: f64) -> Option<Rgba> {
    let bg = bg.over(WHITE);
    let base = fg.over(bg).with_alpha(1.0);
    if contrast(base, bg) >= target {
        return None;
    }
    let (l, c, h) = rgb_to_oklch(base);
    let mut best: Option<(f64, Rgba)> = None;
    for dir in [1.0f64, -1.0] {
        let mut k = 1;
        loop {
            let nl = clamp01(l + dir * k as f64 * 0.002);
            let cand = oklch_to_rgba(nl, c, h, 1.0).quantized();
            if contrast(cand, bg) >= target {
                let dl = (nl - l).abs();
                if best.is_none_or(|(d, _)| dl < d) {
                    best = Some((dl, cand));
                }
                break;
            }
            if nl <= 0.0 || nl >= 1.0 {
                break;
            }
            k += 1;
        }
    }
    best.map(|b| b.1)
}

/// Mixes `a` toward `b` by `t` in sRGB (how tints and shades are usually made).
pub fn mix(a: Rgba, b: Rgba, t: f64) -> Rgba {
    let m = |x: f64, y: f64| x + (y - x) * t;
    Rgba::new(m(a.r, b.r), m(a.g, b.g), m(a.b, b.b), m(a.a, b.a))
}

const STEPS: [f64; 6] = [0.15, 0.3, 0.45, 0.6, 0.75, 0.9];

/// Lighter versions of `c`, mixed with white (alpha kept).
pub fn tints(c: Rgba) -> Vec<Rgba> {
    STEPS.iter().map(|t| mix(c, WHITE.with_alpha(c.a), *t)).collect()
}

/// Darker versions of `c`, mixed with black (alpha kept).
pub fn shades(c: Rgba) -> Vec<Rgba> {
    STEPS.iter().map(|t| mix(c, BLACK.with_alpha(c.a), *t)).collect()
}

/// `c` with its HSL hue turned by `deg`, saturation and lightness kept.
pub fn rotate_hue(c: Rgba, deg: f64) -> Rgba {
    let (h, s, l) = rgb_to_hsl(c.r, c.g, c.b);
    let (r, g, b) = hsl_to_rgb(h + deg, s, l);
    Rgba::new(r, g, b, c.a)
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Harmony {
    Complementary,
    Split,
    Triadic,
    Analogous,
    Tetradic,
}

impl Harmony {
    pub const ALL: [Harmony; 5] = [Harmony::Complementary, Harmony::Split, Harmony::Triadic, Harmony::Analogous, Harmony::Tetradic];
    pub fn offsets(self) -> &'static [f64] {
        match self {
            Harmony::Complementary => &[0.0, 180.0],
            Harmony::Split => &[0.0, 150.0, 210.0],
            Harmony::Triadic => &[0.0, 120.0, 240.0],
            Harmony::Analogous => &[-60.0, -30.0, 0.0, 30.0, 60.0],
            Harmony::Tetradic => &[0.0, 90.0, 180.0, 270.0],
        }
    }
}

pub fn harmony(c: Rgba, kind: Harmony) -> Vec<Rgba> {
    kind.offsets().iter().map(|d| if *d == 0.0 { c } else { rotate_hue(c, *d) }).collect()
}

/// The steps of a Tailwind-style scale and how far each is mixed toward white (negative) or
/// black (positive); 500 is the colour itself.
pub const SCALE: [(u16, f64); 11] = [(50, -0.92), (100, -0.84), (200, -0.68), (300, -0.5), (400, -0.26), (500, 0.0), (600, 0.14), (700, 0.3), (800, 0.45), (900, 0.6), (950, 0.75)];

/// A 50…950 scale around `c` (alpha kept).
pub fn scale(c: Rgba) -> Vec<(u16, Rgba)> {
    SCALE
        .iter()
        .map(|&(k, t)| {
            let v = if t < 0.0 { mix(c, WHITE.with_alpha(c.a), -t) } else if t > 0.0 { mix(c, BLACK.with_alpha(c.a), t) } else { c };
            (k, v.quantized())
        })
        .collect()
}

/// A name usable in CSS custom properties and Tailwind keys ("Brand Blue!" → "brand-blue").
pub fn css_ident(name: &str) -> String {
    let mut out = String::new();
    for ch in name.trim().chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
        } else if (ch == '-' || ch == '_' || ch.is_whitespace()) && !out.is_empty() && !out.ends_with('-') {
            out.push('-');
        }
    }
    let out = out.trim_end_matches('-').to_string();
    match out.chars().next() {
        None => "color".into(),
        Some(c) if c.is_ascii_digit() => format!("c-{out}"),
        _ => out,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum ExportFmt {
    #[default]
    Css,
    Scss,
    TailwindJs,
    TailwindV4,
    Json,
}

impl ExportFmt {
    pub fn ext(self) -> &'static str {
        match self {
            ExportFmt::Css | ExportFmt::TailwindV4 => "css",
            ExportFmt::Scss => "scss",
            ExportFmt::TailwindJs => "js",
            ExportFmt::Json => "json",
        }
    }
}

/// A palette key with only safe characters.
fn css_ident_key(k: &str) -> String {
    k.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-').collect()
}

fn hex_any(c: Rgba) -> String {
    if c.to_u8()[3] == 255 {
        fmt_hex(c)
    } else {
        fmt_hex8(c)
    }
}

/// A palette as code: CSS variables, SCSS variables, a Tailwind config, a Tailwind v4 @theme
/// block, or JSON. `entries` are (key, colour), e.g. ("500", …) or ("1", …).
pub fn export_text(fmt: ExportFmt, name: &str, entries: &[(String, Rgba)]) -> String {
    let n = css_ident(name);
    let mut s = String::new();
    match fmt {
        ExportFmt::Css => {
            s.push_str(":root {\n");
            for (k, c) in entries {
                s.push_str(&format!("  --{n}-{k}: {};\n", hex_any(*c)));
            }
            s.push_str("}\n");
        }
        ExportFmt::Scss => {
            for (k, c) in entries {
                s.push_str(&format!("${n}-{k}: {};\n", hex_any(*c)));
            }
            s.push_str(&format!("\n${n}: (\n"));
            for (k, c) in entries {
                s.push_str(&format!("  \"{k}\": {},\n", hex_any(*c)));
            }
            s.push_str(");\n");
        }
        ExportFmt::TailwindJs => {
            s.push_str("/** @type {import('tailwindcss').Config} */\nmodule.exports = {\n  theme: {\n    extend: {\n      colors: {\n");
            s.push_str(&format!("        '{n}': {{\n"));
            for (k, c) in entries {
                let key = if k.chars().all(|c| c.is_ascii_digit()) { k.clone() } else { format!("'{k}'") };
                s.push_str(&format!("          {key}: '{}',\n", hex_any(*c)));
            }
            s.push_str("        },\n      },\n    },\n  },\n};\n");
        }
        ExportFmt::TailwindV4 => {
            s.push_str("@theme {\n");
            for (k, c) in entries {
                s.push_str(&format!("  --color-{n}-{k}: {};\n", hex_any(*c)));
            }
            s.push_str("}\n");
        }
        ExportFmt::Json => {
            // Written by hand to keep the steps in order (keys are identifiers or numbers).
            s.push_str(&format!("{{\n  \"{n}\": {{\n"));
            for (i, (k, c)) in entries.iter().enumerate() {
                let comma = if i + 1 < entries.len() { "," } else { "" };
                s.push_str(&format!("    \"{}\": \"{}\"{comma}\n", css_ident_key(k), hex_any(*c)));
            }
            s.push_str("  }\n}\n");
        }
    }
    s
}

// ---- colour-vision deficiency simulation ----

/// A kind of colour blindness, simulated at full strength.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cvd {
    /// No red cones (about 1 % of men).
    Protan,
    /// No green cones (the most common, about 5 % of men).
    Deutan,
    /// No blue cones (rare).
    Tritan,
    /// No colour at all: only lightness is seen.
    Achroma,
}

impl Cvd {
    pub const ALL: [Cvd; 4] = [Cvd::Protan, Cvd::Deutan, Cvd::Tritan, Cvd::Achroma];
}

/// Machado, Oliveira and Fernandes (2009), severity 1.0, applied to linear RGB.
const CVD_PROTAN: [[f64; 3]; 3] = [[0.152286, 1.052583, -0.204868], [0.114503, 0.786281, 0.099216], [-0.003882, -0.048116, 1.051998]];
const CVD_DEUTAN: [[f64; 3]; 3] = [[0.367322, 0.860646, -0.227968], [0.280085, 0.672501, 0.047413], [-0.011820, 0.042940, 0.968881]];
const CVD_TRITAN: [[f64; 3]; 3] = [[1.255528, -0.076749, -0.178779], [-0.078411, 0.930809, 0.147602], [0.004733, 0.691367, 0.303900]];

/// How `c` looks to someone with `kind` (alpha kept).
pub fn simulate(c: Rgba, kind: Cvd) -> Rgba {
    let (r, g, b) = (to_linear(c.r), to_linear(c.g), to_linear(c.b));
    let m = match kind {
        Cvd::Protan => CVD_PROTAN,
        Cvd::Deutan => CVD_DEUTAN,
        Cvd::Tritan => CVD_TRITAN,
        Cvd::Achroma => {
            let y = from_linear(clamp01(0.2126 * r + 0.7152 * g + 0.0722 * b));
            return Rgba::new(y, y, y, c.a);
        }
    };
    let ch = |row: [f64; 3]| from_linear(clamp01(row[0] * r + row[1] * g + row[2] * b));
    Rgba::new(ch(m[0]), ch(m[1]), ch(m[2]), c.a)
}

/// The OKLab distance of two colours, ×100 (about 2 is just noticeable).
pub fn delta_e(a: Rgba, b: Rgba) -> f64 {
    let (l1, a1, b1) = rgb_to_oklab(a);
    let (l2, a2, b2) = rgb_to_oklab(b);
    ((l1 - l2).powi(2) + (a1 - a2).powi(2) + (b1 - b2).powi(2)).sqrt() * 100.0
}

/// Below this OKLab distance (×100) two swatches are hard to tell apart.
pub const CONFUSABLE: f64 = 5.0;

/// The pairs (i < j) of `colors` that normal vision tells apart but `kind` does not.
pub fn confusable_pairs(colors: &[Rgba], kind: Cvd) -> Vec<(usize, usize)> {
    let sim: Vec<Rgba> = colors.iter().map(|c| simulate(c.with_alpha(1.0), kind)).collect();
    let mut out = Vec::new();
    for i in 0..colors.len() {
        for j in i + 1..colors.len() {
            if delta_e(colors[i].with_alpha(1.0), colors[j].with_alpha(1.0)) >= CONFUSABLE && delta_e(sim[i], sim[j]) < CONFUSABLE {
                out.push((i, j));
            }
        }
    }
    out
}

// ---- gradients ----

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum GradKind {
    #[default]
    Linear,
    Radial,
    Conic,
}

/// A colour stop: the colour and where it sits, 0..=100 %.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Stop {
    pub color: Rgba,
    pub pos: f64,
}

/// The stops ordered by position (ties keep their order).
pub fn sorted_stops(stops: &[Stop]) -> Vec<Stop> {
    let mut v = stops.to_vec();
    v.sort_by(|a, b| a.pos.partial_cmp(&b.pos).unwrap_or(std::cmp::Ordering::Equal));
    v
}

/// The gradient's colour at `t` (0..=100 %), mixed in premultiplied sRGB as browsers do.
pub fn grad_at(stops: &[Stop], t: f64) -> Rgba {
    grad_at_sorted(&sorted_stops(stops), t)
}

/// [`grad_at`] for stops already in position order (no copy and sort per call: the preview
/// texture asks for every one of its pixels).
fn grad_at_sorted(s: &[Stop], t: f64) -> Rgba {
    let (Some(first), Some(last)) = (s.first(), s.last()) else { return Rgba { r: 0.0, g: 0.0, b: 0.0, a: 0.0 } };
    if t <= first.pos {
        return first.color;
    }
    if t >= last.pos {
        return last.color;
    }
    for w in s.windows(2) {
        let (a, b) = (w[0], w[1]);
        if t >= a.pos && t <= b.pos {
            let span = b.pos - a.pos;
            let k = if span <= 0.0 { 1.0 } else { (t - a.pos) / span };
            let alpha = a.color.a + (b.color.a - a.color.a) * k;
            if alpha <= 0.0 {
                return Rgba { r: 0.0, g: 0.0, b: 0.0, a: 0.0 };
            }
            let ch = |x: f64, y: f64| (x * a.color.a + (y * b.color.a - x * a.color.a) * k) / alpha;
            return Rgba::new(ch(a.color.r, b.color.r), ch(a.color.g, b.color.g), ch(a.color.b, b.color.b), alpha);
        }
    }
    last.color
}

/// Where a point (x, y) of a w×h box falls along the gradient, 0..=100 %, as CSS draws it:
/// linear along `angle` (0 = upward, clockwise), radial as a circle to the farthest corner,
/// conic clockwise from `angle`.
pub fn grad_t(kind: GradKind, angle: f64, w: f64, h: f64, x: f64, y: f64) -> f64 {
    let (dx, dy) = (x - w / 2.0, y - h / 2.0);
    match kind {
        GradKind::Linear => {
            let a = angle.to_radians();
            let (sx, sy) = (a.sin(), -a.cos());
            let len = (w * a.sin()).abs() + (h * a.cos()).abs();
            if len <= 0.0 {
                return 0.0;
            }
            ((dx * sx + dy * sy) / len + 0.5) * 100.0
        }
        GradKind::Radial => {
            let r = (w * w + h * h).sqrt() / 2.0;
            if r <= 0.0 { 0.0 } else { (dx * dx + dy * dy).sqrt() / r * 100.0 }
        }
        GradKind::Conic => norm_hue(dx.atan2(-dy).to_degrees() - angle) / 360.0 * 100.0,
    }
}

/// The CSS function of a gradient ("linear-gradient(90deg, #ff0000 0%, …)").
pub fn grad_css(kind: GradKind, angle: f64, stops: &[Stop]) -> String {
    let list: Vec<String> = sorted_stops(stops).iter().map(|s| format!("{} {}%", hex_any(s.color), num(s.pos, 1))).collect();
    let list = list.join(", ");
    match kind {
        GradKind::Linear => format!("linear-gradient({}deg, {list})", num(norm_hue(angle), 1)),
        GradKind::Radial => format!("radial-gradient(circle, {list})"),
        GradKind::Conic => format!("conic-gradient(from {}deg, {list})", num(norm_hue(angle), 1)),
    }
}

/// A new stop in the middle of the widest gap, coloured as the gradient is there.
pub fn new_stop(stops: &[Stop]) -> Stop {
    let s = sorted_stops(stops);
    let mut best = (0.0, 50.0);
    // The ends count as gaps too (before the first and after the last stop).
    let mut edges: Vec<f64> = vec![0.0];
    edges.extend(s.iter().map(|x| x.pos));
    edges.push(100.0);
    for w in edges.windows(2) {
        if w[1] - w[0] > best.0 {
            best = (w[1] - w[0], (w[0] + w[1]) / 2.0);
        }
    }
    let pos = (best.1 * 2.0).round() / 2.0;
    Stop { color: grad_at(stops, pos).quantized(), pos }
}

/// The stops mirrored (0 % ↔ 100 %).
pub fn reverse_stops(stops: &mut [Stop]) {
    for s in stops.iter_mut() {
        s.pos = 100.0 - s.pos;
    }
}

/// The stops in position order, spaced evenly from 0 % to 100 %.
pub fn spread_stops(stops: &mut Vec<Stop>) {
    *stops = sorted_stops(stops);
    let n = stops.len();
    for (i, s) in stops.iter_mut().enumerate() {
        s.pos = if n <= 1 { 0.0 } else { (i as f64 * 100.0 / (n - 1) as f64 * 10.0).round() / 10.0 };
    }
}

/// Every colour written in a piece of text (CSS, SCSS, a Tailwind config, JSON, a list of hex
/// codes, Flutter or shader code): `#rgb`, `#rgba`, `#rrggbb`, `#rrggbbaa`, rgb() / hsl() / hsv() /
/// oklch(), Color(0xAARRGGBB) and vec3() / vec4(), in order, without repeats, at most `max`.
/// Names are left out (too many false hits in prose).
pub fn extract_colors(text: &str, max: usize) -> Vec<Rgba> {
    let lower = text.to_ascii_lowercase();
    let b = lower.as_bytes();
    let mut out: Vec<Rgba> = Vec::new();
    let mut i = 0;
    while i < b.len() && out.len() < max {
        let before_ok = |extra: u8| i == 0 || !(b[i - 1].is_ascii_alphanumeric() || b[i - 1] == extra || b[i - 1] == b'_');
        let mut end = None;
        if b[i] == b'#' && before_ok(b'&') {
            let mut j = i + 1;
            while j < b.len() && b[j].is_ascii_hexdigit() {
                j += 1;
            }
            let delimited = j == b.len() || !(b[j].is_ascii_alphanumeric() || b[j] == b'_');
            if delimited && matches!(j - i - 1, 3 | 4 | 6 | 8) {
                end = Some(j);
            }
        } else if b[i].is_ascii_alphabetic() && before_ok(b'-') {
            // Also Flutter / Compose Color(0x…) and GLSL vec3() / vec4(): what parse() reads.
            for f in ["rgba(", "rgb(", "hsla(", "hsl(", "hsva(", "hsv(", "hsba(", "hsb(", "oklch(", "color(", "vec3(", "vec4("] {
                if lower[i..].starts_with(f) {
                    // A ")" far away is not this call's: skip the word, keep scanning. Only the
                    // next 80 bytes are searched, so many unclosed calls in a big paste stay linear.
                    let lim = (i + 80).min(b.len());
                    end = b[i..lim].iter().position(|&c| c == b')').map(|k| i + k + 1);
                    break;
                }
            }
        }
        match end {
            Some(e) => {
                if let Some(c) = parse(&text[i..e]) {
                    let c = c.quantized();
                    if !out.iter().any(|o| o.to_u8() == c.to_u8()) {
                        out.push(c);
                    }
                }
                i = e;
            }
            None => i += 1,
        }
    }
    out
}

// ==== model end ====

// ---- persistence (native-tb-color.json) ----

const MAX_SWATCHES: usize = 64;
const MAX_PALETTES: usize = 32;

/// A named set of colours kept between runs.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
struct NamedPalette {
    name: String,
    colors: Vec<String>,
}

#[derive(Serialize, Deserialize, Default)]
struct Saved {
    #[serde(default)]
    swatches: Vec<String>,
    #[serde(default)]
    color: Option<String>,
    #[serde(default)]
    background: Option<String>,
    #[serde(default)]
    palettes: Vec<NamedPalette>,
    #[serde(default)]
    export_name: Option<String>,
    #[serde(default)]
    export_fmt: Option<ExportFmt>,
    #[serde(default)]
    gradient: Option<SavedGradient>,
}

/// The gradient builder as saved: stops are (#rrggbbaa, position %).
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
struct SavedGradient {
    kind: GradKind,
    angle: f64,
    stops: Vec<(String, f64)>,
}

fn default_stops(c: Rgba) -> Vec<Stop> {
    let s = scale(c);
    vec![Stop { color: s[3].1, pos: 0.0 }, Stop { color: s[7].1, pos: 100.0 }]
}

fn saved_path() -> PathBuf {
    devsuite_server::default_data_dir().join("native-tb-color.json")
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

fn load_saved() -> Saved {
    load_kept(&saved_path(), &KEEP_SAVED)
}

/// Saves on a thread, or on this one with `wait` (when the page goes away, so the write lands
/// before the app exits).
fn store_saved(s: &Saved, wait: bool) {
    // A screenshot run never writes the user's settings, nor is a broken file written over.
    if std::env::var_os("DEVSUITE_NATIVE_SHOT").is_some() || KEEP_SAVED.load(Ordering::Relaxed) {
        return;
    }
    if let Ok(text) = serde_json::to_string_pretty(s) {
        // One writer at a time: write_atomic's temp file is named per process, so two saves in
        // flight at once could rename each other's half-written temp file into place.
        // The lock holds the number of the newest save written, so an older save that gets the
        // lock late never overwrites a newer one.
        static WRITE: Mutex<u64> = Mutex::new(0);
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let seq = NEXT.fetch_add(1, Ordering::Relaxed) + 1;
        let write = move || {
            let mut last = WRITE.lock().unwrap_or_else(|e| e.into_inner());
            if seq > *last {
                let _ = crate::theme::write_atomic(&saved_path(), &text);
                *last = seq;
            }
        };
        if wait {
            write();
        } else {
            std::thread::spawn(write);
        }
    }
}

// ---- screen eyedropper: reads the one pixel under the cursor, nothing else ----

#[derive(Clone, Copy)]
struct Sample {
    x: i32,
    y: i32,
    rgb: [u8; 3],
}

#[cfg(windows)]
mod screen {
    use std::ffi::c_void;

    #[repr(C)]
    struct Point {
        x: i32,
        y: i32,
    }

    #[link(name = "user32")]
    extern "system" {
        fn GetCursorPos(p: *mut Point) -> i32;
        fn GetDC(hwnd: *mut c_void) -> *mut c_void;
        fn ReleaseDC(hwnd: *mut c_void, hdc: *mut c_void) -> i32;
    }

    #[link(name = "gdi32")]
    extern "system" {
        fn GetPixel(hdc: *mut c_void, x: i32, y: i32) -> u32;
    }

    /// The colour of the screen pixel under the mouse pointer (GetDC of the screen + GetPixel).
    pub fn pixel_at_cursor() -> Option<(i32, i32, [u8; 3])> {
        // SAFETY: plain Win32 calls with a valid out-pointer; the screen DC is released before return.
        unsafe {
            let mut pt = Point { x: 0, y: 0 };
            if GetCursorPos(&mut pt) == 0 {
                return None;
            }
            let dc = GetDC(std::ptr::null_mut());
            if dc.is_null() {
                return None;
            }
            let c = GetPixel(dc, pt.x, pt.y);
            ReleaseDC(std::ptr::null_mut(), dc);
            // CLR_INVALID: outside the clipping region (e.g. a secure desktop).
            if c == 0xFFFF_FFFF {
                return None;
            }
            Some((pt.x, pt.y, [(c & 0xff) as u8, ((c >> 8) & 0xff) as u8, ((c >> 16) & 0xff) as u8]))
        }
    }
}

#[cfg(not(windows))]
mod screen {
    pub fn pixel_at_cursor() -> Option<(i32, i32, [u8; 3])> {
        None
    }
}

const COUNTDOWN: Duration = Duration::from_secs(3);

/// A running eyedropper: a thread samples the pixel under the cursor every 25 ms (for the live
/// preview) until it is dropped. `hold`: picks when the button is released; else at `deadline`.
struct Dropper {
    run: Arc<AtomicBool>,
    latest: Arc<Mutex<Option<Sample>>>,
    /// When the page last drew; the sampler stops by itself once the page is no longer shown
    /// (it would otherwise keep waking the app 40 times a second).
    seen: Arc<Mutex<Instant>>,
    hold: bool,
    deadline: Option<Instant>,
}

/// How long the eyedropper keeps sampling without the page being drawn.
const DROPPER_UNSEEN: Duration = Duration::from_millis(1500);

impl Dropper {
    fn start(ctx: &egui::Context, hold: bool) -> Self {
        let run = Arc::new(AtomicBool::new(true));
        let latest = Arc::new(Mutex::new(None));
        let seen = Arc::new(Mutex::new(Instant::now()));
        let (r, l, s, ctx) = (run.clone(), latest.clone(), seen.clone(), ctx.clone());
        std::thread::spawn(move || {
            while r.load(Ordering::Relaxed) {
                if s.lock().map(|t| t.elapsed() > DROPPER_UNSEEN).unwrap_or(true) {
                    r.store(false, Ordering::Relaxed);
                    break;
                }
                if let Some((x, y, rgb)) = screen::pixel_at_cursor() {
                    *l.lock().unwrap() = Some(Sample { x, y, rgb });
                }
                ctx.request_repaint();
                std::thread::sleep(Duration::from_millis(25));
            }
        });
        Dropper { run, latest, seen, hold, deadline: (!hold).then(|| Instant::now() + COUNTDOWN) }
    }
    /// The page is drawing: keep sampling. False when the sampler already stopped.
    fn keep_alive(&self) -> bool {
        if let Ok(mut t) = self.seen.lock() {
            *t = Instant::now();
        }
        self.run.load(Ordering::Relaxed)
    }
    fn latest(&self) -> Option<Sample> {
        *self.latest.lock().unwrap()
    }
}

impl Drop for Dropper {
    fn drop(&mut self) {
        self.run.store(false, Ordering::Relaxed);
    }
}

// ---- the page ----

pub struct State {
    hsva: Hsva,
    input: String,
    input_bad: bool,
    /// The CSS names offered under the input box and the highlighted one (empty: closed).
    names: Vec<(&'static str, Rgba)>,
    name_sel: usize,
    /// Bring the export card / the import box into view (they open from elsewhere on the page).
    show_export: bool,
    show_import: bool,
    fg: Rgba,
    bg: Rgba,
    fg_text: String,
    bg_text: String,
    fg_bad: bool,
    bg_bad: bool,
    /// The contrast foreground follows the picked colour.
    fg_link: bool,
    swatches: Vec<Rgba>,
    /// The saved colours before the last delete or "clear all", for "Hoàn tác".
    swatch_undo: Option<Vec<Rgba>>,
    /// The last deleted palette, or colour taken out of one, for "Hoàn tác".
    pal_undo: Option<PalUndo>,
    /// The palette being renamed: its index, the text typed, and whether the box still has to be
    /// given the focus.
    pal_rename: Option<(usize, String, bool)>,
    /// The palette was deleted after the swatches (Ctrl+Z undoes the newest first).
    undo_pal_last: bool,
    dropper: Option<Dropper>,
    /// The colours picked from the screen or pasted, newest first (this session only).
    recent: Vec<Rgba>,
    /// When something worth saving last changed (saved ~0.8 s later).
    dirty: Option<Instant>,
    /// (fg, bg) → nearest colours passing 4.5:1 and 7:1.
    suggest_cache: Option<([u8; 4], [u8; 4], Option<Rgba>, Option<Rgba>)>,
    palettes: Vec<NamedPalette>,
    export_src: ExportSrc,
    export_fmt: ExportFmt,
    export_name: String,
    /// The name typed for "save as palette".
    pal_name: String,
    confirm: Option<Confirm>,
    /// The colours shown in the colour-blindness card.
    cvd_src: ExportSrc,
    grad_kind: GradKind,
    grad_angle: f64,
    grad_stops: Vec<Stop>,
    /// The selected stop (an index into `grad_stops`) and the one being dragged.
    grad_sel: usize,
    grad_drag: Option<usize>,
    grad_hex: String,
    /// The hex field of the selected stop had the focus last frame (then it is not overwritten).
    grad_hex_edit: bool,
    /// The preview texture and what it was drawn from.
    grad_tex: Option<(u64, egui::TextureHandle)>,
    /// The colours of the colour-blindness card and their hard-to-tell pairs, per kind.
    cvd_cache: Option<(Vec<[u8; 4]>, Vec<Vec<(usize, usize)>>)>,
    /// "Import from text": open, and the pasted text.
    import_open: bool,
    import_text: String,
    /// The text last scanned and the colours found (a big paste is not scanned every frame).
    import_cache: Option<(String, Vec<Rgba>)>,
}

/// How many picked or pasted colours are remembered.
const MAX_RECENT: usize = 12;

/// Puts `c` first among the recent colours; one already there moves up instead of standing twice.
fn push_recent(list: &mut Vec<Rgba>, c: Rgba) {
    list.retain(|x| x.to_u8() != c.to_u8());
    list.insert(0, c);
    list.truncate(MAX_RECENT);
}

/// What the export card turns into code.
#[derive(Clone, Copy, Debug, PartialEq)]
enum ExportSrc {
    Scale,
    Harmony(Harmony),
    Swatches,
    Saved(usize),
}

/// `src` after a saved palette was put back at index `at` (later palettes move down one).
fn shift_for_insert(src: ExportSrc, at: usize) -> ExportSrc {
    match src {
        ExportSrc::Saved(j) if j >= at => ExportSrc::Saved(j + 1),
        other => other,
    }
}

/// Puts `c` first in the saved colours (moving it up when it is there already); true when the list
/// was full and its oldest colour dropped off.
fn push_swatch(list: &mut Vec<Rgba>, c: Rgba) -> bool {
    list.retain(|s| *s != c);
    list.insert(0, c);
    let dropped = list.len() > MAX_SWATCHES;
    list.truncate(MAX_SWATCHES);
    dropped
}

/// Puts a deleted palette back where it was (or at the end if the list got shorter); its index.
fn reinsert_palette(list: &mut Vec<NamedPalette>, at: usize, pal: NamedPalette) -> usize {
    let at = at.min(list.len());
    list.insert(at, pal);
    at
}

/// The last thing taken out of the saved palettes.
#[derive(Clone, Debug, PartialEq)]
enum PalUndo {
    /// A palette and where it was.
    Palette(usize, NamedPalette),
    /// A colour of palette `.0` that was at place `.1`.
    Colour(usize, usize, String),
}

impl PalUndo {
    /// The same after a new palette was put first in the list.
    fn after_new_first(self) -> Self {
        match self {
            PalUndo::Palette(i, pal) => PalUndo::Palette(i + 1, pal),
            PalUndo::Colour(i, k, c) => PalUndo::Colour(i + 1, k, c),
        }
    }
    /// False when there is no room to put it back.
    fn fits(&self, list: &[NamedPalette]) -> bool {
        match self {
            PalUndo::Palette(..) => list.len() < MAX_PALETTES,
            PalUndo::Colour(i, ..) => list.get(*i).is_some_and(|p| p.colors.len() < MAX_SWATCHES),
        }
    }
}

/// A destructive action waiting for a yes.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Confirm {
    ClearSwatches,
    DeletePalette(usize),
}

impl Default for State {
    fn default() -> Self {
        let saved = load_saved();
        let color = saved.color.as_deref().and_then(parse).unwrap_or(Rgba::from_u8(0x3b, 0x82, 0xf6, 255));
        let bg = saved.background.as_deref().and_then(parse).unwrap_or(WHITE);
        let swatches = saved.swatches.iter().filter_map(|s| parse(s)).take(MAX_SWATCHES).collect();
        let mut palettes = saved.palettes;
        palettes.truncate(MAX_PALETTES);
        // A hand-edited file with thousands of colours would draw them all every frame and
        // overflow the colour-blindness rows; palettes are made from at most 64.
        for pal in &mut palettes {
            pal.colors.truncate(MAX_SWATCHES);
        }
        let (grad_kind, grad_angle, grad_stops) = match &saved.gradient {
            Some(g) => {
                let stops: Vec<Stop> = g.stops.iter().filter_map(|(c, p)| Some(Stop { color: parse(c)?, pos: p.clamp(0.0, 100.0) })).take(MAX_STOPS).collect();
                let stops = if stops.len() >= 2 { stops } else { default_stops(color) };
                (g.kind, if g.angle.is_finite() { norm_hue(g.angle) } else { 90.0 }, stops)
            }
            None => (GradKind::Linear, 90.0, default_stops(color)),
        };
        let grad_hex = grad_stops.first().map(|s| fmt_hex(s.color)).unwrap_or_default();
        State {
            hsva: Hsva::from_rgba(color, None),
            input: shot_input().unwrap_or_else(|| fmt_hex(color)),
            input_bad: false,
            names: Vec::new(),
            name_sel: 0,
            show_export: false,
            show_import: false,
            fg: color,
            bg,
            fg_text: fmt_hex(color),
            bg_text: fmt_hex(bg),
            fg_bad: false,
            bg_bad: false,
            fg_link: true,
            swatches,
            swatch_undo: None,
            pal_undo: None,
            pal_rename: None,
            undo_pal_last: false,
            dropper: None,
            recent: if shot_show("recent") { ["#1e90ff", "#ff6347", "#2e8b57", "#ffd700"].iter().filter_map(|s| parse(s)).collect() } else { Vec::new() },
            dirty: None,
            suggest_cache: None,
            palettes,
            export_src: ExportSrc::Scale,
            export_fmt: saved.export_fmt.unwrap_or_default(),
            export_name: saved.export_name.unwrap_or_else(|| "primary".into()),
            pal_name: String::new(),
            confirm: shot_show("confirm").then_some(Confirm::ClearSwatches),
            cvd_src: ExportSrc::Scale,
            grad_kind,
            grad_angle,
            grad_stops,
            grad_sel: 0,
            grad_drag: None,
            grad_hex,
            grad_hex_edit: false,
            grad_tex: None,
            cvd_cache: None,
            import_open: shot_show("import"),
            import_text: if shot_show("import") { "--primary: #1e90ff;\n--accent: rgb(255 99 71);\n--dark: hsl(210 40% 20%);".into() } else { String::new() },
            import_cache: None,
        }
    }
}

impl Drop for State {
    fn drop(&mut self) {
        // A change still waiting out the save delay (the page was left or the app closed within
        // 0.8 s) is written now, on this thread, so it lands before the app exits.
        if self.dirty.is_some() {
            self.save_now(true);
        }
    }
}

/// The most stops a gradient keeps.
const MAX_STOPS: usize = 12;

/// The warning colour (readable on light and dark cards).
const AMBER: Color32 = Color32::from_rgb(0xd9, 0x8a, 0x0b);

fn c32(c: Rgba) -> Color32 {
    let [r, g, b, a] = c.to_u8();
    Color32::from_rgba_unmultiplied(r, g, b, a)
}

fn copy(ui: &egui::Ui, text: String) {
    ui.ctx().copy_text(text.clone());
    kit::toast(ui.ctx(), kit::Kind::Ok, tf(format!("Đã sao chép {text}")));
}

/// A grey checkerboard (behind see-through colours).
fn checker(ui: &egui::Ui, rect: Rect, cell: f32) {
    let painter = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
    painter.rect_filled(rect, 0.0, Color32::from_gray(250));
    let (nx, ny) = ((rect.width() / cell).ceil() as i32, (rect.height() / cell).ceil() as i32);
    for j in 0..ny {
        for i in 0..nx {
            if (i + j) % 2 == 1 {
                let min = rect.min + vec2(i as f32 * cell, j as f32 * cell);
                painter.rect_filled(Rect::from_min_size(min, Vec2::splat(cell)), 0.0, Color32::from_gray(204));
            }
        }
    }
}

/// The checkerboard under a rounded shape: the squares stop short of the corners (they showed as
/// grey ears outside the rounding), on a rounded base in their average grey.
fn checker_round(ui: &egui::Ui, rect: Rect, cell: f32, radius: f32) {
    ui.painter().rect_filled(rect, radius, Color32::from_gray(227));
    // A square inset by r·(1 − 1/√2) just touches the corner arcs.
    checker(ui, rect.shrink(radius * 0.3), cell);
}

/// A horizontal gradient through `colors`, evenly spaced.
fn hgrad(rect: Rect, colors: &[Color32]) -> egui::Mesh {
    let mut mesh = egui::Mesh::default();
    let n = colors.len().max(2) - 1;
    for (i, c) in colors.iter().enumerate() {
        let x = rect.left() + rect.width() * i as f32 / n as f32;
        mesh.colored_vertex(pos2(x, rect.top()), *c);
        mesh.colored_vertex(pos2(x, rect.bottom()), *c);
        if i > 0 {
            let k = (i * 2) as u32;
            mesh.add_triangle(k - 2, k - 1, k);
            mesh.add_triangle(k - 1, k, k + 1);
        }
    }
    mesh
}

/// Arrow keys stay on a focused picker control (instead of moving the focus), and give its step:
/// 1 % or 10 % with Shift, as (dx, dy) with up positive.
fn arrow_steps(ui: &egui::Ui, resp: &egui::Response) -> (f64, f64) {
    if !resp.has_focus() {
        return (0.0, 0.0);
    }
    ui.memory_mut(|m| m.set_focus_lock_filter(resp.id, egui::EventFilter { horizontal_arrows: true, vertical_arrows: true, tab: false, escape: false }));
    ui.input(|i| {
        let step = if i.modifiers.shift { 0.1 } else { 0.01 };
        let k = |key: egui::Key| if i.key_pressed(key) { step } else { 0.0 };
        (k(egui::Key::ArrowRight) - k(egui::Key::ArrowLeft), k(egui::Key::ArrowUp) - k(egui::Key::ArrowDown))
    })
}

fn focus_ring(ui: &egui::Ui, p: &Palette, resp: &egui::Response, rect: Rect, radius: f32) {
    if resp.has_focus() {
        ui.painter().rect_stroke(rect.expand(2.0), radius + 2.0, Stroke::new(2.0, p.accent), egui::StrokeKind::Inside);
    }
}

/// The saturation / value square of the current hue.
fn sv_square(ui: &mut egui::Ui, p: &Palette, hsva: &mut Hsva) -> bool {
    let w = ui.available_width();
    let h = (w * 0.62).clamp(140.0, 220.0);
    let (rect, resp) = ui.allocate_exact_size(vec2(w, h), Sense::click_and_drag());
    let n = 24usize;
    let mut mesh = egui::Mesh::default();
    for j in 0..=n {
        for i in 0..=n {
            let (s, v) = (i as f64 / n as f64, 1.0 - j as f64 / n as f64);
            let (r, g, b) = hsv_to_rgb(hsva.h, s, v);
            let pos = rect.min + vec2(rect.width() * i as f32 / n as f32, rect.height() * j as f32 / n as f32);
            mesh.colored_vertex(pos, c32(Rgba::new(r, g, b, 1.0)));
            if i > 0 && j > 0 {
                let k = (j * (n + 1) + i) as u32;
                let up = k - (n as u32 + 1);
                mesh.add_triangle(up - 1, up, k - 1);
                mesh.add_triangle(up, k - 1, k);
            }
        }
    }
    ui.painter().add(egui::Shape::mesh(mesh));
    ui.painter().rect_stroke(rect, 2.0, Stroke::new(1.0, p.border), egui::StrokeKind::Outside);
    let mut changed = false;
    if let Some(pos) = resp.interact_pointer_pos() {
        let s = ((pos.x - rect.left()) / rect.width()).clamp(0.0, 1.0) as f64;
        let v = (1.0 - (pos.y - rect.top()) / rect.height()).clamp(0.0, 1.0) as f64;
        changed = (s, v) != (hsva.s, hsva.v);
        (hsva.s, hsva.v) = (s, v);
        ui.ctx().set_cursor_icon(egui::CursorIcon::Crosshair);
    }
    let (dx, dy) = arrow_steps(ui, &resp);
    if dx != 0.0 || dy != 0.0 {
        hsva.s = clamp01(hsva.s + dx);
        hsva.v = clamp01(hsva.v + dy);
        changed = true;
    }
    let at = pos2(rect.left() + rect.width() * hsva.s as f32, rect.top() + rect.height() * (1.0 - hsva.v as f32));
    ui.painter().circle(at, 7.0, c32(hsva.to_rgba().with_alpha(1.0)), Stroke::new(2.5, Color32::WHITE));
    ui.painter().circle_stroke(at, 8.5, Stroke::new(1.0, Color32::from_black_alpha(110)));
    focus_ring(ui, p, &resp, rect, 2.0);
    resp.on_hover_text(t("Kéo để chọn độ bão hoà và độ sáng; phím mũi tên để chỉnh (Shift: bước lớn)"));
    changed
}

/// A hue or alpha strip; `value` is 0..1 along it.
fn strip(ui: &mut egui::Ui, p: &Palette, alpha_of: Option<Rgba>, value: &mut f64, tip: &str) -> bool {
    let w = ui.available_width();
    let (rect, resp) = ui.allocate_exact_size(vec2(w, 20.0), Sense::click_and_drag());
    let bar = rect.shrink2(vec2(0.0, 3.0));
    match alpha_of {
        None => {
            let cols: Vec<Color32> = (0..=36).map(|i| {
                let (r, g, b) = hsv_to_rgb(i as f64 * 10.0, 1.0, 1.0);
                c32(Rgba::new(r, g, b, 1.0))
            }).collect();
            ui.painter().add(egui::Shape::mesh(hgrad(bar, &cols)));
        }
        Some(c) => {
            checker(ui, bar, 7.0);
            ui.painter().add(egui::Shape::mesh(hgrad(bar, &[c32(c.with_alpha(0.0)), c32(c.with_alpha(1.0))])));
        }
    }
    ui.painter().rect_stroke(bar, 3.0, Stroke::new(1.0, p.border), egui::StrokeKind::Outside);
    let mut changed = false;
    if let Some(pos) = resp.interact_pointer_pos() {
        let v = ((pos.x - bar.left()) / bar.width()).clamp(0.0, 1.0) as f64;
        changed = v != *value;
        *value = v;
    }
    let (dx, dy) = arrow_steps(ui, &resp);
    if dx + dy != 0.0 {
        *value = clamp01(*value + dx + dy);
        changed = true;
    }
    let x = bar.left() + bar.width() * *value as f32;
    let knob = Rect::from_center_size(pos2(x, rect.center().y), vec2(8.0, 20.0));
    ui.painter().rect(knob, 3.0, Color32::WHITE, Stroke::new(1.0, Color32::from_black_alpha(120)), egui::StrokeKind::Outside);
    focus_ring(ui, p, &resp, rect, 3.0);
    resp.on_hover_text(tip);
    changed
}

/// A colour swatch: checkerboard under see-through colours, accent ring on hover / focus.
fn swatch(ui: &mut egui::Ui, p: &Palette, c: Rgba, size: f32) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(size), Sense::click());
    let (h, _) = kit::anim(ui, &resp);
    if c.a < 1.0 {
        checker_round(ui, rect, (size / 4.0).max(4.0), 5.0);
    }
    ui.painter().rect_filled(rect, 5.0, c32(c));
    ui.painter().rect_stroke(rect, 5.0, Stroke::new(1.0, kit::mix(p.border, p.accent, h)), egui::StrokeKind::Inside);
    if h > 0.0 {
        ui.painter().rect_stroke(rect.expand(1.5), 6.5, Stroke::new(1.5 * h, p.accent), egui::StrokeKind::Outside);
    }
    focus_ring(ui, p, &resp, rect, 5.0);
    resp
}

/// A small "+" square after a row of swatches.
fn add_cell(ui: &mut egui::Ui, p: &Palette, size: f32) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(size), Sense::click());
    let (h, _) = kit::anim(ui, &resp);
    ui.painter().rect(rect, 5.0, kit::mix(p.bg, p.bg3, h), Stroke::new(1.0, kit::mix(crate::theme::border2(p), p.accent, h)), egui::StrokeKind::Inside);
    crate::icons::paint(ui, Rect::from_center_size(rect.center(), Vec2::splat(size * 0.6)), "plus", size * 0.6, kit::mix(p.fg2, p.accent, h));
    focus_ring(ui, p, &resp, rect, 5.0);
    resp
}

/// A one-line colour text field, 30 px tall, outlined in red when its text is not a colour.
fn field(ui: &mut egui::Ui, text: &mut String, w: f32, hint: &str, bad: bool) -> egui::Response {
    let r = ui.add(
        egui::TextEdit::singleline(text).align(egui::Align2::LEFT_CENTER)
            .font(egui::TextStyle::Monospace)
            .hint_text(hint)
            .desired_width(w)
            .min_size(vec2(w, 30.0))
            .margin(egui::Margin::symmetric(8, 4)),
    );
    if bad {
        ui.painter().rect_stroke(r.rect, 4.0, Stroke::new(1.5, kit::RED), egui::StrokeKind::Inside);
    }
    r
}

/// A titled card.
fn card(ui: &mut egui::Ui, p: &Palette, title: &str, add: impl FnOnce(&mut egui::Ui)) {
    egui::Frame::new().fill(p.bg2).stroke(Stroke::new(1.0, p.border)).corner_radius(10).inner_margin(12).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.label(RichText::new(title).family(crate::theme::semibold()).size(13.0).color(p.fg));
        ui.add_space(8.0);
        add(ui);
    });
    ui.add_space(12.0);
}

/// A wrapping row of small swatches: as tall as they are, not as tall as a 30 px control.
fn swatch_row(ui: &mut egui::Ui, size: f32, gap: f32, add: impl FnOnce(&mut egui::Ui)) {
    ui.scope(|ui| {
        ui.spacing_mut().interact_size.y = size;
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(gap, gap);
            add(ui);
        });
    });
}

/// A text cell of a fixed width in a 30 px row, so the cells under it line up.
fn cell(ui: &mut egui::Ui, w: f32, text: &str, font: egui::FontId, color: Color32) -> egui::Response {
    let (r, resp) = ui.allocate_exact_size(vec2(w, 30.0), Sense::hover());
    ui.painter().text(pos2(r.left(), r.center().y), egui::Align2::LEFT_CENTER, text, font, color);
    resp
}

/// A pass / fail pill, painted as one widget: a Frame in a wrapping row never moves to the next
/// line, it runs past the right edge.
fn pass_pill(ui: &mut egui::Ui, p: &Palette, ok: bool, label: &str) -> egui::Response {
    let font = egui::FontId::proportional(12.0);
    let tw = ui.fonts_mut(|f| f.layout_no_wrap(label.to_string(), font.clone(), p.fg).size().x);
    let (r, resp) = ui.allocate_exact_size(vec2(tw + 13.0 + 5.0 + 20.0, 24.0), Sense::hover());
    let col = if ok { kit::GREEN } else { kit::RED };
    ui.painter().rect_filled(r, 12.0, col.gamma_multiply(if p.dark { 0.22 } else { 0.13 }));
    crate::icons::paint(ui, Rect::from_center_size(pos2(r.left() + 16.5, r.center().y), Vec2::splat(13.0)), if ok { "check" } else { "alert" }, 13.0, if ok { kit::ok_text(p) } else { kit::bad_text(p) });
    ui.painter().text(pos2(r.left() + 28.0, r.center().y), egui::Align2::LEFT_CENTER, label, font, p.fg);
    resp
}

/// Screenshot runs only: where the page is scrolled to (DEVSUITE_NATIVE_COLOR_SCROLL=900).
fn shot_scroll() -> Option<f32> {
    std::env::var_os("DEVSUITE_NATIVE_SHOT")?;
    std::env::var("DEVSUITE_NATIVE_COLOR_SCROLL").ok()?.parse().ok()
}

/// Screenshot runs only: the text in the input box (DEVSUITE_NATIVE_COLOR_INPUT=blue).
fn shot_input() -> Option<String> {
    std::env::var_os("DEVSUITE_NATIVE_SHOT")?;
    std::env::var("DEVSUITE_NATIVE_COLOR_INPUT").ok()
}

/// Screenshot runs only: DEVSUITE_NATIVE_COLOR_SHOW=import,confirm opens these.
fn shot_show(what: &str) -> bool {
    std::env::var_os("DEVSUITE_NATIVE_SHOT").is_some() && std::env::var("DEVSUITE_NATIVE_COLOR_SHOW").is_ok_and(|v| v.split(',').any(|x| x == what))
}

fn small(text: &str, p: &Palette) -> RichText {
    RichText::new(text).size(11.5).color(p.fg2)
}

impl State {
    fn color(&self) -> Rgba {
        self.hsva.to_rgba()
    }

    fn touch(&mut self) {
        self.dirty = Some(Instant::now());
    }

    /// Makes `c` the picked colour (from anywhere but the picker itself).
    fn set_color(&mut self, c: Rgba) {
        self.hsva = Hsva::from_rgba(c, Some(self.hsva));
        self.input = fmt_hex(c);
        self.input_bad = false;
        self.touch();
    }

    /// After the picker moved: the input shows the new colour.
    fn picked(&mut self) {
        self.input = fmt_hex(self.color());
        self.input_bad = false;
        self.touch();
    }

    fn save_swatch(&mut self, c: Rgba) {
        let before = (self.swatches.len() >= MAX_SWATCHES).then(|| self.swatches.clone());
        // An undo from before this save would drop the new colour. When the list was full and its
        // oldest colour went, the undo brings that one back instead.
        let dropped = push_swatch(&mut self.swatches, c);
        self.swatch_undo = before.filter(|_| dropped);
        if self.swatch_undo.is_some() {
            self.undo_pal_last = false;
        }
        self.touch();
    }

    fn undo_swatches(&mut self) {
        if let Some(prev) = self.swatch_undo.take() {
            self.swatches = prev;
            self.touch();
        }
    }

    /// Keeps the name being typed for a palette (before the list changes under it).
    fn commit_rename(&mut self) {
        let Some((i, text, _)) = self.pal_rename.take() else { return };
        let name: String = text.trim().chars().take(80).collect();
        if let Some(pal) = self.palettes.get_mut(i) {
            if !name.is_empty() && pal.name != name {
                pal.name = name;
                self.touch();
            }
        }
    }

    /// Puts the last deleted palette or palette colour back. False when there is none or no room.
    fn undo_palette(&mut self) -> bool {
        if !self.pal_undo.as_ref().is_some_and(|u| u.fits(&self.palettes)) {
            return false;
        }
        match self.pal_undo.take() {
            Some(PalUndo::Palette(at, pal)) => {
                self.commit_rename();
                let at = reinsert_palette(&mut self.palettes, at, pal);
                self.export_src = shift_for_insert(self.export_src, at);
                self.cvd_src = shift_for_insert(self.cvd_src, at);
            }
            Some(PalUndo::Colour(i, k, c)) => {
                let colors = &mut self.palettes[i].colors;
                colors.insert(k.min(colors.len()), c);
            }
            None => return false,
        }
        self.touch();
        true
    }

    /// Saves `colors` as the first palette, named as typed or by its number; its name.
    fn save_palette(&mut self, colors: Vec<String>) -> String {
        let name = if self.pal_name.trim().is_empty() { tf(format!("Bảng màu {}", self.palettes.len() + 1)) } else { self.pal_name.trim().chars().take(80).collect() };
        self.commit_rename();
        self.palettes.insert(0, NamedPalette { name: name.clone(), colors });
        for src in [&mut self.export_src, &mut self.cvd_src] {
            *src = shift_for_insert(*src, 0);
        }
        self.pal_undo = self.pal_undo.take().map(PalUndo::after_new_first);
        self.pal_name.clear();
        self.touch();
        name
    }

    fn save_now(&mut self, wait: bool) {
        self.dirty = None;
        store_saved(&self.to_saved(), wait);
    }

    fn to_saved(&self) -> Saved {
        Saved {
            swatches: self.swatches.iter().map(|c| fmt_hex8(*c)).collect(),
            color: Some(fmt_hex8(self.color())),
            background: Some(fmt_hex8(self.bg)),
            palettes: self.palettes.clone(),
            export_name: Some(self.export_name.clone()),
            export_fmt: Some(self.export_fmt),
            gradient: Some(SavedGradient {
                kind: self.grad_kind,
                angle: self.grad_angle,
                stops: self.grad_stops.iter().map(|s| (fmt_hex8(s.color), s.pos)).collect(),
            }),
        }
    }

    fn finish_dropper(&mut self, ctx: &egui::Context) {
        let Some(d) = self.dropper.take() else { return };
        match d.latest() {
            Some(s) => {
                let c = Rgba::from_u8(s.rgb[0], s.rgb[1], s.rgb[2], 255);
                self.set_color(c);
                push_recent(&mut self.recent, c);
                kit::toast(ctx, kit::Kind::Ok, tf(format!("Đã lấy màu {} tại ({}, {})", fmt_hex(c), s.x, s.y)));
            }
            None => kit::toast(ctx, kit::Kind::Error, t("Không đọc được điểm ảnh dưới con trỏ")),
        }
    }

    pub fn ui(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let ctx = ui.ctx().clone();
        show_load_problems(&ctx);
        // The countdown eyedropper picks when its time is up; Esc cancels any eyedropper.
        if self.dropper.as_ref().is_some_and(|d| !d.keep_alive()) {
            // It stopped while the page was hidden: a stale sample is never applied.
            self.dropper = None;
        }
        if let Some(d) = &self.dropper {
            if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
                self.dropper = None;
                kit::toast(&ctx, kit::Kind::Info, t("Đã huỷ hút màu"));
            } else if d.deadline.is_some_and(|t| Instant::now() >= t) {
                self.finish_dropper(&ctx);
            }
        }
        if let Some(at) = self.dirty {
            if at.elapsed() >= Duration::from_millis(800) {
                self.save_now(false);
            } else {
                ctx.request_repaint_after(Duration::from_millis(850));
            }
        }

        self.shortcuts(&ctx);
        self.confirm_modal(&ctx, p);
        // No gap between the bar and the line under it.
        let gap = std::mem::replace(&mut ui.spacing_mut().item_spacing.y, 0.0);
        self.toolbar(ui, p);
        ui.spacing_mut().item_spacing.y = gap;
        let area = |id: &str| {
            let a = egui::ScrollArea::vertical().id_salt(id).auto_shrink([false, false]);
            match shot_scroll() {
                Some(y) if id != "tb-color-side" => a.vertical_scroll_offset(y),
                _ => a,
            }
        };
        let full = ui.available_rect_before_wrap();
        if full.width() >= 784.0 {
            // Two columns that scroll on their own: the picker stays in sight while the contrast,
            // the gradient or the exported code further down is watched.
            let (side, main) = full.split_left_right_at_x(full.left() + 318.0);
            ui.scope_builder(egui::UiBuilder::new().max_rect(side), |ui| {
                area("tb-color-side").show(ui, |ui| {
                    egui::Frame::new().inner_margin(egui::Margin { left: 12, right: 6, top: 12, bottom: 0 }).show(ui, |ui| {
                        // Rows as tall as the 30 px controls: the first label of a row sat above
                        // the middle of the boxes after it.
                        ui.spacing_mut().interact_size.y = 30.0;
                        card(ui, p, t("Bộ chọn màu"), |ui| self.picker(ui, p));
                        card(ui, p, t("Màu đã lưu"), |ui| self.saved_ui(ui, p));
                        card(ui, p, t("Bảng màu đã lưu"), |ui| self.palettes_ui(ui, p));
                    });
                });
            });
            ui.scope_builder(egui::UiBuilder::new().max_rect(main), |ui| {
                area("tb-color-main").show(ui, |ui| {
                    egui::Frame::new().inner_margin(egui::Margin { left: 6, right: 12, top: 12, bottom: 0 }).show(ui, |ui| {
                        ui.spacing_mut().interact_size.y = 30.0;
                        self.main_cards(ui, p);
                    });
                });
            });
        } else {
            area("tb-color-all").show(ui, |ui| {
                egui::Frame::new().inner_margin(egui::Margin { left: 12, right: 12, top: 12, bottom: 0 }).show(ui, |ui| {
                    ui.spacing_mut().interact_size.y = 30.0;
                    card(ui, p, t("Bộ chọn màu"), |ui| self.picker(ui, p));
                    self.main_cards(ui, p);
                    card(ui, p, t("Màu đã lưu"), |ui| self.saved_ui(ui, p));
                    card(ui, p, t("Bảng màu đã lưu"), |ui| self.palettes_ui(ui, p));
                });
            });
        }
    }

    /// The cards that work on the picked colour, in one column.
    fn main_cards(&mut self, ui: &mut egui::Ui, p: &Palette) {
        card(ui, p, t("Định dạng"), |ui| self.formats(ui, p));
        card(ui, p, t("Độ tương phản WCAG"), |ui| self.contrast_ui(ui, p));
        card(ui, p, t("Bảng màu"), |ui| self.palette_ui(ui, p));
        card(ui, p, t("Mô phỏng mù màu"), |ui| self.cvd_ui(ui, p));
        card(ui, p, t("Dải chuyển màu (gradient)"), |ui| self.gradient_ui(ui, p));
        if std::mem::take(&mut self.show_export) {
            ui.scroll_to_cursor(Some(egui::Align::Min));
        }
        card(ui, p, t("Xuất CSS / Tailwind"), |ui| self.export_ui(ui, p));
    }

    /// Outside text boxes: Ctrl+V takes a pasted colour (several colours open the import box),
    /// Ctrl+Shift+C copies the hex code, Ctrl+Shift+S saves the colour.
    fn shortcuts(&mut self, ctx: &egui::Context) {
        if ctx.egui_wants_keyboard_input() || self.confirm.is_some() {
            return;
        }
        let pasted = ctx.input(|i| {
            i.events.iter().find_map(|e| match e {
                egui::Event::Paste(s) => Some(s.clone()),
                _ => None,
            })
        });
        if let Some(s) = pasted {
            if let Some(c) = parse(&s) {
                self.set_color(c);
                push_recent(&mut self.recent, c);
                kit::toast(ctx, kit::Kind::Ok, tf(format!("Đã dán màu {}", fmt_hex(c))));
            } else {
                let found = extract_colors(&s, MAX_SWATCHES);
                match found.len() {
                    0 => kit::toast(ctx, kit::Kind::Info, t("Bộ nhớ tạm không có mã màu")),
                    1 => {
                        self.set_color(found[0]);
                        push_recent(&mut self.recent, found[0]);
                        kit::toast(ctx, kit::Kind::Ok, tf(format!("Đã dán màu {}", fmt_hex(found[0]))));
                    }
                    n => {
                        self.import_text = s;
                        self.import_open = true;
                        self.show_import = true;
                        kit::toast(ctx, kit::Kind::Info, tf(format!("Tìm thấy {n} màu — xem ở thẻ Bảng màu đã lưu")));
                    }
                }
            }
        }
        use egui::{Key, Modifiers};
        let (copy, save) = ctx.input_mut(|i| (i.consume_key(Modifiers::COMMAND | Modifiers::SHIFT, Key::C), i.consume_key(Modifiers::COMMAND | Modifiers::SHIFT, Key::S)));
        if copy {
            let hex = fmt_hex(self.color());
            ctx.copy_text(hex.clone());
            kit::toast(ctx, kit::Kind::Ok, tf(format!("Đã sao chép {hex}")));
        }
        if save {
            self.save_swatch(self.color());
            kit::toast(ctx, kit::Kind::Ok, tf(format!("Đã lưu màu {}", fmt_hex(self.color()))));
        }
        // Ctrl+Z puts back the newest deleted saved colours or palette (only taken when there is one).
        let can_undo = self.swatch_undo.is_some() || self.pal_undo.is_some();
        if can_undo && ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::Z)) {
            let pal_first = self.pal_undo.is_some() && (self.undo_pal_last || self.swatch_undo.is_none());
            if pal_first {
                if self.undo_palette() {
                    kit::toast(ctx, kit::Kind::Ok, t("Đã khôi phục bảng màu"));
                } else {
                    let colour = matches!(self.pal_undo, Some(PalUndo::Colour(..)));
                    kit::toast(ctx, kit::Kind::Info, if colour { t("Bảng đã đủ 64 màu") } else { t("Đã đủ 32 bảng màu; hãy xoá bớt") });
                }
            } else {
                self.undo_swatches();
                kit::toast(ctx, kit::Kind::Ok, t("Đã khôi phục màu đã lưu"));
            }
        }
    }

    /// Up / Down / Enter while CSS names are offered, taken before the text box sees them.
    fn name_keys(&mut self, ctx: &egui::Context) -> Option<Rgba> {
        if self.names.is_empty() {
            return None;
        }
        use egui::{Key, Modifiers};
        let (up, down, enter) = ctx.input_mut(|i| (i.consume_key(Modifiers::NONE, Key::ArrowUp), i.consume_key(Modifiers::NONE, Key::ArrowDown), i.consume_key(Modifiers::NONE, Key::Enter)));
        let n = self.names.len();
        if down {
            self.name_sel = (self.name_sel + 1) % n;
        }
        if up {
            self.name_sel = (self.name_sel + n - 1) % n;
        }
        if enter { self.names.get(self.name_sel).map(|x| x.1) } else { None }
    }

    /// The CSS names matching the typed text, listed under the input box; the one pressed.
    fn names_list(&mut self, ui: &egui::Ui, p: &Palette, field: &egui::Response) -> Option<Rgba> {
        let now = if field.has_focus() || shot_input().is_some() { name_matches(&self.input, 8) } else { Vec::new() };
        if now != self.names {
            self.name_sel = 0;
            self.names = now;
        }
        if self.names.is_empty() {
            return None;
        }
        let mut hit = None;
        egui::Area::new(egui::Id::NULL.with("tb-color-names")).order(egui::Order::Foreground).fixed_pos(field.rect.left_bottom() + vec2(0.0, 4.0)).show(ui.ctx(), |ui| {
            egui::Frame::popup(ui.style()).inner_margin(4).show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                for (i, (name, c)) in self.names.iter().enumerate() {
                    let (row, resp) = ui.allocate_exact_size(vec2(field.rect.width().max(230.0) - 10.0, 28.0), Sense::click());
                    if i == self.name_sel || resp.hovered() {
                        ui.painter().rect_filled(row, 5.0, p.bg3);
                    }
                    let sw = Rect::from_center_size(pos2(row.left() + 16.0, row.center().y), Vec2::splat(18.0));
                    ui.painter().rect(sw, 4.0, c32(*c), Stroke::new(1.0, p.border), egui::StrokeKind::Inside);
                    ui.painter().text(pos2(row.left() + 34.0, row.center().y), egui::Align2::LEFT_CENTER, *name, egui::FontId::proportional(13.0), p.fg);
                    ui.painter().text(pos2(row.right() - 8.0, row.center().y), egui::Align2::RIGHT_CENTER, fmt_hex(*c), egui::FontId::monospace(11.5), p.fg2);
                    // On the press: it takes the focus from the box, which closes this list.
                    if resp.is_pointer_button_down_on() {
                        hit = Some(*c);
                    }
                }
            });
        });
        hit
    }

    fn toolbar(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let ctx = ui.ctx().clone();
        kit::toolbar_frame(p).inner_margin(egui::Margin::symmetric(10, 6)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().interact_size.y = 30.0;
            ui.spacing_mut().item_spacing.y = 6.0;
            ui.horizontal_wrapped(|ui| {
                let cur = self.color();
                // In a narrow pane the timed picker is "3s" and the text box gives way, so the
                // bar stays one row.
                let narrow = ui.available_width() < 745.0;
                swatch(ui, p, cur, 30.0).on_hover_text(fmt_hex(cur));
                // Beside another tool even that takes two rows: icons only (the tooltips say what).
                let tiny = ui.available_width() < 480.0;
                let w = if tiny { (ui.available_width() - 215.0).clamp(110.0, 260.0) } else if narrow { (ui.available_width() - 404.0).clamp(120.0, 260.0) } else { 260.0 };
                let mut named = self.name_keys(&ctx);
                let r = field(ui, &mut self.input, w, t("#hex, rgb(), hsl(), oklch(), tên màu…"), self.input_bad);
                if r.changed() {
                    if self.input.trim().is_empty() {
                        self.input_bad = false;
                    } else if let Some(c) = parse(&self.input) {
                        let text = self.input.clone();
                        self.set_color(c);
                        // Keep what the user typed while they type.
                        self.input = text;
                        if ctx.input(|i| i.events.iter().any(|e| matches!(e, egui::Event::Paste(_)))) {
                            push_recent(&mut self.recent, c);
                        }
                    } else {
                        // The start of a colour name is not an error yet: the names are offered.
                        self.input_bad = name_matches(&self.input, 1).is_empty();
                    }
                }
                named = named.or(self.names_list(ui, p, &r));
                if let Some(c) = named {
                    self.set_color(c);
                    self.names.clear();
                } else if r.lost_focus() && !self.input_bad {
                    self.input = fmt_hex(self.color());
                }
                if self.input_bad {
                    crate::icons::show(ui, "alert", 15.0, kit::RED).on_hover_text(t("Không nhận dạng được màu. Ví dụ: #1e90ff, rgb(30 144 255), hsl(210 100% 56%), oklch(65% 0.18 250), dodgerblue"));
                }
                kit::tb_sep(ui, p);
                let can_pick = cfg!(windows);
                // `add_enabled`, not `add_enabled_ui`: buttons in a nested ui wrap inside it, into a
                // column at the right edge. A disabled button only shows its disabled tooltip: the
                // reason goes there.
                let hold = ui
                    .add_enabled(can_pick, |ui: &mut egui::Ui| kit::btn(ui, p, "color", if tiny { "" } else { t("Giữ để hút màu") }))
                    .on_hover_text(t("Giữ chuột trên nút này, kéo con trỏ tới điểm cần lấy trên màn hình rồi thả"))
                    .on_disabled_hover_text(t("Chỉ có trên Windows"));
                if hold.is_pointer_button_down_on() {
                    if self.dropper.is_none() {
                        self.dropper = Some(Dropper::start(&ctx, true));
                    }
                    ctx.set_cursor_icon(egui::CursorIcon::Crosshair);
                } else if self.dropper.as_ref().is_some_and(|d| d.hold) {
                    self.finish_dropper(&ctx);
                }
                let timed = ui.add_enabled(can_pick, |ui: &mut egui::Ui| kit::btn(ui, p, "timer", if tiny { "" } else if narrow { "3s" } else { t("Hút sau 3 giây") }));
                if timed.on_hover_text(t("Đếm ngược 3 giây rồi lấy màu của điểm ảnh dưới con trỏ (Esc để huỷ)")).on_disabled_hover_text(t("Chỉ có trên Windows")).clicked() && self.dropper.is_none() {
                    self.dropper = Some(Dropper::start(&ctx, false));
                }
                if kit::btn(ui, p, "plus", if tiny { "" } else { t("Lưu màu") }).on_hover_text(t("Thêm màu đang chọn vào Màu đã lưu (Ctrl+Shift+S)")).clicked() {
                    self.save_swatch(cur);
                    // In one column the saved colours are far below: say it worked.
                    kit::toast(&ctx, kit::Kind::Ok, tf(format!("Đã lưu màu {}", fmt_hex(cur))));
                }
                crate::icons::show(ui, "keyboard", 16.0, p.fg3).on_hover_text(t("Phím tắt (ngoài ô nhập)\nCtrl+V  dán màu; nhiều màu thì mở ô Nhập từ văn bản\nCtrl+Shift+C  sao chép mã hex\nCtrl+Shift+S  lưu màu đang chọn\nCtrl+Z  hoàn tác lần xoá màu / bảng màu\nPhím mũi tên  chỉnh ô màu / thanh đang chọn (Shift: bước lớn)\nEsc  huỷ hút màu"));
                if let Some(d) = &self.dropper {
                    ui.add_space(6.0);
                    let s = d.latest();
                    let c = s.map_or(cur, |s| Rgba::from_u8(s.rgb[0], s.rgb[1], s.rgb[2], 255));
                    swatch(ui, p, c, 22.0);
                    let mut line = s.map_or(String::new(), |s| format!("{}  ({}, {})", fmt_hex(c), s.x, s.y));
                    let hint = match d.deadline {
                        Some(t) => tf(format!("Lấy sau {} giây · Esc để huỷ", t.saturating_duration_since(Instant::now()).as_secs() + 1)),
                        None => t("Thả chuột để lấy màu").to_string(),
                    };
                    if !line.is_empty() {
                        line.push_str("  ·  ");
                    }
                    line.push_str(&hint);
                    ui.label(RichText::new(line).monospace().size(12.0).color(p.fg2));
                }
            });
        });
        let y = ui.cursor().top();
        ui.painter().hline(ui.max_rect().x_range(), y, Stroke::new(1.0, p.border));
    }

    fn picker(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let mut hsva = self.hsva;
        let mut changed = sv_square(ui, p, &mut hsva);
        ui.add_space(8.0);
        let mut hue = hsva.h / 360.0;
        if strip(ui, p, None, &mut hue, t("Sắc độ (hue)")) {
            hsva.h = hue * 360.0;
            changed = true;
        }
        ui.add_space(4.0);
        let mut a = hsva.a;
        if strip(ui, p, Some(hsva.to_rgba()), &mut a, t("Độ trong suốt (alpha)")) {
            hsva.a = a;
            changed = true;
        }
        if changed {
            self.hsva = hsva;
            self.picked();
        }
        ui.add_space(10.0);
        let c = self.color();
        ui.horizontal(|ui| {
            let (rect, _) = ui.allocate_exact_size(vec2(56.0, 56.0), Sense::hover());
            if c.a < 1.0 {
                checker_round(ui, rect, 7.0, 8.0);
            }
            ui.painter().rect_filled(rect, 8.0, c32(c));
            ui.painter().rect_stroke(rect, 8.0, Stroke::new(1.0, p.border), egui::StrokeKind::Inside);
            ui.vertical(|ui| {
                ui.label(RichText::new(fmt_hex(c)).monospace().size(17.0).color(p.fg));
                let name = match name_of(c) {
                    Some(n) => n.to_string(),
                    None => tf(format!("gần giống {}", nearest_name(c))),
                };
                ui.label(small(&name, p));
                let readable = if white_reads_better(c) { t("Chữ trắng dễ đọc hơn") } else { t("Chữ đen dễ đọc hơn") };
                ui.label(small(readable, p));
            });
        });
        ui.add_space(4.0);
        // The channels as boxes to drag or type in, a letter over each.
        let mut v = self.hsva;
        let mut typed = false;
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            let w = ((ui.available_width() - 18.0) / 4.0).max(40.0);
            let cells: [(&str, &str, &mut f64, f64); 4] =
                [("H", t("Sắc độ (hue)"), &mut v.h, 1.0), ("S", t("Độ bão hoà"), &mut v.s, 100.0), ("V", t("Độ sáng"), &mut v.v, 100.0), ("A", t("Độ trong suốt (alpha)"), &mut v.a, 100.0)];
            for (letter, tip, value, k) in cells {
                ui.vertical(|ui| {
                    ui.set_width(w);
                    ui.spacing_mut().item_spacing.y = 2.0;
                    ui.spacing_mut().button_padding.x = 4.0;
                    ui.label(small(letter, p));
                    let (max, unit) = if letter == "H" { (360.0, "°") } else { (100.0, "%") };
                    let mut x = *value * k;
                    if ui.add_sized([w, 30.0], egui::DragValue::new(&mut x).range(0.0..=max).speed(0.5).max_decimals(0).suffix(unit)).on_hover_text(tip).changed() {
                        *value = x / k;
                        typed = true;
                    }
                });
            }
        });
        if typed {
            self.hsva = v;
            self.picked();
        }
        if !self.recent.is_empty() {
            ui.add_space(6.0);
            ui.label(small(t("Vừa hút hoặc dán"), p));
            let mut load = None;
            swatch_row(ui, 18.0, 5.0, |ui| {
                for c in &self.recent {
                    if swatch(ui, p, *c, 18.0).on_hover_text(tf(format!("{} — bấm để chọn", fmt_hex(*c)))).clicked() {
                        load = Some(*c);
                    }
                }
            });
            if let Some(c) = load {
                self.set_color(c);
            }
        }
    }

    fn formats(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let c = self.color();
        let mut rows: Vec<(&str, String)> = vec![
            // Without the alpha: HEX8 below has it (the two rows said the same).
            ("HEX", fmt_hex(c.with_alpha(1.0))),
            ("RGB", fmt_rgb(c)),
            ("HSL", fmt_hsl(c)),
            ("HSV", fmt_hsv(c)),
            ("OKLCH", fmt_oklch(c)),
        ];
        if c.to_u8()[3] != 255 {
            rows.insert(1, ("HEX8", fmt_hex8(c)));
        }
        if let Some(n) = name_of(c) {
            rows.push((t("Tên CSS"), n.to_string()));
        }
        // Code for app platforms (alpha first on Android and Flutter / Compose).
        rows.push(("Android", fmt_android(c)));
        rows.push(("Flutter", fmt_flutter(c)));
        rows.push(("GLSL", fmt_glsl(c)));
        // Two columns when the longest of these fits half the card.
        let full = ui.available_width();
        // The last row ends where the copy buttons above it end.
        let mut last = full.min(560.0);
        if full >= 700.0 {
            last = full.min((full + ui.spacing().item_spacing.x) / 2.0 + 440.0);
            let half = rows.len().div_ceil(2);
            let (left, right) = rows.split_at(half);
            ui.columns(2, |cols| {
                Self::format_rows(&mut cols[0], p, left, 440.0);
                Self::format_rows(&mut cols[1], p, right, 440.0);
            });
        } else {
            Self::format_rows(ui, p, &rows, last);
        }
        // Twice as long as the others: a row of its own.
        Self::format_rows(ui, p, &[("SwiftUI", fmt_swiftui(c))], last);
    }

    fn format_rows(ui: &mut egui::Ui, p: &Palette, rows: &[(&str, String)], max: f32) {
        // The copy button stays near its value: across a wide card it was a screen away. Each row
        // gets the width itself: the card's minimum width overrules set_max_width.
        let w = ui.available_width().min(max);
        for (label, value) in rows {
            let label = *label;
            ui.allocate_ui_with_layout(vec2(w, 30.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
                ui.set_min_height(30.0);
                let lresp = cell(ui, 64.0, label, egui::FontId::new(11.5, crate::theme::semibold()), p.fg3);
                match label {
                    "Android" => drop(lresp.on_hover_text(t("Tài nguyên XML của Android: #AARRGGBB, độ trong suốt đứng đầu"))),
                    "Flutter" => drop(lresp.on_hover_text("Flutter / Jetpack Compose")),
                    "GLSL" => drop(lresp.on_hover_text(t("GLSL / shader: các kênh từ 0 đến 1"))),
                    _ => {}
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if kit::icon_btn(ui, p, "copy", t("Sao chép")).clicked() {
                        copy(ui, value.clone());
                    }
                    let room = ui.available_width() - 6.0;
                    // Measured in the font it is drawn in (monospace is wider).
                    let mono = egui::FontId::monospace(13.0);
                    let shown = kit::elide_with(value, room, |s| ui.fonts_mut(|f| f.layout_no_wrap(s.to_string(), mono.clone(), p.fg).size().x));
                    ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                        let r = ui.add(egui::Label::new(RichText::new(shown).monospace().size(13.0).color(p.fg)).sense(Sense::click()));
                        if r.on_hover_text(t("Bấm để sao chép")).clicked() {
                            copy(ui, value.clone());
                        }
                    });
                });
            });
        }
    }

    fn contrast_ui(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let cur = self.color();
        if self.fg_link && self.fg.to_u8() != cur.to_u8() {
            // The 8-bit colour its hex says, so the ratio is the ratio of that code.
            self.fg = cur.quantized();
            self.fg_text = fmt_hex(cur);
            self.fg_bad = false;
        }
        ui.horizontal_wrapped(|ui| {
            for fg_side in [true, false] {
                ui.label(small(if fg_side { t("Chữ") } else { t("Nền") }, p));
                let c = if fg_side { self.fg } else { self.bg };
                swatch(ui, p, c, 30.0).on_hover_text(fmt_hex(c));
                let (text, bad) = if fg_side { (&mut self.fg_text, self.fg_bad) } else { (&mut self.bg_text, self.bg_bad) };
                let r = field(ui, text, 110.0, "#000000", bad);
                if r.changed() {
                    let parsed = parse(text);
                    let blank = text.trim().is_empty();
                    if fg_side {
                        self.fg_bad = parsed.is_none() && !blank;
                        if let Some(c) = parsed {
                            self.fg = c;
                            self.fg_link = false;
                        }
                    } else {
                        self.bg_bad = parsed.is_none() && !blank;
                        if let Some(c) = parsed {
                            self.bg = c;
                            self.touch();
                        }
                    }
                }
                if kit::btn(ui, p, "palette", "").on_hover_text(t("Lấy màu đang chọn")).clicked() {
                    if fg_side {
                        self.fg = cur;
                        self.fg_text = fmt_hex(cur);
                        self.fg_bad = false;
                    } else {
                        self.bg = cur;
                        self.bg_text = fmt_hex(cur);
                        self.bg_bad = false;
                        self.fg_link = false;
                        self.touch();
                    }
                }
                if fg_side {
                    ui.add_space(4.0);
                    if kit::btn(ui, p, "swap", "").on_hover_text(t("Đổi chữ và nền")).clicked() {
                        std::mem::swap(&mut self.fg, &mut self.bg);
                        self.fg_text = fmt_hex(self.fg);
                        self.bg_text = fmt_hex(self.bg);
                        (self.fg_bad, self.bg_bad) = (false, false);
                        self.fg_link = false;
                        self.touch();
                    }
                    ui.add_space(4.0);
                }
            }
        });
        ui.checkbox(&mut self.fg_link, t("Màu chữ theo màu đang chọn"));
        ui.add_space(6.0);

        let (fg, bg) = (self.fg, self.bg);
        let shown_bg = bg.over(WHITE);
        let shown_fg = fg.over(shown_bg);
        egui::Frame::new().fill(c32(shown_bg)).stroke(Stroke::new(1.0, p.border)).corner_radius(8).inner_margin(egui::Margin::symmetric(14, 10)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new(t("Chữ thường 14px — Aa Bb Cc 0123")).size(14.0).color(c32(shown_fg)));
            ui.label(RichText::new(t("Chữ lớn 19px đậm — Aa Bb")).size(19.0).family(crate::theme::bold()).color(c32(shown_fg)));
        });
        ui.add_space(8.0);

        let ratio = contrast(fg, bg);
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new(format!("{} : 1", ratio_str(ratio))).family(crate::theme::bold()).size(22.0).color(p.fg));
            ui.add_space(8.0);
            for (label, need) in [(t("AA thường"), 4.5), (t("AA lớn"), 3.0), (t("AAA thường"), 7.0), (t("AAA lớn"), 4.5)] {
                pass_pill(ui, p, ratio >= need, label)
                .on_hover_text(tf(format!("Cần ít nhất {}:1", num(need, 1))));
            }
        });
        ui.label(small(t("Chữ lớn: từ 18pt (24px), hoặc 14pt (18.66px) đậm."), p));
        // APCA: the perceptual contrast proposed for WCAG 3, signed by polarity.
        let lc = apca(fg, bg);
        ui.add_space(4.0);
        ui.horizontal_wrapped(|ui| {
            ui.set_min_height(24.0);
            let col = match lc.abs() {
                x if x >= 60.0 => kit::GREEN,
                x if x >= 45.0 => AMBER,
                _ => kit::RED,
            };
            crate::icons::show(ui, if lc.abs() >= 45.0 { "check" } else { "alert" }, 13.0, col);
            ui.label(RichText::new(format!("APCA Lc {}", num(lc, 1))).family(crate::theme::semibold()).size(13.0).color(p.fg))
                .on_hover_text(t("Độ tương phản APCA (dự thảo WCAG 3): dương là chữ tối trên nền sáng, âm là chữ sáng trên nền tối. Lc 75 cho đoạn văn, 60 cho chữ nội dung, 45 cho tiêu đề lớn, 30 cho chữ phụ."));
            ui.label(small(apca_use(lc), p));
        });

        if ratio >= 7.0 {
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                crate::icons::show(ui, "ok", 15.0, kit::GREEN);
                ui.label(RichText::new(t("Đạt mọi mức WCAG")).color(p.fg2));
            });
            return;
        }
        let key = (fg.to_u8(), bg.to_u8());
        let fresh = self.suggest_cache.as_ref().is_some_and(|c| (c.0, c.1) == key);
        if !fresh {
            self.suggest_cache = Some((key.0, key.1, suggest(fg, bg, 4.5), suggest(fg, bg, 7.0)));
        }
        let (aa, aaa) = self.suggest_cache.as_ref().map_or((None, None), |c| (c.2, c.3));
        ui.add_space(8.0);
        ui.label(RichText::new(t("Màu chữ gần nhất đạt chuẩn")).size(12.0).family(crate::theme::semibold()).color(p.fg2));
        let mut apply = None;
        for (label, s) in [("AA 4.5:1", aa), ("AAA 7:1", aaa)] {
            let Some(s) = s else { continue };
            // Wrapped: in a narrow window the buttons go to the next line instead of past the card.
            ui.horizontal_wrapped(|ui| {
                ui.set_min_height(30.0);
                cell(ui, 56.0, label, egui::FontId::proportional(12.0), p.fg3);
                if swatch(ui, p, s, 24.0).on_hover_text(t("Dùng màu này")).clicked() {
                    apply = Some(s);
                }
                ui.label(RichText::new(fmt_hex(s)).monospace().color(p.fg));
                cell(ui, 50.0, &format!("{} : 1", ratio_str(contrast(s, bg))), egui::FontId::proportional(11.5), p.fg2);
                if kit::btn(ui, p, "check", t("Dùng")).clicked() {
                    apply = Some(s);
                }
                if kit::icon_btn(ui, p, "copy", t("Sao chép")).clicked() {
                    copy(ui, fmt_hex(s));
                }
            });
        }
        // AA has no suggestion when it already passes; AAA may be out of reach on a mid-grey background.
        if aaa.is_none() && ratio >= 4.5 {
            ui.label(small(t("Đã đạt AA. Không có màu chữ cùng sắc độ nào đạt AAA (7:1) trên nền này."), p));
        } else if aa.is_none() && aaa.is_none() {
            ui.label(small(t("Không tìm được màu chữ đạt chuẩn trên nền này"), p));
        } else if aaa.is_none() {
            ui.label(small(t("Không có màu chữ cùng sắc độ nào đạt AAA (7:1) trên nền này."), p));
        }
        if let Some(s) = apply {
            self.fg = s;
            self.fg_text = fmt_hex(s);
            self.fg_bad = false;
            if self.fg_link {
                self.set_color(s);
            }
        }
    }

    fn palette_ui(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let c = self.color();
        let mut rows: Vec<(&str, Vec<Rgba>)> = vec![
            (t("Thang 50–950"), scale(c).into_iter().map(|x| x.1).collect()),
            (t("Sáng dần (tint)"), tints(c)),
            (t("Tối dần (shade)"), shades(c)),
        ];
        for h in Harmony::ALL {
            rows.push((harmony_label(h), harmony(c, h)));
        }
        let mut pick = None;
        // The scale has a row of its own; the short rows after it go two by two when there is
        // room (one under the other they made a card 550 px tall, mostly empty).
        let (first, rest) = rows.split_at(1);
        for (label, colors) in first {
            Self::palette_row(ui, p, label, colors, &mut pick);
        }
        if ui.available_width() >= 520.0 {
            // As far from the scale as the pairs are from each other.
            ui.add_space(ui.spacing().item_spacing.y);
            for pair in rest.chunks(2) {
                ui.columns(2, |cols| {
                    for (col, (label, colors)) in cols.iter_mut().zip(pair) {
                        Self::palette_row(col, p, label, colors, &mut pick);
                    }
                });
            }
        } else {
            for (label, colors) in rest {
                Self::palette_row(ui, p, label, colors, &mut pick);
            }
        }
        match pick {
            Some((s, true)) => self.save_swatch(s),
            Some((s, false)) => self.set_color(s),
            None => {}
        }
    }

    /// One named row of generated colours; `pick` gets the clicked one (true: save it).
    fn palette_row(ui: &mut egui::Ui, p: &Palette, label: &str, colors: &[Rgba], pick: &mut Option<(Rgba, bool)>) {
        ui.label(small(label, p));
        swatch_row(ui, 30.0, 6.0, |ui| {
            for s in colors.iter().copied() {
                let r = swatch(ui, p, s, 30.0);
                r.context_menu(|ui| {
                    if ui.button(t("Sao chép mã")).clicked() {
                        copy(ui, fmt_hex(s));
                        ui.close();
                    }
                    if ui.button(t("Lưu màu")).clicked() {
                        *pick = Some((s, true));
                        ui.close();
                    }
                });
                if r.on_hover_text(tf(format!("{} — bấm để chọn, chuột phải để sao chép", fmt_hex(s)))).clicked() {
                    *pick = Some((s, false));
                }
            }
        });
        ui.add_space(6.0);
    }

    fn saved_ui(&mut self, ui: &mut egui::Ui, p: &Palette) {
        if self.swatches.is_empty() {
            ui.horizontal(|ui| {
                crate::icons::show(ui, "palette", 16.0, p.fg3);
                // A label in a plain row does not wrap: it ran past the 300 px card.
                ui.add(egui::Label::new(small(t("Chưa có màu nào. Bấm “Lưu màu” để giữ màu đang chọn."), p)).wrap());
            });
        } else {
            let mut load = None;
            let mut remove = None;
            swatch_row(ui, 28.0, 6.0, |ui| {
                for (i, s) in self.swatches.iter().enumerate() {
                    let r = swatch(ui, p, *s, 28.0);
                    if r.has_focus() && ui.input(|i| i.key_pressed(egui::Key::Delete)) {
                        remove = Some(i);
                    }
                    r.context_menu(|ui| {
                        if ui.button(t("Sao chép mã")).clicked() {
                            copy(ui, fmt_hex(*s));
                            ui.close();
                        }
                        if ui.button(t("Xoá")).clicked() {
                            remove = Some(i);
                            ui.close();
                        }
                    });
                    if r.on_hover_text(tf(format!("{} — bấm để chọn, chuột phải để xoá", fmt_hex(*s)))).clicked() {
                        load = Some(*s);
                    }
                }
            });
            if let Some(s) = load {
                self.set_color(s);
            }
            if let Some(i) = remove {
                // A single colour goes without asking (Delete key, menu), so it can be undone.
                self.swatch_undo = Some(self.swatches.clone());
                self.undo_pal_last = false;
                self.swatches.remove(i);
                self.touch();
            }
            ui.add_space(6.0);
            ui.label(small(&tf(format!("{} màu · Delete để xoá màu đang chọn bằng bàn phím", self.swatches.len())), p));
        }
        ui.add_space(6.0);
        ui.horizontal_wrapped(|ui| {
            if kit::btn(ui, p, "plus", t("Lưu màu đang chọn")).clicked() {
                self.save_swatch(self.color());
            }
            if !self.swatches.is_empty() && kit::btn(ui, p, "trash", t("Xoá tất cả")).on_hover_text(t("Xoá mọi màu đã lưu (có hỏi lại)")).clicked() {
                self.confirm = Some(Confirm::ClearSwatches);
            }
            if let Some(prev) = &self.swatch_undo {
                if kit::btn(ui, p, "history", t("Hoàn tác")).on_hover_text(tf(format!("Đưa lại {} màu đã lưu như trước lần xoá gần nhất (Ctrl+Z)", prev.len()))).clicked() {
                    self.undo_swatches();
                }
            }
        });
    }

    // ---- colour-blindness simulation ----

    fn cvd_ui(&mut self, ui: &mut egui::Ui, p: &Palette) {
        if let ExportSrc::Saved(i) = self.cvd_src {
            if i >= self.palettes.len() {
                self.cvd_src = ExportSrc::Scale;
            }
        }
        ui.horizontal_wrapped(|ui| {
            ui.label(small(t("Màu"), p));
            let mut src = self.cvd_src;
            self.src_combo(ui, "tb-color-cvd-src", &mut src);
            self.cvd_src = src;
        });
        let colors: Vec<Rgba> = self.entries_of(self.cvd_src).into_iter().map(|e| e.1).collect();
        if colors.is_empty() {
            ui.add_space(6.0);
            ui.label(small(t("Nguồn này chưa có màu nào."), p));
            return;
        }
        let key: Vec<[u8; 4]> = colors.iter().map(|c| c.to_u8()).collect();
        if self.cvd_cache.as_ref().is_none_or(|c| c.0 != key) {
            let pairs = Cvd::ALL.iter().map(|k| confusable_pairs(&colors, *k)).collect();
            self.cvd_cache = Some((key, pairs));
        }
        let pairs = self.cvd_cache.as_ref().map(|c| c.1.clone()).unwrap_or_default();
        ui.add_space(6.0);
        let rows: [(Option<Cvd>, &str, &str); 5] = [
            (None, t("Bình thường"), ""),
            (Some(Cvd::Protan), t("Mù đỏ (protanopia)"), t("Không thấy đỏ: khoảng 1% nam giới")),
            (Some(Cvd::Deutan), t("Mù lục (deuteranopia)"), t("Không thấy lục: phổ biến nhất, khoảng 5% nam giới")),
            (Some(Cvd::Tritan), t("Mù lam (tritanopia)"), t("Không thấy lam: rất hiếm")),
            (Some(Cvd::Achroma), t("Mù màu hoàn toàn"), t("Chỉ thấy độ sáng tối")),
        ];
        let mut pick = None;
        let label_w = if ui.available_width() > 420.0 { 172.0 } else { 104.0 };
        for (k, (kind, label, tip)) in rows.into_iter().enumerate() {
            ui.horizontal(|ui| {
                ui.set_min_height(28.0);
                ui.spacing_mut().item_spacing.x = 2.0;
                let (lr, lresp) = ui.allocate_exact_size(vec2(label_w, 26.0), Sense::hover());
                let shown_label = kit::elide(ui, label, label_w - 6.0, 12.0);
                ui.painter().text(pos2(lr.left(), lr.center().y), egui::Align2::LEFT_CENTER, shown_label, egui::FontId::proportional(12.0), if kind.is_none() { p.fg } else { p.fg2 });
                if !tip.is_empty() {
                    lresp.on_hover_text(format!("{label}\n{tip}"));
                }
                let n = colors.len() as f32;
                // Up to 64 colours must fit the card: thinner cells and gaps rather than cells
                // pushed past the right edge.
                let gap = if (ui.available_width() - (n - 1.0) * 2.0) / n < 6.0 { 1.0 } else { 2.0 };
                ui.spacing_mut().item_spacing.x = gap;
                let w = ((ui.available_width() - (n - 1.0) * gap) / n).clamp(2.0, 40.0);
                for (i, c) in colors.iter().enumerate() {
                    let shown = kind.map_or(*c, |kd| simulate(*c, kd));
                    let (r, resp) = ui.allocate_exact_size(vec2(w, 26.0), Sense::click());
                    if shown.a < 1.0 {
                        checker_round(ui, r, 6.0, 3.0);
                    }
                    ui.painter().rect_filled(r, 3.0, c32(shown));
                    // Outlined: near-white cells were lost on the light card. Thin cells have no room.
                    if w >= 8.0 {
                        ui.painter().rect_stroke(r, 3.0, Stroke::new(1.0, p.border), egui::StrokeKind::Inside);
                    }
                    let tip = if kind.is_some() { format!("{} · {} → {}", i + 1, fmt_hex(*c), fmt_hex(shown)) } else { format!("{} · {}", i + 1, fmt_hex(*c)) };
                    if resp.on_hover_text(tip).clicked() {
                        pick = Some(*c);
                    }
                }
            });
            if k > 0 {
                let list = pairs.get(k - 1).cloned().unwrap_or_default();
                if !list.is_empty() {
                    let shown: Vec<String> = list.iter().take(6).map(|(a, b)| format!("{}–{}", a + 1, b + 1)).collect();
                    let more = if list.len() > 6 { ", …" } else { "" };
                    ui.horizontal(|ui| {
                        // Close under the row it is about, not halfway to the next one.
                        ui.spacing_mut().interact_size.y = 18.0;
                        ui.add_space(label_w);
                        crate::icons::show(ui, "alert", 13.0, AMBER);
                        ui.add(egui::Label::new(small(&tf(format!("{} cặp khó phân biệt: {}{more}", list.len(), shown.join(", "))), p)).wrap());
                    });
                }
            }
        }
        ui.add_space(4.0);
        if pairs.iter().all(|v| v.is_empty()) {
            ui.horizontal(|ui| {
                crate::icons::show(ui, "ok", 14.0, kit::GREEN);
                ui.add(egui::Label::new(small(t("Mọi cặp màu vẫn phân biệt được với cả bốn kiểu mù màu"), p)).wrap());
            });
        }
        ui.add(egui::Label::new(small(t("Ô màu đánh số từ trái sang. Bấm một ô để chọn màu gốc. Mô phỏng theo Machado (2009), mức nặng nhất."), p)).wrap());
        if let Some(c) = pick {
            self.set_color(c);
        }
    }

    // ---- gradient builder ----

    /// The preview texture of the gradient at `size` points, drawn again only when it changed.
    fn grad_texture(&mut self, ctx: &egui::Context, size: Vec2) -> egui::TextureId {
        use std::hash::{Hash, Hasher};
        let (tw, th) = ((size.x.round() as usize).clamp(2, 720), (size.y.round() as usize).clamp(2, 200));
        let mut h = std::collections::hash_map::DefaultHasher::new();
        (self.grad_kind as u8, self.grad_angle.to_bits(), tw, th).hash(&mut h);
        for s in &self.grad_stops {
            (s.color.to_u8(), s.pos.to_bits()).hash(&mut h);
        }
        let key = h.finish();
        if let Some((k, tex)) = &self.grad_tex {
            if *k == key {
                return tex.id();
            }
        }
        let (w, hh) = (size.x.max(1.0) as f64, size.y.max(1.0) as f64);
        let mut px = Vec::with_capacity(tw * th * 4);
        let sorted = sorted_stops(&self.grad_stops);
        for y in 0..th {
            for x in 0..tw {
                let (fx, fy) = ((x as f64 + 0.5) * w / tw as f64, (y as f64 + 0.5) * hh / th as f64);
                px.extend_from_slice(&grad_at_sorted(&sorted, grad_t(self.grad_kind, self.grad_angle, w, hh, fx, fy)).to_u8());
            }
        }
        let img = egui::ColorImage::from_rgba_unmultiplied([tw, th], &px);
        match &mut self.grad_tex {
            Some((k, tex)) => {
                tex.set(img, egui::TextureOptions::LINEAR);
                *k = key;
                tex.id()
            }
            None => {
                let tex = ctx.load_texture("tb-color-gradient", img, egui::TextureOptions::LINEAR);
                let id = tex.id();
                self.grad_tex = Some((key, tex));
                id
            }
        }
    }

    fn gradient_ui(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let ctx = ui.ctx().clone();
        if self.grad_stops.len() < 2 {
            self.grad_stops = default_stops(self.color());
        }
        self.grad_sel = self.grad_sel.min(self.grad_stops.len() - 1);
        ui.horizontal_wrapped(|ui| {
            let before = (self.grad_kind, self.grad_angle);
            kit::seg(ui, p, &mut self.grad_kind, &[(GradKind::Linear, t("Tuyến tính")), (GradKind::Radial, t("Tròn")), (GradKind::Conic, t("Nón"))]);
            if self.grad_kind != GradKind::Radial {
                ui.add_space(6.0);
                ui.label(small(t("Góc"), p));
                ui.add_sized([72.0, 30.0], egui::DragValue::new(&mut self.grad_angle).range(0.0..=360.0).speed(1.0).suffix("°"));
                if kit::btn(ui, p, "refresh", "45°").on_hover_text(t("Xoay thêm 45°")).clicked() {
                    self.grad_angle = norm_hue(self.grad_angle + 45.0);
                }
            }
            if (self.grad_kind, self.grad_angle) != before {
                self.touch();
            }
        });
        ui.add_space(6.0);

        // The preview.
        let w = ui.available_width();
        let (rect, _) = ui.allocate_exact_size(vec2(w, 96.0), Sense::hover());
        checker(ui, rect, 8.0);
        let tex = self.grad_texture(&ctx, rect.size());
        ui.painter().image(tex, rect, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
        ui.painter().rect_stroke(rect, 2.0, Stroke::new(1.0, p.border), egui::StrokeKind::Outside);
        ui.add_space(4.0);

        // The stop bar: drag a stop to move it, click an empty spot to add one.
        let (bar, resp) = ui.allocate_exact_size(vec2(w, 26.0), Sense::click_and_drag());
        let inner = bar.shrink2(vec2(7.0, 0.0));
        let x_of = |pos: f64| inner.left() + inner.width() * (pos / 100.0) as f32;
        let pos_at = |x: f32| ((((x - inner.left()) / inner.width()).clamp(0.0, 1.0) as f64) * 1000.0).round() / 10.0;
        let track = Rect::from_min_max(pos2(inner.left(), bar.center().y - 4.0), pos2(inner.right(), bar.center().y + 4.0));
        checker(ui, track, 4.0);
        let samples: Vec<Color32> = (0..=40).map(|i| c32(grad_at(&self.grad_stops, i as f64 * 2.5))).collect();
        ui.painter().add(egui::Shape::mesh(hgrad(track, &samples)));
        ui.painter().rect_stroke(track, 2.0, Stroke::new(1.0, p.border), egui::StrokeKind::Outside);
        let hit = |x: f32, stops: &[Stop]| {
            stops.iter().enumerate().map(|(i, s)| (i, (x_of(s.pos) - x).abs())).filter(|(_, d)| *d <= 8.0).min_by(|a, b| a.1.total_cmp(&b.1)).map(|(i, _)| i)
        };
        let mut changed = false;
        if resp.drag_started() {
            // Where the button went down: a drag starts some pixels later, and after a quick
            // move the pointer was already off the stop, so nothing was dragged.
            if let Some(pt) = ctx.input(|i| i.pointer.press_origin()).or(resp.interact_pointer_pos()) {
                self.grad_drag = hit(pt.x, &self.grad_stops);
                if let Some(i) = self.grad_drag {
                    self.grad_sel = i;
                }
            }
        }
        if resp.dragged() {
            if let (Some(i), Some(pt)) = (self.grad_drag, resp.interact_pointer_pos()) {
                if let Some(s) = self.grad_stops.get_mut(i) {
                    s.pos = pos_at(pt.x);
                    changed = true;
                }
                ctx.set_cursor_icon(egui::CursorIcon::Grabbing);
            }
        }
        if resp.drag_stopped() {
            self.grad_drag = None;
        }
        if resp.clicked() {
            if let Some(pt) = resp.interact_pointer_pos() {
                match hit(pt.x, &self.grad_stops) {
                    Some(i) => self.grad_sel = i,
                    None if self.grad_stops.len() < MAX_STOPS => {
                        let pos = pos_at(pt.x);
                        self.grad_stops.push(Stop { color: grad_at(&self.grad_stops, pos).quantized(), pos });
                        self.grad_sel = self.grad_stops.len() - 1;
                        changed = true;
                    }
                    None => kit::toast(&ctx, kit::Kind::Info, tf(format!("Tối đa {MAX_STOPS} điểm màu"))),
                }
            }
        }
        // Keyboard on the focused bar: arrows move the selected stop, Delete removes it.
        let (dx, dy) = arrow_steps(ui, &resp);
        if dx + dy != 0.0 {
            if let Some(s) = self.grad_stops.get_mut(self.grad_sel) {
                s.pos = ((s.pos + (dx + dy) * 100.0).clamp(0.0, 100.0) * 10.0).round() / 10.0;
                changed = true;
            }
        }
        let del = resp.has_focus() && ui.input(|i| i.key_pressed(egui::Key::Delete));
        for (i, s) in self.grad_stops.iter().enumerate() {
            let x = x_of(s.pos);
            let r = Rect::from_center_size(pos2(x, bar.center().y), vec2(11.0, 22.0));
            let sel = i == self.grad_sel;
            ui.painter().rect_filled(r.expand(1.0), 4.0, Color32::from_black_alpha(90));
            ui.painter().rect(r, 3.5, c32(s.color.with_alpha(1.0)), Stroke::new(2.0, Color32::WHITE), egui::StrokeKind::Inside);
            if sel {
                ui.painter().rect_stroke(r.expand(2.5), 5.0, Stroke::new(2.0, p.accent), egui::StrokeKind::Outside);
            }
        }
        focus_ring(ui, p, &resp, bar, 4.0);
        resp.on_hover_text(t("Kéo điểm màu để dời; bấm chỗ trống để thêm điểm.\nKhi thanh đang được chọn: ←/→ dời điểm 1% (Shift: 10%), Delete xoá điểm."));

        // The selected stop.
        let i = self.grad_sel.min(self.grad_stops.len() - 1);
        let stop = self.grad_stops[i];
        if !self.grad_hex_edit && parse(&self.grad_hex).map(|c| c.to_u8()) != Some(stop.color.to_u8()) {
            self.grad_hex = fmt_hex(stop.color);
        }
        let mut remove = del;
        ui.add_space(6.0);
        ui.horizontal_wrapped(|ui| {
            ui.label(small(&tf(format!("Điểm {} / {}", i + 1, self.grad_stops.len())), p));
            if swatch(ui, p, stop.color, 30.0).on_hover_text(t("Mở màu này trong bộ chọn")).clicked() {
                self.set_color(stop.color);
            }
            let bad = !self.grad_hex.trim().is_empty() && parse(&self.grad_hex).is_none();
            let r = field(ui, &mut self.grad_hex, 110.0, "#000000", bad);
            self.grad_hex_edit = r.has_focus();
            if r.changed() {
                if let Some(c) = parse(&self.grad_hex) {
                    self.grad_stops[i].color = c;
                    changed = true;
                }
            }
            let mut pos = stop.pos;
            if ui.add_sized([72.0, 30.0], egui::DragValue::new(&mut pos).range(0.0..=100.0).speed(0.5).max_decimals(1).custom_formatter(|x, _| num(x, 1)).suffix("%")).on_hover_text(t("Vị trí")).changed() {
                self.grad_stops[i].pos = pos;
                changed = true;
            }
            if kit::btn(ui, p, "palette", "").on_hover_text(t("Dùng màu đang chọn cho điểm này")).clicked() {
                self.grad_stops[i].color = self.color().quantized();
                self.grad_hex = fmt_hex(self.grad_stops[i].color);
                changed = true;
            }
            let can_remove = self.grad_stops.len() > 2;
            let r = ui.add_enabled(can_remove, |ui: &mut egui::Ui| kit::btn(ui, p, "trash", ""));
            if r.on_hover_text(t("Xoá điểm này (Delete)")).on_disabled_hover_text(t("Cần ít nhất 2 điểm màu")).clicked() {
                remove = true;
            }
        });
        if remove && self.grad_stops.len() > 2 {
            self.grad_stops.remove(i);
            self.grad_sel = i.min(self.grad_stops.len() - 1);
            changed = true;
        }
        ui.add_space(4.0);
        ui.horizontal_wrapped(|ui| {
            let full = self.grad_stops.len() >= MAX_STOPS;
            let r = ui.add_enabled(!full, |ui: &mut egui::Ui| kit::btn(ui, p, "plus", t("Thêm điểm")));
            if r.on_hover_text(t("Thêm một điểm vào khoảng trống rộng nhất")).on_disabled_hover_text(tf(format!("Tối đa {MAX_STOPS} điểm màu"))).clicked() {
                let s = new_stop(&self.grad_stops);
                self.grad_stops.push(s);
                self.grad_sel = self.grad_stops.len() - 1;
                changed = true;
            }
            if kit::btn(ui, p, "swap", t("Đảo chiều")).clicked() {
                reverse_stops(&mut self.grad_stops);
                changed = true;
            }
            if kit::btn(ui, p, "sliders", t("Rải đều")).on_hover_text(t("Xếp các điểm cách đều nhau từ 0% đến 100%")).clicked() {
                let sel = self.grad_stops.get(self.grad_sel).copied();
                spread_stops(&mut self.grad_stops);
                self.grad_sel = sel.and_then(|s| self.grad_stops.iter().position(|x| x.color == s.color)).unwrap_or(0);
                changed = true;
            }
            if kit::btn(ui, p, "color", t("Từ màu đang chọn")).on_hover_text(t("Ba điểm: sáng hơn, màu đang chọn, tối hơn")).clicked() {
                let sc = scale(self.color());
                self.grad_stops = vec![Stop { color: sc[2].1, pos: 0.0 }, Stop { color: sc[5].1, pos: 50.0 }, Stop { color: sc[8].1, pos: 100.0 }];
                self.grad_sel = 0;
                changed = true;
            }
        });
        if changed {
            self.touch();
        }

        // The CSS.
        ui.add_space(6.0);
        let css = grad_css(self.grad_kind, self.grad_angle, &self.grad_stops);
        let line = format!("background: {css};");
        egui::Frame::new().fill(p.bg).stroke(Stroke::new(1.0, p.border)).corner_radius(6).inner_margin(8).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.add(egui::Label::new(RichText::new(&line).monospace().size(12.0).color(p.fg)).wrap().selectable(true));
        });
        ui.add_space(6.0);
        ui.horizontal_wrapped(|ui| {
            if kit::btn(ui, p, "copy", t("Sao chép CSS")).on_hover_text(t("Cả dòng background: …;")).clicked() {
                copy(ui, line.clone());
            }
            if kit::btn(ui, p, "code", t("Chỉ giá trị")).on_hover_text(t("Chỉ hàm …-gradient(), để dùng ở nơi khác")).clicked() {
                copy(ui, css.clone());
            }
        });
    }

    // ---- export and saved palettes ----

    /// The (key, colour) pairs of the export source, and its label.
    fn export_entries(&self) -> Vec<(String, Rgba)> {
        self.entries_of(self.export_src)
    }

    fn src_label(&self, src: ExportSrc) -> String {
        match src {
            ExportSrc::Scale => t("Thang 50–950").to_string(),
            ExportSrc::Harmony(h) => harmony_label(h).to_string(),
            ExportSrc::Swatches => t("Màu đã lưu").to_string(),
            ExportSrc::Saved(i) => self.palettes.get(i).map(|p| p.name.clone()).unwrap_or_default(),
        }
    }

    /// A drop-down of the colour sources (scale, harmonies, swatches, saved palettes).
    fn src_combo(&self, ui: &mut egui::Ui, id: &str, src: &mut ExportSrc) {
        egui::ComboBox::from_id_salt(id).selected_text(self.src_label(*src)).width(170.0).truncate().show_ui(ui, |ui| {
            ui.selectable_value(src, ExportSrc::Scale, t("Thang 50–950"));
            for h in Harmony::ALL {
                ui.selectable_value(src, ExportSrc::Harmony(h), harmony_label(h));
            }
            ui.selectable_value(src, ExportSrc::Swatches, t("Màu đã lưu"));
            for (i, pal) in self.palettes.iter().enumerate() {
                ui.selectable_value(src, ExportSrc::Saved(i), format!("▦ {}", pal.name));
            }
        });
    }

    fn entries_of(&self, src: ExportSrc) -> Vec<(String, Rgba)> {
        let numbered = |cs: Vec<Rgba>| cs.into_iter().enumerate().map(|(i, c)| ((i + 1).to_string(), c)).collect();
        match src {
            ExportSrc::Scale => scale(self.color()).into_iter().map(|(k, c)| (k.to_string(), c)).collect(),
            ExportSrc::Harmony(h) => numbered(harmony(self.color(), h)),
            ExportSrc::Swatches => numbered(self.swatches.clone()),
            ExportSrc::Saved(i) => numbered(self.palettes.get(i).map(|p| p.colors.iter().filter_map(|s| parse(s)).collect()).unwrap_or_default()),
        }
    }

    fn export_ui(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let ctx = ui.ctx().clone();
        if let ExportSrc::Saved(i) = self.export_src {
            if i >= self.palettes.len() {
                self.export_src = ExportSrc::Scale;
            }
        }
        ui.horizontal_wrapped(|ui| {
            ui.label(small(t("Nguồn"), p));
            let mut src = self.export_src;
            self.src_combo(ui, "tb-color-export-src", &mut src);
            self.export_src = src;
            ui.label(small(t("Tên"), p));
            let r = field(ui, &mut self.export_name, 120.0, "primary", false);
            if r.changed() {
                self.touch();
            }
        });
        ui.add_space(4.0);
        let before = self.export_fmt;
        kit::seg(ui, p, &mut self.export_fmt, &[(ExportFmt::Css, "CSS"), (ExportFmt::Scss, "SCSS"), (ExportFmt::TailwindJs, "Tailwind"), (ExportFmt::TailwindV4, "Tailwind v4"), (ExportFmt::Json, "JSON")]);
        if self.export_fmt != before {
            self.touch();
        }
        let entries = self.export_entries();
        if entries.is_empty() {
            ui.add_space(6.0);
            ui.label(small(t("Nguồn này chưa có màu nào."), p));
            return;
        }
        ui.add_space(6.0);
        let mut pick = None;
        swatch_row(ui, 26.0, 4.0, |ui| {
            for (k, c) in &entries {
                if swatch(ui, p, *c, 26.0).on_hover_text(format!("{k}: {}", hex_any(*c))).clicked() {
                    pick = Some(*c);
                }
            }
        });
        if let Some(c) = pick {
            self.set_color(c);
        }
        ui.add_space(6.0);
        let code = export_text(self.export_fmt, &self.export_name, &entries);
        egui::Frame::new().fill(p.bg).stroke(Stroke::new(1.0, p.border)).corner_radius(6).inner_margin(8).show(ui, |ui| {
            ui.set_width(ui.available_width());
            egui::ScrollArea::vertical().id_salt("tb-color-export-code").max_height(220.0).min_scrolled_height(220.0).show(ui, |ui| {
                ui.add(egui::Label::new(RichText::new(&code).monospace().size(12.0).color(p.fg)).selectable(true));
            });
        });
        ui.add_space(6.0);
        ui.horizontal_wrapped(|ui| {
            if kit::btn(ui, p, "copy", t("Sao chép")).clicked() {
                ctx.copy_text(code.clone());
                kit::toast(&ctx, kit::Kind::Ok, tf(format!("Đã sao chép {} màu", entries.len())));
            }
            if kit::btn(ui, p, "save", t("Lưu file…")).clicked() {
                let name = format!("{}.{}", css_ident(&self.export_name), self.export_fmt.ext());
                if let Some(path) = rfd::FileDialog::new().set_title(t("Lưu bảng màu")).set_file_name(name).save_file() {
                    match crate::theme::write_atomic(&path, &code) {
                        Ok(()) => kit::toast(&ctx, kit::Kind::Ok, tf(format!("Đã lưu {}", path.display()))),
                        Err(e) => kit::toast(&ctx, kit::Kind::Error, tf(format!("Không lưu được: {e}"))),
                    }
                }
            }
            // No divider left alone at a row's end.
            if ui.available_width() > 13.0 + 140.0 + 12.0 {
                kit::tb_sep(ui, p);
            }
            let w = 140.0;
            field(ui, &mut self.pal_name, w, t("Tên bảng màu"), false);
            let full = self.palettes.len() >= MAX_PALETTES;
            let r = ui.add_enabled(!full, |ui: &mut egui::Ui| kit::btn(ui, p, "save", t("Lưu bảng màu")));
            let r = r.on_hover_text(t("Giữ các màu này trong Bảng màu đã lưu")).on_disabled_hover_text(t("Đã đủ 32 bảng màu; hãy xoá bớt"));
            if r.clicked() {
                let name = self.save_palette(entries.iter().map(|(_, c)| fmt_hex8(*c)).collect());
                kit::toast(&ctx, kit::Kind::Ok, tf(format!("Đã lưu bảng màu {name}")));
            }
        });
    }

    /// Pasted CSS, Tailwind, JSON or a list of codes → a saved palette or saved colours.
    fn import_ui(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let ctx = ui.ctx().clone();
        if std::mem::take(&mut self.show_import) {
            ui.scroll_to_cursor(Some(egui::Align::Min));
        }
        ui.horizontal_wrapped(|ui| {
            let r = kit::btn(ui, p, "import", if self.import_open { t("Đóng nhập") } else { t("Nhập từ văn bản…") });
            if r.on_hover_text(t("Dán CSS, SCSS, Tailwind, JSON, mã Flutter / GLSL hoặc danh sách mã màu; mọi mã #hex, rgb(), hsl(), oklch(), Color(0x…), vec3() được lấy ra")).clicked() {
                self.import_open = !self.import_open;
            }
        });
        if !self.import_open {
            return;
        }
        ui.add_space(4.0);
        // A long paste scrolls in its box instead of pushing the colours found off the page.
        egui::ScrollArea::vertical().id_salt("tb-color-import").max_height(180.0).min_scrolled_height(180.0).show(ui, |ui| {
            ui.add(
                egui::TextEdit::multiline(&mut self.import_text)
                    .font(egui::TextStyle::Monospace)
                    .hint_text("--primary: #1e90ff;\n--accent: rgb(255 99 71);")
                    .desired_rows(4)
                    .desired_width(f32::INFINITY),
            );
        });
        if self.import_cache.as_ref().is_none_or(|c| c.0 != self.import_text) {
            self.import_cache = Some((self.import_text.clone(), extract_colors(&self.import_text, MAX_SWATCHES)));
        }
        let found = self.import_cache.as_ref().map(|c| c.1.clone()).unwrap_or_default();
        ui.add_space(4.0);
        if found.is_empty() {
            ui.label(small(if self.import_text.trim().is_empty() { t("Dán văn bản có mã màu vào ô trên.") } else { t("Không tìm thấy mã màu nào.") }, p));
            ui.add_space(6.0);
            return;
        }
        let mut pick = None;
        swatch_row(ui, 20.0, 3.0, |ui| {
            for c in &found {
                if swatch(ui, p, *c, 20.0).on_hover_text(fmt_hex(*c)).clicked() {
                    pick = Some(*c);
                }
            }
        });
        ui.label(small(&tf(format!("Tìm thấy {} màu", found.len())), p));
        ui.horizontal_wrapped(|ui| {
            let full = self.palettes.len() >= MAX_PALETTES;
            let r = ui.add_enabled(!full, |ui: &mut egui::Ui| kit::btn(ui, p, "save", t("Lưu bảng màu")));
            if r.on_hover_text(t("Giữ các màu này trong Bảng màu đã lưu")).on_disabled_hover_text(t("Đã đủ 32 bảng màu; hãy xoá bớt")).clicked() {
                let name = self.save_palette(found.iter().map(|c| fmt_hex8(*c)).collect());
                self.import_text.clear();
                self.import_open = false;
                kit::toast(&ctx, kit::Kind::Ok, tf(format!("Đã lưu bảng màu {name}")));
            }
            if kit::btn(ui, p, "plus", t("Thêm vào Màu đã lưu")).clicked() {
                let before = self.swatches.clone();
                let mut dropped = false;
                for c in found.iter().rev() {
                    self.save_swatch(*c);
                    dropped |= self.swatch_undo.is_some();
                }
                // Older colours pushed out of the full list come back with one undo.
                self.swatch_undo = dropped.then_some(before);
                kit::toast(&ctx, kit::Kind::Ok, tf(format!("Đã thêm {} màu", found.len())));
            }
        });
        if let Some(c) = pick {
            self.set_color(c);
        }
        ui.add_space(8.0);
    }

    fn palettes_ui(&mut self, ui: &mut egui::Ui, p: &Palette) {
        self.import_ui(ui, p);
        if let Some(gone) = &self.pal_undo {
            let (tip, full) = match gone {
                PalUndo::Palette(_, pal) => (tf(format!("Đưa lại bảng màu “{}” vừa xoá (Ctrl+Z)", pal.name)), t("Đã đủ 32 bảng màu; hãy xoá bớt")),
                PalUndo::Colour(_, _, c) => (tf(format!("Đưa lại màu {c} vừa bỏ khỏi bảng màu (Ctrl+Z)")), t("Bảng đã đủ 64 màu")),
            };
            let fits = gone.fits(&self.palettes);
            let r = ui.add_enabled(fits, |ui: &mut egui::Ui| kit::btn(ui, p, "history", t("Hoàn tác")));
            if r.on_hover_text(tip).on_disabled_hover_text(full).clicked() {
                self.undo_palette();
            }
            ui.add_space(6.0);
        }
        if self.palettes.is_empty() {
            ui.horizontal(|ui| {
                crate::icons::show(ui, "palette", 16.0, p.fg3);
                ui.add(egui::Label::new(small(t("Chưa có bảng màu nào. Dùng “Lưu bảng màu” ở thẻ Xuất CSS / Tailwind."), p)).wrap());
            });
            return;
        }
        let mut pick = None;
        let mut export = None;
        let cur = self.color().quantized();
        let mut rename = self.pal_rename.take();
        // Some(true): keep the typed name; Some(false): Esc.
        let mut renamed = None;
        // A colour to add to (Some) or take out of (None, with its place) a palette.
        let mut change: Option<(usize, Result<Rgba, usize>)> = None;
        for (i, pal) in self.palettes.iter().enumerate() {
            ui.horizontal(|ui| {
                ui.set_min_height(30.0);
                if let Some((_, text, focus)) = rename.as_mut().filter(|r| r.0 == i) {
                    let w = ui.available_width();
                    let r = field(ui, text, w, t("Tên bảng màu"), false);
                    if *focus {
                        r.request_focus();
                        *focus = false;
                    } else if r.lost_focus() {
                        renamed = Some(!ui.input(|i| i.key_pressed(egui::Key::Escape)));
                    }
                    return;
                }
                let w = ui.available_width() - 100.0;
                let name = RichText::new(kit::elide(ui, &pal.name, w.max(40.0), 12.5)).size(12.5).color(p.fg);
                let mut start = ui.add(egui::Label::new(name).selectable(false).sense(Sense::click())).on_hover_text(format!("{}\n{}", pal.name, t("Nhấp đúp để đổi tên"))).double_clicked();
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if kit::icon_btn(ui, p, "trash", t("Xoá bảng màu")).clicked() {
                        self.confirm = Some(Confirm::DeletePalette(i));
                    }
                    if kit::icon_btn(ui, p, "code", t("Xuất bảng màu này")).clicked() {
                        export = Some(i);
                    }
                    start |= kit::icon_btn(ui, p, "edit", t("Đổi tên bảng màu")).clicked();
                });
                if start {
                    rename = Some((i, pal.name.clone(), true));
                }
            });
            swatch_row(ui, 20.0, 3.0, |ui| {
                let mut has = false;
                for (k, s) in pal.colors.iter().enumerate() {
                    let Some(c) = parse(s) else { continue };
                    has |= c.to_u8() == cur.to_u8();
                    let r = swatch(ui, p, c, 20.0);
                    r.context_menu(|ui| {
                        if ui.button(t("Sao chép mã")).clicked() {
                            copy(ui, fmt_hex(c));
                            ui.close();
                        }
                        // The last colour stays: an empty palette is of no use.
                        if pal.colors.len() > 1 && ui.button(t("Bỏ khỏi bảng màu")).clicked() {
                            change = Some((i, Err(k)));
                            ui.close();
                        }
                    });
                    if r.on_hover_text(tf(format!("{} — bấm để chọn, chuột phải để sao chép", fmt_hex(c)))).clicked() {
                        pick = Some(c);
                    }
                }
                let can_add = !has && pal.colors.len() < MAX_SWATCHES;
                let add = ui.add_enabled(can_add, |ui: &mut egui::Ui| add_cell(ui, p, 20.0));
                if add.on_hover_text(tf(format!("Thêm {} vào bảng màu này", fmt_hex(cur)))).on_disabled_hover_text(t("Màu đang chọn đã có trong bảng này, hoặc bảng đã đủ 64 màu")).clicked() {
                    change = Some((i, Ok(cur)));
                }
            });
            ui.add_space(6.0);
        }
        self.pal_rename = rename;
        match renamed {
            Some(true) => self.commit_rename(),
            Some(false) => self.pal_rename = None,
            None => {}
        }
        if let Some((i, what)) = change {
            match what {
                Ok(c) => self.palettes[i].colors.push(fmt_hex8(c)),
                Err(k) => {
                    let gone = self.palettes[i].colors.remove(k);
                    self.pal_undo = Some(PalUndo::Colour(i, k, gone.clone()));
                    self.undo_pal_last = true;
                    kit::toast(ui.ctx(), kit::Kind::Info, tf(format!("Đã bỏ {gone} khỏi bảng màu")));
                }
            }
            self.touch();
        }
        if let Some(c) = pick {
            self.set_color(c);
        }
        if let Some(i) = export {
            self.export_src = ExportSrc::Saved(i);
            self.export_name = css_ident(&self.palettes[i].name);
            self.show_export = true;
            self.touch();
        }
    }

    /// Asks before clearing the swatches or deleting a palette.
    fn confirm_modal(&mut self, ctx: &egui::Context, p: &Palette) {
        let Some(what) = self.confirm else { return };
        let (title, body) = match what {
            Confirm::ClearSwatches => (t("Xoá mọi màu đã lưu?"), tf(format!("{} màu sẽ bị xoá. Nút Hoàn tác lấy lại được cho tới khi lưu màu mới hoặc đóng ứng dụng.", self.swatches.len()))),
            Confirm::DeletePalette(i) => match self.palettes.get(i) {
                Some(pal) => (t("Xoá bảng màu?"), tf(format!("Bảng màu “{}” ({} màu) sẽ bị xoá. Nút Hoàn tác lấy lại được cho tới khi đóng ứng dụng.", pal.name, pal.colors.len()))),
                None => {
                    self.confirm = None;
                    return;
                }
            },
        };
        let mut answer = None;
        egui::Modal::new(egui::Id::NULL.with("tb-color-confirm"))
            .frame(egui::Frame::new().fill(p.bg2).stroke(Stroke::new(1.0, p.border)).corner_radius(10).inner_margin(18))
            .show(ctx, |ui| {
                ui.set_max_width(400.0);
                ui.label(RichText::new(title).size(15.0).strong().color(p.fg));
                ui.add_space(6.0);
                ui.label(RichText::new(body).color(p.fg2));
                ui.add_space(12.0);
                ui.horizontal(|ui| {
                    if kit::danger_btn(ui, p, "trash", t("Xoá")).clicked() {
                        answer = Some(true);
                    }
                    if kit::btn(ui, p, "", t("Huỷ")).clicked() || ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                        answer = Some(false);
                    }
                });
            });
        match answer {
            Some(true) => {
                match what {
                    Confirm::ClearSwatches => {
                        self.swatch_undo = Some(std::mem::take(&mut self.swatches));
                        self.undo_pal_last = false;
                    }
                    Confirm::DeletePalette(i) => {
                        self.commit_rename();
                        // Kept (one level) so the delete can be undone.
                        self.pal_undo = Some(PalUndo::Palette(i, self.palettes.remove(i)));
                        self.undo_pal_last = true;
                        let shift = |s: ExportSrc| match s {
                            ExportSrc::Saved(j) if j == i => ExportSrc::Scale,
                            ExportSrc::Saved(j) if j > i => ExportSrc::Saved(j - 1),
                            other => other,
                        };
                        self.export_src = shift(self.export_src);
                        self.cvd_src = shift(self.cvd_src);
                    }
                }
                self.confirm = None;
                self.touch();
            }
            Some(false) => self.confirm = None,
            None => {}
        }
    }
}

fn harmony_label(h: Harmony) -> &'static str {
    match h {
        Harmony::Complementary => t("Bổ túc"),
        Harmony::Split => t("Bổ túc chia đôi"),
        Harmony::Triadic => t("Bộ ba"),
        Harmony::Analogous => t("Tương đồng"),
        Harmony::Tetradic => t("Bộ bốn"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rgb(r: u8, g: u8, b: u8) -> Rgba {
        Rgba::from_u8(r, g, b, 255)
    }

    fn close(a: f64, b: f64, eps: f64) -> bool {
        (a - b).abs() <= eps
    }

    fn near_u8(a: Rgba, b: Rgba, tol: i32) -> bool {
        a.to_u8().iter().zip(b.to_u8()).all(|(x, y)| (*x as i32 - y as i32).abs() <= tol)
    }

    const SAMPLES: [[u8; 4]; 10] = [
        [0, 0, 0, 255],
        [255, 255, 255, 255],
        [255, 0, 0, 255],
        [30, 144, 255, 255],
        [59, 130, 246, 128],
        [18, 52, 86, 255],
        [128, 128, 128, 0],
        [250, 128, 114, 64],
        [1, 254, 3, 255],
        [119, 119, 119, 255],
    ];

    #[test]
    fn parses_hex_forms() {
        assert_eq!(parse("#fff").unwrap().to_u8(), [255, 255, 255, 255]);
        assert_eq!(parse("#f008").unwrap().to_u8(), [255, 0, 0, 136]);
        assert_eq!(parse("#1E90FF").unwrap().to_u8(), [30, 144, 255, 255]);
        assert_eq!(parse("#1e90ff80").unwrap().to_u8(), [30, 144, 255, 128]);
        assert_eq!(parse("1e90ff").unwrap().to_u8(), [30, 144, 255, 255]);
        assert_eq!(parse("  #abc; ").unwrap().to_u8(), [0xaa, 0xbb, 0xcc, 255]);
        assert!(parse("#12345").is_none());
        assert!(parse("#ggg").is_none());
        assert!(parse("").is_none());
        assert!(parse("nope").is_none());
    }

    #[test]
    fn parses_functions() {
        assert_eq!(parse("rgb(30, 144, 255)").unwrap().to_u8(), [30, 144, 255, 255]);
        assert_eq!(parse("rgba(30,144,255,0.5)").unwrap().to_u8(), [30, 144, 255, 128]);
        assert_eq!(parse("rgb(30 144 255 / 50%)").unwrap().to_u8(), [30, 144, 255, 128]);
        assert_eq!(parse("rgb(100% 0% 0%)").unwrap().to_u8(), [255, 0, 0, 255]);
        assert_eq!(parse("RGB(255 0 0)").unwrap().to_u8(), [255, 0, 0, 255]);
        assert_eq!(parse("hsl(0, 100%, 50%)").unwrap().to_u8(), [255, 0, 0, 255]);
        assert_eq!(parse("hsl(120deg 100% 25%)").unwrap().to_u8(), [0, 128, 0, 255]);
        assert_eq!(parse("hsla(0.5turn, 100%, 50%, 0.25)").unwrap().to_u8(), [0, 255, 255, 64]);
        assert_eq!(parse("hsl(3.14159265rad 100% 50%)").unwrap().to_u8(), [0, 255, 255, 255]);
        assert_eq!(parse("hsv(240, 100%, 100%)").unwrap().to_u8(), [0, 0, 255, 255]);
        assert_eq!(parse("hsb(0 0% 50%)").unwrap().to_u8(), [128, 128, 128, 255]);
        assert_eq!(parse("oklch(100% 0 0)").unwrap().to_u8(), [255, 255, 255, 255]);
        assert_eq!(parse("oklch(0 0 0)").unwrap().to_u8(), [0, 0, 0, 255]);
        assert!(near_u8(parse("oklch(62.8% 0.2577 29.23)").unwrap(), rgb(255, 0, 0), 1));
        assert!(near_u8(parse("oklch(0.628 0.2577 29.23 / 0.5)").unwrap(), rgb(255, 0, 0).with_alpha(0.5), 1));
        assert_eq!(parse("255, 128, 0").unwrap().to_u8(), [255, 128, 0, 255]);
        assert!(parse("rgb(1, 2)").is_none());
        assert!(parse("rgb(1, 2, 3").is_none());
        assert!(parse("lab(50 20 30)").is_none());
    }

    #[test]
    fn parses_names() {
        assert_eq!(NAMES.len(), 148);
        assert_eq!(parse("rebeccapurple").unwrap().to_u8(), [0x66, 0x33, 0x99, 255]);
        assert_eq!(parse("DodgerBlue").unwrap().to_u8(), [30, 144, 255, 255]);
        assert_eq!(parse("transparent").unwrap().to_u8(), [0, 0, 0, 0]);
        assert_eq!(name_of(rgb(0, 255, 255)), Some("aqua"));
        assert_eq!(name_of(rgb(1, 2, 3)), None);
        assert_eq!(nearest_name(rgb(254, 1, 1)), "red");
        assert_eq!(nearest_name(rgb(31, 143, 250)), "dodgerblue");
    }

    #[test]
    fn formats() {
        let c = rgb(30, 144, 255);
        assert_eq!(fmt_hex(c), "#1e90ff");
        assert_eq!(fmt_hex8(c), "#1e90ffff");
        assert_eq!(fmt_rgb(c), "rgb(30, 144, 255)");
        assert_eq!(fmt_rgb(c.with_alpha(128.0 / 255.0)), "rgba(30, 144, 255, 0.502)");
        assert_eq!(fmt_hsl(rgb(255, 0, 0)), "hsl(0, 100%, 50%)");
        assert_eq!(fmt_hsv(rgb(0, 0, 255)), "hsv(240, 100%, 100%)");
        assert_eq!(fmt_hsl(rgb(255, 0, 0).with_alpha(0.5)), "hsla(0, 100%, 50%, 0.502)");
        assert_eq!(fmt_oklch(WHITE), "oklch(100% 0 0)");
        assert_eq!(fmt_oklch(rgb(255, 0, 0)), "oklch(62.8% 0.25768 29.23)");
        assert_eq!(num(-0.0001, 2), "0");
        assert_eq!(num(12.50, 2), "12.5");
    }

    #[test]
    fn round_trips() {
        for s in SAMPLES {
            let c = Rgba::from_u8(s[0], s[1], s[2], s[3]);
            assert_eq!(parse(&fmt_hex(c)).unwrap().to_u8(), s, "hex {s:?}");
            assert_eq!(parse(&fmt_hex8(c)).unwrap().to_u8(), s, "hex8 {s:?}");
            assert_eq!(parse(&fmt_rgb(c)).unwrap().to_u8(), s, "rgb {s:?}");
            assert_eq!(parse(&fmt_hsl(c)).unwrap().to_u8(), s, "hsl {s:?} {}", fmt_hsl(c));
            assert_eq!(parse(&fmt_hsv(c)).unwrap().to_u8(), s, "hsv {s:?} {}", fmt_hsv(c));
            assert_eq!(parse(&fmt_oklch(c)).unwrap().to_u8(), s, "oklch {s:?} {}", fmt_oklch(c));
            if let Some(n) = name_of(c) {
                assert_eq!(parse(n).unwrap().to_u8(), s);
            }
        }
    }

    #[test]
    fn conversions() {
        // HSL / HSV of known colours.
        let (h, s, l) = rgb_to_hsl(30.0 / 255.0, 144.0 / 255.0, 1.0);
        assert!(close(h, 209.6, 0.1) && close(s, 1.0, 1e-9) && close(l, 0.5588, 1e-3));
        let (h, s, v) = rgb_to_hsv(0.5, 0.25, 0.25);
        assert!(close(h, 0.0, 1e-9) && close(s, 0.5, 1e-9) && close(v, 0.5, 1e-9));
        assert_eq!(rgb_to_hsv(0.2, 0.2, 0.2), (0.0, 0.0, 0.2));
        // Every 8-bit-ish colour survives sRGB → HSL/HSV/OKLCH → sRGB.
        for r in (0..=255).step_by(17) {
            for g in (0..=255).step_by(51) {
                for b in (0..=255).step_by(85) {
                    let c = rgb(r as u8, g as u8, b as u8);
                    let (h, s, l) = rgb_to_hsl(c.r, c.g, c.b);
                    let (r2, g2, b2) = hsl_to_rgb(h, s, l);
                    assert!(close(r2, c.r, 1e-9) && close(g2, c.g, 1e-9) && close(b2, c.b, 1e-9));
                    let (h, s, v) = rgb_to_hsv(c.r, c.g, c.b);
                    let (r2, g2, b2) = hsv_to_rgb(h, s, v);
                    assert!(close(r2, c.r, 1e-9) && close(g2, c.g, 1e-9) && close(b2, c.b, 1e-9));
                    let (l, ch, h) = rgb_to_oklch(c);
                    let back = oklch_to_rgba(l, ch, h, 1.0);
                    assert!(close(back.r, c.r, 1e-6) && close(back.g, c.g, 1e-6) && close(back.b, c.b, 1e-6), "{c:?} {back:?}");
                }
            }
        }
        // OKLCH reference values (Ottosson / CSS Color 4).
        let (l, c, h) = rgb_to_oklch(rgb(255, 0, 0));
        assert!(close(l, 0.62796, 1e-4) && close(c, 0.25768, 1e-4) && close(h, 29.23, 0.02));
        let (l, c, _) = rgb_to_oklch(WHITE);
        assert!(close(l, 1.0, 1e-6) && close(c, 0.0, 1e-6));
        // Out of gamut: lightness and hue kept, chroma reduced into sRGB.
        let o = oklch_to_rgba(0.7, 0.4, 150.0, 1.0);
        let (l, _, h) = rgb_to_oklch(o);
        assert!(close(l, 0.7, 0.02) && close(h, 150.0, 4.0), "{o:?}");
        // Colours on the sRGB edge written with rounded oklch() numbers come back as themselves.
        for c in [rgb(0, 0, 255), rgb(0, 255, 0), rgb(255, 0, 255), rgb(255, 255, 0)] {
            assert!(near_u8(parse(&fmt_oklch(c)).unwrap(), c, 1), "{}", fmt_oklch(c));
        }
        // Lightness at the ends is white / black even with chroma; alpha is kept.
        assert_eq!(oklch_to_rgba(1.0, 0.3, 40.0, 0.5).to_u8(), [255, 255, 255, 128]);
        assert_eq!(oklch_to_rgba(0.0, 0.3, 40.0, 1.0).to_u8(), [0, 0, 0, 255]);
        // Never NaN on silly input.
        let z = oklch_to_rgba(0.5, 50.0, -720.0, 1.0);
        assert!([z.r, z.g, z.b].iter().all(|x| x.is_finite()));
        // The picker keeps its hue on greys.
        let prev = Hsva { h: 200.0, s: 0.5, v: 0.5, a: 1.0 };
        assert_eq!(Hsva::from_rgba(rgb(128, 128, 128), Some(prev)).h, 200.0);
        assert_eq!(Hsva::from_rgba(BLACK, Some(prev)).s, 0.5);
    }

    #[test]
    fn contrast_known_values() {
        assert!(close(contrast(BLACK, WHITE), 21.0, 1e-9));
        assert!(close(contrast(WHITE, WHITE), 1.0, 1e-9));
        assert!(close(contrast(rgb(0x76, 0x76, 0x76), WHITE), 4.54, 0.01));
        assert!(close(contrast(rgb(0x77, 0x77, 0x77), WHITE), 4.48, 0.01));
        assert!(close(contrast(rgb(0, 0, 255), WHITE), 8.59, 0.01));
        assert!(close(contrast(rgb(255, 0, 0), WHITE), 4.0, 0.01));
        // Symmetric for opaque colours.
        assert!(close(contrast(WHITE, rgb(0x59, 0x59, 0x59)), contrast(rgb(0x59, 0x59, 0x59), WHITE), 1e-12));
        // See-through black at 50 % on white looks like #808080.
        assert!(close(contrast(BLACK.with_alpha(0.5), WHITE), contrast(rgb(128, 128, 128), WHITE), 0.05));
    }

    #[test]
    fn suggestions_pass_and_stay_close() {
        let fg = rgb(0x77, 0x77, 0x77);
        let s = suggest(fg, WHITE, 4.5).unwrap();
        assert!(contrast(s, WHITE) >= 4.5);
        assert!(luminance(s) < luminance(fg));
        assert!(near_u8(s, fg, 4), "{}", fmt_hex(s));
        assert!(suggest(BLACK, WHITE, 7.0).is_none());
        let s = suggest(rgb(255, 0, 0), WHITE, 7.0).unwrap();
        assert!(contrast(s, WHITE) >= 7.0);
        let (_, _, h) = rgb_to_oklch(s);
        assert!(close(h, 29.2, 3.0));
        // On a dark background the nearest passing colour is lighter.
        let s = suggest(rgb(0x44, 0x44, 0x44), rgb(0x22, 0x22, 0x22), 4.5).unwrap();
        assert!(contrast(s, rgb(0x22, 0x22, 0x22)) >= 4.5 && luminance(s) > luminance(rgb(0x44, 0x44, 0x44)));
    }

    #[test]
    fn palettes() {
        let c = rgb(255, 0, 0);
        assert_eq!(tints(c).len(), 6);
        assert!(tints(c).windows(2).all(|w| luminance(w[1]) > luminance(w[0])));
        assert!(shades(c).windows(2).all(|w| luminance(w[1]) < luminance(w[0])));
        assert_eq!(harmony(c, Harmony::Complementary)[1].to_u8(), [0, 255, 255, 255]);
        let tri = harmony(c, Harmony::Triadic);
        assert_eq!(tri[1].to_u8(), [0, 255, 0, 255]);
        assert_eq!(tri[2].to_u8(), [0, 0, 255, 255]);
        assert_eq!(harmony(c, Harmony::Analogous).len(), 5);
        assert_eq!(harmony(c, Harmony::Analogous)[2], c);
        assert_eq!(rotate_hue(c.with_alpha(0.5), 180.0).a, 0.5);
    }

    #[test]
    fn saved_file_round_trips() {
        let s = Saved { swatches: vec!["#1e90ffff".into()], color: Some("#ff000080".into()), background: None, ..Default::default() };
        let back: Saved = serde_json::from_str(&serde_json::to_string(&s).unwrap()).unwrap();
        assert_eq!(back.swatches, s.swatches);
        assert_eq!(parse(back.color.as_deref().unwrap()).unwrap().to_u8(), [255, 0, 0, 128]);
        let empty: Saved = serde_json::from_str("{}").unwrap();
        assert!(empty.swatches.is_empty() && empty.color.is_none());
    }

    #[test]
    fn scale_runs_light_to_dark() {
        let c = rgb(0x3b, 0x82, 0xf6);
        let s = scale(c);
        assert_eq!(s.iter().map(|x| x.0).collect::<Vec<_>>(), vec![50, 100, 200, 300, 400, 500, 600, 700, 800, 900, 950]);
        assert_eq!(s[5].1.to_u8(), c.to_u8());
        assert!(s.windows(2).all(|w| luminance(w[0].1) > luminance(w[1].1)));
        assert_eq!(scale(c.with_alpha(0.5))[0].1.to_u8()[3], 128);
    }

    #[test]
    fn css_names() {
        assert_eq!(css_ident("Brand Blue!"), "brand-blue");
        assert_eq!(css_ident("  --a__b  "), "a-b");
        assert_eq!(css_ident("Màu chính"), "mu-chnh");
        assert_eq!(css_ident("9lives"), "c-9lives");
        assert_eq!(css_ident("!!!"), "color");
    }

    #[test]
    fn export_formats() {
        let e = vec![("50".to_string(), rgb(255, 255, 255)), ("500".to_string(), rgb(0x3b, 0x82, 0xf6).with_alpha(0.5))];
        assert_eq!(export_text(ExportFmt::Css, "Brand", &e), ":root {\n  --brand-50: #ffffff;\n  --brand-500: #3b82f680;\n}\n");
        assert_eq!(export_text(ExportFmt::TailwindV4, "brand", &e), "@theme {\n  --color-brand-50: #ffffff;\n  --color-brand-500: #3b82f680;\n}\n");
        let scss = export_text(ExportFmt::Scss, "brand", &e);
        assert!(scss.starts_with("$brand-50: #ffffff;\n$brand-500: #3b82f680;\n") && scss.contains("$brand: (\n  \"50\": #ffffff,"));
        let js = export_text(ExportFmt::TailwindJs, "brand", &e);
        assert!(js.contains("'brand': {\n          50: '#ffffff',\n          500: '#3b82f680',\n        },"));
        assert!(js.starts_with("/** @type"));
        let json = export_text(ExportFmt::Json, "brand", &e);
        let v: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert_eq!(v["brand"]["500"], "#3b82f680");
        // Steps stay in order.
        assert!(json.find("\"50\"").unwrap() < json.find("\"500\"").unwrap());
        assert_eq!(ExportFmt::TailwindJs.ext(), "js");
    }

    #[test]
    fn saved_palettes_round_trip_and_old_files_load() {
        let s = Saved {
            palettes: vec![NamedPalette { name: "Brand".into(), colors: vec!["#ff0000ff".into()] }],
            export_fmt: Some(ExportFmt::TailwindV4),
            export_name: Some("brand".into()),
            ..Default::default()
        };
        let back: Saved = serde_json::from_str(&serde_json::to_string(&s).unwrap()).unwrap();
        assert_eq!(back.palettes, s.palettes);
        assert_eq!(back.export_fmt, Some(ExportFmt::TailwindV4));
        let old: Saved = serde_json::from_str("{\"swatches\":[\"#000000ff\"]}").unwrap();
        assert!(old.palettes.is_empty() && old.export_fmt.is_none() && old.gradient.is_none());
    }

    #[test]
    fn colour_blindness_simulation() {
        // Greys, white and black look the same to everyone.
        for kind in Cvd::ALL {
            for g in [0u8, 77, 128, 200, 255] {
                assert!(near_u8(simulate(rgb(g, g, g), kind), rgb(g, g, g), 1), "{kind:?} {g}");
            }
            assert_eq!(simulate(rgb(255, 0, 0).with_alpha(0.5), kind).a, 0.5);
        }
        // Full colour blindness keeps only the luminance.
        let s = simulate(rgb(255, 0, 0), Cvd::Achroma);
        assert!(s.r == s.g && s.g == s.b);
        assert!(close(luminance(s), luminance(rgb(255, 0, 0)), 0.01));
        // Protanopes see red much darker than deuteranopes do.
        assert!(luminance(simulate(rgb(255, 0, 0), Cvd::Protan)) < luminance(simulate(rgb(255, 0, 0), Cvd::Deutan)));
        // Red and green look alike without green cones.
        assert!(delta_e(simulate(rgb(0xd0, 0x40, 0x30), Cvd::Deutan), simulate(rgb(0x70, 0x70, 0x20), Cvd::Deutan)) < delta_e(rgb(0xd0, 0x40, 0x30), rgb(0x70, 0x70, 0x20)) / 2.0);
        assert!(close(delta_e(WHITE, WHITE), 0.0, 1e-9));
        assert!(close(delta_e(BLACK, WHITE), 100.0, 0.1));
    }

    #[test]
    fn confusable_pairs_are_found() {
        // Two different hues of the same lightness merge into one grey.
        let a = oklch_to_rgba(0.6, 0.12, 30.0, 1.0).quantized();
        let b = oklch_to_rgba(0.6, 0.12, 200.0, 1.0).quantized();
        let colors = [a, b, BLACK];
        assert_eq!(confusable_pairs(&colors, Cvd::Achroma), vec![(0, 1)]);
        // Colours that already look alike are not reported, nor a light / dark pair.
        assert!(confusable_pairs(&[a, a], Cvd::Achroma).is_empty());
        assert!(confusable_pairs(&[WHITE, BLACK], Cvd::Deutan).is_empty());
        // A scale runs light to dark: every kind still tells its steps apart.
        let s: Vec<Rgba> = scale(rgb(0x3b, 0x82, 0xf6)).into_iter().map(|x| x.1).step_by(2).collect();
        for kind in Cvd::ALL {
            assert!(confusable_pairs(&s, kind).is_empty(), "{kind:?}");
        }
    }

    #[test]
    fn gradient_colours_and_positions() {
        let stops = vec![Stop { color: rgb(255, 0, 0), pos: 100.0 }, Stop { color: rgb(0, 0, 255), pos: 0.0 }];
        assert_eq!(grad_at(&stops, -5.0).to_u8(), [0, 0, 255, 255]);
        assert_eq!(grad_at(&stops, 100.0).to_u8(), [255, 0, 0, 255]);
        assert_eq!(grad_at(&stops, 50.0).to_u8(), [128, 0, 128, 255]);
        // Premultiplied: fading to transparent keeps the colour, not a grey.
        let fade = vec![Stop { color: rgb(255, 0, 0), pos: 0.0 }, Stop { color: rgb(0, 0, 255).with_alpha(0.0), pos: 100.0 }];
        let m = grad_at(&fade, 50.0);
        assert_eq!(m.to_u8(), [255, 0, 0, 128]);
        assert!(grad_at(&[], 10.0).a == 0.0);
        // Linear 90deg runs left to right; 180deg top to bottom; 0deg bottom to top.
        assert!(close(grad_t(GradKind::Linear, 90.0, 200.0, 100.0, 0.0, 50.0), 0.0, 1e-9));
        assert!(close(grad_t(GradKind::Linear, 90.0, 200.0, 100.0, 200.0, 50.0), 100.0, 1e-9));
        assert!(close(grad_t(GradKind::Linear, 180.0, 200.0, 100.0, 100.0, 0.0), 0.0, 1e-9));
        assert!(close(grad_t(GradKind::Linear, 0.0, 200.0, 100.0, 100.0, 0.0), 100.0, 1e-9));
        // 45deg: corners land exactly on 0 % and 100 % (CSS's magic corners).
        assert!(close(grad_t(GradKind::Linear, 45.0, 100.0, 100.0, 0.0, 100.0), 0.0, 1e-9));
        assert!(close(grad_t(GradKind::Linear, 45.0, 100.0, 100.0, 100.0, 0.0), 100.0, 1e-9));
        // Radial: centre 0 %, corners 100 %. Conic: clockwise from the top.
        assert!(close(grad_t(GradKind::Radial, 0.0, 200.0, 100.0, 100.0, 50.0), 0.0, 1e-9));
        assert!(close(grad_t(GradKind::Radial, 0.0, 200.0, 100.0, 0.0, 0.0), 100.0, 1e-9));
        assert!(close(grad_t(GradKind::Conic, 0.0, 100.0, 100.0, 100.0, 50.0), 25.0, 1e-9));
        assert!(close(grad_t(GradKind::Conic, 90.0, 100.0, 100.0, 100.0, 50.0), 0.0, 1e-9));
    }

    #[test]
    fn gradient_css_and_edits() {
        let mut stops = vec![Stop { color: rgb(255, 0, 0), pos: 100.0 }, Stop { color: rgb(0, 0, 255).with_alpha(0.5), pos: 0.0 }];
        assert_eq!(grad_css(GradKind::Linear, 90.0, &stops), "linear-gradient(90deg, #0000ff80 0%, #ff0000 100%)");
        assert_eq!(grad_css(GradKind::Radial, 10.0, &stops), "radial-gradient(circle, #0000ff80 0%, #ff0000 100%)");
        assert_eq!(grad_css(GradKind::Conic, 360.0, &stops), "conic-gradient(from 0deg, #0000ff80 0%, #ff0000 100%)");
        reverse_stops(&mut stops);
        assert_eq!((stops[0].pos, stops[1].pos), (0.0, 100.0));
        let s = new_stop(&stops);
        assert_eq!(s.pos, 50.0);
        stops.push(s);
        stops.push(Stop { color: WHITE, pos: 10.0 });
        spread_stops(&mut stops);
        assert_eq!(stops.iter().map(|s| s.pos).collect::<Vec<_>>(), vec![0.0, 33.3, 66.7, 100.0]);
        assert_eq!(stops[1].color, WHITE);
        // A gap at an end is filled too.
        let one_side = vec![Stop { color: BLACK, pos: 0.0 }, Stop { color: WHITE, pos: 20.0 }];
        assert_eq!(new_stop(&one_side).pos, 60.0);
    }

    #[test]
    fn saved_gradient_round_trips() {
        let s = Saved { gradient: Some(SavedGradient { kind: GradKind::Conic, angle: 45.0, stops: vec![("#ff0000ff".into(), 0.0), ("#0000ff80".into(), 100.0)] }), ..Default::default() };
        let back: Saved = serde_json::from_str(&serde_json::to_string(&s).unwrap()).unwrap();
        assert_eq!(back.gradient, s.gradient);
        assert_eq!(default_stops(rgb(0x3b, 0x82, 0xf6)).len(), 2);
    }

    #[test]
    fn apca_known_values() {
        // Reference values of the APCA-W3 0.0.98G-4g calculator.
        assert!(close(apca(BLACK, WHITE), 106.04, 0.05), "{}", apca(BLACK, WHITE));
        assert!(close(apca(WHITE, BLACK), -107.88, 0.05), "{}", apca(WHITE, BLACK));
        assert!(close(apca(rgb(0x88, 0x88, 0x88), WHITE), 63.06, 0.1), "{}", apca(rgb(0x88, 0x88, 0x88), WHITE));
        assert!(apca(WHITE, rgb(0x88, 0x88, 0x88)) < -45.0);
        assert_eq!(apca(WHITE, WHITE), 0.0);
        assert_eq!(apca(rgb(0x77, 0x77, 0x77), rgb(0x78, 0x78, 0x78)), 0.0);
        // See-through text is composited first: transparent text has no contrast.
        assert_eq!(apca(BLACK.with_alpha(0.0), WHITE), 0.0);
        assert_eq!(apca_use(-95.0), apca_use(95.0));
    }

    #[test]
    fn platform_formats_round_trip() {
        let c = rgb(30, 144, 255);
        assert_eq!(fmt_android(c), "#FF1E90FF");
        assert_eq!(fmt_flutter(c.with_alpha(128.0 / 255.0)), "Color(0x801E90FF)");
        assert_eq!(fmt_swiftui(c), "Color(red: 0.118, green: 0.565, blue: 1)");
        assert_eq!(fmt_swiftui(BLACK.with_alpha(0.5)), "Color(red: 0, green: 0, blue: 0, opacity: 0.502)");
        for s in SAMPLES {
            let c = Rgba::from_u8(s[0], s[1], s[2], s[3]);
            assert_eq!(parse(&fmt_flutter(c)).unwrap().to_u8(), s, "{}", fmt_flutter(c));
        }
        assert_eq!(parse("0x1e90ff").unwrap().to_u8(), [30, 144, 255, 255]);
        assert_eq!(parse("0x801E90FF").unwrap().to_u8(), [30, 144, 255, 128]);
        assert_eq!(parse("const Color(0xFF1E90FF),").unwrap().to_u8(), [30, 144, 255, 255]);
        assert!(parse("0x12345").is_none() && parse("Color(0xzz1E90FF)").is_none() && parse("color()").is_none());
        // Multibyte text after 0x never panics.
        assert!(parse("0xé123456").is_none());
    }

    #[test]
    fn glsl_format_round_trips() {
        assert_eq!(fmt_glsl(rgb(30, 144, 255)), "vec3(0.118, 0.565, 1.0)");
        assert_eq!(fmt_glsl(BLACK.with_alpha(0.5)), "vec4(0.0, 0.0, 0.0, 0.502)");
        for s in SAMPLES {
            let c = Rgba::from_u8(s[0], s[1], s[2], s[3]);
            assert_eq!(parse(&fmt_glsl(c)).unwrap().to_u8(), s, "{}", fmt_glsl(c));
        }
        assert_eq!(parse("vec3(1, 0.5, 0)").unwrap().to_u8(), [255, 128, 0, 255]);
        // Channels are 0..1 numbers: percentages and too few values are not read.
        assert!(parse("vec3(100%, 0, 0)").is_none() && parse("vec3(1, 0)").is_none());
    }

    #[test]
    fn many_unclosed_calls_do_not_stall_the_scan() {
        let text = format!("{} #abc", "rgb(".repeat(50_000));
        let t0 = std::time::Instant::now();
        assert_eq!(extract_colors(&text, 64).len(), 1);
        assert!(t0.elapsed() < Duration::from_secs(2), "{:?}", t0.elapsed());
        // A ")" within reach still closes the call.
        assert_eq!(extract_colors(&format!("rgb(1, 2, 3{})", " ".repeat(60)), 64).len(), 1);
    }

    #[test]
    fn flutter_glsl_and_hsb_are_found_in_pasted_text() {
        let code = "const primary = Color(0xFF1E90FF);\nvec3 c = vec3(1.0, 0.5, 0.0);\nhsb(0 0% 50%)";
        let found: Vec<[u8; 4]> = extract_colors(code, 64).into_iter().map(|c| c.to_u8()).collect();
        assert_eq!(found, vec![[30, 144, 255, 255], [255, 128, 0, 255], [128, 128, 128, 255]]);
        // CSS color() spaces are not read, and a word ending in "color(" is not a call.
        assert!(extract_colors("color(display-p3 1 0 0) mycolor(0xFF000000)", 64).is_empty());
    }

    #[test]
    fn undone_palette_goes_back_in_place() {
        let pal = |n: &str| NamedPalette { name: n.into(), colors: vec![] };
        let mut list = vec![pal("a"), pal("c")];
        assert_eq!(reinsert_palette(&mut list, 1, pal("b")), 1);
        assert_eq!(list.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), vec!["a", "b", "c"]);
        // The list got shorter meanwhile: it goes at the end.
        let mut short = vec![pal("a")];
        assert_eq!(reinsert_palette(&mut short, 5, pal("z")), 1);
        // Sources pointing at later palettes follow them.
        assert_eq!(shift_for_insert(ExportSrc::Saved(1), 1), ExportSrc::Saved(2));
        assert_eq!(shift_for_insert(ExportSrc::Saved(0), 1), ExportSrc::Saved(0));
        assert_eq!(shift_for_insert(ExportSrc::Swatches, 0), ExportSrc::Swatches);
    }

    #[test]
    fn colours_are_found_in_pasted_text() {
        let css = ":root {\n  --primary: #1e90ff;\n  --accent: rgb(255 99 71);\n  --soft: hsl(0 0% 100% / 50%);\n  --dup: #1E90FF;\n  --short:#f00\n}";
        let found: Vec<String> = extract_colors(css, 64).into_iter().map(fmt_hex8).collect();
        assert_eq!(found, vec!["#1e90ffff", "#ff6347ff", "#ffffff80", "#ff0000ff"]);
        // Tailwind / JSON style values, and a list of bare codes.
        let tw = "colors: { brand: { 50: '#eff6ff', 500: \"#3b82f6\" } }";
        assert_eq!(extract_colors(tw, 64).len(), 2);
        assert_eq!(extract_colors("#000 #fff #abcdef #11223344", 64).len(), 4);
        // Not colours: wrong lengths, ids inside words, HTML entities, an unclosed call.
        assert!(extract_colors("#12345 #1234567 issue#123 &#123; a#fff rgb(1, 2", 64).is_empty());
        // oklch() is read; a word ending in "rgb(" is not a call.
        assert_eq!(extract_colors("oklch(65% 0.18 250)", 64).len(), 1);
        assert!(extract_colors("xrgb(1,2,3)", 64).is_empty());
        // The limit holds.
        assert_eq!(extract_colors("#100 #200 #300 #400", 2).len(), 2);
        assert!(extract_colors("", 64).is_empty());
    }

    #[test]
    fn names_are_offered_while_typing() {
        let names = |q: &str, n: usize| name_matches(q, n).into_iter().map(|x| x.0).collect::<Vec<_>>();
        assert_eq!(names("toma", 8), ["tomato"]);
        // The full name alone is not worth a list; one letter or a hex code neither.
        assert!(names("tomato", 8).is_empty());
        assert!(names("t", 8).is_empty() && names("#1e90ff", 8).is_empty() && names("đỏ", 8).is_empty());
        // Names that start with the text come first.
        assert_eq!(names("Blue", 3), ["blue", "blueviolet", "aliceblue"]);
    }

    #[test]
    fn black_reads_better_on_a_see_through_colour_over_white() {
        assert!(white_reads_better(rgb(0x11, 0x18, 0x27)) && !white_reads_better(WHITE));
        // Black at 20 % on white is a light grey.
        assert!(!white_reads_better(BLACK.with_alpha(0.2)));
        assert!(!white_reads_better(parse("#e11d48b0").unwrap()));
    }

    #[test]
    fn a_ratio_is_not_rounded_up_to_a_pass() {
        assert_eq!(ratio_str(4.497), "4.49");
        assert_eq!(ratio_str(4.5), "4.5");
        assert_eq!(ratio_str(21.0), "21");
    }

    #[test]
    fn a_colour_taken_out_keeps_its_palette_after_a_new_one() {
        let pal = |n: usize| NamedPalette { name: "x".into(), colors: vec!["#000000ff".into(); n] };
        let u = PalUndo::Colour(0, 1, "#ffffffff".into()).after_new_first();
        assert_eq!(u, PalUndo::Colour(1, 1, "#ffffffff".into()));
        assert!(u.fits(&[pal(1), pal(2)]));
        assert!(!u.fits(&[pal(1), pal(MAX_SWATCHES)]) && !u.fits(&[pal(1)]));
    }

    #[test]
    fn recent_colours_are_newest_first_and_never_twice() {
        let mut l = Vec::new();
        for i in 0..15 {
            push_recent(&mut l, rgb(i, 0, 0));
        }
        assert_eq!(l.len(), MAX_RECENT);
        assert_eq!((l[0].to_u8(), l[11].to_u8()), ([14, 0, 0, 255], [3, 0, 0, 255]));
        push_recent(&mut l, rgb(3, 0, 0));
        assert_eq!((l.len(), l[0].to_u8(), l[11].to_u8()), (MAX_RECENT, [3, 0, 0, 255], [4, 0, 0, 255]));
    }

    #[test]
    fn a_full_swatch_list_says_when_it_drops_one() {
        let mut list = Vec::new();
        for i in 0..MAX_SWATCHES {
            assert!(!push_swatch(&mut list, rgb(i as u8, 0, 0)));
        }
        // Already there: it moves up, nothing is lost.
        assert!(!push_swatch(&mut list, rgb(0, 0, 0)));
        assert_eq!((list.len(), list[0]), (MAX_SWATCHES, rgb(0, 0, 0)));
        // A new one pushes out the oldest, now (1, 0, 0).
        assert!(push_swatch(&mut list, rgb(200, 0, 0)));
        assert_eq!(list.len(), MAX_SWATCHES);
        assert!(!list.contains(&rgb(1, 0, 0)));
    }
}
