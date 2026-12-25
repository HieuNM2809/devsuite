//! Toolbox page "Mã hoá": encode / decode text (Base64, URL, HTML entities, Unicode escapes, Hex),
//! read a JWT (and check an HS256/384/512 signature with a secret typed in, never sent anywhere),
//! hash text or a file (MD5, SHA-1, SHA-256/384/512, CRC-32, plus the SRI value) and HMAC. Base64 that decodes to an image is
//! previewed, and a URL is split into its parts. Everything converts live as you type; file reads
//! and file hashes run on a worker thread with progress.
//! Also: Base32 / Base58 / Ascii85, a JWT builder that signs HS256/384/512 locally, and decoded
//! bytes that are gzip / zlib (or raw deflate) are inflated by a small built-in decoder.

use crate::i18n::{t, tf};
use crate::kit;
use crate::theme::Palette;
use base64::Engine as _;
use eframe::egui::{self, Color32, RichText, Stroke};
use serde::{Deserialize, Serialize};
use sha2::Digest as _;
use std::io::Read;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

/// The biggest file turned into Base64 / Hex text: beyond that the text is too big to show.
const MAX_TEXT_FILE: u64 = 10 * 1024 * 1024;
/// How much of a long result the read-only view shows (the copy and save buttons take it all).
const PREVIEW: usize = 200_000;
const AMBER: Color32 = Color32::from_rgb(0xd9, 0x8e, 0x1c);

// ---------- options ----------

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default, Debug)]
enum Mode {
    #[default]
    Base64,
    Url,
    Html,
    Unicode,
    Hex,
    BaseN,
    Jwt,
    Hash,
    Hmac,
}

/// The alphabet of the "Base32/58/85" mode.
#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default, Debug)]
pub enum BaseKind {
    #[default]
    B32,
    B58,
    A85,
}

/// Whether decoded bytes are decompressed: gzip / zlib when recognised, raw deflate always, or not.
#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default, Debug)]
pub enum Inflate {
    Off,
    #[default]
    Auto,
    Raw,
}

/// The hash behind HMAC.
#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default, Debug)]
pub enum HmacAlgo {
    Md5,
    Sha1,
    #[default]
    Sha256,
    Sha384,
    Sha512,
}

impl HmacAlgo {
    pub fn name(self) -> &'static str {
        match self {
            HmacAlgo::Md5 => "MD5",
            HmacAlgo::Sha1 => "SHA-1",
            HmacAlgo::Sha256 => "SHA-256",
            HmacAlgo::Sha384 => "SHA-384",
            HmacAlgo::Sha512 => "SHA-512",
        }
    }
}

impl Mode {
    fn is_codec(self) -> bool {
        matches!(self, Mode::Base64 | Mode::Url | Mode::Html | Mode::Unicode | Mode::Hex | Mode::BaseN)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default, Debug)]
enum Dir {
    #[default]
    Encode,
    Decode,
}

/// What the page keeps between runs (native-tb-encode.json): the mode and its options.
#[derive(Clone, PartialEq, Serialize, Deserialize, Debug)]
#[serde(default)]
struct Opts {
    mode: Mode,
    dir: Dir,
    b64_url: bool,
    b64_pad: bool,
    /// Base64 output broken into lines of this many characters (76 MIME, 64 PEM); 0 = one line.
    b64_wrap: usize,
    url_full: bool,
    url_plus: bool,
    html_ascii: bool,
    uni_brace: bool,
    hex_sep: bool,
    hex_upper: bool,
    hash_upper: bool,
    /// Hashes shown as Base64 of their bytes (wins over `hash_upper`).
    hash_b64: bool,
    hash_file: bool,
    hmac_key_hex: bool,
    /// The HMAC key is typed as Base64 (wins over `hmac_key_hex`).
    hmac_key_b64: bool,
    hmac_algo: HmacAlgo,
    /// The JWT secret is typed as Base64 (else as text).
    jwt_key_b64: bool,
    /// The alphabet of the Base32/58/85 mode.
    basen: BaseKind,
    b32_pad: bool,
    /// Ascii85 wrapped in `<~ … ~>` (Adobe).
    a85_wrap: bool,
    /// Decompress decoded bytes (Base64 / Hex / Base32/58/85 decode).
    inflate: Inflate,
    /// Show decoded bytes as hex whatever they are.
    out_hex: bool,
    /// JWT mode builds and signs a token instead of reading one.
    jwt_build: bool,
    /// The HMAC hash the builder signs with (SHA-256 / 384 / 512).
    jwt_alg: HmacAlgo,
    /// Base64 encode gives a whole `data:<mime>;base64,…` URL.
    b64_data_url: bool,
    /// Line breaks of the text hashed (Hash) or signed (HMAC).
    eol: Eol,
}

impl Default for Opts {
    fn default() -> Self {
        Opts {
            mode: Mode::Base64,
            dir: Dir::Encode,
            b64_url: false,
            b64_pad: true,
            b64_wrap: 0,
            url_full: false,
            url_plus: false,
            html_ascii: false,
            uni_brace: false,
            hex_sep: false,
            hex_upper: false,
            hash_upper: false,
            hash_b64: false,
            hash_file: false,
            hmac_key_hex: false,
            hmac_key_b64: false,
            hmac_algo: HmacAlgo::Sha256,
            jwt_key_b64: false,
            basen: BaseKind::B32,
            b32_pad: true,
            a85_wrap: false,
            inflate: Inflate::Auto,
            out_hex: false,
            jwt_build: false,
            jwt_alg: HmacAlgo::Sha256,
            b64_data_url: false,
            eol: Eol::Keep,
        }
    }
}

fn saved_path() -> PathBuf {
    devsuite_server::default_data_dir().join("native-tb-encode.json")
}

fn load_opts() -> Opts {
    // A test starts from the defaults, not from the user's settings.
    if cfg!(test) {
        return Opts::default();
    }
    std::fs::read_to_string(saved_path()).ok().and_then(|t| serde_json::from_str::<Opts>(t.trim_start_matches('\u{feff}')).ok()).unwrap_or_default()
}

fn save_opts(o: &Opts) {
    // A screenshot run or a test never writes the user's settings.
    if cfg!(test) || std::env::var_os("DEVSUITE_NATIVE_SHOT").is_some() {
        return;
    }
    if let Ok(t) = serde_json::to_string(o) {
        let _ = crate::theme::write_atomic(&saved_path(), &t);
    }
}

// ---------- codecs ----------

/// Base64 of `data`: the standard or URL-safe alphabet, with or without `=` padding.
pub fn b64_encode(data: &[u8], url: bool, pad: bool) -> String {
    use base64::engine::general_purpose as gp;
    match (url, pad) {
        (false, true) => gp::STANDARD.encode(data),
        (false, false) => gp::STANDARD_NO_PAD.encode(data),
        (true, true) => gp::URL_SAFE.encode(data),
        (true, false) => gp::URL_SAFE_NO_PAD.encode(data),
    }
}

/// Decodes Base64 in either alphabet, with or without padding; whitespace and a `data:…;base64,`
/// prefix are skipped. Errors say which character and where.
pub fn b64_decode(s: &str) -> Result<Vec<u8>, String> {
    use base64::engine::general_purpose as gp;
    let body = match s.trim_start().strip_prefix("data:") {
        Some(rest) => {
            let (meta, b) = rest.split_once(',').ok_or_else(|| t("Data URL thiếu dấu phẩy trước dữ liệu").to_string())?;
            // "data:text/plain,hello%20x" is percent-encoded text, not Base64.
            if !meta.trim_end().to_ascii_lowercase().ends_with(";base64") {
                return Err(t("Data URL này không chứa Base64 (thiếu ;base64): dùng chế độ URL để giải mã").to_string());
            }
            b
        }
        None => s,
    };
    // Positions in the errors count from the start of the input, a data URL's prefix included.
    let off = s[..s.len() - body.len()].chars().count();
    let (mut std_chars, mut url_chars, mut pads) = (false, false, 0usize);
    let mut clean = String::with_capacity(body.len());
    for (i, c) in body.chars().enumerate() {
        if c.is_whitespace() {
            continue;
        }
        match c {
            'A'..='Z' | 'a'..='z' | '0'..='9' if pads == 0 => {}
            '+' | '/' if pads == 0 => std_chars = true,
            '-' | '_' if pads == 0 => url_chars = true,
            '=' => {
                pads += 1;
                continue;
            }
            _ if pads > 0 => return Err(tf(format!("Dấu '=' chỉ được ở cuối (ký tự {})", off + i + 1))),
            _ => return Err(tf(format!("Ký tự không hợp lệ '{}' ở vị trí {}", c.escape_default(), off + i + 1))),
        }
        clean.push(c);
    }
    if std_chars && url_chars {
        return Err(t("Lẫn cả hai bảng chữ: '+' '/' (chuẩn) và '-' '_' (URL-safe)").to_string());
    }
    if pads > 2 || (pads > 0 && (clean.len() + pads) % 4 != 0) {
        return Err(t("Số dấu '=' ở cuối không đúng").to_string());
    }
    if clean.len() % 4 == 1 {
        return Err(t("Độ dài không hợp lệ: thiếu hoặc thừa một ký tự").to_string());
    }
    let engine = if url_chars { &gp::URL_SAFE_NO_PAD } else { &gp::STANDARD_NO_PAD };
    engine.decode(clean.as_bytes()).map_err(|e| match e {
        base64::DecodeError::InvalidLastSymbol(..) => t("Ký tự cuối không hợp lệ (dữ liệu bị cắt?)").to_string(),
        other => tf(format!("Base64 không hợp lệ: {other}")),
    })
}

/// Percent-encoding like JavaScript: `encodeURIComponent` (component) or `encodeURI` (full URL,
/// keeps `; , / ? : @ & = + $ #`).
pub fn url_encode(s: &str, full: bool) -> String {
    let mut out = String::with_capacity(s.len() * 3 / 2);
    for b in s.bytes() {
        let keep = b.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&b) || (full && b";,/?:@&=+$#".contains(&b));
        if keep {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// Decodes `%XX` escapes (and `+` as a space when `plus`); the bytes must be UTF-8.
pub fn url_decode(s: &str, plus: bool) -> Result<String, String> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'%' => {
                // The digits are checked first: from_str_radix alone takes "%+1" as 1.
                let hex = b.get(i + 1..i + 3).filter(|h| h.iter().all(u8::is_ascii_hexdigit)).and_then(|h| std::str::from_utf8(h).ok()).and_then(|h| u8::from_str_radix(h, 16).ok());
                match hex {
                    Some(v) => {
                        out.push(v);
                        i += 3;
                        continue;
                    }
                    None => return Err(tf(format!("'%' ở vị trí {} không theo sau bởi 2 chữ số hex", s[..i].chars().count() + 1))),
                }
            }
            b'+' if plus => out.push(b' '),
            c => out.push(c),
        }
        i += 1;
    }
    String::from_utf8(out).map_err(|e| tf(format!("Kết quả không phải UTF-8 hợp lệ (byte lỗi ở vị trí {} sau khi giải mã)", e.utf8_error().valid_up_to() + 1)))
}

/// Escapes `& < > " '`; with `ascii` every non-ASCII character becomes `&#xHEX;` too.
pub fn html_encode(s: &str, ascii: bool) -> String {
    let mut out = String::with_capacity(s.len() + s.len() / 8);
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            c if ascii && !c.is_ascii() => out.push_str(&format!("&#x{:X};", c as u32)),
            c => out.push(c),
        }
    }
    out
}

/// The names of U+00A0 to U+00FF, in order (HTML 4 Latin-1).
const LATIN1: [&str; 96] = [
    "nbsp", "iexcl", "cent", "pound", "curren", "yen", "brvbar", "sect", "uml", "copy", "ordf", "laquo", "not", "shy", "reg", "macr",
    "deg", "plusmn", "sup2", "sup3", "acute", "micro", "para", "middot", "cedil", "sup1", "ordm", "raquo", "frac14", "frac12", "frac34", "iquest",
    "Agrave", "Aacute", "Acirc", "Atilde", "Auml", "Aring", "AElig", "Ccedil", "Egrave", "Eacute", "Ecirc", "Euml", "Igrave", "Iacute", "Icirc", "Iuml",
    "ETH", "Ntilde", "Ograve", "Oacute", "Ocirc", "Otilde", "Ouml", "times", "Oslash", "Ugrave", "Uacute", "Ucirc", "Uuml", "Yacute", "THORN", "szlig",
    "agrave", "aacute", "acirc", "atilde", "auml", "aring", "aelig", "ccedil", "egrave", "eacute", "ecirc", "euml", "igrave", "iacute", "icirc", "iuml",
    "eth", "ntilde", "ograve", "oacute", "ocirc", "otilde", "ouml", "divide", "oslash", "ugrave", "uacute", "ucirc", "uuml", "yacute", "thorn", "yuml",
];

/// The other named entities seen in practice.
const NAMED: &[(&str, char)] = &[
    ("amp", '&'), ("lt", '<'), ("gt", '>'), ("quot", '"'), ("apos", '\''), ("Tab", '\t'), ("NewLine", '\n'),
    ("trade", '™'), ("hellip", '…'), ("mdash", '—'), ("ndash", '–'), ("lsquo", '‘'), ("rsquo", '’'), ("sbquo", '‚'),
    ("ldquo", '“'), ("rdquo", '”'), ("bdquo", '„'), ("lsaquo", '‹'), ("rsaquo", '›'), ("euro", '€'), ("bull", '•'),
    ("dagger", '†'), ("Dagger", '‡'), ("permil", '‰'), ("prime", '′'), ("Prime", '″'), ("fnof", 'ƒ'), ("circ", 'ˆ'), ("tilde", '˜'),
    ("OElig", 'Œ'), ("oelig", 'œ'), ("Scaron", 'Š'), ("scaron", 'š'), ("Yuml", 'Ÿ'),
    ("larr", '←'), ("rarr", '→'), ("uarr", '↑'), ("darr", '↓'), ("harr", '↔'), ("crarr", '↵'), ("rArr", '⇒'), ("hArr", '⇔'),
    ("spades", '♠'), ("clubs", '♣'), ("hearts", '♥'), ("diams", '♦'), ("loz", '◊'),
    ("infin", '∞'), ("ne", '≠'), ("le", '≤'), ("ge", '≥'), ("asymp", '≈'), ("equiv", '≡'), ("minus", '−'), ("radic", '√'),
    ("sum", '∑'), ("prod", '∏'), ("part", '∂'), ("int", '∫'), ("isin", '∈'), ("cap", '∩'), ("cup", '∪'),
    ("alpha", 'α'), ("beta", 'β'), ("gamma", 'γ'), ("delta", 'δ'), ("Delta", 'Δ'), ("lambda", 'λ'), ("mu", 'μ'), ("pi", 'π'), ("sigma", 'σ'), ("Sigma", 'Σ'), ("omega", 'ω'), ("Omega", 'Ω'),
    ("ensp", '\u{2002}'), ("emsp", '\u{2003}'), ("thinsp", '\u{2009}'), ("zwj", '\u{200d}'), ("zwnj", '\u{200c}'), ("lrm", '\u{200e}'), ("rlm", '\u{200f}'),
];

fn named_entity(name: &str) -> Option<char> {
    let latin = || LATIN1.iter().position(|n| *n == name).and_then(|i| char::from_u32(0xa0 + i as u32));
    NAMED.iter().find(|(n, _)| *n == name).map(|(_, c)| *c).or_else(latin)
}

/// What `&#128;` to `&#159;` mean: browsers read them as Windows-1252, since pages wrote `&#150;`
/// for a dash. 0 = no such character there, the code stays itself.
const CP1252: [u16; 32] = [
    0x20ac, 0, 0x201a, 0x0192, 0x201e, 0x2026, 0x2020, 0x2021, 0x02c6, 0x2030, 0x0160, 0x2039, 0x0152, 0, 0x017d, 0,
    0, 0x2018, 0x2019, 0x201c, 0x201d, 0x2022, 0x2013, 0x2014, 0x02dc, 0x2122, 0x0161, 0x203a, 0x0153, 0, 0x017e, 0x0178,
];

/// Decodes named (`&amp;`), decimal (`&#233;`) and hex (`&#xE9;`) entities. Unknown names stay as
/// they are; a numeric code that is not a character gives U+FFFD, as browsers do.
pub fn html_decode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        let end = rest[1..].char_indices().take(32).find(|(_, c)| *c == ';' || *c == '&' || c.is_whitespace()).filter(|(_, c)| *c == ';').map(|(i, _)| i + 1);
        let decoded = end.and_then(|e| {
            let name = &rest[1..e];
            if let Some(num) = name.strip_prefix('#') {
                let (digits, radix) = match num.strip_prefix(['x', 'X']) {
                    Some(h) => (h, 16),
                    None => (num, 10),
                };
                if digits.is_empty() || !digits.chars().all(|c| c.is_digit(radix)) {
                    return None;
                }
                // A number too big for any character (&#99999999999;) is U+FFFD, as in browsers.
                let v = u32::from_str_radix(digits, radix).unwrap_or(u32::MAX);
                let v = match v {
                    0x80..=0x9f if CP1252[v as usize - 0x80] != 0 => CP1252[v as usize - 0x80] as u32,
                    _ => v,
                };
                Some((char::from_u32(v).filter(|c| *c != '\0').unwrap_or('\u{fffd}'), e))
            } else {
                named_entity(name).map(|c| (c, e))
            }
        });
        match decoded {
            Some((c, e)) => {
                out.push(c);
                rest = &rest[e + 1..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// Escapes non-ASCII and control characters as `\uXXXX` (surrogate pairs above U+FFFF) or
/// `\u{…}` (`brace`), and `\` as `\\`, so decoding gives the text back.
pub fn unicode_encode(s: &str, brace: bool) -> String {
    let mut out = String::with_capacity(s.len() * 2);
    for c in s.chars() {
        let v = c as u32;
        if c == '\\' {
            out.push_str("\\\\");
        } else if c == '\n' || c == '\r' || c == '\t' || (0x20..0x7f).contains(&v) {
            out.push(c);
        } else if brace {
            out.push_str(&format!("\\u{{{v:x}}}"));
        } else {
            let mut buf = [0u16; 2];
            for u in c.encode_utf16(&mut buf) {
                out.push_str(&format!("\\u{:04x}", u));
            }
        }
    }
    out
}

/// Decodes `\uXXXX` (with surrogate pairs), `\u{…}`, `\\`, `\n`, `\r`, `\t`, `\"`, `\'` and `\/`.
/// Other backslashes stay as they are.
pub fn unicode_decode(s: &str) -> Result<String, String> {
    let chars: Vec<char> = s.chars().collect();
    let mut out = String::with_capacity(s.len());
    let mut i = 0;
    let hex4 = |at: usize| -> Option<u32> {
        let h: String = chars.get(at..at + 4)?.iter().collect();
        if h.chars().all(|c| c.is_ascii_hexdigit()) { u32::from_str_radix(&h, 16).ok() } else { None }
    };
    while i < chars.len() {
        if chars[i] != '\\' || i + 1 >= chars.len() {
            out.push(chars[i]);
            i += 1;
            continue;
        }
        let pos = i + 1;
        match chars[i + 1] {
            'u' if chars.get(i + 2) == Some(&'{') => {
                let close = chars[i + 3..].iter().position(|c| *c == '}').ok_or_else(|| tf(format!("Thiếu '}}' sau \\u{{ ở vị trí {pos}")))?;
                let h: String = chars[i + 3..i + 3 + close].iter().collect();
                let c = u32::from_str_radix(&h, 16).ok().filter(|_| h.len() <= 6 && h.chars().all(|c| c.is_ascii_hexdigit())).and_then(char::from_u32);
                out.push(c.ok_or_else(|| tf(format!("\\u{{{h}}} ở vị trí {pos} không phải ký tự hợp lệ")))?);
                i += 4 + close;
            }
            'u' => {
                let v = hex4(i + 2).ok_or_else(|| tf(format!("\\u ở vị trí {pos} cần đúng 4 chữ số hex")))?;
                i += 6;
                if (0xd800..0xdc00).contains(&v) {
                    let lo = if chars.get(i) == Some(&'\\') && chars.get(i + 1) == Some(&'u') { hex4(i + 2) } else { None };
                    match lo {
                        Some(lo) if (0xdc00..0xe000).contains(&lo) => {
                            out.push(char::from_u32(0x10000 + ((v - 0xd800) << 10) + (lo - 0xdc00)).unwrap_or('\u{fffd}'));
                            i += 6;
                        }
                        _ => return Err(tf(format!("Nửa cặp surrogate \\u{v:04x} ở vị trí {pos} thiếu nửa sau"))),
                    }
                } else if (0xdc00..0xe000).contains(&v) {
                    return Err(tf(format!("Nửa sau surrogate \\u{v:04x} ở vị trí {pos} đứng một mình")));
                } else {
                    out.push(char::from_u32(v).unwrap_or('\u{fffd}'));
                }
            }
            c @ ('\\' | '"' | '\'' | '/') => {
                out.push(c);
                i += 2;
            }
            'n' => {
                out.push('\n');
                i += 2;
            }
            'r' => {
                out.push('\r');
                i += 2;
            }
            't' => {
                out.push('\t');
                i += 2;
            }
            _ => {
                out.push('\\');
                i += 1;
            }
        }
    }
    Ok(out)
}

/// Hex of `data`, optionally upper case and with a space between bytes.
pub fn hex_encode(data: &[u8], sep: bool, upper: bool) -> String {
    // A lookup instead of `format!` per byte: a 10 MB file is encoded on the UI thread.
    let digits: &[u8; 16] = if upper { b"0123456789ABCDEF" } else { b"0123456789abcdef" };
    let mut out = String::with_capacity(data.len() * if sep { 3 } else { 2 });
    for (i, &b) in data.iter().enumerate() {
        if sep && i > 0 {
            out.push(' ');
        }
        out.push(digits[(b >> 4) as usize] as char);
        out.push(digits[(b & 15) as usize] as char);
    }
    out
}

/// Breaks `s` (ASCII, e.g. Base64) into lines of `width` characters joined by `\n`, as MIME (76)
/// and PEM (64) want. `width` 0 leaves it as it is.
pub fn wrap_lines(s: &str, width: usize) -> String {
    if width == 0 || s.len() <= width || !s.is_ascii() {
        return s.to_string();
    }
    let mut out = String::with_capacity(s.len() + s.len() / width);
    for (i, chunk) in s.as_bytes().chunks(width).enumerate() {
        if i > 0 {
            out.push('\n');
        }
        out.push_str(std::str::from_utf8(chunk).unwrap_or_default());
    }
    out
}

/// Decodes hex; skips whitespace, `:`, `-`, `,` separators and `0x` / `\x` prefixes. Digits are
/// paired only inside a group, never across a separator or prefix: "0x1, 0x2" is 01 02, not 12. A
/// one-digit group is a byte when the others are at most two digits long; any other odd group is
/// an error.
pub fn hex_decode(s: &str) -> Result<Vec<u8>, String> {
    let chars: Vec<char> = s.chars().collect();
    let mut out = Vec::with_capacity(chars.len() / 2);
    // The group being read: its first position, digits so far and the digit waiting for its pair.
    let (mut start, mut len, mut hi) = (0usize, 0usize, 0u8);
    let (mut groups, mut longest) = (0usize, 0usize);
    // The first one-digit group, and the first other odd one: (position, digits).
    let (mut single, mut odd) = (None, None);
    let mut i = 0;
    loop {
        let c = chars.get(i).copied();
        let prefix = c.is_some_and(|c| (c == '0' && (i == 0 || !chars[i - 1].is_ascii_hexdigit())) || c == '\\') && matches!(chars.get(i + 1), Some('x' | 'X'));
        if prefix || c.is_none_or(|c| c.is_whitespace() || matches!(c, ':' | '-' | ',')) {
            if len > 0 {
                groups += 1;
                longest = longest.max(len);
                if len == 1 {
                    out.push(hi);
                    single = single.or(Some((start, len)));
                } else if len % 2 == 1 {
                    odd = odd.or(Some((start, len)));
                }
                len = 0;
            }
            if c.is_none() {
                break;
            }
            i += if prefix { 2 } else { 1 };
            continue;
        }
        let c = c.unwrap_or_default();
        let Some(d) = c.to_digit(16) else {
            return Err(tf(format!("Ký tự không phải hex '{}' ở vị trí {}", c.escape_default(), i + 1)));
        };
        if len == 0 {
            start = i;
        }
        if len % 2 == 0 {
            hi = d as u8;
        } else {
            out.push(hi << 4 | d as u8);
        }
        len += 1;
        i += 1;
    }
    match odd.or(single.filter(|_| groups == 1 || longest > 2)) {
        None => Ok(out),
        Some((_, n)) if groups == 1 => Err(tf(format!("Số chữ số hex lẻ ({}): thiếu một chữ số", n))),
        Some((at, n)) => Err(tf(format!("Nhóm hex ở vị trí {} có số chữ số lẻ ({}): thiếu một chữ số", at + 1, n))),
    }
}

/// A hex dump (offset, 16 bytes, ASCII) of the first `max` bytes.
pub fn hex_dump(data: &[u8], max: usize) -> String {
    let mut out = String::new();
    for (row, chunk) in data[..data.len().min(max)].chunks(16).enumerate() {
        let hex: Vec<String> = chunk.iter().map(|b| format!("{b:02x}")).collect();
        let ascii: String = chunk.iter().map(|&b| if (0x20..0x7f).contains(&b) { b as char } else { '.' }).collect();
        out.push_str(&format!("{:08x}  {:<47}  |{}|\n", row * 16, hex.join(" "), ascii));
    }
    if data.len() > max {
        out.push('…');
    }
    out
}

// ---------- Base32 / Base58 / Ascii85 ----------

const B32: &[u8; 32] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";
const B58: &[u8; 58] = b"123456789ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz";
/// Base58 is quadratic: longer input would freeze the page.
pub const MAX_B58: usize = 64 * 1024;

/// Base32 (RFC 4648), with or without `=` padding.
pub fn b32_encode(data: &[u8], pad: bool) -> String {
    let mut out = String::with_capacity(data.len().div_ceil(5) * 8);
    for chunk in data.chunks(5) {
        let mut buf = [0u8; 5];
        buf[..chunk.len()].copy_from_slice(chunk);
        let v = buf.iter().fold(0u64, |a, &b| a << 8 | b as u64);
        let n = (chunk.len() * 8).div_ceil(5);
        for i in 0..8 {
            if i < n {
                out.push(B32[((v >> (35 - 5 * i)) & 31) as usize] as char);
            } else if pad {
                out.push('=');
            }
        }
    }
    out
}

/// Decodes Base32 (either case, padding optional, whitespace skipped).
pub fn b32_decode(s: &str) -> Result<Vec<u8>, String> {
    let (mut acc, mut bits, mut n, mut pads) = (0u64, 0u32, 0usize, false);
    let mut out = Vec::with_capacity(s.len() * 5 / 8);
    for (i, c) in s.chars().enumerate() {
        if c.is_whitespace() {
            continue;
        }
        if c == '=' {
            pads = true;
            continue;
        }
        if pads {
            return Err(tf(format!("Dấu '=' chỉ được ở cuối (ký tự {})", i + 1)));
        }
        let u = c.to_ascii_uppercase();
        let v = B32.iter().position(|&b| b as char == u).ok_or_else(|| tf(format!("Ký tự không hợp lệ '{}' ở vị trí {}", c.escape_default(), i + 1)))?;
        acc = (acc << 5 | v as u64) & 0xffff;
        bits += 5;
        n += 1;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
        }
    }
    if matches!(n % 8, 1 | 3 | 6) {
        return Err(t("Độ dài không hợp lệ: thiếu hoặc thừa một ký tự").to_string());
    }
    Ok(out)
}

/// 58^5: Base58 is worked in limbs of five digits, so the quadratic loops below run on
/// 4-byte words and 5-digit limbs instead of single bytes and digits (about 20 times fewer steps).
const B58_LIMB: u64 = 58 * 58 * 58 * 58 * 58;

/// Base58 with the Bitcoin alphabet; each leading zero byte becomes a `1`.
pub fn b58_encode(data: &[u8]) -> String {
    let zeros = data.iter().take_while(|&&b| b == 0).count();
    let rest = &data[zeros..];
    // Little-endian limbs in base 58^5.
    let mut limbs: Vec<u64> = Vec::with_capacity(rest.len() * 138 / 500 + 2);
    let mut i = 0;
    while i < rest.len() {
        // The first word takes the odd bytes so every later one is a whole 4 bytes.
        let n = if i == 0 { match rest.len() % 4 { 0 => 4, k => k } } else { 4 };
        let mut carry = rest[i..i + n].iter().fold(0u64, |a, &b| a << 8 | b as u64);
        let shift = 8 * n as u32;
        for l in limbs.iter_mut() {
            // l < 58^5 < 2^30, so l·2^32 + carry stays far below 2^64.
            let v = (*l << shift) + carry;
            *l = v % B58_LIMB;
            carry = v / B58_LIMB;
        }
        while carry > 0 {
            limbs.push(carry % B58_LIMB);
            carry /= B58_LIMB;
        }
        i += n;
    }
    let mut digits: Vec<u8> = Vec::with_capacity(limbs.len() * 5);
    for mut l in limbs {
        for _ in 0..5 {
            digits.push((l % 58) as u8);
            l /= 58;
        }
    }
    while digits.last() == Some(&0) {
        digits.pop();
    }
    let mut out = "1".repeat(zeros);
    out.extend(digits.iter().rev().map(|&d| B58[d as usize] as char));
    out
}

/// Decodes Base58 (Bitcoin alphabet, whitespace skipped).
pub fn b58_decode(s: &str) -> Result<Vec<u8>, String> {
    if s.trim().len() > MAX_B58 * 2 {
        return Err(t("Base58 chỉ dùng cho dữ liệu ngắn (tối đa 64 KB)").to_string());
    }
    let vals = s
        .chars()
        .enumerate()
        .filter(|(_, c)| !c.is_whitespace())
        .map(|(i, c)| B58.iter().position(|&b| b as char == c).map(|v| v as u64).ok_or_else(|| tf(format!("Ký tự không hợp lệ '{}' ở vị trí {}", c.escape_default(), i + 1))))
        .collect::<Result<Vec<u64>, String>>()?;
    let zeros = vals.iter().take_while(|&&v| v == 0).count();
    let body = &vals[zeros..];
    // Little-endian limbs in base 2^32, fed five digits at a time.
    let mut limbs: Vec<u64> = Vec::with_capacity(body.len() * 733 / 4000 + 2);
    let mut i = 0;
    while i < body.len() {
        let n = if i == 0 { match body.len() % 5 { 0 => 5, k => k } } else { 5 };
        let mut carry = body[i..i + n].iter().fold(0u64, |a, &d| a * 58 + d);
        let mul = 58u64.pow(n as u32);
        for l in limbs.iter_mut() {
            // l < 2^32 and mul ≤ 58^5 < 2^30: no overflow.
            let v = *l * mul + carry;
            *l = v & 0xffff_ffff;
            carry = v >> 32;
        }
        while carry > 0 {
            limbs.push(carry & 0xffff_ffff);
            carry >>= 32;
        }
        i += n;
    }
    let mut out = vec![0u8; zeros];
    let bytes: Vec<u8> = limbs.iter().rev().flat_map(|&l| (l as u32).to_be_bytes()).collect();
    let lead = bytes.iter().take_while(|&&b| b == 0).count();
    out.extend_from_slice(&bytes[lead..]);
    Ok(out)
}

/// Ascii85 (btoa / Adobe): `z` for four zero bytes, optionally wrapped in `<~ … ~>`.
pub fn a85_encode(data: &[u8], wrap: bool) -> String {
    let mut out = String::with_capacity(data.len() * 5 / 4 + 5);
    if wrap {
        out.push_str("<~");
    }
    for chunk in data.chunks(4) {
        let mut buf = [0u8; 4];
        buf[..chunk.len()].copy_from_slice(chunk);
        let mut v = u32::from_be_bytes(buf);
        if v == 0 && chunk.len() == 4 {
            out.push('z');
            continue;
        }
        let mut d = [0u8; 5];
        for x in d.iter_mut().rev() {
            *x = (v % 85) as u8 + 33;
            v /= 85;
        }
        out.extend(d[..chunk.len() + 1].iter().map(|&c| c as char));
    }
    if wrap {
        out.push_str("~>");
    }
    out
}

/// Decodes Ascii85, with or without `<~ ~>`; whitespace is skipped.
pub fn a85_decode(s: &str) -> Result<Vec<u8>, String> {
    let lead = s.len() - s.trim_start().len();
    let mut body = s.trim();
    let mut off = s[..lead].chars().count();
    if let Some(b) = body.strip_prefix("<~") {
        body = b;
        off += 2;
    }
    let body = body.strip_suffix("~>").unwrap_or(body);
    let mut out = Vec::with_capacity(body.len() * 4 / 5);
    let mut group: Vec<u64> = Vec::with_capacity(5);
    let too_big = |pos: usize| tf(format!("Nhóm Ascii85 vượt giá trị 32 bit ở vị trí {pos}"));
    for (i, c) in body.chars().enumerate() {
        let pos = i + off + 1;
        if c.is_whitespace() {
            continue;
        }
        if c == 'z' {
            if !group.is_empty() {
                return Err(tf(format!("'z' nằm giữa một nhóm 5 ký tự (vị trí {pos})")));
            }
            out.extend([0u8; 4]);
            continue;
        }
        if !('!'..='u').contains(&c) {
            return Err(tf(format!("Ký tự không hợp lệ '{}' ở vị trí {}", c.escape_default(), pos)));
        }
        group.push(c as u64 - 33);
        if group.len() == 5 {
            let v = group.iter().fold(0u64, |a, &d| a * 85 + d);
            let v = u32::try_from(v).map_err(|_| too_big(pos))?;
            out.extend(v.to_be_bytes());
            group.clear();
        }
    }
    match group.len() {
        0 => {}
        1 => return Err(t("Độ dài không hợp lệ: thiếu hoặc thừa một ký tự").to_string()),
        n => {
            group.resize(5, 84);
            let v = group.iter().fold(0u64, |a, &d| a * 85 + d);
            let v = u32::try_from(v).map_err(|_| too_big(s.chars().count()))?;
            out.extend(&v.to_be_bytes()[..n - 1]);
        }
    }
    Ok(out)
}

// ---------- gzip / zlib / deflate ----------

/// The most bytes a decompression may produce (a small "zip bomb" must not eat the memory).
pub const MAX_INFLATE: usize = 64 * 1024 * 1024;

struct BitIn<'a> {
    d: &'a [u8],
    pos: usize,
    buf: u64,
    cnt: u32,
}

impl BitIn<'_> {
    /// The next `n` bits (n ≤ 16), least significant first.
    fn bits(&mut self, n: u32) -> Result<u32, String> {
        while self.cnt < n {
            let b = *self.d.get(self.pos).ok_or_else(|| t("Dữ liệu nén bị cắt cụt").to_string())?;
            self.pos += 1;
            self.buf |= (b as u64) << self.cnt;
            self.cnt += 8;
        }
        let v = (self.buf & ((1u64 << n) - 1)) as u32;
        self.buf >>= n;
        self.cnt -= n;
        Ok(v)
    }
}

