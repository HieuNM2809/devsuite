//! Toolbox page "Bảng CSV": open or paste CSV / TSV, see it in a virtual grid, sort, filter, edit
//! cells, rows and columns, look at column statistics and convert the table to JSON, Markdown,
//! SQL INSERT, HTML or back to CSV / TSV with any delimiter.
//!
//! Reading, decoding and parsing run on a worker thread, and so do filtering + sorting, the column
//! statistics and the conversions: one job of each kind at a time, the newest request winning. The
//! grid paints only the rows and columns in view, so 100k rows scroll like 100. The table sits
//! behind an `Arc`: a job reads a snapshot while edits go on (copy on write). Block selection,
//! undo / redo, find and replace and saving back to the file (on a worker) work the same at 100k rows.

use crate::i18n::{t, tf};
use crate::kit;
use crate::theme::Palette;
use eframe::egui::{self, Color32, FontId, Key, RichText, Sense, Stroke, Vec2};
use serde::{Deserialize, Serialize};
use std::borrow::Cow;
use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver, TryRecvError};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Files above this size are refused (the whole text is kept in memory).
const MAX_FILE: u64 = 512 << 20;
/// Texts that would split into more cells than this are refused (each cell is its own String).
const MAX_CELLS: usize = 40_000_000;
/// The source text box only mirrors texts up to this size (a bigger TextEdit gets slow).
const SRC_MAX: usize = 512 * 1024;
/// The conversion preview shows at most this many bytes; Copy and Save use the whole output.
const PREVIEW_BYTES: usize = 120_000;
/// At most this many chars of a cell are drawn in the grid.
const MAX_CELL_DRAW: usize = 200;
const ROW_H: f32 = 26.0;
const HEAD_H: f32 = 30.0;
/// The height of the controls in the bars.
const CTRL_H: f32 = 30.0;
const MAX_UNDO: usize = 200;
const MAX_RECENT: usize = 8;
/// Rows per INSERT statement when batching.
pub const SQL_BATCH: usize = 500;
/// Filter typing waits this long (seconds) before the view is recomputed.
const FILTER_DEBOUNCE: f64 = 0.15;

const SAMPLE: &str = "id,name,city,joined,score,active\n\
1,Alice Nguyen,Hà Nội,2023-01-15,88.5,true\n\
2,Bao Tran,\"Hồ Chí Minh\",2022-11-02,92,true\n\
3,\"Carol \"\"CJ\"\" Le\",Đà Nẵng,2024-03-30,,false\n\
4,Dung Pham,Huế,2021-07-08,75.25,true\n\
5,Em Vo,\"Cần Thơ, VN\",2023-09-19,64,false\n\
6,Phuc Do,Hải Phòng,2020-05-01,99,true\n";

const KEYS_HELP: &str = "Phím tắt\n\
Ctrl+O   Mở file\n\
Ctrl+S / Ctrl+Shift+S   Lưu bảng vào file / Lưu thành file khác\n\
Ctrl+V   Dán bảng mới (khi chưa có bảng) hoặc dán vào ô đang chọn (thêm dòng nếu cần)\n\
Ctrl+F   Lọc dòng (Enter: về bảng)\n\
Ctrl+G   Tới dòng theo số\n\
Ctrl+H   Tìm và thay thế trong các dòng đang hiện\n\
Mũi tên, Tab, PgUp/PgDn, Home/End   Di chuyển giữa các ô\n\
Ctrl+mũi tên, Ctrl+Home/End   Tới mép bảng\n\
Shift+di chuyển, Shift+nhấp, kéo chuột   Chọn vùng; Ctrl+A chọn tất cả\n\
Nhấp hoặc kéo trên số dòng   Chọn cả dòng; nhấp # chọn tất cả\n\
Ctrl+Space / Shift+Space   Chọn cả cột / cả dòng\n\
Enter, F2 hoặc gõ phím   Sửa ô (Enter lưu, Esc huỷ)\n\
Delete   Xoá nội dung ô / vùng chọn\n\
Ctrl+D   Điền xuống: chép dòng đầu của vùng chọn (hoặc dòng phía trên) xuống\n\
Ctrl+C / Ctrl+X   Sao chép / cắt ô hoặc vùng chọn (TSV, dán được vào Excel)\n\
Ctrl+Z / Ctrl+Y   Hoàn tác / làm lại\n\
Ctrl+Enter   Nạp văn bản nguồn vào bảng\n\
Ctrl+S (tab Chuyển đổi)   Lưu kết quả chuyển đổi\n\
Ctrl+Shift+C   Sao chép kết quả chuyển đổi\n\
Nhấp tiêu đề cột để sắp xếp; kéo mép tiêu đề để đổi độ rộng, nhấp đúp để vừa khít";

const FILTER_HELP: &str = "Lọc dòng\n\
chữ   Dòng có chứa chữ này (không phân biệt hoa thường)\n\
=giá trị   Đúng bằng giá trị (= để trống: ô trống)\n\
!=giá trị   Khác giá trị (!= để trống: ô có dữ liệu)\n\
>10, >=10, <10, <=10   So sánh số, ngày hoặc chữ\n\
!chữ   Dòng không chứa chữ này\n\
Chọn một cột ở ô bên cạnh để chỉ lọc theo cột đó";

// ---------------------------------------------------------------------------------------------
// Decoding and parsing

/// File bytes to text: UTF-8 (BOM dropped), UTF-16 LE / BE by BOM; invalid UTF-8 becomes U+FFFD.
pub fn decode_bytes(b: Vec<u8>) -> String {
    if let Some(rest) = b.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
        return String::from_utf8_lossy(rest).into_owned();
    }
    let utf16 = |rest: &[u8], le: bool| {
        let u: Vec<u16> = rest.chunks_exact(2).map(|c| if le { u16::from_le_bytes([c[0], c[1]]) } else { u16::from_be_bytes([c[0], c[1]]) }).collect();
        String::from_utf16_lossy(&u)
    };
    if let Some(rest) = b.strip_prefix(&[0xFF, 0xFE]) {
        return utf16(rest, true);
    }
    if let Some(rest) = b.strip_prefix(&[0xFE, 0xFF]) {
        return utf16(rest, false);
    }
    match String::from_utf8(b) {
        Ok(s) => s,
        Err(e) => String::from_utf8_lossy(e.as_bytes()).into_owned(),
    }
}

/// How a file's bytes are read: by BOM, else as UTF-8, else (Auto) as the legacy code page the
/// bytes look like. Excel on Windows saves "CSV" in the ANSI code page, not UTF-8.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub enum InEnc {
    Auto,
    Utf8,
    Win1258,
    Win1252,
}

impl InEnc {
    pub fn label(self) -> &'static str {
        match self {
            InEnc::Auto => t("Tự động"),
            InEnc::Utf8 => "UTF-8",
            InEnc::Win1258 => "Windows-1258",
            InEnc::Win1252 => "Windows-1252",
        }
    }
}

/// Bytes 0x80..=0x9F of Windows-1252 (0: not defined, kept as the same code point).
const CP1252_HI: [u16; 32] = [
    0x20AC, 0, 0x201A, 0x0192, 0x201E, 0x2026, 0x2020, 0x2021, 0x02C6, 0x2030, 0x0160, 0x2039, 0x0152, 0, 0x017D, 0, //
    0, 0x2018, 0x2019, 0x201C, 0x201D, 0x2022, 0x2013, 0x2014, 0x02DC, 0x2122, 0x0161, 0x203A, 0x0153, 0, 0x017E, 0x0178,
];

/// One byte of Windows-1252 (`vn`: Windows-1258, which puts Vietnamese letters and tone marks
/// where 1252 has a few Latin letters).
fn legacy_char(b: u8, vn: bool) -> char {
    let cp: u32 = match b {
        0..=0x7F => b as u32,
        0x80..=0x9F => {
            let v = if vn && matches!(b, 0x8A | 0x8E | 0x9A | 0x9E) { 0 } else { CP1252_HI[(b - 0x80) as usize] };
            if v == 0 { b as u32 } else { v as u32 }
        }
        _ if vn => match b {
            0xC3 => 0x0102,
            0xCC => 0x0300,
            0xD0 => 0x0110,
            0xD2 => 0x0309,
            0xD5 => 0x01A0,
            0xDD => 0x01AF,
            0xDE => 0x0303,
            0xE3 => 0x0103,
            0xEC => 0x0301,
            0xF0 => 0x0111,
            0xF2 => 0x0323,
            0xF5 => 0x01A1,
            0xFD => 0x01B0,
            0xFE => 0x20AB,
            _ => b as u32,
        },
        _ => b as u32,
    };
    char::from_u32(cp).unwrap_or('\u{FFFD}')
}

/// Vietnamese vowels and, per vowel, its five toned forms (grave, hook, tilde, acute, dot).
const VN_BASES: &str = "aăâeêioôơuưyAĂÂEÊIOÔƠUƯY";
const VN_TONED: [&str; 24] = [
    "àảãáạ", "ằẳẵắặ", "ầẩẫấậ", "èẻẽéẹ", "ềểễếệ", "ìỉĩíị", "òỏõóọ", "ồổỗốộ", "ờởỡớợ", "ùủũúụ", "ừửữứự", "ỳỷỹýỵ", //
    "ÀẢÃÁẠ", "ẰẲẴẮẶ", "ẦẨẪẤẬ", "ÈẺẼÉẸ", "ỀỂỄẾỆ", "ÌỈĨÍỊ", "ÒỎÕÓỌ", "ỒỔỖỐỘ", "ỜỞỠỚỢ", "ÙỦŨÚỤ", "ỪỬỮỨỰ", "ỲỶỸÝỴ",
];

/// A vowel and a combining tone mark as one precomposed letter (Windows-1258 writes most toned
/// letters as letter + mark, which draws and searches badly).
fn vn_compose(base: char, mark: char) -> Option<char> {
    let k = match mark {
        '\u{300}' => 0,
        '\u{309}' => 1,
        '\u{303}' => 2,
        '\u{301}' => 3,
        '\u{323}' => 4,
        _ => return None,
    };
    let i = VN_BASES.chars().position(|c| c == base)?;
    VN_TONED[i].chars().nth(k)
}

/// Bytes in a legacy code page as text (Windows-1258 with tone marks composed).
pub fn decode_legacy(b: &[u8], vn: bool) -> String {
    let mut out = String::with_capacity(b.len() + b.len() / 8);
    for &x in b {
        let ch = legacy_char(x, vn);
        if vn && matches!(ch, '\u{300}' | '\u{301}' | '\u{303}' | '\u{309}' | '\u{323}') {
            if let Some(c) = out.chars().next_back().and_then(|last| vn_compose(last, ch)) {
                out.pop();
                out.push(c);
                continue;
            }
        }
        out.push(ch);
    }
    out
}

/// Which legacy code page bytes that are not UTF-8 look like: Windows-1258 when its tone-mark
/// bytes (Ò ò Þ Ì ì in Windows-1252, rare in Western text) make up a fair share of the high bytes.
pub fn guess_legacy(b: &[u8]) -> InEnc {
    let high = b.iter().filter(|&&c| c >= 0x80).count();
    let marks = b.iter().filter(|&&c| matches!(c, 0xCC | 0xD2 | 0xDE | 0xEC | 0xF2)).count();
    if marks > 0 && marks * 10 >= high { InEnc::Win1258 } else { InEnc::Win1252 }
}

/// File bytes to text with `enc`, and the name of the encoding used. A BOM always wins.
pub fn decode_with(b: Vec<u8>, enc: InEnc) -> (String, &'static str) {
    if b.starts_with(&[0xEF, 0xBB, 0xBF]) {
        return (decode_bytes(b), "UTF-8 BOM");
    }
    if b.starts_with(&[0xFF, 0xFE]) {
        return (decode_bytes(b), "UTF-16 LE");
    }
    if b.starts_with(&[0xFE, 0xFF]) {
        return (decode_bytes(b), "UTF-16 BE");
    }
    let enc = match enc {
        InEnc::Auto if std::str::from_utf8(&b).is_ok() => InEnc::Utf8,
        InEnc::Auto => guess_legacy(&b),
        e => e,
    };
    match enc {
        InEnc::Win1258 => (decode_legacy(&b, true), "Windows-1258"),
        InEnc::Win1252 => (decode_legacy(&b, false), "Windows-1252"),
        _ => (decode_bytes(b), "UTF-8"),
    }
}

/// Whether reading these bytes with `enc` (as `decode_with` does) turns some of them into U+FFFD: writing
/// the text back would lose them for good. A U+FFFD the file itself holds does not count.
pub fn loses_bytes(b: &[u8], enc: InEnc) -> bool {
    if let Some(rest) = b.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
        return std::str::from_utf8(rest).is_err();
    }
    let le = b.starts_with(&[0xFF, 0xFE]);
    if le || b.starts_with(&[0xFE, 0xFF]) {
        let units = b[2..].chunks_exact(2).map(|c| if le { u16::from_le_bytes([c[0], c[1]]) } else { u16::from_be_bytes([c[0], c[1]]) });
        return b.len() % 2 != 0 || char::decode_utf16(units).any(|c| c.is_err());
    }
    enc == InEnc::Utf8 && std::str::from_utf8(b).is_err()
}

pub fn strip_bom(s: &str) -> &str {
    s.strip_prefix('\u{feff}').unwrap_or(s)
}

/// The delimiters the page knows, in order of preference on a tie.
pub const DELIMS: [u8; 4] = [b',', b'\t', b';', b'|'];

/// For each of the first `max` records of `b`: how many `d` stand outside quotes. As in the
/// parser, only a quote at the start of a field opens a quoted field, so a stray quote (15" screen)
/// does not swallow the rest of the sample.
fn count_per_record(b: &[u8], d: u8, max: usize) -> Vec<usize> {
    let mut out = Vec::new();
    let (mut n, mut in_q, mut any, mut start) = (0usize, false, false, true);
    let mut i = 0;
    while i < b.len() {
        let c = b[i];
        i += 1;
        if in_q {
            if c == b'"' {
                if b.get(i) == Some(&b'"') {
                    i += 1;
                } else {
                    in_q = false;
                }
            }
            continue;
        }
        if c == b'"' && start {
            in_q = true;
            any = true;
            start = false;
        } else if c == d {
            n += 1;
            any = true;
            start = true;
        } else if c == b'\n' {
            if any {
                out.push(n);
                if out.len() >= max {
                    return out;
                }
            }
            n = 0;
            any = false;
            start = true;
        } else if c != b'\r' {
            any = true;
            start = false;
        }
    }
    if any {
        out.push(n);
    }
    out
}

/// Guesses the delimiter: the one that splits the first records into the same number of fields
/// most consistently (and into the most fields on a tie). Comma when nothing splits.
pub fn detect_delimiter(text: &str) -> u8 {
    let b = text.as_bytes();
    let sample = &b[..b.len().min(64 * 1024)];
    let mut best = (b',', 0.0f64);
    for &d in &DELIMS {
        let counts = count_per_record(sample, d, 50);
        if counts.is_empty() {
            continue;
        }
        let mut freq: HashMap<usize, usize> = HashMap::new();
        for &c in &counts {
            *freq.entry(c).or_default() += 1;
        }
        let (mode, hits) = freq.into_iter().max_by(|a, b| a.1.cmp(&b.1).then(a.0.cmp(&b.0))).unwrap_or((0, 0));
        if mode == 0 {
            continue;
        }
        let score = hits as f64 / counts.len() as f64 * 100.0 + mode.min(60) as f64 * 0.1;
        if score > best.1 {
            best = (d, score);
        }
    }
    best.0
}

/// Splits CSV text into records (RFC 4180): fields in double quotes may hold the delimiter, line
/// breaks and doubled quotes. Lines are LF or CRLF. Blank lines are skipped. A stray quote inside
/// an unquoted field is kept as is.
pub fn parse_records(text: &str, d: u8) -> Vec<Vec<String>> {
    parse_records_opt(text, d, false)
}

/// `parse_records`, but with `keep_blank` a blank line is a record with one empty field (a paste
/// from a spreadsheet column with empty cells must keep its rows in place).
pub fn parse_records_opt(text: &str, d: u8, keep_blank: bool) -> Vec<Vec<String>> {
    fn take(f: &mut Vec<u8>) -> String {
        let s = String::from_utf8_lossy(f).into_owned();
        f.clear();
        s
    }
    let b = text.as_bytes();
    let n = b.len();
    let mut rows: Vec<Vec<String>> = Vec::new();
    let mut row: Vec<String> = Vec::new();
    let mut field: Vec<u8> = Vec::new();
    let (mut in_q, mut start, mut width, mut quoted) = (false, true, 0usize, false);
    let mut i = 0;
    while i < n {
        let c = b[i];
        if in_q {
            if c == b'"' {
                if i + 1 < n && b[i + 1] == b'"' {
                    field.push(b'"');
                    i += 2;
                    continue;
                }
                in_q = false;
            } else {
                field.push(c);
            }
            i += 1;
            continue;
        }
        if c == b'"' && start {
            in_q = true;
            quoted = true;
            start = false;
        } else if c == b'\r' || c == b'\n' {
            if c == b'\r' && i + 1 < n && b[i + 1] == b'\n' {
                i += 1;
            }
            row.push(take(&mut field));
            if row.len() == 1 && row[0].is_empty() && !quoted && !keep_blank {
                row.clear();
            } else {
                width = width.max(row.len());
                rows.push(std::mem::replace(&mut row, Vec::with_capacity(width)));
            }
            start = true;
            quoted = false;
        } else if c == d {
            row.push(take(&mut field));
            start = true;
            quoted = false;
        } else {
            field.push(c);
            start = false;
        }
        i += 1;
    }
    if !field.is_empty() || !row.is_empty() || quoted {
        row.push(take(&mut field));
        if !(row.len() == 1 && row[0].is_empty() && !quoted) {
            rows.push(row);
        }
    }
    rows
}

// ---------------------------------------------------------------------------------------------
// Table

#[derive(Clone, Default, Debug, PartialEq)]
pub struct Table {
    pub headers: Vec<String>,
    pub rows: Vec<Vec<String>>,
}

/// The name of a column without a header: col1, col2…
pub fn default_name(i: usize) -> String {
    format!("col{}", i + 1)
}

/// A header row as column names: trimmed, blanks named colN.
fn name_headers(h: Vec<String>) -> Vec<String> {
    h.into_iter().enumerate().map(|(i, s)| if s.trim().is_empty() { default_name(i) } else { s.trim().to_string() }).collect()
}

/// Names made unique (case-insensitive) by adding _2, _3…: keys for JSON objects and SQL columns.
pub fn unique_names(h: &[String]) -> Vec<String> {
    let mut seen: HashSet<String> = HashSet::new();
    h.iter()
        .enumerate()
        .map(|(i, s)| {
            let base = if s.trim().is_empty() { default_name(i) } else { s.trim().to_string() };
            let mut name = base.clone();
            let mut k = 2;
            while !seen.insert(name.to_lowercase()) {
                name = format!("{base}_{k}");
                k += 1;
            }
            name
        })
        .collect()
}

impl Table {
    /// Records to a table: short rows padded to the widest, the first record as headers or not.
    pub fn from_records(mut recs: Vec<Vec<String>>, header: bool) -> Table {
        let w = recs.iter().map(Vec::len).max().unwrap_or(0);
        for r in recs.iter_mut() {
            if r.len() < w {
                r.resize(w, String::new());
            }
        }
        let headers = if header && !recs.is_empty() { name_headers(recs.remove(0)) } else { (0..w).map(default_name).collect() };
        Table { headers, rows: recs }
    }

    pub fn cols(&self) -> usize {
        self.headers.len()
    }

    pub fn cell(&self, r: usize, c: usize) -> &str {
        self.rows.get(r).and_then(|x| x.get(c)).map_or("", |s| s.as_str())
    }

    /// Turns the first row into the headers (`on`) or the headers back into the first row.
    /// Returns false when nothing changed.
    pub fn set_header_row(&mut self, on: bool) -> bool {
        if on {
            if self.rows.is_empty() {
                return false;
            }
            let first = self.rows.remove(0);
            self.headers = name_headers(first);
        } else {
            let h = std::mem::take(&mut self.headers);
            self.headers = (0..h.len()).map(default_name).collect();
            self.rows.insert(0, h);
        }
        true
    }

    /// A small empty table to type into.
    pub fn blank(cols: usize, rows: usize) -> Table {
        Table { headers: (0..cols).map(default_name).collect(), rows: vec![vec![String::new(); cols]; rows] }
    }
}

// ---------------------------------------------------------------------------------------------
// Filter and sort

#[derive(Clone, Default, Debug, PartialEq)]
pub struct Spec {
    pub query: String,
    /// Filter on one column only.
    pub col: Option<usize>,
    /// Column and descending.
    pub sort: Option<(usize, bool)>,
    /// Further sort keys, for the rows equal in those before. Empty without `sort`.
    pub then: Vec<(usize, bool)>,
}

impl Spec {
    /// Every sort key, the most important first.
    fn keys(&self) -> Vec<(usize, bool)> {
        self.sort.iter().chain(&self.then).copied().collect()
    }

    fn set_keys(&mut self, keys: Vec<(usize, bool)>) {
        let mut it = keys.into_iter();
        self.sort = it.next();
        self.then = it.collect();
    }
}

/// The sort keys after a click on the header of column `c`: ascending, descending, off. `add`
/// (Shift) does so for that column beside the other keys; without it they are dropped.
fn click_sort(mut keys: Vec<(usize, bool)>, c: usize, add: bool) -> Vec<(usize, bool)> {
    if !add && keys.len() > 1 {
        return vec![(c, false)];
    }
    match keys.iter().position(|k| k.0 == c) {
        Some(i) if keys[i].1 => {
            keys.remove(i);
        }
        Some(i) => keys[i].1 = true,
        None if add => keys.push((c, false)),
        None => keys = vec![(c, false)],
    }
    keys
}

/// Whether `hay` contains `needle_lower` (already lower-case), ignoring case.
pub fn contains_ci(hay: &str, needle_lower: &str) -> bool {
    if needle_lower.is_empty() {
        return true;
    }
    if needle_lower.is_ascii() {
        let (h, n) = (hay.as_bytes(), needle_lower.as_bytes());
        n.len() <= h.len() && h.windows(n.len()).any(|w| w.eq_ignore_ascii_case(n))
    } else {
        hay.to_lowercase().contains(needle_lower)
    }
}

/// How many bytes at the start of `h` match `needle` (lower-case chars), ignoring case; None when
/// it does not start with it.
fn match_ci_at(h: &str, needle: &[char]) -> Option<usize> {
    let mut k = 0;
    for (o, c) in h.char_indices() {
        if k == needle.len() {
            return Some(o);
        }
        for l in c.to_lowercase() {
            if k >= needle.len() || needle[k] != l {
                return None;
            }
            k += 1;
        }
    }
    (k == needle.len()).then_some(h.len())
}

/// `hay` with every occurrence of `needle_lower` (already lower-case), in any case, replaced by
/// `rep`; None when it holds none.
pub fn replace_ci(hay: &str, needle_lower: &str, rep: &str) -> Option<String> {
    if needle_lower.is_empty() || !contains_ci(hay, needle_lower) {
        return None;
    }
    let needle: Vec<char> = needle_lower.chars().collect();
    let mut out = String::with_capacity(hay.len() + rep.len());
    let (mut i, mut last, mut any) = (0usize, 0usize, false);
    while i < hay.len() {
        match match_ci_at(&hay[i..], &needle) {
            Some(n) if n > 0 => {
                out.push_str(&hay[last..i]);
                out.push_str(rep);
                i += n;
                last = i;
                any = true;
            }
            _ => i += hay[i..].chars().next().map_or(1, char::len_utf8),
        }
    }
    if !any {
        return None;
    }
    out.push_str(&hay[last..]);
    Some(out)
}

/// What the status bar says about a block of cells: how many are filled, and the count, sum and
/// mean of those that are numbers.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Summary {
    pub filled: usize,
    pub nums: usize,
    pub sum: f64,
}

impl Summary {
    pub fn add(&mut self, s: &str) {
        if s.trim().is_empty() {
            return;
        }
        self.filled += 1;
        if let Some(v) = parse_num(s) {
            self.nums += 1;
            self.sum += v;
        }
    }

    pub fn mean(&self) -> Option<f64> {
        (self.nums > 0).then(|| self.sum / self.nums as f64)
    }
}

/// A number as typed in a cell: digits with an optional sign, point and exponent (no "inf"/"nan").
pub fn parse_num(s: &str) -> Option<f64> {
    let s = s.trim();
    let first = *s.as_bytes().first()?;
    if !(first.is_ascii_digit() || matches!(first, b'-' | b'+' | b'.')) {
        return None;
    }
    if s.bytes().any(|c| c.is_ascii_alphabetic() && c != b'e' && c != b'E') {
        return None;
    }
    s.parse::<f64>().ok().filter(|f| f.is_finite())
}

/// Compares text with runs of digits as numbers: "item2" before "item10".
pub fn natural_cmp(a: &str, b: &str) -> Ordering {
    let (mut x, mut y) = (a.chars().peekable(), b.chars().peekable());
    loop {
        match (x.peek().copied(), y.peek().copied()) {
            (None, None) => return Ordering::Equal,
            (None, _) => return Ordering::Less,
            (_, None) => return Ordering::Greater,
            (Some(c), Some(d)) if c.is_ascii_digit() && d.is_ascii_digit() => {
                let mut na = String::new();
                while let Some(c) = x.peek().copied().filter(char::is_ascii_digit) {
                    na.push(c);
                    x.next();
                }
                let mut nb = String::new();
                while let Some(c) = y.peek().copied().filter(char::is_ascii_digit) {
                    nb.push(c);
                    y.next();
                }
                let (ta, tb) = (na.trim_start_matches('0'), nb.trim_start_matches('0'));
                let o = ta.len().cmp(&tb.len()).then_with(|| ta.cmp(tb)).then_with(|| na.len().cmp(&nb.len()));
                if o != Ordering::Equal {
                    return o;
                }
            }
            (Some(c), Some(d)) => {
                if c != d {
                    return c.cmp(&d);
                }
                x.next();
                y.next();
            }
        }
    }
}

enum SortKey {
    /// The value, and the digits themselves of a whole number too long for a float to hold.
    Num(f64, Option<String>),
    /// A date as its `date_key`.
    Date(String),
    Text(String),
    Empty,
}

fn sort_key(s: &str) -> SortKey {
    let s = s.trim();
    if s.is_empty() {
        SortKey::Empty
    } else if let Some(n) = parse_num(s) {
        SortKey::Num(n, whole(s).filter(|w| w.1.len() >= EXACT_DIGITS).map(|_| s.to_string()))
    } else if let Some(d) = date_key(s) {
        SortKey::Date(d)
    } else {
        SortKey::Text(s.to_lowercase())
    }
}

/// From this many digits on, two whole numbers can share one float.
const EXACT_DIGITS: usize = 16;

/// A whole number as its sign (negative or not) and digits; None for anything else.
fn whole(s: &str) -> Option<(bool, &str)> {
    let d = s.strip_prefix(['-', '+']).unwrap_or(s);
    (!d.is_empty() && d.bytes().all(|c| c.is_ascii_digit())).then_some((s.starts_with('-'), d))
}

/// Compares two whole numbers digit by digit, exact at any length. Long ones that differ only in
/// leading zeros are different ids, not equal.
fn cmp_whole(a: (bool, &str), b: (bool, &str)) -> Ordering {
    let (x, y) = (a.1.trim_start_matches('0'), b.1.trim_start_matches('0'));
    let (nx, ny) = (a.0 && !x.is_empty(), b.0 && !y.is_empty());
    let o = match (nx, ny) {
        (false, true) => Ordering::Greater,
        (true, false) => Ordering::Less,
        _ => {
            let m = x.len().cmp(&y.len()).then_with(|| x.cmp(y));
            if nx { m.reverse() } else { m }
        }
    };
    if o == Ordering::Equal && a.1.len().max(b.1.len()) >= EXACT_DIGITS { a.1.len().cmp(&b.1.len()) } else { o }
}

/// Numbers before dates before text; empty cells always last, in both directions.
fn cmp_keys(a: &SortKey, b: &SortKey, desc: bool) -> Ordering {
    use SortKey::*;
    let o = match (a, b) {
        (Empty, Empty) => return Ordering::Equal,
        (Empty, _) => return Ordering::Greater,
        (_, Empty) => return Ordering::Less,
        // The digits decide between numbers with the same float; a long whole number goes before
        // a decimal there, so the order stays a total one.
        (Num(x, dx), Num(y, dy)) => x.total_cmp(y).then_with(|| match (dx.as_deref().and_then(whole), dy.as_deref().and_then(whole)) {
            (Some(p), Some(q)) => cmp_whole(p, q),
            (p, q) => q.is_some().cmp(&p.is_some()),
        }),
        (Num(..), _) => Ordering::Less,
        (_, Num(..)) => Ordering::Greater,
        (Date(x), Date(y)) => x.cmp(y),
        (Date(_), _) => Ordering::Less,
        (_, Date(_)) => Ordering::Greater,
        (Text(x), Text(y)) => natural_cmp(x, y),
    };
    if desc { o.reverse() } else { o }
}

/// Sorts row indices by one column (stable: ties keep their order).
pub fn sort_view(t: &Table, v: &mut Vec<u32>, c: usize, desc: bool) {
    let mut keyed: Vec<(SortKey, u32)> = v.iter().map(|&r| (sort_key(t.cell(r as usize, c)), r)).collect();
    keyed.sort_by(|a, b| cmp_keys(&a.0, &b.0, desc));
    *v = keyed.into_iter().map(|x| x.1).collect();
}

/// A filter written as a condition on whole values rather than "contains".
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum CmpOp {
    Eq,
    Ne,
    Gt,
    Ge,
    Lt,
    Le,
    /// Does not contain.
    Without,
}

/// A filter text as a condition: `=x`, `!=x` (or `<>x`), `>x`, `>=x`, `<x`, `<=x` compare whole
/// values (numbers by value, dates by date, anything else as text ignoring case); `!x` keeps the
/// rows without x. `=` alone finds empty cells, `!=` alone filled ones. None: a plain search.
pub fn parse_cond(q: &str) -> Option<(CmpOp, String)> {
    let q = q.trim();
    const OPS: [(&str, CmpOp); 8] = [(">=", CmpOp::Ge), ("<=", CmpOp::Le), ("!=", CmpOp::Ne), ("<>", CmpOp::Ne), (">", CmpOp::Gt), ("<", CmpOp::Lt), ("=", CmpOp::Eq), ("!", CmpOp::Without)];
    let (op, rest) = OPS.iter().find_map(|(p, op)| q.strip_prefix(p).map(|r| (*op, r)))?;
    let v = rest.trim();
    if op == CmpOp::Without && v.is_empty() {
        return None;
    }
    Some((op, v.to_lowercase()))
}

/// Compares a cell with a filter value (already lower-case): numbers by value, dates by date,
/// otherwise as text ignoring case (digit runs as numbers).
fn cmp_value(cell: &str, v: &str) -> Ordering {
    let a = cell.trim();
    if let (Some(x), Some(y)) = (whole(a), whole(v)) {
        // As floats, ids of 16 digits and more would compare equal to their neighbours.
        return cmp_whole(x, y);
    }
    if let (Some(x), Some(y)) = (parse_num(a), parse_num(v)) {
        return x.total_cmp(&y);
    }
    if let (Some(x), Some(y)) = (date_key(a), date_key(v)) {
        return x.cmp(&y);
    }
    natural_cmp(&a.to_lowercase(), v)
}

/// The filter text that keeps the rows whose cell is exactly `v` (or, with `not`, is not): the
/// whole value, not every cell that contains it; the "=" also keeps a value that starts with > or
/// ! from reading as a condition.
pub fn value_filter(v: &str, not: bool) -> String {
    format!("{}{}", if not { "!=" } else { "=" }, v.trim())
}

/// Whether one cell meets a condition. Comparisons (`>` …) skip empty cells, and a comparison
/// with no value yet (while typing) lets every cell through.
pub fn cell_meets(cell: &str, op: CmpOp, v: &str) -> bool {
    let empty = cell.trim().is_empty();
    match op {
        CmpOp::Eq if v.is_empty() => empty,
        CmpOp::Ne if v.is_empty() => !empty,
        CmpOp::Eq => cmp_value(cell, v) == Ordering::Equal,
        CmpOp::Ne => cmp_value(cell, v) != Ordering::Equal,
        CmpOp::Without => !contains_ci(cell, v),
        _ if v.is_empty() => true,
        _ if empty => false,
        // A number or a date compares with numbers or dates only, not with text.
        _ if parse_num(v).is_some() && parse_num(cell).is_none() => false,
        _ if parse_num(v).is_none() && date_key(v).is_some() && date_key(cell).is_none() => false,
        CmpOp::Gt => cmp_value(cell, v) == Ordering::Greater,
        CmpOp::Ge => cmp_value(cell, v) != Ordering::Less,
        CmpOp::Lt => cmp_value(cell, v) == Ordering::Less,
        CmpOp::Le => cmp_value(cell, v) != Ordering::Greater,
    }
}

/// The rows to show, in order: those matching the filter, sorted when asked. Over every column,
/// a condition matches when any cell meets it; `!=` and `!` (negations) when every cell does.
pub fn compute_view(t: &Table, spec: &Spec) -> Vec<u32> {
    let q = spec.query.trim().to_lowercase();
    let cond = parse_cond(&q);
    let w = t.cols();
    let mut v: Vec<u32> = (0..t.rows.len() as u32)
        .filter(|&r| {
            if q.is_empty() {
                return true;
            }
            let row = &t.rows[r as usize];
            match (cond.as_ref(), spec.col) {
                (Some((op, val)), Some(c)) => cell_meets(t.cell(r as usize, c), *op, val),
                (Some((op, val)), None) if matches!(op, CmpOp::Ne | CmpOp::Without) => (0..w).all(|c| cell_meets(t.cell(r as usize, c), *op, val)),
                (Some((op, val)), None) => (0..w).any(|c| cell_meets(t.cell(r as usize, c), *op, val)),
                (None, Some(c)) => row.get(c).is_some_and(|s| contains_ci(s, &q)),
                (None, None) => row.iter().any(|s| contains_ci(s, &q)),
            }
        })
        .collect();
    // The sort is stable: from the last key to the first, each keeps the order of those after it.
    for (c, desc) in spec.keys().into_iter().rev() {
        if c < t.cols() {
            sort_view(t, &mut v, c, desc);
        }
    }
    v
}

// ---------------------------------------------------------------------------------------------
// Column statistics

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum CellKind {
    #[default]
    Empty,
    Int,
    Float,
    Bool,
    Date,
    Text,
}

fn kind_label(k: CellKind) -> &'static str {
    match k {
        CellKind::Empty => t("Trống"),
        CellKind::Int => t("Số nguyên"),
        CellKind::Float => t("Số thực"),
        CellKind::Bool => t("Đúng/Sai"),
        CellKind::Date => t("Ngày giờ"),
        CellKind::Text => t("Văn bản"),
    }
}

fn is_int(s: &str) -> bool {
    let d = s.strip_prefix(['-', '+']).unwrap_or(s);
    !d.is_empty() && d.len() <= 18 && d.bytes().all(|c| c.is_ascii_digit())
}

/// true / false / yes / no, any case.
pub fn parse_bool(s: &str) -> Option<bool> {
    match s.trim().to_ascii_lowercase().as_str() {
        "true" | "yes" => Some(true),
        "false" | "no" => Some(false),
        _ => None,
    }
}

/// A date (YYYY-MM-DD, YYYY/MM/DD, DD/MM/YYYY, DD-MM-YYYY, DD.MM.YYYY) with an optional time,
/// as a sortable "YYYY-MM-DD[ time]" key.
pub fn date_key(s: &str) -> Option<String> {
    let s = s.trim();
    let (date, rest) = match s.find(['T', ' ']) {
        Some(i) => (&s[..i], s[i + 1..].trim()),
        None => (s, ""),
    };
    let sep = ['-', '/', '.'].into_iter().find(|c| date.contains(*c))?;
    let parts: Vec<&str> = date.split(sep).collect();
    if parts.len() != 3 || parts.iter().any(|p| p.is_empty() || p.len() > 4 || !p.bytes().all(|c| c.is_ascii_digit())) {
        return None;
    }
    let (y, m, d) = if parts[0].len() == 4 {
        (parts[0], parts[1], parts[2])
    } else if parts[2].len() == 4 {
        (parts[2], parts[1], parts[0])
    } else {
        return None;
    };
    if m.len() > 2 || d.len() > 2 {
        return None;
    }
    let (y, m, d): (u32, u32, u32) = (y.parse().ok()?, m.parse().ok()?, d.parse().ok()?);
    if !(1..=12).contains(&m) || !(1..=31).contains(&d) {
        return None;
    }
    if rest.is_empty() {
        return Some(format!("{y:04}-{m:02}-{d:02}"));
    }
    let rb = rest.as_bytes();
    if rb.len() < 4 || !rb[0].is_ascii_digit() || !rest.contains(':') || !rest.bytes().all(|c| c.is_ascii_digit() || b":.+-Z ".contains(&c)) {
        return None;
    }
    // 9:00 as 09:00, or it would come after 10:00.
    let zero = if rb[1] == b':' { "0" } else { "" };
    Some(format!("{y:04}-{m:02}-{d:02} {zero}{rest}"))
}

