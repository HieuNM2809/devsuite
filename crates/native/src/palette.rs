//! The app-wide command palette (Ctrl+K), like VS Code's quick open and Raycast: type to find
//! tools, app actions, database connections, saved API requests, recent folders, repositories and
//! files, Mermaid samples and settings. The match is fuzzy and ignores Vietnamese marks ("giao
//! dien" finds "Giao diện"); prefixes and word starts rank first, recently run entries get a lift,
//! and results are grouped with the group of the best match on top.
//! With no query, recently run entries come first, then every group.
//! Keys: ↑↓ (or Ctrl+N / Ctrl+P) PgUp PgDn Ctrl+Home Ctrl+End move, Tab / Shift+Tab jump between
//! groups, Enter runs, Ctrl+Enter runs and keeps the palette open (flip several settings, try
//! themes), Esc clears the query (closes when it is empty), Ctrl+Shift+C copies the entry's path
//! (or its name), Delete on an empty query drops a recent entry. A query starting with ">" looks
//! only at commands and settings, as in VS Code. Files, folders and repositories are also found
//! by their path ("src/main"). The mouse selects the entry it moves over. A query that is a sum
//! ("2*(3+4)", "0xff+1", "= sqrt(2)") shows its value on top; Enter copies it.

use crate::icons;
use crate::theme::{self, Palette};
use eframe::egui::{self, Key, RichText, Sense, Stroke};
use std::path::PathBuf;

const ROW_H: f32 = 32.0;
const HEAD_H: f32 = 24.0;
const RECENT_MAX: usize = 10;
/// Entries listed per group for a query (a folder of files must not make every frame slow).
const SEARCH_MAX: usize = 50;

/// The palette's keys (also listed in the F1 sheet): (keys, what), translated when drawn.
pub const KEYS: &[(&str, &str)] = &[
    ("↑ ↓ / PgUp PgDn", "Chọn"),
    ("Ctrl+N / Ctrl+P", "Mục sau / mục trước"),
    ("Ctrl+Home / Ctrl+End", "Mục đầu / mục cuối"),
    ("Tab / Shift+Tab", "Đổi nhóm"),
    ("Enter", "Mở mục đang chọn"),
    ("Ctrl+Enter / Ctrl+Click", "Chạy mục và giữ bảng lệnh mở"),
    ("Ctrl+Shift+C", "Copy đường dẫn hoặc tên"),
    ("Delete", "Bỏ khỏi Gần đây (khi ô tìm trống)"),
    ("Esc", "Xoá ô tìm, rồi đóng"),
    (">", "Chỉ tìm lệnh và cài đặt"),
    ("2*(3+4) / = sqrt(2)", "Tính nhanh, Enter để copy kết quả"),
];

/// The groups a ">" query keeps (commands and settings).
const CMD_GROUPS: &[&str] = &["Lệnh", "Cài đặt", "Giao diện"];

/// The query without its scope prefix, and whether it asks for commands only (">").
fn scope(q: &str) -> (bool, &str) {
    match q.trim_start().strip_prefix('>') {
        Some(rest) => (true, rest.trim()),
        None => (false, q.trim()),
    }
}

/// What Ctrl+Shift+C copies: the path of a folder, file or repository, a sum's value, else the title.
fn copy_text(it: &Item) -> String {
    item_path(it).or_else(|| it.id.strip_prefix(CALC_ID)).map_or_else(|| it.title.clone(), str::to_string)
}

// ---------- Calculator ----------

/// The id prefix of the calculator's entry; the value follows.
const CALC_ID: &str = "calc:";

/// The value of a query that is a sum, as in Raycast and PowerToys Run: `12*3+4`, `2^10`,
/// `(1+2)/3`, `0xff + 1`, `sqrt(2)`, `15% 4` (remainder), `×` `÷` too. A bare number is not a sum
/// (it may be part of a name): an operator or a function is needed, or a leading `=`.
pub fn calc(q: &str) -> Option<f64> {
    let s = q.trim();
    let (forced, s) = match s.strip_prefix('=') {
        Some(r) => (true, r.trim()),
        None => (false, s),
    };
    if s.is_empty() || s.chars().count() > 200 {
        return None;
    }
    let mut p = Calc { s: s.chars().map(|c| match c { '×' => '*', '÷' => '/', '−' => '-', _ => c }).collect(), i: 0, ops: 0, depth: 0 };
    let v = p.expr()?;
    p.ws();
    (p.i == p.s.len() && (forced || p.ops > 0) && v.is_finite()).then_some(if v == 0.0 { 0.0 } else { v })
}

/// A recursive-descent reader of a sum; `None` on anything else.
struct Calc {
    s: Vec<char>,
    i: usize,
    /// Operators and functions read: a bare number is not a sum.
    ops: usize,
    /// Nesting, bounded: `((((…` must not overflow the stack.
    depth: usize,
}

impl Calc {
    fn ws(&mut self) {
        while self.s.get(self.i).is_some_and(|c| c.is_whitespace()) {
            self.i += 1;
        }
    }

    fn eat(&mut self, c: char) -> bool {
        self.ws();
        if self.s.get(self.i) == Some(&c) {
            self.i += 1;
            true
        } else {
            false
        }
    }

    fn expr(&mut self) -> Option<f64> {
        self.depth += 1;
        if self.depth > 64 {
            return None;
        }
        let mut v = self.term()?;
        loop {
            if self.eat('+') {
                v += self.term()?;
            } else if self.eat('-') {
                v -= self.term()?;
            } else {
                break;
            }
            self.ops += 1;
        }
        self.depth -= 1;
        Some(v)
    }

    fn term(&mut self) -> Option<f64> {
        let mut v = self.unary()?;
        loop {
            if self.eat('*') {
                v *= self.unary()?;
            } else if self.eat('/') {
                v /= self.unary()?;
            } else if self.eat('%') {
                v %= self.unary()?;
            } else {
                break;
            }
            self.ops += 1;
        }
        Some(v)
    }

    /// `-2^2` is -4, as in maths.
    fn unary(&mut self) -> Option<f64> {
        if self.eat('-') {
            self.depth += 1;
            let v = if self.depth > 64 { None } else { self.unary().map(|v| -v) };
            self.depth -= 1;
            return v;
        }
        if self.eat('+') {
            return self.unary();
        }
        let base = self.atom()?;
        if self.eat('^') {
            self.ops += 1;
            self.depth += 1;
            let e = if self.depth > 64 { None } else { self.unary() };
            self.depth -= 1;
            return Some(base.powf(e?));
        }
        Some(base)
    }

    fn atom(&mut self) -> Option<f64> {
        self.ws();
        let c = *self.s.get(self.i)?;
        if c == '(' {
            self.i += 1;
            let v = self.expr()?;
            return self.eat(')').then_some(v);
        }
        if c.is_ascii_digit() || c == '.' {
            return self.number();
        }
        if c.is_ascii_alphabetic() {
            let st = self.i;
            while self.s.get(self.i).is_some_and(|c| c.is_ascii_alphanumeric()) {
                self.i += 1;
            }
            let name: String = self.s[st..self.i].iter().collect::<String>().to_ascii_lowercase();
            if name == "pi" {
                return Some(std::f64::consts::PI);
            }
            let f: fn(f64) -> f64 = match name.as_str() {
                "sqrt" => f64::sqrt,
                "abs" => f64::abs,
                "round" => f64::round,
                "floor" => f64::floor,
                "ceil" => f64::ceil,
                "ln" => f64::ln,
                "log" => f64::log10,
                "sin" => f64::sin,
                "cos" => f64::cos,
                "tan" => f64::tan,
                _ => return None,
            };
            if !self.eat('(') {
                return None;
            }
            let v = self.expr()?;
            self.ops += 1;
            return self.eat(')').then(|| f(v));
        }
        None
    }

    /// `12`, `1_000`, `1.5`, `.5`, `2e3`, `0xff`, `0b101`.
    fn number(&mut self) -> Option<f64> {
        let rest = &self.s[self.i..];
        if rest.len() > 2 && rest[0] == '0' && matches!(rest[1], 'x' | 'X' | 'b' | 'B') {
            let radix = if rest[1].eq_ignore_ascii_case(&'x') { 16 } else { 2 };
            let digits: String = rest[2..].iter().take_while(|c| c.is_digit(radix) || **c == '_').filter(|c| **c != '_').collect();
            let used = rest[2..].iter().take_while(|c| c.is_digit(radix) || **c == '_').count();
            if digits.is_empty() {
                return None;
            }
            self.i += 2 + used;
            return u64::from_str_radix(&digits, radix).ok().map(|v| v as f64);
        }
        let mut k = 0;
        let mut text = String::new();
        let mut seen_dot = false;
        while let Some(&c) = rest.get(k) {
            if c.is_ascii_digit() || c == '_' || (c == '.' && !seen_dot) {
                seen_dot |= c == '.';
                if c != '_' {
                    text.push(c);
                }
                k += 1;
            } else {
                break;
            }
        }
        // An exponent: `2e3`, `1.5E-2` (only with digits after it).
        if matches!(rest.get(k), Some('e' | 'E')) {
            let sign = matches!(rest.get(k + 1), Some('+' | '-')) as usize;
            if rest.get(k + 1 + sign).is_some_and(|c| c.is_ascii_digit()) {
                text.push('e');
                text.extend(rest[k + 1..k + 1 + sign].iter());
                k += 1 + sign;
                while let Some(c) = rest.get(k).filter(|c| c.is_ascii_digit()) {
                    text.push(*c);
                    k += 1;
                }
            }
        }
        self.i += k;
        text.parse().ok()
    }
}

