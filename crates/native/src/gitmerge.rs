//! Three-way merge editor for a conflicted file: pick ours / theirs / both per
//! conflict, or edit the result by hand, then save and mark resolved.

use eframe::egui::{self, Color32, RichText, Stroke};

use crate::backend::{self, Pending};
use crate::kit;
use crate::theme::Palette;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Pick {
    None,
    Ours,
    Theirs,
    Both,
    BothRev,
    /// The block's own three-way merge (see `auto_merge`): both sides' changes, when they touch
    /// different lines of the base.
    Auto,
}

/// Per line of a side, the byte ranges that changed inside it.
type Words = Vec<Vec<std::ops::Range<usize>>>;

#[derive(Debug)]
pub enum Seg {
    Same(String),
    /// `merged`: the block merged line by line when that is safe (see `auto_merge`). `words`: the
    /// changed parts inside each side's lines (see `side_words`).
    Conflict { ours: String, base: Option<String>, theirs: String, ours_name: String, theirs_name: String, pick: Pick, merged: Option<String>, changed: (Vec<bool>, Vec<bool>), words: (Words, Words) },
}

/// A change that throws work away, waiting for the user to confirm it.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Ask {
    /// "Take all ours / theirs" over a hand-edited result.
    All(Pick),
    /// One conflict's pick over a hand-edited result: (conflict index, pick).
    One(usize, Pick),
    /// Leave with choices or edits not saved.
    Back,
    /// Save over a file that changed on disk since it was opened.
    Disk,
    /// Save a hand-edited result with "=======" or "|||||||" lines that may be git's.
    Marks,
    /// Take the line-by-line merge for every open conflict that has one, over a hand-edited result.
    Simple,
    /// Take the side that deleted the file, so it goes from the disk: ours (true) or theirs.
    Drop(bool),
    /// Which "=======" parts the sides of a block that has several: (conflict index, which one).
    Cut(usize, usize),
}

pub struct Merge {
    pub path: String,
    repo: String,
    pub segs: Vec<Seg>,
    pub result: String,
    pub manual: bool,
    pub result_tab: bool,
    pub crlf: bool,
    /// The current conflict (0-based, among conflicts only) for next / previous.
    cur: usize,
    /// Scroll the current conflict into view on the next frame.
    scroll: bool,
    ask: Option<Ask>,
    /// The file on disk and its text when opened, to notice a change made elsewhere before saving.
    full: std::path::PathBuf,
    disk: String,
    /// The file began with a UTF-8 byte-order mark (kept out of the text, written back on save).
    bom: bool,
    /// Marker-like lines the file has outside conflict markers (an "=======" heading underline,
    /// for instance), per kind: a hand-edited result is unresolved only with more than these.
    base_marks: [usize; 4],
    /// Picks before each change, newest last, for Ctrl+Z.
    undo: Vec<Snap>,
    /// States stepped back from with Ctrl+Z (a hand-edited result included), for Ctrl+Y.
    redo: Vec<Snap>,
    /// Each conflict's first line ("<<<<<<<") in the file as opened, 1-based.
    lines: Vec<usize>,
    /// Select the next marker line in the result editor on the next frame (F8 on that tab).
    jump: bool,
    /// Marker lines of blocks that never close or open (kept as common text by `parse`): still
    /// unresolved, so saving stays blocked until they are fixed by hand.
    stray: usize,
    /// Long unchanged runs shown whole, by segment index (folded to their ends otherwise).
    unfolded: std::collections::HashSet<usize>,
    /// The file cannot be merged line by line: one side is taken whole instead.
    whole: Option<Whole>,
    /// Each segment's height as last drawn at `heights_w`, to skip those out of view in a file
    /// with very many conflicts.
    heights: Vec<f32>,
    heights_w: f32,
    /// How long git's markers are in this file: 7, or its `conflict-marker-size` attribute.
    size: usize,
    /// Per conflict, which of its "=======" lines is git's own (0 = the first), once that is
    /// certain. Only blocks with several of them need it.
    cuts: Vec<Option<usize>>,
    /// Blocks whose "=======" the user chose: the choice stays on their card.
    asked: std::collections::HashSet<usize>,
    /// A rebase (or a history rewrite) is running: "ours" is the branch the commits go onto and
    /// "theirs" the user's own commit, so the sides are named by what they are.
    pub rebase: bool,
}

/// Why a file has no blocks to merge.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Why {
    Binary,
    NotUtf8,
    /// Not on the disk (deleted on one side or both).
    Missing,
    /// Text without conflict markers: usually deleted on one side.
    NoMarks,
}

/// What to put in place of a file that is not merged line by line.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Take {
    Ours,
    Theirs,
    /// The file as it is on the disk now.
    Disk,
}

/// A conflict decided for the whole file (binary, not UTF-8, deleted on a side).
struct Whole {
    why: Why,
    /// The commit merged in, shortened ("" when unknown).
    theirs_ref: String,
    step: Step,
    /// Our and their version in the index: (object id, size once known); None: deleted there.
    sides: [Option<(String, Option<u64>)>; 2],
    /// Chosen, to run on this frame.
    go: Option<Take>,
    error: Option<String>,
}

/// Where a `Whole` is: reading the index, waiting for a choice, or running it.
enum Step {
    Start,
    List(Pending),
    Sizes(Pending),
    Ready,
    /// The git command running and those to run after it.
    Run(Pending, std::collections::VecDeque<Vec<String>>),
}

/// The picks (and a hand-edited result they replaced) before one change.
struct Snap {
    picks: Vec<Pick>,
    manual: Option<String>,
    cur: usize,
    cuts: Vec<Option<usize>>,
}

/// How many pick changes Ctrl+Z can step back through.
const UNDO_MAX: usize = 200;

pub enum Out {
    Close,
    Save(String),
}

/// Whether `line` starts with exactly `n` of `c`, as git writes its markers.
fn marker(line: &str, c: char, n: usize) -> bool {
    let rest = line.trim_start_matches(c);
    line.len() - rest.len() == n && (rest.is_empty() || rest.starts_with([' ', '\r', '\n']))
}

/// The marker length in the output of `git check-attr conflict-marker-size -- <file>`.
fn attr_size(out: &str) -> usize {
    out.trim().rsplit(": ").next().and_then(|v| v.parse().ok()).filter(|n| *n > 0).unwrap_or(SIZE)
}

/// How long git's markers are in `path`. Git is asked only when a line looks like an opening
/// marker of another length.
fn marker_size(repo: &str, path: &str, raw: &str) -> usize {
    let odd = |l: &str| {
        let rest = l.trim_start_matches(MARKERS[0]);
        rest.len() != l.len() && l.len() - rest.len() != SIZE && rest.starts_with(' ')
    };
    if !raw.trim_start_matches('\u{feff}').lines().any(odd) {
        return SIZE;
    }
    git_text(repo, &["check-attr", "conflict-marker-size", "--", path]).map_or(SIZE, |o| attr_size(&o))
}

/// What a quick git command prints; None when it fails.
fn git_text(repo: &str, args: &[&str]) -> Option<String> {
    let args: Vec<String> = args.iter().map(|a| a.to_string()).collect();
    devsuite_server::git::run_git(repo, &args, None).ok().filter(|o| o.code == 0).map(|o| o.stdout)
}

/// Splits a file with git conflict markers (`n` characters long) into common text and conflicts,
/// each compared. `cuts`: see `Merge::cuts`.
fn parse(text: &str, n: usize, cuts: &[Option<usize>]) -> Vec<Seg> {
    let mut segs = split(text, n, cuts);
    let mut known = cuts.iter().map(Option::is_some);
    for s in &mut segs {
        if let Seg::Conflict { ours, base, theirs, merged, changed, words, .. } = s {
            // Where the sides part is a guess then: nothing to merge without the user.
            if known.next().unwrap_or(false) || !unsure_split(theirs, n) {
                *merged = auto_merge(ours, base.as_deref(), theirs);
            }
            *changed = side_changes(ours, base.as_deref(), theirs);
            *words = side_words(ours, base.as_deref(), theirs);
            mark_all(&mut changed.0, &words.0);
            mark_all(&mut changed.1, &words.1);
        }
    }
    segs
}

/// A second "=======" in the block, all of them read as theirs after the first: one may be the
/// file's own line (a heading underline) and the other git's.
fn unsure_split(theirs: &str, n: usize) -> bool {
    theirs.lines().any(|l| marker(l, MARKERS[2], n))
}

/// The ways a block can part: for each "=======" after the base's start (or ours, without a
/// base), the text before it and the text after it.
fn middles(seg: &Seg, n: usize) -> Vec<(String, String)> {
    let Seg::Conflict { ours, base, theirs, .. } = seg else { return Vec::new() };
    let all = format!("{}{}\n{theirs}", base.as_ref().unwrap_or(ours), "=".repeat(n));
    let mut out = Vec::new();
    let mut at = 0;
    for line in all.split_inclusive('\n') {
        if marker(line, MARKERS[2], n) {
            out.push((all[..at].to_string(), all[at + line.len()..].to_string()));
        }
        at += line.len();
    }
    out
}

/// Whether `part` (whole lines) is in `text` as consecutive lines.
fn has_lines(text: &str, part: &str) -> bool {
    part.is_empty() || format!("\n{}", end_with(text, "\n")).contains(&format!("\n{part}"))
}

/// The one way of `middles` that fits the two whole files the block was made from; None when no
/// way or more than one does.
fn proved(ways: &[(String, String)], before: &str, after: &str) -> Option<usize> {
    let mut fit = ways.iter().enumerate().filter(|(_, (a, b))| has_lines(before, a) && has_lines(after, b)).map(|(k, _)| k);
    let first = fit.next()?;
    fit.next().is_none().then_some(first)
}

/// The blocks of `parse`, not compared yet.
fn split(text: &str, n: usize, cuts: &[Option<usize>]) -> Vec<Seg> {
    let [open, mid_base, middle, close] = MARKERS;
    // Of the block being read: its number, and the "=======" lines passed in its last section.
    let (mut block, mut seen) = (0, 0);
    let mut segs = Vec::new();
    let mut same = String::new();
    let (mut ours, mut base, mut theirs) = (String::new(), None::<String>, String::new());
    let (mut ours_name, mut stage) = (String::new(), 0u8); // 0 outside, 1 ours, 2 base, 3 theirs
    // The open block's lines as they were, to give back unchanged if it never closes.
    let mut raw = String::new();
    let mut sep = "";
    for line in text.split_inclusive('\n') {
        if stage == 0 {
            raw.clear();
        }
        raw.push_str(line);
        match stage {
            0 if marker(line, open, n) => {
                if !same.is_empty() {
                    segs.push(Seg::Same(std::mem::take(&mut same)));
                }
                ours_name = line[n..].trim().to_string();
                stage = 1;
                seen = 0;
            }
            0 => same.push_str(line),
            // Not in stage 2: a second one would drop the base text read so far.
            1 if marker(line, mid_base, n) => {
                base = Some(String::new());
                stage = 2;
                seen = 0;
            }
            1 | 2 if marker(line, middle, n) && seen < cuts.get(block).copied().flatten().unwrap_or(0) => {
                // The file's own line: git's comes later.
                seen += 1;
                base.as_mut().unwrap_or(&mut ours).push_str(line);
            }
            1 | 2 if marker(line, middle, n) => {
                sep = line;
                stage = 3;
            }
            1 => ours.push_str(line),
            2 => base.get_or_insert_with(String::new).push_str(line),
            // Git writes the base right after ours, so the "=======" before it was a line of ours.
            3 if base.is_none() && marker(line, mid_base, n) => {
                ours.push_str(sep);
                ours.push_str(&std::mem::take(&mut theirs));
                base = Some(String::new());
                stage = 2;
                seen = 0;
            }
            _ if marker(line, close, n) => {
                segs.push(Seg::Conflict { ours: std::mem::take(&mut ours), base: base.take(), theirs: std::mem::take(&mut theirs), ours_name: std::mem::take(&mut ours_name), theirs_name: line[n..].trim().to_string(), pick: Pick::None, merged: None, changed: Default::default(), words: Default::default() });
                stage = 0;
                block += 1;
            }
            _ => theirs.push_str(line),
        }
    }
    if stage != 0 {
        // Unterminated conflict: keep the text exactly as it was (base section included).
        same.push_str(&raw);
    }
    if !same.is_empty() {
        segs.push(Seg::Same(same));
    }
    segs
}

/// `s` with the line end `nl` when its last line has none.
fn end_with(s: &str, nl: &str) -> String {
    if s.is_empty() || s.ends_with('\n') {
        s.to_string()
    } else {
        format!("{s}{nl}")
    }
}

/// The merged text; unresolved conflicts keep their markers.
fn build(segs: &[Seg], n: usize) -> String {
    build_with(segs, "\n", n)
}

/// `build` with `nl` as the end of the lines it adds.
fn build_with(segs: &[Seg], nl: &str, n: usize) -> String {
    let [open, mid_base, middle, close] = MARKERS.map(|c| c.to_string().repeat(n));
    let ensure_nl = |s: &str| end_with(s, nl);
    let mut out = String::new();
    for s in segs {
        match s {
            Seg::Same(t) => out.push_str(t),
            Seg::Conflict { ours, base, theirs, ours_name, theirs_name, pick, merged, .. } => match pick {
                Pick::Auto if merged.is_some() => out.push_str(merged.as_deref().unwrap_or_default()),
                Pick::Ours => out.push_str(ours),
                Pick::Theirs => out.push_str(theirs),
                Pick::Both => {
                    out.push_str(&ensure_nl(ours));
                    out.push_str(theirs);
                }
                Pick::BothRev => {
                    out.push_str(&ensure_nl(theirs));
                    out.push_str(ours);
                }
                Pick::None | Pick::Auto => {
                    out.push_str(&format!("{open} {ours_name}{nl}{}", ensure_nl(ours)));
                    if let Some(b) = base {
                        out.push_str(&format!("{mid_base} base{nl}{}", ensure_nl(b)));
                    }
                    out.push_str(&format!("{middle}{nl}{}{close} {theirs_name}{nl}", ensure_nl(theirs)));
                }
            },
        }
    }
    out
}

/// `text` ("\n" line ends) with each line ended as the same line in `like`; lines not in it end as
/// most of `like` does (`crlf` when it has no line end at all).
fn with_ends(text: &str, like: &str, crlf: bool) -> String {
    use crate::tb_diff::engine;
    match engine::eol_of(like) {
        engine::Eol::Lf => return text.to_string(),
        engine::Eol::Crlf => return text.replace('\n', "\r\n"),
        engine::Eol::None if crlf => return text.replace('\n', "\r\n"),
        engine::Eol::None => return text.to_string(),
        engine::Eol::Mixed => {}
    }
    let from: Vec<bool> = like.split_inclusive('\n').map(|l| l.ends_with("\r\n")).collect();
    let mut ends = vec![crlf_mostly(like); text.split_inclusive('\n').count()];
    for r in engine::diff_texts(like, text, engine::Opts::default()).rows {
        if let (Some(l), Some(n)) = (r.l, r.r) {
            if let (Some(e), Some(c)) = (ends.get_mut(n as usize), from.get(l as usize)) {
                *e = *c;
            }
        }
    }
    let mut out = String::with_capacity(text.len() + ends.len());
    for (line, crlf) in text.split_inclusive('\n').zip(ends) {
        match line.strip_suffix('\n') {
            Some(l) if crlf => {
                out.push_str(l);
                out.push_str("\r\n");
            }
            _ => out.push_str(line),
        }
    }
    out
}

/// Conflict blocks still marked in a text (hand-edited results). Any marker line left counts —
/// "<<<<<<<", "|||||||", "=======" or ">>>>>>>" — so deleting only the opening line still
/// leaves the block unresolved: the most of any one kind.
#[cfg(test)]
pub fn marker_count(text: &str) -> usize {
    markers_beyond(text, &[0; 4], SIZE)
}

/// What git's markers are made of: ours, base, the middle, the end.
const MARKERS: [char; 4] = ['<', '|', '=', '>'];
/// Their usual length.
const SIZE: usize = 7;

/// Marker lines in `text`, per kind (in `MARKERS` order).
fn marker_kinds(text: &str, n: usize) -> [usize; 4] {
    MARKERS.map(|m| text.lines().filter(|l| marker(l, m, n)).count())
}

/// Like `marker_count`, but only the marker lines beyond `known` of each kind (lines that
/// belong to the file itself, such as a Markdown "=======" underline).
fn markers_beyond(text: &str, known: &[usize; 4], n: usize) -> usize {
    marker_kinds(text, n).iter().zip(known).map(|(n, k)| n.saturating_sub(*k)).max().unwrap_or(0)
}

/// Marker-like lines that are the file's own content ("|||||||" and "=======" only): in the common
/// text and inside the sides. A text with an opening or closing marker is what is left of a block,
/// so its "=======" may be git's and is not counted.
fn own_marks(segs: &[Seg], n: usize, cuts: &[Option<usize>]) -> [usize; 4] {
    let own = |t: &str| if edge_marks(t, n) > 0 { [0; 4] } else { marker_kinds(t, n) };
    let mut known = cuts.iter().map(Option::is_some);
    let mut all = [0; 4];
    for s in segs {
        let k = match s {
            Seg::Same(t) => own(t),
            // The same heading is usually on both sides (and in the base): once in the result.
            Seg::Conflict { ours, theirs, .. } => {
                let (o, mut t) = (own(ours), own(theirs));
                // The split is at the first "=======", so with a heading also in ours or the base
                // theirs holds that one or git's as well as its own.
                if !known.next().unwrap_or(false) {
                    t[2] = t[2].div_ceil(2);
                }
                std::array::from_fn(|i| o[i].max(t[i]))
            }
        };
        for (a, n) in all.iter_mut().zip(k) {
            *a += n;
        }
    }
    all
}

/// Blocks opened or closed in `text`, whichever is more.
fn edge_marks(text: &str, n: usize) -> usize {
    let k = marker_kinds(text, n);
    k[0].max(k[3])
}

/// Markers left in the common text: `parse` keeps a block that never closes as it was, and one
/// that lost its opening line (or was nested in another) leaves its end there.
fn stray_marks(segs: &[Seg], n: usize) -> usize {
    segs.iter().map(|s| if let Seg::Same(t) = s { edge_marks(t, n) } else { 0 }).sum()
}

/// Markers inside the text the picks take: a block nested in another, still to fix by hand.
fn nested_marks(segs: &[Seg], n: usize) -> usize {
    segs.iter()
        .map(|s| match s {
            Seg::Conflict { ours, theirs, merged, pick, .. } => match pick {
                Pick::None => 0,
                Pick::Ours => edge_marks(ours, n),
                Pick::Theirs => edge_marks(theirs, n),
                Pick::Both | Pick::BothRev => edge_marks(ours, n) + edge_marks(theirs, n),
                Pick::Auto => edge_marks(merged.as_deref().unwrap_or_default(), n),
            },
            Seg::Same(_) => 0,
        })
        .sum()
}