/// A run of digits too long for a 64-bit integer (card, order or tax numbers): kept as text, since
/// as a float it would lose its last digits in JSON and SQL.
fn is_long_digits(s: &str) -> bool {
    let d = s.strip_prefix(['-', '+']).unwrap_or(s);
    d.len() > 18 && d.bytes().all(|c| c.is_ascii_digit())
}

pub fn classify(s: &str) -> CellKind {
    let s = s.trim();
    if s.is_empty() {
        CellKind::Empty
    } else if is_int(s) {
        CellKind::Int
    } else if is_long_digits(s) {
        CellKind::Text
    } else if parse_num(s).is_some() {
        CellKind::Float
    } else if parse_bool(s).is_some() {
        CellKind::Bool
    } else if date_key(s).is_some() {
        CellKind::Date
    } else {
        CellKind::Text
    }
}

/// The kind of a column that holds values of kinds `a` and `b`.
pub fn merge_kind(a: CellKind, b: CellKind) -> CellKind {
    use CellKind::*;
    match (a, b) {
        (Empty, x) | (x, Empty) => x,
        (x, y) if x == y => x,
        (Int, Float) | (Float, Int) => Float,
        _ => Text,
    }
}

/// Each column's kind over `rows`, and whether its dates carry a time.
pub fn col_kinds(t: &Table, rows: &[u32]) -> Vec<(CellKind, bool)> {
    (0..t.cols())
        .map(|c| {
            let (mut k, mut time) = (CellKind::Empty, false);
            for &r in rows {
                let s = t.cell(r as usize, c);
                let ck = classify(s);
                if ck == CellKind::Date && !time {
                    time = date_key(s).is_some_and(|d| d.len() > 10);
                }
                k = merge_kind(k, ck);
                if k == CellKind::Text {
                    break;
                }
            }
            (k, time)
        })
        .collect()
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ColStats {
    pub kind: CellKind,
    pub filled: usize,
    pub empty: usize,
    pub distinct: usize,
    pub min: String,
    pub max: String,
    pub sum: Option<f64>,
    pub mean: Option<f64>,
    /// The most frequent filled values (as written) with their counts, most frequent first, at
    /// most `TOP_VALUES`; only values seen more than once.
    pub top: Vec<(String, usize)>,
}

/// How many frequent values the column statistics keep.
pub const TOP_VALUES: usize = 5;

/// Statistics of column `c` over `rows`. Min / max follow the column's kind: numbers by value,
/// dates by date, anything else as text (digit runs as numbers).
pub fn col_stats(t: &Table, rows: &[u32], c: usize) -> ColStats {
    let mut kind = CellKind::Empty;
    let (mut filled, mut empty) = (0usize, 0usize);
    let mut seen: HashMap<&str, usize> = HashMap::new();
    let (mut nmin, mut nmax): (Option<(f64, &str)>, Option<(f64, &str)>) = (None, None);
    let (mut dmin, mut dmax): (Option<(String, &str)>, Option<(String, &str)>) = (None, None);
    let (mut smin, mut smax): (Option<&str>, Option<&str>) = (None, None);
    let mut sum = 0.0f64;
    for &r in rows {
        let s = t.cell(r as usize, c);
        let tr = s.trim();
        if tr.is_empty() {
            empty += 1;
            continue;
        }
        filled += 1;
        *seen.entry(s).or_default() += 1;
        if smin.is_none_or(|m| natural_cmp(tr, m) == Ordering::Less) {
            smin = Some(tr);
        }
        if smax.is_none_or(|m| natural_cmp(tr, m) == Ordering::Greater) {
            smax = Some(tr);
        }
        if kind == CellKind::Text {
            continue;
        }
        let ck = classify(tr);
        kind = merge_kind(kind, ck);
        match ck {
            CellKind::Int | CellKind::Float => {
                if let Some(v) = parse_num(tr) {
                    sum += v;
                    if nmin.is_none_or(|m| v < m.0) {
                        nmin = Some((v, tr));
                    }
                    if nmax.is_none_or(|m| v > m.0) {
                        nmax = Some((v, tr));
                    }
                }
            }
            CellKind::Date => {
                if let Some(k) = date_key(tr) {
                    if dmin.as_ref().is_none_or(|m| k < m.0) {
                        dmin = Some((k.clone(), tr));
                    }
                    if dmax.as_ref().is_none_or(|m| k > m.0) {
                        dmax = Some((k, tr));
                    }
                }
            }
            _ => {}
        }
    }
    let numeric = matches!(kind, CellKind::Int | CellKind::Float);
    let mut top: Vec<(&str, usize)> = seen.iter().filter(|e| *e.1 > 1).map(|(k, v)| (*k, *v)).collect();
    let by_count = |a: &(&str, usize), b: &(&str, usize)| b.1.cmp(&a.1).then_with(|| natural_cmp(a.0, b.0));
    if top.len() > TOP_VALUES {
        top.select_nth_unstable_by(TOP_VALUES - 1, by_count);
        top.truncate(TOP_VALUES);
    }
    top.sort_by(by_count);
    let (min, max) = match kind {
        CellKind::Int | CellKind::Float => (nmin.map(|m| m.1), nmax.map(|m| m.1)),
        CellKind::Date => (dmin.as_ref().map(|m| m.1), dmax.as_ref().map(|m| m.1)),
        _ => (smin, smax),
    };
    ColStats {
        kind,
        filled,
        empty,
        distinct: seen.len(),
        min: min.unwrap_or("").to_string(),
        max: max.unwrap_or("").to_string(),
        sum: (numeric && filled > 0).then_some(sum),
        mean: (numeric && filled > 0).then(|| sum / filled as f64),
        top: top.into_iter().map(|(k, v)| (k.to_string(), v)).collect(),
    }
}

pub fn all_stats(t: &Table, rows: &[u32]) -> Vec<ColStats> {
    (0..t.cols()).map(|c| col_stats(t, rows, c)).collect()
}

// ---------------------------------------------------------------------------------------------
// Clean-up

/// Rows (ascending) that repeat an earlier row cell for cell; the first of each is kept.
pub fn duplicate_rows(t: &Table) -> Vec<usize> {
    let w = t.cols();
    let mut seen: HashSet<Vec<&str>> = HashSet::with_capacity(t.rows.len());
    (0..t.rows.len()).filter(|&r| !seen.insert((0..w).map(|c| t.cell(r, c)).collect())).collect()
}

/// Rows (ascending) whose cells are all empty or spaces.
pub fn blank_rows(t: &Table) -> Vec<usize> {
    (0..t.rows.len()).filter(|&r| (0..t.cols()).all(|c| t.cell(r, c).trim().is_empty())).collect()
}

/// Cells with spaces (or line breaks) at either end, with their trimmed value.
pub fn trim_changes(t: &Table) -> Vec<(usize, usize, String)> {
    let mut out = Vec::new();
    for r in 0..t.rows.len() {
        for c in 0..t.cols() {
            let s = t.cell(r, c);
            let tr = s.trim();
            if tr.len() != s.len() {
                out.push((r, c, tr.to_string()));
            }
        }
    }
    out
}

// ---------------------------------------------------------------------------------------------
// Conversions

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub enum Fmt {
    Csv,
    Json,
    Markdown,
    Sql,
    Html,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub enum JsonStyle {
    Pretty,
    Compact,
    Lines,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub enum Dialect {
    MySql,
    Postgres,
    Sqlite,
    SqlServer,
}

impl Dialect {
    fn label(self) -> &'static str {
        match self {
            Dialect::MySql => "MySQL",
            Dialect::Postgres => "PostgreSQL",
            Dialect::Sqlite => "SQLite",
            Dialect::SqlServer => "SQL Server",
        }
    }
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct OutOpts {
    pub fmt: Fmt,
    pub delim: u8,
    pub csv_header: bool,
    pub crlf: bool,
    pub bom: bool,
    pub json_style: JsonStyle,
    pub json_typed: bool,
    pub sql_table: String,
    pub dialect: Dialect,
    pub sql_batch: bool,
    pub sql_create: bool,
    pub sql_null: bool,
    pub only_view: bool,
}

impl Default for OutOpts {
    fn default() -> Self {
        OutOpts {
            fmt: Fmt::Json,
            delim: b',',
            csv_header: true,
            crlf: false,
            bom: false,
            json_style: JsonStyle::Pretty,
            json_typed: true,
            sql_table: "my_table".into(),
            dialect: Dialect::Postgres,
            sql_batch: true,
            sql_create: false,
            sql_null: true,
            only_view: true,
        }
    }
}

/// The file extension of an output.
pub fn out_ext(o: &OutOpts) -> &'static str {
    match o.fmt {
        Fmt::Csv if o.delim == b'\t' => "tsv",
        Fmt::Csv => "csv",
        Fmt::Json if o.json_style == JsonStyle::Lines => "jsonl",
        Fmt::Json => "json",
        Fmt::Markdown => "md",
        Fmt::Sql => "sql",
        Fmt::Html => "html",
    }
}

pub fn export(t: &Table, rows: &[u32], o: &OutOpts) -> String {
    match o.fmt {
        Fmt::Csv => to_csv(t, rows, o.delim, o.csv_header, o.crlf),
        Fmt::Json => to_json(t, rows, o.json_style, o.json_typed),
        Fmt::Markdown => to_markdown(t, rows),
        Fmt::Sql => to_sql(t, rows, o),
        Fmt::Html => to_html(t, rows),
    }
}

/// One CSV field: quoted when it holds the delimiter, a quote, a line break or edge spaces.
pub fn csv_field(s: &str, d: u8, out: &mut String) {
    let needs = s.bytes().any(|c| c == d || c == b'"' || c == b'\n' || c == b'\r') || s.starts_with(' ') || s.ends_with(' ');
    if !needs {
        out.push_str(s);
        return;
    }
    out.push('"');
    for ch in s.chars() {
        if ch == '"' {
            out.push('"');
        }
        out.push(ch);
    }
    out.push('"');
}

fn csv_line<'a>(cells: impl Iterator<Item = &'a str>, w: usize, d: u8, nl: &str, out: &mut String) {
    for (i, s) in cells.enumerate() {
        if i > 0 {
            out.push(d as char);
        }
        if w == 1 && s.is_empty() {
            // A lone empty field would read back as a blank line, which is skipped.
            out.push_str("\"\"");
        } else {
            csv_field(s, d, out);
        }
    }
    out.push_str(nl);
}

pub fn to_csv(t: &Table, rows: &[u32], d: u8, header: bool, crlf: bool) -> String {
    let nl = if crlf { "\r\n" } else { "\n" };
    let w = t.cols();
    let mut out = String::with_capacity(rows.len() * w * 8 + 64);
    if w == 0 {
        return out;
    }
    if header {
        csv_line(t.headers.iter().map(String::as_str), w, d, nl, &mut out);
    }
    for &r in rows {
        csv_line((0..w).map(|c| t.cell(r as usize, c)), w, d, nl, &mut out);
    }
    out
}

pub fn json_str_into(s: &str, out: &mut String) {
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

/// Whether `s` is a JSON number literal as is (so "007", "+5" and ".5" are not).
pub fn is_json_number(s: &str) -> bool {
    let b = s.as_bytes();
    let digit = |i: usize| b.get(i).is_some_and(|c| c.is_ascii_digit());
    let mut i = 0;
    if b.first() == Some(&b'-') {
        i += 1;
    }
    match b.get(i) {
        Some(b'0') => i += 1,
        Some(c) if c.is_ascii_digit() => {
            while digit(i) {
                i += 1;
            }
        }
        _ => return false,
    }
    if b.get(i) == Some(&b'.') {
        i += 1;
        let st = i;
        while digit(i) {
            i += 1;
        }
        if i == st {
            return false;
        }
    }
    if matches!(b.get(i), Some(b'e' | b'E')) {
        i += 1;
        if matches!(b.get(i), Some(b'+' | b'-')) {
            i += 1;
        }
        let st = i;
        while digit(i) {
            i += 1;
        }
        if i == st {
            return false;
        }
    }
    i == b.len()
}

fn json_value(s: &str, kind: CellKind, typed: bool, out: &mut String) {
    if typed {
        let tr = s.trim();
        if tr.is_empty() {
            out.push_str("null");
            return;
        }
        match kind {
            CellKind::Int | CellKind::Float if is_json_number(tr) => {
                out.push_str(tr);
                return;
            }
            CellKind::Bool => {
                if let Some(b) = parse_bool(tr) {
                    out.push_str(if b { "true" } else { "false" });
                    return;
                }
            }
            _ => {}
        }
    }
    json_str_into(s, out);
}

/// An array of objects keyed by the (made unique) headers. `typed` writes numbers, booleans and
/// null for columns that hold only those (and empty cells); otherwise every value is a string.
pub fn to_json(t: &Table, rows: &[u32], style: JsonStyle, typed: bool) -> String {
    let w = t.cols();
    if rows.is_empty() {
        return if style == JsonStyle::Lines { String::new() } else { "[]\n".into() };
    }
    let names: Vec<String> = unique_names(&t.headers)
        .iter()
        .map(|n| {
            let mut s = String::new();
            json_str_into(n, &mut s);
            s
        })
        .collect();
    let kinds: Vec<CellKind> = if typed { col_kinds(t, rows).into_iter().map(|k| k.0).collect() } else { vec![CellKind::Text; w] };
    let mut out = String::with_capacity(rows.len() * (w * 16 + 8));
    if style != JsonStyle::Lines {
        out.push_str("[\n");
    }
    for (i, &r) in rows.iter().enumerate() {
        if i > 0 {
            out.push_str(if style == JsonStyle::Lines { "\n" } else { ",\n" });
        }
        let r = r as usize;
        if style == JsonStyle::Pretty && w > 0 {
            out.push_str("  {\n");
            for c in 0..w {
                if c > 0 {
                    out.push_str(",\n");
                }
                out.push_str("    ");
                out.push_str(&names[c]);
                out.push_str(": ");
                json_value(t.cell(r, c), kinds[c], typed, &mut out);
            }
            out.push_str("\n  }");
        } else {
            if style == JsonStyle::Pretty {
                out.push_str("  ");
            }
            out.push('{');
            for c in 0..w {
                if c > 0 {
                    out.push(',');
                }
                out.push_str(&names[c]);
                out.push(':');
                json_value(t.cell(r, c), kinds[c], typed, &mut out);
            }
            out.push('}');
        }
    }
    out.push_str(if style == JsonStyle::Lines { "\n" } else { "\n]\n" });
    out
}

fn md_cell(s: &str) -> String {
    s.replace('|', "\\|").replace("\r\n", "<br>").replace(['\n', '\r'], "<br>")
}

/// A GitHub table: pipes escaped, line breaks as <br>, number columns right-aligned, columns
/// padded to their width (measured on the first 1000 rows, at most 40 chars).
pub fn to_markdown(t: &Table, rows: &[u32]) -> String {
    let w = t.cols();
    if w == 0 {
        return String::new();
    }
    let right: Vec<bool> = col_kinds(t, rows).iter().map(|k| matches!(k.0, CellKind::Int | CellKind::Float)).collect();
    let head: Vec<String> = t.headers.iter().map(|h| md_cell(h)).collect();
    let mut widths: Vec<usize> = head.iter().map(|h| h.chars().count()).collect();
    for &r in rows.iter().take(1000) {
        for (c, wd) in widths.iter_mut().enumerate() {
            *wd = (*wd).max(md_cell(t.cell(r as usize, c)).chars().count());
        }
    }
    for wd in widths.iter_mut() {
        *wd = (*wd).clamp(3, 40);
    }
    let pad = |s: &str, c: usize, out: &mut String| {
        let n = s.chars().count();
        let fill = widths[c].saturating_sub(n);
        if right[c] {
            out.extend(std::iter::repeat_n(' ', fill));
            out.push_str(s);
        } else {
            out.push_str(s);
            out.extend(std::iter::repeat_n(' ', fill));
        }
    };
    let mut out = String::with_capacity(rows.len() * w * 12 + 64);
    out.push('|');
    for (c, h) in head.iter().enumerate() {
        out.push(' ');
        pad(h, c, &mut out);
        out.push_str(" |");
    }
    out.push_str("\n|");
    for c in 0..w {
        out.push(' ');
        if right[c] {
            out.extend(std::iter::repeat_n('-', widths[c] - 1));
            out.push(':');
        } else {
            out.extend(std::iter::repeat_n('-', widths[c]));
        }
        out.push_str(" |");
    }
    out.push('\n');
    for &r in rows {
        out.push('|');
        for c in 0..w {
            out.push(' ');
            pad(&md_cell(t.cell(r as usize, c)), c, &mut out);
            out.push_str(" |");
        }
        out.push('\n');
    }
    out
}

fn html_esc(s: &str, out: &mut String) {
    let mut chars = s.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\r' => {
                if chars.peek() != Some(&'\n') {
                    out.push_str("<br>");
                }
            }
            '\n' => out.push_str("<br>"),
            c => out.push(c),
        }
    }
}

pub fn to_html(t: &Table, rows: &[u32]) -> String {
    let w = t.cols();
    let mut out = String::with_capacity(rows.len() * w * 20 + 128);
    out.push_str("<table>\n  <thead>\n    <tr>");
    for h in &t.headers {
        out.push_str("<th>");
        html_esc(h, &mut out);
        out.push_str("</th>");
    }
    out.push_str("</tr>\n  </thead>\n  <tbody>\n");
    for &r in rows {
        out.push_str("    <tr>");
        for c in 0..w {
            out.push_str("<td>");
            html_esc(t.cell(r as usize, c), &mut out);
            out.push_str("</td>");
        }
        out.push_str("</tr>\n");
    }
    out.push_str("  </tbody>\n</table>\n");
    out
}

pub fn quote_ident(name: &str, d: Dialect) -> String {
    match d {
        Dialect::MySql => format!("`{}`", name.replace('`', "``")),
        Dialect::SqlServer => format!("[{}]", name.replace(']', "]]")),
        Dialect::Postgres | Dialect::Sqlite => format!("\"{}\"", name.replace('"', "\"\"")),
    }
}

/// A table name, schema-qualified when it has dots ("sales.orders"); "my_table" when blank.
pub fn table_ident(name: &str, d: Dialect) -> String {
    let n = name.trim();
    let n = if n.is_empty() { "my_table" } else { n };
    n.split('.').map(|p| quote_ident(p.trim(), d)).collect::<Vec<_>>().join(".")
}

fn sql_str(s: &str, d: Dialect, out: &mut String) {
    if d == Dialect::SqlServer && !s.is_ascii() {
        out.push('N');
    }
    out.push('\'');
    for ch in s.chars() {
        match ch {
            '\'' => out.push_str("''"),
            '\\' if d == Dialect::MySql => out.push_str("\\\\"),
            c => out.push(c),
        }
    }
    out.push('\'');
}

fn sql_value(s: &str, kind: CellKind, d: Dialect, null_empty: bool, out: &mut String) {
    let tr = s.trim();
    if tr.is_empty() && null_empty {
        out.push_str("NULL");
        return;
    }
    match kind {
        CellKind::Int | CellKind::Float if is_json_number(tr) => out.push_str(tr),
        CellKind::Bool => match (parse_bool(tr), d) {
            (Some(b), Dialect::Sqlite | Dialect::SqlServer) => out.push_str(if b { "1" } else { "0" }),
            (Some(b), _) => out.push_str(if b { "TRUE" } else { "FALSE" }),
            (None, _) => sql_str(s, d, out),
        },
        CellKind::Date => match date_key(tr) {
            Some(k) => sql_str(&k, d, out),
            None => sql_str(s, d, out),
        },
        _ => sql_str(s, d, out),
    }
}

fn sql_type(kind: CellKind, time: bool, d: Dialect) -> &'static str {
    use Dialect::*;
    match (kind, d) {
        (CellKind::Int, Sqlite) => "INTEGER",
        (CellKind::Int, _) => "BIGINT",
        (CellKind::Float, MySql) => "DOUBLE",
        (CellKind::Float, Postgres) => "DOUBLE PRECISION",
        (CellKind::Float, Sqlite) => "REAL",
        (CellKind::Float, SqlServer) => "FLOAT",
        (CellKind::Bool, Sqlite) => "INTEGER",
        (CellKind::Bool, SqlServer) => "BIT",
        (CellKind::Bool, _) => "BOOLEAN",
        (CellKind::Date, Sqlite) => "TEXT",
        (CellKind::Date, MySql) if time => "DATETIME",
        (CellKind::Date, Postgres) if time => "TIMESTAMP",
        (CellKind::Date, SqlServer) if time => "DATETIME2",
        (CellKind::Date, _) => "DATE",
        (_, SqlServer) => "NVARCHAR(MAX)",
        _ => "TEXT",
    }
}

/// INSERT statements (batched by `SQL_BATCH` rows, or one per row), with an optional CREATE
/// TABLE whose column types come from the values. Numbers stay bare only when they are plain
/// number literals ("007" stays a string); dates are written as YYYY-MM-DD.
pub fn to_sql(t: &Table, rows: &[u32], o: &OutOpts) -> String {
    let w = t.cols();
    let d = o.dialect;
    let mut out = String::new();
    if w == 0 {
        return out;
    }
    let names: Vec<String> = unique_names(&t.headers).iter().map(|n| quote_ident(n, d)).collect();
    let tbl = table_ident(&o.sql_table, d);
    let mut kinds = col_kinds(t, rows);
    for (c, k) in kinds.iter_mut().enumerate() {
        // Codes and phone numbers ("0901234567") are text: a number column would drop the zero. So
        // are whole numbers too long for a float, in a column with decimals.
        let code = |s: &str| !s.is_empty() && (!is_json_number(s) || (k.0 == CellKind::Float && whole(s).is_some_and(|w| w.1.len() >= EXACT_DIGITS)));
        if matches!(k.0, CellKind::Int | CellKind::Float) && rows.iter().any(|&r| code(t.cell(r as usize, c).trim())) {
            k.0 = CellKind::Text;
        }
    }
    if o.sql_create {
        let _ = writeln!(out, "CREATE TABLE {tbl} (");
        for (c, n) in names.iter().enumerate() {
            let _ = write!(out, "  {n} {}", sql_type(kinds[c].0, kinds[c].1, d));
            out.push_str(if c + 1 < w { ",\n" } else { "\n" });
        }
        out.push_str(");\n\n");
    }
    let cols = names.join(", ");
    out.reserve(rows.len() * (w * 12 + 8));
    let row_values = |r: usize, out: &mut String| {
        out.push('(');
        for c in 0..w {
            if c > 0 {
                out.push_str(", ");
            }
            sql_value(t.cell(r, c), kinds[c].0, d, o.sql_null, out);
        }
        out.push(')');
    };
    if o.sql_batch {
        for chunk in rows.chunks(SQL_BATCH) {
            let _ = writeln!(out, "INSERT INTO {tbl} ({cols}) VALUES");
            for (i, &r) in chunk.iter().enumerate() {
                out.push_str(if i > 0 { ",\n  " } else { "  " });
                row_values(r as usize, &mut out);
            }
            out.push_str(";\n");
        }
    } else {
        for &r in rows {
            let _ = write!(out, "INSERT INTO {tbl} ({cols}) VALUES ");
            row_values(r as usize, &mut out);
            out.push_str(";\n");
        }
    }
    out
}

/// Values as a list for `WHERE x IN (…)`: trimmed, empty ones skipped, each value once (first
/// seen first). Bare numbers when every value is a plain number literal, else quoted strings.
/// Returns the list and how many values it holds.
pub fn sql_in_list<'a>(vals: impl IntoIterator<Item = &'a str>, d: Dialect) -> (String, usize) {
    let mut seen: HashSet<&str> = HashSet::new();
    let uniq: Vec<&str> = vals.into_iter().map(str::trim).filter(|s| !s.is_empty() && seen.insert(s)).collect();
    let bare = uniq.iter().all(|s| is_json_number(s) && !is_long_digits(s));
    let mut out = String::with_capacity(uniq.len() * 8 + 2);
    out.push('(');
    for (i, s) in uniq.iter().enumerate() {
        if i > 0 {
            out.push_str(", ");
        }
        if bare {
            out.push_str(s);
        } else {
            sql_str(s, d, &mut out);
        }
    }
    out.push(')');
    (out, uniq.len())
}

// ---------------------------------------------------------------------------------------------
// Small helpers

pub fn delim_label(d: u8) -> &'static str {
    match d {
        b'\t' => "Tab",
        b';' => ";",
        b'|' => "|",
        _ => ",",
    }
}

fn fmt_size(n: u64) -> String {
    const U: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut v = n as f64;
    let mut u = 0;
    while v >= 1024.0 && u < U.len() - 1 {
        v /= 1024.0;
        u += 1;
    }
    if u == 0 { format!("{n} B") } else { format!("{v:.1} {}", U[u]) }
}

/// 1234567 → "1,234,567".
pub fn fmt_count(n: usize) -> String {
    let s = n.to_string();
    let mut out = String::with_capacity(s.len() + s.len() / 3);
    for (i, ch) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

/// A statistic as text: whole numbers without decimals, others with up to 4.
pub fn fmt_num(v: f64) -> String {
    if v == 0.0 {
        // -0.0 too.
        "0".into()
    } else if v.abs() >= 1e15 {
        // A sum like 1e300 would print 301 digits and push the status bar off screen.
        format!("{v:e}")
    } else if v.fract() == 0.0 {
        format!("{v:.0}")
    } else if v.abs() < 1e-4 {
        // 0.00001 would round to "0".
        format!("{v:.3e}")
    } else {
        let s = format!("{v:.4}");
        s.trim_end_matches('0').trim_end_matches('.').to_string()
    }
}

/// A cell as drawn: first `MAX_CELL_DRAW` chars, line breaks as ↵ and tabs as spaces.
fn cell_text(s: &str) -> Cow<'_, str> {
    if s.len() <= MAX_CELL_DRAW && !s.contains(['\n', '\r', '\t']) {
        return Cow::Borrowed(s);
    }
    Cow::Owned(
        s.chars()
            .filter(|c| *c != '\r')
            .take(MAX_CELL_DRAW)
            .map(|c| match c {
                '\n' => '↵',
                '\t' => ' ',
                c => c,
            })
            .collect(),
    )
}

fn short(s: &str, n: usize) -> String {
    if s.chars().count() <= n { s.to_string() } else { format!("{}…", s.chars().take(n).collect::<String>()) }
}

/// `short` on one line (↵ for a line break): for names and values shown in a row of widgets, which
/// a header with a line break would make two lines tall.
fn short_line(s: &str, n: usize) -> String {
    short(&cell_text(s), n)
}

/// A menu label "Name  (Key)" as its name and its shortcut ("" without one).
fn split_key(label: &str) -> (&str, &str) {
    label.rsplit_once("  (").and_then(|(n, k)| Some((n, k.strip_suffix(')')?))).unwrap_or((label, ""))
}

/// `s` on one line at most `w` wide, ending in "…" when cut (a value cut without it, say 19999 of
/// 199990, reads as another value); and whether it was.
fn fit_line(painter: &egui::Painter, s: &str, font: &FontId, color: Color32, w: f32) -> (Arc<egui::Galley>, bool) {
    let g = painter.layout_no_wrap(s.to_string(), font.clone(), color);
    if g.size().x <= w + 0.5 {
        return (g, false);
    }
    let mut job = egui::text::LayoutJob::simple(s.to_string(), font.clone(), color, w.max(1.0));
    job.wrap.max_rows = 1;
    job.wrap.break_anywhere = true;
    job.wrap.overflow_character = Some('…');
    (painter.layout_job(job), true)
}

/// Whether some line of `text` is so long that it is better wrapped: one endless row of glyphs is
/// slow to draw.
fn has_huge_line(text: &str) -> bool {
    text.split('\n').any(|l| l.len() > 20_000)
}

/// The text box of the source and convert tabs, filling what is left of the pane. Its lines are
/// not wrapped: rows of a table folded over two or three lines cannot be read.
fn code_box(ui: &mut egui::Ui, p: &Palette, id: &str, text: &mut dyn egui::TextBuffer, hint: &str) {
    let size = ui.available_size();
    let (wrap_it, fg) = (has_huge_line(text.as_str()), p.fg);
    let mut layouter = |ui: &egui::Ui, buf: &dyn egui::TextBuffer, wrap: f32| {
        let job = egui::text::LayoutJob::simple(buf.as_str().to_string(), FontId::monospace(12.5), fg, if wrap_it { wrap } else { f32::INFINITY });
        ui.fonts_mut(|f| f.layout_job(job))
    };
    egui::Frame::new().fill(p.bg).stroke(Stroke::new(1.0, p.border)).corner_radius(8).show(ui, |ui| {
        let sa = if wrap_it { egui::ScrollArea::vertical() } else { egui::ScrollArea::both() };
        sa.id_salt(id).auto_shrink(false).max_height(size.y - 2.0).show(ui, |ui| {
            ui.add(
                egui::TextEdit::multiline(text)
                    .font(FontId::monospace(12.5))
                    .code_editor()
                    .frame(egui::Frame::NONE.inner_margin(egui::Margin::symmetric(10, 8)))
                    .desired_width(f32::INFINITY)
                    .min_size(Vec2::new(size.x - 4.0, size.y - 6.0))
                    .hint_text(hint)
                    .layouter(&mut layouter),
            );
        });
    });
}

/// The width of `s` in the 13 px UI font, and of a `kit::btn` with an icon and that label.
fn text_w(ui: &egui::Ui, s: &str) -> f32 {
    ui.fonts_mut(|f| f.layout_no_wrap(s.to_string(), FontId::proportional(13.0), Color32::WHITE).size().x)
}
fn btn_w(ui: &egui::Ui, label: &str) -> f32 {
    if label.is_empty() { CTRL_H } else { text_w(ui, label) + 46.0 }
}

/// The width of a row of widgets this wide, `gap` apart.
fn row_w(widths: &[f32], gap: f32) -> f32 {
    widths.iter().sum::<f32>() + gap * widths.len().saturating_sub(1) as f32
}

/// Ends the line of a wrapping bar; the next one is `CTRL_H` tall, so a label or a check box that
/// comes first in it is centred with the taller controls after it.
fn new_line(ui: &mut egui::Ui) {
    ui.end_row();
    ui.set_row_height(CTRL_H);
}

/// Before a group `need` px wide in a wrapping bar: a separator, or a new line when the group does
/// not fit after it (a group split anywhere left separators dangling at the line ends).
fn sep_or_line(ui: &mut egui::Ui, p: &Palette, need: f32) {
    if ui.available_size_before_wrap().x >= 13.0 + ui.spacing().item_spacing.x + need {
        kit::tb_sep(ui, p);
    } else {
        new_line(ui);
    }
}

/// Where column `c` ends up when column `from` moves to `to`.
pub fn moved_col(c: usize, from: usize, to: usize) -> usize {
    if c == from {
        to
    } else if from < c && c <= to {
        c - 1
    } else if to <= c && c < from {
        c + 1
    } else {
        c
    }
}

/// Which of a line's items (rank, width) to keep so they fit in `room`, `gap` apart: the highest
/// ranks go first (the last one on a tie); rank 0 always stays.
pub fn fit_items(items: &[(u8, f32)], room: f32, gap: f32) -> Vec<bool> {
    let mut keep = vec![true; items.len()];
    loop {
        let used: f32 = items.iter().zip(&keep).filter(|(_, k)| **k).map(|(i, _)| i.1 + gap).sum::<f32>() - gap;
        if used <= room {
            return keep;
        }
        match (0..items.len()).filter(|&i| keep[i] && items[i].0 > 0).max_by_key(|&i| items[i].0) {
            Some(i) => keep[i] = false,
            None => return keep,
        }
    }
}

/// Clipboard text as cells: one line without a Tab is one value as it is (its commas do not split
/// it); more is a block of lines and Tabs, blank lines and blank cells at its end included. Commas
/// never split: "1,5" copied from one column would land in two.
pub fn paste_records(s: &str) -> Vec<Vec<String>> {
    let one = s.strip_suffix('\n').map_or(s, |x| x.strip_suffix('\r').unwrap_or(x));
    if !one.contains(['\n', '\t']) {
        return vec![vec![one.to_string()]];
    }
    parse_records_opt(s, b'\t', true)
}

/// The delimiter chosen by hand, unless it never occurs in the first records: a choice kept from an
/// earlier file would read this one as a single column, so it is guessed instead (None).
pub fn usable_delim(text: &str, forced: Option<u8>) -> Option<u8> {
    let b = text.as_bytes();
    let b = &b[..b.len().min(64 * 1024)];
    forced.filter(|&d| count_per_record(b, d, 50).iter().any(|&n| n > 0))
}

/// Size and time of a file, to notice that another program wrote it.
type Stamp = (Option<std::time::SystemTime>, u64);

fn stamp(path: &Path) -> Option<Stamp> {
    std::fs::metadata(path).ok().map(|m| (m.modified().ok(), m.len()))
}

/// Column widths guessed from the header and some 900 rows: the first and last ones and an even
/// sample (names numbered 1 to 200000 are longest at the end).
fn auto_widths(t: &Table) -> Vec<f32> {
    let n = t.rows.len();
    let rows: Vec<usize> = if n <= 900 { (0..n).collect() } else { (0..300).chain((300..n - 300).step_by(n / 300)).chain(n - 300..n).collect() };
    (0..t.cols())
        .map(|c| {
            let mut m = t.headers[c].chars().count() as f32 * 7.8 + 36.0;
            for &r in &rows {
                if let Some(s) = t.rows[r].get(c) {
                    m = m.max(s.chars().take(60).count() as f32 * 7.2 + 18.0);
                }
            }
            m.clamp(56.0, 360.0)
        })
        .collect()
}

/// The delimiter to save with: Tab for a .tsv / .tab file, a comma for a .csv file that was
/// tab-separated, otherwise the table's own.
pub fn save_delim(path: &Path, cur: u8) -> u8 {
    let ext = path.extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
    match ext.as_str() {
        "tsv" | "tab" => b'\t',
        "csv" if cur == b'\t' => b',',
        _ => cur,
    }
}

/// Whether saving writes a header row: with "first row is header" on, or when a column has a
/// name the user gave it (a made-up colN is not written, a renamed column would be lost).
pub fn writes_header(header: bool, headers: &[String]) -> bool {
    header || headers.iter().any(|h| !h.strip_prefix("col").is_some_and(|d| !d.is_empty() && d.bytes().all(|c| c.is_ascii_digit())))
}

fn push_recent(list: &mut Vec<String>, path: &str) {
    list.retain(|p| !p.eq_ignore_ascii_case(path));
    list.insert(0, path.to_string());
    list.truncate(MAX_RECENT);
}

fn file_name(path: &str) -> String {
    Path::new(path).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| path.to_string())
}

fn grid_id() -> egui::Id {
    egui::Id::NULL.with("tbt-grid")
}
fn filter_id() -> egui::Id {
    egui::Id::NULL.with("tbt-filter")
}
fn edit_id() -> egui::Id {
    egui::Id::NULL.with("tbt-edit")
}

/// A header cell as the file has it and the column name made from it (trimmed, colN when blank).
type RawHead = Option<(String, String)>;

fn raw_heads(cells: Vec<String>, names: &[String]) -> Vec<RawHead> {
    let mut cells = cells.into_iter();
    names.iter().map(|n| Some((cells.next().unwrap_or_default(), n.clone()))).collect()
}

/// The header line to write back: the file's own cell for a column that still has the name made
/// from it, so a blank or padded cell stays as it was; else the column's name.
fn head_cells(names: &[String], raw: &[RawHead]) -> Vec<String> {
    names.iter().enumerate().map(|(i, n)| match raw.get(i) {
        Some(Some((cell, name))) if name == n => cell.clone(),
        _ => n.clone(),
    }).collect()
}

/// Runs `f` on a worker thread; its result arrives on the receiver (and wakes the UI).
fn spawn<T: Send + 'static>(ctx: &egui::Context, name: &str, f: impl FnOnce() -> T + Send + 'static) -> Receiver<T> {
    let (tx, rx) = channel();
    let ctx = ctx.clone();
    let _ = std::thread::Builder::new().name(name.to_string()).spawn(move || {
        let v = f();
        let _ = tx.send(v);
        ctx.request_repaint();
    });
    rx
}

// ---------------------------------------------------------------------------------------------
// Saved settings

#[derive(Clone, PartialEq, Eq, Copy, Debug, Serialize, Deserialize)]
pub enum InDelim {
    Auto,
    Comma,
    Semi,
    Tab,
    Pipe,
}

