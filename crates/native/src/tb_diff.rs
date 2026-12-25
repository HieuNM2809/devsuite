//! Toolbox page "So sánh văn bản": two texts side by side or as one unified list, with word,
//! character or automatic (characters for a lone changed line) highlights inside changed lines, clipboard paste into the empty side, options to ignore whitespace / case / blank lines,
//! next / previous change, copying changes to the left or right (Alt+← / Alt+→, with undo and
//! redo) and saving an edited file back, finding text (Ctrl+F), UTF-8 and UTF-16 files, a minimap and a patch (unified diff) to
//! copy or save. Two folders can be compared too: a list of the files that differ, each opened
//! with a click.
//!
//! The diff runs on a worker thread (Myers, linear space, after dropping lines found on one side
//! only) and the views draw only the rows on screen, so 20 000-line files stay smooth.

use std::collections::HashSet;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::sync::Arc;

use eframe::egui::{self, Color32, FontId, Rect, RichText, Sense, Stroke, Vec2};
use serde::{Deserialize, Serialize};

use crate::i18n::{t, tf};
use crate::kit;
use crate::theme::Palette;

pub use engine::{Diff, Kind, Opts};

// =============================================================================================
// The diff engine: std only, no egui, so it can be tested on its own.

pub mod engine {
    use std::borrow::Cow;
    use std::collections::HashMap;
    use std::ops::Range;

    /// What the comparison ignores.
    #[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
    pub struct Opts {
        /// Every whitespace character (like `diff -w`).
        pub ws: bool,
        /// Upper / lower case.
        pub case: bool,
        /// Lines that are empty or only whitespace.
        pub blank: bool,
    }

    /// The kind of a side-by-side row.
    #[derive(Clone, Copy, PartialEq, Eq, Debug)]
    pub enum Kind {
        /// The same line on both sides (under the options).
        Same,
        /// A blank line the options leave out (one side or both).
        Ign,
        /// Only on the left.
        Del,
        /// Only on the right.
        Ins,
        /// Changed: a left line paired with a right line.
        Mod,
    }

    impl Kind {
        pub fn change(self) -> bool {
            matches!(self, Kind::Del | Kind::Ins | Kind::Mod)
        }
    }

    /// One row of the side-by-side view: a left line, a right line or both (0-based indices).
    #[derive(Clone, Copy, PartialEq, Eq, Debug)]
    pub struct Row {
        pub kind: Kind,
        pub l: Option<u32>,
        pub r: Option<u32>,
    }

    /// One line of the unified view / patch: `b' '`, `b'-'` or `b'+'`.
    #[derive(Clone, Copy, PartialEq, Eq, Debug)]
    pub struct ULine {
        pub sign: u8,
        pub l: Option<u32>,
        pub r: Option<u32>,
        /// The side-by-side row it comes from (for the word highlights).
        pub row: u32,
        /// A real change (ignored blank lines are not).
        pub change: bool,
    }

    /// A finished comparison.
    #[derive(Default, Debug)]
    pub struct Diff {
        pub left: Vec<String>,
        pub right: Vec<String>,
        /// Whether each text ends with a newline.
        pub left_nl: bool,
        pub right_nl: bool,
        pub rows: Vec<Row>,
        pub ulines: Vec<ULine>,
        /// The changes: runs of changed rows / changed unified lines (one to one).
        pub blocks: Vec<Range<u32>>,
        pub ublocks: Vec<Range<u32>>,
        /// Lines added (right side) and removed (left side).
        pub added: usize,
        pub removed: usize,
        pub opts: Opts,
        /// How each text ends its lines (the comparison itself does not look at that).
        pub left_eol: Eol,
        pub right_eol: Eol,
        /// For each line: whether a carriage return stood at its end (a patch writes it again).
        pub left_cr: Vec<bool>,
        pub right_cr: Vec<bool>,
        /// The two texts are the same to the last character, line ends included.
        pub exact: bool,
        /// Columns of the widest line on either side (as drawn: a tab is four).
        pub widest: usize,
    }

    /// The line ends a text uses.
    #[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
    pub enum Eol {
        /// No line end at all.
        #[default]
        None,
        Lf,
        Crlf,
        Mixed,
    }

    pub fn eol_of(s: &str) -> Eol {
        let all = s.bytes().filter(|&c| c == b'\n').count();
        let crlf = s.matches("\r\n").count();
        match (all, crlf) {
            (0, _) => Eol::None,
            (_, 0) => Eol::Lf,
            (a, c) if a == c => Eol::Crlf,
            _ => Eol::Mixed,
        }
    }

    /// Bytes of a line that are drawn; the rest of a longer one is cut.
    pub const SHOWN: usize = 4000;

    /// A line's drawn part, cut at a character boundary.
    pub fn shown(l: &str) -> &str {
        if l.len() <= SHOWN {
            return l;
        }
        let mut e = SHOWN;
        while !l.is_char_boundary(e) {
            e -= 1;
        }
        &l[..e]
    }

    fn columns(l: &str) -> usize {
        shown(l).chars().map(|c| if c == '\t' { 4 } else { 1 }).sum()
    }

    /// Splits a text into lines without their endings (`\n` or `\r\n`); also says whether the
    /// text ends with a newline. A leading BOM is dropped.
    pub fn split_lines(s: &str) -> (Vec<String>, bool) {
        let s = s.strip_prefix('\u{feff}').unwrap_or(s);
        if s.is_empty() {
            return (Vec::new(), true);
        }
        let nl = s.ends_with('\n');
        let body = if nl { &s[..s.len() - 1] } else { s };
        (body.split('\n').map(|l| l.strip_suffix('\r').unwrap_or(l).to_string()).collect(), nl)
    }

    /// For each line of [`split_lines`]: whether a `\r` was taken off its end.
    fn carriage_returns(s: &str) -> Vec<bool> {
        s.strip_prefix('\u{feff}').unwrap_or(s).split_inclusive('\n').map(|l| l.strip_suffix('\n').unwrap_or(l).ends_with('\r')).collect()
    }

    pub fn is_blank(l: &str) -> bool {
        l.trim().is_empty()
    }

    /// The text a line is compared by.
    fn key_text(l: &str, o: Opts) -> Cow<'_, str> {
        let mut s = Cow::Borrowed(l);
        if o.ws && l.chars().any(char::is_whitespace) {
            s = Cow::Owned(l.chars().filter(|c| !c.is_whitespace()).collect());
        }
        if o.case {
            s = Cow::Owned(s.to_lowercase());
        }
        s
    }

    /// A line left out of the matching.
    const SKIP: u32 = u32::MAX;

    /// Interns strings into small ids so the diff compares integers.
    #[derive(Default)]
    struct Interner(HashMap<String, u32>);

    impl Interner {
        fn id(&mut self, s: Cow<'_, str>) -> u32 {
            if let Some(&v) = self.0.get(s.as_ref()) {
                return v;
            }
            let v = self.0.len() as u32;
            self.0.insert(s.into_owned(), v);
            v
        }
    }

    /// Compares two texts.
    pub fn diff_texts(a: &str, b: &str, o: Opts) -> Diff {
        let (left, left_nl) = split_lines(a);
        let (right, right_nl) = split_lines(b);
        let mut d = diff_lines(left, left_nl, right, right_nl, o);
        d.left_eol = eol_of(a);
        d.right_eol = eol_of(b);
        d.left_cr = carriage_returns(a);
        d.right_cr = carriage_returns(b);
        d.exact = a.strip_prefix('\u{feff}').unwrap_or(a) == b.strip_prefix('\u{feff}').unwrap_or(b);
        d.widest = d.left.iter().chain(&d.right).map(|l| columns(l)).max().unwrap_or(0);
        d
    }

    /// Compares two lists of lines.
    pub fn diff_lines(left: Vec<String>, left_nl: bool, right: Vec<String>, right_nl: bool, o: Opts) -> Diff {
        let mut ids = Interner::default();
        let mut key = |l: &String| if o.blank && is_blank(l) { SKIP } else { ids.id(key_text(l, o)) };
        let ka: Vec<u32> = left.iter().map(&mut key).collect();
        let kb: Vec<u32> = right.iter().map(&mut key).collect();
        let pairs = match_seq(&ka, &kb);

        let (n, m) = (left.len(), right.len());
        let mut rows = Vec::with_capacity(n.max(m) + 16);
        let (mut i, mut j) = (0usize, 0usize);
        for &(pa, pb) in pairs.iter().chain(std::iter::once(&(n, m))) {
            gap(&left, &right, i..pa, j..pb, o, &mut rows);
            if pa < n && pb < m {
                rows.push(Row { kind: Kind::Same, l: Some(pa as u32), r: Some(pb as u32) });
            }
            i = pa + 1;
            j = pb + 1;
        }

        let blocks = runs(rows.len(), |k| rows[k].kind.change());
        let mut added = 0;
        let mut removed = 0;
        for r in rows.iter().filter(|r| r.kind.change()) {
            added += r.r.is_some() as usize;
            removed += r.l.is_some() as usize;
        }
        let ulines = unify(&rows);
        let ublocks = runs(ulines.len(), |k| ulines[k].change);
        Diff { left, right, left_nl, right_nl, rows, ulines, blocks, ublocks, added, removed, opts: o, ..Default::default() }
    }

    /// Changes up to this many removed × added lines look for similar lines to pair.
    const PAIR_CELLS: usize = 2_500;
    /// How alike (Dice coefficient of character pairs) two lines must be to be paired out of order.
    const PAIR_MIN: f32 = 0.5;

    /// The rows between two matched lines. Lines that are clearly alike are paired first (so
    /// "one line removed, then that next line edited" pairs the edited line with its new form
    /// instead of with the removed one, and its word highlights make sense); the rest pair in
    /// order.
    fn gap(left: &[String], right: &[String], a: Range<usize>, b: Range<usize>, o: Opts, rows: &mut Vec<Row>) {
        let blank_in = o.blank && (left[a.clone()].iter().any(|l| is_blank(l)) || right[b.clone()].iter().any(|l| is_blank(l)));
        let small = !a.is_empty() && !b.is_empty() && a.len() * b.len() <= PAIR_CELLS && a.len() + b.len() > 2;
        if !blank_in && small {
            let anchors = similar_pairs(&left[a.clone()], &right[b.clone()], o);
            if !anchors.is_empty() {
                let (mut i, mut j) = (a.start, b.start);
                for (x, y) in anchors {
                    let (x, y) = (a.start + x, b.start + y);
                    gap_in_order(left, right, i..x, j..y, o.blank, rows);
                    rows.push(Row { kind: Kind::Mod, l: Some(x as u32), r: Some(y as u32) });
                    i = x + 1;
                    j = y + 1;
                }
                gap_in_order(left, right, i..a.end, j..b.end, o.blank, rows);
                return;
            }
        }
        gap_in_order(left, right, a, b, o.blank, rows);
    }

    /// Sorted character pairs of a line's first 400 characters, as compared (options applied).
    fn bigrams(l: &str, o: Opts) -> Vec<u64> {
        let k = key_text(l.trim(), o);
        let cs: Vec<char> = k.chars().take(400).collect();
        let mut v: Vec<u64> = cs.windows(2).map(|w| ((w[0] as u64) << 32) | w[1] as u64).collect();
        if v.is_empty() {
            v.extend(cs.first().map(|&c| c as u64));
        }
        v.sort_unstable();
        v
    }

    /// The Dice coefficient of two sorted bigram lists: 1 for the same, 0 for nothing shared.
    pub fn dice(a: &[u64], b: &[u64]) -> f32 {
        if a.is_empty() && b.is_empty() {
            return 1.0;
        }
        let (mut i, mut j, mut both) = (0, 0, 0usize);
        while i < a.len() && j < b.len() {
            match a[i].cmp(&b[j]) {
                std::cmp::Ordering::Less => i += 1,
                std::cmp::Ordering::Greater => j += 1,
                std::cmp::Ordering::Equal => {
                    both += 1;
                    i += 1;
                    j += 1;
                }
            }
        }
        2.0 * both as f32 / (a.len() + b.len()) as f32
    }

    /// How alike two lines are, 0 to 1 (the options apply).
    pub fn line_similarity(a: &str, b: &str, o: Opts) -> f32 {
        dice(&bigrams(a, o), &bigrams(b, o))
    }

    /// The pairs (in order) of alike removed / added lines with the most likeness in all: a
    /// weighted LCS where only pairs at least `PAIR_MIN` alike may be taken.
    pub fn similar_pairs(a: &[String], b: &[String], o: Opts) -> Vec<(usize, usize)> {
        let (n, m) = (a.len(), b.len());
        let ga: Vec<Vec<u64>> = a.iter().map(|l| bigrams(l, o)).collect();
        let gb: Vec<Vec<u64>> = b.iter().map(|l| bigrams(l, o)).collect();
        let w = |i: usize, j: usize| {
            let s = dice(&ga[i], &gb[j]);
            (s >= PAIR_MIN).then_some(s)
        };
        // best[i][j]: the most likeness pairing a[i..] with b[j..].
        let mut best = vec![0f32; (n + 1) * (m + 1)];
        let mut take = vec![false; (n + 1) * (m + 1)];
        let at = |i: usize, j: usize| i * (m + 1) + j;
        for i in (0..n).rev() {
            for j in (0..m).rev() {
                let skip = best[at(i + 1, j)].max(best[at(i, j + 1)]);
                let pair = w(i, j).map(|s| s + best[at(i + 1, j + 1)]);
                match pair {
                    // Ties go to pairing, earliest first: in-order pairing stays the default.
                    Some(v) if v >= skip => {
                        best[at(i, j)] = v;
                        take[at(i, j)] = true;
                    }
                    _ => best[at(i, j)] = skip,
                }
            }
        }
        let mut out = Vec::new();
        let (mut i, mut j) = (0, 0);
        while i < n && j < m {
            if take[at(i, j)] {
                out.push((i, j));
                i += 1;
                j += 1;
            } else if best[at(i + 1, j)] >= best[at(i, j + 1)] {
                i += 1;
            } else {
                j += 1;
            }
        }
        out
    }

    /// How much of the two texts is the same, 0 to 1: twice the unchanged lines over all lines
    /// (blank lines the options leave out are not counted). Two empty texts are the same.
    pub fn similarity(d: &Diff) -> f32 {
        let same = d.rows.iter().filter(|r| r.kind == Kind::Same).count();
        let ign: usize = d.rows.iter().filter(|r| r.kind == Kind::Ign).map(|r| r.l.is_some() as usize + r.r.is_some() as usize).sum();
        let all = (d.left.len() + d.right.len()).saturating_sub(ign);
        if all == 0 {
            return 1.0;
        }
        (2 * same) as f32 / all as f32
    }

    /// Changed lines paired in order, ignored blank lines kept apart so they never pair with a
    /// real line.
    fn gap_in_order(left: &[String], right: &[String], a: Range<usize>, b: Range<usize>, blank: bool, rows: &mut Vec<Row>) {
        let (mut i, mut j) = (a.start, b.start);
        while i < a.end || j < b.end {
            let lb = blank && i < a.end && is_blank(&left[i]);
            let rb = blank && j < b.end && is_blank(&right[j]);
            let (kind, l, r) = if lb && rb {
                (Kind::Ign, Some(i), Some(j))
            } else if lb {
                (Kind::Ign, Some(i), None)
            } else if rb {
                (Kind::Ign, None, Some(j))
            } else if i < a.end && j < b.end {
                (Kind::Mod, Some(i), Some(j))
            } else if i < a.end {
                (Kind::Del, Some(i), None)
            } else {
                (Kind::Ins, None, Some(j))
            };
            i += l.is_some() as usize;
            j += r.is_some() as usize;
            rows.push(Row { kind, l: l.map(|x| x as u32), r: r.map(|x| x as u32) });
        }
    }

    /// Maximal runs of indices where `f` holds.
    fn runs(n: usize, f: impl Fn(usize) -> bool) -> Vec<Range<u32>> {
        let mut out = Vec::new();
        let mut k = 0;
        while k < n {
            if f(k) {
                let s = k;
                while k < n && f(k) {
                    k += 1;
                }
                out.push(s as u32..k as u32);
            } else {
                k += 1;
            }
        }
        out
    }

    /// The unified lines: each run of changed rows as its removed lines, then its added lines.
    fn unify(rows: &[Row]) -> Vec<ULine> {
        let mut out = Vec::with_capacity(rows.len() + rows.len() / 4);
        let mut k = 0;
        while k < rows.len() {
            let r = rows[k];
            if r.kind.change() {
                let s = k;
                while k < rows.len() && rows[k].kind.change() {
                    k += 1;
                }
                for (q, row) in rows[s..k].iter().enumerate() {
                    if let Some(l) = row.l {
                        out.push(ULine { sign: b'-', l: Some(l), r: None, row: (s + q) as u32, change: true });
                    }
                }
                for (q, row) in rows[s..k].iter().enumerate() {
                    if let Some(x) = row.r {
                        out.push(ULine { sign: b'+', l: None, r: Some(x), row: (s + q) as u32, change: true });
                    }
                }
                continue;
            }
            let sign = match (r.l, r.r) {
                (Some(_), Some(_)) => b' ',
                (Some(_), None) => b'-',
                _ => b'+',
            };
            out.push(ULine { sign, l: r.l, r: r.r, row: k as u32, change: false });
            k += 1;
        }
        out
    }

    /// The matched pairs (a longest common subsequence, in order) of two id sequences. Ids found
    /// on one side only (and `SKIP`) are dropped first: they can never match, and dropping them
    /// keeps Myers fast on files that are mostly different.
    pub fn match_seq(a: &[u32], b: &[u32]) -> Vec<(usize, usize)> {
        let top = a.iter().chain(b).filter(|&&x| x != SKIP).max().map_or(0, |&x| x as usize + 1);
        let mut in_a = vec![false; top];
        let mut in_b = vec![false; top];
        a.iter().filter(|&&x| x != SKIP).for_each(|&x| in_a[x as usize] = true);
        b.iter().filter(|&&x| x != SKIP).for_each(|&x| in_b[x as usize] = true);
        let ai: Vec<usize> = (0..a.len()).filter(|&i| a[i] != SKIP && in_b[a[i] as usize]).collect();
        let bi: Vec<usize> = (0..b.len()).filter(|&j| b[j] != SKIP && in_a[b[j] as usize]).collect();
        let ak: Vec<u32> = ai.iter().map(|&i| a[i]).collect();
        let bk: Vec<u32> = bi.iter().map(|&j| b[j]).collect();
        myers(&ak, &bk).into_iter().map(|(x, y)| (ai[x], bi[y])).collect()
    }

    /// The `V` array of Myers' algorithm, indexed by diagonal k (may be negative).
    struct V {
        off: isize,
        v: Vec<isize>,
    }

    impl V {
        fn new(d_max: usize) -> V {
            V { off: d_max as isize + 1, v: vec![0; 2 * d_max + 3] }
        }
        fn get(&self, k: isize) -> isize {
            self.v[(k + self.off) as usize]
        }
        fn set(&mut self, k: isize, x: isize) {
            self.v[(k + self.off) as usize] = x;
        }
    }

    /// How many steps one comparison may take before the rest of a block is shown as removed
    /// and added lines instead (keeps pathological inputs bounded).
    const WORK: u64 = 80_000_000;

    /// Myers' O((N+M)D) diff in linear space (divide and conquer on the middle snake). Returns
    /// the matched pairs in order.
    pub fn myers(a: &[u32], b: &[u32]) -> Vec<(usize, usize)> {
        myers_within(a, b, WORK).0
    }

    /// [`myers`] with its own budget of steps; also says whether that was enough.
    fn myers_within(a: &[u32], b: &[u32], mut work: u64) -> (Vec<(usize, usize)>, bool) {
        let d_max = (a.len() + b.len()).div_ceil(2) + 1;
        let mut vf = V::new(d_max);
        let mut vb = V::new(d_max);
        let mut out = Vec::new();
        conquer(a, 0..a.len(), b, 0..b.len(), &mut vf, &mut vb, &mut work, &mut out);
        (out, work > 0)
    }

    fn prefix(a: &[u32], b: &[u32]) -> usize {
        a.iter().zip(b).take_while(|(x, y)| x == y).count()
    }

    fn suffix(a: &[u32], b: &[u32]) -> usize {
        a.iter().rev().zip(b.iter().rev()).take_while(|(x, y)| x == y).count()
    }

    #[allow(clippy::too_many_arguments)]
    fn conquer(a: &[u32], mut ar: Range<usize>, b: &[u32], mut br: Range<usize>, vf: &mut V, vb: &mut V, work: &mut u64, out: &mut Vec<(usize, usize)>) {
        let p = prefix(&a[ar.clone()], &b[br.clone()]);
        out.extend((0..p).map(|i| (ar.start + i, br.start + i)));
        ar.start += p;
        br.start += p;
        let s = suffix(&a[ar.clone()], &b[br.clone()]);
        ar.end -= s;
        br.end -= s;
        if !ar.is_empty() && !br.is_empty() {
            if let Some((x, y)) = middle_snake(&a[ar.clone()], &b[br.clone()], vf, vb, work) {
                let whole = x == ar.len() && y == br.len();
                if (x > 0 || y > 0) && !whole {
                    conquer(a, ar.start..ar.start + x, b, br.start..br.start + y, vf, vb, work, out);
                    conquer(a, ar.start + x..ar.end, b, br.start + y..br.end, vf, vb, work, out);
                }
            }
        }
        out.extend((0..s).map(|i| (ar.end + i, br.end + i)));
    }

    /// The start of the middle snake of the shortest edit script, or None when the work budget
    /// runs out.
    fn middle_snake(a: &[u32], b: &[u32], vf: &mut V, vb: &mut V, work: &mut u64) -> Option<(usize, usize)> {
        let n = a.len() as isize;
        let m = b.len() as isize;
        let delta = n - m;
        let odd = delta & 1 == 1;
        vf.set(1, 0);
        vb.set(1, 0);
        let d_max = (n + m + 1) / 2 + 1;
        let ok = |x: isize, y: isize| (0..=n).contains(&x) && (0..=m).contains(&y);
        // Past this many edits the search stops and splits at the forward path that got
        // furthest (like GNU diff's "too expensive" heuristic): not always minimal, but bounded.
        let too_expensive = (((n + m) as f64).sqrt() as isize * 4).max(1024);
        for d in 0..d_max {
            if *work == 0 {
                return None;
            }
            if d > too_expensive {
                let mut best: Option<(isize, isize, isize)> = None;
                let mut k = d - 1;
                while k >= -(d - 1) {
                    let x = vf.get(k).min(n);
                    let y = x - k;
                    if ok(x, y) && (x, y) != (0, 0) && (x, y) != (n, m) && best.is_none_or(|b| x + y > b.0) {
                        best = Some((x + y, x, y));
                    }
                    k -= 2;
                }
                return best.map(|(_, x, y)| (x as usize, y as usize));
            }
            *work = work.saturating_sub(2 * d as u64 + 2);
            // Forward.
            let mut k = d;
            while k >= -d {
                let mut x = if k == -d || (k != d && vf.get(k - 1) < vf.get(k + 1)) { vf.get(k + 1) } else { vf.get(k - 1) + 1 };
                let y = x - k;
                let (x0, y0) = (x, y);
                if x < n && y < m && y >= 0 && x >= 0 {
                    let adv = prefix(&a[x as usize..], &b[y as usize..]);
                    *work = work.saturating_sub(adv as u64);
                    x += adv as isize;
                }
                vf.set(k, x);
                if odd && (k - delta).abs() < d && x + vb.get(-(k - delta)) >= n {
                    return ok(x0, y0).then_some((x0 as usize, y0 as usize));
                }
                k -= 2;
            }
            // Backward.
            let mut k = d;
            while k >= -d {
                let mut x = if k == -d || (k != d && vb.get(k - 1) < vb.get(k + 1)) { vb.get(k + 1) } else { vb.get(k - 1) + 1 };
                let mut y = x - k;
                if x < n && y < m && y >= 0 && x >= 0 {
                    let adv = suffix(&a[..(n - x) as usize], &b[..(m - y) as usize]);
                    *work = work.saturating_sub(adv as u64);
                    x += adv as isize;
                    y += adv as isize;
                }
                vb.set(k, x);
                if !odd && (k - delta).abs() <= d && x + vf.get(-(k - delta)) >= n {
                    return ok(n - x, m - y).then_some(((n - x) as usize, (m - y) as usize));
                }
                k -= 2;
            }
        }
        None
    }

    // ---------------------------------------------------------------------------------------
    // Word / character highlights inside a changed line.

    /// The tokens of a line (byte ranges): every character, or words (letters, digits, `_`),
    /// runs of whitespace and single other characters.
    pub fn tokens(s: &str, chars: bool) -> Vec<Range<usize>> {
        tokens_upto(s, chars, usize::MAX).unwrap_or_default()
    }

    /// [`tokens`], or None as soon as there are more than `cap` of them (a minified file's
    /// megabyte-long line is not cut into millions of ranges just to be marked whole).
    fn tokens_upto(s: &str, chars: bool, cap: usize) -> Option<Vec<Range<usize>>> {
        let class = |c: char| if c.is_alphanumeric() || c == '_' { 1 } else if c.is_whitespace() { 2 } else { 0 };
        let mut out: Vec<Range<usize>> = Vec::new();
        let mut prev = 0u8;
        for (i, c) in s.char_indices() {
            let k = class(c);
            let e = i + c.len_utf8();
            match out.last_mut() {
                Some(last) if !chars && k != 0 && k == prev => last.end = e,
                _ => {
                    if out.len() >= cap {
                        return None;
                    }
                    out.push(i..e)
                }
            }
            prev = k;
        }
        Some(out)
    }

    /// Too many tokens: the whole line counts as changed.
    const MAX_TOKENS: usize = 6000;
    /// Steps for the marks of one line: they are worked out while drawing, for every row in view.
    /// Lines so different that this is not enough are marked whole.
    const INTRA_WORK: u64 = 200_000;

    /// The changed byte ranges of two paired lines (left, right).
    pub fn intra(a: &str, b: &str, chars: bool, o: Opts) -> (Vec<Range<usize>>, Vec<Range<usize>>) {
        let whole = |s: &str| if s.is_empty() { Vec::new() } else { vec![0..s.len()] };
        let Some(ta) = tokens_upto(a, chars, MAX_TOKENS) else { return (whole(a), whole(b)) };
        let Some(tb) = tokens_upto(b, chars, MAX_TOKENS - ta.len()) else { return (whole(a), whole(b)) };
        let mut ids = Interner::default();
        let mut key = |s: &str| {
            if o.ws && is_blank(s) {
                ids.id(Cow::Borrowed(""))
            } else if o.case {
                ids.id(Cow::Owned(s.to_lowercase()))
            } else {
                ids.id(Cow::Borrowed(s))
            }
        };
        let ka: Vec<u32> = ta.iter().map(|r| key(&a[r.clone()])).collect();
        let kb: Vec<u32> = tb.iter().map(|r| key(&b[r.clone()])).collect();
        let (pairs, enough) = myers_within(&ka, &kb, INTRA_WORK);
        if !enough {
            return (whole(a), whole(b));
        }
        let len = |s: &str, t: &[Range<usize>]| t.iter().map(|r| s[r.clone()].chars().count()).collect::<Vec<usize>>();
        let pairs = cleanup(&pairs, &len(a, &ta), &len(b, &tb));
        let mut ma = vec![false; ta.len()];
        let mut mb = vec![false; tb.len()];
        for (x, y) in pairs {
            ma[x] = true;
            mb[y] = true;
        }
        (spans(a, &ta, &ma, o.ws), spans(b, &tb, &mb, o.ws))
    }

    /// Drops short coincidental matches between two changes (like diff-match-patch's semantic
    /// cleanup): a run of matched tokens with a change on both sides of it, no longer (in
    /// characters) than the bigger side of the change before it and of the one after it, is
    /// counted as changed too. "foo.bar(x)" → "qux.zap(y)" then shows as one change instead of
    /// confetti around the "." and "(" they happen to share. `la` / `lb` are the tokens'
    /// lengths; the pairs stay in order.
    pub fn cleanup(pairs: &[(usize, usize)], la: &[usize], lb: &[usize]) -> Vec<(usize, usize)> {
        let mut pairs = pairs.to_vec();
        for _ in 0..16 {
            // Runs of consecutive pairs: (index of first pair, length).
            let mut runs: Vec<(usize, usize)> = Vec::new();
            for (k, p) in pairs.iter().enumerate() {
                match runs.last_mut() {
                    Some(r) if k > 0 && pairs[k - 1].0 + 1 == p.0 && pairs[k - 1].1 + 1 == p.1 => r.1 += 1,
                    _ => runs.push((k, 1)),
                }
            }
            // The change before run `r` (in characters, the bigger side).
            let edit = |a0: usize, a1: usize, b0: usize, b1: usize| la[a0..a1].iter().sum::<usize>().max(lb[b0..b1].iter().sum::<usize>());
            let mut drop = vec![false; pairs.len()];
            let mut any = false;
            for (q, &(k, n)) in runs.iter().enumerate() {
                let (a0, b0) = pairs[k];
                let (a1, b1) = (a0 + n, b0 + n);
                let (pa, pb) = if q == 0 { (0, 0) } else { let (k2, n2) = runs[q - 1]; (pairs[k2].0 + n2, pairs[k2].1 + n2) };
                let (na, nb) = match runs.get(q + 1) {
                    Some(&(k2, _)) => pairs[k2],
                    None => (la.len(), lb.len()),
                };
                let before = edit(pa, a0, pb, b0);
                let after = edit(a1, na, b1, nb);
                let eq: usize = la[a0..a1].iter().sum();
                if before > 0 && after > 0 && eq <= before && eq <= after {
                    drop[k..k + n].iter_mut().for_each(|d| *d = true);
                    any = true;
                }
            }
            if !any {
                break;
            }
            pairs = pairs.into_iter().zip(drop).filter(|(_, d)| !d).map(|(p, _)| p).collect();
        }
        pairs
    }

    /// Joins the unmatched tokens into ranges; a single whitespace token between two changed
    /// tokens joins them ("brown fox" → one range).
    fn spans(s: &str, toks: &[Range<usize>], matched: &[bool], ws: bool) -> Vec<Range<usize>> {
        let mut out: Vec<Range<usize>> = Vec::new();
        for (i, r) in toks.iter().enumerate() {
            if matched[i] {
                continue;
            }
            if ws && is_blank(&s[r.clone()]) {
                continue;
            }
            if let Some(last) = out.last_mut() {
                let between = &s[last.end..r.start];
                if last.end == r.start || (i >= 2 && !between.is_empty() && is_blank(between) && toks[i - 1].start == last.end) {
                    last.end = r.end;
                    continue;
                }
            }
            out.push(r.clone());
        }
        out
    }

    // ---------------------------------------------------------------------------------------
    // Unified patch.

    fn hunk_range(start: usize, count: usize) -> String {
        if count == 1 { start.to_string() } else { format!("{start},{count}") }
    }

    /// Whether unified line `u` is the last one of the left (right) text, which has no line end.
    fn ends_left(d: &Diff, u: &ULine) -> bool {
        !d.left_nl && u.sign != b'+' && u.l.is_some_and(|i| i as usize + 1 == d.left.len())
    }
    fn ends_right(d: &Diff, u: &ULine) -> bool {
        !d.right_nl && u.sign != b'-' && u.r.is_some_and(|i| i as usize + 1 == d.right.len())
    }

    /// The lines of a hunk. A line that ends the right text without a line end is held back to the
    /// end: removed lines may still follow it, and nothing may follow that note.
    struct Hunk<'a> {
        d: &'a Diff,
        out: String,
        held: String,
    }

    impl Hunk<'_> {
        /// One line: `+` from the right text, else from the left.
        fn line(&mut self, sign: u8, u: &ULine, eof: bool) {
            let text = if sign == b'+' { &self.d.right[u.r.unwrap_or(0) as usize] } else { &self.d.left[u.l.unwrap_or(0) as usize] };
            self.put(sign, text, u, eof);
        }
        /// A line both texts have, with a line end on one side only.
        fn pair(&mut self, u: &ULine, left_eof: bool, right_eof: bool) {
            let text = &self.d.left[u.l.unwrap_or(0) as usize];
            self.put(b'-', text, u, left_eof);
            self.put(b'+', text, u, right_eof);
        }
        fn put(&mut self, sign: u8, text: &str, u: &ULine, eof: bool) {
            let d = self.d;
            let (n, cr, eol, nl) = if sign == b'+' { (u.r, &d.right_cr, d.right_eol, d.right_nl) } else { (u.l, &d.left_cr, d.left_eol, d.left_nl) };
            // The last line has no line end of its own to give when one is needed after all.
            let cr = match n.map(|n| n as usize) {
                Some(n) if eof || nl || n + 1 < cr.len() => cr.get(n).copied().unwrap_or(false),
                _ => eol == Eol::Crlf,
            };
            let to = if sign == b'+' && eof { &mut self.held } else { &mut self.out };
            to.push(sign as char);
            to.push_str(text);
            to.push_str(if cr { "\r\n" } else { "\n" });
            if eof {
                to.push_str("\\ No newline at end of file\n");
            }
        }
        fn close(&mut self) {
            let held = std::mem::take(&mut self.held);
            self.out.push_str(&held);
        }
    }

    /// The patch (unified diff, `ctx` lines of context). Empty when nothing changed. Context
    /// lines carry the left text; ignored blank lines on one side are written as real `-` / `+`
    /// lines so the patch still applies, but they never start a hunk.
    pub fn unified(d: &Diff, a_name: &str, b_name: &str, ctx: usize) -> String {
        let u = &d.ulines;
        if !u.iter().any(|l| l.change) {
            return String::new();
        }
        // The last line of both texts, with a line end on one side only, is a change of its own.
        let end_differs = |l: &ULine| l.sign == b' ' && !d.opts.ws && !d.opts.blank && d.left_nl != d.right_nl && l.l.is_some_and(|i| i as usize + 1 == d.left.len()) && l.r.is_some_and(|i| i as usize + 1 == d.right.len());
        let mut groups: Vec<(usize, usize)> = Vec::new();
        for c in (0..u.len()).filter(|&k| u[k].change || end_differs(&u[k])) {
            if let Some(g) = groups.last_mut() {
                if c - g.1 - 1 <= 2 * ctx {
                    g.1 = c;
                    continue;
                }
            }
            groups.push((c, c));
        }
        // The hunks. One ends with a line of both texts or at the end: after an ignored blank line git
        // would take the end of the hunk for the end of the file.
        let tail = u.iter().position(|l| ends_left(d, l) || ends_right(d, l));
        let mut hunks: Vec<(usize, usize)> = Vec::new();
        for (f, l) in groups {
            let mut s = f.saturating_sub(ctx);
            let mut e = (l + ctx + 1).min(u.len());
            while ctx > 0 && e < u.len() && u[e - 1].sign != b' ' {
                e += 1;
            }
            // Where one text ends without a line end, that line and all after it go together.
            if let Some(t) = tail.filter(|&t| e > t) {
                (s, e) = (s.min(t), u.len());
            }
            match hunks.last_mut() {
                Some(h) if s < h.1 => h.1 = h.1.max(e),
                _ => hunks.push((s, e)),
            }
        }
        let mut ob = vec![0usize; u.len() + 1];
        let mut nb = vec![0usize; u.len() + 1];
        for (k, l) in u.iter().enumerate() {
            ob[k + 1] = ob[k] + (l.sign != b'+') as usize;
            nb[k + 1] = nb[k] + (l.sign != b'-') as usize;
        }
        let mut h = Hunk { d, out: format!("--- {a_name}\n+++ {b_name}\n"), held: String::new() };
        for (s, e) in hunks {
            let (oc, nc) = (ob[e] - ob[s], nb[e] - nb[s]);
            let os = if oc == 0 { ob[s] } else { ob[s] + 1 };
            let ns = if nc == 0 { nb[s] } else { nb[s] + 1 };
            h.out.push_str(&format!("@@ -{} +{} @@\n", hunk_range(os, oc), hunk_range(ns, nc)));
            for line in &u[s..e] {
                let (le, re) = (ends_left(d, line), ends_right(d, line));
                if line.sign == b' ' && le != re {
                    h.pair(line, le, re);
                } else {
                    h.line(line.sign, line, le || re);
                }
            }
            h.close();
        }
        h.out
    }

    /// A patch of one change only (the unified lines `ub`, as in `Diff::ublocks`), like
    /// `git add -p`: other changes nearby stay as they are in the left text (their removed lines
    /// become context, their added lines are left out), so the patch applies to the left text.
    pub fn unified_one(d: &Diff, a_name: &str, b_name: &str, ctx: usize, ub: Range<u32>) -> String {
        let u = &d.ulines;
        let (f, l) = (ub.start as usize, ub.end as usize);
        if f >= l || l > u.len() || !u[f..l].iter().any(|x| x.change) {
            return String::new();
        }
        let old = |k: usize| u[k].sign != b'+';
        // The line before it is needed when it may lose or gain its line end.
        let ctx = if d.left_nl && d.right_nl { ctx } else { ctx.max(1) };
        // Context before and after: lines of the left text only.
        let mut before: Vec<usize> = (0..f).rev().filter(|&k| old(k)).take(ctx).collect();
        before.reverse();
        let after: Vec<usize> = (l..u.len()).filter(|&k| old(k)).take(ctx).collect();
        let first = before.first().copied().unwrap_or(f);
        let old_before = (0..first).filter(|&k| old(k)).count();
        let oc = before.len() + after.len() + u[f..l].iter().filter(|x| x.sign == b'-').count();
        let nc = before.len() + after.len() + u[f..l].iter().filter(|x| x.sign == b'+').count();
        let os = if oc == 0 { old_before } else { old_before + 1 };
        let ns = if nc == 0 { old_before } else { old_before + 1 };
        let mut h = Hunk { d, out: format!("--- {a_name}\n+++ {b_name}\n@@ -{} +{} @@\n", hunk_range(os, oc), hunk_range(ns, nc)), held: String::new() };
        let adds = u[f..l].iter().any(|x| x.sign == b'+');
        for &k in &before {
            let (line, last) = (&u[k], before.last() == Some(&k));
            let left_eof = ends_left(d, line);
            if last && left_eof && adds {
                // Lines come after it now: it gets a line end.
                h.pair(line, true, false);
            } else if last && !left_eof && ends_right(d, line) && after.is_empty() {
                // All after it goes: it ends the text as in the right one.
                h.pair(line, false, true);
            } else {
                h.line(b' ', line, left_eof);
            }
        }
        for line in &u[f..l] {
            let eof = if line.sign == b'+' { ends_right(d, line) && after.is_empty() } else { ends_left(d, line) };
            h.line(line.sign, line, eof);
        }
        after.iter().for_each(|&k| h.line(b' ', &u[k], ends_left(d, &u[k])));
        h.close();
        h.out
    }

    /// The lines of one side after copying change `block` (rows, as in `Diff::blocks`) over
    /// from the other side, like WinMerge's "copy to left / right": `into_left` rebuilds the
    /// left text with that change taken from the right, else the other way round. Every other
    /// line of the target side stays as it is.
    pub fn take_block(d: &Diff, block: Range<u32>, into_left: bool) -> Vec<String> {
        let mut out = Vec::with_capacity(if into_left { d.left.len() } else { d.right.len() } + 8);
        for (k, row) in d.rows.iter().enumerate() {
            let from_other = block.contains(&(k as u32));
            let (line, lines) = match (into_left, from_other) {
                (true, false) | (false, true) => (row.l, &d.left),
                (true, true) | (false, false) => (row.r, &d.right),
            };
            if let Some(i) = line {
                out.push(lines[i as usize].clone());
            }
        }
        out
    }

    /// Lines joined back into a text with `\r\n` or `\n`, and a final newline when `nl`.
    pub fn join_lines(lines: &[String], nl: bool, crlf: bool) -> String {
        let eol = if crlf { "\r\n" } else { "\n" };
        let mut s = lines.join(eol);
        if nl && !lines.is_empty() {
            s.push_str(eol);
        }
        s
    }

    /// [`take_block`] as a text: `target` and `source` are the raw texts `d` compared. Lines the
    /// target keeps keep their own line ends; the ones taken over get the target's usual one (the
    /// source's own when the target has none). `nl`: whether the result ends with a line end.
    pub fn take_block_text(d: &Diff, block: Range<u32>, into_left: bool, target: &str, source: &str, nl: bool) -> String {
        let usual = |s: &str| {
            let all = s.bytes().filter(|&c| c == b'\n').count();
            (all > 0).then(|| if s.matches("\r\n").count() * 2 > all { "\r\n" } else { "\n" })
        };
        let eol = usual(target).or_else(|| usual(source)).unwrap_or("\n");
        let split = |s: &str| -> Vec<Range<usize>> {
            let mut at = s.len() - s.strip_prefix('\u{feff}').unwrap_or(s).len();
            let lines = s[at..].split_inclusive('\n');
            lines
                .map(|l| {
                    at += l.len();
                    at - l.len()..at
                })
                .collect()
        };
        let raw = split(target);
        // Into a text without line ends (a new file above all): the source's, line by line.
        let theirs = if usual(target).is_none() { split(source) } else { Vec::new() };
        let mut out: Vec<(&str, &str)> = Vec::with_capacity(raw.len() + 8);
        for (k, row) in d.rows.iter().enumerate() {
            let taken = block.contains(&(k as u32));
            let (line, lines) = if into_left != taken { (row.l, &d.left) } else { (row.r, &d.right) };
            let Some(i) = line else { continue };
            let text = lines[i as usize].as_str();
            let (ends, of) = if taken { (&theirs, source) } else { (&raw, target) };
            let end = ends.get(i as usize).and_then(|r| of[r.clone()].get(text.len()..)).filter(|e| e.ends_with('\n')).unwrap_or(eol);
            out.push((text, end));
        }
        let last = out.len().saturating_sub(1);
        let mut s = String::with_capacity(target.len() + 64);
        for (k, (text, end)) in out.into_iter().enumerate() {
            s.push_str(text);
            if k < last || nl {
                s.push_str(end);
            }
        }
        s
    }

    /// The items (side-by-side rows, or unified lines) with `needle` in them, upper / lower case
    /// alike.
    pub fn find(d: &Diff, needle: &str, uni: bool) -> Vec<u32> {
        let q = needle.to_lowercase();
        if q.is_empty() {
            return Vec::new();
        }
        let has = |l: Option<u32>, lines: &[String]| l.is_some_and(|i| lines[i as usize].to_lowercase().contains(&q));
        if uni {
            // An unchanged line has both numbers but shows the left text only.
            (0..d.ulines.len()).filter(|&k| if d.ulines[k].sign == b'+' { has(d.ulines[k].r, &d.right) } else { has(d.ulines[k].l, &d.left) }).map(|k| k as u32).collect()
        } else {
            (0..d.rows.len()).filter(|&k| has(d.rows[k].l, &d.left) || has(d.rows[k].r, &d.right)).map(|k| k as u32).collect()
        }
    }

    /// Where `needle` (already lower case) is in `line`, upper / lower case alike: byte ranges of
    /// `line` itself, whose characters may be longer or shorter in lower case.
    pub fn find_in(line: &str, needle: &str) -> Vec<Range<usize>> {
        if needle.is_empty() {
            return Vec::new();
        }
        let mut low = String::with_capacity(line.len());
        // For every byte of `low`: the character of `line` it comes from.
        let mut from: Vec<(usize, usize)> = Vec::with_capacity(line.len());
        for (i, c) in line.char_indices() {
            low.extend(c.to_lowercase());
            from.resize(low.len(), (i, i + c.len_utf8()));
        }
        low.match_indices(needle).map(|(k, m)| from[k].0..from[k + m.len() - 1].1).collect()
    }

    /// The change (index in `blocks`, which are sorted and apart) that contains item `i`.
    pub fn block_at(blocks: &[Range<u32>], i: u32) -> Option<usize> {
        let k = blocks.partition_point(|b| b.end <= i);
        blocks.get(k).filter(|b| b.start <= i).map(|_| k)
    }

    /// Whether side-by-side row `row` is a changed line on its own: a `Mod` row whose change
    /// is just that one row (the "auto" highlight then goes down to characters).
    pub fn single_line_change(d: &Diff, row: u32) -> bool {
        if d.rows.get(row as usize).map(|r| r.kind) != Some(Kind::Mod) {
            return false;
        }
        let k = d.blocks.partition_point(|b| b.end <= row);
        d.blocks.get(k).is_some_and(|b| b.start <= row && b.end - b.start == 1)
    }
}