/// The git answer's output, or its error text when it failed.
fn git_out(r: Result<serde_json::Value, String>) -> Result<String, String> {
    let v = r?;
    if v["code"].as_i64() == Some(0) {
        return Ok(v["stdout"].as_str().unwrap_or("").to_string());
    }
    let e = v["stderr"].as_str().unwrap_or("").trim();
    Err(if e.is_empty() { format!("git: {}", v["code"]) } else { e.to_string() })
}

/// Our and their object ids (stages 2 and 3) in the output of `git ls-files -u -z` for one file.
fn parse_stages(out: &str) -> [Option<String>; 2] {
    let mut sides = [None, None];
    for rec in out.split('\0') {
        // "<mode> <object> <stage>\t<path>"
        let head = rec.split('\t').next().unwrap_or("");
        let mut it = head.split(' ').skip(1);
        if let (Some(sha), Some(stage)) = (it.next(), it.next()) {
            match stage {
                "2" => sides[0] = Some(sha.to_string()),
                "3" => sides[1] = Some(sha.to_string()),
                _ => {}
            }
        }
    }
    sides
}

/// An object's size in the output of `git cat-file --batch-check` ("<object> blob <size>").
fn parse_size(out: &str, sha: &str) -> Option<u64> {
    out.lines().find_map(|l| l.strip_prefix(sha)?.strip_prefix(" blob ")?.trim().parse().ok())
}

/// The git commands that resolve `path` with `take`. `has`: whether our / their side still has
/// the file; `on_disk`: whether it is in the working tree.
fn take_cmds(path: &str, take: Take, has: [bool; 2], on_disk: bool) -> Vec<Vec<String>> {
    // Literal: `[id].png` is also a pattern.
    let lit = format!(":(literal){path}");
    let cmd = |a: &[&str]| a.iter().map(|s| s.to_string()).chain([lit.clone()]).collect::<Vec<_>>();
    let add = cmd(&["add", "--"]);
    let (mine, other, flag) = match take {
        Take::Disk => return vec![add],
        Take::Ours => (has[0], has[1], "--ours"),
        Take::Theirs => (has[1], has[0], "--theirs"),
    };
    if !mine {
        vec![cmd(&["rm", "-q", "-f", "--"])]
    } else if !other && on_disk {
        // Git left the surviving version in place: a checkout would drop edits made to it since.
        vec![add]
    } else {
        vec![cmd(&["checkout", flag, "--"]), add]
    }
}

/// The commit being merged, rebased or picked, shortened; "" when git does not say.
fn theirs_ref(repo: &std::path::Path) -> String {
    ["MERGE_HEAD", "REBASE_HEAD", "CHERRY_PICK_HEAD", "REVERT_HEAD"].iter().find_map(|f| std::fs::read_to_string(repo.join(".git").join(f)).ok()).map(|s| s.trim().chars().take(8).collect()).unwrap_or_default()
}

/// Reads a conflicted file as text: refuses binary files (a NUL byte, as git decides) and text
/// that is not UTF-8, with a message saying what to do instead.
fn read_text(full: &std::path::Path) -> Result<String, String> {
    let bytes = std::fs::read(full).map_err(|e| format!("{}: {e}", full.display()))?;
    if bytes.contains(&0) {
        return Err(crate::i18n::tf(format!("{} là file nhị phân: không gộp từng dòng được. Hãy chọn bản của mình / của họ từ menu chuột phải của file.", full.display())));
    }
    String::from_utf8(bytes).map_err(|_| crate::i18n::tf(format!("{} không phải văn bản UTF-8: trình gộp không mở được mà không làm hỏng ký tự. Hãy sửa bằng trình soạn thảo khác hoặc chọn bản của mình / của họ từ menu chuột phải.", full.display())))
}

/// Why `read_text` refused a file, when one side of it can be taken whole; None for a file that
/// cannot be read at all (no permission, a directory).
fn whole_reason(full: &std::path::Path) -> Option<Why> {
    match std::fs::read(full) {
        Ok(b) if b.contains(&0) => Some(Why::Binary),
        Ok(_) => Some(Why::NotUtf8),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Some(Why::Missing),
        Err(_) => None,
    }
}

/// Line ends to write back: CRLF when most line ends in the file were CRLF, so a file with a
/// few stray CRLF lines is not turned into an all-CRLF file.
fn crlf_mostly(raw: &str) -> bool {
    let crlf = raw.matches("\r\n").count();
    crlf > 0 && crlf * 2 >= raw.matches('\n').count()
}

/// The conflict after (or before) `cur` among `total`, going round at the ends.
fn step(cur: usize, total: usize, forward: bool) -> usize {
    match total {
        0 => 0,
        _ if forward => (cur + 1) % total,
        _ => (cur + total - 1) % total,
    }
}

/// The next conflict without a pick after `from` (going round), if any other is left.
fn next_open(picks: &[Pick], from: usize) -> Option<usize> {
    let n = picks.len();
    (1..n).map(|k| (from + k) % n).find(|&i| picks[i] == Pick::None)
}

/// Line ranges of `a` replaced in `b`: (a start, a end, b start, b end), in order, from a
/// longest-common-subsequence walk. None when the sides are too long to compare cheaply.
fn hunks(a: &[&str], b: &[&str]) -> Option<Vec<(usize, usize, usize, usize)>> {
    let (n, m) = (a.len(), b.len());
    if (n + 1).saturating_mul(m + 1) > 1_000_000 {
        return None;
    }
    // lcs[i][j]: the longest common run of a[i..] and b[j..].
    let w = m + 1;
    let mut lcs = vec![0u32; (n + 1) * w];
    for i in (0..n).rev() {
        for j in (0..m).rev() {
            lcs[i * w + j] = if a[i] == b[j] { lcs[(i + 1) * w + j + 1] + 1 } else { lcs[(i + 1) * w + j].max(lcs[i * w + j + 1]) };
        }
    }
    let (mut i, mut j, mut out) = (0, 0, Vec::new());
    let mut open: Option<(usize, usize)> = None;
    while i < n || j < m {
        if i < n && j < m && a[i] == b[j] {
            if let Some((si, sj)) = open.take() {
                out.push((si, i, sj, j));
            }
            i += 1;
            j += 1;
            continue;
        }
        open.get_or_insert((i, j));
        if j >= m || (i < n && lcs[(i + 1) * w + j] >= lcs[i * w + j + 1]) {
            i += 1;
        } else {
            j += 1;
        }
    }
    if let Some((si, sj)) = open {
        out.push((si, n, sj, m));
    }
    Some(out)
}

/// A conflict block merged line by line: the same text on both sides, one side unchanged from
/// the base, or (with a base section, as diff3 / zdiff3 write) changes on each side that touch
/// different base lines. None when the changes overlap, or meet at an insertion where the order
/// would be a guess.
pub fn auto_merge(ours: &str, base: Option<&str>, theirs: &str) -> Option<String> {
    if ours == theirs {
        return Some(ours.to_string());
    }
    let b = base?;
    if ours == b {
        return Some(theirs.to_string());
    }
    if theirs == b {
        return Some(ours.to_string());
    }
    let (bl, ol, tl): (Vec<&str>, Vec<&str>, Vec<&str>) = (b.split_inclusive('\n').collect(), ours.split_inclusive('\n').collect(), theirs.split_inclusive('\n').collect());
    let ho = hunks(&bl, &ol)?;
    let ht = hunks(&bl, &tl)?;
    // Each change as (base start, base end, new lines).
    let mut all: Vec<(usize, usize, &[&str])> = ho.iter().map(|&(s, e, x, y)| (s, e, &ol[x..y])).collect();
    for &(s2, e2, x, y) in &ht {
        let new = &tl[x..y];
        let mut same = false;
        for &(s1, e1, other) in &all[..ho.len()] {
            if (s1, e1) == (s2, e2) && other == new {
                same = true;
            } else if s1 == e1 || s2 == e2 {
                // An insertion next to or inside the other side's change: order unknown.
                if s1 <= e2 && s2 <= e1 {
                    return None;
                }
            } else if s1 < e2 && s2 < e1 {
                return None;
            }
        }
        if !same {
            all.push((s2, e2, new));
        }
    }
    all.sort_by_key(|&(s, e, _)| (s, e));
    let mut out = String::new();
    let mut pos = 0;
    for (s, e, new) in all {
        out.extend(bl[pos..s].iter().copied());
        out.extend(new.iter().copied());
        pos = e;
    }
    out.extend(bl[pos..].iter().copied());
    Some(out)
}

/// Per line of `a`, whether it is not in `b` (longest-common-subsequence walk). Empty when the
/// sides are too long to compare, or when every line differs (nothing to point out).
fn changed_lines(a: &[&str], b: &[&str]) -> Vec<bool> {
    let Some(h) = hunks(b, a) else { return Vec::new() };
    let mut out = vec![false; a.len()];
    for (_, _, x, y) in h {
        out[x..y].fill(true);
    }
    if out.iter().all(|c| *c) {
        return Vec::new();
    }
    out
}

/// The lines each side changed: against the base when the block has one (diff3), else against
/// the other side.
fn side_changes(ours: &str, base: Option<&str>, theirs: &str) -> (Vec<bool>, Vec<bool>) {
    let (o, t): (Vec<&str>, Vec<&str>) = (ours.split_inclusive('\n').collect(), theirs.split_inclusive('\n').collect());
    match base {
        Some(b) => {
            let b: Vec<&str> = b.split_inclusive('\n').collect();
            (changed_lines(&o, &b), changed_lines(&t, &b))
        }
        None => (changed_lines(&o, &t), changed_lines(&t, &o)),
    }
}

/// A side whose every line differs has no line marks (see `changed_lines`). Next to marked words
/// that would make its other lines look unchanged, so then all are marked.
fn mark_all(marks: &mut Vec<bool>, words: &Words) {
    if marks.is_empty() && !words.is_empty() {
        *marks = vec![true; words.len()];
    }
}

/// Sides longer than this get no word marks: nobody reads them word by word.
const WORDS_MAX: usize = 200_000;

/// The changed parts inside the lines of `new` that are an edited form of a line of `old`; other
/// lines (new or rewritten ones) have none. Empty when no line has any.
fn changed_words(old: &str, new: &str) -> Words {
    use crate::tb_diff::engine;
    if old.len() + new.len() > WORDS_MAX {
        return Vec::new();
    }
    let d = engine::diff_texts(old, new, engine::Opts::default());
    let mut out = vec![Vec::new(); d.right.len()];
    for r in &d.rows {
        if let (engine::Kind::Mod, Some(l), Some(n)) = (r.kind, r.l, r.r) {
            let (a, b) = (&d.left[l as usize], &d.right[n as usize]);
            // Marking bits of two unrelated lines would only be noise.
            if engine::line_similarity(a, b, d.opts) >= 0.4 {
                out[n as usize] = engine::intra(a, b, false, d.opts).1;
            }
        }
    }
    if out.iter().all(Vec::is_empty) {
        return Vec::new();
    }
    out
}

/// The changed words of each side, compared like `side_changes`.
fn side_words(ours: &str, base: Option<&str>, theirs: &str) -> (Words, Words) {
    (changed_words(base.unwrap_or(theirs), ours), changed_words(base.unwrap_or(ours), theirs))
}

/// Which part of a conflict block a line of the result is in.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Zone {
    Plain,
    Marker,
    Ours,
    Base,
    Theirs,
}

/// Each line of `text` (with its line end) and its zone. "=======" outside a block is text.
fn zones(text: &str, n: usize) -> Vec<(Zone, &str)> {
    let mut at = Zone::Plain;
    text.split_inclusive('\n')
        .map(|line| {
            let next = match at {
                Zone::Plain if marker(line, MARKERS[0], n) => Some(Zone::Ours),
                Zone::Ours if marker(line, MARKERS[1], n) => Some(Zone::Base),
                Zone::Ours | Zone::Base if marker(line, MARKERS[2], n) => Some(Zone::Theirs),
                Zone::Theirs if marker(line, MARKERS[3], n) => Some(Zone::Plain),
                _ => None,
            };
            match next {
                Some(z) => {
                    at = z;
                    (Zone::Marker, line)
                }
                None => (at, line),
            }
        })
        .collect()
}

/// The result editor's text: the blocks still open stand out in the sides' colours.
fn result_job(text: &str, p: &Palette, font: egui::FontId, n: usize) -> egui::text::LayoutJob {
    let mut job = egui::text::LayoutJob::default();
    let tint = |c: Color32| c.gamma_multiply(if p.dark { 0.20 } else { 0.13 });
    let fmt = |color, background| egui::TextFormat { font_id: font.clone(), color, background, ..Default::default() };
    for (zone, line) in zones(text, n) {
        let f = match zone {
            Zone::Plain => fmt(p.fg, Color32::TRANSPARENT),
            Zone::Marker => fmt(ink(p, AMBER), tint(AMBER)),
            Zone::Ours => fmt(p.fg, tint(OURS)),
            Zone::Base => fmt(p.fg2, tint(p.fg3)),
            Zone::Theirs => fmt(p.fg, tint(THEIRS)),
        };
        job.append(line, 0.0, f);
    }
    job
}

/// How many lines of an unchanged run to show before and after its fold: only those next to a
/// conflict, so the run before the first one (or after the last) is folded from the file's end in.
fn fold_ends(first: bool, last: bool) -> (usize, usize) {
    (if first { 0 } else { 3 }, if last { 0 } else { 3 })
}

/// The next marker line at or after char `from` (going round to the first), as a char range
/// without its line end, to select in the result editor.
fn next_marker(text: &str, from: usize, n: usize) -> Option<(usize, usize)> {
    let (mut at, mut first) = (0, None);
    for line in text.split_inclusive('\n') {
        if MARKERS.iter().any(|m| marker(line, *m, n)) {
            let r = (at, at + line.trim_end_matches(['\n', '\r']).chars().count());
            if at >= from {
                return Some(r);
            }
            first.get_or_insert(r);
        }
        at += line.chars().count();
    }
    first
}

/// Each conflict's opening line in the text `segs` came from (1-based).
fn conflict_lines(segs: &[Seg]) -> Vec<usize> {
    let count = |t: &str| t.matches('\n').count();
    let mut line = 1;
    let mut out = Vec::new();
    for s in segs {
        match s {
            Seg::Same(t) => line += count(t),
            Seg::Conflict { ours, base, theirs, .. } => {
                out.push(line);
                line += 3 + count(ours) + count(theirs) + base.as_deref().map_or(0, |b| 1 + count(b));
            }
        }
    }
    out
}

impl Merge {
    pub fn open(repo: &str, path: &str) -> Result<Self, String> {
        let full = std::path::Path::new(repo).join(path.replace('/', std::path::MAIN_SEPARATOR_STR));
        // Outside a repository there are no sides to take a file from.
        let git = std::path::Path::new(repo).join(".git").exists();
        let (raw, why) = match read_text(&full) {
            Ok(raw) => (raw, Why::NoMarks),
            Err(e) => match whole_reason(&full) {
                Some(why) if git => (String::new(), why),
                _ => return Err(e),
            },
        };
        let mut m = Self::load(path, &raw, if git { marker_size(repo, path, &raw) } else { SIZE });
        m.full = full;
        m.repo = repo.to_string();
        if git {
            m.settle();
        }
        if git && m.stray == 0 && m.counts().1 == 0 {
            m.whole = Some(Whole { why, theirs_ref: theirs_ref(std::path::Path::new(repo)), step: Step::Start, sides: [None, None], go: None, error: None });
        }
        // Test switch: DEVSUITE_NATIVE_GIT_MERGE=picked | result opens with every conflict taken from ours / on the result tab.
        match std::env::var("DEVSUITE_NATIVE_GIT_MERGE").as_deref() {
            Ok("picked") => m.set_all(Pick::Ours),
            Ok("result") => m.result_tab = true,
            _ => {}
        }
        Ok(m)
    }

    #[cfg(test)]
    fn from_text(path: &str, raw: &str) -> Self {
        Self::load(path, raw, SIZE)
    }

    /// The editor for `raw`, whose markers are `size` characters long.
    fn load(path: &str, raw: &str, size: usize) -> Self {
        let crlf = crlf_mostly(raw);
        let bom = raw.starts_with('\u{feff}');
        let mut m = Self { path: path.to_string(), repo: String::new(), segs: Vec::new(), result: String::new(), manual: false, result_tab: false, crlf, cur: 0, scroll: false, ask: None, full: std::path::PathBuf::new(), disk: raw.to_string(), bom, base_marks: [0; 4], undo: Vec::new(), redo: Vec::new(), lines: Vec::new(), jump: false, stray: 0, unfolded: Default::default(), whole: None, heights: Vec::new(), heights_w: 0.0, size, cuts: Vec::new(), asked: Default::default(), rebase: false };
        m.reparse();
        m
    }

    /// The file as opened without its byte-order mark, which would hide a marker on line 1.
    fn body(&self) -> &str {
        self.disk.strip_prefix('\u{feff}').unwrap_or(&self.disk)
    }

    /// Reads the blocks from the file as opened, with the middles known now. The picks stay.
    fn reparse(&mut self) {
        let picks = self.picks();
        self.segs = parse(&self.body().replace("\r\n", "\n"), self.size, &self.cuts);
        let blocks = self.segs.iter_mut().filter_map(|s| if let Seg::Conflict { pick, .. } = s { Some(pick) } else { None });
        for (pick, was) in blocks.zip(picks) {
            *pick = was;
        }
        let total = self.counts().1;
        self.cuts.resize(total, None);
        self.base_marks = own_marks(&self.segs, self.size, &self.cuts);
        self.lines = conflict_lines(&self.segs);
        self.stray = stray_marks(&self.segs, self.size);
        self.heights.clear();
        self.rebuild();
    }

    fn block(&self, i: usize) -> Option<&Seg> {
        self.segs.iter().filter(|s| matches!(s, Seg::Conflict { .. })).nth(i)
    }

    /// Conflict `i` has several "=======" lines and which one is git's is not known.
    fn unsure(&self, i: usize) -> bool {
        self.cuts.get(i) == Some(&None) && matches!(self.block(i), Some(Seg::Conflict { theirs, .. }) if unsure_split(theirs, self.size))
    }