/// A canonical Huffman code: how many codes of each length, and the symbols in code order.
struct Huff {
    count: [u16; 16],
    sym: Vec<u16>,
}

fn huff(lens: &[u8]) -> Result<Huff, String> {
    let mut count = [0u16; 16];
    for &l in lens {
        count[l as usize] += 1;
    }
    let mut left: i32 = 1;
    for c in &count[1..] {
        left = (left << 1) - *c as i32;
        if left < 0 {
            return Err(t("Bảng mã Huffman không hợp lệ").to_string());
        }
    }
    let mut offs = [0u16; 16];
    for len in 1..15 {
        offs[len + 1] = offs[len] + count[len];
    }
    let mut sym = vec![0u16; lens.len()];
    for (s, &l) in lens.iter().enumerate() {
        if l != 0 {
            sym[offs[l as usize] as usize] = s as u16;
            offs[l as usize] += 1;
        }
    }
    Ok(Huff { count, sym })
}

fn decode_sym(b: &mut BitIn, h: &Huff) -> Result<u16, String> {
    let (mut code, mut first, mut index) = (0i32, 0i32, 0i32);
    for len in 1..16 {
        code |= b.bits(1)? as i32;
        let c = h.count[len] as i32;
        if code - c < first {
            return Ok(h.sym[(index + code - first) as usize]);
        }
        index += c;
        first = (first + c) << 1;
        code <<= 1;
    }
    Err(t("Mã Huffman không hợp lệ").to_string())
}

const LBASE: [u16; 29] = [3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115, 131, 163, 195, 227, 258];
const LEXT: [u8; 29] = [0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0];
const DBASE: [u16; 30] = [1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193, 257, 385, 513, 769, 1025, 1537, 2049, 3073, 4097, 6145, 8193, 12289, 16385, 24577];
const DEXT: [u8; 30] = [0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12, 13, 13];

fn too_big() -> String {
    tf(format!("Dữ liệu giải nén vượt {} MB: dừng lại để tránh treo", MAX_INFLATE / (1024 * 1024)))
}

fn inflate_codes(b: &mut BitIn, out: &mut Vec<u8>, lit: &Huff, dist: &Huff, max: usize) -> Result<(), String> {
    loop {
        let sym = decode_sym(b, lit)? as usize;
        if sym < 256 {
            out.push(sym as u8);
        } else if sym == 256 {
            return Ok(());
        } else {
            let s = sym - 257;
            if s >= 29 {
                return Err(t("Mã độ dài không hợp lệ trong dữ liệu nén").to_string());
            }
            let len = LBASE[s] as usize + b.bits(LEXT[s] as u32)? as usize;
            let ds = decode_sym(b, dist)? as usize;
            if ds >= 30 {
                return Err(t("Mã khoảng cách không hợp lệ trong dữ liệu nén").to_string());
            }
            let d = DBASE[ds] as usize + b.bits(DEXT[ds] as u32)? as usize;
            if d > out.len() {
                return Err(t("Khoảng cách tham chiếu vượt quá dữ liệu đã giải nén").to_string());
            }
            for _ in 0..len {
                out.push(out[out.len() - d]);
            }
        }
        if out.len() > max {
            return Err(too_big());
        }
    }
}

/// Inflates raw deflate (RFC 1951). Returns the bytes and how many input bytes were used.
pub fn inflate(data: &[u8], max: usize) -> Result<(Vec<u8>, usize), String> {
    let mut b = BitIn { d: data, pos: 0, buf: 0, cnt: 0 };
    let mut out = Vec::new();
    loop {
        let last = b.bits(1)?;
        match b.bits(2)? {
            0 => {
                // A stored block starts on the next byte.
                b.buf = 0;
                b.cnt = 0;
                let h = data.get(b.pos..b.pos + 4).ok_or_else(|| t("Dữ liệu nén bị cắt cụt").to_string())?;
                let (n, nn) = (u16::from_le_bytes([h[0], h[1]]), u16::from_le_bytes([h[2], h[3]]));
                if n != !nn {
                    return Err(t("Khối stored hỏng (LEN / NLEN không khớp)").to_string());
                }
                b.pos += 4;
                let body = data.get(b.pos..b.pos + n as usize).ok_or_else(|| t("Dữ liệu nén bị cắt cụt").to_string())?;
                out.extend_from_slice(body);
                b.pos += n as usize;
                if out.len() > max {
                    return Err(too_big());
                }
            }
            1 => {
                let mut l = [8u8; 288];
                l[144..256].fill(9);
                l[256..280].fill(7);
                let (lit, dist) = (huff(&l)?, huff(&[5u8; 30])?);
                inflate_codes(&mut b, &mut out, &lit, &dist, max)?;
            }
            2 => {
                let nlen = b.bits(5)? as usize + 257;
                let ndist = b.bits(5)? as usize + 1;
                let ncode = b.bits(4)? as usize + 4;
                if nlen > 286 || ndist > 30 {
                    return Err(t("Bảng mã Huffman không hợp lệ").to_string());
                }
                const ORDER: [usize; 19] = [16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15];
                let mut lens = [0u8; 320];
                for &i in &ORDER[..ncode] {
                    lens[i] = b.bits(3)? as u8;
                }
                let lencode = huff(&lens[..19])?;
                lens[..19].fill(0);
                let mut idx = 0;
                while idx < nlen + ndist {
                    let sym = decode_sym(&mut b, &lencode)?;
                    if sym < 16 {
                        lens[idx] = sym as u8;
                        idx += 1;
                        continue;
                    }
                    let (val, rep) = match sym {
                        16 if idx == 0 => return Err(t("Bảng mã Huffman không hợp lệ").to_string()),
                        16 => (lens[idx - 1], 3 + b.bits(2)? as usize),
                        17 => (0, 3 + b.bits(3)? as usize),
                        _ => (0, 11 + b.bits(7)? as usize),
                    };
                    if idx + rep > nlen + ndist {
                        return Err(t("Bảng mã Huffman không hợp lệ").to_string());
                    }
                    lens[idx..idx + rep].fill(val);
                    idx += rep;
                }
                if lens[256] == 0 {
                    return Err(t("Bảng mã Huffman không hợp lệ").to_string());
                }
                let lit = huff(&lens[..nlen])?;
                let dist = huff(&lens[nlen..nlen + ndist])?;
                inflate_codes(&mut b, &mut out, &lit, &dist, max)?;
            }
            _ => return Err(t("Kiểu khối deflate không hợp lệ").to_string()),
        }
        if last == 1 {
            return Ok((out, b.pos));
        }
    }
}

/// The CRC-32 (IEEE) lookup table.
const CRC_TABLE: [u32; 256] = {
    let mut t = [0u32; 256];
    let mut i = 0;
    while i < 256 {
        let mut c = i as u32;
        let mut k = 0;
        while k < 8 {
            c = if c & 1 != 0 { (c >> 1) ^ 0xEDB8_8320 } else { c >> 1 };
            k += 1;
        }
        t[i] = c;
        i += 1;
    }
    t
};

/// Feeds `data` into a running CRC-32 (start from 0; the result after each call is the CRC so far).
pub fn crc32_update(crc: u32, data: &[u8]) -> u32 {
    let mut c = !crc;
    for &b in data {
        c = CRC_TABLE[((c ^ b as u32) & 0xff) as usize] ^ (c >> 8);
    }
    !c
}

pub fn crc32(data: &[u8]) -> u32 {
    crc32_update(0, data)
}

fn adler32(data: &[u8]) -> u32 {
    let (mut a, mut b) = (1u32, 0u32);
    for chunk in data.chunks(5552) {
        for &x in chunk {
            a += x as u32;
            b += a;
        }
        a %= 65521;
        b %= 65521;
    }
    b << 16 | a
}

/// Decompresses gzip (RFC 1952). A file may be several members one after another (`cat a.gz b.gz`,
/// bgzip, appended logs): all of them are read, as gunzip does.
pub fn gunzip(d: &[u8], max: usize) -> Result<Vec<u8>, String> {
    let (mut out, mut used) = gunzip_member(d, max)?;
    while d[used..].starts_with(&[0x1f, 0x8b, 8]) {
        let (more, n) = gunzip_member(&d[used..], max)?;
        if out.len() + more.len() > max {
            return Err(too_big());
        }
        out.extend_from_slice(&more);
        used += n;
    }
    Ok(out)
}

/// One gzip member, its CRC-32 and length checked: the bytes and how much of `d` it took.
fn gunzip_member(d: &[u8], max: usize) -> Result<(Vec<u8>, usize), String> {
    let cut = || t("Dữ liệu nén bị cắt cụt").to_string();
    if d.len() < 18 || d[..2] != [0x1f, 0x8b] {
        return Err(cut());
    }
    if d[2] != 8 {
        return Err(t("Chỉ hỗ trợ phương thức nén deflate").to_string());
    }
    let flg = d[3];
    let mut p = 10;
    if flg & 4 != 0 {
        let x = d.get(p..p + 2).ok_or_else(cut)?;
        p += 2 + u16::from_le_bytes([x[0], x[1]]) as usize;
    }
    for bit in [8u8, 16] {
        if flg & bit != 0 {
            p += d.get(p..).ok_or_else(cut)?.iter().position(|&c| c == 0).ok_or_else(cut)? + 1;
        }
    }
    if flg & 2 != 0 {
        p += 2;
    }
    let (out, used) = inflate(d.get(p..).ok_or_else(cut)?, max)?;
    let tr = d.get(p + used..p + used + 8).ok_or_else(cut)?;
    if u32::from_le_bytes([tr[0], tr[1], tr[2], tr[3]]) != crc32(&out) {
        return Err(t("CRC-32 không khớp: dữ liệu nén bị hỏng").to_string());
    }
    if u32::from_le_bytes([tr[4], tr[5], tr[6], tr[7]]) != out.len() as u32 {
        return Err(t("Độ dài trong gzip không khớp với dữ liệu giải nén").to_string());
    }
    Ok((out, p + used + 8))
}

/// Whether two bytes are a zlib header (deflate, window ≤ 32 KB, valid check bits).
fn is_zlib(d: &[u8]) -> bool {
    d.len() >= 6 && d[0] & 0x0f == 8 && d[0] >> 4 <= 7 && (d[0] as u16 * 256 + d[1] as u16) % 31 == 0
}

/// Decompresses a zlib stream (RFC 1950), checking its Adler-32.
pub fn zlib_decode(d: &[u8], max: usize) -> Result<Vec<u8>, String> {
    if !is_zlib(d) {
        return Err(t("Không phải dữ liệu zlib").to_string());
    }
    if d[1] & 0x20 != 0 {
        return Err(t("zlib dùng từ điển có sẵn (FDICT): không hỗ trợ").to_string());
    }
    let (out, used) = inflate(&d[2..], max)?;
    if let Some(tr) = d.get(2 + used..2 + used + 4) {
        if u32::from_be_bytes([tr[0], tr[1], tr[2], tr[3]]) != adler32(&out) {
            return Err(t("Adler-32 không khớp: dữ liệu nén bị hỏng").to_string());
        }
    }
    Ok(out)
}

/// gzip or zlib recognised by their header: the kind and the decompressed bytes. None otherwise.
pub fn decompress_auto(d: &[u8], max: usize) -> Option<(&'static str, Result<Vec<u8>, String>)> {
    if d.len() >= 3 && d[..3] == [0x1f, 0x8b, 8] {
        Some(("gzip", gunzip(d, max)))
    } else if is_zlib(d) {
        Some(("zlib", zlib_decode(d, max)))
    } else {
        None
    }
}

// ---------- hashes ----------

pub const ALGOS: [&str; 6] = ["MD5", "SHA-1", "SHA-256", "SHA-384", "SHA-512", "CRC-32"];

/// The hashes of one input, lower-case hex, in `ALGOS` order.
pub type Hashes = [String; 6];

/// Every hash of `ALGOS` fed in one pass.
#[derive(Default)]
struct Hashers {
    md5: md5::Md5,
    sha1: sha1::Sha1,
    sha256: sha2::Sha256,
    sha384: sha2::Sha384,
    sha512: sha2::Sha512,
    crc: u32,
}

impl Hashers {
    fn update(&mut self, b: &[u8]) {
        self.md5.update(b);
        self.sha1.update(b);
        self.sha256.update(b);
        self.sha384.update(b);
        self.sha512.update(b);
        self.crc = crc32_update(self.crc, b);
    }
    fn finish(self) -> Hashes {
        [
            hex_encode(&self.md5.finalize(), false, false),
            hex_encode(&self.sha1.finalize(), false, false),
            hex_encode(&self.sha256.finalize(), false, false),
            hex_encode(&self.sha384.finalize(), false, false),
            hex_encode(&self.sha512.finalize(), false, false),
            format!("{:08x}", self.crc),
        ]
    }
}

/// The Subresource Integrity value (`integrity="sha384-…"`) of a SHA-2 hash in hex: None for
/// the other algorithms.
pub fn sri(algo: usize, hex: &str) -> Option<String> {
    let name = match ALGOS.get(algo)? {
        &"SHA-256" => "sha256",
        &"SHA-384" => "sha384",
        &"SHA-512" => "sha512",
        _ => return None,
    };
    Some(format!("{name}-{}", b64_encode(&hex_decode(hex).ok()?, false, true)))
}

/// A hash (lower-case hex) as the page shows it: hex, upper-case hex, or Base64 of its bytes as in
/// Content-MD5 and x-amz-checksum-*.
pub fn hash_form(hex: &str, upper: bool, b64: bool) -> String {
    match hex_decode(hex) {
        Ok(b) if b64 => b64_encode(&b, false, true),
        _ if upper && !b64 => hex.to_uppercase(),
        _ => hex.to_string(),
    }
}

/// Every hash as an "ALGO: value" line, under the file's name when there is one: the block a
/// release note or a ticket wants.
pub fn hashes_text(hs: &Hashes, upper: bool, name: Option<&str>) -> String {
    let mut lines: Vec<String> = name.filter(|n| !n.is_empty()).map(str::to_string).into_iter().collect();
    lines.extend(hs.iter().zip(ALGOS).map(|(h, a)| format!("{a}: {}", if upper { h.to_uppercase() } else { h.clone() })));
    lines.join("\n")
}

/// Every hash (lower-case hex) of `data`, in `ALGOS` order.
pub fn hash_all(data: &[u8]) -> Hashes {
    let mut h = Hashers::default();
    h.update(data);
    h.finish()
}

/// The four hashes of a stream read in 1 MB chunks; counts bytes in `done`, stops on `cancel`.
pub fn hash_reader(mut r: impl Read, done: &AtomicU64, cancel: &AtomicBool) -> Result<Hashes, String> {
    let mut h = Hashers::default();
    let mut buf = vec![0u8; 1 << 20];
    loop {
        if cancel.load(Ordering::Relaxed) {
            return Err(t("Đã huỷ").to_string());
        }
        let n = match r.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(tf(format!("Lỗi đọc tệp: {e}"))),
        };
        h.update(&buf[..n]);
        done.fetch_add(n as u64, Ordering::Relaxed);
    }
    Ok(h.finish())
}

/// Reads a whole stream (same progress and cancel as `hash_reader`).
pub fn read_all(mut r: impl Read, done: &AtomicU64, cancel: &AtomicBool) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    let mut buf = vec![0u8; 1 << 20];
    loop {
        if cancel.load(Ordering::Relaxed) {
            return Err(t("Đã huỷ").to_string());
        }
        match r.read(&mut buf) {
            Ok(0) => return Ok(out),
            Ok(n) => {
                out.extend_from_slice(&buf[..n]);
                done.fetch_add(n as u64, Ordering::Relaxed);
            }
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(e) => return Err(tf(format!("Lỗi đọc tệp: {e}"))),
        }
    }
}

/// HMAC (RFC 2104) over the hash `D` with a `block`-byte block.
fn hmac_with<D: sha2::Digest>(block: usize, key: &[u8], msg: &[u8]) -> Vec<u8> {
    let mut k = vec![0u8; block];
    if key.len() > block {
        let d = D::digest(key);
        k[..d.len()].copy_from_slice(&d);
    } else {
        k[..key.len()].copy_from_slice(key);
    }
    let ipad: Vec<u8> = k.iter().map(|b| b ^ 0x36).collect();
    let opad: Vec<u8> = k.iter().map(|b| b ^ 0x5c).collect();
    let mut inner = D::new();
    inner.update(&ipad);
    inner.update(msg);
    let ih = inner.finalize();
    let mut outer = D::new();
    outer.update(&opad);
    outer.update(&ih);
    outer.finalize().to_vec()
}

/// HMAC of `msg` under `key` with the chosen hash.
pub fn hmac(algo: HmacAlgo, key: &[u8], msg: &[u8]) -> Vec<u8> {
    match algo {
        HmacAlgo::Md5 => hmac_with::<md5::Md5>(64, key, msg),
        HmacAlgo::Sha1 => hmac_with::<sha1::Sha1>(64, key, msg),
        HmacAlgo::Sha256 => hmac_with::<sha2::Sha256>(64, key, msg),
        HmacAlgo::Sha384 => hmac_with::<sha2::Sha384>(128, key, msg),
        HmacAlgo::Sha512 => hmac_with::<sha2::Sha512>(128, key, msg),
    }
}

/// HMAC-SHA256 (RFC 2104) of `msg` under `key`.
pub fn hmac_sha256(key: &[u8], msg: &[u8]) -> [u8; 32] {
    let mut out = [0u8; 32];
    out.copy_from_slice(&hmac(HmacAlgo::Sha256, key, msg));
    out
}

/// Compares two byte strings in time that depends only on their lengths.
fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// Whether a pasted MAC (hex or Base64 in either alphabet) equals `mac`; None when empty. A webhook
/// header is taken as it comes: `sha256=…` (GitHub), `t=…,v1=…` (Stripe), `v1,…` (Svix).
pub fn mac_matches(expected: &str, mac: &[u8]) -> Option<bool> {
    let e = expected.trim();
    if e.is_empty() {
        return None;
    }
    let same = |w: &str| hex_decode(w).is_ok_and(|b| ct_eq(&b, mac)) || b64_decode(w).is_ok_and(|b| ct_eq(&b, mac));
    Some(same(e) || e.split(|c: char| c.is_whitespace() || c == ',').any(|w| same(strip_algo_prefix(w))))
}

/// How an expected hash compares with the computed ones.
#[derive(Debug, PartialEq)]
pub enum Cmp {
    Empty,
    /// Equal to the hash at this index of `ALGOS`.
    Match(usize),
    /// Equal to none; the index is the algorithm whose length it has, if any.
    Mismatch(Option<usize>),
}

/// A word without an `algo:` / `algo=` prefix (`sha256:…`, `md5=…` as in x-goog-hash) and
/// without trailing `,` / `;`. Base64 padding (`…cg==`) is not taken for a prefix.
fn strip_algo_prefix(w: &str) -> &str {
    let w = w.trim_end_matches([',', ';']);
    if let Some(i) = w.find([':', '=']) {
        let (name, rest) = (&w[..i], &w[i + 1..]);
        if !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') && !rest.is_empty() && !rest.starts_with('=') {
            return rest;
        }
    }
    w
}

/// The hash bytes a pasted word stands for: hex (at least 8 digits) or Base64 of a hash length.
fn hash_bytes(w: &str) -> Option<Vec<u8>> {
    if w.len() >= 8 && w.len() % 2 == 0 && w.chars().all(|c| c.is_ascii_hexdigit()) {
        return hex_decode(w).ok();
    }
    // A hex digest with a typo is still a hex digest: 64 characters with one 'g' would otherwise
    // decode as Base64 to 48 bytes and be reported as "the length of SHA-384".
    if looks_hex(w) {
        return None;
    }
    b64_decode(w).ok().filter(|b| matches!(b.len(), 16 | 20 | 32 | 48 | 64))
}

/// Whether `w` is at least 8 characters, nine in ten of them hex digits: a hex hash, maybe with
/// a typo. Base64 of a digest has a hex digit in about one character of three.
fn looks_hex(w: &str) -> bool {
    let hex = w.chars().filter(|c| c.is_ascii_hexdigit()).count();
    w.len() >= 8 && hex * 10 >= w.chars().count() * 9
}

/// The bare hex of a pasted hash, lower case. It is the first word that is a hash in hex or
/// Base64 (`sha256sum` prints "hash  name", PowerShell "SHA256  HASH  path", Content-MD5 is
/// Base64), after any `algo:` / `algo=` prefix; failing that, the first word that looks like a
/// mistyped hex hash, then the first word as typed.
pub fn normalize_hash(s: &str) -> String {
    let words = || s.split_whitespace().map(strip_algo_prefix).filter(|w| !w.is_empty());
    match words().find_map(hash_bytes) {
        Some(b) => hex_encode(&b, false, false),
        None => words().find(|w| looks_hex(w)).or_else(|| words().next()).unwrap_or("").to_ascii_lowercase(),
    }
}

pub fn compare(expected: &str, hashes: &Hashes) -> Cmp {
    // An SRI value ("sha384-<Base64>") is compared with the hash it names.
    if let Some((name, b64)) = expected.trim().split_once('-') {
        let at = match name.to_ascii_lowercase().as_str() {
            "sha256" => Some(2),
            "sha384" => Some(3),
            "sha512" => Some(4),
            _ => None,
        };
        // hash_bytes and not b64_decode: "sha256-<hex>" is hex, though it reads as Base64 too.
        if let (Some(i), Some(raw)) = (at, hash_bytes(b64).or_else(|| b64_decode(b64).ok())) {
            return if hex_encode(&raw, false, false) == hashes[i] { Cmp::Match(i) } else { Cmp::Mismatch(Some(i)) };
        }
    }
    let e = normalize_hash(expected);
    if e.is_empty() {
        return Cmp::Empty;
    }
    // Any hash of the paste will do: a whole SHA256SUMS file has this one somewhere in its lines.
    let any = || expected.split_whitespace().filter_map(|w| hash_bytes(strip_algo_prefix(w))).find_map(|b| {
        let h = hex_encode(&b, false, false);
        hashes.iter().position(|x| *x == h)
    });
    match hashes.iter().position(|h| *h == e).or_else(any) {
        Some(i) => Cmp::Match(i),
        None => Cmp::Mismatch(hashes.iter().position(|h| h.len() == e.len())),
    }
}

// ---------- JWT ----------

#[derive(Debug, Clone)]
pub struct JwtView {
    pub header: String,
    pub payload: String,
    pub alg: String,
    pub typ: String,
    pub sig_len: usize,
    /// exp / iat / nbf as Unix seconds.
    pub times: Vec<(&'static str, i64)>,
}

#[derive(Debug, PartialEq, Clone, Copy)]
pub enum JwtTime {
    Expired,
    NotYet,
    Valid,
    NoExp,
}

/// The token as pasted from a header, a log or JSON: without a leading "Bearer " /
/// "Authorization:", without the quotes around it, and without the line breaks a wrapped copy
/// puts inside it (they would break the signature check).
fn jwt_body(token: &str) -> String {
    let mut tok = token.trim();
    // `get` and not `[..14]`: a non-ASCII paste must not split a character.
    if tok.get(..14).is_some_and(|p| p.eq_ignore_ascii_case("authorization:")) {
        tok = tok[14..].trim_start();
    }
    if tok.get(..7).is_some_and(|p| p.eq_ignore_ascii_case("bearer ")) {
        tok = &tok[7..];
    }
    let tok = tok.trim().trim_matches(|c| c == '"' || c == '\'' || c == ',');
    tok.chars().filter(|c| !c.is_whitespace()).collect()
}

/// The result of checking a JWT signature with a shared secret.
#[derive(Debug, PartialEq)]
pub enum SigCheck {
    Valid,
    Invalid,
    NoSecret,
    /// Not an HMAC algorithm (RS256, ES256, none…): the name.
    Unsupported(String),
    Malformed(String),
}

/// Checks the HS256 / HS384 / HS512 signature of a JWT against `secret`, on this machine only.
pub fn jwt_verify(token: &str, secret: &[u8]) -> SigCheck {
    let body = jwt_body(token);
    let parts: Vec<&str> = body.split('.').collect();
    if parts.len() != 3 {
        return SigCheck::Malformed(tf(format!("JWT cần 3 phần cách nhau bởi dấu chấm (header.payload.signature), ở đây có {}", parts.len())));
    }
    let header: Option<serde_json::Value> = b64_decode(parts[0]).ok().and_then(|b| serde_json::from_slice(&b).ok());
    let alg = header.as_ref().and_then(|h| h.get("alg")).and_then(|a| a.as_str()).unwrap_or("").to_string();
    let algo = match alg.as_str() {
        "HS256" => HmacAlgo::Sha256,
        "HS384" => HmacAlgo::Sha384,
        "HS512" => HmacAlgo::Sha512,
        _ => return SigCheck::Unsupported(alg),
    };
    if secret.is_empty() {
        return SigCheck::NoSecret;
    }
    let sig = match b64_decode(parts[2]) {
        Ok(s) => s,
        Err(e) => return SigCheck::Malformed(tf(format!("Signature: {e}"))),
    };
    let mac = hmac(algo, secret, format!("{}.{}", parts[0], parts[1]).as_bytes());
    if ct_eq(&mac, &sig) { SigCheck::Valid } else { SigCheck::Invalid }
}

/// JSON with the whitespace outside strings removed; keys keep their order.
pub fn json_minify(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let (mut in_str, mut esc) = (false, false);
    for c in s.chars() {
        if in_str {
            out.push(c);
            if esc {
                esc = false;
            } else if c == '\\' {
                esc = true;
            } else if c == '"' {
                in_str = false;
            }
        } else if c == '"' {
            in_str = true;
            out.push(c);
        } else if !c.is_whitespace() {
            out.push(c);
        }
    }
    out
}

/// The JWT `alg` name of an HMAC hash; None for MD5 / SHA-1.
pub fn jwt_alg_name(a: HmacAlgo) -> Option<&'static str> {
    match a {
        HmacAlgo::Sha256 => Some("HS256"),
        HmacAlgo::Sha384 => Some("HS384"),
        HmacAlgo::Sha512 => Some("HS512"),
        _ => None,
    }
}

