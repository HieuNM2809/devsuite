//! Toolbox page "Regex": a regular-expression tester on the `regex` crate. A pattern field with
//! the i / m / s / x / U flags as toggles, live highlighting of the matches in the test text
//! (alternating colours, capture groups in their own colours), a match list with every group by
//! number and name, Replace and Split modes, a panel that explains the pattern token by token, a
//! cheat sheet, a small library of common patterns, and errors with their position. Also: a
//! line-by-line test (each line matches or not, "contains" or "whole line"), find-all snippets
//! for JavaScript / Python / Go / Java / C# / PHP, and saved patterns (native-tb-regex.json).
//!
//! The `regex` crate finds one match in linear time (no catastrophic backtracking), but finding all
//! of them can still be quadratic on a big text: a long search shows its time and can be stopped. The
//! work still runs on a worker thread (debounced for big texts) and only the first `MAX_KEEP`
//! matches are kept for the list and the colours.

use crate::i18n::{t, tf};
use crate::kit;
use crate::theme::Palette;
use eframe::egui::{self, text::CCursor, text::CCursorRange, text::LayoutJob, Color32, RichText, Sense, Stroke, TextFormat, Vec2};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Mutex};

pub use engine::*;

/// The page's logic, free of egui so it can be unit-tested on its own.
pub mod engine {
    use crate::i18n::{t, tf};
    use regex::{Regex, RegexBuilder};

    /// Matches kept for the list and the highlighting; the rest are only counted.
    pub const MAX_KEEP: usize = 5_000;
    /// Matches counted at most (the count shows "≥" past it).
    pub const MAX_COUNT: usize = 1_000_000;

    /// The builder flags, shown as toggles: i, m, s, x and U (swap greed).
    #[derive(Clone, Copy, Default, PartialEq, Eq, Debug, Hash)]
    pub struct Flags {
        pub i: bool,
        pub m: bool,
        pub s: bool,
        pub x: bool,
        pub u: bool,
    }

    impl Flags {
        /// The letters that are on, in the usual order ("imsxU").
        pub fn letters(&self) -> String {
            let mut s = String::new();
            for (on, c) in [(self.i, 'i'), (self.m, 'm'), (self.s, 's'), (self.x, 'x'), (self.u, 'U')] {
                if on {
                    s.push(c);
                }
            }
            s
        }
    }

    /// A pattern error: the byte span in the pattern (when the parser gave one), its line and
    /// column (1-based, in chars) and a message.
    #[derive(Clone, Debug, PartialEq)]
    pub struct PatError {
        pub span: Option<(usize, usize)>,
        pub line: usize,
        pub col: usize,
        pub msg: String,
    }

    pub fn build(pat: &str, f: Flags) -> Result<Regex, PatError> {
        RegexBuilder::new(pat)
            .case_insensitive(f.i)
            .multi_line(f.m)
            .dot_matches_new_line(f.s)
            .ignore_whitespace(f.x)
            .swap_greed(f.u)
            .size_limit(64 << 20)
            .dfa_size_limit(64 << 20)
            .build()
            .map_err(|e| match e {
                regex::Error::Syntax(s) => parse_error(&s, pat),
                regex::Error::CompiledTooBig(n) => PatError { span: None, line: 0, col: 0, msg: tf(format!("Biểu thức quá lớn sau khi biên dịch (vượt {} MB)", n >> 20)) },
                other => PatError { span: None, line: 0, col: 0, msg: other.to_string() },
            })
    }

    /// Reads the position out of a `regex` syntax error: the crate prints the pattern with `^`
    /// under the bad part (one-line patterns indented by 4, others prefixed "N: "), then
    /// "error: <message>". The last caret run is taken, so a duplicate group name points at the
    /// second name.
    pub fn parse_error(text: &str, pat: &str) -> PatError {
        let raw = text.lines().rev().find_map(|l| l.strip_prefix("error: ")).unwrap_or(text).trim();
        let msg = vi_error(raw);
        let multi = pat.contains('\n');
        let mut nlines = pat.lines().count();
        if pat.ends_with('\n') {
            nlines += 1;
        }
        let pad = if multi { nlines.to_string().len() + 2 } else { 4 };
        let starts: Vec<usize> = std::iter::once(0).chain(pat.match_indices('\n').map(|(i, _)| i + 1)).collect();
        let mut line: Option<usize> = None;
        let mut span = None;
        for l in text.lines().skip(1) {
            if l.starts_with("error: ") {
                break;
            }
            let caret = line.is_some() && l.contains('^') && l.chars().all(|c| c == ' ' || c == '^');
            if caret {
                let li = line.unwrap_or(0);
                let chars: Vec<char> = l.chars().collect();
                // The last run of carets on the line.
                let Some(end) = chars.iter().rposition(|c| *c == '^') else { continue };
                let mut beg = end;
                while beg > 0 && chars[beg - 1] == '^' {
                    beg -= 1;
                }
                let (c0, len) = (beg.saturating_sub(pad), end + 1 - beg);
                let ls = starts.get(li).copied().unwrap_or(0);
                let le = pat[ls..].find('\n').map_or(pat.len(), |k| ls + k);
                let line_s = &pat[ls..le];
                let byte = |c: usize| line_s.char_indices().nth(c).map_or(line_s.len(), |x| x.0) + ls;
                span = Some((byte(c0), byte(c0 + len).max(byte(c0))));
            } else if !l.starts_with('~') {
                line = Some(line.map_or(0, |i| i + 1));
            }
        }
        let (line, col) = match span {
            Some((s, _)) => {
                let before = &pat[..s];
                let ln = before.matches('\n').count() + 1;
                let col = before.rsplit('\n').next().unwrap_or("").chars().count() + 1;
                (ln, col)
            }
            None => (0, 0),
        };
        PatError { span, line, col, msg }
    }

    /// The Vietnamese for the parser's common messages; others stay as the crate wrote them.
    fn vi_error(m: &str) -> String {
        let v = match m {
            "unclosed group" => t("Nhóm chưa đóng: thiếu “)”"),
            "unopened group" => t("Dấu “)” không có “(” tương ứng"),
            "unclosed character class" => t("Lớp ký tự chưa đóng: thiếu “]”"),
            "repetition operator missing expression" => t("Lượng từ không có gì đứng trước để lặp"),
            "unrecognized escape sequence" => t("Chuỗi thoát không hợp lệ"),
            "backreferences are not supported" => t("Tham chiếu ngược (\\1) không được hỗ trợ"),
            "look-around, including look-ahead and look-behind, is not supported" => t("Lookahead / lookbehind không được hỗ trợ"),
            "duplicate capture group name" => t("Tên nhóm bị trùng"),
            "empty capture group name" => t("Tên nhóm rỗng"),
            "invalid capture group character" => t("Tên nhóm có ký tự không hợp lệ"),
            "unclosed capture group name" => t("Tên nhóm chưa đóng: thiếu “>”"),
            "invalid character class range, the start must be <= the end" => t("Khoảng ký tự ngược: đầu phải ≤ cuối"),
            "invalid repetition count range, the start must be <= the end" => t("Lượng từ {n,m} ngược: n phải ≤ m"),
            "repetition quantifier expects a valid decimal" => t("Lượng từ {…} cần một số hợp lệ"),
            "unclosed counted repetition" => t("Lượng từ {…} chưa đóng: thiếu “}”"),
            "incomplete escape sequence, reached end of pattern prematurely" => t("Dấu “\\” ở cuối biểu thức"),
            "unrecognized flag" => t("Cờ không hợp lệ"),
            "duplicate flag" => t("Cờ bị lặp"),
            "invalid Unicode character class" => t("Lớp Unicode không hợp lệ"),
            "Unicode property not found" => t("Không có thuộc tính Unicode này"),
            "Unicode property value not found" => t("Không có giá trị thuộc tính Unicode này"),
            "invalid hexadecimal digit" => t("Chữ số hex không hợp lệ"),
            "invalid escape sequence found in character class" => t("Chuỗi thoát không hợp lệ trong lớp ký tự"),
            "invalid range boundary, must be a literal" => t("Đầu khoảng ký tự phải là một ký tự"),
            _ => return m.to_string(),
        };
        v.to_string()
    }

    // ---------- matching ----------

    /// One match: byte span, char span (for the text cursor and the list) and the byte span of
    /// each group from 1 on (`None` when the group took no part).
    #[derive(Clone, Debug, Default, PartialEq)]
    pub struct Hit {
        pub start: usize,
        pub end: usize,
        pub cs: usize,
        pub ce: usize,
        pub groups: Vec<Option<(usize, usize)>>,
    }

    /// The first `keep` matches with their groups, the number of matches (counted up to
    /// `count_cap`) and whether the count stopped at the cap.
    pub fn find_all(re: &Regex, text: &str, keep: usize, count_cap: usize) -> (Vec<Hit>, usize, bool) {
        find_all_stop(re, text, keep, count_cap, &|| false).unwrap_or_default()
    }

    /// How often (in matches or lines) a long loop asks whether its job is still wanted. Often:
    /// asking is one atomic read, while a slow pattern can take a while for each match.
    const STOP_EVERY: usize = 4;

    /// [`find_all`] that gives up (None) as soon as `stop` says the result is no longer wanted
    /// (the inputs changed while it ran): a stale search over a big text then no longer holds
    /// back the next one.
    pub fn find_all_stop(re: &Regex, text: &str, keep: usize, count_cap: usize, stop: &dyn Fn() -> bool) -> Option<(Vec<Hit>, usize, bool)> {
        let mut hits = Vec::new();
        let (mut cb, mut cc) = (0usize, 0usize); // running byte → char position
        let mut to_char = |b: usize| {
            cc += text[cb..b].chars().count();
            cb = b;
            cc
        };
        for (k, caps) in re.captures_iter(text).take(keep).enumerate() {
            if k % STOP_EVERY == STOP_EVERY - 1 && stop() {
                return None;
            }
            let m = caps.get(0).unwrap();
            let cs = to_char(m.start());
            let ce = cs + text[m.start()..m.end()].chars().count();
            let groups = (1..caps.len()).map(|k| caps.get(k).map(|g| (g.start(), g.end()))).collect();
            hits.push(Hit { start: m.start(), end: m.end(), cs, ce, groups });
        }
        if hits.len() < keep {
            let n = hits.len();
            return Some((hits, n, false));
        }
        let mut total = 0;
        for _ in re.find_iter(text).take(count_cap) {
            total += 1;
            if total % (STOP_EVERY * 16) == 0 && stop() {
                return None;
            }
        }
        Some((hits, total, total >= count_cap))
    }

    /// The char offset of byte `b` within `text[from_b..]`, given the char offset of `from_b`.
    /// Safe on stale offsets: a span that no longer fits the text gives `from_c`.
    pub fn char_at(text: &str, from_b: usize, from_c: usize, b: usize) -> usize {
        if b <= from_b {
            return from_c.saturating_sub(text.get(b..from_b).map_or(0, |s| s.chars().count()));
        }
        from_c + text.get(from_b..b).map_or(0, |s| s.chars().count())
    }

    /// The Replace preview: the output, the byte spans of the inserted texts in it (the first
    /// `keep`) and how many replacements were made. Same result as `Regex::replace_all`.
    pub fn replace_preview(re: &Regex, text: &str, tpl: &str, keep: usize) -> (String, Vec<(usize, usize)>, usize) {
        let (out, spans, n, _) = replace_capped(re, text, tpl, keep, usize::MAX, &|| false).unwrap_or_default();
        (out, spans, n)
    }

    /// The Replace output is cut past this many bytes: a template like "$0$0$0…" on a big text,
    /// or an empty pattern that matches between every character, could otherwise need gigabytes.
    pub const MAX_OUT: usize = 64 << 20;

    /// [`replace_preview`] with the output cut at about `max_out` bytes (the replacements are
    /// still all counted) and the job dropped (None) when `stop` says so. The last value says
    /// whether the output was cut.
    pub fn replace_capped(re: &Regex, text: &str, tpl: &str, keep: usize, max_out: usize, stop: &dyn Fn() -> bool) -> Option<(String, Vec<(usize, usize)>, usize, bool)> {
        let mut out = String::with_capacity(text.len().min(max_out));
        let mut spans = Vec::new();
        let mut last = 0;
        let mut n = 0;
        let mut cut = false;
        for caps in re.captures_iter(text) {
            if n % STOP_EVERY == STOP_EVERY - 1 && stop() {
                return None;
            }
            n += 1;
            if cut {
                continue;
            }
            let m = caps.get(0).unwrap();
            out.push_str(&text[last..m.start()]);
            let a = out.len();
            caps.expand(tpl, &mut out);
            if spans.len() < keep {
                spans.push((a, out.len()));
            }
            last = m.end();
            if out.len() > max_out {
                cut = true;
            }
        }
        if !cut {
            out.push_str(&text[last..]);
        }
        Some((out, spans, n, cut))
    }

    /// The "list" form of Replace (regex101's List): only the template expanded for each match,
    /// one per line, the text between matches dropped. An empty template lists the matches
    /// themselves ($0). Same return shape and limits as [`replace_capped`].
    pub fn list_capped(re: &Regex, text: &str, tpl: &str, keep: usize, max_out: usize, stop: &dyn Fn() -> bool) -> Option<(String, Vec<(usize, usize)>, usize, bool)> {
        let tpl = if tpl.is_empty() { "$0" } else { tpl };
        let mut out = String::new();
        let mut spans = Vec::new();
        let mut n = 0;
        let mut cut = false;
        for caps in re.captures_iter(text) {
            if n % STOP_EVERY == STOP_EVERY - 1 && stop() {
                return None;
            }
            n += 1;
            if cut {
                continue;
            }
            if n > 1 {
                out.push('\n');
            }
            let a = out.len();
            caps.expand(tpl, &mut out);
            if spans.len() < keep {
                spans.push((a, out.len()));
            }
            if out.len() > max_out {
                cut = true;
            }
        }
        Some((out, spans, n, cut))
    }

    /// The kept matches as a tab-separated table (for a spreadsheet): a header row ("#", "match",
    /// then each group by number and name), one row per match. Tabs and line breaks inside a
    /// value are written as \t, \r and \n so every match stays on one row; a group that took no
    /// part is left empty.
    pub fn hits_tsv(text: &str, hits: &[Hit], names: &[Option<String>]) -> String {
        let cell = |s: &str| s.replace('\\', "\\\\").replace('\t', "\\t").replace('\r', "\\r").replace('\n', "\\n");
        let mut head = vec!["#".to_string(), "match".to_string()];
        for (g, n) in names.iter().enumerate() {
            head.push(match n {
                Some(n) => format!("{} {}", g + 1, cell(n)),
                None => (g + 1).to_string(),
            });
        }
        let mut out = head.join("\t");
        out.push('\n');
        for (k, h) in hits.iter().enumerate() {
            let mut row = vec![(k + 1).to_string(), cell(text.get(h.start..h.end).unwrap_or(""))];
            for g in 0..names.len() {
                row.push(h.groups.get(g).copied().flatten().and_then(|(a, b)| text.get(a..b)).map(cell).unwrap_or_default());
            }
            out.push_str(&row.join("\t"));
            out.push('\n');
        }
        out
    }

    /// How many of `hits` each group took part in (non-empty or empty, but present).
    pub fn group_presence(hits: &[Hit], ngroups: usize) -> Vec<usize> {
        let mut v = vec![0; ngroups];
        for h in hits {
            for (g, s) in h.groups.iter().enumerate().take(ngroups) {
                if s.is_some() {
                    v[g] += 1;
                }
            }
        }
        v
    }

    /// For a pattern that matches nothing: the flags (of i, m, s, x) that would each make it match
    /// when turned on. Only flags the pattern can depend on are tried. None when `stop` says so.
    pub fn flag_hints(pat: &str, f: Flags, text: &str, stop: &dyn Fn() -> bool) -> Option<Vec<char>> {
        let mut v = Vec::new();
        for (c, on, may) in [
            ('i', f.i, pat.chars().any(char::is_alphabetic)),
            ('m', f.m, pat.contains(['^', '$'])),
            ('s', f.s, pat.contains('.')),
            ('x', f.x, pat.contains(char::is_whitespace)),
        ] {
            if on || !may {
                continue;
            }
            if stop() {
                return None;
            }
            let mut g = f;
            match c {
                'i' => g.i = true,
                'm' => g.m = true,
                's' => g.s = true,
                _ => g.x = true,
            }
            // A match of nothing (all of the pattern became a comment, say) is no help.
            if build(pat, g).is_ok_and(|re| re.find(text).is_some_and(|h| !h.is_empty())) {
                v.push(c);
            }
        }
        Some(v)
    }

    /// Split mode: the first `keep` pieces and their number.
    pub fn split(re: &Regex, text: &str, keep: usize) -> (Vec<String>, usize) {
        split_stop(re, text, keep, &|| false).unwrap_or_default()
    }

    /// [`split`] that gives up (None) when `stop` says the result is no longer wanted.
    pub fn split_stop(re: &Regex, text: &str, keep: usize, stop: &dyn Fn() -> bool) -> Option<(Vec<String>, usize)> {
        let mut v = Vec::new();
        let mut n = 0;
        for s in re.split(text) {
            if v.len() < keep {
                v.push(s.to_string());
            }
            n += 1;
            if n % (STOP_EVERY * 4) == 0 && stop() {
                return None;
            }
        }
        Some((v, n))
    }

    /// The group references in a replacement template, as `regex` reads them: `$name` takes the
    /// longest run of `[_0-9A-Za-z]`, `${name}` is braced, `$$` is a literal `$`.
    pub fn template_refs(tpl: &str) -> Vec<String> {
        let b = tpl.as_bytes();
        let mut v = Vec::new();
        let mut i = 0;
        while i < b.len() {
            if b[i] != b'$' {
                i += 1;
                continue;
            }
            if b.get(i + 1) == Some(&b'$') {
                i += 2;
                continue;
            }
            if b.get(i + 1) == Some(&b'{') {
                if let Some(k) = tpl[i + 2..].find('}') {
                    v.push(tpl[i + 2..i + 2 + k].to_string());
                    i += 3 + k;
                    continue;
                }
                i += 1;
                continue;
            }
            let mut j = i + 1;
            while j < b.len() && (b[j].is_ascii_alphanumeric() || b[j] == b'_') {
                j += 1;
            }
            if j > i + 1 {
                v.push(tpl[i + 1..j].to_string());
            }
            i = j.max(i + 1);
        }
        v
    }

    /// Warnings about a template: references to groups the pattern does not have (they expand to
    /// nothing), with the usual fix for "$1a".
    pub fn template_warnings(tpl: &str, ngroups: usize, names: &[Option<String>]) -> Vec<String> {
        let mut out = Vec::new();
        let mut seen = std::collections::HashSet::new();
        for r in template_refs(tpl) {
            // One warning per reference, however often the template uses it.
            if !seen.insert(r.clone()) {
                continue;
            }
            if let Ok(n) = r.parse::<usize>() {
                if n > ngroups {
                    out.push(tf(format!("Không có nhóm #{} — sẽ thay bằng chuỗi rỗng", n)));
                }
                continue;
            }
            if names.iter().flatten().any(|x| *x == r) {
                continue;
            }
            let digits: String = r.chars().take_while(|c| c.is_ascii_digit()).collect();
            if !digits.is_empty() {
                let fix = format!("${{{}}}{}", digits, &r[digits.len()..]);
                out.push(tf(format!("“${}” được đọc là nhóm tên “{}”; muốn nhóm #{} thì viết {}", r, r, digits, fix)));
            } else {
                out.push(tf(format!("Không có nhóm tên “{}” — sẽ thay bằng chuỗi rỗng", r)));
            }
        }
        out
    }

    // ---------- explainer ----------

    #[derive(Clone, Copy, PartialEq, Eq, Debug)]
    pub enum Tk {
        Literal,
        Escape,
        Class,
        Shorthand,
        Dot,
        Anchor,
        Quant,
        Open,
        Close,
        Alt,
        Flags,
        Comment,
        Space,
        Bad,
    }

    /// A token of the pattern: its byte span, kind, nesting depth (groups) and a description.
    #[derive(Clone, Debug, PartialEq)]
    pub struct Tok {
        pub start: usize,
        pub end: usize,
        pub kind: Tk,
        pub depth: usize,
        pub desc: String,
    }