    /// Finds out which "=======" is git's in the blocks that have several, from the versions of
    /// the file in the index: each side of a block is a run of lines of its version.
    fn settle(&mut self) {
        let open: Vec<usize> = (0..self.cuts.len()).filter(|i| self.unsure(*i)).collect();
        if open.is_empty() {
            return;
        }
        let stage = |k: u8| git_text(&self.repo, &["cat-file", "blob", &format!(":{k}:{}", self.path)]).map(|t| t.replace("\r\n", "\n"));
        let [base, ours, theirs] = [stage(1), stage(2), stage(3)];
        let found: Vec<(usize, usize)> = open
            .into_iter()
            .filter_map(|i| {
                let seg = self.block(i)?;
                let before = if matches!(seg, Seg::Conflict { base: Some(_), .. }) { &base } else { &ours };
                proved(&middles(seg, self.size), before.as_deref()?, theirs.as_deref()?).map(|k| (i, k))
            })
            .collect();
        for (i, k) in &found {
            self.cuts[*i] = Some(*k);
        }
        if !found.is_empty() {
            self.reparse();
        }
    }

    /// The user's answer: "=======" number `k` parts conflict `i`. A pick of it was about other text.
    fn set_cut(&mut self, i: usize, k: usize) {
        if i >= self.cuts.len() || (self.cuts[i] == Some(k) && !self.manual) {
            return;
        }
        self.push_undo();
        self.cuts[i] = Some(k);
        self.asked.insert(i);
        if let Some(Seg::Conflict { pick, .. }) = self.segs.iter_mut().filter(|s| matches!(s, Seg::Conflict { .. })).nth(i) {
            *pick = Pick::None;
        }
        self.reparse();
        self.cur = i;
    }

    /// The picks now, with the result text when it was edited by hand.
    fn snap(&self) -> Snap {
        Snap { picks: self.picks(), manual: self.manual.then(|| self.result.clone()), cur: self.cur, cuts: self.cuts.clone() }
    }

    /// Remembers the picks (and a hand-edited result) before a change, for Ctrl+Z. A new change
    /// ends the redo chain.
    fn push_undo(&mut self) {
        let snap = self.snap();
        push_capped(&mut self.undo, snap);
        self.redo.clear();
    }

    /// Steps back one pick change (bringing back a hand-edited result it replaced). The state
    /// left, hand edits included, goes to Ctrl+Y so nothing typed is lost.
    fn undo(&mut self) -> bool {
        let Some(s) = self.undo.pop() else { return false };
        let now = self.snap();
        push_capped(&mut self.redo, now);
        self.restore(s);
        true
    }

    /// Steps forward again after Ctrl+Z.
    fn redo(&mut self) -> bool {
        let Some(s) = self.redo.pop() else { return false };
        let now = self.snap();
        push_capped(&mut self.undo, now);
        self.restore(s);
        true
    }

    fn restore(&mut self, s: Snap) {
        if s.cuts != self.cuts {
            self.cuts = s.cuts;
            self.reparse();
        }
        let mut it = s.picks.into_iter();
        for seg in &mut self.segs {
            if let Seg::Conflict { pick, .. } = seg {
                *pick = it.next().unwrap_or(Pick::None);
            }
        }
        match s.manual {
            Some(t) => {
                self.result = t;
                self.manual = true;
            }
            None => self.rebuild(),
        }
        self.cur = s.cur;
        self.scroll = true;
    }

    /// Conflict `i` has a line-by-line merge to take.
    fn can_auto(&self, i: usize) -> bool {
        self.block(i).is_some_and(|s| matches!(s, Seg::Conflict { merged: Some(_), .. }))
    }

    /// Open conflicts that merge cleanly line by line (see `auto_merge`).
    fn simple_count(&self) -> usize {
        self.segs.iter().filter(|s| matches!(s, Seg::Conflict { pick: Pick::None, merged: Some(_), .. })).count()
    }

    /// Takes the line-by-line merge for every open conflict that has one, as one undo step.
    fn set_simple(&mut self) -> usize {
        let n = self.simple_count();
        if n == 0 {
            return 0;
        }
        self.push_undo();
        for s in &mut self.segs {
            if let Seg::Conflict { pick: pick @ Pick::None, merged: Some(_), .. } = s {
                *pick = Pick::Auto;
            }
        }
        self.rebuild();
        if self.picks().get(self.cur) != Some(&Pick::None) {
            if let Some(n) = next_open(&self.picks(), self.cur) {
                self.cur = n;
                self.scroll = true;
            }
        }
        n
    }

    /// The next conflict without a pick, after the current one.
    fn go_open(&mut self) -> bool {
        let picks = self.picks();
        let from = self.cur.min(picks.len().saturating_sub(1));
        let n = if picks.get(from) == Some(&Pick::None) && next_open(&picks, from).is_none() { Some(from) } else { next_open(&picks, from) };
        match n {
            Some(n) => {
                self.cur = n;
                self.scroll = true;
                self.result_tab = false;
                true
            }
            None => false,
        }
    }

    /// The file was changed (or removed) by something else since it was opened.
    fn changed_on_disk(&self) -> bool {
        if self.full.as_os_str().is_empty() {
            return false;
        }
        std::fs::read_to_string(&self.full).map_or(true, |now| now != self.disk)
    }

    /// Starts over from the file as it is on disk now.
    fn reload(&mut self) -> Result<(), String> {
        let raw = read_text(&self.full)?;
        let git = std::path::Path::new(&self.repo).join(".git").exists();
        let mut m = Self::load(&self.path, &raw, if git { marker_size(&self.repo, &self.path, &raw) } else { SIZE });
        m.full = std::mem::take(&mut self.full);
        m.repo = std::mem::take(&mut self.repo);
        m.rebase = self.rebase;
        if git {
            m.settle();
        }
        *self = m;
        Ok(())
    }

    /// Save, asking first when lines that may be markers are left or the file changed on disk
    /// meanwhile.
    fn save(&mut self) -> Option<Out> {
        if self.remaining() > 0 {
            self.ask = Some(Ask::Marks);
            return None;
        }
        self.save_checked()
    }

    fn save_checked(&mut self) -> Option<Out> {
        if self.changed_on_disk() {
            self.ask = Some(Ask::Disk);
            None
        } else {
            Some(Out::Save(self.final_text()))
        }
    }

    fn picks(&self) -> Vec<Pick> {
        self.segs.iter().filter_map(|s| if let Seg::Conflict { pick, .. } = s { Some(*pick) } else { None }).collect()
    }

    fn counts(&self) -> (usize, usize) {
        let picks = self.picks();
        (picks.iter().filter(|p| **p != Pick::None).count(), picks.len())
    }

    /// Conflicts not resolved yet: unpicked ones (and unclosed blocks), or the marked blocks left
    /// in a hand-edited result.
    fn remaining(&self) -> usize {
        if self.manual {
            markers_beyond(&self.result, &self.base_marks, self.size)
        } else {
            self.picks().iter().filter(|p| **p == Pick::None).count() + self.stray + nested_marks(&self.segs, self.size)
        }
    }

    /// Saving is refused: conflicts are open, or a hand-edited result has "<<<<<<<" or ">>>>>>>"
    /// left. With only "=======" or "|||||||" lines left, which may be the file's own, `save` asks.
    fn blocked(&self) -> bool {
        if self.manual { edge_marks(&self.result, self.size) > 0 } else { self.remaining() > 0 }
    }

    /// Something would be lost by leaving: a pick made or the result edited by hand.
    pub fn dirty(&self) -> bool {
        self.manual || self.picks().iter().any(|p| *p != Pick::None)
    }

    /// Picks `p` for every conflict but those whose sides are not known (see `unsure`).
    fn set_all(&mut self, p: Pick) {
        let now = self.picks();
        let want: Vec<Pick> = now.iter().enumerate().map(|(i, x)| if p != Pick::None && self.unsure(i) { *x } else { p }).collect();
        if !self.manual && now == want {
            return;
        }
        self.push_undo();
        let mut want = want.into_iter();
        for s in &mut self.segs {
            if let Seg::Conflict { pick, .. } = s {
                *pick = want.next().unwrap_or(p);
            }
        }
        self.rebuild();
    }

    /// Sets (or, when it is already set, clears) conflict `i`'s pick, then moves on to the next
    /// conflict still open.
    fn set_one(&mut self, i: usize, p: Pick) {
        let mut picked = false;
        // Only a block that merges cleanly has an automatic result to take.
        let ok = self.segs.iter().filter(|s| matches!(s, Seg::Conflict { .. })).nth(i).is_some_and(|s| p != Pick::Auto || matches!(s, Seg::Conflict { merged: Some(_), .. }));
        if !ok {
            return;
        }
        self.push_undo();
        if let Some(Seg::Conflict { pick, .. }) = self.segs.iter_mut().filter(|s| matches!(s, Seg::Conflict { .. })).nth(i) {
            *pick = if *pick == p { Pick::None } else { p };
            picked = *pick != Pick::None;
        }
        self.rebuild();
        self.cur = i;
        if picked {
            if let Some(n) = next_open(&self.picks(), i) {
                self.cur = n;
                self.scroll = true;
            }
        }
    }

    /// Runs `a` now, or asks first when it would throw away hand edits (or unsaved work, for Back).
    fn request(&mut self, a: Ask) -> Option<Out> {
        let ask = match a {
            Ask::Back => self.dirty(),
            Ask::Drop(_) => true,
            _ => self.manual,
        };
        if ask {
            self.ask = Some(a);
            None
        } else {
            self.apply(a)
        }
    }

    fn apply(&mut self, a: Ask) -> Option<Out> {
        match a {
            Ask::All(p) => self.set_all(p),
            Ask::One(i, p) => self.set_one(i, p),
            Ask::Back => return Some(Out::Close),
            Ask::Disk => return Some(Out::Save(self.final_text())),
            Ask::Marks => return self.save_checked(),
            Ask::Simple => {
                self.set_simple();
            }
            Ask::Cut(i, k) => self.set_cut(i, k),
            Ask::Drop(ours) => {
                if let Some(w) = &mut self.whole {
                    w.go = Some(if ours { Take::Ours } else { Take::Theirs });
                }
            }
        }
        None
    }

    fn go(&mut self, forward: bool) {
        let total = self.counts().1;
        self.cur = step(self.cur.min(total.saturating_sub(1)), total, forward);
        self.scroll = true;
        self.result_tab = false;
    }

    fn rebuild(&mut self) {
        self.result = build(&self.segs, self.size);
        self.manual = false;
    }

    /// The result of the picks with every line ended as in the file opened, which may mix line
    /// ends (ours CRLF, theirs LF).
    fn exact(&self) -> String {
        let mut raw = split(self.body(), self.size, &self.cuts);
        // The same blocks as `segs`: line ends do not change what is a marker.
        for (r, s) in raw.iter_mut().zip(&self.segs) {
            if let (Seg::Conflict { ours, base, theirs, merged, pick, .. }, Seg::Conflict { merged: want, pick: now, .. }) = (r, s) {
                *pick = *now;
                if let (Pick::Auto, Some(want)) = (*now, want) {
                    let same = auto_merge(ours, base.as_deref(), theirs).filter(|t| t.replace("\r\n", "\n") == *want);
                    *merged = Some(same.unwrap_or_else(|| with_ends(want, ours, self.crlf)));
                }
            }
        }
        build_with(&raw, if self.crlf { "\r\n" } else { "\n" }, self.size)
    }

    fn final_text(&self) -> String {
        let exact = self.exact();
        // A hand edit may have pasted CRLF text: normalise first so no line gets "\r\r\n".
        let text = if self.manual { with_ends(&self.result.replace("\r\n", "\n"), &exact, self.crlf) } else { exact };
        if self.bom {
            format!("\u{feff}{text}")
        } else {
            text
        }
    }
}

fn push_capped(stack: &mut Vec<Snap>, s: Snap) {
    stack.push(s);
    if stack.len() > UNDO_MAX {
        stack.remove(0);
    }
}

/// Alt+digit picks for the current conflict.
const PICK_KEYS: [(egui::Key, Pick); 4] = [(egui::Key::Num1, Pick::Ours), (egui::Key::Num2, Pick::Theirs), (egui::Key::Num3, Pick::Both), (egui::Key::Num4, Pick::BothRev)];

/// The editor's shortcuts: (keys, what they do).
fn key_help() -> [(&'static str, &'static str); 9] {
    [
        ("F7 / Alt+↓", crate::i18n::t("Xung đột sau")),
        ("Shift+F7 / Alt+↑", crate::i18n::t("Xung đột trước")),
        ("F8", crate::i18n::t("Xung đột chưa chọn tiếp theo")),
        ("Ctrl+Z", crate::i18n::t("Hoàn tác lựa chọn vừa rồi")),
        ("Ctrl+Y / Ctrl+Shift+Z", crate::i18n::t("Làm lại lựa chọn vừa hoàn tác")),
        ("Alt+1 / Alt+2", crate::i18n::t("Lấy của mình / của họ cho xung đột đang chọn")),
        ("Alt+3 / Alt+4", crate::i18n::t("Lấy cả hai (mình trước / họ trước)")),
        ("Alt+5", crate::i18n::t("Tự gộp xung đột đang chọn (khi hai bên sửa các dòng khác nhau)")),
        ("Ctrl+S", crate::i18n::t("Lưu & đánh dấu đã giải quyết")),
    ]
}

fn keys_card(ui: &mut egui::Ui, p: &Palette, rebase: bool) {
    ui.label(RichText::new(crate::i18n::t("Phím tắt")).family(crate::theme::semibold()));
    ui.add_space(4.0);
    egui::Grid::new("merge-keys").num_columns(2).spacing([14.0, 5.0]).show(ui, |ui| {
        for (keys, what) in key_help() {
            let what = match keys {
                "Alt+1 / Alt+2" if rebase => crate::i18n::t("Lấy nền mới / commit đang áp dụng cho xung đột đang chọn"),
                "Alt+3 / Alt+4" if rebase => crate::i18n::t("Lấy cả hai (nền mới trước / commit trước)"),
                _ => what,
            };
            ui.label(RichText::new(keys).monospace().size(12.0).color(p.accent));
            ui.label(RichText::new(what).size(12.5).color(p.fg2));
            ui.end_row();
        }
    });
}

const OURS: Color32 = Color32::from_rgb(0x2e, 0xa0, 0x43);
const THEIRS: Color32 = Color32::from_rgb(0x38, 0x8b, 0xfd);
const BOTH: Color32 = Color32::from_rgb(0x89, 0x57, 0xe5);
const AMBER: Color32 = Color32::from_rgb(0xd2, 0x99, 0x22);
const AUTO: Color32 = Color32::from_rgb(0x1f, 0x9e, 0x9e);

fn pick_color(p: Pick) -> Color32 {
    match p {
        Pick::Ours => OURS,
        Pick::Theirs => THEIRS,
        Pick::Both | Pick::BothRev => BOTH,
        Pick::Auto => AUTO,
        Pick::None => AMBER,
    }
}

/// `rebase`: see `Merge::rebase`.
fn pick_label(p: Pick, rebase: bool) -> &'static str {
    match p {
        Pick::Ours if rebase => crate::i18n::t("Nền mới (ours)"),
        Pick::Theirs if rebase => crate::i18n::t("Commit đang áp dụng (theirs)"),
        Pick::BothRev if rebase => crate::i18n::t("Cả hai (commit trước)"),
        Pick::Ours => crate::i18n::t("Của mình"),
        Pick::Theirs => crate::i18n::t("Của họ"),
        Pick::Both => crate::i18n::t("Cả hai"),
        Pick::BothRev => crate::i18n::t("Cả hai (họ trước)"),
        Pick::Auto => crate::i18n::t("Tự gộp"),
        Pick::None => crate::i18n::t("Chưa chọn"),
    }
}

/// A 30 px toggle button in a side's colour: outlined, filled while chosen.
fn pick_btn(ui: &mut egui::Ui, p: &Palette, label: &str, color: Color32, on: bool) -> egui::Response {
    let font = egui::FontId::new(12.5, crate::theme::semibold());
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(pick_w(ui, label), 30.0), egui::Sense::click());
    let (h, _) = kit::anim(ui, &resp);
    let fill = if on { color } else { color.gamma_multiply(0.06 + 0.12 * h) };
    ui.painter().rect(rect, 7.0, fill, Stroke::new(1.0, if on { color } else { color.gamma_multiply(0.55 + 0.45 * h) }), egui::StrokeKind::Inside);
    ui.painter().text(rect.center(), egui::Align2::CENTER_CENTER, label, font, if on { Color32::WHITE } else { kit::mix(p.fg, color, 0.55) });
    resp
}

/// The width `pick_btn` takes for `label`, to decide whether a row of them fits.
fn pick_w(ui: &egui::Ui, label: &str) -> f32 {
    let font = egui::FontId::new(12.5, crate::theme::semibold());
    ui.fonts_mut(|f| f.layout_no_wrap(label.to_string(), font, Color32::WHITE).size().x) + 22.0
}

/// A side's colour for text: as is on a dark background, deepened towards the text colour on a
/// light one (amber, green and teal on white are too faint to read at 11–12 px).
fn ink(p: &Palette, c: Color32) -> Color32 {
    if p.dark {
        c
    } else {
        kit::mix(c, p.fg, 0.35)
    }
}

/// A small rounded label: text on a tint of `color`.
fn chip(ui: &mut egui::Ui, p: &Palette, text: &str, color: Color32) -> egui::Response {
    // Painted, not a Frame: in a row a Frame's inside is as tall as a control, and the label then
    // looks like one more button.
    let galley = ui.painter().layout_no_wrap(text.to_string(), egui::FontId::new(11.5, crate::theme::semibold()), ink(p, color));
    let (r, resp) = ui.allocate_exact_size(egui::vec2(galley.size().x + 16.0, 22.0), egui::Sense::hover());
    ui.painter().rect_filled(r, 11.0, color.gamma_multiply(0.16));
    ui.painter().galley(r.center() - galley.size() / 2.0, galley, p.fg);
    resp
}

/// The width of one line of `text`.
fn text_w(ui: &egui::Ui, text: &str, font: egui::FontId) -> f32 {
    ui.fonts_mut(|f| f.layout_no_wrap(text.to_string(), font, Color32::WHITE).size().x)
}

/// The undo arrow (mirrored for redo) `size` wide around `at`, as its head and its curved tail.
/// Drawn here: the icon set has neither.
fn turn_arrow(at: egui::Pos2, size: f32, redo: bool) -> [Vec<egui::Pos2>; 2] {
    let pt = |x: f32, y: f32| at + egui::vec2(if redo { 12.0 - x } else { x - 12.0 }, y - 12.0) * (size / 24.0);
    let mut tail = vec![pt(4.0, 9.0)];
    tail.extend((0..=12).map(|k| {
        let a = (k as f32 / 12.0 - 0.5) * std::f32::consts::PI;
        pt(14.5 + 5.5 * a.cos(), 14.5 + 5.5 * a.sin())
    }));
    tail.push(pt(11.0, 20.0));
    [vec![pt(9.0, 14.0), pt(4.0, 9.0), pt(9.0, 4.0)], tail]
}