// =============================================================================================
// Comparing two folders: std only.

pub mod folders {
    use std::collections::BTreeMap;
    use std::io::Read;
    use std::path::{Path, PathBuf};

    #[derive(Clone, Copy, PartialEq, Eq, Debug)]
    pub enum What {
        Changed,
        OnlyLeft,
        OnlyRight,
    }

    #[derive(Clone, PartialEq, Eq, Debug)]
    pub struct Row {
        /// The path inside the folder, with "/".
        pub rel: String,
        pub what: What,
    }

    #[derive(Default, Debug)]
    pub struct Report {
        pub rows: Vec<Row>,
        /// Files that are the same in both.
        pub same: usize,
        /// Folders and files that could not be read, links (not followed) and names that differ from
        /// another one only in case.
        pub unread: usize,
        /// More than `MAX_FILES` files on a side: the rest was left out.
        pub cut: bool,
    }

    /// Folders left out: a version history or installed packages would bury the real changes.
    pub const SKIP: [&str; 4] = [".git", ".hg", ".svn", "node_modules"];
    pub const MAX_FILES: usize = 50_000;

    /// Every file under `root`: lower-case path inside it (Windows does not tell case apart) to
    /// that path, the file and its size. Links are not followed, so a loop cannot trap it.
    fn list(root: &Path, rep: &mut Report, stop: &dyn Fn() -> bool) -> BTreeMap<String, (String, PathBuf, u64)> {
        let mut out = BTreeMap::new();
        let mut todo = vec![(root.to_path_buf(), String::new())];
        while let Some((dir, at)) = todo.pop() {
            if stop() {
                break;
            }
            let Ok(entries) = std::fs::read_dir(&dir) else {
                rep.unread += 1;
                continue;
            };
            for e in entries {
                let Some((e, kind)) = e.ok().and_then(|e| e.file_type().ok().map(|k| (e, k))) else {
                    rep.unread += 1;
                    continue;
                };
                let name = e.file_name().to_string_lossy().into_owned();
                let rel = if at.is_empty() { name.clone() } else { format!("{at}/{name}") };
                if kind.is_dir() {
                    if !SKIP.contains(&name.to_lowercase().as_str()) {
                        todo.push((e.path(), rel));
                    }
                } else if kind.is_file() {
                    if out.len() >= MAX_FILES {
                        rep.cut = true;
                        return out;
                    }
                    let len = e.metadata().map_or(0, |m| m.len());
                    if out.insert(rel.to_lowercase(), (rel, e.path(), len)).is_some() {
                        rep.unread += 1;
                    }
                } else if !SKIP.contains(&name.to_lowercase().as_str()) {
                    rep.unread += 1;
                }
            }
        }
        out
    }

    /// Whether two files of the same size hold the same bytes.
    fn same_bytes(a: &Path, b: &Path) -> std::io::Result<bool> {
        let (mut a, mut b) = (std::fs::File::open(a)?, std::fs::File::open(b)?);
        let (mut x, mut y) = (vec![0u8; 64 * 1024], vec![0u8; 64 * 1024]);
        loop {
            let n = a.read(&mut x)?;
            if n == 0 {
                return Ok(b.read(&mut y)? == 0);
            }
            if b.read_exact(&mut y[..n]).is_err() || x[..n] != y[..n] {
                return Ok(false);
            }
        }
    }

    /// Compares two folders file by file; `stop` ends it early (nobody waits any more).
    pub fn compare(left: &Path, right: &Path, stop: &dyn Fn() -> bool) -> Report {
        let mut rep = Report::default();
        let a = list(left, &mut rep, stop);
        let mut b = list(right, &mut rep, stop);
        // After an incomplete listing a file may well be there: only the disk says it is not.
        let partial = rep.cut || rep.unread > 0;
        let there = |root: &Path, rel: &str| partial && !matches!(root.join(rel).try_exists(), Ok(false));
        for (key, (rel, pa, la)) in a {
            if stop() {
                return rep;
            }
            let what = match b.remove(&key) {
                None if there(right, &rel) => {
                    rep.unread += 1;
                    continue;
                }
                None => What::OnlyLeft,
                Some((_, pb, lb)) => {
                    // A file that cannot be read counts as different: never "the same" unseen.
                    let same = la == lb && same_bytes(&pa, &pb).unwrap_or_else(|_| {
                        rep.unread += 1;
                        false
                    });
                    if same {
                        rep.same += 1;
                        continue;
                    }
                    What::Changed
                }
            };
            rep.rows.push(Row { rel, what });
        }
        for (rel, _, _) in b.into_values() {
            if there(left, &rel) {
                rep.unread += 1;
            } else {
                rep.rows.push(Row { rel, what: What::OnlyRight });
            }
        }
        rep.rows.sort_by_cached_key(|r| r.rel.to_lowercase());
        rep
    }
}

/// The two folders compared, and the list of what differs.
struct Folders {
    left: PathBuf,
    right: PathBuf,
    report: Option<folders::Report>,
    rx: Option<mpsc::Receiver<folders::Report>>,
    /// The worker stops once this is gone (other folders chosen).
    alive: Arc<()>,
    /// Compare (again) on the next frame.
    want: bool,
    /// The file opened or picked with the arrow keys (index in the report's rows).
    cur: Option<usize>,
    /// Scroll the list to `cur`.
    show_cur: bool,
}

impl Folders {
    fn new(left: PathBuf, right: PathBuf) -> Folders {
        Folders { left, right, report: None, rx: None, alive: Arc::new(()), want: true, cur: None, show_cur: false }
    }
}

/// How finely changed lines are highlighted.
#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Debug, Default)]
#[serde(rename_all = "lowercase")]
enum Gran {
    Word,
    /// Characters for a single changed line, words for longer changes.
    #[default]
    Auto,
    Char,
}

impl Gran {
    /// Whether row `row` of `d` is highlighted by characters.
    fn chars(self, d: &Diff, row: u32) -> bool {
        match self {
            Gran::Word => false,
            Gran::Char => true,
            Gran::Auto => engine::single_line_change(d, row),
        }
    }
}

/// Which side clipboard text goes to: the left while it is empty, else the right.
fn clipboard_side(left_empty: bool) -> bool {
    !left_empty
}

// =============================================================================================
// The page.

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Debug, Default)]
enum View {
    #[default]
    Input,
    Side,
    Unified,
    /// The files that differ between two folders (never saved: the folders are not kept).
    Folders,
}

/// A file's modification time and size, to notice a change made by another program.
type Stamp = (std::time::SystemTime, u64);

fn stamp(path: &Path) -> Option<Stamp> {
    let m = std::fs::metadata(path).ok()?;
    Some((m.modified().ok()?, m.len()))
}

/// One text: what is in its editor and where it came from.
#[derive(Default, Clone)]
struct Side {
    text: String,
    /// File name (or empty when typed / pasted).
    name: String,
    path: Option<PathBuf>,
    /// Byte offsets of the line starts (for the large-text preview).
    starts: Vec<usize>,
    /// Edit a large text anyway (otherwise it shows as a read-only preview).
    force_edit: bool,
    /// Typed into since it was opened / set (reloading would lose that).
    edited: bool,
    /// How the opened file was stored.
    enc: Enc,
    wide: Wide,
    /// Every line end is CRLF: `text` then has LF only (the editor would let the cursor between
    /// the two), and [`Side::raw`] gives the text as it is stored.
    crlf: bool,
    /// An earlier text of a file, from before a save or a copied change: not work that would be lost.
    past: bool,
    /// The file on disk when it was read or saved.
    stamp: Option<Stamp>,
    /// Which text this is: the editor's own undo (Ctrl+Z while typing) is kept per serial, so it
    /// never brings a replaced text back into the file opened after it.
    serial: u64,
}

fn next_serial() -> u64 {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

impl Side {
    fn reindex(&mut self) {
        self.starts.clear();
        if !self.text.is_empty() {
            self.starts.push(0);
            self.starts.extend(self.text.bytes().enumerate().filter(|(_, c)| *c == b'\n').map(|(i, _)| i + 1).filter(|&i| i < self.text.len()));
        }
    }
    fn set(&mut self, text: String, name: String, path: Option<PathBuf>) {
        self.crlf = false;
        self.set_text(text);
        self.name = name;
        self.path = path;
        self.force_edit = false;
        self.edited = false;
        self.enc = Enc::Utf8;
        self.wide = Wide::default();
        self.stamp = None;
        self.serial = next_serial();
        self.past = false;
    }
    /// Takes a text with its line ends. A side stored with CRLF stays so.
    fn set_text(&mut self, text: String) {
        self.crlf |= engine::eol_of(&text) == engine::Eol::Crlf;
        self.text = if self.crlf { text.replace("\r\n", "\n") } else { text };
        self.reindex();
    }
    /// The text with the line ends it is stored with.
    fn raw(&self) -> std::borrow::Cow<'_, str> {
        if self.crlf { self.text.replace('\n', "\r\n").into() } else { self.text.as_str().into() }
    }
    /// Some of it could not be read and nothing in the text shows where: another file that looks
    /// the same may differ.
    fn unsure(&self) -> bool {
        self.enc == Enc::Lossy && !self.text.contains(is_bad)
    }
    /// A file read from disk.
    fn open(path: PathBuf) -> Result<Side, String> {
        // Before reading: a write in between is then noticed when saving.
        let stamp = stamp(&path);
        let (text, enc, wide) = read_text(&path)?;
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let mut s = Side::default();
        s.set(text, name, Some(path));
        s.enc = enc;
        s.wide = wide;
        s.stamp = stamp;
        Ok(s)
    }
    /// An opened file changed here (typed into, or a change copied over) and not saved.
    fn dirty(&self) -> bool {
        self.path.is_some() && self.edited
    }
    fn lines(&self) -> usize {
        self.starts.len()
    }
    fn big(&self) -> bool {
        !self.force_edit && (self.lines() > BIG_LINES || self.text.len() > BIG_BYTES)
    }
    fn line(&self, i: usize) -> &str {
        let s = self.starts[i];
        let e = self.starts.get(i + 1).copied().unwrap_or(self.text.len());
        self.text[s..e].trim_end_matches(['\n', '\r'])
    }
}