    fn flag_name(c: char) -> Option<&'static str> {
        Some(match c {
            'i' => t("không phân biệt hoa/thường"),
            'm' => t("đa dòng"),
            's' => t("dấu chấm khớp cả xuống dòng"),
            'x' => t("bỏ qua khoảng trắng"),
            'U' => t("đảo tham lam/lười"),
            'u' => t("Unicode"),
            'R' => t("xuống dòng CRLF"),
            _ => return None,
        })
    }

    fn show_char(c: char) -> String {
        match c {
            ' ' => "␣".into(),
            '\t' => "\\t".into(),
            '\n' => "\\n".into(),
            '\r' => "\\r".into(),
            c => c.to_string(),
        }
    }

    /// Breaks a pattern into tokens with a short description of each. Best effort: it follows
    /// the `regex` syntax, and marks what that crate rejects (look-around, back-references…) as
    /// `Bad`; the real parser's error is shown next to it.
    pub fn explain(pat: &str, f: Flags) -> Vec<Tok> {
        let cs: Vec<(usize, char)> = pat.char_indices().collect();
        let n = cs.len();
        let at = |k: usize| if k < n { cs[k].0 } else { pat.len() };
        let ch = |k: usize| cs.get(k).map(|c| c.1);
        let mut out: Vec<Tok> = Vec::new();
        // Each open group with the flags outside it: `(?s)` inside a group ends with the group.
        let mut stack: Vec<(Option<usize>, (bool, bool, bool, bool))> = Vec::new();
        let mut ngroups = 0usize;
        let (mut x, mut s, mut m, mut swap) = (f.x, f.s, f.m, f.u);
        let mut i = 0;
        while i < n {
            let c = cs[i].1;
            let start = at(i);
            let depth = stack.len();
            let outer = (x, s, m, swap);
            let push = |out: &mut Vec<Tok>, j: usize, kind: Tk, desc: String| out.push(Tok { start, end: at(j), kind, depth, desc });
            if x && c.is_whitespace() {
                let mut j = i;
                while j < n && cs[j].1.is_whitespace() {
                    j += 1;
                }
                push(&mut out, j, Tk::Space, t("Khoảng trắng (bỏ qua ở chế độ x)").to_string());
                i = j;
                continue;
            }
            if x && c == '#' {
                let mut j = i;
                while j < n && cs[j].1 != '\n' {
                    j += 1;
                }
                let body = pat[at(i) + 1..at(j)].trim();
                push(&mut out, j, Tk::Comment, tf(format!("Chú thích: {}", body)));
                i = j;
                continue;
            }
            match c {
                '\\' => {
                    let (j, kind, desc) = escape(&cs, i, pat);
                    push(&mut out, j, kind, desc);
                    i = j;
                }
                '[' => {
                    let (j, ok, items, neg) = class(&cs, i, x);
                    let desc = if !ok {
                        t("Lớp ký tự chưa đóng: thiếu “]”").to_string()
                    } else if neg {
                        tf(format!("Một ký tự KHÔNG thuộc: {}", items.join(", ")))
                    } else {
                        tf(format!("Một ký tự trong: {}", items.join(", ")))
                    };
                    push(&mut out, j, if ok { Tk::Class } else { Tk::Bad }, desc);
                    i = j;
                }
                '.' => {
                    let d = if s { t("Bất kỳ ký tự nào (kể cả xuống dòng)") } else { t("Bất kỳ ký tự nào trừ xuống dòng") };
                    push(&mut out, i + 1, Tk::Dot, d.to_string());
                    i += 1;
                }
                '^' => {
                    let d = if m { t("Đầu dòng") } else { t("Đầu văn bản") };
                    push(&mut out, i + 1, Tk::Anchor, d.to_string());
                    i += 1;
                }
                '$' => {
                    let d = if m { t("Cuối dòng") } else { t("Cuối văn bản") };
                    push(&mut out, i + 1, Tk::Anchor, d.to_string());
                    i += 1;
                }
                '*' | '+' | '?' | '{' => {
                    let (mut j, count) = if c == '{' {
                        match counted(&cs, i) {
                            Some(v) => v,
                            None => {
                                // Not a counted repetition: `regex` reads a lone `{` as an error.
                                push(&mut out, i + 1, Tk::Bad, t("Lượng từ {…} không hợp lệ").to_string());
                                i += 1;
                                continue;
                            }
                        }
                    } else {
                        let d = match c {
                            '*' => t("0 lần trở lên"),
                            '+' => t("1 lần trở lên"),
                            _ => t("0 hoặc 1 lần (tuỳ chọn)"),
                        };
                        (i + 1, d.to_string())
                    };
                    // With x on, the parser allows spaces before the "?" of a counted repetition.
                    let mut q = j;
                    while c == '{' && x && ch(q).is_some_and(char::is_whitespace) {
                        q += 1;
                    }
                    let lazy = ch(q) == Some('?');
                    if lazy {
                        j = q + 1;
                    }
                    let prev = out.iter().rev().find(|t| !matches!(t.kind, Tk::Space | Tk::Comment)).map(|t| t.kind);
                    if matches!(prev, None | Some(Tk::Open) | Some(Tk::Alt) | Some(Tk::Flags)) {
                        push(&mut out, j, Tk::Bad, t("Lượng từ không có gì đứng trước để lặp").to_string());
                        i = j;
                        continue;
                    }
                    // A quantifier after "abc" repeats only "c": split it off (with x on, also
                    // across the spaces and comments between them).
                    if let Some(q) = out.iter().rposition(|t| !matches!(t.kind, Tk::Space | Tk::Comment)).filter(|q| out[*q].kind == Tk::Literal) {
                        let last = &mut out[q];
                        if let Some((k, _)) = pat[last.start..last.end].char_indices().last().filter(|(k, _)| *k > 0) {
                            let one = Tok { start: last.start + k, ..last.clone() };
                            last.end = one.start;
                            out.insert(q + 1, one);
                        }
                    }
                    let mode = if lazy != swap { t("lười, càng ít càng tốt") } else { t("tham lam, càng nhiều càng tốt") };
                    push(&mut out, j, Tk::Quant, tf(format!("Lặp {} — {}", count, mode)));
                    i = j;
                }
                '(' => {
                    if ch(i + 1) != Some('?') {
                        ngroups += 1;
                        stack.push((Some(ngroups), outer));
                        push(&mut out, i + 1, Tk::Open, tf(format!("Nhóm bắt #{}", ngroups)));
                        i += 1;
                        continue;
                    }
                    match ch(i + 2) {
                        Some(':') => {
                            stack.push((None, outer));
                            push(&mut out, i + 3, Tk::Open, t("Nhóm không bắt").to_string());
                            i += 3;
                        }
                        Some('=') | Some('!') => {
                            push(&mut out, i + 3, Tk::Bad, t("Lookahead không được hỗ trợ trong regex của Rust").to_string());
                            stack.push((None, outer));
                            i += 3;
                        }
                        Some('<') if matches!(ch(i + 3), Some('=') | Some('!')) => {
                            push(&mut out, i + 4, Tk::Bad, t("Lookbehind không được hỗ trợ trong regex của Rust").to_string());
                            stack.push((None, outer));
                            i += 4;
                        }
                        // Atomic, branch-reset and quoted-name groups of other engines: marked at the
                        // "(?>", so the groups inside and the closing ")" are still read as such.
                        Some('>') | Some('|') | Some('\'') => {
                            push(&mut out, i + 3, Tk::Bad, t("Cú pháp nhóm không hợp lệ").to_string());
                            stack.push((None, outer));
                            i += 3;
                        }
                        Some('<') | Some('P') => {
                            let k0 = if ch(i + 2) == Some('P') { i + 3 } else { i + 2 };
                            if ch(k0) != Some('<') {
                                push(&mut out, k0, Tk::Bad, t("Cú pháp nhóm không hợp lệ").to_string());
                                stack.push((None, outer));
                                i = k0;
                                continue;
                            }
                            let mut j = k0 + 1;
                            while j < n && cs[j].1 != '>' && cs[j].1 != ')' {
                                j += 1;
                            }
                            if ch(j) != Some('>') {
                                push(&mut out, j, Tk::Bad, t("Tên nhóm chưa đóng: thiếu “>”").to_string());
                                // The ")" that follows closes this group.
                                stack.push((None, outer));
                                i = j;
                                continue;
                            }
                            ngroups += 1;
                            stack.push((Some(ngroups), outer));
                            let name = &pat[at(k0 + 1)..at(j)];
                            push(&mut out, j + 1, Tk::Open, tf(format!("Nhóm bắt #{} tên “{}”", ngroups, name)));
                            i = j + 1;
                        }
                        _ => {
                            // Flags: (?i) sets them for the rest of the group, (?i:…) for its body.
                            let mut j = i + 2;
                            let (mut on, mut off, mut neg, mut bad) = (Vec::new(), Vec::new(), false, false);
                            while j < n && cs[j].1 != ')' && cs[j].1 != ':' {
                                let fc = cs[j].1;
                                if fc == '-' {
                                    neg = true;
                                } else if let Some(name) = flag_name(fc) {
                                    if neg { off.push(name) } else { on.push(name) }
                                    match fc {
                                        'x' => x = !neg,
                                        's' => s = !neg,
                                        'm' => m = !neg,
                                        'U' => swap = !neg,
                                        _ => {}
                                    }
                                } else {
                                    bad = true;
                                }
                                j += 1;
                            }
                            let close = ch(j);
                            if bad || close.is_none() || (on.is_empty() && off.is_empty()) {
                                push(&mut out, (j + 1).min(n), Tk::Bad, t("Cờ không hợp lệ").to_string());
                                if close != Some(')') {
                                    stack.push((None, outer));
                                }
                                i = (j + 1).min(n);
                                continue;
                            }
                            let mut parts = Vec::new();
                            if !on.is_empty() {
                                parts.push(format!("{} {}", t("bật"), on.join(", ")));
                            }
                            if !off.is_empty() {
                                parts.push(format!("{} {}", t("tắt"), off.join(", ")));
                            }
                            if close == Some(')') {
                                push(&mut out, j + 1, Tk::Flags, tf(format!("Cờ từ đây: {}", parts.join("; "))));
                            } else {
                                stack.push((None, outer));
                                push(&mut out, j + 1, Tk::Open, tf(format!("Nhóm không bắt, cờ: {}", parts.join("; "))));
                            }
                            i = j + 1;
                        }
                    }
                }
                ')' => {
                    match stack.pop() {
                        Some((g, flags)) => {
                            (x, s, m, swap) = flags;
                            let d = match g {
                                Some(k) => tf(format!("Kết thúc nhóm #{}", k)),
                                None => t("Kết thúc nhóm").to_string(),
                            };
                            out.push(Tok { start, end: at(i + 1), kind: Tk::Close, depth: stack.len(), desc: d });
                        }
                        None => push(&mut out, i + 1, Tk::Bad, t("Dấu “)” không có “(” tương ứng").to_string()),
                    }
                    i += 1;
                }
                '|' => {
                    push(&mut out, i + 1, Tk::Alt, t("Hoặc: khớp vế trước hoặc vế sau").to_string());
                    i += 1;
                }
                _ => {
                    match out.last_mut() {
                        Some(last) if last.kind == Tk::Literal && last.end == start && last.depth == depth => last.end = at(i + 1),
                        _ => push(&mut out, i + 1, Tk::Literal, String::new()),
                    }
                    i += 1;
                }
            }
        }
        for tk in out.iter_mut().filter(|t| t.kind == Tk::Literal) {
            let s = &pat[tk.start..tk.end];
            let shown: String = s.chars().map(show_char).collect();
            tk.desc = if s.chars().count() == 1 { tf(format!("Ký tự “{}”", shown)) } else { tf(format!("Chuỗi “{}”", shown)) };
        }
        out
    }

    /// `{n}`, `{n,}` or `{n,m}` at `i`: the index after it and the count's description.
    fn counted(cs: &[(usize, char)], i: usize) -> Option<(usize, String)> {
        let mut j = i + 1;
        // As the parser does: spaces around the numbers are fine.
        let skip = |j: &mut usize| {
            while cs.get(*j).is_some_and(|c| c.1.is_whitespace()) {
                *j += 1;
            }
        };
        let num = |j: &mut usize| {
            skip(j);
            let mut v = String::new();
            while *j < cs.len() && cs[*j].1.is_ascii_digit() {
                v.push(cs[*j].1);
                *j += 1;
            }
            skip(j);
            v
        };
        let a = num(&mut j);
        if a.is_empty() {
            return None;
        }
        let d = match cs.get(j).map(|c| c.1) {
            Some('}') => tf(format!("đúng {} lần", a)),
            Some(',') => {
                j += 1;
                let b = num(&mut j);
                if cs.get(j).map(|c| c.1) != Some('}') {
                    return None;
                }
                if b.is_empty() { tf(format!("ít nhất {} lần", a)) } else { tf(format!("từ {} đến {} lần", a, b)) }
            }
            _ => return None,
        };
        Some((j + 1, d))
    }

    /// An escape at `i` (the backslash): end index, kind and description.
    fn escape(cs: &[(usize, char)], i: usize, pat: &str) -> (usize, Tk, String) {
        let n = cs.len();
        let at = |k: usize| if k < n { cs[k].0 } else { pat.len() };
        let ch = |k: usize| cs.get(k).map(|c| c.1);
        let Some(c) = ch(i + 1) else {
            return (i + 1, Tk::Bad, t("Dấu “\\” ở cuối biểu thức").to_string());
        };
        let fixed = |kind: Tk, d: &'static str| (i + 2, kind, t(d).to_string());
        match c {
            'd' => fixed(Tk::Shorthand, "Một chữ số (0–9 và chữ số Unicode)"),
            'D' => fixed(Tk::Shorthand, "Một ký tự không phải chữ số"),
            'w' => fixed(Tk::Shorthand, "Một ký tự chữ: chữ cái, chữ số hoặc _"),
            'W' => fixed(Tk::Shorthand, "Một ký tự không phải ký tự chữ"),
            's' => fixed(Tk::Shorthand, "Một khoảng trắng (cách, tab, xuống dòng…)"),
            'S' => fixed(Tk::Shorthand, "Một ký tự không phải khoảng trắng"),
            'p' | 'P' => {
                let (j, name) = if ch(i + 2) == Some('{') {
                    let mut j = i + 3;
                    while j < n && cs[j].1 != '}' {
                        j += 1;
                    }
                    if j >= n {
                        return (n, Tk::Bad, t("Lớp Unicode chưa đóng: thiếu “}”").to_string());
                    }
                    (j + 1, pat[at(i + 3)..at(j)].to_string())
                } else if let Some(l) = ch(i + 2) {
                    (i + 3, l.to_string())
                } else {
                    return (i + 2, Tk::Bad, t("Thiếu tên lớp Unicode").to_string());
                };
                let d = if c == 'p' { tf(format!("Một ký tự thuộc lớp Unicode “{}”", name)) } else { tf(format!("Một ký tự không thuộc lớp Unicode “{}”", name)) };
                (j, Tk::Shorthand, d)
            }
            'b' => {
                if ch(i + 2) == Some('{') {
                    let mut j = i + 3;
                    while j < n && cs[j].1 != '}' {
                        j += 1;
                    }
                    let name = if j < n { &pat[at(i + 3)..at(j)] } else { "" };
                    let d = match name {
                        "start" => t("Ranh giới đầu từ"),
                        "end" => t("Ranh giới cuối từ"),
                        "start-half" => t("Nửa ranh giới đầu từ"),
                        "end-half" => t("Nửa ranh giới cuối từ"),
                        // \b{2} is a repeated word boundary: let the parser judge it.
                        _ => return (i + 2, Tk::Anchor, t("Ranh giới từ").to_string()),
                    };
                    return (j + 1, Tk::Anchor, d.to_string());
                }
                fixed(Tk::Anchor, "Ranh giới từ")
            }
            'B' => fixed(Tk::Anchor, "Không phải ranh giới từ"),
            'A' => fixed(Tk::Anchor, "Đầu văn bản (bất kể cờ m)"),
            'z' => fixed(Tk::Anchor, "Cuối văn bản (bất kể cờ m)"),
            '<' => fixed(Tk::Anchor, "Đầu từ"),
            '>' => fixed(Tk::Anchor, "Cuối từ"),
            'n' => fixed(Tk::Escape, "Ký tự xuống dòng (LF)"),
            'r' => fixed(Tk::Escape, "Ký tự về đầu dòng (CR)"),
            't' => fixed(Tk::Escape, "Ký tự tab"),
            'f' => fixed(Tk::Escape, "Ký tự sang trang (form feed)"),
            'v' => fixed(Tk::Escape, "Ký tự tab dọc"),
            'a' => fixed(Tk::Escape, "Ký tự chuông (BEL)"),
            'x' | 'u' | 'U' => {
                let (j, hex) = if ch(i + 2) == Some('{') {
                    let mut j = i + 3;
                    while j < n && cs[j].1 != '}' {
                        j += 1;
                    }
                    if j >= n {
                        return (n, Tk::Bad, t("Mã ký tự chưa đóng: thiếu “}”").to_string());
                    }
                    (j + 1, pat[at(i + 3)..at(j)].to_string())
                } else {
                    let want = match c { 'x' => 2, 'u' => 4, _ => 8 };
                    let mut j = i + 2;
                    while j < n && j < i + 2 + want && cs[j].1.is_ascii_hexdigit() {
                        j += 1;
                    }
                    (j, pat[at(i + 2)..at(j)].to_string())
                };
                match u32::from_str_radix(&hex, 16).ok().and_then(char::from_u32) {
                    Some(v) => (j, Tk::Escape, tf(format!("Ký tự mã U+{:04X} “{}”", v as u32, show_char(v)))),
                    None => (j, Tk::Bad, t("Mã ký tự hex không hợp lệ").to_string()),
                }
            }
            '1'..='9' => fixed(Tk::Bad, "Tham chiếu ngược (\\1) không được hỗ trợ"),
            c if c.is_ascii() && !c.is_ascii_alphanumeric() => (i + 2, Tk::Escape, tf(format!("Ký tự “{}” (đã thoát)", show_char(c)))),
            _ => fixed(Tk::Bad, "Chuỗi thoát không hợp lệ"),
        }
    }

    /// A bracketed class at `i`: end index, closed?, the items for the description, negated?
    fn class(cs: &[(usize, char)], i: usize, x: bool) -> (usize, bool, Vec<String>, bool) {
        class_at(cs, i, x, 0)
    }

    /// Nested classes deeper than this are not described (the `regex` parser refuses them too):
    /// a pasted run of thousands of "[" must not overflow the stack of the UI thread.
    const MAX_CLASS_DEPTH: usize = 64;

    /// The names `regex` knows between "[:" and ":]".
    const POSIX: &[&str] = &["alnum", "alpha", "ascii", "blank", "cntrl", "digit", "graph", "lower", "print", "punct", "space", "upper", "word", "xdigit"];

    fn class_at(cs: &[(usize, char)], i: usize, x: bool, depth: usize) -> (usize, bool, Vec<String>, bool) {
        let n = cs.len();
        if depth > MAX_CLASS_DEPTH {
            return (n, false, Vec::new(), false);
        }
        let ch = |k: usize| cs.get(k).map(|c| c.1);
        // With x on, spaces and comments are skipped inside a class too.
        let skip = |mut j: usize| {
            while x && j < n {
                if cs[j].1.is_whitespace() {
                    j += 1;
                } else if cs[j].1 == '#' {
                    while j < n && cs[j].1 != '\n' {
                        j += 1;
                    }
                } else {
                    break;
                }
            }
            j
        };
        let mut j = skip(i + 1);
        let neg = ch(j) == Some('^');
        if neg {
            j = skip(j + 1);
        }
        let mut items: Vec<String> = Vec::new();
        // Leading "-" are literals, and so is a "]" that comes first.
        while ch(j) == Some('-') {
            items.push("-".into());
            j = skip(j + 1);
        }
        if items.is_empty() && ch(j) == Some(']') {
            items.push("]".into());
            j += 1;
        }
        // One class member at j (a char or an escape): its text and the index after it.
        let member = |j: usize| -> (String, usize) {
            if ch(j) == Some('\\') {
                match ch(j + 1) {
                    Some(e @ ('d' | 'D' | 'w' | 'W' | 's' | 'S')) => (format!("\\{}", e), j + 2),
                    Some(e @ ('p' | 'P')) => {
                        let mut k = j + 2;
                        if ch(k) == Some('{') {
                            while k < n && cs[k].1 != '}' {
                                k += 1;
                            }
                        }
                        let s: String = cs[j..(k + 1).min(n)].iter().map(|c| c.1).collect();
                        let _ = e;
                        (s, (k + 1).min(n))
                    }
                    Some('n') => ("\\n".into(), j + 2),
                    Some('t') => ("\\t".into(), j + 2),
                    Some('r') => ("\\r".into(), j + 2),
                    Some(e @ ('f' | 'v' | 'a')) => (format!("\\{}", e), j + 2),
                    // \x41, \u0041, \x{41}: one character, shown as itself.
                    Some(e @ ('x' | 'u' | 'U')) => {
                        let (a, end, next) = if ch(j + 2) == Some('{') {
                            let mut k = j + 3;
                            while k < n && cs[k].1 != '}' {
                                k += 1;
                            }
                            (j + 3, k, (k + 1).min(n))
                        } else {
                            let want = match e { 'x' => 2, 'u' => 4, _ => 8 };
                            let mut k = j + 2;
                            while k < n && k < j + 2 + want && cs[k].1.is_ascii_hexdigit() {
                                k += 1;
                            }
                            (j + 2, k, k)
                        };
                        let hex: String = cs[a..end].iter().map(|c| c.1).collect();
                        let s = match u32::from_str_radix(&hex, 16).ok().and_then(char::from_u32) {
                            Some(v) if v.is_control() => format!("U+{:04X}", v as u32),
                            Some(v) => show_char(v),
                            None => cs[j..next].iter().map(|c| c.1).collect(),
                        };
                        (s, next)
                    }
                    Some(e) => (show_char(e), j + 2),
                    None => ("\\".into(), j + 1),
                }
            } else {
                (ch(j).map(show_char).unwrap_or_default(), j + 1)
            }
        };
        loop {
            j = skip(j);
            let Some(c) = ch(j) else { break };
            if c == ']' {
                return (j + 1, true, items, neg);
            }
            if c == '[' && ch(j + 1) == Some(':') {
                // POSIX class [:alpha:] / [:^alpha:]; with another name it is a nested class.
                let a = if ch(j + 2) == Some('^') { j + 3 } else { j + 2 };
                let mut k = a;
                while ch(k).is_some_and(|c| c.is_ascii_alphabetic()) {
                    k += 1;
                }
                let name: String = cs[a..k].iter().map(|c| c.1).collect();
                if POSIX.contains(&name.as_str()) && ch(k) == Some(':') && ch(k + 1) == Some(']') {
                    items.push(cs[j..k + 2].iter().map(|c| c.1).collect());
                    j = k + 2;
                    continue;
                }
            }
            if c == '[' {
                let (k, ok, sub, sneg) = class_at(cs, j, x, depth + 1);
                if !ok {
                    return (n, false, items, neg);
                }
                items.push(format!("[{}{}]", if sneg { "^" } else { "" }, sub.join(" ")));
                j = k;
                continue;
            }
            if (c == '&' || c == '-' || c == '~') && ch(j + 1) == Some(c) {
                items.push(match c { '&' => t("∩ (giao)"), '-' => t("∖ (trừ)"), _ => t("△ (hiệu đối xứng)") }.to_string());
                j += 2;
                continue;
            }
            let (a, k) = member(j);
            // "a-]" ends with a literal "-" and "a--" starts a difference: no range.
            let dash = skip(k);
            let to = skip(dash + 1);
            if ch(dash) == Some('-') && ch(to).is_some_and(|d| d != ']' && d != '-') {
                let (b, k2) = member(to);
                items.push(format!("{}–{}", a, b));
                j = k2;
            } else {
                items.push(a);
                j = k;
            }
        }
        (n, false, items, neg)
    }

    // ---------- library and cheat sheet ----------

    /// Common patterns: name, pattern, flags, sample text.
    pub const LIBRARY: &[(&str, &str, &str, &str)] = &[
        ("Email", r"(?<user>[\w.+-]+)@(?<domain>[\w-]+(?:\.[\w-]+)*\.[A-Za-z]{2,})", "", "lien.he@example.com, an.nguyen+test@mail.co.vn\nsai@, @thieu.com"),
        ("URL", r#"https?://(?<host>[\w.-]+)(?::(?<port>\d+))?(?<path>/[^\s"'<>]*)?"#, "", "Xem https://example.com/docs?q=1 và http://localhost:8080/api/v1 nhé."),
        ("IPv4", r"\b(?:(?:25[0-5]|2[0-4]\d|1\d\d|[1-9]?\d)\.){3}(?:25[0-5]|2[0-4]\d|1\d\d|[1-9]?\d)\b", "", "192.168.1.10, 10.0.0.255, 8.8.8.8\nSai: 256.1.1.1"),
        // Alternatives with the fewest groups before "::" come first: the leftmost-first match takes
        // the first one that fits, and a later one could stop short ("fe80::1ff:fe23").
        (
            "IPv6",
            r"(?:[0-9a-fA-F]{1,4}:){7}[0-9a-fA-F]{1,4}|[0-9a-fA-F]{1,4}:(?::[0-9a-fA-F]{1,4}){1,6}|(?:[0-9a-fA-F]{1,4}:){1,2}(?::[0-9a-fA-F]{1,4}){1,5}|(?:[0-9a-fA-F]{1,4}:){1,3}(?::[0-9a-fA-F]{1,4}){1,4}|(?:[0-9a-fA-F]{1,4}:){1,4}(?::[0-9a-fA-F]{1,4}){1,3}|(?:[0-9a-fA-F]{1,4}:){1,5}(?::[0-9a-fA-F]{1,4}){1,2}|(?:[0-9a-fA-F]{1,4}:){1,6}:[0-9a-fA-F]{1,4}|(?:[0-9a-fA-F]{1,4}:){1,7}:|:(?:(?::[0-9a-fA-F]{1,4}){1,7}|:)",
            "",
            "2001:0db8:85a3:0000:0000:8a2e:0370:7334\n2001:db8::1\nfe80::1ff:fe23:4567:890a\n::1",
        ),
        ("Ngày ISO (yyyy-mm-dd)", r"\b(?<y>\d{4})-(?<m>0[1-9]|1[0-2])-(?<d>0[1-9]|[12]\d|3[01])\b", "", "Bắt đầu 2026-12-12, kết thúc 2027-01-31. Sai: 2026-13-01"),
        ("Ngày (dd/mm/yyyy)", r"\b(?<d>0?[1-9]|[12]\d|3[01])/(?<m>0?[1-9]|1[0-2])/(?<y>\d{4})\b", "", "Hạn chót 12/12/2026, họp ngày 5/1/2027."),
        ("UUID", r"\b[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}\b", "i", "id: 3F2504E0-4F89-11D3-9A0C-0305E82C3301\nref=123e4567-e89b-12d3-a456-426614174000"),
        ("Số điện thoại Việt Nam", r"(?:\+84|\b0)(?<nha_mang>[35789])(?:[ .]?\d){8}\b", "", "Gọi 0912 345 678 hoặc +84987654321, máy bàn 0283 8221 234."),
        ("Mã màu hex", r"#(?:[0-9a-fA-F]{8}|[0-9a-fA-F]{6}|[0-9a-fA-F]{3,4})\b", "", "color: #1f2328; background: #FFF; border: #2f6fe480; sai: #12345"),
        ("Số (nguyên / thập phân)", r"[-+]?\b\d+(?:[.,]\d+)?\b", "", "Giá 1.250, giảm -15 còn 3,5 triệu; 42 sản phẩm."),
        ("Thẻ HTML", r"<(?<tag>[a-zA-Z][\w-]*)(?<attrs>[^>]*)>", "", "<div class=\"box\"><a href=\"/x\">link</a></div>"),
        ("Khoảng trắng thừa cuối dòng", r"[ \t]+$", "m", "dòng có dấu cách   \ndòng sạch\ntab\t\t"),
    ];

    /// What a cheat-sheet token gives when inserted over the selected text: the text and the char
    /// offset of the cursor in it. "\\D \\W \\S" style entries give their first form; "(…)" wraps
    /// the selection, or leaves the cursor between the parentheses when nothing is selected.
    pub fn insert_form(tok: &str, selected: &str) -> (String, usize) {
        let tok = tok.split(' ').next().unwrap_or(tok);
        match tok.split_once('…') {
            Some((a, b)) => {
                let cur = a.chars().count() + if selected.is_empty() { 0 } else { selected.chars().count() + b.chars().count() };
                (format!("{a}{selected}{b}"), cur)
            }
            None => (tok.to_string(), tok.chars().count()),
        }
    }

    /// Text on one line for a list row, at most `max` chars: line breaks as ¶ and tabs as → (both
    /// are in the monospace font; ↵ is not and drew as a box).
    pub fn one_line(s: &str, max: usize) -> String {
        s.chars().filter(|c| *c != '\r').take(max).map(|c| match c { '\n' => '¶', '\t' => '→', c => c }).collect()
    }

    /// The section of the cheat sheet whose tokens belong in the replacement, not in the pattern.
    pub const CHEAT_REPLACE: usize = 5;

    /// The cheat sheet: sections of (token, description).
    pub fn cheat_sheet() -> Vec<(&'static str, Vec<(&'static str, &'static str)>)> {
        // Tokens are not translated strings, but the sample name inside two of them is a word.
        let (named, named_ref) = if crate::i18n::english() { ("(?<name>…)", "${name}") } else { ("(?<tên>…)", "${tên}") };
        vec![
            (t("Ký tự"), vec![(".", t("bất kỳ ký tự nào (trừ \\n, trừ khi bật s)")), ("\\d", t("chữ số")), ("\\w", t("chữ cái, chữ số, _")), ("\\s", t("khoảng trắng")), ("\\D \\W \\S", t("phủ định của \\d \\w \\s")), ("\\p{L}", t("lớp Unicode (L: chữ cái)")), ("\\n \\t", t("xuống dòng, tab")), ("\\.", t("dấu chấm thật (thoát)"))]),
            (t("Lớp ký tự"), vec![("[abc]", t("a, b hoặc c")), ("[^abc]", t("không phải a, b, c")), ("[a-z]", t("từ a đến z")), ("[[:alpha:]]", t("lớp POSIX")), ("[\\w&&[^\\d]]", t("giao của hai lớp"))]),
            (t("Neo"), vec![("^", t("đầu văn bản / đầu dòng (m)")), ("$", t("cuối văn bản / cuối dòng (m)")), ("\\b", t("ranh giới từ")), ("\\B", t("không phải ranh giới từ")), ("\\A \\z", t("đầu / cuối văn bản"))]),
            (t("Nhóm"), vec![("(…)", t("nhóm bắt, đánh số từ 1")), (named, t("nhóm bắt có tên")), ("(?:…)", t("nhóm không bắt")), ("a|b", t("a hoặc b")), ("(?i)", t("bật cờ từ đây"))]),
            (t("Lượng từ"), vec![("*", t("0 lần trở lên")), ("+", t("1 lần trở lên")), ("?", t("0 hoặc 1 lần")), ("{3}", t("đúng 3 lần")), ("{2,5}", t("từ 2 đến 5 lần")), ("{2,}", t("ít nhất 2 lần")), ("*?", t("lười: càng ít càng tốt"))]),
            (t("Thay thế"), vec![("$1", t("nội dung nhóm 1")), (named_ref, t("nội dung nhóm có tên")), ("${1}a", t("nhóm 1 rồi chữ a")), ("$0", t("toàn bộ kết quả khớp")), ("$$", t("dấu $"))]),
        ]
    }

    // ---------- line by line ----------

    /// The pattern wrapped to match a whole line only. In x mode a newline ends a trailing
    /// `# comment` before the closing parenthesis. x turned on inside the pattern (`(?x)`) is
    /// not known up front: a trailing comment then swallows the closing `)` so the plain form
    /// never builds, and the form with the newline is tried (the newline is ignored there, as x
    /// is on at the end of the pattern).
    pub fn build_whole(pat: &str, f: Flags) -> Result<Regex, PatError> {
        let plain = build(&format!("\\A(?:{}{})\\z", pat, if f.x { "\n" } else { "" }), f);
        match plain {
            Err(e) if !f.x => build(&format!("\\A(?:{}\n)\\z", pat), f).map_err(|_| e),
            r => r,
        }
    }

    /// Tests every line of the text on its own (a final "\r" is not part of the line; the empty
    /// piece after a final "\n" is not a line). The first `keep` lines as (start byte, end byte,
    /// matched), the number of lines that match and the number of lines.
    pub fn line_results(re: &Regex, text: &str, keep: usize) -> (Vec<(usize, usize, bool)>, usize, usize) {
        line_results_stop(re, text, keep, &|| false).unwrap_or_default()
    }

    /// [`line_results`] that gives up (None) when `stop` says the result is no longer wanted.
    pub fn line_results_stop(re: &Regex, text: &str, keep: usize, stop: &dyn Fn() -> bool) -> Option<(Vec<(usize, usize, bool)>, usize, usize)> {
        let mut v = Vec::new();
        let (mut hits, mut n) = (0, 0);
        let mut start = 0;
        for piece in text.split('\n') {
            let a = start;
            start += piece.len() + 1;
            if a == text.len() && text.ends_with('\n') {
                break;
            }
            let line = piece.strip_suffix('\r').unwrap_or(piece);
            let ok = re.is_match(line);
            if ok {
                hits += 1;
            }
            if v.len() < keep {
                v.push((a, a + line.len(), ok));
            }
            n += 1;
            if n % (STOP_EVERY * 4) == 0 && stop() {
                return None;
            }
        }
        Some((v, hits, n))
    }

    // ---------- code in other languages ----------

    #[derive(Clone, Copy, PartialEq, Eq, Debug)]
    pub enum CodeLang {
        Js,
        Python,
        Go,
        Java,
        CSharp,
        Php,
    }

    pub const CODE_LANGS: &[(CodeLang, &str)] = &[(CodeLang::Js, "JavaScript"), (CodeLang::Python, "Python"), (CodeLang::Go, "Go"), (CodeLang::Java, "Java"), (CodeLang::CSharp, "C#"), (CodeLang::Php, "PHP")];

    /// Walks the pattern outside escapes and character classes, calling `f` with each char and
    /// whether it is "free" (not escaped, not in a class); escapes come through as a pair.
    /// With `x` a comment is one piece, not free: a "[" in it opens no class.
    fn walk(pat: &str, x: bool, mut f: impl FnMut(&mut String, &str, bool)) -> String {
        let mut out = String::with_capacity(pat.len() + 8);
        let cs: Vec<(usize, char)> = pat.char_indices().collect();
        let mut i = 0;
        let mut depth = 0usize;
        while i < cs.len() {
            let (b, c) = cs[i];
            let end = |k: usize| cs.get(k).map_or(pat.len(), |x| x.0);
            if c == '\\' {
                let e = end(i + 2);
                f(&mut out, &pat[b..e], false);
                i += 2;
                continue;
            }
            if x && c == '#' {
                while i < cs.len() && cs[i].1 != '\n' {
                    f(&mut out, &pat[cs[i].0..end(i + 1)], false);
                    i += 1;
                }
                continue;
            }
            if c == '[' {
                // A "]" right after "[" or "[^" is a literal.
                let mut j = i + 1;
                if cs.get(j).is_some_and(|x| x.1 == '^') {
                    j += 1;
                }
                if cs.get(j).is_some_and(|x| x.1 == ']') {
                    j += 1;
                }
                depth += 1;
                f(&mut out, &pat[b..end(j)], false);
                i = j;
                continue;
            }
            if c == ']' && depth > 0 {
                depth -= 1;
                f(&mut out, "]", false);
                i += 1;
                continue;
            }
            f(&mut out, &pat[b..end(i + 1)], depth == 0);
            i += 1;
        }
        out
    }

    /// `(?<name>` as `(?P<name>` (Python, Go); escapes and classes stay as they are.
    pub fn p_names(pat: &str) -> String {
        names_as(pat, false, true)
    }

    /// Named groups written as `(?P<name>` (`p`) or as `(?<name>`: `regex` reads both, Python
    /// only the first, JavaScript, Java and C# only the second.
    pub fn names_as(pat: &str, x: bool, p: bool) -> String {
        let mut pending = 0u8; // 1 after a free "(", 2 after "(?"
        walk(pat, x, |out, s, free| {
            if free && s == "<" && pending == 2 && p {
                out.push_str("P<");
            } else if free && s == "P" && pending == 2 && !p {
                // Only "<" can follow.
            } else {
                out.push_str(s);
            }
            pending = match (free, s, pending) {
                (true, "(", _) => 1,
                (true, "?", 1) => 2,
                _ => 0,
            };
        })
    }

    /// For a /…/ literal: free "/" escaped, raw newlines as \n.
    pub fn slashed(pat: &str) -> String {
        walk(pat, false, |out, s, _| match s {
            "/" => out.push_str("\\/"),
            "\n" | "\\\n" => out.push_str("\\n"),
            "\r" => out.push_str("\\r"),
            _ => out.push_str(s),
        })
    }

    /// A double-quoted literal with C-like escapes (Java, Go fallback).
    fn c_quoted(s: &str) -> String {
        let mut out = String::from("\"");
        for c in s.chars() {
            match c {
                '\\' => out.push_str("\\\\"),
                '"' => out.push_str("\\\""),
                '\n' => out.push_str("\\n"),
                '\r' => out.push_str("\\r"),
                '\t' => out.push_str("\\t"),
                _ => out.push(c),
            }
        }
        out.push('"');
        out
    }

    /// A Python raw string when one can hold the text, else a plain one.
    fn py_quoted(s: &str) -> String {
        let trailing = s.chars().rev().take_while(|c| *c == '\\').count();
        let raw_ok = trailing % 2 == 0 && !s.contains(['\n', '\r']);
        if raw_ok && !s.contains('"') {
            format!("r\"{}\"", s)
        } else if raw_ok && !s.contains('\'') {
            format!("r'{}'", s)
        } else {
            c_quoted(s)
        }
    }

    /// The flags a language cannot take, as letters.
    fn missing(f: Flags, ok: &str) -> String {
        f.letters().chars().filter(|c| !ok.contains(*c)).collect()
    }

    /// A short find-all snippet for the pattern in another language. The `regex` syntax is close
    /// to theirs but not the same (e.g. `\z`, Unicode classes), so a note says so when a flag has
    /// no equivalent there.
    pub fn code_snippet(lang: CodeLang, pat: &str, f: Flags) -> String {
        let named = names_as(pat, f.x, matches!(lang, CodeLang::Python | CodeLang::Go));
        let pat = named.as_str();
        let (comment, ok) = match lang {
            CodeLang::Python => ("#", "imsx"),
            CodeLang::Go => ("//", "imsU"),
            CodeLang::Js => ("//", "ims"),
            CodeLang::Java | CodeLang::CSharp => ("//", "imsx"),
            CodeLang::Php => ("//", "imsxU"),
        };
        let miss = missing(f, ok);
        let name = CODE_LANGS.iter().find(|x| x.0 == lang).map_or("", |x| x.1);
        let note = if miss.is_empty() { String::new() } else { format!("{} {}\n", comment, tf(format!("Lưu ý: {} không có cờ {}", name, miss))) };
        let body = match lang {
            CodeLang::Js => {
                let mut fl = String::from("g");
                fl.extend(f.letters().chars().filter(|c| "ims".contains(*c)));
                if pat.contains("\\p") || pat.contains("\\P") {
                    fl.push('u');
                }
                format!("const re = /{}/{};\nfor (const m of text.matchAll(re)) {{\n  console.log(m[0], m.index, m.groups);\n}}", slashed(pat), fl)
            }
            CodeLang::Python => {
                let fl: Vec<&str> = [(f.i, "re.IGNORECASE"), (f.m, "re.MULTILINE"), (f.s, "re.DOTALL"), (f.x, "re.VERBOSE")].iter().filter(|x| x.0).map(|x| x.1).collect();
                let args = if fl.is_empty() { String::new() } else { format!(", {}", fl.join(" | ")) };
                format!("import re\n\npattern = re.compile({}{})\nfor m in pattern.finditer(text):\n    print(m.group(0), m.start(), m.groupdict())", py_quoted(pat), args)
            }
            CodeLang::Go => {
                let inline: String = f.letters().chars().filter(|c| "imsU".contains(*c)).collect();
                let full = format!("{}{}", if inline.is_empty() { String::new() } else { format!("(?{})", inline) }, pat);
                let lit = if full.contains(['`', '\r']) { c_quoted(&full) } else { format!("`{}`", full) };
                format!("re := regexp.MustCompile({})\nfor _, m := range re.FindAllStringSubmatch(text, -1) {{\n\tfmt.Println(m)\n}}", lit)
            }
            CodeLang::Java => {
                let mut fl: Vec<&str> = [(f.i, "Pattern.CASE_INSENSITIVE"), (f.i, "Pattern.UNICODE_CASE"), (f.m, "Pattern.MULTILINE"), (f.s, "Pattern.DOTALL"), (f.x, "Pattern.COMMENTS")].iter().filter(|x| x.0).map(|x| x.1).collect();
                fl.dedup();
                let args = if fl.is_empty() { String::new() } else { format!(", {}", fl.join(" | ")) };
                format!("Pattern p = Pattern.compile({}{});\nMatcher m = p.matcher(text);\nwhile (m.find()) {{\n    System.out.println(m.group() + \" @\" + m.start());\n}}", c_quoted(pat), args)
            }
            CodeLang::CSharp => {
                let fl: Vec<&str> = [(f.i, "RegexOptions.IgnoreCase"), (f.m, "RegexOptions.Multiline"), (f.s, "RegexOptions.Singleline"), (f.x, "RegexOptions.IgnorePatternWhitespace")].iter().filter(|x| x.0).map(|x| x.1).collect();
                let args = if fl.is_empty() { String::new() } else { format!(", {}", fl.join(" | ")) };
                format!("var re = new Regex(@\"{}\"{});\nforeach (Match m in re.Matches(text))\n{{\n    Console.WriteLine($\"{{m.Value}} @{{m.Index}}\");\n}}", pat.replace('"', "\"\""), args)
            }
            CodeLang::Php => {
                let mut fl: String = f.letters().chars().filter(|c| "imsxU".contains(*c)).collect();
                fl.push('u');
                // Line breaks stay as they are: as \n they would, with x, be matched instead of
                // ignored, and a comment would never end.
                let body = walk(pat, false, |out, s, _| out.push_str(if s == "/" { "\\/" } else { s }));
                let lit = format!("/{}/{}", body, fl).replace('\\', "\\\\").replace('\'', "\\'");
                format!("preg_match_all('{}', $text, $matches, PREG_SET_ORDER);\nprint_r($matches);", lit)
            }
        };
        format!("{}{}\n", note, body)
    }

    // ---------- saved patterns ----------

    /// A pattern the user kept (native-tb-regex.json).
    #[derive(Clone, Debug, PartialEq, Default, serde::Serialize, serde::Deserialize)]
    #[serde(default)]
    pub struct SavedPat {
        pub name: String,
        pub pattern: String,
        pub flags: String,
        pub tpl: String,
        /// The unit tests kept with the pattern, and whether they match the whole input.
        pub tests: Vec<Case>,
        pub tests_whole: bool,
        /// The test text (its start, see [`sample_of`]).
        pub text: String,
    }

    /// The most bytes of test text kept with a saved pattern.
    pub const MAX_SAMPLE: usize = 20 << 10;

    /// The part of a test text kept with a saved pattern: its first `MAX_SAMPLE` bytes, cut
    /// between characters; nothing when it is blank.
    pub fn sample_of(text: &str) -> String {
        if text.trim().is_empty() {
            return String::new();
        }
        let mut e = text.len().min(MAX_SAMPLE);
        while !text.is_char_boundary(e) {
            e -= 1;
        }
        text[..e].to_string()
    }

    #[derive(Clone, Debug, PartialEq, Default, serde::Serialize, serde::Deserialize)]
    #[serde(default)]
    pub struct SavedFile {
        pub patterns: Vec<SavedPat>,
        pub whole_line: bool,
        /// Patterns tried lately (pattern and flags only), newest first.
        pub recent: Vec<SavedPat>,
    }

    /// The most patterns kept.
    pub const MAX_SAVED: usize = 200;
    /// The most recent patterns kept.
    pub const MAX_RECENT: usize = 15;

    /// Puts a pattern at the top of the recent list (an equal one, same flags, moves up; the
    /// list is cut at `MAX_RECENT`). Returns false when nothing changed (empty, or already first).
    pub fn push_recent(list: &mut Vec<SavedPat>, pattern: &str, flags: &str) -> bool {
        if pattern.is_empty() || list.first().is_some_and(|x| x.pattern == pattern && x.flags == flags) {
            return false;
        }
        list.retain(|x| !(x.pattern == pattern && x.flags == flags));
        list.insert(0, SavedPat { name: String::new(), pattern: pattern.to_string(), flags: flags.to_string(), ..Default::default() });
        list.truncate(MAX_RECENT);
        true
    }

    /// Text to insert into a pattern so it matches itself literally: the `regex` metacharacters
    /// escaped, line breaks and tabs written as \n, \r, \t (the pattern field is one line), and
    /// with `x` on the other whitespace escaped too (x would ignore it).
    pub fn escape_literal(s: &str, x: bool) -> String {
        let mut out = String::with_capacity(s.len() + 8);
        for c in regex::escape(s).chars() {
            match c {
                '\n' => out.push_str("\\n"),
                '\r' => out.push_str("\\r"),
                '\t' => out.push_str("\\t"),
                ' ' if x => out.push_str("\\ "),
                c if x && c.is_whitespace() => out.push_str(&format!("\\x{{{:X}}}", c as u32)),
                c => out.push(c),
            }
        }
        out
    }

    /// A default name for a pattern: its first 40 chars on one line.
    pub fn default_name(pat: &str) -> String {
        let one: String = pat.split_whitespace().collect::<Vec<_>>().join(" ");
        if one.chars().count() > 40 {
            format!("{}…", one.chars().take(40).collect::<String>())
        } else {
            one
        }
    }

    /// Adds a pattern at the top; one with the same name (case-insensitive) is replaced. The list
    /// is cut at `MAX_SAVED`. Returns true when it replaced one.
    pub fn upsert(list: &mut Vec<SavedPat>, mut p: SavedPat) -> bool {
        p.name = p.name.trim().to_string();
        if p.name.is_empty() {
            p.name = default_name(&p.pattern);
        }
        let old = list.iter().position(|x| x.name.to_lowercase() == p.name.to_lowercase());
        if let Some(i) = old {
            list.remove(i);
        }
        list.insert(0, p);
        list.truncate(MAX_SAVED);
        old.is_some()
    }

    pub fn saved_from_json(text: &str) -> SavedFile {
        tidy_saved(serde_json::from_str(text.trim_start_matches('\u{feff}')).unwrap_or_default())
    }

    /// Drops empty patterns and keeps the lists within their limits (a hand-edited file).
    pub fn tidy_saved(mut s: SavedFile) -> SavedFile {
        s.patterns.retain(|p| !p.pattern.is_empty());
        s.patterns.truncate(MAX_SAVED);
        s.recent.retain(|p| !p.pattern.is_empty());
        s.recent.truncate(MAX_RECENT);
        for p in &mut s.patterns {
            p.tests.truncate(MAX_CASES);
        }
        s
    }

    /// What loading a pattern replaces, kept so that it can be undone.
    #[derive(Clone, Debug, PartialEq, Default)]
    pub struct Setup {
        pub pattern: String,
        pub flags: Flags,
        pub tpl: String,
        pub cases: Vec<Case>,
        pub cases_whole: bool,
        pub name: String,
        /// The test text the load filled in, and the (blank) text before it.
        pub text: Option<(String, String)>,
    }

    impl Setup {
        /// Going back to this from `now` brings something back: it held something, and it differs.
        pub fn worth_undo(&self, now: &Setup) -> bool {
            let held = !(self.pattern.is_empty() && self.tpl.is_empty() && self.cases.is_empty());
            held && (&self.pattern, self.flags, &self.tpl, &self.cases, self.cases_whole) != (&now.pattern, now.flags, &now.tpl, &now.cases, now.cases_whole)
        }

        /// Puts back the text from before the load, unless it was edited since. Gives the pair
        /// that reverses this.
        pub fn restore_text(&self, text: &mut String) -> Option<(String, String)> {
            let (put, before) = self.text.as_ref().filter(|x| x.0 == *text)?;
            *text = before.clone();
            Some((before.clone(), put.clone()))
        }
    }

    /// What is kept of the page between runs of the app: the pattern, its flags, the replacement
    /// and the open mode. Never the test text, nor the tests, which can be made from its lines:
    /// people paste logs with tokens in them. See [`Session::clean`].
    #[derive(Clone, Debug, PartialEq, Default, serde::Serialize, serde::Deserialize)]
    #[serde(default)]
    pub struct Session {
        /// Only its pattern, flags and template are used.
        pub work: SavedPat,
        /// "replace", "split" or "" (match).
        pub mode: String,
        /// Replace lists the template per match.
        pub list: bool,
        /// The share of the test text beside and above the lists; 0 = the usual one.
        pub split: f32,
        pub split_v: f32,
    }

    impl Session {
        /// Without the test text and the tests. Without the name too: saving under it again would
        /// replace the saved pattern's own tests and text with nothing.
        pub fn clean(self) -> Self {
            let SavedPat { pattern, flags, tpl, .. } = self.work;
            Self { work: SavedPat { pattern, flags, tpl, ..Default::default() }, ..self }
        }
    }

    // ---------- unit tests (input → should match or not) ----------

    /// One unit test of a pattern: an input and whether the pattern should match it.
    #[derive(Clone, Debug, PartialEq, Default, serde::Serialize, serde::Deserialize)]
    #[serde(default)]
    pub struct Case {
        pub input: String,
        pub expect: bool,
    }

    /// The most tests kept with one pattern.
    pub const MAX_CASES: usize = 500;

    /// Whether each input matches: anywhere in it, or (with `whole`) the input as a whole.
    pub fn run_cases(pat: &str, f: Flags, whole: bool, cases: &[Case]) -> Result<Vec<bool>, String> {
        let re = if whole { build_whole(pat, f) } else { build(pat, f) }.map_err(|e| e.msg)?;
        Ok(cases.iter().map(|c| re.is_match(&c.input)).collect())
    }

    /// Tests made from the lines of a text (no empty lines, no repeats, at most `MAX_CASES` in
    /// all), each expecting what the pattern does now: a snapshot that keeps later edits honest.
    pub fn cases_from_lines(pat: &str, f: Flags, whole: bool, text: &str, have: &[Case]) -> Result<Vec<Case>, String> {
        let re = if whole { build_whole(pat, f) } else { build(pat, f) }.map_err(|e| e.msg)?;
        let mut seen: std::collections::HashSet<&str> = have.iter().map(|c| c.input.as_str()).collect();
        let mut out = Vec::new();
        for line in text.lines() {
            let line = line.strip_suffix('\r').unwrap_or(line);
            if line.is_empty() || !seen.insert(line) {
                continue;
            }
            if have.len() + out.len() >= MAX_CASES {
                break;
            }
            out.push(Case { input: line.to_string(), expect: re.is_match(line) });
        }
        Ok(out)
    }

    // ---------- group tree ----------

    /// A group of the pattern as a tree node: its capture number (None for a non-capturing or
    /// look-around group), name, byte span (both parentheses included; to the pattern's end
    /// when unclosed), depth and the number of "|" directly inside it.
    #[derive(Clone, Debug, PartialEq)]
    pub struct GroupNode {
        pub index: Option<usize>,
        pub name: Option<String>,
        pub start: usize,
        pub end: usize,
        pub depth: usize,
        pub alts: usize,
    }

    /// The groups of a pattern in the order of their opening parenthesis (pre-order), from the
    /// explainer's tokens. The first node, depth 0, stands for the whole pattern ($0).
    pub fn group_tree(pat: &str, toks: &[Tok]) -> Vec<GroupNode> {
        let mut out = vec![GroupNode { index: Some(0), name: None, start: 0, end: pat.len(), depth: 0, alts: 0 }];
        let mut stack: Vec<usize> = vec![0];
        let mut n = 0usize;
        for tk in toks {
            let src = pat.get(tk.start..tk.end).unwrap_or("");
            // As in `explain`: a rejected "(?…" still opens a group, unless it holds its own ")".
            let bad_open = tk.kind == Tk::Bad && src.starts_with("(?") && !src.ends_with(')');
            if tk.kind == Tk::Open || bad_open {
                let (index, name) = if !src.starts_with("(?") {
                    n += 1;
                    (Some(n), None)
                } else if let Some(rest) = src.strip_prefix("(?<").or_else(|| src.strip_prefix("(?P<")).filter(|r| r.ends_with('>')) {
                    n += 1;
                    (Some(n), Some(rest.trim_end_matches('>').to_string()))
                } else {
                    (None, None)
                };
                out.push(GroupNode { index, name, start: tk.start, end: pat.len(), depth: stack.len(), alts: 0 });
                stack.push(out.len() - 1);
            } else if tk.kind == Tk::Close {
                if stack.len() > 1 {
                    let k = stack.pop().unwrap_or(0);
                    out[k].end = tk.end;
                }
            } else if tk.kind == Tk::Alt {
                if let Some(&k) = stack.last() {
                    out[k].alts += 1;
                }
            }
        }
        out
    }

    /// The template references of the groups, for inserting into a replacement: "$0", then
    /// "${name}" or "${n}" (braced, so a letter or digit after it is not read as part of it).
    pub fn group_refs(names: &[Option<String>]) -> Vec<String> {
        let mut v = vec!["$0".to_string()];
        for (k, n) in names.iter().enumerate() {
            v.push(match n {
                Some(n) => format!("${{{}}}", n),
                None => format!("${{{}}}", k + 1),
            });
        }
        v
    }
}