/// The undo / redo button, as tall as the buttons beside it.
fn turn_btn(ui: &mut egui::Ui, p: &Palette, redo: bool, name: &'static str) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(egui::Vec2::splat(30.0), egui::Sense::click());
    let enabled = ui.is_enabled();
    let (h, _) = kit::anim(ui, &resp);
    ui.painter().rect_filled(rect, 7.0, p.fg2.gamma_multiply(0.16 * h));
    kit::focus_ring(ui, p, &resp, rect, 7.0);
    let line = Stroke::new(1.4, kit::mix(p.fg2, p.fg, h));
    ui.painter().extend(turn_arrow(rect.center(), 16.0, redo).map(|pts| egui::Shape::line(pts, line)));
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, enabled, name));
    resp
}

/// One of the header's bulk actions.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Bulk {
    Ours,
    Theirs,
    Clear,
    /// Take the line-by-line merges: how many there are.
    Simple(usize),
    Undo,
    Redo,
}

/// The bulk actions that apply now, in reading order.
fn bulk_items(m: &Merge, done: usize) -> Vec<Bulk> {
    let mut v = vec![Bulk::Ours, Bulk::Theirs];
    if done > 0 {
        v.push(Bulk::Clear);
    }
    let simple = m.simple_count();
    if simple > 0 {
        v.push(Bulk::Simple(simple));
    }
    v.extend([Bulk::Undo, Bulk::Redo]);
    v
}

/// A bulk pick's label and colour; None for the undo / redo icon buttons.
fn bulk_text(b: Bulk, rebase: bool) -> Option<(String, Color32)> {
    match b {
        Bulk::Ours if rebase => Some((crate::i18n::t("Lấy hết nền mới").to_string(), OURS)),
        Bulk::Theirs if rebase => Some((crate::i18n::t("Lấy hết commit đang áp dụng").to_string(), THEIRS)),
        Bulk::Ours => Some((crate::i18n::t("Lấy hết của mình").to_string(), OURS)),
        Bulk::Theirs => Some((crate::i18n::t("Lấy hết của họ").to_string(), THEIRS)),
        Bulk::Clear => Some((crate::i18n::t("Bỏ chọn hết").to_string(), AMBER)),
        Bulk::Simple(n) => Some((crate::i18n::tf(format!("Tự gộp {n} xung đột")), AUTO)),
        Bulk::Undo | Bulk::Redo => None,
    }
}

/// The room a row of bulk actions takes (8 px apart).
fn bulk_width(ui: &egui::Ui, items: &[Bulk], rebase: bool) -> f32 {
    items.iter().map(|b| bulk_text(*b, rebase).map_or(30.0, |(l, _)| pick_w(ui, &l)) + 8.0).sum()
}

fn bulk_ui(ui: &mut egui::Ui, p: &Palette, m: &mut Merge, b: Bulk) {
    if let Bulk::Undo | Bulk::Redo = b {
        let redo = b == Bulk::Redo;
        let can = if redo { !m.redo.is_empty() } else { !m.undo.is_empty() };
        let (tip, off) = if redo {
            (crate::i18n::t("Làm lại lựa chọn vừa hoàn tác (Ctrl+Y)"), crate::i18n::t("Chưa hoàn tác gì để làm lại"))
        } else {
            (crate::i18n::t("Hoàn tác lựa chọn vừa rồi (Ctrl+Z)"), crate::i18n::t("Chưa có lựa chọn nào để hoàn tác"))
        };
        // Not add_enabled_ui: its child ui cannot move to the next row when the buttons wrap.
        let r = ui.add_enabled(can, |ui: &mut egui::Ui| turn_btn(ui, p, redo, tip)).on_hover_text(tip).on_disabled_hover_text(format!("{tip}\n{off}"));
        if r.clicked() {
            if redo {
                m.redo();
            } else {
                m.undo();
            }
        }
        return;
    }
    let Some((label, c)) = bulk_text(b, m.rebase) else { return };
    let (tip, ask) = match b {
        Bulk::Ours if m.rebase => (crate::i18n::t("Khi rebase, git gọi branch mà các commit được xếp lên là ours"), Ask::All(Pick::Ours)),
        Bulk::Theirs if m.rebase => (crate::i18n::t("Khi rebase, git gọi commit của branch đang được rebase là theirs"), Ask::All(Pick::Theirs)),
        Bulk::Ours => (crate::i18n::t("Chọn bản của mình cho mọi xung đột"), Ask::All(Pick::Ours)),
        Bulk::Theirs => (crate::i18n::t("Chọn bản của họ cho mọi xung đột"), Ask::All(Pick::Theirs)),
        Bulk::Clear => (crate::i18n::t("Bỏ mọi lựa chọn, trả các xung đột về chưa chọn"), Ask::All(Pick::None)),
        _ => (crate::i18n::t("Gộp từng dòng các xung đột mà hai bên giống nhau, một bên không đổi so với bản gốc, hoặc hai bên sửa các dòng khác nhau. Các xung đột còn lại để bạn chọn."), Ask::Simple),
    };
    if pick_btn(ui, p, &label, c, false).on_hover_text(tip).clicked() {
        let _ = m.request(ask);
        if matches!(ask, Ask::All(k) if k != Pick::None) && (0..m.cuts.len()).any(|i| m.unsure(i)) {
            kit::toast(ui.ctx(), kit::Kind::Info, crate::i18n::t("Có khối chưa rõ chỗ tách hai bên nên được để lại: chọn dòng ======= trong khối đó."));
        }
    }
}

/// A conflict card's pick buttons, in reading order (Auto only when the block merges cleanly).
fn card_picks(auto: bool) -> Vec<Pick> {
    let mut v = vec![Pick::Ours, Pick::Theirs, Pick::Both, Pick::BothRev];
    if auto {
        v.push(Pick::Auto);
    }
    v
}

/// One pick button on a conflict card; true when clicked.
fn card_btn(ui: &mut egui::Ui, p: &Palette, v: Pick, now: Pick, rebase: bool) -> bool {
    let tip = if now == v {
        crate::i18n::t("Nhấp lần nữa để bỏ chọn")
    } else if v == Pick::Auto {
        crate::i18n::t("Lấy cả thay đổi của hai bên: chúng sửa các dòng khác nhau (hoặc giống nhau)")
    } else {
        crate::i18n::t("Dùng phần này trong kết quả")
    };
    pick_btn(ui, p, pick_label(v, rebase), pick_color(v), now == v).on_hover_text(tip).clicked()
}

/// A side's text in a framed block; lines flagged in `marks` (see `side_changes`) get a tint and
/// the changed `words` in them a stronger one.
fn code_block(ui: &mut egui::Ui, p: &Palette, text: &str, edge: Color32, chosen: bool, marks: &[bool], words: &[Vec<std::ops::Range<usize>>]) {
    let fill = if chosen { edge.gamma_multiply(if p.dark { 0.18 } else { 0.10 }) } else { p.bg2 };
    let r = egui::Frame::new().fill(fill).stroke(Stroke::new(1.0, if chosen { edge } else { p.border })).corner_radius(4).inner_margin(egui::Margin { left: 12, right: 8, top: 6, bottom: 6 }).show(ui, |ui| {
        ui.set_width(ui.available_width());
        // Plain left-aligned text: in the justified layout of `ui.columns` egui drops the first
        // line's indentation and stretches the spaces of wrapped lines.
        ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| code_text(ui, p, text, edge, marks, words));
    });
    // The side's colour as a bar down the left edge.
    let rr = r.response.rect;
    ui.painter().rect_filled(egui::Rect::from_min_max(rr.min + egui::vec2(1.0, 1.0), egui::pos2(rr.left() + 4.0, rr.bottom() - 1.0)), egui::CornerRadius { nw: 3, sw: 3, ne: 0, se: 0 }, edge.gamma_multiply(if chosen { 1.0 } else { 0.6 }));
}

/// What a side's block says in place of text that would look like an empty box: None for text
/// with something to see.
fn blank_note(text: &str) -> Option<&'static str> {
    if text.is_empty() {
        Some(crate::i18n::t("(trống)"))
    } else if text.trim().is_empty() {
        Some(crate::i18n::t("(chỉ có khoảng trắng)"))
    } else {
        None
    }
}

/// The text of a `code_block`.
fn code_text(ui: &mut egui::Ui, p: &Palette, text: &str, edge: Color32, marks: &[bool], words: &[Vec<std::ops::Range<usize>>]) {
    if let Some(note) = blank_note(text) {
        ui.label(RichText::new(note).size(12.5).italics().color(p.fg3));
        return;
    }
    // Only the last line end: blank lines at the end are part of the side.
    let t = text.strip_suffix('\n').unwrap_or(text);
    if !marks.contains(&true) && words.is_empty() {
        ui.add(egui::Label::new(RichText::new(t).monospace().size(12.5).color(p.fg)).wrap());
        return;
    }
    let plain = egui::TextFormat { font_id: egui::FontId::monospace(12.5), color: p.fg, ..Default::default() };
    let hl = egui::TextFormat { background: edge.gamma_multiply(if p.dark { 0.30 } else { 0.18 }), ..plain.clone() };
    let strong = egui::TextFormat { background: edge.gamma_multiply(if p.dark { 0.60 } else { 0.38 }), ..plain.clone() };
    let mut job = egui::text::LayoutJob::default();
    for (k, line) in t.split('\n').enumerate() {
        if k > 0 {
            job.append("\n", 0.0, plain.clone());
        }
        let on = marks.get(k).copied().unwrap_or(false);
        let f = if on { &hl } else { &plain };
        let mut pos = 0;
        for w in words.get(k).map_or(&[][..], |w| w) {
            // Ranges in order, on character boundaries of this very line; anything else is skipped.
            if let (Some(a), Some(b)) = (line.get(pos..w.start), line.get(w.clone())) {
                job.append(a, 0.0, f.clone());
                job.append(b, 0.0, strong.clone());
                pos = w.end;
            }
        }
        // A changed blank line still shows its tint.
        job.append(if on && line.is_empty() { " " } else { &line[pos..] }, 0.0, f.clone());
    }
    ui.add(egui::Label::new(job).wrap());
}

/// The answer to an `Ask`.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Answer {
    Go,
    Cancel,
    /// Read the file from disk again (`Ask::Disk` only).
    Reload,
}

/// The confirmation for an `Ask`; returns the answer once given.
fn ask_ui(ctx: &egui::Context, p: &Palette, m: &Merge, a: Ask) -> Option<Answer> {
    let mut answer = None;
    let (title, text, ok) = match a {
        Ask::All(pk) if pk != Pick::None => (
            crate::i18n::t("Ghi đè kết quả đã sửa tay?"),
            crate::i18n::tf(format!("Bạn đã sửa tay tab Kết quả. Lấy hết {} sẽ dựng lại kết quả từ các lựa chọn và mất các chỉnh sửa đó.", pick_label(pk, m.rebase).to_lowercase())),
            crate::i18n::t("Ghi đè"),
        ),
        Ask::All(_) | Ask::One(..) | Ask::Cut(..) | Ask::Simple => (crate::i18n::t("Ghi đè kết quả đã sửa tay?"), crate::i18n::t("Bạn đã sửa tay tab Kết quả. Chọn lại ở đây sẽ dựng lại kết quả từ các lựa chọn và mất các chỉnh sửa đó.").to_string(), crate::i18n::t("Ghi đè")),
        Ask::Back => (crate::i18n::t("Bỏ thay đổi chưa lưu?"), crate::i18n::tf(format!("Các lựa chọn và chỉnh sửa cho {} chưa được lưu. File trên đĩa giữ nguyên.", m.path)), crate::i18n::t("Bỏ và quay lại")),
        Ask::Drop(_) => (crate::i18n::t("Xoá file này?"), crate::i18n::tf(format!("{} sẽ bị xoá khỏi thư mục làm việc và đánh dấu đã giải quyết. Các bản đã commit vẫn còn trong lịch sử git.", m.path)), crate::i18n::t("Xoá file")),
        Ask::Marks => (
            crate::i18n::t("Vẫn còn dòng giống dấu xung đột"),
            crate::i18n::t("Kết quả còn dòng ======= hoặc ||||||| có thể là dấu xung đột của git sót lại (F8 ở tab Kết quả để tìm). Chỉ lưu nếu các dòng đó là nội dung của file.").to_string(),
            crate::i18n::t("Vẫn lưu"),
        ),
        Ask::Disk => (crate::i18n::t("File đã đổi trên đĩa"), crate::i18n::tf(format!("{} đã bị sửa (hoặc xoá) bên ngoài từ lúc mở trình gộp. Lưu sẽ ghi đè các thay đổi đó.", m.path)), crate::i18n::t("Vẫn lưu")),
    };
    let r = egui::Modal::new(egui::Id::NULL.with("git-merge-ask")).frame(egui::Frame::new().fill(p.bg).stroke(Stroke::new(1.0, p.border)).corner_radius(10).inner_margin(18)).show(ctx, |ui| {
        ui.set_width(420.0);
        ui.label(RichText::new(title).family(crate::theme::semibold()).size(16.0));
        ui.add_space(6.0);
        ui.add(egui::Label::new(RichText::new(text).color(p.fg2)).wrap());
        ui.add_space(14.0);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if kit::danger_btn(ui, p, "", ok).clicked() {
                answer = Some(Answer::Go);
            }
            if a == Ask::Disk && kit::btn(ui, p, "refresh", crate::i18n::t("Tải lại")).on_hover_text(crate::i18n::t("Mở lại file như đang có trên đĩa và bỏ các lựa chọn ở đây")).clicked() {
                answer = Some(Answer::Reload);
            }
            if kit::btn(ui, p, "", crate::i18n::t("Huỷ")).clicked() {
                answer = Some(Answer::Cancel);
            }
        });
    });
    if r.should_close() && answer.is_none() {
        answer = Some(Answer::Cancel);
    }
    answer
}

/// A list with more segments than this draws only those in view.
const CULL_FROM: usize = 60;

/// Whether a segment `h` tall (0: not measured yet) from `top` down is well outside `view`.
fn out_of_view(top: f32, h: f32, view: egui::Rangef) -> bool {
    h > 0.0 && (top + h < view.min - 200.0 || top > view.max + 200.0)
}

/// One side of a `Whole` conflict as a card; true when its button is clicked.
fn whole_card(ui: &mut egui::Ui, p: &Palette, w: &Whole, ours: bool, enabled: bool, rebase: bool) -> bool {
    let (side, name, color) = if ours { (Pick::Ours, "HEAD", OURS) } else { (Pick::Theirs, w.theirs_ref.as_str(), THEIRS) };
    let title = pick_label(side, rebase);
    let side = &w.sides[if ours { 0 } else { 1 }];
    let mut clicked = false;
    let r = egui::Frame::new().fill(p.bg2).stroke(Stroke::new(1.0, p.border)).corner_radius(8).inner_margin(egui::Margin { left: 16, right: 14, top: 12, bottom: 12 }).show(ui, |ui| {
        ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.label(RichText::new(title).size(14.0).color(ink(p, color)).family(crate::theme::semibold()));
                ui.label(RichText::new(name).size(12.0).monospace().color(p.fg3));
            });
            ui.add_space(2.0);
            let (what, label, tip) = match side {
                Some((_, size)) => (
                    size.map_or_else(|| crate::i18n::t("Vẫn còn file").to_string(), crate::tb_image::human_size),
                    crate::i18n::t("Lấy bản này"),
                    crate::i18n::t("Dùng bản của bên này và đánh dấu đã giải quyết"),
                ),
                None => (crate::i18n::t("Đã xoá hoặc đổi tên file").to_string(), crate::i18n::t("Xoá file"), crate::i18n::t("Xoá file như bên này đã làm và đánh dấu đã giải quyết (hỏi lại trước)")),
            };
            ui.label(RichText::new(what).size(13.0).color(p.fg2));
            ui.add_space(10.0);
            let icon = if side.is_some() { "check" } else { "trash" };
            let key = if ours { "Alt+1" } else { "Alt+2" };
            clicked = ui.add_enabled(enabled, |ui: &mut egui::Ui| kit::btn(ui, p, icon, label)).on_hover_text(format!("{tip} ({key})")).clicked();
        });
    });
    let rr = r.response.rect;
    ui.painter().rect_filled(egui::Rect::from_min_max(rr.min, egui::pos2(rr.left() + 4.0, rr.bottom())), egui::CornerRadius { nw: 8, sw: 8, ne: 0, se: 0 }, color);
    clicked
}

