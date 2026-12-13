//! Toolbox page "Bảng CSV": open or paste CSV / TSV, see it in a virtual grid, sort, filter, edit
//! cells, rows and columns, look at column statistics and convert the table to JSON, Markdown,
//! SQL INSERT, HTML or back to CSV / TSV with any delimiter.
//!
//! Reading, decoding and parsing run on a worker thread, and so do filtering + sorting, the column
//! statistics and the conversions: one job of each kind at a time, the newest request winning. The
//! grid paints only the rows and columns in view, so 100k rows scroll like 100. The table sits
//! behind an `Arc`: a job reads a snapshot while edits go on (copy on write).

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
/// The source text box only mirrors texts up to this size (a bigger TextEdit gets slow).
const SRC_MAX: usize = 512 * 1024;
/// The conversion preview shows at most this many bytes; Copy and Save use the whole output.
const PREVIEW_BYTES: usize = 120_000;
/// At most this many chars of a cell are drawn in the grid.
const MAX_CELL_DRAW: usize = 200;
const ROW_H: f32 = 26.0;
const HEAD_H: f32 = 30.0;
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
Ctrl+V   Dán bảng mới (khi chưa có bảng) hoặc dán vào ô đang chọn\n\
Ctrl+F   Lọc dòng\n\
Mũi tên, Tab, PgUp/PgDn, Home/End   Di chuyển giữa các ô\n\
Enter, F2 hoặc gõ phím   Sửa ô (Enter lưu, Esc huỷ)\n\
Delete   Xoá nội dung ô\n\
Ctrl+C   Sao chép ô\n\
Ctrl+Z   Hoàn tác\n\
Ctrl+Enter   Nạp văn bản nguồn vào bảng\n\
Ctrl+S   Lưu kết quả chuyển đổi\n\
Ctrl+Shift+C   Sao chép kết quả chuyển đổi\n\
Nhấp tiêu đề cột để sắp xếp; kéo mép tiêu đề để đổi độ rộng, nhấp đúp để vừa khít";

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

pub fn strip_bom(s: &str) -> &str {
    s.strip_prefix('\u{feff}').unwrap_or(s)
}

/// The delimiters the page knows, in order of preference on a tie.
pub const DELIMS: [u8; 4] = [b',', b'\t', b';', b'|'];

