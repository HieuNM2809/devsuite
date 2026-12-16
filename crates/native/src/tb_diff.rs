//! Toolbox page "So sánh văn bản": two texts side by side or as one unified list, with word,
//! character or automatic (characters for a lone changed line) highlights inside changed lines, clipboard paste into the empty side, options to ignore whitespace / case / blank lines,
//! next / previous change, copying the current change to the left or right (Alt+← / Alt+→) and
//! saving an edited file back, UTF-8 and UTF-16 files, a minimap and a patch (unified diff) to
//! copy or save.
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
        diff_lines(left, left_nl, right, right_nl, o)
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
        Diff { left, right, left_nl, right_nl, rows, ulines, blocks, ublocks, added, removed, opts: o }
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
        let d_max = (a.len() + b.len()).div_ceil(2) + 1;
        let mut vf = V::new(d_max);
        let mut vb = V::new(d_max);
        let mut out = Vec::new();
        let mut work = WORK;
        conquer(a, 0..a.len(), b, 0..b.len(), &mut vf, &mut vb, &mut work, &mut out);
        out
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
        let pairs = myers(&ka, &kb);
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

    /// The patch (unified diff, `ctx` lines of context). Empty when nothing changed. Context
    /// lines carry the left text; ignored blank lines on one side are written as real `-` / `+`
    /// lines so the patch still applies, but they never start a hunk.
    pub fn unified(d: &Diff, a_name: &str, b_name: &str, ctx: usize) -> String {
        let u = &d.ulines;
        let mut groups: Vec<(usize, usize)> = Vec::new();
        for c in (0..u.len()).filter(|&k| u[k].change) {
            if let Some(g) = groups.last_mut() {
                if c - g.1 - 1 <= 2 * ctx {
                    g.1 = c;
                    continue;
                }
            }
            groups.push((c, c));
        }
        if groups.is_empty() {
            return String::new();
        }
        let mut ob = vec![0usize; u.len() + 1];
        let mut nb = vec![0usize; u.len() + 1];
        for (k, l) in u.iter().enumerate() {
            ob[k + 1] = ob[k] + (l.sign != b'+') as usize;
            nb[k + 1] = nb[k] + (l.sign != b'-') as usize;
        }
        let mut out = format!("--- {a_name}\n+++ {b_name}\n");
        let last_l = d.left.len().checked_sub(1).map(|x| x as u32);
        let last_r = d.right.len().checked_sub(1).map(|x| x as u32);
        for (f, l) in groups {
            let s = f.saturating_sub(ctx);
            let e = (l + ctx + 1).min(u.len());
            let (oc, nc) = (ob[e] - ob[s], nb[e] - nb[s]);
            let os = if oc == 0 { ob[s] } else { ob[s] + 1 };
            let ns = if nc == 0 { nb[s] } else { nb[s] + 1 };
            out.push_str(&format!("@@ -{} +{} @@\n", hunk_range(os, oc), hunk_range(ns, nc)));
            for line in &u[s..e] {
                let text = match line.sign {
                    b'+' => &d.right[line.r.unwrap_or(0) as usize],
                    _ => &d.left[line.l.unwrap_or(0) as usize],
                };
                out.push(line.sign as char);
                out.push_str(text);
                out.push('\n');
                let eof = match line.sign {
                    b'+' => line.r == last_r && !d.right_nl,
                    _ => line.l == last_l && !d.left_nl,
                };
                if eof {
                    out.push_str("\\ No newline at end of file\n");
                }
            }
        }
        out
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
        let last_l = d.left.len().checked_sub(1).map(|x| x as u32);
        let last_r = d.right.len().checked_sub(1).map(|x| x as u32);
        let mut out = format!("--- {a_name}\n+++ {b_name}\n@@ -{} +{} @@\n", hunk_range(os, oc), hunk_range(ns, nc));
        let mut push = |sign: u8, k: usize| {
            let line = u[k];
            let text = if sign == b'+' { &d.right[line.r.unwrap_or(0) as usize] } else { &d.left[line.l.unwrap_or(0) as usize] };
            out.push(sign as char);
            out.push_str(text);
            out.push('\n');
            let eof = if sign == b'+' { line.r == last_r && !d.right_nl && after.is_empty() } else { line.l == last_l && !d.left_nl };
            if eof {
                out.push_str("\\ No newline at end of file\n");
            }
        };
        before.iter().for_each(|&k| push(b' ', k));
        (f..l).for_each(|k| push(u[k].sign, k));
        after.iter().for_each(|&k| push(b' ', k));
        out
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
}