/// Builds and signs a JWT from header and payload JSON with an HMAC secret, on this machine only.
/// The header's `alg` is set to the chosen algorithm; the JSON keeps its key order.
pub fn jwt_sign(header: &str, payload: &str, algo: HmacAlgo, secret: &[u8]) -> Result<String, String> {
    let alg = jwt_alg_name(algo).ok_or_else(|| t("JWT chỉ ký được bằng HS256, HS384 hoặc HS512").to_string())?;
    let h: serde_json::Value = serde_json::from_str(header).map_err(|e| tf(format!("Header: JSON không hợp lệ ({e})")))?;
    if !h.is_object() {
        return Err(t("Header phải là một đối tượng JSON {…}").to_string());
    }
    let p: serde_json::Value = serde_json::from_str(payload).map_err(|e| tf(format!("Payload: JSON không hợp lệ ({e})")))?;
    if !p.is_object() {
        return Err(t("Payload phải là một đối tượng JSON {…}").to_string());
    }
    if secret.is_empty() {
        return Err(t("Nhập khoá bí mật để ký token").to_string());
    }
    let h_txt = if h.get("alg").and_then(|a| a.as_str()) == Some(alg) {
        json_minify(header)
    } else {
        let mut h = h;
        h["alg"] = alg.into();
        serde_json::to_string(&h).unwrap_or_default()
    };
    let signing = format!("{}.{}", b64_encode(h_txt.as_bytes(), true, false), b64_encode(json_minify(payload).as_bytes(), true, false));
    let sig = hmac(algo, secret, signing.as_bytes());
    Ok(format!("{signing}.{}", b64_encode(&sig, true, false)))
}

/// The payload JSON with a numeric claim (`iat`, `exp`…) set, pretty-printed.
pub fn payload_set_claim(payload: &str, key: &str, value: i64) -> Result<String, String> {
    let mut p: serde_json::Value = serde_json::from_str(payload).map_err(|e| tf(format!("Payload: JSON không hợp lệ ({e})")))?;
    let obj = p.as_object_mut().ok_or_else(|| t("Payload phải là một đối tượng JSON {…}").to_string())?;
    obj.insert(key.to_string(), value.into());
    serde_json::to_string_pretty(&p).map_err(|e| e.to_string())
}

/// The `alg` a header JSON names; None when it is not an object with one.
fn header_alg(header: &str) -> Option<String> {
    serde_json::from_str::<serde_json::Value>(header).ok()?.get("alg")?.as_str().map(str::to_string)
}

/// The header JSON with its `alg` set, pretty-printed; None when it is not a JSON object.
fn header_set_alg(header: &str, alg: &str) -> Option<String> {
    let mut h: serde_json::Value = serde_json::from_str(header).ok()?;
    h.as_object_mut()?.insert("alg".into(), alg.into());
    serde_json::to_string_pretty(&h).ok()
}

/// Bytes that are UTF-16 text: with a BOM, or little-endian without one and mostly Latin (what
/// `powershell -EncodedCommand` takes). None for anything with control characters in it.
fn utf16_text(b: &[u8]) -> Option<String> {
    if b.len() < 4 || b.len() % 2 != 0 {
        return None;
    }
    let (body, le) = match b {
        [0xff, 0xfe, rest @ ..] => (rest, true),
        [0xfe, 0xff, rest @ ..] => (rest, false),
        _ if b.chunks(2).filter(|c| c[1] == 0).count() * 4 >= b.len() => (b, true),
        _ => return None,
    };
    let units = body.chunks(2).map(|c| if le { u16::from_le_bytes([c[0], c[1]]) } else { u16::from_be_bytes([c[0], c[1]]) });
    let s = char::decode_utf16(units).collect::<Result<String, _>>().ok()?;
    (!s.chars().any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t'))).then_some(s)
}

/// The mode and direction that fit what was pasted better than the current ones: a JWT in any
/// codec mode, or text that is already encoded while encoding. Only sure signs count, since
/// encoding twice can be what is wanted; nothing is switched by itself.
fn suggest(mode: Mode, dir: Dir, input: &str) -> Option<(Mode, Dir)> {
    let s = input.trim();
    if !mode.is_codec() || s.is_empty() || s.len() > 256 * 1024 {
        return None;
    }
    if s.contains("eyJ") && jwt_decode(s).is_ok() {
        return Some((Mode::Jwt, dir));
    }
    if dir == Dir::Decode {
        return None;
    }
    let text = |b: &[u8]| !b.is_empty() && std::str::from_utf8(b).is_ok_and(|t| !t.chars().any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t')));
    // `n` hex digits after `pre` anywhere in the input.
    let escape = |pre: &str, n: usize| s.match_indices(pre).any(|(i, _)| s.as_bytes().get(i + pre.len()..i + pre.len() + n).is_some_and(|h| h.iter().all(u8::is_ascii_hexdigit)));
    let encoded = match mode {
        Mode::Base64 if s.starts_with("data:") => b64_decode(s).is_ok(),
        // Decoding to clean text or to gzip is no accident; a plain word gives random bytes.
        Mode::Base64 => s.len() >= 16 && !s.contains([' ', '\t']) && b64_decode(s).is_ok_and(|b| text(&b) || b.starts_with(&[0x1f, 0x8b, 8]) || utf16_text(&b).is_some()),
        Mode::Url => !s.contains(char::is_whitespace) && escape("%", 2),
        Mode::Html => ["&lt;", "&gt;", "&amp;", "&quot;", "&#"].iter().any(|e| s.contains(e)),
        Mode::Unicode => escape("\\u", 4) || s.contains("\\u{"),
        Mode::Hex => s.len() >= 8 && hex_decode(s).is_ok_and(|b| text(&b)),
        _ => false,
    };
    encoded.then_some((mode, Dir::Decode))
}

/// Splits and decodes a JWT (a leading "Bearer " is dropped). Only reads it: see `jwt_verify`
/// for the signature.
pub fn jwt_decode(token: &str) -> Result<JwtView, String> {
    let tok = jwt_body(token);
    let parts: Vec<&str> = tok.split('.').collect();
    if parts.len() == 5 {
        return Err(t("Đây là JWE (5 phần, đã mã hoá): không đọc được nội dung khi không có khoá").to_string());
    }
    if parts.len() != 3 {
        return Err(tf(format!("JWT cần 3 phần cách nhau bởi dấu chấm (header.payload.signature), ở đây có {}", parts.len())));
    }
    let part = |i: usize, name: &str| -> Result<serde_json::Value, String> {
        let bytes = b64_decode(parts[i]).map_err(|e| tf(format!("{name}: {e}")))?;
        let text = String::from_utf8(bytes).map_err(|_| tf(format!("{name}: không phải văn bản UTF-8")))?;
        serde_json::from_str(&text).map_err(|e| tf(format!("{name}: JSON không hợp lệ ({e})")))
    };
    let header = part(0, "Header")?;
    let payload = part(1, "Payload")?;
    let sig_len = if parts[2].is_empty() { 0 } else { b64_decode(parts[2]).map_err(|e| tf(format!("Signature: {e}")))?.len() };
    let s = |v: &serde_json::Value, k: &str| v.get(k).and_then(|x| x.as_str()).unwrap_or("").to_string();
    let times = ["exp", "iat", "nbf"]
        .into_iter()
        .filter_map(|k| {
            let v = payload.get(k)?;
            v.as_i64().or_else(|| v.as_f64().map(|f| f as i64)).map(|n| (k, n))
        })
        .collect();
    Ok(JwtView {
        header: serde_json::to_string_pretty(&header).unwrap_or_default(),
        payload: serde_json::to_string_pretty(&payload).unwrap_or_default(),
        alg: s(&header, "alg"),
        typ: s(&header, "typ"),
        sig_len,
        times,
    })
}

pub fn jwt_status(times: &[(&str, i64)], now: i64) -> JwtTime {
    let get = |k: &str| times.iter().find(|(n, _)| *n == k).map(|(_, v)| *v);
    if get("exp").is_some_and(|e| e <= now) {
        JwtTime::Expired
    } else if get("nbf").is_some_and(|n| n > now) {
        JwtTime::NotYet
    } else if get("exp").is_some() {
        JwtTime::Valid
    } else {
        JwtTime::NoExp
    }
}

/// "2018-01-18 01:30:22 UTC" and the same moment in local time.
pub fn fmt_ts(secs: i64) -> Option<(String, String)> {
    let utc = chrono::DateTime::from_timestamp(secs, 0)?;
    let local = utc.with_timezone(&chrono::Local);
    Some((utc.format("%Y-%m-%d %H:%M:%S UTC").to_string(), local.format("%Y-%m-%d %H:%M:%S %:z").to_string()))
}

/// "sau 3 giờ" / "2 ngày trước" for a moment `diff` seconds from now.
pub fn rel(diff: i64) -> String {
    let a = diff.unsigned_abs();
    let future = diff >= 0;
    match (a, future) {
        (0..=59, true) => tf(format!("sau {a} giây")),
        (0..=59, false) => tf(format!("{a} giây trước")),
        (60..=3599, true) => tf(format!("sau {} phút", a / 60)),
        (60..=3599, false) => tf(format!("{} phút trước", a / 60)),
        (3600..=86399, true) => tf(format!("sau {} giờ", a / 3600)),
        (3600..=86399, false) => tf(format!("{} giờ trước", a / 3600)),
        // Days up to two years ("exp in 90 days" is what one checks), then years: "3263 days ago" says little.
        (63_072_000.., true) => tf(format!("sau {} năm", a / 31_536_000)),
        (63_072_000.., false) => tf(format!("{} năm trước", a / 31_536_000)),
        (_, true) => tf(format!("sau {} ngày", a / 86400)),
        (_, false) => tf(format!("{} ngày trước", a / 86400)),
    }
}

fn human_size(n: u64) -> String {
    match n {
        0..1024 => format!("{n} B"),
        1024..1_048_576 => format!("{:.1} KB", n as f64 / 1024.0),
        1_048_576..1_073_741_824 => format!("{:.1} MB", n as f64 / 1_048_576.0),
        _ => format!("{:.2} GB", n as f64 / 1_073_741_824.0),
    }
}

/// "done / total", then the speed and the time left once there is enough to measure.
pub fn progress_text(done: u64, total: u64, secs: f64) -> String {
    let mut s = format!("{} / {}", human_size(done), human_size(total));
    if secs >= 0.5 && done > 0 {
        let rate = done as f64 / secs;
        s.push_str(&format!(" · {}/s", human_size(rate as u64)));
        if total > done {
            let left = ((total - done) as f64 / rate).ceil() as u64;
            s.push_str(&if left >= 60 { format!(" · ~{}:{:02}", left / 60, left % 60) } else { format!(" · ~{left} s") });
        }
    }
    s
}

// ---------- images and URLs ----------

/// The kind of image in `bytes` (one the preview can decode) and its usual file extension.
pub fn image_kind(bytes: &[u8]) -> Option<(&'static str, &'static str)> {
    use image::ImageFormat as F;
    match image::guess_format(bytes).ok()? {
        F::Png => Some(("PNG", "png")),
        F::Jpeg => Some(("JPEG", "jpg")),
        F::Gif => Some(("GIF", "gif")),
        F::WebP => Some(("WebP", "webp")),
        F::Bmp => Some(("BMP", "bmp")),
        F::Ico => Some(("ICO", "ico")),
        _ => None,
    }
}

/// The file extension decoded bytes are saved with.
fn save_ext(b: &[u8]) -> &'static str {
    match b {
        _ if image_kind(b).is_some() => image_kind(b).map_or("bin", |(_, ext)| ext),
        [b'%', b'P', b'D', b'F', b'-', ..] => "pdf",
        [b'P', b'K', 3, 4, ..] => "zip",
        [0x1f, 0x8b, 8, ..] => "gz",
        _ if std::str::from_utf8(b).is_ok_and(|s| !s.contains('\0')) || utf16_text(b).is_some() => "txt",
        _ => "bin",
    }
}

/// The parts of an absolute URL (`scheme://…`), percent-decoded for reading.
#[derive(Debug, PartialEq, Default, Clone)]
pub struct UrlParts {
    pub scheme: String,
    pub user: String,
    /// Whether the URL carries a password (never shown).
    pub password: bool,
    pub host: String,
    pub port: String,
    pub path: String,
    pub query: Vec<(String, String)>,
    pub fragment: String,
}

/// Splits `scheme://user:pass@host:port/path?query#fragment`; None when it is not such a URL.
pub fn url_parts(s: &str) -> Option<UrlParts> {
    let s = s.trim();
    if s.contains(['\n', '\r']) {
        return None;
    }
    let (scheme, rest) = s.split_once("://")?;
    if !scheme.starts_with(|c: char| c.is_ascii_alphabetic()) || !scheme.chars().all(|c| c.is_ascii_alphanumeric() || "+-.".contains(c)) {
        return None;
    }
    let (rest, fragment) = rest.split_once('#').unwrap_or((rest, ""));
    let (rest, query) = match rest.split_once('?') {
        Some((a, q)) => (a, Some(q)),
        None => (rest, None),
    };
    let (auth, path) = match rest.find('/') {
        Some(i) => (&rest[..i], &rest[i..]),
        None => (rest, ""),
    };
    let (userinfo, hostport) = match auth.rsplit_once('@') {
        Some((u, h)) => (u, h),
        None => ("", auth),
    };
    let (user, password) = match userinfo.split_once(':') {
        Some((u, _)) => (u, true),
        None => (userinfo, false),
    };
    let (host, port) = if hostport.starts_with('[') {
        match hostport.find(']') {
            Some(i) => (&hostport[..=i], hostport[i + 1..].strip_prefix(':').unwrap_or("")),
            None => (hostport, ""),
        }
    } else {
        match hostport.rsplit_once(':') {
            Some((h, p)) if p.chars().all(|c| c.is_ascii_digit()) => (h, p),
            _ => (hostport, ""),
        }
    };
    if host.is_empty() && scheme != "file" {
        return None;
    }
    let dec = |x: &str| url_decode(x, true).unwrap_or_else(|_| x.to_string());
    let query = query
        .map(|q| {
            q.split('&')
                .filter(|kv| !kv.is_empty())
                .map(|kv| match kv.split_once('=') {
                    Some((k, v)) => (dec(k), dec(v)),
                    None => (dec(kv), String::new()),
                })
                .collect()
        })
        .unwrap_or_default();
    Some(UrlParts {
        scheme: scheme.to_ascii_lowercase(),
        user: dec(user),
        password,
        host: host.to_lowercase(),
        port: port.to_string(),
        path: url_decode(path, false).unwrap_or_else(|_| path.to_string()),
        query,
        fragment: dec(fragment),
    })
}

/// The port a scheme uses when the URL names none.
pub fn default_port(scheme: &str) -> Option<u16> {
    match scheme {
        "http" | "ws" => Some(80),
        "https" | "wss" => Some(443),
        "ftp" => Some(21),
        "ssh" | "sftp" => Some(22),
        "postgres" | "postgresql" => Some(5432),
        "mysql" => Some(3306),
        "redis" => Some(6379),
        "mongodb" => Some(27017),
        _ => None,
    }
}

/// Query parameters as a JSON object; a key given more than once becomes an array.
pub fn query_json(q: &[(String, String)]) -> String {
    let mut map = serde_json::Map::new();
    for (k, v) in q {
        match map.get_mut(k) {
            Some(serde_json::Value::Array(a)) => a.push(v.clone().into()),
            Some(old) => *old = serde_json::Value::Array(vec![old.clone(), v.clone().into()]),
            None => {
                map.insert(k.clone(), v.clone().into());
            }
        }
    }
    serde_json::to_string_pretty(&serde_json::Value::Object(map)).unwrap_or_default()
}

/// The MIME type a `data:` URL of these bytes carries: sniffed for images, else from the file
/// extension, else text or octet-stream.
pub fn data_url_mime(bytes: &[u8], file_name: Option<&str>) -> &'static str {
    if let Some((_, ext)) = image_kind(bytes) {
        return match ext {
            "png" => "image/png",
            "jpg" => "image/jpeg",
            "gif" => "image/gif",
            "webp" => "image/webp",
            "bmp" => "image/bmp",
            _ => "image/x-icon",
        };
    }
    let ext = file_name.and_then(|n| n.rsplit_once('.')).map(|(_, e)| e.to_ascii_lowercase()).unwrap_or_default();
    let by_ext = match ext.as_str() {
        "svg" => Some("image/svg+xml"),
        "avif" => Some("image/avif"),
        "pdf" => Some("application/pdf"),
        "json" => Some("application/json"),
        "js" | "mjs" => Some("text/javascript"),
        "css" => Some("text/css"),
        "html" | "htm" => Some("text/html"),
        "csv" => Some("text/csv"),
        "xml" => Some("application/xml"),
        "woff2" => Some("font/woff2"),
        "woff" => Some("font/woff"),
        "ttf" => Some("font/ttf"),
        "otf" => Some("font/otf"),
        "mp3" => Some("audio/mpeg"),
        "wav" => Some("audio/wav"),
        "ogg" => Some("audio/ogg"),
        "mp4" => Some("video/mp4"),
        "webm" => Some("video/webm"),
        "wasm" => Some("application/wasm"),
        "zip" => Some("application/zip"),
        _ => None,
    };
    match by_ext {
        Some(m) => m,
        None if std::str::from_utf8(bytes).is_ok() => "text/plain;charset=utf-8",
        None => "application/octet-stream",
    }
}

/// How line breaks of typed text are hashed / signed.
#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default, Debug)]
pub enum Eol {
    /// As typed or pasted.
    #[default]
    Keep,
    Lf,
    Crlf,
}

/// The text with its line breaks made LF or CRLF (a mix of both included).
pub fn apply_eol(s: &str, eol: Eol) -> std::borrow::Cow<'_, str> {
    match eol {
        Eol::Keep => s.into(),
        Eol::Lf if !s.contains('\r') => s.into(),
        Eol::Lf => s.replace("\r\n", "\n").into(),
        Eol::Crlf if !s.contains('\n') => s.into(),
        Eol::Crlf => s.replace("\r\n", "\n").replace('\n', "\r\n").into(),
    }
}

/// The text of a file loaded into the input: UTF-8 (a BOM is dropped) or UTF-16 with a BOM, as
/// Notepad and Windows PowerShell write it.
pub fn text_from_file(b: &[u8]) -> Result<String, String> {
    let utf16 = |rest: &[u8], le: bool| {
        let units = rest.chunks(2).map(|c| if c.len() < 2 { 0xfffd } else if le { u16::from_le_bytes([c[0], c[1]]) } else { u16::from_be_bytes([c[0], c[1]]) });
        char::decode_utf16(units).map(|r| r.unwrap_or('\u{fffd}')).collect::<String>()
    };
    match b {
        [0xff, 0xfe, rest @ ..] => Ok(utf16(rest, true)),
        [0xfe, 0xff, rest @ ..] => Ok(utf16(rest, false)),
        _ => {
            let b = b.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(b);
            std::str::from_utf8(b).map(str::to_string).map_err(|e| tf(format!("Tệp không phải văn bản UTF-8 (byte lỗi ở vị trí {}): dùng Base64 / Hex mã hoá cho tệp nhị phân", e.valid_up_to() + 1)))
        }
    }
}

/// Writes a file through a temp file beside it and a rename: a full disk or a crash must not leave
/// half of it over the one being replaced. (`theme::write_atomic` takes text only.)
fn write_file(path: &std::path::Path, bytes: &[u8]) -> std::io::Result<()> {
    let name = path.file_name().ok_or(std::io::ErrorKind::InvalidInput)?.to_string_lossy();
    let tmp = path.with_file_name(format!(".{name}.tmp-{}", std::process::id()));
    let write = || {
        let mut f = std::fs::File::create(&tmp)?;
        std::io::Write::write_all(&mut f, bytes)?;
        f.sync_all()
    };
    let res = write().and_then(|()| crate::theme::replace_file(&tmp, path));
    if res.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    res
}

// ---------- background jobs ----------

struct Job<T> {
    total: u64,
    started: std::time::Instant,
    done: Arc<AtomicU64>,
    cancel: Arc<AtomicBool>,
    slot: Arc<Mutex<Option<Result<T, String>>>>,
}

impl<T: Send + 'static> Job<T> {
    fn spawn(ctx: &egui::Context, path: PathBuf, total: u64, work: fn(std::fs::File, &AtomicU64, &AtomicBool) -> Result<T, String>) -> Self {
        let job = Job { total, started: std::time::Instant::now(), done: Arc::default(), cancel: Arc::default(), slot: Arc::new(Mutex::new(None)) };
        let (done, cancel, slot, ctx) = (job.done.clone(), job.cancel.clone(), job.slot.clone(), ctx.clone());
        std::thread::spawn(move || {
            // A panic in the worker (out of memory on a huge read…) must still end the job, or the
            // page would show its progress bar forever.
            let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                std::fs::File::open(&path).map_err(|e| tf(format!("Không mở được tệp: {e}"))).and_then(|f| work(f, &done, &cancel))
            }))
            .unwrap_or_else(|_| Err(t("Lỗi không mong muốn khi đọc tệp").to_string()));
            *slot.lock().unwrap_or_else(|e| e.into_inner()) = Some(r);
            ctx.request_repaint();
        });
        job
    }
    /// "1.2 GB / 4.0 GB · 350.0 MB/s · ~8 s" for the progress bar.
    fn progress_text(&self) -> String {
        progress_text(self.done.load(Ordering::Relaxed), self.total, self.started.elapsed().as_secs_f64())
    }
    fn take(&self) -> Option<Result<T, String>> {
        self.slot.lock().unwrap_or_else(|e| e.into_inner()).take()
    }
    fn fraction(&self) -> f32 {
        if self.total == 0 { 0.0 } else { (self.done.load(Ordering::Relaxed) as f64 / self.total as f64).min(1.0) as f32 }
    }
}

struct FileSrc {
    path: PathBuf,
    name: String,
    size: u64,
    /// The bytes, for Base64 / Hex (hashes stream the file instead).
    bytes: Option<Arc<Vec<u8>>>,
}

/// The codec result shown in the output pane.
enum Out {
    Empty,
    Text(String),
    /// Decoded bytes that are not UTF-8 text: the reason, shown with a hex dump.
    Bytes(String),
    Err(String),
}

// ---------- page ----------

pub struct State {
    o: Opts,
    saved_o: Opts,
    prev_o: Opts,
    input: String,
    key: String,
    show_key: bool,
    expected: String,
    file: Option<FileSrc>,
    load_job: Option<Job<Vec<u8>>>,
    hash_job: Option<Job<Hashes>>,
    /// A text file being read into the input (the modes that take text), and its name.
    text_job: Option<Job<Vec<u8>>>,
    text_name: String,
    dirty: bool,
    out: Out,
    /// The decoded bytes behind `out` (Base64 / Hex decode), for "Save file".
    decoded: Option<Vec<u8>>,
    jwt: Option<Result<JwtView, String>>,
    hashes: Option<Result<Hashes, String>>,
    hmac: Option<Result<Vec<u8>, String>>,
    /// A MAC pasted to compare with the computed one.
    mac_expected: String,
    /// The JWT secret: kept in memory only, never saved.
    jwt_secret: String,
    show_jwt_secret: bool,
    /// The verdict on the token's signature, and the key it was checked with.
    sig: Option<(Vec<u8>, SigCheck)>,
    /// The preview of decoded bytes that are an image: texture, size in pixels, kind.
    img: Option<Result<(egui::TextureHandle, [usize; 2], &'static str), String>>,
    /// The parts of the URL in the input (URL mode).
    url: Option<UrlParts>,
    /// A note over the decoded result: what was decompressed, or why it could not be.
    note: Option<(String, bool)>,
    /// A better mode / direction for what was pasted, offered over the result.
    suggest: Option<(Mode, Dir)>,
    /// The JWT builder's header and payload JSON.
    jwt_header: String,
    jwt_payload: String,
    /// "n ký tự · n byte" of the input and of the result, worked out in `refresh`.
    in_info: String,
    out_info: String,
}

impl Default for State {
    fn default() -> Self {
        let o = load_opts();
        // Made-up content for a screenshot run, whose pages would all be empty otherwise.
        let shot = std::env::var_os("DEVSUITE_NATIVE_SHOT").is_some();
        let demo = |k: &str| if shot { std::env::var(k).unwrap_or_default() } else { String::new() };
        let default_header = "{\n  \"alg\": \"HS256\",\n  \"typ\": \"JWT\"\n}";
        // The header shown names the algorithm the saved options sign with.
        let jwt_header = jwt_alg_name(o.jwt_alg).filter(|a| *a != "HS256").and_then(|a| header_set_alg(default_header, a)).unwrap_or_else(|| default_header.into());
        State {
            saved_o: o.clone(),
            prev_o: o.clone(),
            o,
            input: demo("DEVSUITE_NATIVE_ENC_INPUT"),
            key: demo("DEVSUITE_NATIVE_ENC_KEY"),
            show_key: false,
            expected: demo("DEVSUITE_NATIVE_ENC_EXPECTED"),
            file: None,
            load_job: None,
            hash_job: None,
            text_job: None,
            text_name: String::new(),
            dirty: true,
            out: Out::Empty,
            decoded: None,
            jwt: None,
            hashes: None,
            hmac: None,
            mac_expected: String::new(),
            jwt_secret: demo("DEVSUITE_NATIVE_ENC_KEY"),
            show_jwt_secret: false,
            sig: None,
            img: None,
            url: None,
            note: None,
            suggest: None,
            jwt_header,
            jwt_payload: "{\n  \"sub\": \"1234567890\",\n  \"name\": \"John Doe\",\n  \"iat\": 1516239022\n}".into(),
            in_info: String::new(),
            out_info: String::new(),
        }
    }
}

impl State {
    /// Whether the current mode takes a file as its input.
    fn file_mode(&self) -> bool {
        match self.o.mode {
            Mode::Base64 | Mode::Hex | Mode::BaseN => self.o.dir == Dir::Encode,
            Mode::Hash => self.o.hash_file,
            _ => false,
        }
    }

    fn busy(&self) -> bool {
        self.load_job.is_some() || self.hash_job.is_some() || self.text_job.is_some()
    }

    fn open_file(&mut self, ctx: &egui::Context, path: PathBuf) {
        let meta = match std::fs::metadata(&path) {
            Ok(m) if m.is_file() => m,
            Ok(_) => return kit::toast(ctx, kit::Kind::Error, t("Hãy chọn một tệp, không phải thư mục")),
            Err(e) => return kit::toast(ctx, kit::Kind::Error, tf(format!("Không mở được tệp: {e}"))),
        };
        self.cancel_jobs();
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let size = meta.len();
        self.file = Some(FileSrc { path, name, size, bytes: None });
        self.hashes = None;
        if self.o.mode == Mode::Hash {
            self.o.hash_file = true;
        }
        self.dirty = true;
        self.ensure_jobs(ctx);
    }

    fn pick_file(&mut self, ctx: &egui::Context) {
        if let Some(path) = rfd::FileDialog::new().set_title(t("Chọn tệp")).pick_file() {
            self.open_file(ctx, path);
        }
    }

    /// Whether the current mode reads a dropped / opened file as text into its input (the decode
    /// directions, URL / HTML / Unicode, the JWT reader and HMAC).
    fn text_file_ok(&self) -> bool {
        !self.file_mode() && self.o.mode != Mode::Hash && !(self.o.mode == Mode::Jwt && self.o.jwt_build)
    }

    /// Reads a text file (≤ 10 MB) into the input on a worker thread.
    fn open_text_file(&mut self, ctx: &egui::Context, path: PathBuf) {
        let size = match std::fs::metadata(&path) {
            Ok(m) if m.is_file() => m.len(),
            Ok(_) => return kit::toast(ctx, kit::Kind::Error, t("Hãy chọn một tệp, không phải thư mục")),
            Err(e) => return kit::toast(ctx, kit::Kind::Error, tf(format!("Không mở được tệp: {e}"))),
        };
        if size > MAX_TEXT_FILE {
            return kit::toast(ctx, kit::Kind::Error, tf(format!("Tệp quá lớn ({}) để đọc làm văn bản: tối đa 10 MB", human_size(size))));
        }
        if let Some(j) = self.text_job.take() {
            j.cancel.store(true, Ordering::Relaxed);
        }
        self.text_name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        self.text_job = Some(Job::spawn(ctx, path, size, read_all));
    }

    fn pick_text_file(&mut self, ctx: &egui::Context) {
        if let Some(path) = rfd::FileDialog::new().set_title(t("Mở tệp văn bản")).pick_file() {
            self.open_text_file(ctx, path);
        }
    }

    fn cancel_jobs(&mut self) {
        for c in [self.load_job.as_ref().map(|j| &j.cancel), self.hash_job.as_ref().map(|j| &j.cancel), self.text_job.as_ref().map(|j| &j.cancel)].into_iter().flatten() {
            c.store(true, Ordering::Relaxed);
        }
        self.load_job = None;
        self.hash_job = None;
        self.text_job = None;
    }

    fn clear(&mut self) {
        self.cancel_jobs();
        self.input.clear();
        self.expected.clear();
        self.file = None;
        self.hashes = None;
        self.dirty = true;
    }