// ---------- the page ----------

#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
enum Mode {
    #[default]
    Match,
    Replace,
    Split,
}

#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
enum Side {
    #[default]
    Matches,
    Lines,
    Tests,
    Explain,
}

/// Which lines the line-by-line list shows.
#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
enum LineShow {
    #[default]
    All,
    Match,
    NoMatch,
}

/// Lines kept for the line-by-line list.
const MAX_LINES: usize = 20_000;

/// The most of a file read into the test text: the editor lays all of it out on the UI thread.
const MAX_OPEN: usize = 1 << 20;

/// Tokens (or groups) drawn in the Explain tab; that list is not virtualised.
const MAX_EXPLAIN: usize = 1_500;

struct Job {
    gen: u64,
    /// The newest inputs' number: a job whose `gen` is older stops early.
    latest: Arc<AtomicU64>,
    pat: String,
    flags: Flags,
    text: String,
    tpl: String,
    mode: Mode,
    /// Replace mode lists the expanded template per match instead of replacing in the text.
    list: bool,
    /// Test line by line: None = no, Some(whole line).
    lines: Option<bool>,
}

/// What the worker found for one set of inputs.
struct Found {
    names: Vec<Option<String>>,
    hits: Vec<Hit>,
    total: usize,
    capped: bool,
    replaced: Option<Arc<Replaced>>,
    pieces: Option<Arc<(Vec<String>, usize)>>,
    /// Line by line: (whole line, lines kept, lines that match, lines), or why the whole-line
    /// form of the pattern does not build.
    lines: Option<Result<LineRes, String>>,
    /// Nothing matched: the flags that would change that.
    hints: Vec<char>,
}

/// Line-by-line results: (whole line, lines kept, lines that match, lines).
type LineRes = (bool, Arc<Vec<(usize, usize, bool)>>, usize, usize);

/// The Replace preview: the output, the spans of the inserted texts, the number of replacements
/// and whether the output was cut at `MAX_OUT`.
type Replaced = (String, Vec<(usize, usize)>, usize, bool);

/// The Replace panel shows at most this many bytes of the output (laying out more would freeze
/// the window); copying and applying use all of it.
const SHOW_OUT: usize = 2 << 20;

struct Done {
    gen: u64,
    ms: f64,
    res: Result<Found, PatError>,
}

/// Runs one job; None when newer inputs came while it ran (its result would be thrown away).
fn work(j: Job) -> Option<Done> {
    let t0 = std::time::Instant::now();
    let (gen, latest) = (j.gen, j.latest.clone());
    let stop = move || latest.load(Ordering::Relaxed) != gen;
    let res = match build(&j.pat, j.flags) {
        Err(e) => Err(e),
        Ok(re) => {
            let names = re.capture_names().skip(1).map(|n| n.map(str::to_string)).collect();
            let (hits, total, capped) = find_all_stop(&re, &j.text, MAX_KEEP, MAX_COUNT, &stop)?;
            let replaced = match j.mode {
                Mode::Replace if j.list => Some(Arc::new(list_capped(&re, &j.text, &j.tpl, MAX_KEEP, MAX_OUT, &stop)?)),
                Mode::Replace => Some(Arc::new(replace_capped(&re, &j.text, &j.tpl, MAX_KEEP, MAX_OUT, &stop)?)),
                _ => None,
            };
            let pieces = match j.mode {
                Mode::Split => Some(Arc::new(split_stop(&re, &j.text, MAX_KEEP, &stop)?)),
                _ => None,
            };
            let lines = match j.lines {
                None => None,
                Some(whole) => Some(match if whole { build_whole(&j.pat, j.flags).map_err(|e| e.msg) } else { Ok(re.clone()) } {
                    Err(m) => Err(m),
                    Ok(r) => {
                        let (v, hit, n) = line_results_stop(&r, &j.text, MAX_LINES, &stop)?;
                        Ok((whole, Arc::new(v), hit, n))
                    }
                }),
            };
            let hints = if total == 0 && !j.text.is_empty() { flag_hints(&j.pat, j.flags, &j.text, &stop)? } else { Vec::new() };
            Ok(Found { names, hits, total, capped, replaced, pieces, lines, hints })
        }
    };
    Some(Done { gen: j.gen, ms: t0.elapsed().as_secs_f64() * 1000.0, res })
}

/// Runs a job, turning a panic into an error shown in place of the results (otherwise the page
/// would wait for them forever).
fn work_guarded(j: Job) -> Option<Done> {
    let gen = j.gen;
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| work(j))) {
        Ok(d) => d,
        Err(_) => Some(Done { gen, ms: 0.0, res: Err(PatError { span: None, line: 0, col: 0, msg: t("Lỗi nội bộ khi chạy mẫu này").to_string() }) }),
    }
}

/// A list row in the match panel: a match, or one of its groups.
#[derive(Clone, Copy)]
enum Row {
    Hit(usize),
    Group(usize, usize),
}

pub struct State {
    pattern: String,
    flags: Flags,
    text: String,
    tpl: String,
    mode: Mode,
    side: Side,
    // worker
    gen: u64,
    /// `gen` shared with the worker, so a search for older inputs stops early.
    latest: Arc<AtomicU64>,
    dirty_at: Option<f64>,
    /// A search is running on the worker thread.
    in_flight: Arc<AtomicBool>,
    tx: Option<mpsc::Sender<Done>>,
    rx: Option<mpsc::Receiver<Done>>,
    done: Option<Done>,
    rows: Vec<Row>,
    // explainer, cached by (pattern, flags)
    toks: Vec<Tok>,
    toks_key: Option<(String, Flags)>,
    // selection
    sel: Option<usize>,
    /// Scroll the text to the selected match / the list to it (set when the selection moves).
    reveal_text: bool,
    reveal_list: bool,
    hover_tok: Option<usize>,
    // saved patterns and the line-by-line options (native-tb-regex.json)
    saved: SavedFile,
    save_name: String,
    line_show: LineShow,
    // unit tests of the pattern (kept with a saved pattern)
    cases: Vec<Case>,
    cases_whole: bool,
    /// Bumped when the tests change; results are cached by (gen, cases_ver).
    cases_ver: u64,
    case_res: Option<((u64, u64), Result<Vec<bool>, String>)>,
    /// The Explain tab shows the group tree instead of the token list.
    explain_tree: bool,
    /// The match list shows only the matches, without a row per capture group.
    hide_groups: bool,
    /// (version, characters, lines) of the test text.
    counts: (u64, usize, usize),
    /// The test text before it was cleared or replaced (one step of undo).
    /// (with whether it came from a file).
    text_undo: Option<(String, bool)>,
    /// The test text was opened from a file: it is then not kept with a saved pattern either.
    text_file: bool,
    /// The coloured layouts of the test text and of the Replace output, kept while nothing they
    /// show changes: ((results version, selection, dark), wrap width, layout).
    /// The jobs, not the finished galleys: those point into the glyph atlas, which is rebuilt when
    /// a font is added (the terminal does), and then drew wrong glyphs.
    text_job: Option<(TextKey, f32, LayoutJob)>,
    rep_job: Option<((u64, bool), f32, LayoutJob)>,
    /// The unit tests running on a worker: for which (version, tests version).
    case_job: Option<((u64, u64), mpsc::Receiver<Result<Vec<bool>, String>>)>,
    /// Replace mode shows only the expanded template per match (one per line).
    list_out: bool,
    /// Narrow window: the Replace / Split output is the open tab of the lower panel.
    out_tab: bool,
    /// The saved pattern deleted last and where it was, for one step of undo.
    saved_gone: Option<(usize, SavedPat)>,
    /// The pattern field lost focus: the pattern goes into the recent list once the worker says
    /// it builds (building it on the UI thread could take long for a huge pattern).
    remember_pending: bool,
    /// When the running (or last) search started.
    started: f64,
    /// The user stopped the search for the current inputs.
    stopped: bool,
    /// Searches for older inputs that did not stop in time and were left behind.
    old_flights: Vec<Arc<AtomicBool>>,
    /// A char range of the test text to select and scroll to (a line clicked in the list).
    reveal_span: Option<(usize, usize)>,
    /// Screenshot runs: the toolbar popup to show open.
    demo_popup: Option<&'static str>,
    /// The page as last kept in the session file, and the inputs (their number, the tests' one,
    /// the mode) seen since when: it is written once they have been still for a moment.
    session: Session,
    split: f32,
    split_v: f32,
    session_seen: ((u64, u64, Mode, bool), f64, bool),
    /// What the last loaded pattern replaced: the status line offers to bring it back.
    load_undo: Option<Setup>,
}

/// A search for older inputs that still runs after this many seconds no longer holds back the
/// next one: `regex` cannot be interrupted inside a single match attempt.
const STUCK_AFTER: f64 = 2.0;
/// The most searches left behind at a time.
const MAX_LEFT: usize = 2;
/// A search shorter than this shows no spinner: it blinked with every key typed.
const SLOW_AFTER: f64 = 0.3;

type TextKey = (u64, Option<usize>, bool);

/// Marks the worker busy while alive: dropping it (also when the job panics) frees the worker.
struct Busy(Arc<AtomicBool>);

impl Drop for Busy {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

fn saved_path() -> std::path::PathBuf {
    devsuite_server::default_data_dir().join("native-tb-regex.json")
}

// Settings are read with `theme::load_or_keep`: a file that cannot be read or parsed is kept (a
// `.bad-<ms>` copy is made of a broken one), is never written in this run, and its problem is
// shown once as a toast.
static LOAD_PROBLEMS: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

/// Loads `path` with [`crate::theme::load_or_keep`]; `keep` is set while the file must not be
/// written. No copy is made in tests or screenshot runs.
fn load_kept<T: serde::de::DeserializeOwned + Default>(path: &std::path::Path, keep: &std::sync::atomic::AtomicBool) -> T {
    // A test starts empty, not from the user's patterns.
    if cfg!(test) {
        return T::default();
    }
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

/// Set while the saved-patterns file could not be read or parsed: it is not written in this run.
static KEEP_SAVED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn load_saved() -> SavedFile {
    tidy_saved(load_kept(&saved_path(), &KEEP_SAVED))
}

/// Writes the saved patterns on a worker thread (atomically); never in a screenshot run, nor
/// over a file that could not be read.
fn store_saved(s: &SavedFile) {
    if std::env::var_os("DEVSUITE_NATIVE_SHOT").is_some() || KEEP_SAVED.load(Ordering::Relaxed) {
        return;
    }
    let Ok(text) = serde_json::to_string_pretty(s) else { return };
    static SEQ: AtomicU64 = AtomicU64::new(0);
    static LOCK: Mutex<u64> = Mutex::new(0);
    let my = SEQ.fetch_add(1, Ordering::SeqCst) + 1;
    std::thread::spawn(move || {
        newest_write(&SEQ, &LOCK, my, || {
            let _ = crate::theme::write_atomic(&saved_path(), &text);
        });
    });
}

/// Runs `write` for snapshot number `my` unless a newer snapshot was issued (it writes itself)
/// or already written, so threads finishing out of order never leave an older file behind.
fn newest_write(seq: &AtomicU64, lock: &Mutex<u64>, my: u64, write: impl FnOnce()) -> bool {
    let mut last = lock.lock().unwrap_or_else(|e| e.into_inner());
    if *last >= my || seq.load(Ordering::SeqCst) != my {
        return false;
    }
    write();
    *last = my;
    true
}

fn session_path() -> std::path::PathBuf {
    devsuite_server::default_data_dir().join("native-tb-regex-last.json")
}

/// Like `KEEP_SAVED`, for the session file.
static KEEP_SESSION: AtomicBool = AtomicBool::new(false);

/// The inputs are written once they have not changed for this many seconds.
const SESSION_AFTER: f64 = 1.0;

/// The share of the test text beside the lists, and above them in a narrow window.
const SPLIT: f32 = 0.58;
const SPLIT_V: f32 = 0.46;

/// Writes the session on a worker thread; never in a test or screenshot run, nor over an
/// unreadable file.
fn store_session(s: &Session) {
    if cfg!(test) || std::env::var_os("DEVSUITE_NATIVE_SHOT").is_some() || KEEP_SESSION.load(Ordering::Relaxed) {
        return;
    }
    let Ok(text) = serde_json::to_string(s) else { return };
    static SEQ: AtomicU64 = AtomicU64::new(0);
    static LOCK: Mutex<u64> = Mutex::new(0);
    let my = SEQ.fetch_add(1, Ordering::SeqCst) + 1;
    std::thread::spawn(move || {
        newest_write(&SEQ, &LOCK, my, || {
            let _ = crate::theme::write_atomic(&session_path(), &text);
        });
    });
}

impl Default for State {
    fn default() -> Self {
        let mut st = Self {
            saved: load_saved(),
            save_name: String::new(),
            line_show: LineShow::All,
            cases: Vec::new(),
            cases_whole: false,
            cases_ver: 0,
            case_res: None,
            explain_tree: false,
            hide_groups: false,
            counts: (u64::MAX, 0, 1),
            text_undo: None,
            text_file: false,
            text_job: None,
            rep_job: None,
            case_job: None,
            list_out: false,
            out_tab: true,
            saved_gone: None,
            remember_pending: false,
            started: 0.0,
            stopped: false,
            old_flights: Vec::new(),
            reveal_span: None,
            demo_popup: None,
            load_undo: None,
            session: Session::default(),
            split: SPLIT,
            split_v: SPLIT_V,
            session_seen: ((0, 0, Mode::Match, false), 0.0, true),
            pattern: String::new(),
            flags: Flags::default(),
            text: String::new(),
            tpl: String::new(),
            mode: Mode::Match,
            side: Side::Matches,
            gen: 0,
            latest: Arc::new(AtomicU64::new(0)),
            dirty_at: None,
            in_flight: Arc::new(AtomicBool::new(false)),
            tx: None,
            rx: None,
            done: None,
            rows: Vec::new(),
            toks: Vec::new(),
            toks_key: None,
            sel: None,
            reveal_text: false,
            reveal_list: false,
            hover_tok: None,
        };
        st.restore_session(load_kept(&session_path(), &KEEP_SESSION));
        // Screenshot runs only: the page with made-up content, e.g. "replace,tests".
        if std::env::var_os("DEVSUITE_NATIVE_SHOT").is_some() {
            if let Ok(v) = std::env::var("DEVSUITE_NATIVE_REGEX") {
                st.demo(&v);
            }
        }
        st
    }
}

/// A pattern that is valid but slow, for the screenshot of a long search.
const SLOW_PAT: &str = r"(?s)(d).*?@@|d";

const MONO: f32 = 13.0;
/// The line height of the test text and the Replace output: at the font's own height the colours
/// of a line ran into the lines above and below it.
const TEXT_LINE: f32 = 20.0;

/// A fixed widget id of this page.
fn wid(key: &str) -> egui::Id {
    egui::Id::NULL.with(key)
}

fn mono() -> egui::FontId {
    egui::FontId::monospace(MONO)
}

/// The width of `s` in a monospace font.
fn mono_w(ui: &egui::Ui, s: &str, size: f32) -> f32 {
    ui.fonts_mut(|f| f.layout_no_wrap(s.to_string(), egui::FontId::monospace(size), Color32::WHITE).size().x)
}

/// Cuts monospace text to `width` (`kit::elide` measures the proportional font, so text drawn in
/// monospace still ran out of its panel).
fn elide_mono(ui: &egui::Ui, s: &str, width: f32, size: f32) -> String {
    kit::elide_with(s, width, |s| mono_w(ui, s, size))
}

/// A clickable chip, 22 px high: a monospace label and an optional small note. Painted in one
/// piece, so a wrapping row knows its width and breaks before it (a `Frame` in such a row does
/// not wrap and pushed the whole panel past the window's edge).
fn chip(ui: &mut egui::Ui, label: &str, col: Color32, note: &str, note_col: Color32, fill: Color32) -> egui::Response {
    let label = elide_mono(ui, label, 160.0, 12.0);
    let small = egui::FontId::proportional(11.0);
    let lw = mono_w(ui, &label, 12.0);
    let nw = if note.is_empty() { 0.0 } else { ui.fonts_mut(|f| f.layout_no_wrap(note.to_string(), small.clone(), note_col).size().x) + 5.0 };
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(lw + nw + 14.0, 22.0), Sense::click());
    let (h, _) = kit::anim(ui, &resp);
    let painter = ui.painter();
    painter.rect_filled(rect, 5.0, fill);
    if h > 0.0 {
        painter.rect_stroke(rect, 5.0, Stroke::new(1.0, col.gamma_multiply(h * 0.7)), egui::StrokeKind::Inside);
    }
    painter.text(egui::pos2(rect.left() + 7.0, rect.center().y), egui::Align2::LEFT_CENTER, label, egui::FontId::monospace(12.0), col);
    if nw > 0.0 {
        painter.text(egui::pos2(rect.right() - 7.0, rect.center().y), egui::Align2::RIGHT_CENTER, note, small, note_col);
    }
    resp
}

const CHIP_H: f32 = 22.0;
/// Three rows of chips and the top of a fourth: ending right after the third looked complete, only
/// oddly faded.
const CHIPS_H: f32 = 88.0;

/// A wrapping row of chips at most `max_h` high (it scrolls past that: a pattern with many groups
/// must not push the lists out of the window).
fn chip_rows(ui: &mut egui::Ui, salt: &str, max_h: f32, add: impl FnOnce(&mut egui::Ui)) {
    if max_h <= CHIP_H {
        // One line only: it scrolls sideways (also with the wheel), where the faded end shows
        // that there is more.
        ui.scope(|ui| {
            ui.style_mut().always_scroll_the_only_direction = true;
            egui::ScrollArea::horizontal().id_salt((salt, "line")).auto_shrink([false, true]).show(ui, |ui| {
                ui.spacing_mut().interact_size.y = CHIP_H;
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing = Vec2::new(4.0, 4.0);
                    add(ui);
                });
            });
        });
        return;
    }
    egui::ScrollArea::vertical().id_salt(salt).max_height(max_h).min_scrolled_height(0.0).auto_shrink([false, true]).show(ui, |ui| {
        ui.spacing_mut().interact_size.y = CHIP_H;
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = Vec2::new(4.0, 4.0);
            add(ui);
        });
    });
}

const MARK_W: f32 = 10.0;
const FIELD_H: f32 = 30.0;

/// Room above and below the text of a field: a pattern that wraps then keeps its first line level
/// with the marks and flags beside it, and off the border (one line is as high as before).
fn field_frame() -> egui::Frame {
    egui::Frame::NONE.inner_margin(egui::Margin::symmetric(0, 7))
}

/// A mark (`/`, `→`) level with the first line of the field beside it.
fn field_mark(ui: &mut egui::Ui, p: &Palette, s: &str) {
    let (r, _) = ui.allocate_exact_size(Vec2::new(MARK_W, FIELD_H), Sense::hover());
    ui.painter().text(r.center(), egui::Align2::CENTER_CENTER, s, egui::FontId::monospace(15.0), p.fg3);
}

/// A low window: the rows over the panels keep to fewer lines.
fn low(ui: &egui::Ui) -> bool {
    ui.ctx().content_rect().height() < 700.0
}

/// A text field in a box of its own height, `w` wide. Long text wraps; past a few lines the field
/// scrolls, so a huge pattern cannot push the panels out of the window.
fn field_scroll(ui: &mut egui::Ui, salt: &str, w: f32, te: egui::TextEdit<'_>) -> egui::Response {
    let max = if low(ui) { 62.0 } else { 120.0 };
    ui.allocate_ui_with_layout(Vec2::new(w, max), egui::Layout::top_down(egui::Align::Min), |ui| {
        ui.set_width(w);
        egui::ScrollArea::vertical().id_salt(salt).max_height(max).min_scrolled_height(0.0).auto_shrink([false, true]).show(ui, |ui| ui.add(te)).inner
    })
    .inner
}

/// What a list shows when it has nothing: an icon over a line of text, centred in the panel.
fn nothing(ui: &mut egui::Ui, p: &Palette, icon: &str, text: &str, help: &str) {
    ui.vertical_centered(|ui| {
        ui.add_space(((ui.available_height() - 60.0) * 0.4).max(4.0));
        crate::icons::show(ui, icon, 22.0, p.fg3);
        ui.label(RichText::new(text).color(p.fg2));
        if !help.is_empty() {
            ui.label(RichText::new(help).size(12.0).color(p.fg3));
        }
    });
}

/// Puts a token over the selection of the text field `id` (at its end when it has no cursor yet)
/// and focuses it. `as_is`: plain text, not a cheat-sheet token.
fn insert_at_cursor(ctx: &egui::Context, id: egui::Id, buf: &mut String, tok: &str, as_is: bool) {
    let mut st = egui::TextEdit::load_state(ctx, id).unwrap_or_default();
    let n = buf.chars().count();
    let (a, b) = st.cursor.char_range().map_or((n, n), |r| {
        let (x, y) = (r.primary.index.0.min(n), r.secondary.index.0.min(n));
        (x.min(y), x.max(y))
    });
    let at = |c: usize| buf.char_indices().nth(c).map_or(buf.len(), |x| x.0);
    let (ba, bb) = (at(a), at(b));
    let (s, cur) = if as_is { (tok.to_string(), tok.chars().count()) } else { insert_form(tok, &buf[ba..bb]) };
    buf.replace_range(ba..bb, &s);
    st.cursor.set_char_range(Some(CCursorRange::one(CCursor::new(a + cur))));
    egui::TextEdit::store_state(ctx, id, st);
    ctx.memory_mut(|m| m.request_focus(id));
}

/// Tells how much a copy took: the lists keep only the first results.
fn copied(ctx: &egui::Context, kept: usize, total: usize) {
    if total > kept {
        kit::toast(ctx, kit::Kind::Info, tf(format!("Chỉ sao chép {} mục đầu trong {} mục", kept, total)));
    } else {
        kit::toast(ctx, kit::Kind::Ok, t("Đã sao chép"));
    }
}

/// The popups of the toolbar, with room between their border and their content.
fn pop_frame(ui: &egui::Ui) -> egui::Frame {
    egui::Frame::popup(ui.style()).inner_margin(egui::Margin::symmetric(12, 10))
}

/// Lets a popup use the window's height: egui stops at 400 px, which cut the library after seven
/// patterns with nothing to show that there were more.
fn pop_tall(ui: &mut egui::Ui) {
    ui.set_max_height((ui.ctx().content_rect().height() - 150.0).max(160.0));
}

/// A hue that reads on the theme's background: lighter in dark themes.
fn hue(p: &Palette, light: u32, dark: u32) -> Color32 {
    let v = if p.dark { dark } else { light };
    Color32::from_rgb((v >> 16) as u8, (v >> 8) as u8, v as u8)
}