/// A sum's value as shown and copied: whole numbers without decimals, others to 10 places with
/// the trailing zeros dropped, very large or small ones in `e` notation.
pub fn calc_text(v: f64) -> String {
    if v != 0.0 && (v.abs() >= 1e15 || v.abs() < 1e-9) {
        return format!("{v:e}");
    }
    if v.fract() == 0.0 {
        return format!("{}", v as i64);
    }
    let s = format!("{v:.10}");
    s.trim_end_matches('0').trim_end_matches('.').to_string()
}

/// The calculator's entry for a query that is a sum.
fn calc_item(q: &str) -> Option<Item> {
    let v = calc(q)?;
    let text = calc_text(v);
    // Whole numbers also in hex (masks, colours, ports).
    let desc = if v.fract() == 0.0 && (1.0..9.0e15).contains(&v) { crate::i18n::tf(format!("Enter để copy · 0x{:X}", v as u64)) } else { crate::i18n::t("Enter để copy").to_string() };
    Some(Item::new("calculator", format!("= {text}"), desc, "", format!("{CALC_ID}{text}")).group("Máy tính"))
}

/// The path of a folder, file or repository entry.
fn item_path(it: &Item) -> Option<&str> {
    ["dir:", "file:", "repo:"].iter().find_map(|p| it.id.strip_prefix(p))
}

/// A path as matched: `/` between parts (a query "src/main" finds "C:\x\src\main.rs") and only its
/// last `MAX_TEXT` characters (the end of a long path tells more than its start).
fn path_text(path: &str) -> String {
    let n = path.chars().count();
    path.chars().skip(n.saturating_sub(MAX_TEXT)).map(|c| if c == '\\' { '/' } else { c }).collect()
}

#[derive(Default)]
pub struct PaletteUi {
    pub open: bool,
    q: String,
    sel: usize,
    /// Drawn last frame (not just opened).
    shown: bool,
    /// Scroll the selected entry into view on the next frame (the query changed).
    follow: bool,
    /// Ids of the last run entries, newest first.
    pub recent: Vec<String>,
}

/// A state drawn at the right of an entry.
#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
pub enum Mark {
    #[default]
    None,
    /// The value in use (a check mark).
    Current,
    /// An on/off setting (a small switch).
    Switch(bool),
}

pub struct Item {
    pub icon: &'static str,
    pub title: String,
    pub desc: String,
    pub key: String,
    pub id: String,
    pub group: &'static str,
    /// More words that find the entry but are not shown (English or other names).
    pub kw: String,
    pub mark: Mark,
}

impl Item {
    pub fn new(icon: &'static str, title: impl Into<String>, desc: impl Into<String>, key: impl Into<String>, id: impl Into<String>) -> Self {
        Self { icon, title: title.into(), desc: desc.into(), key: key.into(), id: id.into(), group: "", kw: String::new(), mark: Mark::None }
    }

    pub fn group(mut self, g: &'static str) -> Self {
        self.group = g;
        self
    }

    pub fn kw(mut self, k: impl Into<String>) -> Self {
        self.kw = k.into();
        self
    }

    /// A check when this is the value in use.
    pub fn current(mut self, on: bool) -> Self {
        if on {
            self.mark = Mark::Current;
        }
        self
    }

    /// An on/off switch showing the setting.
    pub fn switch(mut self, on: bool) -> Self {
        self.mark = Mark::Switch(on);
        self
    }
}

// ---------- Matching ----------

// Scores as in fzf: each matched character counts, gaps cost, and a match where a word starts
// (or inside a run of matches) earns a bonus; the first query character's bonus counts twice.
const MATCH: i32 = 16;
const GAP_START: i32 = -3;
const GAP_EXT: i32 = -1;
const B_START: i32 = 12;
const B_SPACE: i32 = 10;
const B_DELIM: i32 = 9;
const B_CAMEL: i32 = 7;
const B_RUN: i32 = 4;
const NONE: i32 = i32::MIN / 4;
/// The work is text length × word length per entry and frame: long texts are cut.
/// Long enough for a toolbox page's names, description and search words together.
const MAX_TEXT: usize = 400;
const MAX_WORD: usize = 48;

/// Lower case without Vietnamese marks ('Ở' → 'o', 'đ' → 'd'), so a query typed without marks
/// finds marked text and the other way round.
pub fn fold(c: char) -> char {
    let c = c.to_lowercase().next().unwrap_or(c);
    if c.is_ascii() {
        return c;
    }
    match c {
        'à' | 'á' | 'ả' | 'ã' | 'ạ' | 'ă' | 'ằ' | 'ắ' | 'ẳ' | 'ẵ' | 'ặ' | 'â' | 'ầ' | 'ấ' | 'ẩ' | 'ẫ' | 'ậ' | 'ä' | 'å' => 'a',
        'è' | 'é' | 'ẻ' | 'ẽ' | 'ẹ' | 'ê' | 'ề' | 'ế' | 'ể' | 'ễ' | 'ệ' | 'ë' => 'e',
        'ì' | 'í' | 'ỉ' | 'ĩ' | 'ị' | 'î' | 'ï' => 'i',
        'ò' | 'ó' | 'ỏ' | 'õ' | 'ọ' | 'ô' | 'ồ' | 'ố' | 'ổ' | 'ỗ' | 'ộ' | 'ơ' | 'ờ' | 'ớ' | 'ở' | 'ỡ' | 'ợ' | 'ö' => 'o',
        'ù' | 'ú' | 'ủ' | 'ũ' | 'ụ' | 'ư' | 'ừ' | 'ứ' | 'ử' | 'ữ' | 'ự' | 'û' | 'ü' => 'u',
        'ỳ' | 'ý' | 'ỷ' | 'ỹ' | 'ỵ' => 'y',
        'đ' => 'd',
        'ç' => 'c',
        'ñ' => 'n',
        _ => c,
    }
}

/// A combining mark (text typed in decomposed form): skipped when matching.
fn is_mark(c: char) -> bool {
    ('\u{300}'..='\u{36f}').contains(&c)
}

/// A text ready to match: its folded characters, where each one is in the text (in chars) and
/// the bonus for matching there.
struct Prep {
    t: Vec<char>,
    at: Vec<usize>,
    bonus: Vec<i32>,
}

fn prep(s: &str) -> Prep {
    let mut p = Prep { t: vec![], at: vec![], bonus: vec![] };
    let mut prev: Option<char> = None;
    for (i, c) in s.chars().enumerate() {
        if is_mark(c) {
            continue;
        }
        if p.t.len() >= MAX_TEXT {
            break;
        }
        let b = match prev {
            None => B_START,
            Some(x) if x.is_whitespace() => B_SPACE,
            Some(x) if !x.is_alphanumeric() => B_DELIM,
            Some(x) if (x.is_lowercase() && c.is_uppercase()) || (!x.is_numeric() && c.is_numeric()) => B_CAMEL,
            _ => 0,
        };
        // A backslash as "/", as in the query: a description holding a Windows path shows "src/main".
        p.t.push(if c == '\\' { '/' } else { fold(c) });
        p.at.push(i);
        p.bonus.push(b);
        prev = Some(c);
    }
    p
}

/// The query as words of folded characters; every word must match.
fn words(q: &str) -> Vec<Vec<char>> {
    q.split_whitespace().map(|w| w.chars().filter(|c| !is_mark(*c)).map(|c| if c == '\\' { '/' } else { fold(c) }).take(MAX_WORD).collect::<Vec<char>>()).filter(|w| !w.is_empty()).collect()
}

/// The best fuzzy match of word `w` in `p` (its characters in order, gaps allowed): the score
/// and the matched positions in `p.t`.
fn match_word(w: &[char], p: &Prep) -> Option<(i32, Vec<usize>)> {
    let (m, n) = (w.len(), p.t.len());
    if m == 0 || m > n {
        return None;
    }
    // Most entries do not hold the characters in order at all: a cheap test first.
    let mut k = 0;
    for c in &p.t {
        if k < m && *c == w[k] {
            k += 1;
        }
    }
    if k < m {
        return None;
    }
    // sc[i*n+j]: best score with w[i] at t[j]; run: the bonus a following run character
    // inherits; from: where w[i-1] was.
    let mut sc = vec![NONE; m * n];
    let mut run = vec![0i32; m * n];
    let mut from = vec![0usize; m * n];
    for j in 0..n {
        if p.t[j] == w[0] {
            sc[j] = MATCH + p.bonus[j] * 2;
            run[j] = p.bonus[j];
        }
    }
    for i in 1..m {
        let (row, prev) = (i * n, (i - 1) * n);
        // The best w[i-1] at some k ≤ j-2, less the cost of the gap up to j.
        let (mut gap, mut gap_k) = (NONE, 0);
        for j in i..n {
            if j >= 2 {
                let ext = if gap > NONE { gap + GAP_EXT } else { NONE };
                let cand = sc[prev + j - 2];
                if cand > NONE && cand + GAP_START >= ext {
                    (gap, gap_k) = (cand + GAP_START, j - 2);
                } else {
                    gap = ext;
                }
            }
            if p.t[j] != w[i] {
                continue;
            }
            let b = p.bonus[j];
            if sc[prev + j - 1] > NONE {
                let rb = b.max(run[prev + j - 1]).max(B_RUN);
                sc[row + j] = sc[prev + j - 1] + MATCH + rb;
                run[row + j] = rb;
                from[row + j] = j - 1;
            }
            if gap > NONE && gap + MATCH + b > sc[row + j] {
                sc[row + j] = gap + MATCH + b;
                run[row + j] = b;
                from[row + j] = gap_k;
            }
        }
    }
    let last = (m - 1) * n;
    let (mut best, mut bj) = (NONE, 0);
    for j in m - 1..n {
        if sc[last + j] > best {
            (best, bj) = (sc[last + j], j);
        }
    }
    if best <= NONE {
        return None;
    }
    let mut pos = vec![0; m];
    let mut j = bj;
    for i in (0..m).rev() {
        pos[i] = j;
        if i > 0 {
            j = from[i * n + j];
        }
    }
    Some((best, pos))
}