/// One text: what is in its editor and where it came from.
#[derive(Default)]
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
        self.text = text;
        self.name = name;
        self.path = path;
        self.force_edit = false;
        self.edited = false;
        self.enc = Enc::Utf8;
        self.reindex();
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
    /// Asking before a reload throws away edits.
    confirm_reload: bool,
    /// The comparison of these inputs (`gen`) failed: not tried again until they change.
    failed_gen: Option<u64>,
    /// What each side (left, right) held before it was cleared, pasted over or replaced by an
    /// opened file: one step of undo (undoing swaps, so it can be redone).
    undo: [Option<Side>; 2],
    /// Spaces and tabs drawn as · and → in the comparison.
    show_ws: bool,
    /// The side (right?) the last copied change went into: Ctrl+Z in the comparison puts back
    /// what it held before.
    last_apply: Option<bool>,
}

impl Default for State {
    fn default() -> Self {
        let mut s = load_saved();
        let (mut left, mut right) = (Side::default(), Side::default());
        // Test switch: DEVSUITE_NATIVE_DIFF=<left file>|<right file>[|side|unified] opens two files.
        if let Ok(v) = std::env::var("DEVSUITE_NATIVE_DIFF") {
            let mut it = v.split('|');
            for side in [&mut left, &mut right] {
                let path = PathBuf::from(it.next().unwrap_or_default());
                if let Ok((text, enc)) = read_text(&path) {
                    side.set(text, path.file_name().unwrap_or_default().to_string_lossy().into_owned(), Some(path));
                    side.enc = enc;
                }
            }
            s.view = match it.next() {
                Some("side") => View::Side,
                Some("unified") => View::Unified,
                _ => View::Input,
            };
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
            confirm_reload: false,
            failed_gen: None,
            undo: [None, None],
            show_ws: s.show_ws,
            last_apply: None,
        }
    }
}

fn saved_path() -> PathBuf {
    devsuite_server::default_data_dir().join("native-tb-diff.json")
}

fn load_saved() -> Saved {
    std::fs::read_to_string(saved_path()).ok().and_then(|t| serde_json::from_str(t.trim_start_matches('\u{feff}')).ok()).unwrap_or_default()
}

/// How a file's text was stored, so saving it back can say what changes.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
enum Enc {
    #[default]
    Utf8,
    Utf8Bom,
    Utf16,
    /// Not valid UTF-8: some bytes were replaced by U+FFFD (saving would damage the file).
    Lossy,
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
        let s = String::from_utf8_lossy(b);
        let enc = if matches!(s, std::borrow::Cow::Borrowed(_)) { Enc::Utf8Bom } else { Enc::Lossy };
        return Some((s.into_owned(), enc));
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
        Err(_) => Some((String::from_utf8_lossy(bytes).into_owned(), Enc::Lossy)),
    }
}

/// Reads a text file for comparing (binary files refused).
fn read_text(path: &Path) -> Result<(String, Enc), String> {
    let meta = std::fs::metadata(path).map_err(|e| e.to_string())?;
    if meta.len() > MAX_FILE {
        return Err(t("Tệp quá lớn (tối đa 64 MB)").to_string());
    }
    let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
    decode_text(&bytes).ok_or_else(|| t("Đây là tệp nhị phân, không so sánh được").to_string())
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

/// A toggle chip 30 px tall: a small check box and a label.
fn chip(ui: &mut egui::Ui, p: &Palette, label: &str, tip: &str, on: &mut bool) -> bool {
    let font = FontId::proportional(12.5);
    let tw = ui.fonts_mut(|f| f.layout_no_wrap(label.to_string(), font.clone(), p.fg).size().x);
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(tw + 38.0, 30.0), Sense::click());
    let (h, _) = kit::anim(ui, &resp);
    let fill = if *on { kit::accent_bg(p) } else { kit::mix(p.bg2, p.bg3, h) };
    let stroke = if *on { p.accent.gamma_multiply(0.6) } else { kit::mix(crate::theme::border2(p), p.accent, h * 0.7) };
    ui.painter().rect(rect, 7.0, fill, Stroke::new(1.0, stroke), egui::StrokeKind::Inside);
    let bx = Rect::from_center_size(egui::pos2(rect.left() + 17.0, rect.center().y), Vec2::splat(13.0));
    if *on {
        ui.painter().rect_filled(bx, 3.0, p.accent);
        crate::icons::paint(ui, bx, "check", 11.0, Color32::WHITE);
    } else {
        ui.painter().rect_stroke(bx, 3.0, Stroke::new(1.2, p.fg3), egui::StrokeKind::Inside);
    }
    ui.painter().text(egui::pos2(rect.left() + 30.0, rect.center().y), egui::Align2::LEFT_CENTER, label, font, if *on { p.fg } else { p.fg2 });
    if resp.has_focus() && resp.focused_via().is_some() {
        ui.painter().rect_stroke(rect, 7.0, Stroke::new(2.0, p.accent), egui::StrokeKind::Inside);
    }
    let resp = resp.on_hover_text(tip);
    if resp.clicked() {
        *on = !*on;
        return true;
    }
    false
}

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