const GROUP_HUES: [(u32, u32); 6] = [(0x1a7f37, 0x56d364), (0x8250df, 0xc297ff), (0xbc4c00, 0xffa657), (0x0a7f8f, 0x4fd1d9), (0xbf3989, 0xff7eb6), (0x9a6700, 0xe3b341)];

fn group_color(p: &Palette, g: usize) -> Color32 {
    let (l, d) = GROUP_HUES[g % GROUP_HUES.len()];
    hue(p, l, d)
}

fn group_bg(p: &Palette, g: usize) -> Color32 {
    group_color(p, g).gamma_multiply(if p.dark { 0.40 } else { 0.24 })
}

/// Matches alternate between two backgrounds so neighbours stay apart.
fn match_bg(p: &Palette, k: usize, sel: bool) -> Color32 {
    let base = if k % 2 == 0 { p.accent } else { hue(p, 0xd4a72c, 0xe3b341) };
    base.gamma_multiply(match (sel, p.dark) {
        (true, true) => 0.55,
        (true, false) => 0.40,
        (false, true) => 0.30,
        (false, false) => 0.20,
    })
}

fn tok_color(p: &Palette, k: Tk) -> Color32 {
    match k {
        Tk::Literal => p.fg,
        Tk::Escape | Tk::Shorthand => hue(p, 0x0a7f8f, 0x4fd1d9),
        Tk::Class => hue(p, 0xbc4c00, 0xffa657),
        Tk::Dot | Tk::Quant => hue(p, 0x8250df, 0xc297ff),
        Tk::Anchor => hue(p, 0xbf3989, 0xff7eb6),
        Tk::Open | Tk::Close | Tk::Alt | Tk::Flags => p.accent,
        Tk::Comment | Tk::Space => p.fg3,
        Tk::Bad => kit::RED,
    }
}

impl State {
    /// Fills the page with made-up content for a screenshot. Words (separated by commas):
    /// replace, list, split; lines, tests, explain, tree; error, nomatch, hint (no match, a flag
    /// would help), text (no pattern), long, slow; library, saved, recent, cheat (open popups);
    /// undo (a pattern was just loaded), clear (with tests: asks before deleting them all).
    fn demo(&mut self, words: &str) {
        let has = |w: &str| words.split(',').any(|x| x.trim() == w);
        self.set_pattern(r"(?<user>[\w.]+)@(?<host>[\w-]+)\.(com|vn)(:\d+)?", "i");
        self.text = "an.nguyen@example.com gửi cho BINH@mail-noi-bo.vn:25\nkhông có địa chỉ ở dòng này\n\nliên hệ: ho.tro@example.com, kinh.doanh@example.vn\nsai@sai.org\n".to_string();
        self.tpl = "${user} [tại] ${host}".to_string();
        if has("error") {
            self.pattern = r"(?<user>[\w.]+)@(\w+".to_string();
        }
        if has("nomatch") {
            self.pattern = r"^\d{20}$".to_string();
        }
        if has("hint") {
            self.set_pattern(r"^liên hệ: .+$", "");
        }
        if has("slow") {
            self.set_pattern(SLOW_PAT, "");
            self.text = "một dòng văn bản khá dài để thử ".repeat(20_000);
        }
        if has("saved") {
            for (n, pat, fl) in [("Số hoá đơn", r"HD-(?<nam>\d{4})-(?<so>\d{6})", ""), ("Email nội bộ, bỏ qua hoa thường, cả tên miền phụ của công ty", r"[\w.]+@(?:[\w-]+\.)*example\.com", "i")] {
                self.saved.patterns.push(SavedPat { name: n.into(), pattern: pat.into(), flags: fl.into(), ..Default::default() });
            }
        }
        if has("recent") {
            for (pat, fl) in [(r"\d{4}-\d{2}", ""), (r"(?<user>[\w.]+)@(?<host>[\w-]+)", "im")] {
                push_recent(&mut self.saved.recent, pat, fl);
            }
        }
        self.demo_popup = ["library", "saved", "recent", "cheat", "clear"].into_iter().find(|w| has(w));
        if has("text") {
            self.pattern.clear();
        }
        if has("long") {
            self.pattern = format!("{}|{}", self.pattern, (1..=14).map(|i| format!("(?<truong_so_{i}>gia_tri_{i})")).collect::<Vec<_>>().join("|"));
            self.text = self.text.repeat(40);
        }
        self.cases = [("an@example.com", true), ("sai@sai.org", false), ("một chuỗi thử khá dài không chứa địa chỉ nào cả để xem ô nhập", true)].iter().map(|(i, e)| Case { input: i.to_string(), expect: *e }).collect();
        self.mode = if has("replace") || has("list") { Mode::Replace } else if has("split") { Mode::Split } else { Mode::Match };
        self.list_out = has("list");
        self.explain_tree = has("tree");
        self.side = if has("lines") { Side::Lines } else if has("tests") { Side::Tests } else if has("explain") || has("tree") { Side::Explain } else { Side::Matches };
        self.out_tab = self.side == Side::Matches;
        if has("undo") {
            self.use_library(0);
        }
        self.mark();
    }

    /// Puts back what was on the page when the app was last open.
    fn restore_session(&mut self, kept: Session) {
        let s = kept.clone().clean();
        if s != kept {
            // Written by a build that kept the test text: take it off the disk now.
            store_session(&s);
        }
        let w = s.work.clone();
        self.set_pattern(&w.pattern, &w.flags);
        self.tpl = w.tpl;
        self.mode = match s.mode.as_str() {
            "replace" => Mode::Replace,
            "split" => Mode::Split,
            _ => Mode::Match,
        };
        self.list_out = s.list;
        if s.split > 0.0 {
            self.split = s.split.clamp(0.3, 0.7);
        }
        if s.split_v > 0.0 {
            self.split_v = s.split_v.clamp(0.25, 0.75);
        }
        self.session = s;
        self.session_seen = ((self.gen, self.cases_ver, self.mode, self.list_out), 0.0, true);
    }

    fn session_now(&self) -> Session {
        let mode = match self.mode {
            Mode::Match => "",
            Mode::Replace => "replace",
            Mode::Split => "split",
        };
        let work = SavedPat { pattern: self.pattern.clone(), flags: self.flags.letters(), tpl: self.tpl.clone(), ..Default::default() };
        Session { work, mode: mode.to_string(), list: self.list_out, split: self.split, split_v: self.split_v }.clean()
    }

    /// Keeps the page in the session file once the inputs have been still for a moment.
    fn keep_session(&mut self, ctx: &egui::Context) {
        let now = ctx.input(|i| i.time);
        let key = (self.gen, self.cases_ver, self.mode, self.list_out);
        if self.session_seen.0 != key {
            self.session_seen = (key, now, false);
        }
        if self.session_seen.2 {
            return;
        }
        let left = SESSION_AFTER - (now - self.session_seen.1);
        if left > 0.0 {
            ctx.request_repaint_after(std::time::Duration::from_secs_f64(left));
            return;
        }
        self.session_seen.2 = true;
        let s = self.session_now();
        if s != self.session {
            store_session(&s);
            self.session = s;
        }
    }

    fn mark(&mut self) {
        self.gen += 1;
        self.latest.store(self.gen, Ordering::Relaxed);
        // Negative: "changed, time not known yet"; `pump` stamps it with the frame time.
        self.dirty_at = Some(-1.0);
        self.stopped = false;
    }

    /// Gives up the search for the current inputs; the next change starts a new one.
    fn stop_search(&mut self) {
        self.latest.store(u64::MAX, Ordering::Relaxed);
        self.dirty_at = None;
        self.stopped = true;
        self.remember_pending = false;
    }

    /// The results shown are those of the current inputs.
    fn fresh(&self) -> bool {
        self.done.as_ref().is_some_and(|d| d.gen == self.gen)
    }

    /// Turns the flag with this letter on or off.
    fn toggle_flag(&mut self, c: char) {
        let f = &mut self.flags;
        match c {
            'i' => f.i = !f.i,
            'm' => f.m = !f.m,
            's' => f.s = !f.s,
            'x' => f.x = !f.x,
            _ => f.u = !f.u,
        }
        self.mark();
    }

    /// The pattern with all that goes with it, as it is now.
    fn setup(&self) -> Setup {
        Setup { pattern: self.pattern.clone(), flags: self.flags, tpl: self.tpl.clone(), cases: self.cases.clone(), cases_whole: self.cases_whole, name: self.save_name.clone(), text: None }
    }

    /// After a load: keeps what it replaced (`old`, with the text `text`) for undo.
    fn keep_replaced(&mut self, mut old: Setup, text: String) {
        if text != self.text {
            old.text = Some((self.text.clone(), text));
        }
        self.load_undo = old.worth_undo(&self.setup()).then_some(old);
    }

    /// Brings back what the last load replaced. What is there now is kept in turn: a second
    /// click goes forward again, so edits made since the load are not lost either.
    fn undo_load(&mut self) {
        let Some(old) = self.load_undo.take() else { return };
        let mut now = self.setup();
        now.text = old.restore_text(&mut self.text);
        self.pattern = old.pattern;
        self.flags = old.flags;
        self.tpl = old.tpl;
        self.cases = old.cases;
        self.cases_whole = old.cases_whole;
        self.cases_ver += 1;
        self.save_name = old.name;
        self.sel = None;
        self.load_undo = Some(now);
        self.mark();
    }

    /// Puts a library pattern in the page, with its sample text when there is no text yet.
    fn use_library(&mut self, k: usize) {
        let (old, text) = (self.setup(), self.text.clone());
        let (_, pat, fl, sample) = LIBRARY[k];
        self.set_pattern(pat, fl);
        if self.text.trim().is_empty() {
            self.text = sample.to_string();
            self.text_file = false;
        }
        self.keep_replaced(old, text);
    }

    /// Screenshot runs: keeps the popup of the button `r` open when it was asked for.
    fn demo_open(&self, what: &str, r: &egui::Response) {
        if self.demo_popup == Some(what) {
            egui::Popup::open_id(&r.ctx, egui::Popup::default_response_id(r));
        }
    }

    fn found(&self) -> Option<&Found> {
        self.done.as_ref().and_then(|d| d.res.as_ref().ok())
    }

    fn error(&self) -> Option<&PatError> {
        if self.pattern.is_empty() {
            return None;
        }
        self.done.as_ref().and_then(|d| d.res.as_ref().err())
    }