/// The best match of `w` as one run of characters, if the text holds it.
fn run_match(w: &[char], p: &Prep) -> Option<(i32, Vec<usize>)> {
    let (m, n) = (w.len(), p.t.len());
    if m == 0 || m > n {
        return None;
    }
    (0..=n - m)
        .filter(|&s| p.t[s..s + m] == *w)
        .map(|s| {
            let mut rb = p.bonus[s];
            let mut sc = MATCH + rb * 2;
            for j in s + 1..s + m {
                rb = rb.max(p.bonus[j]).max(B_RUN);
                sc += MATCH + rb;
            }
            (sc, (s..s + m).collect())
        })
        .max_by_key(|(sc, _)| *sc)
}

/// One run of characters, or runs that each start a word, none skipped between them ("gco" in
/// "Git: Commit", but not "cron" in "Cửa sổ riêng: mở OneDrive").
fn tight(p: &Prep, pos: &[usize]) -> bool {
    let starts: Vec<usize> = pos.iter().enumerate().filter(|(k, j)| *k == 0 || pos[k - 1] + 1 != **j).map(|(_, j)| *j).collect();
    let word = |j: usize| p.bonus[j] >= B_DELIM && p.t[j].is_alphanumeric();
    starts.len() == 1 || (starts.iter().all(|j| p.bonus[*j] > 0) && pos.windows(2).all(|k| !(k[0] + 1..k[1]).any(word)))
}

/// The match of a word in a title: loose letters must earn their gaps back and count half, the
/// initials of words three quarters.
fn title_match(w: &[char], tp: &Prep) -> Option<(i32, Vec<usize>)> {
    let (s, pos) = match_word(w, tp).filter(|(s, _)| *s >= MATCH * w.len() as i32)?;
    let one_run = pos.windows(2).all(|k| k[0] + 1 == k[1]);
    Some((if one_run { s } else if tight(tp, &pos) { s * 3 / 4 } else { s / 2 }, pos))
}

/// How well an entry matches the query words: each word in the title (positions kept for the
/// highlight; scattered letters must still earn their gaps back, and count half: "cron" is the
/// page about cron, not "Cửa sổ riêng: mở OneDrive") or else, tightly and for half,
/// in the description, keywords or group. `None` when a word matches nowhere.
fn score_item(words: &[Vec<char>], title: &str, others: &[&str]) -> Option<(i32, Vec<usize>)> {
    let tp = prep(title);
    let ops: Vec<Prep> = others.iter().filter(|s| !s.is_empty()).map(|s| prep(s)).collect();
    let mut total = 0;
    let mut hits = vec![];
    let mut found = false;
    for w in words {
        let t = title_match(w, &tp);
        let o = ops.iter().filter_map(|p| match_word(w, p).filter(|(_, pos)| tight(p, pos)).or_else(|| run_match(w, p))).map(|(s, _)| s / 2).max();
        match (t, o) {
            (Some((s, pos)), o) if o.is_none_or(|o| s >= o) => {
                total += s;
                hits.extend(pos.iter().map(|j| tp.at[*j]));
            }
            (_, Some(o)) => total += o,
            // "json to csv": a word around the subject may miss, the others must match.
            _ if crate::toolbox::is_filler(&w.iter().collect::<String>()) => continue,
            _ => return None,
        }
        found = true;
    }
    if !found && !words.is_empty() {
        return None;
    }
    hits.sort_unstable();
    hits.dedup();
    Some((total, hits))
}

/// Where the query words that the title does not explain match the description (positions in
/// chars), so an entry found by its folder or connection details shows why it is listed.
fn desc_hits(ws: &[Vec<char>], title: &str, desc: &str) -> Vec<usize> {
    if ws.is_empty() || desc.is_empty() {
        return vec![];
    }
    let (tp, dp) = (prep(title), prep(desc));
    let mut hits = vec![];
    for w in ws {
        let t = title_match(w, &tp).map(|(s, _)| s);
        // As in `score_item`: tight or one run, worth half.
        let Some((s, pos)) = match_word(w, &dp).filter(|(_, pos)| tight(&dp, pos)).or_else(|| run_match(w, &dp)) else { continue };
        if t.is_none_or(|t| s / 2 > t) {
            hits.extend(pos.iter().map(|j| dp.at[*j]));
        }
    }
    hits.sort_unstable();
    hits.dedup();
    hits
}

/// Whether the title holds the words of the query (more than one) next to each other, in order.
fn holds_phrase(ws: &[Vec<char>], title: &str) -> bool {
    ws.len() > 1 && {
        let title = words(title);
        title.windows(ws.len()).any(|t| t.iter().zip(ws).enumerate().all(|(k, (t, w))| if k + 1 < ws.len() { t == w } else { t.starts_with(w) }))
    }
}

/// The lift of an entry whose title holds the query as typed ("mo git": "Mở Git" before
/// "Git: Mở repository…").
const PHRASE: i32 = 16;
/// The lift of the tools: "git" and Enter goes to Git, not to "Git: Mở repository…". More than a
/// match at the title's start gains over one at a later word.
const TOOL: i32 = 12;

/// The lift per query word that stands as a word of its own in an entry: "md" is Markdown's search
/// word before the initials of "Mở Database".
const WHOLE: i32 = 32;
/// The lift per query word typed with its marks that an entry holds with the same marks: "cổng" is
/// the page about ports, not the group "Công cụ".
const MARKED: i32 = 40;
/// The lift of an entry whose whole title is among the query's words: "định dạng json" is JSON.
const NAMED: i32 = 80;

/// The lifts for whole words, marks and a whole title. `marked`: the query words that have marks,
/// in lower case; `texts`: the entry's title, description and search words.
fn word_lift(ws: &[Vec<char>], marked: &[String], title: &str, texts: &[&str]) -> i32 {
    let parts = |s: &str| -> Vec<Vec<char>> { s.split(|c: char| !c.is_alphanumeric() && !is_mark(c)).flat_map(words).collect() };
    let all: Vec<Vec<char>> = texts.iter().flat_map(|s| parts(s)).collect();
    let whole = ws.iter().filter(|w| all.contains(w)).count() as i32;
    let same = if marked.is_empty() {
        0
    } else {
        let raw = texts.join(" ").to_lowercase();
        marked.iter().filter(|w| raw.contains(w.as_str())).count() as i32
    };
    let name = parts(title);
    let named = ws.len() > 1 && !name.is_empty() && name.iter().all(|w| ws.contains(w));
    whole * WHOLE + same * MARKED + if named { NAMED } else { 0 }
}

/// Entries matching `q`, best first: (index in `items`, score, matched title positions).
/// Recently run entries get a lift; ties go to the tools in their own (sidebar) order, then to the
/// shorter title, then to the list order.
fn rank(q: &str, items: &[Item], recent: &[String]) -> Vec<(usize, i32, Vec<usize>)> {
    let ws = words(q);
    let marked: Vec<String> = q.split_whitespace().map(str::to_lowercase).filter(|w| w.chars().any(|c| fold(c) != c)).collect();
    let mut out: Vec<(usize, i32, Vec<usize>)> = items
        .iter()
        .enumerate()
        .filter_map(|(i, it)| {
            let path = item_path(it).map(path_text).unwrap_or_default();
            let (s, hits) = score_item(&ws, &it.title, &[it.desc.as_str(), it.kw.as_str(), crate::i18n::t(it.group), path.as_str()])?;
            let lift = recent.iter().position(|r| r == &it.id).map_or(0, |k| 2 * RECENT_MAX.saturating_sub(k) as i32);
            let tool = if it.id.starts_with("tool:") { TOOL } else { 0 };
            let phrase = if holds_phrase(&ws, &it.title) { PHRASE } else { 0 };
            let whole = word_lift(&ws, &marked, &it.title, &[it.title.as_str(), it.desc.as_str(), it.kw.as_str()]);
            Some((i, s + lift + tool + phrase + whole, hits))
        })
        .collect();
    let len = |i: usize| if items[i].id.starts_with("tool:") { 0 } else { items[i].title.chars().count() };
    out.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| len(a.0).cmp(&len(b.0))).then(a.0.cmp(&b.0)));
    out
}

/// A group title; a group cut short tells how many of its entries are shown ("Tệp  ·  50 / 230").
fn head(g: &'static str, show: usize, total: usize) -> String {
    let extra = if show < total { format!("  ·  {show} / {total}") } else { String::new() };
    format!("{}{extra}", crate::i18n::t(g))
}