/// The view for a file with no blocks to merge: take one side whole. The index is read first; a
/// text file that both sides still have goes on to the normal editor.
fn whole_ui(ui: &mut egui::Ui, p: &Palette, m: &mut Merge, busy: bool) -> Option<Out> {
    let ctx = ui.ctx().clone();
    let (repo, path, asking) = (m.repo.clone(), m.path.clone(), m.ask.is_some());
    let on_disk = m.full.exists();
    let rebase = m.rebase;
    let w = m.whole.as_mut()?;
    let git = |args: &[String], input: Option<String>| {
        let mut body = serde_json::json!({ "repo": repo, "args": args });
        if let Some(i) = input {
            body["input"] = serde_json::Value::String(i);
        }
        backend::post(&ctx, "/git/exec", body)
    };
    let mut plain = false;
    w.step = match std::mem::replace(&mut w.step, Step::Ready) {
        Step::Start => Step::List(git(&["ls-files".into(), "-u".into(), "-z".into(), "--".into(), format!(":(literal){path}")], None)),
        Step::List(r) => match r.poll() {
            None => Step::List(r),
            Some(res) => match git_out(res) {
                Ok(out) => {
                    let sides = parse_stages(&out);
                    // Text both sides have, or no longer in conflict: nothing to choose here.
                    plain = w.why == Why::NoMarks && sides[0].is_some() == sides[1].is_some();
                    if out.is_empty() {
                        w.error = Some(crate::i18n::t("Git không còn báo file này xung đột. Quay lại và làm mới danh sách.").to_string());
                    }
                    let ids: String = sides.iter().flatten().map(|s| format!("{s}\n")).collect();
                    w.sides = sides.map(|s| s.map(|s| (s, None)));
                    if ids.is_empty() { Step::Ready } else { Step::Sizes(git(&["cat-file".into(), "--batch-check".into()], Some(ids))) }
                }
                Err(e) => {
                    plain = w.why == Why::NoMarks;
                    w.error = Some(e);
                    Step::Ready
                }
            },
        },
        Step::Sizes(r) => match r.poll() {
            None => Step::Sizes(r),
            Some(res) => {
                // Without sizes the choice still works.
                let out = git_out(res).unwrap_or_default();
                for (sha, size) in w.sides.iter_mut().flatten() {
                    *size = parse_size(&out, sha);
                }
                Step::Ready
            }
        },
        Step::Run(r, mut rest) => match r.poll() {
            None => Step::Run(r, rest),
            Some(res) => match (git_out(res), rest.pop_front()) {
                (Err(e), _) => {
                    kit::toast(&ctx, kit::Kind::Error, e);
                    Step::Ready
                }
                (Ok(_), Some(next)) => Step::Run(git(&next, None), rest),
                (Ok(_), None) => {
                    kit::toast(&ctx, kit::Kind::Ok, crate::i18n::tf(format!("Đã giải quyết {path}")));
                    return Some(Out::Close);
                }
            },
        },
        Step::Ready => Step::Ready,
    };
    if plain {
        m.whole = None;
        ctx.request_repaint();
        return None;
    }
    let reading = matches!(w.step, Step::List(_) | Step::Start);
    let running = matches!(w.step, Step::Run(..));
    let can = matches!(w.step, Step::Ready | Step::Sizes(_)) && !reading && !busy && w.error.is_none();
    let has = [w.sides[0].is_some(), w.sides[1].is_some()];
    let (mut back, mut edit, mut take) = (false, false, None);
    // Header: the editor's, without the line-by-line actions.
    egui::Frame::new().fill(p.panel).stroke(Stroke::new(1.0, p.border)).corner_radius(8).inner_margin(egui::Margin::symmetric(10, 8)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            // Leaving half way would skip the commands still to run.
            back = ui.add_enabled(!running, |ui: &mut egui::Ui| kit::btn(ui, p, "chevron-left", crate::i18n::t("Quay lại"))).on_disabled_hover_text(crate::i18n::t("Đang chạy…")).clicked();
            crate::icons::show(ui, "merge", 16.0, p.accent);
            ui.label(RichText::new(crate::i18n::t("Gộp 3 bên")).family(crate::theme::bold()).size(15.0));
            let shown = kit::elide_middle(ui, &path, ui.available_width() - 4.0, 13.0);
            let r = ui.label(RichText::new(&shown).color(p.fg2));
            if shown != path {
                r.on_hover_text(&path);
            }
        });
    });
    if let Some(e) = &w.error {
        kit::empty_state(ui, p, "merge", RichText::new(crate::i18n::t("Không đọc được hai bên của file")).family(crate::theme::semibold()).size(15.0), e, |_| {});
    } else if reading {
        kit::loading(ui, p, crate::i18n::t("Đang đọc hai bên của file…"));
    } else {
        if can && !asking {
            ui.input_mut(|i| {
                if i.consume_key(egui::Modifiers::ALT, egui::Key::Num1) {
                    take = Some(Take::Ours);
                } else if i.consume_key(egui::Modifiers::ALT, egui::Key::Num2) {
                    take = Some(Take::Theirs);
                }
            });
        }
        let pick_one = crate::i18n::t("Chọn một trong hai bản. Bản kia không vào kết quả gộp.");
        let (title, help) = match (has, w.why) {
            ([false, false], _) => (crate::i18n::t("Không bên nào còn giữ file này"), crate::i18n::t("Cả hai bên đã xoá hoặc đổi tên file. Xoá file để đánh dấu đã giải quyết.")),
            ([true, false] | [false, true], _) => (crate::i18n::t("Một bên đã xoá hoặc đổi tên file này"), crate::i18n::t("Bên còn lại vẫn giữ file. Chọn giữ file hay xoá.")),
            (_, Why::Binary) => (crate::i18n::t("File nhị phân: không gộp từng dòng được"), pick_one),
            (_, Why::NotUtf8) => (crate::i18n::t("File không phải văn bản UTF-8: không gộp từng dòng được"), pick_one),
            (_, Why::Missing | Why::NoMarks) => (crate::i18n::t("File không còn trên đĩa"), pick_one),
        };
        egui::ScrollArea::vertical().id_salt("merge-whole").auto_shrink(false).show(ui, |ui| {
            let mut rect = ui.available_rect_before_wrap();
            let width = rect.width().min(720.0);
            rect.min.x += (rect.width() - width) / 2.0;
            rect.max.x = rect.min.x + width;
            rect.min.y += (ui.available_height() * 0.16).max(16.0);
            ui.scope_builder(egui::UiBuilder::new().max_rect(rect).layout(egui::Layout::top_down(egui::Align::Min)), |ui| {
                ui.add(egui::Label::new(RichText::new(title).family(crate::theme::semibold()).size(16.0)).wrap());
                ui.add_space(2.0);
                ui.add(egui::Label::new(RichText::new(help).size(13.0).color(p.fg2)).wrap());
                ui.add_space(14.0);
                if width >= 480.0 {
                    ui.columns(2, |cols| {
                        for (c, (ours, t)) in cols.iter_mut().zip([(true, Take::Ours), (false, Take::Theirs)]) {
                            if whole_card(c, p, w, ours, can, rebase) {
                                take = Some(t);
                            }
                        }
                    });
                } else {
                    for (ours, t) in [(true, Take::Ours), (false, Take::Theirs)] {
                        if whole_card(ui, p, w, ours, can, rebase) {
                            take = Some(t);
                        }
                        ui.add_space(4.0);
                    }
                }
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    if w.why == Why::NoMarks {
                        edit = ui.add_enabled(can, |ui: &mut egui::Ui| kit::btn(ui, p, "edit", crate::i18n::t("Xem và sửa trước khi giữ"))).on_hover_text(crate::i18n::t("Mở nội dung file ở tab Kết quả; lưu ở đó là giữ file")).clicked();
                    } else if on_disk && has == [true, true] {
                        let r = ui.add_enabled(can, |ui: &mut egui::Ui| kit::btn(ui, p, "file", crate::i18n::t("Dùng file đang có trên đĩa")));
                        if r.on_hover_text(crate::i18n::t("Khi bạn đã tự gộp file bằng chương trình khác: giữ nguyên file và đánh dấu đã giải quyết")).clicked() {
                            take = Some(Take::Disk);
                        }
                    }
                    if running {
                        kit::spinner(ui, 14.0, p.accent);
                    }
                });
            });
        });
    }
    // Taking a side that deleted the file asks first; the answer comes back through `go`.
    let confirmed = w.go.take();
    let drops = |t: Take| (t == Take::Ours && !has[0]) || (t == Take::Theirs && !has[1]);
    let run = match (confirmed, take) {
        (Some(t), _) => Some(t),
        (None, Some(t)) if !drops(t) => Some(t),
        _ => None,
    };
    if let (Some(t), true) = (run, can) {
        let mut cmds: std::collections::VecDeque<Vec<String>> = take_cmds(&path, t, has, on_disk).into();
        if let Some(first) = cmds.pop_front() {
            w.step = Step::Run(git(&first, None), cmds);
        }
    } else if let Some(t) = take.filter(|t| drops(*t)) {
        m.ask = Some(Ask::Drop(t == Take::Ours));
    }
    if edit {
        m.whole = None;
        m.result_tab = true;
    }
    back.then_some(Out::Close)
}

/// The save button; true when clicked. Disabled, it says why.
fn save_btn(ui: &mut egui::Ui, p: &Palette, busy: bool, unresolved: bool, label: &str) -> bool {
    let r = ui.add_enabled(!busy && !unresolved, kit::primary(label, p)).on_hover_text(format!("{} (Ctrl+S)", crate::i18n::t("Lưu & đánh dấu đã giải quyết")));
    let r = if unresolved {
        r.on_disabled_hover_text(crate::i18n::t("Kết quả vẫn còn dấu xung đột <<<<<<< / >>>>>>>"))
    } else {
        r.on_disabled_hover_text(crate::i18n::t("Đang chạy…"))
    };
    r.clicked()
}