/// A question waiting for an answer.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Ask {
    /// Read the files again over edits.
    Reload,
    /// Save one side (right?) over a file that changed on disk since it was read; then, whatever
    /// the answer, the right side too (Ctrl+S saves both).
    Overwrite(bool, bool),
    /// Open file `n` of the folder list although the open one has unsaved edits.
    Leave(usize),
}

/// The find bar of the comparison.
#[derive(Default)]
struct Find {
    open: bool,
    text: String,
    /// Put the cursor in the box on the next frame.
    focus: bool,
    /// The items that match, for `key` (text, comparison, unified view).
    hits: Vec<u32>,
    key: Option<(String, u64, bool)>,
    /// The text in lower case while the bar is open, else empty: marked in the rows.
    low: String,
    /// The hit shown (index in `hits`).
    at: Option<usize>,
}

/// Steps back through at most this many copied changes, and this much text.
const HIST_MAX: usize = 50;
const HIST_BYTES: usize = 64 * 1024 * 1024;

/// Keeps a side's earlier text, dropping the oldest ones past the limits.
fn push_hist(hist: &mut Vec<(bool, Side)>, right: bool, s: Side) {
    hist.push((right, s));
    let mut bytes: usize = hist.iter().map(|h| h.1.text.len()).sum();
    while hist.len() > 1 && (hist.len() > HIST_MAX || bytes > HIST_BYTES) {
        bytes -= hist.remove(0).1.text.len();
    }
}

/// Puts a replaced side on top of its undo steps. Below it stay the unsaved edits, always, and the
/// typed or pasted texts, up to a limit; a file as it is on disk can be opened again.
fn keep_undo(steps: &mut Vec<Side>, old: Side) {
    if old.text.is_empty() && !old.dirty() {
        return;
    }
    let (mut n, mut bytes) = (0, 0);
    let mut keep: Vec<bool> = steps
        .iter()
        .rev()
        .map(|s| {
            if s.path.is_some() {
                return s.dirty() && !s.past;
            }
            n += 1;
            bytes += s.text.len();
            n < HIST_MAX && bytes <= HIST_BYTES
        })
        .collect();
    steps.retain(|_| keep.pop().unwrap_or(true));
    steps.push(old);
}

/// The text field's access to a text whose lines end in different ways: a `\r\n` is typed before
/// and deleted as one, or a lone `\r` nobody sees would be left in the middle of a line.
struct Lines<'a>(&'a mut String);

impl Lines<'_> {
    fn at(&self, i: usize) -> [Option<char>; 2] {
        let mut c = self.0.chars().skip(i);
        [c.next(), c.next()]
    }
    /// Between the `\r` and the `\n` of a line end (where the End key puts the cursor).
    fn inside(&self, i: usize) -> bool {
        i > 0 && self.at(i - 1) == [Some('\r'), Some('\n')]
    }
}

impl egui::TextBuffer for Lines<'_> {
    fn is_mutable(&self) -> bool {
        true
    }
    fn as_str(&self) -> &str {
        self.0
    }
    fn insert_text(&mut self, text: &str, at: egui::text::CharIndex) -> usize {
        let at = if self.inside(at.0) { at - 1 } else { at };
        egui::TextBuffer::insert_text(self.0, &text.replace("\r\n", "\n"), at)
    }
    fn delete_char_range(&mut self, r: Range<egui::text::CharIndex>) {
        egui::TextBuffer::delete_char_range(self.0, r);
    }
    fn delete_selected_ccursor_range(&mut self, [min, max]: [egui::text::CCursor; 2]) -> egui::text::CCursor {
        let (mut a, mut b) = (min.index.0, max.index.0);
        if a < b {
            if self.inside(b) {
                b -= 1;
            }
            // Only the `\r` was meant to go: nothing does.
            if a < b && self.inside(a) {
                a -= 1;
            }
            self.delete_char_range(egui::text::CharIndex(a)..egui::text::CharIndex(b));
        }
        egui::text::CCursor { index: egui::text::CharIndex(a), prefer_next_row: true }
    }
    fn delete_previous_char(&mut self, c: egui::text::CCursor) -> egui::text::CCursor {
        // After the `\r`: the character before the line end.
        let end = if self.inside(c.index.0) { c.index.0 - 1 } else { c.index.0 };
        if end == 0 {
            return c;
        }
        let n = if end >= 2 && self.at(end - 2) == [Some('\r'), Some('\n')] { 2 } else { 1 };
        self.delete_selected_ccursor_range([egui::text::CCursor::new(end - n), egui::text::CCursor::new(end)])
    }
    fn delete_next_char(&mut self, c: egui::text::CCursor) -> egui::text::CCursor {
        let n = if self.at(c.index.0) == [Some('\r'), Some('\n')] { 2 } else { 1 };
        self.delete_selected_ccursor_range([c, c + n])
    }
    fn replace_with(&mut self, text: &str) {
        text.clone_into(self.0);
    }
    fn type_id(&self) -> std::any::TypeId {
        std::any::TypeId::of::<Lines<'static>>()
    }
}

/// Where item `i` is among the shown rows: its index, or the start of the fold hiding it.
fn shown_at(disp: &[Disp], i: u32) -> Option<Result<usize, u32>> {
    let k = disp.partition_point(|d| match *d {
        Disp::Item(x) => x < i,
        Disp::Fold(_, e) => e <= i,
    });
    match *disp.get(k)? {
        Disp::Item(x) => (x == i).then_some(Ok(k)),
        Disp::Fold(s, _) => (s <= i).then_some(Err(s)),
    }
}

/// What the right-click menu of a changed row asked for.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum RowAct {
    IntoLeft,
    IntoRight,
    Patch,
}

/// A shown row: an item (side-by-side row or unified line) or a fold of unchanged items.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Disp {
    Item(u32),
    Fold(u32, u32),
}

/// The rows a view shows, plus what the minimap and the navigation need.
#[derive(Default)]
struct Layout {
    disp: Vec<Disp>,
    /// (display index, 1 removed / 2 added / 3 changed) of every changed row.
    marks: Vec<(u32, u8)>,
    /// The display index of each change's first row.
    starts: Vec<u32>,
    expanded: HashSet<u32>,
}

/// Saved between runs (native-tb-diff.json).
#[derive(Serialize, Deserialize, Default)]
#[serde(default)]
struct Saved {
    view: View,
    ws: bool,
    case: bool,
    blank: bool,
    /// Older files: true = by character (read when `gran` is missing).
    chars: bool,
    fold: bool,
    gran: Option<Gran>,
    /// Spaces and tabs drawn as · and →.
    show_ws: bool,
    /// The files (or folders) compared before, newest first: their paths only, never a text.
    pairs: Vec<(String, String)>,
}

/// Compared pairs kept.
const MAX_PAIRS: usize = 8;

/// Puts a pair first in the list, each pair once (in either order: the newest one counts).
fn push_pair(list: &mut Vec<(String, String)>, l: &str, r: &str) {
    let same = |a: &str, b: &str| a.eq_ignore_ascii_case(b);
    if same(l, r) {
        return;
    }
    list.retain(|(a, b)| !(same(a, l) && same(b, r) || same(a, r) && same(b, l)));
    list.insert(0, (l.to_string(), r.to_string()));
    list.truncate(MAX_PAIRS);
}

/// How a pair shows in the menu: the two names, each with its folder when they are the same.
fn pair_names(l: &str, r: &str) -> (String, String) {
    let part = |s: &str, folder: bool| {
        let p = Path::new(s);
        let name = |p: &Path| p.file_name().map(|n| n.to_string_lossy().into_owned());
        match (name(p), p.parent().filter(|_| folder).and_then(name)) {
            (Some(n), Some(d)) => format!("{d}\\{n}"),
            (Some(n), None) => n,
            _ => s.to_string(),
        }
    };
    let (a, b) = (part(l, false), part(r, false));
    if a.eq_ignore_ascii_case(&b) { (part(l, true), part(r, true)) } else { (a, b) }
}

const ROW_H: f32 = 19.0;
const CTX: usize = 3;
const BIG_LINES: usize = 4000;
const BIG_BYTES: usize = 600_000;
const MAX_FILE: u64 = 64 * 1024 * 1024;
/// Debounce after typing before the comparison runs again.
const DEBOUNCE: f64 = 0.35;
const RED: Color32 = Color32::from_rgb(0xe5, 0x48, 0x4d);
const GREEN: Color32 = Color32::from_rgb(0x2e, 0xa0, 0x43);
const AMBER: Color32 = Color32::from_rgb(0xd2, 0x99, 0x22);
/// Behind the find bar's text (drawn in black, in the light and the dark theme).
const FOUND: Color32 = Color32::from_rgb(0xff, 0xd3, 0x4d);

struct Job {
    gen: u64,
    rx: mpsc::Receiver<Diff>,
}

pub struct State {
    left: Side,
    right: Side,
    view: View,
    opts: Opts,
    gran: Gran,
    fold: bool,
    /// Bumped on every change of the texts or the options.
    gen: u64,
    /// When the texts were last typed into (debounce).
    edited_at: Option<f64>,
    job: Option<Job>,
    diff: Option<Arc<Diff>>,
    diff_gen: u64,
    side_lay: Layout,
    uni_lay: Layout,
    /// The current change (navigation).
    cur: Option<usize>,
    scroll_to: Option<f32>,
    /// Scroll offset and height of the last drawn view.
    off: f32,
    view_h: f32,
    hscroll: f32,
    max_w: f32,
    /// Word / character ranges of changed rows on screen.
    intra: std::collections::HashMap<u32, (Vec<Range<usize>>, Vec<Range<usize>>)>,
    /// Waiting for the clipboard text for one side (right?, since, open the comparison when
    /// both sides have text).
    paste_into: Option<(bool, f64, bool)>,
    /// The editors' rects (file drop target).
    ed_rects: [Rect; 2],
    ask: Option<Ask>,
    /// The comparison of these inputs (`gen`) failed: not tried again until they change.
    failed_gen: Option<u64>,
    /// What each side (left, right) held before it was cleared, pasted over or replaced by an
    /// opened file: one step of undo (undoing swaps, so it can be redone).
    undo: [Vec<Side>; 2],
    /// Spaces and tabs drawn as · and → in the comparison.
    show_ws: bool,
    /// What a side (right?) held before each copied change, newest last: Ctrl+Z in the
    /// comparison steps back through them, Ctrl+Y forward again through `redo`.
    hist: Vec<(bool, Side)>,
    redo: Vec<(bool, Side)>,
    /// Scroll to the current change once the comparison after a copied change is there.
    follow: bool,
    find: Find,
    folders: Option<Folders>,
    /// See `Saved::pairs`.
    pairs: Vec<(String, String)>,
    /// The files open come from the folder list: that pair of folders is remembered, not each file.
    from_list: bool,
    /// Test switch (see `default`): what a screenshot run opens.
    demo: Option<String>,
}

impl Default for State {
    fn default() -> Self {
        let mut s = load_saved();
        let (mut left, mut right) = (Side::default(), Side::default());
        let mut demo = None;
        let mut folders = None;
        // Test switch: DEVSUITE_NATIVE_DIFF=<left file>|<right file>[|input|side|unified[|options|more|pick|find=<text>]]
        // opens two files; the last part (screenshot runs only) opens a menu, picks the second
        // change or finds a text. Two folders open the folder list.
        if let Ok(v) = std::env::var("DEVSUITE_NATIVE_DIFF") {
            let mut it = v.split('|');
            let two: Vec<PathBuf> = v.split('|').take(2).map(PathBuf::from).collect();
            if two.len() == 2 && two.iter().all(|x| x.is_dir()) {
                folders = Some(Folders::new(two[0].clone(), two[1].clone()));
            }
            for side in [&mut left, &mut right] {
                if let Ok(s) = Side::open(PathBuf::from(it.next().unwrap_or_default())) {
                    *side = s;
                }
            }
            s.view = match it.next() {
                Some("side") => View::Side,
                Some("unified") => View::Unified,
                _ if folders.is_some() => View::Folders,
                _ => View::Input,
            };
            demo = it.next().filter(|_| std::env::var_os("DEVSUITE_NATIVE_SHOT").is_some()).map(str::to_string);
        }
        State {
            left,
            right,
            view: s.view,
            opts: Opts { ws: s.ws, case: s.case, blank: s.blank },
            gran: s.gran.unwrap_or(if s.chars { Gran::Char } else { Gran::Auto }),
            fold: s.fold,
            gen: 0,
            edited_at: None,
            job: None,
            diff: None,
            diff_gen: u64::MAX,
            side_lay: Layout::default(),
            uni_lay: Layout::default(),
            cur: None,
            scroll_to: None,
            off: 0.0,
            view_h: 400.0,
            hscroll: 0.0,
            max_w: 0.0,
            intra: Default::default(),
            paste_into: None,
            ed_rects: [Rect::NOTHING; 2],
            ask: None,
            failed_gen: None,
            undo: Default::default(),
            show_ws: s.show_ws,
            hist: Vec::new(),
            redo: Vec::new(),
            follow: false,
            find: Find::default(),
            folders,
            pairs: s.pairs,
            from_list: false,
            demo,
        }
    }
}

fn saved_path() -> PathBuf {
    devsuite_server::default_data_dir().join("native-tb-diff.json")
}

fn load_saved() -> Saved {
    std::fs::read_to_string(saved_path()).ok().and_then(|t| serde_json::from_str(t.trim_start_matches('\u{feff}')).ok()).unwrap_or_default()
}

/// How a file's text was stored, so it is saved back the same way.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
enum Enc {
    #[default]
    Utf8,
    Utf8Bom,
    Utf16,
    /// Not valid text: some bytes were replaced (saving would damage the file), see [`keep_bytes`].
    Lossy,
}

/// Which UTF-16 a file is in.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
struct Wide {
    big_endian: bool,
    bom: bool,
}

/// [`decode_text`] with all that is needed to store the text again. Text that would not give the
/// very same bytes back (half a UTF-16 character, an odd byte at the end) counts as damaged.
fn decode_file(bytes: &[u8]) -> Option<(String, Enc, Wide)> {
    let (text, enc) = decode_text(bytes)?;
    let wide = Wide { big_endian: bytes.starts_with(&[0xfe, 0xff]), bom: bytes.starts_with(&[0xfe, 0xff]) || bytes.starts_with(&[0xff, 0xfe]) };
    let enc = if encode_file(&text, enc, wide) == bytes { enc } else { Enc::Lossy };
    Some((text, enc, wide))
}

fn encode_file(text: &str, enc: Enc, wide: Wide) -> Vec<u8> {
    match enc {
        Enc::Utf16 => {
            let bom = wide.bom.then_some(0xfeff_u16);
            bom.into_iter().chain(text.encode_utf16()).flat_map(|u| if wide.big_endian { u.to_be_bytes() } else { u.to_le_bytes() }).collect()
        }
        Enc::Utf8Bom => [&[0xef, 0xbb, 0xbf][..], text.as_bytes()].concat(),
        Enc::Utf8 | Enc::Lossy => text.as_bytes().to_vec(),
    }
}

/// Where a byte that is not UTF-8 goes: a private character of its own (U+EF80 to U+EFFF, as MirBSD's
/// OPTU-8 does), so two files that differ in such bytes only still differ. Shown as U+FFFD, which
/// is as long.
const BAD: u32 = 0xef00;

fn is_bad(c: char) -> bool {
    (BAD + 0x80..=BAD + 0xff).contains(&(c as u32))
}

fn keep_bytes(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(bytes.len() + 64);
    for c in bytes.utf8_chunks() {
        s.push_str(c.valid());
        s.extend(c.invalid().iter().filter_map(|&b| char::from_u32(BAD + b as u32)));
    }
    s
}

/// A text for the screen or the clipboard: the characters of [`keep_bytes`] as U+FFFD.
fn readable(s: &str) -> std::borrow::Cow<'_, str> {
    if s.contains(is_bad) { s.replace(is_bad, "\u{fffd}").into() } else { s.into() }
}

/// The other way round: the bytes [`keep_bytes`] was given.
fn give_bytes(s: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(s.len());
    let mut buf = [0u8; 4];
    for c in s.chars() {
        if is_bad(c) { out.push((c as u32 - BAD) as u8) } else { out.extend_from_slice(c.encode_utf8(&mut buf).as_bytes()) }
    }
    out
}

/// Decodes a file's bytes: UTF-8 (with or without a BOM) and UTF-16 (with a BOM, or little
/// endian text without one, as Windows PowerShell 5 writes it); other text has invalid bytes
/// replaced. `None` for a binary file.
fn decode_text(bytes: &[u8]) -> Option<(String, Enc)> {
    let utf16 = |b: &[u8], le: bool| -> String {
        let units = b.chunks_exact(2).map(|c| if le { u16::from_le_bytes([c[0], c[1]]) } else { u16::from_be_bytes([c[0], c[1]]) });
        char::decode_utf16(units).map(|r| r.unwrap_or(char::REPLACEMENT_CHARACTER)).collect()
    };
    if let Some(b) = bytes.strip_prefix(&[0xef, 0xbb, 0xbf]) {
        return Some(match std::str::from_utf8(b) {
            Ok(s) => (s.to_string(), Enc::Utf8Bom),
            Err(_) => (keep_bytes(b), Enc::Lossy),
        });
    }
    if let Some(b) = bytes.strip_prefix(&[0xff, 0xfe]) {
        return Some((utf16(b, true), Enc::Utf16));
    }
    if let Some(b) = bytes.strip_prefix(&[0xfe, 0xff]) {
        return Some((utf16(b, false), Enc::Utf16));
    }
    let head = &bytes[..bytes.len().min(8192)];
    if head.contains(&0) {
        // UTF-16 LE without a BOM: mostly ASCII, so nearly every odd byte is 0 and even ones are not.
        let pairs = head.len() / 2;
        let odd_zero = head.chunks_exact(2).filter(|c| c[1] == 0 && c[0] != 0).count();
        if bytes.len() % 2 == 0 && pairs >= 2 && odd_zero * 10 >= pairs * 9 {
            return Some((utf16(bytes, true), Enc::Utf16));
        }
        return None;
    }
    match std::str::from_utf8(bytes) {
        Ok(s) => Some((s.to_string(), Enc::Utf8)),
        Err(_) => Some((keep_bytes(bytes), Enc::Lossy)),
    }
}

/// Reads a text file for comparing (binary files refused).
fn read_text(path: &Path) -> Result<(String, Enc, Wide), String> {
    let meta = std::fs::metadata(path).map_err(|e| e.to_string())?;
    if meta.is_dir() {
        return Err(t("đây là thư mục; hãy thả hoặc chọn hai thư mục cùng lúc để so sánh").to_string());
    }
    if meta.len() > MAX_FILE {
        return Err(t("Tệp quá lớn (tối đa 64 MB)").to_string());
    }
    let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
    decode_file(&bytes).ok_or_else(|| t("Đây là tệp nhị phân, không so sánh được").to_string())
}

/// Builds a view's shown rows: every item, or with unchanged runs folded beyond `CTX` lines.
fn build_layout(n: usize, change: impl Fn(usize) -> Option<u8>, fold: bool, expanded: HashSet<u32>) -> Layout {
    let mut keep = vec![!fold; n];
    if fold {
        for i in (0..n).filter(|&i| change(i).is_some()) {
            keep[i.saturating_sub(CTX)..(i + CTX + 1).min(n)].iter_mut().for_each(|k| *k = true);
        }
    }
    let mut lay = Layout { expanded, ..Default::default() };
    let mut i = 0;
    let mut prev_change = false;
    while i < n {
        if !keep[i] {
            let s = i;
            while i < n && !keep[i] {
                i += 1;
            }
            if i - s >= 4 && !lay.expanded.contains(&(s as u32)) {
                lay.disp.push(Disp::Fold(s as u32, i as u32));
            } else {
                lay.disp.extend((s..i).map(|x| Disp::Item(x as u32)));
            }
            prev_change = false;
            continue;
        }
        let at = lay.disp.len() as u32;
        match change(i) {
            Some(c) => {
                lay.marks.push((at, c));
                if !prev_change {
                    lay.starts.push(at);
                }
                prev_change = true;
            }
            None => prev_change = false,
        }
        lay.disp.push(Disp::Item(i as u32));
        i += 1;
    }
    lay
}

/// A toolbar separator with the gap after it.
const SEP_W: f32 = 19.0;

/// A `kit::btn` that may be disabled. Not `add_enabled_ui`: its child ui cannot move to the next
/// row of a wrapping toolbar, so the button ran past the right edge and stretched the page.
fn btn_if(ui: &mut egui::Ui, p: &Palette, on: bool, icon: &str, label: &str) -> egui::Response {
    ui.add_enabled(on, |ui: &mut egui::Ui| kit::btn(ui, p, icon, label))
}

/// Starts a toolbar group `w` wide: a separator and the group on this row, or the next row (no
/// separator) when it does not fit, so a group is never torn and no row starts or ends with a line.
fn group(ui: &mut egui::Ui, p: &Palette, w: f32) {
    if ui.available_size_before_wrap().x < w + SEP_W {
        ui.end_row();
    } else {
        kit::tb_sep(ui, p);
    }
}

fn find_id() -> egui::Id {
    egui::Id::NULL.with("tbdiff-find")
}

/// The page's shortcuts: (keys, what they do).
fn key_help() -> [(&'static str, &'static str); 11] {
    [
        ("Ctrl+Enter", t("Mở so sánh từ thẻ Soạn")),
        ("F7 / Alt+↓", t("Thay đổi kế tiếp")),
        ("Shift+F7 / Alt+↑", t("Thay đổi trước")),
        ("Alt+← / Alt+→", t("Sao chép thay đổi đang chọn sang trái / phải")),
        ("Ctrl+Z / Ctrl+Y", t("Hoàn tác / làm lại lần sao chép thay đổi")),
        ("Ctrl+F", t("Tìm trong hai văn bản")),
        ("Ctrl+S", t("Lưu tệp đã sửa, nếu không có thì lưu patch")),
        ("Ctrl+Shift+C", t("Sao chép patch")),
        ("Ctrl+Shift+V", t("Dán bộ nhớ tạm vào bên còn trống")),
        ("F5", t("Tải lại tệp từ đĩa")),
        (t("Shift + lăn chuột"), t("Cuộn ngang")),
    ]
}

/// What the comparison does not show between two texts: their line ends. None when they agree.
fn eol_note(d: &Diff) -> Option<String> {
    use engine::Eol;
    let name = |e: Eol| match e {
        Eol::Lf => "LF",
        Eol::Crlf => "CRLF",
        _ => t("lẫn lộn"),
    };
    let (a, b) = (d.left_eol, d.right_eol);
    if a != b && a != Eol::None && b != Eol::None {
        return Some(tf(format!("Kiểu xuống dòng: trái {}, phải {}", name(a), name(b))));
    }
    if d.blocks.is_empty() && !d.left.is_empty() && !d.right.is_empty() && d.left_nl != d.right_nl {
        return Some(if d.left_nl { t("Chỉ bên trái có xuống dòng ở cuối") } else { t("Chỉ bên phải có xuống dòng ở cuối") }.to_string());
    }
    None
}

/// How many of the labels (`extras`: the width each adds to its button) to drop, first to last,
/// for a group `base` wide without labels to fit in `room`.
fn labels_to_drop(room: f32, base: f32, extras: &[f32]) -> usize {
    let mut w = base + extras.iter().sum::<f32>();
    let mut n = 0;
    while w > room && n < extras.len() {
        w -= extras[n];
        n += 1;
    }
    n
}

/// A piece of a line cut into runs of whitespace and of other text, the whitespace made
/// visible: a space as "·", a tab as "→" and three spaces, any other blank as "␣". The bool says
/// whether a run is whitespace.
fn ws_runs(s: &str) -> Vec<(bool, String)> {
    let mut out: Vec<(bool, String)> = Vec::new();
    for c in s.chars() {
        let ws = c.is_whitespace();
        if out.last().is_none_or(|l| l.0 != ws) {
            out.push((ws, String::new()));
        }
        let run = &mut out.last_mut().expect("pushed").1;
        match c {
            ' ' => run.push('·'),
            '\t' => run.push_str("→   "),
            _ if ws => run.push('␣'),
            c => run.push(c),
        }
    }
    out
}

/// A line cut where `spans` (changed text) and `found` (the find bar's text) start and end:
/// (piece, changed, found). Ranges off a character boundary are left out.
fn pieces(text: &str, spans: &[Range<usize>], found: &[Range<usize>]) -> Vec<(Range<usize>, bool, bool)> {
    let clean = |v: &[Range<usize>]| -> Vec<Range<usize>> {
        v.iter().map(|r| r.start.min(text.len())..r.end.min(text.len())).filter(|r| r.start < r.end && text.is_char_boundary(r.start) && text.is_char_boundary(r.end)).collect()
    };
    let (spans, found) = (clean(spans), clean(found));
    let mut cuts: Vec<usize> = spans.iter().chain(&found).flat_map(|r| [r.start, r.end]).chain([0, text.len()]).collect();
    cuts.sort_unstable();
    cuts.dedup();
    // The ranges are in order: one step through each list.
    let (mut a, mut b) = (0, 0);
    cuts.windows(2)
        .map(|w| {
            while a < spans.len() && spans[a].end <= w[0] {
                a += 1;
            }
            while b < found.len() && found[b].end <= w[0] {
                b += 1;
            }
            (w[0]..w[1], spans.get(a).is_some_and(|r| r.start <= w[0]), found.get(b).is_some_and(|r| r.start <= w[0]))
        })
        .collect()
}

/// A line as a layout job: tabs as four spaces, `spans` on a coloured background, `found` on the
/// find colour. With `ws_col`, spaces and tabs are drawn visibly (see [`ws_runs`]) in that colour.
fn line_job(text: &str, spans: &[Range<usize>], found: &[Range<usize>], font: &FontId, fg: Color32, hl: Color32, ws_col: Option<Color32>) -> egui::text::LayoutJob {
    let text = &*readable(engine::shown(text));
    let mut job = egui::text::LayoutJob::default();
    let normal = egui::TextFormat { font_id: font.clone(), color: fg, ..Default::default() };
    let marked = egui::TextFormat { font_id: font.clone(), color: fg, background: hl, ..Default::default() };
    let hit = egui::TextFormat { font_id: font.clone(), color: Color32::BLACK, background: FOUND, ..Default::default() };
    let mut add = |s: &str, f: &egui::TextFormat| {
        if s.is_empty() {
            return;
        }
        match ws_col {
            None => job.append(&s.replace('\t', "    "), 0.0, f.clone()),
            Some(c) => {
                let faint = egui::TextFormat { color: c, ..f.clone() };
                for (ws, run) in ws_runs(s) {
                    job.append(&run, 0.0, if ws { faint.clone() } else { f.clone() });
                }
            }
        }
    };
    for (r, changed, found) in pieces(text, spans, found) {
        add(&text[r], if found { &hit } else if changed { &marked } else { &normal });
    }
    job
}

