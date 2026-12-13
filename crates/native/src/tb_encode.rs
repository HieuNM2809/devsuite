//! Toolbox page "Mã hoá": encode / decode text (Base64, URL, HTML entities, Unicode escapes, Hex),
//! read a JWT (and check an HS256/384/512 signature with a secret typed in, never sent anywhere),
//! hash text or a file (MD5, SHA-1, SHA-256, SHA-512) and HMAC. Base64 that decodes to an image is
//! previewed, and a URL is split into its parts. Everything converts live as you type; file reads
//! and file hashes run on a worker thread with progress.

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
    Jwt,
    Hash,
    Hmac,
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
        matches!(self, Mode::Base64 | Mode::Url | Mode::Html | Mode::Unicode | Mode::Hex)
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
    url_full: bool,
    url_plus: bool,
    html_ascii: bool,
    uni_brace: bool,
    hex_sep: bool,
    hex_upper: bool,
    hash_upper: bool,
    hash_file: bool,
    hmac_key_hex: bool,
    hmac_algo: HmacAlgo,
    /// The JWT secret is typed as Base64 (else as text).
    jwt_key_b64: bool,
}

impl Default for Opts {
    fn default() -> Self {
        Opts {
            mode: Mode::Base64,
            dir: Dir::Encode,
            b64_url: false,
            b64_pad: true,
            url_full: false,
            url_plus: false,
            html_ascii: false,
            uni_brace: false,
            hex_sep: false,
            hex_upper: false,
            hash_upper: false,
            hash_file: false,
            hmac_key_hex: false,
            hmac_algo: HmacAlgo::Sha256,
            jwt_key_b64: false,
        }
    }
}

fn saved_path() -> PathBuf {
    devsuite_server::default_data_dir().join("native-tb-encode.json")
}

fn load_opts() -> Opts {
    std::fs::read_to_string(saved_path()).ok().and_then(|t| serde_json::from_str::<Opts>(t.trim_start_matches('\u{feff}')).ok()).unwrap_or_default()
}