/// For each of the first `max` records of `b`: how many `d` stand outside quotes.
fn count_per_record(b: &[u8], d: u8, max: usize) -> Vec<usize> {
    let mut out = Vec::new();
    let (mut n, mut in_q, mut any) = (0usize, false, false);
    for &c in b {
        if c == b'"' {
            in_q = !in_q;
            any = true;
        } else if in_q {
        } else if c == d {
            n += 1;
            any = true;
        } else if c == b'\n' {
            if any {
                out.push(n);
                if out.len() >= max {
                    return out;
                }
            }
            n = 0;
            any = false;
        } else if c != b'\r' {
            any = true;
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
            if row.len() == 1 && row[0].is_empty() && !quoted {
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
    Num(f64),
    Text(String),
    Empty,
}

fn sort_key(s: &str) -> SortKey {
    let s = s.trim();
    if s.is_empty() {
        SortKey::Empty
    } else if let Some(n) = parse_num(s) {
        SortKey::Num(n)
    } else {
        SortKey::Text(s.to_lowercase())
    }
}

/// Numbers before text; empty cells always last, in both directions.
fn cmp_keys(a: &SortKey, b: &SortKey, desc: bool) -> Ordering {
    use SortKey::*;
    let o = match (a, b) {
        (Empty, Empty) => return Ordering::Equal,
        (Empty, _) => return Ordering::Greater,
        (_, Empty) => return Ordering::Less,
        (Num(x), Num(y)) => x.total_cmp(y),
        (Num(_), Text(_)) => Ordering::Less,
        (Text(_), Num(_)) => Ordering::Greater,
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

/// The rows to show, in order: those matching the filter, sorted when asked.
pub fn compute_view(t: &Table, spec: &Spec) -> Vec<u32> {
    let q = spec.query.trim().to_lowercase();
    let mut v: Vec<u32> = (0..t.rows.len() as u32)
        .filter(|&r| {
            if q.is_empty() {
                return true;
            }
            let row = &t.rows[r as usize];
            match spec.col {
                Some(c) => row.get(c).is_some_and(|s| contains_ci(s, &q)),
                None => row.iter().any(|s| contains_ci(s, &q)),
            }
        })
        .collect();
    if let Some((c, desc)) = spec.sort {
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
    Some(format!("{y:04}-{m:02}-{d:02} {rest}"))
}

pub fn classify(s: &str) -> CellKind {
    let s = s.trim();
    if s.is_empty() {
        CellKind::Empty
    } else if is_int(s) {
        CellKind::Int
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
}

/// Statistics of column `c` over `rows`. Min / max follow the column's kind: numbers by value,
/// dates by date, anything else as text (digit runs as numbers).
pub fn col_stats(t: &Table, rows: &[u32], c: usize) -> ColStats {
    let mut kind = CellKind::Empty;
    let (mut filled, mut empty) = (0usize, 0usize);
    let mut seen: HashSet<&str> = HashSet::new();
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
        seen.insert(s);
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
    }
}

pub fn all_stats(t: &Table, rows: &[u32]) -> Vec<ColStats> {
    (0..t.cols()).map(|c| col_stats(t, rows, c)).collect()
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
    let kinds = col_kinds(t, rows);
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
    if v.fract() == 0.0 && v.abs() < 1e15 {
        format!("{v:.0}")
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

/// Column widths guessed from the header and the first 300 rows.
fn auto_widths(t: &Table) -> Vec<f32> {
    (0..t.cols())
        .map(|c| {
            let mut m = t.headers[c].chars().count() as f32 * 7.8 + 36.0;
            for row in t.rows.iter().take(300) {
                if let Some(s) = row.get(c) {
                    m = m.max(s.chars().take(60).count() as f32 * 7.2 + 18.0);
                }
            }
            m.clamp(56.0, 360.0)
        })
        .collect()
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

fn load_saved() -> Saved {
    std::fs::read_to_string(saved_path()).ok().and_then(|t| serde_json::from_str(t.trim_start_matches('\u{feff}')).ok()).unwrap_or_default()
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

/// A change that Ctrl+Z can take back.
#[derive(Debug)]
enum Op {
    Cell { r: usize, c: usize, old: String },
    Cells(Vec<(usize, usize, String)>),
    Header { c: usize, old: String },
    InsRow { at: usize },
    DelRow { at: usize, vpos: Option<usize>, data: Vec<String> },
    InsCol { at: usize },
    DelCol { at: usize, header: String, data: Vec<String>, width: f32 },
}

/// An action waiting for the confirmation dialog (or run at once when nothing would be lost).
enum Pending {
    Open(PathBuf),
    Text(Arc<String>, String),
    Sample,
    Blank,
    Reparse,
    Clear,
    DelCol(usize),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Edit {
    Cell(usize, usize),
    Header(usize),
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
    Fit(usize),
    CopyCell(usize, usize),
    CopyRow(usize),
    CopyCol(usize),
    FilterBy(usize, String),
    InsRow(bool),
    DelRow,
    InsCol(usize),
    DelCol(usize),
    ClearCell,
}

struct Loaded {
    table: Table,
    delim: u8,
    raw: Arc<String>,
    name: String,
    path: Option<PathBuf>,
    ms: u128,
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
    header: bool,
    src: String,
    src_err: Option<String>,
    tab: Tab,
    widths: Vec<f32>,
    /// Selected cell: data row and column.
    sel: Option<(usize, usize)>,
    edit: Option<Edit>,
    edit_buf: String,
    edit_focus: bool,
    menu: Option<Menu>,
    undo: Vec<Op>,
    dirty: bool,
    /// Undo depth at the last load or save (usize::MAX: unknown).
    clean_len: usize,
    reveal: bool,
    pending: Option<Pending>,
    paste_wait: Option<f64>,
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
    fn with_saved(s: Saved) -> State {
        State {
            table: Arc::new(Table::default()),
            view: Arc::new(Vec::new()),
            stats: Vec::new(),
            stats_key: None,
            rev: 0,
            srev: 0,
            vrev: 0,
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
            header: s.header,
            src: String::new(),
            src_err: None,
            tab: Tab::Grid,
            widths: Vec::new(),
            sel: None,
            edit: None,
            edit_buf: String::new(),
            edit_focus: false,
            menu: None,
            undo: Vec::new(),
            dirty: false,
            clean_len: 0,
            reveal: false,
            pending: None,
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
        self.load_job.is_some() || self.view_job.is_some() || self.stats_job.is_some() || self.out_job.is_some()
    }

    fn tbl(&mut self) -> &mut Table {
        Arc::make_mut(&mut self.table)
    }

    fn sel_vpos(&self) -> Option<(usize, usize)> {
        let (r, c) = self.sel?;
        self.view.iter().position(|&v| v as usize == r).map(|vp| (vp, c))
    }

    fn persist(&mut self) {
        let s = Saved { out: self.opts.clone(), header: self.header, in_delim: self.in_delim, recent: self.recent.clone() };
        if s == self.saved {
            return;
        }
        self.saved = s.clone();
        // A screenshot run never writes the user's settings.
        if std::env::var_os("DEVSUITE_NATIVE_SHOT").is_some() {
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
        self.widths = auto_widths(&self.table);
        self.sel = None;
        self.edit = None;
        self.menu = None;
        self.undo.clear();
        self.dirty = false;
        self.clean_len = 0;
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
        if self.tab == Tab::Source {
            self.tab = Tab::Grid;
        }
        kit::toast(ctx, kit::Kind::Ok, tf(format!("Đã nạp {} dòng × {} cột", fmt_count(rows), cols)));
    }

    fn start_open(&mut self, ctx: &egui::Context, path: PathBuf) {
        let header = self.header;
        let forced = self.in_delim.byte();
        self.load_job = Some(spawn(ctx, "csv-load", move || {
            let t0 = Instant::now();
            let err = |e: String| (Some(path.clone()), e);
            let meta = std::fs::metadata(&path).map_err(|e| err(e.to_string()))?;
            if !meta.is_file() {
                return Err(err(t("Đây không phải là file").to_string()));
            }
            if meta.len() > MAX_FILE {
                return Err(err(tf(format!("File quá lớn ({}); giới hạn là {}.", fmt_size(meta.len()), fmt_size(MAX_FILE)))));
            }
            let bytes = std::fs::read(&path).map_err(|e| err(e.to_string()))?;
            let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            Ok(build(Arc::new(decode_bytes(bytes)), forced, header, name, Some(path), t0))
        }));
    }

    fn start_text(&mut self, ctx: &egui::Context, raw: Arc<String>, name: String, path: Option<PathBuf>) {
        let header = self.header;
        let forced = self.in_delim.byte();
        self.load_job = Some(spawn(ctx, "csv-parse", move || Ok(build(raw, forced, header, name, path, Instant::now()))));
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
        let ask = match &p {
            Pending::DelCol(_) => true,
            _ => self.dirty,
        };
        if ask {
            self.pending = Some(p);
        } else {
            self.run_pending(ctx, p);
        }
    }

    fn run_pending(&mut self, ctx: &egui::Context, p: Pending) {
        self.commit_edit();
        match p {
            Pending::Open(path) => self.start_open(ctx, path),
            Pending::Text(s, name) => self.start_text(ctx, s, name, None),
            Pending::Sample => self.start_text(ctx, Arc::new(SAMPLE.to_string()), t("Ví dụ").to_string(), None),
            Pending::Blank => {
                self.set_table(Table::blank(3, 5), t("Bảng mới").to_string(), None, None, b',', 0);
                self.src.clear();
                self.tab = Tab::Grid;
                self.sel = Some((0, 0));
            }
            Pending::Reparse => {
                if let Some(raw) = self.raw.clone() {
                    let (name, path) = (self.name.clone(), self.path.clone());
                    self.start_text(ctx, raw, name, path);
                }
            }
            Pending::Clear => {
                self.set_table(Table::default(), String::new(), None, None, b',', 0);
                self.src.clear();
            }
            Pending::DelCol(c) => self.delete_col_now(ctx, c),
        }
    }

    fn load_src(&mut self, ctx: &egui::Context) {
        if !self.src.trim().is_empty() {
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

    fn push(&mut self, op: Op) {
        self.undo.push(op);
        if self.undo.len() > MAX_UNDO {
            self.undo.remove(0);
            self.clean_len = if self.clean_len > 0 && self.clean_len != usize::MAX { self.clean_len - 1 } else { usize::MAX };
        }
        self.dirty = true;
    }

    fn set_cell_raw(&mut self, r: usize, c: usize, v: String) -> String {
        self.rev += 1;
        let row = &mut self.tbl().rows[r];
        if c >= row.len() {
            row.resize(c + 1, String::new());
        }
        std::mem::replace(&mut row[c], v)
    }

    /// Puts `data` in as row `at`, and at view position `vpos` (None: not shown, e.g. filtered).
    fn insert_row_raw(&mut self, at: usize, vpos: Option<usize>, mut data: Vec<String>) {
        let w = self.table.cols();
        data.resize(w, String::new());
        let at = at.min(self.table.rows.len());
        self.tbl().rows.insert(at, data);
        let v = Arc::make_mut(&mut self.view);
        for x in v.iter_mut() {
            if *x as usize >= at {
                *x += 1;
            }
        }
        if let Some(vp) = vpos {
            let vp = vp.min(v.len());
            v.insert(vp, at as u32);
        }
        if let Some((r, _)) = &mut self.sel {
            if *r >= at {
                *r += 1;
            }
        }
        self.rev += 1;
        self.srev += 1;
        self.vrev += 1;
    }

    fn remove_row_raw(&mut self, at: usize) -> (Vec<String>, Option<usize>) {
        let data = self.tbl().rows.remove(at);
        let v = Arc::make_mut(&mut self.view);
        let vpos = v.iter().position(|&x| x as usize == at);
        if let Some(i) = vpos {
            v.remove(i);
        }
        for x in v.iter_mut() {
            if *x as usize > at {
                *x -= 1;
            }
        }
        // The selection moves to the row that took its place on screen.
        if let Some((r, c)) = self.sel {
            if r == at {
                let next = vpos.and_then(|i| v.get(i).or_else(|| i.checked_sub(1).and_then(|j| v.get(j)))).map(|&x| x as usize);
                self.sel = next.map(|r| (r, c));
            } else if r > at {
                self.sel = Some((r - 1, c));
            }
        }
        self.rev += 1;
        self.srev += 1;
        self.vrev += 1;
        (data, vpos)
    }

    fn shift_cols(&mut self, at: usize, insert: bool) {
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
            if let Some((c, _)) = &mut spec.sort {
                if !fix(c) {
                    spec.sort = None;
                }
            }
            if let Some(c) = &mut spec.col {
                if !fix(c) {
                    spec.col = None;
                    spec.query.clear();
                }
            }
        }
        if let Some((_, c)) = &mut self.sel {
            if !fix(c) {
                *c = (*c).min(self.table.cols().saturating_sub(1));
            }
        }
        if self.table.cols() == 0 {
            self.sel = None;
        }
    }

    fn insert_col_raw(&mut self, at: usize, header: String, data: Option<Vec<String>>, width: f32) {
        let at = at.min(self.table.cols());
        let t = self.tbl();
        t.headers.insert(at, header);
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

    fn remove_col_raw(&mut self, at: usize) -> (String, Vec<String>, f32) {
        let t = self.tbl();
        let header = t.headers.remove(at);
        let data: Vec<String> = t.rows.iter_mut().map(|r| if at < r.len() { r.remove(at) } else { String::new() }).collect();
        let width = if at < self.widths.len() { self.widths.remove(at) } else { 120.0 };
        if at < self.stats.len() {
            self.stats.remove(at);
        }
        self.shift_cols(at, false);
        self.rev += 1;
        (header, data, width)
    }

    fn begin_edit(&mut self, initial: Option<String>) {
        let Some((r, c)) = self.sel else { return };
        if c >= self.table.cols() || r >= self.table.rows.len() {
            return;
        }
        self.commit_edit();
        self.edit_buf = initial.unwrap_or_else(|| self.table.cell(r, c).to_string());
        self.edit = Some(Edit::Cell(r, c));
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

    fn undo_last(&mut self, ctx: &egui::Context) {
        self.commit_edit();
        let Some(op) = self.undo.pop() else {
            kit::toast(ctx, kit::Kind::Info, t("Không còn gì để hoàn tác"));
            return;
        };
        match op {
            Op::Cell { r, c, old } => {
                self.set_cell_raw(r, c, old);
                self.sel = Some((r, c));
            }
            Op::Cells(v) => {
                let first = v.first().map(|x| (x.0, x.1));
                for (r, c, old) in v.into_iter().rev() {
                    self.set_cell_raw(r, c, old);
                }
                self.sel = first;
            }
            Op::Header { c, old } => {
                self.tbl().headers[c] = old;
                self.rev += 1;
            }
            Op::InsRow { at } => {
                self.remove_row_raw(at);
            }
            Op::DelRow { at, vpos, data } => {
                self.insert_row_raw(at, vpos, data);
                let c = self.sel.map_or(0, |s| s.1);
                self.sel = Some((at, c));
            }
            Op::InsCol { at } => {
                self.remove_col_raw(at);
            }
            Op::DelCol { at, header, data, width } => {
                self.insert_col_raw(at, header, Some(data), width);
                let r = self.sel.map_or(0, |s| s.0);
                self.sel = Some((r, at));
            }
        }
        self.dirty = self.undo.len() != self.clean_len;
        self.reveal = true;
    }

    fn toggle_header(&mut self) {
        self.commit_edit();
        self.header = !self.header;
        if !self.has_data() {
            return;
        }
        let on = self.header;
        if !self.tbl().set_header_row(on) {
            return;
        }
        let n = self.table.rows.len();
        self.view = Arc::new((0..n as u32).collect());
        self.applied = if self.spec == Spec::default() { Some(Spec::default()) } else { None };
        self.widths = auto_widths(&self.table);
        self.stats.clear();
        self.stats_key = None;
        self.sel = None;
        self.undo.clear();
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
        self.insert_row_raw(at, Some(vpos), Vec::new());
        self.push(Op::InsRow { at });
        self.rev += 1;
        self.sel = Some((at, c));
        self.reveal = true;
    }

    fn delete_row(&mut self, ctx: &egui::Context) {
        self.commit_edit();
        let Some((r, _)) = self.sel else { return };
        if r >= self.table.rows.len() {
            return;
        }
        let (data, vpos) = self.remove_row_raw(r);
        self.push(Op::DelRow { at: r, vpos, data });
        self.reveal = true;
        kit::toast(ctx, kit::Kind::Info, tf(format!("Đã xoá dòng {} (Ctrl+Z để hoàn tác)", r + 1)));
    }

    fn insert_col(&mut self, at: usize) {
        self.commit_edit();
        let mut k = self.table.cols() + 1;
        let lower: HashSet<String> = self.table.headers.iter().map(|h| h.to_lowercase()).collect();
        while lower.contains(&format!("col{k}")) {
            k += 1;
        }
        let at = at.min(self.table.cols());
        self.insert_col_raw(at, format!("col{k}"), None, 120.0);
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
        self.commit_edit();
        let filled = self.table.rows.iter().filter(|r| r.get(c).is_some_and(|s| !s.trim().is_empty())).count();
        if filled > 0 {
            self.guard(ctx, Pending::DelCol(c));
        } else {
            self.delete_col_now(ctx, c);
        }
    }

    fn delete_col_now(&mut self, ctx: &egui::Context, c: usize) {
        if c >= self.table.cols() {
            return;
        }
        let (header, data, width) = self.remove_col_raw(c);
        kit::toast(ctx, kit::Kind::Info, tf(format!("Đã xoá cột {header} (Ctrl+Z để hoàn tác)")));
        self.push(Op::DelCol { at: c, header, data, width });
    }

    /// Pastes a block of text (TSV from a spreadsheet, CSV, or one value) from the selected cell,
    /// overwriting cells down and right within the table.
    fn paste_cells(&mut self, ctx: &egui::Context, s: &str) {
        let Some((vp, c0)) = self.sel_vpos() else { return };
        self.commit_edit();
        let text = s.trim_end_matches(['\n', '\r']);
        let recs = if text.contains('\t') {
            parse_records(text, b'\t')
        } else if text.contains('\n') {
            parse_records(text, detect_delimiter(text))
        } else {
            vec![vec![text.to_string()]]
        };
        let cols = self.table.cols();
        let mut batch = Vec::new();
        for (i, rec) in recs.into_iter().enumerate() {
            let Some(&r) = self.view.get(vp + i) else { break };
            for (j, v) in rec.into_iter().enumerate() {
                let c = c0 + j;
                if c >= cols {
                    break;
                }
                if self.table.cell(r as usize, c) != v {
                    let old = self.set_cell_raw(r as usize, c, v);
                    batch.push((r as usize, c, old));
                }
            }
        }
        if batch.is_empty() {
            return;
        }
        let n = batch.len();
        self.push(Op::Cells(batch));
        kit::toast(ctx, kit::Kind::Ok, tf(format!("Đã dán vào {n} ô")));
    }

    fn move_sel(&mut self, dr: i32, dc: i32) {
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
        self.sel = Some((self.view[vp as usize] as usize, c.clamp(0, cols as i64 - 1) as usize));
        self.reveal = true;
    }

    fn cycle_sort(&mut self, c: usize) {
        self.commit_edit();
        self.spec.sort = match self.spec.sort {
            Some((x, false)) if x == c => Some((c, true)),
            Some((x, true)) if x == c => None,
            _ => Some((c, false)),
        };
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
        let head = self.table.headers[c].clone();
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
                    self.commit_edit();
                    if dr != 0 || dc != 0 {
                        self.move_sel(dr, dc);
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
                    self.spec.sort = dir.map(|d| (c, d));
                    self.spec_at = -1.0;
                }
                Act::Fit(c) => self.fit_col(ui, c),
                Act::CopyCell(r, c) => copy(self.table.cell(r, c).to_string(), t("Đã sao chép ô")),
                Act::CopyRow(r) => copy(self.copy_row(r), t("Đã sao chép dòng (TSV)")),
                Act::CopyCol(c) => copy(self.copy_col(c), t("Đã sao chép cột")),
                Act::FilterBy(c, v) => {
                    self.spec.query = v;
                    self.spec.col = Some(c);
                    self.spec_at = -1.0;
                }
                Act::InsRow(below) => self.insert_row(below),
                Act::DelRow => self.delete_row(&ctx),
                Act::InsCol(at) => self.insert_col(at),
                Act::DelCol(c) => self.delete_col(&ctx, c),
                Act::ClearCell => {
                    if let Some((r, c)) = self.sel {
                        if !self.table.cell(r, c).is_empty() {
                            let old = self.set_cell_raw(r, c, String::new());
                            self.push(Op::Cell { r, c, old });
                        }
                    }
                }
            }
        }
    }

    // ----- input -----

    fn inputs(&mut self, ctx: &egui::Context, now: f64) {
        let dropped: Vec<PathBuf> = ctx.input(|i| i.raw.dropped_files.iter().map(|f| f.path().to_path_buf()).filter(|p| !p.as_os_str().is_empty()).collect());
        if self.pending.is_some() {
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
        if free && self.edit.is_none() && !self.undo.is_empty() && ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, Key::Z)) {
            self.undo_last(ctx);
        }
        if self.tab == Tab::Source && ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, Key::Enter)) {
            self.load_src(ctx);
        }
        if self.tab == Tab::Export {
            if ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, Key::S)) {
                self.save_output(ctx);
            }
            if ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND | egui::Modifiers::SHIFT, Key::C)) {
                self.copy_output(ctx);
            }
        }
        let waiting = self.paste_wait.is_some_and(|t0| now - t0 < 3.0);
        if !waiting {
            self.paste_wait = None;
        }
        if waiting || (free && self.tab != Tab::Source && self.edit.is_none()) {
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
                if waiting || !self.has_data() {
                    self.guard(ctx, Pending::Text(Arc::new(s), t("Dán từ clipboard").to_string()));
                } else if self.sel.is_some() {
                    self.paste_cells(ctx, &s);
                } else {
                    kit::toast(ctx, kit::Kind::Info, t("Chọn một ô để dán vào, hoặc bấm Dán để thay cả bảng"));
                }
            }
        }
    }

    /// Arrow keys, Tab, paging, editing and copying while the grid has the keyboard focus.
    fn grid_keys(&mut self, ctx: &egui::Context) {
        let n = self.view.len();
        let cols = self.table.cols();
        if n == 0 || cols == 0 {
            return;
        }
        if self.sel_vpos().is_none() {
            self.sel = Some((self.view[0] as usize, 0));
        }
        let page = ((ctx.content_rect().height() / ROW_H) as i32 - 4).max(1);
        let none = egui::Modifiers::NONE;
        let cmd = egui::Modifiers::COMMAND;
        let mut mv: Option<(i32, i32, bool)> = None;
        let mut jump: Option<(Option<usize>, Option<usize>)> = None;
        let (mut edit, mut clear, mut copy) = (false, false, false);
        let mut typed: Option<String> = None;
        ctx.input_mut(|i| {
            if i.consume_key(none, Key::ArrowUp) {
                mv = Some((-1, 0, false));
            } else if i.consume_key(none, Key::ArrowDown) {
                mv = Some((1, 0, false));
            } else if i.consume_key(none, Key::ArrowLeft) {
                mv = Some((0, -1, false));
            } else if i.consume_key(none, Key::ArrowRight) {
                mv = Some((0, 1, false));
            } else if i.consume_key(egui::Modifiers::SHIFT, Key::Tab) {
                mv = Some((0, -1, true));
            } else if i.consume_key(none, Key::Tab) {
                mv = Some((0, 1, true));
            } else if i.consume_key(none, Key::PageUp) {
                mv = Some((-page, 0, false));
            } else if i.consume_key(none, Key::PageDown) {
                mv = Some((page, 0, false));
            } else if i.consume_key(cmd, Key::Home) {
                jump = Some((Some(0), Some(0)));
            } else if i.consume_key(cmd, Key::End) {
                jump = Some((Some(n - 1), Some(cols - 1)));
            } else if i.consume_key(none, Key::Home) {
                jump = Some((None, Some(0)));
            } else if i.consume_key(none, Key::End) {
                jump = Some((None, Some(cols - 1)));
            } else if i.consume_key(none, Key::Enter) || i.consume_key(none, Key::F2) {
                edit = true;
            } else if i.consume_key(none, Key::Delete) || i.consume_key(none, Key::Backspace) {
                clear = true;
            }
            i.events.retain(|e| match e {
                egui::Event::Copy => {
                    copy = true;
                    false
                }
                egui::Event::Text(s) if typed.is_none() && !s.chars().any(char::is_control) => {
                    typed = Some(s.clone());
                    false
                }
                _ => true,
            });
        });
        if let Some((dr, dc, wrap)) = mv {
            // Arrow keys stop at the edge; Tab wraps to the next (or previous) row.
            let (_, c) = self.sel_vpos().unwrap_or((0, 0));
            let at_edge = (dc > 0 && c + 1 >= cols) || (dc < 0 && c == 0);
            if !at_edge || wrap {
                self.move_sel(dr, dc);
            }
        }
        if let Some((row, col)) = jump {
            let (vp, c) = self.sel_vpos().unwrap_or((0, 0));
            let vp = row.unwrap_or(vp).min(n - 1);
            self.sel = Some((self.view[vp] as usize, col.unwrap_or(c).min(cols - 1)));
            self.reveal = true;
        }
        if edit {
            self.begin_edit(None);
        } else if let Some(s) = typed {
            self.begin_edit(Some(s));
        }
        if clear {
            if let Some((r, c)) = self.sel {
                if !self.table.cell(r, c).is_empty() {
                    let old = self.set_cell_raw(r, c, String::new());
                    self.push(Op::Cell { r, c, old });
                }
            }
        }
        if copy {
            if let Some((r, c)) = self.sel {
                ctx.copy_text(self.table.cell(r, c).to_string());
                kit::toast(ctx, kit::Kind::Ok, t("Đã sao chép ô"));
            }
        }
    }

    fn copy_output(&mut self, ctx: &egui::Context) {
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
                self.dirty = false;
                self.clean_len = self.undo.len();
            }
            Err(e) => kit::toast(ctx, kit::Kind::Error, tf(format!("Không lưu được file: {e}"))),
        }
    }

    // ----- drawing -----

    pub fn ui(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let ctx = ui.ctx().clone();
        let now = ctx.input(|i| i.time);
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
                self.top_bar(ui, p, &ctx);
                self.sub_bar(ui, p, &ctx, now);
                let body = ui.available_rect_before_wrap();
                self.body(ui, p, &ctx);
                if ctx.input(|i| !i.raw.hovered_files.is_empty()) {
                    let r = body.shrink(4.0);
                    ui.painter().rect(r, 10.0, kit::accent_bg(p), Stroke::new(2.0, p.accent), egui::StrokeKind::Inside);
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
            ui.add_space(6.0);
            if kit::btn(ui, p, "folder", t("Mở file")).on_hover_text(t("Mở file CSV / TSV  (Ctrl+O)")).clicked() {
                self.pick(ctx);
            }
            if !self.recent.is_empty() {
                let rb = kit::btn(ui, p, "history", "").on_hover_text(t("File gần đây"));
                let mut open: Option<String> = None;
                let mut clear = false;
                egui::Popup::menu(&rb).show(|ui| {
                    for path in &self.recent {
                        if ui.button(file_name(path)).on_hover_text(path).clicked() {
                            open = Some(path.clone());
                            ui.close();
                        }
                    }
                    ui.separator();
                    if ui.button(t("Xoá danh sách gần đây")).clicked() {
                        clear = true;
                        ui.close();
                    }
                });
                if let Some(path) = open {
                    self.guard(ctx, Pending::Open(PathBuf::from(path)));
                }
                if clear {
                    self.recent.clear();
                }
            }
            if kit::btn(ui, p, "copy", t("Dán")).on_hover_text(t("Dán bảng từ clipboard, thay bảng hiện tại  (Ctrl+V)")).clicked() {
                self.paste_wait = Some(ctx.input(|i| i.time));
                ctx.send_viewport_cmd(egui::ViewportCommand::RequestPaste);
                ctx.request_repaint();
            }
            if self.has_data() && kit::btn(ui, p, "x", t("Đóng")).on_hover_text(t("Đóng bảng hiện tại")).clicked() {
                self.guard(ctx, Pending::Clear);
            }
            let _ = kit::icon_btn(ui, p, "help", t(KEYS_HELP));
        });
    }

    fn sub_bar(&mut self, ui: &mut egui::Ui, p: &Palette, ctx: &egui::Context, now: f64) {
        match self.tab {
            Tab::Grid if self.has_data() => self.grid_bar(ui, p, ctx, now),
            Tab::Source => self.source_bar(ui, p, ctx),
            Tab::Export if self.has_data() => self.export_bar(ui, p),
            _ => {}
        }
    }

    fn grid_bar(&mut self, ui: &mut egui::Ui, p: &Palette, ctx: &egui::Context, now: f64) {
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            let w = (ui.available_width() * 0.4).clamp(140.0, 260.0);
            let r = ui.add(
                egui::TextEdit::singleline(&mut self.spec.query)
                    .id(filter_id())
                    .hint_text(t("Lọc dòng…  (Ctrl+F)"))
                    .desired_width(w)
                    .min_size(egui::vec2(0.0, 30.0))
                    .align(egui::Align2::LEFT_CENTER),
            );
            if r.changed() {
                self.spec_at = now;
            }
            if r.has_focus() && ui.input(|i| i.key_pressed(Key::Escape)) && !self.spec.query.is_empty() {
                self.spec.query.clear();
                self.spec_at = -1.0;
            }
            if !self.spec.query.is_empty() && kit::icon_btn(ui, p, "x", t("Bỏ lọc")).clicked() {
                self.spec.query.clear();
                self.spec_at = -1.0;
            }
            let mut col = self.spec.col;
            let label = match col {
                Some(c) => self.table.headers.get(c).map_or_else(|| t("Mọi cột").to_string(), |h| short(h, 18)),
                None => t("Mọi cột").to_string(),
            };
            egui::ComboBox::from_id_salt("tbt-fcol").width(130.0).height(360.0).selected_text(label).show_ui(ui, |ui| {
                ui.selectable_value(&mut col, None, t("Mọi cột"));
                for (c, h) in self.table.headers.iter().enumerate() {
                    ui.selectable_value(&mut col, Some(c), short(h, 40));
                }
            });
            if col != self.spec.col {
                self.spec.col = col;
                self.spec_at = -1.0;
            }
            kit::tb_sep(ui, p);
            let mut hdr = self.header;
            if ui.checkbox(&mut hdr, t("Dòng đầu là tiêu đề")).on_hover_text(t("Dùng dòng đầu tiên làm tên cột")).changed() {
                self.toggle_header();
            }
            kit::tb_sep(ui, p);
            if kit::btn(ui, p, "plus", t("Dòng")).on_hover_text(t("Thêm dòng dưới ô đang chọn")).clicked() {
                self.insert_row(true);
            }
            if kit::btn(ui, p, "plus", t("Cột")).on_hover_text(t("Thêm cột bên phải ô đang chọn")).clicked() {
                let at = self.sel.map_or(self.table.cols(), |s| s.1 + 1);
                self.insert_col(at);
            }
            let has_sel = self.sel.is_some();
            let del_row = ui.add_enabled_ui(has_sel, |ui| kit::btn(ui, p, "trash", t("Xoá dòng"))).inner;
            if del_row.on_hover_text(t("Xoá dòng đang chọn")).clicked() {
                self.delete_row(ctx);
            }
            let del_col = ui.add_enabled_ui(has_sel, |ui| kit::btn(ui, p, "trash", t("Xoá cột"))).inner;
            if del_col.on_hover_text(t("Xoá cột đang chọn")).clicked() {
                if let Some((_, c)) = self.sel {
                    self.delete_col(ctx, c);
                }
            }
            let undo = ui.add_enabled_ui(!self.undo.is_empty(), |ui| kit::btn(ui, p, "history", t("Hoàn tác"))).inner;
            if undo.on_hover_text(t("Hoàn tác thay đổi gần nhất  (Ctrl+Z)")).clicked() {
                self.undo_last(ctx);
            }
        });
    }

    fn source_bar(&mut self, ui: &mut egui::Ui, p: &Palette, ctx: &egui::Context) {
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            ui.label(RichText::new(t("Phân cách")).color(p.fg2));
            kit::seg(ui, p, &mut self.in_delim, &[(InDelim::Auto, t("Tự động")), (InDelim::Comma, ","), (InDelim::Semi, ";"), (InDelim::Tab, "Tab"), (InDelim::Pipe, "|")]);
            let mut hdr = self.header;
            if ui.checkbox(&mut hdr, t("Dòng đầu là tiêu đề")).changed() {
                self.toggle_header();
            }
            kit::tb_sep(ui, p);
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

    fn export_bar(&mut self, ui: &mut egui::Ui, p: &Palette) {
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            kit::seg(ui, p, &mut self.opts.fmt, &[(Fmt::Csv, "CSV / TSV"), (Fmt::Json, "JSON"), (Fmt::Markdown, "Markdown"), (Fmt::Sql, "SQL INSERT"), (Fmt::Html, "HTML")]);
            kit::tb_sep(ui, p);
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
        });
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
            Tab::Export => self.export_view(ui, p, ctx),
            Tab::Source => {}
        }
    }

    fn empty(&mut self, ui: &mut egui::Ui, p: &Palette, ctx: &egui::Context) {
        let title = RichText::new(t("Chưa có bảng nào")).size(15.0).family(crate::theme::semibold());
        let mut todo: Option<Pending> = None;
        let mut pick = false;
        let mut paste = false;
        kit::empty_state(ui, p, "table", title, t("Dán CSV / TSV (Ctrl+V), kéo thả file vào đây hoặc mở file. Dấu phân cách được tự nhận ra."), |ui| {
            ui.horizontal(|ui| {
                ui.add_space(((ui.available_width() - 430.0) / 2.0).max(0.0));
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
                    if kit::flat_btn(ui, p, "file", &file_name(path)).on_hover_text(path).clicked() {
                        todo = Some(Pending::Open(PathBuf::from(path)));
                    }
                }
            }
        });
        if pick {
            self.pick(ctx);
        }
        if paste {
            self.paste_wait = Some(ctx.input(|i| i.time));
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
        let size = ui.available_size();
        egui::Frame::new().fill(p.bg).stroke(Stroke::new(1.0, p.border)).corner_radius(8).show(ui, |ui| {
            egui::ScrollArea::both().id_salt("tbt-src").auto_shrink(false).max_height(size.y - 2.0).show(ui, |ui| {
                ui.add(
                    egui::TextEdit::multiline(&mut self.src)
                        .font(FontId::monospace(12.5))
                        .code_editor()
                        .frame(egui::Frame::NONE)
                        .margin(egui::Margin::symmetric(10, 8))
                        .desired_width(f32::INFINITY)
                        .min_size(Vec2::new(size.x - 4.0, size.y - 6.0))
                        .hint_text(t("Dán CSV hoặc TSV vào đây rồi bấm “Nạp vào bảng” (Ctrl+Enter)…")),
                );
            });
        });
    }

    fn grid(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let ctx = ui.ctx().clone();
        let gid = grid_id();
        if ctx.memory(|m| m.has_focus(gid)) {
            ctx.memory_mut(|m| m.set_focus_lock_filter(gid, egui::EventFilter { tab: true, horizontal_arrows: true, vertical_arrows: true, escape: false }));
            if self.edit.is_none() {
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

        if n == 0 {
            ui.add_space(4.0);
        }
        egui::ScrollArea::both().id_salt("tbt-grid-sa").auto_shrink(false).show_viewport(ui, |ui, vp| {
            let origin = ui.max_rect().min;
            ui.set_min_size(total);
            let scr = vp.translate(origin.to_vec2());
            let clip = ui.clip_rect();
            let painter = ui.painter().clone();
            let resp = ui.interact(scr, gid, Sense::click());
            let cell_rect = |vi: usize, c: usize| egui::Rect::from_min_size(egui::pos2(origin.x + xs[c], origin.y + HEAD_H + vi as f32 * ROW_H), Vec2::new(xs[c + 1] - xs[c], ROW_H));

            // Clicks: header sorts, gutter selects the row, a cell selects (double click edits).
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
                                self.cycle_sort(c);
                            }
                        }
                    } else if let Some(vi) = row {
                        self.commit_edit();
                        let r = self.view[vi] as usize;
                        let c = col.or(self.sel.map(|s| s.1)).unwrap_or(0).min(cols.saturating_sub(1));
                        self.sel = Some((r, c));
                        if secondary {
                            self.menu = if col.is_some() { Some(Menu::Cell(r, c)) } else { None };
                        }
                    }
                    resp.request_focus();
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
            let r0 = ((vp.min.y - HEAD_H).max(0.0) / ROW_H) as usize;
            let r1 = (((vp.max.y - HEAD_H).max(0.0) / ROW_H).ceil() as usize + 1).min(n);
            let c0 = xs.partition_point(|&x| x <= vp.min.x + gut).saturating_sub(1).min(cols);
            let mut c1 = c0;
            while c1 < cols && xs[c1] < vp.max.x {
                c1 += 1;
            }

            // Cells.
            for vi in r0..r1 {
                let r = self.view[vi] as usize;
                let y = origin.y + HEAD_H + vi as f32 * ROW_H;
                let row_rect = egui::Rect::from_min_max(egui::pos2(origin.x + gut, y), egui::pos2(origin.x + x_end, y + ROW_H));
                if sel_v.is_some_and(|s| s.0 == vi) {
                    painter.rect_filled(row_rect, 0.0, kit::accent_bg(p));
                } else if vi % 2 == 1 {
                    painter.rect_filled(row_rect, 0.0, zebra);
                }
                let row = self.table.rows.get(r);
                for c in c0..c1 {
                    let cell = cell_rect(vi, c);
                    if let Some(s) = row.and_then(|row| row.get(c)).filter(|s| !s.is_empty()) {
                        let inner = cell.shrink2(Vec2::new(7.0, 0.0));
                        let cp = painter.with_clip_rect(inner.intersect(clip));
                        let shown = cell_text(s);
                        if rights[c] {
                            cp.text(egui::pos2(inner.right(), inner.center().y), egui::Align2::RIGHT_CENTER, shown, font.clone(), p.fg);
                        } else {
                            cp.text(egui::pos2(inner.left(), inner.center().y), egui::Align2::LEFT_CENTER, shown, font.clone(), p.fg);
                        }
                    }
                    painter.vline(cell.right() - 0.5, cell.y_range(), Stroke::new(1.0, line));
                }
                painter.hline(row_rect.x_range(), y + ROW_H - 0.5, Stroke::new(1.0, line));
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
                let evp = self.view.iter().position(|&v| v as usize == er);
                if let Some(evi) = evp.filter(|v| (r0..r1).contains(v)).filter(|_| ec < cols) {
                    let cell = cell_rect(evi, ec);
                    let te = egui::TextEdit::singleline(&mut self.edit_buf)
                        .id(eid)
                        .font(font.clone())
                        .margin(egui::Margin::symmetric(6, 4))
                        .background_color(p.bg)
                        .desired_width(cell.width());
                    let r = ui.put(cell, te);
                    if std::mem::take(&mut self.edit_focus) {
                        r.request_focus();
                        caret_to_end(ui.ctx(), r.id, &self.edit_buf);
                    }
                    if r.lost_focus() {
                        acts.push(edit_end(ui));
                    }
                }
            }

            // Header row, pinned to the top of the view.
            let hy = scr.top();
            painter.rect_filled(egui::Rect::from_min_max(egui::pos2(scr.left(), hy), egui::pos2(scr.right(), hy + HEAD_H)), 0.0, p.panel);
            for c in c0..c1 {
                let hr = egui::Rect::from_min_size(egui::pos2(origin.x + xs[c], hy), Vec2::new(xs[c + 1] - xs[c], HEAD_H));
                let sorted = self.spec.sort.filter(|s| s.0 == c);
                let mut room = hr.shrink2(Vec2::new(8.0, 0.0));
                if sorted.is_some() {
                    room.max.x -= 16.0;
                }
                painter.with_clip_rect(room.intersect(clip)).text(egui::pos2(room.left(), hr.center().y), egui::Align2::LEFT_CENTER, &self.table.headers[c], hfont.clone(), p.fg);
                if let Some((_, desc)) = sorted {
                    crate::icons::paint(ui, egui::Rect::from_center_size(egui::pos2(hr.right() - 14.0, hr.center().y), Vec2::splat(12.0)), if desc { "arrow-down" } else { "arrow-up" }, 12.0, p.accent);
                }
                painter.vline(hr.right() - 0.5, hr.y_range(), Stroke::new(1.0, p.border));
            }
            painter.hline(scr.x_range(), hy + HEAD_H - 0.5, Stroke::new(1.0, p.border));
            if let Some(Edit::Header(ec)) = self.edit {
                if (c0..c1).contains(&ec) {
                    let hr = egui::Rect::from_min_size(egui::pos2(origin.x + xs[ec], hy), Vec2::new(xs[ec + 1] - xs[ec], HEAD_H)).shrink(2.0);
                    let te = egui::TextEdit::singleline(&mut self.edit_buf).id(eid).font(hfont.clone()).margin(egui::Margin::symmetric(6, 4)).background_color(p.bg).desired_width(hr.width());
                    let r = ui.put(hr, te);
                    if std::mem::take(&mut self.edit_focus) {
                        r.request_focus();
                        caret_to_end(ui.ctx(), r.id, &self.edit_buf);
                    }
                    if r.lost_focus() {
                        acts.push(edit_end(ui));
                    }
                }
            }

            // Row numbers, pinned to the left.
            let gx = scr.left();
            painter.rect_filled(egui::Rect::from_min_max(egui::pos2(gx, scr.top()), egui::pos2(gx + gut, scr.bottom())), 0.0, p.panel);
            for vi in r0..r1 {
                let y = origin.y + HEAD_H + vi as f32 * ROW_H;
                let rr = egui::Rect::from_min_size(egui::pos2(gx, y), Vec2::new(gut, ROW_H));
                let is_sel = sel_v.is_some_and(|s| s.0 == vi);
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
        });
        if n == 0 && !self.spec.query.trim().is_empty() {
            let r = ui.min_rect();
            ui.painter().text(egui::pos2(r.center().x, r.top() + HEAD_H + 40.0), egui::Align2::CENTER_CENTER, t("Không có dòng nào khớp bộ lọc"), FontId::proportional(13.5), p.fg2);
        }
        self.apply_acts(ui, acts);
    }

    fn menu_ui(&self, ui: &mut egui::Ui, acts: &mut Vec<Act>) {
        let mut item = |ui: &mut egui::Ui, label: &str, act: Act| {
            if ui.button(label).clicked() {
                acts.push(act);
                ui.close();
            }
        };
        match self.menu {
            Some(Menu::Cell(r, c)) => {
                item(ui, t("Sửa ô  (F2)"), Act::EditCell);
                item(ui, t("Xoá nội dung ô  (Delete)"), Act::ClearCell);
                ui.separator();
                item(ui, t("Sao chép ô  (Ctrl+C)"), Act::CopyCell(r, c));
                item(ui, t("Sao chép dòng (TSV)"), Act::CopyRow(r));
                let v = self.table.cell(r, c).to_string();
                if !v.trim().is_empty() {
                    item(ui, t("Lọc theo giá trị này"), Act::FilterBy(c, v));
                }
                ui.separator();
                item(ui, t("Chèn dòng phía trên"), Act::InsRow(false));
                item(ui, t("Chèn dòng phía dưới"), Act::InsRow(true));
                item(ui, t("Xoá dòng"), Act::DelRow);
                ui.separator();
                item(ui, t("Chèn cột bên trái"), Act::InsCol(c));
                item(ui, t("Chèn cột bên phải"), Act::InsCol(c + 1));
                item(ui, t("Xoá cột"), Act::DelCol(c));
            }
            Some(Menu::Head(c)) => {
                item(ui, t("Sắp xếp tăng dần"), Act::Sort(c, Some(false)));
                item(ui, t("Sắp xếp giảm dần"), Act::Sort(c, Some(true)));
                if self.spec.sort.is_some() {
                    item(ui, t("Bỏ sắp xếp"), Act::Sort(c, None));
                }
                ui.separator();
                item(ui, t("Đổi tên cột"), Act::EditHeader(c));
                item(ui, t("Vừa khít nội dung"), Act::Fit(c));
                item(ui, t("Sao chép cả cột"), Act::CopyCol(c));
                ui.separator();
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
        egui::ScrollArea::both().id_salt("tbt-stats").auto_shrink(false).show(ui, |ui| {
            egui::Grid::new("tbt-stats-grid").striped(true).spacing([18.0, 8.0]).min_row_height(24.0).show(ui, |ui| {
                for h in [t("Cột"), t("Kiểu"), t("Có giá trị"), t("Trống"), t("Khác nhau"), t("Nhỏ nhất"), t("Lớn nhất"), t("Trung bình"), t("Tổng")] {
                    ui.label(RichText::new(h).color(p.fg2).family(crate::theme::semibold()));
                }
                ui.end_row();
                for (c, s) in self.stats.iter().enumerate() {
                    let name = self.table.headers.get(c).map_or("", |h| h.as_str());
                    if ui.link(short(name, 32)).on_hover_text(t("Tới cột này trong bảng")).clicked() {
                        goto = Some(c);
                    }
                    kit::badge(ui, p, kind_label(s.kind));
                    ui.label(fmt_count(s.filled));
                    ui.label(RichText::new(fmt_count(s.empty)).color(if s.empty > 0 { p.fg } else { p.fg3 }));
                    ui.label(fmt_count(s.distinct));
                    for v in [&s.min, &s.max] {
                        if v.is_empty() {
                            ui.label(RichText::new("—").color(p.fg3));
                        } else {
                            ui.label(RichText::new(short(v, 28)).monospace()).on_hover_text(v.as_str());
                        }
                    }
                    for v in [s.mean, s.sum] {
                        match v {
                            Some(x) => ui.label(RichText::new(fmt_num(x)).monospace()),
                            None => ui.label(RichText::new("—").color(p.fg3)),
                        };
                    }
                    ui.end_row();
                }
            });
        });
        if let Some(c) = goto {
            let r = self.sel.map(|s| s.0).or_else(|| self.view.first().map(|&x| x as usize));
            self.sel = r.map(|r| (r, c));
            self.reveal = true;
            self.tab = Tab::Grid;
        }
    }

    fn export_view(&mut self, ui: &mut egui::Ui, p: &Palette, ctx: &egui::Context) {
        let key = self.out_key_now();
        let ready = self.out.as_ref().is_some_and(|o| o.key == key);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            let copy = ui.add_enabled(ready, kit::primary(t("Sao chép"), p).min_size(egui::vec2(0.0, 30.0))).on_hover_text(t("Sao chép toàn bộ kết quả  (Ctrl+Shift+C)"));
            if copy.clicked() {
                self.copy_output(ctx);
            }
            let save = ui.add_enabled_ui(ready, |ui| kit::btn(ui, p, "save", t("Lưu file…"))).inner;
            if save.on_hover_text(t("Lưu kết quả ra file  (Ctrl+S)")).clicked() {
                self.save_output(ctx);
            }
            if let Some(o) = &self.out {
                ui.label(RichText::new(tf(format!("{} · {} dòng", fmt_size(o.text.len() as u64), fmt_count(o.lines)))).color(p.fg2));
            }
            if !ready {
                ui.add(egui::Spinner::new().size(13.0).color(p.accent));
                ui.label(RichText::new(t("Đang tạo…")).color(p.fg2));
            }
        });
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
        let size = ui.available_size();
        egui::Frame::new().fill(p.bg).stroke(Stroke::new(1.0, p.border)).corner_radius(8).show(ui, |ui| {
            egui::ScrollArea::both().id_salt("tbt-out").auto_shrink(false).max_height(size.y - 2.0).show(ui, |ui| {
                ui.add(
                    egui::TextEdit::multiline(&mut shown)
                        .font(FontId::monospace(12.5))
                        .code_editor()
                        .frame(egui::Frame::NONE)
                        .margin(egui::Margin::symmetric(10, 8))
                        .desired_width(f32::INFINITY)
                        .min_size(Vec2::new(size.x - 4.0, size.y - 6.0)),
                );
            });
        });
    }

    fn status(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let mut left = Vec::new();
        let mut right = Vec::new();
        if self.has_data() {
            let rows = self.table.rows.len();
            left.push(tf(format!("{} dòng × {} cột", fmt_count(rows), self.table.cols())));
            if self.view.len() != rows {
                left.push(tf(format!("{} dòng khớp bộ lọc", fmt_count(self.view.len()))));
            }
            if let Some((r, c)) = self.sel {
                if let Some(h) = self.table.headers.get(c) {
                    left.push(tf(format!("Ô: dòng {}, cột {}", r + 1, short(h, 24))));
                }
            }
            if self.view_job.is_some() {
                left.push(t("Đang lọc…").to_string());
            }
            if self.dirty {
                left.push(t("● Đã sửa, chưa lưu").to_string());
            }
            if !self.name.is_empty() {
                right.push(short(&self.name, 40));
            }
            if self.raw.is_some() {
                right.push(tf(format!("Phân cách: {}", delim_label(self.delim))));
                right.push(tf(format!("Phân tích {} ms", self.parse_ms)));
            }
        } else if self.load_job.is_some() {
            left.push(t("Đang đọc…").to_string());
        } else {
            left.push(t("Chưa có dữ liệu").to_string());
        }
        kit::status_bar(ui, p, &left, &right);
    }

    fn modal(&mut self, ctx: &egui::Context, p: &Palette) {
        let Some(pending) = &self.pending else { return };
        let (title, body, ok) = match pending {
            Pending::DelCol(c) => {
                let name = self.table.headers.get(*c).cloned().unwrap_or_default();
                let filled = self.table.rows.iter().filter(|r| r.get(*c).is_some_and(|s| !s.trim().is_empty())).count();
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
                    let b = ui.add(egui::Button::new(RichText::new(ok).color(Color32::WHITE)).fill(kit::RED).stroke(Stroke::new(1.0, kit::RED)).corner_radius(5).min_size(egui::vec2(0.0, 30.0)));
                    if b.clicked() || ui.input(|i| i.key_pressed(Key::Enter)) {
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

/// Decodes and parses on a worker: the delimiter is the forced one or guessed.
fn build(raw: Arc<String>, forced: Option<u8>, header: bool, name: String, path: Option<PathBuf>, t0: Instant) -> Loaded {
    let text = strip_bom(&raw);
    let delim = forced.unwrap_or_else(|| detect_delimiter(text));
    let table = Table::from_records(parse_records(text, delim), header);
    Loaded { table, delim, raw: raw.clone(), name, path, ms: t0.elapsed().as_millis() }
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
}