/// Group names in order of first appearance.
fn groups<'a>(items: impl Iterator<Item = &'a Item>) -> Vec<&'static str> {
    let mut gs: Vec<&'static str> = vec![];
    for it in items {
        if !gs.contains(&it.group) {
            gs.push(it.group);
        }
    }
    gs
}

/// Files open in Code (it keeps them in native-code.json), read at most every two seconds.
pub fn code_files() -> Vec<PathBuf> {
    static CACHE: std::sync::Mutex<Option<(std::time::Instant, Vec<PathBuf>)>> = std::sync::Mutex::new(None);
    let mut c = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((at, v)) = c.as_ref() {
        if at.elapsed().as_secs_f32() < 2.0 {
            return v.clone();
        }
    }
    let v: Vec<PathBuf> = std::fs::read_to_string(devsuite_server::default_data_dir().join("native-code.json"))
        .ok()
        .and_then(|t| serde_json::from_str::<serde_json::Value>(t.trim_start_matches('\u{feff}')).ok())
        .and_then(|j| j.get("tabs").and_then(|t| t.as_array()).map(|a| a.iter().filter_map(|x| x.as_str().map(PathBuf::from)).collect()))
        .unwrap_or_default();
    *c = Some((std::time::Instant::now(), v.clone()));
    v
}

/// Events that belong to whoever has the keyboard: while the palette is open they are held
/// back from the tools drawn under it (Enter, arrows, Esc and typing must not reach them too).
pub fn is_keyboard_event(e: &egui::Event) -> bool {
    matches!(e, egui::Event::Key { .. } | egui::Event::Text(_) | egui::Event::Paste(_) | egui::Event::Copy | egui::Event::Cut | egui::Event::Ime(_))
}

// ---------- Drawing ----------

enum Row<'a> {
    Head(String),
    /// An entry, its matched title positions and whether it is in the "Recent" section.
    Item(&'a Item, Vec<usize>, bool),
}

impl PaletteUi {
    pub fn new(open: bool) -> Self {
        // Test switch DEVSUITE_NATIVE_PALETTE=<query>: opens on that query ("1": empty).
        let q = std::env::var("DEVSUITE_NATIVE_PALETTE").ok().filter(|q| open && q != "1").unwrap_or_default();
        Self { open, q, ..Default::default() }
    }

    fn remember(&mut self, id: &str) {
        self.recent.retain(|r| r != id);
        self.recent.insert(0, id.to_string());
        self.recent.truncate(RECENT_MAX);
    }

    /// Drops an entry from the recently run list.
    fn forget(&mut self, id: &str) {
        self.recent.retain(|r| r != id);
    }