fn save_opts(o: &Opts) {
    // A screenshot run never writes the user's settings.
    if std::env::var_os("DEVSUITE_NATIVE_SHOT").is_some() {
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
        Some(rest) => rest.split_once(',').map(|(_, b)| b).ok_or_else(|| t("Data URL thiếu dấu phẩy trước dữ liệu").to_string())?,
        None => s,
    };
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
            _ if pads > 0 => return Err(tf(format!("Dấu '=' chỉ được ở cuối (ký tự {})", i + 1))),
            _ => return Err(tf(format!("Ký tự không hợp lệ '{}' ở vị trí {}", c.escape_default(), i + 1))),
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
                let hex = b.get(i + 1..i + 3).and_then(|h| std::str::from_utf8(h).ok()).and_then(|h| u8::from_str_radix(h, 16).ok());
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

const NAMED: &[(&str, char)] = &[
    ("amp", '&'), ("lt", '<'), ("gt", '>'), ("quot", '"'), ("apos", '\''), ("nbsp", '\u{a0}'),
    ("copy", '©'), ("reg", '®'), ("trade", '™'), ("hellip", '…'), ("mdash", '—'), ("ndash", '–'),
    ("lsquo", '‘'), ("rsquo", '’'), ("ldquo", '“'), ("rdquo", '”'), ("laquo", '«'), ("raquo", '»'),
    ("euro", '€'), ("pound", '£'), ("yen", '¥'), ("cent", '¢'), ("sect", '§'), ("deg", '°'),
    ("plusmn", '±'), ("times", '×'), ("divide", '÷'), ("middot", '·'), ("bull", '•'), ("para", '¶'),
    ("larr", '←'), ("rarr", '→'), ("uarr", '↑'), ("darr", '↓'), ("hearts", '♥'), ("shy", '\u{ad}'),
    ("ensp", '\u{2002}'), ("emsp", '\u{2003}'), ("thinsp", '\u{2009}'), ("zwj", '\u{200d}'), ("zwnj", '\u{200c}'),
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
                let v = match num.strip_prefix(['x', 'X']) {
                    Some(h) => u32::from_str_radix(h, 16).ok(),
                    None => num.parse::<u32>().ok(),
                }?;
                Some((char::from_u32(v).filter(|c| *c != '\0').unwrap_or('\u{fffd}'), e))
            } else {
                NAMED.iter().find(|(n, _)| *n == name).map(|(_, c)| (*c, e))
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
                let c = u32::from_str_radix(&h, 16).ok().filter(|_| !h.is_empty() && h.len() <= 6).and_then(char::from_u32);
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
    let mut out = String::with_capacity(data.len() * 3);
    for (i, b) in data.iter().enumerate() {
        if sep && i > 0 {
            out.push(' ');
        }
        if upper {
            out.push_str(&format!("{b:02X}"));
        } else {
            out.push_str(&format!("{b:02x}"));
        }
    }
    out
}

/// Decodes hex; skips whitespace, `:`, `-`, `,` separators and `0x` prefixes.
pub fn hex_decode(s: &str) -> Result<Vec<u8>, String> {
    let mut digits: Vec<(usize, u8)> = Vec::with_capacity(s.len());
    let chars: Vec<char> = s.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c == '0' && matches!(chars.get(i + 1), Some('x' | 'X')) && (i == 0 || !chars[i - 1].is_ascii_hexdigit()) {
            i += 2;
            continue;
        }
        if c.is_whitespace() || matches!(c, ':' | '-' | ',') {
            i += 1;
            continue;
        }
        match c.to_digit(16) {
            Some(d) => digits.push((i, d as u8)),
            None => return Err(tf(format!("Ký tự không phải hex '{}' ở vị trí {}", c.escape_default(), i + 1))),
        }
        i += 1;
    }
    if digits.len() % 2 == 1 {
        return Err(tf(format!("Số chữ số hex lẻ ({}): thiếu một chữ số", digits.len())));
    }
    Ok(digits.chunks(2).map(|p| p[0].1 << 4 | p[1].1).collect())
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

// ---------- hashes ----------

pub const ALGOS: [&str; 4] = ["MD5", "SHA-1", "SHA-256", "SHA-512"];

/// MD5, SHA-1, SHA-256 and SHA-512 fed in one pass.
#[derive(Default)]
struct Hashers {
    md5: md5::Md5,
    sha1: sha1::Sha1,
    sha256: sha2::Sha256,
    sha512: sha2::Sha512,
}

impl Hashers {
    fn update(&mut self, b: &[u8]) {
        self.md5.update(b);
        self.sha1.update(b);
        self.sha256.update(b);
        self.sha512.update(b);
    }
    fn finish(self) -> [String; 4] {
        [
            hex_encode(&self.md5.finalize(), false, false),
            hex_encode(&self.sha1.finalize(), false, false),
            hex_encode(&self.sha256.finalize(), false, false),
            hex_encode(&self.sha512.finalize(), false, false),
        ]
    }
}

/// The four hashes (lower-case hex) of `data`, in `ALGOS` order.
pub fn hash_all(data: &[u8]) -> [String; 4] {
    let mut h = Hashers::default();
    h.update(data);
    h.finish()
}

/// The four hashes of a stream read in 1 MB chunks; counts bytes in `done`, stops on `cancel`.
pub fn hash_reader(mut r: impl Read, done: &AtomicU64, cancel: &AtomicBool) -> Result<[String; 4], String> {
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

/// Whether a pasted MAC (hex or Base64 in either alphabet) equals `mac`; None when empty.
pub fn mac_matches(expected: &str, mac: &[u8]) -> Option<bool> {
    let e = expected.trim();
    if e.is_empty() {
        return None;
    }
    if let Ok(b) = hex_decode(e) {
        if b.len() == mac.len() {
            return Some(ct_eq(&b, mac));
        }
    }
    Some(b64_decode(e).is_ok_and(|b| ct_eq(&b, mac)))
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

/// The bare hex of a pasted hash: the first word (`sha256sum` prints "hash  name"), after any
/// `algo:` / `algo=` prefix, lower case.
pub fn normalize_hash(s: &str) -> String {
    let w = s.split_whitespace().next().unwrap_or("");
    let w = w.rsplit([':', '=']).next().unwrap_or(w);
    w.to_ascii_lowercase()
}

pub fn compare(expected: &str, hashes: &[String; 4]) -> Cmp {
    let e = normalize_hash(expected);
    if e.is_empty() {
        return Cmp::Empty;
    }
    match hashes.iter().position(|h| *h == e) {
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

/// The token without spaces around it and without a leading "Bearer ".
fn jwt_body(token: &str) -> &str {
    let tok = token.trim();
    tok.strip_prefix("Bearer ").or_else(|| tok.strip_prefix("bearer ")).unwrap_or(tok).trim()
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
    let parts: Vec<&str> = jwt_body(token).split('.').collect();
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

// ---------- background jobs ----------

struct Job<T> {
    total: u64,
    done: Arc<AtomicU64>,
    cancel: Arc<AtomicBool>,
    slot: Arc<Mutex<Option<Result<T, String>>>>,
}

impl<T: Send + 'static> Job<T> {
    fn spawn(ctx: &egui::Context, path: PathBuf, total: u64, work: fn(std::fs::File, &AtomicU64, &AtomicBool) -> Result<T, String>) -> Self {
        let job = Job { total, done: Arc::default(), cancel: Arc::default(), slot: Arc::new(Mutex::new(None)) };
        let (done, cancel, slot, ctx) = (job.done.clone(), job.cancel.clone(), job.slot.clone(), ctx.clone());
        std::thread::spawn(move || {
            let r = std::fs::File::open(&path).map_err(|e| tf(format!("Không mở được tệp: {e}"))).and_then(|f| work(f, &done, &cancel));
            *slot.lock().unwrap_or_else(|e| e.into_inner()) = Some(r);
            ctx.request_repaint();
        });
        job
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
    hash_job: Option<Job<[String; 4]>>,
    dirty: bool,
    out: Out,
    /// The decoded bytes behind `out` (Base64 / Hex decode), for "Save file".
    decoded: Option<Vec<u8>>,
    jwt: Option<Result<JwtView, String>>,
    hashes: Option<Result<[String; 4], String>>,
    hmac: Option<Result<Vec<u8>, String>>,
    /// A MAC pasted to compare with the computed one.
    mac_expected: String,
    /// The JWT secret: kept in memory only, never saved.
    jwt_secret: String,
    show_jwt_secret: bool,
    /// The preview of decoded bytes that are an image: texture, size in pixels, kind.
    img: Option<Result<(egui::TextureHandle, [usize; 2], &'static str), String>>,
    /// The parts of the URL in the input (URL mode).
    url: Option<UrlParts>,
}

impl Default for State {
    fn default() -> Self {
        let o = load_opts();
        State {
            saved_o: o.clone(),
            prev_o: o.clone(),
            o,
            input: String::new(),
            key: String::new(),
            show_key: false,
            expected: String::new(),
            file: None,
            load_job: None,
            hash_job: None,
            dirty: true,
            out: Out::Empty,
            decoded: None,
            jwt: None,
            hashes: None,
            hmac: None,
            mac_expected: String::new(),
            jwt_secret: String::new(),
            show_jwt_secret: false,
            img: None,
            url: None,
        }
    }
}

impl State {
    /// Whether the current mode takes a file as its input.
    fn file_mode(&self) -> bool {
        match self.o.mode {
            Mode::Base64 | Mode::Hex => self.o.dir == Dir::Encode,
            Mode::Hash => self.o.hash_file,
            _ => false,
        }
    }

    fn busy(&self) -> bool {
        self.load_job.is_some() || self.hash_job.is_some()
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

    fn cancel_jobs(&mut self) {
        for c in [self.load_job.as_ref().map(|j| &j.cancel), self.hash_job.as_ref().map(|j| &j.cancel)].into_iter().flatten() {
            c.store(true, Ordering::Relaxed);
        }
        self.load_job = None;
        self.hash_job = None;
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
        if self.busy() {
            ctx.request_repaint_after(std::time::Duration::from_millis(60));
        }
        // A file dropped on the window feeds the modes that take one.
        if self.file_mode() {
            let dropped = ctx.input(|i| i.raw.dropped_files.first().map(|f| f.path().to_path_buf()).filter(|p| !p.as_os_str().is_empty()));
            if let Some(path) = dropped {
                self.open_file(ctx, path);
            }
        }
        self.ensure_jobs(ctx);
    }

    /// Recomputes the result of the current mode from the input.
    fn refresh(&mut self) {
        self.dirty = false;
        let o = self.o.clone();
        self.decoded = None;
        self.img = None;
        self.url = None;
        match o.mode {
            m if m.is_codec() => {
                let file_bytes = if self.file_mode() { self.file.as_ref().and_then(|f| f.bytes.clone()) } else { None };
                if file_bytes.is_none() && self.input.is_empty() {
                    self.out = Out::Empty;
                    return;
                }
                let src = |s: &String| file_bytes.as_ref().map_or(s.as_bytes().to_vec(), |b| b.to_vec());
                self.out = match (m, o.dir) {
                    (Mode::Base64, Dir::Encode) => Out::Text(b64_encode(&src(&self.input), o.b64_url, o.b64_pad)),
                    (Mode::Base64, Dir::Decode) => self.bytes_out(b64_decode(&self.input)),
                    (Mode::Url, Dir::Encode) => Out::Text(url_encode(&self.input, o.url_full)),
                    (Mode::Url, Dir::Decode) => url_decode(&self.input, o.url_plus).map_or_else(Out::Err, Out::Text),
                    (Mode::Html, Dir::Encode) => Out::Text(html_encode(&self.input, o.html_ascii)),
                    (Mode::Html, Dir::Decode) => Out::Text(html_decode(&self.input)),
                    (Mode::Unicode, Dir::Encode) => Out::Text(unicode_encode(&self.input, o.uni_brace)),
                    (Mode::Unicode, Dir::Decode) => unicode_decode(&self.input).map_or_else(Out::Err, Out::Text),
                    (Mode::Hex, Dir::Encode) => Out::Text(hex_encode(&src(&self.input), o.hex_sep, o.hex_upper)),
                    (Mode::Hex, Dir::Decode) => self.bytes_out(hex_decode(&self.input)),
                    _ => Out::Empty,
                };
                if m == Mode::Url {
                    self.url = url_parts(&self.input).or_else(|| if let Out::Text(t) = &self.out { url_parts(t) } else { None });
                }
            }
            Mode::Jwt => self.jwt = if self.input.trim().is_empty() { None } else { Some(jwt_decode(&self.input)) },
            Mode::Hash => {
                if !o.hash_file {
                    self.hashes = Some(Ok(hash_all(self.input.as_bytes())));
                }
            }
            Mode::Hmac => {
                let key = if o.hmac_key_hex { hex_decode(&self.key).map_err(|e| tf(format!("Khoá hex không hợp lệ: {e}"))) } else { Ok(self.key.as_bytes().to_vec()) };
                self.hmac = Some(key.map(|k| hmac(o.hmac_algo, &k, self.input.as_bytes())));
            }
            _ => {}
        }
    }

    /// Decoded bytes as text, or a note that they are binary (kept for "Save file").
    fn bytes_out(&mut self, r: Result<Vec<u8>, String>) -> Out {
        match r {
            Ok(b) => {
                if let Some((kind, _)) = image_kind(&b) {
                    let out = Out::Bytes(tf(format!("Dữ liệu giải mã là ảnh {kind} ({}). Lưu thành tệp bằng nút Lưu tệp.", human_size(b.len() as u64))));
                    self.decoded = Some(b);
                    return out;
                }
                let out = match std::str::from_utf8(&b) {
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

    fn set_mode(&mut self, m: Mode) {
        self.o.mode = m;
        // The text modes, JWT and HMAC take no file.
        if !matches!(m, Mode::Base64 | Mode::Hex | Mode::Hash) {
            self.cancel_jobs();
            self.file = None;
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
                self.dirty = true;
                kit::toast(ctx, kit::Kind::Error, tf(format!("Tệp quá lớn ({}) để chuyển thành văn bản: tối đa 10 MB. Dùng Hash cho tệp lớn.", human_size(size))));
            } else {
                self.load_job = Some(Job::spawn(ctx, path, size, read_all));
            }
        }
    }

    /// Puts the result in the input and flips the direction.
    fn swap(&mut self) {
        if let Out::Text(s) = &self.out {
            self.input = s.clone();
            self.file = None;
            self.o.dir = if self.o.dir == Dir::Encode { Dir::Decode } else { Dir::Encode };
            self.dirty = true;
        }
    }

    /// The main result of the current mode as text, for Ctrl+Shift+C.
    fn primary_result(&self) -> Option<String> {
        match self.o.mode {
            Mode::Jwt => self.jwt.as_ref().and_then(|j| j.as_ref().ok()).map(|v| v.payload.clone()),
            Mode::Hmac => self.hmac.as_ref().and_then(|m| m.as_ref().ok()).map(|m| hex_encode(m, false, false)),
            Mode::Hash => None,
            _ => if let Out::Text(s) = &self.out { Some(s.clone()) } else { None },
        }
    }

    pub fn ui(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let ctx = ui.ctx().clone();
        self.poll(&ctx);
        let (copy_key, open_key) = ctx.input_mut(|i| {
            (
                i.consume_shortcut(&egui::KeyboardShortcut::new(egui::Modifiers::COMMAND | egui::Modifiers::SHIFT, egui::Key::C)),
                i.consume_shortcut(&egui::KeyboardShortcut::new(egui::Modifiers::COMMAND, egui::Key::O)),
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
            if self.o.mode == Mode::Hash {
                self.o.hash_file = true;
            }
            if self.file_mode() {
                self.pick_file(&ctx);
            }
        }

        kit::toolbar_frame(p).show(ui, |ui| {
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
                        (Mode::Jwt, "JWT"),
                        (Mode::Hash, "Hash"),
                        (Mode::Hmac, "HMAC"),
                    ];
                    if kit::seg(ui, p, &mut m, &items) {
                        self.set_mode(m);
                    }
                    ui.add_space(6.0);
                    kit::icon_btn(ui, p, "keyboard", t("Phím tắt")).on_hover_ui(|ui| shortcuts_card(ui, p));
                });
            });
            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = egui::vec2(8.0, 6.0);
                self.options_ui(ui, p);
            });
            ui.add_space(3.0);
        });
        let y = ui.cursor().top();
        ui.painter().hline(ui.max_rect().x_range(), y, Stroke::new(1.0, p.border));

        if self.o != self.prev_o {
            self.prev_o = self.o.clone();
            self.dirty = true;
        }
        if self.dirty {
            self.refresh();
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
    }

    fn options_ui(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let o = &mut self.o;
        if o.mode.is_codec() {
            kit::seg(ui, p, &mut o.dir, &[(Dir::Encode, t("Mã hoá")), (Dir::Decode, t("Giải mã"))]);
        }
        let enc = o.dir == Dir::Encode;
        match o.mode {
            Mode::Base64 if enc => {
                kit::seg(ui, p, &mut o.b64_url, &[(false, t("Chuẩn")), (true, "URL-safe")]);
                ui.checkbox(&mut o.b64_pad, t("Có dấu = ở cuối"));
            }
            Mode::Base64 => {
                ui.label(RichText::new(t("Nhận cả hai bảng chữ, có hoặc không có dấu =")).size(12.0).color(p.fg3));
            }
            Mode::Url if enc => {
                kit::seg(ui, p, &mut o.url_full, &[(false, t("Thành phần")), (true, t("Cả URL"))]);
                ui.label(RichText::new(if o.url_full { t("như encodeURI: giữ : / ? # & =") } else { t("như encodeURIComponent") }).size(12.0).color(p.fg3));
            }
            Mode::Url => {
                ui.checkbox(&mut o.url_plus, t("'+' là dấu cách (form)"));
            }
            Mode::Html if enc => {
                ui.checkbox(&mut o.html_ascii, t("Mã hoá cả ký tự ngoài ASCII"));
            }
            Mode::Unicode if enc => {
                kit::seg(ui, p, &mut o.uni_brace, &[(false, "\\uXXXX"), (true, "\\u{…}")]);
            }
            Mode::Hex if enc => {
                ui.checkbox(&mut o.hex_sep, t("Cách byte bằng dấu cách"));
                ui.checkbox(&mut o.hex_upper, t("Chữ hoa"));
            }
            Mode::Hash => {
                let before = o.hash_file;
                kit::seg(ui, p, &mut o.hash_file, &[(false, t("Văn bản")), (true, t("Tệp"))]);
                ui.checkbox(&mut o.hash_upper, t("Chữ hoa"));
                if before != o.hash_file {
                    self.cancel_jobs();
                    self.hashes = None;
                    self.dirty = true;
                }
            }
            Mode::Hmac => {
                kit::seg(ui, p, &mut o.hmac_algo, &[(HmacAlgo::Md5, "MD5"), (HmacAlgo::Sha1, "SHA-1"), (HmacAlgo::Sha256, "SHA-256"), (HmacAlgo::Sha384, "SHA-384"), (HmacAlgo::Sha512, "SHA-512")]);
                ui.label(RichText::new(t("Khoá:")).color(p.fg2));
                kit::seg(ui, p, &mut o.hmac_key_hex, &[(false, t("Văn bản")), (true, "Hex")]);
            }
            _ => {}
        }
    }

    /// A bordered pane: a header row (title, info, buttons on the right) over `body`.
    fn pane(ui: &mut egui::Ui, p: &Palette, title: &str, info: &str, height: f32, buttons: impl FnOnce(&mut egui::Ui), body: impl FnOnce(&mut egui::Ui, f32)) {
        egui::Frame::new().fill(p.bg).stroke(Stroke::new(1.0, p.border)).corner_radius(8).inner_margin(egui::Margin::same(8)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.set_min_height(30.0);
                ui.label(RichText::new(title).family(crate::theme::semibold()).size(13.0));
                if !info.is_empty() {
                    ui.label(RichText::new(info).size(11.5).color(p.fg3));
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), buttons);
            });
            ui.add_space(4.0);
            body(ui, (height - 62.0).max(60.0));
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
        let h = if parts.is_some() { (full_h * 0.5).max(200.0) } else { full_h };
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
                    self.input_pane(ui, p, ctx, 200.0);
                    ui.add_space(10.0);
                    self.output_pane(ui, p, ctx, 200.0);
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
            let each = ((h - 10.0) / 2.0).max(180.0);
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
            _ if self.input.is_empty() => String::new(),
            _ => Self::count_info(&self.input),
        };
        let mut pick = false;
        let mut clear = false;
        Self::pane(
            ui,
            p,
            t("Đầu vào"),
            &info,
            h,
            |ui| {
                if kit::btn(ui, p, "trash", "").on_hover_text(t("Xoá đầu vào")).clicked() {
                    clear = true;
                }
                if file_mode && kit::btn(ui, p, "folder", t("Mở tệp…")).clicked() {
                    pick = true;
                }
            },
            |ui, bh| {
                if file_mode && (self.file.is_some() || self.load_job.is_some()) {
                    self.file_card(ui, p, bh);
                } else {
                    let hint = match (self.o.mode, self.o.dir) {
                        (Mode::Base64 | Mode::Hex, Dir::Encode) => t("Gõ hoặc dán văn bản, hoặc kéo thả một tệp vào đây…"),
                        (Mode::Base64, Dir::Decode) => t("Dán Base64 cần giải mã…"),
                        (Mode::Hex, Dir::Decode) => t("Dán chuỗi hex, ví dụ 48 65 6c 6c 6f…"),
                        (Mode::Url, Dir::Decode) => t("Dán chuỗi có %XX cần giải mã…"),
                        (Mode::Html, Dir::Decode) => t("Dán HTML có &lt; &#233; …"),
                        (Mode::Unicode, Dir::Decode) => t("Dán chuỗi có \\u00e9 \\u{1f600} …"),
                        _ => t("Gõ hoặc dán văn bản…"),
                    };
                    egui::ScrollArea::vertical().id_salt("tb-enc-in").max_height(bh).show(ui, |ui| {
                        let r = ui.add(egui::TextEdit::multiline(&mut self.input).font(egui::TextStyle::Monospace).frame(egui::Frame::NONE).desired_width(f32::INFINITY).min_size(egui::vec2(0.0, bh)).hint_text(hint));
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
                let job = self.load_job.as_ref().map(|j| (j.fraction(), j.done.load(Ordering::Relaxed), j.total));
                let job = job.or_else(|| self.hash_job.as_ref().map(|j| (j.fraction(), j.done.load(Ordering::Relaxed), j.total)));
                if let Some((f, done, total)) = job {
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        ui.add(egui::ProgressBar::new(f).desired_width((ui.available_width() - 80.0).max(60.0)).text(format!("{} / {}", human_size(done), human_size(total))));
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
        let info = match &self.out {
            Out::Text(s) => Self::count_info(s),
            Out::Bytes(_) => self.decoded.as_ref().map(|b| human_size(b.len() as u64)).unwrap_or_default(),
            _ => String::new(),
        };
        let can_save = self.decoded.is_some();
        let text = if let Out::Text(s) = &self.out { Some(s.clone()) } else { None };
        let mut swap = false;
        let mut save = false;
        Self::pane(
            ui,
            p,
            t("Kết quả"),
            &info,
            h,
            |ui| {
                if let Some(s) = &text {
                    if kit::btn(ui, p, "copy", t("Sao chép")).clicked() {
                        ctx.copy_text(s.clone());
                        kit::toast(ctx, kit::Kind::Ok, t("Đã sao chép kết quả"));
                    }
                }
                if can_save && kit::btn(ui, p, "save", t("Lưu tệp…")).clicked() {
                    save = true;
                }
                if text.is_some() && kit::btn(ui, p, "swap", "").on_hover_text(t("Đổi chỗ: đưa kết quả lên đầu vào và đảo chiều")).clicked() {
                    swap = true;
                }
            },
            |ui, bh| match &self.out {
                Out::Empty => {
                    ui.allocate_ui(egui::vec2(ui.available_width(), bh), |ui| {
                        ui.set_min_height(bh);
                        ui.add_space(8.0);
                        ui.label(RichText::new(t("Kết quả hiện ngay khi bạn gõ.")).color(p.fg3));
                    });
                }
                Out::Text(s) => {
                    let shown = if s.len() > PREVIEW {
                        let mut end = PREVIEW;
                        while !s.is_char_boundary(end) {
                            end -= 1;
                        }
                        &s[..end]
                    } else {
                        s.as_str()
                    };
                    if shown.len() < s.len() {
                        ui.label(RichText::new(t("Kết quả dài: chỉ hiện một phần, nút Sao chép lấy toàn bộ.")).size(11.5).color(AMBER));
                    }
                    egui::ScrollArea::vertical().id_salt("tb-enc-out").max_height(bh).show(ui, |ui| {
                        let mut ro = shown;
                        ui.add(egui::TextEdit::multiline(&mut ro).font(egui::TextStyle::Monospace).frame(egui::Frame::NONE).desired_width(f32::INFINITY).min_size(egui::vec2(0.0, bh)));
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
                        let avail = egui::vec2(ui.available_width(), (bh - 50.0).max(80.0));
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
                    egui::ScrollArea::both().id_salt("tb-enc-dump").max_height((bh - 60.0).max(60.0)).show(ui, |ui| {
                        ui.label(RichText::new(dump).monospace().size(12.0).color(p.fg2));
                    });
                }
                Out::Err(e) => {
                    ui.allocate_ui(egui::vec2(ui.available_width(), bh), |ui| {
                        ui.set_min_height(bh);
                        notice(ui, p, "alert", e, kit::RED);
                    });
                }
            },
        );
        if swap {
            self.swap();
        }
        if save {
            self.save_decoded(ctx);
        }
    }

    fn save_decoded(&mut self, ctx: &egui::Context) {
        let Some(bytes) = &self.decoded else { return };
        let ext = match image_kind(bytes) {
            Some((_, ext)) => ext,
            None if std::str::from_utf8(bytes).is_ok() => "txt",
            None => "bin",
        };
        if let Some(path) = rfd::FileDialog::new().set_title(t("Lưu dữ liệu đã giải mã")).set_file_name(format!("decoded.{ext}")).save_file() {
            match std::fs::write(&path, bytes) {
                Ok(()) => kit::toast(ctx, kit::Kind::Ok, tf(format!("Đã lưu {}", path.display()))),
                Err(e) => kit::toast(ctx, kit::Kind::Error, tf(format!("Không lưu được tệp: {e}"))),
            }
        }
    }

    fn jwt_ui(&mut self, ui: &mut egui::Ui, p: &Palette) {
        notice(ui, p, "lock", t("Chỉ giải mã ngay trên máy này, không gửi đi đâu. Chữ ký HS256 / HS384 / HS512 được kiểm tra khi bạn nhập khoá bí mật. Dù vậy, hạn chế dán token thật còn hiệu lực."), p.fg2);
        ui.add_space(8.0);
        let h = ui.available_height();
        egui::ScrollArea::vertical().id_salt("tb-enc-jwt").show(ui, |ui| {
            let info = if self.input.is_empty() { String::new() } else { Self::count_info(&self.input) };
            let mut clear = false;
            Self::pane(
                ui,
                p,
                "Token",
                &info,
                150.0,
                |ui| {
                    if kit::btn(ui, p, "trash", "").on_hover_text(t("Xoá đầu vào")).clicked() {
                        clear = true;
                    }
                },
                |ui, bh| {
                    egui::ScrollArea::vertical().id_salt("tb-enc-jwt-in").max_height(bh).show(ui, |ui| {
                        if ui.add(egui::TextEdit::multiline(&mut self.input).font(egui::TextStyle::Monospace).frame(egui::Frame::NONE).desired_width(f32::INFINITY).min_size(egui::vec2(0.0, bh)).hint_text(t("Dán JWT (eyJhbGciOi…), có thể kèm \"Bearer \"…"))).changed() {
                            self.dirty = true;
                        }
                    });
                },
            );
            if clear {
                self.clear();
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
                                        let c = if *k == "exp" && *secs <= now { kit::RED } else { p.fg3 };
                                        ui.label(RichText::new(rel(secs - now)).color(c));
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
                    json_box(ui, p, "Header", &v.header, "tb-enc-jwt-h");
                    ui.add_space(10.0);
                    json_box(ui, p, "Payload", &v.payload, "tb-enc-jwt-p");
                    ui.add_space(8.0);
                    let sig = if v.sig_len == 0 { t("Không có chữ ký").to_string() } else { tf(format!("Chữ ký: {} byte", v.sig_len)) };
                    ui.label(RichText::new(sig).size(12.0).color(p.fg3));
                }
            }
        });
    }

    /// The signature check of a decoded JWT: a secret field and the verdict.
    fn jwt_verify_ui(&mut self, ui: &mut egui::Ui, p: &Palette, alg: &str) {
        egui::Frame::new().fill(p.bg).stroke(Stroke::new(1.0, p.border)).corner_radius(8).inner_margin(egui::Margin::same(8)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.set_min_height(30.0);
                ui.label(RichText::new(t("Kiểm tra chữ ký")).family(crate::theme::semibold()).size(13.0));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    kit::seg(ui, p, &mut self.o.jwt_key_b64, &[(true, "Base64"), (false, t("Văn bản"))]);
                });
            });
            let hmac_alg = matches!(alg, "HS256" | "HS384" | "HS512");
            if alg.eq_ignore_ascii_case("none") {
                ui.label(RichText::new(t("Token không ký (alg none): không có chữ ký để kiểm tra.")).size(12.0).color(p.fg3));
                return;
            }
            if !hmac_alg {
                ui.label(RichText::new(tf(format!("{alg} dùng cặp khoá công khai / bí mật: ở đây chỉ kiểm tra được HS256, HS384, HS512."))).size(12.0).color(p.fg3));
                return;
            }
            ui.horizontal(|ui| {
                let w = (ui.available_width() - 40.0).max(80.0);
                let hint = if self.o.jwt_key_b64 { t("Khoá bí mật dạng Base64…") } else { t("Khoá bí mật dùng để ký token…") };
                ui.add(egui::TextEdit::singleline(&mut self.jwt_secret).font(egui::TextStyle::Monospace).password(!self.show_jwt_secret).desired_width(w).min_size(egui::vec2(0.0, 30.0)).hint_text(hint));
                if kit::icon_btn_on(ui, p, "eye", if self.show_jwt_secret { t("Ẩn khoá") } else { t("Hiện khoá") }, self.show_jwt_secret).clicked() {
                    self.show_jwt_secret = !self.show_jwt_secret;
                }
            });
            ui.add_space(4.0);
            let key = if self.o.jwt_key_b64 && !self.jwt_secret.trim().is_empty() { b64_decode(&self.jwt_secret).map_err(|e| tf(format!("Khoá Base64 không hợp lệ: {e}"))) } else { Ok(self.jwt_secret.as_bytes().to_vec()) };
            match key.map(|k| jwt_verify(&self.input, &k)) {
                Err(e) => notice(ui, p, "alert", &e, kit::RED),
                Ok(SigCheck::Valid) => notice(ui, p, "ok", &tf(format!("Chữ ký {alg} hợp lệ với khoá này")), kit::GREEN),
                Ok(SigCheck::Invalid) => notice(ui, p, "alert", t("Chữ ký không khớp: sai khoá, hoặc token đã bị sửa"), kit::RED),
                Ok(SigCheck::Malformed(e)) => notice(ui, p, "alert", &e, kit::RED),
                Ok(SigCheck::NoSecret | SigCheck::Unsupported(_)) => {
                    ui.label(RichText::new(t("Nhập khoá bí mật để kiểm tra chữ ký.")).size(12.0).color(p.fg3));
                }
            }
            ui.label(RichText::new(t("Khoá chỉ nằm trong bộ nhớ của trang này, không được lưu hay gửi đi.")).size(11.5).color(p.fg3));
        });
    }

    fn hash_ui(&mut self, ui: &mut egui::Ui, p: &Palette, ctx: &egui::Context) {
        egui::ScrollArea::vertical().id_salt("tb-enc-hash").show(ui, |ui| {
            if self.o.hash_file {
                if self.file.is_some() || self.hash_job.is_some() {
                    self.file_card(ui, p, 60.0);
                    ui.add_space(4.0);
                    if kit::btn(ui, p, "folder", t("Chọn tệp khác…")).clicked() {
                        self.pick_file(ctx);
                    }
                } else {
                    let mut pick = false;
                    ui.allocate_ui(egui::vec2(ui.available_width(), 220.0), |ui| {
                        kit::empty_state(ui, p, "file", t("Chưa chọn tệp"), t("Chọn hoặc kéo thả một tệp: tính hash ngay trên máy, tệp lớn có thanh tiến độ."), |ui| {
                            if ui.add(kit::primary(t("Chọn tệp…"), p).min_size(egui::vec2(0.0, 30.0))).clicked() {
                                pick = true;
                            }
                        });
                    });
                    if pick {
                        self.pick_file(ctx);
                    }
                }
            } else {
                let info = Self::count_info(&self.input);
                let mut clear = false;
                Self::pane(
                    ui,
                    p,
                    t("Văn bản (UTF-8)"),
                    &info,
                    170.0,
                    |ui| {
                        if kit::btn(ui, p, "trash", "").on_hover_text(t("Xoá đầu vào")).clicked() {
                            clear = true;
                        }
                    },
                    |ui, bh| {
                        egui::ScrollArea::vertical().id_salt("tb-enc-hash-in").max_height(bh).show(ui, |ui| {
                            if ui.add(egui::TextEdit::multiline(&mut self.input).font(egui::TextStyle::Monospace).frame(egui::Frame::NONE).desired_width(f32::INFINITY).min_size(egui::vec2(0.0, bh)).hint_text(t("Gõ hoặc dán văn bản cần tính hash…"))).changed() {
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
                ui.label(RichText::new(t("So với hash mong đợi")).color(p.fg2));
                ui.add(egui::TextEdit::singleline(&mut self.expected).font(egui::TextStyle::Monospace).desired_width(ui.available_width()).min_size(egui::vec2(0.0, 26.0)).hint_text(t("Dán hash, ví dụ từ trang tải về…")));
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
                    for (i, h) in hs.iter().enumerate() {
                        let v = if self.o.hash_upper { h.to_uppercase() } else { h.clone() };
                        result_row(ui, p, ALGOS[i], &v, cmp == Cmp::Match(i), ctx);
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
        let ctx = ui.ctx().clone();
        egui::ScrollArea::vertical().id_salt("tb-enc-hmac").show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new(t("Khoá bí mật")).color(p.fg2));
                let hint = if self.o.hmac_key_hex { t("Khoá dạng hex, ví dụ 0b0b0b…") } else { t("Khoá dạng văn bản") };
                let w = (ui.available_width() - 40.0).max(80.0);
                if ui.add(egui::TextEdit::singleline(&mut self.key).font(egui::TextStyle::Monospace).password(!self.show_key).desired_width(w).min_size(egui::vec2(0.0, 26.0)).hint_text(hint)).changed() {
                    self.dirty = true;
                }
                if kit::icon_btn_on(ui, p, "eye", if self.show_key { t("Ẩn khoá") } else { t("Hiện khoá") }, self.show_key).clicked() {
                    self.show_key = !self.show_key;
                }
            });
            ui.label(RichText::new(t("Khoá chỉ nằm trong bộ nhớ của trang này, không được lưu hay gửi đi.")).size(11.5).color(p.fg3));
            ui.add_space(8.0);
            let info = Self::count_info(&self.input);
            let mut clear = false;
            Self::pane(
                ui,
                p,
                t("Thông điệp (UTF-8)"),
                &info,
                170.0,
                |ui| {
                    if kit::btn(ui, p, "trash", "").on_hover_text(t("Xoá đầu vào")).clicked() {
                        clear = true;
                    }
                },
                |ui, bh| {
                    egui::ScrollArea::vertical().id_salt("tb-enc-hmac-in").max_height(bh).show(ui, |ui| {
                        if ui.add(egui::TextEdit::multiline(&mut self.input).font(egui::TextStyle::Monospace).frame(egui::Frame::NONE).desired_width(f32::INFINITY).min_size(egui::vec2(0.0, bh)).hint_text(t("Gõ hoặc dán thông điệp cần ký…"))).changed() {
                            self.dirty = true;
                        }
                    });
                },
            );
            if clear {
                self.clear();
            }
            ui.add_space(10.0);
            match &self.hmac {
                Some(Ok(mac)) => {
                    let mac = mac.clone();
                    let name = self.o.hmac_algo.name();
                    let ok = mac_matches(&self.mac_expected, &mac);
                    result_row(ui, p, &format!("HMAC-{name} (hex)"), &hex_encode(&mac, false, false), ok == Some(true), &ctx);
                    result_row(ui, p, &format!("HMAC-{name} (Base64)"), &b64_encode(&mac, false, true), false, &ctx);
                    result_row(ui, p, &format!("HMAC-{name} (Base64URL)"), &b64_encode(&mac, true, false), false, &ctx);
                    ui.add_space(4.0);
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(t("So với MAC mong đợi")).color(p.fg2));
                        ui.add(egui::TextEdit::singleline(&mut self.mac_expected).font(egui::TextStyle::Monospace).desired_width(ui.available_width()).min_size(egui::vec2(0.0, 30.0)).hint_text(t("Dán MAC dạng hex hoặc Base64…")));
                    });
                    match ok {
                        Some(true) => notice(ui, p, "ok", t("Khớp với MAC đã tính"), kit::GREEN),
                        Some(false) => notice(ui, p, "alert", t("Không khớp: sai khoá, sai thông điệp hoặc sai thuật toán"), kit::RED),
                        None => {}
                    }
                }
                Some(Err(e)) => notice(ui, p, "alert", e, kit::RED),
                None => {}
            }
        });
    }
}

fn shortcuts_card(ui: &mut egui::Ui, p: &Palette) {
    ui.label(RichText::new(t("Phím tắt")).family(crate::theme::semibold()));
    ui.add_space(4.0);
    egui::Grid::new("tb-enc-keys").num_columns(2).spacing([14.0, 4.0]).show(ui, |ui| {
        for (k, d) in [
            ("Ctrl+Shift+C", t("Sao chép kết quả chính")),
            ("Ctrl+O", t("Mở tệp (Base64 / Hex mã hoá, Hash)")),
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
        egui::Grid::new("tb-enc-url-parts").num_columns(3).spacing([14.0, 4.0]).min_row_height(28.0).show(ui, |ui| {
            for (label, value) in &rows {
                ui.label(RichText::new(*label).color(p.fg2));
                ui.add(egui::Label::new(RichText::new(value).monospace().size(12.5)).wrap().selectable(true));
                if kit::icon_btn(ui, p, "copy", t("Sao chép")).clicked() {
                    copy(label, value);
                }
                ui.end_row();
            }
        });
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
            egui::Grid::new("tb-enc-url-query").num_columns(3).striped(true).spacing([14.0, 4.0]).min_row_height(26.0).show(ui, |ui| {
                for (k, v) in &u.query {
                    ui.label(RichText::new(k).monospace().size(12.5).color(p.accent));
                    ui.add(egui::Label::new(RichText::new(if v.is_empty() { "—" } else { v.as_str() }).monospace().size(12.5)).wrap().selectable(true));
                    if kit::icon_btn(ui, p, "copy", t("Sao chép")).clicked() {
                        copy(k, v);
                    }
                    ui.end_row();
                }
            });
        });
    });
}

/// A tinted box with an icon and wrapped text.
fn notice(ui: &mut egui::Ui, p: &Palette, icon: &str, text: &str, color: Color32) {
    egui::Frame::new().fill(color.gamma_multiply(if p.dark { 0.16 } else { 0.10 })).stroke(Stroke::new(1.0, color.gamma_multiply(0.45))).corner_radius(8).inner_margin(egui::Margin::symmetric(10, 8)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal_top(|ui| {
            crate::icons::show(ui, icon, 16.0, color);
            let fg = if color == p.fg2 { p.fg2 } else { crate::theme::readable(color, p.bg, p.fg, 4.5) };
            ui.add(egui::Label::new(RichText::new(text).color(fg)).wrap());
        });
    });
}

/// A small rounded label in `color`.
fn pill(ui: &mut egui::Ui, p: &Palette, text: &str, color: Color32) {
    let fg = crate::theme::readable(color, p.bg, p.fg, 4.5);
    egui::Frame::new().fill(color.gamma_multiply(if p.dark { 0.2 } else { 0.12 })).corner_radius(10).inner_margin(egui::Margin::symmetric(9, 3)).show(ui, |ui| {
        ui.label(RichText::new(text).size(12.0).family(crate::theme::semibold()).color(fg));
    });
}

/// A labelled value (a hash, a MAC) with a copy button; `ok` marks the row that matched.
fn result_row(ui: &mut egui::Ui, p: &Palette, label: &str, value: &str, ok: bool, ctx: &egui::Context) {
    let stroke = if ok { kit::GREEN } else { p.border };
    egui::Frame::new().fill(p.bg).stroke(Stroke::new(1.0, stroke)).corner_radius(8).inner_margin(egui::Margin::symmetric(10, 6)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            ui.set_min_height(30.0);
            if ok {
                crate::icons::show(ui, "check", 15.0, kit::GREEN);
            }
            ui.label(RichText::new(label).family(crate::theme::semibold()).size(12.5).color(p.fg2));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if kit::icon_btn(ui, p, "copy", t("Sao chép")).clicked() {
                    ctx.copy_text(value.to_string());
                    kit::toast(ctx, kit::Kind::Ok, tf(format!("Đã sao chép {label}")));
                }
                ui.add(egui::Label::new(RichText::new(value).monospace().size(12.5)).wrap().selectable(true));
            });
        });
    });
    ui.add_space(6.0);
}