/// Line background and word highlight colours for removed (red) or added (green) text.
fn tints(p: &Palette, c: Color32) -> (Color32, Color32) {
    (c.gamma_multiply(if p.dark { 0.17 } else { 0.11 }), c.gamma_multiply(if p.dark { 0.45 } else { 0.30 }))
}

impl State {
    /// The opened files changed here and not saved: closing DevSuite would lose that.
    pub fn unsaved(&self) -> Option<String> {
        // Also those another file took the place of: they wait in the undo steps.
        let waiting = self.undo.iter().flatten().filter(|s| s.dirty() && !s.past);
        let mut names: Vec<&str> = [&self.left, &self.right].into_iter().filter(|s| s.dirty()).chain(waiting).map(|s| s.name.as_str()).collect();
        names.dedup();
        (!names.is_empty()).then(|| names.join(", "))
    }

    pub fn ui(&mut self, ui: &mut egui::Ui, p: &crate::theme::Palette) {
        let ctx = ui.ctx().clone();
        let now = ctx.input(|i| i.time);
        self.take_paste(&ctx, now);
        self.take_drops(&ctx);
        self.poll(&ctx, now);
        self.poll_folders(&ctx);
        self.note_pair();

        ui.spacing_mut().item_spacing.y = 0.0;
        self.toolbar(ui, p);
        let y = ui.cursor().top();
        ui.painter().hline(ui.max_rect().x_range(), y, Stroke::new(1.0, p.border));

        if self.comparing() && self.ask.is_none() && ctx.input(|i| i.key_pressed(egui::Key::F7)) {
            let back = ctx.input(|i| i.modifiers.shift);
            self.go(if back { -1 } else { 1 });
        }
        if self.demo.is_some() {
            ctx.request_repaint();
        }
        self.keys(&ctx);
        self.ask_ui(&ctx, p);

        // The status bar first (bottom), then the body in the rest.
        let full = ui.available_rect_before_wrap();
        let sb_h = 24.0;
        let body = Rect::from_min_max(full.min, egui::pos2(full.max.x, (full.max.y - sb_h).max(full.min.y)));
        let sb = Rect::from_min_max(egui::pos2(full.min.x, body.max.y), full.max);
        ui.scope_builder(egui::UiBuilder::new().max_rect(body), |ui| {
            ui.spacing_mut().item_spacing.y = 4.0;
            match self.view {
                View::Input => self.editors(ui, p),
                View::Side | View::Unified => self.compare(ui, p),
                View::Folders => self.folder_list(ui, p),
            }
        });
        ui.scope_builder(egui::UiBuilder::new().max_rect(sb), |ui| self.status(ui, p));
        ui.advance_cursor_after_rect(full);
    }

    // ---------- state changes ----------

    /// One of the two comparison views is shown.
    fn comparing(&self) -> bool {
        matches!(self.view, View::Side | View::Unified)
    }

    fn touch(&mut self) {
        self.gen += 1;
        self.edited_at = None;
    }

    /// Forgets the copied changes to step back to: the texts changed in another way since.
    fn forget(&mut self) {
        self.hist.clear();
        self.redo.clear();
    }

    /// Opens the comparison from the editors, from its top.
    fn open_compare(&mut self) {
        self.view = View::Side;
        self.scroll_to = Some(0.0);
        self.cur = None;
        self.save();
    }

    fn touch_typed(&mut self, now: f64) {
        self.forget();
        self.gen += 1;
        self.edited_at = Some(now);
    }

    fn save(&self) {
        if std::env::var_os("DEVSUITE_NATIVE_SHOT").is_some() {
            return;
        }
        let view = if self.view == View::Folders { View::Side } else { self.view };
        let s = Saved { view, ws: self.opts.ws, case: self.opts.case, blank: self.opts.blank, chars: self.gran == Gran::Char, fold: self.fold, gran: Some(self.gran), show_ws: self.show_ws, pairs: self.pairs.clone() };
        if let Ok(t) = serde_json::to_string(&s) {
            let _ = crate::theme::write_atomic(&saved_path(), &t);
        }
    }

    fn side_mut(&mut self, right: bool) -> &mut Side {
        if right { &mut self.right } else { &mut self.left }
    }

    /// Keeps what a side holds (when it is not empty) as its undo step and leaves it empty:
    /// called before clearing it, pasting over it or opening a file into it.
    fn stash(&mut self, right: bool) {
        self.forget();
        let old = std::mem::take(self.side_mut(right));
        keep_undo(&mut self.undo[right as usize], old);
    }

    /// Puts back what a side held before; what it holds now becomes the step to redo.
    fn undo_side(&mut self, right: bool) {
        let Some(old) = self.undo[right as usize].pop() else { return };
        self.forget();
        let now = std::mem::replace(self.side_mut(right), old);
        // Under the others: pressed again and again, the button goes through all of them.
        if !now.text.is_empty() || now.dirty() {
            self.undo[right as usize].insert(0, now);
        }
        self.touch();
    }

    fn open_into(&mut self, ctx: &egui::Context, right: bool, path: PathBuf) {
        match Side::open(path) {
            Ok(s) => {
                self.stash(right);
                *self.side_mut(right) = s;
                self.from_list = false;
                self.touch();
                if self.view == View::Folders {
                    self.open_compare();
                }
            }
            Err(e) => kit::toast(ctx, kit::Kind::Error, tf(format!("Không mở được tệp: {e}"))),
        }
    }

    fn pick(&mut self, ctx: &egui::Context, right: bool) {
        let title = if right { t("Mở tệp bên phải") } else { t("Mở tệp bên trái") };
        if let Some(path) = rfd::FileDialog::new().set_title(title).pick_file() {
            self.open_into(ctx, right, path);
        }
    }

    fn pick_two(&mut self, ctx: &egui::Context) {
        if let Some(files) = rfd::FileDialog::new().set_title(t("Chọn hai tệp để so sánh")).pick_files() {
            let mut it = files.into_iter();
            if let Some(a) = it.next() {
                self.open_into(ctx, false, a);
            }
            if let Some(b) = it.next() {
                self.open_into(ctx, true, b);
            }
        }
    }

    fn pick_folders(&mut self) {
        let ask = |title: &str| rfd::FileDialog::new().set_title(title).pick_folder();
        let Some(a) = ask(t("Chọn thư mục bên trái")) else { return };
        let Some(b) = ask(t("Chọn thư mục bên phải")) else { return };
        self.open_folders(a, b);
    }

    fn open_folders(&mut self, left: PathBuf, right: PathBuf) {
        push_pair(&mut self.pairs, &left.to_string_lossy(), &right.to_string_lossy());
        self.folders = Some(Folders::new(left, right));
        self.view = View::Folders;
        self.save();
    }

    /// Starts / collects the comparison of the two folders.
    fn poll_folders(&mut self, ctx: &egui::Context) {
        // A question about file `n` of the list: the list stays as it is until the answer.
        if self.ask.is_some() {
            return;
        }
        let Some(f) = &mut self.folders else { return };
        let got = f.rx.as_ref().map(|rx| rx.try_recv());
        match got {
            Some(Ok(rep)) => {
                // The same file stays the current one when the list was made again.
                let was = f.cur.and_then(|c| f.report.as_ref()?.rows.get(c)).map(|r| r.rel.clone());
                f.cur = was.and_then(|w| rep.rows.iter().position(|r| r.rel == w));
                f.report = Some(rep);
                f.rx = None;
            }
            Some(Err(mpsc::TryRecvError::Disconnected)) => {
                f.rx = None;
                kit::toast(ctx, kit::Kind::Error, t("Không so sánh được hai thư mục"));
            }
            _ => {}
        }
        if f.want && f.rx.is_none() && self.view == View::Folders {
            f.want = false;
            let (tx, rx) = mpsc::channel();
            let (a, b, alive, c) = (f.left.clone(), f.right.clone(), Arc::downgrade(&f.alive), ctx.clone());
            std::thread::spawn(move || {
                let rep = folders::compare(&a, &b, &|| alive.strong_count() == 0);
                let _ = tx.send(rep);
                c.request_repaint();
            });
            f.rx = Some(rx);
        }
    }

    /// Opens file `n` of the folder list on both sides, asking first when that would drop edits.
    fn open_pair(&mut self, ctx: &egui::Context, n: usize, force: bool) {
        if !force && (self.left.dirty() || self.right.dirty()) {
            self.ask = Some(Ask::Leave(n));
            return;
        }
        let Some(f) = &mut self.folders else { return };
        let Some(row) = f.report.as_ref().and_then(|r| r.rows.get(n)) else { return };
        // The side without the file is an empty text that knows its path: changes copied over to
        // it can be saved as a new file there.
        let load = |root: &Path, there: bool| -> Result<Side, String> {
            let path = root.join(&row.rel);
            // It may have been made since the folders were compared.
            if there || path.exists() {
                return Side::open(path);
            }
            let mut s = Side::default();
            let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            s.set(String::new(), name, Some(path));
            Ok(s)
        };
        let two = load(&f.left, row.what != folders::What::OnlyRight).and_then(|a| Ok((a, load(&f.right, row.what != folders::What::OnlyLeft)?)));
        f.cur = Some(n);
        match two {
            Ok((a, b)) => {
                self.stash(false);
                self.stash(true);
                self.left = a;
                self.right = b;
                self.from_list = true;
                self.touch();
                self.open_compare();
            }
            Err(e) => kit::toast(ctx, kit::Kind::Error, tf(format!("Không mở được tệp: {e}"))),
        }
    }

    /// Remembers the two files once they are really compared (not each half of a new pair while
    /// its files are opened one after the other).
    fn note_pair(&mut self) {
        if self.from_list || !self.comparing() || self.diff.is_none() || self.diff_gen != self.gen {
            return;
        }
        let text = |s: &Side| s.path.as_ref().and_then(|p| p.to_str()).map(str::to_string);
        let (Some(l), Some(r)) = (text(&self.left), text(&self.right)) else { return };
        if l.eq_ignore_ascii_case(&r) || self.pairs.first().is_some_and(|(a, b)| *a == l && *b == r) {
            return;
        }
        push_pair(&mut self.pairs, &l, &r);
        self.save();
    }

    /// Opens a pair compared before: both files, or neither when one cannot be read. What was open
    /// is kept as each side's undo step.
    fn open_known(&mut self, ctx: &egui::Context, l: &str, r: &str) {
        let (l, r) = (PathBuf::from(l), PathBuf::from(r));
        if l.is_dir() && r.is_dir() {
            self.open_folders(l, r);
            return;
        }
        let load = |p: PathBuf| {
            let name = p.to_string_lossy().into_owned();
            Side::open(p).map_err(|e| format!("{name}: {e}"))
        };
        match load(l).and_then(|a| Ok((a, load(r)?))) {
            Ok((a, b)) => {
                self.stash(false);
                self.stash(true);
                self.left = a;
                self.right = b;
                self.from_list = false;
                self.touch();
                self.open_compare();
            }
            Err(e) => kit::toast(ctx, kit::Kind::Error, tf(format!("Không mở được tệp: {e}"))),
        }
    }

    fn swap(&mut self) {
        std::mem::swap(&mut self.left, &mut self.right);
        self.left.serial = next_serial();
        self.right.serial = next_serial();
        self.undo.swap(0, 1);
        self.hist.iter_mut().chain(&mut self.redo).for_each(|h| h.0 = !h.0);
        self.touch();
    }

    /// Clipboard text asked for with the "Dán" button arrives as a paste event.
    fn take_paste(&mut self, ctx: &egui::Context, now: f64) {
        let Some((right, since, open)) = self.paste_into else { return };
        let got = ctx.input_mut(|i| {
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
        if let Some(s) = got {
            self.paste_into = None;
            if s.is_empty() {
                kit::toast(ctx, kit::Kind::Info, t("Bộ nhớ tạm không có văn bản"));
                return;
            }
            self.stash(right);
            self.side_mut(right).set(s, String::new(), None);
            self.touch();
            if open {
                let both = !self.left.text.is_empty() && !self.right.text.is_empty();
                if both && self.view == View::Input {
                    self.open_compare();
                }
                let msg = match (right, both) {
                    (false, _) => t("Đã dán vào bên trái — dán lần nữa để điền bên phải"),
                    (true, true) => t("Đã dán vào bên phải và so sánh"),
                    (true, false) => t("Đã dán vào bên phải"),
                };
                kit::toast(ctx, kit::Kind::Ok, msg);
            }
        } else if now - since > 1.5 {
            self.paste_into = None;
            kit::toast(ctx, kit::Kind::Info, t("Bộ nhớ tạm không có văn bản"));
        } else {
            ctx.request_repaint();
        }
    }

    /// "Từ bộ nhớ tạm" / Ctrl+Shift+V: the clipboard goes to the left while it is empty, else
    /// to the right; with both sides filled the comparison opens.
    fn paste_clipboard(&mut self, ctx: &egui::Context, now: f64) {
        self.paste_into = Some((clipboard_side(self.left.text.is_empty()), now, true));
        // Ctrl+Shift+V already brings a paste event this frame; the button has to ask for one.
        self.take_paste(ctx, now);
        if self.paste_into.is_some() {
            ctx.send_viewport_cmd(egui::ViewportCommand::RequestPaste);
            ctx.request_repaint();
        }
    }

    /// Files dropped on the window: two fill both sides; one goes to the editor under the
    /// pointer, else the empty side, else the right.
    fn take_drops(&mut self, ctx: &egui::Context) {
        // A question is about the files open now: they stay until the answer.
        if self.ask.is_some() {
            return;
        }
        let (files, pos) = ctx.input(|i| (i.raw.dropped_files.iter().map(|f| f.path().to_path_buf()).filter(|p| !p.as_os_str().is_empty()).collect::<Vec<_>>(), i.pointer.latest_pos()));
        if files.len() >= 2 && files[..2].iter().all(|f| f.is_dir()) {
            self.open_folders(files[0].clone(), files[1].clone());
            return;
        }
        match files.len() {
            0 => {}
            1 => {
                let right = if pos.is_some_and(|p| self.ed_rects[0].contains(p)) {
                    false
                } else if pos.is_some_and(|p| self.ed_rects[1].contains(p)) {
                    true
                } else {
                    !self.left.text.is_empty()
                };
                self.open_into(ctx, right, files[0].clone());
            }
            _ => {
                self.open_into(ctx, false, files[0].clone());
                self.open_into(ctx, true, files[1].clone());
            }
        }
    }

    /// Starts / collects the worker.
    fn poll(&mut self, ctx: &egui::Context, now: f64) {
        if let Some(job) = &self.job {
            match job.rx.try_recv() {
                Ok(d) => {
                    let gen = job.gen;
                    self.job = None;
                    self.set_diff(Arc::new(d), gen);
                }
                Err(mpsc::TryRecvError::Empty) => {}
                Err(mpsc::TryRecvError::Disconnected) => {
                    // The worker died without an answer (a panic): say so once and do not start
                    // the same comparison again in a loop; the next edit tries again.
                    self.failed_gen = Some(job.gen);
                    self.job = None;
                    kit::toast(ctx, kit::Kind::Error, t("So sánh thất bại do lỗi nội bộ; hãy sửa văn bản hoặc đổi tuỳ chọn để thử lại"));
                }
            }
        }
        if self.job.is_some() || self.diff_gen == self.gen || self.failed_gen == Some(self.gen) {
            return;
        }
        if let Some(at) = self.edited_at {
            let wait = at + DEBOUNCE - now;
            if wait > 0.0 {
                ctx.request_repaint_after(std::time::Duration::from_secs_f64(wait));
                return;
            }
        }
        let (a, b, o) = (self.left.raw().into_owned(), self.right.raw().into_owned(), self.opts);
        let (tx, rx) = mpsc::channel();
        let c = ctx.clone();
        std::thread::spawn(move || {
            let d = engine::diff_texts(&a, &b, o);
            let _ = tx.send(d);
            c.request_repaint();
        });
        self.job = Some(Job { gen: self.gen, rx });
    }

    fn set_diff(&mut self, d: Arc<Diff>, gen: u64) {
        let same_shape = self.diff.as_ref().is_some_and(|o| o.rows.len() == d.rows.len());
        self.diff = Some(d);
        self.diff_gen = gen;
        self.intra.clear();
        if !same_shape {
            self.side_lay.expanded.clear();
            self.uni_lay.expanded.clear();
        }
        // After the last change was copied over, the one before it is next.
        let last = self.diff.as_ref().and_then(|d| d.blocks.len().checked_sub(1));
        self.cur = self.cur.and_then(|c| last.map(|l| c.min(l)));
        self.relayout();
        if std::mem::take(&mut self.follow) {
            if let Some(&s) = self.cur.and_then(|c| self.lay().starts.get(c)) {
                let y = s as f32 * ROW_H;
                if y < self.off || y + 2.0 * ROW_H > self.off + self.view_h {
                    self.scroll_to = Some((y - self.view_h * 0.3).max(0.0));
                }
            }
        }
    }

    fn relayout(&mut self) {
        let Some(d) = self.diff.clone() else { return };
        let code = |k: Kind| match k {
            Kind::Del => Some(1),
            Kind::Ins => Some(2),
            Kind::Mod => Some(3),
            _ => None,
        };
        self.side_lay = build_layout(d.rows.len(), |i| code(d.rows[i].kind), self.fold, std::mem::take(&mut self.side_lay.expanded));
        self.uni_lay = build_layout(d.ulines.len(), |i| d.ulines[i].change.then_some(if d.ulines[i].sign == b'-' { 1 } else { 2 }), self.fold, std::mem::take(&mut self.uni_lay.expanded));
    }

    fn lay(&self) -> &Layout {
        if self.view == View::Unified { &self.uni_lay } else { &self.side_lay }
    }

    /// Moves to the next (`dir` 1) or previous (-1) change.
    fn go(&mut self, dir: i32) {
        let starts = self.lay().starts.clone();
        let nb = starts.len();
        if nb == 0 {
            return;
        }
        let top = (self.off / ROW_H) as u32;
        let next = match self.cur {
            Some(c) if dir > 0 => (c + 1) % nb,
            Some(c) => (c + nb - 1) % nb,
            None if dir > 0 => starts.iter().position(|&s| s >= top).unwrap_or(0),
            None => starts.iter().rposition(|&s| s < top).unwrap_or(nb - 1),
        };
        self.cur = Some(next);
        self.scroll_to = Some((starts[next] as f32 * ROW_H - self.view_h * 0.3).max(0.0));
    }

    // ---------- shortcuts / reload / one-change patch ----------

    /// Whether the shown comparison is up to date and has changes (patch buttons).
    fn ready(&self) -> bool {
        self.diff.as_ref().is_some_and(|d| !d.blocks.is_empty()) && self.diff_gen == self.gen
    }

    fn keys(&mut self, ctx: &egui::Context) {
        use egui::{Key, KeyboardShortcut, Modifiers};
        if self.ask.is_some() {
            return;
        }
        let sc = |m: Modifiers, k: Key| ctx.input_mut(|i| i.consume_shortcut(&KeyboardShortcut::new(m, k)));
        if self.view == View::Folders {
            if sc(Modifiers::NONE, Key::F5) {
                self.rescan();
            }
            // Not while a button or a box has the keyboard.
            if ctx.memory(|m| m.focused()).is_some() {
                return;
            }
            let n = self.folders.as_ref().and_then(|f| f.report.as_ref()).map_or(0, |r| r.rows.len());
            let (down, up, open) = (sc(Modifiers::NONE, Key::ArrowDown), sc(Modifiers::NONE, Key::ArrowUp), sc(Modifiers::NONE, Key::Enter));
            let Some(f) = self.folders.as_mut().filter(|_| n > 0) else { return };
            if down || up {
                f.cur = Some(match f.cur {
                    Some(c) if down => (c + 1).min(n - 1),
                    Some(c) => c.saturating_sub(1),
                    None => 0,
                });
                f.show_cur = true;
            }
            if let Some(c) = f.cur.filter(|_| open) {
                self.open_pair(ctx, c, false);
            }
            return;
        }
        let moves = self.comparing();
        if moves && sc(Modifiers::ALT, Key::ArrowDown) {
            self.go(1);
        }
        if moves && sc(Modifiers::ALT, Key::ArrowUp) {
            self.go(-1);
        }
        if self.comparing() && self.ready() && sc(Modifiers::ALT, Key::ArrowLeft) {
            self.apply_change(ctx, true);
        }
        if self.comparing() && self.ready() && sc(Modifiers::ALT, Key::ArrowRight) {
            self.apply_change(ctx, false);
        }
        if self.ready() && sc(Modifiers::COMMAND | Modifiers::SHIFT, Key::C) {
            ctx.copy_text(readable(&self.patch()).into_owned());
            kit::toast(ctx, kit::Kind::Ok, t("Đã sao chép patch"));
        }
        // A changed file first: that is what Ctrl+S means while merging two files.
        let dirty = self.left.dirty() || self.right.dirty();
        if (dirty || self.ready()) && sc(Modifiers::COMMAND, Key::S) {
            if dirty {
                self.save_both(ctx);
            } else {
                self.save_patch(ctx);
            }
        }
        if self.view == View::Input && !(self.left.text.is_empty() && self.right.text.is_empty()) && sc(Modifiers::COMMAND, Key::Enter) {
            self.open_compare();
        }
        if self.comparing() {
            if sc(Modifiers::COMMAND, Key::F) {
                self.find.open = true;
                self.find.focus = true;
            }
            if self.find.open && sc(Modifiers::NONE, Key::Escape) {
                self.find.open = false;
            }
            // The find box, while typing in it, keeps its own undo.
            let typing = self.find.open && ctx.memory(|m| m.has_focus(find_id()));
            // Ctrl+Shift+Z first: Ctrl+Z alone would also match it.
            if !typing && (sc(Modifiers::COMMAND | Modifiers::SHIFT, Key::Z) || sc(Modifiers::COMMAND, Key::Y)) {
                self.step_applied(ctx, true);
            }
            if !typing && sc(Modifiers::COMMAND, Key::Z) {
                self.step_applied(ctx, false);
            }
        }
        if sc(Modifiers::NONE, Key::F5) {
            self.ask_reload(ctx);
        }
        if sc(Modifiers::COMMAND | Modifiers::SHIFT, Key::V) {
            let now = ctx.input(|i| i.time);
            self.paste_clipboard(ctx, now);
        }
    }

    /// Copies the current change over to the other side (WinMerge's "copy to left / right"):
    /// `into_left` makes the left text match the right one at that change.
    fn apply_change(&mut self, ctx: &egui::Context, into_left: bool) {
        if !self.ready() {
            return;
        }
        let Some(d) = self.diff.clone() else { return };
        let Some(block) = self.cur.and_then(|c| d.blocks.get(c).cloned()) else {
            kit::toast(ctx, kit::Kind::Info, t("Chọn một thay đổi (F7) trước"));
            return;
        };
        // Bytes that could not be read show as U+FFFD: copied over they would be saved as that.
        let from = if into_left { &self.right } else { &self.left };
        let lines = if into_left { &d.right } else { &d.left };
        if from.enc == Enc::Lossy && d.rows[block.start as usize..block.end as usize].iter().filter_map(|r| if into_left { r.r } else { r.l }).any(|i| lines[i as usize].contains(|c| is_bad(c) || c == char::REPLACEMENT_CHARACTER)) {
            kit::toast(ctx, kit::Kind::Error, t("Phần này có byte không đọc được nên không sao chép, để khỏi ghi ký tự hỏng sang bên kia"));
            return;
        }
        let stored = (from.enc, from.wide);
        // The newline after the last line belongs to that line: it comes along when the
        // change reaches the end.
        let at_end = block.end as usize == d.rows.len();
        let (own_nl, other_nl) = if into_left { (d.left_nl, d.right_nl) } else { (d.right_nl, d.left_nl) };
        let into_right = !into_left;
        let (target, source) = if into_left { (&self.left, &self.right) } else { (&self.right, &self.left) };
        let text = engine::take_block_text(&d, block, into_left, &target.raw(), &source.raw(), if at_end { other_nl } else { own_nl });
        let old = target.clone();
        // The editor's own undo button goes back to before the first copied change.
        if !self.hist.iter().any(|h| h.0 == into_right) {
            keep_undo(&mut self.undo[into_right as usize], Side { past: true, ..old.clone() });
        }
        let side = self.side_mut(into_right);
        // An empty or new file is stored like the one its text comes from.
        if old.text.is_empty() && old.enc == Enc::Utf8 && stored.0 != Enc::Lossy {
            (side.enc, side.wide) = stored;
        }
        side.set_text(text);
        side.edited = true;
        side.past = false;
        push_hist(&mut self.hist, into_right, old);
        self.redo.clear();
        self.follow = true;
        self.touch();
        let msg = if into_left { t("Đã sao chép thay đổi sang bên trái (Ctrl+Z để hoàn tác)") } else { t("Đã sao chép thay đổi sang bên phải (Ctrl+Z để hoàn tác)") };
        kit::toast(ctx, kit::Kind::Ok, msg);
    }

    /// Steps back (or, with `forward`, on again) through the copied changes.
    fn step_applied(&mut self, ctx: &egui::Context, forward: bool) {
        let from = if forward { &mut self.redo } else { &mut self.hist };
        let Some((right, side)) = from.pop() else {
            kit::toast(ctx, kit::Kind::Info, if forward { t("Không có gì để làm lại") } else { t("Không có gì để hoàn tác") });
            return;
        };
        let now = std::mem::replace(self.side_mut(right), side);
        push_hist(if forward { &mut self.hist } else { &mut self.redo }, right, now);
        self.follow = true;
        self.touch();
        kit::toast(ctx, kit::Kind::Ok, if forward { t("Đã làm lại lần sao chép thay đổi") } else { t("Đã hoàn tác lần sao chép thay đổi") });
    }

    /// Ctrl+S: saves the changed files. A question about the first one keeps the second waiting.
    fn save_both(&mut self, ctx: &egui::Context) {
        for right in [false, true] {
            if !self.side_mut(right).dirty() {
                continue;
            }
            if let Some(Ask::Overwrite(_, then)) = &mut self.ask {
                *then = true;
            } else {
                self.save_side(ctx, right, false);
            }
        }
    }

    /// Writes an opened file's edited text back over it, in the same encoding and with the file's
    /// attributes and rights kept. A file that was not valid text is not written, so it cannot be damaged; one
    /// changed on disk since it was read is asked about first unless `force`.
    fn save_side(&mut self, ctx: &egui::Context, right: bool, force: bool) {
        let side = if right { &self.right } else { &self.left };
        let Some(path) = side.path.clone() else { return };
        if side.enc == Enc::Lossy {
            kit::toast(ctx, kit::Kind::Error, t("Tệp có byte không đọc được thành chữ nên không lưu đè, để khỏi làm hỏng tệp"));
            return;
        }
        if !force && stamp(&path) != side.stamp {
            self.ask = Some(Ask::Overwrite(right, false));
            return;
        }
        match crate::code::save_file(&path, &encode_file(&side.raw(), side.enc, side.wide)) {
            Ok(()) => {
                let now = stamp(&path);
                let (enc, wide) = (side.enc, side.wide);
                // The folder list may no longer be right.
                if let Some(f) = &mut self.folders {
                    f.want = true;
                }
                // The texts kept to step back to no longer match the file: they count as edited.
                let undo = self.undo.iter_mut().flatten();
                for old in self.hist.iter_mut().chain(&mut self.redo).map(|h| &mut h.1).chain(undo).filter(|s| s.path.as_ref() == Some(&path)) {
                    // Edits never saved stay what they are.
                    old.past |= !old.edited;
                    old.edited = true;
                    (old.enc, old.wide) = (enc, wide);
                    old.stamp = now;
                }
                let s = self.side_mut(right);
                s.edited = false;
                s.past = false;
                s.stamp = now;
                let name = s.name.clone();
                kit::toast(ctx, kit::Kind::Ok, tf(format!("Đã lưu {}", name)));
            }
            Err(e) => kit::toast(ctx, kit::Kind::Error, tf(format!("Không lưu được: {e}"))),
        }
    }

    /// The patch of the current change only.
    fn patch_one(&self) -> Option<String> {
        let d = self.diff.as_ref()?;
        let ub = d.ublocks.get(self.cur?)?.clone();
        let (a, b) = self.patch_names();
        Some(engine::unified_one(d, &a, &b, CTX, ub)).filter(|s| !s.is_empty())
    }

    /// F5 / the reload button: reads the opened files again, after asking when one was edited.
    fn ask_reload(&mut self, ctx: &egui::Context) {
        if self.left.path.is_none() && self.right.path.is_none() {
            kit::toast(ctx, kit::Kind::Info, t("Chưa mở tệp nào để tải lại"));
        } else if (self.left.path.is_some() && self.left.edited) || (self.right.path.is_some() && self.right.edited) {
            self.ask = Some(Ask::Reload);
        } else {
            self.reload(ctx);
        }
    }

    fn reload(&mut self, ctx: &egui::Context) {
        self.forget();
        let mut n = 0;
        for right in [false, true] {
            let Some(path) = self.side_mut(right).path.clone() else { continue };
            // A side of the folder list without that file: still nothing to read.
            if self.side_mut(right).stamp.is_none() && !path.exists() {
                continue;
            }
            match Side::open(path) {
                Ok(s) => {
                    *self.side_mut(right) = s;
                    n += 1;
                }
                Err(e) => kit::toast(ctx, kit::Kind::Error, tf(format!("Không mở được tệp: {e}"))),
            }
        }
        if n > 0 {
            self.touch();
            kit::toast(ctx, kit::Kind::Ok, tf(format!("Đã tải lại {n} tệp")));
        }
    }

    fn ask_ui(&mut self, ctx: &egui::Context, p: &Palette) {
        let Some(ask) = self.ask else { return };
        let (title, text, ok) = match ask {
            Ask::Reload => (t("Tải lại tệp từ đĩa?"), t("Những gì bạn đã sửa trong ô nhập sẽ bị thay bằng nội dung tệp trên đĩa.").to_string(), t("Tải lại")),
            Ask::Overwrite(right, _) => {
                let name = if right { &self.right.name } else { &self.left.name };
                (t("Tệp đã đổi trên đĩa"), tf(format!("{name} đã bị chương trình khác sửa (hoặc xoá) từ lúc mở ở đây. Lưu sẽ ghi đè các thay đổi đó.")), t("Vẫn lưu"))
            }
            Ask::Leave(_) => (t("Mở tệp khác?"), t("Tệp đang mở có thay đổi chưa lưu. Mở tệp khác sẽ bỏ các thay đổi đó.").to_string(), t("Bỏ thay đổi")),
        };
        let (mut yes, mut no) = (false, false);
        let r = egui::Modal::new(egui::Id::NULL.with("tbdiff-ask"))
            .frame(egui::Frame::new().fill(p.bg).stroke(Stroke::new(1.0, p.border)).corner_radius(10).inner_margin(18))
            .show(ctx, |ui| {
                ui.set_width(380.0_f32.min(ctx.content_rect().width() - 60.0));
                ui.label(RichText::new(title).family(crate::theme::semibold()).size(15.0));
                ui.add_space(6.0);
                ui.add(egui::Label::new(RichText::new(text).color(p.fg2)).wrap());
                ui.add_space(14.0);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    yes = kit::danger_btn(ui, p, "", ok).clicked();
                    no = kit::btn(ui, p, "", t("Huỷ")).clicked();
                });
            });
        if yes || no || r.should_close() {
            self.answer(ctx, ask, yes);
        }
    }