impl InDelim {
    pub fn byte(self) -> Option<u8> {
        match self {
            InDelim::Auto => None,
            InDelim::Comma => Some(b','),
            InDelim::Semi => Some(b';'),
            InDelim::Tab => Some(b'\t'),
            InDelim::Pipe => Some(b'|'),
        }
    }
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
#[serde(default)]
struct Saved {
    out: OutOpts,
    header: bool,
    in_delim: InDelim,
    recent: Vec<String>,
}

impl Default for Saved {
    fn default() -> Self {
        Saved { out: OutOpts::default(), header: true, in_delim: InDelim::Auto, recent: Vec::new() }
    }
}

fn saved_path() -> PathBuf {
    devsuite_server::default_data_dir().join("native-tb-table.json")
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

// ---------------------------------------------------------------------------------------------
// Page state

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Tab {
    Grid,
    Source,
    Stats,
    Export,
}

/// A change as kept on the undo (and redo) stack: applying it takes the change back, and
/// `State::apply` returns the op that takes that back in turn.
#[derive(Debug)]
enum Op {
    Cell { r: usize, c: usize, old: String },
    Cells(Vec<(usize, usize, String)>),
    Header { c: usize, old: String },
    /// Rows put in at these indices (ascending).
    InsRows(Vec<usize>),
    /// Rows taken out: index, view position and data (ascending by index).
    DelRows(Vec<(usize, Option<usize>, Vec<String>)>),
    InsCol { at: usize },
    DelCol { at: usize, header: String, raw: RawHead, data: Vec<String>, width: f32 },
    /// A column moved from one place to another.
    MoveCol { from: usize, to: usize },
    /// Several ops done in this order as one step.
    Batch(Vec<Op>),
}

/// An action waiting for the confirmation dialog (or run at once when nothing would be lost).
enum Pending {
    Open(PathBuf),
    Text(Arc<String>, String),
    Sample,
    Blank,
    Reparse,
    Clear,
    /// Column and how many of its cells hold data.
    DelCol(usize, usize),
    /// Save over the file though another program changed it since it was read.
    Overwrite,
    /// Save over the file though some of its bytes could not be read.
    Lossy,
    /// Take the first row as headers though that drops the names given to the columns.
    HeaderOn,
}

/// A table written to a file: where, the text, its delimiter, and the data revision it was
/// taken at.
struct SaveDone {
    path: PathBuf,
    text: Arc<String>,
    delim: u8,
    rev: u64,
    stamp: Option<Stamp>,
}

struct SaveJob {
    gen: u64,
    rx: Receiver<Result<SaveDone, String>>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Edit {
    Cell(usize, usize),
    Header(usize),
}

/// Clean-ups of the whole table.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Clean {
    Trim,
    Blank,
    Dupes,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Menu {
    Cell(usize, usize),
    Head(usize),
}

/// What the grid asks for, applied after it is drawn.
enum Act {
    Commit(i32, i32),
    Cancel,
    EditCell,
    EditHeader(usize),
    Sort(usize, Option<bool>),
    /// Sort by this column too, after the ones already chosen.
    SortAdd(usize),
    Fit(usize),
    CopyCell(usize, usize),
    CopyRow(usize),
    CopyCol(usize),
    /// The column's shown values as an SQL `IN (…)` list.
    CopyIn(usize),
    /// Column, value, and whether to keep the rows without it.
    FilterBy(usize, String, bool),
    InsRow(bool),
    DupRow,
    DelRow,
    InsCol(usize),
    DelCol(usize),
    /// Column and where it goes.
    MoveCol(usize, usize),
    SelCol(usize),
    Goto,
    ClearCell,
    CopySel,
    CopyHead,
    Paste,
    FillDown,
}

/// What the file buttons (or their menu) ask for.
enum FileCmd {
    Pick,
    Open(String),
    ClearRecent,
    Paste,
    Save(bool),
    Close,
}

struct Loaded {
    table: Table,
    delim: u8,
    raw: Arc<String>,
    name: String,
    path: Option<PathBuf>,
    ms: u128,
    /// The file began with a UTF-8 BOM / used CRLF line breaks (kept when saving back).
    bom: bool,
    crlf: bool,
    /// The encoding the bytes were read with ("" for typed or pasted text).
    enc: &'static str,
    /// Some bytes could not be read (`loses_bytes`); the bytes were valid UTF-8, whatever they
    /// were read as.
    lossy: bool,
    utf8: bool,
    /// The first record as the file has it, when the headers were made from it.
    head: Option<Vec<String>>,
    /// The file as it was when read.
    stamp: Option<Stamp>,
}

struct ViewJob {
    spec: Spec,
    srev: u64,
    rx: Receiver<Vec<u32>>,
}

struct StatsJob {
    key: (u64, u64),
    rx: Receiver<Vec<ColStats>>,
}

#[derive(Clone, PartialEq, Debug)]
struct OutKey {
    opts: OutOpts,
    rev: u64,
    vrev: u64,
}

struct OutJob {
    key: OutKey,
    rx: Receiver<(String, usize)>,
}

struct Output {
    key: OutKey,
    text: Arc<String>,
    lines: usize,
}

pub struct State {
    table: Arc<Table>,
    /// Row indices shown, in order (filtered and sorted).
    view: Arc<Vec<u32>>,
    stats: Vec<ColStats>,
    stats_key: Option<(u64, u64)>,
    /// Bumps on every change of the data; `srev` when row indices shift; `vrev` when the view changes.
    rev: u64,
    srev: u64,
    vrev: u64,
    /// Bumps each time a new table is put in (a save that ends after that leaves it alone).
    gen: u64,
    /// The filter and sort asked for, the ones the view reflects, and when the ask last changed.
    spec: Spec,
    applied: Option<Spec>,
    spec_at: f64,
    load_job: Option<Receiver<Result<Loaded, (Option<PathBuf>, String)>>>,
    view_job: Option<ViewJob>,
    stats_job: Option<StatsJob>,
    out_job: Option<OutJob>,
    out: Option<Output>,
    name: String,
    path: Option<PathBuf>,
    raw: Option<Arc<String>>,
    delim: u8,
    parse_ms: u128,
    in_delim: InDelim,
    /// How to read the open file (or, with none open, the next one). Picked for one file: never
    /// kept for others, which it could garble without a word.
    in_enc: InEnc,
    /// Some bytes of the open file could not be read and show as U+FFFD.
    lossy: bool,
    /// Per column: the header cell as the file has it and the name made from it (see `head_cells`).
    raw_head: Vec<RawHead>,
    /// The encoding the loaded file was read with ("" for typed or pasted text).
    enc: &'static str,
    header: bool,
    src: String,
    src_err: Option<String>,
    tab: Tab,
    widths: Vec<f32>,
    /// Selected cell (the cursor): data row and column.
    sel: Option<(usize, usize)>,
    /// The other corner of a block selection (Shift+arrows, Shift+click, drag, Ctrl+A).
    anchor: Option<(usize, usize)>,
    edit: Option<Edit>,
    edit_buf: String,
    edit_focus: bool,
    menu: Option<Menu>,
    undo: Vec<Op>,
    redo: Vec<Op>,
    save_job: Option<SaveJob>,
    /// The loaded file had a BOM / CRLF line breaks.
    src_bom: bool,
    src_crlf: bool,
    /// Find and replace: shown, and the replacement text (the filter text is what is found).
    show_replace: bool,
    replace_with: String,
    /// The block summary in the status bar, for (rev, vrev, sel, anchor).
    sum_cache: Option<((u64, u64, Option<(usize, usize)>, Option<(usize, usize)>), Option<Summary>)>,
    /// A mouse drag is selecting a block.
    drag_sel: bool,
    /// That drag began on the row numbers: it selects whole rows.
    drag_rows: bool,
    dirty: bool,
    /// Undo depth at the last load or save (usize::MAX: unknown).
    clean_len: usize,
    reveal: bool,
    pending: Option<Pending>,
    /// When it was asked: the Enter that pressed the button must not confirm it in the same frame.
    pending_at: f64,
    /// The open file as last read or written.
    stamp: Option<Stamp>,
    /// The "go to row" box: its text, and what is wrong with it.
    goto: Option<(String, Option<String>)>,
    goto_focus: bool,
    /// The one cell copied last, when its text would paste back as several.
    copied: Option<String>,
    /// A paste asked for by a button (when, and whether into the cells rather than as a new table).
    paste_wait: Option<(f64, bool)>,
    opts: OutOpts,
    recent: Vec<String>,
    saved: Saved,
}

impl Default for State {
    fn default() -> Self {
        State::with_saved(load_saved())
    }
}

impl State {
    /// The table changed here and not saved, also a cell still being typed in: closing DevSuite
    /// would lose that.
    pub fn unsaved(&self) -> Option<String> {
        let typing = match self.edit {
            Some(Edit::Cell(r, c)) => r < self.table.rows.len() && c < self.table.cols() && self.table.cell(r, c) != self.edit_buf,
            Some(Edit::Header(c)) => c < self.table.cols() && !self.edit_buf.trim().is_empty() && self.table.headers[c] != self.edit_buf.trim(),
            None => false,
        };
        (self.dirty || typing).then(|| if self.name.is_empty() { t("(không tên)").to_string() } else { self.name.clone() })
    }

    fn with_saved(s: Saved) -> State {
        State {
            table: Arc::new(Table::default()),
            view: Arc::new(Vec::new()),
            stats: Vec::new(),
            stats_key: None,
            rev: 0,
            srev: 0,
            vrev: 0,
            gen: 0,
            spec: Spec::default(),
            applied: Some(Spec::default()),
            spec_at: 0.0,
            load_job: None,
            view_job: None,
            stats_job: None,
            out_job: None,
            out: None,
            name: String::new(),
            path: None,
            raw: None,
            delim: b',',
            parse_ms: 0,
            in_delim: s.in_delim,
            in_enc: InEnc::Auto,
            enc: "",
            lossy: false,
            raw_head: Vec::new(),
            header: s.header,
            src: String::new(),
            src_err: None,
            tab: Tab::Grid,
            widths: Vec::new(),
            sel: None,
            anchor: None,
            edit: None,
            edit_buf: String::new(),
            edit_focus: false,
            menu: None,
            undo: Vec::new(),
            redo: Vec::new(),
            save_job: None,
            src_bom: false,
            src_crlf: false,
            show_replace: false,
            replace_with: String::new(),
            sum_cache: None,
            drag_sel: false,
            drag_rows: false,
            dirty: false,
            clean_len: 0,
            reveal: false,
            pending: None,
            pending_at: 0.0,
            stamp: None,
            goto: None,
            goto_focus: false,
            copied: None,
            paste_wait: None,
            opts: s.out.clone(),
            recent: s.recent.clone(),
            saved: s,
        }
    }

    fn has_data(&self) -> bool {
        self.table.cols() > 0
    }

    fn busy(&self) -> bool {
        self.load_job.is_some() || self.view_job.is_some() || self.stats_job.is_some() || self.out_job.is_some() || self.save_job.is_some()
    }

    fn tbl(&mut self) -> &mut Table {
        Arc::make_mut(&mut self.table)
    }

    /// Where data row `r` is shown. O(1) while the view is unsorted and unfiltered.
    fn vpos_of(&self, r: usize) -> Option<usize> {
        if self.view.get(r).is_some_and(|&x| x as usize == r) {
            return Some(r);
        }
        self.view.iter().position(|&v| v as usize == r)
    }

    fn sel_vpos(&self) -> Option<(usize, usize)> {
        let (r, c) = self.sel?;
        self.vpos_of(r).map(|vp| (vp, c))
    }

    /// The selected block as view rows and columns (first, last), inclusive; one cell without a
    /// block selection.
    fn sel_range(&self) -> Option<(usize, usize, usize, usize)> {
        let (vp, c) = self.sel_vpos()?;
        let cols = self.table.cols();
        if c >= cols {
            return None;
        }
        match self.anchor.and_then(|(ar, ac)| self.vpos_of(ar).map(|av| (av, ac.min(cols - 1)))) {
            Some((av, ac)) => Some((vp.min(av), vp.max(av), c.min(ac), c.max(ac))),
            None => Some((vp, vp, c, c)),
        }
    }

    /// Whether more than one cell is selected.
    fn has_block(&self) -> bool {
        self.sel_range().is_some_and(|(v0, v1, c0, c1)| v0 != v1 || c0 != c1)
    }

    /// Selects one cell (dropping a block selection).
    fn select(&mut self, r: usize, c: usize) {
        self.sel = Some((r, c));
        self.anchor = None;
    }

    fn persist(&mut self) {
        let s = Saved { out: self.opts.clone(), header: self.header, in_delim: self.in_delim, recent: self.recent.clone() };
        if s == self.saved {
            return;
        }
        self.saved = s.clone();
        // A screenshot run never writes the user's settings, nor is a broken file written over.
        if std::env::var_os("DEVSUITE_NATIVE_SHOT").is_some() || KEEP_SAVED.load(std::sync::atomic::Ordering::Relaxed) {
            return;
        }
        if let Ok(txt) = serde_json::to_string_pretty(&s) {
            let _ = crate::theme::write_atomic(&saved_path(), &txt);
        }
    }

    // ----- loading -----

    fn set_table(&mut self, table: Table, name: String, path: Option<PathBuf>, raw: Option<Arc<String>>, delim: u8, ms: u128) {
        let n = table.rows.len();
        self.table = Arc::new(table);
        self.view = Arc::new((0..n as u32).collect());
        self.spec = Spec::default();
        self.applied = Some(Spec::default());
        self.stats.clear();
        self.stats_key = None;
        self.view_job = None;
        self.stats_job = None;
        self.out_job = None;
        self.out = None;
        self.rev += 1;
        self.srev += 1;
        self.vrev += 1;
        self.gen += 1;
        self.widths = auto_widths(&self.table);
        self.sel = None;
        self.anchor = None;
        self.edit = None;
        self.menu = None;
        self.undo.clear();
        self.redo.clear();
        self.sum_cache = None;
        self.dirty = false;
        self.clean_len = 0;
        self.src_bom = false;
        self.src_crlf = false;
        self.enc = "";
        self.lossy = false;
        self.raw_head = vec![None; self.table.cols()];
        if self.path.is_some() && self.path != path {
            self.in_enc = InEnc::Auto;
        }
        self.stamp = None;
        self.goto = None;
        self.name = name;
        self.path = path;
        self.delim = delim;
        self.parse_ms = ms;
        self.src_err = None;
        if let Some(raw) = &raw {
            self.src = if raw.len() <= SRC_MAX { strip_bom(raw).to_string() } else { String::new() };
        }
        self.raw = raw;
    }

    fn apply_loaded(&mut self, ctx: &egui::Context, l: Loaded) {
        if l.table.cols() == 0 {
            let e = t("Không tìm thấy dữ liệu nào để đưa vào bảng").to_string();
            self.src_err = Some(e.clone());
            kit::toast(ctx, kit::Kind::Error, e);
            return;
        }
        if let Some(p) = &l.path {
            push_recent(&mut self.recent, &p.to_string_lossy());
        }
        let (rows, cols) = (l.table.rows.len(), l.table.cols());
        self.set_table(l.table, l.name, l.path, Some(l.raw), l.delim, l.ms);
        self.src_bom = l.bom;
        self.src_crlf = l.crlf;
        self.enc = l.enc;
        self.lossy = l.lossy;
        if let Some(head) = l.head {
            self.raw_head = raw_heads(head, &self.table.headers);
        }
        self.stamp = l.stamp;
        if self.tab == Tab::Source {
            self.tab = Tab::Grid;
        }
        kit::toast(ctx, kit::Kind::Ok, tf(format!("Đã nạp {} dòng × {} cột", fmt_count(rows), cols)));
        if l.lossy {
            kit::toast(ctx, kit::Kind::Error, tf(format!("Một số ký tự không đọc được theo bảng mã {} và hiện là “\u{fffd}”. Hãy chọn bảng mã khác ở tab Văn bản nguồn trước khi sửa.", l.enc)));
        }
        if l.enc.starts_with("Windows") && !l.utf8 {
            kit::toast(ctx, kit::Kind::Info, tf(format!("File không phải UTF-8, đã đọc theo bảng mã {}; khi lưu sẽ ghi UTF-8 có BOM. Đổi bảng mã ở tab Văn bản nguồn nếu chữ bị sai.", l.enc)));
        }
    }

    fn start_open(&mut self, ctx: &egui::Context, path: PathBuf) {
        let header = self.header;
        let forced = self.in_delim.byte();
        let in_enc = if self.path.as_ref().is_some_and(|p| *p != path) { InEnc::Auto } else { self.in_enc };
        self.load_job = Some(spawn(ctx, "csv-load", move || {
            let t0 = Instant::now();
            // Only a file that is gone leaves the recent list: one locked by another program, or on
            // a drive that is offline for now, is still there later.
            let err = |e: std::io::Error| ((e.kind() == std::io::ErrorKind::NotFound).then(|| path.clone()), e.to_string());
            let meta = std::fs::metadata(&path).map_err(err)?;
            if !meta.is_file() {
                return Err((Some(path.clone()), t("Đây không phải là file").to_string()));
            }
            if meta.len() > MAX_FILE {
                // Too big is not missing: no path, so the file stays in the recent list.
                return Err((None, tf(format!("File quá lớn ({}); giới hạn là {}.", fmt_size(meta.len()), fmt_size(MAX_FILE)))));
            }
            // Taken before reading: a write in between then shows as a change.
            let seen = stamp(&path);
            let bytes = std::fs::read(&path).map_err(err)?;
            let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            // A UTF-16 or legacy code page file is written back as UTF-8, with a BOM so Excel still
            // reads it right (UTF-8 without one would garble every accented letter in Excel).
            let (lossy, utf8) = (loses_bytes(&bytes, in_enc), std::str::from_utf8(&bytes).is_ok());
            let (text, enc) = decode_with(bytes, in_enc);
            let forced = usable_delim(&text, forced);
            let mut l = build(Arc::new(text), forced, header, name, Some(path.clone()), t0).map_err(|e| (None, e))?;
            l.bom = enc != "UTF-8";
            l.enc = enc;
            l.lossy = lossy;
            l.utf8 = utf8;
            l.stamp = seen;
            Ok(l)
        }));
    }

    fn start_text(&mut self, ctx: &egui::Context, raw: Arc<String>, name: String) {
        let header = self.header;
        let forced = self.in_delim.byte();
        // A text too big to parse is not a missing file: no path, so it stays in the recent list.
        self.load_job = Some(spawn(ctx, "csv-parse", move || build(raw, forced, header, name, None, Instant::now()).map_err(|e| (None, e))));
    }

    fn pick(&mut self, ctx: &egui::Context) {
        let mut d = rfd::FileDialog::new().set_title(t("Mở file CSV / TSV")).add_filter("CSV / TSV", &["csv", "tsv", "tab", "txt", "psv", "dat"]).add_filter(t("Tất cả file"), &["*"]);
        if let Some(dir) = self.recent.first().and_then(|r| Path::new(r).parent()) {
            d = d.set_directory(dir);
        }
        if let Some(path) = d.pick_file() {
            self.guard(ctx, Pending::Open(path));
        }
    }

    /// Runs `p`, after asking first when it would drop unsaved edits.
    fn guard(&mut self, ctx: &egui::Context, p: Pending) {
        // A cell still being typed in is an edit too: counted before asking, or opening or closing
        // a table would drop it without a word.
        if self.edit.is_some() {
            self.commit_edit();
        }
        let ask = match &p {
            Pending::DelCol(..) => true,
            _ => self.dirty,
        };
        if ask {
            self.ask(ctx, p);
        } else {
            self.run_pending(ctx, p);
        }
    }

    fn ask(&mut self, ctx: &egui::Context, p: Pending) {
        self.pending = Some(p);
        self.pending_at = ctx.input(|i| i.time);
    }

    fn run_pending(&mut self, ctx: &egui::Context, p: Pending) {
        self.commit_edit();
        match p {
            Pending::Open(path) => self.start_open(ctx, path),
            Pending::Text(s, name) => self.start_text(ctx, s, name),
            Pending::Sample => self.start_text(ctx, Arc::new(SAMPLE.to_string()), t("Ví dụ").to_string()),
            Pending::Blank => {
                self.set_table(Table::blank(3, 5), t("Bảng mới").to_string(), None, None, b',', 0);
                self.src.clear();
                self.tab = Tab::Grid;
                self.sel = Some((0, 0));
            }
            Pending::Reparse => {
                if let Some(raw) = self.raw.clone() {
                    // Still the same file: how it was encoded goes with it, or saving would drop its
                    // BOM and Excel garble every accented letter.
                    let (name, path, header, forced) = (self.name.clone(), self.path.clone(), self.header, self.in_delim.byte());
                    let (bom, enc, stamp, lossy) = (self.src_bom, self.enc, self.stamp, self.lossy);
                    self.load_job = Some(spawn(ctx, "csv-parse", move || {
                        let mut l = build(raw, forced, header, name, path, Instant::now()).map_err(|e| (None, e))?;
                        l.bom = bom;
                        l.enc = enc;
                        l.lossy = lossy;
                        l.stamp = stamp;
                        Ok(l)
                    }));
                }
            }
            Pending::Clear => {
                self.set_table(Table::default(), String::new(), None, None, b',', 0);
                self.src.clear();
            }
            Pending::DelCol(c, _) => self.delete_col_now(ctx, c),
            Pending::Overwrite => {
                // Agreed to lose the version there now, not a later one: when this write fails (the
                // file is held open), changes made after it are asked about again.
                self.stamp = self.path.as_deref().and_then(stamp);
                // Unreadable bytes are asked about first: that answer is known by now.
                self.save_now(ctx, false, true);
            }
            Pending::Lossy => self.save_now(ctx, false, true),
            Pending::HeaderOn => self.toggle_header(),
        }
    }

    fn load_src(&mut self, ctx: &egui::Context) {
        // The file's own text, only read again (another delimiter): the table stays that file's.
        let same = self.raw.as_ref().is_some_and(|r| strip_bom(r) == self.src);
        if !same && !self.src.trim().is_empty() {
            let s = Arc::new(self.src.clone());
            self.guard(ctx, Pending::Text(s, t("Văn bản nguồn").to_string()));
        } else if self.raw.is_some() {
            self.guard(ctx, Pending::Reparse);
        } else {
            kit::toast(ctx, kit::Kind::Info, t("Chưa có văn bản để phân tích"));
        }
    }

    // ----- jobs -----

    fn pump(&mut self, ctx: &egui::Context) {
        if let Some(rx) = &self.load_job {
            match rx.try_recv() {
                Ok(res) => {
                    self.load_job = None;
                    match res {
                        Ok(l) => self.apply_loaded(ctx, l),
                        Err((path, e)) => {
                            if let Some(p) = path {
                                let ps = p.to_string_lossy().into_owned();
                                self.recent.retain(|r| !r.eq_ignore_ascii_case(&ps));
                            }
                            let msg = tf(format!("Không đọc được dữ liệu: {e}"));
                            self.src_err = Some(msg.clone());
                            kit::toast(ctx, kit::Kind::Error, msg);
                        }
                    }
                }
                Err(TryRecvError::Disconnected) => {
                    self.load_job = None;
                    kit::toast(ctx, kit::Kind::Error, t("Lỗi khi đọc dữ liệu"));
                }
                Err(TryRecvError::Empty) => {}
            }
        }
        if let Some(j) = &self.view_job {
            match j.rx.try_recv() {
                Ok(v) => {
                    let j = self.view_job.take().unwrap();
                    if j.srev == self.srev {
                        if v != *self.view {
                            // A block is two corner rows: with other rows between them now, Delete
                            // would hit rows never selected.
                            self.anchor = None;
                        }
                        self.view = Arc::new(v);
                        self.applied = Some(j.spec);
                        self.vrev += 1;
                    } else {
                        // Rows moved while it ran: its indices are stale, run it again.
                        self.applied = None;
                    }
                }
                Err(TryRecvError::Disconnected) => self.view_job = None,
                Err(TryRecvError::Empty) => {}
            }
        }
        if let Some(j) = &self.stats_job {
            match j.rx.try_recv() {
                Ok(s) => {
                    let j = self.stats_job.take().unwrap();
                    if j.key == (self.rev, self.vrev) && s.len() == self.table.cols() {
                        self.stats = s;
                        self.stats_key = Some(j.key);
                    }
                }
                Err(TryRecvError::Disconnected) => self.stats_job = None,
                Err(TryRecvError::Empty) => {}
            }
        }
        if let Some(j) = &self.out_job {
            match j.rx.try_recv() {
                Ok((text, lines)) => {
                    let j = self.out_job.take().unwrap();
                    self.out = Some(Output { key: j.key, text: Arc::new(text), lines });
                }
                Err(TryRecvError::Disconnected) => self.out_job = None,
                Err(TryRecvError::Empty) => {}
            }
        }
        if let Some(j) = &self.save_job {
            match j.rx.try_recv() {
                Ok(res) => {
                    let gen = j.gen;
                    self.save_job = None;
                    match res {
                        Ok(done) => self.saved_table(ctx, gen, done),
                        Err(e) => kit::toast(ctx, kit::Kind::Error, tf(format!("Không lưu được file: {e}"))),
                    }
                }
                Err(TryRecvError::Disconnected) => {
                    self.save_job = None;
                    kit::toast(ctx, kit::Kind::Error, t("Lỗi khi lưu file"));
                }
                Err(TryRecvError::Empty) => {}
            }
        }
    }

    /// A save of the table finished: it now belongs to that file and, unless it changed while
    /// being written, has nothing unsaved.
    fn saved_table(&mut self, ctx: &egui::Context, gen: u64, d: SaveDone) {
        let name = file_name(&d.path.to_string_lossy());
        kit::toast(ctx, kit::Kind::Ok, tf(format!("Đã lưu {name}")));
        if gen != self.gen {
            return;
        }
        push_recent(&mut self.recent, &d.path.to_string_lossy());
        self.name = name;
        self.path = Some(d.path);
        self.delim = d.delim;
        self.stamp = d.stamp;
        self.lossy = false;
        // Text typed in the source box and not loaded yet is kept; otherwise the box follows the file.
        if self.src.is_empty() || self.raw.as_ref().is_some_and(|r| strip_bom(r) == self.src) {
            self.src = if d.text.len() <= SRC_MAX { d.text.to_string() } else { String::new() };
        }
        self.raw = Some(d.text);
        self.enc = if self.src_bom { "UTF-8 BOM" } else { "UTF-8" };
        // Edited while it was being written: what the file holds is no longer at a known undo depth
        // (an undo and a new edit end at the same depth with other data).
        self.dirty = d.rev != self.rev;
        self.clean_len = if self.dirty { usize::MAX } else { self.undo.len() };
    }

    /// Writes the whole table (every row, in its own order, whatever the filter) as CSV / TSV on a
    /// worker thread: over the file it came from, or where the user picks (`save_as`, or no file
    /// yet). The file's delimiter, line breaks and BOM are kept.
    fn save_table(&mut self, ctx: &egui::Context, save_as: bool) {
        self.save_now(ctx, save_as, false);
    }

    /// `lossy_ok`: the user agreed to write U+FFFD over bytes that could not be read.
    fn save_now(&mut self, ctx: &egui::Context, save_as: bool, lossy_ok: bool) {
        if !self.has_data() {
            return;
        }
        if self.save_job.is_some() {
            kit::toast(ctx, kit::Kind::Info, t("Đang lưu…"));
            return;
        }
        self.commit_edit();
        let path = match (&self.path, save_as) {
            (Some(p), false) => p.clone(),
            _ => {
                let stem = self.path.as_ref().and_then(|p| p.file_stem()).map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "table".into());
                let ext = if self.delim == b'\t' { "tsv" } else { "csv" };
                let mut d = rfd::FileDialog::new().set_title(t("Lưu bảng thành file")).set_file_name(format!("{stem}.{ext}")).add_filter("CSV", &["csv"]).add_filter("TSV", &["tsv", "tab"]).add_filter(t("Tất cả file"), &["*"]);
                if let Some(dir) = self.path.as_ref().and_then(|p| p.parent()).or_else(|| self.recent.first().and_then(|r| Path::new(r).parent())) {
                    d = d.set_directory(dir);
                }
                let Some(p) = d.save_file() else { return };
                p
            }
        };
        if self.lossy && !lossy_ok && self.path.as_ref() == Some(&path) {
            self.ask(ctx, Pending::Lossy);
            return;
        }
        if !save_as && self.path.as_ref() == Some(&path) {
            // Gone is fine (it is written again); changed by someone else is asked about first.
            if stamp(&path).is_some_and(|now| Some(now) != self.stamp) {
                self.ask(ctx, Pending::Overwrite);
                return;
            }
        }
        let delim = save_delim(&path, self.delim);
        let head = writes_header(self.header, &self.table.headers).then(|| head_cells(&self.table.headers, &self.raw_head));
        let (tbl, crlf, bom) = (self.table.clone(), self.src_crlf, self.src_bom);
        let rev = self.rev;
        let rx = spawn(ctx, "csv-save", move || {
            let rows: Vec<u32> = (0..tbl.rows.len() as u32).collect();
            let mut text = String::new();
            if let Some(h) = head {
                csv_line(h.iter().map(String::as_str), h.len(), delim, if crlf { "\r\n" } else { "\n" }, &mut text);
            }
            text.push_str(&to_csv(&tbl, &rows, delim, false, crlf));
            let data: Cow<str> = if bom { Cow::Owned(format!("\u{feff}{text}")) } else { Cow::Borrowed(text.as_str()) };
            crate::theme::write_atomic(&path, &data)?;
            let stamp = stamp(&path);
            Ok(SaveDone { path, text: Arc::new(text), delim, rev, stamp })
        });
        self.save_job = Some(SaveJob { gen: self.gen, rx });
    }

    fn out_key_now(&self) -> OutKey {
        let mut opts = self.opts.clone();
        // The BOM is added when saving; it does not change the text.
        opts.bom = false;
        OutKey { vrev: if opts.only_view { self.vrev } else { 0 }, opts, rev: self.rev }
    }

    fn jobs(&mut self, ctx: &egui::Context, now: f64) {
        if !self.has_data() || self.load_job.is_some() {
            return;
        }
        if self.view_job.is_none() && self.applied.as_ref() != Some(&self.spec) {
            if now - self.spec_at >= FILTER_DEBOUNCE {
                let spec = self.spec.clone();
                let (tbl, s2) = (self.table.clone(), spec.clone());
                let rx = spawn(ctx, "csv-view", move || compute_view(&tbl, &s2));
                self.view_job = Some(ViewJob { spec, srev: self.srev, rx });
            } else {
                ctx.request_repaint_after(Duration::from_secs_f64(FILTER_DEBOUNCE));
            }
        }
        let skey = (self.rev, self.vrev);
        if self.stats_job.is_none() && self.view_job.is_none() && self.stats_key != Some(skey) && (self.tab == Tab::Stats || self.stats_key.is_none()) {
            let (tbl, view) = (self.table.clone(), self.view.clone());
            let rx = spawn(ctx, "csv-stats", move || all_stats(&tbl, &view));
            self.stats_job = Some(StatsJob { key: skey, rx });
        }
        if self.tab == Tab::Export && self.out_job.is_none() {
            let key = self.out_key_now();
            if self.out.as_ref().map(|o| &o.key) != Some(&key) {
                let (tbl, view, o) = (self.table.clone(), self.view.clone(), key.opts.clone());
                let rx = spawn(ctx, "csv-export", move || {
                    let rows: Vec<u32> = if o.only_view { (*view).clone() } else { (0..tbl.rows.len() as u32).collect() };
                    let s = export(&tbl, &rows, &o);
                    let lines = s.lines().count();
                    (s, lines)
                });
                self.out_job = Some(OutJob { key, rx });
            }
        }
    }

    // ----- edits -----

    /// Records a new change: it drops whatever could be redone.
    fn push(&mut self, op: Op) {
        if self.clean_len != usize::MAX && self.undo.len() < self.clean_len {
            // The saved state was on the redo branch, which is gone now.
            self.clean_len = usize::MAX;
        }
        self.redo.clear();
        self.push_undo(op);
        self.dirty = true;
    }

    fn push_undo(&mut self, op: Op) {
        self.undo.push(op);
        if self.undo.len() > MAX_UNDO {
            self.undo.remove(0);
            self.clean_len = if self.clean_len > 0 && self.clean_len != usize::MAX { self.clean_len - 1 } else { usize::MAX };
        }
    }

    fn set_cell_raw(&mut self, r: usize, c: usize, v: String) -> String {
        self.rev += 1;
        let row = &mut self.tbl().rows[r];
        if c >= row.len() {
            row.resize(c + 1, String::new());
        }
        std::mem::replace(&mut row[c], v)
    }

    /// Puts rows in, in one pass: each `(at, vpos, data)` with `at` its index and `vpos` its view
    /// position (None: not shown, e.g. filtered out) once all of them are in, ascending by `at`.
    /// Returns the indices the rows got.
    fn insert_rows_raw(&mut self, mut items: Vec<(usize, Option<usize>, Vec<String>)>) -> Vec<usize> {
        if items.is_empty() {
            return Vec::new();
        }
        items.sort_by_key(|x| x.0);
        let w = self.table.cols();
        let t = self.tbl();
        let old = std::mem::take(&mut t.rows);
        let mut map: Vec<u32> = Vec::with_capacity(old.len());
        let mut rows = Vec::with_capacity(old.len() + items.len());
        let mut it = old.into_iter();
        let mut shown: Vec<(usize, u32)> = Vec::new();
        let mut ats = Vec::with_capacity(items.len());
        for (at, vpos, mut data) in items {
            while rows.len() < at {
                let Some(r) = it.next() else { break };
                map.push(rows.len() as u32);
                rows.push(r);
            }
            data.resize(w, String::new());
            ats.push(rows.len());
            if let Some(vp) = vpos {
                shown.push((vp, rows.len() as u32));
            }
            rows.push(data);
        }
        for r in it {
            map.push(rows.len() as u32);
            rows.push(r);
        }
        t.rows = rows;
        let v = Arc::make_mut(&mut self.view);
        for x in v.iter_mut() {
            *x = map[*x as usize];
        }
        if !shown.is_empty() {
            shown.sort_by_key(|x| x.0);
            let old = std::mem::take(v);
            let mut nv = Vec::with_capacity(old.len() + shown.len());
            let mut it = old.into_iter();
            for (vp, r) in shown {
                while nv.len() < vp {
                    let Some(x) = it.next() else { break };
                    nv.push(x);
                }
                nv.push(r);
            }
            nv.extend(it);
            *v = nv;
        }
        let remap = |s: &mut Option<(usize, usize)>| {
            if let Some((r, _)) = s {
                match map.get(*r) {
                    Some(&n) => *r = n as usize,
                    None => *s = None,
                }
            }
        };
        remap(&mut self.sel);
        remap(&mut self.anchor);
        self.rev += 1;
        self.srev += 1;
        self.vrev += 1;
        ats
    }

    /// Takes rows out in one pass; returns them as `(at, vpos, data)`, ascending by `at`, ready
    /// for `insert_rows_raw` to put back. The selection moves to the row that takes its place on
    /// screen.
    fn remove_rows_raw(&mut self, ats: &[usize]) -> Vec<(usize, Option<usize>, Vec<String>)> {
        let n = self.table.rows.len();
        let mut gone = vec![false; n];
        let mut any = false;
        for &a in ats {
            if a < n {
                gone[a] = true;
                any = true;
            }
        }
        if !any {
            return Vec::new();
        }
        let sel_vp = self.sel_vpos();
        let mut vpos: HashMap<usize, usize> = HashMap::new();
        for (i, &x) in self.view.iter().enumerate() {
            if gone[x as usize] {
                vpos.insert(x as usize, i);
            }
        }
        let mut map: Vec<Option<u32>> = Vec::with_capacity(n);
        let mut out = Vec::new();
        let t = self.tbl();
        let old = std::mem::take(&mut t.rows);
        let mut rows = Vec::with_capacity(n);
        for (i, r) in old.into_iter().enumerate() {
            if gone[i] {
                map.push(None);
                out.push((i, vpos.get(&i).copied(), r));
            } else {
                map.push(Some(rows.len() as u32));
                rows.push(r);
            }
        }
        t.rows = rows;
        let v = Arc::make_mut(&mut self.view);
        let before_sel = sel_vp.map(|(vp, _)| v[..vp].iter().filter(|&&x| !gone[x as usize]).count());
        v.retain(|&x| !gone[x as usize]);
        for x in v.iter_mut() {
            *x = map[*x as usize].unwrap_or(0);
        }
        if let Some((r, c)) = self.sel {
            self.sel = match map.get(r).copied().flatten() {
                Some(nr) => Some((nr as usize, c)),
                None => before_sel.and_then(|i| v.get(i).or_else(|| v.last())).map(|&x| (x as usize, c)),
            };
        }
        if let Some((r, c)) = self.anchor {
            self.anchor = map.get(r).copied().flatten().map(|nr| (nr as usize, c));
        }
        self.rev += 1;
        self.srev += 1;
        self.vrev += 1;
        out
    }

    fn shift_cols(&mut self, at: usize, insert: bool) {
        let mut lost = false;
        let fix = |c: &mut usize| -> bool {
            if insert {
                if *c >= at {
                    *c += 1;
                }
                true
            } else if *c == at {
                false
            } else {
                if *c > at {
                    *c -= 1;
                }
                true
            }
        };
        for spec in std::iter::once(&mut self.spec).chain(self.applied.as_mut()) {
            let mut keys = spec.keys();
            let n = keys.len();
            keys.retain_mut(|k| fix(&mut k.0));
            lost |= keys.len() < n;
            spec.set_keys(keys);
            if let Some(c) = &mut spec.col {
                if !fix(c) {
                    lost = true;
                    spec.col = None;
                    spec.query.clear();
                }
            }
        }
        if lost {
            // The filtered (or sorted) column is gone, from the filter box or from the view still
            // shown: make the view again, or rows would stay hidden with an empty filter box.
            self.applied = None;
        }
        if let Some((_, c)) = &mut self.sel {
            if !fix(c) {
                *c = (*c).min(self.table.cols().saturating_sub(1));
            }
        }
        self.anchor = None;
        if self.table.cols() == 0 {
            self.sel = None;
        }
    }

    fn insert_col_raw(&mut self, at: usize, header: String, raw: RawHead, data: Option<Vec<String>>, width: f32) {
        let at = at.min(self.table.cols());
        let t = self.tbl();
        t.headers.insert(at, header);
        self.raw_head.insert(at.min(self.raw_head.len()), raw);
        let t = self.tbl();
        match data {
            Some(d) => {
                let mut d = d.into_iter();
                for row in t.rows.iter_mut() {
                    let v = d.next().unwrap_or_default();
                    row.insert(at.min(row.len()), v);
                }
            }
            None => {
                for row in t.rows.iter_mut() {
                    row.insert(at.min(row.len()), String::new());
                }
            }
        }
        self.widths.insert(at.min(self.widths.len()), width);
        if self.stats.len() + 1 == self.table.cols() {
            self.stats.insert(at, ColStats::default());
        }
        self.shift_cols(at, true);
        self.rev += 1;
    }

    fn remove_col_raw(&mut self, at: usize) -> (String, RawHead, Vec<String>, f32) {
        let t = self.tbl();
        let header = t.headers.remove(at);
        let data: Vec<String> = t.rows.iter_mut().map(|r| if at < r.len() { r.remove(at) } else { String::new() }).collect();
        let raw = if at < self.raw_head.len() { self.raw_head.remove(at) } else { None };
        let width = if at < self.widths.len() { self.widths.remove(at) } else { 120.0 };
        if at < self.stats.len() {
            self.stats.remove(at);
        }
        self.shift_cols(at, false);
        self.rev += 1;
        (header, raw, data, width)
    }

    /// Moves a column; the cursor, the sort and the filtered column go with their columns.
    fn move_col_raw(&mut self, from: usize, to: usize) {
        let last = from.max(to);
        let t = self.tbl();
        let h = t.headers.remove(from);
        t.headers.insert(to, h);
        for row in t.rows.iter_mut() {
            if row.len() <= last {
                row.resize(last + 1, String::new());
            }
            let v = row.remove(from);
            row.insert(to, v);
        }
        if last < self.raw_head.len() {
            let h = self.raw_head.remove(from);
            self.raw_head.insert(to, h);
        }
        if last < self.widths.len() {
            let w = self.widths.remove(from);
            self.widths.insert(to, w);
        }
        if last < self.stats.len() {
            let s = self.stats.remove(from);
            self.stats.insert(to, s);
        }
        for spec in std::iter::once(&mut self.spec).chain(self.applied.as_mut()) {
            let keys = spec.keys().into_iter().map(|(c, d)| (moved_col(c, from, to), d)).collect();
            spec.set_keys(keys);
            spec.col = spec.col.map(|c| moved_col(c, from, to));
        }
        self.sel = self.sel.map(|(r, c)| (r, moved_col(c, from, to)));
        self.anchor = None;
        self.rev += 1;
    }

    fn move_col(&mut self, from: usize, to: usize) {
        let cols = self.table.cols();
        if from >= cols || to >= cols || from == to {
            return;
        }
        self.commit_edit();
        self.move_col_raw(from, to);
        self.push(Op::MoveCol { from, to });
    }

    fn begin_edit(&mut self, initial: Option<String>) {
        let Some((r, c)) = self.sel else { return };
        if c >= self.table.cols() || r >= self.table.rows.len() {
            return;
        }
        self.commit_edit();
        self.edit_buf = initial.unwrap_or_else(|| self.table.cell(r, c).to_string());
        self.edit = Some(Edit::Cell(r, c));
        self.anchor = None;
        self.edit_focus = true;
        self.reveal = true;
    }

    fn begin_header_edit(&mut self, c: usize) {
        if c >= self.table.cols() {
            return;
        }
        self.commit_edit();
        self.edit_buf = self.table.headers[c].clone();
        self.edit = Some(Edit::Header(c));
        self.edit_focus = true;
    }

    fn commit_edit(&mut self) {
        let buf = std::mem::take(&mut self.edit_buf);
        match self.edit.take() {
            Some(Edit::Cell(r, c)) => {
                if r < self.table.rows.len() && c < self.table.cols() && self.table.cell(r, c) != buf {
                    let old = self.set_cell_raw(r, c, buf);
                    self.push(Op::Cell { r, c, old });
                }
            }
            Some(Edit::Header(c)) => {
                let v = buf.trim().to_string();
                if c < self.table.cols() && !v.is_empty() && self.table.headers[c] != v {
                    let old = std::mem::replace(&mut self.tbl().headers[c], v);
                    self.rev += 1;
                    self.push(Op::Header { c, old });
                }
            }
            None => {}
        }
    }

    fn cancel_edit(&mut self) {
        self.edit = None;
        self.edit_buf.clear();
    }

    /// Applies an undo / redo op and returns the op that takes it back.
    fn apply(&mut self, op: Op) -> Op {
        match op {
            Op::Cell { r, c, old } => {
                let cur = self.set_cell_raw(r, c, old);
                self.select(r, c);
                Op::Cell { r, c, old: cur }
            }
            Op::Cells(v) => {
                let first = v.first().map(|x| (x.0, x.1));
                let mut inv = Vec::with_capacity(v.len());
                for (r, c, old) in v.into_iter().rev() {
                    let cur = self.set_cell_raw(r, c, old);
                    inv.push((r, c, cur));
                }
                inv.reverse();
                if let Some((r, c)) = first {
                    self.select(r, c);
                }
                Op::Cells(inv)
            }
            Op::Header { c, old } => {
                let cur = std::mem::replace(&mut self.tbl().headers[c], old);
                self.rev += 1;
                Op::Header { c, old: cur }
            }
            Op::InsRows(ats) => Op::DelRows(self.remove_rows_raw(&ats)),
            Op::DelRows(items) => {
                let c = self.sel.map_or(0, |s| s.1);
                let ats = self.insert_rows_raw(items);
                // The rows go back where they were in the view of that time. The filter or sort may
                // be another one by now (or none, and rows it hid then would stay hidden): make the
                // view again unless it plainly is right.
                let plain = self.spec == Spec::default() && self.view.len() == self.table.rows.len() && self.view.iter().enumerate().all(|(i, &x)| i == x as usize);
                if !plain {
                    self.applied = None;
                }
                if let Some(&r) = ats.first() {
                    self.select(r, c);
                }
                Op::InsRows(ats)
            }
            Op::InsCol { at } => {
                let (header, raw, data, width) = self.remove_col_raw(at);
                Op::DelCol { at, header, raw, data, width }
            }
            Op::DelCol { at, header, raw, data, width } => {
                self.insert_col_raw(at, header, raw, Some(data), width);
                let r = self.sel.map_or(0, |s| s.0);
                self.select(r, at);
                Op::InsCol { at }
            }
            Op::MoveCol { from, to } => {
                self.move_col_raw(to, from);
                Op::MoveCol { from: to, to: from }
            }
            Op::Batch(v) => {
                // Done first to last, so taken back last to first; the inverse redoes them in order.
                let inv: Vec<Op> = v.into_iter().rev().map(|op| self.apply(op)).collect();
                Op::Batch(inv)
            }
        }
    }

    fn undo_last(&mut self, ctx: &egui::Context) {
        self.commit_edit();
        let Some(op) = self.undo.pop() else {
            kit::toast(ctx, kit::Kind::Info, t("Không còn gì để hoàn tác"));
            return;
        };
        let inv = self.apply(op);
        self.redo.push(inv);
        self.dirty = self.undo.len() != self.clean_len;
        self.reveal = true;
    }

    fn redo_last(&mut self, ctx: &egui::Context) {
        self.commit_edit();
        let Some(op) = self.redo.pop() else {
            kit::toast(ctx, kit::Kind::Info, t("Không còn gì để làm lại"));
            return;
        };
        let inv = self.apply(op);
        self.push_undo(inv);
        self.dirty = self.undo.len() != self.clean_len;
        self.reveal = true;
    }

    /// The "first row is header" box: asks before dropping names given while it was off.
    fn click_header(&mut self, ctx: &egui::Context) {
        self.commit_edit();
        if !self.header && !self.table.rows.is_empty() && writes_header(false, &self.table.headers) {
            self.ask(ctx, Pending::HeaderOn);
        } else {
            self.toggle_header();
        }
    }

    fn toggle_header(&mut self) {
        self.commit_edit();
        self.header = !self.header;
        if !self.has_data() {
            return;
        }
        let on = self.header;
        let first = self.table.rows.first().cloned().unwrap_or_default();
        let cells = head_cells(&self.table.headers, &self.raw_head);
        let named = writes_header(false, &self.table.headers);
        if !self.tbl().set_header_row(on) {
            // No row to take the names from: the flag stays as the table is, or turning it off
            // later would push the made-up colN names into the data.
            self.header = !on;
            return;
        }
        if on {
            self.raw_head = raw_heads(first, &self.table.headers);
            // The names it replaces would have been written to the file.
            self.dirty |= named;
        } else {
            // The first row as the file has it, not the names made from it.
            self.tbl().rows[0] = cells;
            self.raw_head = vec![None; self.table.cols()];
        }
        let n = self.table.rows.len();
        self.view = Arc::new((0..n as u32).collect());
        self.applied = if self.spec == Spec::default() { Some(Spec::default()) } else { None };
        self.widths = auto_widths(&self.table);
        self.stats.clear();
        self.stats_key = None;
        self.sel = None;
        self.anchor = None;
        self.undo.clear();
        self.redo.clear();
        self.clean_len = if self.dirty { usize::MAX } else { 0 };
        self.rev += 1;
        self.srev += 1;
        self.vrev += 1;
    }

    fn insert_row(&mut self, below: bool) {
        if !self.has_data() {
            return;
        }
        self.commit_edit();
        let (at, vpos, c) = match self.sel_vpos() {
            Some((vp, c)) => {
                let r = self.view[vp] as usize;
                if below { (r + 1, vp + 1, c) } else { (r, vp, c) }
            }
            None => (self.table.rows.len(), self.view.len(), 0),
        };
        let ats = self.insert_rows_raw(vec![(at, Some(vpos), Vec::new())]);
        self.push(Op::InsRows(ats));
        self.select(at, c);
        self.reveal = true;
    }

    /// Copies the selected row (or the rows of the selected block) to right below it.
    fn duplicate_rows(&mut self, ctx: &egui::Context) {
        self.commit_edit();
        let Some((v0, v1, c0, c1)) = self.sel_range() else { return };
        let block = v0 != v1 || c0 != c1;
        let cells = (self.table.rows.len() + v1 - v0 + 1).saturating_mul(self.table.cols());
        if cells > MAX_CELLS {
            kit::toast(ctx, kit::Kind::Error, tf(format!("Bảng quá lớn: khoảng {} ô, giới hạn là {} ô.", fmt_count(cells), fmt_count(MAX_CELLS))));
            return;
        }
        let src: Vec<usize> = self.view[v0..=v1].iter().map(|&x| x as usize).collect();
        let at = src.iter().max().map_or(0, |r| r + 1);
        let items = src.iter().enumerate().map(|(i, &r)| (at + i, Some(v1 + 1 + i), self.table.rows[r].clone())).collect();
        let ats = self.insert_rows_raw(items);
        if let (Some(&a), Some(&b)) = (ats.first(), ats.last()) {
            self.sel = Some((a, c0));
            self.anchor = block.then_some((b, c1));
        }
        self.push(Op::InsRows(ats));
        self.reveal = true;
    }

    /// Deletes the selected row, or every row of the selected block.
    fn delete_row(&mut self, ctx: &egui::Context) {
        self.commit_edit();
        let Some((v0, v1, _, _)) = self.sel_range() else { return };
        let ats: Vec<usize> = self.view[v0..=v1].iter().map(|&x| x as usize).collect();
        let first = ats.iter().min().copied().unwrap_or(0);
        let items = self.remove_rows_raw(&ats);
        if items.is_empty() {
            return;
        }
        let n = items.len();
        self.push(Op::DelRows(items));
        self.reveal = true;
        let msg = if n == 1 { tf(format!("Đã xoá dòng {} (Ctrl+Z để hoàn tác)", first + 1)) } else { tf(format!("Đã xoá {} dòng (Ctrl+Z để hoàn tác)", fmt_count(n))) };
        kit::toast(ctx, kit::Kind::Info, msg);
    }

    fn insert_col(&mut self, at: usize) {
        self.commit_edit();
        let mut k = self.table.cols() + 1;
        let lower: HashSet<String> = self.table.headers.iter().map(|h| h.to_lowercase()).collect();
        while lower.contains(&format!("col{k}")) {
            k += 1;
        }
        let at = at.min(self.table.cols());
        self.insert_col_raw(at, format!("col{k}"), None, None, 120.0);
        self.push(Op::InsCol { at });
        let r = self.sel.map(|s| s.0).or_else(|| self.view.first().map(|&x| x as usize));
        self.sel = r.map(|r| (r, at));
        self.tab = Tab::Grid;
        self.begin_header_edit(at);
    }

    fn delete_col(&mut self, ctx: &egui::Context, c: usize) {
        if c >= self.table.cols() {
            return;
        }
        if self.table.cols() == 1 {
            // With no column left the page shows "no table" and hides the undo button.
            kit::toast(ctx, kit::Kind::Info, t("Bảng cần ít nhất một cột; bấm Đóng để bỏ cả bảng"));
            return;
        }
        self.commit_edit();
        let filled = self.table.rows.iter().filter(|r| r.get(c).is_some_and(|s| !s.trim().is_empty())).count();
        if filled > 0 {
            self.guard(ctx, Pending::DelCol(c, filled));
        } else {
            self.delete_col_now(ctx, c);
        }
    }

    fn delete_col_now(&mut self, ctx: &egui::Context, c: usize) {
        if c >= self.table.cols() {
            return;
        }
        let (header, raw, data, width) = self.remove_col_raw(c);
        kit::toast(ctx, kit::Kind::Info, tf(format!("Đã xoá cột {header} (Ctrl+Z để hoàn tác)")));
        self.push(Op::DelCol { at: c, header, raw, data, width });
    }

    /// Pastes a block of text (TSV from a spreadsheet, CSV, or one value) at the selected cell,
    /// overwriting cells down and right; rows past the end are added. One value pasted over a
    /// selected block fills the whole block.
    fn paste_cells(&mut self, ctx: &egui::Context, s: &str) {
        // A table with no rows has no cell to select: paste from its first column.
        let empty = (self.table.rows.is_empty() && self.has_data()).then_some((0, 0, 0, 0));
        let Some((v0, v1, c0, c1)) = self.sel_range().or(empty) else { return };
        self.commit_edit();
        // One cell copied here pastes back as that one cell, line breaks and Tabs included.
        let mut recs = match self.copied.as_ref().filter(|c| c.replace("\r\n", "\n") == s.replace("\r\n", "\n")) {
            Some(c) => vec![vec![c.clone()]],
            None => paste_records(s),
        };
        if recs.len() == 1 && recs[0].len() == 1 && (v0 != v1 || c0 != c1) {
            let v = recs[0][0].clone();
            recs = vec![vec![v; c1 - c0 + 1]; v1 - v0 + 1];
        }
        let cols = self.table.cols();
        let mut ops = Vec::new();
        // Rows that run past the end of the view go in as new rows at the end of the table.
        let extra = (v0 + recs.len()).saturating_sub(self.view.len());
        let cells = (self.table.rows.len() + extra).saturating_mul(cols);
        if extra > 0 && cells > MAX_CELLS {
            kit::toast(ctx, kit::Kind::Error, tf(format!("Bảng quá lớn: khoảng {} ô, giới hạn là {} ô.", fmt_count(cells), fmt_count(MAX_CELLS))));
            return;
        }
        if extra > 0 {
            let (n, vn) = (self.table.rows.len(), self.view.len());
            let ats = self.insert_rows_raw((0..extra).map(|i| (n + i, Some(vn + i), Vec::new())).collect());
            ops.push(Op::InsRows(ats));
        }
        let mut batch = Vec::new();
        let mut cut_cols = false;
        for (i, rec) in recs.into_iter().enumerate() {
            let Some(&r) = self.view.get(v0 + i) else { break };
            for (j, v) in rec.into_iter().enumerate() {
                let c = c0 + j;
                if c >= cols {
                    cut_cols = true;
                    break;
                }
                if self.table.cell(r as usize, c) != v {
                    let old = self.set_cell_raw(r as usize, c, v);
                    batch.push((r as usize, c, old));
                }
            }
        }
        let n = batch.len();
        if !batch.is_empty() {
            ops.push(Op::Cells(batch));
        }
        if ops.is_empty() {
            return;
        }
        self.push(if ops.len() == 1 { ops.pop().unwrap() } else { Op::Batch(ops) });
        if self.sel.is_none() {
            if let Some(&r) = self.view.first() {
                self.select(r as usize, 0);
            }
        }
        let mut msg = if extra > 0 { tf(format!("Đã dán vào {} ô, thêm {} dòng", fmt_count(n), fmt_count(extra))) } else { tf(format!("Đã dán vào {} ô", fmt_count(n))) };
        if cut_cols {
            msg.push_str(t(" (bỏ phần thừa bên phải bảng)"));
        }
        kit::toast(ctx, kit::Kind::Ok, msg);
    }

    /// Empties every cell of the selected block (one undo step).
    fn clear_sel(&mut self) {
        let Some((v0, v1, c0, c1)) = self.sel_range() else { return };
        self.commit_edit();
        let mut batch = Vec::new();
        for vi in v0..=v1 {
            let r = self.view[vi] as usize;
            for c in c0..=c1 {
                if !self.table.cell(r, c).is_empty() {
                    let old = self.set_cell_raw(r, c, String::new());
                    batch.push((r, c, old));
                }
            }
        }
        if !batch.is_empty() {
            self.push(Op::Cells(batch));
        }
    }

    /// Ctrl+D: copies the top row of the selected block into the rows below it; with one row
    /// selected, copies the row shown above it. One undo step; returns how many cells changed.
    fn fill_down(&mut self) -> usize {
        self.commit_edit();
        let Some((v0, v1, c0, c1)) = self.sel_range() else { return 0 };
        let (src, first) = if v1 > v0 {
            (v0, v0 + 1)
        } else if v0 > 0 {
            (v0 - 1, v0)
        } else {
            return 0;
        };
        let sr = self.view[src] as usize;
        let vals: Vec<String> = (c0..=c1).map(|c| self.table.cell(sr, c).to_string()).collect();
        let mut batch = Vec::new();
        for vi in first..=v1 {
            let r = self.view[vi] as usize;
            for (k, c) in (c0..=c1).enumerate() {
                if self.table.cell(r, c) != vals[k] {
                    let old = self.set_cell_raw(r, c, vals[k].clone());
                    batch.push((r, c, old));
                }
            }
        }
        let n = batch.len();
        if n > 0 {
            self.push(Op::Cells(batch));
        }
        n
    }

    fn fill_down_toast(&mut self, ctx: &egui::Context) {
        match self.fill_down() {
            0 => kit::toast(ctx, kit::Kind::Info, t("Không có ô nào để điền")),
            n => kit::toast(ctx, kit::Kind::Ok, tf(format!("Đã điền xuống {} ô (Ctrl+Z để hoàn tác)", fmt_count(n)))),
        }
    }

    /// The selected block as TSV (one cell: its text as is).
    fn sel_text(&self) -> Option<String> {
        let (v0, v1, c0, c1) = self.sel_range()?;
        let r0 = self.view[v0] as usize;
        if v0 == v1 && c0 == c1 {
            return Some(self.table.cell(r0, c0).to_string());
        }
        let mut out = String::with_capacity((v1 - v0 + 1) * (c1 - c0 + 1) * 8);
        for vi in v0..=v1 {
            let r = self.view[vi] as usize;
            csv_line((c0..=c1).map(|c| self.table.cell(r, c)), c1 - c0 + 1, b'\t', "\n", &mut out);
        }
        Some(out)
    }

    fn copy_sel(&mut self, ctx: &egui::Context) {
        let Some(text) = self.sel_text() else { return };
        self.keep_copied((!self.has_block()).then_some(text.as_str()));
        let msg = if self.has_block() { tf(format!("Đã sao chép {} ô (TSV)", fmt_count(self.sel_cells()))) } else { t("Đã sao chép ô").to_string() };
        ctx.copy_text(text);
        kit::toast(ctx, kit::Kind::Ok, msg);
    }

    /// The selected block (or cell) as TSV under its column names.
    fn sel_text_headed(&self) -> Option<String> {
        let (v0, v1, c0, c1) = self.sel_range()?;
        let mut out = String::new();
        csv_line(self.table.headers[c0..=c1].iter().map(String::as_str), c1 - c0 + 1, b'\t', "\n", &mut out);
        for &r in &self.view[v0..=v1] {
            csv_line((c0..=c1).map(|c| self.table.cell(r as usize, c)), c1 - c0 + 1, b'\t', "\n", &mut out);
        }
        Some(out)
    }

    fn copy_with_headers(&mut self, ctx: &egui::Context) {
        let Some(text) = self.sel_text_headed() else { return };
        self.copied = None;
        ctx.copy_text(text);
        kit::toast(ctx, kit::Kind::Ok, tf(format!("Đã sao chép {} ô kèm tiêu đề", fmt_count(self.sel_cells()))));
    }

    /// Remembers a single copied cell whose text would read as several cells when pasted.
    fn keep_copied(&mut self, cell: Option<&str>) {
        self.copied = cell.filter(|s| s.contains(['\n', '\t'])).map(str::to_string);
    }

    /// Grows the selection to whole columns (or whole rows); the cursor goes to its first cell.
    fn select_lines(&mut self, columns: bool) {
        let Some((v0, v1, c0, c1)) = self.sel_range() else { return };
        self.commit_edit();
        let (v0, v1, c0, c1) = if columns { (0, self.view.len() - 1, c0, c1) } else { (v0, v1, 0, self.table.cols() - 1) };
        self.sel = Some((self.view[v0] as usize, c0));
        self.anchor = Some((self.view[v1] as usize, c1));
    }

    /// The view position of the row numbered `text` in the grid, or why there is none.
    fn find_row(&self, text: &str) -> Result<usize, String> {
        let digits: String = text.chars().filter(|c| !matches!(c, '.' | ',' | ' ' | '_')).collect();
        let r = digits.parse::<usize>().ok().filter(|n| (1..=self.table.rows.len()).contains(n)).ok_or_else(|| t("Nhập một số dòng có trong bảng").to_string())?;
        self.vpos_of(r - 1).ok_or_else(|| tf(format!("Dòng {r} đang bị bộ lọc ẩn")))
    }

    fn open_goto(&mut self) {
        self.commit_edit();
        self.tab = Tab::Grid;
        self.goto = Some((String::new(), None));
        self.goto_focus = true;
    }

    fn sel_cells(&self) -> usize {
        self.sel_range().map_or(0, |(v0, v1, c0, c1)| (v1 - v0 + 1) * (c1 - c0 + 1))
    }

    /// Selects every shown cell.
    fn select_all(&mut self) {
        let (n, cols) = (self.view.len(), self.table.cols());
        if n == 0 || cols == 0 {
            return;
        }
        self.commit_edit();
        self.anchor = Some((self.view[0] as usize, 0));
        self.sel = Some((self.view[n - 1] as usize, cols - 1));
    }

    /// Moves the cursor; `extend` grows the block selection instead of dropping it.
    fn move_sel(&mut self, dr: i32, dc: i32, extend: bool) {
        let n = self.view.len();
        let cols = self.table.cols();
        if n == 0 || cols == 0 {
            return;
        }
        let (vp, c) = self.sel_vpos().unwrap_or((0, 0));
        let (mut vp, mut c) = (vp as i64, c as i64);
        c += dc as i64;
        // Tab past the last column wraps to the next row (and back).
        if c >= cols as i64 {
            c = 0;
            vp += 1;
        } else if c < 0 {
            c = cols as i64 - 1;
            vp -= 1;
        }
        vp = (vp + dr as i64).clamp(0, n as i64 - 1);
        self.jump_sel(vp as usize, c.clamp(0, cols as i64 - 1) as usize, extend);
    }

    /// Puts the cursor on view row `vp`, column `c`; `extend` grows the block selection.
    fn jump_sel(&mut self, vp: usize, c: usize, extend: bool) {
        let (n, cols) = (self.view.len(), self.table.cols());
        if n == 0 || cols == 0 {
            return;
        }
        if extend {
            if self.anchor.is_none() {
                self.anchor = self.sel;
            }
        } else {
            self.anchor = None;
        }
        self.sel = Some((self.view[vp.min(n - 1)] as usize, c.min(cols - 1)));
        self.reveal = true;
    }

    /// Replaces the filter text (any case) with `replace_with` in the shown rows, in the filtered
    /// column or all of them. One undo step; returns how many cells changed.
    fn replace_all(&mut self) -> usize {
        self.commit_edit();
        let needle = self.spec.query.trim().to_lowercase();
        if needle.is_empty() || parse_cond(&needle).is_some() {
            return 0;
        }
        let cols = self.table.cols();
        let (c0, c1) = match self.spec.col {
            Some(c) if c < cols => (c, c + 1),
            _ => (0, cols),
        };
        let rep = self.replace_with.clone();
        let view = self.view.clone();
        let mut batch = Vec::new();
        for &r in view.iter() {
            let r = r as usize;
            for c in c0..c1 {
                if let Some(v) = replace_ci(self.table.cell(r, c), &needle, &rep) {
                    let old = self.set_cell_raw(r, c, v);
                    batch.push((r, c, old));
                }
            }
        }
        let n = batch.len();
        if n > 0 {
            self.push(Op::Cells(batch));
        }
        n
    }

    /// Runs a clean-up over the whole table (every row, whatever the filter) as one undo step.
    fn clean(&mut self, ctx: &egui::Context, what: Clean) {
        if !self.has_data() {
            return;
        }
        self.commit_edit();
        let msg = match what {
            Clean::Trim => {
                let changes = trim_changes(&self.table);
                let mut batch = Vec::with_capacity(changes.len());
                for (r, c, v) in changes {
                    let old = self.set_cell_raw(r, c, v);
                    batch.push((r, c, old));
                }
                let n = batch.len();
                if n > 0 {
                    self.push(Op::Cells(batch));
                }
                (n > 0).then(|| tf(format!("Đã cắt khoảng trắng ở {} ô (Ctrl+Z để hoàn tác)", fmt_count(n))))
            }
            Clean::Blank | Clean::Dupes => {
                let ats = if what == Clean::Blank { blank_rows(&self.table) } else { duplicate_rows(&self.table) };
                let items = self.remove_rows_raw(&ats);
                let n = items.len();
                if n > 0 {
                    self.push(Op::DelRows(items));
                    self.reveal = true;
                }
                (n > 0).then(|| if what == Clean::Blank { tf(format!("Đã xoá {} dòng trống (Ctrl+Z để hoàn tác)", fmt_count(n))) } else { tf(format!("Đã xoá {} dòng trùng lặp (Ctrl+Z để hoàn tác)", fmt_count(n))) })
            }
        };
        match msg {
            Some(m) => kit::toast(ctx, kit::Kind::Ok, m),
            None => kit::toast(ctx, kit::Kind::Info, t("Không có gì cần dọn")),
        }
    }

    fn cycle_sort(&mut self, c: usize, add: bool) {
        self.commit_edit();
        let keys = click_sort(self.spec.keys(), c, add);
        self.spec.set_keys(keys);
        self.spec_at = -1.0;
    }

    fn copy_row(&self, r: usize) -> String {
        let mut out = String::new();
        csv_line((0..self.table.cols()).map(|c| self.table.cell(r, c)), self.table.cols(), b'\t', "", &mut out);
        out
    }

    fn copy_col(&self, c: usize) -> String {
        let mut out = String::new();
        csv_field(self.table.headers.get(c).map_or("", |s| s), b'\t', &mut out);
        for &r in self.view.iter() {
            out.push('\n');
            csv_field(self.table.cell(r as usize, c), b'\t', &mut out);
        }
        out
    }

    fn fit_col(&mut self, ui: &egui::Ui, c: usize) {
        if c >= self.widths.len() {
            return;
        }
        let font = FontId::proportional(13.0);
        let hfont = FontId::new(13.0, crate::theme::semibold());
        let head = cell_text(&self.table.headers[c]).into_owned();
        let cells: Vec<String> = self.view.iter().take(500).map(|&r| cell_text(self.table.cell(r as usize, c)).into_owned()).collect();
        let w = ui.fonts_mut(|f| {
            let mut m = f.layout_no_wrap(head, hfont, Color32::WHITE).size().x + 34.0;
            for s in cells {
                m = m.max(f.layout_no_wrap(s, font.clone(), Color32::WHITE).size().x + 18.0);
            }
            m
        });
        self.widths[c] = w.clamp(40.0, 900.0);
    }

    fn apply_acts(&mut self, ui: &egui::Ui, acts: Vec<Act>) {
        let ctx = ui.ctx().clone();
        let copy = |text: String, what: &'static str| {
            ctx.copy_text(text);
            kit::toast(&ctx, kit::Kind::Ok, what);
        };
        for a in acts {
            match a {
                Act::Commit(dr, dc) => {
                    // A renamed column keeps the cursor where it is.
                    let head = matches!(self.edit, Some(Edit::Header(_)));
                    self.commit_edit();
                    if !head && (dr != 0 || dc != 0) {
                        self.move_sel(dr, dc, false);
                    }
                    ctx.memory_mut(|m| m.request_focus(grid_id()));
                }
                Act::Cancel => {
                    self.cancel_edit();
                    ctx.memory_mut(|m| m.request_focus(grid_id()));
                }
                Act::EditCell => self.begin_edit(None),
                Act::EditHeader(c) => self.begin_header_edit(c),
                Act::Sort(c, dir) => {
                    self.commit_edit();
                    self.spec.set_keys(dir.map(|d| (c, d)).into_iter().collect());
                    self.spec_at = -1.0;
                }
                Act::SortAdd(c) => self.cycle_sort(c, true),
                Act::Fit(c) => self.fit_col(ui, c),
                Act::CopyCell(r, c) => {
                    let s = self.table.cell(r, c).to_string();
                    self.keep_copied(Some(&s));
                    copy(s, t("Đã sao chép ô"));
                }
                Act::CopyRow(r) => copy(self.copy_row(r), t("Đã sao chép dòng (TSV)")),
                Act::CopyCol(c) => copy(self.copy_col(c), t("Đã sao chép cột")),
                Act::CopyIn(c) => {
                    let (list, n) = sql_in_list(self.view.iter().map(|&r| self.table.cell(r as usize, c)), self.opts.dialect);
                    if n == 0 {
                        kit::toast(&ctx, kit::Kind::Info, t("Cột không có giá trị nào trong các dòng đang hiện"));
                    } else {
                        ctx.copy_text(list);
                        kit::toast(&ctx, kit::Kind::Ok, tf(format!("Đã sao chép danh sách IN gồm {} giá trị", fmt_count(n))));
                    }
                }
                Act::FilterBy(c, v, not) => {
                    self.spec.query = value_filter(&v, not);
                    self.spec.col = Some(c);
                    self.spec_at = -1.0;
                }
                Act::InsRow(below) => self.insert_row(below),
                Act::DupRow => self.duplicate_rows(&ctx),
                Act::DelRow => self.delete_row(&ctx),
                Act::InsCol(at) => self.insert_col(at),
                Act::DelCol(c) => self.delete_col(&ctx, c),
                Act::MoveCol(c, to) => self.move_col(c, to),
                Act::SelCol(c) => {
                    if let Some(&r) = self.view.first() {
                        self.select(r as usize, c);
                        self.select_lines(true);
                        ctx.memory_mut(|m| m.request_focus(grid_id()));
                    }
                }
                Act::Goto => self.open_goto(),
                Act::ClearCell => self.clear_sel(),
                Act::CopySel => self.copy_sel(&ctx),
                Act::CopyHead => self.copy_with_headers(&ctx),
                Act::FillDown => self.fill_down_toast(&ctx),
                Act::Paste => {
                    self.paste_wait = Some((ctx.input(|i| i.time), true));
                    ctx.send_viewport_cmd(egui::ViewportCommand::RequestPaste);
                    ctx.request_repaint();
                }
            }
        }
    }

    // ----- input -----

    fn inputs(&mut self, ctx: &egui::Context, now: f64) {
        let dropped: Vec<PathBuf> = ctx.input(|i| i.raw.dropped_files.iter().map(|f| f.path().to_path_buf()).filter(|p| !p.as_os_str().is_empty()).collect());
        if self.pending.is_some() || self.goto.is_some() {
            return;
        }
        if let Some(path) = dropped.into_iter().next() {
            self.guard(ctx, Pending::Open(path));
            return;
        }
        let focus = ctx.memory(|m| m.focused());
        let free = focus.is_none() || focus == Some(grid_id());
        if ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, Key::O)) {
            self.pick(ctx);
        }
        if self.has_data() && ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, Key::F)) {
            self.commit_edit();
            self.tab = Tab::Grid;
            ctx.memory_mut(|m| m.request_focus(filter_id()));
        }
        if self.has_data() && ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, Key::G)) {
            self.open_goto();
            return;
        }
        let (cmd, shift) = (egui::Modifiers::COMMAND, egui::Modifiers::SHIFT);
        if free && self.edit.is_none() {
            // Most specific first: Ctrl+Shift+Z would also match Ctrl+Z.
            if ctx.input_mut(|i| i.consume_key(cmd | shift, Key::Z) || i.consume_key(cmd, Key::Y)) {
                if !self.redo.is_empty() {
                    self.redo_last(ctx);
                }
            } else if ctx.input_mut(|i| i.consume_key(cmd, Key::Z)) && !self.undo.is_empty() {
                self.undo_last(ctx);
            }
        }
        if self.tab == Tab::Source && ctx.input_mut(|i| i.consume_key(cmd, Key::Enter)) {
            self.load_src(ctx);
        }
        if self.tab == Tab::Export {
            if ctx.input_mut(|i| i.consume_key(cmd, Key::S)) {
                self.save_output(ctx);
            }
            if ctx.input_mut(|i| i.consume_key(cmd | shift, Key::C)) {
                self.copy_output(ctx);
            }
        } else if self.has_data() && self.tab != Tab::Source {
            if ctx.input_mut(|i| i.consume_key(cmd | shift, Key::S)) {
                self.save_table(ctx, true);
            } else if ctx.input_mut(|i| i.consume_key(cmd, Key::S)) {
                self.save_table(ctx, false);
            }
            if ctx.input_mut(|i| i.consume_key(cmd, Key::H)) {
                self.commit_edit();
                self.tab = Tab::Grid;
                self.show_replace = !self.show_replace;
                if self.show_replace {
                    ctx.memory_mut(|m| m.request_focus(filter_id()));
                }
            }
        }
        let waiting = self.paste_wait.filter(|(t0, _)| now - t0 < 3.0);
        if waiting.is_none() {
            self.paste_wait = None;
        }
        if waiting.is_some() || (free && self.tab != Tab::Source && self.edit.is_none()) {
            let pasted = ctx.input_mut(|i| {
                let mut got = None;
                i.events.retain(|e| match e {
                    egui::Event::Paste(s) if got.is_none() => {
                        got = Some(s.clone());
                        false
                    }
                    _ => true,
                });
                got
            });
            if let Some(s) = pasted {
                self.paste_wait = None;
                let into_cells = waiting.is_some_and(|w| w.1);
                if !self.has_data() || (waiting.is_some() && !into_cells) {
                    self.guard(ctx, Pending::Text(Arc::new(s), t("Dán từ clipboard").to_string()));
                } else if self.sel.is_some() || self.table.rows.is_empty() {
                    self.paste_cells(ctx, &s);
                } else {
                    kit::toast(ctx, kit::Kind::Info, t("Chọn một ô để dán vào, hoặc bấm Dán để thay cả bảng"));
                }
            }
        }
    }

    /// Arrow keys, Tab, paging, editing and copying while the grid has the keyboard focus.
    /// Shift with a move key grows a block selection; Ctrl+arrow jumps to the edge.
    fn grid_keys(&mut self, ctx: &egui::Context) {
        let n = self.view.len();
        let cols = self.table.cols();
        if n == 0 || cols == 0 {
            return;
        }
        if self.sel_vpos().is_none() {
            self.select(self.view[0] as usize, 0);
        }
        let page = ((ctx.content_rect().height() / ROW_H) as i32 - 4).max(1);
        let (none, cmd, shift) = (egui::Modifiers::NONE, egui::Modifiers::COMMAND, egui::Modifiers::SHIFT);
        // (rows, cols, Tab-like wrap) moves and (view row, column) jumps, each with "extend".
        let mut mv: Option<(i32, i32, bool, bool)> = None;
        let mut jump: Option<(Option<usize>, Option<usize>, bool)> = None;
        let (mut edit, mut clear, mut copy, mut cut, mut all, mut fill) = (false, false, false, false, false, false);
        let mut typed: Option<String> = None;
        let mut lines: Option<bool> = None;
        // Before anything that a plain Ctrl pattern could take.
        if ctx.input_mut(|i| i.consume_key(cmd | shift, Key::C)) {
            self.copy_with_headers(ctx);
        }
        ctx.input_mut(|i| {
            if i.consume_key(cmd, Key::Space) {
                lines = Some(true);
            } else if i.consume_key(shift, Key::Space) {
                lines = Some(false);
            }
            // Shifted and Ctrl variants first: a plain pattern also matches an extra Shift.
            for (m, ext) in [(cmd | shift, true), (cmd, false)] {
                if jump.is_some() {
                    break;
                }
                jump = if i.consume_key(m, Key::ArrowUp) {
                    Some((Some(0), None, ext))
                } else if i.consume_key(m, Key::ArrowDown) {
                    Some((Some(n - 1), None, ext))
                } else if i.consume_key(m, Key::ArrowLeft) {
                    Some((None, Some(0), ext))
                } else if i.consume_key(m, Key::ArrowRight) {
                    Some((None, Some(cols - 1), ext))
                } else if i.consume_key(m, Key::Home) {
                    Some((Some(0), Some(0), ext))
                } else if i.consume_key(m, Key::End) {
                    Some((Some(n - 1), Some(cols - 1), ext))
                } else {
                    None
                };
            }
            if jump.is_some() {
            } else if i.consume_key(cmd, Key::A) {
                all = true;
            } else if i.consume_key(cmd, Key::D) {
                fill = true;
            } else if i.consume_key(shift, Key::Tab) {
                mv = Some((0, -1, true, false));
            } else if i.consume_key(none, Key::Tab) {
                mv = Some((0, 1, true, false));
            } else {
                for (m, ext) in [(shift, true), (none, false)] {
                    if mv.is_some() || jump.is_some() {
                        break;
                    }
                    if i.consume_key(m, Key::ArrowUp) {
                        mv = Some((-1, 0, false, ext));
                    } else if i.consume_key(m, Key::ArrowDown) {
                        mv = Some((1, 0, false, ext));
                    } else if i.consume_key(m, Key::ArrowLeft) {
                        mv = Some((0, -1, false, ext));
                    } else if i.consume_key(m, Key::ArrowRight) {
                        mv = Some((0, 1, false, ext));
                    } else if i.consume_key(m, Key::PageUp) {
                        mv = Some((-page, 0, false, ext));
                    } else if i.consume_key(m, Key::PageDown) {
                        mv = Some((page, 0, false, ext));
                    } else if i.consume_key(m, Key::Home) {
                        jump = Some((None, Some(0), ext));
                    } else if i.consume_key(m, Key::End) {
                        jump = Some((None, Some(cols - 1), ext));
                    }
                }
                if mv.is_none() && jump.is_none() {
                    if i.consume_key(none, Key::Enter) || i.consume_key(none, Key::F2) {
                        edit = true;
                    } else if i.consume_key(none, Key::Delete) || i.consume_key(none, Key::Backspace) {
                        clear = true;
                    }
                }
            }
            i.events.retain(|e| match e {
                egui::Event::Copy => {
                    copy = true;
                    false
                }
                egui::Event::Cut => {
                    cut = true;
                    false
                }
                // The space of the shortcut is not typed into the cell.
                egui::Event::Text(s) if lines.is_some() && s == " " => false,
                egui::Event::Text(s) if typed.is_none() && !s.chars().any(char::is_control) => {
                    typed = Some(s.clone());
                    false
                }
                _ => true,
            });
        });
        if let Some((dr, dc, wrap, ext)) = mv {
            // Arrow keys stop at the edge; Tab wraps to the next (or previous) row.
            let (_, c) = self.sel_vpos().unwrap_or((0, 0));
            let at_edge = (dc > 0 && c + 1 >= cols) || (dc < 0 && c == 0);
            if !at_edge || wrap {
                self.move_sel(dr, dc, ext);
            }
        }
        if let Some((row, col, ext)) = jump {
            let (vp, c) = self.sel_vpos().unwrap_or((0, 0));
            self.jump_sel(row.unwrap_or(vp), col.unwrap_or(c), ext);
        }
        if all {
            self.select_all();
        }
        if let Some(columns) = lines {
            self.select_lines(columns);
        }
        if fill {
            self.fill_down_toast(ctx);
        }
        if edit {
            self.begin_edit(None);
        } else if let Some(s) = typed {
            self.begin_edit(Some(s));
        }
        if copy || cut {
            self.copy_sel(ctx);
        }
        if clear || cut {
            self.clear_sel();
        }
    }

    fn copy_output(&mut self, ctx: &egui::Context) {
        if !self.has_data() {
            return;
        }
        let key = self.out_key_now();
        match self.out.as_ref().filter(|o| o.key == key) {
            Some(o) => {
                ctx.copy_text((*o.text).clone());
                kit::toast(ctx, kit::Kind::Ok, tf(format!("Đã sao chép {}", fmt_size(o.text.len() as u64))));
            }
            None => kit::toast(ctx, kit::Kind::Info, t("Kết quả đang được tạo, thử lại sau giây lát")),
        }
    }

    fn save_output(&mut self, ctx: &egui::Context) {
        if !self.has_data() {
            return;
        }
        let key = self.out_key_now();
        let Some(text) = self.out.as_ref().filter(|o| o.key == key).map(|o| o.text.clone()) else {
            kit::toast(ctx, kit::Kind::Info, t("Kết quả đang được tạo, thử lại sau giây lát"));
            return;
        };
        let ext = out_ext(&self.opts);
        let stem = self.path.as_ref().and_then(|p| p.file_stem()).map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "table".into());
        let mut d = rfd::FileDialog::new().set_title(t("Lưu kết quả chuyển đổi")).set_file_name(format!("{stem}.{ext}")).add_filter(ext.to_uppercase(), &[ext]).add_filter(t("Tất cả file"), &["*"]);
        if let Some(dir) = self.path.as_ref().and_then(|p| p.parent()).or_else(|| self.recent.first().and_then(|r| Path::new(r).parent())) {
            d = d.set_directory(dir);
        }
        let Some(path) = d.save_file() else { return };
        let data: Cow<str> = if self.opts.fmt == Fmt::Csv && self.opts.bom { Cow::Owned(format!("\u{feff}{text}")) } else { Cow::Borrowed(text.as_str()) };
        match crate::theme::write_atomic(&path, &data) {
            Ok(()) => {
                let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                kit::toast(ctx, kit::Kind::Ok, tf(format!("Đã lưu {name}")));
                // Only a CSV of every row with its header keeps all the edits; a filtered subset,
                // JSON, SQL and the like do not count as saving the table.
                let whole = self.opts.fmt == Fmt::Csv && (!self.opts.only_view || self.view.len() == self.table.rows.len()) && (self.opts.csv_header || !writes_header(self.header, &self.table.headers));
                if whole && key.rev == self.rev {
                    self.dirty = false;
                    self.clean_len = self.undo.len();
                }
            }
            Err(e) => kit::toast(ctx, kit::Kind::Error, tf(format!("Không lưu được file: {e}"))),
        }
    }

    // ----- drawing -----

    /// Screenshot runs only: `DEVSUITE_TABLE_SHOT` fills the page with made-up rows and opens one
    /// state: grid, block, filter, sort2, nomatch, replace, edit, source, stats, csv, json, md, sql, html,
    /// goto, overwrite, delcol, or big (200k rows, the last ones in view).
    fn shot_setup(&mut self) {
        static ONCE: std::sync::Once = std::sync::Once::new();
        ONCE.call_once(|| {
            if std::env::var_os("DEVSUITE_NATIVE_SHOT").is_none() {
                return;
            }
            let Ok(what) = std::env::var("DEVSUITE_TABLE_SHOT") else { return };
            let mut s = String::from("id,name,city,joined,score,\"note\nfrom import\",active\n");
            for i in 1..=if what == "big" { 200_000 } else { 80 } {
                let city = ["Hà Nội", "Đà Nẵng", "\"Cần Thơ, VN\"", "Huế"][i % 4];
                let note = ["", "gọi lại tuần sau", "\"đã gửi hợp đồng qua email, chờ khách ký và gửi lại bản gốc trước cuối tháng\""][i % 3];
                let _ = writeln!(s, "{i},Khách hàng {i},{city},2024-{:02}-{:02},{}.5,{note},{}", i % 12 + 1, i % 28 + 1, i * 7 % 100, i % 2 == 0);
            }
            let raw = Arc::new(s);
            let table = Table::from_records(parse_records(&raw, b','), true);
            self.set_table(table, "khach-hang.csv".into(), None, Some(raw), b',', 3);
            self.enc = "UTF-8";
            self.select(3, 1);
            self.opts.fmt = match what.as_str() {
                "json" => Fmt::Json,
                "md" => Fmt::Markdown,
                "sql" => Fmt::Sql,
                "html" => Fmt::Html,
                _ => Fmt::Csv,
            };
            match what.as_str() {
                "block" => {
                    self.anchor = Some((9, 4));
                    let old = self.set_cell_raw(0, 1, "Đã sửa".into());
                    self.push(Op::Cell { r: 0, c: 1, old });
                }
                "filter" => {
                    self.spec = Spec { query: ">50".into(), col: Some(4), sort: Some((4, true)), ..Default::default() };
                }
                "sort2" => {
                    self.spec.set_keys(vec![(2, false), (4, true)]);
                }
                "nomatch" => self.spec.query = "không có".into(),
                "replace" => {
                    self.spec.query = "khách".into();
                    self.show_replace = true;
                }
                "edit" => self.begin_edit(None),
                "goto" => {
                    self.goto = Some(("200".into(), self.find_row("200").err()));
                    self.goto_focus = true;
                }
                "overwrite" => self.pending = Some(Pending::Overwrite),
                "delcol" => self.pending = Some(Pending::DelCol(5, 54)),
                "big" => {
                    self.select(199_999, 1);
                    self.reveal = true;
                }
                "source" => self.tab = Tab::Source,
                "stats" => self.tab = Tab::Stats,
                "csv" | "json" | "md" | "sql" | "html" => self.tab = Tab::Export,
                _ => {}
            }
        });
    }

    pub fn ui(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let ctx = ui.ctx().clone();
        let now = ctx.input(|i| i.time);
        show_load_problems(&ctx);
        self.shot_setup();
        self.pump(&ctx);
        self.inputs(&ctx, now);
        self.jobs(&ctx, now);

        let full = ui.available_rect_before_wrap();
        let status_h = 24.0;
        let main = egui::Rect::from_min_max(full.min, egui::pos2(full.max.x, (full.max.y - status_h).max(full.min.y)));
        let bar = egui::Rect::from_min_max(egui::pos2(full.min.x, main.max.y), full.max);
        ui.scope_builder(egui::UiBuilder::new().max_rect(main), |ui| {
            egui::Frame::new().inner_margin(egui::Margin { left: 12, right: 12, top: 8, bottom: 8 }).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.spacing_mut().item_spacing.y = 6.0;
                // Bars: every control (combo boxes, check boxes) as tall as the buttons, so the first
                // one of a line does not sit higher than the rest.
                let h = std::mem::replace(&mut ui.spacing_mut().interact_size.y, CTRL_H);
                self.top_bar(ui, p, &ctx);
                self.sub_bar(ui, p, &ctx, now);
                ui.spacing_mut().interact_size.y = h;
                let body = ui.available_rect_before_wrap();
                self.body(ui, p, &ctx);
                if ctx.input(|i| !i.raw.hovered_files.is_empty()) {
                    let r = body.shrink(4.0);
                    // Nearly opaque: the table under it made the text unreadable.
                    ui.painter().rect(r, 10.0, kit::mix(p.bg, p.accent, 0.1).gamma_multiply(0.95), Stroke::new(2.0, p.accent), egui::StrokeKind::Inside);
                    ui.painter().text(r.center(), egui::Align2::CENTER_CENTER, t("Thả file CSV / TSV vào đây để mở"), FontId::proportional(15.0), p.fg);
                }
            });
        });
        ui.scope_builder(egui::UiBuilder::new().max_rect(bar), |ui| self.status(ui, p));
        self.modal(&ctx, p);
        self.persist();
        if self.busy() {
            ctx.request_repaint_after(Duration::from_millis(80));
        }
    }

    fn top_bar(&mut self, ui: &mut egui::Ui, p: &Palette, ctx: &egui::Context) {
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            let before = self.tab;
            kit::tabs(ui, p, &mut self.tab, &[(Tab::Grid, t("Bảng")), (Tab::Source, t("Văn bản nguồn")), (Tab::Stats, t("Thống kê cột")), (Tab::Export, t("Chuyển đổi"))]);
            if self.tab != before {
                self.commit_edit();
            }
            // The file buttons beside the tabs: with labels when there is room, else as icons with the
            // rarer ones in a menu (a line of their own took a row away from the table).
            let data = self.has_data();
            let busy = self.save_job.is_some();
            let save_l = if busy { t("Đang lưu…") } else { t("Lưu") };
            let mut need = vec![btn_w(ui, t("Mở file")), btn_w(ui, t("Dán")), 24.0];
            if !self.recent.is_empty() {
                need.push(CTRL_H);
            }
            if data {
                need.extend([btn_w(ui, save_l), btn_w(ui, t("Lưu thành…")), btn_w(ui, t("Đóng"))]);
            }
            let room = ui.available_size_before_wrap().x - 6.0;
            let tight = room < row_w(&need, 6.0);
            if room >= if tight { row_w(&[CTRL_H, CTRL_H, CTRL_H, CTRL_H, 24.0], 6.0) } else { 0.0 } {
                ui.add_space(6.0);
            } else {
                new_line(ui);
            }
            let label = |s: &'static str| if tight { "" } else { s };
            let mut cmd: Option<FileCmd> = None;
            if kit::btn(ui, p, "folder", label(t("Mở file"))).on_hover_text(t("Mở file CSV / TSV  (Ctrl+O)")).clicked() {
                cmd = Some(FileCmd::Pick);
            }
            if !tight && !self.recent.is_empty() {
                let rb = kit::btn(ui, p, "history", "").on_hover_text(t("File gần đây"));
                egui::Popup::menu(&rb).show(|ui| self.recent_menu(ui, &mut cmd));
            }
            if kit::btn(ui, p, "copy", label(t("Dán"))).on_hover_text(t("Dán bảng từ clipboard, thay bảng hiện tại  (Ctrl+V)")).clicked() {
                cmd = Some(FileCmd::Paste);
            }
            if data {
                let tip = match &self.path {
                    Some(path) => tf(format!("Lưu bảng vào {}  (Ctrl+S)", path.display())),
                    None => t("Lưu bảng thành file CSV / TSV  (Ctrl+S)").to_string(),
                };
                let save = ui.add_enabled(!busy, |ui: &mut egui::Ui| kit::btn(ui, p, "save", label(save_l)));
                if save.on_hover_text(tip).on_disabled_hover_text(t("Đang lưu…")).clicked() {
                    cmd = Some(FileCmd::Save(false));
                }
                if !tight {
                    let save_as = ui.add_enabled(!busy, |ui: &mut egui::Ui| kit::btn(ui, p, "save", t("Lưu thành…")));
                    if save_as.on_hover_text(t("Lưu bảng ra file khác  (Ctrl+Shift+S)")).on_disabled_hover_text(t("Đang lưu…")).clicked() {
                        cmd = Some(FileCmd::Save(true));
                    }
                    if kit::btn(ui, p, "x", t("Đóng")).on_hover_text(t("Đóng bảng hiện tại")).clicked() {
                        cmd = Some(FileCmd::Close);
                    }
                }
            }
            if tight && (data || !self.recent.is_empty()) {
                let more = kit::btn(ui, p, "more", "").on_hover_text(t("Thao tác khác"));
                egui::Popup::menu(&more).show(|ui| {
                    if data {
                        if ui.add_enabled(!busy, egui::Button::new(t("Lưu thành…")).shortcut_text("Ctrl+Shift+S")).clicked() {
                            cmd = Some(FileCmd::Save(true));
                            ui.close();
                        }
                        if ui.button(t("Đóng bảng hiện tại")).clicked() {
                            cmd = Some(FileCmd::Close);
                            ui.close();
                        }
                    }
                    if !self.recent.is_empty() {
                        if data {
                            ui.separator();
                        }
                        ui.label(RichText::new(t("File gần đây")).size(12.0).color(p.fg3));
                        self.recent_menu(ui, &mut cmd);
                    }
                });
            }
            match cmd {
                Some(FileCmd::Pick) => self.pick(ctx),
                Some(FileCmd::Open(path)) => self.guard(ctx, Pending::Open(PathBuf::from(path))),
                Some(FileCmd::ClearRecent) => self.recent.clear(),
                Some(FileCmd::Paste) => {
                    self.paste_wait = Some((ctx.input(|i| i.time), false));
                    ctx.send_viewport_cmd(egui::ViewportCommand::RequestPaste);
                    ctx.request_repaint();
                }
                Some(FileCmd::Save(save_as)) => self.save_table(ctx, save_as),
                Some(FileCmd::Close) => self.guard(ctx, Pending::Clear),
                None => {}
            }
            let _ = kit::icon_btn(ui, p, "help", &format!("{}\n{}\n{}", t(KEYS_HELP), t("Shift+nhấp tiêu đề cột   Sắp xếp thêm theo cột đó"), t("Ctrl+Shift+C (tab Bảng)   Sao chép vùng chọn kèm tiêu đề")));
        });
    }

    fn recent_menu(&self, ui: &mut egui::Ui, cmd: &mut Option<FileCmd>) {
        for path in &self.recent {
            let name = kit::elide_middle(ui, &file_name(path), 320.0, 13.0);
            if ui.button(name).on_hover_text(path).clicked() {
                *cmd = Some(FileCmd::Open(path.clone()));
                ui.close();
            }
        }
        ui.separator();
        if ui.button(t("Xoá danh sách gần đây")).clicked() {
            *cmd = Some(FileCmd::ClearRecent);
            ui.close();
        }
    }

    fn sub_bar(&mut self, ui: &mut egui::Ui, p: &Palette, ctx: &egui::Context, now: f64) {
        match self.tab {
            Tab::Grid if self.has_data() => self.grid_bar(ui, p, ctx, now),
            Tab::Source => self.source_bar(ui, p, ctx),
            Tab::Export if self.has_data() => self.export_bar(ui, p, ctx),
            _ => {}
        }
    }

    fn grid_bar(&mut self, ui: &mut egui::Ui, p: &Palette, ctx: &egui::Context, now: f64) {
        const FCOL_W: f32 = 130.0;
        let mut filter_w = 260.0;
        // The edit buttons: on the filter's line when there is room, else on a line of their own under
        // the replace box, which belongs with the filter. Where even that is too narrow the icons
        // stay beside the check box.
        let (mut inline, mut tools_up) = (true, false);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            // The box takes what the rest of its line leaves (icon, column, separator, check box).
            let header_w = text_w(ui, t("Dòng đầu là tiêu đề")) + 32.0;
            let menus = [t("Chèn"), t("Xoá"), t("Dọn dữ liệu")].map(|l| format!("{l} ▾"));
            let tools_w = row_w(&[CTRL_H; 3], 6.0);
            let edit_w = row_w(&[btn_w(ui, &menus[0]), btn_w(ui, &menus[1]), btn_w(ui, &menus[2]), tools_w], 6.0);
            let line_w = ui.available_width();
            let left = line_w - row_w(&[24.0, FCOL_W + 16.0, 13.0, header_w], 6.0) - 6.0;
            // Narrower when that keeps the edit buttons (and their separator) on the same line.
            let with_edit = left - edit_w - 27.0;
            let w = if with_edit >= 160.0 {
                with_edit.min(260.0)
            } else if left >= 140.0 {
                left.min(260.0)
            } else {
                // The check box goes to the next line: the box can have its room.
                (line_w - row_w(&[24.0, FCOL_W], 6.0) - 8.0).clamp(140.0, 260.0)
            };
            filter_w = w;
            let cond = parse_cond(&self.spec.query).is_some();
            let cond_w = if cond { text_w(ui, t("Điều kiện")) + 12.0 } else { 0.0 };
            let r = ui.add(
                egui::TextEdit::singleline(&mut self.spec.query)
                    .id(filter_id())
                    .hint_text(t("Lọc dòng…  (Ctrl+F)"))
                    .desired_width(w)
                    .margin(egui::Margin { left: 8, right: (32.0 + cond_w).min(100.0) as i8, top: 4, bottom: 4 })
                    .min_size(egui::vec2(0.0, CTRL_H))
                    .align(egui::Align2::LEFT_CENTER),
            );
            let r = r.on_hover_text(t(FILTER_HELP));
            if r.changed() {
                self.spec_at = now;
            }
            if r.has_focus() && ui.input(|i| i.key_pressed(Key::Escape)) && !self.spec.query.is_empty() {
                self.spec.query.clear();
                self.spec_at = -1.0;
            }
            if r.lost_focus() && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::Enter)) {
                // On to the rows found, without reaching for the mouse.
                self.spec_at = -1.0;
                ui.memory_mut(|m| m.request_focus(grid_id()));
            }
            // Inside the box, so the controls after it do not jump while typing.
            if !self.spec.query.is_empty() {
                let inner = r.rect.shrink2(egui::vec2(4.0, 0.0));
                let mut over = ui.new_child(egui::UiBuilder::new().id_salt("tbt-fclear").max_rect(inner).layout(egui::Layout::right_to_left(egui::Align::Center)));
                over.spacing_mut().item_spacing.x = 4.0;
                if kit::icon_btn(&mut over, p, "x", t("Bỏ lọc")).clicked() {
                    self.spec.query.clear();
                    self.spec_at = -1.0;
                }
                if cond {
                    kit::badge(&mut over, p, t("Điều kiện")).on_hover_text(t(FILTER_HELP));
                }
            }
            if kit::icon_btn_on(ui, p, "swap", t("Tìm và thay thế  (Ctrl+H)"), self.show_replace).clicked() {
                self.show_replace = !self.show_replace;
            }
            let mut col = self.spec.col;
            let label = match col {
                Some(c) => self.table.headers.get(c).map_or_else(|| t("Mọi cột").to_string(), |h| short_line(h, 14)),
                None => t("Mọi cột").to_string(),
            };
            egui::ComboBox::from_id_salt("tbt-fcol").width(FCOL_W).height(360.0).selected_text(label).show_ui(ui, |ui| {
                ui.selectable_value(&mut col, None, t("Mọi cột"));
                for (c, h) in self.table.headers.iter().enumerate() {
                    ui.selectable_value(&mut col, Some(c), short_line(h, 40));
                }
            });
            if col != self.spec.col {
                self.spec.col = col;
                self.spec_at = -1.0;
            }
            sep_or_line(ui, p, header_w);
            let mut hdr = self.header;
            if ui.checkbox(&mut hdr, t("Dòng đầu là tiêu đề")).on_hover_text(t("Dùng dòng đầu tiên làm tên cột")).changed() {
                self.click_header(ctx);
            }
            let room = ui.available_size_before_wrap().x - 13.0 - 6.0;
            inline = room >= edit_w;
            tools_up = !inline && line_w < edit_w && room >= tools_w;
            if inline || tools_up {
                kit::tb_sep(ui, p);
            }
            if inline {
                self.edit_menus(ui, p, ctx);
            }
            if inline || tools_up {
                self.edit_tools(ui, p, ctx);
            }
        });
        if self.show_replace {
            self.replace_bar(ui, p, ctx, filter_w);
        }
        if !inline {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                self.edit_menus(ui, p, ctx);
                if !tools_up {
                    self.edit_tools(ui, p, ctx);
                }
            });
        }
    }

    /// Insert, Delete and Clean up. Rows and columns share a menu each for adding and deleting: two
    /// "Row" buttons told apart only by their icon were easy to mix up.
    fn edit_menus(&mut self, ui: &mut egui::Ui, p: &Palette, ctx: &egui::Context) {
        let menus = [t("Chèn"), t("Xoá"), t("Dọn dữ liệu")].map(|l| format!("{l} ▾"));
        // A cell of a row the filter hides is not there to delete.
        let has_sel = self.sel_vpos().is_some();
        let mut acts: Vec<Act> = Vec::new();
        let mut item = |ui: &mut egui::Ui, on: bool, label: &str, act: Act| {
            if ui.add_enabled(on, egui::Button::new(label)).clicked() {
                acts.push(act);
                ui.close();
            }
        };
        let ins = kit::btn(ui, p, "plus", &menus[0]).on_hover_text(t("Chèn dòng hoặc cột cạnh ô đang chọn"));
        egui::Popup::menu(&ins).show(|ui| {
            let (l, r) = self.sel.map_or((0, self.table.cols()), |(_, c)| (c, c + 1));
            item(ui, true, t("Chèn dòng phía trên"), Act::InsRow(false));
            item(ui, true, t("Chèn dòng phía dưới"), Act::InsRow(true));
            item(ui, has_sel, &self.dup_rows_label(), Act::DupRow);
            ui.separator();
            item(ui, true, t("Chèn cột bên trái"), Act::InsCol(l));
            item(ui, true, t("Chèn cột bên phải"), Act::InsCol(r));
        });
        let del = ui.add_enabled(has_sel, |ui: &mut egui::Ui| kit::btn(ui, p, "trash", &menus[1]));
        let del = del.on_hover_text(t("Xoá dòng hoặc cột đang chọn")).on_disabled_hover_text(t("Chọn một ô trước"));
        egui::Popup::menu(&del).show(|ui| {
            item(ui, true, &self.del_rows_label(), Act::DelRow);
            if let Some((_, c)) = self.sel {
                item(ui, self.table.cols() > 1, t("Xoá cột"), Act::DelCol(c));
            }
        });
        let cb = kit::btn(ui, p, "sliders", &menus[2]).on_hover_text(t("Cắt khoảng trắng, xoá dòng trống hoặc dòng trùng lặp trong cả bảng (Ctrl+Z để hoàn tác)"));
        let mut clean: Option<Clean> = None;
        egui::Popup::menu(&cb).show(|ui| {
            for (what, label) in [(Clean::Trim, t("Cắt khoảng trắng đầu / cuối ô")), (Clean::Blank, t("Xoá dòng trống")), (Clean::Dupes, t("Xoá dòng trùng lặp (giữ dòng đầu)"))] {
                if ui.button(label).clicked() {
                    clean = Some(what);
                    ui.close();
                }
            }
        });
        self.apply_acts(ui, acts);
        if let Some(what) = clean {
            self.clean(ctx, what);
        }
    }

    /// Go to row, undo and redo.
    fn edit_tools(&mut self, ui: &mut egui::Ui, p: &Palette, ctx: &egui::Context) {
        if kit::btn(ui, p, "hash", "").on_hover_text(t("Tới dòng theo số  (Ctrl+G)")).clicked() {
            self.open_goto();
        }
        let undo = ui.add_enabled(!self.undo.is_empty(), |ui: &mut egui::Ui| kit::btn(ui, p, "history", ""));
        if undo.on_hover_text(t("Hoàn tác thay đổi gần nhất  (Ctrl+Z)")).on_disabled_hover_text(t("Không còn gì để hoàn tác")).clicked() {
            self.undo_last(ctx);
        }
        let redo = ui.add_enabled(!self.redo.is_empty(), |ui: &mut egui::Ui| kit::btn(ui, p, "refresh", ""));
        if redo.on_hover_text(t("Làm lại thay đổi vừa hoàn tác  (Ctrl+Y)")).on_disabled_hover_text(t("Không còn gì để làm lại")).clicked() {
            self.redo_last(ctx);
        }
    }

    /// Find (the filter text) and replace in the shown rows.
    fn replace_bar(&mut self, ui: &mut egui::Ui, p: &Palette, ctx: &egui::Context, w: f32) {
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            ui.add(
                egui::TextEdit::singleline(&mut self.replace_with)
                    .hint_text(t("Thay bằng…"))
                    .desired_width(w)
                    .margin(egui::Margin::symmetric(8, 4))
                    .min_size(egui::vec2(0.0, CTRL_H))
                    .align(egui::Align2::LEFT_CENTER),
            );
            let query = self.spec.query.trim().to_string();
            let ready = self.applied.as_ref() == Some(&self.spec);
            let cond = parse_cond(&query).is_some();
            let can = !query.is_empty() && ready && !self.view.is_empty() && !cond;
            let tip = if cond { t("Bộ lọc đang là điều kiện (=, >, <, !…), không phải chữ cần tìm") } else { t("Thay chữ đang lọc (không phân biệt hoa thường) trong các dòng đang hiện; Ctrl+Z để hoàn tác") };
            let b = ui.add_enabled(can, |ui: &mut egui::Ui| kit::btn(ui, p, "swap", t("Thay tất cả")));
            if b.on_hover_text(tip).on_disabled_hover_text(tip).clicked() {
                let n = self.replace_all();
                if n == 0 {
                    kit::toast(ctx, kit::Kind::Info, t("Không có ô nào để thay"));
                } else {
                    kit::toast(ctx, kit::Kind::Ok, tf(format!("Đã thay trong {} ô (Ctrl+Z để hoàn tác)", fmt_count(n))));
                }
            }
            let scope = match self.spec.col.and_then(|c| self.table.headers.get(c)) {
                Some(h) => tf(format!("Tìm “{}” trong cột {}", short(&query, 24), short_line(h, 18))),
                None => tf(format!("Tìm “{}” trong mọi cột", short(&query, 24))),
            };
            let hint = if query.is_empty() { t("Gõ chữ cần tìm vào ô lọc phía trên").to_string() } else { scope };
            ui.label(RichText::new(hint).color(p.fg3));
        });
    }

    fn source_bar(&mut self, ui: &mut egui::Ui, p: &Palette, ctx: &egui::Context) {
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            ui.label(RichText::new(t("Phân cách")).color(p.fg2));
            kit::seg(ui, p, &mut self.in_delim, &[(InDelim::Auto, t("Tự động")), (InDelim::Comma, ","), (InDelim::Semi, ";"), (InDelim::Tab, "Tab"), (InDelim::Pipe, "|")]);
            let enc_w = text_w(ui, t("Bảng mã")) + 6.0 + 146.0;
            sep_or_line(ui, p, enc_w);
            ui.label(RichText::new(t("Bảng mã")).color(p.fg2)).on_hover_text(t("Cách đọc byte của file khi mở. Tự động: UTF-8, nếu không phải thì đoán Windows-1258 (tiếng Việt) hoặc Windows-1252. File có BOM luôn đọc theo BOM."));
            let before = self.in_enc;
            egui::ComboBox::from_id_salt("tbt-enc").width(130.0).selected_text(self.in_enc.label()).show_ui(ui, |ui| {
                for e in [InEnc::Auto, InEnc::Utf8, InEnc::Win1258, InEnc::Win1252] {
                    ui.selectable_value(&mut self.in_enc, e, e.label());
                }
            });
            if self.in_enc != before {
                // Read the open file again with the new encoding (asks first if edits would be lost).
                if let Some(path) = self.path.clone().filter(|_| self.has_data()) {
                    self.guard(ctx, Pending::Open(path));
                }
            }
            let mut hdr = self.header;
            if ui.checkbox(&mut hdr, t("Dòng đầu là tiêu đề")).changed() {
                self.click_header(ctx);
            }
            let btns = btn_w(ui, t("Nạp vào bảng")) + 6.0 + btn_w(ui, if self.src.is_empty() { t("Dùng ví dụ") } else { t("Xoá văn bản") });
            sep_or_line(ui, p, btns);
            if ui.add(kit::primary(t("Nạp vào bảng"), p).min_size(egui::vec2(0.0, 30.0))).on_hover_text(t("Phân tích văn bản và đưa vào bảng  (Ctrl+Enter)")).clicked() {
                self.load_src(ctx);
            }
            if !self.src.is_empty() && kit::btn(ui, p, "x", t("Xoá văn bản")).clicked() {
                self.src.clear();
            }
            if self.src.is_empty() && kit::btn(ui, p, "play", t("Dùng ví dụ")).clicked() {
                self.src = SAMPLE.to_string();
            }
        });
    }

    fn export_bar(&mut self, ui: &mut egui::Ui, p: &Palette, ctx: &egui::Context) {
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            kit::seg(ui, p, &mut self.opts.fmt, &[(Fmt::Csv, "CSV / TSV"), (Fmt::Json, "JSON"), (Fmt::Markdown, "Markdown"), (Fmt::Sql, "SQL INSERT"), (Fmt::Html, "HTML")]);
            let only_w = text_w(ui, t("Chỉ các dòng đang hiện")) + 32.0;
            sep_or_line(ui, p, only_w);
            ui.checkbox(&mut self.opts.only_view, t("Chỉ các dòng đang hiện"))
                .on_hover_text(t("Bật: theo bộ lọc và thứ tự sắp xếp hiện tại. Tắt: mọi dòng theo thứ tự gốc."));
        });
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            match self.opts.fmt {
                Fmt::Csv => {
                    ui.label(RichText::new(t("Phân cách")).color(p.fg2));
                    kit::seg(ui, p, &mut self.opts.delim, &[(b',', ","), (b';', ";"), (b'\t', "Tab"), (b'|', "|")]);
                    ui.checkbox(&mut self.opts.csv_header, t("Kèm dòng tiêu đề"));
                    ui.checkbox(&mut self.opts.crlf, t("Xuống dòng CRLF"));
                    ui.checkbox(&mut self.opts.bom, t("Thêm BOM khi lưu")).on_hover_text(t("Excel cần BOM để đọc đúng chữ có dấu trong file CSV UTF-8"));
                }
                Fmt::Json => {
                    kit::seg(ui, p, &mut self.opts.json_style, &[(JsonStyle::Pretty, t("Thụt lề")), (JsonStyle::Compact, t("Mỗi dòng một đối tượng")), (JsonStyle::Lines, "JSON Lines")]);
                    ui.checkbox(&mut self.opts.json_typed, t("Nhận kiểu dữ liệu"))
                        .on_hover_text(t("Cột chỉ có số thành số, true/false thành boolean, ô trống thành null; còn lại là chuỗi"));
                }
                Fmt::Sql => {
                    ui.label(RichText::new(t("Tên bảng")).color(p.fg2));
                    ui.add(egui::TextEdit::singleline(&mut self.opts.sql_table).hint_text("my_table").desired_width(150.0).min_size(egui::vec2(0.0, 30.0)).align(egui::Align2::LEFT_CENTER));
                    egui::ComboBox::from_id_salt("tbt-dialect").width(120.0).selected_text(self.opts.dialect.label()).show_ui(ui, |ui| {
                        for d in [Dialect::MySql, Dialect::Postgres, Dialect::Sqlite, Dialect::SqlServer] {
                            ui.selectable_value(&mut self.opts.dialect, d, d.label());
                        }
                    });
                    ui.checkbox(&mut self.opts.sql_batch, tf(format!("Gộp {SQL_BATCH} dòng mỗi lệnh")));
                    ui.checkbox(&mut self.opts.sql_create, t("Kèm CREATE TABLE"));
                    ui.checkbox(&mut self.opts.sql_null, t("Ô trống thành NULL"));
                }
                Fmt::Markdown => {
                    ui.label(RichText::new(t("Bảng Markdown kiểu GitHub; cột số được căn phải.")).color(p.fg2));
                }
                Fmt::Html => {
                    ui.label(RichText::new(t("Bảng HTML có <thead> và <tbody>; ký tự đặc biệt được thoát.")).color(p.fg2));
                }
            }
            self.export_actions(ui, p, ctx);
        });
    }

    /// Copy, Save and the size of the result: after the options when they fit there.
    fn export_actions(&mut self, ui: &mut egui::Ui, p: &Palette, ctx: &egui::Context) {
        let key = self.out_key_now();
        let done = self.out.as_ref().filter(|o| o.key == key);
        let ready = done.is_some();
        let info = done.map_or_else(|| t("Đang tạo…").to_string(), |o| tf(format!("{} · {} dòng văn bản", fmt_size(o.text.len() as u64), fmt_count(o.lines))));
        let need = row_w(&[text_w(ui, t("Sao chép")) + 24.0, btn_w(ui, t("Lưu file…")), text_w(ui, &info) + 21.0], 8.0);
        sep_or_line(ui, p, need);
        let copy = ui.add_enabled(ready, kit::primary(t("Sao chép"), p).min_size(egui::vec2(0.0, 30.0)));
        if copy.on_hover_text(t("Sao chép toàn bộ kết quả  (Ctrl+Shift+C)")).on_disabled_hover_text(t("Đang tạo…")).clicked() {
            self.copy_output(ctx);
        }
        let save = ui.add_enabled(ready, |ui: &mut egui::Ui| kit::btn(ui, p, "save", t("Lưu file…")));
        if save.on_hover_text(t("Lưu kết quả ra file  (Ctrl+S)")).on_disabled_hover_text(t("Đang tạo…")).clicked() {
            self.save_output(ctx);
        }
        if !ready {
            ui.add(egui::Spinner::new().size(13.0).color(p.accent));
        }
        ui.label(RichText::new(info).size(13.0).color(p.fg2));
    }

    fn body(&mut self, ui: &mut egui::Ui, p: &Palette, ctx: &egui::Context) {
        if self.load_job.is_some() {
            kit::loading(ui, p, t("Đang đọc và phân tích dữ liệu…"));
            return;
        }
        if self.tab == Tab::Source {
            self.source_view(ui, p);
            return;
        }
        if !self.has_data() {
            self.empty(ui, p, ctx);
            return;
        }
        match self.tab {
            Tab::Grid => self.grid(ui, p),
            Tab::Stats => self.stats_view(ui, p),
            Tab::Export => self.export_view(ui, p),
            Tab::Source => {}
        }
    }

    fn empty(&mut self, ui: &mut egui::Ui, p: &Palette, ctx: &egui::Context) {
        let title = RichText::new(t("Chưa có bảng nào")).size(15.0).family(crate::theme::semibold());
        let mut todo: Option<Pending> = None;
        let mut pick = false;
        let mut paste = false;
        // Scrolls: with recent files the list ran under the status bar in a low window.
        egui::ScrollArea::vertical().id_salt("tbt-empty").auto_shrink(false).show(ui, |ui| {
        kit::empty_state(ui, p, "table", title, t("Dán CSV / TSV (Ctrl+V), kéo thả file vào đây hoặc mở file. Dấu phân cách được tự nhận ra."), |ui| {
            kit::centered_row(ui, |ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                pick = kit::btn(ui, p, "folder", t("Mở file")).clicked();
                paste = kit::btn(ui, p, "copy", t("Dán")).clicked();
                if kit::btn(ui, p, "play", t("Dùng ví dụ")).clicked() {
                    todo = Some(Pending::Sample);
                }
                if kit::btn(ui, p, "plus", t("Bảng trống")).clicked() {
                    todo = Some(Pending::Blank);
                }
            });
            if !self.recent.is_empty() {
                ui.add_space(14.0);
                ui.label(RichText::new(t("Mở gần đây")).size(12.0).color(p.fg3));
                for path in self.recent.iter().take(5) {
                    let name = kit::elide_middle(ui, &file_name(path), (ui.available_width() - 40.0).min(520.0), 13.0);
                    if kit::flat_btn(ui, p, "file", &name).on_hover_text(path).clicked() {
                        todo = Some(Pending::Open(PathBuf::from(path)));
                    }
                }
            }
        });
        });
        if pick {
            self.pick(ctx);
        }
        if paste {
            self.paste_wait = Some((ctx.input(|i| i.time), false));
            ctx.send_viewport_cmd(egui::ViewportCommand::RequestPaste);
            ctx.request_repaint();
        }
        if let Some(p) = todo {
            self.guard(ctx, p);
        }
    }

    fn source_view(&mut self, ui: &mut egui::Ui, p: &Palette) {
        if let Some(e) = &self.src_err {
            ui.label(RichText::new(e).color(kit::RED));
        }
        if self.src.is_empty() {
            if let Some(raw) = &self.raw {
                if raw.len() > SRC_MAX {
                    egui::Frame::new().fill(p.bg2).corner_radius(8).inner_margin(12).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.label(RichText::new(tf(format!("Văn bản của {} ({}) quá lớn để hiện ở đây.", self.name, fmt_size(raw.len() as u64)))).color(p.fg));
                        ui.label(RichText::new(t("Chọn dấu phân cách rồi bấm “Nạp vào bảng” để phân tích lại file, hoặc dán văn bản mới vào ô dưới.")).color(p.fg2));
                    });
                    ui.add_space(4.0);
                }
            }
        }
        code_box(ui, p, "tbt-src", &mut self.src, t("Dán CSV hoặc TSV vào đây rồi bấm “Nạp vào bảng” (Ctrl+Enter)…"));
    }

    fn grid(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let ctx = ui.ctx().clone();
        let gid = grid_id();
        if ctx.memory(|m| m.has_focus(gid)) {
            ctx.memory_mut(|m| m.set_focus_lock_filter(gid, egui::EventFilter { tab: true, horizontal_arrows: true, vertical_arrows: true, escape: false }));
            // Keys under the confirmation dialog (Enter, Delete) are its own, not the grid's.
            if self.edit.is_none() && self.pending.is_none() && self.goto.is_none() {
                self.grid_keys(&ctx);
            }
        }
        let n = self.view.len();
        let cols = self.table.cols();
        if self.widths.len() != cols {
            self.widths = auto_widths(&self.table);
        }
        let digits = self.table.rows.len().max(1).to_string().len() as f32;
        let gut = 20.0 + digits * 7.5;
        let mut xs = Vec::with_capacity(cols + 1);
        let mut x = gut;
        for w in &self.widths {
            xs.push(x);
            x += *w;
        }
        xs.push(x);
        let x_end = x;
        let total = Vec2::new(x_end + 2.0, HEAD_H + n as f32 * ROW_H + 2.0);
        let font = FontId::proportional(13.0);
        let hfont = FontId::new(13.0, crate::theme::semibold());
        let nfont = FontId::monospace(11.5);
        let zebra = kit::mix(p.bg, p.bg2, 0.5);
        let line = kit::mix(p.border, p.bg, 0.45);
        let rights: Vec<bool> = (0..cols).map(|c| self.stats.get(c).is_some_and(|s| matches!(s.kind, CellKind::Int | CellKind::Float))).collect();
        let mut acts: Vec<Act> = Vec::new();
        let mut reveal = std::mem::take(&mut self.reveal);
        let eid = edit_id();
        let mut end_hidden_edit = false;

        let out = egui::ScrollArea::both().id_salt("tbt-grid-sa").auto_shrink(false).show_viewport(ui, |ui, vp| {
            let origin = ui.max_rect().min;
            ui.set_min_size(total);
            let scr = vp.translate(origin.to_vec2());
            let clip = ui.clip_rect();
            let painter = ui.painter().clone();
            let resp = ui.interact(scr, gid, Sense::click_and_drag());
            let cell_rect = |vi: usize, c: usize| egui::Rect::from_min_size(egui::pos2(origin.x + xs[c], origin.y + HEAD_H + vi as f32 * ROW_H), Vec2::new(xs[c + 1] - xs[c], ROW_H));
            let shift_held = ui.input(|i| i.modifiers.shift);
            // The cell under a point, clamped into the table (for drags that leave the view).
            let cell_at = |pos: egui::Pos2| -> (usize, usize) {
                let lx = pos.x - origin.x;
                let ly = pos.y - origin.y;
                let c = xs.partition_point(|&x| x <= lx).saturating_sub(1).min(cols.saturating_sub(1));
                let v = ((ly - HEAD_H) / ROW_H).floor().max(0.0) as usize;
                (v.min(n.saturating_sub(1)), c)
            };

            // Clicks: header sorts, gutter selects the row, a cell selects (double click edits);
            // Shift+click and dragging select a block.
            if resp.clicked() || resp.secondary_clicked() {
                if let Some(pos) = resp.interact_pointer_pos() {
                    let in_head = pos.y < scr.top() + HEAD_H;
                    let in_gut = pos.x < scr.left() + gut;
                    let lx = pos.x - origin.x;
                    let ly = pos.y - origin.y;
                    let col = if in_gut { None } else { xs.partition_point(|&x| x <= lx).checked_sub(1).filter(|&c| c < cols) };
                    let row = if in_head { None } else { Some(((ly - HEAD_H) / ROW_H).floor()).filter(|v| *v >= 0.0).map(|v| v as usize).filter(|&v| v < n) };
                    let secondary = resp.secondary_clicked();
                    if in_head {
                        if let Some(c) = col {
                            if secondary {
                                self.menu = Some(Menu::Head(c));
                            } else {
                                self.cycle_sort(c, shift_held);
                            }
                        } else if in_gut && !secondary {
                            self.select_all();
                        }
                    } else if let Some(vi) = row {
                        self.commit_edit();
                        let r = self.view[vi] as usize;
                        let in_block = self.sel_range().is_some_and(|(v0, v1, c0, c1)| (v0..=v1).contains(&vi) && col.is_none_or(|c| (c0..=c1).contains(&c)));
                        if secondary && in_block {
                            // A right click inside the block keeps it, for its menu.
                        } else if in_gut {
                            // The row number selects the whole row (Shift: down to it).
                            let last = cols.saturating_sub(1);
                            if shift_held && self.sel.is_some() {
                                let keep = self.anchor.or(self.sel).map(|(ar, _)| ar);
                                self.anchor = keep.map(|ar| (ar, last));
                            } else {
                                self.anchor = Some((r, last));
                            }
                            self.sel = Some((r, 0));
                        } else {
                            let c = col.or(self.sel.map(|s| s.1)).unwrap_or(0).min(cols.saturating_sub(1));
                            if shift_held && !secondary && self.sel.is_some() {
                                if self.anchor.is_none() {
                                    self.anchor = self.sel;
                                }
                                self.sel = Some((r, c));
                            } else {
                                self.select(r, c);
                            }
                        }
                        if secondary {
                            let c = col.or(self.sel.map(|s| s.1)).unwrap_or(0).min(cols.saturating_sub(1));
                            self.menu = Some(Menu::Cell(self.sel.map_or(r, |s| s.0), self.sel.map_or(c, |s| s.1)));
                        }
                    }
                    resp.request_focus();
                }
            }
            if n > 0 && cols > 0 {
                if resp.drag_started_by(egui::PointerButton::Primary) {
                    // From where the button went down: a quick drag is already some cells further.
                    if let Some(pos) = ui.input(|i| i.pointer.press_origin()).or(resp.interact_pointer_pos()) {
                        if pos.y >= scr.top() + HEAD_H {
                            self.commit_edit();
                            let (v, c) = cell_at(pos);
                            self.drag_rows = pos.x < scr.left() + gut;
                            let r = self.view[v] as usize;
                            if self.drag_rows {
                                self.sel = Some((r, 0));
                                self.anchor = Some((r, cols - 1));
                            } else if !(shift_held && self.sel.is_some()) {
                                self.select(r, c);
                            }
                            self.drag_sel = true;
                            resp.request_focus();
                        }
                    }
                }
                if self.drag_sel && resp.dragged_by(egui::PointerButton::Primary) {
                    if let Some(pos) = resp.interact_pointer_pos() {
                        let (v, c) = cell_at(pos);
                        let c = if self.drag_rows { 0 } else { c };
                        if self.anchor.is_none() {
                            self.anchor = self.sel;
                        }
                        let target = Some((self.view[v] as usize, c));
                        if self.sel != target {
                            self.sel = target;
                        }
                        // Past the edge of the view: scroll along.
                        if !scr.shrink2(Vec2::new(0.0, HEAD_H / 2.0)).contains(pos) {
                            reveal = true;
                        }
                    }
                }
                if resp.drag_stopped() {
                    self.drag_sel = false;
                    if self.anchor == self.sel {
                        self.anchor = None;
                    }
                }
            }
            if resp.double_clicked() {
                if let Some(pos) = resp.interact_pointer_pos() {
                    if pos.y >= scr.top() + HEAD_H && pos.x >= scr.left() + gut && self.sel.is_some() {
                        acts.push(Act::EditCell);
                    }
                }
            }
            let _ = resp.context_menu(|ui| self.menu_ui(ui, &mut acts));

            let sel_v = self.sel_vpos();
            let block = self.sel_range().filter(|(v0, v1, c0, c1)| v0 != v1 || c0 != c1);
            let r0 = ((vp.min.y - HEAD_H).max(0.0) / ROW_H) as usize;
            let r1 = (((vp.max.y - HEAD_H).max(0.0) / ROW_H).ceil() as usize + 1).min(n);
            let c0 = xs.partition_point(|&x| x <= vp.min.x + gut).saturating_sub(1).min(cols);
            let mut c1 = c0;
            while c1 < cols && xs[c1] < vp.max.x {
                c1 += 1;
            }

            // The full text of a cell or header drawn cut short, shown under the pointer.
            let hover = resp.hover_pos().filter(|_| !self.drag_sel && self.edit.is_none() && !ui.ctx().any_popup_open());
            let mut tip: Option<String> = None;

            // Cells.
            for vi in r0..r1 {
                let r = self.view[vi] as usize;
                let y = origin.y + HEAD_H + vi as f32 * ROW_H;
                let row_rect = egui::Rect::from_min_max(egui::pos2(origin.x + gut, y), egui::pos2(origin.x + x_end, y + ROW_H));
                if block.is_none() && sel_v.is_some_and(|s| s.0 == vi) {
                    painter.rect_filled(row_rect, 0.0, kit::accent_bg(p));
                } else if vi % 2 == 1 {
                    painter.rect_filled(row_rect, 0.0, zebra);
                }
                if let Some((v0, v1, bc0, bc1)) = block {
                    if (v0..=v1).contains(&vi) {
                        let br = egui::Rect::from_min_max(egui::pos2(origin.x + xs[bc0], y), egui::pos2(origin.x + xs[bc1 + 1], y + ROW_H));
                        painter.rect_filled(br, 0.0, kit::accent_bg(p));
                    }
                }
                let row = self.table.rows.get(r);
                for c in c0..c1 {
                    let cell = cell_rect(vi, c);
                    if let Some(s) = row.and_then(|row| row.get(c)).filter(|s| !s.is_empty()) {
                        let inner = cell.shrink2(Vec2::new(7.0, 0.0));
                        let shown = cell_text(s);
                        let altered = matches!(shown, Cow::Owned(_));
                        let (g, cut) = fit_line(&painter, &shown, &font, p.fg, inner.width());
                        let x = if rights[c] { inner.right() - g.size().x } else { inner.left() };
                        let at = egui::pos2(x, inner.center().y - g.size().y / 2.0);
                        painter.with_clip_rect(inner.intersect(clip)).galley(at, g, p.fg);
                        let under = hover.is_some_and(|h| cell.contains(h) && h.y >= scr.top() + HEAD_H && h.x >= scr.left() + gut);
                        if under && (altered || cut) {
                            tip = Some(short(s, 2000));
                        }
                    }
                    painter.vline(cell.right() - 0.5, cell.y_range(), Stroke::new(1.0, line));
                }
                painter.hline(row_rect.x_range(), y + ROW_H - 0.5, Stroke::new(1.0, line));
            }
            if let Some((v0, v1, bc0, bc1)) = block {
                // The block's outline, cut to the rows in view (it may span 100k rows).
                let (a, b) = (v0.max(r0.saturating_sub(1)), v1.min(r1));
                if a <= b {
                    let top = origin.y + HEAD_H + a as f32 * ROW_H;
                    let bot = origin.y + HEAD_H + (b + 1) as f32 * ROW_H;
                    let br = egui::Rect::from_min_max(egui::pos2(origin.x + xs[bc0], top), egui::pos2(origin.x + xs[bc1 + 1], bot));
                    painter.rect_stroke(br, 0.0, Stroke::new(1.0, p.accent), egui::StrokeKind::Inside);
                }
            }
            if let Some((sv, sc)) = sel_v {
                if sc < cols {
                    let cell = cell_rect(sv, sc);
                    if (r0..r1).contains(&sv) {
                        painter.rect_stroke(cell, 2.0, Stroke::new(2.0, p.accent), egui::StrokeKind::Inside);
                    }
                    if reveal {
                        ui.scroll_to_rect(egui::Rect::from_min_max(cell.min - Vec2::new(gut, HEAD_H), cell.max), None);
                        reveal = false;
                    }
                }
            }

            // The cell editor.
            if let Some(Edit::Cell(er, ec)) = self.edit {
                let evp = self.vpos_of(er);
                if let Some(evi) = evp.filter(|v| (r0..r1).contains(v)).filter(|_| ec < cols) {
                    let cell = cell_rect(evi, ec);
                    let te = egui::TextEdit::singleline(&mut self.edit_buf).align(egui::Align2::LEFT_CENTER)
                        .id(eid)
                        .font(font.clone())
                        .frame(egui::Frame::NONE.inner_margin(egui::Margin::symmetric(7, 4)))
                        .min_size(cell.size())
                        .desired_width(cell.width());
                    // The box is the cell itself with the cursor's outline: a field of its own on top
                    // left only the corners of that outline showing.
                    painter.rect_filled(cell, 0.0, p.bg);
                    let r = ui.put(cell, te);
                    painter.rect_stroke(cell, 2.0, Stroke::new(2.0, p.accent), egui::StrokeKind::Inside);
                    if std::mem::take(&mut self.edit_focus) {
                        r.request_focus();
                        caret_to_end(ui.ctx(), r.id, &self.edit_buf);
                    }
                    if r.lost_focus() {
                        acts.push(edit_end(ui));
                    }
                } else if evp.is_none() || !self.edit_focus {
                    // Scrolled away (or filtered out) after it was shown: its editor is gone and
                    // would never report losing focus, leaving the grid's keys blocked.
                    end_hidden_edit = true;
                }
            }

            // Header row, pinned to the top of the view.
            let hy = scr.top();
            painter.rect_filled(egui::Rect::from_min_max(egui::pos2(scr.left(), hy), egui::pos2(scr.right(), hy + HEAD_H)), 0.0, p.panel);
            let sort_keys = self.spec.keys();
            for c in c0..c1 {
                let hr = egui::Rect::from_min_size(egui::pos2(origin.x + xs[c], hy), Vec2::new(xs[c + 1] - xs[c], HEAD_H));
                let sorted = sort_keys.iter().position(|k| k.0 == c);
                let many = sort_keys.len() > 1;
                let mut room = hr.shrink2(Vec2::new(8.0, 0.0));
                if sorted.is_some() {
                    room.max.x -= if many { 24.0 } else { 16.0 };
                }
                // On one line like the cells, and over its numbers when the column is right-aligned.
                let head = cell_text(&self.table.headers[c]);
                let altered = matches!(head, Cow::Owned(_));
                let (g, cut) = fit_line(&painter, &head, &hfont, p.fg, room.width());
                let hx = if rights[c] { room.right() - g.size().x } else { room.left() };
                painter.with_clip_rect(room.intersect(clip)).galley(egui::pos2(hx, hr.center().y - g.size().y / 2.0), g, p.fg);
                if (altered || cut) && hover.is_some_and(|h| hr.contains(h) && h.x >= scr.left() + gut) {
                    tip = Some(short(&self.table.headers[c], 2000));
                }
                if let Some(i) = sorted {
                    let desc = sort_keys[i].1;
                    // Which key it is, when there are several.
                    if many {
                        painter.with_clip_rect(hr.intersect(clip)).text(egui::pos2(hr.right() - 8.0, hr.center().y), egui::Align2::RIGHT_CENTER, i + 1, nfont.clone(), p.accent);
                    }
                    crate::icons::paint(ui, egui::Rect::from_center_size(egui::pos2(hr.right() - if many { 22.0 } else { 14.0 }, hr.center().y), Vec2::splat(12.0)), if desc { "arrow-down" } else { "arrow-up" }, 12.0, p.accent);
                }
                painter.vline(hr.right() - 0.5, hr.y_range(), Stroke::new(1.0, p.border));
            }
            painter.hline(scr.x_range(), hy + HEAD_H - 0.5, Stroke::new(1.0, p.border));
            if let Some(Edit::Header(ec)) = self.edit {
                if (c0..c1).contains(&ec) {
                    let hr = egui::Rect::from_min_size(egui::pos2(origin.x + xs[ec], hy), Vec2::new(xs[ec + 1] - xs[ec], HEAD_H)).shrink(2.0);
                    let te = egui::TextEdit::singleline(&mut self.edit_buf).align(egui::Align2::LEFT_CENTER).id(eid).font(hfont.clone()).margin(egui::Margin::symmetric(6, 4)).background_color(p.bg).desired_width(hr.width());
                    let r = ui.put(hr, te);
                    if std::mem::take(&mut self.edit_focus) {
                        r.request_focus();
                        caret_to_end(ui.ctx(), r.id, &self.edit_buf);
                    }
                    if r.lost_focus() {
                        acts.push(edit_end(ui));
                    }
                } else if !self.edit_focus {
                    end_hidden_edit = true;
                }
            }

            // Row numbers, pinned to the left.
            let gx = scr.left();
            painter.rect_filled(egui::Rect::from_min_max(egui::pos2(gx, scr.top()), egui::pos2(gx + gut, scr.bottom())), 0.0, p.panel);
            for vi in r0..r1 {
                let y = origin.y + HEAD_H + vi as f32 * ROW_H;
                let rr = egui::Rect::from_min_size(egui::pos2(gx, y), Vec2::new(gut, ROW_H));
                let is_sel = sel_v.is_some_and(|s| s.0 == vi) || block.is_some_and(|b| (b.0..=b.1).contains(&vi));
                let num = (self.view[vi] as usize + 1).to_string();
                painter.text(egui::pos2(rr.right() - 8.0, rr.center().y), egui::Align2::RIGHT_CENTER, num, nfont.clone(), if is_sel { p.accent } else { p.fg3 });
                painter.hline(rr.x_range(), y + ROW_H - 0.5, Stroke::new(1.0, line));
            }
            painter.vline(gx + gut - 0.5, scr.y_range(), Stroke::new(1.0, p.border));
            let corner = egui::Rect::from_min_size(scr.min, Vec2::new(gut, HEAD_H));
            painter.rect_filled(corner, 0.0, p.panel);
            painter.text(corner.center(), egui::Align2::CENTER_CENTER, "#", nfont.clone(), p.fg3);
            painter.hline(corner.x_range(), corner.bottom() - 0.5, Stroke::new(1.0, p.border));
            painter.vline(corner.right() - 0.5, corner.y_range(), Stroke::new(1.0, p.border));

            // Column resize handles on the header's right edges (drag; double click fits).
            for c in c0..c1 {
                let hx = origin.x + xs[c + 1];
                if hx < scr.left() + gut + 4.0 {
                    continue;
                }
                let hr = egui::Rect::from_center_size(egui::pos2(hx, hy + HEAD_H / 2.0), Vec2::new(8.0, HEAD_H));
                let h = ui.interact(hr, gid.with(("rs", c)), Sense::click_and_drag());
                if h.hovered() || h.dragged() {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
                }
                if h.dragged() {
                    self.widths[c] = (self.widths[c] + h.drag_delta().x).clamp(40.0, 1200.0);
                }
                if h.double_clicked() {
                    acts.push(Act::Fit(c));
                }
            }
            if let Some(tip) = tip {
                resp.clone().on_hover_text_at_pointer(tip);
            }
        });
        let empty_msg = if !self.spec.query.trim().is_empty() {
            Some(t("Không có dòng nào khớp bộ lọc"))
        } else if self.table.rows.is_empty() {
            Some(t("Bảng chưa có dòng nào: bấm “Chèn” hoặc dán (Ctrl+V) để thêm"))
        } else {
            None
        };
        if let Some(empty_msg) = empty_msg.filter(|_| n == 0) {
            let filtered = !self.spec.query.trim().is_empty();
            // Under the header, in the middle of what is in view (not of the whole page, whose top is
            // the toolbar).
            let r = out.inner_rect;
            let w = (r.width() - 40.0).max(80.0);
            let g = ui.fonts_mut(|f| f.layout(empty_msg.to_string(), FontId::proportional(13.5), p.fg2, w));
            let below = r.top() + HEAD_H + 32.0 + g.size().y + 12.0;
            ui.painter().galley(egui::pos2(r.center().x - g.size().x / 2.0, r.top() + HEAD_H + 32.0), g, p.fg2);
            if filtered && below + CTRL_H < r.bottom() {
                let bw = btn_w(ui, t("Bỏ lọc"));
                let at = egui::Rect::from_min_size(egui::pos2(r.center().x - bw / 2.0, below), Vec2::new(bw, CTRL_H));
                let mut over = ui.new_child(egui::UiBuilder::new().id_salt("tbt-nomatch").max_rect(at));
                if kit::btn(&mut over, p, "x", t("Bỏ lọc")).clicked() {
                    self.spec.query.clear();
                    self.spec_at = -1.0;
                }
            }
        }
        ui.painter().rect_stroke(out.inner_rect, 0.0, Stroke::new(1.0, p.border), egui::StrokeKind::Inside);
        if end_hidden_edit && acts.is_empty() {
            self.commit_edit();
        }
        self.apply_acts(ui, acts);
    }

    fn del_rows_label(&self) -> String {
        match self.sel_range().map_or(1, |(v0, v1, _, _)| v1 - v0 + 1) {
            1 => t("Xoá dòng đang chọn").to_string(),
            n => tf(format!("Xoá {} dòng đã chọn", fmt_count(n))),
        }
    }

    fn dup_rows_label(&self) -> String {
        match self.sel_range().map_or(1, |(v0, v1, _, _)| v1 - v0 + 1) {
            1 => t("Nhân đôi dòng đang chọn").to_string(),
            n => tf(format!("Nhân đôi {} dòng đã chọn", fmt_count(n))),
        }
    }

    fn menu_ui(&self, ui: &mut egui::Ui, acts: &mut Vec<Act>) {
        let mut item = |ui: &mut egui::Ui, label: &str, act: Act| {
            // The shortcut at the right edge, as in every menu, not after the words.
            let (name, key) = split_key(label);
            let b = egui::Button::new(name);
            if ui.add(if key.is_empty() { b } else { b.shortcut_text(key) }).clicked() {
                acts.push(act);
                ui.close();
            }
        };
        match self.menu {
            Some(Menu::Cell(r, c)) => {
                item(ui, t("Sửa ô  (F2)"), Act::EditCell);
                let block = self.has_block();
                item(ui, if block { t("Xoá nội dung vùng chọn  (Delete)") } else { t("Xoá nội dung ô  (Delete)") }, Act::ClearCell);
                ui.separator();
                if block {
                    item(ui, t("Sao chép vùng chọn (TSV)  (Ctrl+C)"), Act::CopySel);
                } else {
                    item(ui, t("Sao chép ô  (Ctrl+C)"), Act::CopyCell(r, c));
                }
                item(ui, &format!("{}  (Ctrl+Shift+C)", t("Sao chép kèm tiêu đề")), Act::CopyHead);
                item(ui, t("Sao chép dòng (TSV)"), Act::CopyRow(r));
                item(ui, t("Dán vào đây  (Ctrl+V)"), Act::Paste);
                item(ui, t("Điền xuống  (Ctrl+D)"), Act::FillDown);
                let v = self.table.cell(r, c).to_string();
                if !v.trim().is_empty() {
                    item(ui, t("Lọc theo giá trị này"), Act::FilterBy(c, v.clone(), false));
                    item(ui, t("Ẩn các dòng có giá trị này"), Act::FilterBy(c, v, true));
                }
                ui.separator();
                item(ui, t("Chèn dòng phía trên"), Act::InsRow(false));
                item(ui, t("Chèn dòng phía dưới"), Act::InsRow(true));
                item(ui, &self.dup_rows_label(), Act::DupRow);
                item(ui, &self.del_rows_label(), Act::DelRow);
                item(ui, t("Tới dòng…  (Ctrl+G)"), Act::Goto);
                ui.separator();
                item(ui, t("Chèn cột bên trái"), Act::InsCol(c));
                item(ui, t("Chèn cột bên phải"), Act::InsCol(c + 1));
                item(ui, t("Xoá cột"), Act::DelCol(c));
            }
            Some(Menu::Head(c)) => {
                item(ui, t("Sắp xếp tăng dần"), Act::Sort(c, Some(false)));
                item(ui, t("Sắp xếp giảm dần"), Act::Sort(c, Some(true)));
                if self.spec.sort.is_some() {
                    if !self.spec.keys().iter().any(|k| k.0 == c) {
                        item(ui, t("Sắp xếp thêm theo cột này  (Shift+nhấp)"), Act::SortAdd(c));
                    }
                    item(ui, t("Bỏ sắp xếp"), Act::Sort(c, None));
                }
                ui.separator();
                item(ui, t("Chọn cả cột"), Act::SelCol(c));
                item(ui, t("Đổi tên cột"), Act::EditHeader(c));
                item(ui, t("Vừa khít nội dung"), Act::Fit(c));
                item(ui, t("Sao chép cả cột"), Act::CopyCol(c));
                item(ui, t("Sao chép thành danh sách SQL IN (…)"), Act::CopyIn(c));
                ui.separator();
                if c > 0 {
                    item(ui, t("Chuyển cột sang trái"), Act::MoveCol(c, c - 1));
                }
                if c + 1 < self.table.cols() {
                    item(ui, t("Chuyển cột sang phải"), Act::MoveCol(c, c + 1));
                }
                item(ui, t("Chèn cột bên trái"), Act::InsCol(c));
                item(ui, t("Chèn cột bên phải"), Act::InsCol(c + 1));
                item(ui, t("Xoá cột"), Act::DelCol(c));
            }
            None => {
                ui.close();
            }
        }
    }

    fn stats_view(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let fresh = self.stats_key == Some((self.rev, self.vrev)) && self.stats.len() == self.table.cols();
        ui.horizontal(|ui| {
            ui.label(RichText::new(tf(format!("Tính trên {} dòng đang hiện (sau bộ lọc).", fmt_count(self.view.len())))).color(p.fg2));
            if !fresh {
                ui.add(egui::Spinner::new().size(13.0).color(p.accent));
                ui.label(RichText::new(t("Đang tính…")).color(p.fg2));
            }
        });
        if self.stats.len() != self.table.cols() {
            kit::loading(ui, p, t("Đang tính thống kê…"));
            return;
        }
        let mut goto: Option<usize> = None;
        let mut filter: Option<(usize, String)> = None;
        // Numbers are right-aligned under their heading: each such column is as wide as its widest.
        const NUM: [usize; 5] = [2, 3, 4, 7, 8];
        let heads = [t("Tên cột"), t("Kiểu"), t("Có giá trị"), t("Trống"), t("Khác nhau"), t("Nhỏ nhất"), t("Lớn nhất"), t("Trung bình"), t("Tổng"), t("Hay gặp nhất")];
        let num = |v: Option<f64>| v.map_or("—".to_string(), fmt_num);
        let cells: Vec<[String; 5]> = self.stats.iter().map(|s| [fmt_count(s.filled), fmt_count(s.empty), fmt_count(s.distinct), num(s.mean), num(s.sum)]).collect();
        let hfont = FontId::new(13.0, crate::theme::semibold());
        let mut ws = NUM.map(|h| ui.fonts_mut(|f| f.layout_no_wrap(heads[h].to_string(), hfont.clone(), p.fg2).size().x));
        for row in &cells {
            for (w, s) in ws.iter_mut().zip(row) {
                *w = w.max(text_w(ui, s));
            }
        }
        let right = |ui: &mut egui::Ui, w: f32, s: &str, font: FontId, color: Color32, sense: Sense| {
            let (r, resp) = ui.allocate_exact_size(Vec2::new(w.ceil(), 20.0), sense);
            let color = if sense.senses_click() && resp.hovered() { p.fg } else { color };
            ui.painter().text(r.right_center(), egui::Align2::RIGHT_CENTER, s, font, color);
            resp
        };
        let font = FontId::proportional(13.0);
        // Drawn like the table tab: a framed box, a header band, and bands as wide as the box.
        let area = ui.available_rect_before_wrap();
        let out = egui::ScrollArea::both().id_salt("tbt-stats").auto_shrink(false).show(ui, |ui| {
            let bands = ui.painter().add(egui::Shape::Noop);
            let mut mids: Vec<f32> = Vec::with_capacity(self.stats.len() + 1);
            egui::Frame::new().inner_margin(egui::Margin::symmetric(10, 4)).show(ui, |ui| {
            egui::Grid::new("tbt-stats-grid").spacing([18.0, 8.0]).min_row_height(24.0).show(ui, |ui| {
                for (i, h) in heads.iter().enumerate() {
                    match NUM.iter().position(|&n| n == i) {
                        Some(k) => {
                            right(ui, ws[k], h, hfont.clone(), p.fg2, Sense::hover());
                        }
                        None => {
                            let r = ui.label(RichText::new(*h).color(p.fg2).size(13.0).family(crate::theme::semibold()));
                            if i == 0 {
                                mids.push(r.rect.center().y);
                            }
                        }
                    }
                }
                ui.end_row();
                for (c, (s, n)) in self.stats.iter().zip(&cells).enumerate() {
                    let name = self.table.headers.get(c).map_or("", |h| h.as_str());
                    let r = ui.link(short_line(name, 32));
                    mids.push(r.rect.center().y);
                    if r.on_hover_text(t("Tới cột này trong bảng")).clicked() {
                        goto = Some(c);
                    }
                    kit::badge(ui, p, kind_label(s.kind));
                    right(ui, ws[0], &n[0], font.clone(), p.fg, Sense::hover());
                    if s.empty > 0 {
                        let r = right(ui, ws[1], &n[1], font.clone(), p.accent, Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
                        if r.on_hover_text(t("Nhấp để lọc các dòng trống ở cột này")).clicked() {
                            filter = Some((c, String::new()));
                        }
                    } else {
                        right(ui, ws[1], &n[1], font.clone(), p.fg3, Sense::hover());
                    }
                    right(ui, ws[2], &n[2], font.clone(), p.fg, Sense::hover());
                    for v in [&s.min, &s.max] {
                        if v.is_empty() {
                            ui.label(RichText::new("—").color(p.fg3));
                        } else {
                            ui.label(RichText::new(short_line(v, 28)).size(13.0)).on_hover_text(short(v, 2000));
                        }
                    }
                    for (k, v) in [(3, s.mean), (4, s.sum)] {
                        right(ui, ws[k], &n[k], font.clone(), if v.is_some() { p.fg } else { p.fg3 }, Sense::hover());
                    }
                    match s.top.first() {
                        Some((v, n)) => {
                            let mut tip = t("Các giá trị hay gặp (nhấp để lọc theo giá trị đầu):").to_string();
                            for (tv, tn) in &s.top {
                                let _ = write!(tip, "\n{}  ×{}", short_line(tv, 60), fmt_count(*tn));
                            }
                            if ui.link(RichText::new(format!("{}  ×{}", short_line(v.trim(), 24), fmt_count(*n))).size(13.0)).on_hover_text(tip).clicked() {
                                filter = Some((c, v.clone()));
                            }
                        }
                        None => {
                            ui.label(RichText::new("—").color(p.fg3)).on_hover_text(t("Không có giá trị nào lặp lại"));
                        }
                    }
                    ui.end_row();
                }
            });
            });
            let (zebra, line) = (kit::mix(p.bg, p.bg2, 0.5), kit::mix(p.border, p.bg, 0.45));
            let mut shapes = Vec::with_capacity(mids.len() * 2);
            for (i, y) in mids.iter().enumerate() {
                let band = egui::Rect::from_x_y_ranges(area.x_range(), y - 16.0..=y + 16.0);
                if i == 0 || i % 2 == 0 {
                    shapes.push(egui::Shape::rect_filled(band, 0.0, if i == 0 { p.panel } else { zebra }));
                }
                shapes.push(egui::Shape::hline(band.x_range(), band.bottom() - 0.5, Stroke::new(1.0, if i == 0 { p.border } else { line })));
            }
            ui.painter().set(bands, egui::Shape::Vec(shapes));
        });
        ui.painter().rect_stroke(out.inner_rect, 0.0, Stroke::new(1.0, p.border), egui::StrokeKind::Inside);
        if let Some((c, v)) = filter {
            self.commit_edit();
            self.spec.query = value_filter(&v, false);
            self.spec.col = Some(c);
            self.spec_at = -1.0;
            self.tab = Tab::Grid;
        }
        if let Some(c) = goto {
            let r = self.sel.map(|s| s.0).or_else(|| self.view.first().map(|&x| x as usize));
            self.sel = r.map(|r| (r, c));
            self.anchor = None;
            self.reveal = true;
            self.tab = Tab::Grid;
        }
    }

    fn export_view(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let Some(o) = &self.out else {
            kit::loading(ui, p, t("Đang chuyển đổi…"));
            return;
        };
        let text = o.text.clone();
        let mut cut = text.len().min(PREVIEW_BYTES);
        while !text.is_char_boundary(cut) {
            cut -= 1;
        }
        if cut < text.len() {
            ui.label(RichText::new(tf(format!("Chỉ xem trước {} đầu; Sao chép và Lưu dùng toàn bộ {}.", fmt_size(cut as u64), fmt_size(text.len() as u64)))).size(12.0).color(p.fg3));
        }
        let mut shown: &str = &text[..cut];
        code_box(ui, p, "tbt-out", &mut shown, "");
    }

    /// Count / sum / mean of the selected block, cached until the data or the selection changes;
    /// None for a block too big to add up on every change (over `SUM_MAX` cells).
    fn block_summary(&mut self) -> Option<Summary> {
        const SUM_MAX: usize = 500_000;
        let key = (self.rev, self.vrev, self.sel, self.anchor);
        if let Some((k, s)) = &self.sum_cache {
            if *k == key {
                return s.clone();
            }
        }
        let s = self.sel_range().filter(|(v0, v1, c0, c1)| (v1 - v0 + 1) * (c1 - c0 + 1) <= SUM_MAX).map(|(v0, v1, c0, c1)| {
            let mut s = Summary::default();
            for &r in &self.view[v0..=v1] {
                for c in c0..=c1 {
                    s.add(self.table.cell(r as usize, c));
                }
            }
            s
        });
        self.sum_cache = Some((key, s.clone()));
        s
    }

    fn status(&mut self, ui: &mut egui::Ui, p: &Palette) {
        // Each with a rank: on a narrow window the highest ranks are left out.
        let mut left: Vec<(u8, String)> = Vec::new();
        let mut right = Vec::new();
        // The bar is 24 px: rows of the default control height (26 px, plus its margins) pushed the
        // text to its bottom edge.
        ui.spacing_mut().interact_size.y = 18.0;
        if self.has_data() {
            let rows = self.table.rows.len();
            left.push((2, tf(format!("{} dòng × {} cột", fmt_count(rows), self.table.cols()))));
            if self.save_job.is_some() {
                left.push((0, t("Đang lưu…").to_string()));
            }
            if self.dirty {
                left.push((0, t("● Đã sửa, chưa lưu").to_string()));
            }
            if self.view.len() != rows {
                left.push((1, tf(format!("{} dòng khớp bộ lọc", fmt_count(self.view.len())))));
            }
            if let Some((r, c)) = self.sel.filter(|_| self.sel_vpos().is_some()) {
                if let Some(h) = self.table.headers.get(c) {
                    left.push((6, tf(format!("Ô: dòng {}, cột {}", r + 1, short_line(h, 24)))));
                }
            }
            if let Some((v0, v1, c0, c1)) = self.sel_range().filter(|(v0, v1, c0, c1)| v0 != v1 || c0 != c1) {
                left.push((1, tf(format!("Chọn {} × {}", fmt_count(v1 - v0 + 1), c1 - c0 + 1))));
                if let Some(s) = self.block_summary() {
                    if s.nums > 0 {
                        left.push((1, tf(format!("Tổng: {}", fmt_num(s.sum)))));
                        left.push((3, tf(format!("TB: {}", fmt_num(s.mean().unwrap_or(0.0))))));
                    }
                    left.push((5, tf(format!("Có giá trị: {}", fmt_count(s.filled)))));
                }
            }
            if self.view_job.is_some() {
                left.push((0, t("Đang lọc…").to_string()));
            }
            // The bar is one line: on a narrow window the least useful facts are left out.
            let w = ui.available_width();
            if !self.name.is_empty() {
                right.push(short(&self.name, if w < 640.0 { 20 } else { 40 }));
            }
            if self.raw.is_some() {
                if !self.enc.is_empty() && w >= 640.0 {
                    right.push(self.enc.to_string());
                }
                if w >= 640.0 || !self.has_block() {
                    right.push(tf(format!("Phân cách: {}", if self.delim == b'\t' { "Tab".to_string() } else { format!("“{}”", delim_label(self.delim)) })));
                }
                if w >= 900.0 {
                    right.push(tf(format!("Phân tích {} ms", self.parse_ms)));
                }
            }
        } else if self.load_job.is_some() {
            left.push((0, t("Đang đọc…").to_string()));
        } else {
            left.push((0, t("Chưa có dữ liệu").to_string()));
        }
        let width = |s: &str| ui.fonts_mut(|f| f.layout_no_wrap(s.to_string(), FontId::proportional(11.5), Color32::WHITE).size().x);
        // The bar's padding, and its 16 px between items.
        let taken: f32 = 24.0 + right.iter().map(|s| width(s) + 16.0).sum::<f32>();
        let sizes: Vec<(u8, f32)> = left.iter().map(|(k, s)| (*k, width(s))).collect();
        let keep = fit_items(&sizes, ui.available_width() - taken, 16.0);
        let left: Vec<String> = left.into_iter().zip(keep).filter(|(_, k)| *k).map(|((_, s), _)| s).collect();
        kit::status_bar(ui, p, &left, &right);
    }

    /// Ctrl+G: a row by its number.
    fn goto_modal(&mut self, ctx: &egui::Context, p: &Palette) {
        let Some((mut text, err)) = self.goto.take() else { return };
        let (mut go, mut close) = (false, false);
        let title = tf(format!("Tới dòng (1–{})", fmt_count(self.table.rows.len())));
        let r = egui::Modal::new(egui::Id::NULL.with("tbt-goto")).frame(egui::Frame::new().fill(p.bg).stroke(Stroke::new(1.0, p.border)).corner_radius(10).inner_margin(18)).show(ctx, |ui| {
            ui.set_width(280.0_f32.min(ctx.content_rect().width() - 60.0));
            ui.label(RichText::new(title).family(crate::theme::semibold()).size(15.0));
            ui.add_space(8.0);
            let r = ui.add(egui::TextEdit::singleline(&mut text).hint_text(t("Số dòng")).desired_width(f32::INFINITY).margin(egui::Margin::symmetric(8, 4)).min_size(egui::vec2(0.0, CTRL_H)).align(egui::Align2::LEFT_CENTER));
            if std::mem::take(&mut self.goto_focus) {
                r.request_focus();
            }
            go = r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
            if let Some(e) = &err {
                ui.add_space(4.0);
                ui.label(RichText::new(e).color(kit::bad_text(p)));
            }
            ui.add_space(14.0);
            ui.horizontal(|ui| {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    go |= ui.add(kit::primary(t("Tới"), p).min_size(egui::vec2(0.0, CTRL_H))).clicked();
                    close = kit::btn(ui, p, "", t("Huỷ")).clicked();
                });
            });
        });
        if close || r.should_close() {
            ctx.memory_mut(|m| m.request_focus(grid_id()));
            return;
        }
        if !go {
            self.goto = Some((text, err));
            return;
        }
        match self.find_row(&text) {
            Ok(vp) => {
                let c = self.sel.map_or(0, |s| s.1);
                self.jump_sel(vp, c, false);
                ctx.memory_mut(|m| m.request_focus(grid_id()));
                ctx.request_repaint();
            }
            Err(e) => {
                self.goto = Some((text, Some(e)));
                self.goto_focus = true;
            }
        }
    }

    fn modal(&mut self, ctx: &egui::Context, p: &Palette) {
        self.goto_modal(ctx, p);
        let Some(pending) = &self.pending else { return };
        let fresh = ctx.input(|i| i.time) <= self.pending_at;
        let icon = if matches!(pending, Pending::Overwrite | Pending::Lossy) { "save" } else { "trash" };
        let (title, body, ok) = match pending {
            Pending::Overwrite => (t("File đã thay đổi trên đĩa").to_string(), t("Chương trình khác đã sửa file này sau khi bạn mở. Ghi đè sẽ mất các thay đổi đó; để giữ cả hai, bấm Huỷ rồi chọn “Lưu thành…”.").to_string(), t("Ghi đè")),
            Pending::Lossy => (t("File có ký tự không đọc được").to_string(), t("Lưu sẽ ghi “\u{fffd}” đè lên các ký tự đó, không lấy lại được. Để giữ chúng, bấm Huỷ rồi chọn bảng mã khác ở tab Văn bản nguồn.").to_string(), t("Ghi đè")),
            Pending::HeaderOn => (t("Bỏ tên cột đã đặt?").to_string(), t("Lấy dòng đầu làm tiêu đề sẽ thay các tên cột bạn đã đặt. Không hoàn tác được.").to_string(), t("Dùng dòng đầu")),
            Pending::DelCol(c, filled) => {
                let (c, filled) = (*c, *filled);
                let name = self.table.headers.get(c).map_or(String::new(), |h| short_line(h, 60));
                (tf(format!("Xoá cột “{name}”?")), tf(format!("Cột này có {} ô có dữ liệu. Có thể hoàn tác bằng Ctrl+Z.", fmt_count(filled))), t("Xoá cột"))
            }
            _ => (t("Bỏ các chỉnh sửa?").to_string(), t("Bảng có chỉnh sửa chưa được lưu ra file. Tiếp tục sẽ bỏ các chỉnh sửa này.").to_string(), t("Bỏ chỉnh sửa")),
        };
        let mut choice: Option<bool> = None;
        let r = egui::Modal::new(egui::Id::NULL.with("tbt-confirm")).frame(egui::Frame::new().fill(p.bg).stroke(Stroke::new(1.0, p.border)).corner_radius(10).inner_margin(18)).show(ctx, |ui| {
            ui.set_width(380.0_f32.min(ctx.content_rect().width() - 60.0));
            ui.label(RichText::new(&title).family(crate::theme::semibold()).size(15.0));
            ui.add_space(6.0);
            ui.add(egui::Label::new(RichText::new(&body).color(p.fg2)).wrap());
            ui.add_space(14.0);
            ui.horizontal(|ui| {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let b = kit::danger_btn(ui, p, icon, ok);
                    if b.clicked() || (!fresh && ui.input(|i| i.key_pressed(Key::Enter))) {
                        choice = Some(true);
                    }
                    if kit::btn(ui, p, "", t("Huỷ")).clicked() {
                        choice = Some(false);
                    }
                });
            });
        });
        if r.should_close() && choice.is_none() {
            choice = Some(false);
        }
        match choice {
            Some(true) => {
                if let Some(p) = self.pending.take() {
                    self.run_pending(ctx, p);
                }
            }
            Some(false) => self.pending = None,
            None => {}
        }
    }
}