    /// Starts the worker once the inputs have been still for a moment (longer for big texts).
    fn pump(&mut self, ctx: &egui::Context) {
        if self.rx.is_none() {
            let (tx, rx) = mpsc::channel();
            self.tx = Some(tx);
            self.rx = Some(rx);
        }
        let mut remember = false;
        if let Some(rx) = &self.rx {
            while let Ok(d) = rx.try_recv() {
                if d.gen == self.gen {
                    let old = self.done.as_ref().and_then(|o| o.res.as_ref().ok()).map(|f| f.hits.len());
                    self.done = Some(d);
                    self.stopped = false;
                    self.rows = self.make_rows();
                    let n = self.found().map_or(0, |f| f.hits.len());
                    if self.sel.is_some_and(|s| s >= n) || old.is_none() {
                        self.sel = None;
                    }
                    remember |= self.remember_pending;
                }
            }
        }
        if remember {
            self.remember_pattern();
        }
        let now = ctx.input(|i| i.time);
        let Some(at) = self.dirty_at else { return };
        let at = if at < 0.0 {
            self.dirty_at = Some(now);
            now
        } else {
            at
        };
        let wait = if self.text.len() > 200_000 { 0.30 } else if self.text.len() > 20_000 { 0.10 } else { 0.0 };
        if now - at < wait {
            ctx.request_repaint_after(std::time::Duration::from_secs_f64(wait - (now - at)));
            return;
        }
        if self.pattern.is_empty() {
            self.dirty_at = None;
            self.done = None;
            self.rows.clear();
            return;
        }
        // One search at a time: while one runs, newer edits wait (the finished job asks for a
        // repaint, which starts the newest). Without this, typing over a big text started a
        // thread, and a copy of the text, per keystroke, all running at once.
        self.old_flights.retain(|f| f.load(Ordering::SeqCst));
        if self.in_flight.load(Ordering::SeqCst) {
            if now - self.started < STUCK_AFTER || self.old_flights.len() >= MAX_LEFT {
                return;
            }
            // Stuck inside one match attempt of an older pattern: leave it behind, or a fixed
            // pattern would wait for the slow one to finish.
            self.old_flights.push(std::mem::replace(&mut self.in_flight, Arc::new(AtomicBool::new(false))));
        }
        self.started = now;
        self.dirty_at = None;
        self.in_flight.store(true, Ordering::SeqCst);
        let flight = Busy(self.in_flight.clone());
        let lines = (self.side == Side::Lines).then_some(self.saved.whole_line);
        let job = Job { gen: self.gen, latest: self.latest.clone(), pat: self.pattern.clone(), flags: self.flags, text: self.text.clone(), tpl: self.tpl.clone(), mode: self.mode, list: self.list_out, lines };
        let tx = self.tx.clone().expect("channel");
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let d = work_guarded(job);
            // Cleared before the result is read, and on a panic too (the guard drops).
            drop(flight);
            if let Some(d) = d {
                let _ = tx.send(d);
            }
            // Also when the job was dropped as stale: the repaint starts the newest one.
            ctx.request_repaint();
        });
    }

    fn busy(&self) -> bool {
        !self.pattern.is_empty() && !self.stopped && !self.fresh()
    }

    fn make_rows(&self) -> Vec<Row> {
        let mut v = Vec::new();
        if let Some(f) = self.found() {
            for (k, h) in f.hits.iter().enumerate() {
                v.push(Row::Hit(k));
                if !self.hide_groups {
                    for g in 0..h.groups.len() {
                        v.push(Row::Group(k, g));
                    }
                }
            }
        }
        v
    }

    fn ensure_toks(&mut self) {
        let key = (self.pattern.clone(), self.flags);
        if self.toks_key.as_ref() != Some(&key) {
            self.toks = explain(&self.pattern, self.flags);
            self.toks_key = Some(key);
            self.hover_tok = None;
        }
    }

    fn select(&mut self, k: usize) {
        self.sel = Some(k);
        self.reveal_text = true;
        self.reveal_list = true;
    }

    fn step(&mut self, d: i64) {
        let n = self.found().map_or(0, |f| f.hits.len());
        if n == 0 {
            return;
        }
        let k = match self.sel {
            Some(s) => (s as i64 + d).rem_euclid(n as i64) as usize,
            None if d > 0 => 0,
            None => n - 1,
        };
        self.select(k);
    }

    fn set_pattern(&mut self, pat: &str, flags: &str) {
        self.pattern = pat.to_string();
        self.flags = Flags { i: flags.contains('i'), m: flags.contains('m'), s: flags.contains('s'), x: flags.contains('x'), u: flags.contains('U') };
        self.sel = None;
        // Another pattern: saving it must not offer the name of the last one.
        self.save_name.clear();
        self.mark();
    }

    /// Puts the text file at `path` in the test text; what was there can be brought back.
    fn open_file(&mut self, ctx: &egui::Context, path: &std::path::Path) {
        let f = match crate::tb_text::read_text_head(path, MAX_OPEN) {
            Ok(f) => f,
            Err(e) => return kit::toast(ctx, kit::Kind::Error, e),
        };
        let name = f.name;
        if f.text.contains('\0') {
            return kit::toast(ctx, kit::Kind::Error, tf(format!("Tệp {name} không phải văn bản")));
        }
        // As a paste does: with CRLF a "$" would never match at the end of a line.
        self.set_file_text(f.text.replace("\r\n", "\n"));
        if let Some(size) = f.cut {
            kit::toast(ctx, kit::Kind::Info, tf(format!("Đã mở {name}: tệp lớn ({:.1} MB) nên chỉ nạp 1 MB đầu", size as f64 / 1_048_576.0)));
        } else if f.bad > 0 {
            kit::toast(ctx, kit::Kind::Info, tf(format!("Đã mở {name}; một số byte không phải UTF-8 đã được thay bằng �")));
        } else {
            kit::toast(ctx, kit::Kind::Ok, tf(format!("Đã mở {name}")));
        }
    }

    fn set_file_text(&mut self, s: String) {
        let old = (std::mem::replace(&mut self.text, s), std::mem::replace(&mut self.text_file, true));
        if !old.0.is_empty() {
            self.text_undo = Some(old);
        }
        self.sel = None;
        self.mark();
    }

    /// Brings back the test text kept for undo; the current one takes its place, so what was typed
    /// since is not lost and a second click redoes.
    fn undo_text(&mut self) {
        let Some((s, file)) = self.text_undo.take() else { return };
        let now = (std::mem::replace(&mut self.text, s), std::mem::replace(&mut self.text_file, file));
        if !now.0.is_empty() {
            self.text_undo = Some(now);
        }
        self.sel = None;
        self.mark();
    }

    fn pick_file(&mut self, ctx: &egui::Context) {
        if let Some(path) = rfd::FileDialog::new().set_title(t("Mở tệp văn bản")).pick_file() {
            self.open_file(ctx, &path);
        }
    }

    pub fn ui(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let ctx = ui.ctx().clone();
        show_load_problems(&ctx);
        self.pump(&ctx);
        self.ensure_toks();
        self.keys(&ctx);
        self.keep_session(&ctx);
        if self.busy() {
            ctx.request_repaint_after(std::time::Duration::from_millis(60));
        }

        let page = ui.available_rect_before_wrap();
        egui::Frame::new().inner_margin(egui::Margin { left: 12, right: 12, top: 8, bottom: 8 }).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 6.0;
            ui.set_width(ui.available_width());
            self.toolbar(ui, p);
            self.pattern_row(ui, p);
            if self.mode == Mode::Replace {
                self.template_row(ui, p);
            }
            // The panels show from the start (a blank page left nowhere to type or paste the text);
            // the list panel offers patterns to try while there is none.
            self.status_line(ui, p);
            ui.add_space(2.0);
            self.body(ui, p);
        });
        if let Some(path) = crate::tb_text::dropped_text_file(ui, p, page, t("Thả tệp văn bản để dùng làm văn bản thử")) {
            self.open_file(&ctx, &path);
        }
    }

    fn keys(&mut self, ctx: &egui::Context) {
        if ctx.input_mut(|i| i.consume_shortcut(&egui::KeyboardShortcut::new(egui::Modifiers::COMMAND, egui::Key::O))) {
            self.pick_file(ctx);
        }
        let (next, prev, flags) = ctx.input_mut(|i| {
            let prev = i.consume_key(egui::Modifiers::SHIFT, egui::Key::F3);
            let next = i.consume_key(egui::Modifiers::NONE, egui::Key::F3);
            let mut fl = None;
            for (k, c) in [(egui::Key::I, 'i'), (egui::Key::M, 'm'), (egui::Key::S, 's'), (egui::Key::X, 'x'), (egui::Key::U, 'U')] {
                if i.consume_key(egui::Modifiers::ALT, k) {
                    fl = Some(c);
                }
            }
            (next, prev, fl)
        });
        if next {
            self.step(1);
        }
        if prev {
            self.step(-1);
        }
        if let Some(c) = flags {
            self.toggle_flag(c);
        }
    }

    fn toolbar(&mut self, ui: &mut egui::Ui, p: &Palette) {
        ui.horizontal_wrapped(|ui| {
            // The switch is 28 px high, the buttons 30: centre them on one line.
            ui.set_row_height(30.0);
            let mut mode = self.mode;
            if kit::seg(ui, p, &mut mode, &[(Mode::Match, t("Khớp")), (Mode::Replace, t("Thay thế")), (Mode::Split, t("Tách"))]) {
                self.mode = mode;
                self.out_tab = true;
                self.mark();
            }
            ui.add_space(6.0);
            let lib = kit::btn(ui, p, "folder", t("Mẫu có sẵn")).on_hover_text(t("Chèn một mẫu thông dụng"));
            self.demo_open("library", &lib);
            let mut pick = None;
            egui::Popup::from_toggle_button_response(&lib).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).frame(pop_frame(ui)).show(|ui| {
                ui.set_width(380.0);
                pop_tall(ui);
                ui.label(RichText::new(t("Mẫu thông dụng")).family(crate::theme::semibold()));
                ui.label(RichText::new(t("Văn bản mẫu được điền khi ô văn bản còn trống.")).size(11.5).color(p.fg3));
                ui.add_space(4.0);
                egui::ScrollArea::vertical().auto_shrink([false, true]).show(ui, |ui| {
                    for (k, (name, pat, fl, _)) in LIBRARY.iter().enumerate() {
                        let r = lib_row(ui, p, t(name), pat, fl);
                        if r.clicked() {
                            pick = Some(k);
                        }
                    }
                });
            });
            if let Some(k) = pick {
                self.use_library(k);
                egui::Popup::close_all(ui.ctx());
            }
            self.saved_menu(ui, p);
            self.recent_menu(ui, p);
            let cheat = kit::btn(ui, p, "info", t("Tra cứu")).on_hover_text(t("Bảng cú pháp: bấm một mục để chèn vào mẫu"));
            self.demo_open("cheat", &cheat);
            let mut ins = None;
            egui::Popup::from_toggle_button_response(&cheat).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).frame(pop_frame(ui)).show(|ui| {
                ui.set_width(440.0);
                pop_tall(ui);
                egui::ScrollArea::vertical().auto_shrink([false, true]).show(ui, |ui| {
                    for (k, (title, items)) in cheat_sheet().into_iter().enumerate() {
                        ui.label(RichText::new(title).family(crate::theme::semibold()).color(p.fg2).size(12.0));
                        egui::Grid::new(("tbre-cheat", title)).num_columns(2).min_col_width(100.0).min_row_height(22.0).spacing([14.0, 2.0]).show(ui, |ui| {
                            for (tok, desc) in items {
                                let r = ui.add(egui::Label::new(RichText::new(tok).font(mono()).color(p.accent)).sense(Sense::click())).on_hover_cursor(egui::CursorIcon::PointingHand);
                                if r.clicked() {
                                    ins = Some((tok, k == CHEAT_REPLACE));
                                }
                                ui.label(RichText::new(desc).color(p.fg2).size(12.5));
                                ui.end_row();
                            }
                        });
                        ui.add_space(6.0);
                    }
                    ui.label(RichText::new(t("Phím tắt: F3 / Shift+F3 kết quả tiếp / trước; Alt+I, M, S, X, U bật tắt cờ; Ctrl+O mở tệp làm văn bản thử.")).size(11.5).color(p.fg3));
                });
            });
            match ins {
                // $1, $0… mean nothing in a pattern: they go into the replacement.
                Some((tok, true)) => {
                    if self.mode != Mode::Replace {
                        self.mode = Mode::Replace;
                        self.out_tab = true;
                    }
                    insert_at_cursor(ui.ctx(), wid("tbre-tpl"), &mut self.tpl, tok, false);
                    self.mark();
                }
                Some((tok, false)) => {
                    insert_at_cursor(ui.ctx(), wid("tbre-pat"), &mut self.pattern, tok, false);
                    self.mark();
                }
                None => {}
            }
            let copy = ui.add_enabled(!self.pattern.is_empty(), |ui: &mut egui::Ui| kit::btn(ui, p, "copy", ""));
            let copy = copy.on_hover_text(t("Sao chép mẫu")).on_disabled_hover_text(t("Nhập mẫu trước"));
            egui::Popup::menu(&copy).show(|ui| {
                let inline = if self.flags.letters().is_empty() { String::new() } else { format!("(?{})", self.flags.letters()) };
                let hashes = (0..)
                    .find(|n| {
                        let close = format!("\"{}", "#".repeat(*n));
                        !self.pattern.contains(&close)
                    })
                    .unwrap_or(1);
                let h = "#".repeat(hashes.max(1));
                let items = [
                    (t("Mẫu nguyên văn"), self.pattern.clone()),
                    (t("Mẫu kèm cờ nội tuyến"), format!("{}{}", inline, self.pattern)),
                    (t("Mã Rust"), format!("regex::Regex::new(r{h}\"{}{}\"{h})", inline, self.pattern)),
                    (t("Dạng /mẫu/cờ"), format!("/{}/{}", slashed(&self.pattern), self.flags.letters().replace(['U', 'x'], ""))),
                ];
                for (label, v) in items {
                    if ui.button(label).clicked() {
                        ui.ctx().copy_text(v);
                        kit::toast(ui.ctx(), kit::Kind::Ok, t("Đã sao chép"));
                    }
                }
                ui.separator();
                ui.label(RichText::new(t("Mã tìm tất cả trong ngôn ngữ khác")).size(11.5).color(p.fg3));
                for (lang, name) in CODE_LANGS {
                    if ui.button(*name).on_hover_text(t("Cú pháp regex mỗi ngôn ngữ hơi khác nhau: hãy thử lại mẫu ở đó")).clicked() {
                        ui.ctx().copy_text(code_snippet(*lang, &self.pattern, self.flags));
                        kit::toast(ui.ctx(), kit::Kind::Ok, tf(format!("Đã sao chép mã {}", name)));
                    }
                }
            });
        });
    }

    /// The "Saved" button: save the current pattern under a name, load or delete saved ones.
    fn saved_menu(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let n = self.saved.patterns.len();
        let label = if n == 0 { t("Đã lưu").to_string() } else { tf(format!("Đã lưu ({})", n)) };
        let b = kit::btn(ui, p, "star", &label).on_hover_text(t("Mẫu bạn đã lưu"));
        self.demo_open("saved", &b);
        let mut load = None;
        let mut del = None;
        let mut undel = false;
        let mut save = false;
        egui::Popup::from_toggle_button_response(&b).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).frame(pop_frame(ui)).show(|ui| {
            ui.set_width(400.0);
            pop_tall(ui);
            ui.label(RichText::new(t("Lưu mẫu hiện tại")).family(crate::theme::semibold()));
            ui.add_space(2.0);
            ui.horizontal(|ui| {
                let can = !self.pattern.is_empty();
                egui::Frame::new().fill(p.bg2).stroke(Stroke::new(1.0, crate::theme::border2(p))).corner_radius(7).inner_margin(egui::Margin::symmetric(8, 0)).show(ui, |ui| {
                    let hint = if can { default_name(&self.pattern) } else { t("Nhập mẫu trước").to_string() };
                    let r = ui.add(egui::TextEdit::singleline(&mut self.save_name).align(egui::Align2::LEFT_CENTER).min_size(Vec2::new(0.0, 28.0)).frame(egui::Frame::NONE).hint_text(hint).desired_width(284.0));
                    if can && r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                        save = true;
                    }
                });
                ui.add_enabled_ui(can, |ui| {
                    let name = if self.save_name.trim().is_empty() { default_name(&self.pattern) } else { self.save_name.trim().to_string() }.to_lowercase();
                    let over = self.saved.patterns.iter().any(|x| x.name.to_lowercase() == name);
                    if ui.add_sized([90.0, 30.0], kit::primary(if over { t("Ghi đè") } else { t("Lưu") }, p)).clicked() {
                        save = true;
                    }
                });
            });
            let what = if self.text_file { t("Lưu cả cờ, chuỗi thay thế và ca kiểm thử, không lưu văn bản mở từ tệp; trùng tên thì ghi đè.") } else { t("Lưu cả cờ, chuỗi thay thế, ca kiểm thử và văn bản thử (20 KB đầu); trùng tên thì ghi đè.") };
            ui.label(RichText::new(what).size(11.5).color(p.fg3));
            ui.add_space(6.0);
            if let Some((_, g)) = &self.saved_gone {
                ui.horizontal(|ui| {
                    if kit::btn(ui, p, "history", t("Hoàn tác")).clicked() {
                        undel = true;
                    }
                    let msg = tf(format!("Đã xoá “{}”", g.name));
                    let w = ui.available_width();
                    ui.label(RichText::new(kit::elide(ui, &msg, w, 12.0)).size(12.0).color(p.fg2));
                });
            }
            if self.saved.patterns.is_empty() {
                ui.label(RichText::new(t("Chưa có mẫu nào được lưu.")).color(p.fg3));
                return;
            }
            egui::ScrollArea::vertical().auto_shrink([false, true]).show(ui, |ui| {
                for (k, sp) in self.saved.patterns.iter().enumerate() {
                    ui.horizontal(|ui| {
                        let w = ui.available_width() - 24.0 - ui.spacing().item_spacing.x;
                        let r = ui.allocate_ui(Vec2::new(w, 42.0), |ui| lib_row(ui, p, &sp.name, &sp.pattern, &sp.flags)).inner;
                        if r.clicked() {
                            load = Some(k);
                        }
                        if kit::icon_btn(ui, p, "trash", t("Xoá mẫu đã lưu")).clicked() {
                            del = Some(k);
                        }
                    });
                }
            });
        });
        if save {
            // A file's text (a log with tokens in it…) stays off the disk: the entry keeps its own.
            let text = if self.text_file {
                let name = if self.save_name.trim().is_empty() { default_name(&self.pattern) } else { self.save_name.trim().to_string() }.to_lowercase();
                self.saved.patterns.iter().find(|x| x.name.to_lowercase() == name).map(|x| x.text.clone()).unwrap_or_default()
            } else {
                sample_of(&self.text)
            };
            let sp = SavedPat { name: self.save_name.clone(), pattern: self.pattern.clone(), flags: self.flags.letters(), tpl: self.tpl.clone(), tests: self.cases.clone(), tests_whole: self.cases_whole, text };
            let replaced = upsert(&mut self.saved.patterns, sp);
            self.save_name.clear();
            store_saved(&self.saved);
            kit::toast(ui.ctx(), kit::Kind::Ok, if replaced { t("Đã ghi đè mẫu cùng tên") } else { t("Đã lưu mẫu") });
        }
        if let Some(k) = load {
            let sp = self.saved.patterns[k].clone();
            let (old, text) = (self.setup(), self.text.clone());
            self.set_pattern(&sp.pattern, &sp.flags);
            // Saving again after an edit updates the same entry.
            self.save_name = sp.name;
            // Like the library: a text being worked on is never replaced.
            if self.text.trim().is_empty() && !sp.text.is_empty() {
                self.text = sp.text;
                self.text_file = false;
            }
            if !sp.tpl.is_empty() {
                self.tpl = sp.tpl;
            }
            // The tests belong to the pattern: they replace the current ones.
            self.cases = sp.tests;
            self.cases_whole = sp.tests_whole;
            self.cases_ver += 1;
            self.keep_replaced(old, text);
            egui::Popup::close_all(ui.ctx());
        }
        if let Some(k) = del {
            let gone = self.saved.patterns.remove(k);
            store_saved(&self.saved);
            kit::toast(ui.ctx(), kit::Kind::Ok, tf(format!("Đã xoá “{}”", gone.name)));
            self.saved_gone = Some((k, gone));
        }
        if undel {
            if let Some((k, g)) = self.saved_gone.take() {
                // A pattern saved under the same name since then stays: it is the newer one.
                if !self.saved.patterns.iter().any(|x| x.name.to_lowercase() == g.name.to_lowercase()) {
                    let k = k.min(self.saved.patterns.len());
                    self.saved.patterns.insert(k, g);
                    store_saved(&self.saved);
                }
            }
        }
    }

    /// Keeps the current pattern (when it builds) at the top of the recent list.
    fn remember_pattern(&mut self) {
        if self.pattern.is_empty() || self.pattern.len() > 20_000 {
            self.remember_pending = false;
            return;
        }
        // The worker's verdict on the current inputs, when it is in; else wait for it (`pump`).
        match self.done.as_ref().filter(|d| d.gen == self.gen).map(|d| d.res.is_ok()) {
            Some(ok) => {
                self.remember_pending = false;
                if ok && push_recent(&mut self.saved.recent, &self.pattern, &self.flags.letters()) {
                    store_saved(&self.saved);
                }
            }
            None => self.remember_pending = true,
        }
    }

    /// The "Recent" button: the last patterns tried (kept when the pattern field loses focus),
    /// a click puts one back with its flags.
    fn recent_menu(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let has = !self.saved.recent.is_empty();
        let b = ui.add_enabled(has, |ui: &mut egui::Ui| kit::btn(ui, p, "history", ""));
        let b = b.on_hover_text(t("Mẫu dùng gần đây")).on_disabled_hover_text(t("Chưa có mẫu gần đây: mẫu hợp lệ được ghi lại khi bạn rời ô nhập mẫu"));
        self.demo_open("recent", &b);
        let mut load = None;
        let mut del = None;
        egui::Popup::from_toggle_button_response(&b).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).frame(pop_frame(ui)).show(|ui| {
            ui.set_width(400.0);
            pop_tall(ui);
            ui.label(RichText::new(t("Mẫu dùng gần đây")).family(crate::theme::semibold()));
            ui.add_space(4.0);
            let font = egui::FontId::monospace(12.0);
            for (k, sp) in self.saved.recent.iter().enumerate() {
                ui.horizontal(|ui| {
                    let w = ui.available_width() - 24.0 - ui.spacing().item_spacing.x;
                    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, 28.0), Sense::click());
                    let (h, _) = kit::anim(ui, &resp);
                    if h > 0.0 {
                        ui.painter().rect_filled(rect, 6.0, p.bg3.gamma_multiply(h));
                    }
                    let one = one_line(&sp.pattern, 300);
                    let shown = format!("/{}/{}", one, sp.flags);
                    let s = kit::elide_with(&shown, w - 16.0, |s| ui.fonts_mut(|f| f.layout_no_wrap(s.to_string(), font.clone(), p.fg).size().x));
                    ui.painter_at(rect).text(egui::pos2(rect.left() + 8.0, rect.center().y), egui::Align2::LEFT_CENTER, s, font.clone(), p.fg);
                    if resp.on_hover_text(sp.pattern.chars().take(2000).collect::<String>()).on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                        load = Some(k);
                    }
                    if kit::icon_btn(ui, p, "x", t("Bỏ khỏi danh sách")).clicked() {
                        del = Some(k);
                    }
                });
            }
        });
        if let Some(k) = load {
            let sp = self.saved.recent[k].clone();
            let (old, text) = (self.setup(), self.text.clone());
            self.set_pattern(&sp.pattern, &sp.flags);
            self.keep_replaced(old, text);
            egui::Popup::close_all(ui.ctx());
        }
        if let Some(k) = del {
            self.saved.recent.remove(k);
            store_saved(&self.saved);
        }
    }

    /// Selects bytes `s..e` of the pattern in its editor and focuses it.
    fn select_in_pattern(&self, ctx: &egui::Context, s: usize, e: usize) {
        let pat = &self.pattern;
        let at = |b: usize| pat.get(..b.min(pat.len())).map_or(pat.chars().count(), |x| x.chars().count());
        let id = wid("tbre-pat");
        let mut st = egui::TextEdit::load_state(ctx, id).unwrap_or_default();
        st.cursor.set_char_range(Some(CCursorRange::two(CCursor::new(at(s)), CCursor::new(at(e)))));
        egui::TextEdit::store_state(ctx, id, st);
        ctx.memory_mut(|m| m.request_focus(id));
    }

    fn pattern_row(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let err = self.error().cloned();
        let border = if err.is_some() { kit::RED } else { crate::theme::border2(p) };
        egui::Frame::new().fill(p.bg2).stroke(Stroke::new(1.0, border)).corner_radius(7).inner_margin(egui::Margin::symmetric(8, 2)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            // Top aligned: a long pattern wraps, the slashes and flags stay on its first line.
            ui.horizontal_top(|ui| {
                // Beside another tool the flags stand closer and leave more to the pattern.
                let gap = if ui.available_width() < 440.0 { 0.0 } else { 4.0 };
                ui.spacing_mut().item_spacing.x = gap;
                field_mark(ui, p, "/");
                // The closing slash and five flags, each with the gap before it.
                let flags_w = MARK_W + 5.0 * 26.0 + 6.0 * gap;
                let w = (ui.available_width() - flags_w).max(80.0);
                let toks = self.toks.clone();
                let hover = self.hover_tok;
                let (pp, espan) = (*p, err.as_ref().and_then(|e| e.span));
                let mut lay = move |ui: &egui::Ui, buf: &dyn egui::TextBuffer, wrap: f32| {
                    let mut job = pattern_job(buf.as_str(), &toks, hover, espan, &pp);
                    job.wrap.max_width = wrap;
                    // A pattern has no words: breaking after "-" or "?" left the first line half empty.
                    job.wrap.break_anywhere = true;
                    ui.fonts_mut(|f| f.layout_job(job))
                };
                let te = if self.flags.x { egui::TextEdit::multiline(&mut self.pattern).desired_rows(1) } else { egui::TextEdit::singleline(&mut self.pattern).align(egui::Align2::LEFT_CENTER) };
                let te = te
                    .align(egui::Align2::LEFT_CENTER)
                    .id(wid("tbre-pat"))
                    .font(egui::FontId::monospace(14.0))
                    .frame(field_frame())
                    .min_size(Vec2::new(0.0, FIELD_H))
                    .desired_width(w)
                    .hint_text(RichText::new(t("Biểu thức chính quy, ví dụ (\\w+)@(\\w+)\\.com")).size(12.5))
                    .layouter(&mut lay);
                let r = field_scroll(ui, "tbre-pat-scroll", w, te);
                if r.changed() {
                    self.sel = None;
                    self.remember_pending = false;
                    self.mark();
                }
                if r.lost_focus() {
                    self.remember_pattern();
                }
                field_mark(ui, p, "/");
                let mut changed = false;
                let f = &mut self.flags;
                for (on, c, tip) in [
                    (&mut f.i, "i", t("i — không phân biệt hoa/thường (Alt+I)")),
                    (&mut f.m, "m", t("m — đa dòng: ^ và $ khớp đầu/cuối mỗi dòng (Alt+M)")),
                    (&mut f.s, "s", t("s — dấu chấm khớp cả xuống dòng (Alt+S)")),
                    (&mut f.x, "x", t("x — bỏ qua khoảng trắng, cho phép chú thích # (Alt+X)")),
                    (&mut f.u, "U", t("U — đảo tham lam/lười: * thành lười, *? thành tham (Alt+U)")),
                ] {
                    if flag_chip(ui, p, c, *on).on_hover_text(tip).clicked() {
                        *on = !*on;
                        changed = true;
                    }
                }
                if changed {
                    self.mark();
                }
            });
        });
    }

    fn template_row(&mut self, ui: &mut egui::Ui, p: &Palette) {
        egui::Frame::new().fill(p.bg2).stroke(Stroke::new(1.0, crate::theme::border2(p))).corner_radius(7).inner_margin(egui::Margin::symmetric(8, 2)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                field_mark(ui, p, "→");
                let pp = *p;
                let mut lay = move |ui: &egui::Ui, buf: &dyn egui::TextBuffer, wrap: f32| {
                    let mut job = template_job(buf.as_str(), &pp);
                    job.wrap.max_width = wrap;
                    ui.fonts_mut(|f| f.layout_job(job))
                };
                let w = ui.available_width();
                let te = egui::TextEdit::singleline(&mut self.tpl)
                    .align(egui::Align2::LEFT_CENTER)
                    .id(wid("tbre-tpl"))
                    .font(egui::FontId::monospace(14.0))
                    .frame(field_frame())
                    .min_size(Vec2::new(0.0, FIELD_H))
                    .desired_width(w)
                    .hint_text(RichText::new(t("Chuỗi thay thế: $1, ${tên}, $0 (cả kết quả), $$ (dấu $)")).size(12.5))
                    .layouter(&mut lay);
                let r = field_scroll(ui, "tbre-tpl-scroll", w, te);
                if r.changed() {
                    self.mark();
                }
            });
        });
        if let Some(f) = self.found() {
            // A line or two at most: a template with many wrong references must not push the
            // panels down; hovering lists them all.
            let ws = template_warnings(&self.tpl, f.names.len(), &f.names);
            let show = if low(ui) { 1 } else { 2 };
            let col = hue(p, 0x9a6700, 0xe3b341);
            for (i, w) in ws.iter().take(show).enumerate() {
                ui.horizontal(|ui| {
                    crate::icons::show(ui, "alert", 14.0, col);
                    let more = if i + 1 == show && ws.len() > show { format!(" · {}", tf(format!("và {} cảnh báo nữa", ws.len() - show))) } else { String::new() };
                    ui.label(RichText::new(format!("{}{}", w, more)).size(12.0).color(col)).on_hover_text(ws.join("\n"));
                });
            }
        }
        self.template_chips(ui, p);
    }

    /// Chips under the template: click one to insert $0 or a group's reference at the cursor;
    /// hovering shows what it gives for the selected (or first) match.
    fn template_chips(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let Some(f) = self.found() else { return };
        let refs = group_refs(&f.names);
        let hit = self.sel.and_then(|k| f.hits.get(k)).or(f.hits.first()).cloned();
        let names = f.names.clone();
        let mut ins = None;
        let max_h = if low(ui) { CHIP_H } else { CHIPS_H };
        chip_rows(ui, "tbre-tpl-chips", max_h, |ui| {
            ui.label(RichText::new(t("Chèn:")).size(12.0).color(p.fg3));
            for (g, r) in refs.iter().enumerate() {
                let col = if g == 0 { p.accent } else { group_color(p, g - 1) };
                let label = match names.get(g.wrapping_sub(1)).cloned().flatten() {
                    Some(n) if g > 0 => format!("{} {}", g, n),
                    _ => r.clone(),
                };
                let resp = chip(ui, &label, col, "", p.fg3, col.gamma_multiply(if p.dark { 0.18 } else { 0.10 }));
                let val = hit.as_ref().and_then(|h| {
                    let (a, b) = if g == 0 { (h.start, h.end) } else { (*h.groups.get(g - 1)?)? };
                    self.text.get(a..b).map(str::to_string)
                });
                let tip = match val {
                    Some(v) => tf(format!("Chèn {} — ở kết quả đang chọn: “{}”", r, v.chars().take(80).collect::<String>())),
                    None => tf(format!("Chèn {}", r)),
                };
                if resp.on_hover_text(tip).clicked() {
                    ins = Some(r.clone());
                }
            }
            let resp = chip(ui, "$$", p.fg2, "", p.fg3, p.bg3).on_hover_text(t("Chèn dấu $ thật"));
            if resp.clicked() {
                // "$$" gives one $; a lone $ before a letter or digit would read as a group.
                ins = Some("$$".to_string());
            }
        });
        if let Some(s) = ins {
            insert_at_cursor(ui.ctx(), wid("tbre-tpl"), &mut self.tpl, &s, true);
            self.mark();
        }
    }

    fn status_line(&mut self, ui: &mut egui::Ui, p: &Palette) {
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            if self.stopped {
                crate::icons::show(ui, "info", 14.0, p.fg3);
                ui.label(RichText::new(t("Đã dừng tìm.")).size(12.5).color(p.fg2));
                if ui.link(RichText::new(t("Chạy lại")).size(12.5).color(p.accent)).clicked() {
                    self.mark();
                }
                self.undo_link(ui, p);
                return;
            }
            self.status_text(ui, p);
            self.undo_link(ui, p);
            // After the text, so nothing moves when it comes and goes.
            let secs = ui.input(|i| i.time) - self.started;
            if self.busy() && self.in_flight.load(Ordering::SeqCst) && secs > SLOW_AFTER {
                ui.add(egui::Spinner::new().size(12.0).color(p.accent));
                ui.label(RichText::new(format!("{} {:.0} s", t("Đang tìm…"), secs)).size(12.0).color(p.fg3));
                if ui.link(RichText::new(t("Dừng tìm")).size(12.5).color(p.accent)).on_hover_text(t("Bỏ lần tìm này; sửa mẫu hoặc văn bản sẽ tìm lại")).clicked() {
                    self.stop_search();
                }
            }
        });
    }

    /// After loading a saved, recent or library pattern: a link that brings back what it replaced.
    fn undo_link(&mut self, ui: &mut egui::Ui, p: &Palette) {
        if self.load_undo.is_some() && ui.link(RichText::new(t("Hoàn tác nạp mẫu")).size(12.5).color(p.accent)).on_hover_text(t("Trả lại mẫu, cờ, chuỗi thay thế và các ca kiểm thử trước khi nạp; bấm lần nữa để quay lại mẫu vừa nạp")).clicked() {
            self.undo_load();
        }
    }

    /// The status line's text: the error, or what was found.
    fn status_text(&self, ui: &mut egui::Ui, p: &Palette) {
        if let Some(e) = self.error() {
            crate::icons::show(ui, "alert", 14.0, kit::RED);
            let pos = if e.span.is_some() { tf(format!("Lỗi ở dòng {}, cột {}: ", e.line, e.col)) } else { t("Lỗi: ").to_string() };
            let r = ui.add(egui::Label::new(RichText::new(format!("{}{}", pos, e.msg)).size(12.5).color(kit::RED)).sense(Sense::click()));
            if let Some((a, b)) = e.span {
                if r.on_hover_text(t("Bấm để tới chỗ lỗi trong mẫu")).on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                    self.select_in_pattern(ui.ctx(), a, b);
                }
            }
            return;
        }
        if self.pattern.is_empty() {
            ui.label(RichText::new(t("Nhập mẫu để bắt đầu.")).size(12.0).color(p.fg3));
            return;
        }
        let Some(d) = &self.done else { return };
        let Ok(f) = &d.res else { return };
        let ok = if f.total > 0 { kit::GREEN } else { p.fg3 };
        crate::icons::show(ui, if f.total > 0 { "ok" } else { "info" }, 14.0, ok);
        let count = if f.capped { tf(format!("Tìm thấy ≥ {} kết quả", f.total)) } else { tf(format!("Tìm thấy {} kết quả", f.total)) };
        ui.label(RichText::new(count).size(12.5).color(p.fg));
        let mut extra = vec![tf(format!("nhóm bắt: {}", f.names.len()))];
        if f.total > f.hits.len() {
            extra.push(tf(format!("hiển thị {} đầu tiên", f.hits.len())));
        }
        if let Some(rep) = &f.replaced {
            extra.push(tf(format!("số chỗ thay: {}", rep.2)));
        }
        if let Some(pc) = &f.pieces {
            extra.push(tf(format!("số phần: {}", pc.1)));
        }
        extra.push(format!("{:.1} ms", d.ms));
        ui.label(RichText::new(format!("· {}", extra.join(" · "))).size(12.0).color(p.fg3));
    }

    fn body(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let full = ui.available_rect_before_wrap();
        let wide = full.width() >= 760.0;
        let gap = 10.0;
        let (a, b) = if wide {
            let x = full.left() + (full.width() - gap) * self.split;
            (egui::Rect::from_min_max(full.min, egui::pos2(x, full.bottom())), egui::Rect::from_min_max(egui::pos2(x + gap, full.top()), full.max))
        } else {
            let y = full.top() + (full.height() - gap) * self.split_v;
            (egui::Rect::from_min_max(full.min, egui::pos2(full.right(), y)), egui::Rect::from_min_max(egui::pos2(full.left(), y + gap), full.max))
        };
        // Narrow: three stacked panels would be too low to use (they drew over each other), so the
        // output of Replace / Split becomes a tab of the lower one.
        let out = !wide && self.mode != Mode::Match;
        ui.scope_builder(egui::UiBuilder::new().max_rect(a), |ui| {
            ui.shrink_clip_rect(a.expand(1.0));
            if wide {
                self.left(ui, p)
            } else {
                self.text_panel(ui, p)
            }
        });
        ui.scope_builder(egui::UiBuilder::new().max_rect(b), |ui| {
            ui.shrink_clip_rect(b.expand(1.0));
            self.right(ui, p, out)
        });
        self.splitter(ui, p, full, gap, wide);
        ui.advance_cursor_after_rect(full);
    }

    /// The gap between the text and the lists: drag it to share the room, double-click to reset.
    fn splitter(&mut self, ui: &mut egui::Ui, p: &Palette, full: egui::Rect, gap: f32, wide: bool) {
        let bar = if wide {
            let x = full.left() + (full.width() - gap) * self.split;
            egui::Rect::from_min_max(egui::pos2(x, full.top()), egui::pos2(x + gap, full.bottom()))
        } else {
            let y = full.top() + (full.height() - gap) * self.split_v;
            egui::Rect::from_min_max(egui::pos2(full.left(), y), egui::pos2(full.right(), y + gap))
        };
        let r = ui.interact(bar, wid("tbre-split"), Sense::click_and_drag());
        if r.hovered() || r.dragged() {
            ui.ctx().set_cursor_icon(if wide { egui::CursorIcon::ResizeHorizontal } else { egui::CursorIcon::ResizeVertical });
            let c = bar.center();
            let grip = Vec2::new(3.0, 48.0);
            ui.painter().rect_filled(egui::Rect::from_center_size(c, if wide { grip } else { grip.yx() }), 1.5, p.accent);
        }
        if let (true, Some(pos)) = (r.dragged(), r.interact_pointer_pos()) {
            if wide {
                self.split = ((pos.x - full.left() - gap / 2.0) / (full.width() - gap).max(1.0)).clamp(0.3, 0.7);
            } else {
                self.split_v = ((pos.y - full.top() - gap / 2.0) / (full.height() - gap).max(1.0)).clamp(0.25, 0.75);
            }
        }
        if r.double_clicked() {
            (self.split, self.split_v) = (SPLIT, SPLIT_V);
        }
        if r.drag_stopped() || r.double_clicked() {
            self.session_seen = (self.session_seen.0, ui.input(|i| i.time), false);
        }
    }

    fn left(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let full = ui.max_rect();
        let lower = self.mode != Mode::Match;
        let (ra, rb) = if lower {
            let y = full.top() + (full.height() - 8.0) * 0.5;
            (egui::Rect::from_min_max(full.min, egui::pos2(full.right(), y)), Some(egui::Rect::from_min_max(egui::pos2(full.left(), y + 8.0), full.max)))
        } else {
            (full, None)
        };
        ui.scope_builder(egui::UiBuilder::new().max_rect(ra), |ui| self.text_panel(ui, p));
        if let Some(rb) = rb {
            ui.scope_builder(egui::UiBuilder::new().max_rect(rb), |ui| {
                let h = ui.available_height();
                Self::panel_frame(p).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.set_height((h - 18.0).max(60.0));
                    self.output(ui, p);
                });
            });
        }
    }

    fn panel_frame(p: &Palette) -> egui::Frame {
        egui::Frame::new().fill(p.bg).stroke(Stroke::new(1.0, p.border)).corner_radius(8).inner_margin(egui::Margin::symmetric(10, 8))
    }

    fn panel_head(ui: &mut egui::Ui, p: &Palette, title: &str, extra: &str, add: impl FnOnce(&mut egui::Ui)) {
        ui.horizontal(|ui| {
            ui.set_min_height(30.0);
            ui.label(RichText::new(title).family(crate::theme::semibold()).size(13.0));
            // The buttons first: the counts get what is left, and may be cut short.
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                add(ui);
                if !extra.is_empty() && ui.available_width() > 24.0 {
                    ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                        ui.add(egui::Label::new(RichText::new(extra).size(11.5).color(p.fg3)).truncate());
                    });
                }
            });
        });
    }

    fn text_panel(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let h = ui.available_height();
        Self::panel_frame(p).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.set_height((h - 18.0).max(60.0));
            if self.counts.0 != self.gen {
                self.counts = (self.gen, self.text.chars().count(), self.text.lines().count().max(1));
            }
            let (n, lines) = (self.counts.1, self.counts.2);
            let info = if n == 0 { String::new() } else { tf(format!("{} ký tự · {} dòng", crate::tb_table::fmt_count(n), crate::tb_table::fmt_count(lines))) };
            let mut clear = false;
            let mut copy = false;
            let mut undo = false;
            let mut open = false;
            let can_undo = self.text_undo.is_some();
            // The selected part of the test text (char range), for "insert as a literal".
            let text_sel = egui::TextEdit::load_state(ui.ctx(), wid("tbre-text")).and_then(|st| st.cursor.char_range()).map(|r| {
                let (a, b) = (r.primary.index.0, r.secondary.index.0);
                (a.min(b), a.max(b))
            });
            let text_sel = text_sel.filter(|(a, b)| a < b && *b <= n);
            let mut esc = false;
            Self::panel_head(ui, p, t("Văn bản thử"), &info, |ui| {
                if ui.add_enabled(n > 0, |ui: &mut egui::Ui| kit::icon_btn(ui, p, "trash", t("Xoá văn bản (có thể hoàn tác)"))).clicked() {
                    clear = true;
                }
                if can_undo && kit::icon_btn(ui, p, "history", t("Hoàn tác: trả lại văn bản trước đó")).clicked() {
                    undo = true;
                }
                if ui.add_enabled(n > 0, |ui: &mut egui::Ui| kit::icon_btn(ui, p, "copy", t("Sao chép văn bản"))).clicked() {
                    copy = true;
                }
                if kit::icon_btn(ui, p, "folder", t("Mở tệp văn bản (Ctrl+O)")).clicked() {
                    open = true;
                }
                let r = ui.add_enabled_ui(text_sel.is_some(), |ui| kit::icon_btn(ui, p, "regex", t("Chèn đoạn đang bôi đen vào mẫu, các ký tự đặc biệt đã được thoát")));
                if r.inner.on_disabled_hover_text(t("Bôi đen một đoạn trong văn bản thử để chèn nó vào mẫu")).clicked() {
                    esc = true;
                }
                let has = self.found().is_some_and(|f| !f.hits.is_empty());
                if has {
                    if kit::icon_btn(ui, p, "chevron-right", t("Kết quả tiếp (F3)")).clicked() {
                        self.step(1);
                    }
                    if kit::icon_btn(ui, p, "chevron-left", t("Kết quả trước (Shift+F3)")).clicked() {
                        self.step(-1);
                    }
                    if let (Some(k), Some(f)) = (self.sel, self.found()) {
                        ui.label(RichText::new(format!("{} / {}", k + 1, f.hits.len())).size(11.5).color(p.fg2));
                    }
                }
            });
            if clear && !self.text.is_empty() {
                self.text_undo = Some((std::mem::take(&mut self.text), std::mem::take(&mut self.text_file)));
                self.sel = None;
                self.mark();
            }
            if undo {
                self.undo_text();
            }
            if open {
                self.pick_file(ui.ctx());
            }
            if copy {
                ui.ctx().copy_text(self.text.clone());
                kit::toast(ui.ctx(), kit::Kind::Ok, t("Đã sao chép"));
            }
            if let (true, Some((a, b))) = (esc, text_sel) {
                const MAX_LIT: usize = 5_000;
                let piece: String = self.text.chars().skip(a).take((b - a).min(MAX_LIT)).collect();
                let lit = escape_literal(&piece, self.flags.x);
                let ctx = ui.ctx().clone();
                insert_at_cursor(&ctx, wid("tbre-pat"), &mut self.pattern, &lit, true);
                self.mark();
                if b - a > MAX_LIT {
                    kit::toast(&ctx, kit::Kind::Info, tf(format!("Chỉ chèn {} ký tự đầu của đoạn đã chọn", MAX_LIT)));
                }
            }
            if self.text.len() > 2_000_000 {
                ui.label(RichText::new(t("Văn bản lớn: gõ có thể chậm; chỉ tô màu các kết quả đầu tiên.")).size(11.5).color(p.fg3));
            }
            let id = wid("tbre-text");
            // Programmatic selection: put the text cursor over the chosen match.
            let sel_hit = self.sel.and_then(|k| self.found().and_then(|f| f.hits.get(k)).cloned());
            let by_sel = std::mem::take(&mut self.reveal_text);
            let goto = self.reveal_span.take().or_else(|| sel_hit.filter(|_| by_sel).map(|h| (h.cs, h.ce)));
            if let Some((a, b)) = goto {
                let mut st = egui::TextEdit::load_state(ui.ctx(), id).unwrap_or_default();
                st.cursor.set_char_range(Some(CCursorRange::two(CCursor::new(a), CCursor::new(b))));
                egui::TextEdit::store_state(ui.ctx(), id, st);
            }
            // Results for an older text still colour it (`text_job` skips spans that no longer
            // fit), so typing does not make the colours blink while the worker catches up.
            let hits: &[Hit] = match &self.done {
                Some(Done { res: Ok(f), .. }) => &f.hits,
                _ => &[],
            };
            let sel = self.sel;
            let pp = *p;
            // Colouring the whole text again on every frame would make a big text sluggish even when
            // nothing changes: the job is kept until the text, the results, the selection, the
            // theme or the width change (egui keeps the layout of an equal job).
            let key = (self.done.as_ref().map_or(0, |d| d.gen), sel, p.dark);
            let mut cache = self.text_job.take();
            let mut lay = |ui: &egui::Ui, buf: &dyn egui::TextBuffer, wrap: f32| {
                if let Some((_, _, job)) = cache.as_ref().filter(|(k, w, j)| *k == key && *w == wrap && j.text == buf.as_str()) {
                    return ui.fonts_mut(|f| f.layout_job(job.clone()));
                }
                let mut job = text_job(buf.as_str(), hits, sel, &pp);
                job.wrap.max_width = wrap;
                cache = Some((key, wrap, job.clone()));
                ui.fonts_mut(|f| f.layout_job(job))
            };
            let mut clicked_at = None;
            let mut changed = false;
            egui::Frame::new().fill(p.bg2).corner_radius(6).inner_margin(6).show(ui, |ui| {
                egui::ScrollArea::vertical().id_salt("tbre-text-scroll").auto_shrink(false).min_scrolled_height(0.0).show(ui, |ui| {
                    let out = egui::TextEdit::multiline(&mut self.text)
                        .id(id)
                        .font(mono())
                        .frame(egui::Frame::NONE)
                        .desired_width(f32::INFINITY)
                        .desired_rows(1)
                        .min_size(ui.available_size())
                        .hint_text(t("Dán hoặc gõ văn bản cần kiểm tra…"))
                        .layouter(&mut lay)
                        .show(ui);
                    changed = out.response.changed();
                    if out.response.clicked() {
                        clicked_at = out.cursor_range.map(|r| r.primary.index.0);
                    }
                    // Zero-width matches have no text to colour: draw a thin bar.
                    let mut shown = 0;
                    let nchars = n;
                    let below = ui.clip_rect().bottom();
                    for h in hits.iter().filter(|h| h.start == h.end) {
                        if shown > 2000 {
                            break;
                        }
                        shown += 1;
                        if h.cs > nchars {
                            continue;
                        }
                        let r = out.galley.pos_from_cursor(CCursor::new(h.cs)).translate(out.galley_pos.to_vec2());
                        // In order: the rest is further down, out of view.
                        if r.top() > below {
                            break;
                        }
                        ui.painter().vline(r.left(), r.y_range(), Stroke::new(2.0, p.accent.gamma_multiply(0.8)));
                    }
                    if let Some((a, _)) = goto {
                        let r = out.galley.pos_from_cursor(CCursor::new(a)).translate(out.galley_pos.to_vec2());
                        ui.scroll_to_rect(r.expand(20.0), Some(egui::Align::Center));
                    }
                });
            });
            self.text_job = cache;
            // A click in the text selects the match under it.
            // Between two matches that touch, the one after the cursor.
            let clicked = clicked_at.and_then(|c| hits.iter().position(|h| h.cs <= c && c < h.ce).or_else(|| hits.iter().position(|h| h.cs <= c && c <= h.ce)));
            if changed {
                self.mark();
            } else if let Some(k) = clicked {
                {
                    self.sel = Some(k);
                    self.reveal_list = true;
                }
            }
        });
    }

    /// The output of Replace or Split, inside a panel.
    fn output(&mut self, ui: &mut egui::Ui, p: &Palette) {
        if self.mode == Mode::Replace {
            self.replace_body(ui, p)
        } else {
            self.split_body(ui, p)
        }
    }

    fn replace_body(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let rep = self.found().and_then(|f| f.replaced.clone());
        let mut copy = false;
        let mut apply = false;
        // Only results of the current text can replace it.
        let current = self.fresh();
        let cut = rep.as_ref().is_some_and(|r| r.3);
        let mut list = self.list_out;
        let title = if list { t("Danh sách") } else { t("Kết quả thay thế") };
        Self::panel_head(ui, p, title, "", |ui| {
            if rep.is_some() {
                let tip = if cut { t("Sao chép kết quả (phần đầu, đã bị cắt)") } else { t("Sao chép kết quả") };
                if kit::icon_btn(ui, p, "copy", tip).clicked() {
                    copy = true;
                }
            }
            if rep.is_some() && current {
                // A cut output would lose the end of the text: not offered as the new text.
                let r = ui.add_enabled(!cut, |ui: &mut egui::Ui| kit::icon_btn(ui, p, "check", t("Dùng kết quả làm văn bản thử (có thể hoàn tác)")));
                if r.on_disabled_hover_text(t("Kết quả quá lớn nên đã bị cắt: không thể dùng làm văn bản thử")).clicked() {
                    apply = true;
                }
            }
            // Right to left: the switch sits left of the buttons.
            kit::seg(ui, p, &mut list, &[(false, t("Thay trong văn bản")), (true, t("Liệt kê"))]);
        });
        if list != self.list_out {
            self.list_out = list;
            self.mark();
        }
        if list && ui.available_height() > 140.0 {
            ui.label(RichText::new(t("Mỗi kết quả một dòng theo chuỗi thay thế (để trống = cả kết quả); phần còn lại của văn bản bị bỏ.")).size(11.5).color(p.fg3));
        }
        if let (true, false, Some(r)) = (apply, cut, &rep) {
            self.text_undo = Some((std::mem::replace(&mut self.text, r.0.clone()), self.text_file));
            self.sel = None;
            self.mark();
            let msg = if self.list_out { tf(format!("Văn bản thử giờ là danh sách {} kết quả", r.2)) } else { tf(format!("Đã thay {} chỗ trong văn bản thử", r.2)) };
            kit::toast(ui.ctx(), kit::Kind::Ok, msg);
            return;
        }
        let Some(rep) = rep else {
            nothing(ui, p, "text", t("Kết quả thay thế hiện ở đây."), "");
            return;
        };
        let (full, spans) = (&rep.0, &rep.1);
        if copy {
            ui.ctx().copy_text(full.clone());
            kit::toast(ui.ctx(), kit::Kind::Ok, t("Đã sao chép"));
        }
        if cut {
            ui.label(RichText::new(tf(format!("Kết quả vượt {} MB nên đã bị cắt; số chỗ thay vẫn được đếm đủ.", MAX_OUT >> 20))).size(11.5).color(hue(p, 0x9a6700, 0xe3b341)));
        }
        // Only the start of a huge output is laid out.
        let out: &str = if full.len() > SHOW_OUT {
            let mut e = SHOW_OUT;
            while !full.is_char_boundary(e) {
                e -= 1;
            }
            ui.label(RichText::new(tf(format!("Chỉ hiện {} MB đầu của kết quả; nút sao chép lấy đủ.", SHOW_OUT >> 20))).size(11.5).color(p.fg3));
            &full[..e]
        } else {
            full
        };
        let pp = *p;
        let key = (self.done.as_ref().map_or(0, |d| d.gen), p.dark);
        let mut cache = self.rep_job.take();
        let mut lay = |ui: &egui::Ui, buf: &dyn egui::TextBuffer, wrap: f32| {
            if let Some((_, _, job)) = cache.as_ref().filter(|(k, w, j)| *k == key && *w == wrap && j.text == buf.as_str()) {
                return ui.fonts_mut(|f| f.layout_job(job.clone()));
            }
            let mut job = spans_job(buf.as_str(), spans, &pp);
            job.wrap.max_width = wrap;
            cache = Some((key, wrap, job.clone()));
            ui.fonts_mut(|f| f.layout_job(job))
        };
        egui::Frame::new().fill(p.bg2).corner_radius(6).inner_margin(6).show(ui, |ui| {
            egui::ScrollArea::vertical().id_salt("tbre-rep-scroll").auto_shrink(false).min_scrolled_height(0.0).show(ui, |ui| {
                let mut s: &str = out;
                ui.add(egui::TextEdit::multiline(&mut s).font(mono()).frame(egui::Frame::NONE).desired_width(f32::INFINITY).desired_rows(1).layouter(&mut lay));
            });
        });
        self.rep_job = cache;
    }

    fn split_body(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let pieces = self.found().and_then(|f| f.pieces.clone());
        let mut copy = None;
        let info = pieces.as_ref().map_or(String::new(), |pc| tf(format!("số phần: {}", pc.1)));
        Self::panel_head(ui, p, t("Các phần sau khi tách"), &info, |ui| {
            if pieces.is_some() {
                if kit::icon_btn(ui, p, "brackets", t("Sao chép dạng mảng JSON")).clicked() {
                    copy = Some(true);
                }
                if kit::icon_btn(ui, p, "copy", t("Sao chép, mỗi phần một dòng")).clicked() {
                    copy = Some(false);
                }
            }
        });
        let Some(pc) = pieces else {
            nothing(ui, p, "list", t("Các phần tách được hiện ở đây."), "");
            return;
        };
        let v = &pc.0;
        if let Some(json) = copy {
            let s = if json { serde_json::to_string_pretty(v).unwrap_or_default() } else { v.join("\n") };
            ui.ctx().copy_text(s);
            copied(ui.ctx(), v.len(), pc.1);
        }
        // Painted rows of an exact height: as `ui.horizontal` rows they came out higher than
        // `show_rows` was told, and the last pieces of a long list could not be scrolled to.
        let row_h = 24.0;
        let num_w = mono_w(ui, &"0".repeat(v.len().saturating_sub(1).to_string().len().max(2)), MONO);
        egui::ScrollArea::vertical().id_salt("tbre-split-scroll").auto_shrink(false).min_scrolled_height(0.0).show_rows(ui, row_h, v.len(), |ui, range| {
            for k in range {
                let s = &v[k];
                let (rect, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), row_h), Sense::click());
                let (hv, _) = kit::anim(ui, &resp);
                let painter = ui.painter_at(rect);
                if hv > 0.0 {
                    painter.rect_filled(rect, 5.0, p.bg2.gamma_multiply(hv));
                }
                let cy = rect.center().y;
                painter.text(egui::pos2(rect.left() + 6.0 + num_w, cy), egui::Align2::RIGHT_CENTER, k.to_string(), mono(), p.fg3);
                let x = rect.left() + 6.0 + num_w + 14.0;
                if s.is_empty() {
                    painter.text(egui::pos2(x, cy), egui::Align2::LEFT_CENTER, t("(rỗng)"), egui::FontId::proportional(12.5), p.fg3);
                } else {
                    let shown = elide_mono(ui, &one_line(s, 400), rect.right() - x - 6.0, MONO);
                    // The tint shows the spaces at both ends.
                    let g = ui.fonts_mut(|f| f.layout_no_wrap(shown, mono(), p.fg));
                    let r = egui::Rect::from_min_size(egui::pos2(x, cy - g.size().y / 2.0), g.size());
                    painter.rect_filled(r.expand2(Vec2::new(2.0, 1.0)), 3.0, p.bg3);
                    painter.galley(r.min, g, p.fg);
                }
                resp.context_menu(|ui| {
                    if ui.button(t("Sao chép giá trị")).clicked() {
                        ui.ctx().copy_text(s.clone());
                        ui.close();
                    }
                });
                if !s.is_empty() {
                    resp.on_hover_text(RichText::new(s.chars().take(1200).collect::<String>()).font(mono()));
                }
            }
        });
    }

    /// The lists; `out`: also the output of Replace / Split, as the first tab (narrow windows).
    fn right(&mut self, ui: &mut egui::Ui, p: &Palette, out: bool) {
        // The pattern may have changed earlier in this frame (typed into, a cheat-sheet item or
        // a selection inserted): the explanation's byte spans must follow it before the panels
        // slice the pattern with them (a shorter pattern made the Explain tab panic).
        self.ensure_toks();
        let h = ui.available_height();
        Self::panel_frame(p).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.set_height((h - 18.0).max(60.0));
            // No count while there is none to give (no pattern, an error, the first search), nor
            // where it would only cut the names short.
            let counts = ui.available_width() > 400.0;
            let label = match self.found() {
                Some(f) if counts => tf(format!("Kết quả ({})", f.total)),
                _ => t("Các kết quả").to_string(),
            };
            // None: the output tab.
            let mut tab = if out && self.out_tab { None } else { Some(self.side) };
            ui.horizontal(|ui| {
                let tests = if self.cases.is_empty() || !counts { t("Kiểm thử").to_string() } else { tf(format!("Kiểm thử ({})", self.cases.len())) };
                let mut items = vec![(Some(Side::Matches), label.as_str()), (Some(Side::Lines), t("Từng dòng")), (Some(Side::Tests), tests.as_str()), (Some(Side::Explain), t("Giải thích"))];
                if out {
                    items.insert(0, (None, if self.mode == Mode::Replace { t("Thay thế") } else { t("Tách") }));
                }
                kit::tabs(ui, p, &mut tab, &items);
            });
            if out {
                self.out_tab = tab.is_none();
            }
            // Only the explanation keeps a part of the pattern lit.
            if tab != Some(Side::Explain) || self.explain_tree {
                self.hover_tok = None;
            }
            let Some(side) = tab else {
                self.output(ui, p);
                return;
            };
            if side != self.side {
                let need = side == Side::Lines && self.found().is_some_and(|f| f.lines.is_none());
                self.side = side;
                if need {
                    self.mark();
                }
            }
            ui.add_space(4.0);
            match self.side {
                Side::Matches => self.match_list(ui, p),
                Side::Lines => self.line_list(ui, p),
                Side::Tests => self.tests_panel(ui, p),
                Side::Explain => {
                    if !self.toks.is_empty() {
                        let mut tree = self.explain_tree;
                        ui.horizontal(|ui| {
                            kit::seg(ui, p, &mut tree, &[(false, t("Từng phần")), (true, t("Cây nhóm"))]);
                            if tree {
                                ui.label(RichText::new(self.tree_note()).size(11.5).color(p.fg3));
                            }
                        });
                        self.explain_tree = tree;
                        ui.add_space(4.0);
                    }
                    if self.explain_tree && !self.toks.is_empty() {
                        self.group_tree_view(ui, p)
                    } else {
                        self.explain_list(ui, p)
                    }
                }
            }
        });
    }

    /// No pattern yet: common patterns to try with one click, with their sample text.
    fn quick_start(&mut self, ui: &mut egui::Ui, p: &Palette) {
        ui.label(RichText::new(t("Bắt đầu nhanh")).family(crate::theme::semibold()));
        ui.add(egui::Label::new(RichText::new(t("Gõ mẫu vào ô trên cùng, hoặc chọn một mẫu thông dụng để thử.")).size(12.0).color(p.fg3)).wrap());
        let mut pick = None;
        egui::ScrollArea::vertical().id_salt("tbre-quick").auto_shrink(false).min_scrolled_height(0.0).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 2.0;
            for (k, (name, pat, fl, _)) in LIBRARY.iter().enumerate() {
                if lib_row(ui, p, t(name), pat, fl).on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                    pick = Some(k);
                }
            }
        });
        if let Some(k) = pick {
            self.use_library(k);
        }
    }

    fn match_list(&mut self, ui: &mut egui::Ui, p: &Palette) {
        if self.pattern.is_empty() {
            self.quick_start(ui, p);
            return;
        }
        if self.error().is_some() {
            nothing(ui, p, "alert", t("Sửa lỗi trong mẫu để xem kết quả."), "");
            return;
        }
        let reveal_list = std::mem::take(&mut self.reveal_list);
        let cur_sel = self.sel;
        let Some(f) = self.found() else {
            if self.stopped {
                nothing(ui, p, "info", t("Đã dừng tìm."), "");
            } else {
                kit::skeleton(ui, p, 4);
            }
            return;
        };
        if f.hits.is_empty() {
            if self.text.is_empty() {
                nothing(ui, p, "text", t("Chưa có văn bản thử."), t("Dán hoặc gõ văn bản để xem mẫu khớp ở đâu."));
                return;
            }
            // Often only a flag is missing: say which, with a button that turns it on.
            let hints = if self.fresh() { f.hints.clone() } else { Vec::new() };
            nothing(ui, p, "search", t("Không có kết quả nào khớp."), if hints.is_empty() { "" } else { t("Sẽ có kết quả nếu bật thêm cờ:") });
            let mut on = None;
            if !hints.is_empty() {
                ui.add_space(4.0);
                kit::centered_row(ui, |ui| {
                    for c in &hints {
                        if kit::btn(ui, p, "", &tf(format!("Bật cờ {}", c))).clicked() {
                            on = Some(*c);
                        }
                    }
                });
            }
            if let Some(c) = on {
                self.toggle_flag(c);
            }
            return;
        }
        let text = &self.text;
        let names = &f.names;
        let rows = &self.rows;
        let hits = &f.hits;
        let mut hide = self.hide_groups;
        let mut legend_pick: Option<usize> = None;
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            if kit::btn(ui, p, "copy", t("Sao chép tất cả")).on_hover_text(t("Mỗi kết quả một dòng")).clicked() {
                let all: Vec<&str> = hits.iter().filter_map(|h| text.get(h.start..h.end)).collect();
                ui.ctx().copy_text(all.join("\n"));
                copied(ui.ctx(), hits.len(), f.total);
            }
            if kit::btn(ui, p, "brackets", "JSON").on_hover_text(t("Sao chép kết quả và nhóm dạng JSON")).clicked() {
                let v: Vec<serde_json::Value> = hits
                    .iter()
                    .map(|h| {
                        let groups: Vec<serde_json::Value> = h
                            .groups
                            .iter()
                            .enumerate()
                            .map(|(g, s)| serde_json::json!({ "index": g + 1, "name": names.get(g).cloned().flatten(), "text": s.and_then(|(a, b)| text.get(a..b)) }))
                            .collect();
                        serde_json::json!({ "text": text.get(h.start..h.end), "start": h.cs, "end": h.ce, "groups": groups })
                    })
                    .collect();
                ui.ctx().copy_text(serde_json::to_string_pretty(&v).unwrap_or_default());
                copied(ui.ctx(), hits.len(), f.total);
            }
            if kit::btn(ui, p, "table", t("Bảng")).on_hover_text(t("Sao chép dạng bảng (TSV): mỗi kết quả một hàng, mỗi nhóm một cột — dán thẳng vào Excel / Google Sheets")).clicked() {
                ui.ctx().copy_text(hits_tsv(text, hits, names));
                if f.total > hits.len() {
                    copied(ui.ctx(), hits.len(), f.total);
                } else {
                    kit::toast(ui.ctx(), kit::Kind::Ok, tf(format!("Đã sao chép bảng {} hàng", hits.len())));
                }
            }
            if !names.is_empty() {
                let tip = if hide { t("Hiện một hàng cho mỗi nhóm bắt dưới từng kết quả") } else { t("Chỉ liệt kê kết quả, ẩn các hàng nhóm bắt") };
                let icon = if hide { "eye-off" } else { "eye" };
                if kit::icon_btn_on(ui, p, icon, tip, !hide).clicked() {
                    hide = !hide;
                }
            }
        });
        // The groups as a legend in the colours of the text: how many of the listed matches each
        // one took part in; a click selects the group in the pattern.
        // Left out where it would leave no room for the matches.
        let room = ui.available_height();
        if !names.is_empty() && room > 90.0 {
            let seen = group_presence(hits, names.len());
            chip_rows(ui, "tbre-legend", if room > 260.0 { CHIPS_H } else { CHIP_H }, |ui| {
                for g in 0..names.len().min(60) {
                    let col = group_color(p, g);
                    let label = match &names[g] {
                        Some(n) => format!("{} {}", g + 1, n),
                        None => format!("{}", g + 1),
                    };
                    // Both texts are read on the tinted chip, not on the panel behind it.
                    let bg = kit::mix(p.bg, col, if p.dark { 0.40 } else { 0.24 });
                    let faint = crate::theme::readable(p.fg2, bg, p.fg, 4.5);
                    let resp = chip(ui, &label, crate::theme::readable(col, bg, p.fg, 4.5), &format!("{}/{}", seen[g], hits.len()), faint, group_bg(p, g));
                    let name = names[g].as_deref().map_or(String::new(), |n| format!(" “{}”", n));
                    let tip = tf(format!("Nhóm #{}{}: có giá trị ở {} / {} kết quả đang liệt kê. Bấm để chọn nhóm trong mẫu.", g + 1, name, seen[g], hits.len()));
                    if resp.on_hover_text(tip).clicked() {
                        legend_pick = Some(g + 1);
                    }
                }
                if names.len() > 60 {
                    ui.label(RichText::new(tf(format!("… và {} nhóm nữa", names.len() - 60))).size(11.5).color(p.fg3));
                }
            });
        }
        ui.add_space(2.0);
        let small = egui::FontId::proportional(11.5);
        let glabel = |g: usize| match names.get(g).and_then(|n| n.as_deref()) {
            Some(n) => format!("{} · {}", g + 1, n),
            None => format!("{}", g + 1),
        };
        // The values of all groups start on one column, wide enough for the longest label (a very
        // long name is cut rather than squeezing the values).
        let gcap = (ui.available_width() * 0.4).max(40.0);
        let gcol = if hide { 18.0 } else { (0..names.len().min(200)).map(|g| ui.fonts_mut(|f| f.layout_no_wrap(glabel(g), small.clone(), p.fg).size().x)).fold(18.0f32, f32::max).min(gcap) };
        let row_h = 24.0;
        let mut pick = None;
        let mut sa = egui::ScrollArea::vertical().id_salt("tbre-matches").auto_shrink(false).min_scrolled_height(0.0);
        if reveal_list {
            if let Some(k) = cur_sel {
                if let Some(i) = rows.iter().position(|r| matches!(r, Row::Hit(x) if *x == k)) {
                    let cur = ui.ctx().data(|d| d.get_temp::<f32>(wid("tbre-matches-off"))).unwrap_or(0.0);
                    let y = i as f32 * (row_h + ui.spacing().item_spacing.y);
                    let vis = ui.available_height();
                    if y < cur || y > cur + vis - row_h * 2.0 {
                        sa = sa.vertical_scroll_offset((y - vis / 3.0).max(0.0));
                    }
                }
            }
        }
        let o = sa.show_rows(ui, row_h, rows.len(), |ui, range| {
            for i in range {
                let row = rows[i];
                let (k, g) = match row {
                    Row::Hit(k) => (k, None),
                    Row::Group(k, g) => (k, Some(g)),
                };
                let h = &hits[k];
                let sel = cur_sel == Some(k);
                let (rect, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), row_h), Sense::click());
                let (hv, _) = kit::anim(ui, &resp);
                if sel {
                    ui.painter().rect_filled(rect, 5.0, kit::accent_bg(p));
                } else if hv > 0.0 {
                    ui.painter().rect_filled(rect, 5.0, p.bg2.gamma_multiply(hv));
                }
                let painter = ui.painter_at(rect);
                let cy = rect.center().y;
                let get = |a: usize, b: usize| text.get(a..b).unwrap_or("");
                let value_x;
                let (val, span, col) = match g {
                    None => {
                        let bg = match_bg(p, k, false);
                        let chip = egui::Rect::from_min_size(egui::pos2(rect.left() + 4.0, cy - 9.0), Vec2::new(44.0, 18.0));
                        painter.rect_filled(chip, 4.0, bg);
                        painter.text(chip.center(), egui::Align2::CENTER_CENTER, format!("{}", k + 1), small.clone(), p.fg);
                        value_x = rect.left() + 56.0;
                        (get(h.start, h.end), Some((h.cs, h.ce)), p.fg)
                    }
                    Some(g) => {
                        let gc = group_color(p, g);
                        painter.circle_filled(egui::pos2(rect.left() + 20.0, cy), 4.0, gc);
                        let label = kit::elide(ui, &glabel(g), gcol + 0.5, 11.5);
                        painter.text(egui::pos2(rect.left() + 30.0, cy), egui::Align2::LEFT_CENTER, &label, small.clone(), gc);
                        value_x = rect.left() + 30.0 + gcol + 10.0;
                        match h.groups[g] {
                            Some((a, b)) => {
                                let cs = char_at(text, h.start, h.cs, a);
                                let ce = cs + get(a, b).chars().count();
                                (get(a, b), Some((cs, ce)), p.fg)
                            }
                            None => (t("(không tham gia)"), None, p.fg3),
                        }
                    }
                };
                let span_s = span.map_or(String::new(), |(a, b)| format!("{}–{}", a, b));
                let sw = if span_s.is_empty() { 0.0 } else { painter.text(egui::pos2(rect.right() - 6.0, cy), egui::Align2::RIGHT_CENTER, &span_s, small.clone(), p.fg3).width() + 12.0 };
                let room = rect.right() - 6.0 - sw - value_x;
                let shown = if val.is_empty() && span.is_some() { t("(chuỗi rỗng)").to_string() } else if !val.is_empty() && val.chars().take(300).all(|c| c == '\r') { "\\r".to_string() } else { one_line(val, 300) };
                // "(empty)" and "(took no part)" are notes, not text that was matched: not in monospace.
                let vfont = if span.is_none() || val.is_empty() { egui::FontId::proportional(12.5) } else { mono() };
                let shown = kit::elide_with(&shown, room, |s| ui.fonts_mut(|f| f.layout_no_wrap(s.to_string(), vfont.clone(), p.fg).size().x));
                let vc = if val.is_empty() { p.fg3 } else { col };
                painter.text(egui::pos2(value_x, cy), egui::Align2::LEFT_CENTER, shown, vfont, vc);
                // The whole value (the row may cut it) and where it is.
                let resp = resp.on_hover_ui(|ui| {
                    ui.set_max_width(460.0);
                    let head = match g {
                        None => tf(format!("Kết quả #{}", k + 1)),
                        Some(g) => match names.get(g).cloned().flatten() {
                            Some(n) => tf(format!("Kết quả #{} · nhóm #{} “{}”", k + 1, g + 1, n)),
                            None => tf(format!("Kết quả #{} · nhóm #{}", k + 1, g + 1)),
                        },
                    };
                    ui.label(RichText::new(head).family(crate::theme::semibold()).size(12.0));
                    if let Some((a, b)) = span {
                        // Of the value itself: a group can start on a later line than its match.
                        let from = match g {
                            Some(g) => h.groups[g].map_or(h.start, |x| x.0),
                            None => h.start,
                        };
                        let line = text.get(..from).map_or(1, |s| s.matches('\n').count() + 1);
                        ui.label(RichText::new(tf(format!("Ký tự {}–{} · dòng {} · {} ký tự", a, b, line, b - a))).size(11.5).color(p.fg3));
                    }
                    let full: String = val.chars().take(1200).collect();
                    let more = val.chars().count() > 1200;
                    let shown = if val.is_empty() && span.is_some() { t("(chuỗi rỗng)").to_string() } else if more { format!("{}…", full) } else { full };
                    ui.add(egui::Label::new(RichText::new(shown).font(mono()).color(p.fg)).wrap());
                });
                if resp.clicked() {
                    pick = Some(k);
                }
                resp.context_menu(|ui| {
                    if ui.button(t("Sao chép giá trị")).clicked() {
                        ui.ctx().copy_text(val.to_string());
                        ui.close();
                    }
                    if g.is_none() && !h.groups.is_empty() && ui.button(t("Sao chép các nhóm (mỗi nhóm một dòng)")).clicked() {
                        let all: Vec<String> = h.groups.iter().map(|s| s.and_then(|(a, b)| text.get(a..b)).unwrap_or("").to_string()).collect();
                        ui.ctx().copy_text(all.join("\n"));
                        ui.close();
                    }
                });
            }
        });
        ui.ctx().data_mut(|d| d.insert_temp(wid("tbre-matches-off"), o.state.clamped_offset().y));
        if let Some(k) = pick {
            self.select(k);
        }
        if hide != self.hide_groups {
            self.hide_groups = hide;
            self.rows = self.make_rows();
        }
        if let Some(g) = legend_pick {
            if let Some(nd) = group_tree(&self.pattern, &self.toks).into_iter().find(|n| n.index == Some(g)) {
                self.select_in_pattern(ui.ctx(), nd.start, nd.end);
            }
        }
    }

    /// Line by line: every line of the test text marked as matching or not (like grep), with a
    /// "whole line" switch and copies of the lines that match / do not.
    fn line_list(&mut self, ui: &mut egui::Ui, p: &Palette) {
        if self.pattern.is_empty() {
            nothing(ui, p, "regex", t("Chưa có mẫu."), "");
            return;
        }
        if self.error().is_some() {
            nothing(ui, p, "alert", t("Sửa lỗi trong mẫu để xem kết quả."), "");
            return;
        }
        let mut whole = self.saved.whole_line;
        let mut show = self.line_show;
        let mut copy: Option<bool> = None;
        let lines = self.found().and_then(|f| f.lines.clone());
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            kit::seg(ui, p, &mut whole, &[(false, t("Chứa mẫu")), (true, t("Khớp cả dòng"))]);
            // The filter says how many lines each choice has.
            let (hit, n) = match &lines {
                Some(Ok((_, _, hit, n))) => (*hit, *n),
                _ => (0, 0),
            };
            let (la, lm, ln) = (format!("{} ({})", t("Tất cả"), n), format!("{} ({})", t("Khớp"), hit), format!("{} ({})", t("Không khớp"), n.saturating_sub(hit)));
            kit::seg(ui, p, &mut show, &[(LineShow::All, la.as_str()), (LineShow::Match, lm.as_str()), (LineShow::NoMatch, ln.as_str())]);
            if matches!(lines, Some(Ok(_))) {
                let b = kit::icon_btn(ui, p, "copy", t("Sao chép"));
                egui::Popup::menu(&b).show(|ui| {
                    if ui.button(t("Sao chép các dòng khớp")).clicked() {
                        copy = Some(true);
                    }
                    if ui.button(t("Sao chép các dòng không khớp")).clicked() {
                        copy = Some(false);
                    }
                });
            }
        });
        if whole != self.saved.whole_line {
            self.saved.whole_line = whole;
            store_saved(&self.saved);
            self.mark();
        }
        self.line_show = show;
        let (was_whole, v, hit, n) = match lines {
            Some(Ok(l)) => l,
            Some(Err(msg)) => {
                ui.label(RichText::new(tf(format!("Không dựng được mẫu khớp cả dòng: {}", msg))).color(kit::RED));
                return;
            }
            None => {
                if self.stopped {
                    nothing(ui, p, "info", t("Đã dừng tìm."), "");
                    return;
                }
                // Results made before this tab was opened carry no lines: ask again, never spin.
                if !self.busy() {
                    self.mark();
                }
                kit::skeleton(ui, p, 4);
                return;
            }
        };
        if was_whole != whole && !self.busy() && !self.stopped {
            self.mark();
        }
        let text = &self.text;
        let v = &v[..];
        if let Some(want) = copy {
            let s: Vec<&str> = v.iter().filter(|x| x.2 == want).filter_map(|x| text.get(x.0..x.1)).collect();
            ui.ctx().copy_text(s.join("\n"));
            let all = if want { hit } else { n.saturating_sub(hit) };
            if all > s.len() {
                copied(ui.ctx(), s.len(), all);
            } else {
                kit::toast(ui.ctx(), kit::Kind::Ok, tf(format!("Đã sao chép {} dòng", s.len())));
            }
        }
        if n > v.len() {
            let info = format!("{}{}", tf(format!("{} / {} dòng khớp", hit, n)), tf(format!(" · hiển thị {} dòng đầu", v.len())));
            ui.label(RichText::new(info).size(12.0).color(p.fg3));
        }
        let rows: Vec<usize> = (0..v.len())
            .filter(|&i| match show {
                LineShow::All => true,
                LineShow::Match => v[i].2,
                LineShow::NoMatch => !v[i].2,
            })
            .collect();
        if rows.is_empty() {
            nothing(ui, p, "list", t("Không có dòng nào."), "");
            return;
        }
        let row_h = 22.0;
        let digits = n.to_string().len().max(2) as f32;
        let mut pick = None;
        egui::ScrollArea::vertical().id_salt("tbre-lines").auto_shrink(false).min_scrolled_height(0.0).show_rows(ui, row_h, rows.len(), |ui, range| {
            for i in range {
                let (a, b, ok) = v[rows[i]];
                let (rect, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), row_h), Sense::click());
                let (hv, _) = kit::anim(ui, &resp);
                let painter = ui.painter_at(rect);
                let cy = rect.center().y;
                let col = if ok { kit::GREEN } else { p.fg3 };
                if ok {
                    painter.rect_filled(rect, 4.0, kit::GREEN.gamma_multiply(if p.dark { 0.12 } else { 0.08 }));
                }
                if hv > 0.0 {
                    painter.rect_filled(rect, 4.0, p.bg3.gamma_multiply(hv * 0.6));
                }
                crate::icons::paint(ui, egui::Rect::from_center_size(egui::pos2(rect.left() + 11.0, cy), Vec2::splat(13.0)), if ok { "check" } else { "x" }, 13.0, col);
                let num_x = rect.left() + 22.0;
                painter.text(egui::pos2(num_x + digits * 8.0, cy), egui::Align2::RIGHT_CENTER, (rows[i] + 1).to_string(), egui::FontId::monospace(11.5), p.fg3);
                let x = num_x + digits * 8.0 + 10.0;
                let line = text.get(a..b).unwrap_or("");
                let shown: String = line.chars().take(400).collect();
                let shown = if shown.is_empty() { t("(dòng trống)").to_string() } else { shown };
                let vfont = if line.is_empty() { egui::FontId::proportional(12.5) } else { mono() };
                let fit = kit::elide_with(&shown, rect.right() - x - 4.0, |s| ui.fonts_mut(|f| f.layout_no_wrap(s.to_string(), vfont.clone(), p.fg).size().x));
                let cut = fit != shown || line.len() > shown.len();
                painter.text(egui::pos2(x, cy), egui::Align2::LEFT_CENTER, fit, vfont, if line.is_empty() { p.fg3 } else if ok { p.fg } else { p.fg2 });
                let mut resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
                if cut && !line.is_empty() {
                    resp = resp.on_hover_text(RichText::new(line.chars().take(1200).collect::<String>()).font(mono()));
                }
                if resp.clicked() {
                    pick = Some((a, b));
                }
            }
        });
        // A click shows the line in the test text: its first match, or all of it.
        if let Some((a, b)) = pick {
            let first = self.found().and_then(|f| {
                let k = f.hits.partition_point(|h| h.start < a);
                f.hits.get(k).filter(|h| h.start <= b).map(|_| k)
            });
            match first {
                Some(k) => self.select(k),
                None => {
                    let c = char_at(&self.text, 0, 0, a);
                    self.sel = None;
                    self.reveal_span = Some((c, char_at(&self.text, a, c, b)));
                }
            }
            ui.ctx().request_repaint();
        }
    }

    /// Unit tests: rows of input → should match (yes / no), each marked pass or fail against the
    /// current pattern; kept with the pattern when it is saved.
    fn tests_panel(&mut self, ui: &mut egui::Ui, p: &Palette) {
        if self.pattern.is_empty() {
            nothing(ui, p, "regex", t("Chưa có mẫu."), "");
            return;
        }
        let key = (self.gen, self.cases_ver);
        match self.case_job.as_ref().map(|(k, rx)| (*k, rx.try_recv())) {
            Some((k, Ok(r))) => {
                self.case_res = Some((k, r));
                self.case_job = None;
            }
            Some((_, Err(mpsc::TryRecvError::Disconnected))) => self.case_job = None,
            _ => {}
        }
        let running = self.case_job.is_some();
        // One run at a time: its end asks for a repaint, which starts the newest (a thread per key
        // typed piled up with a slow pattern).
        if self.case_res.as_ref().is_none_or(|r| r.0 != key) && self.case_job.is_none() {
            let (tx, rx) = mpsc::channel();
            let (pat, flags, whole, cases, ctx) = (self.pattern.clone(), self.flags, self.cases_whole, self.cases.clone(), ui.ctx().clone());
            std::thread::spawn(move || {
                let _ = tx.send(run_cases(&pat, flags, whole, &cases));
                ctx.request_repaint();
            });
            self.case_job = Some((key, rx));
        }
        let stale = self.case_res.as_ref().is_none_or(|r| r.0 != key);
        // Until the new results come, the last ones are shown (with a spinner).
        let res = self.case_res.as_ref().map(|r| r.1.clone()).unwrap_or(Ok(Vec::new()));
        let mut whole = self.cases_whole;
        let (mut add, mut from_text, mut clear) = (false, false, self.demo_popup == Some("clear"));
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            if kit::btn(ui, p, "plus", t("Thêm ca")).on_hover_text(t("Thêm một ca kiểm thử (Alt+N)")).clicked() {
                add = true;
            }
            let can_lines = !self.text.trim().is_empty() && self.cases.len() < MAX_CASES;
            if ui.add_enabled(can_lines, |ui: &mut egui::Ui| kit::btn(ui, p, "import", t("Từ văn bản thử"))).on_hover_text(t("Mỗi dòng của văn bản thử thành một ca, kỳ vọng theo kết quả hiện tại")).clicked() {
                from_text = true;
            }
            kit::seg(ui, p, &mut whole, &[(false, t("Chứa mẫu")), (true, t("Khớp toàn bộ"))]);
            if !self.cases.is_empty() && kit::icon_btn(ui, p, "trash", t("Xoá mọi ca")).clicked() {
                clear = true;
            }
        });
        if whole != self.cases_whole {
            self.cases_whole = whole;
            self.cases_ver += 1;
        }
        let ctx = ui.ctx().clone();
        if add || ctx.input_mut(|i| i.consume_key(egui::Modifiers::ALT, egui::Key::N)) {
            if self.cases.len() < MAX_CASES {
                self.cases.push(Case { input: String::new(), expect: true });
                self.cases_ver += 1;
                ctx.memory_mut(|m| m.request_focus(wid("tbre-case").with(self.cases.len() - 1)));
            }
        }
        if from_text {
            match cases_from_lines(&self.pattern, self.flags, self.cases_whole, &self.text, &self.cases) {
                Ok(v) => {
                    let n = v.len();
                    self.cases.extend(v);
                    self.cases_ver += 1;
                    kit::toast(&ctx, kit::Kind::Ok, tf(format!("Đã thêm {} ca", n)));
                }
                Err(e) => kit::toast(&ctx, kit::Kind::Error, e),
            }
        }
        if clear {
            // Confirm first: the tests are lost unless the pattern was saved with them.
            ctx.data_mut(|d| d.insert_temp(wid("tbre-cases-confirm"), true));
        }
        if self.cases.is_empty() {
            // The tests went another way (deleted one by one, another pattern loaded).
            ctx.data_mut(|d| d.remove::<bool>(wid("tbre-cases-confirm")));
        }
        if ctx.data(|d| d.get_temp::<bool>(wid("tbre-cases-confirm"))).unwrap_or(false) {
            let mut close = false;
            egui::Frame::new().fill(kit::RED.gamma_multiply(0.10)).stroke(Stroke::new(1.0, kit::RED.gamma_multiply(0.5))).corner_radius(6).inner_margin(egui::Margin::symmetric(8, 4)).show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new(tf(format!("Xoá {} ca kiểm thử?", self.cases.len()))).size(12.5));
                    if kit::danger_btn(ui, p, "trash", t("Xoá")).clicked() {
                        self.cases.clear();
                        self.cases_ver += 1;
                        close = true;
                    }
                    if kit::btn(ui, p, "", t("Huỷ")).clicked() {
                        close = true;
                    }
                });
            });
            if close {
                ctx.data_mut(|d| d.remove::<bool>(wid("tbre-cases-confirm")));
            }
        }
        let results = match res {
            Ok(v) => v,
            Err(msg) => {
                // The tests stay in view and editable, without a verdict.
                ui.label(RichText::new(tf(format!("Không dựng được mẫu: {}", msg))).color(kit::RED));
                Vec::new()
            }
        };
        if self.cases.is_empty() {
            nothing(ui, p, "check", t("Chưa có ca kiểm thử."), t("Mỗi ca là một chuỗi và kỳ vọng khớp / không khớp; ca được lưu cùng mẫu (nút Đã lưu)."));
            return;
        }
        let pass = self.cases.iter().zip(&results).filter(|(c, m)| c.expect == **m).count();
        // Only tests that have run count: a new one must not flash red until its result is in.
        let total = self.cases.len().min(results.len());
        ui.horizontal(|ui| {
            if total > 0 {
                let ok = pass == total;
                crate::icons::show(ui, if ok { "ok" } else { "alert" }, 14.0, if ok { kit::GREEN } else { kit::RED });
                ui.label(RichText::new(tf(format!("{} / {} ca đạt", pass, total))).size(12.5).color(if ok { kit::GREEN } else { kit::RED }));
            }
            if stale || running {
                ui.add(egui::Spinner::new().size(13.0).color(p.accent));
            }
        });
        ui.add_space(2.0);
        let mut del = None;
        let mut changed = false;
        let expect = [(true, t("Khớp")), (false, t("Không khớp"))];
        // The width of the switch (`kit::seg`: each label + 22, and 3 px around): the text takes
        // what is left, so every row ends at the same place inside the panel.
        let seg_w = expect.iter().map(|(_, s)| ui.fonts_mut(|f| f.layout_no_wrap(s.to_string(), egui::FontId::new(12.5, crate::theme::semibold()), p.fg).size().x) + 22.0).sum::<f32>() + 6.0;
        egui::ScrollArea::vertical().id_salt("tbre-cases").auto_shrink(false).min_scrolled_height(0.0).show(ui, |ui| {
            for (k, c) in self.cases.iter_mut().enumerate() {
                let got = results.get(k).copied();
                let ok = got.is_none_or(|g| g == c.expect);
                // An id per row: the switches of all rows had the same one.
                let row = egui::UiBuilder::new().id_salt(("tbre-case-row", k)).layout(egui::Layout::left_to_right(egui::Align::Center)).max_rect(egui::Rect::from_min_size(ui.cursor().min, Vec2::new(ui.available_width(), 30.0)));
                ui.scope_builder(row, |ui| {
                    ui.set_min_height(30.0);
                    ui.spacing_mut().item_spacing.x = 6.0;
                    let (icon, col) = match got {
                        None => ("minus", p.fg3),
                        Some(_) if ok => ("check", kit::GREEN),
                        Some(_) => ("x", kit::RED),
                    };
                    let tip = match got {
                        Some(true) => t("Hiện tại: khớp"),
                        Some(false) => t("Hiện tại: không khớp"),
                        None => t("Chưa có kết quả"),
                    };
                    let (ir, resp) = ui.allocate_exact_size(Vec2::new(16.0, 30.0), Sense::hover());
                    crate::icons::paint(ui, ir, icon, 15.0, col);
                    resp.on_hover_text(tip);
                    // Around it: its own frame (14), the switch, the × (30) and the two gaps.
                    let w = (ui.available_width() - 14.0 - seg_w - 30.0 - 12.0).floor().max(40.0);
                    egui::Frame::new().fill(p.bg2).stroke(Stroke::new(1.0, if ok { crate::theme::border2(p) } else { kit::RED.gamma_multiply(0.6) })).corner_radius(6).inner_margin(egui::Margin::symmetric(6, 0)).show(ui, |ui| {
                        ui.set_height(28.0);
                        let r = ui.add(egui::TextEdit::singleline(&mut c.input).align(egui::Align2::LEFT_CENTER).id(wid("tbre-case").with(k)).font(mono()).frame(egui::Frame::NONE).hint_text(t("chuỗi thử")).desired_width(w));
                        if r.changed() {
                            changed = true;
                        }
                    });
                    let mut e = c.expect;
                    if kit::seg(ui, p, &mut e, &expect) {
                        c.expect = e;
                        changed = true;
                    }
                    if kit::icon_btn(ui, p, "x", t("Xoá ca này")).clicked() {
                        del = Some(k);
                    }
                });
            }
        });
        if let Some(k) = del {
            self.cases.remove(k);
            changed = true;
        }
        if changed {
            self.cases_ver += 1;
        }
    }

    /// Which match the values of the group tree come from.
    fn tree_note(&self) -> String {
        if self.found().is_none_or(|f| f.hits.is_empty()) {
            return t("Chưa có kết quả để hiện giá trị").to_string();
        }
        tf(format!("Giá trị ở kết quả #{}", self.sel.unwrap_or(0) + 1))
    }

    /// The groups of the pattern as an indented tree, each with its value in the selected (or
    /// first) match; a click selects the group in the pattern.
    fn group_tree_view(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let nodes = group_tree(&self.pattern, &self.toks);
        let hit = self.found().and_then(|f| self.sel.and_then(|k| f.hits.get(k)).or(f.hits.first())).cloned();
        let mut pick = None;
        egui::ScrollArea::vertical().id_salt("tbre-gtree").auto_shrink(false).min_scrolled_height(0.0).show(ui, |ui| {
            if nodes.len() > MAX_EXPLAIN {
                ui.label(RichText::new(tf(format!("Mẫu dài: chỉ hiện {} nhóm đầu trong {} nhóm.", MAX_EXPLAIN, nodes.len()))).size(11.5).color(p.fg3));
            }
            for (i, nd) in nodes.iter().enumerate().take(MAX_EXPLAIN) {
                let resp = ui
                    .horizontal(|ui| {
                        ui.set_min_height(26.0);
                        // Deep nesting stops indenting: the text would run out of room.
                        ui.add_space(nd.depth.min(10) as f32 * 16.0);
                        if nd.depth > 0 {
                            let r = ui.cursor();
                            ui.painter().hline(egui::Rangef::new(r.left() - 10.0, r.left() - 3.0), r.top() + 13.0, Stroke::new(1.0, p.border));
                            ui.painter().vline(r.left() - 10.0, egui::Rangef::new(r.top() - 8.0, r.top() + 13.0), Stroke::new(1.0, p.border));
                        }
                        let (label, col) = match (nd.index, &nd.name) {
                            (Some(0), _) => (t("Toàn bộ ($0)").to_string(), p.accent),
                            (Some(g), Some(n)) => (format!("#{} {}", g, n), group_color(p, g - 1)),
                            (Some(g), None) => (format!("#{}", g), group_color(p, g - 1)),
                            (None, _) => {
                                let src = self.pattern.get(nd.start..).unwrap_or("");
                                let look = src.starts_with("(?=") || src.starts_with("(?!") || src.starts_with("(?<=") || src.starts_with("(?<!");
                                (if look { t("nhìn quanh") } else { t("không bắt") }.to_string(), p.fg3)
                            }
                        };
                        egui::Frame::new().fill(col.gamma_multiply(if p.dark { 0.18 } else { 0.10 })).corner_radius(4).inner_margin(egui::Margin::symmetric(6, 1)).show(ui, |ui| {
                            ui.label(RichText::new(label).size(12.0).color(col));
                        });
                        if nd.alts > 0 {
                            ui.label(RichText::new(tf(format!("{} nhánh", nd.alts + 1))).size(11.5).color(p.fg3));
                        }
                        let src = one_line(self.pattern.get(nd.start..nd.end).unwrap_or(""), 200);
                        let val = match (nd.index, &hit) {
                            (Some(0), Some(h)) => Some(Some((h.start, h.end))),
                            (Some(g), Some(h)) => h.groups.get(g - 1).copied(),
                            _ => None,
                        };
                        let room = ui.available_width();
                        let (vtext, vcol, vfont) = match val {
                            Some(Some((a, b))) => (format!("= “{}”", one_line(self.text.get(a..b).unwrap_or(""), 120)), p.fg, mono()),
                            Some(None) => (t("(không tham gia)").to_string(), p.fg3, egui::FontId::proportional(12.0)),
                            None => (String::new(), p.fg3, mono()),
                        };
                        let measure = |s: &str| ui.fonts_mut(|f| f.layout_no_wrap(s.to_string(), vfont.clone(), p.fg).size().x);
                        // The value gets the room it needs, up to 45% of the row; the source the rest.
                        let vw = if vtext.is_empty() { 0.0 } else { (measure(&vtext) + 1.0).min(room * 0.45) };
                        let full = vtext;
                        let vtext = kit::elide_with(&full, vw, measure);
                        let shown = elide_mono(ui, &src, (room - vw - 14.0).max(20.0), MONO);
                        let mut tip = if shown == src { String::new() } else { src.clone() };
                        ui.label(RichText::new(shown).font(mono()).color(p.fg2));
                        if !vtext.is_empty() {
                            if vtext != full {
                                tip = if tip.is_empty() { full } else { format!("{}\n{}", tip, full) };
                            }
                            ui.label(RichText::new(vtext).font(vfont.clone()).color(vcol));
                        }
                        tip
                    });
                let (tip, resp) = (resp.inner, resp.response);
                let resp = ui.interact(resp.rect, ui.scope_id().with(("tbre-gnode", i)), Sense::click());
                // On the row: it lies over its labels, whose own tooltips never show.
                let resp = if tip.is_empty() { resp } else { resp.on_hover_text(RichText::new(tip).font(mono())) };
                if resp.hovered() {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                }
                if resp.clicked() {
                    pick = Some((nd.start, nd.end));
                }
            }
            if nodes.len() == 1 {
                ui.add_space(6.0);
                ui.label(RichText::new(t("Mẫu không có nhóm nào. Dùng (…) để bắt, (?<tên>…) để đặt tên.")).size(12.0).color(p.fg3));
            }
        });
        if let Some((s, e)) = pick {
            self.select_in_pattern(ui.ctx(), s, e);
        }
    }

    fn explain_list(&mut self, ui: &mut egui::Ui, p: &Palette) {
        if self.toks.is_empty() {
            nothing(ui, p, "regex", t("Nhập mẫu để xem giải thích từng phần."), "");
            return;
        }
        let mut hover = None;
        let mut pick = None;
        egui::ScrollArea::vertical().id_salt("tbre-explain").auto_shrink(false).min_scrolled_height(0.0).show(ui, |ui| {
            if self.toks.len() > MAX_EXPLAIN {
                ui.label(RichText::new(tf(format!("Mẫu dài: chỉ giải thích {} phần đầu trong {} phần.", MAX_EXPLAIN, self.toks.len()))).size(11.5).color(p.fg3));
            }
            for (k, tk) in self.toks.iter().enumerate().take(MAX_EXPLAIN) {
                if tk.kind == Tk::Space {
                    continue;
                }
                let all = self.pattern.get(tk.start..tk.end).unwrap_or("");
                let src = one_line(all, 60);
                let col = tok_color(p, tk.kind);
                let resp = ui
                    .horizontal(|ui| {
                        ui.add_space(tk.depth.min(10) as f32 * 14.0);
                        if tk.depth > 0 {
                            let r = ui.cursor();
                            ui.painter().vline(r.left() - 7.0, egui::Rangef::new(r.top() - 3.0, r.top() + 29.0), Stroke::new(1.0, p.border));
                        }
                        // A long literal leaves half of the row for its description.
                        let shown = elide_mono(ui, &src, (ui.available_width() * 0.5).max(40.0), MONO);
                        let cut = shown != src || all.chars().nth(60).is_some();
                        egui::Frame::new().fill(col.gamma_multiply(if p.dark { 0.16 } else { 0.10 })).corner_radius(4).inner_margin(egui::Margin::symmetric(6, 2)).show(ui, |ui| {
                            ui.label(RichText::new(shown).font(mono()).color(col));
                        });
                        ui.add(egui::Label::new(RichText::new(&tk.desc).size(12.5).color(if tk.kind == Tk::Bad { kit::RED } else { p.fg2 })).wrap());
                        cut
                    });
                let (cut, resp) = (resp.inner, resp.response);
                let resp = ui.interact(resp.rect, ui.scope_id().with(("tbre-tok", k)), Sense::click());
                let resp = if cut { resp.on_hover_text(RichText::new(one_line(all, 1200)).font(mono())) } else { resp };
                if resp.hovered() {
                    hover = Some(k);
                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                }
                if resp.clicked() {
                    pick = Some(k);
                }
            }
        });
        self.hover_tok = hover;
        if let Some(tk) = pick.and_then(|k| self.toks.get(k)) {
            self.select_in_pattern(ui.ctx(), tk.start, tk.end);
        }
    }
}