    /// The list: group titles and entries with their matched title positions.
    #[cfg(test)]
    fn rows<'a>(&self, items: &'a [Item]) -> Vec<Row<'a>> {
        self.rows_with(items, None)
    }

    /// The list, with the calculator's entry (`calc`) on top when the query is a sum.
    fn rows_with<'a>(&self, items: &'a [Item], calc: Option<&'a Item>) -> Vec<Row<'a>> {
        let (cmds, q) = scope(&self.q);
        let keep = |it: &Item| !cmds || CMD_GROUPS.contains(&it.group);
        let mut rows = vec![];
        if q.is_empty() {
            if !cmds {
                let recent: Vec<&Item> = self.recent.iter().filter_map(|id| items.iter().find(|it| &it.id == id)).take(5).collect();
                if !recent.is_empty() {
                    rows.push(Row::Head(crate::i18n::t("Gần đây").to_string()));
                    rows.extend(recent.into_iter().map(|it| Row::Item(it, vec![], true)));
                }
            }
            for g in groups(items.iter().filter(|it| keep(it))) {
                let list: Vec<&Item> = items.iter().filter(|it| it.group == g).collect();
                // Short groups whole (every tool), long ones by their first entries; ">" shows
                // every command.
                let show = if cmds || list.len() <= 12 { list.len() } else { 8 };
                if !g.is_empty() {
                    rows.push(Row::Head(head(g, show, list.len())));
                }
                rows.extend(list.into_iter().take(show).map(|it| Row::Item(it, vec![], false)));
            }
        } else {
            if let Some(it) = calc.filter(|_| !cmds) {
                rows.push(Row::Head(crate::i18n::t(it.group).to_string()));
                rows.push(Row::Item(it, vec![], false));
            }
            // Grouped, the group holding the best match first: Enter still runs the best match.
            let ranked: Vec<_> = rank(q, items, &self.recent).into_iter().filter(|(i, _, _)| keep(&items[*i])).collect();
            for g in groups(ranked.iter().map(|(i, _, _)| &items[*i])) {
                let list: Vec<_> = ranked.iter().filter(|(i, _, _)| items[*i].group == g).collect();
                let show = list.len().min(SEARCH_MAX);
                if !g.is_empty() {
                    rows.push(Row::Head(head(g, show, list.len())));
                }
                rows.extend(list.into_iter().take(show).map(|(i, _, h)| Row::Item(&items[*i], h.clone(), false)));
            }
        }
        rows
    }

    /// Ctrl+K opens or closes the palette. Called before the tools draw, so they never see it.
    pub fn toggle_key(&mut self, ctx: &egui::Context) {
        // consume_key ignores an extra Shift, so Ctrl+Shift+K (delete lines in the editors) is left alone.
        if ctx.input_mut(|i| !i.modifiers.shift && i.consume_key(egui::Modifiers::CTRL, Key::K)) {
            if self.open {
                self.close();
            } else {
                self.open = true;
            }
        }
    }

    /// Draws the palette when open; returns the id of the chosen entry.
    pub fn ui(&mut self, ctx: &egui::Context, p: &Palette, items: &[Item]) -> Option<String> {
        if !self.open {
            return None;
        }
        // Taken from the input, so the query field does not also move its cursor (↑ would jump
        // to the start of the text). Shift+Tab before Tab: Tab alone also matches with Shift.
        let (up, down, pgup, pgdn, back, tab, enter, esc) = ctx.input_mut(|i| {
            use egui::Modifiers as M;
            (
                i.consume_key(M::NONE, Key::ArrowUp) | i.consume_key(M::CTRL, Key::P),
                i.consume_key(M::NONE, Key::ArrowDown) | i.consume_key(M::CTRL, Key::N),
                i.consume_key(M::NONE, Key::PageUp),
                i.consume_key(M::NONE, Key::PageDown),
                i.consume_key(M::SHIFT, Key::Tab),
                i.consume_key(M::NONE, Key::Tab),
                i.consume_key(M::NONE, Key::Enter),
                i.consume_key(M::NONE, Key::Escape),
            )
        });
        // Ctrl+Home / Ctrl+End jump to the ends; Ctrl+Enter runs and keeps the palette open.
        let (first, last, keep_enter) = ctx.input_mut(|i| {
            use egui::Modifiers as M;
            (i.consume_key(M::CTRL, Key::Home), i.consume_key(M::CTRL, Key::End), i.consume_key(M::CTRL, Key::Enter))
        });
        // Ctrl+Shift+C copies; Delete drops a recent entry, only while the query is empty (there
        // it has nothing to delete).
        let q_empty = self.q.is_empty();
        let (copy, forget) = ctx.input_mut(|i| {
            let copy = i.consume_key(egui::Modifiers::CTRL | egui::Modifiers::SHIFT, Key::C);
            if copy {
                // The same keys also send a Copy event: the query field would then put its
                // selected text on the clipboard over the entry's path.
                i.events.retain(|e| !matches!(e, egui::Event::Copy));
            }
            (copy, q_empty && i.consume_key(egui::Modifiers::NONE, Key::Delete))
        });
        // Esc clears the query first, then closes.
        if esc {
            if self.q.trim().is_empty() {
                self.close();
                return None;
            }
            self.q.clear();
            self.sel = 0;
            self.follow = true;
        }
        let calc_entry = match scope(&self.q) {
            (false, q) => calc_item(q),
            _ => None,
        };
        let rows = self.rows_with(items, calc_entry.as_ref());
        // The query words, for the description's highlight.
        let ws = words(scope(&self.q).1);
        // Where each group starts (entry index), for Tab.
        let mut starts = vec![];
        let mut n = 0;
        for r in &rows {
            match r {
                Row::Head(_) => starts.push(n),
                Row::Item(..) => n += 1,
            }
        }
        starts.retain(|s| *s < n);
        starts.dedup();
        if n > 0 && starts.first() != Some(&0) {
            starts.insert(0, 0);
        }
        let screen = ctx.content_rect();
        let top = screen.top() + (screen.height() * 0.12).clamp(24.0, 110.0);
        let w = 640.0f32.min(screen.width() - 40.0).max(240.0);
        let list_h = ((screen.bottom() - top) * 0.8 - 100.0).clamp(140.0, 480.0);
        let page = ((list_h / ROW_H) as usize).saturating_sub(1).max(1);
        let follow = std::mem::take(&mut self.follow) || !self.shown || up || down || pgup || pgdn || tab || back || first || last;
        self.shown = true;
        if n == 0 {
            self.sel = 0;
        } else {
            self.sel = self.sel.min(n - 1);
            if down {
                self.sel = (self.sel + 1) % n;
            }
            if up {
                self.sel = (self.sel + n - 1) % n;
            }
            if pgdn {
                self.sel = (self.sel + page).min(n - 1);
            }
            if pgup {
                self.sel = self.sel.saturating_sub(page);
            }
            if first {
                self.sel = 0;
            }
            if last {
                self.sel = n - 1;
            }
            if (tab || back) && !starts.is_empty() {
                let cur = starts.iter().rposition(|s| *s <= self.sel).unwrap_or(0);
                let to = if back { (cur + starts.len() - 1) % starts.len() } else { (cur + 1) % starts.len() };
                self.sel = starts[to];
            }
        }
        let item_at = |k: usize| rows.iter().filter_map(|r| if let Row::Item(it, _, rec) = r { Some((*it, *rec)) } else { None }).nth(k);
        // Ctrl+Enter (or Ctrl+click): run without closing.
        let mut keep = keep_enter;
        let mut chosen = if enter || keep_enter { item_at(self.sel).map(|(it, _)| it.id.clone()) } else { None };
        let mut forget_id = if forget { item_at(self.sel).filter(|(_, rec)| *rec).map(|(it, _)| it.id.clone()) } else { None };
        if copy {
            if let Some((it, _)) = item_at(self.sel) {
                let text = copy_text(it);
                ctx.copy_text(text.clone());
                crate::kit::toast(ctx, crate::kit::Kind::Ok, crate::i18n::tf(format!("Đã copy: {text}")));
            }
        }
        // Dim the app behind.
        let bg = egui::Area::new(egui::Id::NULL.with("pal-dim")).order(egui::Order::Foreground).fixed_pos(screen.min).show(ctx, |ui| {
            let (r, resp) = ui.allocate_exact_size(screen.size(), Sense::click());
            ui.painter().rect_filled(r, 0.0, egui::Color32::from_black_alpha(if p.dark { 90 } else { 50 }));
            resp
        });
        if bg.inner.clicked() {
            self.close();
            return None;
        }
        // Only a real mouse move selects: a resting pointer must not fight the keys.
        let moved = ctx.input(|i| i.pointer.delta() != egui::Vec2::ZERO);
        let mut hovered = None;
        egui::Area::new(egui::Id::NULL.with("pal"))
            .order(egui::Order::Tooltip)
            .fixed_pos(egui::pos2(screen.center().x - w / 2.0, top))
            .show(ctx, |ui| {
                egui::Frame::new()
                    .fill(p.bg2)
                    .stroke(Stroke::new(1.0, p.border))
                    .corner_radius(10)
                    .shadow(egui::epaint::Shadow { offset: [0, 16], blur: 48, spread: 0, color: egui::Color32::from_black_alpha(if p.dark { 130 } else { 50 }) })
                    .show(ui, |ui| {
                        ui.set_width(w);
                        // The parts touch: the default gap left a strip under the search field and
                        // spread the rows past ROW_H, which the page keys count with.
                        ui.spacing_mut().item_spacing.y = 0.0;
                        egui::Frame::new().fill(p.bg).corner_radius(egui::CornerRadius { nw: 10, ne: 10, sw: 0, se: 0 }).inner_margin(egui::Margin::symmetric(14, 7)).show(ui, |ui| {
                            // The row starts as tall as the field, so the icon is centred on it.
                            ui.spacing_mut().interact_size.y = 30.0;
                            ui.horizontal(|ui| {
                                // The query starts where the titles below do (14 + 16 + 10 = 6 + 34).
                                ui.spacing_mut().item_spacing.x = 10.0;
                                // ">" (commands only) shows as a command icon.
                                icons::show(ui, if scope(&self.q).0 { "command" } else { "search" }, 16.0, p.fg3);
                                let r = ui.add(
                                    egui::TextEdit::singleline(&mut self.q).align(egui::Align2::LEFT_CENTER)
                                        .id(egui::Id::NULL.with("devsuite-palette-query"))
                                        .frame(egui::Frame::NONE)
                                        // Tab, arrows and Esc act on the list, not on the keyboard focus.
                                        .event_filter(egui::EventFilter { tab: true, horizontal_arrows: true, vertical_arrows: true, escape: true })
                                        .hint_text(RichText::new(crate::i18n::t("Tìm công cụ, kết nối, request, thư mục, lệnh…")).size(15.0))
                                        .min_size(egui::vec2(0.0, 30.0))
                                        .align(egui::Align2::LEFT_CENTER)
                                        .font(egui::FontId::proportional(15.0))
                                        .desired_width(f32::INFINITY),
                                );
                                // The query keeps the keyboard while the palette is open (a click on its frame would drop it).
                                if !r.has_focus() {
                                    r.request_focus();
                                }
                                if r.changed() {
                                    self.sel = 0;
                                    self.follow = true;
                                    ui.ctx().request_repaint();
                                }
                            });
                        });
                        ui.painter().hline(ui.min_rect().x_range(), ui.cursor().top() + 0.5, Stroke::new(1.0, p.border));
                        ui.add_space(1.0);
                        egui::ScrollArea::vertical().id_salt("devsuite-palette-list").max_height(list_h).auto_shrink([false, true]).show(ui, |ui| {
                            ui.add_space(4.0);
                            if n == 0 {
                                ui.add_space(20.0);
                                ui.vertical_centered(|ui| {
                                    icons::show(ui, "search", 26.0, p.fg3);
                                    ui.add_space(6.0);
                                    // A long pasted query is cut, not wrapped over many lines.
                                    let q = crate::kit::elide(ui, self.q.trim(), w * 0.6, 14.0);
                                    ui.label(RichText::new(crate::i18n::tf(format!("Không có kết quả cho “{q}”"))).size(14.0).color(p.fg2));
                                    ui.add_space(2.0);
                                    ui.label(RichText::new(crate::i18n::t("Thử từ khác hoặc ngắn hơn. Gõ không dấu cũng được.")).size(12.0).color(p.fg3));
                                });
                                ui.add_space(20.0);
                            }
                            let mut k = 0;
                            for row in &rows {
                                match row {
                                    Row::Head(h) => {
                                        ui.add_space(4.0);
                                        let (r, _) = ui.allocate_exact_size(egui::vec2(w, HEAD_H - 4.0), Sense::hover());
                                        ui.painter().text(egui::pos2(r.left() + 14.0, r.center().y), egui::Align2::LEFT_CENTER, h.to_uppercase(), egui::FontId::new(10.5, theme::semibold()), p.fg3);
                                    }
                                    Row::Item(it, hits, recent) => {
                                        let (r, resp) = ui.allocate_exact_size(egui::vec2(w, ROW_H), Sense::click());
                                        let on = k == self.sel;
                                        if on && follow {
                                            // The group title too, when the entry starts a group.
                                            let head = if starts.contains(&k) { HEAD_H + 4.0 } else { 0.0 };
                                            ui.scroll_to_rect(r.with_min_y(r.min.y - head), None);
                                        }
                                        if resp.hovered() && moved && !on {
                                            hovered = Some(k);
                                        }
                                        // A recent entry under the pointer shows an × that drops it.
                                        let closable = *recent && ui.rect_contains_pointer(r);
                                        // A title or description cut short shows whole under the pointer.
                                        // Rows scrolled out of view are not laid out (hundreds of files).
                                        let cut = ui.is_rect_visible(r) && paint_row(ui, p, r.shrink2(egui::vec2(6.0, 1.0)), it, hits, &ws, on, resp.hovered() || closable, closable);
                                        let resp = if cut { resp.on_hover_text(if it.desc.is_empty() { it.title.clone() } else { format!("{}\n{}", it.title, it.desc) }) } else { resp };
                                        if closable {
                                            let xr = egui::Rect::from_center_size(egui::pos2(r.right() - 24.0, r.center().y), egui::vec2(22.0, 22.0));
                                            let x = ui.interact(xr, egui::Id::NULL.with(("pal-forget", &it.id)), Sense::click()).on_hover_text(crate::i18n::t("Bỏ khỏi Gần đây"));
                                            if x.hovered() {
                                                ui.painter().rect_filled(xr, 5.0, theme::bg4(p));
                                            }
                                            icons::paint(ui, xr.shrink(4.0), "close", 14.0, if x.hovered() { p.fg } else { p.fg2 });
                                            if x.clicked() {
                                                forget_id = Some(it.id.clone());
                                            }
                                        }
                                        if resp.clicked() {
                                            chosen = Some(it.id.clone());
                                            keep = ui.input(|i| i.modifiers.command);
                                        }
                                        k += 1;
                                    }
                                }
                            }
                            ui.add_space(4.0);
                        });
                        // Footer: keys and count.
                        ui.painter().hline(ui.min_rect().x_range(), ui.cursor().top() + 0.5, Stroke::new(1.0, p.border));
                        ui.add_space(1.0);
                        egui::Frame::new().inner_margin(egui::Margin::symmetric(14, 6)).show(ui, |ui| {
                            // The count first, from the right; the key hints take what is left and
                            // are cut (not pushed past the edge) when the window is narrow.
                            ui.horizontal(|ui| {
                                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                    let count = if self.q.trim().is_empty() { crate::i18n::tf(format!("{} mục", items.len())) } else { crate::i18n::tf(format!("{n} kết quả")) };
                                    ui.add(egui::Label::new(RichText::new(count).size(11.5).color(p.fg3)).wrap_mode(egui::TextWrapMode::Extend));
                                    ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                                        // Every key in the tooltip.
                                        ui.add(egui::Label::new(RichText::new(crate::i18n::t("↑↓ chọn   Tab đổi nhóm   Enter mở   Esc đóng")).size(11.5).color(p.fg3)).truncate()).on_hover_ui(|ui| keys_tip(ui, p));
                                    });
                                });
                            });
                        });
                    });
            });
        if let Some(id) = forget_id {
            self.forget(&id);
            ctx.request_repaint();
        }
        if let Some(k) = hovered {
            self.sel = k;
            ctx.request_repaint();
        }
        // The calculator's entry is run here: its value is copied (and it is not a recent entry).
        if let Some(v) = chosen.as_deref().and_then(|id| id.strip_prefix(CALC_ID)) {
            ctx.copy_text(v.to_string());
            crate::kit::toast(ctx, crate::kit::Kind::Ok, crate::i18n::tf(format!("Đã copy: {v}")));
            if keep {
                ctx.request_repaint();
            } else {
                self.close();
            }
            return None;
        }
        if let Some(id) = &chosen {
            self.remember(id);
            if keep {
                ctx.request_repaint();
            } else {
                self.close();
            }
        }
        chosen
    }

    fn close(&mut self) {
        self.open = false;
        self.q.clear();
        self.sel = 0;
        self.shown = false;
        self.follow = false;
    }
}