/// Puts the editor's caret after the last char (its id keeps the caret of the previous edit).
fn caret_to_end(ctx: &egui::Context, id: egui::Id, text: &str) {
    let mut st = egui::TextEdit::load_state(ctx, id).unwrap_or_default();
    let end = egui::text::CCursor::new(text.chars().count());
    st.cursor.set_char_range(Some(egui::text::CCursorRange::one(end)));
    st.store(ctx, id);
}

/// How a cell editor that just lost focus ends: Esc cancels, Enter saves and goes down, Tab saves
/// and goes right (Shift+Tab left), a click elsewhere saves.
fn edit_end(ui: &egui::Ui) -> Act {
    let (esc, enter, tab, shift) = ui.input(|i| (i.key_pressed(Key::Escape), i.key_pressed(Key::Enter), i.key_pressed(Key::Tab), i.modifiers.shift));
    if esc {
        Act::Cancel
    } else if enter {
        Act::Commit(1, 0)
    } else if tab {
        Act::Commit(0, if shift { -1 } else { 1 })
    } else {
        Act::Commit(0, 0)
    }
}

/// Roughly how many cells `text` splits into with delimiter `d`: the first 64 KB counted, scaled
/// to the whole text.
pub fn estimate_cells(text: &str, d: u8) -> usize {
    let b = text.as_bytes();
    let n = b.len().min(64 * 1024);
    if n == 0 {
        return 0;
    }
    let cells: usize = count_per_record(&b[..n], d, usize::MAX).iter().map(|c| c + 1).sum();
    (cells as f64 * (b.len() as f64 / n as f64)) as usize
}