    fn answer(&mut self, ctx: &egui::Context, ask: Ask, yes: bool) {
        self.ask = None;
        match ask {
            Ask::Reload if yes => self.reload(ctx),
            Ask::Leave(n) if yes => self.open_pair(ctx, n, true),
            Ask::Overwrite(right, then) => {
                if yes {
                    self.save_side(ctx, right, true);
                }
                if then && self.right.dirty() {
                    self.save_side(ctx, true, false);
                }
            }
            _ => {}
        }
    }

    // ---------- toolbar / status ----------

    /// One calm row (two in a small window): the view, stepping through the changes while there
    /// are any, then a few actions; what is set once or used rarely is in the two menus.
    fn toolbar(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let ctx = ui.ctx().clone();
        egui::Frame::new().fill(p.panel).inner_margin(egui::Margin::symmetric(10, 6)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            // The row starts as tall as its buttons: the lower view switch sat a pixel high.
            ui.spacing_mut().interact_size.y = 30.0;
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = egui::vec2(6.0, 6.0);
                let before = self.view;
                let mut views = vec![(View::Input, t("Soạn")), (View::Side, t("Song song")), (View::Unified, t("Hợp nhất"))];
                if self.folders.is_some() {
                    views.insert(0, (View::Folders, t("Thư mục")));
                }
                kit::seg(ui, p, &mut self.view, &views);
                if self.view != before {
                    self.scroll_to = Some(0.0);
                    self.cur = None;
                    self.save();
                }
                let comparing = self.comparing();
                let nb = self.diff.as_ref().map_or(0, |d| d.blocks.len());
                if comparing && nb > 0 {
                    // Previous, the counter, next and the two copy buttons.
                    group(ui, p, 202.0);
                    if kit::btn(ui, p, "chevron-up", "").on_hover_text(t("Thay đổi trước (Shift+F7)")).clicked() {
                        self.go(-1);
                    }
                    let counter = match self.cur {
                        Some(c) => format!("{} / {}", c + 1, nb),
                        None => format!("– / {nb}"),
                    };
                    let (r, _) = ui.allocate_exact_size(Vec2::new(58.0, 30.0), Sense::hover());
                    ui.painter().text(r.center(), egui::Align2::CENTER_CENTER, counter, FontId::proportional(12.5), p.fg);
                    if kit::btn(ui, p, "chevron-down", "").on_hover_text(t("Thay đổi kế tiếp (F7)")).clicked() {
                        self.go(1);
                    }
                    let can = self.ready() && self.cur.is_some();
                    let r = btn_if(ui, p, can, "arrow-left", "");
                    if r.on_hover_text(t("Sao chép thay đổi đang chọn sang bên trái (Alt+←)")).on_disabled_hover_text(t("Chọn một thay đổi (F7) trước")).clicked() {
                        self.apply_change(&ctx, true);
                    }
                    let r = btn_if(ui, p, can, "arrow-right", "");
                    if r.on_hover_text(t("Sao chép thay đổi đang chọn sang bên phải (Alt+→)")).on_disabled_hover_text(t("Chọn một thay đổi (F7) trước")).clicked() {
                        self.apply_change(&ctx, false);
                    }
                }
                if self.view == View::Folders {
                    group(ui, p, 66.0);
                    if kit::btn(ui, p, "refresh", "").on_hover_text(t("So sánh lại hai thư mục (F5)")).clicked() {
                        self.rescan();
                    }
                    self.more_menu(ui, p);
                    return;
                }
                // The actions: labels are dropped while the group does not fit on what is left of the
                // row, and when it does not fit even so, on a row of its own.
                let text_w = |ui: &egui::Ui, s: &str, font: FontId| ui.fonts_mut(|f| f.layout_no_wrap(s.to_string(), font, p.fg).size().x);
                let any = !(self.left.text.is_empty() && self.right.text.is_empty());
                let go = (!comparing && any).then(|| (t("So sánh"), text_w(ui, t("So sánh"), FontId::new(13.0, crate::theme::semibold())) + 26.0));
                let labels = if comparing { vec![t("Tìm"), t("Tuỳ chọn")] } else { vec![t("Đổi bên"), t("Tuỳ chọn"), t("Từ bộ nhớ tạm")] };
                // A label adds its text and 16 px to the 30 px icon button.
                let extras: Vec<f32> = labels.iter().map(|l| text_w(ui, l, FontId::proportional(13.0)) + 16.0).collect();
                // The menu button has no label.
                let base = (labels.len() + 1) as f32 * 36.0 - 6.0 + go.map_or(0.0, |g| g.1 + 6.0);
                group(ui, p, base);
                let dropped = labels_to_drop(ui.available_size_before_wrap().x, base, &extras);
                let label = |i: usize| if i < dropped { "" } else { labels[i] };
                if let Some((text, _)) = go {
                    if kit::primary_btn(ui, p, "", text).on_hover_text("Ctrl+Enter").clicked() {
                        self.open_compare();
                    }
                }
                if comparing {
                    if btn_if(ui, p, any, "search", label(0)).on_hover_text(t("Tìm trong hai văn bản (Ctrl+F)")).on_disabled_hover_text(t("Chưa có gì để so sánh")).clicked() {
                        self.find.open = true;
                        self.find.focus = true;
                    }
                } else {
                    if kit::btn(ui, p, "import", label(2)).on_hover_text(t("Dán bộ nhớ tạm vào bên trái nếu đang trống, nếu không thì bên phải; đủ hai bên thì mở so sánh (Ctrl+Shift+V)")).clicked() {
                        let now = ctx.input(|i| i.time);
                        self.paste_clipboard(&ctx, now);
                    }
                    if kit::btn(ui, p, "swap", label(0)).on_hover_text(t("Đổi chỗ văn bản trái và phải")).clicked() {
                        self.swap();
                    }
                }
                self.options_menu(ui, p, label(1));
                self.more_menu(ui, p);
            });
        });
    }

    /// What the comparison ignores, as the options menu names it ("" for nothing).
    fn ignored(&self) -> String {
        let o = self.opts;
        [(o.ws, t("Khoảng trắng")), (o.case, t("Hoa/thường")), (o.blank, t("Dòng trống"))].iter().filter(|x| x.0).map(|x| x.1).collect::<Vec<_>>().join(", ")
    }

    fn options_menu(&mut self, ui: &mut egui::Ui, p: &Palette, label: &str) {
        let ignored = self.ignored();
        let b = kit::btn(ui, p, "sliders", label);
        if !ignored.is_empty() {
            // A dot on the corner: something is left out of the comparison.
            ui.painter().circle(b.rect.right_top() + Vec2::new(-3.0, 3.0), 4.0, p.accent, Stroke::new(1.5, p.panel));
        }
        let b = b.on_hover_ui(|ui| {
            ui.label(t("Tuỳ chọn so sánh và hiển thị"));
            if !ignored.is_empty() {
                ui.label(tf(format!("Đang bỏ qua: {ignored}")));
            }
        });
        self.demo_menu(ui.ctx(), "options", &b);
        egui::Popup::menu(&b).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).show(|ui| {
            ui.set_min_width(260.0);
            ui.spacing_mut().item_spacing.y = 4.0;
            let head = |ui: &mut egui::Ui, s: &str| ui.label(RichText::new(s).size(11.5).color(p.fg3));
            head(ui, t("Bỏ qua khi so sánh"));
            let mut o = self.opts;
            ui.checkbox(&mut o.ws, t("Khoảng trắng")).on_hover_text(t("Bỏ qua khác biệt về khoảng trắng"));
            ui.checkbox(&mut o.case, t("Hoa/thường")).on_hover_text(t("Bỏ qua khác biệt chữ hoa, chữ thường"));
            ui.checkbox(&mut o.blank, t("Dòng trống")).on_hover_text(t("Bỏ qua dòng trống"));
            if o != self.opts {
                self.opts = o;
                self.touch();
                self.save();
            }
            ui.separator();
            head(ui, t("Tô phần khác trong dòng"));
            let before = self.gran;
            ui.radio_value(&mut self.gran, Gran::Auto, t("Thông minh")).on_hover_text(t("Dòng sửa đơn lẻ tô theo ký tự, đoạn dài tô theo từ"));
            ui.radio_value(&mut self.gran, Gran::Word, t("Theo từ"));
            ui.radio_value(&mut self.gran, Gran::Char, t("Theo ký tự"));
            if self.gran != before {
                self.intra.clear();
                self.save();
            }
            ui.separator();
            head(ui, t("Hiển thị"));
            if ui.checkbox(&mut self.fold, t("Thu gọn đoạn giống nhau")).on_hover_text(t("Ẩn các đoạn giống nhau dài, chỉ giữ 3 dòng quanh mỗi thay đổi")).changed() {
                self.relayout();
                // The rows moved: back to the current change, or to the top.
                let y = self.cur.and_then(|c| self.lay().starts.get(c).copied()).map_or(0.0, |s| s as f32 * ROW_H - self.view_h * 0.3);
                self.scroll_to = Some(y.max(0.0));
                self.save();
            }
            if ui.checkbox(&mut self.show_ws, t("Hiện dấu cách và tab")).on_hover_text(t("Hiện dấu cách (·) và tab (→): thấy được khác biệt vô hình như tab thay cho dấu cách, khoảng trắng cuối dòng")).changed() {
                self.save();
            }
        });
    }

    fn more_menu(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let ctx = ui.ctx().clone();
        let b = kit::btn(ui, p, "more", "").on_hover_text(t("Thêm thao tác"));
        self.demo_menu(&ctx, "more", &b);
        egui::Popup::menu(&b).show(|ui| {
            ui.set_min_width(300.0);
            let item = |ui: &mut egui::Ui, on: bool, label: &str, keys: &str, why: &str| {
                let r = ui.add_enabled(on, egui::Button::new(label).shortcut_text(RichText::new(keys).size(11.5).color(p.fg3)));
                (if why.is_empty() { r } else { r.on_disabled_hover_text(why) }).clicked()
            };
            if self.comparing() {
                if item(ui, true, t("Đổi bên"), "", "") {
                    self.swap();
                }
                if item(ui, true, t("Từ bộ nhớ tạm"), "Ctrl+Shift+V", "") {
                    let now = ctx.input(|i| i.time);
                    self.paste_clipboard(&ctx, now);
                }
            }
            if item(ui, true, t("Mở hai tệp…"), "", "") {
                self.pick_two(&ctx);
            }
            if item(ui, true, t("So sánh hai thư mục…"), "", "") {
                self.pick_folders();
            }
            if !self.pairs.is_empty() {
                let mut open = None;
                ui.menu_button(t("Cặp đã so sánh gần đây"), |ui| {
                    for (l, r) in &self.pairs {
                        let (a, b) = pair_names(l, r);
                        let label = format!("{}  ↔  {}", kit::elide_middle(ui, &a, 200.0, 13.0), kit::elide_middle(ui, &b, 200.0, 13.0));
                        if ui.button(label).on_hover_text(format!("{l}\n{r}")).clicked() {
                            open = Some((l.clone(), r.clone()));
                        }
                    }
                    ui.separator();
                    if ui.button(t("Xoá danh sách")).clicked() {
                        open = Some(Default::default());
                    }
                });
                match open {
                    Some((l, _)) if l.is_empty() => {
                        self.pairs.clear();
                        self.save();
                    }
                    Some((l, r)) => self.open_known(&ctx, &l, &r),
                    None => {}
                }
            }
            if self.view == View::Folders {
                return;
            }
            let files = self.left.path.is_some() || self.right.path.is_some();
            if item(ui, files, t("Tải lại tệp từ đĩa"), "F5", t("Chưa mở tệp nào để tải lại")) {
                self.ask_reload(&ctx);
            }
            ui.separator();
            let ready = self.ready();
            let none = t("Không có thay đổi");
            if item(ui, ready, t("Sao chép patch"), "Ctrl+Shift+C", none) {
                ctx.copy_text(readable(&self.patch()).into_owned());
                kit::toast(&ctx, kit::Kind::Ok, t("Đã sao chép patch"));
            }
            let one = ready && self.comparing() && self.cur.is_some();
            if item(ui, one, t("Sao chép patch chỉ của thay đổi đang chọn"), "", t("Chọn một thay đổi (F7) để sao chép riêng patch của nó")) {
                if let Some(s) = self.patch_one() {
                    ctx.copy_text(readable(&s).into_owned());
                    kit::toast(&ctx, kit::Kind::Ok, t("Đã sao chép patch của thay đổi này"));
                }
            }
            // With a changed file, Ctrl+S saves that file instead.
            let dirty = self.left.dirty() || self.right.dirty();
            if item(ui, ready, t("Lưu patch ra tệp…"), if dirty { "" } else { "Ctrl+S" }, none) {
                self.save_patch(&ctx);
            }
            ui.separator();
            ui.menu_button(t("Phím tắt"), |ui| {
                egui::Grid::new("tbdiff-keys").num_columns(2).spacing([16.0, 5.0]).show(ui, |ui| {
                    for (keys, what) in key_help() {
                        ui.label(RichText::new(keys).monospace().size(12.0).color(p.accent));
                        ui.label(RichText::new(what).size(12.5).color(p.fg2));
                        ui.end_row();
                    }
                });
            });
        });
    }

    /// Opens the menu a screenshot run asked for, once.
    fn demo_menu(&mut self, ctx: &egui::Context, name: &str, b: &egui::Response) {
        if self.demo.as_deref() == Some(name) && ctx.input(|i| i.time) > 1.0 {
            self.demo = None;
            egui::Popup::open_id(ctx, egui::Popup::default_response_id(b));
        }
    }

    fn patch_names(&self) -> (String, String) {
        let name = |s: &Side, d: &str| if s.name.is_empty() { d.to_string() } else { s.name.clone() };
        (format!("a/{}", name(&self.left, "left")), format!("b/{}", name(&self.right, "right")))
    }

    fn patch(&self) -> String {
        let Some(d) = &self.diff else { return String::new() };
        let (a, b) = self.patch_names();
        engine::unified(d, &a, &b, CTX)
    }

    fn save_patch(&self, ctx: &egui::Context) {
        let stem = if self.right.name.is_empty() { "changes".to_string() } else { self.right.name.clone() };
        if let Some(path) = rfd::FileDialog::new().set_title(t("Lưu patch")).set_file_name(format!("{stem}.patch")).save_file() {
            // Atomic: a failed write never leaves half a patch over an existing file.
            // Bytes that are not UTF-8 go out as they came in, or the patch would not apply.
            let patch = self.patch();
            let lossy = self.left.enc == Enc::Lossy || self.right.enc == Enc::Lossy;
            match crate::code::save_file(&path, &if lossy { give_bytes(&patch) } else { patch.into_bytes() }) {
                Ok(()) => kit::toast(ctx, kit::Kind::Ok, tf(format!("Đã lưu {}", path.display()))),
                Err(e) => kit::toast(ctx, kit::Kind::Error, tf(format!("Không lưu được: {e}"))),
            }
        }
    }

    fn folder_status(&self, ui: &mut egui::Ui, p: &Palette) {
        let Some(f) = &self.folders else { return };
        let mut left = Vec::new();
        let mut right = vec![tf(format!("Không so các thư mục {}", folders::SKIP.join(", ")))];
        if let Some(r) = &f.report {
            let n = |w| r.rows.iter().filter(|x| x.what == w).count();
            left.push(tf(format!("{} tệp khác nhau", n(folders::What::Changed))));
            left.push(tf(format!("{} chỉ bên trái", n(folders::What::OnlyLeft))));
            left.push(tf(format!("{} chỉ bên phải", n(folders::What::OnlyRight))));
            left.push(tf(format!("{} tệp giống nhau", r.same)));
            if r.unread > 0 {
                left.push(tf(format!("{} mục không đọc được", r.unread)));
            }
            if r.cut {
                left.push(tf(format!("Chỉ so {} tệp đầu", folders::MAX_FILES)));
            }
        }
        if f.rx.is_some() {
            right = vec![t("Đang so sánh…").to_string()];
        }
        ui.spacing_mut().interact_size.y = 18.0;
        kit::status_bar(ui, p, &left, &right);
        ui.painter().hline(ui.max_rect().x_range(), ui.max_rect().top(), Stroke::new(1.0, p.border));
    }

    fn status(&mut self, ui: &mut egui::Ui, p: &Palette) {
        if self.view == View::Folders {
            self.folder_status(ui, p);
            return;
        }
        let mut left = Vec::new();
        let mut right = Vec::new();
        let empty = self.left.text.is_empty() && self.right.text.is_empty();
        if let Some(d) = self.diff.as_ref().filter(|_| !empty) {
            if d.blocks.is_empty() {
                // Texts that differ only in their line ends are not called the same.
                let same = d.exact || self.opts != Opts::default();
                let unsure = self.left.unsure() || self.right.unsure();
                left.push(if unsure { t("Chưa thấy khác biệt") } else if same { t("Giống nhau") } else { t("Chỉ khác cách xuống dòng") }.to_string());
            } else {
                left.push(format!("+{}  −{}", d.added, d.removed));
                left.push(tf(format!("{} thay đổi", d.blocks.len())));
                left.push(tf(format!("Giống {:.0}%", (engine::similarity(d) * 100.0).floor())));
            }
        }
        if empty {
            left.push(t("Chưa có gì để so sánh").to_string());
        } else {
            left.push(tf(format!("Trái {} dòng · Phải {} dòng", self.left.lines(), self.right.lines())));
            let ignored = self.ignored();
            if !ignored.is_empty() {
                left.push(tf(format!("Đang bỏ qua: {ignored}")));
            }
            left.extend(self.diff.as_ref().and_then(|d| eol_note(d)));
        }
        if self.failed_gen == Some(self.gen) {
            right.push(t("So sánh thất bại").to_string());
        } else if self.job.is_some() || self.diff_gen != self.gen {
            right.push(t("Đang so sánh…").to_string());
        } else if self.comparing() && ui.available_width() > 560.0 && self.diff.as_ref().is_some_and(|d| !d.blocks.is_empty()) {
            // Only with room to spare: in a narrow pane it cut the counts on the left.
            right.push(t("F7 / Shift+F7: thay đổi kế tiếp / trước").to_string());
        }
        // The row is as tall as a control by default, more than this bar: its text hung low.
        ui.spacing_mut().interact_size.y = 18.0;
        kit::status_bar(ui, p, &left, &right);
        ui.painter().hline(ui.max_rect().x_range(), ui.max_rect().top(), Stroke::new(1.0, p.border));
        // The added / removed counts in colour over the first item.
        if let Some(d) = self.diff.as_ref().filter(|d| !empty && !d.blocks.is_empty()) {
            let r = ui.min_rect();
            let font = FontId::proportional(11.5);
            let plus = format!("+{}", d.added);
            let x = r.left() + 10.0;
            let y = r.center().y;
            let w = ui.fonts_mut(|f| f.layout_no_wrap(plus.clone(), font.clone(), p.fg).size().x);
            let cover = ui.fonts_mut(|f| f.layout_no_wrap(format!("+{}  −{}", d.added, d.removed), font.clone(), p.fg).size().x);
            ui.painter().rect_filled(Rect::from_min_max(egui::pos2(x, r.top() + 3.0), egui::pos2(x + cover + 1.0, r.bottom() - 3.0)), 0.0, p.panel);
            ui.painter().text(egui::pos2(x, y), egui::Align2::LEFT_CENTER, &plus, font.clone(), crate::theme::readable(GREEN, p.panel, p.fg, 3.0));
            let minus_x = x + w + ui.fonts_mut(|f| f.layout_no_wrap("  ".into(), font.clone(), p.fg).size().x);
            ui.painter().text(egui::pos2(minus_x, y), egui::Align2::LEFT_CENTER, format!("−{}", d.removed), font, crate::theme::readable(RED, p.panel, p.fg, 3.0));
        }
    }

    // ---------- folder list ----------

    /// Compares the two folders again.
    fn rescan(&mut self) {
        if let Some(f) = &mut self.folders {
            f.want = true;
        }
    }

    fn folder_list(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let ctx = ui.ctx().clone();
        let Some(f) = &mut self.folders else {
            self.view = View::Input;
            return;
        };
        ui.spacing_mut().item_spacing.y = 0.0;
        // The two folders over the list, like the file names over a comparison.
        let (r, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 26.0), Sense::hover());
        ui.painter().rect_filled(r, 0.0, p.bg2);
        ui.painter().hline(r.x_range(), r.bottom() - 0.5, Stroke::new(1.0, p.border));
        let (a, b) = r.split_left_right_at_fraction(0.5);
        for (k, (half, dir)) in [(a, &f.left), (b, &f.right)].into_iter().enumerate() {
            let full = dir.display().to_string();
            let name = kit::elide_middle(ui, &full, half.width() - 20.0, 12.0);
            ui.painter().text(egui::pos2(half.left() + 10.0, half.center().y), egui::Align2::LEFT_CENTER, name, FontId::proportional(12.0), p.fg2);
            ui.interact(half, ui.scope_id().with(("tbdiff-dir", k)), Sense::hover()).on_hover_text(full);
        }
        ui.painter().vline(b.left(), r.y_range(), Stroke::new(1.0, p.border));
        let Some(rep) = &f.report else {
            if f.rx.is_some() || f.want {
                kit::loading(ui, p, t("Đang so sánh hai thư mục…"));
            } else {
                kit::empty_state(ui, p, "alert", RichText::new(t("Không so sánh được hai thư mục")).family(crate::theme::semibold()).size(15.0), t("Bấm F5 để thử lại."), |_| {});
            }
            return;
        };
        if rep.rows.is_empty() {
            let (title, help) = if rep.unread > 0 || rep.cut {
                (t("Chưa thấy khác biệt"), t("Có tệp hoặc thư mục không đọc được, nên chưa chắc hai bên giống nhau.").to_string())
            } else if rep.same == 0 {
                (t("Hai thư mục đều không có tệp nào"), String::new())
            } else {
                (t("Hai thư mục giống nhau"), tf(format!("{} tệp giống hệt nhau.", rep.same)))
            };
            kit::empty_state(ui, p, if rep.unread > 0 || rep.cut { "alert" } else { "ok" }, RichText::new(title).family(crate::theme::semibold()).size(15.0), &help, |_| {});
            return;
        }
        const H: f32 = 28.0;
        let tags = [t("Khác nội dung"), t("Chỉ bên trái"), t("Chỉ bên phải")];
        let font = FontId::proportional(12.0);
        let tag_w = tags.iter().map(|s| ui.fonts_mut(|f| f.layout_no_wrap(s.to_string(), font.clone(), p.fg).size().x)).fold(0.0, f32::max);
        let mut open = None;
        let mut sa = egui::ScrollArea::vertical().id_salt("tbdiff-folders").auto_shrink([false; 2]);
        if let Some(c) = f.cur.filter(|_| std::mem::take(&mut f.show_cur)) {
            sa = sa.vertical_scroll_offset((c as f32 * H - ui.available_height() * 0.4).max(0.0));
        }
        sa.show_rows(ui, H, rep.rows.len(), |ui, range| {
            for k in range {
                let row = &rep.rows[k];
                let (r, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), H), Sense::click());
                if f.cur == Some(k) {
                    ui.painter().rect_filled(r, 0.0, p.sel);
                } else if resp.hovered() {
                    ui.painter().rect_filled(r, 0.0, p.bg3);
                }
                let (tag, c) = match row.what {
                    folders::What::Changed => (tags[0], AMBER),
                    folders::What::OnlyLeft => (tags[1], RED),
                    folders::What::OnlyRight => (tags[2], GREEN),
                };
                let ground = if f.cur == Some(k) { p.sel } else { p.bg };
                ui.painter().circle_filled(egui::pos2(r.left() + 15.0, r.center().y), 3.5, crate::theme::readable(c, ground, p.fg, 3.0));
                ui.painter().text(egui::pos2(r.left() + 26.0, r.center().y), egui::Align2::LEFT_CENTER, tag, font.clone(), p.fg2);
                let x = r.left() + 26.0 + tag_w + 20.0;
                let name = kit::elide_middle(ui, &row.rel, r.right() - 12.0 - x, 13.0);
                let short = name != row.rel;
                ui.painter().text(egui::pos2(x, r.center().y), egui::Align2::LEFT_CENTER, name, FontId::proportional(13.0), p.fg);
                resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, f.cur == Some(k), &row.rel));
                let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
                let resp = if short { resp.on_hover_text(&row.rel) } else { resp };
                if resp.clicked() {
                    open = Some(k);
                }
            }
        });
        if let Some(k) = open {
            self.open_pair(&ctx, k, false);
        }
    }

    // ---------- input view ----------

    fn editors(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let r = ui.available_rect_before_wrap().shrink(10.0);
        let stacked = r.width() < 640.0;
        let (a, b) = if stacked {
            let h = (r.height() - 10.0) / 2.0;
            (Rect::from_min_size(r.min, Vec2::new(r.width(), h)), Rect::from_min_size(egui::pos2(r.left(), r.top() + h + 10.0), Vec2::new(r.width(), h)))
        } else {
            let w = (r.width() - 10.0) / 2.0;
            (Rect::from_min_size(r.min, Vec2::new(w, r.height())), Rect::from_min_size(egui::pos2(r.left() + w + 10.0, r.top()), Vec2::new(w, r.height())))
        };
        self.ed_rects = [a, b];
        ui.scope_builder(egui::UiBuilder::new().max_rect(a), |ui| self.editor(ui, p, false));
        ui.scope_builder(egui::UiBuilder::new().max_rect(b), |ui| self.editor(ui, p, true));
    }

    fn editor(&mut self, ui: &mut egui::Ui, p: &Palette, right: bool) {
        let ctx = ui.ctx().clone();
        let now = ctx.input(|i| i.time);
        let full = ui.max_rect();
        // Header.
        let mut open = false;
        let mut paste = false;
        let mut clear = false;
        let mut edit_big = false;
        let mut save = false;
        let mut undo = false;
        let can_undo = !self.undo[right as usize].is_empty();
        ui.horizontal(|ui| {
            ui.set_height(30.0);
            ui.spacing_mut().item_spacing.x = 6.0;
            let side = if right { &self.right } else { &self.left };
            let title = if right { t("Văn bản mới (phải)") } else { t("Văn bản gốc (trái)") };
            // A narrow editor (side by side in a small window): icon-only buttons, so the title
            // and up to five buttons stay on one line instead of drawing over each other.
            let compact = full.width() < 440.0;
            ui.label(RichText::new(title).family(crate::theme::semibold()).size(13.0).color(p.fg));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let r = ui.add_enabled(!side.text.is_empty(), |ui: &mut egui::Ui| kit::icon_btn(ui, p, "x", t("Xoá (có thể hoàn tác)")));
                clear = r.on_disabled_hover_text(t("Ô này đang trống")).clicked();
                if can_undo {
                    undo = kit::icon_btn(ui, p, "history", t("Hoàn tác: trả lại nội dung trước khi xoá, dán hoặc mở tệp (bấm tiếp để lùi thêm, hết thì quay lại nội dung hiện tại)")).clicked();
                }
                if side.dirty() {
                    let r = if compact { kit::btn(ui, p, "save", "") } else { kit::btn(ui, p, "save", t("Lưu")) };
                    save = r.on_hover_text(format!("{} (Ctrl+S)", t("Ghi đè nội dung đã sửa lên tệp trên đĩa"))).clicked();
                }
                let r = if compact { kit::btn(ui, p, "import", "") } else { kit::btn(ui, p, "", t("Dán")) };
                paste = r.on_hover_text(t("Dán từ bộ nhớ tạm, thay nội dung hiện có")).clicked();
                let r = if compact { kit::btn(ui, p, "folder", "").on_hover_text(t("Mở tệp…")) } else { kit::btn(ui, p, "folder", t("Mở tệp…")) };
                open = r.clicked();
                let info = if side.text.is_empty() { String::new() } else { tf(format!("Số dòng: {}", side.lines())) };
                let room = (ui.available_width() - 8.0).max(0.0);
                // A long file name is cut, never the line count after it.
                let label = if side.name.is_empty() {
                    kit::elide(ui, &info, room, 12.0)
                } else {
                    let tail = if info.is_empty() { info } else { format!(" · {info}") };
                    let tail_w = ui.fonts_mut(|f| f.layout_no_wrap(tail.clone(), FontId::proportional(12.0), p.fg3).size().x);
                    let name = kit::elide_middle(ui, &side.name, room - tail_w, 12.0);
                    if name.is_empty() { kit::elide(ui, &side.name, room, 12.0) } else { name + &tail }
                };
                let r = ui.label(RichText::new(label).size(12.0).color(p.fg3));
                if let Some(path) = &side.path {
                    r.on_hover_text(path.display().to_string());
                }
            });
        });
        ui.add_space(4.0);
        let body = Rect::from_min_max(egui::pos2(full.left(), ui.cursor().top()), full.max);
        let hovered_drop = ctx.input(|i| !i.raw.hovered_files.is_empty()) && ui.rect_contains_pointer(body);
        let stroke = if hovered_drop { Stroke::new(2.0, p.accent) } else { Stroke::new(1.0, p.border) };
        let mut changed = false;
        ui.scope_builder(egui::UiBuilder::new().max_rect(body), |ui| {
            egui::Frame::new().fill(p.bg).stroke(stroke).corner_radius(7).inner_margin(egui::Margin::same(1)).show(ui, |ui| {
                ui.set_min_size(ui.available_size());
                let side = if right { &mut self.right } else { &mut self.left };
                if side.big() {
                    egui::Frame::new().fill(p.bg2).inner_margin(egui::Margin::symmetric(10, 4)).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal_wrapped(|ui| {
                            ui.label(RichText::new(tf(format!("Văn bản lớn ({} dòng): đang xem ở chế độ chỉ đọc cho mượt.", side.lines()))).size(12.0).color(p.fg2));
                            if ui.link(t("Vẫn sửa")).clicked() {
                                edit_big = true;
                            }
                        });
                    });
                    let font = FontId::monospace(12.5);
                    // Every row exactly ROW_H, as the scroll area counts them: shorter rows left the
                    // bottom of the box empty.
                    ui.spacing_mut().item_spacing.y = 0.0;
                    egui::ScrollArea::both().id_salt(("tbdiff-preview", right)).auto_shrink([false; 2]).show_rows(ui, ROW_H, side.lines(), |ui, range| {
                        ui.spacing_mut().interact_size.y = ROW_H;
                        for i in range {
                            let line = readable(engine::shown(side.line(i))).replace('\t', "    ");
                            ui.horizontal(|ui| {
                                ui.add_space(8.0);
                                ui.add(egui::Label::new(RichText::new(line).font(font.clone()).color(p.fg)).extend());
                            });
                        }
                    });
                } else {
                    egui::ScrollArea::both().id_salt(("tbdiff-edit", right)).auto_shrink([false; 2]).show(ui, |ui| {
                        let hint = t("Gõ, dán (Ctrl+V) hoặc thả tệp vào đây");
                        let size = ui.available_size();
                        let mut text = Lines(&mut side.text);
                        let r = ui.add(egui::TextEdit::multiline(&mut text).id_salt(("tbdiff-text", right, side.serial)).code_editor().frame(egui::Frame::NONE.inner_margin(egui::Margin::symmetric(8, 6))).desired_width(f32::INFINITY).min_size(size).hint_text(hint));
                        if r.changed() {
                            side.reindex();
                            side.edited = true;
                            side.past = false;
                            changed = true;
                        }
                    });
                }
            });
        });
        ui.advance_cursor_after_rect(body);
        if changed {
            self.touch_typed(now);
        }
        if edit_big {
            self.side_mut(right).force_edit = true;
        }
        if save {
            self.save_side(&ctx, right, false);
        }
        if open {
            self.pick(&ctx, right);
        }
        if paste {
            self.paste_into = Some((right, now, false));
            ctx.send_viewport_cmd(egui::ViewportCommand::RequestPaste);
            ctx.request_repaint();
        }
        if clear {
            self.stash(right);
            self.touch();
        }
        if undo {
            self.undo_side(right);
        }
    }

    // ---------- compare views ----------

    fn compare(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let ctx = ui.ctx().clone();
        // A file dropped on one half of the side-by-side view goes to that side.
        let area = ui.available_rect_before_wrap();
        self.ed_rects = if self.view == View::Side { let (a, b) = area.split_left_right_at_fraction(0.5); [a, b] } else { [Rect::NOTHING; 2] };
        if self.left.text.is_empty() && self.right.text.is_empty() {
            let mut go_input = false;
            let mut open = false;
            let mut clip = false;
            kit::empty_state(ui, p, "split", RichText::new(t("Chưa có gì để so sánh")).family(crate::theme::semibold()).size(15.0), t("Dán hoặc gõ hai văn bản ở thẻ Soạn, mở hai tệp, hoặc thả hai tệp hay hai thư mục vào cửa sổ."), |ui| {
                kit::centered_row(ui, |ui| {
                    go_input = kit::btn(ui, p, "edit", t("Nhập văn bản")).clicked();
                    open = kit::btn(ui, p, "folder", t("Mở hai tệp…")).clicked();
                    clip = kit::btn(ui, p, "import", t("Từ bộ nhớ tạm")).on_hover_text("Ctrl+Shift+V").clicked();
                });
            });
            if go_input {
                self.view = View::Input;
            }
            if clip {
                let now = ctx.input(|i| i.time);
                self.paste_clipboard(&ctx, now);
            }
            if open {
                self.pick_two(&ctx);
            }
            return;
        }
        let Some(d) = self.diff.clone() else {
            if self.failed_gen == Some(self.gen) {
                kit::empty_state(ui, p, "alert", RichText::new(t("So sánh thất bại")).family(crate::theme::semibold()).size(15.0), t("Có lỗi nội bộ khi so sánh hai văn bản này. Sửa văn bản hoặc đổi tuỳ chọn để thử lại."), |_| {});
                return;
            }
            kit::loading(ui, p, t("Đang so sánh…"));
            return;
        };
        // The strips above the rows touch each other.
        ui.spacing_mut().item_spacing.y = 0.0;
        if d.blocks.is_empty() {
            let any = d.opts.ws || d.opts.case || d.opts.blank;
            // Same lines, but not the same file: other line ends, or one without the last one.
            let unsure = self.left.unsure() || self.right.unsure();
            let (icon, c) = if (d.exact || any) && !unsure { ("ok", GREEN) } else { ("info", AMBER) };
            egui::Frame::new().fill(c.gamma_multiply(if p.dark { 0.14 } else { 0.09 })).inner_margin(egui::Margin::symmetric(12, 6)).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal_wrapped(|ui| {
                    let (r, _) = ui.allocate_exact_size(Vec2::splat(16.0), Sense::hover());
                    crate::icons::paint(ui, r, icon, 15.0, crate::theme::readable(c, p.bg, p.fg, 3.0));
                    let msg = if unsure {
                        t("Chưa thấy khác biệt, nhưng có byte không đọc được nên hai tệp có thể vẫn khác nhau.")
                    } else if d.exact {
                        t("Hai văn bản giống hệt nhau.")
                    } else if any {
                        t("Hai văn bản giống nhau (theo các tuỳ chọn bỏ qua đang bật).")
                    } else {
                        t("Các dòng giống nhau, chỉ khác cách xuống dòng.")
                    };
                    ui.label(RichText::new(msg).color(p.fg));
                    if let Some(note) = eol_note(&d) {
                        ui.label(RichText::new(note).color(p.fg2));
                    }
                });
            });
        }
        if self.find.open {
            self.find_bar(ui, p, &d);
        }
        if let Some(what) = self.demo.clone().filter(|_| self.ready()) {
            if what == "pick" {
                self.demo = None;
                self.cur = Some(0);
                self.go(1);
            } else if let Some(text) = what.strip_prefix("find=") {
                self.demo = None;
                self.find = Find { open: true, text: text.to_string(), ..Default::default() };
            }
        }
        let uni = self.view == View::Unified;
        let mm_w = 12.0;
        if !uni {
            // Over the minimap too, which then starts level with the first row.
            let w = ui.available_width() - mm_w - 4.0;
            self.side_header(ui, p, w);
        }
        let full = ui.available_rect_before_wrap();
        let main = Rect::from_min_max(full.min, egui::pos2(full.max.x - mm_w - 4.0, full.max.y));
        let mm = Rect::from_min_max(egui::pos2(full.max.x - mm_w - 2.0, full.min.y), egui::pos2(full.max.x - 2.0, full.max.y - 2.0));
        ui.scope_builder(egui::UiBuilder::new().max_rect(main), |ui| {
            ui.spacing_mut().item_spacing = Vec2::ZERO;
            self.rows(ui, p, &d, uni);
        });
        self.minimap(ui, p, mm);
        ui.advance_cursor_after_rect(full);
    }

    /// Ctrl+F: the box, how many rows match, previous / next and close.
    fn find_bar(&mut self, ui: &mut egui::Ui, p: &Palette, d: &Arc<Diff>) {
        let mut step = 0;
        let mut close = false;
        egui::Frame::new().fill(p.panel).inner_margin(egui::Margin::symmetric(10, 5)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                let w = (ui.available_width() - 190.0).clamp(80.0, 320.0);
                let r = ui.add(egui::TextEdit::singleline(&mut self.find.text).id(find_id()).hint_text(t("Tìm trong hai văn bản")).desired_width(w).min_size(Vec2::new(0.0, 30.0)).align(egui::Align2::LEFT_CENTER));
                if std::mem::take(&mut self.find.focus) {
                    r.request_focus();
                }
                if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    step = if ui.input(|i| i.modifiers.shift) { -1 } else { 1 };
                    r.request_focus();
                }
                let uni = self.view == View::Unified;
                let key = (self.find.text.clone(), self.diff_gen, uni);
                if self.find.key.as_ref() != Some(&key) {
                    // A new text shows its first hit from the top of the view on.
                    let typed = self.find.key.as_ref().is_none_or(|k| k.0 != key.0);
                    self.find.hits = engine::find(d, &key.0, uni);
                    self.find.key = Some(key);
                    self.find.at = None;
                    if typed && step == 0 && !self.find.hits.is_empty() {
                        step = 1;
                    }
                }
                let n = self.find.hits.len();
                // Its place now, its text once the buttons after it have moved on.
                let (count, _) = ui.allocate_exact_size(Vec2::new(64.0, 30.0), Sense::hover());
                if btn_if(ui, p, n > 0, "chevron-up", "").on_hover_text(t("Kết quả trước (Shift+Enter)")).clicked() {
                    step = -1;
                }
                if btn_if(ui, p, n > 0, "chevron-down", "").on_hover_text(t("Kết quả sau (Enter)")).clicked() {
                    step = 1;
                }
                close = kit::icon_btn(ui, p, "x", t("Đóng (Esc)")).clicked();
                if step != 0 && n > 0 {
                    self.find_go(step);
                }
                let label = match (self.find.at, n) {
                    _ if self.find.text.is_empty() => String::new(),
                    (_, 0) => t("Không thấy").to_string(),
                    (Some(k), _) => format!("{} / {n}", k + 1),
                    _ => format!("– / {n}"),
                };
                ui.painter().text(count.center(), egui::Align2::CENTER_CENTER, label, FontId::proportional(12.5), p.fg2);
            });
        });
        let y = ui.cursor().top();
        ui.painter().hline(ui.max_rect().x_range(), y - 0.5, Stroke::new(1.0, p.border));
        if close {
            self.find.open = false;
        }
    }

    /// Shows the next (1) or previous (-1) hit, opening the fold it is in.
    fn find_go(&mut self, dir: i32) {
        let n = self.find.hits.len();
        if n == 0 {
            return;
        }
        let k = match self.find.at {
            Some(k) if dir > 0 => (k + 1) % n,
            Some(k) => (k + n - 1) % n,
            // From the first row in view.
            None => {
                let top = match self.lay().disp.get((self.off / ROW_H) as usize) {
                    Some(&Disp::Item(i)) | Some(&Disp::Fold(i, _)) => i,
                    None => 0,
                };
                let next = self.find.hits.partition_point(|&h| h < top);
                if dir > 0 { next % n } else { (next + n - 1) % n }
            }
        };
        self.find.at = Some(k);
        let item = self.find.hits[k];
        if let Some(Err(fold)) = shown_at(&self.lay().disp, item) {
            if self.view == View::Unified { self.uni_lay.expanded.insert(fold) } else { self.side_lay.expanded.insert(fold) };
            self.relayout();
        }
        if let Some(Ok(row)) = shown_at(&self.lay().disp, item) {
            let y = row as f32 * ROW_H;
            if y < self.off || y + ROW_H > self.off + self.view_h {
                self.scroll_to = Some((y - self.view_h * 0.3).max(0.0));
            }
        }
    }

    fn side_header(&mut self, ui: &mut egui::Ui, p: &Palette, w: f32) {
        let (r, _) = ui.allocate_exact_size(Vec2::new(w, 26.0), Sense::hover());
        let band = r.with_max_x(ui.max_rect().right());
        ui.painter().rect_filled(band, 0.0, p.bg2);
        ui.painter().hline(band.x_range(), r.bottom() - 0.5, Stroke::new(1.0, p.border));
        let half = r.width() / 2.0;
        let font = FontId::proportional(12.0);
        let mut save = None;
        for (k, s) in [&self.left, &self.right].into_iter().enumerate() {
            let x = r.left() + half * k as f32 + 10.0;
            let fallback = if k == 0 { t("Văn bản gốc (trái)") } else { t("Văn bản mới (phải)") };
            let mut name = if s.name.is_empty() { fallback.to_string() } else { s.name.clone() };
            if s.path.is_some() && s.stamp.is_none() {
                name = format!("{name} {}", t("(chưa có tệp này)"));
            }
            // An opened file changed here (typed or a copied change) can be saved from here.
            let dirty = s.dirty();
            let hr = Rect::from_min_size(egui::pos2(r.left() + half * k as f32, r.top()), Vec2::new(half - if dirty { 32.0 } else { 0.0 }, r.height()));
            if let Some(path) = &s.path {
                ui.interact(hr, ui.scope_id().with(("tbdiff-name", k)), Sense::hover()).on_hover_text(path.display().to_string());
            }
            if dirty {
                name.push_str(" •");
                let br = Rect::from_center_size(egui::pos2(r.left() + half * (k as f32 + 1.0) - 16.0, r.center().y), Vec2::splat(24.0));
                if ui.put(br, |ui: &mut egui::Ui| kit::icon_btn(ui, p, "save", &format!("{} (Ctrl+S)", t("Lưu vào tệp (ghi đè tệp trên đĩa)")))).clicked() {
                    save = Some(k == 1);
                }
            }
            let name = kit::elide(ui, &name, half - if dirty { 48.0 } else { 20.0 }, 12.0);
            ui.painter().text(egui::pos2(x, r.center().y), egui::Align2::LEFT_CENTER, name, font.clone(), p.fg2);
        }
        ui.painter().vline(r.left() + half, r.y_range(), Stroke::new(1.0, p.border));
        if let Some(right) = save {
            let ctx = ui.ctx().clone();
            self.save_side(&ctx, right, false);
        }
    }

    fn rows(&mut self, ui: &mut egui::Ui, p: &Palette, d: &Arc<Diff>, uni: bool) {
        let n = self.lay().disp.len();
        let mut sa = egui::ScrollArea::vertical().id_salt(("tbdiff-rows", uni)).auto_shrink([false; 2]);
        if let Some(y) = self.scroll_to.take() {
            sa = sa.vertical_scroll_offset(y.max(0.0));
        }
        let font = FontId::monospace(12.5);
        let num_font = FontId::monospace(11.0);
        let digits = d.left.len().max(d.right.len()).max(1).to_string().len() as f32;
        let gw = digits * 7.0 + 14.0;
        let mut fold_click: Option<u32> = None;
        let mut max_w = 0.0f32;
        let cur_block = self.cur.and_then(|c| if uni { d.ublocks.get(c).cloned() } else { d.blocks.get(c).cloned() });
        let ready = self.ready();
        // The bar under the rows, only when some line is wider than its column. All lines count, not
        // just the ones in view, so scrolling up or down never moves the text sideways.
        let col_w = |w: f32| (if uni { w - 2.0 * gw - 20.0 } else { w / 2.0 - gw - 12.0 }).max(20.0);
        let widest = d.widest as f32 * ui.fonts_mut(|f| f.glyph_width(&font, '0'));
        let bar_h = if widest + 8.0 > col_w(ui.available_width()) { 12.0 } else { 0.0 };
        sa = sa.max_height((ui.available_height() - bar_h).max(ROW_H));
        let hscroll = self.hscroll;
        // The rows the find bar matches.
        self.find.low = if self.find.open { self.find.text.to_lowercase() } else { String::new() };
        let hits = if self.find.open { std::mem::take(&mut self.find.hits) } else { Vec::new() };
        let hit = self.find.at.and_then(|k| hits.get(k).copied());
        // A click on a changed row makes its change the current one; the right-click menu copies
        // a line, or copies that change over / as a patch.
        let mut pick: Option<usize> = None;
        let mut act: Option<(usize, RowAct)> = None;
        let out = sa.show_rows(ui, ROW_H, n, |ui, range| {
            let w = ui.available_width();
            for di in range {
                let item = self.lay().disp[di];
                match item {
                    Disp::Fold(s, e) => {
                        let (r, resp) = ui.allocate_exact_size(Vec2::new(w, ROW_H), Sense::click());
                        let hov = resp.hovered();
                        ui.painter().rect_filled(r, 0.0, if hov { p.bg3 } else { p.bg2 });
                        let msg = tf(format!("⋯ {} dòng giống nhau, bấm để hiện", e - s));
                        ui.painter().text(r.center(), egui::Align2::CENTER_CENTER, msg, FontId::proportional(11.5), if hov { p.fg } else { p.fg3 });
                        if resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                            fold_click = Some(s);
                        }
                    }
                    Disp::Item(i) => {
                        let (r, resp) = ui.allocate_exact_size(Vec2::new(w, ROW_H), Sense::click());
                        if !ui.is_rect_visible(r) {
                            continue;
                        }
                        let blk = engine::block_at(if uni { &d.ublocks } else { &d.blocks }, i);
                        let resp = if blk.is_some() { resp.on_hover_cursor(egui::CursorIcon::PointingHand) } else { resp };
                        if let Some(b) = blk.filter(|_| resp.clicked() || resp.secondary_clicked()) {
                            pick = Some(b);
                        }
                        let (lt, rt) = if uni {
                            let u = d.ulines[i as usize];
                            let line = if u.sign == b'+' { u.r.map(|x| &d.right[x as usize]) } else { u.l.map(|x| &d.left[x as usize]) };
                            (line, None)
                        } else {
                            let row = d.rows[i as usize];
                            (row.l.map(|x| &d.left[x as usize]), row.r.map(|x| &d.right[x as usize]))
                        };
                        resp.context_menu(|ui| {
                            let (l_label, r_label) = if uni { (t("Sao chép dòng"), "") } else { (t("Sao chép dòng bên trái"), t("Sao chép dòng bên phải")) };
                            for (line, label) in [(lt, l_label), (rt, r_label)] {
                                if let Some(text) = line {
                                    if ui.button(label).clicked() {
                                        ui.ctx().copy_text(readable(&text).into_owned());
                                        ui.close();
                                    }
                                }
                            }
                            let Some(b) = blk else { return };
                            ui.separator();
                            for (a, label) in [(RowAct::IntoLeft, t("Sao chép thay đổi này sang trái (Alt+←)")), (RowAct::IntoRight, t("Sao chép thay đổi này sang phải (Alt+→)")), (RowAct::Patch, t("Sao chép patch chỉ của thay đổi đang chọn"))] {
                                let r = ui.add_enabled(ready, egui::Button::new(label)).on_disabled_hover_text(t("Đang so sánh lại, chờ một chút"));
                                if r.clicked() {
                                    act = Some((b, a));
                                    ui.close();
                                }
                            }
                        });
                        let w_line = if uni { self.paint_uline(ui, p, d, i, r, gw, &font, &num_font, hscroll) } else { self.paint_row(ui, p, d, i, r, gw, &font, &num_font, hscroll) };
                        max_w = max_w.max(w_line);
                        // The text itself is marked in every row; the row shown now has a frame.
                        if hit == Some(i) {
                            ui.painter().rect_stroke(r, 0.0, Stroke::new(1.5, AMBER), egui::StrokeKind::Inside);
                        }
                        if cur_block.as_ref().is_some_and(|b| b.contains(&i)) {
                            ui.painter().rect_filled(Rect::from_min_size(r.min, Vec2::new(3.0, r.height())), 0.0, p.accent);
                        }
                    }
                }
            }
        });
        if self.find.open {
            self.find.hits = hits;
        }
        if !uni {
            // The line between the sides goes on below the last row of a short text.
            let r = out.inner_rect;
            let y = r.top() + n as f32 * ROW_H - out.state.clamped_offset().y;
            if y < r.bottom() {
                ui.painter().vline(r.left() + (r.width() / 2.0).floor() + 0.5, y..=r.bottom(), Stroke::new(1.0, p.border));
            }
        }
        self.off = out.state.clamped_offset().y;
        self.view_h = out.inner_rect.height();
        // Horizontal scroll (Shift + wheel, touchpad) shared by both sides.
        let text_w = col_w(out.inner_rect.width());
        self.max_w = max_w.max(widest);
        if ui.rect_contains_pointer(out.inner_rect) {
            let dx = ui.input(|i| i.smooth_scroll_delta.x);
            if dx != 0.0 {
                self.hscroll -= dx;
            }
        }
        let far = (self.max_w - text_w + 24.0).max(0.0);
        if bar_h > 0.0 {
            let r = Rect::from_min_size(egui::pos2(out.inner_rect.left(), out.inner_rect.bottom()), Vec2::new(out.inner_rect.width(), bar_h));
            ui.painter().rect_filled(r, 0.0, p.bg2);
            let track = r.shrink2(Vec2::new(4.0, 3.0));
            let knob = (track.width() * text_w / (text_w + far)).clamp(30.0_f32.min(track.width()), track.width());
            let free = (track.width() - knob).max(1.0);
            let resp = ui.interact(r, ui.scope_id().with("tbdiff-hbar"), Sense::click_and_drag());
            if resp.dragged() {
                self.hscroll += resp.drag_delta().x / free * far;
            } else if let Some(pos) = resp.interact_pointer_pos().filter(|_| resp.clicked()) {
                self.hscroll = (pos.x - track.left() - knob / 2.0) / free * far;
            }
            self.hscroll = self.hscroll.clamp(0.0, far);
            let x = track.left() + if far > 0.0 { self.hscroll / far * free } else { 0.0 };
            let c = p.fg3.gamma_multiply(if resp.hovered() || resp.dragged() { 0.9 } else { 0.55 });
            ui.painter().rect_filled(Rect::from_min_size(egui::pos2(x, track.top()), Vec2::new(knob, track.height())), 3.0, c);
        }
        self.hscroll = self.hscroll.clamp(0.0, far);
        if self.max_w <= text_w {
            self.hscroll = 0.0;
        }
        if let Some(b) = pick {
            self.cur = Some(b);
        }
        if let Some((b, a)) = act {
            self.cur = Some(b);
            let ctx = ui.ctx().clone();
            match a {
                RowAct::IntoLeft => self.apply_change(&ctx, true),
                RowAct::IntoRight => self.apply_change(&ctx, false),
                RowAct::Patch => {
                    if let Some(s) = self.patch_one() {
                        ctx.copy_text(readable(&s).into_owned());
                        kit::toast(&ctx, kit::Kind::Ok, t("Đã sao chép patch của thay đổi này"));
                    }
                }
            }
        }
        if let Some(s) = fold_click {
            if uni { self.uni_lay.expanded.insert(s) } else { self.side_lay.expanded.insert(s) };
            self.relayout();
        }
    }

    /// The word / character ranges of a changed row (cached while on screen).
    fn intra_of(&mut self, d: &Diff, row: u32) -> (Vec<Range<usize>>, Vec<Range<usize>>) {
        if let Some(v) = self.intra.get(&row) {
            return v.clone();
        }
        let r = d.rows[row as usize];
        let v = match (r.kind, r.l, r.r) {
            (Kind::Mod, Some(l), Some(x)) => engine::intra(&d.left[l as usize], &d.right[x as usize], self.gran.chars(d, row), d.opts),
            _ => (Vec::new(), Vec::new()),
        };
        if self.intra.len() > 4000 {
            self.intra.clear();
        }
        self.intra.insert(row, v.clone());
        v
    }

    /// Paints one half (gutter + text) of a row; returns the text width.
    #[allow(clippy::too_many_arguments)]
    fn paint_text(ui: &egui::Ui, p: &Palette, r: Rect, num: Option<u32>, text: &str, spans: &[Range<usize>], bg: Option<(Color32, Color32)>, gw: f32, font: &FontId, num_font: &FontId, hscroll: f32, ws_col: Option<Color32>, needle: &str) -> f32 {
        let painter = ui.painter();
        if let Some((line_bg, _)) = bg {
            painter.rect_filled(r, 0.0, line_bg);
        }
        let g = Rect::from_min_size(r.min, Vec2::new(gw, r.height()));
        if let Some(n) = num {
            painter.text(egui::pos2(g.right() - 6.0, g.center().y), egui::Align2::RIGHT_CENTER, (n + 1).to_string(), num_font.clone(), p.fg3);
        }
        let tr = Rect::from_min_max(egui::pos2(g.right() + 4.0, r.top()), r.max);
        let hl = bg.map_or(Color32::TRANSPARENT, |b| b.1);
        let galley = painter.layout_job(line_job(text, if bg.is_some() { spans } else { &[] }, &engine::find_in(engine::shown(text), needle), font, p.fg, hl, ws_col));
        let w = galley.size().x;
        let pos = egui::pos2(tr.left() + 4.0 - hscroll, tr.center().y - galley.size().y / 2.0);
        painter.with_clip_rect(tr.intersect(painter.clip_rect())).galley(pos, galley, p.fg);
        w
    }

    #[allow(clippy::too_many_arguments)]
    fn paint_row(&mut self, ui: &egui::Ui, p: &Palette, d: &Diff, i: u32, r: Rect, gw: f32, font: &FontId, num_font: &FontId, hscroll: f32) -> f32 {
        let row = d.rows[i as usize];
        let half = (r.width() / 2.0).floor();
        let lr = Rect::from_min_size(r.min, Vec2::new(half, r.height()));
        let rr = Rect::from_min_max(egui::pos2(r.left() + half + 1.0, r.top()), r.max);
        let (sl, sr) = if row.kind == Kind::Mod { self.intra_of(d, i) } else { (Vec::new(), Vec::new()) };
        let red = tints(p, RED);
        let green = tints(p, GREEN);
        let (bl, br) = match row.kind {
            Kind::Del => (Some(red), None),
            Kind::Ins => (None, Some(green)),
            Kind::Mod => (Some(red), Some(green)),
            _ => (None, None),
        };
        let mut w = 0.0f32;
        for (rect, line, lines, spans, bg) in [(lr, row.l, &d.left, &sl, bl), (rr, row.r, &d.right, &sr, br)] {
            match line {
                Some(n) => {
                    let text = &lines[n as usize];
                    let faint = row.kind == Kind::Ign;
                    let tw = Self::paint_text(ui, p, rect, Some(n), text, spans, bg, gw, font, num_font, hscroll, self.show_ws.then_some(p.fg3), &self.find.low);
                    if faint {
                        ui.painter().rect_filled(rect, 0.0, p.bg.gamma_multiply(0.35));
                    }
                    w = w.max(tw);
                }
                None => {
                    // The missing side: a quiet hatched filler.
                    ui.painter().rect_filled(rect, 0.0, p.bg2);
                    if row.kind.change() {
                        let c = p.border.gamma_multiply(0.6);
                        let painter = ui.painter().with_clip_rect(rect.intersect(ui.painter().clip_rect()));
                        let mut x = rect.left() - rect.height();
                        while x < rect.right() {
                            painter.line_segment([egui::pos2(x, rect.bottom()), egui::pos2(x + rect.height(), rect.top())], Stroke::new(1.0, c));
                            x += 8.0;
                        }
                    }
                }
            }
        }
        ui.painter().vline(r.left() + half + 0.5, r.y_range(), Stroke::new(1.0, p.border));
        w
    }

    #[allow(clippy::too_many_arguments)]
    fn paint_uline(&mut self, ui: &egui::Ui, p: &Palette, d: &Diff, i: u32, r: Rect, gw: f32, font: &FontId, num_font: &FontId, hscroll: f32) -> f32 {
        let u = d.ulines[i as usize];
        let (ref_spans, text) = match u.sign {
            b'+' => {
                let s = if u.change { self.intra_of(d, u.row).1 } else { Vec::new() };
                (s, &d.right[u.r.unwrap_or(0) as usize])
            }
            _ => {
                let s = if u.change && u.sign == b'-' { self.intra_of(d, u.row).0 } else { Vec::new() };
                (s, &d.left[u.l.unwrap_or(0) as usize])
            }
        };
        let bg = match (u.sign, u.change) {
            (b'-', true) => Some(tints(p, RED)),
            (b'+', true) => Some(tints(p, GREEN)),
            _ => None,
        };
        if let Some((line_bg, _)) = bg {
            ui.painter().rect_filled(r, 0.0, line_bg);
        }
        // Old and new line numbers, then the sign.
        let g1 = Rect::from_min_size(r.min, Vec2::new(gw, r.height()));
        if let Some(n) = u.l {
            ui.painter().text(egui::pos2(g1.right() - 6.0, g1.center().y), egui::Align2::RIGHT_CENTER, (n + 1).to_string(), num_font.clone(), p.fg3);
        }
        let g2 = g1.translate(Vec2::new(gw, 0.0));
        if let Some(n) = u.r {
            ui.painter().text(egui::pos2(g2.right() - 6.0, g2.center().y), egui::Align2::RIGHT_CENTER, (n + 1).to_string(), num_font.clone(), p.fg3);
        }
        let sign_c = match (u.sign, u.change) {
            (b'-', true) => crate::theme::readable(RED, p.bg, p.fg, 3.0),
            (b'+', true) => crate::theme::readable(GREEN, p.bg, p.fg, 3.0),
            _ => p.fg3,
        };
        ui.painter().text(egui::pos2(g2.right() + 8.0, r.center().y), egui::Align2::CENTER_CENTER, if u.sign == b'-' { "−".to_string() } else { (u.sign as char).to_string() }, font.clone(), sign_c);
        let tr = Rect::from_min_max(egui::pos2(g2.right() + 10.0, r.top()), r.max);
        let tw = Self::paint_text(ui, p, tr, None, text, &ref_spans, bg.map(|b| (Color32::TRANSPARENT, b.1)), 6.0, font, num_font, hscroll, self.show_ws.then_some(p.fg3), &self.find.low);
        if !u.change && u.sign != b' ' {
            ui.painter().rect_filled(r, 0.0, p.bg.gamma_multiply(0.35));
        }
        tw
    }

    fn minimap(&mut self, ui: &mut egui::Ui, p: &Palette, mm: Rect) {
        let resp = ui.interact(mm, ui.scope_id().with("tbdiff-minimap"), Sense::click_and_drag());
        let painter = ui.painter();
        painter.rect_filled(mm, 4.0, p.bg2);
        let lay = self.lay();
        let n = lay.disp.len().max(1) as f32;
        // A text shorter than the view: each mark level with its row, not stretched down the bar.
        let h = mm.height().min(n * ROW_H);
        let mut last: Option<(i32, u8)> = None;
        for &(i, c) in &lay.marks {
            let y = mm.top() + i as f32 / n * h;
            let key = (y as i32, c);
            if last == Some(key) {
                continue;
            }
            last = Some(key);
            let col = match c {
                1 => RED,
                2 => GREEN,
                _ => AMBER,
            };
            painter.rect_filled(Rect::from_min_size(egui::pos2(mm.left() + 2.0, y), Vec2::new(mm.width() - 4.0, (h / n).max(2.0))), 1.0, col);
        }
        if let Some(c) = self.cur.and_then(|c| lay.starts.get(c)) {
            let y = mm.top() + *c as f32 / n * h;
            painter.hline(mm.x_range(), y, Stroke::new(2.0, p.accent));
        }
        let content = n * ROW_H;
        if content > self.view_h {
            let y0 = mm.top() + self.off / content * h;
            let vh = (self.view_h / content * h).max(6.0);
            let vr = Rect::from_min_size(egui::pos2(mm.left(), y0), Vec2::new(mm.width(), vh));
            painter.rect(vr, 3.0, p.fg.gamma_multiply(0.08), Stroke::new(1.0, p.fg3.gamma_multiply(0.6)), egui::StrokeKind::Inside);
        }
        let resp = resp.on_hover_text(t("Bản đồ thay đổi: bấm hoặc kéo để cuộn"));
        if resp.clicked() || resp.dragged() {
            if let Some(pos) = resp.interact_pointer_pos() {
                let frac = ((pos.y - mm.top()) / h).clamp(0.0, 1.0);
                self.scroll_to = Some((frac * content - self.view_h / 2.0).max(0.0));
                ui.ctx().request_repaint();
            }
        }
    }
}