/// A read-only JSON block with a title and a copy button.
fn json_box(ui: &mut egui::Ui, p: &Palette, title: &str, json: &str, id: &str) {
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
        egui::Frame::new().fill(p.bg2).corner_radius(6).inner_margin(egui::Margin::same(8)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            egui::ScrollArea::horizontal().id_salt(id).show(ui, |ui| {
                let mut ro = json;
                ui.add(egui::TextEdit::multiline(&mut ro).font(egui::TextStyle::Monospace).frame(egui::Frame::NONE).desired_rows(1).desired_width(f32::INFINITY));
            });
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;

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
        assert!(hex_dump(b"Hello", 512).starts_with("00000000  48 65 6c 6c 6f"));
    }

    #[test]
    fn hash_vectors() {
        let e = hash_all(b"");
        assert_eq!(e[0], "d41d8cd98f00b204e9800998ecf8427e");
        assert_eq!(e[1], "da39a3ee5e6b4b0d3255bfef95601890afd80709");
        assert_eq!(e[2], "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855");
        assert_eq!(e[3], "cf83e1357eefb8bdf1542850d66d8007d620e4050b5715dc83f4a921d36ce9ce47d0d13c5d85f2b0ff8318d2877eec2f63b931bd47417a81a538327af927da3e");
        let a = hash_all(b"abc");
        assert_eq!(a[0], "900150983cd24fb0d6963f7d28e17f72");
        assert_eq!(a[1], "a9993e364706816aba3e25717850c26c9cd0d89d");
        assert_eq!(a[2], "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
        assert_eq!(a[3], "ddaf35a193617abacc417349ae20413112e6fa4e89a97ea20a9eeee64b55d39a2192992a274fc1a836ba3c23a3feebbd454d4423643ce80e2a9ac94fa54ca49f");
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
    fn opts_round_trip_and_defaults() {
        let o: Opts = serde_json::from_str(r#"{"mode":"Hash"}"#).unwrap();
        assert_eq!(o.mode, Mode::Hash);
        assert!(o.b64_pad);
        assert_eq!(o.hmac_algo, HmacAlgo::Sha256);
        assert!(!o.jwt_key_b64);
        let back: Opts = serde_json::from_str(&serde_json::to_string(&o).unwrap()).unwrap();
        assert_eq!(back, o);
    }
}