/// A line as a layout job: tabs as four spaces, `spans` on a coloured background. With
/// `ws_col`, spaces and tabs are drawn visibly (see [`ws_runs`]) in that colour.
fn line_job(text: &str, spans: &[Range<usize>], font: &FontId, fg: Color32, hl: Color32, ws_col: Option<Color32>) -> egui::text::LayoutJob {
    // Very long lines are cut for drawing.
    let mut text = text;
    if text.len() > 4000 {
        let mut e = 4000;
        while !text.is_char_boundary(e) {
            e -= 1;
        }
        text = &text[..e];
    }
    let mut job = egui::text::LayoutJob::default();
    let normal = egui::TextFormat { font_id: font.clone(), color: fg, ..Default::default() };
    let marked = egui::TextFormat { font_id: font.clone(), color: fg, background: hl, ..Default::default() };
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
    let mut pos = 0;
    for r in spans {
        let (s, e) = (r.start.min(text.len()), r.end.min(text.len()));
        if s < pos || !text.is_char_boundary(s) || !text.is_char_boundary(e) {
            continue;
        }
        add(&text[pos..s], &normal);
        add(&text[s..e], &marked);
        pos = e;
    }
    add(&text[pos..], &normal);
    job
}

/// Line background and word highlight colours for removed (red) or added (green) text.
fn tints(p: &Palette, c: Color32) -> (Color32, Color32) {
    (c.gamma_multiply(if p.dark { 0.17 } else { 0.11 }), c.gamma_multiply(if p.dark { 0.45 } else { 0.30 }))
}