// =============================================================================================

#[cfg(test)]
mod tests {
    use super::engine::*;
    use super::{build_layout, clipboard_side, Disp, Gran, Saved};
    use super::engine;
    use std::collections::HashSet;

    fn lcs_len(a: &[u32], b: &[u32]) -> usize {
        let (n, m) = (a.len(), b.len());
        let mut t = vec![0usize; (n + 1) * (m + 1)];
        for i in (0..n).rev() {
            for j in (0..m).rev() {
                t[i * (m + 1) + j] = if a[i] == b[j] { t[(i + 1) * (m + 1) + j + 1] + 1 } else { t[(i + 1) * (m + 1) + j].max(t[i * (m + 1) + j + 1]) };
            }
        }
        t[0]
    }

    fn check_pairs(a: &[u32], b: &[u32], pairs: &[(usize, usize)]) {
        for w in pairs.windows(2) {
            assert!(w[0].0 < w[1].0 && w[0].1 < w[1].1, "pairs must increase: {pairs:?}");
        }
        for &(x, y) in pairs {
            assert_eq!(a[x], b[y]);
        }
    }

    fn ids(s: &str) -> Vec<u32> {
        s.bytes().map(|c| c as u32).collect()
    }

    fn d(a: &str, b: &str) -> Diff {
        diff_texts(a, b, Opts::default())
    }