/// A toggle chip for one flag letter, 26 × 30.
fn flag_chip(ui: &mut egui::Ui, p: &Palette, c: &str, on: bool) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(26.0, 30.0), Sense::click());
    let (h, _) = kit::anim(ui, &resp);
    let r = rect.shrink2(Vec2::new(1.0, 3.0));
    if on {
        ui.painter().rect_filled(r, 5.0, kit::accent_bg(p));
        ui.painter().rect_stroke(r, 5.0, Stroke::new(1.0, p.accent.gamma_multiply(0.6)), egui::StrokeKind::Inside);
    } else if h > 0.0 {
        ui.painter().rect_filled(r, 5.0, p.bg3.gamma_multiply(h));
    }
    let col = if on { p.accent } else { kit::mix(p.fg3, p.fg, h) };
    ui.painter().text(r.center(), egui::Align2::CENTER_CENTER, c, egui::FontId::monospace(14.0), col);
    resp
}

fn lib_row(ui: &mut egui::Ui, p: &Palette, name: &str, pat: &str, fl: &str) -> egui::Response {
    let w = ui.available_width();
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, 42.0), Sense::click());
    let (h, _) = kit::anim(ui, &resp);
    if h > 0.0 {
        ui.painter().rect_filled(rect, 6.0, p.bg3.gamma_multiply(h));
    }
    let painter = ui.painter_at(rect);
    let fname = egui::FontId::new(13.0, crate::theme::semibold());
    let title = kit::elide_with(name, w - 16.0, |s| ui.fonts_mut(|f| f.layout_no_wrap(s.to_string(), fname.clone(), p.fg).size().x));
    let tip = if title == name { pat.to_string() } else { format!("{}\n{}", name, pat) };
    painter.text(egui::pos2(rect.left() + 8.0, rect.top() + 12.0), egui::Align2::LEFT_CENTER, title, fname, p.fg);
    let shown = if fl.is_empty() { format!("/{}/", pat) } else { format!("/{}/{}", pat, fl) };
    let font = egui::FontId::monospace(11.5);
    let s = kit::elide_with(&shown, w - 16.0, |s| ui.fonts_mut(|f| f.layout_no_wrap(s.to_string(), font.clone(), p.fg).size().x));
    painter.text(egui::pos2(rect.left() + 8.0, rect.top() + 29.0), egui::Align2::LEFT_CENTER, s, font, p.fg2);
    resp.on_hover_text(tip)
}