    fn poll(&mut self, ctx: &egui::Context) {
        if let Some(r) = self.load_job.as_ref().and_then(|j| j.take()) {
            self.load_job = None;
            match r {
                Ok(b) => {
                    if let Some(f) = &mut self.file {
                        f.bytes = Some(Arc::new(b));
                    }
                }
                Err(e) => {
                    self.file = None;
                    kit::toast(ctx, kit::Kind::Error, e);
                }
            }
            self.dirty = true;
        }
        if let Some(r) = self.hash_job.as_ref().and_then(|j| j.take()) {
            self.hash_job = None;
            self.hashes = Some(r);
        }
        if let Some(r) = self.text_job.as_ref().and_then(|j| j.take()) {
            self.text_job = None;
            match r.and_then(|b| text_from_file(&b)) {
                Ok(s) => {
                    self.input = s;
                    self.dirty = true;
                    kit::toast(ctx, kit::Kind::Ok, tf(format!("Đã nạp {} vào đầu vào", self.text_name)));
                }
                Err(e) => kit::toast(ctx, kit::Kind::Error, e),
            }
        }
        if self.busy() {
            ctx.request_repaint_after(std::time::Duration::from_millis(60));
        }
        // A file dropped on the window feeds the modes that take one; in Hash mode it switches
        // from text to the file.
        if self.file_mode() || self.o.mode == Mode::Hash {
            let dropped = ctx.input(|i| i.raw.dropped_files.first().map(|f| f.path().to_path_buf()).filter(|p| !p.as_os_str().is_empty()));
            if let Some(path) = dropped {
                self.open_file(ctx, path);
            }
        } else if self.text_file_ok() {
            // The text modes read a dropped file as text (a .b64 / .hex / token file…).
            let dropped = ctx.input(|i| i.raw.dropped_files.first().map(|f| f.path().to_path_buf()).filter(|p| !p.as_os_str().is_empty()));
            if let Some(path) = dropped {
                self.open_text_file(ctx, path);
            }
        }
        self.ensure_jobs(ctx);
    }

    /// Recomputes the result of the current mode from the input, and the counts shown over the
    /// panes (counting a 10 MB text every frame would make the page sluggish).
    fn refresh(&mut self) {
        self.refresh_result();
        self.suggest = if self.file.is_none() || !self.file_mode() { suggest(self.o.mode, self.o.dir, &self.input) } else { None };
        self.in_info = if self.input.is_empty() { String::new() } else { Self::count_info(&self.input) };
        self.out_info = match &self.out {
            Out::Text(s) if !self.hex_view() => Self::count_info(s),
            Out::Text(_) => self.decoded.as_ref().map(|b| human_size(b.len() as u64)).unwrap_or_default(),
            Out::Bytes(_) => self.decoded.as_ref().map(|b| human_size(b.len() as u64)).unwrap_or_default(),
            _ => String::new(),
        };
    }

    /// Whether text encoded in this mode is one long run, to be broken anywhere. Not hex (its bytes
    /// may be spaced, and a break must not split one) nor HTML / Unicode, which still have words.
    fn unspaced(&self) -> bool {
        matches!(self.o.mode, Mode::Base64 | Mode::Url | Mode::BaseN)
    }

    /// Whether the result pane shows decoded bytes as hex.
    fn hex_view(&self) -> bool {
        self.o.out_hex && self.o.dir == Dir::Decode && matches!(self.o.mode, Mode::Base64 | Mode::Hex | Mode::BaseN)
    }

    /// The decoded bytes as hex when they are neither text nor an image (a key, a digest…).
    fn binary_hex(&self) -> Option<String> {
        match (&self.out, &self.decoded) {
            (Out::Bytes(_), Some(b)) if self.binary_hex_ready() => Some(hex_encode(b, false, false)),
            _ => None,
        }
    }

    /// Whether `binary_hex` has something, without building it (asked every frame).
    fn binary_hex_ready(&self) -> bool {
        matches!((&self.out, &self.decoded), (Out::Bytes(_), Some(b)) if image_kind(b).is_none())
    }

    fn refresh_result(&mut self) {
        self.dirty = false;
        let o = self.o.clone();
        self.decoded = None;
        self.img = None;
        self.url = None;
        self.note = None;
        match o.mode {
            m if m.is_codec() => {
                if self.file_mode() && self.file.as_ref().is_some_and(|f| f.bytes.is_none()) {
                    // Still being read: the result of the text typed before is not the file's.
                    self.out = Out::Empty;
                    return;
                }
                let file_bytes = if self.file_mode() { self.file.as_ref().and_then(|f| f.bytes.clone()) } else { None };
                if file_bytes.is_none() && self.input.is_empty() {
                    self.out = Out::Empty;
                    return;
                }
                let src = |s: &String| file_bytes.as_ref().map_or(s.as_bytes().to_vec(), |b| b.to_vec());
                self.out = match (m, o.dir) {
                    (Mode::Base64, Dir::Encode) if o.b64_data_url => {
                        // A data URL is standard Base64 with padding on one line (RFC 2397).
                        let data = src(&self.input);
                        let name = file_bytes.as_ref().and_then(|_| self.file.as_ref()).map(|f| f.name.as_str());
                        Out::Text(format!("data:{};base64,{}", data_url_mime(&data, name), b64_encode(&data, false, true)))
                    }
                    (Mode::Base64, Dir::Encode) => Out::Text(wrap_lines(&b64_encode(&src(&self.input), o.b64_url, o.b64_pad), o.b64_wrap)),
                    (Mode::Base64, Dir::Decode) => self.bytes_out(b64_decode(&self.input)),
                    (Mode::Url, Dir::Encode) => Out::Text(url_encode(&self.input, o.url_full)),
                    (Mode::Url, Dir::Decode) => url_decode(&self.input, o.url_plus).map_or_else(Out::Err, Out::Text),
                    (Mode::Html, Dir::Encode) => Out::Text(html_encode(&self.input, o.html_ascii)),
                    (Mode::Html, Dir::Decode) => Out::Text(html_decode(&self.input)),
                    (Mode::Unicode, Dir::Encode) => Out::Text(unicode_encode(&self.input, o.uni_brace)),
                    (Mode::Unicode, Dir::Decode) => unicode_decode(&self.input).map_or_else(Out::Err, Out::Text),
                    (Mode::Hex, Dir::Encode) => Out::Text(hex_encode(&src(&self.input), o.hex_sep, o.hex_upper)),
                    (Mode::Hex, Dir::Decode) => self.bytes_out(hex_decode(&self.input)),
                    (Mode::BaseN, Dir::Encode) => {
                        let data = src(&self.input);
                        match o.basen {
                            BaseKind::B32 => Out::Text(b32_encode(&data, o.b32_pad)),
                            BaseKind::B58 if data.len() > MAX_B58 => Out::Err(t("Base58 chỉ dùng cho dữ liệu ngắn (tối đa 64 KB)").to_string()),
                            BaseKind::B58 => Out::Text(b58_encode(&data)),
                            BaseKind::A85 => Out::Text(a85_encode(&data, o.a85_wrap)),
                        }
                    }
                    (Mode::BaseN, Dir::Decode) => self.bytes_out(match o.basen {
                        BaseKind::B32 => b32_decode(&self.input),
                        BaseKind::B58 => b58_decode(&self.input),
                        BaseKind::A85 => a85_decode(&self.input),
                    }),
                    _ => Out::Empty,
                };
                if m == Mode::Url {
                    self.url = url_parts(&self.input).or_else(|| if let Out::Text(t) = &self.out { url_parts(t) } else { None });
                }
            }
            Mode::Jwt => {
                self.sig = None;
                self.jwt = if self.input.trim().is_empty() {
                    None
                } else if too_long_to_edit(&self.input) {
                    Some(Err(tf(format!("Token quá dài ({}): chỉ đọc được token tối đa 1 MB.", human_size(self.input.len() as u64)))))
                } else {
                    Some(jwt_decode(&self.input))
                };
            }
            Mode::Hash => {
                if !o.hash_file {
                    self.hashes = Some(Ok(hash_all(apply_eol(&self.input, o.eol).as_bytes())));
                }
            }
            Mode::Hmac => {
                let key = if o.hmac_key_b64 {
                    b64_decode(&self.key).map_err(|e| tf(format!("Khoá Base64 không hợp lệ: {e}")))
                } else if o.hmac_key_hex { hex_decode(&self.key).map_err(|e| tf(format!("Khoá hex không hợp lệ: {e}"))) } else { Ok(self.key.as_bytes().to_vec()) };
                self.hmac = Some(key.map(|k| hmac(o.hmac_algo, &k, apply_eol(&self.input, o.eol).as_bytes())));
            }
            _ => {}
        }
    }

    /// Decoded bytes as text, or a note that they are binary (kept for "Save file").
    fn bytes_out(&mut self, r: Result<Vec<u8>, String>) -> Out {
        let r = r.and_then(|b| self.maybe_inflate(b));
        match r {
            Ok(b) => {
                if self.hex_view() {
                    let out = Out::Text(hex_encode(&b, false, false));
                    self.decoded = Some(b);
                    return out;
                }
                if let Some((kind, _)) = image_kind(&b) {
                    let out = Out::Bytes(tf(format!("Dữ liệu giải mã là ảnh {kind} ({}). Lưu thành tệp bằng nút Lưu tệp.", human_size(b.len() as u64))));
                    self.decoded = Some(b);
                    return out;
                }
                if let Some(s) = utf16_text(&b) {
                    let read = t("Đọc theo UTF-16 (như powershell -EncodedCommand)");
                    self.note = Some(match self.note.take() {
                        Some((n, ok)) => (format!("{n} · {read}"), ok),
                        None => (read.to_string(), true),
                    });
                    self.decoded = Some(b);
                    return Out::Text(s);
                }
                let out = match std::str::from_utf8(&b) {
                    // Valid UTF-8, but nobody's text: shown as text the bytes would be invisible.
                    Ok(s) if s.contains('\0') => Out::Bytes(tf(format!("Dữ liệu giải mã ({}) có byte 0: có thể đây là tệp nhị phân, hãy chép dạng hex hoặc lưu thành tệp.", human_size(b.len() as u64)))),
                    Ok(s) => Out::Text(s.to_string()),
                    Err(e) => Out::Bytes(tf(format!(
                        "Dữ liệu giải mã ({}) không phải văn bản UTF-8: byte lỗi đầu tiên ở vị trí {}. Có thể đây là tệp nhị phân, hãy lưu thành tệp.",
                        human_size(b.len() as u64),
                        e.valid_up_to() + 1
                    ))),
                };
                self.decoded = Some(b);
                out
            }
            Err(e) => Out::Err(e),
        }
    }

    /// Decompresses decoded bytes as the Inflate option says, leaving a note about it.
    fn maybe_inflate(&mut self, b: Vec<u8>) -> Result<Vec<u8>, String> {
        let done = |kind: &str, from: usize, to: usize| tf(format!("Đã giải nén {kind}: {} → {}", human_size(from as u64), human_size(to as u64)));
        match self.o.inflate {
            Inflate::Off => Ok(b),
            Inflate::Raw => {
                let (out, _) = inflate(&b, MAX_INFLATE).map_err(|e| tf(format!("Giải nén deflate thất bại: {e}")))?;
                self.note = Some((done("deflate", b.len(), out.len()), true));
                Ok(out)
            }
            Inflate::Auto => match decompress_auto(&b, MAX_INFLATE) {
                Some((kind, Ok(out))) => {
                    self.note = Some((done(kind, b.len(), out.len()), true));
                    Ok(out)
                }
                // One text in thirty that starts with "H", "X", "h", "x"… passes for a zlib header:
                // compressed data is not clean text, so nothing is said about these.
                Some(("zlib", Err(_))) if std::str::from_utf8(&b).is_ok_and(|s| !s.contains('\0')) => Ok(b),
                Some((kind, Err(e))) => {
                    self.note = Some((tf(format!("Trông giống {kind} nhưng không giải nén được: {e}")), false));
                    Ok(b)
                }
                None => Ok(b),
            },
        }
    }

    fn set_mode(&mut self, m: Mode) {
        let was_hash = self.o.mode == Mode::Hash;
        self.o.mode = m;
        // A hash still running has no place in Base64 / Hex (it held up the file read there, and
        // its result would outlive the file); a half-read file is not wanted by Hash either.
        if was_hash != (m == Mode::Hash) {
            let job = if was_hash { self.hash_job.take().map(|j| j.cancel) } else { self.load_job.take().map(|j| j.cancel) };
            if let Some(c) = job {
                c.store(true, Ordering::Relaxed);
            }
        }
        // The text modes, JWT and HMAC take no file.
        if !matches!(m, Mode::Base64 | Mode::Hex | Mode::BaseN | Mode::Hash) {
            self.cancel_jobs();
            self.file = None;
            // The file's hashes go with it: back in Hash mode they would describe a file no
            // longer shown.
            if self.o.hash_file {
                self.hashes = None;
            }
        }
        self.dirty = true;
    }

    /// Starts the read (Base64 / Hex) or the hash (Hash) the attached file still needs.
    fn ensure_jobs(&mut self, ctx: &egui::Context) {
        if !self.file_mode() || self.busy() {
            return;
        }
        let Some(f) = &self.file else { return };
        let (path, size) = (f.path.clone(), f.size);
        if self.o.mode == Mode::Hash {
            if self.hashes.is_none() {
                self.hash_job = Some(Job::spawn(ctx, path, size, |f, d, c| hash_reader(std::io::BufReader::new(f), d, c)));
            }
        } else if f.bytes.is_none() {
            if size > MAX_TEXT_FILE {
                self.file = None;
                // Hashes of the file that is let go would describe no file in Hash mode.
                if self.o.hash_file {
                    self.hashes = None;
                }
                self.dirty = true;
                kit::toast(ctx, kit::Kind::Error, tf(format!("Tệp quá lớn ({}) để chuyển thành văn bản: tối đa 10 MB. Dùng Hash cho tệp lớn.", human_size(size))));
            } else {
                self.load_job = Some(Job::spawn(ctx, path, size, read_all));
            }
        }
    }

    /// Puts the result in the input and flips the direction. The input takes what a text file may
    /// hold: a decompressed result can be 64 MB, too much to convert on every change.
    fn swap(&mut self, ctx: &egui::Context) {
        if let Out::Text(s) = &self.out {
            if s.len() as u64 > MAX_TEXT_FILE {
                return kit::toast(ctx, kit::Kind::Error, tf(format!("Kết quả quá lớn ({}) để đưa lên đầu vào: tối đa 10 MB. Hãy lưu thành tệp.", human_size(s.len() as u64))));
            }
            self.input = s.clone();
            self.file = None;
            self.o.dir = if self.o.dir == Dir::Encode { Dir::Decode } else { Dir::Encode };
            self.dirty = true;
        }
    }

    /// The main result of the current mode as text, for Ctrl+Shift+C.
    fn primary_result(&self) -> Option<String> {
        match self.o.mode {
            Mode::Jwt if self.o.jwt_build => self.jwt_secret_bytes().ok().and_then(|k| jwt_sign(&self.jwt_header, &self.jwt_payload, self.o.jwt_alg, &k).ok()),
            Mode::Jwt => self.jwt.as_ref().and_then(|j| j.as_ref().ok()).map(|v| v.payload.clone()),
            Mode::Hmac => self.hmac.as_ref().and_then(|m| m.as_ref().ok()).map(|m| hex_encode(m, false, false)),
            // SHA-256, or the hash the pasted value matched.
            Mode::Hash if !self.o.hash_file && self.input.is_empty() => None,
            Mode::Hash => self.hashes.as_ref().and_then(|h| h.as_ref().ok()).map(|hs| {
                let i = match compare(&self.expected, hs) {
                    Cmp::Match(i) => i,
                    _ => 2,
                };
                hash_form(&hs[i], self.o.hash_upper, self.o.hash_b64)
            }),
            _ => if let Out::Text(s) = &self.out { Some(s.clone()) } else { self.binary_hex() },
        }
    }