impl State {
    pub fn ui(&mut self, ui: &mut egui::Ui, p: &crate::theme::Palette) {
        let ctx = ui.ctx().clone();
        let now = ctx.input(|i| i.time);
        self.take_paste(&ctx, now);
        self.take_drops(&ctx);
        self.poll(&ctx, now);

        ui.spacing_mut().item_spacing.y = 0.0;
        self.toolbar(ui, p);
        let y = ui.cursor().top();
        ui.painter().hline(ui.max_rect().x_range(), y, Stroke::new(1.0, p.border));

        if self.view != View::Input && ctx.input(|i| i.key_pressed(egui::Key::F7)) {
            let back = ctx.input(|i| i.modifiers.shift);
            self.go(if back { -1 } else { 1 });
        }
        self.keys(&ctx);
        self.reload_confirm_ui(&ctx, p);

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
            }
        });
        ui.scope_builder(egui::UiBuilder::new().max_rect(sb), |ui| self.status(ui, p));
        ui.advance_cursor_after_rect(full);
    }

    // ---------- state changes ----------

    fn touch(&mut self) {
        self.gen += 1;
        self.edited_at = None;
    }

    fn touch_typed(&mut self, now: f64) {
        self.last_apply = None;
        self.gen += 1;
        self.edited_at = Some(now);
    }

    fn save(&self) {
        if std::env::var_os("DEVSUITE_NATIVE_SHOT").is_some() {
            return;
        }
        let s = Saved { view: self.view, ws: self.opts.ws, case: self.opts.case, blank: self.opts.blank, chars: self.gran == Gran::Char, fold: self.fold, gran: Some(self.gran), show_ws: self.show_ws };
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
        // The undo slot now holds something else than the copied change replaced.
        self.last_apply = None;
        let old = std::mem::take(self.side_mut(right));
        if !old.text.is_empty() {
            self.undo[right as usize] = Some(old);
        }
    }

    /// Puts back what a side held before; what it holds now becomes the step to redo.
    fn undo_side(&mut self, right: bool) {
        let Some(old) = self.undo[right as usize].take() else { return };
        // The slot now holds the redo step: Ctrl+Z after a copied change must not "undo" again.
        self.last_apply = None;
        let now = std::mem::replace(self.side_mut(right), old);
        if !now.text.is_empty() {
            self.undo[right as usize] = Some(now);
        }
        self.touch();
    }

    fn open_into(&mut self, ctx: &egui::Context, right: bool, path: PathBuf) {
        match read_text(&path) {
            Ok((text, enc)) => {
                let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                self.stash(right);
                self.side_mut(right).set(text, name, Some(path));
                self.side_mut(right).enc = enc;
                self.touch();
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

    fn swap(&mut self) {
        std::mem::swap(&mut self.left, &mut self.right);
        self.undo.swap(0, 1);
        self.last_apply = self.last_apply.map(|r| !r);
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
                    self.view = View::Side;
                    self.scroll_to = Some(0.0);
                    self.cur = None;
                    self.save();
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
        let (files, pos) = ctx.input(|i| (i.raw.dropped_files.iter().map(|f| f.path().to_path_buf()).filter(|p| !p.as_os_str().is_empty()).collect::<Vec<_>>(), i.pointer.latest_pos()));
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
        let (a, b, o) = (self.left.text.clone(), self.right.text.clone(), self.opts);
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
        self.cur = self.cur.filter(|&c| c < self.diff.as_ref().map_or(0, |d| d.blocks.len()));
        self.relayout();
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
        if self.view == View::Input {
            self.view = View::Side;
        }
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
        if self.confirm_reload {
            return;
        }
        let sc = |m: Modifiers, k: Key| ctx.input_mut(|i| i.consume_shortcut(&KeyboardShortcut::new(m, k)));
        if self.diff.is_some() && sc(Modifiers::ALT, Key::ArrowDown) {
            self.go(1);
        }
        if self.diff.is_some() && sc(Modifiers::ALT, Key::ArrowUp) {
            self.go(-1);
        }
        if self.view != View::Input && self.ready() && sc(Modifiers::ALT, Key::ArrowLeft) {
            self.apply_change(ctx, true);
        }
        if self.view != View::Input && self.ready() && sc(Modifiers::ALT, Key::ArrowRight) {
            self.apply_change(ctx, false);
        }
        if self.ready() && sc(Modifiers::COMMAND | Modifiers::SHIFT, Key::C) {
            ctx.copy_text(self.patch());
            kit::toast(ctx, kit::Kind::Ok, t("Đã sao chép patch"));
        }
        if self.ready() && sc(Modifiers::COMMAND, Key::S) {
            self.save_patch(ctx);
        }
        if self.view != View::Input && sc(Modifiers::COMMAND, Key::Z) {
            match self.last_apply.take() {
                Some(right) if self.undo[right as usize].is_some() => {
                    self.undo_side(right);
                    kit::toast(ctx, kit::Kind::Ok, t("Đã hoàn tác lần sao chép thay đổi"));
                }
                _ => kit::toast(ctx, kit::Kind::Info, t("Không có gì để hoàn tác")),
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
        let lines = engine::take_block(&d, block.clone(), into_left);
        // The newline after the last line belongs to that line: it comes along when the
        // change reaches the end.
        let at_end = block.end as usize == d.rows.len();
        let (own_nl, other_nl) = if into_left { (d.left_nl, d.right_nl) } else { (d.right_nl, d.left_nl) };
        let nl = if at_end { other_nl } else { own_nl };
        let source_crlf = if into_left { self.right.text.contains("\r\n") } else { self.left.text.contains("\r\n") };
        let into_right = !into_left;
        // What the target held is kept as its undo step: copying a change over replaces that
        // part of it, and it could not be got back otherwise.
        let old = std::mem::take(self.side_mut(into_right));
        let crlf = if old.text.is_empty() { source_crlf } else { old.text.contains("\r\n") };
        let text = engine::join_lines(&lines, nl, crlf);
        let (name, path, enc) = (old.name.clone(), old.path.clone(), old.enc);
        self.undo[into_right as usize] = Some(old);
        let target = self.side_mut(into_right);
        target.set(text, name, path);
        target.enc = enc;
        target.edited = true;
        self.last_apply = Some(into_right);
        self.touch();
        let msg = if into_left { t("Đã sao chép thay đổi sang bên trái (Ctrl+Z để hoàn tác)") } else { t("Đã sao chép thay đổi sang bên phải (Ctrl+Z để hoàn tác)") };
        kit::toast(ctx, kit::Kind::Ok, msg);
    }

    /// Writes an opened file's edited text back over it (same encoding; UTF-16 becomes UTF-8
    /// with a BOM). A file that was not valid UTF-8 is not written, so it cannot be damaged.
    fn save_side(&mut self, ctx: &egui::Context, right: bool) {
        let side = if right { &self.right } else { &self.left };
        let Some(path) = side.path.clone() else { return };
        if side.enc == Enc::Lossy {
            kit::toast(ctx, kit::Kind::Error, t("Tệp có byte không phải UTF-8 nên không lưu đè, để khỏi làm hỏng tệp"));
            return;
        }
        let text = if matches!(side.enc, Enc::Utf8Bom | Enc::Utf16) { format!("\u{feff}{}", side.text) } else { side.text.clone() };
        match crate::theme::write_atomic(&path, &text) {
            Ok(()) => {
                let s = self.side_mut(right);
                s.edited = false;
                let name = s.name.clone();
                if s.enc == Enc::Utf16 {
                    s.enc = Enc::Utf8Bom;
                    kit::toast(ctx, kit::Kind::Ok, tf(format!("Đã lưu {} (dạng UTF-8)", name)));
                } else {
                    kit::toast(ctx, kit::Kind::Ok, tf(format!("Đã lưu {}", name)));
                }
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
            self.confirm_reload = true;
        } else {
            self.reload(ctx);
        }
    }

    fn reload(&mut self, ctx: &egui::Context) {
        self.last_apply = None;
        let mut n = 0;
        for right in [false, true] {
            let Some(path) = self.side_mut(right).path.clone() else { continue };
            match read_text(&path) {
                Ok((text, enc)) => {
                    let name = self.side_mut(right).name.clone();
                    self.side_mut(right).set(text, name, Some(path));
                    self.side_mut(right).enc = enc;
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

    fn reload_confirm_ui(&mut self, ctx: &egui::Context, p: &Palette) {
        if !self.confirm_reload {
            return;
        }
        let (mut yes, mut no) = (false, false);
        let r = egui::Modal::new(egui::Id::NULL.with("tbdiff-reload"))
            .frame(egui::Frame::new().fill(p.bg).stroke(Stroke::new(1.0, p.border)).corner_radius(10).inner_margin(18))
            .show(ctx, |ui| {
                ui.set_width(360.0_f32.min(ctx.content_rect().width() - 60.0));
                ui.label(RichText::new(t("Tải lại tệp từ đĩa?")).family(crate::theme::semibold()).size(15.0));
                ui.add_space(6.0);
                ui.add(egui::Label::new(RichText::new(t("Những gì bạn đã sửa trong ô nhập sẽ bị thay bằng nội dung tệp trên đĩa.")).color(p.fg2)).wrap());
                ui.add_space(14.0);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    yes = ui.add_sized([90.0, 30.0], kit::primary(t("Tải lại"), p)).clicked();
                    no = kit::btn(ui, p, "", t("Huỷ")).clicked();
                });
            });
        if r.should_close() {
            no = true;
        }
        if yes {
            self.confirm_reload = false;
            self.reload(ctx);
        } else if no {
            self.confirm_reload = false;
        }
    }

    // ---------- toolbar / status ----------

    fn toolbar(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let ctx = ui.ctx().clone();
        egui::Frame::new().fill(p.panel).inner_margin(egui::Margin::symmetric(10, 6)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = egui::vec2(6.0, 6.0);
                let before = self.view;
                kit::seg(ui, p, &mut self.view, &[(View::Input, t("Soạn")), (View::Side, t("Song song")), (View::Unified, t("Hợp nhất"))]);
                if self.view != before {
                    self.scroll_to = Some(0.0);
                    self.cur = None;
                    self.save();
                }
                kit::tb_sep(ui, p);
                let mut o = self.opts;
                let mut ch = chip(ui, p, t("Khoảng trắng"), t("Bỏ qua khác biệt về khoảng trắng"), &mut o.ws);
                ch |= chip(ui, p, t("Hoa/thường"), t("Bỏ qua khác biệt chữ hoa, chữ thường"), &mut o.case);
                ch |= chip(ui, p, t("Dòng trống"), t("Bỏ qua dòng trống"), &mut o.blank);
                if ch {
                    self.opts = o;
                    self.touch();
                    self.save();
                }
                let text_w = |ui: &egui::Ui, s: &str, font: FontId| ui.fonts_mut(|f| f.layout_no_wrap(s.to_string(), font, p.fg).size().x);
                if self.view != View::Input {
                    let grans = [(Gran::Word, t("Theo từ")), (Gran::Auto, t("Thông minh")), (Gran::Char, t("Theo ký tự"))];
                    let w = grans.iter().map(|g| text_w(ui, g.1, FontId::new(12.5, crate::theme::semibold())) + 22.0).sum::<f32>() + 6.0;
                    group(ui, p, w);
                    let mut gran = self.gran;
                    if kit::seg(ui, p, &mut gran, &grans) {
                        self.gran = gran;
                        self.intra.clear();
                        self.save();
                    }
                    if chip(ui, p, t("Thu gọn"), t("Ẩn các đoạn giống nhau dài, chỉ giữ 3 dòng quanh mỗi thay đổi"), &mut self.fold) {
                        self.cur = None;
                        self.relayout();
                        self.save();
                    }
                    if chip(ui, p, "·→", t("Hiện dấu cách (·) và tab (→): thấy được khác biệt vô hình như tab thay cho dấu cách, khoảng trắng cuối dòng"), &mut self.show_ws) {
                        self.save();
                    }
                }
                // Previous, the counter and next; with the two copy buttons in a comparison.
                group(ui, p, if self.view == View::Input { 130.0 } else { 202.0 });
                let nb = self.diff.as_ref().map_or(0, |d| d.blocks.len());
                let none = t("Không có thay đổi");
                if btn_if(ui, p, nb > 0, "chevron-left", "").on_hover_text(t("Thay đổi trước (Shift+F7)")).on_disabled_hover_text(none).clicked() {
                    self.go(-1);
                }
                let counter = match self.cur {
                    Some(c) if nb > 0 => format!("{} / {}", c + 1, nb),
                    _ => format!("– / {nb}"),
                };
                let (r, _) = ui.allocate_exact_size(Vec2::new(58.0, 30.0), Sense::hover());
                ui.painter().text(r.center(), egui::Align2::CENTER_CENTER, counter, FontId::proportional(12.5), if nb > 0 { p.fg } else { p.fg3 });
                if btn_if(ui, p, nb > 0, "chevron-right", "").on_hover_text(t("Thay đổi kế tiếp (F7)")).on_disabled_hover_text(none).clicked() {
                    self.go(1);
                }
                if self.view != View::Input {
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
                // The actions: labels are dropped while the group does not fit on what is left of the
                // row, and when it does not fit even so, on a row of its own.
                let files = self.left.path.is_some() || self.right.path.is_some();
                let comparing = self.view != View::Input;
                let labels = [t("Sao chép patch"), t("Đổi bên"), t("Từ bộ nhớ tạm")];
                // A label adds its text and 16 px to the 30 px icon button.
                let extras = labels.map(|l| text_w(ui, l, FontId::proportional(13.0)) + 16.0);
                let icons = 4.0 + files as u8 as f32 + comparing as u8 as f32;
                let base = icons * 36.0 + 24.0;
                group(ui, p, base);
                let shown = labels_to_drop(ui.available_size_before_wrap().x, base, &extras);
                let label = |i: usize| if i < shown { "" } else { labels[i] };
                if kit::btn(ui, p, "swap", label(1)).on_hover_text(t("Đổi chỗ văn bản trái và phải")).clicked() {
                    self.swap();
                }
                if kit::btn(ui, p, "import", label(2)).on_hover_text(t("Dán bộ nhớ tạm vào bên trái nếu đang trống, nếu không thì bên phải; đủ hai bên thì mở so sánh (Ctrl+Shift+V)")).clicked() {
                    let now = ctx.input(|i| i.time);
                    self.paste_clipboard(&ctx, now);
                }
                if files {
                    if kit::btn(ui, p, "refresh", "").on_hover_text(t("Tải lại tệp từ đĩa (F5)")).clicked() {
                        self.ask_reload(&ctx);
                    }
                }
                let ready = self.ready();
                let r = btn_if(ui, p, ready, "copy", label(0));
                let tip = t("Sao chép unified diff (định dạng patch) — Ctrl+Shift+C");
                if r.on_hover_text(tip).on_disabled_hover_text(tip).clicked() {
                    let patch = self.patch();
                    ctx.copy_text(patch);
                    kit::toast(&ctx, kit::Kind::Ok, t("Đã sao chép patch"));
                }
                let r = btn_if(ui, p, ready, "save", "");
                let tip = t("Lưu patch ra tệp… (Ctrl+S)");
                if r.on_hover_text(tip).on_disabled_hover_text(tip).clicked() {
                    self.save_patch(&ctx);
                }
                // Only where a change can be picked: while typing it could never be used.
                if comparing {
                    let one = ready && self.cur.is_some();
                    let r = btn_if(ui, p, one, "diff", "");
                    let tip = if one { t("Sao chép patch chỉ của thay đổi đang chọn") } else { t("Chọn một thay đổi (F7) để sao chép riêng patch của nó") };
                    if r.on_hover_text(tip).on_disabled_hover_text(tip).clicked() {
                        if let Some(s) = self.patch_one() {
                            ctx.copy_text(s);
                            kit::toast(&ctx, kit::Kind::Ok, t("Đã sao chép patch của thay đổi này"));
                        }
                    }
                }
                kit::icon_btn(ui, p, "keyboard", &format!("{}\n{}", t("Phím tắt:\nF7 / Shift+F7 — thay đổi kế tiếp / trước\nAlt+↓ / Alt+↑ — thay đổi kế tiếp / trước\nAlt+← / Alt+→ — sao chép thay đổi đang chọn sang trái / phải\nCtrl+Shift+C — sao chép patch\nCtrl+S — lưu patch ra tệp\nF5 — tải lại tệp từ đĩa\nCtrl+Shift+V — dán bộ nhớ tạm vào bên còn trống\nShift + lăn chuột — cuộn ngang\n\nThông minh: dòng sửa đơn lẻ tô theo ký tự, đoạn dài tô theo từ"), t("Ctrl+Z (khi đang so sánh) — hoàn tác lần sao chép thay đổi gần nhất")));
            });
        });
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
            match crate::theme::write_atomic(&path, &self.patch()) {
                Ok(()) => kit::toast(ctx, kit::Kind::Ok, tf(format!("Đã lưu {}", path.display()))),
                Err(e) => kit::toast(ctx, kit::Kind::Error, tf(format!("Không lưu được: {e}"))),
            }
        }
    }

    fn status(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let mut left = Vec::new();
        let mut right = Vec::new();
        if let Some(d) = &self.diff {
            left.push(format!("+{}  −{}", d.added, d.removed));
            left.push(tf(format!("{} thay đổi", d.blocks.len())));
            if d.blocks.is_empty() && !(d.left.is_empty() && d.right.is_empty()) {
                left.push(t("Giống nhau").to_string());
            } else if !d.blocks.is_empty() {
                left.push(tf(format!("Giống {:.0}%", (engine::similarity(d) * 100.0).floor())));
            }
        }
        left.push(tf(format!("Trái {} dòng · Phải {} dòng", self.left.lines(), self.right.lines())));
        if self.failed_gen == Some(self.gen) {
            right.push(t("So sánh thất bại").to_string());
        } else if self.job.is_some() || self.diff_gen != self.gen {
            right.push(t("Đang so sánh…").to_string());
        } else if self.view != View::Input {
            right.push(t("F7 / Shift+F7: thay đổi kế tiếp / trước").to_string());
        }
        // The row is as tall as a control by default, more than this bar: its text hung low.
        ui.spacing_mut().interact_size.y = 18.0;
        kit::status_bar(ui, p, &left, &right);
        ui.painter().hline(ui.max_rect().x_range(), ui.max_rect().top(), Stroke::new(1.0, p.border));
        // The added / removed counts in colour over the first item.
        if let Some(d) = &self.diff {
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
        let can_undo = self.undo[right as usize].is_some();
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
                    undo = kit::icon_btn(ui, p, "history", t("Hoàn tác: trả lại nội dung trước khi xoá, dán hoặc mở tệp (bấm lần nữa để làm lại)")).clicked();
                }
                if side.path.is_some() && side.edited {
                    let r = if compact { kit::btn(ui, p, "save", "") } else { kit::btn(ui, p, "save", t("Lưu")) };
                    save = r.on_hover_text(t("Ghi đè nội dung đã sửa lên tệp trên đĩa")).clicked();
                }
                let r = if compact { kit::btn(ui, p, "import", "") } else { kit::btn(ui, p, "", t("Dán")) };
                paste = r.on_hover_text(t("Dán từ bộ nhớ tạm, thay nội dung hiện có")).clicked();
                let r = if compact { kit::btn(ui, p, "folder", "").on_hover_text(t("Mở tệp…")) } else { kit::btn(ui, p, "folder", t("Mở tệp…")) };
                open = r.clicked();
                let info = if side.text.is_empty() { String::new() } else { tf(format!("{} dòng", side.lines())) };
                let room = (ui.available_width() - 8.0).max(0.0);
                let label = if side.name.is_empty() { info } else { format!("{} · {}", side.name, info) };
                let label = kit::elide(ui, &label, room, 12.0);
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
                    egui::ScrollArea::both().id_salt(("tbdiff-preview", right)).auto_shrink([false; 2]).show_rows(ui, ROW_H, side.lines(), |ui, range| {
                        for i in range {
                            let line = side.line(i).replace('\t', "    ");
                            ui.add(egui::Label::new(RichText::new(line).font(font.clone()).color(p.fg)).extend());
                        }
                    });
                } else {
                    egui::ScrollArea::both().id_salt(("tbdiff-edit", right)).auto_shrink([false; 2]).show(ui, |ui| {
                        let hint = t("Gõ, dán (Ctrl+V) hoặc thả tệp vào đây");
                        let size = ui.available_size();
                        let r = ui.add(egui::TextEdit::multiline(&mut side.text).code_editor().frame(egui::Frame::NONE.inner_margin(egui::Margin::symmetric(8, 6))).desired_width(f32::INFINITY).min_size(size).hint_text(hint));
                        if r.changed() {
                            side.reindex();
                            side.edited = true;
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
            self.save_side(&ctx, right);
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
        if self.left.text.is_empty() && self.right.text.is_empty() {
            let mut go_input = false;
            let mut open = false;
            let mut clip = false;
            kit::empty_state(ui, p, "split", RichText::new(t("Chưa có gì để so sánh")).family(crate::theme::semibold()).size(15.0), t("Dán hoặc gõ hai văn bản ở thẻ Soạn, mở hai tệp, hoặc thả hai tệp vào cửa sổ."), |ui| {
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
        if d.blocks.is_empty() {
            egui::Frame::new().fill(GREEN.gamma_multiply(if p.dark { 0.14 } else { 0.09 })).inner_margin(egui::Margin::symmetric(12, 6)).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    let (r, _) = ui.allocate_exact_size(Vec2::splat(16.0), Sense::hover());
                    crate::icons::paint(ui, r, "ok", 15.0, GREEN);
                    let any = d.opts.ws || d.opts.case || d.opts.blank;
                    let msg = if any { t("Hai văn bản giống nhau (theo các tuỳ chọn bỏ qua đang bật).") } else { t("Hai văn bản giống hệt nhau.") };
                    ui.label(RichText::new(msg).color(p.fg));
                });
            });
        }
        let uni = self.view == View::Unified;
        let full = ui.available_rect_before_wrap();
        let mm_w = 12.0;
        let main = Rect::from_min_max(full.min, egui::pos2(full.max.x - mm_w - 4.0, full.max.y));
        let mm = Rect::from_min_max(egui::pos2(full.max.x - mm_w - 2.0, full.min.y + 2.0), egui::pos2(full.max.x - 2.0, full.max.y - 2.0));
        ui.scope_builder(egui::UiBuilder::new().max_rect(main), |ui| {
            ui.spacing_mut().item_spacing = Vec2::ZERO;
            if !uni {
                self.side_header(ui, p, main.width());
            }
            self.rows(ui, p, &d, uni);
        });
        self.minimap(ui, p, mm);
        ui.advance_cursor_after_rect(full);
    }

    fn side_header(&mut self, ui: &mut egui::Ui, p: &Palette, w: f32) {
        let (r, _) = ui.allocate_exact_size(Vec2::new(w, 26.0), Sense::hover());
        ui.painter().rect_filled(r, 0.0, p.bg2);
        ui.painter().hline(r.x_range(), r.bottom() - 0.5, Stroke::new(1.0, p.border));
        let half = r.width() / 2.0;
        let font = FontId::proportional(12.0);
        let mut save = None;
        for (k, s) in [&self.left, &self.right].into_iter().enumerate() {
            let x = r.left() + half * k as f32 + 10.0;
            let fallback = if k == 0 { t("Văn bản gốc (trái)") } else { t("Văn bản mới (phải)") };
            let mut name = if s.name.is_empty() { fallback.to_string() } else { s.name.clone() };
            // An opened file changed here (typed or a copied change) can be saved from here.
            let dirty = s.path.is_some() && s.edited;
            if dirty {
                name.push_str(" •");
                let br = Rect::from_center_size(egui::pos2(r.left() + half * (k as f32 + 1.0) - 16.0, r.center().y), Vec2::splat(24.0));
                if ui.put(br, |ui: &mut egui::Ui| kit::icon_btn(ui, p, "save", t("Lưu vào tệp (ghi đè tệp trên đĩa)"))).clicked() {
                    save = Some(k == 1);
                }
            }
            let name = kit::elide(ui, &name, half - if dirty { 48.0 } else { 20.0 }, 12.0);
            ui.painter().text(egui::pos2(x, r.center().y), egui::Align2::LEFT_CENTER, name, font.clone(), p.fg2);
        }
        ui.painter().vline(r.left() + half, r.y_range(), Stroke::new(1.0, p.border));
        if let Some(right) = save {
            let ctx = ui.ctx().clone();
            self.save_side(&ctx, right);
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
        let hscroll = self.hscroll;
        let ready = self.ready();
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
                                        ui.ctx().copy_text(text.clone());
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
                        if cur_block.as_ref().is_some_and(|b| b.contains(&i)) {
                            ui.painter().rect_filled(Rect::from_min_size(r.min, Vec2::new(3.0, r.height())), 0.0, p.accent);
                        }
                    }
                }
            }
        });
        self.off = out.state.clamped_offset().y;
        self.view_h = out.inner_rect.height();
        // Horizontal scroll (Shift + wheel, touchpad) shared by both sides.
        let text_w = if uni { out.inner_rect.width() - 2.0 * gw - 20.0 } else { out.inner_rect.width() / 2.0 - gw - 12.0 };
        self.max_w = max_w;
        if ui.rect_contains_pointer(out.inner_rect) {
            let dx = ui.input(|i| i.smooth_scroll_delta.x);
            if dx != 0.0 {
                self.hscroll -= dx;
            }
        }
        self.hscroll = self.hscroll.clamp(0.0, (self.max_w - text_w + 24.0).max(0.0));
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
                        ctx.copy_text(s);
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
    fn paint_text(ui: &egui::Ui, p: &Palette, r: Rect, num: Option<u32>, text: &str, spans: &[Range<usize>], bg: Option<(Color32, Color32)>, gw: f32, font: &FontId, num_font: &FontId, hscroll: f32, ws_col: Option<Color32>) -> f32 {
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
        let galley = painter.layout_job(line_job(text, if bg.is_some() { spans } else { &[] }, font, p.fg, hl, ws_col));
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
                    let tw = Self::paint_text(ui, p, rect, Some(n), text, spans, bg, gw, font, num_font, hscroll, self.show_ws.then_some(p.fg3));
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
        ui.painter().text(egui::pos2(g2.right() + 8.0, r.center().y), egui::Align2::CENTER_CENTER, (u.sign as char).to_string(), font.clone(), sign_c);
        let tr = Rect::from_min_max(egui::pos2(g2.right() + 10.0, r.top()), r.max);
        let tw = Self::paint_text(ui, p, tr, None, text, &ref_spans, bg.map(|b| (Color32::TRANSPARENT, b.1)), 6.0, font, num_font, hscroll, self.show_ws.then_some(p.fg3));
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
        let h = mm.height();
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
                _ => Color32::from_rgb(0xd2, 0x99, 0x22),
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
    fn whitespace_is_made_visible_in_runs() {
        let v = super::ws_runs("a b\t\tc \u{a0}");
        let v: Vec<(bool, &str)> = v.iter().map(|(w, s)| (*w, s.as_str())).collect();
        assert_eq!(v, vec![(false, "a"), (true, "·"), (false, "b"), (true, "→   →   "), (false, "c"), (true, "·␣")]);
        assert!(super::ws_runs("").is_empty());
        let old: Saved = serde_json::from_str(r#"{"fold":true}"#).unwrap();
        assert!(!old.show_ws);
    }
}