fn fmt(p: &Palette, font: &egui::FontId) -> TextFormat {
    TextFormat { font_id: font.clone(), color: p.fg, ..Default::default() }
}

/// The pattern, coloured by token kind; the error span gets a red wave-like underline and the
/// token hovered in the explanation a background.
fn pattern_job(s: &str, toks: &[Tok], hover: Option<usize>, err: Option<(usize, usize)>, p: &Palette) -> LayoutJob {
    let font = egui::FontId::monospace(14.0);
    let mut job = LayoutJob::default();
    // When the tokens are stale (the text changed this frame), fall back to plain text.
    let fresh = toks.last().is_none_or(|t| t.end <= s.len()) && toks.iter().all(|t| s.is_char_boundary(t.start) && s.is_char_boundary(t.end));
    // An error at the very end (a missing part) marks the last character. (A red space used to be
    // added after it: the layout then had one character more than the text, so End put the cursor
    // past the end and the next Backspace did nothing.)
    let err = match err {
        Some((a, _)) if a >= s.len() => s.char_indices().next_back().map(|(i, _)| (i, s.len())),
        e => e,
    };
    let mut cuts: Vec<usize> = vec![0, s.len()];
    if fresh {
        for t in toks {
            cuts.push(t.start);
            cuts.push(t.end);
        }
    }
    if let Some((a, b)) = err {
        if a <= s.len() && b <= s.len() && s.is_char_boundary(a) && s.is_char_boundary(b) {
            cuts.push(a);
            cuts.push(b);
        }
    }
    cuts.sort_unstable();
    cuts.dedup();
    for w in cuts.windows(2) {
        let (a, b) = (w[0], w[1]);
        if a >= b {
            continue;
        }
        let mut f = fmt(p, &font);
        if fresh {
            // The tokens are in order and do not overlap: a binary search finds the one over
            // this part (a linear search per part made a long pasted pattern freeze the window).
            let k = toks.partition_point(|t| t.end <= a);
            if let Some(tk) = toks.get(k).filter(|t| t.start <= a && b <= t.end) {
                f.color = tok_color(p, tk.kind);
                if hover == Some(k) {
                    f.background = p.accent.gamma_multiply(if p.dark { 0.30 } else { 0.18 });
                }
            }
        }
        if let Some((ea, eb)) = err {
            if ea <= a && b <= eb.max(ea) {
                f.background = kit::RED.gamma_multiply(0.25);
                f.underline = Stroke::new(1.5, kit::RED);
            }
        }
        job.append(&s[a..b], 0.0, f);
    }
    if job.sections.is_empty() {
        job.append("", 0.0, fmt(p, &font));
    }
    job
}

/// The replacement template with its `$` references in the accent colour.
fn template_job(s: &str, p: &Palette) -> LayoutJob {
    let font = egui::FontId::monospace(14.0);
    let mut job = LayoutJob::default();
    let b = s.as_bytes();
    let (mut i, mut last) = (0, 0);
    let put = |job: &mut LayoutJob, a: usize, z: usize, accent: bool| {
        if a < z {
            let mut f = fmt(p, &font);
            if accent {
                f.color = p.accent;
                f.background = kit::accent_bg(p);
            }
            job.append(&s[a..z], 0.0, f);
        }
    };
    while i < b.len() {
        if b[i] == b'$' {
            let mut j = i + 1;
            if b.get(j) == Some(&b'$') {
                j += 1;
            } else if b.get(j) == Some(&b'{') {
                j = s[j..].find('}').map_or(b.len(), |k| j + k + 1);
            } else {
                while j < b.len() && (b[j].is_ascii_alphanumeric() || b[j] == b'_') {
                    j += 1;
                }
            }
            if j > i + 1 {
                put(&mut job, last, i, false);
                put(&mut job, i, j, true);
                last = j;
                i = j;
                continue;
            }
        }
        i += 1;
    }
    put(&mut job, last, b.len(), false);
    if job.sections.is_empty() {
        job.append("", 0.0, fmt(p, &font));
    }
    job
}

/// The test text with the matches coloured: alternating backgrounds per match, the innermost
/// capture group over a part in its group colour, the selected match underlined.
fn text_job(s: &str, hits: &[Hit], sel: Option<usize>, p: &Palette) -> LayoutJob {
    let font = mono();
    let mut job = LayoutJob::default();
    let plain = TextFormat { line_height: Some(TEXT_LINE), ..fmt(p, &font) };
    let mut pos = 0;
    let ok = |b: usize| b <= s.len() && s.is_char_boundary(b);
    for (k, h) in hits.iter().enumerate() {
        if h.start == h.end || h.start < pos || !ok(h.start) || !ok(h.end) {
            continue;
        }
        job.append(&s[pos..h.start], 0.0, plain.clone());
        let mut cuts = vec![h.start, h.end];
        for (a, b) in h.groups.iter().flatten() {
            if *a >= h.start && *b <= h.end && ok(*a) && ok(*b) {
                cuts.push(*a);
                cuts.push(*b);
            }
        }
        cuts.sort_unstable();
        cuts.dedup();
        let is_sel = sel == Some(k);
        for w in cuts.windows(2) {
            let (a, b) = (w[0], w[1]);
            // The innermost (shortest) group over this part; ties go to the later group.
            let g = h.groups.iter().enumerate().filter_map(|(gi, sp)| sp.filter(|(ga, gb)| *ga <= a && b <= *gb && ga < gb).map(|(ga, gb)| (gi, gb - ga))).min_by_key(|(gi, len)| (*len, usize::MAX - gi)).map(|x| x.0);
            let mut f = plain.clone();
            f.background = match g {
                Some(g) => group_bg(p, g),
                None => match_bg(p, k, is_sel),
            };
            if is_sel {
                f.underline = Stroke::new(2.0, p.accent);
            } else if g.is_some() {
                f.underline = Stroke::new(1.0, match_bg(p, k, true));
            }
            job.append(&s[a..b], 0.0, f);
        }
        pos = h.end;
    }
    job.append(&s[pos..], 0.0, plain);
    job
}

/// Text with some byte spans tinted (the inserted parts of a Replace preview).
fn spans_job(s: &str, spans: &[(usize, usize)], p: &Palette) -> LayoutJob {
    let font = mono();
    let mut job = LayoutJob::default();
    let plain = TextFormat { line_height: Some(TEXT_LINE), ..fmt(p, &font) };
    let mut pos = 0;
    for (k, (a, b)) in spans.iter().enumerate() {
        if *a < pos || *b > s.len() || !s.is_char_boundary(*a) || !s.is_char_boundary(*b) {
            continue;
        }
        job.append(&s[pos..*a], 0.0, plain.clone());
        if a < b {
            let mut f = plain.clone();
            f.background = match_bg(p, k, false);
            job.append(&s[*a..*b], 0.0, f);
        }
        pos = *b;
    }
    job.append(&s[pos..], 0.0, plain);
    job
}

#[cfg(test)]
mod tests {
    use super::engine::*;

    #[test]
    fn cheat_tokens_insert_and_wrap() {
        assert_eq!(insert_form("(…)", ""), ("()".to_string(), 1));
        assert_eq!(insert_form("(?:…)", "a|b"), ("(?:a|b)".to_string(), 7));
        assert_eq!(insert_form("(?<tên>…)", ""), ("(?<tên>)".to_string(), 7));
        assert_eq!(insert_form("\\D \\W \\S", "x"), ("\\D".to_string(), 2));
        let sheet = cheat_sheet();
        assert!(sheet[CHEAT_REPLACE].1.iter().all(|(tok, _)| tok.starts_with('$')));
        for (k, (_, items)) in sheet.iter().enumerate().filter(|(k, _)| *k != CHEAT_REPLACE) {
            for (tok, _) in items {
                let pat = format!("a{}", insert_form(tok, "b").0);
                assert!(regex::Regex::new(&pat).is_ok(), "section {k}: {pat}");
            }
        }
    }

    #[test]
    fn one_line_shows_breaks_and_tabs() {
        assert_eq!(one_line("a\r\nb\tc", 99), "a¶b→c");
        assert_eq!(one_line("địa chỉ", 3), "địa");
        assert_eq!(one_line("", 5), "");
    }

    fn re(p: &str) -> regex::Regex {
        build(p, Flags::default()).unwrap()
    }

    #[test]
    fn finds_matches_with_groups_and_char_spans() {
        let r = re(r"(?<user>\w+)@(\w+)\.com");
        let text = "Đỗ: an@x.com, bé@yy.com";
        let (hits, total, capped) = find_all(&r, text, MAX_KEEP, MAX_COUNT);
        assert_eq!((total, capped), (2, false));
        assert_eq!(&text[hits[0].start..hits[0].end], "an@x.com");
        assert_eq!((hits[0].cs, hits[0].ce), (4, 12));
        let (a, b) = hits[1].groups[0].unwrap();
        assert_eq!(&text[a..b], "bé");
        assert_eq!(char_at(text, hits[1].start, hits[1].cs, a), hits[1].cs);
        let (a, b) = hits[1].groups[1].unwrap();
        assert_eq!(&text[a..b], "yy");
        assert_eq!(char_at(text, hits[1].start, hits[1].cs, a), 17);
        let names: Vec<Option<&str>> = r.capture_names().skip(1).collect();
        assert_eq!(names, vec![Some("user"), None]);
    }

    #[test]
    fn optional_group_and_caps() {
        let r = re(r"a(b)?");
        let (hits, total, _) = find_all(&r, "a ab a", 2, MAX_COUNT);
        assert_eq!(hits.len(), 2);
        assert_eq!(total, 3);
        assert_eq!(hits[0].groups, vec![None]);
        assert!(hits[1].groups[0].is_some());
        let (_, total, capped) = find_all(&r, "aaaaa", 1, 3);
        assert_eq!((total, capped), (3, true));
    }

    #[test]
    fn flags_change_matching() {
        let text = "Ab\nab";
        let ci = build("^ab$", Flags { i: true, m: true, ..Default::default() }).unwrap();
        assert_eq!(find_all(&ci, text, 10, 10).1, 2);
        assert_eq!(find_all(&re("^ab$"), text, 10, 10).1, 0);
        let s = build("b.a", Flags { s: true, ..Default::default() }).unwrap();
        assert_eq!(find_all(&s, text, 10, 10).1, 1);
        let x = build("a b # comment", Flags { x: true, ..Default::default() }).unwrap();
        assert_eq!(find_all(&x, text, 10, 10).1, 1);
        let lazy = build("a.+", Flags { u: true, ..Default::default() }).unwrap();
        let (h, _, _) = find_all(&lazy, "abcd", 10, 10);
        assert_eq!((h[0].start, h[0].end), (0, 2));
        assert_eq!(Flags { i: true, u: true, ..Default::default() }.letters(), "iU");
    }

    #[test]
    fn empty_matches_are_listed() {
        let (hits, total, _) = find_all(&re(r"\b"), "ab cd", 10, 10);
        assert_eq!(total, 4);
        assert!(hits.iter().all(|h| h.start == h.end));
    }

    #[test]
    fn errors_have_positions() {
        let e = build("ab(cd", Flags::default()).unwrap_err();
        assert_eq!(e.span, Some((2, 3)));
        assert_eq!((e.line, e.col), (1, 3));
        assert!(e.msg.contains("Nhóm chưa đóng"), "{}", e.msg);

        let e = build("ab)", Flags::default()).unwrap_err();
        assert_eq!(e.span, Some((2, 3)));

        let e = build("x[a-", Flags::default()).unwrap_err();
        assert_eq!(e.span.map(|s| s.0), Some(1));

        let e = build("é(?=a)", Flags::default()).unwrap_err();
        assert_eq!(e.span.map(|s| s.0), Some(2), "{:?}", e);
        assert_eq!(e.col, 2);

        let e = build("a{2,1}", Flags::default()).unwrap_err();
        assert!(e.span.is_some());

        // Multi-line pattern (x mode): line and column on the second line.
        let e = build("a  # first\n  b)", Flags { x: true, ..Default::default() }).unwrap_err();
        assert_eq!((e.line, e.col), (2, 4), "{:?}", e);
        assert_eq!(e.span.map(|s| s.0), Some(14));

        let e = build(r"(?<n>a)(?<n>b)", Flags::default()).unwrap_err();
        assert_eq!(e.span.map(|s| s.0), Some(10), "{:?}", e);
        assert!(e.msg.contains("trùng"));

        let e = build(r"\1", Flags::default()).unwrap_err();
        assert_eq!(e.span.map(|s| s.0), Some(0));
    }

    #[test]
    fn parse_error_without_carets() {
        let e = parse_error("something else", "a");
        assert_eq!(e.span, None);
        assert_eq!(e.msg, "something else");
    }

    #[test]
    fn replace_preview_matches_regex() {
        let r = re(r"(?<d>\d{2})/(?<m>\d{2})/(\d{4})");
        let text = "Từ 12/12/2026 đến 01/02/2027.";
        for tpl in ["$3-${m}-$d", "[$0]", "$$1", "${1}x", "$1x", "<$9>"] {
            let (out, spans, n) = replace_preview(&r, text, tpl, MAX_KEEP);
            assert_eq!(out, r.replace_all(text, tpl), "{}", tpl);
            assert_eq!(n, 2);
            assert_eq!(spans.len(), 2);
        }
        let (out, spans, _) = replace_preview(&r, text, "$3-${m}-$d", MAX_KEEP);
        assert_eq!(out, "Từ 2026-12-12 đến 2027-02-01.");
        assert_eq!(&out[spans[1].0..spans[1].1], "2027-02-01");
        let (out, spans, n) = replace_preview(&r, "none", "x", MAX_KEEP);
        assert_eq!((out.as_str(), spans.len(), n), ("none", 0, 0));
    }

    #[test]
    fn template_refs_and_warnings() {
        assert_eq!(template_refs("$1 ${name} $$ $1a $ $_x"), vec!["1", "name", "1a", "_x"]);
        let names = vec![Some("y".to_string()), None];
        assert!(template_warnings("$1 ${2} $y $$", 2, &names).is_empty());
        let w = template_warnings("$3 $1a $zz", 2, &names);
        assert_eq!(w.len(), 3);
        assert!(w[1].contains("${1}a"), "{}", w[1]);
    }

    #[test]
    fn split_pieces() {
        let (v, n) = split(&re(r"\s*[,;]\s*"), "a, b;c ,", 10);
        assert_eq!(v, vec!["a", "b", "c", ""]);
        assert_eq!(n, 4);
        let (v, n) = split(&re(","), "1,2,3", 2);
        assert_eq!((v.len(), n), (2, 3));
    }

    fn kinds(p: &str, f: Flags) -> Vec<(Tk, String)> {
        explain(p, f).into_iter().map(|t| (t.kind, p[t.start..t.end].to_string())).collect()
    }

    #[test]
    fn explains_tokens() {
        let k = kinds(r"^(?<y>\d{4})-(\d\d)?$", Flags::default());
        let want = [
            (Tk::Anchor, "^"),
            (Tk::Open, "(?<y>"),
            (Tk::Shorthand, r"\d"),
            (Tk::Quant, "{4}"),
            (Tk::Close, ")"),
            (Tk::Literal, "-"),
            (Tk::Open, "("),
            (Tk::Shorthand, r"\d"),
            (Tk::Shorthand, r"\d"),
            (Tk::Close, ")"),
            (Tk::Quant, "?"),
            (Tk::Anchor, "$"),
        ];
        assert_eq!(k.len(), want.len(), "{:?}", k);
        for (a, b) in k.iter().zip(want) {
            assert_eq!((a.0, a.1.as_str()), b);
        }
        let toks = explain(r"^(?<y>\d{4})-(\d\d)?$", Flags::default());
        assert!(toks[1].desc.contains("#1") && toks[1].desc.contains("y"));
        assert!(toks[6].desc.contains("#2"));
        assert_eq!(toks[2].depth, 1);
        assert_eq!(toks[4].depth, 0);
        assert!(toks[3].desc.contains("đúng 4 lần"));
        assert!(toks[10].desc.contains("tham lam"));
    }

    #[test]
    fn literals_merge_and_split_before_quantifiers() {
        let k = kinds("abc+d", Flags::default());
        assert_eq!(k, vec![(Tk::Literal, "ab".into()), (Tk::Literal, "c".into()), (Tk::Quant, "+".into()), (Tk::Literal, "d".into())]);
        let t = explain("héllo", Flags::default());
        assert_eq!(t.len(), 1);
        assert!(t[0].desc.contains("héllo"));
        let k = kinds("a.*?b", Flags::default());
        assert_eq!(k[1].0, Tk::Dot);
        assert_eq!(k[2], (Tk::Quant, "*?".into()));
        assert!(explain("a*?", Flags::default())[1].desc.contains("lười"));
        // U swaps: plain * is lazy.
        assert!(explain("a*", Flags { u: true, ..Default::default() })[1].desc.contains("lười"));
    }

    #[test]
    fn explains_classes_escapes_and_errors() {
        let t = explain(r"[^a-z0-9_\s]", Flags::default());
        assert_eq!(t.len(), 1);
        assert_eq!(t[0].kind, Tk::Class);
        assert!(t[0].desc.contains("KHÔNG") && t[0].desc.contains("a–z") && t[0].desc.contains("\\s"), "{}", t[0].desc);
        let t = explain(r"[]a]", Flags::default());
        assert_eq!((t.len(), t[0].kind), (1, Tk::Class));
        let t = explain(r"[[:alpha:][^x]]", Flags::default());
        assert_eq!(t.len(), 1);
        assert!(t[0].desc.contains("[:alpha:]"));
        assert_eq!(explain("[abc", Flags::default())[0].kind, Tk::Bad);
        assert_eq!(kinds(r"\.\x41\u{1F600}\p{Greek}\bx", Flags::default()).iter().map(|k| k.0).collect::<Vec<_>>(), vec![Tk::Escape, Tk::Escape, Tk::Escape, Tk::Shorthand, Tk::Anchor, Tk::Literal]);
        assert!(explain(r"\x41", Flags::default())[0].desc.contains("U+0041"));
        assert_eq!(explain(r"(?=a)", Flags::default())[0].kind, Tk::Bad);
        assert_eq!(explain(r"(?<!a)", Flags::default())[0].kind, Tk::Bad);
        assert_eq!(explain(r"\1", Flags::default())[0].kind, Tk::Bad);
        assert_eq!(explain(r"*a", Flags::default())[0].kind, Tk::Bad);
        assert_eq!(explain(r"a)", Flags::default())[1].kind, Tk::Bad);
        assert_eq!(explain("\\", Flags::default())[0].kind, Tk::Bad);
    }