/// Draws the editor. Returns Close or Save(text) when the user acts.
pub fn ui(ui: &mut egui::Ui, p: &Palette, m: &mut Merge, busy: bool) -> Option<Out> {
    let mut out = None;
    if let Some(a) = m.ask {
        match ask_ui(ui.ctx(), p, m, a) {
            // The save (or the deletion) would be refused half way: the question stays.
            Some(Answer::Go) if busy && matches!(a, Ask::Disk | Ask::Marks | Ask::Drop(_)) => kit::toast(ui.ctx(), kit::Kind::Info, crate::i18n::t("Đang chạy…")),
            Some(Answer::Go) => {
                m.ask = None;
                // Confirmed: no second question.
                out = m.apply(a);
            }
            Some(Answer::Cancel) => m.ask = None,
            Some(Answer::Reload) => {
                m.ask = None;
                if let Err(e) = m.reload() {
                    kit::toast(ui.ctx(), kit::Kind::Error, e);
                }
            }
            None => {}
        }
    }
    if m.whole.is_some() {
        return whole_ui(ui, p, m, busy).or(out);
    }
    let (done, total) = m.counts();
    let remaining = m.remaining();
    // Marker lines that are the file's own (a Markdown "=======" underline) do not count.
    let unresolved_markers = m.blocked();
    // Keyboard: F7 / Shift+F7 and Alt+↓ / Alt+↑ move between conflicts, F8 to the next open one.
    // (F8 also for a file with nothing but an unclosed block.)
    if m.ask.is_none() && (total > 0 || m.stray > 0) {
        let (next, prev, open) = ui.input_mut(|i| {
            let prev = i.consume_key(egui::Modifiers::SHIFT, egui::Key::F7) || i.consume_key(egui::Modifiers::ALT, egui::Key::ArrowUp);
            let next = i.consume_key(egui::Modifiers::NONE, egui::Key::F7) || i.consume_key(egui::Modifiers::ALT, egui::Key::ArrowDown);
            let open = i.consume_key(egui::Modifiers::NONE, egui::Key::F8);
            (next, prev, open)
        });
        if next && total > 0 {
            m.go(true);
        } else if prev && total > 0 {
            m.go(false);
        } else if open && (m.result_tab || m.manual || total == 0) {
            // A hand-edited result (or the result tab): find the marker lines left in the text.
            if remaining > 0 {
                m.result_tab = true;
                m.jump = true;
            } else {
                kit::toast(ui.ctx(), kit::Kind::Ok, crate::i18n::t("Kết quả không còn dấu xung đột"));
            }
        } else if open && !m.go_open() && remaining > 0 {
            // Every conflict has a pick, but an unclosed block is left: it is fixed by hand.
            m.result_tab = true;
            m.jump = true;
        } else if open && remaining == 0 {
            kit::toast(ui.ctx(), kit::Kind::Ok, crate::i18n::t("Đã chọn hết các xung đột"));
        }
        // Ctrl+Z steps back a pick on the conflicts tab (the result editor keeps its own undo).
        // Ctrl+Shift+Z first: Ctrl+Z alone would also match it.
        if !m.result_tab && ui.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND | egui::Modifiers::SHIFT, egui::Key::Z) || i.consume_key(egui::Modifiers::COMMAND, egui::Key::Y)) {
            m.redo();
        }
        if !m.result_tab && ui.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::Z)) {
            m.undo();
        }
        // Alt+1..4 pick for the current conflict (on the conflicts tab, where it is shown).
        if !m.result_tab && total > 0 {
            let key = ui.input_mut(|i| PICK_KEYS.iter().find(|(k, _)| i.consume_key(egui::Modifiers::ALT, *k)).map(|(_, p)| *p));
            let pick_first = crate::i18n::t("Chọn dòng ======= ngăn cách hai bên của khối này trước");
            if key.is_some() && m.unsure(m.cur.min(total - 1)) {
                kit::toast(ui.ctx(), kit::Kind::Info, pick_first);
            } else if let Some(pk) = key {
                let cur = m.cur.min(total - 1);
                let r = m.request(Ask::One(cur, pk));
                out = out.or(r);
            }
            // Alt+5: the current conflict's line-by-line merge, when it has one.
            if ui.input_mut(|i| i.consume_key(egui::Modifiers::ALT, egui::Key::Num5)) {
                let cur = m.cur.min(total - 1);
                if m.unsure(cur) {
                    kit::toast(ui.ctx(), kit::Kind::Info, pick_first);
                } else if m.can_auto(cur) {
                    let r = m.request(Ask::One(cur, Pick::Auto));
                    out = out.or(r);
                } else {
                    kit::toast(ui.ctx(), kit::Kind::Info, crate::i18n::t("Xung đột này không tự gộp được: hai bên sửa cùng dòng"));
                }
            }
        }
    }
    // Ctrl+S saves when saving is allowed.
    let save_key = m.ask.is_none() && ui.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::S));
    if save_key && unresolved_markers {
        // Say why nothing happened.
        kit::toast(ui.ctx(), kit::Kind::Error, crate::i18n::tf(format!("Chưa lưu: còn {remaining} xung đột chưa giải quyết")));
    }
    // Bulk picks and undo / redo go in the header row when it has room, else on a row of their own.
    let bulk = if total > 0 { bulk_items(m, done) } else { Vec::new() };
    // Measured, so a language with shorter labels keeps the one row longer.
    let semi = |size| egui::FontId::new(size, crate::theme::semibold());
    let title_w = text_w(ui, crate::i18n::t("Gộp 3 bên"), egui::FontId::new(15.0, crate::theme::bold())) + 8.0;
    let path_w = text_w(ui, &m.path, semi(13.0)).min(220.0);
    // Back, the merge icon, the keys button and save, the gaps between them and the frame's margins.
    let fixed = text_w(ui, crate::i18n::t("Quay lại"), semi(13.0)) + 46.0 + 16.0 + 24.0 + text_w(ui, crate::i18n::t("Lưu & đánh dấu đã giải quyết"), semi(13.0)) + 22.0 + 5.0 * 8.0 + 22.0;
    let wide = ui.available_width() >= fixed + title_w + path_w + bulk_width(ui, &bulk, m.rebase);
    let titled = ui.available_width() >= fixed + title_w + path_w;
    // In a split view not even the path fits beside save: save goes to the second row.
    let tight = ui.available_width() < fixed + 90.0;
    // Saving by button or by Ctrl+S.
    let mut save_now = save_key && !busy && !unresolved_markers;
    // Header: back, title and file, the bulk picks and save.
    egui::Frame::new().fill(p.panel).stroke(Stroke::new(1.0, p.border)).corner_radius(8).inner_margin(egui::Margin::symmetric(10, 8)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            if kit::btn(ui, p, "chevron-left", if tight { "" } else { crate::i18n::t("Quay lại") }).on_hover_text(crate::i18n::t("Về danh sách thay đổi (hỏi trước nếu còn lựa chọn chưa lưu)")).clicked() {
                out = m.request(Ask::Back);
            }
            crate::icons::show(ui, "merge", 16.0, p.accent);
            // Very narrow: the path and save need the room more than the title.
            if titled {
                ui.label(RichText::new(crate::i18n::t("Gộp 3 bên")).family(crate::theme::bold()).size(15.0));
            }
            // Right side first, so the path gets what is left.
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if !tight {
                    save_now |= save_btn(ui, p, busy, unresolved_markers, crate::i18n::t("Lưu & đánh dấu đã giải quyết"));
                }
                kit::icon_btn(ui, p, "keyboard", crate::i18n::t("Phím tắt")).on_hover_ui(|ui| keys_card(ui, p, m.rebase));
                if wide {
                    // Right to left: the last in reading order goes first.
                    for b in bulk.iter().rev() {
                        bulk_ui(ui, p, m, *b);
                    }
                }
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    let room = ui.available_width() - 4.0;
                    // The middle goes first: the file name at the end says the most.
                    let shown = kit::elide_middle(ui, &m.path, room, 13.0);
                    let r = ui.label(RichText::new(&shown).color(p.fg2));
                    if shown != m.path {
                        r.on_hover_text(&m.path);
                    }
                });
            });
        });
        if tight || (!wide && !bulk.is_empty()) {
            ui.add_space(6.0);
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = egui::vec2(8.0, 6.0);
                if tight {
                    save_now |= save_btn(ui, p, busy, unresolved_markers, crate::i18n::t("Lưu"));
                }
                for b in &bulk {
                    bulk_ui(ui, p, m, *b);
                }
            });
        }
    });
    if save_now {
        out = m.save();
    }
    ui.add_space(6.0);
    // Second row: view tabs, conflict navigation and the counters; wraps when narrow.
    let row_wide = ui.available_width() >= 900.0;
    let row = |ui: &mut egui::Ui| {
        ui.spacing_mut().item_spacing = egui::vec2(8.0, 6.0);
        kit::tabs(ui, p, &mut m.result_tab, &[(false, crate::i18n::t("Xung đột")), (true, crate::i18n::t("Kết quả"))]);
        if total > 0 {
            ui.add_space(6.0);
            if kit::btn(ui, p, "chevron-left", "").on_hover_text(crate::i18n::t("Xung đột trước (Shift+F7, Alt+↑)")).clicked() {
                m.go(false);
            }
            ui.label(RichText::new(crate::i18n::tf(format!("Xung đột {}/{total}", m.cur.min(total - 1) + 1))).size(12.5).color(p.fg2));
            if kit::btn(ui, p, "chevron-right", "").on_hover_text(crate::i18n::t("Xung đột sau (F7, Alt+↓)")).clicked() {
                m.go(true);
            }
            ui.add_space(6.0);
            if remaining == 0 {
                chip(ui, p, crate::i18n::t("Đã giải quyết hết"), OURS);
            } else {
                chip(ui, p, &crate::i18n::tf(format!("Còn {remaining} xung đột")), AMBER);
            }
        }
        if m.manual {
            let hint = crate::i18n::t("chọn lại ở tab Xung đột sẽ hỏi trước khi ghi đè");
            let r = chip(ui, p, crate::i18n::t("Đã sửa tay"), p.accent);
            if row_wide {
                ui.label(RichText::new(hint).size(12.0).color(p.fg3));
            } else {
                r.on_hover_text(hint);
            }
        }
        if m.result_tab {
            let mut find = |ui: &mut egui::Ui| {
                let tip = if remaining > 0 { crate::i18n::t("Chọn dấu xung đột tiếp theo trong kết quả (F8)") } else { crate::i18n::t("Kết quả không còn dấu xung đột") };
                let r = ui.add_enabled(remaining > 0, |ui: &mut egui::Ui| kit::icon_btn(ui, p, "arrow-down", tip));
                if r.clicked() {
                    m.jump = true;
                }
            };
            let result = &m.result;
            let copy = |ui: &mut egui::Ui| {
                if kit::icon_btn(ui, p, "copy", crate::i18n::t("Copy toàn bộ kết quả")).clicked() {
                    ui.ctx().copy_text(result.clone());
                    kit::toast(ui.ctx(), kit::Kind::Ok, crate::i18n::t("Đã copy"));
                }
            };
            // The same order in both: find, then copy.
            if row_wide {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    copy(ui);
                    find(ui);
                });
            } else {
                find(ui);
                copy(ui);
            }
        }
    };
    if row_wide {
        ui.horizontal(row);
    } else {
        ui.horizontal_wrapped(row);
    }
    ui.add_space(4.0);
    if m.result_tab {
        egui::ScrollArea::vertical().id_salt("merge-result").auto_shrink(false).show(ui, |ui| {
            // At least as tall as the pane, so a short file's box does not end half way down.
            let room = egui::vec2(0.0, ui.available_height());
            let size = m.size;
            let mut colours = |ui: &egui::Ui, buf: &dyn egui::TextBuffer, wrap: f32| {
                let mut job = result_job(buf.as_str(), p, egui::TextStyle::Monospace.resolve(ui.style()), size);
                job.wrap.max_width = wrap;
                ui.fonts_mut(|f| f.layout_job(job))
            };
            let out = egui::TextEdit::multiline(&mut m.result).id_salt("merge-result-edit").code_editor().layouter(&mut colours).margin(egui::Margin::symmetric(10, 8)).desired_width(f32::INFINITY).min_size(room).show(ui);
            if out.response.changed() {
                // Typed and taken back again (Ctrl+Z here) is not an edit to ask about.
                m.manual = m.result != build(&m.segs, m.size);
            }
            if std::mem::take(&mut m.jump) {
                // From the cursor (the end of a selected marker line), so F8 again moves on.
                let from: usize = out.cursor_range.map_or(0, |c| c.primary.index.into());
                if let Some((a, b)) = next_marker(&m.result, from, m.size) {
                    let id = out.response.id;
                    let mut st = out.state;
                    st.cursor.set_char_range(Some(egui::text::CCursorRange::two(egui::text::CCursor::new(a), egui::text::CCursor::new(b))));
                    st.store(ui.ctx(), id);
                    ui.memory_mut(|mm| mm.request_focus(id));
                    let at = out.galley.pos_from_cursor(egui::text::CCursor::new(a)).translate(out.galley_pos.to_vec2() - egui::vec2(out.galley.rect.left(), 0.0));
                    ui.scroll_to_rect(at.expand(24.0), Some(egui::Align::Center));
                }
            }
        });
        return out;
    }
    if total == 0 && m.stray > 0 {
        // Saving is blocked: say why and where to fix it.
        let mut fix = false;
        kit::empty_state(
            ui,
            p,
            "merge",
            RichText::new(crate::i18n::t("Có dấu xung đột không đủ cặp")).family(crate::theme::semibold()).size(15.0),
            crate::i18n::t("File có dòng <<<<<<< hoặc >>>>>>> không đủ cặp nên không tách được hai bên. Sửa tay ở tab Kết quả (F8 tìm dấu xung đột), rồi lưu."),
            |ui| fix = kit::btn(ui, p, "", crate::i18n::t("Mở tab Kết quả")).clicked(),
        );
        if fix {
            m.result_tab = true;
            m.jump = true;
        }
        return out;
    }
    if total == 0 {
        kit::empty_state(
            ui,
            p,
            "merge",
            RichText::new(crate::i18n::t("Không có dấu xung đột trong file này")).family(crate::theme::semibold()).size(15.0),
            crate::i18n::t("Có thể một bên đã xoá hoặc đổi tên file. Lưu để đánh dấu đã giải quyết, hoặc chọn bản của mình / của họ từ menu chuột phải của file."),
            |_| {},
        );
        return out;
    }
    let mut chosen: Option<(usize, Pick)> = None;
    let mut unfold: Option<usize> = None;
    let mut cut: Option<(usize, usize)> = None;
    let rebase = m.rebase;
    let cur = m.cur.min(total - 1);
    let mut scroll = std::mem::take(&mut m.scroll);
    let mut n = 0;
    let mut heights = std::mem::take(&mut m.heights);
    if m.heights_w != ui.available_width() || heights.len() != m.segs.len() {
        m.heights_w = ui.available_width();
        heights = vec![0.0; m.segs.len()];
    }
    // Only in a long list: text selected across labels is copied from the drawn ones.
    let cull = m.segs.len() > CULL_FROM;
    egui::ScrollArea::vertical().id_salt("merge-hunks").auto_shrink(false).show(ui, |ui| {
        for (k, s) in m.segs.iter().enumerate() {
            let top = ui.cursor().top();
            let is_conflict = matches!(s, Seg::Conflict { .. });
            if cull && !(scroll && is_conflict && n == cur) && out_of_view(top, heights[k], ui.clip_rect().y_range()) {
                ui.add_space(heights[k]);
                ui.skip_ahead_auto_ids(1);
                n += is_conflict as usize;
                continue;
            }
            // One child per segment, so skipping some leaves the ids of the others alone.
            ui.scope(|ui| match s {
                Seg::Same(t) => {
                    let lines: Vec<&str> = t.strip_suffix('\n').unwrap_or(t).split('\n').collect();
                    let show = |ui: &mut egui::Ui, ls: &[&str]| {
                        if !ls.is_empty() {
                            ui.label(RichText::new(ls.join("\n")).monospace().size(12.5).color(p.fg3));
                        }
                    };
                    let (head, tail) = fold_ends(k == 0, k + 1 == m.segs.len());
                    if lines.len() <= head + tail + 1 || m.unfolded.contains(&k) {
                        show(ui, &lines);
                    } else {
                        show(ui, &lines[..head]);
                        let more = RichText::new(crate::i18n::tf(format!("⋯ {} dòng giống nhau, bấm để hiện", lines.len() - head - tail))).size(11.5);
                        if ui.add(egui::Button::new(more.color(p.fg3)).frame(false)).on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                            unfold = Some(k);
                        }
                        show(ui, &lines[lines.len() - tail..]);
                    }
                }
                Seg::Conflict { ours, base, theirs, ours_name, theirs_name, pick, merged, changed, words } => {
                    let i = n;
                    n += 1;
                    let here = i == cur;
                    ui.add_space(6.0);
                    let edge = if here { p.accent } else if *pick == Pick::None { AMBER.gamma_multiply(0.7) } else { p.border };
                    let fr = egui::Frame::new().fill(p.bg).stroke(Stroke::new(1.0, edge)).corner_radius(8).inner_margin(10).show(ui, |ui| {
                        // Which part is whose is not known yet: nothing to pick, only where they part.
                        let unsure = m.unsure(i);
                        let picks = if unsure { Vec::new() } else { card_picks(merged.is_some()) };
                        let w = ui.available_width();
                        // The pick buttons share the title row only when they fit beside it.
                        let fits = w >= picks.iter().map(|v| pick_w(ui, pick_label(*v, rebase)) + 6.0).sum::<f32>() + if rebase { 370.0 } else { 240.0 };
                        // As tall as the buttons from the start: the labels, placed first, are
                        // then centred on them.
                        let row_h = std::mem::replace(&mut ui.spacing_mut().interact_size.y, if fits { 30.0 } else { 26.0 });
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 6.0;
                            ui.label(RichText::new(crate::i18n::tf(format!("Xung đột {}/{total}", i + 1))).family(crate::theme::semibold()));
                            chip(ui, p, pick_label(*pick, rebase), pick_color(*pick));
                            if let Some(l) = m.lines.get(i) {
                                ui.label(RichText::new(crate::i18n::tf(format!("dòng {l}"))).size(12.0).color(p.fg3)).on_hover_text(crate::i18n::t("Dòng bắt đầu xung đột trong file lúc mở"));
                            }
                            if fits {
                                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                    // Right to left: the last in reading order goes first.
                                    for v in picks.iter().rev() {
                                        if card_btn(ui, p, *v, *pick, rebase) {
                                            chosen = Some((i, *v));
                                        }
                                    }
                                });
                            }
                        });
                        ui.spacing_mut().interact_size.y = row_h;
                        if !fits {
                            ui.add_space(4.0);
                            ui.horizontal_wrapped(|ui| {
                                ui.spacing_mut().item_spacing = egui::vec2(6.0, 6.0);
                                for v in &picks {
                                    if card_btn(ui, p, *v, *pick, rebase) {
                                        chosen = Some((i, *v));
                                    }
                                }
                            });
                        }
                        if unsure || m.asked.contains(&i) {
                            // The file's lines with a "=======" that can be the middle.
                            let sect = base.as_ref().unwrap_or(ours);
                            let from = m.lines.get(i).copied().unwrap_or(1) + 1 + if base.is_some() { ours.matches('\n').count() + 1 } else { 0 };
                            let all = format!("{sect}{}\n{theirs}", "=".repeat(m.size));
                            let at: Vec<usize> = all.lines().enumerate().filter(|(_, l)| marker(l, MARKERS[2], m.size)).map(|(k, _)| from + k).collect();
                            ui.add_space(4.0);
                            ui.add(egui::Label::new(RichText::new(crate::i18n::t("Khối này có nhiều dòng ======= và git không cho biết dòng nào ngăn cách hai bên. Chọn dòng đó, hoặc sửa tay ở tab Kết quả.")).size(12.5).color(ink(p, AMBER))).wrap());
                            ui.add_space(4.0);
                            ui.horizontal_wrapped(|ui| {
                                ui.spacing_mut().item_spacing = egui::vec2(6.0, 6.0);
                                for (k, line) in at.iter().enumerate() {
                                    let on = m.cuts.get(i) == Some(&Some(k));
                                    if pick_btn(ui, p, &crate::i18n::tf(format!("Tách ở dòng {line}")), p.accent, on).clicked() && !on {
                                        cut = Some((i, k));
                                    }
                                }
                            });
                            if unsure {
                                let mut k = 0;
                                let text: String = all
                                    .lines()
                                    .map(|l| match at.get(k).filter(|_| marker(l, MARKERS[2], m.size)) {
                                        Some(line) => {
                                            k += 1;
                                            format!("{l}  ← {}\n", crate::i18n::tf(format!("dòng {line}")))
                                        }
                                        None => format!("{l}\n"),
                                    })
                                    .collect();
                                ui.add_space(6.0);
                                code_block(ui, p, &text, AMBER, false, &[], &[]);
                                return;
                            }
                        }
                        ui.add_space(6.0);
                        let on = |a: Pick| *pick == a || *pick == Pick::Both || *pick == Pick::BothRev;
                        // What a tinted line means, on the side title.
                        let legend = if base.is_some() { crate::i18n::t("Dòng tô màu: đã đổi so với bản gốc") } else { crate::i18n::t("Dòng tô màu: không có ở bên kia") };
                        let side = |ui: &mut egui::Ui, title: &str, name: &str, c: Color32, text: &str, marks: &[bool]| {
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 4.0;
                                // Painted: the "●" glyph is tiny in the UI font and sits low.
                                let (dot, _) = ui.allocate_exact_size(egui::vec2(10.0, 10.0), egui::Sense::hover());
                                ui.painter().circle_filled(dot.center(), 4.0, c);
                                let r = ui.label(RichText::new(title).size(12.0).color(ink(p, c)).family(crate::theme::semibold()));
                                if marks.contains(&true) {
                                    r.on_hover_text(legend);
                                }
                                // The copy button at the block's right end, the branch beside the title.
                                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                    if kit::icon_btn(ui, p, "copy", crate::i18n::t("Copy phần này")).clicked() {
                                        ui.ctx().copy_text(text.to_string());
                                        kit::toast(ui.ctx(), kit::Kind::Ok, crate::i18n::t("Đã copy"));
                                    }
                                    ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                                        let shown = kit::elide(ui, name, ui.available_width() - 4.0, 12.0);
                                        let r = ui.label(RichText::new(&shown).size(12.0).color(p.fg3));
                                        if shown != name {
                                            r.on_hover_text(name);
                                        }
                                    });
                                });
                            });
                        };
                        let ours_shown = if ours_name.is_empty() { "HEAD" } else { ours_name.as_str() };
                        if w >= 560.0 {
                            ui.columns(2, |cols| {
                                side(&mut cols[0], pick_label(Pick::Ours, rebase), ours_shown, OURS, ours, &changed.0);
                                code_block(&mut cols[0], p, ours, OURS, on(Pick::Ours), &changed.0, &words.0);
                                side(&mut cols[1], pick_label(Pick::Theirs, rebase), theirs_name, THEIRS, theirs, &changed.1);
                                code_block(&mut cols[1], p, theirs, THEIRS, on(Pick::Theirs), &changed.1, &words.1);
                            });
                        } else {
                            // Narrow: one side above the other, so code is not squeezed into half the width.
                            side(ui, pick_label(Pick::Ours, rebase), ours_shown, OURS, ours, &changed.0);
                            code_block(ui, p, ours, OURS, on(Pick::Ours), &changed.0, &words.0);
                            ui.add_space(4.0);
                            side(ui, pick_label(Pick::Theirs, rebase), theirs_name, THEIRS, theirs, &changed.1);
                            code_block(ui, p, theirs, THEIRS, on(Pick::Theirs), &changed.1, &words.1);
                        }
                        if let (Pick::Auto, Some(t)) = (*pick, merged) {
                            ui.add_space(4.0);
                            ui.label(RichText::new(crate::i18n::t("Kết quả tự gộp")).size(12.0).color(ink(p, AUTO)).family(crate::theme::semibold()));
                            code_block(ui, p, t, AUTO, true, &[], &[]);
                        }
                        if let Some(b) = base {
                            ui.add_space(4.0);
                            // Its own id per conflict: the same title on every card would share open state.
                            egui::CollapsingHeader::new(RichText::new(crate::i18n::t("Bản gốc (base)")).size(12.0).color(p.fg2)).id_salt(("merge-base", i)).show(ui, |ui| code_block(ui, p, b, p.fg3, false, &[], &[]));
                        }
                    });
                    if here {
                        // Drawn over the thin border, not a thicker one: that pushed the content in.
                        ui.painter().rect_stroke(fr.response.rect, 8.0, Stroke::new(2.0, edge), egui::StrokeKind::Inside);
                    }
                    ui.add_space(4.0);
                    if here && scroll {
                        ui.scroll_to_rect(fr.response.rect, Some(egui::Align::TOP));
                        scroll = false;
                    }
                }
            });
            heights[k] = ui.cursor().top() - top;
        }
    });
    m.heights = heights;
    if let Some(k) = unfold {
        m.unfolded.insert(k);
    }
    if let Some((i, k)) = cut {
        m.cur = i;
        let _ = m.request(Ask::Cut(i, k));
    }
    if let Some((i, v)) = chosen {
        m.cur = i;
        if out.is_none() {
            out = m.request(Ask::One(i, v));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    // Markers of the usual length, no middle known.
    fn parse(t: &str) -> Vec<Seg> {
        super::parse(t, SIZE, &[])
    }
    fn build(s: &[Seg]) -> String {
        super::build(s, SIZE)
    }
    fn own_marks(s: &[Seg]) -> [usize; 4] {
        super::own_marks(s, SIZE, &[])
    }
    fn zones(t: &str) -> Vec<(Zone, &str)> {
        super::zones(t, SIZE)
    }
    fn next_marker(t: &str, from: usize) -> Option<(usize, usize)> {
        super::next_marker(t, from, SIZE)
    }
    fn unsure_split(t: &str) -> bool {
        super::unsure_split(t, SIZE)
    }

    /// Both sides hold a heading underlined with seven "=".
    const HEADS: &str = "a\n<<<<<<< HEAD\nT\n=======\no\n=======\nT2\n=======\nt\n>>>>>>> c\nz\n";

    #[test]
    fn the_middle_is_found_from_the_two_versions() {
        let s = parse(HEADS);
        let ways = middles(&s[1], SIZE);
        assert_eq!(ways.iter().map(|w| w.0.as_str()).collect::<Vec<_>>(), vec!["T\n", "T\n=======\no\n", "T\n=======\no\n=======\nT2\n"]);
        assert_eq!(ways[1].1, "T2\n=======\nt\n");
        let (ours, theirs) = ("a\nT\n=======\no\nz\n", "a\nT2\n=======\nt\nz");
        assert_eq!(proved(&ways, ours, theirs), Some(1));
        // Not the versions the block came from, or several ways fit: no guess.
        assert_eq!(proved(&ways, "x\n", theirs), None);
        let same = [("a\n".to_string(), "b\n".to_string()), ("a\n".to_string(), String::new())];
        assert_eq!(proved(&same, "a\n", "b"), None);
        // Whole lines only.
        assert!(has_lines("ab\nc", "c\n") && has_lines("x\n", ""));
        assert!(!has_lines("ab\n", "b\n"));
    }

    #[test]
    fn a_real_conflict_with_headings_takes_the_right_side() {
        let dir = std::env::temp_dir().join(format!("devsuite-merge-test-{}-{}", std::process::id(), line!()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let repo = dir.to_string_lossy().into_owned();
        let git = |a: &[&str]| devsuite_server::git::run_git(&repo, &a.iter().map(|s| s.to_string()).collect::<Vec<_>>(), None).unwrap().code;
        if git(&["init", "-q", "-b", "main"]) != 0 {
            let _ = std::fs::remove_dir_all(&dir);
            return; // No git on this machine.
        }
        for kv in [["user.name", "t"], ["user.email", "t@t"], ["commit.gpgsign", "false"], ["core.autocrlf", "false"], ["merge.conflictStyle", "merge"]] {
            git(&["config", kv[0], kv[1]]);
        }
        let write = |t: &str| std::fs::write(dir.join("f.md"), format!("a\n{t}z\n")).unwrap();
        write("T0\n=======\nb\n");
        git(&["add", "-A"]);
        git(&["commit", "-q", "-m", "base"]);
        git(&["checkout", "-q", "-b", "side"]);
        write("T2\n=======\nt\n");
        git(&["commit", "-q", "-a", "-m", "side"]);
        git(&["checkout", "-q", "main"]);
        write("T\n=======\no\n");
        git(&["commit", "-q", "-a", "-m", "main"]);
        assert_ne!(git(&["merge", "side"]), 0);
        let mut m = Merge::open(&repo, "f.md").unwrap();
        assert_eq!((m.counts().1, m.unsure(0)), (1, false));
        m.set_all(Pick::Theirs);
        assert_eq!((m.remaining(), m.final_text()), (0, "a\nT2\n=======\nt\nz\n".to_string()));
        m.set_all(Pick::Ours);
        assert_eq!(m.final_text(), "a\nT\n=======\no\nz\n");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_unknown_middle_is_asked_for() {
        let mut m = Merge::from_text("f.md", HEADS);
        assert!(m.unsure(0));
        // "All theirs" leaves it alone.
        m.set_all(Pick::Theirs);
        assert_eq!((m.remaining(), m.undo.len()), (1, 0));
        m.apply(Ask::Cut(0, 1));
        assert!(!m.unsure(0));
        m.set_all(Pick::Theirs);
        assert_eq!((m.remaining(), m.final_text()), (0, "a\nT2\n=======\nt\nz\n".to_string()));
        m.set_all(Pick::Ours);
        assert_eq!(m.final_text(), "a\nT\n=======\no\nz\n");
        // Another middle drops the pick made for the first; undo brings both back.
        m.apply(Ask::Cut(0, 2));
        assert_eq!(m.remaining(), 1);
        assert!(m.undo());
        assert_eq!(m.final_text(), "a\nT\n=======\no\nz\n");
        // CRLF files keep their line ends.
        let mut m = Merge::from_text("f.md", &HEADS.replace('\n', "\r\n"));
        m.set_cut(0, 1);
        m.set_all(Pick::Theirs);
        assert_eq!(m.final_text(), "a\r\nT2\r\n=======\r\nt\r\nz\r\n");
    }

    #[test]
    fn a_middle_after_the_base_can_be_chosen() {
        let mut m = Merge::from_text("f.md", "<<<<<<< a\no\n||||||| b\nT\n=======\nb\n=======\nT\n=======\nt\n>>>>>>> c\n");
        assert!(m.unsure(0));
        m.set_cut(0, 1);
        assert!(matches!(&m.segs[0], Seg::Conflict { ours, base: Some(b), theirs, .. } if ours == "o\n" && b == "T\n=======\nb\n" && theirs == "T\n=======\nt\n"));
    }

    #[test]
    fn markers_of_another_length() {
        assert_eq!(attr_size("a: conflict-marker-size: 12\n"), 12);
        assert_eq!(attr_size("a: conflict-marker-size: unspecified\n"), 7);
        assert_eq!(attr_size("a: conflict-marker-size: 0\n"), 7);
        // The usual markers are the file's own text then.
        let t = "<<<<<<< sample\n<<<<<<<<< HEAD\no\n=======\n=========\nt\n>>>>>>>>> c\n>>>>>>> sample\n";
        let mut m = Merge::load("f.md", t, 9);
        assert_eq!((m.counts().1, m.remaining()), (1, 1));
        assert_eq!(super::build(&m.segs, 9), t);
        m.set_one(0, Pick::Ours);
        assert_eq!((m.remaining(), m.final_text()), (0, "<<<<<<< sample\no\n=======\n>>>>>>> sample\n".to_string()));
    }

    const TWO: &str = "a\n<<<<<<< HEAD\no1\n=======\nt1\n>>>>>>> feat\nb\n<<<<<<< HEAD\no2\n=======\nt2\n>>>>>>> feat\nc\n";

    #[test]
    fn parses_and_builds() {
        let t = "a\n<<<<<<< HEAD\nours\n||||||| base\norig\n=======\ntheirs\n>>>>>>> feature\nz\n";
        let mut s = parse(t);
        assert_eq!(s.len(), 3);
        assert_eq!(build(&s), "a\n<<<<<<< HEAD\nours\n||||||| base\norig\n=======\ntheirs\n>>>>>>> feature\nz\n");
        if let Seg::Conflict { pick, .. } = &mut s[1] {
            *pick = Pick::Both;
        }
        assert_eq!(build(&s), "a\nours\ntheirs\nz\n");
        if let Seg::Conflict { pick, .. } = &mut s[1] {
            *pick = Pick::Theirs;
        }
        assert_eq!(build(&s), "a\ntheirs\nz\n");
    }

    #[test]
    fn counts_markers() {
        assert_eq!(marker_count(TWO), 2);
        assert_eq!(marker_count("a\n<<<<<<<< not a marker\n"), 0);
        assert_eq!(marker_count("<<<<<<<\nx\n"), 1);
        assert_eq!(marker_count(""), 0);
    }

    #[test]
    fn a_block_without_its_opening_line_is_still_unresolved() {
        // Only "<<<<<<< HEAD" deleted by hand.
        assert_eq!(marker_count("a\no1\n=======\nt1\n>>>>>>> feat\nb\n"), 1);
        assert_eq!(marker_count("a\no1\nt1\n>>>>>>> feat\n"), 1);
        assert_eq!(marker_count("a\n=======\n"), 1);
        assert_eq!(marker_count("x\n|||||||  base\ny\n"), 1);
        // Two blocks, one missing its opening line.
        assert_eq!(marker_count(&TWO.replacen("<<<<<<< HEAD\n", "", 1)), 2);
        // Longer runs are not markers.
        assert_eq!(marker_count("========\n>>>>>>>>\n"), 0);
        let mut m = Merge::from_text("f.txt", TWO);
        m.result = "a\no1\n=======\nt1\n>>>>>>> feat\n".into();
        m.manual = true;
        assert_eq!(m.remaining(), 1);
    }

    #[test]
    fn steps_round_the_ends() {
        assert_eq!(step(0, 3, true), 1);
        assert_eq!(step(2, 3, true), 0);
        assert_eq!(step(0, 3, false), 2);
        assert_eq!(step(0, 0, true), 0);
        assert_eq!(step(0, 1, false), 0);
    }

    #[test]
    fn finds_the_next_open_conflict() {
        use Pick::*;
        assert_eq!(next_open(&[Ours, None, None], 0), Some(1));
        assert_eq!(next_open(&[None, Ours, Theirs], 1), Some(0));
        assert_eq!(next_open(&[Ours, Theirs], 0), Option::None);
        assert_eq!(next_open(&[None], 0), Option::None);
        assert_eq!(next_open(&[], 0), Option::None);
    }

    #[test]
    fn remaining_and_dirty() {
        let mut m = Merge::from_text("f.txt", TWO);
        assert_eq!((m.remaining(), m.dirty()), (2, false));
        m.set_one(0, Pick::Ours);
        assert_eq!((m.remaining(), m.dirty(), m.cur), (1, true, 1));
        // Picking it again clears it.
        m.set_one(0, Pick::Ours);
        assert_eq!((m.remaining(), m.dirty()), (2, false));
        // A hand edit counts the markers left in the text.
        m.result = "a\nmine\nb\n<<<<<<< HEAD\no2\n=======\nt2\n>>>>>>> feat\nc\n".into();
        m.manual = true;
        assert_eq!((m.remaining(), m.dirty()), (1, true));
    }

    #[test]
    fn asks_before_overwriting_hand_edits() {
        let mut m = Merge::from_text("f.txt", TWO);
        // Nothing edited by hand: takes effect at once.
        assert!(m.request(Ask::All(Pick::Theirs)).is_none());
        assert_eq!(m.result, "a\nt1\nb\nt2\nc\n");
        assert!(m.ask.is_none());
        m.result.push_str("edited\n");
        m.manual = true;
        assert!(m.request(Ask::All(Pick::Ours)).is_none());
        assert_eq!(m.ask, Some(Ask::All(Pick::Ours)));
        assert!(m.result.ends_with("edited\n"), "kept until confirmed");
        assert!(m.request(Ask::One(0, Pick::Ours)).is_none());
        assert_eq!(m.ask, Some(Ask::One(0, Pick::Ours)));
        // Confirmed.
        m.ask = None;
        assert!(m.apply(Ask::All(Pick::Ours)).is_none());
        assert_eq!((m.result.as_str(), m.manual), ("a\no1\nb\no2\nc\n", false));
    }

    #[test]
    fn back_asks_only_with_unsaved_work() {
        let mut m = Merge::from_text("f.txt", TWO);
        assert!(matches!(m.request(Ask::Back), Some(Out::Close)));
        m.set_one(1, Pick::Both);
        assert!(m.request(Ask::Back).is_none());
        assert_eq!(m.ask, Some(Ask::Back));
        assert!(matches!(m.apply(Ask::Back), Some(Out::Close)));
    }

    #[test]
    fn navigation_wraps_and_leaves_the_result_tab() {
        let mut m = Merge::from_text("f.txt", TWO);
        m.result_tab = true;
        m.go(false);
        assert_eq!((m.cur, m.result_tab, m.scroll), (1, false, true));
        m.go(true);
        assert_eq!(m.cur, 0);
    }

    #[test]
    fn an_unclosed_block_is_kept_as_it_was() {
        // Base section and odd marker text included: nothing dropped or rewritten.
        let t = "a\n<<<<<<<   HEAD  \nours\n||||||| base\norig\n";
        assert_eq!(build(&parse(t)), t);
        let t = "a\n<<<<<<< HEAD\nours\n||||||| b\norig\n=======\ntheirs\n";
        assert_eq!(build(&parse(t)), t);
        // A closed block before an unclosed one still parses.
        let t = "<<<<<<< HEAD\no\n=======\nt\n>>>>>>> x\nmid\n<<<<<<< HEAD\nrest\n";
        let s = parse(t);
        assert!(matches!(s.first(), Some(Seg::Conflict { .. })), "the closed block stays a conflict");
        assert_eq!(build(&s), t);
    }

    #[test]
    fn an_unclosed_block_blocks_saving_until_fixed_by_hand() {
        // Only an unclosed block: no conflict to pick, but not resolved either.
        let mut m = Merge::from_text("f.txt", "a\n<<<<<<< HEAD\nours\n=======\ntheirs\n");
        assert_eq!((m.counts().1, m.remaining()), (0, 1));
        // Hand edit that keeps the opening line: still unresolved; dropping it resolves.
        m.result = "a\n<<<<<<< HEAD\nours\n".into();
        m.manual = true;
        assert_eq!(m.remaining(), 1);
        m.result = "a\nours\n".into();
        assert_eq!(m.remaining(), 0);
        // After a closed block: both count until picked.
        let mut m = Merge::from_text("f.txt", "<<<<<<< HEAD\no\n=======\nt\n>>>>>>> x\nmid\n<<<<<<< HEAD\nrest\n");
        assert_eq!(m.remaining(), 2);
        m.set_one(0, Pick::Ours);
        assert_eq!(m.remaining(), 1);
        // A file with no markers at all stays saveable.
        assert_eq!(Merge::from_text("f.txt", "plain\n").remaining(), 0);
    }

    #[test]
    fn can_auto_only_where_a_line_merge_exists() {
        // First block: same text on both sides (merges); second: different text, no base.
        let t = "<<<<<<< HEAD\nx\n=======\nx\n>>>>>>> b\n<<<<<<< HEAD\no\n=======\nt\n>>>>>>> b\n";
        let m = Merge::from_text("f.txt", t);
        assert!(m.can_auto(0));
        assert!(!m.can_auto(1));
        assert!(!m.can_auto(9));
        assert!(key_help().iter().any(|(k, _)| k.contains("Alt+5")));
    }

    #[test]
    fn line_ends_follow_the_most_common() {
        assert!(crlf_mostly("a\r\nb\r\n"));
        assert!(crlf_mostly("a\r\nb\n"));
        assert!(!crlf_mostly("a\nb\nc\r\n"));
        assert!(!crlf_mostly("a\nb\n"));
        assert!(!crlf_mostly(""));
    }

    #[test]
    fn saving_over_an_outside_change_asks() {
        let dir = std::env::temp_dir().join(format!("devsuite-merge-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("f.txt"), TWO).unwrap();
        let mut m = Merge::open(&dir.to_string_lossy(), "f.txt").unwrap();
        m.set_all(Pick::Ours);
        assert!(matches!(m.save(), Some(Out::Save(t)) if t == "a\no1\nb\no2\nc\n"));
        // Edited elsewhere meanwhile: ask, and save only once confirmed.
        std::fs::write(dir.join("f.txt"), "changed\n").unwrap();
        assert!(m.save().is_none());
        assert_eq!(m.ask, Some(Ask::Disk));
        m.ask = None;
        assert!(matches!(m.apply(Ask::Disk), Some(Out::Save(_))));
        // Removed elsewhere also asks.
        std::fs::remove_file(dir.join("f.txt")).unwrap();
        assert!(m.save().is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn every_pick_key_is_listed() {
        assert_eq!(PICK_KEYS.len(), 4);
        assert!(PICK_KEYS.iter().all(|(_, p)| *p != Pick::None));
        assert!(key_help().iter().any(|(k, _)| k.contains("Alt+4")));
    }

    #[test]
    fn the_files_own_marker_like_lines_do_not_block_saving() {
        // A Markdown heading underline of exactly seven "=" in the common text and in theirs.
        let t = "Title\n=======\n<<<<<<< HEAD\no\n=======\nt\n=======\n>>>>>>> x\n";
        let mut m = Merge::from_text("README.md", t);
        assert_eq!(m.remaining(), 1);
        m.set_one(0, Pick::Theirs);
        assert_eq!(m.remaining(), 0);
        // Hand-edited: only markers beyond the file's own count.
        m.result = "Title\n=======\nt\n=======\n".into();
        m.manual = true;
        assert_eq!(m.remaining(), 0);
        m.result = "Title\n=======\n<<<<<<< HEAD\no\n=======\nt\n>>>>>>> x\n".into();
        assert_eq!(m.remaining(), 1);
        // No conflicts at all, but an underline: nothing left to resolve.
        let m = Merge::from_text("a.md", "Title\n=======\n");
        assert_eq!(m.remaining(), 0);
    }

    #[test]
    fn undo_steps_back_picks_and_hand_edits() {
        let mut m = Merge::from_text("f.txt", TWO);
        assert!(!m.undo());
        m.set_one(0, Pick::Ours);
        m.set_one(1, Pick::Theirs);
        assert_eq!(m.result, "a\no1\nb\nt2\nc\n");
        assert!(m.undo());
        assert_eq!((m.picks(), m.cur), (vec![Pick::Ours, Pick::None], 1));
        // A hand edit replaced by "take all" comes back.
        m.result = "hand\n".into();
        m.manual = true;
        m.apply(Ask::All(Pick::Theirs));
        assert!(!m.manual);
        assert!(m.undo());
        assert_eq!((m.result.as_str(), m.manual), ("hand\n", true));
        assert!(m.undo());
        assert_eq!(m.picks(), vec![Pick::None, Pick::None]);
        assert!(!m.undo());
        // A "take all" that changes nothing is not an undo step.
        m.set_all(Pick::None);
        assert!(m.undo.is_empty());
        for _ in 0..UNDO_MAX + 10 {
            m.set_one(0, Pick::Ours);
        }
        assert_eq!(m.undo.len(), UNDO_MAX);
    }

    #[test]
    fn f8_goes_to_the_next_open_conflict() {
        let three = format!("{TWO}<<<<<<< HEAD\no3\n=======\nt3\n>>>>>>> feat\n");
        let mut m = Merge::from_text("f.txt", &three);
        m.set_one(1, Pick::Ours); // moves on to 2
        m.cur = 0;
        assert!(m.go_open());
        assert_eq!(m.cur, 2);
        m.set_one(0, Pick::Ours);
        m.set_one(2, Pick::Ours);
        assert!(!m.go_open());
        // The only open one is the current one: stay there.
        let mut m = Merge::from_text("f.txt", TWO);
        m.set_one(1, Pick::Ours);
        m.cur = 0;
        assert!(m.go_open());
        assert_eq!(m.cur, 0);
    }

    #[test]
    fn keeps_a_bom_and_finds_a_marker_after_it() {
        let m = Merge::from_text("f.txt", "\u{feff}<<<<<<< HEAD\nx\n=======\ny\n>>>>>>> b\n");
        assert_eq!(m.remaining(), 1);
        assert!(!m.result.starts_with('\u{feff}'));
        let mut m = m;
        m.set_all(Pick::Theirs);
        assert_eq!(m.final_text(), "\u{feff}y\n");
    }

    #[test]
    fn crlf_save_does_not_double_pasted_crlf() {
        let mut m = Merge::from_text("f.txt", "a\r\nb\r\n");
        m.result = "a\r\nb\nc\r\n".into();
        m.manual = true;
        assert_eq!(m.final_text(), "a\r\nb\r\nc\r\n");
    }

    #[test]
    fn refuses_binary_and_non_utf8_files() {
        let dir = std::env::temp_dir().join(format!("devsuite-merge-bin-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("a.bin"), b"<<<<<<< HEAD\n\0\x01\n").unwrap();
        std::fs::write(dir.join("b.txt"), b"caf\xe9\n").unwrap();
        let repo = dir.to_string_lossy().to_string();
        assert!(Merge::open(&repo, "a.bin").is_err());
        assert!(Merge::open(&repo, "b.txt").is_err());
        assert!(Merge::open(&repo, "missing.txt").is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_binary_or_missing_file_in_a_repository_opens_to_take_a_side() {
        let dir = std::env::temp_dir().join(format!("devsuite-merge-whole-{}", std::process::id()));
        std::fs::create_dir_all(dir.join(".git")).unwrap();
        std::fs::write(dir.join(".git").join("MERGE_HEAD"), "0123456789abcdef\n").unwrap();
        std::fs::write(dir.join("a.bin"), b"\0\x01").unwrap();
        std::fs::write(dir.join("b.txt"), b"caf\xe9\n").unwrap();
        std::fs::write(dir.join("c.txt"), b"kept\n").unwrap();
        std::fs::write(dir.join("d.txt"), TWO).unwrap();
        let repo = dir.to_string_lossy().to_string();
        let why = |f: &str| Merge::open(&repo, f).unwrap().whole.map(|w| (w.why, w.theirs_ref));
        let r = "01234567".to_string();
        assert_eq!(why("a.bin"), Some((Why::Binary, r.clone())));
        assert_eq!(why("b.txt"), Some((Why::NotUtf8, r.clone())));
        assert_eq!(why("c.txt"), Some((Why::NoMarks, r.clone())));
        assert_eq!(why("missing.txt"), Some((Why::Missing, r)));
        assert_eq!(why("d.txt"), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn reads_the_sides_from_the_index() {
        let out = "100644 aa1 1\tdir/a b.png\0100644 bb2 2\tdir/a b.png\0100644 cc3 3\tdir/a b.png\0";
        assert_eq!(parse_stages(out), [Some("bb2".into()), Some("cc3".into())]);
        assert_eq!(parse_stages("100644 aa1 1\tx\0100644 cc3 3\tx\0"), [None, Some("cc3".into())]);
        assert_eq!(parse_stages(""), [None, None]);
        assert_eq!(parse_size("bb2 blob 20480\ncc3 missing\n", "bb2"), Some(20480));
        assert_eq!(parse_size("bb2 blob 20480\ncc3 missing\n", "cc3"), None);
    }

    #[test]
    fn taking_a_side_runs_the_right_commands() {
        let cmds = |t, has, disk| take_cmds("[id].png", t, has, disk).iter().map(|c| c.join(" ")).collect::<Vec<_>>();
        assert_eq!(cmds(Take::Ours, [true, true], true), ["checkout --ours -- :(literal)[id].png", "add -- :(literal)[id].png"]);
        assert_eq!(cmds(Take::Theirs, [true, true], false), ["checkout --theirs -- :(literal)[id].png", "add -- :(literal)[id].png"]);
        // Deleted by them: keeping ours leaves the file on the disk alone, theirs removes it.
        assert_eq!(cmds(Take::Ours, [true, false], true), ["add -- :(literal)[id].png"]);
        assert_eq!(cmds(Take::Ours, [true, false], false), ["checkout --ours -- :(literal)[id].png", "add -- :(literal)[id].png"]);
        assert_eq!(cmds(Take::Theirs, [true, false], true), ["rm -q -f -- :(literal)[id].png"]);
        assert_eq!(cmds(Take::Disk, [true, true], true), ["add -- :(literal)[id].png"]);
    }

    #[test]
    fn a_side_changed_throughout_marks_every_line_next_to_marked_words() {
        let segs = parse("<<<<<<< a\nlet total = price * qty;\nround();\n=======\nlet total = price * count;\nfloor();\n>>>>>>> b\n");
        let Some(Seg::Conflict { changed, words, .. }) = segs.first() else { panic!("no conflict") };
        assert!(!words.0.is_empty());
        assert_eq!(changed.0, [true, true]);
        assert_eq!(changed.1, [true, true]);
    }

    #[test]
    fn only_measured_segments_out_of_view_are_skipped() {
        let view = egui::Rangef::new(100.0, 700.0);
        assert!(!out_of_view(5000.0, 0.0, view));
        assert!(out_of_view(5000.0, 50.0, view));
        assert!(out_of_view(-300.0, 100.0, view));
        assert!(!out_of_view(-300.0, 500.0, view));
        assert!(!out_of_view(300.0, 50.0, view));
    }

    #[test]
    fn redo_brings_back_what_undo_stepped_over() {
        let mut m = Merge::from_text("f.txt", TWO);
        assert!(!m.redo());
        m.set_one(0, Pick::Ours);
        // Hand edits after the last pick are not lost by Ctrl+Z: Ctrl+Y brings them back.
        m.result = "typed by hand\n".into();
        m.manual = true;
        assert!(m.undo());
        assert_eq!((m.picks(), m.manual), (vec![Pick::None, Pick::None], false));
        assert!(m.redo());
        assert_eq!((m.result.as_str(), m.manual, m.picks()), ("typed by hand\n", true, vec![Pick::Ours, Pick::None]));
        assert!(!m.redo());
        // Undo, then a new pick: the redo chain ends.
        assert!(m.undo());
        m.set_one(1, Pick::Theirs);
        assert!(!m.redo());
        assert!(m.undo());
        assert!(m.redo());
        assert_eq!(m.picks(), vec![Pick::None, Pick::Theirs]);
    }

    #[test]
    fn merges_blocks_whose_sides_touch_different_lines() {
        // Same text on both sides, or one side as the base.
        assert_eq!(auto_merge("x\n", None, "x\n").as_deref(), Some("x\n"));
        assert_eq!(auto_merge("x\n", None, "y\n"), None);
        assert_eq!(auto_merge("b\n", Some("b\n"), "t\n").as_deref(), Some("t\n"));
        assert_eq!(auto_merge("o\n", Some("b\n"), "b\n").as_deref(), Some("o\n"));
        // Different lines changed on each side, apart and next to each other.
        assert_eq!(auto_merge("A\nb\nc\n", Some("a\nb\nc\n"), "a\nb\nC\n").as_deref(), Some("A\nb\nC\n"));
        assert_eq!(auto_merge("A\nb\n", Some("a\nb\n"), "a\nB\n").as_deref(), Some("A\nB\n"));
        // A deletion on one side, an edit elsewhere on the other.
        assert_eq!(auto_merge("b\nc\n", Some("a\nb\nc\n"), "a\nb\nC\n").as_deref(), Some("b\nC\n"));
        // The same change on both sides is taken once.
        assert_eq!(auto_merge("A\nb\nX\n", Some("a\nb\nc\n"), "A\nb\nc\n").as_deref(), Some("A\nb\nX\n"));
        // The same line changed differently: a real conflict.
        assert_eq!(auto_merge("X\nb\n", Some("a\nb\n"), "Y\nb\n"), None);
        // Insertions at the same place, or next to the other side's change: order unknown.
        assert_eq!(auto_merge("a\n1\nb\n", Some("a\nb\n"), "a\n2\nb\n"), None);
        assert_eq!(auto_merge("a\n1\nb\n", Some("a\nb\n"), "a\nB\n"), None);
        // Empty sides and no trailing newline do not panic.
        assert_eq!(auto_merge("", Some(""), "").as_deref(), Some(""));
        assert_eq!(auto_merge("", Some("a\nb\n"), "a\nB\n"), None);
        assert_eq!(auto_merge("A\nb", Some("a\nb"), "a\nB").as_deref(), Some("A\nB"));
        assert_eq!(auto_merge("A\nb\nc", Some("a\nb\nc"), "a\nb\nC").as_deref(), Some("A\nb\nC"));
        // Too long to compare: left for the user.
        let big: String = (0..1200).map(|i| format!("{i}\n")).collect();
        assert_eq!(auto_merge(&format!("x\n{big}"), Some(&big), &format!("{big}y\n")), None);
    }

    #[test]
    fn takes_simple_merges_as_one_step() {
        let t = "<<<<<<< HEAD\nA\nb\nc\n||||||| base\na\nb\nc\n=======\na\nb\nC\n>>>>>>> x\nmid\n<<<<<<< HEAD\nX\n||||||| base\na\n=======\nY\n>>>>>>> x\n";
        let mut m = Merge::from_text("f.txt", t);
        assert_eq!(m.simple_count(), 1);
        assert_eq!(m.lines, vec![1, 15]);
        assert_eq!(m.set_simple(), 1);
        assert_eq!(m.picks(), vec![Pick::Auto, Pick::None]);
        assert_eq!((m.remaining(), m.cur), (1, 1));
        assert!(m.result.starts_with("A\nb\nC\nmid\n<<<<<<< HEAD\n"));
        assert_eq!(m.set_simple(), 0);
        assert!(m.undo());
        assert_eq!(m.picks(), vec![Pick::None, Pick::None]);
        // No merge to take for the second block.
        m.set_one(1, Pick::Auto);
        assert_eq!(m.picks(), vec![Pick::None, Pick::None]);
        m.set_one(0, Pick::Auto);
        assert_eq!(m.picks(), vec![Pick::Auto, Pick::None]);
        // Over a hand edit it asks first.
        m.manual = true;
        assert!(m.request(Ask::Simple).is_none());
        assert_eq!(m.ask, Some(Ask::Simple));
    }

    #[test]
    fn conflict_lines_count_every_marker() {
        let m = Merge::from_text("f.txt", TWO);
        assert_eq!(m.lines, vec![2, 8]);
        assert!(Merge::from_text("f.txt", "").lines.is_empty());
    }

    #[test]
    fn marks_the_lines_each_side_changed() {
        fn v(t: &str) -> Vec<&str> {
            t.split_inclusive('\n').collect()
        }
        assert_eq!(changed_lines(&v("a\nX\nc\n"), &v("a\nb\nc\n")), vec![false, true, false]);
        assert_eq!(changed_lines(&v("a\nb\n"), &v("a\nb\n")), vec![false, false]);
        // An added line at the end.
        assert_eq!(changed_lines(&v("a\nb\nn\n"), &v("a\nb\n")), vec![false, false, true]);
        // Every line differs, or nothing to mark: no tint.
        assert!(changed_lines(&v("x\ny\n"), &v("a\nb\n")).is_empty());
        assert!(changed_lines(&[], &v("a\n")).is_empty());
        // Against the base when there is one, else against the other side.
        assert_eq!(side_changes("A\nb\n", Some("a\nb\n"), "a\nb\nc\n"), (vec![true, false], vec![false, false, true]));
        assert_eq!(side_changes("a\nX\n", None, "a\nY\n"), (vec![false, true], vec![false, true]));
        // Parsed blocks carry the marks.
        let s = parse("<<<<<<< HEAD\nk\no\n=======\nk\nt\n>>>>>>> x\n");
        assert!(matches!(&s[0], Seg::Conflict { changed, .. } if *changed == (vec![false, true], vec![false, true])));
    }

    #[test]
    fn marks_the_changed_words_inside_edited_lines() {
        // Against the base: only what each side changed in that line.
        let (o, t) = side_words("let total = price * qty;\n", Some("let total = price;\n"), "let sum = price;\nnew line here\n");
        assert_eq!(o.len(), 1);
        assert!(!o[0].is_empty());
        assert_eq!(t.len(), 2);
        assert_eq!(t[0].iter().map(|r| &"let sum = price;"[r.clone()]).collect::<Vec<_>>(), vec!["sum"]);
        assert!(t[1].is_empty(), "an added line has no words to mark");
        // Nothing alike, or nothing changed: no marks.
        assert!(changed_words("abc\n", "xyz\n").is_empty());
        assert!(changed_words("same\n", "same\n").is_empty());
        assert!(changed_words("", "").is_empty());
    }

    #[test]
    fn a_second_base_marker_does_not_drop_the_base() {
        let s = parse("<<<<<<< HEAD\no\n||||||| b\none\n||||||| x\ntwo\n=======\nt\n>>>>>>> f\n");
        assert!(matches!(&s[0], Seg::Conflict { base: Some(b), .. } if b == "one\n||||||| x\ntwo\n"));
    }

    #[test]
    fn result_lines_know_their_side() {
        use Zone::*;
        let t = "a\n=======\n<<<<<<< HEAD\no\n||||||| b\nb\n=======\nt\n>>>>>>> x\nz";
        let z = zones(t);
        assert_eq!(z.iter().map(|x| x.0).collect::<Vec<_>>(), vec![Plain, Plain, Marker, Ours, Marker, Base, Marker, Theirs, Marker, Plain]);
        assert_eq!(z.iter().map(|x| x.1).collect::<String>(), t, "every character is laid out");
        assert!(zones("").is_empty());
    }

    #[test]
    fn unchanged_runs_keep_only_the_lines_next_to_a_conflict() {
        assert_eq!(fold_ends(true, false), (0, 3));
        assert_eq!(fold_ends(false, false), (3, 3));
        assert_eq!(fold_ends(false, true), (3, 0));
    }

    #[test]
    fn reload_starts_over_from_the_disk() {
        let dir = std::env::temp_dir().join(format!("ds-merge-reload-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("f.txt");
        std::fs::write(&f, TWO).unwrap();
        let mut m = Merge::from_text("f.txt", "old\n");
        m.full = f.clone();
        assert!(m.reload().is_ok());
        assert_eq!((m.remaining(), m.dirty(), m.full == f), (2, false, true));
        std::fs::remove_file(&f).unwrap();
        // The file is gone: the work here stays.
        assert!(m.reload().is_err());
        assert_eq!(m.remaining(), 2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn finds_the_next_marker_line_by_char() {
        // "é" is two bytes but one char: ranges count chars, as the editor cursor does.
        let t = "é\n<<<<<<< HEAD\nx\n=======\ny\n>>>>>>> b\n";
        assert_eq!(next_marker(t, 0), Some((2, 14)));
        assert_eq!(next_marker(t, 14), Some((17, 24)));
        assert_eq!(next_marker(t, 24), Some((27, 36)));
        // Past the last one: round to the first.
        assert_eq!(next_marker(t, 36), Some((2, 14)));
        assert_eq!(next_marker("a\r\n=======\r\nb\n", 0), Some((3, 10)));
        assert_eq!(next_marker("no markers\n", 0), None);
        assert_eq!(next_marker("", 5), None);
    }

    #[test]
    fn bulk_actions_follow_the_state() {
        let mut m = Merge::from_text("f.txt", TWO);
        assert_eq!(bulk_items(&m, 0), vec![Bulk::Ours, Bulk::Theirs, Bulk::Undo, Bulk::Redo]);
        m.set_one(0, Pick::Ours);
        assert_eq!(bulk_items(&m, 1), vec![Bulk::Ours, Bulk::Theirs, Bulk::Clear, Bulk::Undo, Bulk::Redo]);
        assert_eq!(card_picks(false), vec![Pick::Ours, Pick::Theirs, Pick::Both, Pick::BothRev]);
        assert_eq!(card_picks(true).last(), Some(&Pick::Auto));
    }

    #[test]
    fn a_side_with_nothing_to_see_says_so() {
        assert!(blank_note("").is_some());
        assert!(blank_note("\n  \t\n").is_some());
        assert_ne!(blank_note(""), blank_note("\n"));
        assert_eq!(blank_note("\n    x\n"), None);
    }

    #[test]
    fn mixed_line_ends_are_kept_line_by_line() {
        // Common text of both kinds; ours CRLF, theirs LF.
        let t = "a\r\nb\n<<<<<<< HEAD\r\nx\r\n=======\r\nx\ny\n>>>>>>> t\r\nc\r\nd\n";
        let mut m = Merge::from_text("f.txt", t);
        m.set_all(Pick::Theirs);
        assert_eq!(m.result, "a\nb\nx\ny\nc\nd\n");
        assert_eq!(m.final_text(), "a\r\nb\nx\ny\nc\r\nd\n");
        m.set_all(Pick::Ours);
        assert_eq!(m.final_text(), "a\r\nb\nx\r\nc\r\nd\n");
        // A hand edit: untouched lines keep their ends, the new one ends as most do.
        m.result = "a\nb\nx\nnew\nc\nd\n".into();
        m.manual = true;
        assert_eq!(m.final_text(), "a\r\nb\nx\r\nnew\r\nc\r\nd\n");
        // The whole file in conflict over its line ends: theirs is LF throughout.
        let mut m = Merge::from_text("f.txt", "<<<<<<< HEAD\na\r\nb\r\nc\r\nd\r\n=======\na\nb\n>>>>>>> t\n");
        m.set_all(Pick::Theirs);
        assert_eq!(m.final_text(), "a\nb\n");
        // The automatic merge of the same text keeps our line ends.
        let mut m = Merge::from_text("f.txt", "<<<<<<< HEAD\na\r\n=======\na\n>>>>>>> t\n");
        m.set_one(0, Pick::Auto);
        assert_eq!(m.final_text(), "a\r\n");
    }

    #[test]
    fn pasted_crlf_does_not_mix_into_an_lf_file() {
        let mut m = Merge::from_text("f.txt", "a\nb\n");
        m.result = "a\r\nb\n".into();
        m.manual = true;
        assert_eq!(m.final_text(), "a\nb\n");
    }

    #[test]
    fn markers_of_a_nested_or_opened_block_are_not_saved() {
        // An unclosed block swallowed by the next one: its marker is inside ours.
        let mut m = Merge::from_text("f.txt", "<<<<<<< a\no\n<<<<<<< b\nx\n=======\nt\n>>>>>>> b\n");
        m.set_one(0, Pick::Ours);
        assert_eq!(m.remaining(), 1);
        m.set_all(Pick::Theirs);
        assert_eq!(m.remaining(), 0);
        // Nested blocks: the outer one's end is left in the common text.
        let mut m = Merge::from_text("f.txt", "<<<<<<< a\n<<<<<<< b\nx\n=======\ny\n>>>>>>> b\n=======\nz\n>>>>>>> a\n");
        m.set_all(Pick::Theirs);
        assert_eq!(m.remaining(), 1);
        // The opening line removed by hand before the file was opened here.
        assert_eq!(Merge::from_text("f.txt", "o\n=======\nt\n>>>>>>> b\n").remaining(), 1);
    }

    #[test]
    fn a_middle_marker_left_by_hand_is_asked_about() {
        let by_hand = |file: &str, result: &str| {
            let mut m = Merge::from_text("f.txt", file);
            m.result = result.into();
            m.manual = true;
            m
        };
        // A block that never closes, or lost its opening line: its "=======" is git's.
        for (file, result) in [("a\n<<<<<<< HEAD\nours\n=======\ntheirs\n", "a\nours\n=======\ntheirs\n"), ("o\n=======\nt\n>>>>>>> b\n", "o\n=======\nt\n")] {
            let mut m = by_hand(file, result);
            assert_eq!((m.remaining(), m.blocked()), (1, false));
            assert!(m.save().is_none());
            assert_eq!(m.ask, Some(Ask::Marks));
            // Confirmed: it is the file's own line.
            m.ask = None;
            assert!(matches!(m.apply(Ask::Marks), Some(Out::Save(t)) if t == result));
        }
        // A heading in ours, base and theirs is one line of the result, not three.
        let block = "<<<<<<< a\nT\n=======\no\n||||||| b\nT\n=======\nb\n=======\nT\n=======\nt\n>>>>>>> c\n";
        assert_eq!(own_marks(&parse("<<<<<<< a\nT\n=======\no\n||||||| b\nb\n=======\nT\n=======\nt\n>>>>>>> c\n")), [0, 0, 1, 0]);
        assert_eq!(own_marks(&parse(block)), [0, 0, 1, 0]);
        assert_eq!(by_hand(block, "T\n=======\no\n=======\nt\n").remaining(), 1);
        assert_eq!(by_hand(block, "T\n=======\no\nt\n").remaining(), 0);
        // An opening or closing marker still refuses, without a question.
        let m = by_hand(TWO, "a\no1\n=======\nt1\n>>>>>>> feat\n");
        assert!(m.blocked());
        // Nothing left: saved at once.
        assert!(matches!(by_hand(TWO, "a\nb\n").save(), Some(Out::Save(_))));
    }

    #[test]
    fn a_heading_underline_in_a_block_is_not_taken_for_the_middle() {
        // With a base section the real middle is known.
        let s = parse("<<<<<<< a\nTitle\n=======\no\n||||||| b\nb\n=======\nt\n>>>>>>> c\n");
        assert!(matches!(&s[0], Seg::Conflict { ours, base: Some(b), theirs, .. } if ours == "Title\n=======\no\n" && b == "b\n" && theirs == "t\n"));
        // Without one it is a guess: no automatic merge.
        let s = parse("<<<<<<< a\nx\n=======\nx\n=======\n>>>>>>> c\n");
        assert!(matches!(&s[0], Seg::Conflict { theirs, merged: None, .. } if unsure_split(theirs)));
    }

    #[test]
    fn keeps_crlf() {
        let m = Merge::from_text("f.txt", "a\r\n<<<<<<< HEAD\r\nx\r\n=======\r\ny\r\n>>>>>>> b\r\n");
        assert!(m.crlf);
        assert_eq!(m.remaining(), 1);
        assert!(m.final_text().contains("\r\nx\r\n"));
    }
}