    pub fn ui(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let ctx = ui.ctx().clone();
        self.poll(&ctx);
        let (copy_key, open_key, save_key) = ctx.input_mut(|i| {
            (
                i.consume_shortcut(&egui::KeyboardShortcut::new(egui::Modifiers::COMMAND | egui::Modifiers::SHIFT, egui::Key::C)),
                i.consume_shortcut(&egui::KeyboardShortcut::new(egui::Modifiers::COMMAND, egui::Key::O)),
                i.consume_shortcut(&egui::KeyboardShortcut::new(egui::Modifiers::COMMAND, egui::Key::S)),
            )
        });
        if copy_key {
            match self.primary_result() {
                Some(s) => {
                    ctx.copy_text(s);
                    kit::toast(&ctx, kit::Kind::Ok, t("Đã sao chép kết quả"));
                }
                None => kit::toast(&ctx, kit::Kind::Info, t("Chưa có kết quả để sao chép")),
            }
        }
        if open_key {
            if self.o.mode == Mode::Hash && !self.o.hash_file {
                // As the Text / File switch does: the text's hashes must not stay on screen as if
                // they were the file's when the dialog is cancelled.
                self.o.hash_file = true;
                self.cancel_jobs();
                self.hashes = None;
                self.dirty = true;
            }
            if self.file_mode() {
                self.pick_file(&ctx);
            } else if self.text_file_ok() {
                self.pick_text_file(&ctx);
            } else {
                kit::toast(&ctx, kit::Kind::Info, t("Chế độ này không nhận tệp: dùng Base64 / Hex / Base32 khi mã hoá, hoặc Hash"));
            }
        }

        let bar = kit::toolbar_frame(p).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.add_space(3.0);
            egui::ScrollArea::horizontal().id_salt("tb-enc-modes").show(ui, |ui| {
                ui.horizontal(|ui| {
                    let mut m = self.o.mode;
                    let items = [
                        (Mode::Base64, "Base64"),
                        (Mode::Url, "URL"),
                        (Mode::Html, "HTML"),
                        (Mode::Unicode, "Unicode"),
                        (Mode::Hex, "Hex"),
                        (Mode::BaseN, "Base32/58/85"),
                        (Mode::Jwt, "JWT"),
                        (Mode::Hash, "Hash"),
                        (Mode::Hmac, "HMAC"),
                    ];
                    // Split view: two rows. One row shrank to "Bas…" twice and "HM…".
                    let labels = items.map(|(_, l)| l);
                    let tight = seg_w(ui, &labels) - 12.0 * items.len() as f32;
                    // The keyboard button after the modes: the gaps and its 24 px.
                    let keys_w = ui.spacing().item_spacing.x + 6.0 + 24.0;
                    let two = ui.available_width() < tight + keys_w;
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 6.0;
                        let (first, second) = items.split_at(if two { 5 } else { items.len() });
                        let mut picked = false;
                        if two {
                            picked |= kit::seg(ui, p, &mut m, first);
                        }
                        ui.horizontal(|ui| {
                            // Less than the row: a control shrunk to all of it pushed the button out of sight.
                            let room = egui::vec2((ui.available_width() - keys_w).max(60.0), 28.0);
                            picked |= ui.allocate_ui(room, |ui| kit::seg(ui, p, &mut m, if two { second } else { first })).inner;
                            ui.add_space(6.0);
                            kit::icon_btn(ui, p, "keyboard", "").on_hover_ui(|ui| shortcuts_card(ui, p));
                        });
                        if picked {
                            self.set_mode(m);
                        }
                    });
                });
            });
            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = egui::vec2(8.0, 6.0);
                ui.set_row_height(28.0);
                self.options_ui(ui, p);
            });
            ui.add_space(3.0);
        });
        // On the toolbar's own edge: at the cursor, a strip of page background showed above the line.
        ui.painter().hline(ui.max_rect().x_range(), bar.response.rect.bottom(), Stroke::new(1.0, p.border));

        if self.o != self.prev_o {
            self.prev_o = self.o.clone();
            self.dirty = true;
        }
        if self.dirty {
            self.refresh();
        }
        // The modes with a "Save file" button; the others have nothing to put in a file.
        if save_key && self.o.mode.is_codec() {
            if self.decoded.is_some() || matches!(self.out, Out::Text(_)) {
                self.save_decoded(&ctx);
            } else {
                kit::toast(&ctx, kit::Kind::Info, t("Không có gì để lưu"));
            }
        }

        egui::Frame::new().inner_margin(egui::Margin::same(10)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            match self.o.mode {
                Mode::Jwt => self.jwt_ui(ui, p),
                Mode::Hash => self.hash_ui(ui, p, &ctx),
                Mode::Hmac => self.hmac_ui(ui, p),
                _ => self.codec_ui(ui, p, &ctx),
            }
        });

        if self.o != self.saved_o {
            self.saved_o = self.o.clone();
            save_opts(&self.o);
        }
        // An edit made in the panes above is recomputed at the top of the next frame: ask for it
        // now rather than waiting for the next mouse move.
        if self.dirty {
            ctx.request_repaint();
        }
    }

    fn options_ui(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let o = &mut self.o;
        if o.mode.is_codec() {
            kit::seg(ui, p, &mut o.dir, &[(Dir::Encode, t("Mã hoá")), (Dir::Decode, t("Giải mã"))]);
        }
        let enc = o.dir == Dir::Encode;
        match o.mode {
            Mode::Base64 if enc => {
                group(ui, check_w(ui, "Data URL"));
                ui.checkbox(&mut o.b64_data_url, "Data URL").on_hover_text(t("Kết quả là data:<kiểu MIME>;base64,… để dán vào src của <img>, CSS url(…) hoặc HTML"));
                let plain = !o.b64_data_url;
                let segs = [t("Chuẩn"), "URL-safe"];
                group(ui, seg_w(ui, &segs));
                let why = t("Data URL luôn dùng Base64 chuẩn, có dấu =, trên một dòng");
                ui.add_enabled_ui(plain, |ui| kit::seg(ui, p, &mut o.b64_url, &[(false, segs[0]), (true, segs[1])])).response.on_disabled_hover_text(why);
                group(ui, check_w(ui, t("Có dấu = ở cuối")));
                ui.add_enabled(plain, egui::Checkbox::new(&mut o.b64_pad, t("Có dấu = ở cuối"))).on_disabled_hover_text(why);
                let wraps = [t("Không"), "64 · PEM", "76 · MIME"];
                group(ui, label_w(ui, t("Xuống dòng:"), 13.0) + 8.0 + seg_w(ui, &wraps));
                ui.add_enabled_ui(plain, |ui| {
                    // As tall as the other groups: at 30 px it sat 1 px lower and made the toolbar 2 px higher.
                    ui.spacing_mut().interact_size.y = 28.0;
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(t("Xuống dòng:")).color(p.fg2));
                        kit::seg(ui, p, &mut o.b64_wrap, &[(0, wraps[0]), (64, wraps[1]), (76, wraps[2])]);
                    });
                })
                .response
                .on_disabled_hover_text(why);
            }
            Mode::Base64 => {
                hint(ui, p, t("Nhận cả hai bảng chữ, có hoặc không có dấu ="));
            }
            Mode::Url if enc => {
                group(ui, seg_w(ui, &[t("Thành phần"), t("Cả URL")]));
                kit::seg(ui, p, &mut o.url_full, &[(false, t("Thành phần")), (true, t("Cả URL"))]);
                hint(ui, p, if o.url_full { t("như encodeURI: giữ : / ? # & =") } else { t("như encodeURIComponent") });
            }
            Mode::Url => {
                group(ui, check_w(ui, t("'+' là dấu cách (form)")));
                ui.checkbox(&mut o.url_plus, t("'+' là dấu cách (form)"));
            }
            Mode::Html if enc => {
                group(ui, check_w(ui, t("Mã hoá cả ký tự ngoài ASCII")));
                ui.checkbox(&mut o.html_ascii, t("Mã hoá cả ký tự ngoài ASCII"));
            }
            Mode::Unicode if enc => {
                group(ui, seg_w(ui, &["\\uXXXX", "\\u{…}"]));
                kit::seg(ui, p, &mut o.uni_brace, &[(false, "\\uXXXX"), (true, "\\u{…}")]);
            }
            Mode::Hex if enc => {
                group(ui, check_w(ui, t("Cách byte bằng dấu cách")));
                ui.checkbox(&mut o.hex_sep, t("Cách byte bằng dấu cách"));
                group(ui, check_w(ui, t("Chữ hoa")));
                ui.checkbox(&mut o.hex_upper, t("Chữ hoa"));
            }
            Mode::BaseN => {
                group(ui, seg_w(ui, &["Base32", "Base58", "Ascii85"]));
                kit::seg(ui, p, &mut o.basen, &[(BaseKind::B32, "Base32"), (BaseKind::B58, "Base58"), (BaseKind::A85, "Ascii85")]);
                match o.basen {
                    BaseKind::B32 if enc => {
                        group(ui, check_w(ui, t("Có dấu = ở cuối")));
                        ui.checkbox(&mut o.b32_pad, t("Có dấu = ở cuối"));
                    }
                    BaseKind::A85 if enc => {
                        group(ui, check_w(ui, t("Bọc trong <~ ~>")));
                        ui.checkbox(&mut o.a85_wrap, t("Bọc trong <~ ~>"));
                    }
                    BaseKind::B58 => {
                        hint(ui, p, t("Bảng chữ Bitcoin, không có 0 O I l"));
                    }
                    _ => {}
                }
            }
            Mode::Jwt => {
                kit::seg(ui, p, &mut o.jwt_build, &[(false, t("Đọc token")), (true, t("Tạo token"))]);
                if o.jwt_build {
                    let before = o.jwt_alg;
                    group(ui, seg_w(ui, &["HS256", "HS384", "HS512"]));
                    kit::seg(ui, p, &mut o.jwt_alg, &[(HmacAlgo::Sha256, "HS256"), (HmacAlgo::Sha384, "HS384"), (HmacAlgo::Sha512, "HS512")]);
                    // The header on screen says what the token will carry.
                    if before != o.jwt_alg {
                        if let Some(h) = jwt_alg_name(o.jwt_alg).and_then(|a| header_set_alg(&self.jwt_header, a)) {
                            self.jwt_header = h;
                        }
                    }
                }
            }
            Mode::Hash => {
                let before = o.hash_file;
                kit::seg(ui, p, &mut o.hash_file, &[(false, t("Văn bản")), (true, t("Tệp"))]);
                let mut form = if o.hash_b64 { 2u8 } else { o.hash_upper as u8 };
                group(ui, seg_w(ui, &["hex", "HEX", "Base64"]));
                if kit::seg(ui, p, &mut form, &[(0, "hex"), (1, "HEX"), (2, "Base64")]) {
                    o.hash_upper = form == 1;
                    o.hash_b64 = form == 2;
                }
                if !o.hash_file {
                    eol_ui(ui, p, &mut o.eol);
                }
                if before != o.hash_file {
                    self.cancel_jobs();
                    self.hashes = None;
                    self.dirty = true;
                }
            }
            Mode::Hmac => {
                kit::seg(ui, p, &mut o.hmac_algo, &[(HmacAlgo::Md5, "MD5"), (HmacAlgo::Sha1, "SHA-1"), (HmacAlgo::Sha256, "SHA-256"), (HmacAlgo::Sha384, "SHA-384"), (HmacAlgo::Sha512, "SHA-512")]);
                group(ui, label_w(ui, t("Khoá:"), 13.0) + 8.0 + seg_w(ui, &[t("Văn bản"), "Hex", "Base64"]));
                ui.label(RichText::new(t("Khoá:")).color(p.fg2));
                let mut form = if o.hmac_key_b64 { 2u8 } else { o.hmac_key_hex as u8 };
                if kit::seg(ui, p, &mut form, &[(0, t("Văn bản")), (1, "Hex"), (2, "Base64")]) {
                    o.hmac_key_hex = form == 1;
                    o.hmac_key_b64 = form == 2;
                }
                eol_ui(ui, p, &mut o.eol);
            }
            _ => {}
        }
        let o = &mut self.o;
        if !enc && matches!(o.mode, Mode::Base64 | Mode::Hex | Mode::BaseN) {
            group(ui, label_w(ui, t("Giải nén:"), 13.0) + 8.0 + seg_w(ui, &[t("Tắt"), "gzip / zlib", t("Deflate thô")]) + 8.0 + 14.0);
            ui.label(RichText::new(t("Giải nén:")).color(p.fg2));
            kit::seg(ui, p, &mut o.inflate, &[(Inflate::Off, t("Tắt")), (Inflate::Auto, "gzip / zlib"), (Inflate::Raw, t("Deflate thô"))]);
            // On hover: written out, it took a third line of options in a small window.
            crate::icons::show(ui, "info", 14.0, p.fg3).on_hover_text(format!("{}\n{}", t("Tự nhận gzip (H4sI…) và zlib (eJ…) sau khi giải mã"), t("Deflate thô không có phần đầu để nhận ra: chọn nó khi biết dữ liệu là deflate")));
            group(ui, label_w(ui, t("Xem dạng:"), 13.0) + 8.0 + seg_w(ui, &[t("Văn bản"), "Hex"]));
            ui.label(RichText::new(t("Xem dạng:")).color(p.fg2));
            kit::seg(ui, p, &mut o.out_hex, &[(false, t("Văn bản")), (true, "Hex")]);
        }
    }

    /// A bordered pane: a header row (title, info, buttons on the right) over `body`.
    fn pane(ui: &mut egui::Ui, p: &Palette, title: &str, info: &str, height: f32, buttons: impl FnOnce(&mut egui::Ui), body: impl FnOnce(&mut egui::Ui, f32)) {
        egui::Frame::new().fill(p.bg).stroke(Stroke::new(1.0, p.border)).corner_radius(8).inner_margin(egui::Margin::same(8)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            // The wide view spaces its two panes 10 px apart: that is not for the buttons in here.
            ui.spacing_mut().item_spacing.x = 6.0;
            // Around the body: the border, the margins, the 30 px header and the gap under it.
            let chrome = 2.0 + 16.0 + 30.0 + ui.spacing().item_spacing.y + 4.0;
            // Top-down whatever the caller's layout: the wide view puts the two panes in a row,
            // and a row layout here would put the body beside the header instead of under it.
            ui.vertical(|ui| {
                // A short body (a hex dump) must not end the pane above its neighbour's edge.
                ui.set_min_height(height - 18.0);
                ui.horizontal(|ui| {
                    ui.set_min_height(30.0);
                    ui.label(RichText::new(title).family(crate::theme::semibold()).size(13.0));
                    // Buttons first, then the counts in what is left: in a half-width pane
                    // "12 345 ký tự · 12 345 byte" and three buttons do not fit, and the counts
                    // are what may be cut short (the full text shows on hover).
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        buttons(ui);
                        if !info.is_empty() {
                            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                                ui.add(egui::Label::new(RichText::new(info).size(11.5).color(p.fg3)).truncate());
                            });
                        }
                    });
                });
                ui.add_space(4.0);
                body(ui, (height - chrome).max(60.0));
            });
        });
    }

    fn count_info(s: &str) -> String {
        tf(format!("{} ký tự · {} byte", s.chars().count(), s.len()))
    }

    fn codec_ui(&mut self, ui: &mut egui::Ui, p: &Palette, ctx: &egui::Context) {
        let w = ui.available_width();
        let full_h = ui.available_height();
        // A URL in the input gets its parts below the panes.
        let parts = if self.o.mode == Mode::Url { self.url.clone() } else { None };
        let h = if parts.is_some() { (full_h * 0.36).clamp(170.0, 340.0) } else { full_h };
        let wide = w >= 720.0;
        if let Some(u) = parts {
            if wide {
                let col = (w - 10.0) / 2.0;
                ui.horizontal_top(|ui| {
                    ui.spacing_mut().item_spacing.x = 10.0;
                    ui.allocate_ui(egui::vec2(col, h), |ui| self.input_pane(ui, p, ctx, h));
                    ui.allocate_ui(egui::vec2(col, h), |ui| self.output_pane(ui, p, ctx, h));
                });
                ui.add_space(10.0);
                egui::ScrollArea::vertical().id_salt("tb-enc-url").show(ui, |ui| url_parts_ui(ui, p, &u));
            } else {
                egui::ScrollArea::vertical().id_salt("tb-enc-narrow").show(ui, |ui| {
                    // Low panes: at 200 px the parts began below a 600 px window, unseen.
                    self.input_pane(ui, p, ctx, 150.0);
                    ui.add_space(10.0);
                    self.output_pane(ui, p, ctx, 150.0);
                    ui.add_space(10.0);
                    url_parts_ui(ui, p, &u);
                });
            }
            return;
        }
        if wide {
            let col = (w - 10.0) / 2.0;
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = 10.0;
                ui.allocate_ui(egui::vec2(col, h), |ui| self.input_pane(ui, p, ctx, h));
                ui.allocate_ui(egui::vec2(col, h), |ui| self.output_pane(ui, p, ctx, h));
            });
        } else {
            let each = ((h - 10.0 - ui.spacing().item_spacing.y) / 2.0).max(180.0);
            egui::ScrollArea::vertical().id_salt("tb-enc-narrow").show(ui, |ui| {
                self.input_pane(ui, p, ctx, each);
                ui.add_space(10.0);
                self.output_pane(ui, p, ctx, each);
            });
        }
    }

    fn input_pane(&mut self, ui: &mut egui::Ui, p: &Palette, ctx: &egui::Context, h: f32) {
        let file_mode = self.file_mode();
        let info = match (&self.file, file_mode) {
            (Some(f), true) => human_size(f.size),
            _ => self.in_info.clone(),
        };
        let mut pick = false;
        let mut pick_text = false;
        let text_busy = self.text_job.is_some();
        let has_input = !self.input.is_empty() || self.file.is_some();
        let mut clear = false;
        Self::pane(
            ui,
            p,
            t("Đầu vào"),
            &info,
            h,
            |ui| {
                clear = clear_btn(ui, p, has_input);
                if file_mode && kit::btn(ui, p, "folder", t("Mở tệp…")).on_hover_text("Ctrl+O").clicked() {
                    pick = true;
                }
                if !file_mode && text_file_btn(ui, p, text_busy) {
                    pick_text = true;
                }
            },
            |ui, bh| {
                if file_mode && (self.file.is_some() || self.load_job.is_some()) {
                    self.file_card(ui, p, bh);
                } else {
                    let hint = match (self.o.mode, self.o.dir) {
                        (Mode::Base64 | Mode::Hex | Mode::BaseN, Dir::Encode) => t("Gõ hoặc dán văn bản, hoặc kéo thả một tệp vào đây…"),
                        (Mode::BaseN, Dir::Decode) => t("Dán chuỗi Base32 / Base58 / Ascii85 cần giải mã…"),
                        (Mode::Base64, Dir::Decode) => t("Dán Base64 cần giải mã…"),
                        (Mode::Hex, Dir::Decode) => t("Dán chuỗi hex, ví dụ 48 65 6c 6c 6f…"),
                        (Mode::Url, Dir::Decode) => t("Dán chuỗi có %XX cần giải mã…"),
                        (Mode::Html, Dir::Decode) => t("Dán HTML có &lt; &#233; …"),
                        (Mode::Unicode, Dir::Decode) => t("Dán chuỗi có \\u00e9 \\u{1f600} …"),
                        _ => t("Gõ hoặc dán văn bản…"),
                    };
                    let any = self.o.dir == Dir::Decode && self.unspaced();
                    let mut lay = |ui: &egui::Ui, buf: &dyn egui::TextBuffer, wrap: f32| mono_galley(ui, buf.as_str(), wrap, any);
                    egui::ScrollArea::vertical().id_salt("tb-enc-in").max_height(bh).show(ui, |ui| {
                        let id = egui::Id::NULL.with("tb-enc-in-edit");
                        if take_big_paste(ui.ctx(), id, &mut self.input) {
                            self.dirty = true;
                        }
                        if too_long_to_edit(&self.input) {
                            return long_text(ui, p, &self.input, bh);
                        }
                        let r = ui.add(egui::TextEdit::multiline(&mut self.input).id(id).layouter(&mut lay).font(egui::TextStyle::Monospace).frame(egui::Frame::NONE).desired_width(f32::INFINITY).min_size(egui::vec2(0.0, bh)).hint_text(hint));
                        if r.changed() {
                            self.dirty = true;
                        }
                    });
                }
            },
        );
        if pick {
            self.pick_file(ctx);
        }
        if pick_text {
            self.pick_text_file(ctx);
        }
        if clear {
            self.clear();
        }
    }

    fn file_card(&mut self, ui: &mut egui::Ui, p: &Palette, bh: f32) {
        let mut remove = false;
        ui.allocate_ui(egui::vec2(ui.available_width(), bh), |ui| {
            ui.set_min_height(bh);
            ui.add_space(6.0);
            egui::Frame::new().fill(p.bg2).corner_radius(8).inner_margin(egui::Margin::same(10)).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    crate::icons::show(ui, "file", 22.0, p.accent);
                    ui.vertical(|ui| {
                        let name = self.file.as_ref().map(|f| f.name.clone()).unwrap_or_default();
                        let w = ui.available_width() - 40.0;
                        ui.label(RichText::new(kit::elide(ui, &name, w, 13.0)).size(13.0)).on_hover_text(self.file.as_ref().map(|f| f.path.display().to_string()).unwrap_or_default());
                        let size = self.file.as_ref().map_or(0, |f| f.size);
                        ui.label(RichText::new(human_size(size)).size(11.5).color(p.fg3));
                    });
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if kit::icon_btn(ui, p, "x", t("Bỏ tệp, quay lại văn bản")).clicked() {
                            remove = true;
                        }
                    });
                });
                let job = self.load_job.as_ref().map(|j| (j.fraction(), j.progress_text()));
                let job = job.or_else(|| self.hash_job.as_ref().map(|j| (j.fraction(), j.progress_text())));
                if let Some((f, text)) = job {
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        ui.add(egui::ProgressBar::new(f).desired_width((ui.available_width() - 80.0).max(60.0)).text(text));
                        if kit::btn(ui, p, "", t("Huỷ")).clicked() {
                            remove = true;
                        }
                    });
                }
            });
        });
        if remove {
            self.cancel_jobs();
            self.file = None;
            self.hashes = None;
            self.dirty = true;
        }
    }

    /// Decodes the image preview of the decoded bytes once.
    fn ensure_preview(&mut self, ctx: &egui::Context) {
        if self.img.is_some() || !matches!(self.out, Out::Bytes(_)) {
            return;
        }
        let Some(bytes) = &self.decoded else { return };
        let Some((kind, _)) = image_kind(bytes) else { return };
        self.img = Some(image::load_from_memory(bytes).map_err(|e| e.to_string()).map(|img| {
            let size = [img.width() as usize, img.height() as usize];
            let img = if img.width() > 4096 || img.height() > 4096 { img.thumbnail(4096, 4096) } else { img };
            let rgba = img.to_rgba8();
            let ci = egui::ColorImage::from_rgba_unmultiplied([rgba.width() as usize, rgba.height() as usize], rgba.as_raw());
            (ctx.load_texture("tb-enc-img", ci, egui::TextureOptions::LINEAR), size, kind)
        }));
    }

    fn output_pane(&mut self, ui: &mut egui::Ui, p: &Palette, ctx: &egui::Context, h: f32) {
        self.ensure_preview(ctx);
        let info = self.out_info.clone();
        let can_save = self.decoded.is_some() || matches!(self.out, Out::Text(_));
        let can_hex = self.binary_hex_ready();
        // Hex of the bytes is another view of them, not something to encode back.
        let can_swap = !self.hex_view();
        let encoded = self.o.dir == Dir::Encode && self.unspaced();
        let mut copy_hex = false;
        let note = self.note.clone();
        // Borrowed, not cloned: the result can be tens of MB and this runs every frame.
        let text: Option<&str> = if let Out::Text(s) = &self.out { Some(s.as_str()) } else { None };
        let mut swap = false;
        let mut save = false;
        let mut switch = false;
        Self::pane(
            ui,
            p,
            t("Kết quả"),
            &info,
            h,
            |ui| {
                if let Some(s) = text {
                    if kit::btn(ui, p, "copy", t("Sao chép")).on_hover_text("Ctrl+Shift+C").clicked() {
                        ctx.copy_text(s.to_string());
                        kit::toast(ctx, kit::Kind::Ok, t("Đã sao chép kết quả"));
                    }
                }
                if can_hex && kit::btn(ui, p, "copy", t("Chép hex")).on_hover_text("Ctrl+Shift+C").clicked() {
                    copy_hex = true;
                }
                if can_save && kit::btn(ui, p, "save", t("Lưu tệp…")).on_hover_text("Ctrl+S").clicked() {
                    save = true;
                }
                if text.is_some() && can_swap && kit::btn(ui, p, "swap", "").on_hover_text(t("Đổi chỗ: đưa kết quả lên đầu vào và đảo chiều")).clicked() {
                    swap = true;
                }
            },
            |ui, bh| {
                // What is left of the body under the lines above the result, however they wrap.
                let bottom = ui.cursor().top() + bh;
                let left = |ui: &egui::Ui| (bottom - ui.cursor().top()).max(60.0);
                if let Some((m, _)) = self.suggest {
                    let (text, label) = if m == Mode::Jwt { (t("Đầu vào giống một JWT."), t("Đọc token")) } else { (t("Đầu vào có vẻ đã được mã hoá."), t("Giải mã")) };
                    ui.horizontal(|ui| {
                        ui.set_min_height(30.0);
                        crate::icons::show(ui, "info", 14.0, p.accent);
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            switch = kit::btn(ui, p, "arrow-right", label).clicked();
                            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                                ui.add(egui::Label::new(RichText::new(text).size(12.0).color(p.fg2)).truncate());
                            });
                        });
                    });
                    ui.add_space(4.0);
                }
                if let Some((n, ok)) = &note {
                    ui.horizontal_top(|ui| {
                        crate::icons::show(ui, if *ok { "check" } else { "info" }, 14.0, if *ok { kit::GREEN } else { AMBER });
                        ui.add(egui::Label::new(RichText::new(n).size(12.0).color(p.fg2)).wrap());
                    });
                    ui.add_space(4.0);
                }
                let bh = left(ui);
                match &self.out {
                Out::Empty => {
                    ui.allocate_ui(egui::vec2(ui.available_width(), bh), |ui| {
                        ui.set_min_height(bh);
                        ui.vertical_centered(|ui| {
                            ui.add_space((bh * 0.4 - 10.0).max(8.0));
                            ui.label(RichText::new(t("Kết quả hiện ngay khi bạn gõ.")).color(p.fg3));
                        });
                    });
                }
                Out::Text(s) => {
                    let shown = head_of(s, PREVIEW);
                    if shown.len() < s.len() {
                        ui.label(RichText::new(t("Kết quả dài: chỉ hiện một phần, nút Sao chép lấy toàn bộ.")).size(11.5).color(kit::warn_text(p)));
                    }
                    let bh = left(ui);
                    let any = encoded;
                    let mut lay = |ui: &egui::Ui, buf: &dyn egui::TextBuffer, wrap: f32| mono_galley(ui, buf.as_str(), wrap, any);
                    egui::ScrollArea::vertical().id_salt("tb-enc-out").max_height(bh).show(ui, |ui| {
                        let mut ro = shown;
                        ui.add(egui::TextEdit::multiline(&mut ro).layouter(&mut lay).font(egui::TextStyle::Monospace).frame(egui::Frame::NONE).desired_width(f32::INFINITY).min_size(egui::vec2(0.0, bh)));
                    });
                }
                Out::Bytes(msg) if matches!(self.img, Some(Ok(_))) => {
                    if let Some(Ok((tex, size, kind))) = &self.img {
                        ui.horizontal(|ui| {
                            crate::icons::show(ui, "image", 16.0, p.accent);
                            ui.label(RichText::new(tf(format!("Ảnh {kind} · {} × {} px", size[0], size[1]))).family(crate::theme::semibold()).size(12.5));
                        });
                        ui.label(RichText::new(msg).size(11.5).color(p.fg3));
                        ui.add_space(6.0);
                        // 16 px: the margin above and below the picture in its box.
                        let avail = egui::vec2(ui.available_width(), (left(ui) - 16.0).max(60.0));
                        let ts = tex.resolution_vec2();
                        let scale = (avail.x / ts.x).min(avail.y / ts.y).min(1.0);
                        let (rect, _) = ui.allocate_exact_size(egui::vec2(avail.x, ts.y * scale + 16.0), egui::Sense::hover());
                        ui.painter().rect_filled(rect, 6.0, p.bg2);
                        let img_rect = egui::Rect::from_center_size(rect.center(), ts * scale);
                        ui.painter().image(tex.id(), img_rect, egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)), Color32::WHITE);
                    }
                }
                Out::Bytes(msg) => {
                    notice(ui, p, "info", msg, AMBER);
                    if let Some(Err(e)) = &self.img {
                        ui.add_space(6.0);
                        notice(ui, p, "alert", &tf(format!("Không xem trước được ảnh: {e}")), kit::RED);
                    }
                    ui.add_space(6.0);
                    let dump = self.decoded.as_deref().map(|b| hex_dump(b, 512)).unwrap_or_default();
                    egui::ScrollArea::both().id_salt("tb-enc-dump").max_height(left(ui)).show(ui, |ui| {
                        ui.label(RichText::new(dump).monospace().size(12.0).color(p.fg2));
                    });
                }
                Out::Err(e) => {
                    ui.allocate_ui(egui::vec2(ui.available_width(), bh), |ui| {
                        ui.set_min_height(bh);
                        notice(ui, p, "alert", e, kit::RED);
                    });
                }
                }
            },
        );
        if copy_hex {
            if let Some(h) = self.binary_hex() {
                ctx.copy_text(h);
                kit::toast(ctx, kit::Kind::Ok, t("Đã sao chép kết quả"));
            }
        }
        if swap {
            self.swap(ctx);
        }
        if switch {
            if let Some((m, d)) = self.suggest.take() {
                self.set_mode(m);
                self.o.dir = d;
                self.o.jwt_build = false;
            }
        }
        if save {
            self.save_decoded(ctx);
        }
    }

    fn save_decoded(&mut self, ctx: &egui::Context) {
        // Decoded bytes as they are, or the encoded text (a file turned into Base64…).
        let (bytes, title, name) = match (&self.decoded, &self.out) {
            (Some(b), _) => (b.as_slice(), t("Lưu dữ liệu đã giải mã"), format!("decoded.{}", save_ext(b))),
            (None, Out::Text(s)) => (s.as_bytes(), t("Lưu kết quả"), "result.txt".to_string()),
            _ => return,
        };
        if let Some(path) = rfd::FileDialog::new().set_title(title).set_file_name(name).save_file() {
            match write_file(&path, bytes) {
                Ok(()) => kit::toast(ctx, kit::Kind::Ok, tf(format!("Đã lưu {}", path.display()))),
                Err(e) => kit::toast(ctx, kit::Kind::Error, tf(format!("Không lưu được tệp: {e}"))),
            }
        }
    }

    /// The JWT secret as bytes (typed as text or as Base64).
    fn jwt_secret_bytes(&self) -> Result<Vec<u8>, String> {
        if self.o.jwt_key_b64 && !self.jwt_secret.trim().is_empty() {
            b64_decode(&self.jwt_secret).map_err(|e| tf(format!("Khoá Base64 không hợp lệ: {e}")))
        } else {
            Ok(self.jwt_secret.as_bytes().to_vec())
        }
    }

    /// The JWT secret field with its show / hide button.
    fn jwt_secret_field(&mut self, ui: &mut egui::Ui, p: &Palette) {
        ui.horizontal(|ui| {
            let w = (ui.available_width() - 30.0).max(80.0);
            let hint = if self.o.jwt_key_b64 { t("Khoá bí mật dạng Base64…") } else { t("Khoá bí mật dùng để ký token…") };
            let id = egui::Id::NULL.with("tb-enc-jwt-secret");
            refuse_big_paste(ui.ctx(), id, &self.jwt_secret);
            ui.add(egui::TextEdit::singleline(&mut self.jwt_secret).id(id).align(egui::Align2::LEFT_CENTER).font(egui::TextStyle::Monospace).password(!self.show_jwt_secret).desired_width(w).min_size(egui::vec2(0.0, 30.0)).hint_text(hint));
            if kit::icon_btn_on(ui, p, "eye", if self.show_jwt_secret { t("Ẩn khoá") } else { t("Hiện khoá") }, self.show_jwt_secret).clicked() {
                self.show_jwt_secret = !self.show_jwt_secret;
            }
        });
    }

    /// The JWT builder: header and payload JSON, a secret, and the signed token.
    fn jwt_build_ui(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let ctx = ui.ctx().clone();
        notice(ui, p, "lock", t("Ký ngay trên máy này bằng HMAC, không gửi đi đâu. Dùng khoá thử nghiệm, đừng dùng khoá của hệ thống thật."), p.fg2);
        ui.add_space(8.0);
        egui::ScrollArea::vertical().id_salt("tb-enc-jwt-build").show(ui, |ui| {
            let wide = ui.available_width() >= 720.0;
            let mut edit_payload: Option<Result<String, String>> = None;
            let header_pane = |ui: &mut egui::Ui, text: &mut String| {
                Self::pane(ui, p, "Header", "", 190.0, |_| {}, |ui, bh| {
                    egui::ScrollArea::vertical().id_salt("tb-enc-jwt-bh").max_height(bh).show(ui, |ui| {
                        let id = egui::Id::NULL.with("tb-enc-jwt-bh-edit");
                        refuse_big_paste(ui.ctx(), id, text);
                        ui.add(egui::TextEdit::multiline(text).id(id).code_editor().frame(egui::Frame::NONE).desired_width(f32::INFINITY).min_size(egui::vec2(0.0, bh)));
                    });
                });
            };
            let header_before = self.jwt_header.clone();
            let payload_pane = |ui: &mut egui::Ui, text: &mut String, edit: &mut Option<Result<String, String>>| {
                let now = chrono::Utc::now().timestamp();
                let snapshot = text.clone();
                Self::pane(
                    ui,
                    p,
                    "Payload",
                    "",
                    190.0,
                    |ui| {
                        if kit::btn(ui, p, "", t("exp +1 giờ")).on_hover_text(t("Đặt exp = bây giờ + 1 giờ")).clicked() {
                            *edit = Some(payload_set_claim(&snapshot, "exp", now + 3600));
                        }
                        if kit::btn(ui, p, "", t("iat = bây giờ")).on_hover_text(t("Đặt iat = thời điểm hiện tại (giây Unix)")).clicked() {
                            *edit = Some(payload_set_claim(&snapshot, "iat", now));
                        }
                    },
                    |ui, bh| {
                        egui::ScrollArea::vertical().id_salt("tb-enc-jwt-bp").max_height(bh).show(ui, |ui| {
                            let id = egui::Id::NULL.with("tb-enc-jwt-bp-edit");
                            refuse_big_paste(ui.ctx(), id, text);
                            ui.add(egui::TextEdit::multiline(text).id(id).code_editor().frame(egui::Frame::NONE).desired_width(f32::INFINITY).min_size(egui::vec2(0.0, bh)));
                        });
                    },
                );
            };
            if wide {
                let col = (ui.available_width() - 10.0) / 2.0;
                ui.horizontal_top(|ui| {
                    ui.spacing_mut().item_spacing.x = 10.0;
                    ui.allocate_ui(egui::vec2(col, 190.0), |ui| header_pane(ui, &mut self.jwt_header));
                    ui.allocate_ui(egui::vec2(col, 190.0), |ui| payload_pane(ui, &mut self.jwt_payload, &mut edit_payload));
                });
            } else {
                header_pane(ui, &mut self.jwt_header);
                ui.add_space(10.0);
                payload_pane(ui, &mut self.jwt_payload, &mut edit_payload);
            }
            // "alg" typed in the header picks the algorithm, as the switch above writes it there.
            let named = header_alg(&self.jwt_header);
            if self.jwt_header != header_before {
                if let Some(a) = [HmacAlgo::Sha256, HmacAlgo::Sha384, HmacAlgo::Sha512].into_iter().find(|a| jwt_alg_name(*a) == named.as_deref()) {
                    self.o.jwt_alg = a;
                }
            }
            if let (Some(n), Some(alg)) = (named, jwt_alg_name(self.o.jwt_alg)) {
                if n != alg {
                    ui.add_space(8.0);
                    notice(ui, p, "info", &tf(format!("Header ghi alg {n}, nhưng ở đây chỉ ký được bằng HMAC: token sẽ mang alg {alg}.")), AMBER);
                }
            }
            match edit_payload {
                Some(Ok(s)) => self.jwt_payload = s,
                Some(Err(e)) => kit::toast(&ctx, kit::Kind::Error, e),
                None => {}
            }
            ui.add_space(10.0);
            egui::Frame::new().fill(p.bg).stroke(Stroke::new(1.0, p.border)).corner_radius(8).inner_margin(egui::Margin::same(8)).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.set_min_height(30.0);
                    ui.label(RichText::new(t("Khoá bí mật")).family(crate::theme::semibold()).size(13.0));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        kit::seg(ui, p, &mut self.o.jwt_key_b64, &[(false, t("Văn bản")), (true, "Base64")]);
                    });
                });
                self.jwt_secret_field(ui, p);
                ui.label(RichText::new(t("Khoá chỉ nằm trong bộ nhớ của trang này, không được lưu hay gửi đi.")).size(11.5).color(p.fg3));
            });
            ui.add_space(10.0);
            let signed = self.jwt_secret_bytes().and_then(|k| jwt_sign(&self.jwt_header, &self.jwt_payload, self.o.jwt_alg, &k));
            match signed {
                Ok(tok) => {
                    let alg = jwt_alg_name(self.o.jwt_alg).unwrap_or("");
                    let mut open = false;
                    egui::Frame::new().fill(p.bg).stroke(Stroke::new(1.0, kit::GREEN.gamma_multiply(0.6))).corner_radius(8).inner_margin(egui::Margin::same(8)).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal(|ui| {
                            ui.set_min_height(30.0);
                            ui.label(RichText::new(tf(format!("Token đã ký ({alg})"))).family(crate::theme::semibold()).size(13.0));
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                if kit::btn(ui, p, "copy", t("Sao chép")).clicked() {
                                    ctx.copy_text(tok.clone());
                                    kit::toast(&ctx, kit::Kind::Ok, t("Đã sao chép token"));
                                }
                                if kit::btn(ui, p, "arrow-right", t("Mở trong trình đọc")).on_hover_text(t("Chuyển sang Đọc token với token này")).clicked() {
                                    open = true;
                                }
                                // Last, in the room the buttons leave: it may be cut, they may not.
                                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                                    ui.add(egui::Label::new(RichText::new(Self::count_info(&tok)).size(11.5).color(p.fg3)).truncate());
                                });
                            });
                        });
                        egui::Frame::new().fill(p.bg2).corner_radius(6).inner_margin(egui::Margin::same(8)).show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            let job = jwt_job(&tok, p, p.bg2, egui::FontId::monospace(12.5), ui.available_width());
                            ui.add(egui::Label::new(job).selectable(true));
                        });
                    });
                    if open {
                        self.input = tok;
                        self.o.jwt_build = false;
                        self.dirty = true;
                    }
                }
                // Nothing typed yet is the starting state, not a mistake.
                Err(e) if self.jwt_secret.is_empty() && e == t("Nhập khoá bí mật để ký token") => notice(ui, p, "info", &e, p.fg2),
                Err(e) => notice(ui, p, "alert", &e, kit::RED),
            }
        });
    }

    fn jwt_ui(&mut self, ui: &mut egui::Ui, p: &Palette) {
        if self.o.jwt_build {
            return self.jwt_build_ui(ui, p);
        }
        notice(ui, p, "lock", t("Chỉ giải mã ngay trên máy này, không gửi đi đâu. Chữ ký HS256 / HS384 / HS512 được kiểm tra khi bạn nhập khoá bí mật. Dù vậy, hạn chế dán token thật còn hiệu lực."), p.fg2);
        ui.add_space(8.0);
        let h = ui.available_height();
        egui::ScrollArea::vertical().id_salt("tb-enc-jwt").show(ui, |ui| {
            let info = self.in_info.clone();
            let mut clear = false;
            let has_input = !self.input.is_empty();
            let (text_busy, mut pick_text) = (self.text_job.is_some(), false);
            Self::pane(
                ui,
                p,
                "Token",
                &info,
                150.0,
                |ui| {
                    clear = clear_btn(ui, p, has_input);
                    if text_file_btn(ui, p, text_busy) {
                        pick_text = true;
                    }
                },
                |ui, bh| {
                    let mut lay = |ui: &egui::Ui, buf: &dyn egui::TextBuffer, wrap: f32| {
                        let font = egui::TextStyle::Monospace.resolve(ui.style());
                        ui.fonts_mut(|f| f.layout_job(jwt_job(buf.as_str(), p, p.bg, font, wrap)))
                    };
                    egui::ScrollArea::vertical().id_salt("tb-enc-jwt-in").max_height(bh).show(ui, |ui| {
                        let id = egui::Id::NULL.with("tb-enc-jwt-edit");
                        if take_big_paste(ui.ctx(), id, &mut self.input) {
                            self.dirty = true;
                        }
                        if too_long_to_edit(&self.input) {
                            // Refused below the pane.
                            return long_head(ui, &self.input, bh);
                        }
                        if ui.add(egui::TextEdit::multiline(&mut self.input).id(id).font(egui::TextStyle::Monospace).frame(egui::Frame::NONE).desired_width(f32::INFINITY).min_size(egui::vec2(0.0, bh)).hint_text(t("Dán JWT (eyJhbGciOi…), có thể kèm \"Bearer \"…")).layouter(&mut lay)).changed() {
                            self.dirty = true;
                        }
                    });
                },
            );
            if clear {
                self.clear();
            }
            if pick_text {
                self.pick_text_file(ui.ctx());
            }
            ui.add_space(10.0);
            match &self.jwt {
                None => {
                    ui.allocate_ui(egui::vec2(ui.available_width(), (h - 200.0).max(160.0)), |ui| {
                        kit::empty_state(ui, p, "lock", t("Chưa có token"), t("Dán một JWT để xem header, payload và thời hạn."), |_| {});
                    });
                }
                Some(Err(e)) => notice(ui, p, "alert", e, kit::RED),
                Some(Ok(v)) => {
                    let v = v.clone();
                    let now = chrono::Utc::now().timestamp();
                    ui.horizontal_wrapped(|ui| {
                        if !v.alg.is_empty() {
                            pill(ui, p, &format!("alg: {}", v.alg), p.accent);
                        }
                        if !v.typ.is_empty() {
                            pill(ui, p, &format!("typ: {}", v.typ), p.fg2);
                        }
                        match jwt_status(&v.times, now) {
                            JwtTime::Expired => pill(ui, p, t("Đã hết hạn"), kit::RED),
                            JwtTime::NotYet => pill(ui, p, t("Chưa tới thời điểm hiệu lực"), AMBER),
                            JwtTime::Valid => pill(ui, p, t("Còn hạn"), kit::GREEN),
                            JwtTime::NoExp => pill(ui, p, t("Không có exp"), p.fg2),
                        }
                        if v.alg.eq_ignore_ascii_case("none") {
                            pill(ui, p, t("Không ký (alg none)"), kit::RED);
                        }
                    });
                    if !v.times.is_empty() {
                        ui.add_space(8.0);
                        egui::Grid::new("tb-enc-jwt-times").num_columns(3).spacing([16.0, 6.0]).show(ui, |ui| {
                            for (k, secs) in &v.times {
                                let label = match *k {
                                    "exp" => t("exp · hết hạn"),
                                    "iat" => t("iat · phát hành"),
                                    _ => t("nbf · hiệu lực từ"),
                                };
                                ui.label(RichText::new(label).color(p.fg2));
                                match fmt_ts(*secs) {
                                    Some((utc, local)) => {
                                        ui.label(RichText::new(utc).monospace()).on_hover_text(tf(format!("Giờ máy: {local} · {secs}")));
                                        let c = if *k == "exp" && *secs <= now { kit::bad_text(p) } else { p.fg3 };
                                        ui.label(RichText::new(rel(secs.saturating_sub(now))).color(c));
                                    }
                                    None => {
                                        ui.label(RichText::new(secs.to_string()).monospace());
                                        ui.label(RichText::new(t("ngoài phạm vi ngày")).color(p.fg3));
                                    }
                                }
                                ui.end_row();
                            }
                        });
                    }
                    ui.add_space(10.0);
                    self.jwt_verify_ui(ui, p, &v.alg);
                    ui.add_space(10.0);
                    if ui.available_width() >= 900.0 {
                        // Side by side, equally tall unless the payload is a long one.
                        let rows = v.payload.lines().count().max(v.header.lines().count()).min(16);
                        let col = (ui.available_width() - 10.0) / 2.0;
                        ui.horizontal_top(|ui| {
                            ui.spacing_mut().item_spacing.x = 10.0;
                            // Top-down: in the row's own layout the body would go beside the title.
                            let down = egui::Layout::top_down(egui::Align::Min);
                            ui.allocate_ui_with_layout(egui::vec2(col, 0.0), down, |ui| json_box(ui, p, "Header", &v.header, "tb-enc-jwt-h", rows));
                            ui.allocate_ui_with_layout(egui::vec2(col, 0.0), down, |ui| json_box(ui, p, "Payload", &v.payload, "tb-enc-jwt-p", rows));
                        });
                    } else {
                        json_box(ui, p, "Header", &v.header, "tb-enc-jwt-h", 1);
                        ui.add_space(10.0);
                        json_box(ui, p, "Payload", &v.payload, "tb-enc-jwt-p", 1);
                    }
                    ui.add_space(8.0);
                    let sig = if v.sig_len == 0 { t("Không có chữ ký").to_string() } else { tf(format!("Chữ ký: {} byte", v.sig_len)) };
                    ui.label(RichText::new(sig).size(12.0).color(p.fg3));
                }
            }
        });
    }

    /// The signature check of a decoded JWT: a secret field and the verdict.
    fn jwt_verify_ui(&mut self, ui: &mut egui::Ui, p: &Palette, alg: &str) {
        let hmac_alg = matches!(alg, "HS256" | "HS384" | "HS512");
        egui::Frame::new().fill(p.bg).stroke(Stroke::new(1.0, p.border)).corner_radius(8).inner_margin(egui::Margin::same(8)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.set_min_height(30.0);
                ui.label(RichText::new(t("Kiểm tra chữ ký")).family(crate::theme::semibold()).size(13.0));
                // How the key is typed: only where there is a key field.
                if hmac_alg {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        kit::seg(ui, p, &mut self.o.jwt_key_b64, &[(false, t("Văn bản")), (true, "Base64")]);
                    });
                }
            });
            if alg.eq_ignore_ascii_case("none") {
                ui.label(RichText::new(t("Token không ký (alg none): không có chữ ký để kiểm tra.")).size(12.0).color(p.fg3));
                return;
            }
            if alg.is_empty() {
                ui.label(RichText::new(t("Header không ghi alg: không biết token được ký bằng gì.")).size(12.0).color(p.fg3));
                return;
            }
            if !hmac_alg {
                ui.label(RichText::new(tf(format!("{alg} dùng cặp khoá công khai / bí mật: ở đây chỉ kiểm tra được HS256, HS384, HS512."))).size(12.0).color(p.fg3));
                return;
            }
            self.jwt_secret_field(ui, p);
            ui.add_space(4.0);
            // Checked once per token and key, not on every frame: the token can be 1 MB.
            let key = self.jwt_secret_bytes();
            if let Ok(k) = &key {
                if self.sig.as_ref().is_none_or(|s| s.0 != *k) {
                    self.sig = Some((k.clone(), jwt_verify(&self.input, k)));
                }
            }
            match key.map(|_| self.sig.as_ref().map_or(&SigCheck::NoSecret, |s| &s.1)) {
                Err(e) => notice(ui, p, "alert", &e, kit::RED),
                Ok(SigCheck::Valid) => notice(ui, p, "ok", &tf(format!("Chữ ký {alg} hợp lệ với khoá này")), kit::GREEN),
                Ok(SigCheck::Invalid) => notice(ui, p, "alert", t("Chữ ký không khớp: sai khoá, hoặc token đã bị sửa"), kit::RED),
                Ok(SigCheck::Malformed(e)) => notice(ui, p, "alert", e, kit::RED),
                Ok(SigCheck::NoSecret | SigCheck::Unsupported(_)) => {
                    ui.label(RichText::new(t("Nhập khoá bí mật để kiểm tra chữ ký.")).size(12.0).color(p.fg3));
                }
            }
            ui.label(RichText::new(t("Khoá chỉ nằm trong bộ nhớ của trang này, không được lưu hay gửi đi.")).size(11.5).color(p.fg3));
        });
    }

    fn hash_ui(&mut self, ui: &mut egui::Ui, p: &Palette, ctx: &egui::Context) {
        let text_h = short_pane(ui);
        // No file, nothing to compare: the field stood right under the empty state's button.
        if self.o.hash_file && self.file.is_none() && self.hash_job.is_none() {
            let mut pick = false;
            kit::empty_state(ui, p, "file", t("Chưa chọn tệp"), t("Chọn hoặc kéo thả một tệp: tính hash ngay trên máy, tệp lớn có thanh tiến độ."), |ui| {
                pick = ui.add(kit::primary(t("Chọn tệp…"), p).min_size(egui::vec2(0.0, 30.0))).on_hover_text("Ctrl+O").clicked();
            });
            if pick {
                self.pick_file(ctx);
            }
            return;
        }
        egui::ScrollArea::vertical().id_salt("tb-enc-hash").show(ui, |ui| {
            if self.o.hash_file {
                self.file_card(ui, p, 60.0);
                ui.add_space(4.0);
                if kit::btn(ui, p, "folder", t("Chọn tệp khác…")).on_hover_text("Ctrl+O").clicked() {
                    self.pick_file(ctx);
                }
            } else {
                let info = self.in_info.clone();
                let mut clear = false;
                let has_input = !self.input.is_empty();
                Self::pane(
                    ui,
                    p,
                    t("Văn bản (UTF-8)"),
                    &info,
                    text_h,
                    |ui| {
                        clear = clear_btn(ui, p, has_input);
                    },
                    |ui, bh| {
                        egui::ScrollArea::vertical().id_salt("tb-enc-hash-in").max_height(bh).show(ui, |ui| {
                            let id = egui::Id::NULL.with("tb-enc-hash-edit");
                            if take_big_paste(ui.ctx(), id, &mut self.input) {
                                self.dirty = true;
                            }
                            if too_long_to_edit(&self.input) {
                                return long_text(ui, p, &self.input, bh);
                            }
                            if ui.add(egui::TextEdit::multiline(&mut self.input).id(id).font(egui::TextStyle::Monospace).frame(egui::Frame::NONE).desired_width(f32::INFINITY).min_size(egui::vec2(0.0, bh)).hint_text(t("Gõ hoặc dán văn bản cần tính hash…"))).changed() {
                                self.dirty = true;
                            }
                        });
                    },
                );
                if clear {
                    self.clear();
                }
            }
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                ui.set_min_height(30.0);
                ui.label(RichText::new(t("So với hash mong đợi")).color(p.fg2));
                ui.add(egui::TextEdit::singleline(&mut self.expected).align(egui::Align2::LEFT_CENTER).font(egui::TextStyle::Monospace).desired_width(ui.available_width()).min_size(egui::vec2(0.0, 30.0)).hint_text(t("Dán hash, ví dụ từ trang tải về…")));
            });
            ui.add_space(8.0);
            match &self.hashes {
                Some(Ok(hs)) => {
                    let hs = hs.clone();
                    let cmp = compare(&self.expected, &hs);
                    match cmp {
                        Cmp::Match(i) => notice(ui, p, "ok", &tf(format!("Khớp {}", ALGOS[i])), kit::GREEN),
                        Cmp::Mismatch(Some(i)) => notice(ui, p, "alert", &tf(format!("Không khớp (cùng độ dài với {} nhưng khác giá trị)", ALGOS[i])), kit::RED),
                        Cmp::Mismatch(None) => notice(ui, p, "alert", t("Không khớp với hash nào ở dưới"), kit::RED),
                        Cmp::Empty => {}
                    }
                    if cmp != Cmp::Empty {
                        ui.add_space(8.0);
                    }
                    ui.horizontal(|ui| {
                        ui.set_min_height(30.0);
                        ui.label(RichText::new(t("Kết quả")).family(crate::theme::semibold()).size(13.0));
                        if !self.o.hash_file && self.input.is_empty() {
                            // Hashes are shown before anything is typed: say of what.
                            ui.label(RichText::new(t("(văn bản rỗng)")).size(12.0).color(p.fg3));
                        }
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if kit::btn(ui, p, "copy", t("Sao chép tất cả")).on_hover_text(t("Mỗi thuật toán một dòng, kèm tên tệp nếu có. Ctrl+Shift+C chỉ chép SHA-256, hoặc hash đang khớp.")).clicked() {
                                let name = if self.o.hash_file { self.file.as_ref().map(|f| f.name.as_str()) } else { None };
                                let shown = std::array::from_fn(|i| hash_form(&hs[i], self.o.hash_upper, self.o.hash_b64));
                                ctx.copy_text(hashes_text(&shown, false, name));
                                kit::toast(ctx, kit::Kind::Ok, t("Đã sao chép"));
                            }
                        });
                    });
                    ui.add_space(4.0);
                    let col = result_col(ui, ALGOS.iter().copied().chain(["SRI (sha384)"]));
                    for (i, h) in hs.iter().enumerate() {
                        let v = hash_form(h, self.o.hash_upper, self.o.hash_b64);
                        result_row(ui, p, ALGOS[i], col, &v, cmp == Cmp::Match(i), ctx);
                    }
                    // The value for a <script integrity="…"> attribute.
                    if let Some(v) = sri(3, &hs[3]) {
                        result_row(ui, p, "SRI (sha384)", col, &v, false, ctx);
                    }
                }
                Some(Err(e)) => notice(ui, p, "alert", e, kit::RED),
                None if self.hash_job.is_some() => {
                    ui.label(RichText::new(t("Đang tính hash…")).color(p.fg3));
                }
                None => {}
            }
        });
    }

    fn hmac_ui(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let text_h = short_pane(ui);
        let ctx = ui.ctx().clone();
        egui::ScrollArea::vertical().id_salt("tb-enc-hmac").show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.set_min_height(30.0);
                ui.label(RichText::new(t("Khoá bí mật")).color(p.fg2));
                let hint = if self.o.hmac_key_b64 { t("Khoá bí mật dạng Base64…") } else if self.o.hmac_key_hex { t("Khoá dạng hex, ví dụ 0b0b0b…") } else { t("Khoá dạng văn bản") };
                let w = (ui.available_width() - 30.0).max(80.0);
                let id = egui::Id::NULL.with("tb-enc-hmac-key");
                refuse_big_paste(ui.ctx(), id, &self.key);
                if ui.add(egui::TextEdit::singleline(&mut self.key).id(id).align(egui::Align2::LEFT_CENTER).font(egui::TextStyle::Monospace).password(!self.show_key).desired_width(w).min_size(egui::vec2(0.0, 30.0)).hint_text(hint)).changed() {
                    self.dirty = true;
                }
                if kit::icon_btn_on(ui, p, "eye", if self.show_key { t("Ẩn khoá") } else { t("Hiện khoá") }, self.show_key).clicked() {
                    self.show_key = !self.show_key;
                }
            });
            ui.label(RichText::new(t("Khoá chỉ nằm trong bộ nhớ của trang này, không được lưu hay gửi đi.")).size(11.5).color(p.fg3));
            ui.add_space(8.0);
            let info = self.in_info.clone();
            let mut clear = false;
            let has_input = !self.input.is_empty();
            let (text_busy, mut pick_text) = (self.text_job.is_some(), false);
            Self::pane(
                ui,
                p,
                t("Thông điệp (UTF-8)"),
                &info,
                text_h,
                |ui| {
                    clear = clear_btn(ui, p, has_input);
                    if text_file_btn(ui, p, text_busy) {
                        pick_text = true;
                    }
                },
                |ui, bh| {
                    egui::ScrollArea::vertical().id_salt("tb-enc-hmac-in").max_height(bh).show(ui, |ui| {
                        let id = egui::Id::NULL.with("tb-enc-hmac-edit");
                        if take_big_paste(ui.ctx(), id, &mut self.input) {
                            self.dirty = true;
                        }
                        if too_long_to_edit(&self.input) {
                            return long_text(ui, p, &self.input, bh);
                        }
                        if ui.add(egui::TextEdit::multiline(&mut self.input).id(id).font(egui::TextStyle::Monospace).frame(egui::Frame::NONE).desired_width(f32::INFINITY).min_size(egui::vec2(0.0, bh)).hint_text(t("Gõ hoặc dán thông điệp cần ký…"))).changed() {
                            self.dirty = true;
                        }
                    });
                },
            );
            if clear {
                self.clear();
            }
            if pick_text {
                self.pick_text_file(&ctx);
            }
            ui.add_space(10.0);
            match &self.hmac {
                Some(Ok(mac)) => {
                    let mac = mac.clone();
                    let name = self.o.hmac_algo.name();
                    // Over the results, as in Hash: the verdict stays in place whatever their height.
                    ui.horizontal(|ui| {
                        ui.set_min_height(30.0);
                        ui.label(RichText::new(t("So với MAC mong đợi")).color(p.fg2));
                        ui.add(egui::TextEdit::singleline(&mut self.mac_expected).align(egui::Align2::LEFT_CENTER).font(egui::TextStyle::Monospace).desired_width(ui.available_width()).min_size(egui::vec2(0.0, 30.0)).hint_text(t("Dán MAC dạng hex hoặc Base64…")));
                    });
                    ui.add_space(8.0);
                    let ok = mac_matches(&self.mac_expected, &mac);
                    match ok {
                        Some(true) => notice(ui, p, "ok", t("Khớp với MAC đã tính"), kit::GREEN),
                        Some(false) => notice(ui, p, "alert", t("Không khớp: sai khoá, sai thông điệp hoặc sai thuật toán"), kit::RED),
                        None => {}
                    }
                    if ok.is_some() {
                        ui.add_space(8.0);
                    }
                    if self.key.is_empty() {
                        // A MAC is shown before a key is typed: say under what.
                        ui.label(RichText::new(t("Chưa nhập khoá: kết quả dưới đây dùng khoá rỗng.")).size(12.0).color(kit::warn_text(p)));
                        ui.add_space(4.0);
                    }
                    let col = result_col(ui, [format!("HMAC-{name} (Base64URL)").as_str()].into_iter());
                    result_row(ui, p, &format!("HMAC-{name} (hex)"), col, &hex_encode(&mac, false, false), ok == Some(true), &ctx);
                    result_row(ui, p, &format!("HMAC-{name} (Base64)"), col, &b64_encode(&mac, false, true), false, &ctx);
                    result_row(ui, p, &format!("HMAC-{name} (Base64URL)"), col, &b64_encode(&mac, true, false), false, &ctx);
                }
                Some(Err(e)) => notice(ui, p, "alert", e, kit::RED),
                None => {}
            }
        });
    }
}