    fn kinds(d: &Diff) -> String {
        d.rows.iter().map(|r| match r.kind {
            Kind::Same => '=',
            Kind::Ign => '~',
            Kind::Del => '-',
            Kind::Ins => '+',
            Kind::Mod => '*',
        }).collect()
    }

    #[test]
    fn myers_classic_abcabba() {
        let (a, b) = (ids("ABCABBA"), ids("CBABAC"));
        let p = myers(&a, &b);
        check_pairs(&a, &b, &p);
        assert_eq!(p.len(), 4); // edit distance 5
    }

    #[test]
    fn myers_is_optimal_on_random_inputs() {
        let mut seed = 0x2545_f491_4f6c_dd1du64;
        let mut rnd = |k: u64| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed % k
        };
        for _ in 0..600 {
            let n = rnd(30) as usize;
            let m = rnd(30) as usize;
            let alpha = 1 + rnd(5);
            let a: Vec<u32> = (0..n).map(|_| rnd(alpha) as u32).collect();
            let b: Vec<u32> = (0..m).map(|_| rnd(alpha) as u32).collect();
            let p = myers(&a, &b);
            check_pairs(&a, &b, &p);
            assert_eq!(p.len(), lcs_len(&a, &b), "a={a:?} b={b:?}");
            let q = match_seq(&a, &b);
            check_pairs(&a, &b, &q);
            assert_eq!(q.len(), lcs_len(&a, &b), "match_seq a={a:?} b={b:?}");
        }
    }

    #[test]
    fn edge_cases() {
        assert!(myers(&[], &[]).is_empty());
        assert!(myers(&[1, 2], &[]).is_empty());
        assert!(myers(&[], &[1]).is_empty());
        assert_eq!(myers(&[1, 2, 3], &[1, 2, 3]).len(), 3);
        assert!(myers(&[1, 2, 3], &[4, 5]).is_empty());
        let x = d("", "");
        assert!(x.rows.is_empty() && x.blocks.is_empty());
        let x = d("", "a\nb\n");
        assert_eq!(kinds(&x), "++");
        assert_eq!((x.added, x.removed), (2, 0));
        let x = d("a\nb\n", "");
        assert_eq!(kinds(&x), "--");
    }

    #[test]
    fn line_rows_pair_changes() {
        let x = d("a\nb\nc\nd\n", "a\nB\nc\nd\ne\n");
        assert_eq!(kinds(&x), "=*==+");
        assert_eq!(x.blocks, vec![1..2, 4..5]);
        assert_eq!((x.added, x.removed), (2, 1));
        // Two removed lines and one added line in one block.
        let x = d("1\nx\ny\n2\n", "1\nz\n2\n");
        assert_eq!(kinds(&x), "=*-=");
        assert_eq!(x.blocks.len(), 1);
    }

    #[test]
    fn crlf_and_bom_are_line_endings_only() {
        let x = d("\u{feff}a\r\nb\r\n", "a\nb\n");
        assert!(x.blocks.is_empty());
        let (l, nl) = split_lines("a\nb");
        assert_eq!(l, vec!["a", "b"]);
        assert!(!nl);
        assert_eq!(split_lines("\n").0, vec![""]);
    }

    #[test]
    fn option_ignore_whitespace() {
        let a = "fn main() {\n    x = 1;\n}\n";
        let b = "fn main(){\n\tx  =  1;\n}\n";
        assert_eq!(d(a, b).blocks.len(), 1);
        let x = diff_texts(a, b, Opts { ws: true, ..Default::default() });
        assert!(x.blocks.is_empty());
        assert_eq!(kinds(&x), "===");
    }

    #[test]
    fn option_ignore_case() {
        let x = diff_texts("Hello\nWORLD\n", "hello\nworld\n", Opts { case: true, ..Default::default() });
        assert!(x.blocks.is_empty());
        let x = diff_texts("Hello\nWORLD\n", "hello\nworld\n", Opts::default());
        assert_eq!(kinds(&x), "**");
    }

    #[test]
    fn option_ignore_blank_lines() {
        let a = "a\n\nb\nc\n";
        let b = "a\nb\n\n\nc\n";
        assert!(!d(a, b).blocks.is_empty());
        let x = diff_texts(a, b, Opts { blank: true, ..Default::default() });
        assert!(x.blocks.is_empty(), "{:?}", x.rows);
        assert_eq!(kinds(&x), "=~=~~=");
        assert_eq!((x.added, x.removed), (0, 0));
        // A real change next to blank lines is still found, and blanks never pair with it.
        let x = diff_texts("a\n\nb\n", "a\nB\n\n", Opts { blank: true, ..Default::default() });
        assert_eq!(x.blocks.len(), 1);
        assert_eq!(x.rows.iter().filter(|r| r.kind == Kind::Mod).count(), 1);
    }

    #[test]
    fn unified_patch_format() {
        let a = "1\n2\n3\n4\n5\n6\n7\n8\n9\n10\n11\n12\n13\n14\n15\n";
        let b = "1\n2\n3\n4\nfive\n6\n7\n8\n9\n10\n11\n12\n13\n14\n15\n16\n";
        let x = d(a, b);
        let patch = unified(&x, "a/f.txt", "b/f.txt", 3);
        let want = "--- a/f.txt\n+++ b/f.txt\n@@ -2,7 +2,7 @@\n 2\n 3\n 4\n-5\n+five\n 6\n 7\n 8\n@@ -13,3 +13,4 @@\n 13\n 14\n 15\n+16\n";
        assert_eq!(patch, want);
        // Changes close together share a hunk.
        let x = d("a\nb\nc\nd\ne\n", "A\nb\nc\nd\nE\n");
        let patch = unified(&x, "a", "b", 3);
        assert_eq!(patch.matches("@@ -").count(), 1);
        assert!(patch.contains("@@ -1,5 +1,5 @@\n-a\n+A\n b\n c\n d\n-e\n+E\n"));
        // Nothing changed: no patch.
        assert_eq!(unified(&d("x\n", "x\n"), "a", "b", 3), "");
    }

    #[test]
    fn unified_patch_empty_side_and_no_newline() {
        let x = d("", "a\nb\n");
        assert_eq!(unified(&x, "a", "b", 3), "--- a\n+++ b\n@@ -0,0 +1,2 @@\n+a\n+b\n");
        let x = d("a\nb", "a\nc");
        assert_eq!(unified(&x, "a", "b", 3), "--- a\n+++ b\n@@ -1,2 +1,2 @@\n a\n-b\n\\ No newline at end of file\n+c\n\\ No newline at end of file\n");
        let x = d("only\n", "");
        assert_eq!(unified(&x, "a", "b", 3), "--- a\n+++ b\n@@ -1 +0,0 @@\n-only\n");
    }

    #[test]
    fn one_change_patch_keeps_other_changes_as_left_text() {
        // Two changes two lines apart: the second one's patch leaves the first as it was.
        let x = d("a\nb\nc\nd\ne\n", "A\nb\nc\nd\nE\n");
        assert_eq!(x.ublocks.len(), 2);
        let p = unified_one(&x, "a", "b", 3, x.ublocks[1].clone());
        assert_eq!(p, "--- a\n+++ b\n@@ -2,4 +2,4 @@\n b\n c\n d\n-e\n+E\n");
        let p = unified_one(&x, "a", "b", 3, x.ublocks[0].clone());
        assert_eq!(p, "--- a\n+++ b\n@@ -1,4 +1,4 @@\n-a\n+A\n b\n c\n d\n");
        // A pure insertion at the end, no newline on the right.
        let x = d("k\n", "k\nnew");
        let p = unified_one(&x, "a", "b", 3, x.ublocks[0].clone());
        assert_eq!(p, "--- a\n+++ b\n@@ -1 +1,2 @@\n k\n+new\n\\ No newline at end of file\n");
        // An insertion into an empty text; a bad range gives nothing.
        let x = d("", "z\n");
        assert_eq!(unified_one(&x, "a", "b", 3, x.ublocks[0].clone()), "--- a\n+++ b\n@@ -0,0 +1 @@\n+z\n");
        assert_eq!(unified_one(&x, "a", "b", 3, 5..9), "");
        // With no other change nearby it equals the whole patch.
        let x = d("1\n2\n3\n", "1\nX\n3\n");
        assert_eq!(unified_one(&x, "a", "b", 3, x.ublocks[0].clone()), unified(&x, "a", "b", 3));
    }

    #[test]
    fn unified_lines_order_removed_before_added() {
        let x = d("k\nx\ny\nk2\n", "k\nX\nY\nk2\n");
        let signs: String = x.ulines.iter().map(|u| u.sign as char).collect();
        assert_eq!(signs, " --++ ");
        assert_eq!(x.ublocks.len(), x.blocks.len());
    }

    #[test]
    fn word_level_highlights() {
        let a = "the quick brown fox";
        let b = "the quick red fox";
        let (l, r) = intra(a, b, false, Opts::default());
        assert_eq!(l.iter().map(|x| &a[x.clone()]).collect::<Vec<_>>(), vec!["brown"]);
        assert_eq!(r.iter().map(|x| &b[x.clone()]).collect::<Vec<_>>(), vec!["red"]);
        // Two neighbouring changed words join into one range.
        let a = "let a = old value;";
        let b = "let a = new thing;";
        let (l, r) = intra(a, b, false, Opts::default());
        assert_eq!(l.iter().map(|x| &a[x.clone()]).collect::<Vec<_>>(), vec!["old value"]);
        assert_eq!(r.iter().map(|x| &b[x.clone()]).collect::<Vec<_>>(), vec!["new thing"]);
    }

    #[test]
    fn char_level_highlights_and_options() {
        let (l, r) = intra("color", "colour", true, Opts::default());
        assert!(l.is_empty());
        assert_eq!(r, vec![4..5]);
        // Case and whitespace options also apply inside a line.
        let (l, r) = intra("Foo  bar baz", "foo bar qux", false, Opts { ws: true, case: true, blank: false });
        assert_eq!(l, vec![9..12]);
        assert_eq!(r, vec![8..11]);
        // Unicode: ranges stay on char boundaries.
        let a = "Tiếng Việt có dấu";
        let b = "Tiếng Viet có dấu";
        let (l, r) = intra(a, b, true, Opts::default());
        assert_eq!(&a[l[0].clone()], "ệ");
        assert_eq!(&b[r[0].clone()], "e");
    }

    #[test]
    fn tokens_split_words_spaces_and_punctuation() {
        let s = "a_b  c,(d)";
        let t: Vec<&str> = tokens(s, false).into_iter().map(|r| &s[r]).collect();
        assert_eq!(t, vec!["a_b", "  ", "c", ",", "(", "d", ")"]);
    }

    #[test]
    fn large_inputs_stay_fast_and_correct() {
        let a: String = (0..20_000).map(|i| format!("line {i} some text here\n")).collect();
        let mut b_lines: Vec<String> = (0..20_000).map(|i| format!("line {i} some text here")).collect();
        for k in (0..20_000).step_by(997) {
            b_lines[k] = format!("changed {k}");
        }
        b_lines.insert(5000, "inserted".into());
        let b = b_lines.join("\n") + "\n";
        let t0 = std::time::Instant::now();
        let x = d(&a, &b);
        assert!(t0.elapsed().as_secs_f32() < 5.0);
        assert_eq!(x.blocks.len(), 22);
        assert_eq!(x.added, 22);
        assert_eq!(x.removed, 21);
        // Completely different files are handled by dropping unique lines.
        let c: String = (0..20_000).map(|i| format!("other {i}\n")).collect();
        let x = d(&a, &c);
        assert_eq!(x.blocks.len(), 1);
        assert_eq!((x.added, x.removed), (20_000, 20_000));
        // Shuffled shared lines (the expensive case): bounded, still a valid matching that
        // keeps many lines.
        let a: Vec<u32> = (0..20_000).map(|i| i % 500).collect();
        let b: Vec<u32> = (0..20_000).map(|i| (i * 7919) % 500).collect();
        let t0 = std::time::Instant::now();
        let p = match_seq(&a, &b);
        assert!(t0.elapsed().as_secs_f32() < 10.0);
        check_pairs(&a, &b, &p);
        assert!(p.len() > 1000, "only {} matched", p.len());
    }

    #[test]
    fn layout_folds_long_unchanged_runs() {
        let change = |i: usize| (i == 10).then_some(3u8);
        let lay = build_layout(30, change, true, HashSet::new());
        assert_eq!(lay.disp[0], Disp::Fold(0, 7));
        assert_eq!(lay.disp[1], Disp::Item(7));
        assert_eq!(*lay.disp.last().unwrap(), Disp::Fold(14, 30));
        assert_eq!(lay.starts, vec![4]);
        assert_eq!(lay.marks, vec![(4, 3)]);
        let lay = build_layout(30, change, true, [0u32].into_iter().collect());
        assert_eq!(lay.disp[0], Disp::Item(0));
        let lay = build_layout(30, change, false, HashSet::new());
        assert_eq!(lay.disp.len(), 30);
        assert_eq!(lay.starts, vec![10]);
    }

    #[test]
    fn auto_highlight_uses_chars_for_single_changed_lines_only() {
        // Row 1 is a lone changed line; rows 3-4 are a two-line change.
        let x = d("a\nfoo bar\nb\nc1\nc2\nz\n", "a\nfoo baz\nb\nC1\nC2\nz\n");
        assert_eq!(kinds(&x), "=*=**=");
        assert!(engine::single_line_change(&x, 1));
        assert!(!engine::single_line_change(&x, 0), "unchanged row");
        assert!(!engine::single_line_change(&x, 3) && !engine::single_line_change(&x, 4), "part of a longer change");
        assert!(!engine::single_line_change(&x, 99));
        // A lone added line is not a changed pair.
        let y = d("a\n", "a\nb\n");
        assert!(!engine::single_line_change(&y, 1));
        assert!(Gran::Auto.chars(&x, 1) && !Gran::Auto.chars(&x, 3));
        assert!(Gran::Char.chars(&x, 3) && !Gran::Word.chars(&x, 1));
    }

    #[test]
    fn saved_settings_read_old_files() {
        let old: Saved = serde_json::from_str(r#"{"view":"Side","chars":true}"#).unwrap();
        assert_eq!(old.gran, None);
        assert!(old.chars);
        let new: Saved = serde_json::from_str(r#"{"gran":"auto"}"#).unwrap();
        assert_eq!(new.gran, Some(Gran::Auto));
        assert_eq!(Gran::default(), Gran::Auto);
    }

    #[test]
    fn copying_one_change_to_either_side() {
        let a = "a\nb\nc\nd\ne\n";
        let b = "A\nb\nc\nd\nE\nf\n";
        let x = d(a, b);
        assert_eq!(x.blocks.len(), 2);
        // The second change (e → E, + f) copied into the left; the first stays.
        let left = take_block(&x, x.blocks[1].clone(), true);
        assert_eq!(join_lines(&left, true, false), "a\nb\nc\nd\nE\nf\n");
        // The first change copied into the right; the right keeps its second change.
        let right = take_block(&x, x.blocks[0].clone(), false);
        assert_eq!(join_lines(&right, true, false), "a\nb\nc\nd\nE\nf\n");
        // Copying every change makes the two sides equal.
        let mut l = a.to_string();
        loop {
            let y = d(&l, b);
            let Some(blk) = y.blocks.first().cloned() else { break };
            l = join_lines(&take_block(&y, blk, true), true, false);
        }
        assert_eq!(l, b);
        // A pure deletion copied into the right removes nothing there and adds the line.
        let x = d("k\ngone\nk2\n", "k\nk2\n");
        assert_eq!(take_block(&x, x.blocks[0].clone(), false), vec!["k", "gone", "k2"]);
        assert_eq!(take_block(&x, x.blocks[0].clone(), true), vec!["k", "k2"]);
        // Line endings and the final newline.
        assert_eq!(join_lines(&["x".into(), "y".into()], false, true), "x\r\ny");
        assert_eq!(join_lines(&[], true, false), "");
    }

    #[test]
    fn a_copied_change_keeps_the_other_line_ends() {
        // One LF line in a CRLF text: only the taken line gets the usual ending.
        let (a, b) = ("a\r\nb\nc\r\nd\r\n", "a\nb\nX\nd\n");
        let x = d(a, b);
        assert_eq!(x.blocks, vec![2..3]);
        assert_eq!(take_block_text(&x, 2..3, true, a, b, true), "a\r\nb\nX\r\nd\r\n");
        assert_eq!(take_block_text(&x, 2..3, false, b, a, true), "a\nb\nc\nd\n");
        // A line added after a last line without an ending; and the ending dropped again.
        let (a, b) = ("k", "k\nnew\n");
        let x = d(a, b);
        assert_eq!(take_block_text(&x, x.blocks[0].clone(), true, a, b, true), "k\nnew\n");
        assert_eq!(take_block_text(&x, x.blocks[0].clone(), false, b, a, false), "k");
        // Everything removed.
        let x = d("x\n", "");
        assert_eq!(take_block_text(&x, 0..1, true, "x\n", "", true), "");
        assert_eq!(take_block_text(&x, 0..1, false, "", "x\r\n", true), "x\r\n");
    }

    #[test]
    fn line_ends_and_widths_are_noted() {
        assert_eq!([eol_of(""), eol_of("a\nb"), eol_of("a\r\nb\r\n"), eol_of("a\r\nb\n")], [Eol::None, Eol::Lf, Eol::Crlf, Eol::Mixed]);
        let x = d("a\r\nb\r\n", "a\nb\n");
        assert!(x.blocks.is_empty() && !x.exact);
        assert!(super::eol_note(&x).is_some());
        let x = d("a\nb\n", "a\nb");
        assert!(x.blocks.is_empty() && !x.exact);
        assert!(super::eol_note(&x).is_some());
        let x = d("\u{feff}a\n\tbc\n", "a\n\tbc\n");
        assert!(x.exact && super::eol_note(&x).is_none());
        assert_eq!(x.widest, 6);
        // Cut on a character boundary: "é" is two bytes.
        assert_eq!(shown(&format!("x{}", "é".repeat(3000))).len(), 3999);
    }

    #[test]
    fn finds_rows_and_where_they_are_shown() {
        let x = d("Alpha\nbeta\nsame\n", "gamma\nBETA alpha\nsame\n");
        assert_eq!(find(&x, "", false), Vec::<u32>::new());
        assert_eq!(find(&x, "SAME", false).len(), 1);
        assert_eq!(find(&x, "beta", true).len(), 2, "the removed and the added line");
        assert!(find(&x, "nothing", true).is_empty());
        let disp = [Disp::Fold(0, 7), Disp::Item(7), Disp::Item(8), Disp::Fold(9, 20)];
        assert_eq!(super::shown_at(&disp, 3), Some(Err(0)));
        assert_eq!(super::shown_at(&disp, 7), Some(Ok(1)));
        assert_eq!(super::shown_at(&disp, 19), Some(Err(9)));
        assert_eq!(super::shown_at(&disp, 20), None);
        assert_eq!(super::shown_at(&[], 0), None);
    }

    #[test]
    fn two_folders_list_what_differs() {
        use super::folders::{compare, Row, What};
        let root = std::env::temp_dir().join(format!("devsuite-tbdiff-{}-{:?}", std::process::id(), std::thread::current().id()));
        let _ = std::fs::remove_dir_all(&root);
        let put = |rel: &str, text: &str| {
            let f = root.join(rel);
            std::fs::create_dir_all(f.parent().unwrap()).unwrap();
            std::fs::write(f, text).unwrap();
        };
        put("a/same.txt", "x\n");
        put("b/same.txt", "x\n");
        put("a/src/size.rs", "one");
        put("b/src/size.rs", "three");
        put("a/src/bytes.rs", "abc");
        put("b/src/bytes.rs", "abd");
        put("a/old.txt", "");
        put("b/Tiếng Việt/mới.txt", "é");
        put("a/.git/config", "1");
        put("b/node_modules/x/index.js", "1");
        let rep = compare(&root.join("a"), &root.join("b"), &|| false);
        let row = |rel: &str, what| Row { rel: rel.into(), what };
        assert_eq!(rep.rows, [row("old.txt", What::OnlyLeft), row("src/bytes.rs", What::Changed), row("src/size.rs", What::Changed), row("Tiếng Việt/mới.txt", What::OnlyRight)]);
        assert_eq!((rep.same, rep.unread, rep.cut), (1, 0, false));
        let gone = compare(&root.join("a"), &root.join("missing"), &|| false);
        assert_eq!((gone.unread, gone.rows.len()), (1, 4), "a folder that cannot be read is said so");
        assert!(compare(&root.join("a"), &root.join("b"), &|| true).rows.is_empty(), "stopped");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn found_text_is_marked_where_it_stands() {
        assert_eq!(find_in("Total = total(TOTAL)", "total"), vec![0..5, 8..13, 14..19]);
        assert_eq!(find_in("Tổng TIỀN", "tiền"), vec![7..13]);
        // "İ" is two characters in lower case; both belong to the one in the line.
        assert_eq!(find_in("aİb", "b"), vec![3..4]);
        assert_eq!(find_in("aİb", "i"), vec![1..3]);
        assert!(find_in("abc", "").is_empty() && find_in("", "a").is_empty());
        // Found text over changed text: cut where either starts or ends.
        assert_eq!(super::pieces("abcdef", &[1..4], &[3..5]), vec![(0..1, false, false), (1..3, true, false), (3..4, true, true), (4..5, false, true), (5..6, false, false)]);
        assert_eq!(super::pieces("ab", &[], &[]), vec![(0..2, false, false)]);
        assert!(super::pieces("", &[0..3], &[]).is_empty());
        assert_eq!(super::pieces("é", &[1..2], &[]), vec![(0..2, false, false)], "inside a character");
    }

    #[test]
    fn copied_changes_kept_to_step_back_are_bounded() {
        let mut h = Vec::new();
        for k in 0..super::HIST_MAX + 5 {
            super::push_hist(&mut h, k % 2 == 0, super::Side { text: k.to_string(), ..Default::default() });
        }
        assert_eq!(h.len(), super::HIST_MAX);
        assert_eq!(h[0].1.text, "5");
    }

    #[test]
    fn file_bytes_decode_utf8_utf16_and_refuse_binary() {
        use super::{decode_text, Enc};
        assert_eq!(decode_text(b"plain\n"), Some(("plain\n".to_string(), Enc::Utf8)));
        assert_eq!(decode_text("\u{feff}Việt".as_bytes()), Some(("Việt".to_string(), Enc::Utf8Bom)));
        let le: Vec<u8> = [0xff, 0xfe].into_iter().chain("Tiếng\r\n".encode_utf16().flat_map(|u| u.to_le_bytes())).collect();
        assert_eq!(decode_text(&le), Some(("Tiếng\r\n".to_string(), Enc::Utf16)));
        let be: Vec<u8> = [0xfe, 0xff].into_iter().chain("ab".encode_utf16().flat_map(|u| u.to_be_bytes())).collect();
        assert_eq!(decode_text(&be), Some(("ab".to_string(), Enc::Utf16)));
        // PowerShell 5 "> file" without a BOM: UTF-16 LE, mostly ASCII.
        let nobom: Vec<u8> = "Name  Value\r\n----  -----\r\n".encode_utf16().flat_map(|u| u.to_le_bytes()).collect();
        assert_eq!(decode_text(&nobom).map(|x| x.1), Some(Enc::Utf16));
        assert_eq!(decode_text(&[0x7f, 0x45, 0x4c, 0x46, 0x02, 0x01, 0x01, 0x00, 0x00, 0x00]), None, "binary");
        assert_eq!(decode_text(&[b'a', 0xff, b'b']).map(|x| x.1), Some(Enc::Lossy));
    }

    #[test]
    fn files_are_stored_as_they_were() {
        use super::{decode_file, encode_file, Enc};
        let wide = |s: &str, be: bool| -> Vec<u8> { s.encode_utf16().flat_map(|u| if be { u.to_be_bytes() } else { u.to_le_bytes() }).collect() };
        let all: [(Vec<u8>, Enc); 7] = [
            (b"a\r\nb".to_vec(), Enc::Utf8),
            (Vec::new(), Enc::Utf8),
            ("\u{feff}Việt\n".as_bytes().to_vec(), Enc::Utf8Bom),
            (wide("\u{feff}Tiếng 😀\r\n", false), Enc::Utf16),
            (wide("\u{feff}Tiếng 😀\r\n", true), Enc::Utf16),
            (wide("\u{feff}", false), Enc::Utf16),
            (wide("Name  Value\r\n", false), Enc::Utf16),
        ];
        for (bytes, want) in all {
            let (text, enc, w) = decode_file(&bytes).unwrap();
            assert_eq!(enc, want);
            assert_eq!(encode_file(&text, enc, w), bytes);
        }
        // Damaged UTF-16 is never written back: an odd byte at the end, half a character.
        assert_eq!(decode_file(&[0xff, 0xfe, b'a', 0, b'b']).map(|x| x.1), Some(Enc::Lossy));
        assert_eq!(decode_file(&[0xff, 0xfe, 0x00, 0xd8]).map(|x| x.1), Some(Enc::Lossy));
        assert_eq!(decode_file(&[b'a', 0xff]).map(|x| x.1), Some(Enc::Lossy));
    }

    #[test]
    fn unsaved_edits_stay_in_the_undo_steps() {
        let side = |text: &str, file: bool, edited| super::Side { text: text.into(), path: file.then(|| "x.txt".into()), edited, ..Default::default() };
        let mut steps = Vec::new();
        let texts = |s: &[super::Side]| s.iter().map(|s| s.text.clone()).collect::<Vec<_>>();
        super::keep_undo(&mut steps, side("clean", true, false));
        assert_eq!(texts(&steps), ["clean"]);
        super::keep_undo(&mut steps, side("edited", true, true));
        super::keep_undo(&mut steps, side("another file", true, false));
        super::keep_undo(&mut steps, side("", false, false));
        super::keep_undo(&mut steps, side("edited too", true, true));
        assert_eq!(texts(&steps), ["edited", "edited too"]);
        super::keep_undo(&mut steps, side("typed", false, true));
        super::keep_undo(&mut steps, super::Side { past: true, ..side("before a save", true, true) });
        super::keep_undo(&mut steps, side("", true, true));
        assert_eq!(texts(&steps), ["edited", "edited too", "typed", ""], "a file emptied but not saved is kept as well");
        for k in 0..super::HIST_MAX + 5 {
            super::keep_undo(&mut steps, side(&k.to_string(), false, true));
        }
        assert_eq!((steps.len(), texts(&steps)[..3].to_vec()), (super::HIST_MAX + 3, vec!["edited".to_string(), "edited too".into(), "".into()]));
    }

    fn temp(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("devsuite-tbdiff-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn an_edited_crlf_file_gets_no_stray_carriage_return() {
        let dir = temp("crlf");
        let f = dir.join("a.txt");
        std::fs::write(&f, "abc\r\ndef\r\n").unwrap();
        let ctx = eframe::egui::Context::default();
        let mut s = super::State { left: super::Side::open(f.clone()).unwrap(), ..Default::default() };
        assert_eq!((s.left.text.as_str(), &*s.left.raw()), ("abc\ndef\n", "abc\r\ndef\r\n"));
        s.left.text.insert(3, 'X');
        s.left.edited = true;
        s.save_side(&ctx, false, false);
        assert_eq!(std::fs::read(&f).unwrap(), b"abcX\r\ndef\r\n");
        assert!(!s.left.dirty());
        // A carriage return of its own stays where it is.
        std::fs::write(&f, "a\r\r\nb\r\n").unwrap();
        assert_eq!(&*super::Side::open(f).unwrap().raw(), "a\r\r\nb\r\n");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn mixed_line_ends_are_edited_whole() {
        use eframe::egui::{text::{CCursor, CharIndex}, TextBuffer};
        // The cursor after the invisible "\r", where the End key puts it.
        let edit = |text: &str, f: &dyn Fn(&mut super::Lines) -> usize| {
            let mut s = text.to_string();
            let at = f(&mut super::Lines(&mut s));
            (s, at)
        };
        let mixed = "abc\r\ndef\nx";
        assert_eq!(edit(mixed, &|l| 4 + l.insert_text("X", CharIndex(4))), ("abcX\r\ndef\nx".into(), 5));
        assert_eq!(edit(mixed, &|l| l.delete_previous_char(CCursor::new(4)).index.0), ("ab\r\ndef\nx".into(), 2));
        // Backspace at the start of a line, Delete at the end of one (before and after the "\r").
        assert_eq!(edit(mixed, &|l| l.delete_previous_char(CCursor::new(5)).index.0), ("abcdef\nx".into(), 3));
        assert_eq!(edit(mixed, &|l| l.delete_next_char(CCursor::new(3)).index.0), ("abcdef\nx".into(), 3));
        assert_eq!(edit(mixed, &|l| l.delete_next_char(CCursor::new(4)).index.0), ("abcdef\nx".into(), 3));
        // A selection up to the end of the line; one that starts there.
        assert_eq!(edit(mixed, &|l| l.delete_selected_ccursor_range([CCursor::new(1), CCursor::new(4)]).index.0), ("a\r\ndef\nx".into(), 1));
        assert_eq!(edit(mixed, &|l| l.delete_selected_ccursor_range([CCursor::new(4), CCursor::new(6)]).index.0), ("abcef\nx".into(), 3));
        // Empty lines, the start of the text, and lines ending in "\n".
        assert_eq!(edit("a\r\n\r\nb", &|l| l.delete_previous_char(CCursor::new(4)).index.0), ("a\r\nb".into(), 1));
        assert_eq!(edit("\r\nb", &|l| l.delete_previous_char(CCursor::new(1)).index.0), ("\r\nb".into(), 1));
        assert_eq!(edit("é\nb", &|l| l.delete_previous_char(CCursor::new(2)).index.0), ("éb".into(), 1));
    }

    #[test]
    fn saving_both_goes_on_after_the_question() {
        let dir = temp("both");
        let (a, b) = (dir.join("a.txt"), dir.join("b.txt"));
        let ctx = eframe::egui::Context::default();
        for yes in [true, false] {
            std::fs::write(&a, "a").unwrap();
            std::fs::write(&b, "b").unwrap();
            let mut s = super::State { left: super::Side::open(a.clone()).unwrap(), right: super::Side::open(b.clone()).unwrap(), ..Default::default() };
            std::fs::write(&a, "changed elsewhere").unwrap();
            for side in [&mut s.left, &mut s.right] {
                side.text.push_str(" mine");
                side.edited = true;
            }
            s.save_both(&ctx);
            assert_eq!(s.ask, Some(super::Ask::Overwrite(false, true)));
            assert_eq!(std::fs::read_to_string(&b).unwrap(), "b");
            s.answer(&ctx, super::Ask::Overwrite(false, true), yes);
            assert_eq!(s.ask, None);
            assert_eq!(std::fs::read_to_string(&a).unwrap(), if yes { "a mine" } else { "changed elsewhere" });
            assert_eq!(std::fs::read_to_string(&b).unwrap(), "b mine");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn files_that_are_not_utf8_still_differ() {
        use super::{decode_file, give_bytes, readable};
        let text = |b: &[u8]| decode_file(b).unwrap().0;
        let (a, b) = (text(b"c\xe9\n"), text(b"c\xe8\n"));
        let x = d(&a, &b);
        assert!(!x.exact && x.blocks.len() == 1);
        assert_eq!((&*readable(&a), readable(&a).len()), ("c\u{fffd}\n", a.len()));
        assert_eq!(give_bytes(&a), b"c\xe9\n");
        assert_eq!(give_bytes(&text("é \u{fffd}\n".as_bytes())), "é \u{fffd}\n".as_bytes());
        // UTF-16 cut short: nothing in the text shows it.
        let side = |b: &[u8]| {
            let (text, enc, _) = decode_file(b).unwrap();
            super::Side { text, enc, ..Default::default() }
        };
        assert!(side(&[0xff, 0xfe, b'a', 0, b'b']).unsure());
        assert!(!side(b"c\xe9\n").unsure() && !side(b"c\n").unsure());
    }

    #[test]
    fn patches_keep_line_ends_and_the_missing_last_one() {
        const NO: &str = "\\ No newline at end of file\n";
        let body = |p: String| p.split_once("@@\n").unwrap().1.to_string();
        let both = |a: &str, b: &str, want: &str| {
            let x = d(a, b);
            assert_eq!(body(unified(&x, "a", "b", 3)), want);
            assert_eq!(body(unified_one(&x, "a", "b", 3, x.ublocks[0].clone())), want);
        };
        both("a", "a\nb\n", &format!("-a\n{NO}+a\n+b\n"));
        both("a\nb\n", "a", &format!("-a\n-b\n+a\n{NO}"));
        both("a\r\nb\r\n", "a\r\nc\r\n", " a\r\n-b\r\n+c\r\n");
        both("a", "a\r\nb\r\n", &format!("-a\n{NO}+a\r\n+b\r\n"));
        // Only one of the changes: the end of the text is not part of the first.
        let x = d("1\n2\n3\n4", "X\n2\n3\n4\n5\n");
        assert_eq!(body(unified_one(&x, "a", "b", 3, x.ublocks[0].clone())), format!("-1\n+X\n 2\n 3\n 4\n{NO}"));
        // An ignored blank line does not end a hunk while the file goes on.
        let x = diff_texts("b\nb\na\n\nc\n\nb", "e\nc\nd\nb\nc\nb", Opts { blank: true, ..Default::default() });
        assert!(unified(&x, "a", "b", 3).ends_with(&format!("\n c\n-\n b\n{NO}")));
        // The missing line end far from the other change is a hunk of its own.
        let x = d("1\n2\n3\n4\n5\n6\n7\n8\n9", "X\n2\n3\n4\n5\n6\n7\n8\n9\n");
        assert!(unified(&x, "a", "b", 3).ends_with(&format!("@@ -6,4 +6,4 @@\n 6\n 7\n 8\n-9\n{NO}+9\n")));
    }

    #[test]
    fn long_different_lines_are_marked_whole_soon() {
        let mut seed = 7u64;
        let mut line = || -> String {
            (0..2900)
                .map(|_| {
                    seed ^= seed << 13;
                    seed ^= seed >> 7;
                    seed ^= seed << 17;
                    (b'a' + (seed % 26) as u8) as char
                })
                .collect()
        };
        let (a, b) = (line(), line());
        assert_eq!(intra(&a, &b, true, Opts::default()), (vec![0..2900], vec![0..2900]));
        // As long, but nearly the same: still marked where it differs.
        let c = format!("{}#{}", &a[..1000], &a[1001..]);
        assert_eq!(intra(&a, &c, true, Opts::default()), (vec![1000..1001], vec![1000..1001]));
    }

    #[test]
    fn a_text_copied_whole_keeps_its_line_ends() {
        let src = "a\r\nb\nc\r\nd";
        let x = d("", src);
        assert_eq!(take_block_text(&x, 0..4, true, "", src, false), src);
    }

    #[test]
    fn clipboard_fills_the_empty_left_first() {
        assert!(!clipboard_side(true));
        assert!(clipboard_side(false));
    }
    #[test]
    fn word_highlights_drop_coincidental_matches() {
        // Only "." and "(" are shared inside: one change, not confetti around them; the ")" at
        // the end is a real shared edge and stays unmarked.
        let a = "foo.bar(x)";
        let b = "qux.zap(y)";
        let (l, r) = intra(a, b, false, Opts::default());
        assert_eq!(l, vec![0..a.len() - 1], "{l:?}");
        assert_eq!(r, vec![0..b.len() - 1], "{r:?}");
        // A real shared part longer than the changes around it stays unmarked.
        let a = "alpha = compute_total(items, tax);";
        let b = "beta = compute_total(items, fee);";
        let (l, _) = intra(a, b, false, Opts::default());
        assert_eq!(l.iter().map(|x| &a[x.clone()]).collect::<Vec<_>>(), vec!["alpha", "tax"]);
        // By characters too.
        let (l, r) = intra("abcdef", "xbzdyf", true, Opts::default());
        assert_eq!((l, r), (vec![0..5], vec![0..5]), "only the shared last \"f\" stays");
        // The cleanup itself: a 1-char run between two 3-char changes goes, a run at the edge stays.
        assert_eq!(cleanup(&[(0, 0), (2, 2), (4, 4)], &[3, 3, 1, 3, 3], &[3, 3, 1, 3, 3]), vec![(0, 0), (4, 4)]);
        assert_eq!(cleanup(&[], &[1], &[1]), vec![]);
    }

    #[test]
    fn huge_lines_are_marked_whole_without_tokenising_them() {
        let a = "x ".repeat(2_000_000);
        let b = "y ".repeat(2_000_000);
        let t0 = std::time::Instant::now();
        let (l, r) = intra(&a, &b, true, Opts::default());
        assert!(t0.elapsed().as_secs_f32() < 2.0);
        assert_eq!((l, r), (vec![0..a.len()], vec![0..b.len()]));
    }

    #[test]
    fn alike_lines_pair_even_out_of_order() {
        // A line removed, then the next one edited: the edited line pairs with its new form.
        let x = d("keep\nremoved entirely\nlet total = price * qty;\nend\n", "keep\nlet total = price * quantity;\nend\n");
        assert_eq!(kinds(&x), "=-*=");
        assert_eq!(x.rows[2], Row { kind: Kind::Mod, l: Some(2), r: Some(1) });
        // An inserted line before an edited one.
        let x = d("a\nfn main() { run(); }\nz\n", "a\n// new comment here\nfn main() { run(true); }\nz\n");
        assert_eq!(kinds(&x), "=+*=");
        // Nothing alike: pairs stay in order, as before.
        let x = d("1\nx\ny\n2\n", "1\nz\n2\n");
        assert_eq!(kinds(&x), "=*-=");
        assert!(line_similarity("let total = price * qty;", "let total = price * quantity;", Opts::default()) > 0.7);
        assert!(line_similarity("abc", "xyz", Opts::default()) < 0.1);
        assert_eq!(line_similarity("Same", "same", Opts { case: true, ..Default::default() }), 1.0);
        assert_eq!(similar_pairs(&["aaaa".into(), "bbbb".into()], &["bbbx".into()], Opts::default()), vec![(1, 0)]);
    }

    #[test]
    fn similarity_score() {
        assert_eq!(similarity(&d("", "")), 1.0);
        assert_eq!(similarity(&d("a\nb\n", "a\nb\n")), 1.0);
        assert_eq!(similarity(&d("a\nb\n", "c\nd\n")), 0.0);
        assert!((similarity(&d("a\nb\nc\nd\n", "a\nb\nc\nX\n")) - 0.75).abs() < 1e-6);
        // Ignored blank lines do not count.
        let x = diff_texts("a\n\nb\n", "a\nb\n", Opts { blank: true, ..Default::default() });
        assert_eq!(similarity(&x), 1.0);
    }
    #[test]
    fn a_row_finds_its_change() {
        let x = d("a\nb\nc\nd\ne\n", "a\nB\nc\nd\nE\nf\n");
        assert_eq!(x.blocks, vec![1..2, 4..6]);
        assert_eq!(block_at(&x.blocks, 0), None);
        assert_eq!(block_at(&x.blocks, 1), Some(0));
        assert_eq!(block_at(&x.blocks, 3), None);
        assert_eq!(block_at(&x.blocks, 5), Some(1));
        assert_eq!(block_at(&x.blocks, 6), None);
        assert_eq!(block_at(&[], 0), None);
        // The unified view's changes line up one to one with the side-by-side ones.
        assert_eq!(x.ublocks.len(), x.blocks.len());
        for (k, ub) in x.ublocks.iter().enumerate() {
            for i in ub.clone() {
                assert_eq!(block_at(&x.ublocks, i), Some(k));
            }
        }
    }

    #[test]
    fn toolbar_labels_go_one_by_one_until_the_group_fits() {
        let ex = [100.0, 60.0, 90.0];
        assert_eq!(super::labels_to_drop(400.0, 150.0, &ex), 0);
        assert_eq!(super::labels_to_drop(399.0, 150.0, &ex), 1);
        assert_eq!(super::labels_to_drop(250.0, 150.0, &ex), 2);
        assert_eq!(super::labels_to_drop(150.0, 150.0, &ex), 3);
        assert_eq!(super::labels_to_drop(10.0, 150.0, &ex), 3);
    }

    #[test]
    fn compared_pairs_are_kept_once_newest_first() {
        let mut v = Vec::new();
        super::push_pair(&mut v, "C:\\a\\x.yml", "C:\\b\\x.yml");
        super::push_pair(&mut v, "C:\\a\\1.txt", "C:\\a\\2.txt");
        super::push_pair(&mut v, "c:\\b\\X.yml", "C:\\a\\x.yml");
        super::push_pair(&mut v, "C:\\a\\1.txt", "c:\\a\\1.TXT");
        assert_eq!(v.len(), 2, "either order is the same pair; a file with itself is none");
        assert_eq!(v[0].0, "c:\\b\\X.yml");
        for i in 0..20 {
            super::push_pair(&mut v, "a", &format!("b{i}"));
        }
        assert_eq!((v.len(), v[0].1.as_str()), (super::MAX_PAIRS, "b19"));
        #[cfg(windows)]
        {
            assert_eq!(super::pair_names("C:\\a\\1.txt", "C:\\a\\2.txt"), ("1.txt".to_string(), "2.txt".to_string()));
            assert_eq!(super::pair_names("C:\\a\\x.yml", "C:\\b\\x.yml"), ("a\\x.yml".to_string(), "b\\x.yml".to_string()));
        }
        let old: Saved = serde_json::from_str(r#"{"fold":true}"#).unwrap();
        assert!(old.pairs.is_empty());
    }

    #[test]
    fn whitespace_is_made_visible_in_runs() {
        let v = super::ws_runs("a b\t\tc \u{a0}");
        let v: Vec<(bool, &str)> = v.iter().map(|(w, s)| (*w, s.as_str())).collect();
        assert_eq!(v, vec![(false, "a"), (true, "·"), (false, "b"), (true, "→   →   "), (false, "c"), (true, "·␣")]);
        assert!(super::ws_runs("").is_empty());
        let old: Saved = serde_json::from_str(r#"{"fold":true}"#).unwrap();
        assert!(!old.show_ws);
    }
}