/// How many cells `recs` make once every row is padded to the widest: one stray line with 30,000
/// commas in a file of 100,000 short ones makes billions.
pub fn padded_cells(recs: &[Vec<String>]) -> usize {
    recs.len().saturating_mul(recs.iter().map(Vec::len).max().unwrap_or(0))
}

/// Decodes and parses on a worker: the delimiter is the forced one or guessed. A text that would
/// split into more than `MAX_CELLS` cells is refused before parsing (each cell costs memory
/// besides its text; running out would close the whole app).
fn build(raw: Arc<String>, forced: Option<u8>, header: bool, name: String, path: Option<PathBuf>, t0: Instant) -> Result<Loaded, String> {
    let text = strip_bom(&raw);
    let delim = forced.unwrap_or_else(|| detect_delimiter(text));
    let fits = |n: usize| if n > MAX_CELLS { Err(tf(format!("Bảng quá lớn: khoảng {} ô, giới hạn là {} ô.", fmt_count(n), fmt_count(MAX_CELLS)))) } else { Ok(()) };
    fits(estimate_cells(text, delim))?;
    let recs = parse_records(text, delim);
    fits(padded_cells(&recs))?;
    let head = if header { recs.first().cloned() } else { None };
    let table = Table::from_records(recs, header);
    let crlf = uses_crlf(text);
    Ok(Loaded { table, delim, raw: raw.clone(), name, path, ms: t0.elapsed().as_millis(), bom: false, crlf, enc: "", lossy: false, utf8: false, head, stamp: None })
}