/// The height of the text pane over the hashes: lower in a small window, so the results show too.
fn short_pane(ui: &egui::Ui) -> f32 {
    (ui.available_height() * 0.26).clamp(112.0, 170.0)
}

/// Starts the next group of controls in the wrapping options row: a wider gap after the group
/// before it, or a new line when its `need` px do not fit. Without it a label stayed at the end of
/// one line with its control on the next, and a control in a nested ui shrank to "K… 6… 7…".
fn group(ui: &mut egui::Ui, need: f32) {
    if ui.cursor().left() <= ui.max_rect().left() + 1.0 {
        return;
    }
    if ui.available_size_before_wrap().x < need + GROUP_GAP + 1.0 {
        ui.end_row();
        ui.set_row_height(28.0);
    } else {
        ui.add_space(GROUP_GAP);
    }
}

/// The extra gap between two groups of the options row, over its item spacing.
const GROUP_GAP: f32 = 6.0;

fn label_w(ui: &egui::Ui, text: &str, size: f32) -> f32 {
    text_width(ui, text, &egui::FontId::proportional(size))
}

/// The natural width of a `kit::seg` with these labels: 22 px of padding a cell, a 3 px inset.
fn seg_w(ui: &egui::Ui, labels: &[&str]) -> f32 {
    let font = egui::FontId::new(12.5, crate::theme::semibold());
    labels.iter().map(|l| text_width(ui, l, &font) + 22.0).sum::<f32>() + 6.0
}

fn check_w(ui: &egui::Ui, text: &str) -> f32 {
    let s = ui.spacing();
    s.icon_width + s.icon_spacing + label_w(ui, text, 13.0)
}

/// A grey remark in the options row, moved to the next line whole when the rest of this one is short.
fn hint(ui: &mut egui::Ui, p: &Palette, text: &str) -> egui::Response {
    group(ui, label_w(ui, text, 12.0));
    ui.label(RichText::new(text).size(12.0).color(p.fg3))
}

/// The button that empties the input, off while there is nothing in it; true when clicked.
fn clear_btn(ui: &mut egui::Ui, p: &Palette, on: bool) -> bool {
    ui.add_enabled_ui(on, |ui| kit::btn(ui, p, "trash", "")).inner.on_hover_text(t("Xoá đầu vào")).on_disabled_hover_text(t("Đầu vào đang trống")).clicked()
}

/// The "open a text file into the input" button of a pane header; true when clicked.
fn text_file_btn(ui: &mut egui::Ui, p: &Palette, busy: bool) -> bool {
    ui.add_enabled_ui(!busy, |ui| kit::btn(ui, p, "folder", ""))
        .inner
        .on_hover_text(t("Mở tệp văn bản vào ô này (Ctrl+O, hoặc kéo thả)"))
        .on_disabled_hover_text(t("Đang đọc tệp…"))
        .clicked()
}

/// The line-break choice of the text hashed or signed.
fn eol_ui(ui: &mut egui::Ui, p: &Palette, eol: &mut Eol) {
    group(ui, label_w(ui, t("Xuống dòng:"), 13.0) + 8.0 + seg_w(ui, &[t("Giữ nguyên"), "LF", "CRLF"]) + 8.0 + 14.0);
    ui.label(RichText::new(t("Xuống dòng:")).color(p.fg2));
    kit::seg(ui, p, eol, &[(Eol::Keep, t("Giữ nguyên")), (Eol::Lf, "LF"), (Eol::Crlf, "CRLF")]);
    crate::icons::show(ui, "info", 14.0, p.fg3).on_hover_text(t("Tệp trên Windows thường xuống dòng bằng CRLF, trên Linux / macOS bằng LF: chọn đúng để hash của văn bản khớp với hash của tệp"));
}

fn shortcuts_card(ui: &mut egui::Ui, p: &Palette) {
    ui.label(RichText::new(t("Phím tắt")).family(crate::theme::semibold()));
    ui.add_space(4.0);
    egui::Grid::new("tb-enc-keys").num_columns(2).spacing([14.0, 4.0]).show(ui, |ui| {
        for (k, d) in [
            ("Ctrl+Shift+C", t("Sao chép kết quả chính")),
            ("Ctrl+O", t("Mở tệp: dữ liệu (Base64 / Hex mã hoá, Hash) hoặc văn bản (các chế độ khác)")),
            ("Ctrl+S", t("Lưu kết quả ra tệp")),
            ("sha384-…", t("Dán giá trị SRI vào ô so sánh để kiểm tra")),
            (t("Kéo thả"), t("Thả một tệp vào cửa sổ để dùng làm đầu vào")),
        ] {
            ui.label(RichText::new(k).monospace().size(12.0).color(p.accent));
            ui.label(RichText::new(d).color(p.fg2));
            ui.end_row();
        }
    });
}

/// The parts of a URL: a table of scheme, host, port… and the query parameters.
fn url_parts_ui(ui: &mut egui::Ui, p: &Palette, u: &UrlParts) {
    let ctx = ui.ctx().clone();
    let copy = |label: &str, v: &str| {
        ctx.copy_text(v.to_string());
        kit::toast(&ctx, kit::Kind::Ok, tf(format!("Đã sao chép {label}")));
    };
    egui::Frame::new().fill(p.bg).stroke(Stroke::new(1.0, p.border)).corner_radius(8).inner_margin(egui::Margin::same(10)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            ui.set_min_height(30.0);
            crate::icons::show(ui, "link", 16.0, p.accent);
            ui.label(RichText::new(t("Các phần của URL")).family(crate::theme::semibold()).size(13.0));
        });
        ui.add_space(4.0);
        let port = if u.port.is_empty() { default_port(&u.scheme).map(|d| tf(format!("{d} (mặc định)"))).unwrap_or_default() } else { u.port.clone() };
        let port_only = if u.port.is_empty() { default_port(&u.scheme).map(|d| d.to_string()).unwrap_or_default() } else { u.port.clone() };
        // The remarks in a value ("443 (mặc định)") are for reading: copy takes the bare value.
        let bare = |label: &str, value: &str| if label == t("Người dùng") { u.user.clone() } else if label == t("Cổng") { port_only.clone() } else { value.to_string() };
        let mut rows: Vec<(&str, String)> = vec![("Scheme", u.scheme.clone())];
        if !u.user.is_empty() || u.password {
            rows.push((t("Người dùng"), if u.password { tf(format!("{} · có mật khẩu (ẩn)", u.user)) } else { u.user.clone() }));
        }
        rows.push(("Host", u.host.clone()));
        if !port.is_empty() {
            rows.push((t("Cổng"), port));
        }
        rows.push((t("Đường dẫn"), if u.path.is_empty() { "/".into() } else { u.path.clone() }));
        if !u.fragment.is_empty() {
            rows.push(("Fragment", u.fragment.clone()));
        }
        // Rows, not a Grid: a Grid gives a wrapped middle column only its minimum width (about
        // 40 px), so a long path or host came out a few characters per line.
        let body = egui::TextStyle::Body.resolve(ui.style());
        let key_w = rows.iter().map(|(l, _)| text_width(ui, l, &body)).fold(0.0, f32::max).min(ui.available_width() * 0.35) + 8.0;
        for (label, value) in &rows {
            if kv_row(ui, p, key_w, RichText::new(*label).color(p.fg2), value).0 {
                copy(label, &bare(label, value));
            }
        }
        if u.query.is_empty() {
            return;
        }
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            ui.set_min_height(30.0);
            ui.label(RichText::new(tf(format!("Tham số truy vấn ({})", u.query.len()))).family(crate::theme::semibold()).size(13.0));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if kit::btn(ui, p, "json", t("Sao chép JSON")).on_hover_text(t("Các tham số dưới dạng đối tượng JSON")).clicked() {
                    copy("JSON", &query_json(&u.query));
                }
            });
        });
        egui::Frame::new().fill(p.bg2).corner_radius(6).inner_margin(egui::Margin::same(8)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            let mono = egui::FontId::monospace(12.5);
            let key_w = u.query.iter().map(|(k, _)| text_width(ui, k, &mono)).fold(0.0, f32::max).min(ui.available_width() * 0.4) + 8.0;
            let key_color = crate::theme::readable(p.accent, p.bg2, p.fg, 4.5);
            for (i, (k, v)) in u.query.iter().enumerate() {
                // Striped as the Grid was: the stripe is painted under the row once its height is known.
                let stripe = ui.painter().add(egui::Shape::Noop);
                let (clicked, rect) = kv_row(ui, p, key_w, RichText::new(k).monospace().size(12.5).color(key_color), if v.is_empty() { "—" } else { v.as_str() });
                if i % 2 == 1 {
                    ui.painter().set(stripe, egui::Shape::rect_filled(rect.expand2(egui::vec2(4.0, 1.0)), 4.0, p.bg));
                }
                if clicked {
                    copy(k, v);
                }
            }
        });
    });
}

fn text_width(ui: &egui::Ui, text: &str, font: &egui::FontId) -> f32 {
    ui.fonts_mut(|f| f.layout_no_wrap(text.to_string(), font.clone(), Color32::WHITE).size().x)
}

/// One row of a key / value table: the key in a column `key_w` wide (cut with "…", whole on
/// hover), the value wrapped in the space left, and a copy button kept at the right edge.
/// Returns whether copy was clicked, and the row's rect.
fn kv_row(ui: &mut egui::Ui, p: &Palette, key_w: f32, key: RichText, value: &str) -> (bool, egui::Rect) {
    kv_row_with(ui, p, key_w, value, |ui| {
        ui.add(egui::Label::new(key).truncate());
    })
}

/// `kv_row` with anything in the key column.
fn kv_row_with(ui: &mut egui::Ui, p: &Palette, key_w: f32, value: &str, key: impl FnOnce(&mut egui::Ui)) -> (bool, egui::Rect) {
    let mut copy = false;
    let r = ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = 10.0;
        ui.allocate_ui_with_layout(egui::vec2(key_w, 28.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
            ui.set_min_size(egui::vec2(key_w, 28.0));
            key(ui);
        });
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Min), |ui| {
            ui.add_space(2.0);
            // The 24 px button centred in the same 28 px line as the key.
            ui.allocate_ui_with_layout(egui::vec2(24.0, 28.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
                copy = kit::icon_btn(ui, p, "copy", t("Sao chép")).clicked();
            });
            ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| {
                // The first line level with the key, which is centred in a 28 px line.
                let line = ui.fonts_mut(|f| f.row_height(&egui::FontId::monospace(12.5)));
                ui.add_space(((28.0 - line) / 2.0).max(0.0));
                ui.add(egui::Label::new(RichText::new(value).monospace().size(12.5)).wrap().selectable(true));
            });
        });
    });
    (copy, r.response.rect)
}

/// A tinted box with an icon and wrapped text.
fn notice(ui: &mut egui::Ui, p: &Palette, icon: &str, text: &str, color: Color32) {
    // A plain remark (fg2) is a quiet grey box: tinted like a warning it read as a disabled button.
    let (fill, line) = if color == p.fg2 { (p.bg2, p.border) } else { (color.gamma_multiply(if p.dark { 0.16 } else { 0.10 }), color.gamma_multiply(0.45)) };
    egui::Frame::new().fill(fill).stroke(Stroke::new(1.0, line)).corner_radius(8).inner_margin(egui::Margin::symmetric(10, 8)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal_top(|ui| {
            crate::icons::show(ui, icon, 16.0, color);
            let fg = if color == p.fg2 { p.fg2 } else { crate::theme::readable(color, p.bg, p.fg, 4.5) };
            ui.add(egui::Label::new(RichText::new(text).color(fg)).wrap());
        });
    });
}

/// Monospace text for the panes. Encoded text (`anywhere`) fills each line: broken after its '+',
/// '/' and '-' as prose is, Base64 came out as a ragged column.
fn mono_galley(ui: &egui::Ui, text: &str, wrap: f32, anywhere: bool) -> Arc<egui::Galley> {
    let font = egui::TextStyle::Monospace.resolve(ui.style());
    let color = ui.visuals().override_text_color.unwrap_or_else(|| ui.visuals().widgets.inactive.text_color());
    let mut job = egui::text::LayoutJob::simple(text.to_owned(), font, color, wrap);
    job.wrap.break_anywhere = anywhere;
    ui.fonts_mut(|f| f.layout_job(job))
}

/// The most bytes of text put in an editor: egui lays out every glyph on the UI thread, so a text
/// of many MB freezes the app (and takes tens of times its size in memory).
const EDIT_MAX: usize = 1 << 20;
/// How much of a longer text is shown.
const LONG_HEAD: usize = 50_000;

/// Whether `text` is shown with [`long_text`] instead of an editor.
pub(crate) fn too_long_to_edit(text: &str) -> bool {
    text.len() > EDIT_MAX
}

/// The start of `s`, at most `max` bytes, cut between two characters.
fn head_of(s: &str, max: usize) -> &str {
    let mut end = max.min(s.len());
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

/// Puts `new` in place of the characters `from..to` of `text` (past the end: at the end).
fn replace_chars(text: &mut String, from: usize, to: usize, new: &str) {
    let at = |n: usize| text.char_indices().nth(n).map_or(text.len(), |(i, _)| i);
    let (a, b) = (at(from), at(to.max(from)));
    text.replace_range(a..b, new);
}

/// Takes a paste that would make `text` too long to edit out of the events of the focused editor
/// `id` and puts it in `text` itself, so the editor never lays it out. True when it did.
pub(crate) fn take_big_paste(ctx: &egui::Context, id: egui::Id, text: &mut String) -> bool {
    if !ctx.memory(|m| m.has_focus(id)) {
        return false;
    }
    let room = EDIT_MAX.saturating_sub(text.len());
    let pasted = ctx.input_mut(|i| {
        let at = i.events.iter().position(|e| matches!(e, egui::Event::Paste(s) if s.len() > room))?;
        match i.events.remove(at) {
            egui::Event::Paste(s) => Some(s),
            _ => None,
        }
    });
    let Some(s) = pasted else { return false };
    let sel = egui::TextEdit::load_state(ctx, id).and_then(|s| s.cursor.char_range()).map(|r| r.sorted_cursors().map(|c| c.index.0));
    let [from, to] = sel.unwrap_or([usize::MAX; 2]);
    replace_chars(text, from, to, &s);
    true
}

/// A text too long for an editor: its size and its start, read only.
pub(crate) fn long_text(ui: &mut egui::Ui, p: &Palette, text: &str, h: f32) {
    let size = human_size(text.len() as u64);
    ui.label(RichText::new(tf(format!("Văn bản dài ({}): chỉ hiện phần đầu và không sửa được ở đây; toàn bộ vẫn được dùng.", size))).size(11.5).color(kit::warn_text(p)));
    long_head(ui, text, h);
}

/// The start of a long text, read only.
fn long_head(ui: &mut egui::Ui, text: &str, h: f32) {
    let mut ro = head_of(text, LONG_HEAD);
    ui.add(egui::TextEdit::multiline(&mut ro).font(egui::TextStyle::Monospace).frame(egui::Frame::NONE).desired_width(f32::INFINITY).min_size(egui::vec2(0.0, h)));
}

/// The most a key, or the header or payload of a token to sign, may hold: it is read and signed
/// again on every frame.
const SMALL_MAX: usize = 64 * 1024;

/// Whether `pasted` bytes in place of `selected` characters make a text of `len` bytes too long.
fn over_small(len: usize, selected: usize, pasted: usize) -> bool {
    len.saturating_sub(selected).saturating_add(pasted) > SMALL_MAX
}

/// Drops a paste that would make `text`, in the focused editor `id`, longer than `SMALL_MAX`, and
/// says so.
fn refuse_big_paste(ctx: &egui::Context, id: egui::Id, text: &str) {
    if !ctx.memory(|m| m.has_focus(id)) {
        return;
    }
    let sel = egui::TextEdit::load_state(ctx, id).and_then(|s| s.cursor.char_range()).map_or(0, |r| {
        let [a, b] = r.sorted_cursors();
        b.index.0.saturating_sub(a.index.0)
    });
    let refused = ctx.input_mut(|i| {
        let at = i.events.iter().position(|e| matches!(e, egui::Event::Paste(s) if over_small(text.len(), sel, s.len())))?;
        match i.events.remove(at) {
            egui::Event::Paste(s) => Some(s.len()),
            _ => None,
        }
    });
    if let Some(n) = refused {
        kit::toast(ctx, kit::Kind::Error, tf(format!("Nội dung dán quá dài ({}): ô này nhận tối đa 64 KB", human_size(n as u64))));
    }
}

/// A token with header, payload and signature in three colours, as jwt.io shows it. The text is
/// kept to the byte, so an editor can use it as its layout.
fn jwt_job(tok: &str, p: &Palette, bg: Color32, font: egui::FontId, wrap: f32) -> egui::text::LayoutJob {
    let mut job = egui::text::LayoutJob::default();
    job.wrap.max_width = wrap;
    job.wrap.break_anywhere = true;
    let colors = [kit::RED, p.accent, kit::GREEN].map(|c| crate::theme::readable(c, bg, p.fg, 4.5));
    // The rest in one piece: a text full of dots would be a hundred thousand colours to lay out.
    for (i, part) in tok.splitn(4, '.').enumerate() {
        if i > 0 {
            job.append(".", 0.0, egui::TextFormat::simple(font.clone(), p.fg2));
        }
        job.append(part, 0.0, egui::TextFormat::simple(font.clone(), colors.get(i).copied().unwrap_or(p.fg)));
    }
    job
}

/// A small rounded label in `color`.
fn pill(ui: &mut egui::Ui, p: &Palette, text: &str, color: Color32) {
    let fg = crate::theme::readable(color, p.bg, p.fg, 4.5);
    egui::Frame::new().fill(color.gamma_multiply(if p.dark { 0.2 } else { 0.12 })).corner_radius(10).inner_margin(egui::Margin::symmetric(9, 3)).show(ui, |ui| {
        ui.label(RichText::new(text).size(12.0).family(crate::theme::semibold()).color(fg));
    });
}

/// The label column of a list of `result_row`s: its longest label and the tick of a matching row.
fn result_col<'a>(ui: &egui::Ui, labels: impl Iterator<Item = &'a str>) -> f32 {
    let font = egui::FontId::new(12.5, crate::theme::semibold());
    labels.map(|l| text_width(ui, l, &font)).fold(0.0, f32::max) + 33.0
}