/// One entry: icon, title with the matched letters in the accent colour and description; on the
/// right its state and shortcut.
/// `bare`: the right side is left empty (an × is drawn there). True when the title or the
/// description was cut short.
/// `ws`: the query words, whose matches in the description are highlighted too.
#[allow(clippy::too_many_arguments)]
fn paint_row(ui: &egui::Ui, p: &Palette, r: egui::Rect, it: &Item, hits: &[usize], ws: &[Vec<char>], on: bool, hovered: bool, bare: bool) -> bool {
    let painter = ui.painter();
    let c = row_colors(p, on, hovered);
    if let Some(fill) = c.fill {
        painter.rect_filled(r, 6.0, fill);
    }
    let cy = r.center().y;
    icons::paint(ui, egui::Rect::from_center_size(egui::pos2(r.left() + 16.0, cy), egui::vec2(16.0, 16.0)), it.icon, 16.0, c.icon);
    // From the right edge inwards: shortcut, then state.
    let mut right = r.right() - 10.0;
    if bare {
        right -= 26.0;
    } else if !it.key.is_empty() {
        let g = painter.layout_no_wrap(it.key.clone(), egui::FontId::proportional(11.5), c.key);
        let kr = egui::Rect::from_min_size(egui::pos2(right - g.size().x, cy - g.size().y / 2.0), g.size());
        painter.rect_stroke(kr.expand2(egui::vec2(5.0, 2.0)), 4.0, Stroke::new(1.0, c.key_border), egui::StrokeKind::Outside);
        painter.galley(kr.min, g, c.key);
        right = kr.left() - 14.0;
    }
    match if bare { Mark::None } else { it.mark } {
        Mark::Current => {
            icons::paint(ui, egui::Rect::from_center_size(egui::pos2(right - 7.0, cy), egui::vec2(14.0, 14.0)), "check", 14.0, c.accent);
            right -= 22.0;
        }
        Mark::Switch(v) => {
            let s = egui::Rect::from_min_max(egui::pos2(right - 26.0, cy - 7.0), egui::pos2(right, cy + 7.0));
            painter.rect_filled(s, 7.0, if v { c.accent } else { theme::bg4(p) });
            painter.circle_filled(egui::pos2(if v { s.right() - 7.0 } else { s.left() + 7.0 }, cy), 5.0, egui::Color32::WHITE);
            right -= 34.0;
        }
        Mark::None => {}
    }
    let left = r.left() + 34.0;
    let room = (right - left).max(20.0);
    let mut job = title_job(&it.title, hits, p.fg, c.hit);
    job.wrap = egui::text::TextWrapping::truncate_at_width(if it.desc.is_empty() { room } else { room * 0.65 });
    let g = ui.fonts_mut(|f| f.layout_job(job));
    let tw = g.size().x;
    let mut cut = g.elided;
    painter.galley(egui::pos2(left, cy - g.size().y / 2.0), g, p.fg);
    if !it.desc.is_empty() {
        if room - tw > 30.0 {
            let mut dj = hl_job(&it.desc, &desc_hits(ws, &it.title, &it.desc), 12.0, c.desc, c.hit);
            dj.break_on_newline = false;
            dj.wrap = egui::text::TextWrapping::truncate_at_width(room - tw - 10.0);
            let dg = ui.fonts_mut(|f| f.layout_job(dj));
            cut |= dg.elided;
            painter.galley(egui::pos2(left + tw + 10.0, cy - dg.size().y / 2.0), dg, c.desc);
        } else {
            cut = true;
        }
    }
    cut
}

/// The palette's keys as a two-column list (the footer's tooltip).
fn keys_tip(ui: &mut egui::Ui, p: &Palette) {
    egui::Grid::new("pal-keys").num_columns(2).spacing([14.0, 4.0]).show(ui, |ui| {
        for (k, what) in KEYS {
            ui.label(RichText::new(*k).monospace().size(11.5).color(p.fg2));
            ui.label(crate::i18n::t(what));
            ui.end_row();
        }
    });
}

/// The colours of one entry: on the selection or the hover fill, the accent, the secondary text
/// and the hints are moved toward the text colour as far as they must to stay readable there
/// (the dark presets' selection left the hint grey at 2.3:1 and the accent at 2.7:1).
struct RowColors {
    fill: Option<egui::Color32>,
    icon: egui::Color32,
    /// Matched title letters (text: 4.5:1).
    hit: egui::Color32,
    /// The check mark and an "on" switch.
    accent: egui::Color32,
    desc: egui::Color32,
    key: egui::Color32,
    key_border: egui::Color32,
}

fn row_colors(p: &Palette, on: bool, hovered: bool) -> RowColors {
    let fill = if on { Some(p.sel) } else if hovered { Some(p.bg3) } else { None };
    // The list itself sits on bg2.
    let under = fill.unwrap_or(p.bg2);
    let on_fill = |c, min| theme::readable(c, under, p.fg, min);
    RowColors {
        fill,
        icon: on_fill(if on { p.accent } else { p.fg2 }, 3.0),
        hit: on_fill(p.accent, 4.5),
        accent: on_fill(p.accent, 3.0),
        desc: on_fill(p.fg3, 3.0),
        key: on_fill(p.fg2, 4.5),
        key_border: if on { theme::mix(p.border, p.fg, 0.25) } else { p.border },
    }
}

/// The title with the matched characters (positions in chars) semibold in the accent colour.
fn title_job(title: &str, hits: &[usize], fg: egui::Color32, accent: egui::Color32) -> egui::text::LayoutJob {
    hl_job(title, hits, 13.5, fg, accent)
}

/// A line at `size` with the characters at `hits` (positions in chars) semibold in `accent`.
fn hl_job(text: &str, hits: &[usize], size: f32, fg: egui::Color32, accent: egui::Color32) -> egui::text::LayoutJob {
    let fmt = |hit: bool| egui::TextFormat { font_id: egui::FontId::new(size, if hit { theme::semibold() } else { egui::FontFamily::Proportional }), color: if hit { accent } else { fg }, ..Default::default() };
    let mut job = egui::text::LayoutJob::default();
    let mut run = String::new();
    let mut hit = false;
    for (i, c) in text.chars().enumerate() {
        // A combining mark stays with its letter.
        let h = if is_mark(c) { hit } else { hits.binary_search(&i).is_ok() };
        if h != hit && !run.is_empty() {
            job.append(&run, 0.0, fmt(hit));
            run.clear();
        }
        hit = h;
        // A tab or line break (a pasted name) would break the one-line row: a space, same position.
        run.push(if c.is_control() { ' ' } else { c });
    }
    if !run.is_empty() {
        job.append(&run, 0.0, fmt(hit));
    }
    job
}