    #[test]
    fn explains_flags_alternation_and_x_mode() {
        let k = kinds("(?i)a|(?s-m:b.)", Flags::default());
        assert_eq!(k.iter().map(|k| k.0).collect::<Vec<_>>(), vec![Tk::Flags, Tk::Literal, Tk::Alt, Tk::Open, Tk::Literal, Tk::Dot, Tk::Close]);
        let t = explain("(?s-m:b.)", Flags::default());
        assert!(t[0].desc.contains("bật") && t[0].desc.contains("tắt"));
        assert!(t[2].desc.contains("kể cả xuống dòng"));
        let k = kinds("a b # note\n$", Flags { x: true, m: true, ..Default::default() });
        assert_eq!(k.iter().map(|k| k.0).collect::<Vec<_>>(), vec![Tk::Literal, Tk::Space, Tk::Literal, Tk::Space, Tk::Comment, Tk::Space, Tk::Anchor]);
        let t = explain("a b # note\n$", Flags { x: true, m: true, ..Default::default() });
        assert!(t[4].desc.contains("note"));
        assert!(t[6].desc.contains("Cuối dòng"));
        let k = kinds("(?:a{2,}b{1,3})", Flags::default());
        assert_eq!(k.iter().map(|k| k.0).collect::<Vec<_>>(), vec![Tk::Open, Tk::Literal, Tk::Quant, Tk::Literal, Tk::Quant, Tk::Close]);
        assert_eq!(explain("a{x", Flags::default())[1].kind, Tk::Bad);
    }

    #[test]
    fn inline_flags_end_with_their_group() {
        let dots = |pat: &str, f: Flags| explain(pat, f).into_iter().filter(|t| t.kind == Tk::Dot).map(|t| t.desc.contains("kể cả xuống dòng")).collect::<Vec<_>>();
        assert_eq!(dots("(?s:.).", Flags::default()), vec![true, false]);
        assert_eq!(dots("(.(?s).).", Flags::default()), vec![false, true, false]);
        assert_eq!(dots("(?-s:.).", Flags { s: true, ..Default::default() }), vec![false, true]);
        // After (?x:…) a space is a character again.
        assert_eq!(kinds("(?x:a b)c d", Flags::default()).iter().map(|k| k.0).collect::<Vec<_>>(), vec![Tk::Open, Tk::Literal, Tk::Space, Tk::Literal, Tk::Close, Tk::Literal]);
        // (?U) sets the swap, it does not toggle the U of the toolbar.
        let lazy = |pat: &str, u: bool| explain(pat, Flags { u, ..Default::default() }).iter().any(|t| t.kind == Tk::Quant && t.desc.contains("lười"));
        assert!(lazy("(?U)a+", false) && lazy("(?U)a+", true) && !lazy("(?-U)a+", true));
    }

    #[test]
    fn a_load_can_be_undone() {
        let old = Setup { pattern: "a".into(), cases: vec![Case { input: "x".into(), expect: true }], ..Default::default() };
        let new = Setup { pattern: "a".into(), ..Default::default() };
        // Lost test cases alone are worth it; nothing replaced, or no change, is not.
        assert!(old.worth_undo(&new));
        assert!(!old.worth_undo(&Setup { name: "n".into(), ..old.clone() }));
        assert!(!Setup::default().worth_undo(&new));
        // A text filled in by the load goes away and comes back; an edited one stays.
        let old = Setup { text: Some(("sample".into(), "".into())), ..old };
        let mut text = "sample".to_string();
        let back = Setup { text: old.restore_text(&mut text), ..Default::default() };
        assert_eq!(text, "");
        back.restore_text(&mut text);
        assert_eq!(text, "sample");
        text.push('!');
        assert!(old.restore_text(&mut text).is_none());
        assert_eq!(text, "sample!");
    }

    #[test]
    fn flags_that_would_help() {
        let h = |pat: &str, text: &str| flag_hints(pat, Flags::default(), text, &|| false).unwrap();
        assert_eq!(h("^b$", "a\nb"), vec!['m']);
        assert_eq!(h("AB", "ab"), vec!['i']);
        assert_eq!(h("a.b", "a\nb"), vec!['s']);
        assert_eq!(h("a b", "ab"), vec!['x']);
        assert!(h("zz+", "ab").is_empty());
        assert!(flag_hints("AB", Flags::default(), "ab", &|| true).is_none());
    }

    #[test]
    fn repeated_references_warn_once_and_samples_are_cut() {
        assert_eq!(template_warnings("$9 $9 $9 $8", 1, &[None]).len(), 2);
        assert_eq!(sample_of(" \n"), "");
        assert_eq!(sample_of("abc"), "abc");
        let long = sample_of(&format!("a{}", "ộ".repeat(MAX_SAMPLE)));
        assert!(long.len() <= MAX_SAMPLE && long.len() > MAX_SAMPLE - 3);
    }

    #[test]
    fn tokens_cover_the_pattern_in_order() {
        for (pat, x) in [(LIBRARY[0].1, false), (r"(?x) a \# [ a-z ] # c", true), ("((a)|b)+?", false), ("[a-]\\-", false)] {
            let toks = explain(pat, Flags { x, ..Default::default() });
            let mut pos = 0;
            for t in &toks {
                assert_eq!(t.start, pos, "{} {:?}", pat, toks);
                assert!(t.end > t.start);
                pos = t.end;
            }
            assert_eq!(pos, pat.len());
        }
    }

    #[test]
    fn library_patterns_compile_and_match_their_samples() {
        for (name, pat, fl, sample) in LIBRARY {
            let f = Flags { i: fl.contains('i'), m: fl.contains('m'), s: fl.contains('s'), x: fl.contains('x'), u: fl.contains('U') };
            let r = build(pat, f).unwrap_or_else(|e| panic!("{}: {:?}", name, e));
            assert!(r.is_match(sample), "{}", name);
            assert!(explain(pat, f).iter().all(|t| t.kind != Tk::Bad), "{}", name);
        }
    }

    #[test]
    fn library_specific_cases() {
        let ip6 = build(LIBRARY[3].1, Flags::default()).unwrap();
        for a in ["2001:0db8:85a3:0000:0000:8a2e:0370:7334", "2001:db8::1", "fe80::1ff:fe23:4567:890a", "::1", "::", "1::", "2001:db8:a::1", "a:b:c:d:e:f::1", "1:2:3:4:5:6:7::", "::ffff:1:2"] {
            assert_eq!(ip6.find(a).map(|m| m.as_str()), Some(a), "{}", a);
        }
        let ip4 = build(LIBRARY[2].1, Flags::default()).unwrap();
        assert!(!ip4.is_match("256.1.1.1"));
        assert!(ip4.is_match("255.255.255.255"));
        let phone = build(LIBRARY[7].1, Flags::default()).unwrap();
        let found: Vec<&str> = phone.find_iter("Gọi 0912 345 678 hoặc +84987654321, máy bàn 0283 8221 234.").map(|m| m.as_str()).collect();
        assert_eq!(found, vec!["0912 345 678", "+84987654321"]);
        let hex = build(LIBRARY[8].1, Flags::default()).unwrap();
        let found: Vec<&str> = hex.find_iter("#1f2328 #FFF #2f6fe480 #12345").map(|m| m.as_str()).collect();
        assert_eq!(found, vec!["#1f2328", "#FFF", "#2f6fe480"]);
        let uuid = build(LIBRARY[6].1, Flags { i: true, ..Default::default() }).unwrap();
        assert_eq!(uuid.find_iter(LIBRARY[6].3).count(), 2);
    }

    #[test]
    fn lines_contain_or_whole() {
        let text = "abc\r\n123\nab1\n\n";
        let (v, hit, n) = line_results(&re(r"\d"), text, 100);
        assert_eq!(n, 4);
        assert_eq!(hit, 2);
        assert_eq!(v.iter().map(|x| (&text[x.0..x.1], x.2)).collect::<Vec<_>>(), vec![("abc", false), ("123", true), ("ab1", true), ("", false)]);
        let whole = build_whole(r"\d+", Flags::default()).unwrap();
        let (v, hit, _) = line_results(&whole, text, 100);
        assert_eq!(hit, 1);
        assert!(v[1].2 && !v[2].2);
        // Alternation stays inside the wrapper; x-mode comments do not swallow it.
        let alt = build_whole("a|123", Flags::default()).unwrap();
        assert!(!alt.is_match("abc") && alt.is_match("123"));
        let x = build_whole("\\d+ # digits", Flags { x: true, ..Default::default() }).unwrap();
        assert!(x.is_match("42") && !x.is_match("4a"));
        // x turned on inside the pattern, with a trailing comment.
        let ix = build_whole("(?x)\\d+ # digits", Flags::default()).unwrap();
        assert!(ix.is_match("42") && !ix.is_match("4a") && !ix.is_match("42\n"));
        // A bad pattern still reports its own error.
        assert!(build_whole("(\\d", Flags::default()).is_err());
        let (v, _, n) = line_results(&re("a"), "a\na\na", 2);
        assert_eq!((v.len(), n), (2, 3));
        assert_eq!(line_results(&re("a"), "", 10).2, 1);
    }

    #[test]
    fn named_groups_for_python_and_go() {
        assert_eq!(p_names(r"(?<y>\d{4})-(?<m>\d\d)"), r"(?P<y>\d{4})-(?P<m>\d\d)");
        assert_eq!(p_names(r"\(?<x>[(?<]"), r"\(?<x>[(?<]");
        assert_eq!(p_names(r"(?P<a>x)(?:y)(?i)"), r"(?P<a>x)(?:y)(?i)");
        assert_eq!(p_names(r"[]](?<n>a)"), r"[]](?P<n>a)");
    }

    #[test]
    fn group_names_fit_each_language() {
        assert_eq!(names_as(r"(?P<a>x)(?<b>y)(?i)P", false, false), r"(?<a>x)(?<b>y)(?i)P");
        // A bracket in a comment opens no class.
        assert_eq!(names_as("a # [\n(?<n>b)", true, true), "a # [\n(?P<n>b)");
        // "]" first in a nested class is a literal too.
        assert_eq!(names_as(r"[a[]b]](?<n>c)", false, true), r"[a[]b]](?P<n>c)");
        assert!(code_snippet(CodeLang::Java, r"(?P<n>a)", Flags::default()).contains("(?<n>a)"));
        assert!(code_snippet(CodeLang::Js, r"(?P<n>a)", Flags::default()).contains("/(?<n>a)/g;"));
    }

    #[test]
    fn explains_hex_in_classes_and_spaced_counts() {
        let f = Flags::default();
        let t = explain(r"[\x41-\x{5A}\u0062\f]", f);
        assert_eq!(t.len(), 1);
        assert!(t[0].desc.contains("A–Z, b, \\f"), "{}", t[0].desc);
        for p in ["a{ 2 }", "a{2, 3}", "a{ 2 ,}"] {
            assert!(build(p, f).is_ok(), "{p}");
            assert!(explain(p, f).iter().all(|t| t.kind != Tk::Bad), "{p}");
        }
        // With x on, a comment inside a class hides its "]".
        let x = Flags { x: true, ..f };
        let p = "[a#]\nb]";
        assert!(build(p, x).unwrap().is_match("b"));
        assert_eq!(explain(p, x).len(), 1);
    }

    #[test]
    fn explains_classes_as_the_parser_reads_them() {
        let f = Flags::default();
        let x = Flags { x: true, ..f };
        let class = |p: &str, f: Flags| {
            assert!(build(p, f).is_ok(), "{p}");
            let t = explain(p, f);
            assert_eq!((t.len(), t[0].kind), (1, Tk::Class), "{p}");
            t[0].desc.clone()
        };
        // A difference after a single member is no range.
        let d = class(r"[\w--\d]", f);
        assert!(d.contains("\\w, ") && d.ends_with(", \\d") && !d.contains('–'), "{d}");
        // Leading dashes are literals, and a range follows as usual.
        assert!(class("[--a-c]", f).ends_with("-, a–c"));
        assert!(class("[a-]", f).ends_with("a, -"));
        assert!(class("[]a]", f).ends_with("], a"));
        // Spaces around the dash of a range, with x on.
        assert!(class("[ a - z ]", x).ends_with("a–z"));
        assert!(class("[ ^ ]a]", x).ends_with("], a"));
        assert!(class("[[:alpha:]_]", f).ends_with("[:alpha:], _"));
        // No POSIX name: a nested class.
        assert!(class("[[:a]b:]", f).ends_with("[: a], b, :"));
    }

    #[test]
    fn explains_quantifier_across_spaces() {
        let x = Flags { x: true, ..Default::default() };
        let src = |p: &str| explain(p, x).iter().map(|t| p[t.start..t.end].to_string()).collect::<Vec<_>>();
        assert_eq!(src("ab +"), vec!["a", "b", " ", "+"]);
        assert_eq!(src("đỗ # c\n*"), vec!["đ", "ỗ", " ", "# c", "\n", "*"]);
        assert_eq!(src("a{2} ?"), vec!["a", "{2} ?"]);
        assert!(build("a{2} ?", x).is_ok());
    }

    #[test]
    fn rejected_groups_keep_their_parentheses() {
        for p in ["(?>(a)b)", "(?<n)", "(?z:a)", "(?|a|b)", "(?z)a", "(?'n'a)"] {
            let toks = explain(p, Flags::default());
            assert!(build(p, Flags::default()).is_err(), "{p}");
            assert_eq!(toks.iter().filter(|t| t.kind == Tk::Bad).count(), 1, "{p}");
        }
        let t = tree("(?>(a)b)c");
        assert_eq!((t[1].0, t[1].2.as_str()), (None, "(?>(a)b)"));
        assert_eq!((t[2].0, t[2].2.as_str(), t[2].3), (Some(1), "(a)", 2));
        assert_eq!(tree("(?z:a)(b)")[2].3, 1);
        assert_eq!(tree("(?z)(b)")[1].3, 1);
    }

    #[test]
    fn php_keeps_line_breaks() {
        let php = code_snippet(CodeLang::Php, "a # c/d\nb", Flags { x: true, ..Default::default() });
        assert!(php.contains("'/a # c\\\\/d\nb/xu'"), "{}", php);
        assert_eq!(slashed("a\\\nb"), r"a\nb");
        assert!(code_snippet(CodeLang::Go, "a\rb", Flags::default()).contains(r#""a\rb""#));
    }

    #[test]
    fn code_snippets() {
        let f = Flags { i: true, m: true, ..Default::default() };
        let js = code_snippet(CodeLang::Js, r"a/b\/c", f);
        assert!(js.contains(r"/a\/b\/c/gim"), "{}", js);
        let py = code_snippet(CodeLang::Python, r#"(?<n>")\d"#, f);
        assert!(py.contains(r#"re.compile(r'(?P<n>")\d', re.IGNORECASE | re.MULTILINE)"#), "{}", py);
        assert!(code_snippet(CodeLang::Python, r"a\\", Flags::default()).contains(r"r'a\\'") || code_snippet(CodeLang::Python, r"a\\", Flags::default()).contains(r#"r"a\\""#));
        assert!(code_snippet(CodeLang::Python, "a\\", Flags::default()).contains(r#""a\\""#));
        let go = code_snippet(CodeLang::Go, r"(?<w>\w+)", Flags { u: true, ..f });
        assert!(go.contains(r"regexp.MustCompile(`(?imU)(?P<w>\w+)`)"), "{}", go);
        assert!(!go.contains("//"));
        let java = code_snippet(CodeLang::Java, r#"\d+"x"#, Flags { i: true, ..Default::default() });
        assert!(java.contains(r#"Pattern.compile("\\d+\"x", Pattern.CASE_INSENSITIVE | Pattern.UNICODE_CASE)"#), "{}", java);
        let cs = code_snippet(CodeLang::CSharp, r#"\d"q""#, Flags { s: true, ..Default::default() });
        assert!(cs.contains(r#"new Regex(@"\d""q""", RegexOptions.Singleline)"#), "{}", cs);
        let php = code_snippet(CodeLang::Php, r"it's/\d", Flags { u: true, ..Default::default() });
        assert!(php.contains(r"preg_match_all('/it\'s\\/\\d/Uu'"), "{}", php);
        // Flags a language lacks get a note line.
        let js_x = code_snippet(CodeLang::Js, "a", Flags { x: true, u: true, ..Default::default() });
        assert!(js_x.starts_with("// ") && js_x.lines().next().unwrap().contains("xU"), "{}", js_x);
        assert!(code_snippet(CodeLang::Js, r"\p{L}+", Flags::default()).contains("/gu;"));
    }

    #[test]
    fn saved_patterns() {
        let mut list = vec![];
        assert!(!upsert(&mut list, SavedPat { name: "  ".into(), pattern: "a   b\nc".into(), ..Default::default() }));
        assert_eq!(list[0].name, "a b c");
        assert!(!upsert(&mut list, SavedPat { name: "Email".into(), pattern: "x".into(), ..Default::default() }));
        assert!(upsert(&mut list, SavedPat { name: "email".into(), pattern: "y".into(), flags: "i".into(), tpl: "$1".into(), tests: vec![Case { input: "a".into(), expect: true }], tests_whole: true, text: String::new() }));
        assert_eq!(list.len(), 2);
        assert_eq!((list[0].name.as_str(), list[0].pattern.as_str()), ("email", "y"));
        assert!(default_name(&"x".repeat(50)).ends_with('…'));
        let f = SavedFile { patterns: list.clone(), whole_line: true, ..Default::default() };
        let back = saved_from_json(&serde_json::to_string(&f).unwrap());
        assert_eq!(back, f);
        assert_eq!(saved_from_json("\u{feff}{\"patterns\":[{\"name\":\"e\",\"pattern\":\"\"}]}"), SavedFile::default());
        assert_eq!(saved_from_json("not json"), SavedFile::default());
    }

    #[test]
    fn unit_test_cases() {
        let cases = vec![Case { input: "ab12".into(), expect: true }, Case { input: "12".into(), expect: true }, Case { input: "xy".into(), expect: false }];
        assert_eq!(run_cases(r"\d+", Flags::default(), false, &cases).unwrap(), vec![true, true, false]);
        assert_eq!(run_cases(r"\d+", Flags::default(), true, &cases).unwrap(), vec![false, true, false]);
        assert_eq!(run_cases("AB", Flags { i: true, ..Default::default() }, false, &cases).unwrap(), vec![true, false, false]);
        assert!(run_cases("(", Flags::default(), false, &cases).is_err());
        assert!(run_cases("a", Flags::default(), false, &[]).unwrap().is_empty());
        let made = cases_from_lines(r"^\d+$", Flags::default(), false, "12\r\nab\n\n12\nxy", &cases[2..]).unwrap();
        assert_eq!(made, vec![Case { input: "12".into(), expect: true }, Case { input: "ab".into(), expect: false }]);
        let many: String = (0..MAX_CASES + 10).map(|i| format!("{}\n", i)).collect();
        assert_eq!(cases_from_lines("1", Flags::default(), false, &many, &cases).unwrap().len(), MAX_CASES - cases.len());
        // Saved with the pattern.
        let f = SavedFile { patterns: vec![SavedPat { name: "n".into(), pattern: "a".into(), tests: cases.clone(), tests_whole: true, ..Default::default() }], whole_line: false, ..Default::default() };
        assert_eq!(saved_from_json(&serde_json::to_string(&f).unwrap()), f);
        // Older files without tests still load.
        let old = saved_from_json(r#"{"patterns":[{"name":"e","pattern":"x","flags":"i","tpl":""}]}"#);
        assert!(old.patterns[0].tests.is_empty() && !old.patterns[0].tests_whole);
    }

    fn tree(p: &str) -> Vec<(Option<usize>, Option<String>, String, usize, usize)> {
        let toks = explain(p, Flags::default());
        group_tree(p, &toks).into_iter().map(|g| (g.index, g.name, p[g.start..g.end].to_string(), g.depth, g.alts)).collect()
    }

    #[test]
    fn group_tree_nodes() {
        let pat = r"(?<y>\d{4})-((\d\d)|x)(?:z(?i:q))";
        assert_eq!(
            tree(pat),
            vec![
                (Some(0), None, pat.to_string(), 0, 0),
                (Some(1), Some("y".to_string()), r"(?<y>\d{4})".to_string(), 1, 0),
                (Some(2), None, r"((\d\d)|x)".to_string(), 1, 1),
                (Some(3), None, r"(\d\d)".to_string(), 2, 0),
                (None, None, "(?:z(?i:q))".to_string(), 1, 0),
                (None, None, "(?i:q)".to_string(), 2, 0),
            ]
        );
        // The numbers agree with the regex crate's.
        assert_eq!(re(pat).captures_len(), 4);
        assert_eq!(tree("a|b")[0].4, 1);
        assert_eq!(tree(r"(?P<n>a)")[1].1.as_deref(), Some("n"));
        // Unclosed groups run to the end; look-around (rejected by the crate) still nests.
        assert_eq!(tree("(a")[1].2, "(a");
        let la = tree("(?=a)(b)");
        assert_eq!((la[1].0, la[1].2.as_str(), la[2].0), (None, "(?=a)", Some(1)));
        // Escaped and class parentheses are not groups.
        assert_eq!(tree(r"\(a\)[()]").len(), 1);
    }

    #[test]
    fn template_group_refs() {
        let refs = group_refs(&[None, Some("w".into())]);
        assert_eq!(refs, vec!["$0", "${1}", "${w}"]);
        assert_eq!(group_refs(&[]), vec!["$0"]);
        // Braced, so a digit right after the reference stays literal.
        let tpl = format!("{}0{}", refs[1], refs[2]);
        assert_eq!(re(r"(\d)(?<w>[a-z])").replace_all("1a", tpl.as_str()), "10a");
    }

    #[test]
    fn newest_write_skips_stale_snapshots() {
        use std::sync::atomic::{AtomicU64, Ordering};
        use std::sync::Mutex;
        let seq = AtomicU64::new(0);
        let lock = Mutex::new(0u64);
        let a = seq.fetch_add(1, Ordering::SeqCst) + 1;
        let b = seq.fetch_add(1, Ordering::SeqCst) + 1;
        let mut wrote = Vec::new();
        // The newer one runs first; the older one, finishing later, must not overwrite it.
        assert!(super::newest_write(&seq, &lock, b, || wrote.push(b)));
        assert!(!super::newest_write(&seq, &lock, a, || wrote.push(a)));
        // An older snapshot whose newer one is still pending is skipped too.
        let c = seq.fetch_add(1, Ordering::SeqCst) + 1;
        let d = seq.fetch_add(1, Ordering::SeqCst) + 1;
        assert!(!super::newest_write(&seq, &lock, c, || wrote.push(c)));
        assert!(super::newest_write(&seq, &lock, d, || wrote.push(d)));
        assert_eq!(wrote, vec![b, d]);
    }

    #[test]
    fn busy_guard_frees_the_worker_even_on_panic() {
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::sync::Arc;
        let flag = Arc::new(AtomicBool::new(true));
        drop(super::Busy(flag.clone()));
        assert!(!flag.load(Ordering::SeqCst));
        flag.store(true, Ordering::SeqCst);
        let g = super::Busy(flag.clone());
        let r = std::thread::spawn(move || {
            let _g = g;
            panic!("job failed");
        })
        .join();
        assert!(r.is_err());
        assert!(!flag.load(Ordering::SeqCst));
    }
    #[test]
    fn stale_jobs_stop_early_and_fresh_ones_finish() {
        let text = "a ".repeat(50_000);
        let r = re("a");
        assert!(find_all_stop(&r, &text, MAX_KEEP, MAX_COUNT, &|| true).is_none());
        assert!(split_stop(&r, &text, 10, &|| true).is_none());
        assert!(line_results_stop(&r, &"a\n".repeat(10_000), 10, &|| true).is_none());
        assert!(replace_capped(&r, &text, "b", 10, MAX_OUT, &|| true).is_none());
        // Never stopped: the same results as the plain forms.
        assert_eq!(find_all_stop(&r, &text, 10, MAX_COUNT, &|| false), Some(find_all(&r, &text, 10, MAX_COUNT)));
        assert_eq!(find_all(&r, &text, 10, MAX_COUNT).1, 50_000);
        // Small jobs never even ask.
        assert!(find_all_stop(&r, "a a", 10, 10, &|| true).is_some());
    }

    #[test]
    fn replace_output_is_cut_but_counted() {
        let text = "x".repeat(1000);
        let (out, spans, n, cut) = replace_capped(&re(""), &text, "$0$0$0$0", 10, 100, &|| false).unwrap();
        assert!(cut);
        assert_eq!(n, 1001, "every empty match is still counted");
        assert!(out.len() <= 100 + 8 && out.len() > 100);
        assert_eq!(spans.len(), 10);
        // Under the cap: identical to replace_all.
        let (out, _, n, cut) = replace_capped(&re("x"), "axbx", "[$0]", 10, 100, &|| false).unwrap();
        assert_eq!((out.as_str(), n, cut), ("a[x]b[x]", 2, false));
        assert_eq!(replace_preview(&re("x"), "axbx", "[$0]", 10).0, re("x").replace_all("axbx", "[$0]"));
    }

    #[test]
    fn list_output_has_one_expansion_per_line() {
        let r = re(r"(\w+)@(\w+)");
        let (out, spans, n, cut) = list_capped(&r, "a@b, cc@dd!", "$2", 10, 100, &|| false).unwrap();
        assert_eq!((out.as_str(), n, cut), ("b\ndd", 2, false));
        assert_eq!(spans, vec![(0, 1), (2, 4)]);
        // An empty template lists the matches themselves.
        assert_eq!(list_capped(&r, "a@b, cc@dd!", "", 10, 100, &|| false).unwrap().0, "a@b\ncc@dd");
        assert_eq!(list_capped(&re(r"(\w+)@"), "Đỗ@hà", "<$1>", 10, 100, &|| false).unwrap().0, "<Đỗ>");
        assert_eq!(list_capped(&r, "none", "$1", 10, 100, &|| false).unwrap(), (String::new(), Vec::new(), 0, false));
        // Cut past the cap, still all counted.
        let (out, spans, n, cut) = list_capped(&re("x"), &"x".repeat(1000), "$0", 3, 10, &|| false).unwrap();
        assert_eq!((out.as_str(), spans.len(), n, cut), ("x\nx\nx\nx\nx\nx", 3, 1000, true));
    }

    #[test]
    fn matches_as_a_table_and_group_presence() {
        let text = "k1=v\t1;k2;";
        let r = re(r"(?<key>k\d)(?:=([^;]*))?;");
        let (hits, _, _) = find_all(&r, text, 10, 10);
        let names: Vec<Option<String>> = r.capture_names().skip(1).map(|n| n.map(str::to_string)).collect();
        let tsv = hits_tsv(text, &hits, &names);
        assert_eq!(tsv, "#\tmatch\t1 key\t2\n1\tk1=v\\t1;\tk1\tv\\t1\n2\tk2;\tk2\t\n");
        assert_eq!(tsv.lines().count(), 3, "a tab inside a value stays on its row");
        assert_eq!(group_presence(&hits, names.len()), vec![2, 1]);
        assert_eq!(hits_tsv("", &[], &[]), "#\tmatch\n");
        // Backslashes and newlines are escaped too, so the table reads back unambiguously.
        let (h, _, _) = find_all(&re(r"(?s).+"), "a\\n\nb", 1, 1);
        assert_eq!(hits_tsv("a\\n\nb", &h, &[]).lines().nth(1), Some("1\ta\\\\n\\nb"));
    }

    #[test]
    fn deep_class_nesting_does_not_overflow_the_explainer() {
        let pat = "[".repeat(200_000);
        let toks = explain(&pat, Flags::default());
        assert!(!toks.is_empty());
        assert_eq!(toks.last().map(|t| t.end), Some(pat.len()));
        // Still described normally at a sane depth.
        let toks = explain("[a[b]]", Flags::default());
        assert_eq!(toks.len(), 1);
        assert_eq!(toks[0].kind, Tk::Class);
    }

    #[test]
    fn long_patterns_explain_quickly() {
        let pat = "ab+".repeat(20_000);
        let t0 = std::time::Instant::now();
        let toks = explain(&pat, Flags::default());
        assert!(t0.elapsed().as_secs_f32() < 5.0);
        // In order and not overlapping: the binary search of the pattern colouring relies on it.
        for w in toks.windows(2) {
            assert!(w[0].end <= w[1].start, "{:?}", &w[..]);
        }
    }
    #[test]
    fn recent_patterns_move_up_and_stay_short() {
        let mut list = Vec::new();
        assert!(!push_recent(&mut list, "", ""));
        assert!(push_recent(&mut list, "a+", ""));
        assert!(!push_recent(&mut list, "a+", ""), "already first: no write");
        assert!(push_recent(&mut list, "a+", "i"), "other flags are another entry");
        assert!(push_recent(&mut list, "b", ""));
        assert!(push_recent(&mut list, "a+", ""));
        let v: Vec<(&str, &str)> = list.iter().map(|x| (x.pattern.as_str(), x.flags.as_str())).collect();
        assert_eq!(v, vec![("a+", ""), ("b", ""), ("a+", "i")]);
        for k in 0..40 {
            push_recent(&mut list, &format!("p{k}"), "");
        }
        assert_eq!(list.len(), MAX_RECENT);
        assert_eq!(list[0].pattern, "p39");
        // Older files without the list still load; a hand-edited one is tidied.
        assert!(saved_from_json(r#"{"patterns":[],"whole_line":true}"#).recent.is_empty());
        let many: Vec<String> = (0..30).map(|k| format!(r#"{{"pattern":"x{k}"}}"#)).collect();
        let s = saved_from_json(&format!(r#"{{"recent":[{{"pattern":""}},{}]}}"#, many.join(",")));
        assert_eq!(s.recent.len(), MAX_RECENT);
        assert_eq!(s.recent[0].pattern, "x0");
    }

    #[test]
    fn selection_is_escaped_into_a_literal_pattern() {
        let src = "a.b (c)\t[1]*$\nx#y";
        let lit = escape_literal(src, false);
        assert!(!lit.contains('\n') && !lit.contains('\t'));
        let r = re(&format!("^{lit}$"));
        assert!(r.is_match(src));
        assert!(!r.is_match("aXb (c)\t[1]*$\nx#y"));
        // With x on, spaces and the comment sign must not be ignored.
        let x = Flags { x: true, ..Default::default() };
        let src = "a b # c\u{a0}d";
        let lit = escape_literal(src, true);
        let r = build(&format!("^{lit}$"), x).unwrap();
        assert!(r.is_match(src));
        assert!(!r.is_match("ab # c\u{a0}d"));
        // Unicode stays as it is.
        assert_eq!(escape_literal("Đỗ", false), "Đỗ");
    }

    #[test]
    fn session_survives_a_round_trip() {
        let work = SavedPat { pattern: r"(\d+)".into(), flags: "im".into(), tpl: "${1}".into(), ..Default::default() };
        let s = Session { work, mode: "replace".into(), list: true, split: 0.5, split_v: 0.25 };
        let text = serde_json::to_string(&s).unwrap();
        assert_eq!(serde_json::from_str::<Session>(&text).unwrap().clean(), s);
        // Missing fields take their defaults.
        assert_eq!(serde_json::from_str::<Session>("{}").unwrap(), Session::default());
    }

    #[test]
    fn session_holds_no_test_text() {
        // As an earlier build wrote it: the text and the tests go, the rest stays.
        let old = r#"{"work":{"name":"log","pattern":"a+","flags":"i","tpl":"$0","tests":[{"input":"tok-SECRET","expect":true}],"tests_whole":true,"text":"tok-SECRET"},"mode":"split"}"#;
        let kept: Session = serde_json::from_str(old).unwrap();
        let s = kept.clone().clean();
        assert_ne!(s, kept);
        assert_eq!((s.work.pattern.as_str(), s.work.flags.as_str(), s.work.tpl.as_str(), s.mode.as_str()), ("a+", "i", "$0", "split"));
        assert!(!serde_json::to_string(&s).unwrap().contains("SECRET"));
        assert_eq!(s.clone().clean(), s);
    }

    #[test]
    fn a_file_in_the_test_text_can_be_undone_and_is_not_kept() {
        let mut s = super::State::default();
        s.text = "typed".into();
        s.set_file_text("SECRET log".into());
        assert!(s.text_file);
        assert!(!serde_json::to_string(&s.session_now()).unwrap().contains("SECRET"));
        s.undo_text();
        assert_eq!((s.text.as_str(), s.text_file), ("typed", false));
        // Again: forward, and the text is still known to be a file's.
        s.undo_text();
        assert_eq!((s.text.as_str(), s.text_file), ("SECRET log", true));
    }

    #[test]
    fn slash_form_keeps_escaped_slashes() {
        assert_eq!(slashed(r"a/b\/c"), r"a\/b\/c");
        assert_eq!(slashed("a\nb"), r"a\nb");
    }
}