/// A labelled value (a hash, a MAC) with a copy button; `ok` marks the row that matched. The label
/// column is `col` wide, so the values of a list start on one line down the page.
#[allow(clippy::too_many_arguments)]
fn result_row(ui: &mut egui::Ui, p: &Palette, label: &str, col: f32, value: &str, ok: bool, ctx: &egui::Context) {
    let stroke = if ok { kit::GREEN } else { p.border };
    let name = |ui: &mut egui::Ui| {
        ui.label(RichText::new(label).family(crate::theme::semibold()).size(12.5).color(p.fg2));
        if ok {
            crate::icons::show(ui, "check", 15.0, kit::GREEN);
        }
    };
    egui::Frame::new().fill(p.bg).stroke(Stroke::new(1.0, stroke)).corner_radius(8).inner_margin(egui::Margin::symmetric(10, 6)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        // Narrow: the value goes under its label, or a long label ("HMAC-SHA-512 (Base64URL)")
        // would leave the hash a column a few characters wide.
        let stacked = ui.available_width() - col < 320.0;
        ui.vertical(|ui| {
            let mut copy = false;
            if stacked {
                ui.horizontal(|ui| {
                    ui.set_min_height(30.0);
                    name(ui);
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        copy = kit::icon_btn(ui, p, "copy", t("Sao chép")).clicked();
                    });
                });
                ui.add(egui::Label::new(RichText::new(value).monospace().size(12.5)).wrap().selectable(true));
                ui.add_space(4.0);
            } else {
                copy = kv_row_with(ui, p, col, value, name).0;
            }
            if copy {
                ctx.copy_text(value.to_string());
                kit::toast(ctx, kit::Kind::Ok, tf(format!("Đã sao chép {label}")));
            }
        });
    });
    ui.add_space(6.0);
}