/// The presets and the custom themes as palette items (`theme:<id>`).
pub fn theme_items(current: &str) -> Vec<Item> {
    theme::all_themes()
        .iter()
        .map(|t| Item::new(if t.dark { "moon" } else { "sun" }, crate::i18n::tf(format!("Giao diện: {}", crate::theme_name(t))), "", "", format!("theme:{}", t.id)).group("Giao diện").kw(format!("{} {}", t.label, if t.dark { "theme dark tối" } else { "theme light sáng" })).current(t.id == current))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn marks_whole_words_and_filler_find_the_right_page() {
        let pages: Vec<Item> = crate::toolbox::Toolbox::palette_pages().into_iter().map(|(id, icon, name, desc, kw)| Item::new(icon, name, desc, "", id).group("Tiện ích").kw(kw)).collect();
        let mut items = vec![];
        for tool in ["Database", "API", "Git", "Terminal"] {
            items.push(Item::new("x", format!("Mở {tool}"), "", "", format!("tool:{tool}")).group("Công cụ"));
        }
        items.extend(pages);
        let top = |q: &str| rank(q, &items, &[]).first().map(|r| items[r.0].id.clone()).unwrap_or_default();
        for (q, id) in [("md", "markdown"), ("băm", "encode"), ("định dạng json", "json"), ("đọc file json", "json"), ("đồng hồ", "timer"), ("dong ho", "timer"), ("nén ảnh", "image"), ("git", "tool:Git")] {
            assert_eq!(top(q), id, "{q}");
        }
        assert!(["net", "sysmon"].contains(&top("cổng").as_str()));
        // Filler alone finds only what holds it, and a real word must still match.
        assert!(rank("to zzzz", &items, &[]).is_empty());
        assert!(rank("the", &[entry("Mở Git")], &[]).is_empty());
    }

    fn entry(title: &str) -> Item {
        Item::new("x", title, "", "", title)
    }

    fn titles(q: &str, items: &[Item], recent: &[String]) -> Vec<String> {
        rank(q, items, recent).into_iter().map(|(i, _, _)| items[i].title.clone()).collect()
    }

    #[test]
    fn entries_stay_readable_on_every_fill() {
        let all = theme::PRESETS.iter().flat_map(|p| [*p, theme::high_contrast(*p), theme::strata(p), theme::relay(p)]);
        for p in all {
            for (on, hovered) in [(false, false), (false, true), (true, false), (true, true)] {
                let c = row_colors(&p, on, hovered);
                let under = c.fill.unwrap_or(p.bg2);
                let id = format!("{} on={on} hover={hovered}", p.id);
                assert!(theme::contrast(c.icon, under) >= 3.0, "{id}: icon");
                assert!(theme::contrast(c.accent, under) >= 3.0, "{id}: accent");
                assert!(theme::contrast(c.desc, under) >= 3.0, "{id}: description");
                assert!(theme::contrast(c.hit, under) >= 4.5, "{id}: matched letters");
                assert!(theme::contrast(c.key, under) >= 4.5, "{id}: shortcut");
            }
            // The selection wins over the hover.
            assert_eq!(row_colors(&p, true, true).fill, Some(p.sel));
            assert_eq!(row_colors(&p, false, false).fill, None);
        }
    }

    #[test]
    fn matched_letters_take_the_given_colour() {
        let (fg, acc) = (egui::Color32::from_gray(20), egui::Color32::from_rgb(0, 90, 200));
        let job = title_job("Mở Git", &[3, 4, 5], fg, acc);
        let colours: Vec<_> = job.sections.iter().map(|s| s.format.color).collect();
        assert_eq!(colours, [fg, acc]);
    }

    #[test]
    fn description_shows_what_the_title_does_not_explain() {
        // Found by its description: those letters are highlighted there.
        assert_eq!(desc_hits(&words("postgres"), "prod", "postgres · team"), (0..8).collect::<Vec<_>>());
        // A word in the title is not highlighted again in the description.
        assert!(desc_hits(&words("git"), "Mở Git", "git repo").is_empty());
        // Each word where it fits: "mo" in the title, "src" in the folder.
        assert_eq!(desc_hits(&words("mo src"), "Mở Code", "D:/w/src"), vec![5, 6, 7]);
        // Marks are ignored, positions are those of the text.
        assert_eq!(desc_hits(&words("ket"), "x", "Kết nối"), vec![0, 1, 2]);
        assert!(desc_hits(&words("zzz"), "x", "abc").is_empty());
        assert!(desc_hits(&[], "x", "abc").is_empty());
        let (fg, acc) = (egui::Color32::from_gray(20), egui::Color32::from_rgb(0, 90, 200));
        let job = hl_job("a src", &[2, 3, 4], 12.0, fg, acc);
        assert_eq!(job.sections.iter().map(|s| s.format.color).collect::<Vec<_>>(), [fg, acc]);
        assert_eq!(job.sections[0].format.font_id.size, 12.0);
    }

    #[test]
    fn windows_paths_and_line_breaks_in_rows() {
        // A query with "/" lights the Windows path in the description.
        assert_eq!(desc_hits(&words("src/main"), "x", "C:\\w\\src\\main.rs"), (5..13).collect::<Vec<_>>());
        // A line break keeps its position but shows as a space: the row stays one line.
        let (fg, acc) = (egui::Color32::from_gray(20), egui::Color32::from_rgb(0, 90, 200));
        let job = hl_job("a\nb\tc", &[2], 12.0, fg, acc);
        assert_eq!(job.text, "a b c");
        assert_eq!(job.sections.iter().map(|s| s.format.color).collect::<Vec<_>>(), [fg, acc, fg]);
    }

    #[test]
    fn a_long_group_says_how_much_is_shown() {
        let items: Vec<Item> = (0..SEARCH_MAX + 10).map(|i| entry(&format!("file{i}.rs")).group("G")).collect();
        let pal = PaletteUi { q: "file".into(), ..Default::default() };
        let rows = pal.rows(&items);
        assert!(matches!(&rows[0], Row::Head(h) if h.ends_with("  ·  50 / 60")));
        assert_eq!(rows.iter().filter(|r| matches!(r, Row::Item(..))).count(), SEARCH_MAX);
        let pal = PaletteUi { q: "file1".into(), ..Default::default() };
        // file1, file10..19, file21, file31…: fewer than 50, all shown, no count.
        assert!(matches!(&pal.rows(&items)[0], Row::Head(h) if !h.contains(" / ")));
        assert_eq!(head("G", 3, 3), crate::i18n::t("G"));
    }

    #[test]
    fn keyboard_events_are_told_apart() {
        let key = egui::Event::Key { key: Key::Enter, physical_key: None, pressed: true, repeat: false, modifiers: egui::Modifiers::NONE };
        assert!(is_keyboard_event(&key));
        assert!(is_keyboard_event(&egui::Event::Text("a".into())));
        assert!(is_keyboard_event(&egui::Event::Copy));
        assert!(!is_keyboard_event(&egui::Event::PointerMoved(egui::pos2(1.0, 2.0))));
        assert!(!is_keyboard_event(&egui::Event::WindowFocused(true)));
    }

    #[test]
    fn folds_vietnamese_marks() {
        assert_eq!("Giao diện Mở Gõ Việt ĐƯỜNG".chars().map(fold).collect::<String>(), "giao dien mo go viet duong");
        assert_eq!(fold('Ở'), 'o');
        assert_eq!(fold('K'), 'k');
        assert_eq!(words("  Mở   GIT "), vec![vec!['m', 'o'], vec!['g', 'i', 't']]);
        assert!(words("   ").is_empty());
    }

    #[test]
    fn highlights_matched_title_positions() {
        assert_eq!(score_item(&words("git"), "Mở Git", &[]).unwrap().1, vec![3, 4, 5]);
        assert_eq!(score_item(&words("mo git"), "Mở Git", &[]).unwrap().1, vec![0, 1, 3, 4, 5]);
        // Words in any order, each where it fits best.
        assert_eq!(score_item(&words("dien giao"), "Giao diện: Dark", &[]).unwrap().1, vec![0, 1, 2, 3, 5, 6, 7, 8]);
        // Initials of words: "gco" in "Git: Commit".
        assert_eq!(score_item(&words("gco"), "Git: Commit", &[]).unwrap().1, vec![0, 5, 6]);
        // Decomposed marks (e + U+0302 + U+0323) are skipped; positions stay those of the text.
        assert_eq!(score_item(&words("viet"), "Vie\u{302}\u{323}t", &[]).unwrap().1, vec![0, 1, 2, 5]);
        assert!(score_item(&words("xyz"), "Mở Git", &[]).is_none());
    }

    #[test]
    fn ranks_prefix_then_word_start_then_inside() {
        // "Mermaid: flowchart" holds d…a only far apart: too loose to show.
        let items = [entry("Mermaid: flowchart"), entry("Tidal Analytics"), entry("Mở Data"), entry("Database")];
        assert_eq!(titles("da", &items, &[]), ["Database", "Mở Data", "Tidal Analytics"]);
        let items = [entry("Mode"), entry("OneDrive")];
        assert_eq!(titles("od", &items, &[]), ["OneDrive", "Mode"]);
        let items = [entry("Mở Terminal"), entry("Terminal: Tab mới"), entry("Chia đôi: mở Terminal bên phải")];
        assert_eq!(titles("term", &items, &[])[0], "Terminal: Tab mới");
    }

    #[test]
    fn a_word_in_the_description_beats_scattered_letters() {
        let items = [entry("Cửa sổ riêng: mở OneDrive"), Item::new("clock", "Thời gian & Tạo mã", "Timestamp, khoảng thời gian, cron, UUID, mật khẩu", "", "util:time")];
        for q in ["cron", "uuid"] {
            assert_eq!(titles(q, &items, &[])[0], "Thời gian & Tạo mã", "{q}");
        }
        // Loose letters still find an entry when nothing better does.
        assert_eq!(titles("trmnl", &[entry("Mở Terminal")], &[]).len(), 1);
    }

    #[test]
    fn a_tool_comes_before_its_commands() {
        let items = [entry("Git: Mở repository…"), Item::new("x", "Mở Git", "", "", "tool:Git"), entry("Terminal: Tab mới"), Item::new("x", "Mở Terminal", "", "", "tool:Terminal")];
        assert_eq!(titles("git", &items, &[])[0], "Mở Git");
        assert_eq!(titles("mo git", &items, &[])[0], "Mở Git");
        assert_eq!(titles("term", &items, &[])[0], "Mở Terminal");
        assert_eq!(titles("tab moi", &items, &[])[0], "Terminal: Tab mới");
        // Equal matches keep the sidebar's order, whatever the length of the names.
        let tools = [Item::new("x", "Mở Database", "", "", "tool:Database"), Item::new("x", "Mở API", "", "", "tool:API")];
        assert_eq!(titles("mo", &tools, &[]), ["Mở Database", "Mở API"]);
        assert!(holds_phrase(&words("mo gi"), "Mở Git"));
        assert!(!holds_phrase(&words("git mo"), "Mở Git") && !holds_phrase(&words("git"), "Mở Git"));
    }

    #[test]
    fn recent_entries_win_ties() {
        let items = [Item::new("x", "Mở Git", "", "", "a"), Item::new("x", "Mở Git", "", "", "b")];
        let ids = |recent: &[String]| rank("git", &items, recent).into_iter().map(|(i, _, _)| items[i].id.clone()).collect::<Vec<_>>();
        assert_eq!(ids(&[]), ["a", "b"]);
        assert_eq!(ids(&["b".to_string()]), ["b", "a"]);
    }

    #[test]
    fn other_fields_need_a_tight_match() {
        // Found by its description, with nothing to highlight in the title.
        assert_eq!(score_item(&words("postgres"), "prod", &["postgres · team"]).unwrap().1, Vec::<usize>::new());
        // Letters scattered over a path do not count.
        assert!(score_item(&words("dark"), "Mở Code", &["D:/src/api/work"]).is_none());
        // Word starts do, and so do keywords and group names.
        assert!(score_item(&words("gco"), "x", &["Git: Commit"]).is_some());
        // …but not when words between them are skipped.
        assert!(score_item(&words("cron"), "x", &["Cửa sổ riêng: mở OneDrive"]).is_none());
        assert!(score_item(&words("giao"), "Dark", &["", "", "Giao diện"]).is_some());
        // A title match beats the same word found elsewhere.
        let (in_title, _) = score_item(&words("git"), "Mở Git", &[]).unwrap();
        let (elsewhere, _) = score_item(&words("git"), "Repository", &["Git"]).unwrap();
        assert!(in_title > elsewhere);
    }

    #[test]
    fn rows_show_recent_first_and_group_results_by_best_match() {
        let items = [entry("Mermaid: flowchart").group("A"), entry("Mở Data").group("A"), entry("Database").group("B")];
        let mut pal = PaletteUi { recent: vec!["Database".into()], ..Default::default() };
        let ids = |pal: &PaletteUi| pal.rows(&items).iter().map(|r| match r { Row::Head(_) => "#".to_string(), Row::Item(it, _, _) => it.id.clone() }).collect::<Vec<_>>();
        assert_eq!(ids(&pal), ["#", "Database", "#", "Mermaid: flowchart", "Mở Data", "#", "Database"]);
        pal.q = "da".into();
        assert_eq!(ids(&pal), ["#", "Database", "#", "Mở Data"]);
        pal.q = "zzz".into();
        assert!(ids(&pal).is_empty());
    }

    #[test]
    fn a_leading_angle_bracket_keeps_commands_only() {
        assert_eq!(scope("> git"), (true, "git"));
        assert_eq!(scope("  >"), (true, ""));
        assert_eq!(scope(" git "), (false, "git"));
        assert_eq!(scope("a>b"), (false, "a>b"));
        let items = [entry("Mở Git").group("Công cụ"), entry("Git: Mở repository…").group("Lệnh"), entry("Giao diện: Dark").group("Giao diện")];
        let mut pal = PaletteUi { recent: vec!["Mở Git".into()], ..Default::default() };
        let ids = |pal: &PaletteUi| pal.rows(&items).iter().filter_map(|r| if let Row::Item(it, _, _) = r { Some(it.id.clone()) } else { None }).collect::<Vec<_>>();
        pal.q = ">git".into();
        assert_eq!(ids(&pal), ["Git: Mở repository…"]);
        // ">" alone: every command and setting, no recent section.
        pal.q = ">".into();
        assert_eq!(ids(&pal), ["Git: Mở repository…", "Giao diện: Dark"]);
        pal.q = "git".into();
        assert_eq!(ids(&pal).len(), 2);
    }

    #[test]
    fn recent_rows_are_marked_and_can_be_forgotten() {
        let items = [entry("A").group("G"), entry("B").group("G")];
        let mut pal = PaletteUi::default();
        pal.remember("B");
        pal.remember("A");
        pal.remember("B");
        assert_eq!(pal.recent, ["B", "A"]);
        let marks = |pal: &PaletteUi| pal.rows(&items).iter().filter_map(|r| if let Row::Item(it, _, rec) = r { Some((it.id.clone(), *rec)) } else { None }).collect::<Vec<_>>();
        assert_eq!(marks(&pal), [("B".into(), true), ("A".into(), true), ("A".into(), false), ("B".into(), false)]);
        pal.forget("B");
        assert_eq!(pal.recent, ["A"]);
        assert_eq!(marks(&pal)[0], ("A".into(), true));
        for i in 0..RECENT_MAX + 3 {
            pal.remember(&i.to_string());
        }
        assert_eq!(pal.recent.len(), RECENT_MAX);
    }

    #[test]
    fn sums_are_worked_out() {
        let v = |q: &str| calc(q);
        assert_eq!(v("1+2*3"), Some(7.0));
        assert_eq!(v("(1 + 2) * 3"), Some(9.0));
        assert_eq!(v("2^10"), Some(1024.0));
        assert_eq!(v("2^3^2"), Some(512.0));
        assert_eq!(v("-2^2"), Some(-4.0));
        assert_eq!(v("10 % 4"), Some(2.0));
        assert_eq!(v("6 × 7"), Some(42.0));
        assert_eq!(v("1 ÷ 4"), Some(0.25));
        assert_eq!(v("0xff + 1"), Some(256.0));
        assert_eq!(v("0b101 * 2"), Some(10.0));
        assert_eq!(v("1_000 * 3"), Some(3000.0));
        assert_eq!(v("1.5e3 + .5"), Some(1500.5));
        assert_eq!(v("sqrt(16)"), Some(4.0));
        assert_eq!(v("= 42"), Some(42.0));
        assert_eq!(v("-3 + 3"), Some(0.0));
        assert!((v("pi*2").unwrap() - std::f64::consts::TAU).abs() < 1e-12);
        // Not sums: a bare number, names, paths, bad or endless input.
        for q in ["42", "2024", "src/main", "Mở Git", "c++", "1+", "(1+2", "1/0", "sqrt 4", "foo(2)", "=", "0x", "1..2+1", "e+1"] {
            assert_eq!(v(q), None, "{q}");
        }
        assert_eq!(v(&format!("{}1{}", "(".repeat(80), ")".repeat(80))), None);
        assert_eq!(v(&"-".repeat(150)), None);
        assert_eq!(v(&format!("{}1+1", "-".repeat(10))), Some(2.0));
    }

    #[test]
    fn sum_values_read_well() {
        assert_eq!(calc_text(7.0), "7");
        assert_eq!(calc_text(-0.5), "-0.5");
        assert_eq!(calc_text(1.0 / 3.0), "0.3333333333");
        assert_eq!(calc_text(0.1 + 0.2), "0.3");
        assert_eq!(calc_text(1e20), "1e20");
        assert_eq!(calc_text(0.0), "0");
    }

    #[test]
    fn a_sum_comes_first_and_copies_its_value() {
        let items = [entry("Mở Git").group("Công cụ")];
        let pal = PaletteUi { q: "6*7".into(), ..Default::default() };
        let it = calc_item("6*7").unwrap();
        assert_eq!(it.title, "= 42");
        assert_eq!(copy_text(&it), "42");
        let rows = pal.rows_with(&items, Some(&it));
        assert!(matches!(rows[1], Row::Item(x, _, _) if x.id == "calc:42"));
        // ">" looks only at commands.
        let pal = PaletteUi { q: ">6*7".into(), ..Default::default() };
        assert!(pal.rows_with(&items, Some(&it)).is_empty());
        assert!(calc_item("git").is_none());
    }

    #[test]
    fn copies_the_path_or_else_the_title() {
        assert_eq!(copy_text(&Item::new("x", "src", "D:/w", "", "dir:D:/w/src")), "D:/w/src");
        assert_eq!(copy_text(&Item::new("x", "a.rs", "D:/w", "", "file:D:/w/a.rs")), "D:/w/a.rs");
        assert_eq!(copy_text(&Item::new("x", "repo", "", "", "repo:C:/r")), "C:/r");
        assert_eq!(copy_text(&Item::new("x", "prod", "postgres", "", "db:42")), "prod");
    }

    #[test]
    fn files_are_found_by_their_path() {
        assert_eq!(path_text("C:\\w\\src\\main.rs"), "C:/w/src/main.rs");
        let long = format!("D:/{}/tail.rs", "x".repeat(400));
        assert!(path_text(&long).ends_with("/tail.rs") && path_text(&long).chars().count() == MAX_TEXT);
        let items = [
            Item::new("file", "main.rs", "C:\\w\\src", "", "file:C:\\w\\src\\main.rs"),
            Item::new("file", "main.rs", "C:\\w\\tests", "", "file:C:\\w\\tests\\main.rs"),
            Item::new("x", "src main", "", "", "cmd:x"),
        ];
        let ids = |q: &str| rank(q, &items, &[]).into_iter().map(|(i, _, _)| items[i].id.clone()).collect::<Vec<_>>();
        assert_eq!(ids("src/main"), ["file:C:\\w\\src\\main.rs"]);
        assert_eq!(ids("src\\main"), ["file:C:\\w\\src\\main.rs"]);
        assert_eq!(ids("tests/ma").len(), 1);
    }
}