/// Whether the first line break of `text` (in its first 64 KB) is CRLF.
pub fn uses_crlf(text: &str) -> bool {
    let b = &text.as_bytes()[..text.len().min(64 * 1024)];
    b.iter().position(|&c| c == b'\n').is_some_and(|i| i > 0 && b[i - 1] == b'\r')
}

// ---------------------------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    fn tbl(csv: &str) -> Table {
        Table::from_records(parse_records(csv, detect_delimiter(csv)), true)
    }

    fn all(t: &Table) -> Vec<u32> {
        (0..t.rows.len() as u32).collect()
    }

    #[test]
    fn decodes_boms() {
        assert_eq!(decode_bytes(b"\xEF\xBB\xBFa,b".to_vec()), "a,b");
        assert_eq!(decode_bytes(vec![0xFF, 0xFE, b'a', 0, b',', 0, b'b', 0]), "a,b");
        assert_eq!(decode_bytes(vec![0xFE, 0xFF, 0, b'a', 0, b';', 0, b'b']), "a;b");
        assert_eq!(decode_bytes(vec![b'a', 0xFF, b'b']), "a\u{FFFD}b");
        assert_eq!(strip_bom("\u{feff}x"), "x");
    }

    #[test]
    fn detects_delimiters() {
        assert_eq!(detect_delimiter("a,b,c\n1,2,3\n"), b',');
        assert_eq!(detect_delimiter("a;b;c\n\"1,5\";2;3\n4,1;5;6\n"), b';');
        assert_eq!(detect_delimiter("a\tb\n1\t2\n"), b'\t');
        assert_eq!(detect_delimiter("a|b|c\n1|2|3\n"), b'|');
        assert_eq!(detect_delimiter("just one column\nvalue\n"), b',');
        // Commas inside quotes do not count.
        assert_eq!(detect_delimiter("\"x, y, z\";b\n\"p, q\";c\n"), b';');
    }

    #[test]
    fn parses_quotes_newlines_and_crlf() {
        let r = parse_records("a,\"b,c\",\"d \"\"q\"\"\"\r\n1,\"line1\nline2\",3\r\n\r\n4,5,6", b',');
        assert_eq!(r, vec![vec!["a", "b,c", "d \"q\""], vec!["1", "line1\nline2", "3"], vec!["4", "5", "6"]]);
        assert_eq!(parse_records("a,b\n,\n", b','), vec![vec!["a", "b"], vec!["", ""]]);
        assert_eq!(parse_records("x,\"\"\n", b','), vec![vec!["x", ""]]);
        assert_eq!(parse_records("ab\"c,d\n", b','), vec![vec!["ab\"c", "d"]]);
        assert!(parse_records("", b',').is_empty());
        assert_eq!(parse_records("só,ữ\n", b','), vec![vec!["só", "ữ"]]);
    }

    #[test]
    fn builds_tables_with_and_without_header() {
        let t = Table::from_records(parse_records("a,,c\n1,2\n3,4,5,6\n", b','), true);
        assert_eq!(t.headers, vec!["a", "col2", "c", "col4"]);
        assert_eq!(t.rows, vec![vec!["1", "2", "", ""], vec!["3", "4", "5", "6"]]);
        let t = Table::from_records(parse_records("a,b\n1,2\n", b','), false);
        assert_eq!(t.headers, vec!["col1", "col2"]);
        assert_eq!(t.rows.len(), 2);
        let mut t2 = t.clone();
        assert!(t2.set_header_row(true));
        assert_eq!(t2.headers, vec!["a", "b"]);
        assert!(t2.set_header_row(false));
        assert_eq!(t2.rows[0], vec!["a", "b"]);
        assert_eq!(t2.headers, vec!["col1", "col2"]);
        assert_eq!(unique_names(&["id".into(), "ID".into(), "".into(), "id".into()]), vec!["id", "ID_2", "col3", "id_3"]);
    }

    #[test]
    fn filters_and_sorts() {
        let t = tbl("name,n\nitem10,5\nItem2,\nÂu,-1\nitem1,2.5\n");
        let v = compute_view(&t, &Spec { query: "ITEM".into(), ..Default::default() });
        assert_eq!(v, vec![0, 1, 3]);
        let v = compute_view(&t, &Spec { query: "âu".into(), ..Default::default() });
        assert_eq!(v, vec![2]);
        let v = compute_view(&t, &Spec { query: "5".into(), col: Some(0), ..Default::default() });
        assert!(v.is_empty());
        let v = compute_view(&t, &Spec { sort: Some((0, false)), ..Default::default() });
        assert_eq!(v, vec![3, 1, 0, 2]);
        // Numbers by value, empty last in both directions.
        assert_eq!(compute_view(&t, &Spec { sort: Some((1, false)), ..Default::default() }), vec![2, 3, 0, 1]);
        assert_eq!(compute_view(&t, &Spec { sort: Some((1, true)), ..Default::default() }), vec![0, 3, 2, 1]);
        assert_eq!(natural_cmp("a2", "a10"), Ordering::Less);
        assert_eq!(natural_cmp("a02", "a2"), Ordering::Greater);
        assert!(contains_ci("Hello", "ell") && !contains_ci("He", "hello"));
    }

    #[test]
    fn classifies_and_dates() {
        assert_eq!(classify("42"), CellKind::Int);
        assert_eq!(classify("-3.5e2"), CellKind::Float);
        assert_eq!(classify("Yes"), CellKind::Bool);
        assert_eq!(classify("2024-02-29"), CellKind::Date);
        assert_eq!(classify("31/12/2023 23:59"), CellKind::Date);
        assert_eq!(classify("inf"), CellKind::Text);
        assert_eq!(classify("12/2023"), CellKind::Text);
        assert_eq!(date_key("05.03.2021"), Some("2021-03-05".into()));
        assert_eq!(date_key("2021-13-01"), None);
        assert_eq!(date_key("2021-01-01T10:00:00Z"), Some("2021-01-01 10:00:00Z".into()));
        assert_eq!(merge_kind(CellKind::Int, CellKind::Float), CellKind::Float);
        assert_eq!(merge_kind(CellKind::Int, CellKind::Date), CellKind::Text);
        assert_eq!(merge_kind(CellKind::Empty, CellKind::Bool), CellKind::Bool);
    }

    #[test]
    fn column_stats() {
        let t = tbl("n,d,s\n10,02/01/2024,b\n,2023-12-31,a10\n-2.5,,a9\n10,2024-01-01,b\n");
        let v = all(&t);
        let s = col_stats(&t, &v, 0);
        assert_eq!((s.kind, s.filled, s.empty, s.distinct), (CellKind::Float, 3, 1, 2));
        assert_eq!((s.min.as_str(), s.max.as_str()), ("-2.5", "10"));
        assert_eq!(s.sum, Some(17.5));
        assert!((s.mean.unwrap() - 17.5 / 3.0).abs() < 1e-9);
        let s = col_stats(&t, &v, 1);
        assert_eq!(s.kind, CellKind::Date);
        assert_eq!((s.min.as_str(), s.max.as_str()), ("2023-12-31", "02/01/2024"));
        let s = col_stats(&t, &v, 2);
        assert_eq!((s.kind, s.distinct), (CellKind::Text, 3));
        assert_eq!((s.min.as_str(), s.max.as_str()), ("a9", "b"));
        assert_eq!(s.mean, None);
        assert_eq!(all_stats(&t, &[]).iter().map(|s| s.kind).collect::<Vec<_>>(), vec![CellKind::Empty; 3]);
    }

    #[test]
    fn csv_round_trip() {
        let t = tbl("a,b,c\n\"x, y\",\"he said \"\"hi\"\"\",\"two\nlines\"\n , trailing ,plain\n");
        for d in DELIMS {
            let out = to_csv(&t, &all(&t), d, true, d == b';');
            let back = Table::from_records(parse_records(&out, d), true);
            assert_eq!(back, t, "delimiter {}", d as char);
        }
        let one = Table { headers: vec!["h".into()], rows: vec![vec!["".into()], vec!["v".into()]] };
        let out = to_csv(&one, &all(&one), b',', true, false);
        assert_eq!(out, "h\n\"\"\nv\n");
        assert_eq!(Table::from_records(parse_records(&out, b','), true), one);
        assert_eq!(to_csv(&t, &[0], b',', false, true), "\"x, y\",\"he said \"\"hi\"\"\",\"two\nlines\"\r\n");
    }

    #[test]
    fn json_output() {
        let t = tbl("id,zip,ok,name,name\n1,007,true,\"A \"\"b\"\"\",x\n2,123,no,,y\n");
        let v = all(&t);
        let pretty = to_json(&t, &v, JsonStyle::Pretty, true);
        let parsed: serde_json::Value = serde_json::from_str(&pretty).unwrap();
        assert_eq!(parsed[0]["id"], serde_json::json!(1));
        assert_eq!(parsed[0]["zip"], serde_json::json!("007"));
        assert_eq!(parsed[1]["zip"], serde_json::json!(123));
        assert_eq!(parsed[1]["ok"], serde_json::json!(false));
        assert_eq!(parsed[0]["name"], serde_json::json!("A \"b\""));
        assert_eq!(parsed[1]["name"], serde_json::Value::Null);
        assert_eq!(parsed[0]["name_2"], serde_json::json!("x"));
        let plain: serde_json::Value = serde_json::from_str(&to_json(&t, &v, JsonStyle::Compact, false)).unwrap();
        assert_eq!(plain[0]["id"], serde_json::json!("1"));
        assert_eq!(plain[1]["name"], serde_json::json!(""));
        let lines = to_json(&t, &v, JsonStyle::Lines, true);
        assert_eq!(lines.lines().count(), 2);
        for l in lines.lines() {
            serde_json::from_str::<serde_json::Value>(l).unwrap();
        }
        assert_eq!(to_json(&t, &[], JsonStyle::Pretty, true), "[]\n");
        assert!(is_json_number("-0.5e10") && is_json_number("0") && !is_json_number("01") && !is_json_number("1.") && !is_json_number("+1"));
    }

    #[test]
    fn markdown_and_html() {
        let t = tbl("name,n\na|b,1\n\"x\ny\",22\n");
        let md = to_markdown(&t, &all(&t));
        let lines: Vec<&str> = md.lines().collect();
        assert_eq!(lines[0], "| name   |   n |");
        assert_eq!(lines[1], "| ------ | --: |");
        assert_eq!(lines[2], "| a\\|b   |   1 |");
        assert_eq!(lines[3], "| x<br>y |  22 |");
        let html = to_html(&t, &[0]);
        assert!(html.contains("<th>name</th><th>n</th>"));
        assert!(html.contains("<tr><td>a|b</td><td>1</td></tr>"));
        let t2 = tbl("a\n\"<b> & \"\"q\"\"\"\n");
        assert!(to_html(&t2, &[0]).contains("<td>&lt;b&gt; &amp; &quot;q&quot;</td>"));
    }

    #[test]
    fn sql_output() {
        let t = tbl("id,name,ok,when\n1,O'Brien,true,05/03/2021\n2,,false,2021-03-06\n");
        let v = all(&t);
        let mut o = OutOpts { fmt: Fmt::Sql, dialect: Dialect::Postgres, sql_table: "s.people".into(), sql_batch: true, sql_create: true, sql_null: true, ..Default::default() };
        let s = to_sql(&t, &v, &o);
        assert!(s.starts_with("CREATE TABLE \"s\".\"people\" (\n  \"id\" BIGINT,\n  \"name\" TEXT,\n  \"ok\" BOOLEAN,\n  \"when\" DATE\n);\n\n"), "{s}");
        assert!(s.contains("INSERT INTO \"s\".\"people\" (\"id\", \"name\", \"ok\", \"when\") VALUES\n  (1, 'O''Brien', TRUE, '2021-03-05'),\n  (2, NULL, FALSE, '2021-03-06');\n"), "{s}");
        o.dialect = Dialect::MySql;
        o.sql_batch = false;
        o.sql_create = false;
        o.sql_null = false;
        let s = to_sql(&t, &v, &o);
        assert_eq!(s.lines().count(), 2);
        assert!(s.starts_with("INSERT INTO `s`.`people` (`id`, `name`, `ok`, `when`) VALUES (1, 'O''Brien', TRUE, '2021-03-05');"), "{s}");
        assert!(s.contains("(2, '', FALSE"));
        o.dialect = Dialect::SqlServer;
        let t2 = tbl("a\\b,c]\nHà\\Nội,x\n");
        let s = to_sql(&t2, &[0], &o);
        assert!(s.contains("([a\\b], [c]]])"), "{s}");
        assert!(s.contains("(N'Hà\\Nội', 'x')"), "{s}");
        o.dialect = Dialect::MySql;
        assert!(to_sql(&t2, &[0], &o).contains("'Hà\\\\Nội'"));
        o.dialect = Dialect::Sqlite;
        o.sql_create = true;
        assert!(to_sql(&t, &v, &o).contains("\"ok\" INTEGER"));
        assert!(to_sql(&t, &v, &o).contains("(1, 'O''Brien', 1, '2021-03-05')"));
        // Batches split at SQL_BATCH rows.
        let big = Table { headers: vec!["n".into()], rows: (0..SQL_BATCH + 1).map(|i| vec![i.to_string()]).collect() };
        o.sql_batch = true;
        o.sql_create = false;
        assert_eq!(to_sql(&big, &all(&big), &o).matches("INSERT INTO").count(), 2);
    }

    #[test]
    fn helpers() {
        assert_eq!(fmt_count(1234567), "1,234,567");
        assert_eq!(fmt_count(12), "12");
        assert_eq!(fmt_num(2.0), "2");
        assert_eq!(fmt_num(2.125), "2.125");
        assert_eq!(cell_text("a\r\nb\tc"), "a↵b c");
        assert_eq!(out_ext(&OutOpts { fmt: Fmt::Csv, delim: b'\t', ..Default::default() }), "tsv");
        assert_eq!(table_ident("  ", Dialect::SqlServer), "[my_table]");
        let mut r = vec!["a".to_string(), "b".to_string()];
        push_recent(&mut r, "B");
        assert_eq!(r, vec!["B", "a"]);
    }

    fn state_with(csv: &str) -> State {
        let mut s = State::with_saved(Saved::default());
        s.set_table(tbl(csv), "t".into(), None, None, b',', 0);
        s
    }

    #[test]
    fn row_ops_patch_the_view_and_undo() {
        let ctx = egui::Context::default();
        let mut s = state_with("k\nc\na\nb\n");
        s.view = Arc::new(compute_view(&s.table, &Spec { sort: Some((0, false)), ..Default::default() }));
        assert_eq!(*s.view, vec![1, 2, 0]);
        // Insert below "a" (view position 0, data row 1).
        s.sel = Some((1, 0));
        s.insert_row(true);
        assert_eq!(s.table.rows.len(), 4);
        assert_eq!(*s.view, vec![1, 2, 3, 0]);
        assert_eq!(s.sel, Some((2, 0)));
        assert!(s.dirty);
        // Delete "b" (now data row 3).
        s.sel = Some((3, 0));
        s.delete_row(&ctx);
        assert_eq!(s.table.rows.iter().map(|r| r[0].as_str()).collect::<Vec<_>>(), vec!["c", "a", ""]);
        assert_eq!(*s.view, vec![1, 2, 0]);
        s.undo_last(&ctx);
        assert_eq!(s.table.rows[3][0], "b");
        assert_eq!(*s.view, vec![1, 2, 3, 0]);
        s.undo_last(&ctx);
        assert_eq!(s.table.rows.iter().map(|r| r[0].as_str()).collect::<Vec<_>>(), vec!["c", "a", "b"]);
        assert_eq!(*s.view, vec![1, 2, 0]);
        assert!(!s.dirty);
    }

    #[test]
    fn cell_and_column_ops_undo() {
        let ctx = egui::Context::default();
        let mut s = state_with("a,b\n1,2\n3,4\n");
        s.sel = Some((1, 1));
        s.begin_edit(Some("x".into()));
        s.commit_edit();
        assert_eq!(s.table.rows[1][1], "x");
        s.spec.sort = Some((1, false));
        s.delete_col_now(&ctx, 0);
        assert_eq!(s.table.headers, vec!["b"]);
        assert_eq!(s.spec.sort, Some((0, false)));
        assert_eq!(s.sel, Some((1, 0)));
        s.insert_col(0);
        s.cancel_edit();
        assert_eq!(s.table.headers, vec!["col2", "b"]);
        assert_eq!(s.table.rows[0], vec!["", "2"]);
        s.undo_last(&ctx);
        s.undo_last(&ctx);
        assert_eq!(s.table.headers, vec!["a", "b"]);
        assert_eq!(s.table.rows[1], vec!["3", "x"]);
        assert_eq!(s.widths.len(), 2);
        s.undo_last(&ctx);
        assert_eq!(s.table.rows[1][1], "4");
        assert!(!s.dirty);
    }

    #[test]
    fn paste_block_and_header_toggle() {
        let ctx = egui::Context::default();
        let mut s = state_with("a,b,c\n1,2,3\n4,5,6\n");
        s.sel = Some((0, 1));
        s.paste_cells(&ctx, "x\ty\tz\np\tq\n");
        assert_eq!(s.table.rows, vec![vec!["1", "x", "y"], vec!["4", "p", "q"]]);
        s.undo_last(&ctx);
        assert_eq!(s.table.rows, vec![vec!["1", "2", "3"], vec!["4", "5", "6"]]);
        s.paste_cells(&ctx, "one, value");
        assert_eq!(s.table.rows[0][1], "one, value");
        s.toggle_header();
        assert!(!s.header);
        assert_eq!(s.table.headers, vec!["col1", "col2", "col3"]);
        assert_eq!(s.table.rows[0], vec!["a", "b", "c"]);
        assert_eq!(s.view.len(), 3);
        assert!(s.undo.is_empty());
        s.toggle_header();
        assert_eq!(s.table.headers, vec!["a", "b", "c"]);
        assert_eq!(s.view.len(), 2);
    }

    #[test]
    fn keeps_blank_lines_when_asked() {
        assert_eq!(parse_records_opt("a\n\nb", b'\t', true), vec![vec!["a"], vec![""], vec!["b"]]);
        assert_eq!(parse_records("a\n\nb", b'\t'), vec![vec!["a"], vec!["b"]]);
        assert_eq!(parse_records_opt("x\ty\n\t\nz\tw", b'\t', true), vec![vec!["x", "y"], vec!["", ""], vec!["z", "w"]]);
    }

    #[test]
    fn replaces_ignoring_case() {
        assert_eq!(replace_ci("Ha Noi, ha noi", "ha", "HN").as_deref(), Some("HN Noi, HN noi"));
        assert_eq!(replace_ci("abc", "x", "y"), None);
        assert_eq!(replace_ci("abc", "", "y"), None);
        assert_eq!(replace_ci("aaaa", "aa", "b").as_deref(), Some("bb"));
        assert_eq!(replace_ci("Đà Nẵng ĐÀ", "đà", "Da").as_deref(), Some("Da Nẵng Da"));
        assert_eq!(replace_ci("x.y", ".", "").as_deref(), Some("xy"));
        assert_eq!(replace_ci("Ünïcode", "ünï", "U").as_deref(), Some("Ucode"));
    }

    #[test]
    fn sums_blocks_and_picks_save_options() {
        let mut s = Summary::default();
        for v in ["1", " 2.5 ", "x", "", "-0.5"] {
            s.add(v);
        }
        assert_eq!((s.filled, s.nums), (4, 3));
        assert_eq!(s.sum, 3.0);
        assert_eq!(s.mean(), Some(1.0));
        assert_eq!(Summary::default().mean(), None);
        assert_eq!(save_delim(Path::new("a.tsv"), b','), b'\t');
        assert_eq!(save_delim(Path::new("a.CSV"), b'\t'), b',');
        assert_eq!(save_delim(Path::new("a.csv"), b';'), b';');
        assert_eq!(save_delim(Path::new("a.txt"), b'|'), b'|');
        assert!(uses_crlf("a,b\r\nc,d\r\n"));
        assert!(!uses_crlf("a,b\nc,d\r\n"));
        assert!(!uses_crlf("a,b"));
    }

    fn col0(s: &State) -> Vec<&str> {
        s.table.rows.iter().map(|r| r[0].as_str()).collect()
    }

    #[test]
    fn block_select_copy_clear_and_paste() {
        let ctx = egui::Context::default();
        let mut s = state_with("a,b,c\n1,2,3\n4,5,6\n7,8,9\n");
        s.sel = Some((0, 0));
        s.move_sel(1, 1, true);
        assert_eq!(s.sel_range(), Some((0, 1, 0, 1)));
        assert_eq!(s.sel_text().unwrap(), "1\t2\n4\t5\n");
        s.clear_sel();
        assert_eq!(s.table.rows[1], vec!["", "", "6"]);
        s.undo_last(&ctx);
        assert_eq!(s.table.rows[1], vec!["4", "5", "6"]);
        // One value over a block fills it.
        s.anchor = Some((0, 1));
        s.sel = Some((2, 1));
        s.paste_cells(&ctx, "z");
        assert_eq!(s.table.rows.iter().map(|r| r[1].as_str()).collect::<Vec<_>>(), vec!["z", "z", "z"]);
        s.undo_last(&ctx);
        // A column with a blank cell keeps its rows; rows past the end are added.
        s.select(2, 0);
        s.paste_cells(&ctx, "p\n\nq\n");
        assert_eq!(col0(&s), vec!["1", "4", "p", "", "q"]);
        assert_eq!(s.view.len(), 5);
        s.undo_last(&ctx);
        assert_eq!(col0(&s), vec!["1", "4", "7"]);
        assert_eq!(s.view.len(), 3);
        s.redo_last(&ctx);
        assert_eq!(col0(&s), vec!["1", "4", "p", "", "q"]);
        assert_eq!(*s.view, vec![0, 1, 2, 3, 4]);
        // Ctrl+A covers every shown cell.
        s.select_all();
        assert_eq!(s.sel_range(), Some((0, 4, 0, 2)));
        assert_eq!(s.sel_cells(), 15);
    }

    #[test]
    fn deletes_block_rows_in_a_filtered_sorted_view_and_redoes() {
        let ctx = egui::Context::default();
        let mut s = state_with("k\nd\na\nc\nb\ne\n");
        // Sorted, "e" filtered out: view a(1), b(3), c(2), d(0).
        s.view = Arc::new(vec![1, 3, 2, 0]);
        s.sel = Some((3, 0));
        s.anchor = Some((2, 0));
        s.delete_row(&ctx);
        assert_eq!(col0(&s), vec!["d", "a", "e"]);
        assert_eq!(*s.view, vec![1, 0]);
        assert_eq!(s.sel, Some((0, 0)), "the cursor moves to the row now in its place");
        s.undo_last(&ctx);
        assert_eq!(col0(&s), vec!["d", "a", "c", "b", "e"]);
        assert_eq!(*s.view, vec![1, 3, 2, 0]);
        assert!(!s.dirty);
        s.redo_last(&ctx);
        assert_eq!(col0(&s), vec!["d", "a", "e"]);
        assert_eq!(*s.view, vec![1, 0]);
        assert!(s.dirty);
        s.undo_last(&ctx);
        assert!(!s.dirty);
    }

    #[test]
    fn a_new_edit_drops_redo_and_a_lost_saved_state() {
        let ctx = egui::Context::default();
        let mut s = state_with("a\n1\n");
        s.select(0, 0);
        s.begin_edit(Some("x".into()));
        s.commit_edit();
        // Saved here, with "x".
        s.clean_len = s.undo.len();
        s.dirty = false;
        s.undo_last(&ctx);
        assert!(s.dirty);
        assert_eq!(s.redo.len(), 1);
        s.begin_edit(Some("y".into()));
        s.commit_edit();
        assert!(s.redo.is_empty());
        s.begin_edit(Some("z".into()));
        s.commit_edit();
        s.undo_last(&ctx);
        // Back to "y" at the saved depth, but "y" is not what was saved.
        assert_eq!(s.table.rows[0][0], "y");
        assert!(s.dirty);
    }

    #[test]
    fn replace_all_in_shown_rows() {
        let ctx = egui::Context::default();
        let mut s = state_with("name,city\nAn,Ha Noi\nBinh,HCM\nChi,ha noi\n");
        s.spec.query = "ha noi".into();
        s.view = Arc::new(compute_view(&s.table, &s.spec));
        s.replace_with = "Hà Nội".into();
        assert_eq!(s.replace_all(), 2);
        assert_eq!(s.table.rows.iter().map(|r| r[1].as_str()).collect::<Vec<_>>(), vec!["Hà Nội", "HCM", "Hà Nội"]);
        s.undo_last(&ctx);
        assert_eq!(s.table.rows[2][1], "ha noi");
        // Only the filtered column.
        s.spec = Spec { query: "n".into(), col: Some(0), ..Default::default() };
        s.view = Arc::new(compute_view(&s.table, &s.spec));
        s.replace_with = "N".into();
        assert_eq!(s.replace_all(), 2);
        assert_eq!(s.table.rows[0], vec!["AN", "Ha Noi"]);
    }

    #[test]
    fn bulk_row_ops_on_a_large_table() {
        let ctx = egui::Context::default();
        let mut text = String::from("id\n");
        for i in 0..100_000 {
            let _ = writeln!(text, "{i}");
        }
        let mut s = State::with_saved(Saved::default());
        s.set_table(tbl(&text), "t".into(), None, None, b',', 0);
        s.sel = Some((99_999, 0));
        s.anchor = Some((10, 0));
        let t0 = Instant::now();
        s.delete_row(&ctx);
        assert_eq!(s.table.rows.len(), 10);
        s.undo_last(&ctx);
        assert_eq!(s.table.rows.len(), 100_000);
        assert_eq!(s.table.rows[54_321][0], "54321");
        assert_eq!(s.vpos_of(77_777), Some(77_777));
        assert!(t0.elapsed() < Duration::from_secs(10));
    }

    #[test]
    fn large_parse_and_view() {
        let mut text = String::from("id,name,score\n");
        for i in 0..100_000 {
            let _ = writeln!(text, "{i},\"name {i}\",{}", i % 97);
        }
        let t = Table::from_records(parse_records(&text, detect_delimiter(&text)), true);
        assert_eq!((t.rows.len(), t.cols()), (100_000, 3));
        let v = compute_view(&t, &Spec { query: "name 9999".into(), sort: Some((2, true)), ..Default::default() });
        assert_eq!(v.len(), 11);
        let st = all_stats(&t, &all(&t));
        assert_eq!(st[0].kind, CellKind::Int);
        assert_eq!(st[2].distinct, 97);
    }

    #[test]
    fn stray_quotes_do_not_fool_delimiter_detection() {
        assert_eq!(detect_delimiter("name;inch;note\nTV;15\";a,b\nPC;17\";c,d\nX;1;e,f\n"), b';');
        assert_eq!(detect_delimiter("a,b,c\n15\" screen,2,3\nx,y,z\n4,5,6\n"), b',');
        // Doubled quotes inside a quoted field stay inside it.
        assert_eq!(count_per_record(b"\"a \"\"x;y\"\" b\";c\n", b';', 10), vec![1]);
    }

    #[test]
    fn long_digit_ids_stay_text() {
        assert_eq!(classify("12345678901234567890"), CellKind::Text);
        assert_eq!(classify("123456789012345678"), CellKind::Int);
        let t = tbl("id\n12345678901234567891\n12345678901234567890\n");
        let parsed: serde_json::Value = serde_json::from_str(&to_json(&t, &all(&t), JsonStyle::Compact, true)).unwrap();
        assert_eq!(parsed[0]["id"], serde_json::json!("12345678901234567891"));
        // Sorted exactly, not tied as floats.
        assert_eq!(compute_view(&t, &Spec { sort: Some((0, false)), ..Default::default() }), vec![1, 0]);
    }

    #[test]
    fn formats_tiny_and_negative_zero() {
        assert_eq!(fmt_num(-0.0), "0");
        assert_eq!(fmt_num(0.00001), "1.000e-5");
        assert_eq!(fmt_num(-2.5), "-2.5");
    }

    #[test]
    fn formats_huge_numbers_short() {
        assert_eq!(fmt_num(1e300), "1e300");
        assert_eq!(fmt_num(-1.5e20), "-1.5e20");
        assert_eq!(fmt_num(999_999_999_999_999.0), "999999999999999");
    }

    #[test]
    fn builds_sql_in_lists() {
        assert_eq!(sql_in_list(["3", "1", " 3 ", "", "2"], Dialect::Postgres), ("(3, 1, 2)".to_string(), 3));
        assert_eq!(sql_in_list(["a", "O'Brien", "a", "007"], Dialect::Postgres), ("('a', 'O''Brien', '007')".to_string(), 3));
        assert_eq!(sql_in_list(["1", "x"], Dialect::MySql), ("('1', 'x')".to_string(), 2));
        assert_eq!(sql_in_list(["Hà"], Dialect::SqlServer), ("(N'Hà')".to_string(), 1));
        assert_eq!(sql_in_list(["12345678901234567890"], Dialect::Sqlite), ("('12345678901234567890')".to_string(), 1));
        assert_eq!(sql_in_list(["", " "], Dialect::Postgres), ("()".to_string(), 0));
    }

    #[test]
    fn pastes_into_a_table_without_rows_and_keeps_the_last_column() {
        let ctx = egui::Context::default();
        let mut s = State::with_saved(Saved::default());
        s.set_table(Table { headers: vec!["a".into(), "b".into()], rows: Vec::new() }, "t".into(), None, None, b',', 0);
        s.paste_cells(&ctx, "1\t2\n3\t4\n");
        assert_eq!(s.table.rows, vec![vec!["1", "2"], vec!["3", "4"]]);
        assert_eq!(*s.view, vec![0, 1]);
        assert_eq!(s.sel, Some((0, 0)));
        s.undo_last(&ctx);
        assert!(s.table.rows.is_empty() && s.view.is_empty());
        let mut s = state_with("only\nx\n");
        s.delete_col(&ctx, 0);
        assert_eq!((s.table.cols(), s.pending.is_none()), (1, true));
    }

    #[test]
    fn filter_conditions() {
        assert_eq!(parse_cond(">= 10"), Some((CmpOp::Ge, "10".into())));
        assert_eq!(parse_cond("<>X"), Some((CmpOp::Ne, "x".into())));
        assert_eq!(parse_cond("!"), None);
        assert_eq!(parse_cond("abc"), None);
        assert!(cell_meets("9.5", CmpOp::Lt, "10") && !cell_meets("", CmpOp::Lt, "10"));
        assert!(cell_meets("item10", CmpOp::Gt, "item9"));
        assert!(cell_meets("02/01/2024", CmpOp::Gt, "2023-12-31"));
        assert!(cell_meets(" ", CmpOp::Eq, "") && cell_meets("x", CmpOp::Ne, ""));
        assert!(cell_meets("anything", CmpOp::Gt, ""));
        let t = tbl("name,score\nAn,88\nBinh,92\nChi,\nDung,75\n");
        let v = |q: &str, col: Option<usize>| compute_view(&t, &Spec { query: q.into(), col, ..Default::default() });
        assert_eq!(v(">80", Some(1)), vec![0, 1]);
        assert_eq!(v("<=75", Some(1)), vec![3]);
        assert_eq!(v("=", Some(1)), vec![2]);
        assert_eq!(v("=an", Some(0)), vec![0]);
        assert_eq!(v("!n", Some(0)), vec![2]);
        // Over every column: negations need every cell, comparisons any.
        assert_eq!(v("!n", None), vec![2]);
        // A number compares with numbers only: names are not "greater than 90".
        assert_eq!(v(">90", None), vec![1]);
        assert!(!cell_meets("abc", CmpOp::Gt, "90") && !cell_meets("abc", CmpOp::Lt, "2024-01-01"));
    }

    #[test]
    fn value_filters_match_long_ids_exactly() {
        assert_eq!(value_filter(" >5 ", false), "=>5");
        assert_eq!(value_filter("Hà Nội", true), "!=Hà Nội");
        let t = tbl("id,city\n12345678901234567890,Hà Nội\n12345678901234567891,Huế\n>5,Hà Nội\n");
        let v = |q: String, col: usize| compute_view(&t, &Spec { query: q, col: Some(col), ..Default::default() });
        assert_eq!(v(value_filter("12345678901234567891", false), 0), vec![1]);
        assert_eq!(v(value_filter("12345678901234567891", true), 0), vec![0, 2]);
        assert_eq!(v(value_filter(">5", false), 0), vec![2]);
        assert_eq!(v(value_filter("HÀ NỘI", true), 1), vec![1]);
        assert!(cell_meets("12345678901234567891", CmpOp::Gt, "12345678901234567890"));
        assert!(cell_meets("99", CmpOp::Lt, "12345678901234567890"));
    }

    #[test]
    fn clean_up_finds_rows_and_cells() {
        let t = tbl("a,b\n1,x\n , \n1,x\n2, y \n,\n1,x\n");
        assert_eq!(duplicate_rows(&t), vec![2, 5]);
        assert_eq!(blank_rows(&t), vec![1, 4]);
        assert_eq!(trim_changes(&t), vec![(1, 0, String::new()), (1, 1, String::new()), (3, 1, "y".into())]);
    }

    #[test]
    fn clean_up_is_one_undo_step() {
        let ctx = egui::Context::default();
        let mut s = state_with("a,b\n1, x\n,\n1, x\n2,y\n");
        s.clean(&ctx, Clean::Dupes);
        assert_eq!(col0(&s), vec!["1", "", "2"]);
        s.clean(&ctx, Clean::Blank);
        assert_eq!(col0(&s), vec!["1", "2"]);
        s.clean(&ctx, Clean::Trim);
        assert_eq!(s.table.rows[0], vec!["1", "x"]);
        assert_eq!(*s.view, vec![0, 1]);
        s.undo_last(&ctx);
        s.undo_last(&ctx);
        s.undo_last(&ctx);
        assert_eq!(col0(&s), vec!["1", "", "1", "2"]);
        assert_eq!(s.table.rows[0][1], " x");
        assert_eq!(*s.view, vec![0, 1, 2, 3]);
        assert!(!s.dirty);
    }

    #[test]
    fn header_toggle_without_rows_keeps_the_flag() {
        let mut s = State::with_saved(Saved { header: false, ..Saved::default() });
        s.set_table(Table { headers: vec!["col1".into()], rows: Vec::new() }, "t".into(), None, None, b',', 0);
        s.toggle_header();
        assert!(!s.header);
        assert_eq!(s.table.headers, vec!["col1"]);
    }

    #[test]
    fn estimates_cells_for_the_size_guard() {
        assert_eq!(estimate_cells("", b','), 0);
        assert_eq!(estimate_cells("a,b\n1,2\n", b','), 4);
        let text = "1,2\n".repeat(200_000);
        let e = estimate_cells(&text, b',') as f64;
        assert!((e - 400_000.0).abs() < 4_000.0, "{e}");
        assert!(build(Arc::new("a,b\n1,2\n".into()), None, true, "t".into(), None, Instant::now()).is_ok());
    }

    #[test]
    fn reads_legacy_code_pages() {
        // "Hà Nội,Đà Nẵng" as Excel on a Vietnamese Windows saves it (Windows-1258).
        let vn = vec![b'H', 0xE0, b' ', b'N', 0xF4, 0xF2, b'i', b',', 0xD0, 0xE0, b' ', b'N', 0xE3, 0xDE, b'n', b'g'];
        assert_eq!(guess_legacy(&vn), InEnc::Win1258);
        assert_eq!(decode_with(vn.clone(), InEnc::Auto), ("Hà Nội,Đà Nẵng".to_string(), "Windows-1258"));
        // Letters 1258 has its own: ă ơ ư Ư, and ₫.
        assert_eq!(decode_legacy(&[0xE3, 0xF5, 0xFD, 0xDD, 0xFE], true), "ăơưƯ₫");
        // A mark after a letter that has no toned form stays a combining mark.
        assert_eq!(decode_legacy(&[b'x', 0xEC], true), "x\u{301}");
        let fr = vec![b'c', b'a', b'f', 0xE9, b' ', 0x80];
        assert_eq!(decode_with(fr.clone(), InEnc::Auto), ("café €".to_string(), "Windows-1252"));
        assert_eq!(decode_with(fr.clone(), InEnc::Utf8).0, "caf\u{FFFD} \u{FFFD}");
        assert_eq!(decode_with(vn.clone(), InEnc::Win1252).0, "Hà Nôòi,Ðà NãÞng");
        assert_eq!(decode_with("Hà Nội".as_bytes().to_vec(), InEnc::Auto), ("Hà Nội".to_string(), "UTF-8"));
        // A forced code page does not override a BOM.
        assert_eq!(decode_with(b"\xEF\xBB\xBFx".to_vec(), InEnc::Win1258), ("x".to_string(), "UTF-8 BOM"));
        assert_eq!(decode_with(vec![0xFF, 0xFE, b'a', 0], InEnc::Auto), ("a".to_string(), "UTF-16 LE"));
        assert_eq!(decode_legacy(&[0x81, 0x8A], true), "\u{81}\u{8A}");
        assert_eq!(decode_legacy(&[0x8A], false), "Š");
    }

    #[test]
    fn saves_user_named_headers_even_without_a_header_row() {
        let h = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert!(writes_header(true, &h(&["col1"])));
        assert!(!writes_header(false, &h(&["col1", "col2", "col17"])));
        assert!(writes_header(false, &h(&["col1", "Name"])));
        assert!(writes_header(false, &h(&["col"])));
        assert!(writes_header(false, &h(&["col1x"])));
    }

    #[test]
    fn fills_down_a_block_or_from_the_row_above() {
        let ctx = egui::Context::default();
        let mut s = state_with("a,b
1,x
2,
3,y
");
        // One cell: copies the cell above.
        s.select(1, 0);
        assert_eq!(s.fill_down(), 1);
        assert_eq!(col0(&s), vec!["1", "1", "3"]);
        // A block: the top row goes down to every row of it.
        s.anchor = Some((0, 0));
        s.sel = Some((2, 1));
        assert_eq!(s.fill_down(), 3);
        assert_eq!(s.table.rows, vec![vec!["1", "x"], vec!["1", "x"], vec!["1", "x"]]);
        s.undo_last(&ctx);
        assert_eq!(s.table.rows, vec![vec!["1", "x"], vec!["1", ""], vec!["3", "y"]]);
        s.undo_last(&ctx);
        assert_eq!(col0(&s), vec!["1", "2", "3"]);
        // The first shown row has nothing above it.
        s.select(0, 0);
        assert_eq!(s.fill_down(), 0);
        // In a sorted view, "above" is the row shown above.
        s.view = Arc::new(compute_view(&s.table, &Spec { sort: Some((0, true)), ..Default::default() }));
        s.select(1, 0);
        assert_eq!(s.fill_down(), 1);
        assert_eq!(col0(&s), vec!["1", "3", "3"]);
    }

    #[test]
    fn column_stats_keep_the_most_frequent_values() {
        let t = tbl("k\nb\na\nb\nc\na\nb\n\"\"\nd\n");
        let s = col_stats(&t, &all(&t), 0);
        assert_eq!(s.top, vec![("b".to_string(), 3), ("a".to_string(), 2)]);
        let many = Table { headers: vec!["n".into()], rows: (0..100).map(|i| vec![(i % 9).to_string()]).collect() };
        let s = col_stats(&many, &all(&many), 0);
        assert_eq!(s.top.len(), TOP_VALUES);
        assert_eq!(s.top[0], ("0".to_string(), 12));
        assert_eq!(s.top.iter().map(|x| x.0.as_str()).collect::<Vec<_>>(), vec!["0", "1", "2", "3", "4"]);
    }

    #[test]
    fn duplicates_rows_below_the_block_and_copies_with_headers() {
        let ctx = egui::Context::default();
        let mut s = state_with("a,b\n1,x\n2,y\n3,z\n");
        s.sel = Some((0, 0));
        s.anchor = Some((1, 1));
        assert_eq!(s.sel_text_headed().unwrap(), "a\tb\n1\tx\n2\ty\n");
        s.duplicate_rows(&ctx);
        assert_eq!(col0(&s), vec!["1", "2", "1", "2", "3"]);
        assert_eq!(*s.view, vec![0, 1, 2, 3, 4]);
        assert_eq!(s.sel_range(), Some((2, 3, 0, 1)), "the copies are selected");
        s.undo_last(&ctx);
        assert_eq!(col0(&s), vec!["1", "2", "3"]);
        s.redo_last(&ctx);
        assert_eq!(col0(&s), vec!["1", "2", "1", "2", "3"]);
        assert_eq!(split_key("Sửa ô  (F2)"), ("Sửa ô", "F2"));
        assert_eq!(split_key("Sao chép dòng (TSV)"), ("Sao chép dòng (TSV)", ""));
    }

    #[test]
    fn refuses_a_table_one_wide_line_would_blow_up() {
        let mut text = "a,b\n".repeat(10_000);
        text.push_str(&",".repeat(9_999));
        let recs = parse_records(&text, b',');
        assert_eq!(padded_cells(&recs), 10_001 * 10_000);
        assert!(build(Arc::new(text), Some(b','), true, "t".into(), None, Instant::now()).is_err());
        assert_eq!(padded_cells(&[]), 0);
        assert!(build(Arc::new("a,b\n1,2\n".into()), Some(b','), true, "t".into(), None, Instant::now()).is_ok());
    }

    #[test]
    fn undo_under_another_filter_makes_the_view_again() {
        let ctx = egui::Context::default();
        let mut s = state_with("a\nx\n\"\"\ny\n");
        s.applied = Some(s.spec.clone());
        s.select(1, 0);
        s.delete_row(&ctx);
        s.undo_last(&ctx);
        assert!(s.applied.is_some(), "every row shown in order: nothing to redo");
        // The blank row is removed while the filter hides it, then the filter goes.
        s.spec.query = "x".into();
        s.applied = Some(s.spec.clone());
        s.view = Arc::new(vec![0]);
        s.clean(&ctx, Clean::Blank);
        assert_eq!(col0(&s), vec!["x", "y"]);
        s.spec = Spec::default();
        s.applied = Some(Spec::default());
        s.view = Arc::new(vec![0, 1]);
        s.undo_last(&ctx);
        assert_eq!(col0(&s), vec!["x", "", "y"]);
        assert!(s.applied.is_none(), "or the blank row stays hidden without a filter");
        assert_eq!(compute_view(&s.table, &s.spec), vec![0, 1, 2]);
    }

    #[test]
    fn compares_long_ids_digit_by_digit() {
        // One float for both of each pair.
        assert!(!cell_meets("12345678901234567", CmpOp::Eq, "12345678901234568"));
        assert!(!cell_meets("9007199254740993", CmpOp::Eq, "9007199254740992"));
        assert!(cell_meets("9007199254740993", CmpOp::Gt, "9007199254740992"));
        assert!(cell_meets("-9007199254740993", CmpOp::Lt, "-9007199254740992"));
        assert!(!cell_meets("0012345678901234567", CmpOp::Eq, "12345678901234567"));
        assert!(cell_meets("007", CmpOp::Eq, "7") && cell_meets("-0", CmpOp::Eq, "0") && cell_meets("5.0", CmpOp::Eq, "5"));
        let t = tbl("id\n12345678901234568\n12345678901234567\n5\n12345678901234567890\n-9007199254740993\n-9007199254740992\n");
        assert_eq!(compute_view(&t, &Spec { sort: Some((0, false)), ..Default::default() }), vec![4, 5, 2, 1, 0, 3]);
        assert_eq!(compute_view(&t, &Spec { query: "=12345678901234568".into(), col: Some(0), ..Default::default() }), vec![0]);
    }

    #[test]
    fn an_edit_while_saving_stays_unsaved() {
        let ctx = egui::Context::default();
        let mut s = state_with("a\n1\n");
        s.select(0, 0);
        s.begin_edit(Some("x".into()));
        s.commit_edit();
        let done = |rev: u64| SaveDone { path: PathBuf::from("t.csv"), text: Arc::new("a\nx\n".into()), delim: b',', rev, stamp: None };
        let (gen, rev) = (s.gen, s.rev);
        // Undone and edited again while "x" is written: the same undo depth, other data.
        s.undo_last(&ctx);
        s.begin_edit(Some("y".into()));
        s.commit_edit();
        assert_eq!(s.undo.len(), 1);
        s.saved_table(&ctx, gen, done(rev));
        assert!(s.dirty);
        s.undo_last(&ctx);
        s.redo_last(&ctx);
        assert!(s.dirty, "no undo depth is the saved one");
        let rev = s.rev;
        s.saved_table(&ctx, gen, done(rev));
        assert!(!s.dirty);
    }

    #[test]
    fn sorts_dates_by_date() {
        assert_eq!(date_key("01/01/2021 9:00"), Some("2021-01-01 09:00".into()));
        let t = tbl("d\n05/03/2021\n10/12/2020\n01/01/2021 10:00\n01/01/2021 9:00\nn/a\n");
        assert_eq!(compute_view(&t, &Spec { sort: Some((0, false)), ..Default::default() }), vec![1, 3, 2, 0, 4]);
        assert_eq!(compute_view(&t, &Spec { sort: Some((0, true)), ..Default::default() }), vec![4, 0, 2, 3, 1]);
    }

    #[test]
    fn widths_see_the_last_rows_and_huge_lines_wrap() {
        let mut t = Table::blank(1, 2000);
        let short = auto_widths(&t)[0];
        t.rows[1999][0] = "a much longer value at the end".into();
        assert!(auto_widths(&t)[0] > short);
        assert_eq!(auto_widths(&Table::blank(2, 0)).len(), 2);
        assert!(!has_huge_line("a,b\n1,2\n"));
        assert!(has_huge_line(&"x".repeat(20_001)));
    }

    #[test]
    fn deleting_the_filtered_column_shows_its_rows_again() {
        let ctx = egui::Context::default();
        let mut s = state_with("a,b\n1,x\n2,y\n");
        s.spec = Spec { query: "x".into(), col: Some(1), ..Default::default() };
        s.applied = Some(s.spec.clone());
        s.view = Arc::new(vec![0]);
        s.delete_col_now(&ctx, 0);
        assert!(s.applied.as_ref() == Some(&s.spec), "another column: the view stays");
        s.undo_last(&ctx);
        s.delete_col_now(&ctx, 1);
        assert!(s.spec == Spec::default() && s.applied.is_none());
        // The filter box was just emptied and the filtered view is still shown.
        let mut s = state_with("a,b\n1,x\n2,y\n");
        s.applied = Some(Spec { query: "x".into(), col: Some(1), ..Default::default() });
        s.view = Arc::new(vec![0]);
        s.delete_col_now(&ctx, 1);
        assert!(s.applied.is_none());
    }

    #[test]
    fn moves_a_column_with_its_sort_filter_and_cursor() {
        let ctx = egui::Context::default();
        assert_eq!((0..4).map(|c| moved_col(c, 0, 2)).collect::<Vec<_>>(), vec![2, 0, 1, 3]);
        assert_eq!((0..4).map(|c| moved_col(c, 3, 1)).collect::<Vec<_>>(), vec![0, 2, 3, 1]);
        let mut s = state_with("a,b,c\n1,2,3\n4,5,6\n");
        s.spec = Spec { sort: Some((0, false)), col: Some(1), ..Default::default() };
        s.applied = Some(s.spec.clone());
        s.select(1, 0);
        s.widths = vec![50.0, 60.0, 70.0];
        s.move_col(0, 1);
        assert_eq!(s.table.headers, vec!["b", "a", "c"]);
        assert_eq!(s.table.rows, vec![vec!["2", "1", "3"], vec!["5", "4", "6"]]);
        assert_eq!((s.spec.sort, s.spec.col, s.sel), (Some((1, false)), Some(0), Some((1, 1))));
        assert!(s.applied.as_ref() == Some(&s.spec), "the view stays valid");
        assert_eq!(s.widths, vec![60.0, 50.0, 70.0]);
        s.move_col(2, 3);
        assert_eq!(s.undo.len(), 1, "past the last column: nothing to do");
        s.undo_last(&ctx);
        assert_eq!(s.table.headers, vec!["a", "b", "c"]);
        assert_eq!(s.table.rows[1], vec!["4", "5", "6"]);
        assert!(!s.dirty);
        s.redo_last(&ctx);
        assert_eq!(s.table.headers, vec!["b", "a", "c"]);
        assert!(s.dirty);
    }

    #[test]
    fn asks_before_dropping_a_cell_still_being_edited() {
        let ctx = egui::Context::default();
        let mut s = state_with("a\n1\n");
        s.select(0, 0);
        s.begin_edit(Some("typed".into()));
        s.guard(&ctx, Pending::Clear);
        assert!(s.pending.is_some());
        assert_eq!(s.table.rows[0][0], "typed");
    }

    #[test]
    fn saving_keeps_source_text_not_loaded_yet() {
        let ctx = egui::Context::default();
        let done = |s: &State| SaveDone { path: PathBuf::from("x.csv"), text: Arc::new("a\n2\n".to_string()), delim: b',', rev: s.rev, stamp: None };
        let mut s = State::with_saved(Saved::default());
        s.set_table(tbl("a\n1\n"), "t".into(), None, Some(Arc::new("a\n1\n".to_string())), b',', 0);
        let (g, d) = (s.gen, done(&s));
        s.saved_table(&ctx, g, d);
        assert_eq!(s.src, "a\n2\n");
        s.src = "new,text".into();
        let d = done(&s);
        s.saved_table(&ctx, g, d);
        assert_eq!(s.src, "new,text");
    }

    #[test]
    fn labels_stay_on_one_line() {
        assert_eq!(short_line("a\r\nb", 10), "a↵b");
        assert_eq!(short_line("abcdef", 3), "abc…");
        assert_eq!(row_w(&[10.0, 20.0, 30.0], 6.0), 72.0);
        assert_eq!(row_w(&[], 6.0), 0.0);
    }

    #[test]
    fn keeps_the_items_that_fit() {
        let items = [(2, 100.0), (0, 90.0), (6, 120.0), (1, 60.0), (3, 50.0)];
        assert_eq!(fit_items(&items, 500.0, 10.0), vec![true; 5]);
        assert_eq!(fit_items(&items, 350.0, 10.0), vec![true, true, false, true, true]);
        assert_eq!(fit_items(&items, 0.0, 10.0), vec![false, true, false, false, false]);
        assert_eq!(fit_items(&[], 0.0, 10.0), Vec::<bool>::new());
    }

    #[test]
    fn clipboard_text_to_cells() {
        assert_eq!(paste_records("one, value\r\n"), vec![vec!["one, value"]]);
        assert_eq!(paste_records("a\r\n\r\n\r\n"), vec![vec!["a"], vec![""], vec![""]]);
        assert_eq!(paste_records("a\tb\n\t\n"), vec![vec!["a", "b"], vec!["", ""]]);
        assert_eq!(paste_records("\"x\ny\"\n"), vec![vec!["x\ny"]]);
        assert_eq!(paste_records(""), vec![vec![""]]);
    }

    #[test]
    fn a_forced_delimiter_that_never_occurs_is_guessed() {
        assert_eq!(usable_delim("a,b\n1,2\n", Some(b';')), None);
        assert_eq!(usable_delim("a;b\n1;2\n", Some(b';')), Some(b';'));
        assert_eq!(usable_delim("a,b\n", None), None);
    }

    #[test]
    fn copies_a_cell_with_a_line_break_as_one_cell() {
        let ctx = egui::Context::default();
        let mut s = state_with("a,b\n\"x\ny\",2\n3,4\n");
        s.select(0, 0);
        s.copy_sel(&ctx);
        s.select(0, 1);
        s.paste_cells(&ctx, "x\r\ny");
        assert_eq!(s.table.rows, vec![vec!["x\ny", "x\ny"], vec!["3", "4"]]);
    }

    #[test]
    fn selects_lines_and_finds_rows() {
        let mut s = state_with("a,b\n1,2\n3,4\n5,6\n");
        s.select(1, 1);
        s.select_lines(true);
        assert_eq!(s.sel_range(), Some((0, 2, 1, 1)));
        s.select(1, 1);
        s.select_lines(false);
        assert_eq!(s.sel_range(), Some((1, 1, 0, 1)));
        assert_eq!(s.find_row(" 3 "), Ok(2));
        assert!(s.find_row("0").is_err() && s.find_row("4").is_err() && s.find_row("x").is_err());
        s.view = Arc::new(vec![2, 0]);
        assert_eq!(s.find_row("3"), Ok(0));
        assert!(s.find_row("2").is_err());
    }

    #[test]
    fn parsing_the_file_again_keeps_its_file_and_encoding() {
        let ctx = egui::Context::default();
        let mut s = State::with_saved(Saved::default());
        let raw = Arc::new("a;b\n1;2\n".to_string());
        s.set_table(tbl("a;b\n1;2\n"), "f.csv".into(), Some("f.csv".into()), Some(raw), b',', 0);
        s.src_bom = true;
        s.enc = "Windows-1258";
        s.in_delim = InDelim::Semi;
        s.load_src(&ctx);
        let l = s.load_job.take().unwrap().recv().unwrap().unwrap_or_else(|e| panic!("{}", e.1));
        assert_eq!(l.table.headers, vec!["a", "b"]);
        assert_eq!((l.path, l.bom, l.enc), (Some(PathBuf::from("f.csv")), true, "Windows-1258"));
    }

    fn load(raw: &str) -> State {
        let mut s = State::with_saved(Saved::default());
        let l = build(Arc::new(raw.to_string()), Some(b','), true, "t".into(), None, Instant::now()).unwrap_or_else(|e| panic!("{e}"));
        s.apply_loaded(&egui::Context::default(), l);
        s
    }

    #[test]
    fn header_off_gives_back_the_first_row_as_it_was() {
        let ctx = egui::Context::default();
        let mut s = load("1,, Hanoi \n2,x,y\n");
        assert_eq!(s.table.headers, vec!["1", "col2", "Hanoi"]);
        s.click_header(&ctx);
        assert_eq!(s.table.rows[0], vec!["1", "", " Hanoi "]);
        assert!(!s.dirty);
        s.click_header(&ctx);
        assert_eq!(s.table.headers, vec!["1", "col2", "Hanoi"]);
        // Moved, deleted and put back, renamed: the cells stay with their columns.
        s.move_col(1, 2);
        s.delete_col_now(&ctx, 1);
        s.undo_last(&ctx);
        s.table = Arc::new(Table { headers: vec!["new".into(), "Hanoi".into(), "col2".into()], rows: s.table.rows.clone() });
        assert_eq!(head_cells(&s.table.headers, &s.raw_head), vec!["new", " Hanoi ", ""]);
        s.insert_col_raw(1, "col4".into(), None, None, 100.0);
        assert_eq!(head_cells(&s.table.headers, &s.raw_head), vec!["new", "col4", " Hanoi ", ""]);
    }

    #[test]
    fn saving_keeps_a_blank_header_cell() {
        let ctx = egui::Context::default();
        let path = std::env::temp_dir().join(format!("devsuite-tbt-head-{}.csv", std::process::id()));
        let mut s = load("a,, c \n1,2,3\n");
        s.path = Some(path.clone());
        s.save_table(&ctx, false);
        s.save_job.take().unwrap().rx.recv().unwrap().unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "a,,\" c \"\n1,2,3\n");
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn asks_before_the_first_row_replaces_given_names() {
        let ctx = egui::Context::default();
        let mut s = load("a,b\n1,2\n");
        s.click_header(&ctx);
        s.begin_header_edit(0);
        s.edit_buf = "Name".into();
        s.click_header(&ctx);
        assert!(!s.header && matches!(s.pending, Some(Pending::HeaderOn)));
        assert_eq!(s.table.headers[0], "Name");
        let p = s.pending.take().unwrap();
        s.run_pending(&ctx, p);
        assert!(s.header && s.dirty);
        assert_eq!(s.table.headers, vec!["a", "b"]);
    }

    #[test]
    fn one_column_with_commas_pastes_into_one_column() {
        let ctx = egui::Context::default();
        assert_eq!(paste_records("1,5\n2,5\n"), vec![vec!["1,5"], vec!["2,5"]]);
        let mut s = state_with("a,b\n\"Nguyen, A\",1\n\"Tran, B\",2\n");
        s.sel = Some((0, 0));
        s.anchor = Some((1, 0));
        let text = s.sel_text().unwrap();
        s.clear_sel();
        s.select(0, 0);
        s.paste_cells(&ctx, &text);
        assert_eq!(s.table.rows, vec![vec!["Nguyen, A", "1"], vec!["Tran, B", "2"]]);
    }

    #[test]
    fn a_new_order_drops_the_block() {
        let ctx = egui::Context::default();
        let mut s = state_with("a\n1\n9\n5\n");
        let answer = |s: &mut State, v: Vec<u32>| {
            let (tx, rx) = channel();
            tx.send(v).unwrap();
            s.view_job = Some(ViewJob { spec: s.spec.clone(), srev: s.srev, rx });
            s.pump(&ctx);
        };
        s.sel = Some((0, 0));
        s.anchor = Some((1, 0));
        answer(&mut s, vec![0, 1, 2]);
        assert_eq!(s.sel_range(), Some((0, 1, 0, 0)), "the same rows: the block stays");
        answer(&mut s, vec![0, 2, 1]);
        assert_eq!(s.sel_range(), Some((0, 0, 0, 0)));
    }

    #[test]
    fn sql_keeps_codes_and_long_numbers_as_text() {
        let t = tbl("n,phone,long,mix,f\n1,0901234567,12345678901234567890,12345678901234567,1.5\n2,912345678,5,1.5,2\n");
        let o = OutOpts { fmt: Fmt::Sql, dialect: Dialect::Postgres, sql_create: true, ..Default::default() };
        let s = to_sql(&t, &all(&t), &o);
        for want in ["\"n\" BIGINT", "\"phone\" TEXT", "\"long\" TEXT", "\"mix\" TEXT", "\"f\" DOUBLE PRECISION", "'0901234567', '12345678901234567890', '12345678901234567', 1.5"] {
            assert!(s.contains(want), "{want}: {s}");
        }
    }

    #[test]
    fn finds_bytes_that_cannot_be_read() {
        assert!(loses_bytes(b"a\xFF", InEnc::Utf8) && loses_bytes(b"\xEF\xBB\xBFa\xFF", InEnc::Auto));
        assert!(!loses_bytes(b"a\xFF", InEnc::Auto) && !loses_bytes(b"a\xFF", InEnc::Win1252));
        assert!(!loses_bytes("a\u{fffd}".as_bytes(), InEnc::Utf8));
        assert!(!loses_bytes(&[0xFF, 0xFE, 0xFD, 0xFF], InEnc::Auto));
        assert!(loses_bytes(&[0xFF, 0xFE, 0x00, 0xD8], InEnc::Auto) && loses_bytes(&[0xFF, 0xFE, b'a'], InEnc::Auto));
    }

    #[test]
    fn an_encoding_is_for_its_file_and_lost_bytes_are_asked_about() {
        let ctx = egui::Context::default();
        let dir = std::env::temp_dir().join(format!("devsuite-tbt-enc-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (a, b) = (dir.join("a.csv"), dir.join("b.csv"));
        std::fs::write(&a, b"n\ncaf\xE9\n").unwrap();
        std::fs::write(&b, b"n\nna\xEFve\n").unwrap();
        let mut s = State::with_saved(Saved::default());
        let open = |s: &mut State, p: &Path| {
            s.start_open(&ctx, p.to_path_buf());
            let l = s.load_job.take().unwrap().recv().unwrap().unwrap_or_else(|e| panic!("{}", e.1));
            s.apply_loaded(&ctx, l);
        };
        s.in_enc = InEnc::Utf8;
        open(&mut s, &a);
        assert!(s.lossy && s.in_enc == InEnc::Utf8);
        s.save_table(&ctx, false);
        assert!(matches!(s.pending, Some(Pending::Lossy)) && s.save_job.is_none());
        s.pending = None;
        assert_eq!(std::fs::read(&a).unwrap(), b"n\ncaf\xE9\n");
        open(&mut s, &b);
        assert_eq!((s.in_enc, s.lossy, s.enc), (InEnc::Auto, false, "Windows-1252"));
        assert_eq!(s.table.rows[0][0], "naïve");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn sorts_by_several_columns() {
        let t = tbl("city,n\nb,1\na,2\nb,3\na,1\n");
        let mut spec = Spec::default();
        spec.set_keys(vec![(0, false), (1, true)]);
        assert_eq!(compute_view(&t, &spec), vec![1, 3, 2, 0]);
        spec.set_keys(vec![(1, false), (0, false)]);
        assert_eq!(compute_view(&t, &spec), vec![3, 0, 1, 2]);
        // Shift adds, turns and removes one key; a plain click starts again with one.
        let k = click_sort(vec![(0, false)], 1, true);
        assert_eq!(k, vec![(0, false), (1, false)]);
        let k = click_sort(k, 0, true);
        assert_eq!(k, vec![(0, true), (1, false)]);
        assert_eq!(click_sort(k.clone(), 0, true), vec![(1, false)]);
        assert_eq!(click_sort(k, 0, false), vec![(0, false)]);
        assert_eq!(click_sort(vec![(0, false)], 0, false), vec![(0, true)]);
        assert!(click_sort(vec![(0, true)], 0, false).is_empty());
        // The first key's column deleted: the next one takes over.
        let ctx = egui::Context::default();
        let mut s = state_with("a,b,c\n1,2,3\n");
        s.spec.set_keys(vec![(0, false), (2, true)]);
        s.delete_col_now(&ctx, 0);
        assert_eq!(s.spec.keys(), vec![(1, true)]);
    }

    #[test]
    fn a_failed_overwrite_does_not_agree_to_later_changes() {
        let ctx = egui::Context::default();
        let path = std::env::temp_dir().join(format!("devsuite-tbt-again-{}.csv", std::process::id()));
        std::fs::write(&path, "a\n1\n").unwrap();
        let mut s = state_with("a\n2\n");
        s.path = Some(path.clone());
        s.stamp = stamp(&path);
        std::fs::write(&path, "a\n1\nadded elsewhere\n").unwrap();
        s.run_pending(&ctx, Pending::Overwrite);
        // As if that write had failed: the result is thrown away, and the file changes once more.
        let _ = s.save_job.take().unwrap().rx.recv().unwrap();
        std::fs::write(&path, "a\n1\nadded elsewhere\nand again\n").unwrap();
        s.save_table(&ctx, false);
        assert!(matches!(s.pending, Some(Pending::Overwrite)) && s.save_job.is_none());
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn asks_before_saving_over_a_file_changed_elsewhere() {
        let ctx = egui::Context::default();
        let path = std::env::temp_dir().join(format!("devsuite-tbt-{}.csv", std::process::id()));
        std::fs::write(&path, "a\n1\n").unwrap();
        let mut s = state_with("a\n2\n");
        s.path = Some(path.clone());
        s.stamp = stamp(&path);
        std::fs::write(&path, "a\n1\nadded elsewhere\n").unwrap();
        s.save_table(&ctx, false);
        assert!(matches!(s.pending, Some(Pending::Overwrite)) && s.save_job.is_none());
        let p = s.pending.take().unwrap();
        s.run_pending(&ctx, p);
        let done = s.save_job.take().unwrap().rx.recv().unwrap().unwrap();
        assert_eq!(done.stamp, stamp(&path));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "a\n2\n");
        let _ = std::fs::remove_file(&path);
    }
}