/// A read-only JSON block with a title and a copy button, at least `rows` lines tall.
fn json_box(ui: &mut egui::Ui, p: &Palette, title: &str, json: &str, id: &str, rows: usize) {
    let ctx = ui.ctx().clone();
    egui::Frame::new().fill(p.bg).stroke(Stroke::new(1.0, p.border)).corner_radius(8).inner_margin(egui::Margin::same(8)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            ui.set_min_height(30.0);
            ui.label(RichText::new(title).family(crate::theme::semibold()).size(13.0));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if kit::btn(ui, p, "copy", t("Sao chép")).clicked() {
                    ctx.copy_text(json.to_string());
                    kit::toast(&ctx, kit::Kind::Ok, tf(format!("Đã sao chép {title}")));
                }
            });
        });
        if json.len() > PREVIEW {
            ui.label(RichText::new(t("Kết quả dài: chỉ hiện một phần, nút Sao chép lấy toàn bộ.")).size(11.5).color(kit::warn_text(p)));
        }
        egui::Frame::new().fill(p.bg2).corner_radius(6).inner_margin(egui::Margin::same(8)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            egui::ScrollArea::horizontal().id_salt(id).show(ui, |ui| {
                let mut ro = head_of(json, PREVIEW);
                ui.add(egui::TextEdit::multiline(&mut ro).font(egui::TextStyle::Monospace).frame(egui::Frame::NONE).desired_rows(rows).desired_width(f32::INFINITY));
            });
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_texts_are_cut_and_pasted_by_character() {
        assert_eq!(head_of("việt", 100), "việt");
        assert_eq!(head_of("việt", 3), "vi");
        let mut s = String::from("aệc");
        replace_chars(&mut s, 1, 2, "XY");
        assert_eq!(s, "aXYc");
        replace_chars(&mut s, usize::MAX, usize::MAX, "!");
        assert_eq!(s, "aXYc!");
        replace_chars(&mut s, 0, 0, "<");
        assert_eq!(s, "<aXYc!");
    }

    #[test]
    fn base64_rfc4648_vectors() {
        let v = [("", ""), ("f", "Zg=="), ("fo", "Zm8="), ("foo", "Zm9v"), ("foob", "Zm9vYg=="), ("fooba", "Zm9vYmE="), ("foobar", "Zm9vYmFy")];
        for (plain, enc) in v {
            assert_eq!(b64_encode(plain.as_bytes(), false, true), enc);
            assert_eq!(b64_decode(enc).unwrap(), plain.as_bytes());
            assert_eq!(b64_decode(enc.trim_end_matches('=')).unwrap(), plain.as_bytes());
        }
        assert_eq!(b64_encode(b"f", false, false), "Zg");
    }

    #[test]
    fn base64_url_safe_and_lenient_decode() {
        let b = [0xfb, 0xff, 0xbf];
        assert_eq!(b64_encode(&b, false, true), "+/+/");
        assert_eq!(b64_encode(&b, true, true), "-_-_");
        assert_eq!(b64_encode(&[0xfb, 0xff], true, true), "-_8=");
        assert_eq!(b64_encode(&[0xfb, 0xff], true, false), "-_8");
        assert_eq!(b64_decode("-_8").unwrap(), vec![0xfb, 0xff]);
        assert_eq!(b64_decode("+/8=").unwrap(), vec![0xfb, 0xff]);
        assert_eq!(b64_decode(" Zm9v\n YmFy ").unwrap(), b"foobar");
        assert_eq!(b64_decode("data:text/plain;base64,aGk=").unwrap(), b"hi");
        // UTF-8 round trip.
        let s = "Xin chào 😀";
        assert_eq!(b64_decode(&b64_encode(s.as_bytes(), true, false)).unwrap(), s.as_bytes());
    }

    #[test]
    fn base64_errors() {
        assert!(b64_decode("Zm9v!").unwrap_err().contains('5'));
        assert!(b64_decode("Z").is_err());
        assert!(b64_decode("Zg=x").is_err());
        assert!(b64_decode("Zg===").is_err());
        assert!(b64_decode("+_8=").is_err());
        assert!(b64_decode("Zh").is_err()); // non-zero trailing bits
    }

    #[test]
    fn url_codec() {
        assert_eq!(url_encode("a b&c=d/é?", false), "a%20b%26c%3Dd%2F%C3%A9%3F");
        assert_eq!(url_encode("!'()*-_.~", false), "!'()*-_.~");
        assert_eq!(url_encode("https://x.y/a b?q=é&r=1#f", true), "https://x.y/a%20b?q=%C3%A9&r=1#f");
        assert_eq!(url_decode("%E2%82%AC%20x", false).unwrap(), "€ x");
        assert_eq!(url_decode("a+b", false).unwrap(), "a+b");
        assert_eq!(url_decode("a+b", true).unwrap(), "a b");
        assert_eq!(url_decode(&url_encode("Tiếng Việt/?&", false), false).unwrap(), "Tiếng Việt/?&");
        assert!(url_decode("abc%2", false).unwrap_err().contains('4'));
        assert!(url_decode("%zz", false).is_err());
        assert!(url_decode("%FF", false).is_err());
    }

    #[test]
    fn html_codec() {
        assert_eq!(html_encode("<a href=\"x\">&'</a>", false), "&lt;a href=&quot;x&quot;&gt;&amp;&#39;&lt;/a&gt;");
        assert_eq!(html_encode("é😀", false), "é😀");
        assert_eq!(html_encode("é😀", true), "&#xE9;&#x1F600;");
        assert_eq!(html_decode("&lt;&amp;&#233;&#x1F600;&nbsp;&unknown; & a&b"), "<&é😀\u{a0}&unknown; & a&b");
        assert_eq!(html_decode("&#xD800;&#0;"), "\u{fffd}\u{fffd}");
        assert_eq!(html_decode(&html_encode("<p>\"Đ\" & 'x'</p>", true)), "<p>\"Đ\" & 'x'</p>");
    }

    #[test]
    fn unicode_codec() {
        assert_eq!(unicode_encode("aé😀\\", false), "a\\u00e9\\ud83d\\ude00\\\\");
        assert_eq!(unicode_encode("é😀", true), "\\u{e9}\\u{1f600}");
        assert_eq!(unicode_encode("\u{1}", false), "\\u0001");
        assert_eq!(unicode_decode("a\\u00e9\\ud83d\\ude00\\\\").unwrap(), "aé😀\\");
        assert_eq!(unicode_decode("\\u{e9}\\u{1F600}").unwrap(), "é😀");
        assert_eq!(unicode_decode("x\\ny\\t\\\"\\q").unwrap(), "x\ny\t\"\\q");
        for s in ["Tiếng Việt 😀 \\ \u{7}", "plain"] {
            assert_eq!(unicode_decode(&unicode_encode(s, false)).unwrap(), s);
            assert_eq!(unicode_decode(&unicode_encode(s, true)).unwrap(), s);
        }
        assert!(unicode_decode("\\ud83d").is_err());
        assert!(unicode_decode("\\ude00").is_err());
        assert!(unicode_decode("\\u12").is_err());
        assert!(unicode_decode("\\u{110000}").is_err());
        assert!(unicode_decode("\\u{e9").is_err());
    }

    #[test]
    fn hex_codec() {
        assert_eq!(hex_encode(b"Hi\x00\xff", false, false), "486900ff");
        assert_eq!(hex_encode(b"Hi\xff", true, true), "48 69 FF");
        assert_eq!(hex_decode("486900ff").unwrap(), b"Hi\x00\xff");
        assert_eq!(hex_decode("0x48 0x69").unwrap(), b"Hi");
        assert_eq!(hex_decode("48:69-FF,00").unwrap(), b"Hi\xff\x00");
        assert_eq!(hex_decode("0x00").unwrap(), vec![0]);
        assert!(hex_decode("486").is_err());
        assert!(hex_decode("4g").unwrap_err().contains('2'));
        // Digits are never paired across a separator or prefix.
        assert_eq!(hex_decode("0x1, 0x2").unwrap(), [1, 2]);
        assert_eq!(hex_decode("0x0, 0x1, 0x2, 0x3").unwrap(), [0, 1, 2, 3]);
        assert_eq!(hex_decode("0:1a:2b:3").unwrap(), [0, 0x1a, 0x2b, 3]);
        assert_eq!(hex_decode("\\x4\\x5").unwrap(), [4, 5]);
        assert_eq!(hex_decode("4 8 6 5").unwrap(), [4, 8, 6, 5]);
        assert_eq!(hex_decode("4865\n6c6c").unwrap(), b"Hell");
        assert_eq!(hex_decode(" ").unwrap(), b"");
        for bad in ["4", "0x1", "486 5", "486 900", "4865 7"] {
            assert!(hex_decode(bad).is_err(), "{bad}");
        }
        assert!(hex_dump(b"Hello", 512).starts_with("00000000  48 65 6c 6c 6f"));
    }

    #[test]
    fn hash_vectors() {
        let e = hash_all(b"");
        assert_eq!(e[0], "d41d8cd98f00b204e9800998ecf8427e");
        assert_eq!(e[1], "da39a3ee5e6b4b0d3255bfef95601890afd80709");
        assert_eq!(e[2], "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855");
        assert_eq!(e[3], "38b060a751ac96384cd9327eb1b1e36a21fdb71114be07434c0cc7bf63f6e1da274edebfe76f65fbd51ad2f14898b95b");
        assert_eq!(e[4], "cf83e1357eefb8bdf1542850d66d8007d620e4050b5715dc83f4a921d36ce9ce47d0d13c5d85f2b0ff8318d2877eec2f63b931bd47417a81a538327af927da3e");
        assert_eq!(e[5], "00000000");
        let a = hash_all(b"abc");
        assert_eq!(a[0], "900150983cd24fb0d6963f7d28e17f72");
        assert_eq!(a[1], "a9993e364706816aba3e25717850c26c9cd0d89d");
        assert_eq!(a[2], "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
        assert_eq!(a[3], "cb00753f45a35e8bb5a03d699ac65007272c32ab0eded1631a8b605a43ff5bed8086072ba1e7cc2358baeca134c825a7");
        assert_eq!(a[4], "ddaf35a193617abacc417349ae20413112e6fa4e89a97ea20a9eeee64b55d39a2192992a274fc1a836ba3c23a3feebbd454d4423643ce80e2a9ac94fa54ca49f");
        assert_eq!(a[5], "352441c2");
        // CRC-32 fed in pieces equals CRC-32 of the whole.
        assert_eq!(crc32_update(crc32_update(0, b"1234"), b"56789"), 0xCBF4_3926);
    }

    #[test]
    fn sri_values() {
        let a = hash_all(b"abc");
        // openssl dgst -sha384 -binary | openssl base64 -A
        assert_eq!(sri(3, &a[3]).unwrap(), "sha384-ywB1P0WjXou1oD1pmsZQBycsMqsO3tFjGotgWkP/W+2AhgcroefMI1i67KE0yCWn");
        assert_eq!(sri(2, &a[2]).unwrap(), "sha256-ungWv48Bz+pBQUDeXa4iI7ADYaOWF3qctBD/YfIAFa0=");
        assert!(sri(0, &a[0]).is_none() && sri(5, &a[5]).is_none());
        assert_eq!(compare("sha384-ywB1P0WjXou1oD1pmsZQBycsMqsO3tFjGotgWkP/W+2AhgcroefMI1i67KE0yCWn", &a), Cmp::Match(3));
        assert_eq!(compare("sha256-AAAAP0WjXou1oD1pmsZQBycsMqsO3tFjGotgWkP/W+2A", &a), Cmp::Mismatch(Some(2)));
        assert_eq!(compare("352441C2", &a), Cmp::Match(5));
    }

    #[test]
    fn hash_reader_streams_and_cancels() {
        let data: Vec<u8> = (0..3_000_000u32).map(|i| (i % 251) as u8).collect();
        let (done, cancel) = (AtomicU64::new(0), AtomicBool::new(false));
        assert_eq!(hash_reader(std::io::Cursor::new(&data), &done, &cancel).unwrap(), hash_all(&data));
        assert_eq!(done.load(Ordering::Relaxed), data.len() as u64);
        let read = read_all(std::io::Cursor::new(&data), &AtomicU64::new(0), &cancel).unwrap();
        assert_eq!(read, data);
        cancel.store(true, Ordering::Relaxed);
        assert!(hash_reader(std::io::Cursor::new(&data), &done, &cancel).is_err());
    }

    #[test]
    fn hmac_rfc4231() {
        let h = |k: &[u8], m: &[u8]| hex_encode(&hmac_sha256(k, m), false, false);
        assert_eq!(h(&[0x0b; 20], b"Hi There"), "b0344c61d8db38535ca8afceaf0bf12b881dc200c9833da726e9376c2e32cff7");
        assert_eq!(h(b"Jefe", b"what do ya want for nothing?"), "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843");
        assert_eq!(h(&[0xaa; 20], &[0xdd; 50]), "773ea91e36800e46854db8ebd09181a72959098b3ef8c122d9635514ced565fe");
        assert_eq!(h(&[0xaa; 131], b"Test Using Larger Than Block-Size Key - Hash Key First"), "60e431591ee0b67f0d8a26aacbf5b77f8e0bc6213728c5140546040f0ee37f54");
    }

    #[test]
    fn compare_hashes() {
        let hs = hash_all(b"abc");
        assert_eq!(compare("", &hs), Cmp::Empty);
        assert_eq!(compare("  BA7816BF8F01CFEA414140DE5DAE2223B00361A396177A9CB410FF61F20015AD  ", &hs), Cmp::Match(2));
        assert_eq!(compare("sha256:ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad", &hs), Cmp::Match(2));
        assert_eq!(compare("900150983cd24fb0d6963f7d28e17f72  abc.txt", &hs), Cmp::Match(0));
        assert_eq!(compare("000150983cd24fb0d6963f7d28e17f72", &hs), Cmp::Mismatch(Some(0)));
        assert_eq!(compare("abcd", &hs), Cmp::Mismatch(None));
    }

    const SAMPLE: &str = "eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9.eyJzdWIiOiIxMjM0NTY3ODkwIiwibmFtZSI6IkpvaG4gRG9lIiwiaWF0IjoxNTE2MjM5MDIyfQ.SflKxwRJSMeKKF2QT4fwpMeJf36POk6yJV_adQssw5c";

    #[test]
    fn jwt_sample() {
        let v = jwt_decode(&format!("Bearer {SAMPLE}\n")).unwrap();
        assert_eq!(v.alg, "HS256");
        assert_eq!(v.typ, "JWT");
        assert_eq!(v.sig_len, 32);
        assert_eq!(v.times, vec![("iat", 1516239022)]);
        assert!(v.payload.contains("\"name\": \"John Doe\""));
        assert_eq!(fmt_ts(1516239022).unwrap().0, "2018-01-18 01:30:22 UTC");
        assert_eq!(jwt_status(&v.times, 2_000_000_000), JwtTime::NoExp);
    }

    #[test]
    fn jwt_times_and_errors() {
        let tok = |payload: &str| format!("{}.{}.", b64_encode(br#"{"alg":"none"}"#, true, false), b64_encode(payload.as_bytes(), true, false));
        let v = jwt_decode(&tok(r#"{"exp":1000,"nbf":500.0}"#)).unwrap();
        assert_eq!(v.sig_len, 0);
        assert_eq!(v.times, vec![("exp", 1000), ("nbf", 500)]);
        assert_eq!(jwt_status(&v.times, 1000), JwtTime::Expired);
        assert_eq!(jwt_status(&v.times, 999), JwtTime::Valid);
        assert_eq!(jwt_status(&v.times, 400), JwtTime::NotYet);
        assert!(jwt_decode("abc").is_err());
        assert!(jwt_decode("a.b.c.d.e").is_err());
        assert!(jwt_decode(&format!("{}.e30.", b64_encode(b"not json", true, false))).unwrap_err().starts_with("Header"));
        assert!(jwt_decode("e30.!!.").unwrap_err().starts_with("Payload"));
    }

    #[test]
    fn relative_times() {
        assert_eq!(rel(30), "sau 30 giây");
        assert_eq!(rel(-90), "1 phút trước");
        assert_eq!(rel(3 * 3600 + 5), "sau 3 giờ");
        assert_eq!(rel(-2 * 86400), "2 ngày trước");
        assert_eq!(human_size(1536), "1.5 KB");
    }

    #[test]
    fn hmac_all_algorithms() {
        let h = |a: HmacAlgo| hex_encode(&hmac(a, b"Jefe", b"what do ya want for nothing?"), false, false);
        assert_eq!(h(HmacAlgo::Md5), "750c783e6ab0b503eaa86e310a5db738");
        assert_eq!(h(HmacAlgo::Sha1), "effcdf6ae5eb2fa2d27416d5f184df9c259a7c79");
        assert_eq!(h(HmacAlgo::Sha256), "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843");
        assert_eq!(h(HmacAlgo::Sha384), "af45d2e376484031617f78d2b58a6b1b9c7ef464f5a01b47e42ec3736322445e8e2240ca5e69e2c78b3239ecfab21649");
        assert_eq!(h(HmacAlgo::Sha512), "164b7a7bfcf819e2e395fbe73b56e0a387bd64222e831fd610270cd7ea2505549758bf75c05a994a6d034f65f8f0e6fdcaeab1a34d4a6b4b636e070a38bce737");
        // A key longer than the 128-byte block of SHA-512 is hashed first.
        assert_eq!(hmac(HmacAlgo::Sha512, &[0xaa; 131], b"x").len(), 64);
        let mac = hmac(HmacAlgo::Sha256, b"Jefe", b"what do ya want for nothing?");
        assert_eq!(mac_matches("", &mac), None);
        assert_eq!(mac_matches(" 5BDCC146BF60754E6A042426089575C75A003F089D2739839DEC58B964EC3843 ", &mac), Some(true));
        assert_eq!(mac_matches(&b64_encode(&mac, false, true), &mac), Some(true));
        assert_eq!(mac_matches(&b64_encode(&mac, true, false), &mac), Some(true));
        assert_eq!(mac_matches("00dcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843", &mac), Some(false));
        assert_eq!(mac_matches("nope!", &mac), Some(false));
    }

    #[test]
    fn jwt_signature_check() {
        assert_eq!(jwt_verify(SAMPLE, b"your-256-bit-secret"), SigCheck::Valid);
        assert_eq!(jwt_verify(&format!("Bearer {SAMPLE}"), b"your-256-bit-secret"), SigCheck::Valid);
        assert_eq!(jwt_verify(SAMPLE, b"wrong"), SigCheck::Invalid);
        assert_eq!(jwt_verify(SAMPLE, b""), SigCheck::NoSecret);
        // A changed payload no longer matches.
        let parts: Vec<&str> = SAMPLE.split('.').collect();
        let forged = format!("{}.{}.{}", parts[0], b64_encode(br#"{"sub":"admin"}"#, true, false), parts[2]);
        assert_eq!(jwt_verify(&forged, b"your-256-bit-secret"), SigCheck::Invalid);
        // HS512 signed here and checked back.
        let h = b64_encode(br#"{"alg":"HS512"}"#, true, false);
        let pl = b64_encode(br#"{"a":1}"#, true, false);
        let sig = b64_encode(&hmac(HmacAlgo::Sha512, b"k", format!("{h}.{pl}").as_bytes()), true, false);
        assert_eq!(jwt_verify(&format!("{h}.{pl}.{sig}"), b"k"), SigCheck::Valid);
        let rs = format!("{}.{pl}.abc", b64_encode(br#"{"alg":"RS256"}"#, true, false));
        assert_eq!(jwt_verify(&rs, b"k"), SigCheck::Unsupported("RS256".into()));
        assert!(matches!(jwt_verify("a.b", b"k"), SigCheck::Malformed(_)));
        assert!(matches!(jwt_verify(&format!("{h}.{pl}.!!"), b"k"), SigCheck::Malformed(_)));
    }

    #[test]
    fn image_detection() {
        let png = [0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a, 0, 0, 0, 0x0d];
        assert_eq!(image_kind(&png), Some(("PNG", "png")));
        assert_eq!(image_kind(&[0xff, 0xd8, 0xff, 0xe0, 0, 0x10]).map(|k| k.0), Some("JPEG"));
        assert_eq!(image_kind(b"GIF89a.....").map(|k| k.1), Some("gif"));
        assert_eq!(image_kind(b"hello world"), None);
        assert_eq!(image_kind(b""), None);
        // A real 1x1 PNG, from Base64, is detected and decodes.
        let one = b64_decode("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==").unwrap();
        assert_eq!(image_kind(&one).map(|k| k.0), Some("PNG"));
        let img = image::load_from_memory(&one).unwrap();
        assert_eq!((img.width(), img.height()), (1, 1));
    }

    #[test]
    fn url_breakdown() {
        let u = url_parts("https://bob:secret@Example.COM:8443/a%20b/c?q=x%20y&tag=1&tag=2&flag#sec%201").unwrap();
        assert_eq!(u.scheme, "https");
        assert_eq!(u.user, "bob");
        assert!(u.password);
        assert_eq!(u.host, "example.com");
        assert_eq!(u.port, "8443");
        assert_eq!(u.path, "/a b/c");
        assert_eq!(u.query, vec![("q".into(), "x y".into()), ("tag".into(), "1".into()), ("tag".into(), "2".into()), ("flag".into(), String::new())]);
        assert_eq!(u.fragment, "sec 1");
        let v = url_parts("  http://[::1]:3000  ").unwrap();
        assert_eq!((v.host.as_str(), v.port.as_str(), v.path.as_str()), ("[::1]", "3000", ""));
        let w = url_parts("postgres://db.local/app?sslmode=require").unwrap();
        assert_eq!((w.port.as_str(), w.user.as_str(), w.password), ("", "", false));
        assert_eq!(default_port(&w.scheme), Some(5432));
        assert_eq!(url_parts("x://h/?a=%ZZ").unwrap().query, vec![("a".into(), "%ZZ".into())]);
        assert_eq!(url_parts("not a url"), None);
        assert_eq!(url_parts("a b://x"), None);
        assert_eq!(url_parts("https://"), None);
        assert_eq!(url_parts("https://x\ny"), None);
        let j: serde_json::Value = serde_json::from_str(&query_json(&u.query)).unwrap();
        assert_eq!(j["q"], "x y");
        assert_eq!(j["tag"], serde_json::json!(["1", "2"]));
        assert_eq!(j["flag"], "");
    }

    #[test]
    fn base32_rfc4648_vectors() {
        let v = [("", ""), ("f", "MY======"), ("fo", "MZXQ===="), ("foo", "MZXW6==="), ("foob", "MZXW6YQ="), ("fooba", "MZXW6YTB"), ("foobar", "MZXW6YTBOI======")];
        for (plain, enc) in v {
            assert_eq!(b32_encode(plain.as_bytes(), true), enc);
            assert_eq!(b32_decode(enc).unwrap(), plain.as_bytes());
            assert_eq!(b32_decode(&enc.trim_end_matches('=').to_lowercase()).unwrap(), plain.as_bytes());
        }
        assert_eq!(b32_encode(b"f", false), "MY");
        assert!(b32_decode("M").is_err());
        assert!(b32_decode("MY=A").is_err());
        assert!(b32_decode("M1").unwrap_err().contains('2'));
        let all: Vec<u8> = (0..=255).collect();
        assert_eq!(b32_decode(&b32_encode(&all, false)).unwrap(), all);
    }

    #[test]
    fn base58_vectors() {
        assert_eq!(b58_encode(b"Hello World!"), "2NEpo7TZRRrLZSi2U");
        assert_eq!(b58_encode(&[0, 0, 1]), "112");
        assert_eq!(b58_encode(b""), "");
        assert_eq!(b58_decode("2NEpo7TZRRrLZSi2U").unwrap(), b"Hello World!");
        assert_eq!(b58_decode("112").unwrap(), vec![0, 0, 1]);
        assert_eq!(b58_decode(" 11 ".trim()).unwrap(), vec![0, 0]);
        assert!(b58_decode("0OIl").unwrap_err().contains('1'));
        let data: Vec<u8> = (0..200u32).map(|i| (i * 37 % 256) as u8).collect();
        assert_eq!(b58_decode(&b58_encode(&data)).unwrap(), data);
    }

    #[test]
    fn ascii85_vectors() {
        assert_eq!(a85_encode(b"Man ", false), "9jqo^");
        assert_eq!(a85_encode(b"sure.", false), "F*2M7/c");
        assert_eq!(a85_encode(&[0, 0, 0, 0, 1], true), "<~z!<~>");
        assert_eq!(a85_decode("<~9jqo^F*2M7/c~>").unwrap(), b"Man sure.");
        assert_eq!(a85_decode(" 9jqo^ \n z ").unwrap(), b"Man \0\0\0\0");
        assert!(a85_decode("9jqo^F").is_err()); // a lone last character
        assert!(a85_decode("9jzqo").is_err());
        assert!(a85_decode("s8W-\"").is_err()); // above 2^32 - 1
        assert!(a85_decode("9jq{o").unwrap_err().contains('4'));
        let data: Vec<u8> = (0..=255).chain([0, 0, 0, 0, 7]).collect();
        for wrap in [false, true] {
            assert_eq!(a85_decode(&a85_encode(&data, wrap)).unwrap(), data);
        }
    }

    /// Hello, DevSuite! ×20 + "Xin chao", compressed by Node's zlib.
    const HELLO_ZLIB: &str = "eNrzSM3JyddRcEktCy7NLElVVPAYFaBUICIzTyE5IzEfADK1dDM=";
    const HELLO_RAW: &str = "80jNycnXUXBJLQsuzSxJVVTwGBWgVCAiM08hOSMxHwA=";

    fn hello() -> Vec<u8> {
        let mut v = "Hello, DevSuite! ".repeat(20).into_bytes();
        v.extend_from_slice(b"Xin chao");
        v
    }

    #[test]
    fn inflate_fixed_stored_and_zlib() {
        assert_eq!(zlib_decode(&b64_decode(HELLO_ZLIB).unwrap(), MAX_INFLATE).unwrap(), hello());
        assert_eq!(inflate(&b64_decode(HELLO_RAW).unwrap(), MAX_INFLATE).unwrap().0, hello());
        assert_eq!(inflate(&b64_decode("AQcA+P9zdG9yZWQh").unwrap(), MAX_INFLATE).unwrap().0, b"stored!");
        // The cap stops a decompression that grows too much.
        assert!(inflate(&b64_decode(HELLO_RAW).unwrap(), 100).is_err());
        // A damaged checksum is reported.
        let mut z = b64_decode(HELLO_ZLIB).unwrap();
        let n = z.len();
        z[n - 1] ^= 1;
        assert!(zlib_decode(&z, MAX_INFLATE).is_err());
        assert!(inflate(&b64_decode(HELLO_RAW).unwrap()[..10], MAX_INFLATE).is_err());
        assert_eq!(adler32(b"Wikipedia"), 0x11E6_0398);
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
    }

    #[test]
    fn inflate_dynamic_huffman() {
        // 3000 pseudo-random letters, deflated by Node (level 6, dynamic Huffman block).
        let mut x: u64 = 1;
        let want: Vec<u8> = (0..3000)
            .map(|_| {
                x = (x * 75 + 74) % 65537;
                b"abcdefghij "[(x % 11) as usize]
            })
            .collect();
        let z = b64_decode(DYN).unwrap();
        assert_eq!((z[2] >> 1) & 3, 2);
        assert_eq!(zlib_decode(&z, MAX_INFLATE).unwrap(), want);
    }

    #[test]
    fn gzip_and_auto_detection() {
        let gz = b64_decode("H4sIAAAAAAAACsvIVCjJSC1KBQDsdqPjCAAAAA==").unwrap();
        assert_eq!(gunzip(&gz, MAX_INFLATE).unwrap(), b"hi there");
        // The same member with a file name (FNAME) in its header.
        let mut named = gz[..10].to_vec();
        named[3] |= 8;
        named.extend_from_slice(b"a.txt\0");
        named.extend_from_slice(&gz[10..]);
        assert_eq!(gunzip(&named, MAX_INFLATE).unwrap(), b"hi there");
        let mut bad = gz.clone();
        let n = bad.len();
        bad[n - 6] ^= 0xff; // CRC
        assert!(gunzip(&bad, MAX_INFLATE).is_err());
        let (kind, r) = decompress_auto(&gz, MAX_INFLATE).unwrap();
        assert_eq!((kind, r.unwrap()), ("gzip", b"hi there".to_vec()));
        assert_eq!(decompress_auto(&b64_decode(HELLO_ZLIB).unwrap(), MAX_INFLATE).unwrap().0, "zlib");
        assert!(decompress_auto(b"plain text", MAX_INFLATE).is_none());
        // Text that only looks like a zlib header fails cleanly.
        assert!(matches!(decompress_auto(b"x^ hello world", MAX_INFLATE), Some(("zlib", Err(_)))));
    }

    #[test]
    fn jwt_builder() {
        let header = "{\n  \"alg\": \"HS256\",\n  \"typ\": \"JWT\"\n}";
        let payload = "{ \"sub\": \"1234567890\", \"name\": \"John Doe\", \"iat\": 1516239022 }";
        // The jwt.io sample, byte for byte.
        assert_eq!(jwt_sign(header, payload, HmacAlgo::Sha256, b"your-256-bit-secret").unwrap(), SAMPLE);
        // Another algorithm rewrites alg in the header, and the token verifies.
        let t512 = jwt_sign(header, payload, HmacAlgo::Sha512, b"k").unwrap();
        assert_eq!(jwt_decode(&t512).unwrap().alg, "HS512");
        assert_eq!(jwt_verify(&t512, b"k"), SigCheck::Valid);
        assert!(jwt_sign(header, payload, HmacAlgo::Md5, b"k").is_err());
        assert!(jwt_sign(header, payload, HmacAlgo::Sha256, b"").is_err());
        assert!(jwt_sign("[1]", payload, HmacAlgo::Sha256, b"k").is_err());
        assert!(jwt_sign(header, "{oops", HmacAlgo::Sha256, b"k").unwrap_err().starts_with("Payload"));
        assert_eq!(json_minify("{ \"a b\" : \"x \\\" y\" ,\n \"c\": [1, 2] }"), "{\"a b\":\"x \\\" y\",\"c\":[1,2]}");
        let p = payload_set_claim(payload, "exp", 99).unwrap();
        let v: serde_json::Value = serde_json::from_str(&p).unwrap();
        assert_eq!((v["exp"].as_i64(), v["sub"].as_str()), (Some(99), Some("1234567890")));
        assert!(payload_set_claim("[]", "exp", 1).is_err());
    }

    const DYN: &str = "eJwdltkNBDEIQ1uhNWxO919ARLQ/o9UkkxjzTE93x/qgBWkrGvJ1d5R6KBurXskVpmykdc2IWVERM8yqskq5eXm4b8s9Itsq3Gw3KkBzdFUodlPZroyqnBhb6053q7XwclimQj1Dqs0j4RMNm50pdajdzHMRXp1Ijwh2G6axuck2L/r+TaN7tkMxzdpwYDQrZlDo0qqMpQrcGisJQsrGMTDdHao8Q5rc2PHeWVkus90cJiLzHszSVII1AFG7lhi3hDPpmUnf3fBsAwrIzor7PmyzBLZncxvEcAqcTt+2dY9ylZnuGz5ctpXKq0UflUVEpoud8pkTJ2aqWmmzO2UWgZ7iZvVUbjXv9Aub2x8xpLEjOnhKZpbFRnuyJMtkY7z8FJkSIp0VTMgGhl2MMULwtUVw72JhNjJkthredHVtFTont7lXioHZjqFP2grKeTt3NUtea2ZT6wol87Z298gTw5qW07HamaUjUX/xTmclt1J9R0nDGpU8tdK0vXuVUIWyB1suOasmLMJKDgtjMotqhTa2QvQYZzmycNVSWsNJJq8HIFrPJGnm7hyNqZbR0w6SzfOSMnoBF7ON28VE7oSMJnRYj3p1lcosbLWUZJmP57TxLokchAVXGT6Tdu3pxhStjPeHJbAddxhJ1nty5kxHti/GN2LQaAc45UCRuQOvlHGt52r5OycNcM91CAb0zFRvTSFnauCNaHd0wmCUiDhhjZExqIqeiqm0u0l9ymg41/2YrDmJNUVFZAi7cX3NUUDhMG/G7dWdUVzO2KGnG+ZCJUXVNViFSr0WU5zr7mtJC5jy6JN9ikz1AKc84dhS3G6lO6Gj1mBSbn9IwGNsUoHWquNMzvHkgmveEyNOZGqbnUan+VSO+bWFqZLlseWMyvLMjft+WdQ9cDjoClNY+KyVyflpsgPKpCpvP3WM7mHGTjIHrnGb3ntMWMDT82hX1JwoEV1crMv3UNqb36eKdDA7khnVnucGRDcjnKI3t7zE9cbZftecXK+af3o77MfSSy0PfR9ia3HO+lXpjKxoHWpiWQfjaV8exz3ykGtjxJ5IMXbGv4suKuv6sa9qRrvQIIeOy5ptC+894Y7t7bE5aqp7kUtVU94cQlMoflKs4gKL63skLh0w6UEoS+45G4eOPjqjpjzQoUVUOMp82c6gdnRu7NbpW7HD6V8I1HRyF4fOjWTZhWTAZtLNOYfD1kJhXpbp4Xslp0pWsjsjMIsuTxzDVecCruFufkHtWYM4ktI1YzoaOQ51tMOVyXTRUmzG8T2bjh/ktR42KC+2e/ggMjZm7Zox8PEPjzgqLwtX7slY51lCDA81emv7QK7KqwM523sw4fXkVrmSRRxON/Py3BzAeSu4neunu3i0pYX9FyLK8oStvFlks/OKiavZ2ftCNA5rLO2PhPJjbJWt5vK0/Fg0d8Rr2YV471pPM3t3Zi6Va47w05neEhs7rJjj+lm9u8iK7Iir9NHnOyzd6AfuCvpn73C1UeDCuEuzlXWTNyOhh9cL3V5n+dUNGq3pnYuOGaTfBEXLK0C5gLWbpWbXO86WfdOEm2g64pyAqHIj7ge3OSjeiLExN7y4MCrNMZ9LA3bdqguLkCdmJsNduespdicv7WNHsWPZgQv43k2YIg7Pu3bU39vT66+M6zrcCubmDUss+xT6d81bPX0cmdkLkHbRD/vt5X7hs6vxMSBmE6DCT7SbFmBzqLHWxZeFIQEVrGMNN1b07C4acRbEhhjXI3XDpdlglssi4zJT/cuSx2CEa3NydBCaMXivp0/szTHhKcu+1ObQjh8H9RvGZHZ+u9HveCJ0V/hFoC5SaNEbUupGStfGjQFlB8/GWdoQYgUOF5anfhm2ajOQuIlba+q8Nq27ry3nemII+yzLib78tHKPB39zWSk=";

    #[test]
    fn base64_line_wrap_and_data_urls() {
        let b = b64_encode(&[0u8; 100], false, true); // 136 characters
        let w = wrap_lines(&b, 64);
        assert_eq!(w.lines().map(str::len).collect::<Vec<_>>(), vec![64, 64, 8]);
        assert_eq!(wrap_lines(&b, 76).lines().next().unwrap().len(), 76);
        assert_eq!(wrap_lines(&b, 0), b);
        assert_eq!(wrap_lines("abc", 64), "abc");
        // Wrapped Base64 decodes back (line breaks are skipped).
        assert_eq!(b64_decode(&w).unwrap(), vec![0u8; 100]);
        assert_eq!(b64_decode("data:image/png;BASE64,aGk=").unwrap(), b"hi");
        assert!(b64_decode("data:text/plain,hello%20x").unwrap_err().contains(";base64"));
    }

    #[test]
    fn hex_fast_encode_and_c_escapes() {
        let all: Vec<u8> = (0..=255).collect();
        let slow: String = all.iter().map(|b| format!("{b:02x}")).collect();
        assert_eq!(hex_encode(&all, false, false), slow);
        assert_eq!(hex_encode(&all, false, true), slow.to_uppercase());
        assert_eq!(hex_encode(b"", true, false), "");
        assert_eq!(hex_decode("\\x48\\x69").unwrap(), b"Hi");
        assert_eq!(hex_decode(&hex_encode(&all, true, true)).unwrap(), all);
    }

    #[test]
    fn compare_pasted_hash_formats() {
        let hs = hash_all(b"abc");
        // PowerShell Get-FileHash, label first.
        assert_eq!(compare("SHA256   BA7816BF8F01CFEA414140DE5DAE2223B00361A396177A9CB410FF61F20015AD   C:\\x\\abc.txt", &hs), Cmp::Match(2));
        assert_eq!(compare("SHA256: ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad", &hs), Cmp::Match(2));
        // Content-MD5 / x-goog-hash: Base64 of the digest.
        assert_eq!(compare("kAFQmDzST7DWlj99KOF/cg==", &hs), Cmp::Match(0));
        assert_eq!(compare("crc32c=n03x6A==, md5=kAFQmDzST7DWlj99KOF/cg==", &hs), Cmp::Match(0));
        assert_eq!(compare("ungWv48Bz+pBQUDeXa4iI7ADYaOWF3qctBD/YfIAFa0=", &hs), Cmp::Match(2));
        assert_eq!(compare("AAAAmDzST7DWlj99KOF/cg==", &hs), Cmp::Mismatch(Some(0)));
        assert_eq!(normalize_hash("md5=kAFQmDzST7DWlj99KOF/cg=="), "900150983cd24fb0d6963f7d28e17f72");
        assert_eq!(compare("   ", &hs), Cmp::Empty);
    }

    #[test]
    fn compare_mistyped_hex_is_not_base64() {
        let hs = hash_all(b"abc");
        // One wrong character in a SHA-256: 64 characters that also decode as Base64 (48 bytes).
        let typo = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ag";
        assert_eq!(compare(typo, &hs), Cmp::Mismatch(Some(2)));
        assert_eq!(normalize_hash(&format!("SHA256  {typo}  C:\\abc.txt")), typo);
        // One character missing: no hash has that length.
        assert_eq!(compare(&typo[..63], &hs), Cmp::Mismatch(None));
        // Real Base64 digests are still read as such.
        assert_eq!(compare("kAFQmDzST7DWlj99KOF/cg==", &hs), Cmp::Match(0));
        assert!(!looks_hex("kAFQmDzST7DWlj99KOF/cg=="));
        assert!(looks_hex("DEADBEEF"));
        assert!(!looks_hex("abc"));
    }

    #[test]
    fn wrap_lines_edges() {
        assert_eq!(wrap_lines("", 64), "");
        assert_eq!(wrap_lines(&"A".repeat(64), 64), "A".repeat(64));
        assert_eq!(wrap_lines(&"A".repeat(128), 64), format!("{}\n{}", "A".repeat(64), "A".repeat(64)));
        // Not ASCII: left whole rather than cut inside a character.
        assert_eq!(wrap_lines(&"é".repeat(40), 4), "é".repeat(40));
    }

    #[test]
    fn jwt_pasted_forms() {
        let wrapped = format!("\"{}\n{}\"", &SAMPLE[..40], &SAMPLE[40..]);
        assert_eq!(jwt_verify(&wrapped, b"your-256-bit-secret"), SigCheck::Valid);
        assert_eq!(jwt_decode(&wrapped).unwrap().alg, "HS256");
        assert_eq!(jwt_verify(&format!("Authorization: Bearer {SAMPLE}"), b"your-256-bit-secret"), SigCheck::Valid);
        assert_eq!(jwt_decode(&format!("BEARER '{SAMPLE}',")).unwrap().typ, "JWT");
        // Non-ASCII text must give an error, not a panic on a character boundary.
        assert!(jwt_decode("ééééééééééééééééé").is_err());
        assert!(matches!(jwt_verify("Authorizationé", b"k"), SigCheck::Malformed(_)));
    }

    #[test]
    fn progress_with_speed_and_eta() {
        assert_eq!(progress_text(0, 100, 0.0), "0 B / 100 B");
        assert_eq!(progress_text(512 << 20, 1 << 30, 2.0), "512.0 MB / 1.00 GB · 256.0 MB/s · ~2 s");
        assert_eq!(progress_text(1 << 20, 121 << 20, 1.0), "1.0 MB / 121.0 MB · 1.0 MB/s · ~2:00");
        assert_eq!(progress_text(100, 100, 1.0), "100 B / 100 B · 100 B/s");
    }

    /// The plain byte-at-a-time Base58, kept to check the limb version against.
    fn b58_ref_encode(data: &[u8]) -> String {
        let zeros = data.iter().take_while(|&&b| b == 0).count();
        let mut digits: Vec<u8> = Vec::new();
        for &b in &data[zeros..] {
            let mut carry = b as u32;
            for d in digits.iter_mut() {
                carry += (*d as u32) << 8;
                *d = (carry % 58) as u8;
                carry /= 58;
            }
            while carry > 0 {
                digits.push((carry % 58) as u8);
                carry /= 58;
            }
        }
        let mut out = "1".repeat(zeros);
        out.extend(digits.iter().rev().map(|&d| B58[d as usize] as char));
        out
    }

    #[test]
    fn base58_limbs_match_the_plain_algorithm() {
        let mut x: u64 = 7;
        for len in (0..80).chain([255, 256, 257, 1000]) {
            for lead in [0usize, 1, 3] {
                let mut data = vec![0u8; lead];
                data.extend((0..len).map(|_| {
                    x = x.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
                    (x >> 56) as u8
                }));
                let enc = b58_encode(&data);
                assert_eq!(enc, b58_ref_encode(&data), "len {len} lead {lead}");
                assert_eq!(b58_decode(&enc).unwrap(), data, "len {len} lead {lead}");
            }
        }
        assert_eq!(b58_encode(&[0xff; 4]), b58_ref_encode(&[0xff; 4]));
        assert_eq!(b58_decode("111").unwrap(), vec![0, 0, 0]);
        // A longer input round-trips too.
        let big: Vec<u8> = (0..8192usize).map(|i| (i * 131 % 251) as u8).collect();
        assert_eq!(b58_decode(&b58_encode(&big)).unwrap(), big);
    }

    #[test]
    fn html_numeric_overflow_is_replacement_char() {
        assert_eq!(html_decode("a&#99999999999;b&#xFFFFFFFFFF;c"), "a\u{fffd}b\u{fffd}c");
        assert_eq!(html_decode("&#x;&#;&#12a;"), "&#x;&#;&#12a;");
        assert_eq!(html_decode("&#65;&#x42;"), "AB");
    }

    #[test]
    fn data_url_mimes() {
        let png = [0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a, 0, 0, 0, 0x0d];
        assert_eq!(data_url_mime(&png, Some("x.bin")), "image/png");
        assert_eq!(data_url_mime(b"<svg/>", Some("Logo.SVG")), "image/svg+xml");
        assert_eq!(data_url_mime(b"hi", None), "text/plain;charset=utf-8");
        assert_eq!(data_url_mime(&[0xff, 0xfe, 0], Some("noext")), "application/octet-stream");
        assert_eq!(data_url_mime(b"{}", Some("a.json")), "application/json");
    }

    #[test]
    fn line_endings() {
        assert_eq!(apply_eol("a\r\nb\nc", Eol::Keep), "a\r\nb\nc");
        assert_eq!(apply_eol("a\r\nb\nc", Eol::Lf), "a\nb\nc");
        assert_eq!(apply_eol("a\r\nb\nc", Eol::Crlf), "a\r\nb\r\nc");
        assert_eq!(apply_eol("abc", Eol::Crlf), "abc");
        // Hashing "abc\n" as CRLF gives the hash of "abc\r\n".
        assert_eq!(hash_all(apply_eol("abc\n", Eol::Crlf).as_bytes()), hash_all(b"abc\r\n"));
    }

    #[test]
    fn text_files_in_common_encodings() {
        assert_eq!(text_from_file(b"\xef\xbb\xbfZm9v").unwrap(), "Zm9v");
        assert_eq!(text_from_file("Tiếng Việt".as_bytes()).unwrap(), "Tiếng Việt");
        // UTF-16 LE with a BOM, as Windows PowerShell 5 `>` writes.
        let le: Vec<u8> = [0xff, 0xfe].into_iter().chain("é😀\r\n".encode_utf16().flat_map(u16::to_le_bytes)).collect();
        assert_eq!(text_from_file(&le).unwrap(), "é😀\r\n");
        let be: Vec<u8> = [0xfe, 0xff].into_iter().chain("ab".encode_utf16().flat_map(u16::to_be_bytes)).collect();
        assert_eq!(text_from_file(&be).unwrap(), "ab");
        assert!(text_from_file(&[b'a', 0xc3]).unwrap_err().contains('2'));
        assert_eq!(text_from_file(b"").unwrap(), "");
    }

    #[test]
    fn suggests_the_mode_that_fits_the_input() {
        let enc = |m, s| suggest(m, Dir::Encode, s);
        let dec = |m| Some((m, Dir::Decode));
        assert_eq!(enc(Mode::Base64, " SGVsbG8gd29ybGQh\n"), dec(Mode::Base64));
        assert_eq!(enc(Mode::Base64, "data:text/plain;base64,SGk="), dec(Mode::Base64));
        assert_eq!(enc(Mode::Base64, "Hello world, plain"), None);
        assert_eq!(enc(Mode::Base64, "internationalize"), None);
        assert_eq!(suggest(Mode::Base64, Dir::Decode, "SGVsbG8gd29ybGQh"), None);
        assert_eq!(enc(Mode::Url, "a%20b"), dec(Mode::Url));
        assert_eq!(enc(Mode::Url, "100%"), None);
        assert_eq!(enc(Mode::Url, "50%é"), None);
        assert_eq!(enc(Mode::Html, "&lt;b&gt;"), dec(Mode::Html));
        assert_eq!(enc(Mode::Html, "a & b"), None);
        assert_eq!(enc(Mode::Unicode, "caf\\u00e9"), dec(Mode::Unicode));
        assert_eq!(enc(Mode::Unicode, "C:\\users"), None);
        assert_eq!(enc(Mode::Hex, "48 65 6c 6c 6f"), dec(Mode::Hex));
        assert_eq!(enc(Mode::Hex, "deadbeef"), None);
        let tok = jwt_sign("{}", "{\"sub\":\"1\"}", HmacAlgo::Sha256, b"k").unwrap();
        assert_eq!(suggest(Mode::Base64, Dir::Decode, &format!("Bearer {tok}")), Some((Mode::Jwt, Dir::Decode)));
        assert_eq!(suggest(Mode::Hash, Dir::Encode, &tok), None);
        assert_eq!(enc(Mode::Base64, ""), None);
    }

    #[test]
    fn opts_round_trip_and_defaults() {
        let o: Opts = serde_json::from_str(r#"{"mode":"Hash"}"#).unwrap();
        assert_eq!(o.mode, Mode::Hash);
        assert!(o.b64_pad);
        assert_eq!(o.hmac_algo, HmacAlgo::Sha256);
        assert!(!o.jwt_key_b64);
        let back: Opts = serde_json::from_str(&serde_json::to_string(&o).unwrap()).unwrap();
        assert_eq!(back, o);
    }

    #[test]
    fn hash_forms() {
        // Content-MD5 of nothing, a value seen in many S3 logs.
        let h = "d41d8cd98f00b204e9800998ecf8427e";
        assert_eq!(hash_form(h, false, false), h);
        assert_eq!(hash_form(h, true, false), h.to_uppercase());
        assert_eq!(hash_form(h, true, true), "1B2M2Y8AsgTpgAmY7PhCfg==");
    }

    #[test]
    fn write_file_replaces_whole() {
        let dir = std::env::temp_dir().join(format!("devsuite-enc-write-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("dữ liệu.bin");
        write_file(&f, b"a longer first version").unwrap();
        write_file(&f, &[0, 255, 1]).unwrap();
        assert_eq!(std::fs::read(&f).unwrap(), [0, 255, 1]);
        // No temp file is left beside it, nor after a save that fails (a folder that is not empty is in the way).
        std::fs::create_dir_all(dir.join("sub").join("inner")).unwrap();
        assert!(write_file(&dir.join("sub"), b"x").is_err());
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn far_times_in_years() {
        assert_eq!(rel(-3263 * 86400), "8 năm trước");
        assert_eq!(rel(729 * 86400), "sau 729 ngày");
        assert_eq!(rel(730 * 86400), "sau 2 năm");
    }

    #[test]
    fn hashes_as_text_block() {
        let hs: Hashes = ["a1".into(), "b2".into(), "c3".into(), "d4".into(), "e5".into(), "f6".into()];
        assert_eq!(hashes_text(&hs, false, Some("x.zip")), "x.zip\nMD5: a1\nSHA-1: b2\nSHA-256: c3\nSHA-384: d4\nSHA-512: e5\nCRC-32: f6");
        assert_eq!(hashes_text(&hs, true, None), "MD5: A1\nSHA-1: B2\nSHA-256: C3\nSHA-384: D4\nSHA-512: E5\nCRC-32: F6");
        assert_eq!(hashes_text(&hs, false, Some("")), hashes_text(&hs, false, None));
    }

    #[test]
    fn signs_are_not_hex_digits() {
        assert!(url_decode("%+1", false).is_err());
        assert!(unicode_decode("\\u{+41}").is_err());
        assert!(unicode_decode("\\u{}").is_err());
        // The position counts the data URL's prefix.
        assert!(b64_decode("data:;base64,QQ*=").unwrap_err().contains("16"));
    }

    #[test]
    fn html_named_and_windows_1252() {
        assert_eq!(html_decode("Xin ch&agrave;o, c&ocirc;ng ty &Aacute;&yuml;&frac12;&times;&divide;"), "Xin chào, công ty Áÿ½×÷");
        assert_eq!(html_decode("&nbsp;&copy;&reg;&sect;&middot;"), "\u{a0}©®§·");
        assert_eq!(html_decode("&#150;&#x80;&#129;"), "–€\u{81}");
        assert_eq!(html_decode("&ne;&Omega;&omega;"), "≠Ωω");
    }

    #[test]
    fn base58_skips_whitespace() {
        // The vectors of draft-msporny-base58.
        assert_eq!(b58_decode("2NEpo7TZRR\n rLZSi2U\n").unwrap(), b"Hello World!");
        assert!(b58_decode(" 0").unwrap_err().contains('2'));
    }

    #[test]
    fn gzip_members_are_joined() {
        let gz = b64_decode("H4sIAAAAAAAACsvIVCjJSC1KBQDsdqPjCAAAAA==").unwrap();
        let two = [gz.clone(), gz.clone()].concat();
        assert_eq!(gunzip(&two, MAX_INFLATE).unwrap(), b"hi therehi there");
        assert!(gunzip(&two, 10).is_err());
        assert!(gunzip(&two[..two.len() - 3], MAX_INFLATE).is_err());
        // Padding after the last member is left alone.
        assert_eq!(gunzip(&[gz, vec![0; 8]].concat(), MAX_INFLATE).unwrap(), b"hi there");
    }

    #[test]
    fn webhook_signature_headers() {
        // The example of GitHub's "Validating webhook deliveries" page.
        let mac = hmac(HmacAlgo::Sha256, b"It's a Secret to Everybody", b"Hello, World!");
        let hex = "757107ea0eb2509fc211221cce984b8a37570b6d7586c22c46f4379c8b043e17";
        assert_eq!(hex_encode(&mac, false, false), hex);
        assert_eq!(mac_matches(&format!("sha256={hex}"), &mac), Some(true));
        assert_eq!(mac_matches(&format!("X-Hub-Signature-256: sha256={hex}"), &mac), Some(true));
        assert_eq!(mac_matches(&format!("t=1492774577,v1={hex},v0=6ffbb59b"), &mac), Some(true));
        assert_eq!(mac_matches(&format!("v1,{}", b64_encode(&mac, false, true)), &mac), Some(true));
        assert_eq!(mac_matches(&format!("sha256={}", hex.replace('7', "8")), &mac), Some(false));
    }

    #[test]
    fn compare_a_whole_sums_file() {
        let hs = hash_all(b"abc");
        let sums = format!("{}  a.zip\n{} *b.zip\n", "0".repeat(64), hs[2]);
        assert_eq!(compare(&sums, &hs), Cmp::Match(2));
        assert_eq!(compare(&format!("{}  a.zip\n{}  b.zip", "0".repeat(64), "1".repeat(64)), &hs), Cmp::Mismatch(Some(2)));
        assert_eq!(compare(&format!("sha256-{}", hs[2]), &hs), Cmp::Match(2));
        assert_eq!(compare(&sri(3, &hs[3]).unwrap(), &hs), Cmp::Match(3));
    }

    #[test]
    fn utf16_without_a_bom() {
        let le = |s: &str| s.encode_utf16().flat_map(u16::to_le_bytes).collect::<Vec<u8>>();
        assert_eq!(utf16_text(&b64_decode("ZABpAHIA").unwrap()).as_deref(), Some("dir"));
        assert_eq!(utf16_text(&le("Xin chào Việt\n")).as_deref(), Some("Xin chào Việt\n"));
        assert_eq!(utf16_text(&[&[0xff, 0xfe][..], &le("Việt")].concat()).as_deref(), Some("Việt"));
        assert_eq!(utf16_text(b"plain text!!"), None);
        assert_eq!(utf16_text(&[1, 0, 0, 0, 2, 0, 0, 0]), None);
        assert_eq!(utf16_text(&[0x41, 0, 0, 0]), None);
        assert_eq!(utf16_text(b""), None);
        // Pasted while encoding, it is offered for decoding.
        assert_eq!(suggest(Mode::Base64, Dir::Encode, &b64_encode(&le("Get-Process"), false, true)), Some((Mode::Base64, Dir::Decode)));
    }

    #[test]
    fn a_huge_token_is_refused_not_read() {
        let mut s = State::default();
        s.o.mode = Mode::Jwt;
        s.input = format!("{}.e30.x", "A".repeat(EDIT_MAX));
        s.refresh_result();
        assert!(matches!(&s.jwt, Some(Err(e)) if e.contains("1 MB")));
        s.input = SAMPLE.into();
        s.refresh_result();
        assert!(matches!(&s.jwt, Some(Ok(_))));
        // A key or a payload: up to the limit, counting what the paste replaces.
        assert!(!over_small(0, 0, SMALL_MAX));
        assert!(over_small(1, 0, SMALL_MAX));
        assert!(!over_small(SMALL_MAX, SMALL_MAX, SMALL_MAX));
    }

    #[test]
    fn a_file_being_read_shows_no_result() {
        let mut s = State::default();
        (s.o.mode, s.o.dir) = (Mode::Base64, Dir::Encode);
        s.input = "typed".into();
        s.file = Some(FileSrc { path: PathBuf::new(), name: "a.bin".into(), size: 3, bytes: None });
        s.refresh_result();
        assert!(matches!(s.out, Out::Empty));
        s.file.as_mut().unwrap().bytes = Some(Arc::new(b"abc".to_vec()));
        s.refresh_result();
        assert!(matches!(&s.out, Out::Text(t) if t.trim_end() == "YWJj" || t.starts_with("data:")));
    }

    #[test]
    fn header_algorithm() {
        assert_eq!(header_alg("{\"alg\":\"RS256\"}").as_deref(), Some("RS256"));
        assert_eq!(header_alg("[1]"), None);
        assert_eq!(header_alg("{oops"), None);
        assert_eq!(header_alg(&header_set_alg("{\"alg\":\"HS256\",\"kid\":\"a\"}", "HS512").unwrap()).as_deref(), Some("HS512"));
        assert_eq!(header_set_alg("[1]", "HS512"), None);
    }

    #[test]
    fn save_extensions() {
        assert_eq!(save_ext(b"%PDF-1.7"), "pdf");
        assert_eq!(save_ext(b"PK\x03\x04.."), "zip");
        assert_eq!(save_ext("Việt".as_bytes()), "txt");
        assert_eq!(save_ext(b"a\0"), "bin");
        assert_eq!(save_ext(&[0xff, 0xd8, 0xff, 0xe0, 0, 0x10]), "jpg");
    }
}
