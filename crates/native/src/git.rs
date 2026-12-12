//! Git, native (Fork-like): repository tabs, branches/tags/stashes, the commit graph, commit
//! details with colored diffs, staging, commit and fetch/pull/push. Uses the in-process backend
//! (`/git/snapshot`, `/git/commit`, `/git/diff`, `/git/exec`).

use crate::{icons, kit};
use crate::backend::{self, Pending};
use crate::theme::Palette;
use crate::Action;
use eframe::egui::{self, Color32, Pos2, RichText, Stroke};
use serde_json::{json, Value};
use std::path::PathBuf;

const LANE_COLORS: [u32; 8] = [0x2f6fe4, 0x2ea043, 0xd2992e, 0xc2456e, 0x8957e5, 0x1f9bb5, 0xe36209, 0x6e7781];
const ROW_H: f32 = 26.0;
const LANE_W: f32 = 14.0;

fn lane_color(i: u16) -> Color32 {
    let v = LANE_COLORS[i as usize % LANE_COLORS.len()];
    Color32::from_rgb((v >> 16) as u8, (v >> 8) as u8, v as u8)
}
fn red() -> Color32 {
    Color32::from_rgb(0xcf, 0x22, 0x2e)
}
fn green() -> Color32 {
    Color32::from_rgb(0x2e, 0xa0, 0x43)
}

/// What the diff pane shows.
#[derive(Clone, PartialEq)]
enum DiffSel {
    Commit { sha: String, base: Option<String>, path: String },
    Unstaged { path: String, untracked: bool },
    Staged { path: String },
    /// A file in a review / branch comparison: `git diff -M <spec> -- path`.
    Range { spec: Vec<String>, path: String, orig: Option<String> },
}

/// Code review / branch comparison: what `head` (a branch, or the working tree when empty)
/// changes compared with `base`, from their merge base. Data from `/git/review`.
struct Review {
    base: String,
    head: String,
    req: Option<Pending>,
    data: Option<Value>,
    /// 0 files, 1 findings, 2 commits
    tab: u8,
    sel: Option<String>,
    viewed: std::collections::HashSet<String>,
    focus_line: Option<u64>,
}

impl Review {
    fn new(base: String, head: String) -> Self {
        Self { base, head, req: None, data: None, tab: 0, sel: None, viewed: Default::default(), focus_line: None }
    }
}

struct Repo {
    path: String,
    snap: Option<Value>,
    snap_req: Option<Pending>,
    selected: Option<String>,
    detail: Option<Value>,
    detail_req: Option<Pending>,
    diff_sel: Option<DiffSel>,
    diff: Option<Value>,
    diff_req: Option<Pending>,
    /// The commit summary (first line); `description` is the body under it.
    message: String,
    description: String,
    /// A commit's message being loaded into the commit box (amend, undo commit).
    msg_req: Option<Pending>,
    /// Diff lines picked for staging: (hunk, line) indexes, and the last one clicked (Shift+click range).
    picked: std::collections::BTreeSet<(usize, usize)>,
    anchor: Option<(usize, usize)>,
    op_req: Option<(String, Pending)>,
    output: Option<(String, bool)>,
    filter: String,
    limit: usize,
    prompt: Option<Prompt>,
    view: Option<FileView>,
    amend: bool,
    review: Option<Review>,
    merge: Option<crate::gitmerge::Merge>,
    drag: Option<String>,
    drop_menu: Option<(String, String, Pos2)>,
    /// The git directory (`.git`, or where a worktree's `.git` file points).
    git_dir: PathBuf,
    /// History search also looks in whole commit messages (`git log --grep`).
    deep: bool,
    /// When the filter was last typed in (seconds, egui time), to wait before searching.
    filter_at: f64,
    deep_req: Option<(String, Pending)>,
    /// The last message search: (query, matching SHAs).
    deep_hits: Option<(String, std::collections::HashSet<String>)>,
}

/// A small dialog asking for a name / mode / confirmation before running git.
struct Prompt {
    kind: PKind,
    a: String,
    b: String,
    flag: bool,
    focused: bool,
}

enum PKind {
    Branch { from: String },
    Tag { at: String },
    Rename { old: String },
    Reset { to: String },
    Remote,
    Stash,
    /// Set a branch's upstream without pushing; `a` is the remote branch picked.
    Upstream { branch: String },
    /// `input` goes to git's stdin (a patch for `git apply`).
    Confirm { text: String, label: String, args: Vec<String>, input: Option<String> },
}

impl Prompt {
    fn new(kind: PKind) -> Self {
        let a = match &kind {
            PKind::Rename { old } => old.clone(),
            PKind::Reset { .. } => "mixed".into(),
            _ => String::new(),
        };
        Self { kind, a, b: String::new(), flag: true, focused: false }
    }
    fn confirm(text: impl Into<String>, label: &str, args: &[&str]) -> Self {
        Self::new(PKind::Confirm { text: text.into(), label: label.into(), args: args.iter().map(|s| s.to_string()).collect(), input: None })
    }
    fn confirm_input(text: impl Into<String>, label: &str, args: &[&str], input: String) -> Self {
        Self::new(PKind::Confirm { text: text.into(), label: label.into(), args: args.iter().map(|s| s.to_string()).collect(), input: Some(input) })
    }
}

#[derive(PartialEq, Clone, Copy)]
enum ViewKind {
    History,
    Blame,
}

/// File history or blame, shown in the right panel instead of the commit details.
struct FileView {
    kind: ViewKind,
    path: String,
    req: Option<Pending>,
    data: Option<Value>,
    sel: Option<String>,
}

fn short(s: &str) -> &str {
    &s[..s.len().min(8)]
}

/// "{n} {word}" with the English plural "s" when the UI is in English (Vietnamese has none,
/// so the i18n table cannot tell "1 commit" from "26 commits").
fn count_word(n: usize, word: &str) -> String {
    plural(n, word, crate::i18n::english())
}

fn plural(n: usize, word: &str, english: bool) -> String {
    if english && n != 1 {
        format!("{n} {word}s")
    } else {
        format!("{n} {word}")
    }
}

/// The commit message from the summary and description boxes: one summary line, a blank line,
/// then the description (left out when empty).
fn compose_message(summary: &str, description: &str) -> String {
    let s = summary.replace(['\r', '\n'], " ");
    let (s, d) = (s.trim(), description.trim());
    if d.is_empty() {
        s.to_string()
    } else {
        format!("{s}\n\n{d}")
    }
}

/// `%(upstream:track)` ("[ahead 2, behind 1]", "[gone]", "") as (ahead, behind, upstream gone).
fn parse_track(track: &str) -> (u64, u64, bool) {
    let t = track.trim().trim_start_matches('[').trim_end_matches(']');
    let (mut ahead, mut behind) = (0, 0);
    for part in t.split(',').map(str::trim) {
        if let Some(n) = part.strip_prefix("ahead ") {
            ahead = n.trim().parse().unwrap_or(0);
        } else if let Some(n) = part.strip_prefix("behind ") {
            behind = n.trim().parse().unwrap_or(0);
        }
    }
    (ahead, behind, t == "gone")
}

/// One hunk of a file's diff for `build_patch`.
struct PatchPart {
    old: u64,
    new: u64,
    lines: Vec<String>,
    /// Picked line indexes; None = the whole hunk.
    pick: Option<std::collections::BTreeSet<usize>>,
}

/// A patch for `git apply` that carries only the picked change lines of the hunks. Forward
/// (stage): an unpicked '-' line stays as context and an unpicked '+' line is left out. Reverse
/// (`git apply -R`: unstage, discard) is the other way round, so the side the patch is applied
/// to always matches. Hunk headers are recounted. None when nothing is picked.
fn build_patch(header: &[String], parts: &[PatchPart], reverse: bool) -> Option<String> {
    let mut out = String::new();
    for h in header {
        out.push_str(h.trim_end_matches(['\r', '\n']));
        out.push('\n');
    }
    let mut delta: i64 = 0;
    let mut any = false;
    for part in parts {
        let mut body = String::new();
        let (mut oc, mut nc, mut changes) = (0i64, 0i64, 0usize);
        let mut kept = false;
        for (i, l) in part.lines.iter().enumerate() {
            let picked = part.pick.as_ref().is_none_or(|s| s.contains(&i));
            let rest = l.get(1..).unwrap_or("");
            match l.chars().next() {
                Some('+') if picked => {
                    body.push_str(l);
                    nc += 1;
                    changes += 1;
                    kept = true;
                }
                Some('-') if picked => {
                    body.push_str(l);
                    oc += 1;
                    changes += 1;
                    kept = true;
                }
                // The line stays where the patch is applied: it becomes context.
                Some('+') if reverse => {
                    body.push(' ');
                    body.push_str(rest);
                    oc += 1;
                    nc += 1;
                    kept = true;
                }
                Some('-') if !reverse => {
                    body.push(' ');
                    body.push_str(rest);
                    oc += 1;
                    nc += 1;
                    kept = true;
                }
                Some('+') | Some('-') => {
                    kept = false;
                    continue;
                }
                // "\ No newline at end of file" belongs to the line before it.
                Some('\\') => {
                    if !kept {
                        continue;
                    }
                    body.push_str(l);
                }
                _ => {
                    body.push(' ');
                    body.push_str(rest);
                    oc += 1;
                    nc += 1;
                    kept = true;
                }
            }
            body.push('\n');
        }
        if changes == 0 {
            continue;
        }
        // An empty range is numbered by the line before it.
        let (old_start, new_start) = if reverse {
            let n = part.new as i64;
            (n - delta + i64::from(nc == 0) - i64::from(oc == 0), n)
        } else {
            let o = part.old as i64;
            (o, o + delta + i64::from(oc == 0) - i64::from(nc == 0))
        };
        out.push_str(&format!("@@ -{},{} +{},{} @@\n", old_start.max(0), oc, new_start.max(0), nc));
        out.push_str(&body);
        delta += nc - oc;
        any = true;
    }
    any.then_some(out)
}

/// What the diff can do with its hunks and lines: stage them (unstaged diff) or unstage them
/// (staged diff). Other diffs are read-only.
#[derive(Clone, Copy, PartialEq)]
enum PatchMode {
    Stage,
    Unstage,
}

/// A hunk `git apply` can take on its own: a text diff of a file that stays (not a new or
/// deleted file, not a combined diff of a conflict).
fn patchable(h: &Value) -> bool {
    let header: Vec<&str> = h["header"].as_array().map(|a| a.iter().filter_map(Value::as_str).collect()).unwrap_or_default();
    header.first().is_some_and(|l| l.starts_with("diff --git"))
        && !header.iter().any(|l| l.starts_with("new file mode") || l.starts_with("deleted file mode"))
        && h["head"].as_str().is_some_and(|s| s.starts_with("@@ -"))
}

fn json_lines(v: &Value) -> Vec<String> {
    v.as_array().map(|a| a.iter().map(|x| x.as_str().unwrap_or("").to_string()).collect()).unwrap_or_default()
}

/// The path in a `.git` file ("gitdir: <path>"), as linked worktrees and submodules have.
fn parse_gitdir(text: &str) -> Option<&str> {
    text.trim_start_matches('\u{feff}').lines().find_map(|l| l.trim().strip_prefix("gitdir:")).map(str::trim).filter(|s| !s.is_empty())
}

/// The repository's git directory: `<repo>/.git` when it is a folder; in a linked worktree (or a
/// submodule) `.git` is a file pointing at it, relative to the work tree when not absolute.
fn git_dir(repo: &str) -> PathBuf {
    let dot = PathBuf::from(repo).join(".git");
    if dot.is_file() {
        if let Some(d) = std::fs::read_to_string(&dot).ok().as_deref().and_then(parse_gitdir) {
            let d = PathBuf::from(d);
            return if d.is_absolute() { d } else { PathBuf::from(repo).join(d) };
        }
    }
    dot
}

/// Commit SHAs, one per line (`git log --format=%H`).
fn parse_shas(out: &str) -> std::collections::HashSet<String> {
    out.lines().map(str::trim).filter(|l| l.len() == 40 && l.bytes().all(|b| b.is_ascii_hexdigit())).map(str::to_string).collect()
}

/// `git log` arguments that find commits whose whole message (subject and body) contains `q`,
/// case-insensitive and taken literally, on every branch.
fn grep_args(q: &str, max: usize) -> Vec<String> {
    vec!["log".into(), "--all".into(), "--regexp-ignore-case".into(), "--fixed-strings".into(), format!("--grep={q}"), "--format=%H".into(), format!("--max-count={max}")]
}

/// Remote branch names of a snapshot ("origin/main"), without the "origin/HEAD" pointers.
fn remote_branch_names(snap: &Value) -> Vec<String> {
    snap["refs"]["remotes"].as_array().into_iter().flatten().filter_map(|r| r["name"].as_str()).filter(|n| !n.ends_with("/HEAD") && n.contains('/')).map(str::to_string).collect()
}

/// The upstream to offer for `branch`: its current one, else `<remote>/<branch>`, else a remote
/// branch of the same name on any remote, else the first remote branch.
fn default_upstream(branch: &str, current: Option<&str>, remote: &str, remotes: &[String]) -> String {
    let has = |n: &str| remotes.iter().any(|r| r == n);
    if let Some(c) = current.filter(|c| has(c)) {
        return c.to_string();
    }
    let same = format!("{remote}/{branch}");
    if has(&same) {
        return same;
    }
    remotes.iter().find(|r| r.split_once('/').is_some_and(|(_, b)| b == branch)).or_else(|| remotes.first()).cloned().unwrap_or_default()
}

/// A merge / rebase / cherry-pick / revert that stopped half way: (name, git command). `g` is
/// the git directory (see `git_dir`).
fn op_state(g: &std::path::Path) -> Option<(&'static str, &'static str)> {
    if g.join("rebase-merge").exists() || g.join("rebase-apply").exists() {
        Some(("Rebase", "rebase"))
    } else if g.join("MERGE_HEAD").exists() {
        Some(("Merge", "merge"))
    } else if g.join("CHERRY_PICK_HEAD").exists() {
        Some(("Cherry-pick", "cherry-pick"))
    } else if g.join("REVERT_HEAD").exists() {
        Some(("Revert", "revert"))
    } else {
        None
    }
}

impl Repo {
    fn new(ctx: &egui::Context, path: String) -> Self {
        let mut r = Self {
            path,
            snap: None,
            snap_req: None,
            selected: None,
            detail: None,
            detail_req: None,
            diff_sel: None,
            diff: None,
            diff_req: None,
            message: String::new(),
            description: String::new(),
            msg_req: None,
            picked: Default::default(),
            anchor: None,
            op_req: None,
            output: None,
            filter: String::new(),
            limit: 2000,
            prompt: None,
            view: None,
            amend: false,
            review: None,
            merge: None,
            drag: None,
            drop_menu: None,
            git_dir: PathBuf::new(),
            deep: false,
            filter_at: 0.0,
            deep_req: None,
            deep_hits: None,
        };
        r.git_dir = git_dir(&r.path);
        r.refresh(ctx);
        r
    }

    fn name(&self) -> String {
        PathBuf::from(&self.path).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| self.path.clone())
    }

    fn refresh(&mut self, ctx: &egui::Context) {
        self.snap_req = Some(backend::post(ctx, "/git/snapshot", json!({ "repo": self.path, "all": true, "limit": self.limit })));
    }

    fn select(&mut self, ctx: &egui::Context, sha: &str) {
        self.selected = Some(sha.to_string());
        self.diff_sel = None;
        self.diff = None;
        self.picked.clear();
        self.anchor = None;
        self.detail = None;
        if sha != "WIP" {
            let stash = self.snap.as_ref().and_then(|s| s["refs"]["stashes"].as_array()).is_some_and(|a| a.iter().any(|x| x["sha"] == sha));
            self.detail_req = Some(backend::post(ctx, "/git/commit", json!({ "repo": self.path, "sha": sha, "stash": stash })));
        }
    }

    fn show_diff(&mut self, ctx: &egui::Context, sel: DiffSel) {
        let args: Vec<String> = match &sel {
            DiffSel::Commit { sha, base: Some(b), path } => vec!["diff".into(), "-M".into(), b.clone(), sha.clone(), "--".into(), path.clone()],
            DiffSel::Commit { sha, base: None, path } => vec!["show".into(), "--format=".into(), sha.clone(), "--".into(), path.clone()],
            DiffSel::Unstaged { path, untracked: true } => vec!["diff".into(), "--no-index".into(), "--".into(), "/dev/null".into(), path.clone()],
            DiffSel::Unstaged { path, .. } => vec!["diff".into(), "--".into(), path.clone()],
            DiffSel::Staged { path } => vec!["diff".into(), "--cached".into(), "-M".into(), "--".into(), path.clone()],
            DiffSel::Range { spec, path, orig } => {
                let mut a: Vec<String> = vec!["diff".into(), "-M".into(), "--no-color".into()];
                a.extend(spec.iter().cloned());
                a.push("--".into());
                a.extend(orig.iter().cloned());
                a.push(path.clone());
                a
            }
        };
        self.diff_sel = Some(sel);
        self.diff = None;
        self.picked.clear();
        self.anchor = None;
        self.diff_req = Some(backend::post(ctx, "/git/diff", json!({ "repo": self.path, "args": args })));
    }

    /// Whether the WIP file a diff shows is still in its list (unstaged / staged).
    fn wip_has(&self, sel: &DiffSel) -> bool {
        let (key, path) = match sel {
            DiffSel::Unstaged { path, .. } => ("unstaged", path),
            DiffSel::Staged { path } => ("staged", path),
            _ => return true,
        };
        self.snap.as_ref().and_then(|s| s["status"][key].as_array()).is_some_and(|a| a.iter().any(|f| f["path"].as_str() == Some(path.as_str())))
    }

    /// Loads a commit's message into the empty commit box (amend, undo commit).
    fn load_message(&mut self, ctx: &egui::Context, sha: &str) {
        self.msg_req = Some(backend::post(ctx, "/git/commit", json!({ "repo": self.path, "sha": sha })));
    }

    /// Undoes the last commit and keeps its changes staged (`reset --soft HEAD~1`); its message
    /// comes back into the commit box. Asks first when the commit is already on the upstream.
    fn undo_commit(&mut self, ctx: &egui::Context) {
        let st = self.snap.as_ref().map(|s| s["status"].clone()).unwrap_or(Value::Null);
        let pushed = st["upstream"].is_string() && st["ahead"].as_u64() == Some(0);
        let label = crate::i18n::t("Hoàn tác commit");
        if pushed {
            self.prompt = Some(Prompt::confirm(crate::i18n::t("Commit cuối đã có trên upstream. Hoàn tác nó làm branch lệch với remote (sau đó phải force push). Vẫn hoàn tác?"), label, &["reset", "--soft", "HEAD~1"]));
        } else {
            self.git(ctx, label, &["reset", "--soft", "HEAD~1"]);
        }
    }

    /// HEAD has a parent, so the last commit can be undone.
    fn can_undo(&self) -> bool {
        let Some(s) = self.snap.as_ref() else { return false };
        let Some(oid) = s["status"]["oid"].as_str().filter(|o| o.len() == 40) else { return false };
        // Not among the loaded rows: let git decide.
        s["rows"].as_array().and_then(|a| a.iter().find(|r| r["sha"] == oid)).is_none_or(|r| r["parents"].as_array().is_some_and(|p| !p.is_empty()))
    }

    fn open_merge(&mut self, path: &str) {
        match crate::gitmerge::Merge::open(&self.path, path) {
            Ok(m) => {
                self.merge = Some(m);
                self.review = None;
            }
            Err(e) => self.output = Some((e, true)),
        }
    }

    fn first_conflict(&self) -> Option<String> {
        let st = &self.snap.as_ref()?["status"];
        ["unstaged", "staged"].iter().flat_map(|k| st[*k].as_array().into_iter().flatten()).find(|f| f["conflict"].as_bool().unwrap_or(false)).and_then(|f| f["path"].as_str()).map(str::to_string)
    }

    fn open_view(&mut self, ctx: &egui::Context, kind: ViewKind, path: String) {
        let route = if kind == ViewKind::History { "/git/history" } else { "/git/blame" };
        let req = backend::post(ctx, route, json!({ "repo": self.path, "path": path }));
        self.view = Some(FileView { kind, path, req: Some(req), data: None, sel: None });
        self.diff_sel = None;
        self.diff = None;
    }

    /// Opens the review view comparing `head` (empty = working tree) with `base`.
    fn start_review(&mut self, ctx: &egui::Context, base: String, head: String) {
        self.view = None;
        self.diff_sel = None;
        self.diff = None;
        let mut r = Review::new(base, head);
        r.req = Some(backend::post(ctx, "/git/review", json!({ "repo": self.path, "base": r.base, "head": r.head })));
        self.review = Some(r);
    }

    fn rerun_review(&mut self, ctx: &egui::Context) {
        if let Some(r) = self.review.as_ref() {
            let (b, h) = (r.base.clone(), r.head.clone());
            self.start_review(ctx, b, h);
        }
    }

    /// Branch names for the pickers: locals, remotes (without */HEAD), tags.
    fn ref_names(&self) -> Vec<String> {
        let Some(s) = self.snap.as_ref() else { return Vec::new() };
        let mut v = Vec::new();
        for k in ["locals", "remotes", "tags"] {
            for r in s["refs"][k].as_array().into_iter().flatten() {
                if let Some(n) = r["name"].as_str() {
                    if !n.ends_with("/HEAD") {
                        v.push(n.to_string());
                    }
                }
            }
        }
        v
    }

    fn head_name(&self) -> String {
        self.snap.as_ref().and_then(|s| s["status"]["head"].as_str()).unwrap_or("HEAD").to_string()
    }

    /// The branch a change usually goes into: main / master / develop, else another branch.
    fn default_base(&self) -> String {
        let head = self.head_name();
        let names = self.ref_names();
        for n in ["main", "master", "develop", "dev", "origin/main", "origin/master", "origin/develop"] {
            if n != head && names.iter().any(|x| x == n) {
                return n.to_string();
            }
        }
        names.into_iter().find(|n| *n != head).unwrap_or_else(|| "HEAD".into())
    }

    /// On a main branch: the newest other branch into it; otherwise the working tree into main.
    fn default_review(&self) -> (String, String) {
        let head = self.head_name();
        let mains = ["main", "master", "develop", "dev"];
        if mains.contains(&head.as_str()) {
            let other = self.snap.as_ref().and_then(|s| s["refs"]["locals"].as_array()).and_then(|a| a.iter().filter_map(|b| b["name"].as_str()).find(|n| !mains.contains(n)).map(str::to_string));
            if let Some(o) = other {
                return (head, o);
            }
        }
        (self.default_base(), String::new())
    }

    /// The first remote's name (for push -u and remote deletes).
    fn remote(&self) -> String {
        self.snap
            .as_ref()
            .and_then(|s| s["refs"]["remotes"].as_array())
            .and_then(|a| a.iter().filter_map(|r| r["name"].as_str()).filter_map(|n| n.split_once('/')).map(|x| x.0.to_string()).find(|n| n == "origin").or_else(|| a.first().and_then(|r| r["name"].as_str()).and_then(|n| n.split_once('/')).map(|x| x.0.to_string())))
            .unwrap_or_else(|| "origin".into())
    }

    fn git(&mut self, ctx: &egui::Context, label: &str, args: &[&str]) {
        self.git_input(ctx, label, args, None);
    }

    /// Runs git through `/git/exec`, `input` on its stdin. One command at a time: a second one
    /// would drop the first one's result, so it is refused with a toast.
    fn git_input(&mut self, ctx: &egui::Context, label: &str, args: &[&str], input: Option<String>) {
        if let Some((running, _)) = &self.op_req {
            kit::toast(ctx, kit::Kind::Error, crate::i18n::tf(format!("{running} đang chạy — chờ xong rồi thử lại.")));
            return;
        }
        let args: Vec<String> = args.iter().map(|s| s.to_string()).collect();
        let mut body = json!({ "repo": self.path, "args": args });
        if let Some(i) = input {
            body["input"] = Value::String(i);
        }
        self.op_req = Some((label.to_string(), backend::post(ctx, "/git/exec", body)));
    }

    /// Searches whole commit messages (`git log --grep` through `/git/exec`) once the filter has
    /// rested a moment, when that search is on. One search at a time; a newer filter is searched
    /// after the running one returns.
    fn deep_search(&mut self, ctx: &egui::Context) {
        let q = self.filter.trim().to_string();
        if !self.deep || q.chars().count() < 2 || self.deep_req.is_some() || self.deep_hits.as_ref().is_some_and(|(h, _)| *h == q) {
            return;
        }
        let wait = 0.35 - (ctx.input(|i| i.time) - self.filter_at);
        if wait > 0.0 {
            ctx.request_repaint_after(std::time::Duration::from_secs_f64(wait));
            return;
        }
        let req = backend::post(ctx, "/git/exec", json!({ "repo": self.path, "args": grep_args(&q, 5000) }));
        self.deep_req = Some((q, req));
    }

    fn poll(&mut self, ctx: &egui::Context) {
        let found = self.deep_req.as_ref().and_then(|(q, p)| p.poll().map(|r| (q.clone(), r)));
        if let Some((q, r)) = found {
            self.deep_req = None;
            let hits = match r {
                Ok(v) if v["code"].as_i64() == Some(0) => parse_shas(v["stdout"].as_str().unwrap_or("")),
                Ok(v) => {
                    self.output = Some((crate::i18n::tf(format!("Tìm trong message lỗi: {}", v["stderr"].as_str().unwrap_or("").trim())), true));
                    Default::default()
                }
                Err(e) => {
                    self.output = Some((crate::i18n::tf(format!("Tìm trong message lỗi: {e}")), true));
                    Default::default()
                }
            };
            self.deep_hits = Some((q, hits));
        }
        if let Some(r) = self.snap_req.as_ref().and_then(Pending::poll) {
            self.snap_req = None;
            match r {
                Ok(v) => {
                    self.snap = Some(v);
                    // New commits may match: search again.
                    self.deep_hits = None;
                    let first = self.snap.as_ref().and_then(|s| s["rows"][0]["sha"].as_str()).map(str::to_string);
                    let still = self.selected.as_ref().is_some_and(|sel| self.snap.as_ref().and_then(|s| s["rows"].as_array()).is_some_and(|a| a.iter().any(|x| x["sha"] == sel.as_str())));
                    if !still {
                        if let Some(f) = first {
                            self.select(ctx, &f);
                        }
                    } else if self.selected.as_deref() == Some("WIP") {
                        if let Some(sel) = self.diff_sel.clone() {
                            // A file fully staged / unstaged leaves its list: show the next one.
                            if self.wip_has(&sel) {
                                self.show_diff(ctx, sel);
                            } else {
                                self.diff_sel = None;
                                self.diff = None;
                                self.picked.clear();
                                self.anchor = None;
                            }
                        }
                    }
                }
                Err(e) => self.output = Some((e, true)),
            }
        }
        if let Some(v) = self.view.as_mut() {
            if let Some(r) = v.req.as_ref().and_then(Pending::poll) {
                v.req = None;
                match r {
                    Ok(d) => v.data = Some(d),
                    Err(e) => self.output = Some((e, true)),
                }
            }
        }
        if let Some(rv) = self.review.as_mut() {
            if let Some(r) = rv.req.as_ref().and_then(Pending::poll) {
                rv.req = None;
                match r {
                    Ok(d) => {
                        rv.data = Some(d);
                        let first = rv.data.as_ref().and_then(|d| d["files"][0].clone().as_object().cloned());
                        if let Some(f) = first {
                            let path = f.get("path").and_then(Value::as_str).unwrap_or("").to_string();
                            let orig = f.get("orig").and_then(Value::as_str).map(str::to_string);
                            let spec: Vec<String> = rv.data.as_ref().and_then(|d| d["spec"].as_array()).map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect()).unwrap_or_default();
                            rv.sel = Some(path.clone());
                            self.show_diff(ctx, DiffSel::Range { spec, path, orig });
                        }
                    }
                    Err(e) => {
                        rv.data = Some(json!({ "error": e }));
                    }
                }
            }
        }
        if let Some(r) = self.detail_req.as_ref().and_then(Pending::poll) {
            self.detail_req = None;
            match r {
                Ok(v) => self.detail = Some(v),
                Err(e) => self.output = Some((e, true)),
            }
        }
        if let Some(r) = self.diff_req.as_ref().and_then(Pending::poll) {
            self.diff_req = None;
            match r {
                Ok(v) => self.diff = Some(v),
                Err(e) => self.output = Some((e, true)),
            }
        }
        if let Some(r) = self.msg_req.as_ref().and_then(Pending::poll) {
            self.msg_req = None;
            match r {
                // Never over what the user has typed meanwhile.
                Ok(v) if self.message.trim().is_empty() && self.description.trim().is_empty() => {
                    self.message = v["subject"].as_str().unwrap_or("").to_string();
                    self.description = v["body"].as_str().unwrap_or("").to_string();
                }
                Ok(_) => {}
                Err(e) => self.output = Some((e, true)),
            }
        }
        let done = self.op_req.as_ref().and_then(|(l, p)| p.poll().map(|r| (l.clone(), r)));
        if let Some((label, r)) = done {
            self.op_req = None;
            match r {
                Ok(v) => {
                    let code = v["code"].as_i64().unwrap_or(-1);
                    let text = format!("{}{}", v["stdout"].as_str().unwrap_or(""), v["stderr"].as_str().unwrap_or("")).trim().to_string();
                    if code == 0 {
                        if label == "Commit" {
                            self.message.clear();
                            self.description.clear();
                            self.amend = false;
                        }
                        // `reset` left the undone commit in ORIG_HEAD: bring its message back.
                        if label == crate::i18n::t("Hoàn tác commit") && self.message.trim().is_empty() && self.description.trim().is_empty() {
                            self.load_message(ctx, "ORIG_HEAD");
                        }
                        let short: String = text.lines().take(4).collect::<Vec<_>>().join("\n");
                        kit::toast(ctx, kit::Kind::Ok, if short.is_empty() { crate::i18n::tf(format!("{label}: xong")) } else { format!("{label}: {short}") });
                        self.output = None;
                    } else {
                        kit::toast(ctx, kit::Kind::Error, crate::i18n::tf(format!("{label} lỗi: {text}")));
                        self.output = Some((crate::i18n::tf(format!("{label} lỗi: {text}")), true));
                    }
                }
                Err(e) => {
                    kit::toast(ctx, kit::Kind::Error, crate::i18n::tf(format!("{label} lỗi: {e}")));
                    self.output = Some((crate::i18n::tf(format!("{label} lỗi: {e}")), true));
                }
            }
            self.refresh(ctx);
        }
    }
}

pub struct Git {
    repos: Vec<Repo>,
    active: usize,
    recent: Vec<String>,
    open_path: String,
    opening: bool,
    clone_url: String,
    clone_dir: String,
    clone_req: Option<(PathBuf, Pending)>,
    open_err: Option<String>,
}

#[derive(serde::Serialize, serde::Deserialize, Default)]
struct Saved {
    open: Vec<String>,
    active: usize,
    recent: Vec<String>,
}

fn saved_path() -> PathBuf {
    devsuite_server::default_data_dir().join("native-git.json")
}

impl Git {
    pub fn new(ctx: &egui::Context) -> Self {
        let s: Saved = std::fs::read_to_string(saved_path()).ok().and_then(|s| serde_json::from_str(s.trim_start_matches('\u{feff}')).ok()).unwrap_or_default();
        let repos: Vec<Repo> = s.open.into_iter().filter(|p| PathBuf::from(p).join(".git").exists()).map(|p| Repo::new(ctx, p)).collect();
        let active = s.active.min(repos.len().saturating_sub(1));
        let clone_dir = s.recent.first().and_then(|r| PathBuf::from(r).parent().map(|p| p.to_string_lossy().into_owned())).unwrap_or_else(|| dirs::home_dir().unwrap_or_default().to_string_lossy().into_owned());
        let mut g = Self { opening: repos.is_empty(), repos, active, recent: s.recent, open_path: String::new(), clone_url: String::new(), clone_dir, clone_req: None, open_err: None };
        // Test switch: DEVSUITE_NATIVE_GIT_REPO=<path> shows that repository without saving the list.
        if let Ok(path) = std::env::var("DEVSUITE_NATIVE_GIT_REPO") {
            g.repos.push(Repo::new(ctx, path));
            g.active = g.repos.len() - 1;
            g.opening = false;
        }
        // Test switch: DEVSUITE_NATIVE_GIT_DEMO=blame=<path> | history=<path> | branch | reset | open
        if let (Ok(d), Some(r)) = (std::env::var("DEVSUITE_NATIVE_GIT_DEMO"), g.repos.get_mut(g.active)) {
            match d.split_once('=') {
                Some(("blame", f)) => r.open_view(ctx, ViewKind::Blame, f.into()),
                Some(("history", f)) => r.open_view(ctx, ViewKind::History, f.into()),
                _ if d == "branch" => r.prompt = Some(Prompt::new(PKind::Branch { from: "HEAD".into() })),
                _ if d == "reset" => r.prompt = Some(Prompt::new(PKind::Reset { to: "HEAD~1".into() })),
                _ if d == "open" => g.opening = true,
                Some(("merge", f)) => r.open_merge(f),
                Some(("drop", s)) => {
                    if let Some((a, b)) = s.split_once("..") {
                        r.drop_menu = Some((a.into(), b.into(), Pos2::new(700.0, 260.0)));
                    }
                }
                _ => {}
            }
        }
        g
    }

    fn save(&self) {
        // Screenshot runs leave the saved list alone.
        if std::env::var_os("DEVSUITE_NATIVE_SHOT").is_some() {
            return;
        }
        let s =Saved { open: self.repos.iter().map(|r| r.path.clone()).collect(), active: self.active, recent: self.recent.clone() };
        let _ = std::fs::write(saved_path(), serde_json::to_string_pretty(&s).unwrap_or_default());
    }

    fn open(&mut self, ctx: &egui::Context, path: &str) -> Result<(), String> {
        let pb = PathBuf::from(path.trim());
        let dir = if pb.is_file() { pb.parent().map(|d| d.to_path_buf()).unwrap_or(pb) } else { pb };
        let path = dir.to_string_lossy().into_owned();
        let path = path.as_str();
        let out = devsuite_server::git::run_git(path.trim(), &["rev-parse".into(), "--show-toplevel".into()], None).map_err(|e| e.to_string())?;
        if out.code != 0 {
            return Err(crate::i18n::tf(format!("Không phải git repository: {}", path.trim())));
        }
        let top = out.stdout.trim().replace('/', "\\");
        if let Some(i) = self.repos.iter().position(|r| r.path.eq_ignore_ascii_case(&top)) {
            self.active = i;
        } else {
            self.repos.push(Repo::new(ctx, top.clone()));
            self.active = self.repos.len() - 1;
        }
        self.recent.retain(|r| !r.eq_ignore_ascii_case(&top));
        self.recent.insert(0, top);
        self.recent.truncate(15);
        self.opening = false;
        self.save();
        Ok(())
    }

    /// Recently opened repositories (command palette).
    pub fn recent_repos(&self) -> Vec<String> {
        self.recent.clone()
    }

    /// Opens a folder from another tool (e.g. "Open in Git").
    pub fn open_folder(&mut self, ctx: &egui::Context, path: &str) {
        if let Err(e) = self.open(ctx, path) {
            kit::toast(ctx, kit::Kind::Error, e);
        }
    }

    pub fn ui(&mut self, ui: &mut egui::Ui, p: &Palette, actions: &mut Vec<Action>) {
        let ctx = ui.ctx().clone();
        for r in &mut self.repos {
            r.poll(&ctx);
        }
        let cloned = self.clone_req.as_ref().and_then(|(d, p)| p.poll().map(|r| (d.clone(), r)));
        if let Some((dest, r)) = cloned {
            self.clone_req = None;
            match r {
                Ok(v) if v["code"].as_i64() == Some(0) => {
                    if let Err(e) = self.open(&ctx, &dest.to_string_lossy()) {
                        self.open_err = Some(e);
                    }
                }
                Ok(v) => self.open_err = Some(crate::i18n::tf(format!("Clone thất bại: {}", v["stderr"].as_str().unwrap_or("").trim()))),
                Err(e) => self.open_err = Some(crate::i18n::tf(format!("Clone thất bại: {e}"))),
            }
        }
        // Repository tabs
        let mut close = None;
        let mut pick = None;
        // Flat repository tabs, like the WebView app's: the active one joins the view below.
        egui::Frame::new().fill(p.panel).inner_margin(egui::Margin::ZERO).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 0.0;
                for (i, r) in self.repos.iter().enumerate() {
                    let on = i == self.active && !self.opening;
                    // Long folder names are cut; the full path shows on hover.
                    let name = kit::elide(ui, &r.name(), 220.0, 13.0);
                    let tw = ui.fonts_mut(|f| f.layout_no_wrap(name.to_string(), egui::FontId::proportional(13.0), p.fg).size().x);
                    let (rect, b) = ui.allocate_exact_size(egui::vec2(tw + 46.0, 32.0), egui::Sense::click());
                    if on {
                        ui.painter().rect_filled(rect, 0.0, p.bg);
                        ui.painter().hline(rect.x_range(), rect.top() + 1.0, Stroke::new(2.0, p.accent));
                    } else if b.hovered() {
                        ui.painter().rect_filled(rect, 0.0, p.bg3);
                    }
                    ui.painter().vline(rect.right(), rect.y_range(), Stroke::new(1.0, p.border));
                    ui.painter().text(egui::pos2(rect.left() + 12.0, rect.center().y), egui::Align2::LEFT_CENTER, name, egui::FontId::proportional(13.0), if on { p.fg } else { p.fg2 });
                    let xr = egui::Rect::from_center_size(egui::pos2(rect.right() - 16.0, rect.center().y), egui::vec2(18.0, 18.0));
                    let xb = ui.interact(xr, egui::Id::NULL.with(("git-repo-x", i)), egui::Sense::click());
                    if xb.hovered() {
                        ui.painter().rect_filled(xr, 4.0, crate::theme::bg4(p));
                    }
                    crate::icons::paint(ui, xr, "x", 12.0, if xb.hovered() || on { p.fg2 } else { p.fg3 });
                    if xb.on_hover_text(crate::i18n::t("Đóng")).clicked() {
                        close = Some(i);
                    }
                    let b = b.on_hover_text(&r.path);
                    if b.clicked() {
                        pick = Some(i);
                    }
                    if b.middle_clicked() {
                        close = Some(i);
                    }
                    b.context_menu(|ui| {
                        if ui.button(crate::i18n::t("Đóng")).clicked() {
                            close = Some(i);
                            ui.close();
                        }
                        if ui.button(crate::i18n::t("Hiện trong Explorer")).clicked() {
                            let _ = devsuite_server::onedrive::open_in_shell(std::path::Path::new(&r.path), false);
                            ui.close();
                        }
                        if ui.button(crate::i18n::t("Mở trong Code")).clicked() {
                            actions.push(Action::OpenInCode(PathBuf::from(&r.path)));
                            ui.close();
                        }
                        if ui.button(crate::i18n::t("Mở trong Terminal")).clicked() {
                            actions.push(Action::OpenTerminal(PathBuf::from(&r.path)));
                            ui.close();
                        }
                    });
                }
                ui.add_space(6.0);
                if crate::kit::icon_btn(ui, p, "plus", crate::i18n::t("Mở repository")).clicked() {
                    self.opening = true;
                }
            });
        });
        if let Some(i) = pick {
            self.active = i;
            self.opening = false;
            self.save();
        }
        if let Some(i) = close {
            self.repos.remove(i);
            self.active = self.active.min(self.repos.len().saturating_sub(1));
            self.opening = self.repos.is_empty();
            self.save();
        }
        if self.opening || self.repos.is_empty() {
            self.open_ui(ui, p, &ctx);
            return;
        }
        let repo = &mut self.repos[self.active];
        repo_ui(ui, p, repo, &ctx, actions);
    }

    fn open_ui(&mut self, ui: &mut egui::Ui, p: &Palette, ctx: &egui::Context) {
        egui::Frame::new().inner_margin(24).show(ui, |ui| {
            ui.set_max_width(640.0);
            ui.label(RichText::new(crate::i18n::t("Mở repository")).family(crate::theme::semibold()).size(18.0));
            ui.add_space(8.0);
            let mut go = None;
            ui.horizontal(|ui| {
                let r = ui.add(egui::TextEdit::singleline(&mut self.open_path).hint_text("D:\\path\\to\\repo").desired_width(420.0));
                if (r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter))) | ui.button(crate::i18n::t("Mở")).clicked() {
                    go = Some(self.open_path.clone());
                }
                let dir = PathBuf::from(self.open_path.trim());
                if dir.is_dir() && !dir.join(".git").exists() && ui.button(crate::i18n::t("Khởi tạo ở đây")).on_hover_text(crate::i18n::t("git init trong thư mục này")).clicked() {
                    match devsuite_server::git::run_git(self.open_path.trim(), &["init".into()], None) {
                        Ok(o) if o.code == 0 => go = Some(self.open_path.clone()),
                        Ok(o) => self.open_err = Some(o.stderr),
                        Err(e) => self.open_err = Some(e.to_string()),
                    }
                }
                if !self.repos.is_empty() && ui.button(crate::i18n::t("Huỷ")).clicked() {
                    self.opening = false;
                }
            });
            ui.add_space(16.0);
            ui.label(RichText::new("Clone").family(crate::theme::semibold()).size(15.0));
            ui.add_space(4.0);
            ui.add(egui::TextEdit::singleline(&mut self.clone_url).hint_text("https://github.com/owner/repo.git").desired_width(520.0));
            ui.horizontal(|ui| {
                ui.label(RichText::new(crate::i18n::t("vào thư mục")).color(p.fg2));
                ui.add(egui::TextEdit::singleline(&mut self.clone_dir).desired_width(360.0));
                let url = self.clone_url.trim().to_string();
                let name = url.trim_end_matches('/').rsplit(['/', ':']).next().unwrap_or("").trim_end_matches(".git").to_string();
                let busy = self.clone_req.is_some();
                if ui.add_enabled(!busy && !name.is_empty() && PathBuf::from(self.clone_dir.trim()).is_dir(), egui::Button::new("Clone")).clicked() {
                    let dest = PathBuf::from(self.clone_dir.trim()).join(&name);
                    self.open_err = None;
                    self.clone_req = Some((dest, backend::post(ctx, "/git/exec", json!({ "repo": self.clone_dir.trim(), "args": ["clone", url, name] }))));
                }
                if busy {
                    ui.spinner();
                    ui.label(RichText::new(crate::i18n::t("Đang clone…")).color(p.fg2));
                }
            });
            if !self.recent.is_empty() {
                ui.add_space(16.0);
                ui.label(RichText::new(crate::i18n::t("Gần đây")).family(crate::theme::semibold()).size(15.0));
                for r in self.recent.clone() {
                    if ui.link(&r).clicked() {
                        go = Some(r);
                    }
                }
            }
            if let Some(path) = go {
                match self.open(ctx, &path) {
                    Ok(()) => self.open_err = None,
                    Err(e) => self.open_err = Some(e),
                }
            }
            if let Some(e) = &self.open_err {
                ui.add_space(8.0);
                ui.label(RichText::new(e).color(red()));
            }
        });
    }
}

fn repo_ui(ui: &mut egui::Ui, p: &Palette, repo: &mut Repo, ctx: &egui::Context, actions: &mut Vec<Action>) {
    let busy = repo.op_req.is_some();
    // Toolbar, like the WebView app's: icon-over-label buttons in groups.
    kit::toolbar_frame(p).show(ui, |ui| {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            let st = repo.snap.as_ref().map(|s| s["status"].clone()).unwrap_or(Value::Null);
            let has_upstream = st["upstream"].as_str().is_some();
            if kit::tb_btn(ui, p, "fetch", "Fetch", !busy).on_hover_text("git fetch --all --prune").clicked() {
                repo.git(ctx, "Fetch", &["fetch", "--all", "--prune"]);
            }
            if kit::tb_btn(ui, p, "pull", "Pull", !busy).on_hover_text(crate::i18n::t("Chỉ fast-forward (--ff-only)")).clicked() {
                repo.git(ctx, "Pull", &["pull", "--ff-only"]);
            }
            if kit::tb_btn(ui, p, "push", "Push", !busy).on_hover_text(if has_upstream { crate::i18n::t("Push lên upstream") } else { crate::i18n::t("Push và đặt upstream") }).clicked() {
                if has_upstream {
                    repo.git(ctx, "Push", &["push"]);
                } else {
                    let r = repo.remote();
                    repo.git(ctx, "Push", &["push", "-u", &r, "HEAD"]);
                }
            }
            kit::tb_sep(ui, p);
            let stashes = repo.snap.as_ref().and_then(|s| s["refs"]["stashes"].as_array()).map_or(0, Vec::len);
            if kit::tb_btn(ui, p, "stash", "Stash", !busy).on_hover_text(crate::i18n::t("Cất thay đổi (git stash), gồm cả file chưa track")).clicked() {
                repo.git(ctx, "Stash", &["stash", "push", "-u"]);
            }
            if kit::tb_btn(ui, p, "pop", "Pop", !busy && stashes > 0).on_hover_text(crate::i18n::t("Áp dụng và bỏ stash mới nhất")).clicked() {
                repo.git(ctx, "Stash pop", &["stash", "pop"]);
            }
            kit::tb_sep(ui, p);
            if kit::tb_btn(ui, p, "branch", "Branch", !busy).on_hover_text(crate::i18n::t("Branch mới tại HEAD")).clicked() {
                repo.prompt = Some(Prompt::new(PKind::Branch { from: "HEAD".into() }));
            }
            if kit::tb_btn(ui, p, "tag", "Tag", !busy).on_hover_text(crate::i18n::t("Tag mới tại HEAD")).clicked() {
                repo.prompt = Some(Prompt::new(PKind::Tag { at: "HEAD".into() }));
            }
            let more = kit::tb_btn(ui, p, "chevron-down", crate::i18n::t("Thêm"), !busy);
            egui::Popup::menu(&more).show(|ui| {
                if ui.button("Pull (rebase)").clicked() {
                    repo.git(ctx, "Pull", &["pull", "--rebase"]);
                }
                if ui.button("Pull (merge)").clicked() {
                    repo.git(ctx, "Pull", &["pull", "--no-rebase"]);
                }
                if ui.button("Force push (with lease)…").clicked() {
                    repo.prompt = Some(Prompt::confirm(crate::i18n::t("Ghi đè branch trên remote bằng branch local? Commit người khác push sau lần fetch cuối vẫn được giữ (--force-with-lease)."), "Force push", &["push", "--force-with-lease"]));
                }
                ui.separator();
                if ui.button(crate::i18n::t("Stash kèm lời nhắn…")).clicked() {
                    repo.prompt = Some(Prompt::new(PKind::Stash));
                }
                if ui.add_enabled(repo.can_undo(), egui::Button::new(crate::i18n::t("Hoàn tác commit cuối"))).on_hover_text(crate::i18n::t("Bỏ commit cuối, giữ thay đổi của nó ở trạng thái stage (git reset --soft HEAD~1)")).clicked() {
                    repo.undo_commit(ctx);
                }
                ui.separator();
                if ui.button(crate::i18n::t("Thêm remote…")).clicked() {
                    repo.prompt = Some(Prompt::new(PKind::Remote));
                }
                if ui.button(crate::i18n::t("Push tất cả tag")).clicked() {
                    let r = repo.remote();
                    repo.git(ctx, "Push tags", &["push", &r, "--tags"]);
                }
                ui.separator();
                if ui.button(crate::i18n::t("Sửa .gitignore")).clicked() {
                    actions.push(Action::OpenInCode(PathBuf::from(&repo.path).join(".gitignore")));
                }
            });
            kit::tb_sep(ui, p);
            if kit::tb_btn(ui, p, "term", "Terminal", true).on_hover_text(crate::i18n::t("Mở terminal tại repository này")).clicked() {
                actions.push(Action::OpenTerminal(PathBuf::from(&repo.path)));
            }
            if kit::tb_btn(ui, p, "brackets", "Code", true).on_hover_text(crate::i18n::t("Mở repository này trong Code")).clicked() {
                actions.push(Action::OpenInCode(PathBuf::from(&repo.path)));
            }
            if busy {
                ui.add_space(8.0);
                ui.spinner();
                ui.label(RichText::new(repo.op_req.as_ref().map(|(l, _)| format!("{l}…")).unwrap_or_default()).color(p.fg2));
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if kit::tb_btn(ui, p, "refresh", crate::i18n::t("Làm mới"), repo.snap_req.is_none()).on_hover_text(crate::i18n::t("Làm mới (F5)")).clicked() || ui.input(|i| i.key_pressed(egui::Key::F5)) {
                    repo.refresh(ctx);
                }
                ui.add_space(6.0);
                let (ahead, behind) = (st["ahead"].as_u64().unwrap_or(0), st["behind"].as_u64().unwrap_or(0));
                let mut text = st["head"].as_str().or_else(|| st["oid"].as_str().map(short)).unwrap_or("…").to_string();
                if ahead + behind > 0 {
                    text = format!("{text}  ↑{ahead} ↓{behind}");
                }
                // The current branch, laid out like the toolbar buttons beside it: an 18 px icon
                // over an 11 px label in a 42 px tall cell.
                let font = egui::FontId::proportional(11.0);
                let text = kit::elide(ui, &text, 220.0, 11.0);
                let tw = ui.fonts_mut(|f| f.layout_no_wrap(text.clone(), font.clone(), p.fg2).size().x);
                let (rect, resp) = ui.allocate_exact_size(egui::vec2(tw.max(30.0) + 16.0, 42.0), egui::Sense::hover());
                icons::paint(ui, egui::Rect::from_center_size(rect.center_top() + egui::vec2(0.0, 14.0), egui::Vec2::splat(18.0)), "branch", 18.0, p.fg2);
                ui.painter().text(rect.center_top() + egui::vec2(0.0, 32.0), egui::Align2::CENTER_CENTER, &text, font, p.fg2);
                if let Some(up) = st["upstream"].as_str() {
                    resp.on_hover_text(format!("→ {up}"));
                }
            });
        });
    });
    ui.painter().hline(ui.max_rect().x_range(), ui.cursor().top(), egui::Stroke::new(1.0, p.border));
    egui::Frame::new().fill(p.bg).inner_margin(egui::Margin::symmetric(8, 6)).show(ui, |ui| {
        ui.horizontal(|ui| {
            icons::show(ui, "search", 14.0, p.fg3);
            let hint = if repo.deep { crate::i18n::t("Tìm trong tiêu đề, nội dung message, tác giả, SHA…") } else { crate::i18n::t("Lọc theo tiêu đề, tác giả, SHA…") };
            let fr = ui.add(egui::TextEdit::singleline(&mut repo.filter).hint_text(hint).desired_width(320.0));
            if fr.changed() {
                repo.filter_at = ui.input(|i| i.time);
            }
            if !repo.filter.is_empty() && kit::icon_btn(ui, p, "x", crate::i18n::t("Xoá bộ lọc")).clicked() {
                repo.filter.clear();
            }
            let was = repo.deep;
            kit::seg(ui, p, &mut repo.deep, &[(false, crate::i18n::t("Tiêu đề")), (true, crate::i18n::t("Cả nội dung"))]);
            if repo.deep != was {
                // Search at once when switched on.
                repo.filter_at = 0.0;
            }
            repo.deep_search(ctx);
            let q = repo.filter.trim();
            if repo.deep && q.chars().count() >= 2 {
                if repo.deep_req.is_some() {
                    ui.spinner();
                } else if let Some((_, hits)) = repo.deep_hits.as_ref().filter(|(h, _)| h == q) {
                    // Matches outside the loaded commits cannot be shown: say how many.
                    let loaded = repo.snap.as_ref().and_then(|s| s["rows"].as_array()).map_or(0, |a| a.iter().filter(|r| r["sha"].as_str().is_some_and(|s| hits.contains(s))).count());
                    let text = if hits.len() > loaded { crate::i18n::tf(format!("{} khớp nội dung, {} ngoài phần đã tải", hits.len(), hits.len() - loaded)) } else { crate::i18n::tf(format!("{} khớp nội dung", hits.len())) };
                    ui.label(RichText::new(text).size(12.0).color(p.fg3));
                }
            }
            // Commits only: the WIP row is not one.
            let shown = repo.snap.as_ref().and_then(|s| s["rows"].as_array()).map_or(0, |a| a.iter().filter(|r| !r["wip"].as_bool().unwrap_or(false)).count());
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(RichText::new(count_word(shown, "commit")).size(12.0).color(p.fg3));
                if shown >= repo.limit && ui.add_enabled(repo.snap_req.is_none(), egui::Button::new(crate::i18n::t("Tải thêm"))).clicked() {
                    repo.limit += 3000;
                    repo.refresh(ctx);
                }
            });
        });
        let mut hide = false;
        if let Some((m, e)) = &repo.output {
            // git's own output, selectable, until dismissed or the next command succeeds.
            ui.horizontal(|ui| {
                hide = kit::icon_btn(ui, p, "x", crate::i18n::t("Đóng")).clicked();
                ui.add(egui::Label::new(RichText::new(m).size(12.0).color(if *e { red() } else { p.fg2 })).wrap());
            });
        }
        if hide {
            repo.output = None;
        }
        if let Some((name, cmd)) = op_state(&repo.git_dir) {
            let conflicts = repo.snap.as_ref().and_then(|s| s["status"]["conflicts"].as_u64()).unwrap_or(0);
            egui::Frame::new().fill(Color32::from_rgb(0xd2, 0x99, 0x22).gamma_multiply(0.18)).corner_radius(6).inner_margin(egui::Margin::symmetric(10, 6)).show(ui, |ui| {
                ui.horizontal(|ui| {
                    let text = if conflicts > 0 { crate::i18n::tf(format!("Đang {name} — {conflicts} file xung đột. Giải quyết, stage rồi tiếp tục.")) } else { crate::i18n::tf(format!("Đang {name} — sẵn sàng tiếp tục.")) };
                    ui.label(RichText::new(text).family(crate::theme::semibold()));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.add_enabled(!busy, egui::Button::new(crate::i18n::t("Huỷ bỏ"))).clicked() {
                            repo.prompt = Some(Prompt::confirm(crate::i18n::tf(format!("Huỷ {} và quay về trạng thái trước?", name.to_lowercase())), crate::i18n::t("Huỷ bỏ"), &[cmd, "--abort"]));
                        }
                        if conflicts > 0 && ui.add_enabled(!busy, egui::Button::new(crate::i18n::t("Mở trình gộp 3 bên"))).clicked() {
                            if let Some(f) = repo.first_conflict() {
                                repo.open_merge(&f);
                            }
                        }
                        if cmd == "rebase" && ui.add_enabled(!busy, egui::Button::new("Skip")).clicked() {
                            repo.git(ctx, "Rebase skip", &["rebase", "--skip"]);
                        }
                        if ui.add_enabled(!busy && conflicts == 0, egui::Button::new(RichText::new(crate::i18n::t("Tiếp tục")).color(Color32::WHITE)).fill(p.accent)).clicked() {
                            if cmd == "merge" {
                                repo.git(ctx, "Merge", &["commit", "--no-edit"]);
                            } else {
                                repo.git(ctx, name, &["-c", "core.editor=true", cmd, "--continue"]);
                            }
                        }
                    });
                });
            });
        }
    });
    prompt_ui(ctx, p, repo);
    let Some(snap) = repo.snap.clone() else {
        kit::loading(ui, p, crate::i18n::t("Đang đọc repository…"));
        return;
    };

    // Branches
    egui::Panel::left("git-refs").resizable(true).default_size(250.0).frame(egui::Frame::new().fill(p.panel).stroke(Stroke::new(1.0, p.border)).inner_margin(egui::Margin { left: 6, right: 6, top: 6, bottom: 6 })).show(ui, |ui| {
        egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| refs_ui(ui, p, repo, &snap, ctx));
    });
    if repo.merge.is_some() {
        let busy = repo.op_req.is_some();
        let mut out = None;
        egui::CentralPanel::default().frame(egui::Frame::new().fill(p.bg).inner_margin(10)).show(ui, |ui| {
            if let Some(m) = repo.merge.as_mut() {
                out = crate::gitmerge::ui(ui, p, m, busy);
            }
        });
        match out {
            Some(crate::gitmerge::Out::Close) => repo.merge = None,
            Some(crate::gitmerge::Out::Save(text)) => {
                let path = repo.merge.as_ref().map(|m| m.path.clone()).unwrap_or_default();
                let full = PathBuf::from(&repo.path).join(path.replace('/', "\\"));
                match std::fs::write(&full, text) {
                    Ok(()) => {
                        repo.merge = None;
                        repo.git(ctx, &crate::i18n::t("Đã giải quyết"), &["add", "--", &path]);
                    }
                    Err(e) => repo.output = Some((format!("{}: {e}", full.display()), true)),
                }
            }
            None => {}
        }
        return;
    }
    if repo.review.is_some() {
        egui::CentralPanel::default().frame(egui::Frame::new().fill(p.bg)).show(ui, |ui| review_ui(ui, p, repo, ctx, actions));
        return;
    }
    // Details under the graph: files on the left, the diff on the right (like the WebView app).
    let detail_h = (ui.available_height() * 0.45).max(220.0);
    egui::Panel::bottom("git-detail").resizable(true).default_size(detail_h).frame(egui::Frame::new().fill(p.bg)).show(ui, |ui| {
        if repo.view.is_some() {
            egui::Frame::new().inner_margin(10).show(ui, |ui| view_ui(ui, p, repo, ctx, actions));
            return;
        }
        egui::Panel::left("git-detail-files").resizable(true).default_size(330.0).frame(egui::Frame::new().fill(p.bg).inner_margin(10)).show(ui, |ui| {
            egui::ScrollArea::vertical().id_salt("git-detail-scroll").auto_shrink(false).show(ui, |ui| {
                if repo.selected.as_deref() == Some("WIP") {
                    wip_ui(ui, p, repo, &snap, ctx, actions);
                } else {
                    detail_ui(ui, p, repo, ctx, actions);
                }
            });
        });
        egui::CentralPanel::default().frame(egui::Frame::new().fill(p.bg).inner_margin(egui::Margin { left: 8, right: 8, top: 8, bottom: 4 })).show(ui, |ui| {
            if repo.selected.is_none() {
                ui.centered_and_justified(|ui| ui.label(RichText::new(crate::i18n::t("Chọn một commit để xem thay đổi")).color(p.fg3)));
            } else {
                diff_ui(ui, p, repo);
            }
        });
    });
    // Graph
    egui::CentralPanel::default().frame(egui::Frame::new().fill(p.bg)).show(ui, |ui| graph_ui(ui, p, repo, &snap, ctx));
}

/// A sidebar ref row whose name, then the grey text after it, is cut with "…" at the panel
/// edge; the full text (and `tip`) shows on hover.
fn ref_row(ui: &mut egui::Ui, p: &Palette, icon: &str, name: &str, extra: &str, strong: bool, tip: Option<String>) -> egui::Response {
    // tree_row draws the name 32 px in, the extra 8 px after it; semibold runs a little wider.
    let room = ui.available_width() - 38.0 - if strong { 6.0 } else { 0.0 };
    let name_w = ui.fonts_mut(|f| f.layout_no_wrap(name.to_string(), egui::FontId::proportional(13.0), p.fg).size().x);
    let (n, e) = if name_w > room {
        (kit::elide(ui, name, room, 13.0), String::new())
    } else if extra.is_empty() || room - name_w - 8.0 < 24.0 {
        (name.to_string(), String::new())
    } else {
        (name.to_string(), kit::elide(ui, extra, room - name_w - 8.0, 11.5))
    };
    let full = if extra.is_empty() { name.to_string() } else { format!("{name}  {extra}") };
    let tip = match (n != name || e != extra, tip) {
        (true, Some(t)) => Some(format!("{full}\n{t}")),
        (true, None) => Some(full),
        (false, t) => t,
    };
    let r = kit::tree_row(ui, p, icon, &n, &e, strong, false);
    match tip {
        Some(t) => r.on_hover_text(t),
        None => r,
    }
}

fn refs_ui(ui: &mut egui::Ui, p: &Palette, repo: &mut Repo, snap: &Value, ctx: &egui::Context) {
    let refs = &snap["refs"];
    let mut action: Option<(String, Vec<String>)> = None;
    let mut jump: Option<String> = None;
    let mut prompt: Option<Prompt> = None;
    let mut compare: Option<(String, String)> = None;
    let remote = repo.remote();
    let remote_branches = remote_branch_names(snap);
    let n = |k: &str| refs[k].as_array().map_or(0, Vec::len);
    let changes = snap["status"]["unstaged"].as_array().map_or(0, Vec::len) + snap["status"]["staged"].as_array().map_or(0, Vec::len);
    let on_wip = repo.selected.as_deref() == Some("WIP");
    if kit::tree_row(ui, p, "changes", crate::i18n::t("Thay đổi chưa commit"), &if changes > 0 { changes.to_string() } else { String::new() }, false, on_wip).clicked() {
        jump = Some("WIP".into());
        repo.review = None;
    }
    let on_review = repo.review.is_some();
    if kit::tree_row(ui, p, "commits", crate::i18n::t("Tất cả commit"), "", false, !on_wip && repo.view.is_none() && !on_review).clicked() {
        repo.view = None;
        repo.review = None;
        jump = snap["rows"].as_array().and_then(|r| r.iter().find(|x| x["sha"].as_str() != Some("WIP"))).and_then(|x| x["sha"].as_str()).map(str::to_string);
    }
    let comparing = repo.review.as_ref().is_some_and(|r| !r.head.is_empty());
    if kit::tree_row(ui, p, "review", "Review code", "", false, on_review && !comparing).on_hover_text(crate::i18n::t("Review thay đổi (working tree hoặc branch) trước khi merge vào branch đích: file, vấn đề tự phát hiện, commit")).clicked() {
        let (b, h) = repo.default_review();
        repo.start_review(ctx, b, h);
    }
    if kit::tree_row(ui, p, "merge", crate::i18n::t("So sánh branch"), "", false, on_review && comparing).on_hover_text(crate::i18n::t("So sánh hai branch: commit và file khác nhau")).clicked() {
        let head = repo.head_name();
        let other = repo.ref_names().into_iter().find(|n| *n != head).unwrap_or_else(|| head.clone());
        repo.start_review(ctx, head, other);
    }
    ui.add_space(6.0);
    let (open, add) = kit::section(ui, p, "branches", "Branches", n("locals"), true, Some(crate::i18n::t("Branch mới tại HEAD")));
    if add {
        prompt = Some(Prompt::new(PKind::Branch { from: "HEAD".into() }));
    }
    if open {
        for b in refs["locals"].as_array().cloned().unwrap_or_default() {
            let name = b["name"].as_str().unwrap_or("").to_string();
            let head = b["head"].as_bool().unwrap_or(false);
            let (ahead, behind, gone) = parse_track(b["track"].as_str().unwrap_or(""));
            let track = if gone {
                crate::i18n::t("mất upstream").to_string()
            } else {
                [(ahead, '↑'), (behind, '↓')].iter().filter(|x| x.0 > 0).map(|(n, c)| format!("{c}{n}")).collect::<Vec<_>>().join(" ")
            };
            let r = ref_row(ui, p, "branch", &name, &track, head, b["upstream"].as_str().filter(|u| !u.is_empty()).map(|up| format!("→ {up}")));
            if r.clicked() {
                jump = b["sha"].as_str().map(str::to_string);
                repo.review = None;
            }
            if r.double_clicked() && !head {
                action = Some(("Checkout".into(), vec!["checkout".into(), name.clone()]));
            }
            r.context_menu(|ui| {
                if !head && ui.button(format!("Checkout {name}")).clicked() {
                    action = Some(("Checkout".into(), vec!["checkout".into(), name.clone()]));
                    ui.close();
                }
                if !head && ui.button(crate::i18n::tf(format!("Merge {name} vào branch hiện tại"))).clicked() {
                    action = Some(("Merge".into(), vec!["merge".into(), "--no-edit".into(), name.clone()]));
                    ui.close();
                }
                if !head && ui.button(crate::i18n::tf(format!("Rebase branch hiện tại lên {name}"))).clicked() {
                    prompt = Some(Prompt::confirm(crate::i18n::tf(format!("Rebase branch hiện tại lên {name}?")), "Rebase", &["rebase", &name]));
                    ui.close();
                }
                if !head && ui.button(crate::i18n::tf(format!("So sánh {name} với branch hiện tại"))).clicked() {
                    compare = Some((repo.head_name(), name.clone()));
                    ui.close();
                }
                if ui.button(format!("Review {name}…")).clicked() {
                    let base = repo.default_base();
                    compare = Some((if base == name { repo.head_name() } else { base }, name.clone()));
                    ui.close();
                }
                ui.separator();
                if ui.button(crate::i18n::t("Branch mới từ đây…")).clicked() {
                    prompt = Some(Prompt::new(PKind::Branch { from: name.clone() }));
                    ui.close();
                }
                if ui.button(crate::i18n::t("Đổi tên…")).clicked() {
                    prompt = Some(Prompt::new(PKind::Rename { old: name.clone() }));
                    ui.close();
                }
                if ui.button(crate::i18n::tf(format!("Push lên {remote}"))).clicked() {
                    action = Some(("Push".into(), vec!["push".into(), "-u".into(), remote.clone(), name.clone()]));
                    ui.close();
                }
                let upstream = b["upstream"].as_str().filter(|u| !u.is_empty()).map(str::to_string);
                let set = ui.add_enabled(!remote_branches.is_empty(), egui::Button::new(if upstream.is_some() { crate::i18n::t("Đổi upstream…") } else { crate::i18n::t("Đặt upstream…") }));
                let set = if remote_branches.is_empty() { set.on_disabled_hover_text(crate::i18n::t("Chưa có branch nào trên remote — Fetch trước")) } else { set.on_hover_text(crate::i18n::t("Chọn branch remote để theo dõi, không push (git branch --set-upstream-to)")) };
                if set.clicked() {
                    let mut pr = Prompt::new(PKind::Upstream { branch: name.clone() });
                    pr.a = default_upstream(&name, upstream.as_deref(), &remote, &remote_branches);
                    prompt = Some(pr);
                    ui.close();
                }
                if let Some(up) = &upstream {
                    if ui.button(crate::i18n::tf(format!("Bỏ theo dõi {up}"))).on_hover_text("git branch --unset-upstream").clicked() {
                        action = Some((crate::i18n::t("Bỏ upstream").into(), vec!["branch".into(), "--unset-upstream".into(), name.clone()]));
                        ui.close();
                    }
                }
                ui.separator();
                if !head && ui.button(crate::i18n::tf(format!("Xoá {name}…"))).clicked() {
                    prompt = Some(Prompt::confirm(crate::i18n::tf(format!("Xoá branch {name}? Git chỉ xoá khi nó đã được merge; nếu chưa, dùng Xoá cưỡng bức.")), crate::i18n::t("Xoá branch"), &["branch", "-d", &name]));
                    ui.close();
                }
                if !head && ui.button(crate::i18n::t("Xoá cưỡng bức…")).clicked() {
                    prompt = Some(Prompt::confirm(crate::i18n::tf(format!("Xoá {name} dù còn commit chưa merge vào đâu? Các commit đó sẽ mất.")), crate::i18n::t("Xoá cưỡng bức"), &["branch", "-D", &name]));
                    ui.close();
                }
                if ui.button(crate::i18n::t("Copy tên")).clicked() {
                    ui.ctx().copy_text(name.clone());
                    ui.close();
                }
            });
        }
    }
    let (open, add) = kit::section(ui, p, "remotes", "Remotes", n("remotes"), true, Some(crate::i18n::t("Thêm remote")));
    if add {
        prompt = Some(Prompt::new(PKind::Remote));
    }
    if open {
        for b in refs["remotes"].as_array().cloned().unwrap_or_default() {
            let name = b["name"].as_str().unwrap_or("").to_string();
            let r = ref_row(ui, p, "remote", &name, "", false, None);
            if r.clicked() {
                jump = b["sha"].as_str().map(str::to_string);
            }
            r.context_menu(|ui| {
                if let Some((rem, local)) = name.split_once('/').map(|x| (x.0.to_string(), x.1.to_string())) {
                    if ui.button(crate::i18n::tf(format!("Checkout thành {local}"))).clicked() {
                        action = Some(("Checkout".into(), vec!["checkout".into(), "--track".into(), name.clone()]));
                        ui.close();
                    }
                    if ui.button(crate::i18n::tf(format!("Merge {name} vào branch hiện tại"))).clicked() {
                        action = Some(("Merge".into(), vec!["merge".into(), "--no-edit".into(), name.clone()]));
                        ui.close();
                    }
                    if ui.button(format!("Fetch {rem}")).clicked() {
                        action = Some(("Fetch".into(), vec!["fetch".into(), "--prune".into(), rem.clone()]));
                        ui.close();
                    }
                    ui.separator();
                    if local != "HEAD" && ui.button(crate::i18n::tf(format!("Xoá {local} trên {rem}…"))).clicked() {
                        prompt = Some(Prompt::confirm(crate::i18n::tf(format!("Xoá branch {local} trên remote {rem}? Người khác cũng sẽ mất branch này.")), crate::i18n::t("Xoá"), &["push", &rem, "--delete", &local]));
                        ui.close();
                    }
                    if ui.button(crate::i18n::tf(format!("Gỡ remote {rem}…"))).clicked() {
                        prompt = Some(Prompt::confirm(crate::i18n::tf(format!("Gỡ remote {rem} khỏi repository này? Không có gì trên server bị xoá.")), crate::i18n::t("Gỡ"), &["remote", "remove", &rem]));
                        ui.close();
                    }
                }
            });
        }
    }
    let (open, add) = kit::section(ui, p, "tags", "Tags", n("tags"), false, Some(crate::i18n::t("Tag mới tại HEAD")));
    if add {
        prompt = Some(Prompt::new(PKind::Tag { at: "HEAD".into() }));
    }
    if open {
        for b in refs["tags"].as_array().cloned().unwrap_or_default() {
            let name = b["name"].as_str().unwrap_or("").to_string();
            let r = ref_row(ui, p, "tag", &name, "", false, None);
            if r.clicked() {
                jump = b["sha"].as_str().map(str::to_string);
            }
            r.context_menu(|ui| {
                if ui.button(crate::i18n::tf(format!("Push lên {remote}"))).clicked() {
                    action = Some(("Push tag".into(), vec!["push".into(), remote.clone(), format!("refs/tags/{name}")]));
                    ui.close();
                }
                if ui.button("Checkout").clicked() {
                    action = Some(("Checkout".into(), vec!["checkout".into(), name.clone()]));
                    ui.close();
                }
                if ui.button(crate::i18n::t("Copy tên")).clicked() {
                    ui.ctx().copy_text(name.clone());
                    ui.close();
                }
                ui.separator();
                if ui.button(crate::i18n::t("Xoá…")).clicked() {
                    prompt = Some(Prompt::confirm(crate::i18n::tf(format!("Xoá tag {name} ở máy này? Tag trên remote (nếu có) vẫn giữ.")), crate::i18n::t("Xoá tag"), &["tag", "-d", &name]));
                    ui.close();
                }
                if ui.button(crate::i18n::tf(format!("Xoá trên {remote}…"))).clicked() {
                    prompt = Some(Prompt::confirm(crate::i18n::tf(format!("Xoá tag {name} trên remote {remote}?")), crate::i18n::t("Xoá"), &["push", &remote, "--delete", &format!("refs/tags/{name}")]));
                    ui.close();
                }
            });
        }
    }
    let stash_n = n("stashes");
    let (open, _) = kit::section(ui, p, "stashes", "Stashes", stash_n, false, None);
    if open {
        for s in refs["stashes"].as_array().cloned().unwrap_or_default() {
            let reference = s["ref"].as_str().unwrap_or("").to_string();
            let r = ref_row(ui, p, "stash", &reference, s["msg"].as_str().unwrap_or(""), false, None);
            if r.clicked() {
                jump = s["sha"].as_str().map(str::to_string);
            }
            r.context_menu(|ui| {
                if ui.button(crate::i18n::t("Áp dụng")).clicked() {
                    action = Some(("Stash apply".into(), vec!["stash".into(), "apply".into(), reference.clone()]));
                    ui.close();
                }
                if ui.button("Pop").clicked() {
                    action = Some(("Stash pop".into(), vec!["stash".into(), "pop".into(), reference.clone()]));
                    ui.close();
                }
                if ui.button(crate::i18n::t("Bỏ…")).clicked() {
                    prompt = Some(Prompt::confirm(crate::i18n::tf(format!("Bỏ {reference}? Thay đổi trong đó sẽ mất.")), crate::i18n::t("Bỏ"), &["stash", "drop", &reference]));
                    ui.close();
                }
            });
        }
    }
    let _ = p;
    if prompt.is_some() {
        repo.prompt = prompt;
    }
    if let Some(sha) = jump {
        repo.select(ctx, &sha);
    }
    if let Some((b, h)) = compare {
        repo.start_review(ctx, b, h);
    }
    if let Some((label, args)) = action {
        let a: Vec<&str> = args.iter().map(String::as_str).collect();
        repo.git(ctx, &label, &a);
    }
}

fn graph_ui(ui: &mut egui::Ui, p: &Palette, repo: &mut Repo, snap: &Value, ctx: &egui::Context) {
    let rows = snap["rows"].as_array().cloned().unwrap_or_default();
    let f = repo.filter.trim().to_lowercase();
    // Commits whose whole message matched (`git log --grep`), when that search is on.
    let deep = repo.deep_hits.as_ref().filter(|(q, _)| repo.deep && q.to_lowercase() == f).map(|(_, h)| h);
    let idx: Vec<usize> = (0..rows.len())
        .filter(|&i| {
            f.is_empty() || {
                let r = &rows[i];
                let sha = r["sha"].as_str().unwrap_or("");
                r["subject"].as_str().unwrap_or("").to_lowercase().contains(&f) || r["author"].as_str().unwrap_or("").to_lowercase().contains(&f) || sha.starts_with(&f) || deep.is_some_and(|h| h.contains(sha))
            }
        })
        .collect();
    let lanes = snap["lanes"].as_u64().unwrap_or(1).max(1) as f32;
    let graph_w = if f.is_empty() { (lanes * LANE_W + 10.0).min(220.0) } else { 0.0 };
    let by_sha = &snap["refs"]["bySha"];
    let mut click = None;
    let mut action: Option<(String, Vec<String>)> = None;
    let mut prompt: Option<Prompt> = None;
    let mut undo = false;
    let head_oid = snap["status"]["oid"].as_str().unwrap_or("").to_string();
    let can_undo = repo.can_undo();
    let wip_n = snap["status"]["staged"].as_array().map_or(0, Vec::len) + snap["status"]["unstaged"].as_array().map_or(0, Vec::len);
    let (mut drag_start, mut drop_target) = (None::<String>, None::<String>);
    ui.spacing_mut().item_spacing.y = 0.0;
    // Column header, like the WebView app's commit table.
    let (col_author, col_date, col_sha) = (350.0, 200.0, 70.0);
    {
        let (hr, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 22.0), egui::Sense::hover());
        let painter = ui.painter();
        painter.rect_filled(hr, 0.0, p.panel);
        painter.hline(hr.x_range(), hr.bottom() - 0.5, Stroke::new(1.0, p.border));
        let font = egui::FontId::proportional(11.5);
        let right = hr.right() - 8.0;
        painter.text(Pos2::new(hr.left() + 10.0, hr.center().y), egui::Align2::LEFT_CENTER, crate::i18n::t("Mô tả"), font.clone(), p.fg3);
        painter.text(Pos2::new(right - col_author, hr.center().y), egui::Align2::LEFT_CENTER, crate::i18n::t("Tác giả"), font.clone(), p.fg3);
        painter.text(Pos2::new(right - col_date, hr.center().y), egui::Align2::LEFT_CENTER, crate::i18n::t("Ngày"), font.clone(), p.fg3);
        painter.text(Pos2::new(right - col_sha, hr.center().y), egui::Align2::LEFT_CENTER, "SHA", font, p.fg3);
    }
    if idx.is_empty() {
        let title = |t: &str| RichText::new(t.to_string()).family(crate::theme::semibold()).size(15.0);
        if !f.is_empty() {
            let searching = repo.deep && repo.deep_req.is_some();
            let help = if searching {
                crate::i18n::t("Đang tìm trong nội dung message…")
            } else if repo.deep {
                crate::i18n::t("Không commit nào đã tải có tiêu đề, nội dung, tác giả hay SHA chứa chuỗi này. Bấm Tải thêm để xem commit cũ hơn.")
            } else {
                crate::i18n::t("Chọn \"Cả nội dung\" để tìm cả trong phần thân của message commit.")
            };
            let mut clear = false;
            kit::empty_state(ui, p, "search", title(crate::i18n::t("Không có commit nào khớp")), help, |ui| clear = kit::btn(ui, p, "x", crate::i18n::t("Xoá bộ lọc")).clicked());
            if clear {
                repo.filter.clear();
            }
        } else {
            kit::empty_state(ui, p, "commits", title(crate::i18n::t("Chưa có commit nào")), crate::i18n::t("Stage file ở mục Thay đổi chưa commit rồi tạo commit đầu tiên."), |_| {});
        }
        return;
    }
    egui::ScrollArea::vertical().auto_shrink(false).show_rows(ui, ROW_H, idx.len(), |ui, range| {
        for i in range {
            let r = &rows[idx[i]];
            let sha = r["sha"].as_str().unwrap_or("");
            let (rect, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), ROW_H), if sha == "WIP" { egui::Sense::click() } else { egui::Sense::click_and_drag() });
            let painter = ui.painter_at(rect);
            let sel = repo.selected.as_deref() == Some(sha);
            if sha != "WIP" {
                if resp.drag_started() {
                    drag_start = Some(sha.to_string());
                }
                if repo.drag.is_some() && resp.contains_pointer() {
                    drop_target = Some(sha.to_string());
                    if repo.drag.as_deref() != Some(sha) {
                        painter.rect_filled(rect, 0.0, p.accent.gamma_multiply(0.18));
                        painter.rect_stroke(rect.shrink(1.0), 3.0, Stroke::new(1.5, p.accent), egui::StrokeKind::Inside);
                    }
                }
            }
            if sel {
                painter.rect_filled(rect, 0.0, p.sel);
            } else if resp.hovered() {
                painter.rect_filled(rect, 0.0, p.bg2);
            }
            // Graph
            if graph_w > 0.0 {
                let x = |lane: u16| rect.left() + 8.0 + lane as f32 * LANE_W;
                let (top, mid, bot) = (rect.top(), rect.center().y, rect.bottom());
                if let Some(segs) = r["g"]["segs"].as_array() {
                    for s in segs {
                        let v: Vec<u16> = s.as_array().map(|a| a.iter().map(|n| n.as_u64().unwrap_or(0) as u16).collect()).unwrap_or_default();
                        if v.len() < 4 {
                            continue;
                        }
                        let (a, b) = match v[2] {
                            0 => (Pos2::new(x(v[0]), top), Pos2::new(x(v[1]), bot)),
                            1 => (Pos2::new(x(v[0]), top), Pos2::new(x(v[1]), mid)),
                            _ => (Pos2::new(x(v[0]), mid), Pos2::new(x(v[1]), bot)),
                        };
                        painter.line_segment([a, b], Stroke::new(1.6, lane_color(v[3])));
                    }
                }
                let lane = r["g"]["idx"].as_u64().unwrap_or(0) as u16;
                let c = Pos2::new(x(lane), mid);
                if r["wip"].as_bool().unwrap_or(false) {
                    painter.circle(c, 4.5, p.bg, Stroke::new(1.6, p.fg3));
                } else {
                    painter.circle(c, 4.5, lane_color(lane), Stroke::new(1.5, p.bg));
                }
            }
            // Text
            let right = rect.right() - 8.0;
            // The Description column ends where Author starts. Ref badges stay inside it, keep
            // room for the start of the message and fold the rest into "+N".
            let desc_end = right - col_author - 12.0;
            let desc = painter.with_clip_rect(egui::Rect::from_x_y_ranges(rect.left()..=desc_end.max(rect.left()), rect.y_range()));
            let mut tx = rect.left() + graph_w + 6.0;
            let mid_y = rect.center().y;
            if let Some(tags) = by_sha.get(sha).and_then(Value::as_array).filter(|a| !a.is_empty()) {
                let font = egui::FontId::proportional(11.5);
                let limit = desc_end - 120.0;
                let start = tx;
                let plus_w = |n: usize| desc.layout_no_wrap(format!("+{n}"), font.clone(), p.fg).size().x + 12.0;
                let (mut shown, mut cut) = (0, false);
                for (i, t) in tags.iter().enumerate() {
                    let name = t["name"].as_str().unwrap_or("");
                    let kind = t["type"].as_str().unwrap_or("");
                    // Outlined ref labels, coloured by kind (WebView app style).
                    let edge = match kind {
                        "head" | "local" => p.accent,
                        "remote" => p.fg3,
                        "tag" => lane_color(2),
                        _ => lane_color(1),
                    };
                    let rest = tags.len() - i - 1;
                    let room = limit - tx - if rest > 0 { plus_w(rest) + 4.0 } else { 0.0 };
                    let mut job = egui::text::LayoutJob::simple_singleline(name.to_string(), font.clone(), p.fg);
                    if desc.layout_no_wrap(name.to_string(), font.clone(), p.fg).size().x + 12.0 > room {
                        // The first badge is shortened rather than hidden.
                        if i > 0 || room < 48.0 {
                            break;
                        }
                        job.wrap = egui::text::TextWrapping::truncate_at_width(room - 12.0);
                        cut = true;
                    }
                    let galley = desc.layout_job(job);
                    let w = galley.size().x + 12.0;
                    let br = egui::Rect::from_min_size(Pos2::new(tx, mid_y - 9.0), egui::vec2(w, 18.0));
                    desc.rect_filled(br, 3.0, edge.gamma_multiply(0.14));
                    desc.rect_stroke(br, 3.0, Stroke::new(1.0, edge), egui::StrokeKind::Inside);
                    desc.galley(Pos2::new(tx + 6.0, mid_y - galley.size().y / 2.0), galley, p.fg);
                    tx += w + 4.0;
                    shown += 1;
                }
                if shown < tags.len() {
                    let g = desc.layout_no_wrap(format!("+{}", tags.len() - shown), font.clone(), p.fg2);
                    let w = g.size().x + 12.0;
                    let br = egui::Rect::from_min_size(Pos2::new(tx, mid_y - 9.0), egui::vec2(w, 18.0));
                    desc.rect_filled(br, 3.0, p.fg3.gamma_multiply(0.14));
                    desc.rect_stroke(br, 3.0, Stroke::new(1.0, p.fg3), egui::StrokeKind::Inside);
                    desc.galley(Pos2::new(tx + 6.0, mid_y - g.size().y / 2.0), g, p.fg2);
                    tx += w + 4.0;
                }
                // Hidden or shortened refs: all of them on hover.
                let area = egui::Rect::from_x_y_ranges(start..=tx.min(desc_end).max(start), (mid_y - 9.0)..=(mid_y + 9.0));
                if (cut || shown < tags.len()) && ui.rect_contains_pointer(area) {
                    egui::Tooltip::always_open(ui.ctx().clone(), ui.layer_id(), egui::Id::NULL.with(("git-refs", sha)), egui::PopupAnchor::Pointer).show(|ui| {
                        for t in tags {
                            ui.label(t["name"].as_str().unwrap_or(""));
                        }
                    });
                }
            }
            let wip = sha == "WIP";
            if !wip {
                let t = r["time"].as_i64().unwrap_or(0);
                let date = rel_date(t);
                let dr = painter.text(Pos2::new(right - col_date, mid_y), egui::Align2::LEFT_CENTER, &date, egui::FontId::proportional(12.5), p.fg2);
                if ui.rect_contains_pointer(dr) {
                    egui::Tooltip::always_open(ui.ctx().clone(), ui.layer_id(), egui::Id::NULL.with(("git-date", sha)), egui::PopupAnchor::Pointer).show(|ui| ui.label(fmt_date(t)));
                }
                painter.text(Pos2::new(right - col_sha, mid_y), egui::Align2::LEFT_CENTER, short(sha), egui::FontId::monospace(11.5), p.fg3);
                let author = r["author"].as_str().unwrap_or("");
                let mut aj = egui::text::LayoutJob::simple_singleline(author.to_string(), egui::FontId::proportional(12.5), p.fg2);
                aj.wrap = egui::text::TextWrapping::truncate_at_width(col_author - col_date - 12.0);
                let ag = painter.layout_job(aj);
                painter.galley(Pos2::new(right - col_author, mid_y - ag.size().y / 2.0), ag, p.fg2);
            }
            let subject_max = (desc_end - tx).max(40.0);
            let subj = r["subject"].as_str().unwrap_or("");
            let wip_row = r["wip"].as_bool().unwrap_or(false);
            let color = if wip_row { p.fg2 } else { p.fg };
            // The backend writes the WIP row's text in Vietnamese: rebuild it for translation.
            let text = if wip_row { crate::i18n::tf(format!("Thay đổi chưa commit ({wip_n})")) } else { subj.to_string() };
            let mut job = egui::text::LayoutJob::simple_singleline(text, egui::FontId::proportional(13.0), color);
            if wip_row {
                job.sections[0].format.italics = true;
            }
            job.wrap = egui::text::TextWrapping::truncate_at_width(subject_max);
            let g = desc.layout_job(job);
            desc.galley(Pos2::new(tx, mid_y - g.size().y / 2.0), g, color);
            if resp.clicked() {
                click = Some(sha.to_string());
            }
            if sha != "WIP" {
                let sha_s = sha.to_string();
                resp.context_menu(|ui| {
                    if ui.button(crate::i18n::t("Checkout commit này (detached)")).clicked() {
                        action = Some(("Checkout".into(), vec!["checkout".into(), sha_s.clone()]));
                        ui.close();
                    }
                    if ui.button("Cherry-pick").clicked() {
                        action = Some(("Cherry-pick".into(), vec!["cherry-pick".into(), sha_s.clone()]));
                        ui.close();
                    }
                    if ui.button("Revert").clicked() {
                        action = Some(("Revert".into(), vec!["revert".into(), "--no-edit".into(), sha_s.clone()]));
                        ui.close();
                    }
                    ui.separator();
                    if ui.button(crate::i18n::t("Tạo branch tại đây…")).clicked() {
                        prompt = Some(Prompt::new(PKind::Branch { from: sha_s.clone() }));
                        ui.close();
                    }
                    if ui.button(crate::i18n::t("Tạo tag tại đây…")).clicked() {
                        prompt = Some(Prompt::new(PKind::Tag { at: sha_s.clone() }));
                        ui.close();
                    }
                    if ui.button(crate::i18n::t("Reset branch hiện tại về đây…")).clicked() {
                        prompt = Some(Prompt::new(PKind::Reset { to: sha_s.clone() }));
                        ui.close();
                    }
                    if ui.button(crate::i18n::t("Rebase branch hiện tại lên đây…")).clicked() {
                        prompt = Some(Prompt::confirm(crate::i18n::tf(format!("Rebase branch hiện tại lên {}?", short(&sha_s))), "Rebase", &["rebase", &sha_s]));
                        ui.close();
                    }
                    if head_oid == sha_s && can_undo && ui.button(crate::i18n::t("Hoàn tác commit này (giữ thay đổi)")).clicked() {
                        undo = true;
                        ui.close();
                    }
                    ui.separator();
                    if ui.button("Copy SHA").clicked() {
                        ui.ctx().copy_text(sha_s.clone());
                        ui.close();
                    }
                    if ui.button(crate::i18n::t("Copy nội dung commit")).clicked() {
                        // The full message when this commit's details are loaded, else its subject.
                        let msg = repo.detail.as_ref().filter(|d| d["sha"] == sha_s.as_str()).map(|d| compose_message(d["subject"].as_str().unwrap_or(""), d["body"].as_str().unwrap_or(""))).unwrap_or_else(|| subj.to_string());
                        ui.ctx().copy_text(msg);
                        ui.close();
                    }
                });
            }
        }
    });
    if let Some(s) = drag_start {
        repo.drag = Some(s);
        repo.drop_menu = None;
    }
    if let Some(src) = repo.drag.clone() {
        let subj = rows.iter().find(|r| r["sha"] == src.as_str()).and_then(|r| r["subject"].as_str()).unwrap_or("").to_string();
        if let Some(pos) = ctx.pointer_hover_pos() {
            egui::Area::new(egui::Id::NULL.with("git-drag-ghost")).fixed_pos(pos + egui::vec2(14.0, 8.0)).order(egui::Order::Tooltip).interactable(false).show(ctx, |ui| {
                egui::Frame::popup(ui.style()).show(ui, |ui| {
                    ui.label(RichText::new(format!("{}  {}", short(&src), subj)).size(12.5));
                    ui.label(RichText::new(crate::i18n::t("Thả lên một commit khác để cherry-pick, rebase hoặc merge")).size(11.0).color(p.fg3));
                });
            });
        }
        ctx.set_cursor_icon(egui::CursorIcon::Grabbing);
        if ctx.input(|i| i.pointer.any_released()) {
            repo.drag = None;
            if let (Some(t), Some(pos)) = (drop_target, ctx.pointer_hover_pos()) {
                if t != src {
                    repo.drop_menu = Some((src, t, pos));
                }
            }
        }
    }
    drop_menu_ui(ctx, p, repo, &rows, by_sha);
    if let Some(s) = click {
        repo.select(ctx, &s);
    }
    if prompt.is_some() {
        repo.prompt = prompt;
    }
    if undo {
        repo.undo_commit(ctx);
    }
    if let Some((label, args)) = action {
        let a: Vec<&str> = args.iter().map(String::as_str).collect();
        repo.git(ctx, &label, &a);
    }
}

/// The menu shown after dropping one commit on another (GitKraken-style).
fn drop_menu_ui(ctx: &egui::Context, p: &Palette, repo: &mut Repo, rows: &[Value], by_sha: &Value) {
    let Some((src, dst, pos)) = repo.drop_menu.clone() else { return };
    let head = repo.head_name();
    let subj = |sha: &str| rows.iter().find(|r| r["sha"] == sha).and_then(|r| r["subject"].as_str()).unwrap_or("").to_string();
    let branch_at = |sha: &str| by_sha.get(sha).and_then(Value::as_array).and_then(|a| a.iter().find(|t| t["type"] == "local" || t["type"] == "head").and_then(|t| t["name"].as_str()).map(str::to_string));
    let (src_branch, dst_branch) = (branch_at(&src), branch_at(&dst));
    let dst_label = dst_branch.clone().unwrap_or_else(|| short(&dst).to_string());
    let mut pick: Option<Prompt> = None;
    let mut close = false;
    let r = egui::Area::new(egui::Id::NULL.with("git-drop-menu")).fixed_pos(pos).order(egui::Order::Foreground).show(ctx, |ui| {
        egui::Frame::popup(ui.style()).show(ui, |ui| {
            ui.set_max_width(420.0);
            ui.label(RichText::new(format!("{} → {}", short(&src), dst_label)).family(crate::theme::semibold()));
            ui.label(RichText::new(subj(&src)).size(12.0).color(p.fg2));
            ui.separator();
            if ui.button(crate::i18n::tf(format!("Cherry-pick {} vào {head}", short(&src)))).clicked() {
                pick = Some(Prompt::confirm(crate::i18n::tf(format!("Cherry-pick {} \"{}\" vào {head}?", short(&src), subj(&src))), "Cherry-pick", &["cherry-pick", &src]));
            }
            if ui.button(crate::i18n::tf(format!("Rebase {head} lên {dst_label}"))).clicked() {
                pick = Some(Prompt::confirm(crate::i18n::tf(format!("Rebase {head} lên {dst_label}? Các commit của {head} sẽ được viết lại.")), "Rebase", &["rebase", &dst]));
            }
            if let Some(b) = src_branch.as_ref().filter(|b| **b != head) {
                if ui.button(crate::i18n::tf(format!("Rebase {b} lên {dst_label}"))).clicked() {
                    pick = Some(Prompt::confirm(crate::i18n::tf(format!("Rebase {b} lên {dst_label}? Git sẽ checkout {b} trước.")), "Rebase", &["rebase", &dst, b]));
                }
                if ui.button(crate::i18n::tf(format!("Merge {b} vào {head}"))).clicked() {
                    pick = Some(Prompt::confirm(crate::i18n::tf(format!("Merge {b} vào {head}?")), "Merge", &["merge", "--no-edit", b]));
                }
            } else if ui.button(crate::i18n::tf(format!("Merge {} vào {head}", short(&src)))).clicked() {
                pick = Some(Prompt::confirm(crate::i18n::tf(format!("Merge {} vào {head}?", short(&src))), "Merge", &["merge", "--no-edit", &src]));
            }
            ui.separator();
            if ui.button(crate::i18n::t("Huỷ")).clicked() {
                close = true;
            }
        });
    });
    if pick.is_some() {
        repo.prompt = pick;
        close = true;
    }
    if close || r.response.clicked_elsewhere() || ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
        repo.drop_menu = None;
    }
}

fn detail_ui(ui: &mut egui::Ui, p: &Palette, repo: &mut Repo, ctx: &egui::Context, actions: &mut Vec<Action>) {
    let Some(d) = repo.detail.clone() else {
        if repo.detail_req.is_some() {
            ui.spinner();
        }
        return;
    };
    let sha = d["sha"].as_str().unwrap_or("").to_string();
    ui.label(RichText::new(d["subject"].as_str().unwrap_or("")).family(crate::theme::semibold()).size(15.0));
    let body = d["body"].as_str().unwrap_or("");
    if !body.is_empty() {
        ui.label(RichText::new(body).color(p.fg2));
    }
    ui.horizontal(|ui| {
        ui.label(RichText::new(format!("{} <{}>", d["author"].as_str().unwrap_or(""), d["email"].as_str().unwrap_or(""))).size(12.0).color(p.fg2));
        ui.label(RichText::new(fmt_date(d["time"].as_i64().unwrap_or(0))).size(12.0).color(p.fg3));
        if ui.small_button(&sha[..sha.len().min(10)]).on_hover_text("Copy SHA").clicked() {
            ui.ctx().copy_text(sha.clone());
        }
    });
    ui.separator();
    let base = d["base"].as_str().map(str::to_string);
    let files = d["files"].as_array().cloned().unwrap_or_default();
    let mut pick = None;
    let mut view: Option<(ViewKind, String)> = None;
    if files.is_empty() {
        ui.label(RichText::new(crate::i18n::t("Commit này không đổi file nào.")).size(12.0).color(p.fg3));
    }
    egui::ScrollArea::vertical().id_salt("commit-files").max_height(160.0).auto_shrink([false, true]).show(ui, |ui| {
        for f in &files {
            let path = f["path"].as_str().unwrap_or("").to_string();
            let sel = matches!(&repo.diff_sel, Some(DiffSel::Commit { path: p2, .. }) if *p2 == path);
            ui.horizontal(|ui| {
                status_badge(ui, f["st"].as_str().unwrap_or("M"));
                let r = ui.selectable_label(sel, &path);
                if r.clicked() {
                    pick = Some(path.clone());
                }
                r.context_menu(|ui| {
                    if ui.button(crate::i18n::t("Mở trong Code")).clicked() {
                        actions.push(Action::OpenInCode(PathBuf::from(&repo.path).join(path.replace('/', "\\"))));
                        ui.close();
                    }
                    if ui.button(crate::i18n::t("Lịch sử file")).clicked() {
                        view = Some((ViewKind::History, path.clone()));
                        ui.close();
                    }
                    if ui.button("Blame").clicked() {
                        view = Some((ViewKind::Blame, path.clone()));
                        ui.close();
                    }
                    if ui.button(crate::i18n::t("Copy đường dẫn")).clicked() {
                        ui.ctx().copy_text(path.clone());
                        ui.close();
                    }
                });
            });
        }
    });
    if let Some((k, path)) = view {
        repo.open_view(ctx, k, path);
        return;
    }
    if pick.is_none() && repo.diff_sel.is_none() {
        pick = files.first().and_then(|f| f["path"].as_str()).map(str::to_string);
    }
    if let Some(path) = pick {
        repo.show_diff(ctx, DiffSel::Commit { sha: sha.clone(), base, path });
    }
}

fn wip_ui(ui: &mut egui::Ui, p: &Palette, repo: &mut Repo, snap: &Value, ctx: &egui::Context, actions: &mut Vec<Action>) {
    let st = &snap["status"];
    let unstaged = st["unstaged"].as_array().cloned().unwrap_or_default();
    let staged = st["staged"].as_array().cloned().unwrap_or_default();
    let mut sel: Option<DiffSel> = None;
    let mut action: Option<(String, Vec<String>)> = None;
    let busy = repo.op_req.is_some();
    let mut auto: Option<DiffSel> = None;
    let mut view: Option<(ViewKind, String)> = None;
    let mut prompt: Option<Prompt> = None;
    let mut ignore: Option<String> = None;
    let mut merge_open: Option<String> = None;
    if repo.diff_sel.is_none() && repo.diff_req.is_none() {
        if let Some(f) = unstaged.first() {
            auto = Some(DiffSel::Unstaged { path: f["path"].as_str().unwrap_or("").into(), untracked: f["untracked"].as_bool().unwrap_or(false) });
        } else if let Some(f) = staged.first() {
            auto = Some(DiffSel::Staged { path: f["path"].as_str().unwrap_or("").into() });
        }
    }
    let mut list = |ui: &mut egui::Ui, title: &str, items: &[Value], staged_list: bool, repo: &Repo| {
        ui.horizontal(|ui| {
            ui.label(RichText::new(format!("{title} ({})", items.len())).family(crate::theme::semibold()));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if !items.is_empty() {
                    if staged_list {
                        if ui.add_enabled(!busy, egui::Button::new(crate::i18n::t("Bỏ stage tất cả")).small()).clicked() {
                            action = Some((crate::i18n::t("Bỏ stage").into(), vec!["reset".into(), "-q".into()]));
                        }
                    } else {
                        if ui.add_enabled(!busy, egui::Button::new(crate::i18n::t("Stage tất cả")).small()).clicked() {
                            action = Some(("Stage".into(), vec!["add".into(), "-A".into()]));
                        }
                        // `restore` refuses unmerged paths, so not during a conflict.
                        let tracked = items.iter().any(|f| !f["untracked"].as_bool().unwrap_or(false));
                        let conflicts = items.iter().any(|f| f["conflict"].as_bool().unwrap_or(false));
                        if tracked && !conflicts && ui.add_enabled(!busy, egui::Button::new(crate::i18n::t("Huỷ tất cả…")).small()).clicked() {
                            prompt = Some(Prompt::confirm(crate::i18n::t("Huỷ mọi thay đổi chưa stage trong các file đã track? File chưa track và phần đã stage được giữ. Không thể hoàn tác."), crate::i18n::t("Huỷ thay đổi"), &["restore", "--", "."]));
                        }
                    }
                }
            });
        });
        if items.is_empty() {
            let text = if staged_list { crate::i18n::t("Chưa stage file nào — nhấp đúp vào một file ở trên.") } else { crate::i18n::t("Không có thay đổi chưa stage.") };
            ui.label(RichText::new(text).size(12.0).color(p.fg3));
        }
        egui::ScrollArea::vertical().id_salt(title).max_height(140.0).auto_shrink([false, true]).show(ui, |ui| {
            for f in items {
                let path = f["path"].as_str().unwrap_or("").to_string();
                let untracked = f["untracked"].as_bool().unwrap_or(false);
                let me = if staged_list { DiffSel::Staged { path: path.clone() } } else { DiffSel::Unstaged { path: path.clone(), untracked } };
                ui.horizontal(|ui| {
                    let conflict = f["conflict"].as_bool().unwrap_or(false);
                    status_badge(ui, if untracked { "?" } else { f["st"].as_str().unwrap_or("M") });
                    if conflict && ui.small_button(crate::i18n::t("Gộp…")).on_hover_text(crate::i18n::t("Mở trình gộp 3 bên")).clicked() {
                        merge_open = Some(path.clone());
                    }
                    let r = ui.selectable_label(repo.diff_sel.as_ref() == Some(&me), &path);
                    if r.clicked() {
                        sel = Some(me.clone());
                    }
                    if r.double_clicked() {
                        action = Some(if staged_list {
                            (crate::i18n::t("Bỏ stage").into(), vec!["restore".into(), "--staged".into(), "--".into(), path.clone()])
                        } else {
                            ("Stage".into(), vec!["add".into(), "--".into(), path.clone()])
                        });
                    }
                    r.context_menu(|ui| {
                        if ui.button(crate::i18n::t("Mở trong Code")).clicked() {
                            actions.push(Action::OpenInCode(PathBuf::from(&repo.path).join(path.replace('/', "\\"))));
                            ui.close();
                        }
                        if conflict {
                            if ui.button(crate::i18n::t("Mở trình gộp 3 bên")).clicked() {
                                merge_open = Some(path.clone());
                                ui.close();
                            }
                            if ui.button(crate::i18n::t("Dùng bản của mình (ours)")).clicked() {
                                action = Some((crate::i18n::t("Dùng ours").into(), vec!["checkout".into(), "--ours".into(), "--".into(), path.clone()]));
                                ui.close();
                            }
                            if ui.button(crate::i18n::t("Dùng bản của họ (theirs)")).clicked() {
                                action = Some((crate::i18n::t("Dùng theirs").into(), vec!["checkout".into(), "--theirs".into(), "--".into(), path.clone()]));
                                ui.close();
                            }
                            if ui.button(crate::i18n::t("Đánh dấu đã giải quyết")).clicked() {
                                action = Some((crate::i18n::t("Đã giải quyết").into(), vec!["add".into(), "--".into(), path.clone()]));
                                ui.close();
                            }
                            ui.separator();
                        }
                        if !untracked {
                            if ui.button(crate::i18n::t("Lịch sử file")).clicked() {
                                view = Some((ViewKind::History, path.clone()));
                                ui.close();
                            }
                            if ui.button("Blame").clicked() {
                                view = Some((ViewKind::Blame, path.clone()));
                                ui.close();
                            }
                        }
                        if staged_list {
                            if ui.button(crate::i18n::t("Bỏ stage")).clicked() {
                                action = Some((crate::i18n::t("Bỏ stage").into(), vec!["restore".into(), "--staged".into(), "--".into(), path.clone()]));
                                ui.close();
                            }
                        } else {
                            if ui.button("Stage").clicked() {
                                action = Some(("Stage".into(), vec!["add".into(), "--".into(), path.clone()]));
                                ui.close();
                            }
                            if !untracked && !conflict && ui.button(crate::i18n::t("Huỷ thay đổi…")).clicked() {
                                prompt = Some(Prompt::confirm(crate::i18n::tf(format!("Huỷ thay đổi trong {path}? Không thể hoàn tác.")), crate::i18n::t("Huỷ thay đổi"), &["restore", "--", &path]));
                                ui.close();
                            }
                            if untracked {
                                if ui.button(crate::i18n::t("Thêm vào .gitignore")).clicked() {
                                    ignore = Some(path.clone());
                                    ui.close();
                                }
                                if ui.button(crate::i18n::t("Xoá file…")).clicked() {
                                    prompt = Some(Prompt::confirm(crate::i18n::tf(format!("Xoá file chưa track {path}? File không nằm trong git nên không khôi phục được.")), crate::i18n::t("Xoá"), &["clean", "-f", "--", &path]));
                                    ui.close();
                                }
                            }
                        }
                    });
                });
            }
        });
    };
    list(ui, crate::i18n::t("Chưa stage"), &unstaged, false, repo);
    ui.separator();
    list(ui, crate::i18n::t("Đã stage"), &staged, true, repo);
    ui.separator();
    // Summary line with a character count (72 is the usual limit), description under it.
    let mut typing = false;
    ui.horizontal(|ui| {
        let n = repo.message.chars().count();
        let w = (ui.available_width() - 52.0).max(80.0);
        typing |= ui.add(egui::TextEdit::singleline(&mut repo.message).hint_text(crate::i18n::t("Tóm tắt commit")).desired_width(w)).has_focus();
        let color = if n > 72 { Color32::from_rgb(0xd2, 0x99, 0x22) } else { p.fg3 };
        ui.label(RichText::new(format!("{n}/72")).size(11.5).color(color)).on_hover_text(crate::i18n::t("Dòng tóm tắt nên ngắn hơn 72 ký tự"));
    });
    typing |= ui.add(egui::TextEdit::multiline(&mut repo.description).hint_text(crate::i18n::t("Mô tả (tuỳ chọn)")).desired_rows(3).desired_width(f32::INFINITY)).has_focus();
    let commit_key = typing && ui.input(|i| i.modifiers.command && i.key_pressed(egui::Key::Enter));
    let mut commit: Option<(Vec<String>, String)> = None;
    let mut undo = false;
    let can_undo = repo.can_undo();
    ui.horizontal_wrapped(|ui| {
        let can = !busy && (repo.amend || !staged.is_empty()) && !repo.message.trim().is_empty();
        let label = if repo.amend { crate::i18n::t("Sửa commit cuối").to_string() } else { format!("Commit {}", count_word(staged.len(), "file")) };
        // Not clickable yet: a plain grey button that stays readable (a disabled accent button
        // fades to white on pale blue), saying what is missing.
        let button = if can {
            egui::Button::new(RichText::new(label).color(Color32::WHITE)).fill(p.accent)
        } else {
            egui::Button::new(RichText::new(label).color(p.fg2)).fill(p.bg3).sense(egui::Sense::hover())
        };
        let why = if busy {
            crate::i18n::t("Đang chạy…")
        } else if !repo.amend && staged.is_empty() {
            crate::i18n::t("Chưa có file nào được stage")
        } else if repo.message.trim().is_empty() {
            crate::i18n::t("Nhập tóm tắt commit")
        } else {
            "Ctrl+Enter"
        };
        if ui.add(button).on_hover_text(why).clicked() || (can && commit_key) {
            let mut args = vec!["commit".to_string()];
            if repo.amend {
                args.push("--amend".into());
            }
            // The message goes in on stdin, kept exactly as written.
            args.extend(["-F".to_string(), "-".to_string()]);
            commit = Some((args, compose_message(&repo.message, &repo.description)));
        }
        if ui.checkbox(&mut repo.amend, "Amend").on_hover_text(crate::i18n::t("Thay commit cuối (message và file đã stage)")).changed() && repo.amend && repo.message.trim().is_empty() && repo.description.trim().is_empty() {
            if let Some(oid) = st["oid"].as_str().filter(|o| o.len() == 40) {
                let oid = oid.to_string();
                repo.load_message(ctx, &oid);
            }
        }
        if ui.add_enabled(!busy && !unstaged.is_empty(), egui::Button::new("Stash")).clicked() {
            action = Some(("Stash".into(), vec!["stash".into(), "push".into(), "-u".into()]));
        }
        if ui.add_enabled(!busy && can_undo, egui::Button::new(crate::i18n::t("Hoàn tác commit cuối"))).on_hover_text(crate::i18n::t("Bỏ commit cuối, giữ thay đổi của nó ở trạng thái stage (git reset --soft HEAD~1)")).clicked() {
            undo = true;
        }
    });
    ui.label(RichText::new(crate::i18n::t("Nhấp đúp vào file để stage hoặc bỏ stage.")).size(11.5).color(p.fg3));
    if let Some(path) = ignore {
        let gi = PathBuf::from(&repo.path).join(".gitignore");
        let mut text = std::fs::read_to_string(&gi).unwrap_or_default();
        if !text.is_empty() && !text.ends_with('\n') {
            text.push('\n');
        }
        text.push_str(&format!("/{path}\n"));
        repo.output = Some(match std::fs::write(&gi, text) {
            Ok(()) => (crate::i18n::tf(format!("Đã thêm /{path} vào .gitignore")), false),
            Err(e) => (crate::i18n::tf(format!("Không ghi được .gitignore: {e}")), true),
        });
        repo.refresh(ctx);
    }
    if let Some(path) = merge_open {
        repo.open_merge(&path);
    }
    if prompt.is_some() {
        repo.prompt = prompt;
    }
    if let Some((k, path)) = view {
        repo.open_view(ctx, k, path);
        return;
    }
    if let Some((label, args)) = action {
        let a: Vec<&str> = args.iter().map(String::as_str).collect();
        repo.git(ctx, &label, &a);
    }
    if let Some((args, msg)) = commit {
        let a: Vec<&str> = args.iter().map(String::as_str).collect();
        repo.git_input(ctx, "Commit", &a, Some(msg));
    }
    if undo {
        repo.undo_commit(ctx);
    }
    if let Some(s) = sel.or(auto) {
        repo.show_diff(ctx, s);
    }
}

fn prompt_ui(ctx: &egui::Context, p: &Palette, repo: &mut Repo) {
    // Another command still running: wait for it rather than refuse the click.
    let busy = repo.op_req.is_some();
    let remotes = repo.snap.as_ref().map(remote_branch_names).unwrap_or_default();
    let Some(pr) = repo.prompt.as_mut() else { return };
    let mut go: Option<(String, Vec<String>, Option<String>)> = None;
    let mut cancel = false;
    let input = match &pr.kind {
        PKind::Confirm { input, .. } => input.clone(),
        _ => None,
    };
    let m = egui::Modal::new(egui::Id::NULL.with("git-prompt")).frame(egui::Frame::new().fill(p.bg).stroke(Stroke::new(1.0, p.border)).corner_radius(10).inner_margin(18)).show(ctx, |ui| {
        ui.set_width(440.0);
        let title = match &pr.kind {
            PKind::Branch { .. } => crate::i18n::t("Branch mới"),
            PKind::Tag { .. } => crate::i18n::t("Tag mới"),
            PKind::Rename { .. } => crate::i18n::t("Đổi tên branch"),
            PKind::Reset { .. } => crate::i18n::t("Reset branch hiện tại"),
            PKind::Remote => crate::i18n::t("Thêm remote"),
            PKind::Stash => crate::i18n::t("Stash thay đổi"),
            PKind::Upstream { .. } => crate::i18n::t("Đặt upstream"),
            PKind::Confirm { label, .. } => label.as_str(),
        };
        ui.label(RichText::new(title).family(crate::theme::semibold()).size(16.0));
        ui.add_space(8.0);
        let focus = !pr.focused;
        pr.focused = true;
        let field = |ui: &mut egui::Ui, v: &mut String, hint: &str, first: bool| {
            let r = ui.add(egui::TextEdit::singleline(v).hint_text(hint).desired_width(f32::INFINITY));
            if first && focus {
                r.request_focus();
            }
        };
        let (ok, label, args, danger): (bool, String, Vec<String>, bool) = match &pr.kind {
            PKind::Branch { from } => {
                ui.label(RichText::new(if from == "HEAD" { crate::i18n::t("Bắt đầu từ commit hiện tại").to_string() } else { crate::i18n::tf(format!("Bắt đầu từ {}", short(from))) }).color(p.fg2));
                field(ui, &mut pr.a, "feature/my-branch", true);
                ui.checkbox(&mut pr.flag, crate::i18n::t("Checkout sau khi tạo"));
                let n = pr.a.trim().to_string();
                let args = if pr.flag { vec!["checkout".into(), "-b".into(), n.clone(), from.clone()] } else { vec!["branch".into(), n.clone(), from.clone()] };
                (!n.is_empty() && !n.contains(' '), crate::i18n::t("Tạo branch").into(), args, false)
            }
            PKind::Tag { at } => {
                ui.label(RichText::new(if at == "HEAD" { crate::i18n::t("Tại commit hiện tại").to_string() } else { crate::i18n::tf(format!("Tại {}", short(at))) }).color(p.fg2));
                field(ui, &mut pr.a, "v1.0.0", true);
                field(ui, &mut pr.b, crate::i18n::t("Message (tuỳ chọn: tạo annotated tag)"), false);
                let n = pr.a.trim().to_string();
                let args = if pr.b.trim().is_empty() { vec!["tag".into(), n.clone(), at.clone()] } else { vec!["tag".into(), "-a".into(), n.clone(), "-m".into(), pr.b.trim().into(), at.clone()] };
                (!n.is_empty() && !n.contains(' '), crate::i18n::t("Tạo tag").into(), args, false)
            }
            PKind::Rename { old } => {
                field(ui, &mut pr.a, "new-name", true);
                let n = pr.a.trim().to_string();
                (!n.is_empty() && n != *old && !n.contains(' '), crate::i18n::t("Đổi tên").into(), vec!["branch".into(), "-m".into(), old.clone(), n], false)
            }
            PKind::Reset { to } => {
                ui.label(RichText::new(crate::i18n::tf(format!("Đưa branch hiện tại về {}.", short(to)))).color(p.fg2));
                ui.add_space(4.0);
                ui.radio_value(&mut pr.a, "soft".into(), crate::i18n::t("Soft — giữ mọi thay đổi ở trạng thái stage"));
                ui.radio_value(&mut pr.a, "mixed".into(), crate::i18n::t("Mixed — giữ thay đổi trong working tree, chưa stage"));
                ui.radio_value(&mut pr.a, "hard".into(), crate::i18n::t("Hard — XOÁ mọi thay đổi"));
                let hard = pr.a == "hard";
                if hard {
                    ui.label(RichText::new(crate::i18n::t("Thay đổi chưa commit và các commit sau đó trên branch này sẽ mất.")).color(red()));
                }
                (true, "Reset".into(), vec!["reset".into(), format!("--{}", pr.a), to.clone()], hard)
            }
            PKind::Remote => {
                field(ui, &mut pr.a, "origin", true);
                field(ui, &mut pr.b, "https://github.com/owner/repo.git", false);
                let (n, u) = (pr.a.trim().to_string(), pr.b.trim().to_string());
                (!n.is_empty() && !u.is_empty(), crate::i18n::t("Thêm remote").into(), vec!["remote".into(), "add".into(), n, u], false)
            }
            PKind::Stash => {
                field(ui, &mut pr.a, crate::i18n::t("Lời nhắn (tuỳ chọn)"), true);
                ui.checkbox(&mut pr.flag, crate::i18n::t("Gồm cả file chưa track"));
                let mut args: Vec<String> = vec!["stash".into(), "push".into()];
                if pr.flag {
                    args.push("-u".into());
                }
                if !pr.a.trim().is_empty() {
                    args.extend(["-m".to_string(), pr.a.trim().to_string()]);
                }
                (true, "Stash".into(), args, false)
            }
            PKind::Upstream { branch } => {
                ui.label(RichText::new(crate::i18n::tf(format!("Branch {branch} sẽ theo dõi branch remote này (pull, push, ↑↓). Không có gì được push."))).color(p.fg2));
                ui.add_space(4.0);
                egui::ComboBox::from_id_salt("git-upstream").width(ui.available_width()).selected_text(pr.a.clone()).show_ui(ui, |ui| {
                    for r in &remotes {
                        ui.selectable_value(&mut pr.a, r.clone(), r);
                    }
                });
                let up = pr.a.clone();
                (!up.is_empty(), crate::i18n::t("Đặt upstream").into(), vec!["branch".into(), format!("--set-upstream-to={up}"), branch.clone()], false)
            }
            PKind::Confirm { text, label, args, .. } => {
                ui.label(text);
                (true, label.clone(), args.clone(), true)
            }
        };
        if busy {
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(RichText::new(crate::i18n::t("Đang chạy…")).color(p.fg2));
            });
        }
        ui.add_space(12.0);
        ui.horizontal(|ui| {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let fill = if danger { red() } else { p.accent };
                let enter = ui.input(|i| i.key_pressed(egui::Key::Enter));
                let ok = ok && !busy;
                if ui.add_enabled(ok, egui::Button::new(RichText::new(&label).color(Color32::WHITE)).fill(fill)).clicked() || (ok && enter && !danger) {
                    go = Some((label.clone(), args.clone(), input.clone()));
                }
                if ui.button(crate::i18n::t("Huỷ")).clicked() {
                    cancel = true;
                }
            });
        });
    });
    if m.should_close() {
        cancel = true;
    }
    if let Some((label, args, input)) = go {
        repo.prompt = None;
        let a: Vec<&str> = args.iter().map(String::as_str).collect();
        repo.git_input(ctx, &label, &a, input);
    } else if cancel {
        repo.prompt = None;
    }
}

fn view_ui(ui: &mut egui::Ui, p: &Palette, repo: &mut Repo, ctx: &egui::Context, actions: &mut Vec<Action>) {
    let Some(v) = repo.view.as_ref() else { return };
    let (kind, path, data, loading, vsel) = (v.kind, v.path.clone(), v.data.clone(), v.req.is_some(), v.sel.clone());
    let mut close = false;
    let mut select: Option<String> = None;
    ui.horizontal(|ui| {
        if ui.button(crate::i18n::t("← Quay lại")).clicked() {
            close = true;
        }
        ui.label(RichText::new(if kind == ViewKind::History { crate::i18n::t("Lịch sử") } else { "Blame" }).family(crate::theme::semibold()).size(15.0));
        ui.label(RichText::new(&path).color(p.fg2));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui.small_button(crate::i18n::t("Mở trong Code")).clicked() {
                actions.push(Action::OpenInCode(PathBuf::from(&repo.path).join(path.replace('/', "\\"))));
            }
            let other = if kind == ViewKind::History { ViewKind::Blame } else { ViewKind::History };
            if ui.small_button(if other == ViewKind::Blame { "Blame" } else { crate::i18n::t("Lịch sử") }).clicked() {
                repo.open_view(ctx, other, path.clone());
            }
        });
    });
    ui.separator();
    let Some(d) = data else {
        if loading {
            ui.spinner();
        }
        if close {
            repo.view = None;
        }
        return;
    };
    match kind {
        ViewKind::History => {
            let commits = d["commits"].as_array().cloned().unwrap_or_default();
            let mut pick: Option<(String, String)> = None;
            ui.label(RichText::new(crate::i18n::tf(format!("{} commit đã sửa file này — nhấp đúp để mở commit", commits.len()))).size(12.0).color(p.fg3));
            egui::ScrollArea::vertical().id_salt("file-history").max_height(240.0).auto_shrink([false, true]).show(ui, |ui| {
                for c in &commits {
                    let sha = c["sha"].as_str().unwrap_or("").to_string();
                    let on = vsel.as_deref() == Some(sha.as_str());
                    let text = format!("{}  {}", short(&sha), c["subject"].as_str().unwrap_or(""));
                    let r = ui.horizontal(|ui| {
                        status_badge(ui, c["st"].as_str().unwrap_or("M"));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            ui.label(RichText::new(fmt_date(c["time"].as_i64().unwrap_or(0))).size(12.0).color(p.fg3));
                            ui.label(RichText::new(c["author"].as_str().unwrap_or("")).size(12.0).color(p.fg2));
                            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| ui.add(egui::Button::selectable(on, RichText::new(text)).truncate())).inner
                        })
                        .inner
                    }).inner;
                    if r.clicked() || (vsel.is_none() && pick.is_none() && Some(c) == commits.first()) {
                        pick = Some((sha.clone(), c["path"].as_str().unwrap_or(&path).to_string()));
                    }
                    if r.double_clicked() {
                        select = Some(sha.clone());
                    }
                }
            });
            if let Some((sha, fpath)) = pick {
                if let Some(v) = repo.view.as_mut() {
                    v.sel = Some(sha.clone());
                }
                repo.show_diff(ctx, DiffSel::Commit { sha, base: None, path: fpath });
            }
            ui.separator();
            diff_ui(ui, p, repo);
        }
        ViewKind::Blame => {
            let commits = d["commits"].as_array().cloned().unwrap_or_default();
            let lines = d["lines"].as_array().cloned().unwrap_or_default();
            let row_h = 18.0;
            let font = egui::FontId::monospace(12.5);
            let ann_w = 230.0;
            egui::ScrollArea::both().id_salt("blame").auto_shrink(false).show_rows(ui, row_h, lines.len(), |ui, range| {
                for i in range {
                    let l = &lines[i];
                    let ci = l[0].as_u64().unwrap_or(0) as usize;
                    let text = l[1].as_str().unwrap_or("");
                    let c = &commits[ci.min(commits.len().saturating_sub(1))];
                    let first = i == 0 || lines[i - 1][0].as_u64() != Some(ci as u64);
                    let w = (ann_w + 60.0 + text.len() as f32 * 7.6).max(ui.available_width());
                    let (rect, resp) = ui.allocate_exact_size(egui::vec2(w, row_h), egui::Sense::click());
                    let painter = ui.painter_at(rect);
                    let shade = lane_color((ci % 8) as u16).gamma_multiply(if p.dark { 0.10 } else { 0.08 });
                    painter.rect_filled(egui::Rect::from_min_size(rect.min, egui::vec2(ann_w, row_h)), 0.0, shade);
                    if first {
                        painter.hline(rect.x_range(), rect.top(), Stroke::new(1.0, p.border.gamma_multiply(0.6)));
                        let sha = c["sha"].as_str().unwrap_or("");
                        let ann = format!("{}  {}", short(sha), c["author"].as_str().unwrap_or(""));
                        let mut job = egui::text::LayoutJob::simple_singleline(ann, egui::FontId::proportional(12.0), p.fg2);
                        job.wrap = egui::text::TextWrapping::truncate_at_width(ann_w - 112.0);
                        let g = painter.layout_job(job);
                        painter.galley(egui::pos2(rect.left() + 6.0, rect.center().y - g.size().y / 2.0), g, p.fg2);
                        painter.text(egui::pos2(rect.left() + ann_w - 6.0, rect.center().y), egui::Align2::RIGHT_CENTER, fmt_date(c["time"].as_i64().unwrap_or(0)), egui::FontId::proportional(11.5), p.fg3);
                    }
                    painter.text(egui::pos2(rect.left() + ann_w + 40.0, rect.center().y), egui::Align2::RIGHT_CENTER, (i + 1).to_string(), font.clone(), p.fg3);
                    painter.text(egui::pos2(rect.left() + ann_w + 52.0, rect.center().y), egui::Align2::LEFT_CENTER, text.replace('\t', "    "), font.clone(), p.fg);
                    let resp = resp.on_hover_text(format!("{}\n{} — {}\n{}", c["summary"].as_str().unwrap_or(""), c["author"].as_str().unwrap_or(""), fmt_date(c["time"].as_i64().unwrap_or(0)), crate::i18n::t("Nhấp đúp để mở commit")));
                    if resp.double_clicked() {
                        select = c["sha"].as_str().map(str::to_string).filter(|s| !s.starts_with("0000000"));
                    }
                }
            });
        }
    }
    if let Some(sha) = select {
        repo.view = None;
        repo.select(ctx, &sha);
    } else if close {
        repo.view = None;
        if let Some(sel) = repo.selected.clone() {
            repo.select(ctx, &sel);
        }
    }
}

fn diff_ui(ui: &mut egui::Ui, p: &Palette, repo: &mut Repo) {
    // Review findings for the file shown: (new line, severity, message).
    let marks: Vec<(u64, String, String)> = match (&repo.review, &repo.diff_sel) {
        (Some(rv), Some(DiffSel::Range { path, .. })) => rv
            .data
            .as_ref()
            .and_then(|d| d["findings"].as_array())
            .map(|a| a.iter().filter(|f| f["path"].as_str() == Some(path.as_str())).map(|f| (f["line"].as_u64().unwrap_or(0), f["sev"].as_str().unwrap_or("info").to_string(), crate::i18n::tf(f["msg"].as_str().unwrap_or("").to_string()))).collect())
            .unwrap_or_default(),
        _ => Vec::new(),
    };
    let focus = repo.review.as_ref().and_then(|r| r.focus_line);
    if repo.diff_req.is_some() {
        ui.spinner();
        return;
    }
    let Some(d) = &repo.diff else { return };
    if d["binary"].as_bool().unwrap_or(false) {
        ui.label(RichText::new(crate::i18n::t("File nhị phân.")).color(p.fg2));
        return;
    }
    let hunks = d["hunks"].as_array().cloned().unwrap_or_default();
    if hunks.is_empty() {
        ui.centered_and_justified(|ui| ui.label(RichText::new(crate::i18n::t("Không có thay đổi")).color(p.fg3)));
        return;
    }
    // Hunks and lines of the WIP diffs can be staged / unstaged / discarded on their own.
    let mode = match &repo.diff_sel {
        Some(DiffSel::Unstaged { untracked: false, .. }) => Some(PatchMode::Stage),
        Some(DiffSel::Staged { .. }) => Some(PatchMode::Unstage),
        _ => None,
    };
    let stage = mode == Some(PatchMode::Stage);
    let ok: Vec<bool> = hunks.iter().map(|h| mode.is_some() && patchable(h)).collect();
    let busy = repo.op_req.is_some();
    // (one hunk, or None for the picked lines; discard)
    let mut act: Option<(Option<usize>, bool)> = None;
    if ok.contains(&true) {
        ui.horizontal(|ui| {
            if repo.picked.is_empty() {
                ui.label(RichText::new(crate::i18n::t("Nhấp vào dòng +/− để chọn, Shift+nhấp để chọn một dải.")).size(11.5).color(p.fg3));
            } else {
                let n = repo.picked.len();
                let label = if stage { crate::i18n::tf(format!("Stage {n} dòng")) } else { crate::i18n::tf(format!("Bỏ stage {n} dòng")) };
                if ui.add_enabled(!busy, egui::Button::new(label).small()).clicked() {
                    act = Some((None, false));
                }
                if stage && ui.add_enabled(!busy, egui::Button::new(crate::i18n::tf(format!("Huỷ {n} dòng…"))).small()).clicked() {
                    act = Some((None, true));
                }
                if ui.small_button(crate::i18n::t("Bỏ chọn")).clicked() {
                    repo.picked.clear();
                    repo.anchor = None;
                }
            }
        });
        ui.add_space(2.0);
    }
    let (add_bg, del_bg) = if p.dark {
        (Color32::from_rgba_unmultiplied(46, 160, 67, 45), Color32::from_rgba_unmultiplied(248, 81, 73, 45))
    } else {
        (Color32::from_rgb(0xe6, 0xff, 0xec), Color32::from_rgb(0xff, 0xeb, 0xe9))
    };
    let font = egui::FontId::monospace(12.5);
    let shift = ui.input(|i| i.modifiers.shift);
    egui::ScrollArea::both().id_salt("diff").auto_shrink(false).show(ui, |ui| {
        for (hi, h) in hunks.iter().enumerate() {
            ui.horizontal(|ui| {
                ui.label(RichText::new(h["head"].as_str().unwrap_or("")).monospace().size(12.0).color(p.accent));
                if ok[hi] {
                    ui.add_space(8.0);
                    let label = if stage { crate::i18n::t("Stage khối") } else { crate::i18n::t("Bỏ stage khối") };
                    if ui.add_enabled(!busy, egui::Button::new(label).small()).clicked() {
                        act = Some((Some(hi), false));
                    }
                    if stage && ui.add_enabled(!busy, egui::Button::new(crate::i18n::t("Huỷ khối…")).small()).clicked() {
                        act = Some((Some(hi), true));
                    }
                }
            });
            let (mut o, mut n) = (h["old"].as_u64().unwrap_or(0), h["new"].as_u64().unwrap_or(0));
            let lines = h["lines"].as_array().cloned().unwrap_or_default();
            for (li, l) in lines.iter().enumerate() {
                let l = l.as_str().unwrap_or("");
                let (kind, text) = l.split_at(l.chars().next().map_or(0, char::len_utf8));
                let (bg, on, nn) = match kind {
                    "+" => {
                        n += 1;
                        (add_bg, String::new(), (n - 1).to_string())
                    }
                    "-" => {
                        o += 1;
                        (del_bg, (o - 1).to_string(), String::new())
                    }
                    // "\ No newline at end of file" is not a line of the file.
                    "\\" => (Color32::TRANSPARENT, String::new(), String::new()),
                    _ => {
                        o += 1;
                        n += 1;
                        (Color32::TRANSPARENT, (o - 1).to_string(), (n - 1).to_string())
                    }
                };
                let pickable = ok[hi] && (kind == "+" || kind == "-");
                let (rect, row) = ui.allocate_exact_size(egui::vec2(ui.available_width().max(900.0), 18.0), if pickable { egui::Sense::click() } else { egui::Sense::hover() });
                if pickable && row.clicked() {
                    match repo.anchor.filter(|a| shift && a.0 == hi) {
                        // Shift+click: every change line from the last clicked one to this one.
                        Some(a) => {
                            for j in a.1.min(li)..=a.1.max(li) {
                                if lines[j].as_str().is_some_and(|x| x.starts_with(['+', '-'])) {
                                    repo.picked.insert((hi, j));
                                }
                            }
                        }
                        None => {
                            if !repo.picked.remove(&(hi, li)) {
                                repo.picked.insert((hi, li));
                            }
                        }
                    }
                    repo.anchor = Some((hi, li));
                }
                let picked = repo.picked.contains(&(hi, li));
                let painter = ui.painter();
                painter.rect_filled(rect, 0.0, bg);
                if picked {
                    painter.rect_filled(rect, 0.0, p.accent.gamma_multiply(0.22));
                    painter.rect_filled(egui::Rect::from_min_size(rect.min, egui::vec2(3.0, rect.height())), 0.0, p.accent);
                } else if pickable && row.hovered() {
                    painter.rect_filled(rect, 0.0, p.accent.gamma_multiply(0.08));
                }
                if pickable && row.hovered() {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                }
                if kind == "+" {
                    let line = n - 1;
                    let here: Vec<&(u64, String, String)> = marks.iter().filter(|m| m.0 == line).collect();
                    if let Some(m) = here.first() {
                        let c = sev_color(&m.1);
                        painter.rect_filled(egui::Rect::from_min_size(rect.min, egui::vec2(3.0, rect.height())), 0.0, c);
                        painter.text(Pos2::new(rect.right() - 8.0, rect.center().y), egui::Align2::RIGHT_CENTER, format!("⚠ {}", m.2), egui::FontId::proportional(11.5), c);
                        let tip = here.iter().map(|m| format!("{}: {}", sev_label(&m.1), m.2)).collect::<Vec<_>>().join("\n");
                        row.clone().on_hover_text(tip);
                    }
                    if focus == Some(line) {
                        ui.scroll_to_rect(rect, Some(egui::Align::Center));
                    }
                }
                let y = rect.center().y;
                painter.text(Pos2::new(rect.left() + 34.0, y), egui::Align2::RIGHT_CENTER, on, font.clone(), p.fg3);
                painter.text(Pos2::new(rect.left() + 72.0, y), egui::Align2::RIGHT_CENTER, nn, font.clone(), p.fg3);
                painter.text(Pos2::new(rect.left() + 80.0, y), egui::Align2::LEFT_CENTER, format!("{kind} {}", text.replace('\t', "    ")), font.clone(), if kind == "\\" { p.fg3 } else { p.fg });
            }
            ui.add_space(6.0);
        }
    });
    let Some((which, discard)) = act else { return };
    let Some(first) = which.or_else(|| ok.iter().position(|x| *x)) else { return };
    let header = json_lines(&hunks[first]["header"]);
    let part = |hi: usize, pick: Option<std::collections::BTreeSet<usize>>| PatchPart { old: hunks[hi]["old"].as_u64().unwrap_or(0), new: hunks[hi]["new"].as_u64().unwrap_or(0), lines: json_lines(&hunks[hi]["lines"]), pick };
    let parts: Vec<PatchPart> = match which {
        Some(hi) => vec![part(hi, None)],
        None => (0..hunks.len()).filter(|hi| ok[*hi]).map(|hi| part(hi, Some(repo.picked.iter().filter(|x| x.0 == hi).map(|x| x.1).collect()))).collect(),
    };
    // Discarding undoes the change in the working tree: the patch goes in reverse, like unstaging.
    let Some(patch) = build_patch(&header, &parts, discard || !stage) else { return };
    let ctx = ui.ctx().clone();
    if discard {
        let path = match &repo.diff_sel {
            Some(DiffSel::Unstaged { path, .. }) => path.clone(),
            _ => String::new(),
        };
        let n = repo.picked.len();
        let text = if which.is_some() { crate::i18n::tf(format!("Huỷ khối thay đổi này trong {path}? Không thể hoàn tác.")) } else { crate::i18n::tf(format!("Huỷ {n} dòng đã chọn trong {path}? Không thể hoàn tác.")) };
        repo.prompt = Some(Prompt::confirm_input(text, crate::i18n::t("Huỷ thay đổi"), &["apply", "-R", "--whitespace=nowarn", "-"], patch));
    } else if stage {
        repo.git_input(&ctx, "Stage", &["apply", "--cached", "--whitespace=nowarn", "-"], Some(patch));
    } else {
        repo.git_input(&ctx, crate::i18n::t("Bỏ stage"), &["apply", "--cached", "-R", "--whitespace=nowarn", "-"], Some(patch));
    }
}

fn status_badge(ui: &mut egui::Ui, st: &str) {
    let (c, t) = match st {
        "A" | "?" => (Color32::from_rgb(0x2e, 0xa0, 0x43), if st == "?" { "U" } else { "A" }),
        "D" => (red(), "D"),
        "R" | "C" => (Color32::from_rgb(0x89, 0x57, 0xe5), st),
        _ => (Color32::from_rgb(0xd2, 0x99, 0x22), "M"),
    };
    let _ = green();
    let (rect, _) = ui.allocate_exact_size(egui::vec2(18.0, 18.0), egui::Sense::hover());
    ui.painter().rect_filled(rect, 4.0, c);
    ui.painter().text(rect.center(), egui::Align2::CENTER_CENTER, t, egui::FontId::proportional(11.0), Color32::WHITE);
}

fn fmt_date(secs: i64) -> String {
    use chrono::{Local, TimeZone};
    if secs == 0 {
        return String::new();
    }
    Local.timestamp_opt(secs, 0).single().map(|t| t.format("%d/%m/%Y %H:%M").to_string()).unwrap_or_default()
}


/// "5 phút trước", "2 giờ trước", "3 ngày trước", then the date (like the WebView app).
fn rel_date(secs: i64) -> String {
    if secs == 0 {
        return String::new();
    }
    let d = chrono::Local::now().timestamp() - secs;
    match d {
        i64::MIN..=59 => crate::i18n::t("vừa xong").into(),
        60..=3599 => crate::i18n::tf(format!("{} phút trước", d / 60)),
        3600..=86_399 => crate::i18n::tf(format!("{} giờ trước", d / 3600)),
        86_400..=2_591_999 => crate::i18n::tf(format!("{} ngày trước", d / 86_400)),
        _ => {
            use chrono::{Local, TimeZone};
            Local.timestamp_opt(secs, 0).single().map(|t| t.format("%d/%m/%Y").to_string()).unwrap_or_default()
        }
    }
}

fn sev_color(sev: &str) -> Color32 {
    match sev {
        "error" => red(),
        "warning" => Color32::from_rgb(0xd2, 0x99, 0x22),
        _ => Color32::from_rgb(0x2f, 0x6f, 0xe4),
    }
}

fn sev_label(sev: &str) -> &'static str {
    match sev {
        "error" => crate::i18n::t("Lỗi"),
        "warning" => crate::i18n::t("Cảnh báo"),
        _ => crate::i18n::t("Gợi ý"),
    }
}

/// The review / compare view: a bar with the two branches, then the changed files (or findings,
/// or commits) on the left and the selected file's diff on the right, with findings marked.
fn review_ui(ui: &mut egui::Ui, p: &Palette, repo: &mut Repo, ctx: &egui::Context, actions: &mut Vec<Action>) {
    let names = repo.ref_names();
    let head_name = repo.head_name();
    let mut rerun = false;
    let mut close = false;
    let mut open_file: Option<(String, Option<String>, Option<u64>)> = None;
    let mut jump: Option<String> = None;
    {
        let rv = repo.review.as_mut().unwrap();
        egui::Frame::new().fill(p.panel).inner_margin(egui::Margin::symmetric(10, 8)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                icons::show(ui, "review", 16.0, p.accent);
                ui.label(RichText::new(if rv.head.is_empty() { "Review" } else { crate::i18n::t("So sánh") }).family(crate::theme::bold()).size(14.0));
                let wt = crate::i18n::tf(format!("Working tree ({head_name} + chưa commit)"));
                let before = (rv.base.clone(), rv.head.clone());
                egui::ComboBox::from_id_salt("rv-head").width(230.0).selected_text(if rv.head.is_empty() { wt.clone() } else { rv.head.clone() }).show_ui(ui, |ui| {
                    ui.selectable_value(&mut rv.head, String::new(), wt.clone());
                    for n in &names {
                        ui.selectable_value(&mut rv.head, n.clone(), n);
                    }
                });
                ui.label(RichText::new(crate::i18n::t("→ vào")).color(p.fg2));
                egui::ComboBox::from_id_salt("rv-base").width(190.0).selected_text(rv.base.clone()).show_ui(ui, |ui| {
                    for n in &names {
                        ui.selectable_value(&mut rv.base, n.clone(), n);
                    }
                });
                if before != (rv.base.clone(), rv.head.clone()) {
                    rerun = true;
                }
                if kit::btn(ui, p, "merge", "").on_hover_text(crate::i18n::t("Đổi chiều so sánh")).clicked() && !rv.head.is_empty() {
                    std::mem::swap(&mut rv.base, &mut rv.head);
                    rerun = true;
                }
                if kit::btn(ui, p, "refresh", "").on_hover_text(crate::i18n::t("Chạy lại")).clicked() {
                    rerun = true;
                }
                if let Some(d) = rv.data.as_ref().filter(|d| d["error"].is_null()) {
                    let st = &d["stats"];
                    ui.add_space(6.0);
                    ui.label(RichText::new(format!("{} commit · {} file ·", d["commits"].as_array().map_or(0, Vec::len), st["files"].as_u64().unwrap_or(0))).color(p.fg2));
                    ui.label(RichText::new(format!("+{}", st["add"].as_u64().unwrap_or(0))).color(Color32::from_rgb(0x2e, 0xa0, 0x43)));
                    ui.label(RichText::new(format!("−{}", st["del"].as_u64().unwrap_or(0))).color(red()));
                    let total = d["files"].as_array().map_or(0, Vec::len);
                    ui.label(RichText::new(crate::i18n::tf(format!("· đã xem {}/{}", rv.viewed.len().min(total), total))).color(p.fg2));
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if kit::btn(ui, p, "x", crate::i18n::t("Đóng")).clicked() {
                        close = true;
                    }
                    if let Some(d) = rv.data.as_ref().filter(|d| d["error"].is_null()) {
                        if kit::btn(ui, p, "copy", crate::i18n::t("Copy báo cáo")).clicked() {
                            ctx.copy_text(review_report(rv, d, &head_name));
                            kit::toast(ctx, kit::Kind::Ok, crate::i18n::t("Đã copy báo cáo review"));
                        }
                    }
                });
            });
        });
        ui.painter().hline(ui.max_rect().x_range(), ui.cursor().top(), Stroke::new(1.0, p.border));
    }
    if close {
        repo.review = None;
        repo.diff_sel = None;
        repo.diff = None;
        return;
    }
    if rerun {
        repo.rerun_review(ctx);
        return;
    }
    let rv = repo.review.as_mut().unwrap();
    let Some(d) = rv.data.clone() else {
        ui.add_space(30.0);
        ui.vertical_centered(|ui| {
            ui.spinner();
            ui.label(RichText::new(crate::i18n::t("Đang phân tích thay đổi…")).color(p.fg2));
        });
        return;
    };
    if let Some(e) = d["error"].as_str() {
        ui.add_space(30.0);
        ui.vertical_centered(|ui| ui.label(RichText::new(crate::i18n::tf(e.to_string())).color(red())));
        return;
    }
    let files = d["files"].as_array().cloned().unwrap_or_default();
    let findings = d["findings"].as_array().cloned().unwrap_or_default();
    let commits = d["commits"].as_array().cloned().unwrap_or_default();
    egui::Panel::left("rv-list").resizable(true).default_size(360.0).frame(egui::Frame::new().fill(p.panel).stroke(Stroke::new(1.0, p.border)).inner_margin(egui::Margin::symmetric(6, 6))).show(ui, |ui| {
        let mut tab = rv.tab;
        kit::tabs(ui, p, &mut tab, &[(0u8, &format!("File ({})", files.len())), (1u8, &crate::i18n::tf(format!("Vấn đề ({})", findings.len()))), (2u8, &format!("Commit ({})", commits.len()))]);
        rv.tab = tab;
        ui.add_space(4.0);
        egui::ScrollArea::vertical().id_salt("rv-scroll").auto_shrink(false).show(ui, |ui| match rv.tab {
            0 => {
                if files.is_empty() {
                    ui.label(RichText::new(crate::i18n::tf(format!("Không có khác biệt giữa {} và {}.", if rv.head.is_empty() { "working tree" } else { &rv.head }, rv.base))).color(p.fg3));
                }
                for f in &files {
                    let path = f["path"].as_str().unwrap_or("").to_string();
                    let st = f["st"].as_str().unwrap_or("M");
                    let n_find = findings.iter().filter(|x| x["path"].as_str() == Some(path.as_str())).count();
                    let sel = rv.sel.as_deref() == Some(path.as_str());
                    let viewed = rv.viewed.contains(&path);
                    let (rect, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 26.0), egui::Sense::click());
                    let (h, _) = kit::anim(ui, &resp);
                    if sel {
                        ui.painter().rect_filled(rect, 5.0, p.sel);
                    } else if h > 0.0 {
                        ui.painter().rect_filled(rect, 5.0, p.bg3.gamma_multiply(h));
                    }
                    // viewed checkbox
                    let cb = egui::Rect::from_center_size(egui::pos2(rect.left() + 12.0, rect.center().y), egui::vec2(14.0, 14.0));
                    let cbr = ui.interact(cb, egui::Id::NULL.with(("rv-viewed", &path)), egui::Sense::click());
                    ui.painter().rect(cb, 3.0, if viewed { p.accent } else { p.bg }, Stroke::new(1.0, if viewed { p.accent } else { crate::theme::border2(p) }), egui::StrokeKind::Inside);
                    if viewed {
                        icons::paint(ui, cb, "check", 12.0, Color32::WHITE);
                    }
                    if cbr.on_hover_text(crate::i18n::t("Đã xem")).clicked() {
                        if !rv.viewed.remove(&path) {
                            rv.viewed.insert(path.clone());
                        }
                    }
                    let mut x = rect.left() + 26.0;
                    let (c, t) = match st {
                        "A" => (Color32::from_rgb(0x2e, 0xa0, 0x43), "A"),
                        "D" => (red(), "D"),
                        "R" | "C" => (Color32::from_rgb(0x89, 0x57, 0xe5), st),
                        _ => (Color32::from_rgb(0xd2, 0x99, 0x22), "M"),
                    };
                    let b = egui::Rect::from_center_size(egui::pos2(x + 8.0, rect.center().y), egui::vec2(16.0, 16.0));
                    ui.painter().rect_filled(b, 4.0, c);
                    ui.painter().text(b.center(), egui::Align2::CENTER_CENTER, t, egui::FontId::proportional(10.5), Color32::WHITE);
                    x += 22.0;
                    let (dir, name) = path.rsplit_once('/').map(|(d, n)| (d.to_string(), n.to_string())).unwrap_or((String::new(), path.clone()));
                    let fg = if viewed { p.fg3 } else { p.fg };
                    let g = ui.painter().layout_no_wrap(name, egui::FontId::proportional(13.0), fg);
                    let gw = g.size().x;
                    ui.painter().galley(egui::pos2(x, rect.center().y - g.size().y / 2.0), g, fg);
                    // right side: findings + stats
                    let mut rx = rect.right() - 6.0;
                    let stat = if f["binary"].as_bool().unwrap_or(false) { "bin".to_string() } else { format!("+{} −{}", f["add"].as_u64().unwrap_or(0), f["del"].as_u64().unwrap_or(0)) };
                    let sg = ui.painter().layout_no_wrap(stat, egui::FontId::proportional(11.5), p.fg3);
                    rx -= sg.size().x;
                    ui.painter().galley(egui::pos2(rx, rect.center().y - sg.size().y / 2.0), sg, p.fg3);
                    if n_find > 0 {
                        let worst = findings.iter().filter(|x| x["path"].as_str() == Some(path.as_str())).map(|x| x["sev"].as_str().unwrap_or("info")).min_by_key(|s| match *s { "error" => 0, "warning" => 1, _ => 2 }).unwrap_or("info");
                        let br = egui::Rect::from_min_size(egui::pos2(rx - 30.0, rect.center().y - 8.0), egui::vec2(24.0, 16.0));
                        ui.painter().rect_filled(br, 8.0, sev_color(worst));
                        ui.painter().text(br.center(), egui::Align2::CENTER_CENTER, n_find.to_string(), egui::FontId::proportional(10.5), Color32::WHITE);
                        rx -= 34.0;
                    }
                    if !dir.is_empty() && x + gw + 8.0 < rx - 20.0 {
                        let dg = ui.painter().layout(dir, egui::FontId::proportional(11.5), p.fg3, rx - (x + gw + 8.0) - 6.0);
                        ui.painter().with_clip_rect(egui::Rect::from_x_y_ranges(x + gw + 8.0..=rx - 6.0, rect.y_range())).galley(egui::pos2(x + gw + 8.0, rect.center().y - 7.0), dg, p.fg3);
                    }
                    let resp = resp.on_hover_text(match f["orig"].as_str() { Some(o) => format!("{o} → {path}"), None => path.clone() });
                    if resp.clicked() && !cbr_clicked_guard() {
                        open_file = Some((path.clone(), f["orig"].as_str().map(str::to_string), None));
                    }
                }
            }
            1 => {
                if findings.is_empty() {
                    ui.label(RichText::new(crate::i18n::t("Không phát hiện vấn đề nào trong các dòng được thêm.")).color(p.fg3));
                }
                let mut sorted = findings.clone();
                sorted.sort_by_key(|x| (match x["sev"].as_str() { Some("error") => 0, Some("warning") => 1, _ => 2 }, x["path"].as_str().unwrap_or("").to_string(), x["line"].as_u64().unwrap_or(0)));
                for x in &sorted {
                    let sev = x["sev"].as_str().unwrap_or("info");
                    let path = x["path"].as_str().unwrap_or("");
                    let line = x["line"].as_u64().unwrap_or(0);
                    let resp = egui::Frame::new().fill(p.bg).stroke(Stroke::new(1.0, p.border)).corner_radius(6).inner_margin(8).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal_wrapped(|ui| {
                            egui::Frame::new().fill(sev_color(sev)).corner_radius(4).inner_margin(egui::Margin::symmetric(5, 1)).show(ui, |ui| ui.label(RichText::new(sev_label(sev)).size(11.0).color(Color32::WHITE)));
                            ui.label(crate::i18n::tf(x["msg"].as_str().unwrap_or("").to_string()));
                        });
                        ui.label(RichText::new(if line > 0 { format!("{path}:{line}") } else { path.to_string() }).size(11.5).color(p.fg3));
                        if let Some(t) = x["text"].as_str().filter(|t| !t.trim().is_empty()) {
                            ui.label(RichText::new(t.trim()).monospace().size(11.5).color(p.fg2));
                        }
                    });
                    let r = ui.interact(resp.response.rect, egui::Id::NULL.with(("rv-find", path, line, x["rule"].as_str().unwrap_or(""))), egui::Sense::click());
                    if r.clicked() {
                        let orig = files.iter().find(|f| f["path"].as_str() == Some(path)).and_then(|f| f["orig"].as_str()).map(str::to_string);
                        open_file = Some((path.to_string(), orig, (line > 0).then_some(line)));
                    }
                    ui.add_space(4.0);
                }
            }
            _ => {
                if commits.is_empty() {
                    ui.label(RichText::new(crate::i18n::t("Chưa có commit nào (chỉ có thay đổi chưa commit).")).color(p.fg3));
                }
                for c in &commits {
                    let sha = c["sha"].as_str().unwrap_or("");
                    let resp = egui::Frame::new().inner_margin(egui::Margin::symmetric(6, 4)).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.label(c["subject"].as_str().unwrap_or(""));
                        ui.label(RichText::new(format!("{} · {} · {}", short(sha), c["author"].as_str().unwrap_or(""), rel_date(c["time"].as_i64().unwrap_or(0)))).size(11.5).color(p.fg3));
                    });
                    let r = ui.interact(resp.response.rect, egui::Id::NULL.with(("rv-commit", sha)), egui::Sense::click());
                    if r.hovered() {
                        ui.painter().rect_filled(resp.response.rect, 5.0, p.bg3.gamma_multiply(0.6));
                    }
                    if r.on_hover_text(crate::i18n::t("Xem commit trong đồ thị")).clicked() {
                        jump = Some(sha.to_string());
                    }
                }
            }
        });
    });
    // Diff of the selected file
    let sel_path = rv.sel.clone();
    egui::CentralPanel::default().frame(egui::Frame::new().fill(p.bg).inner_margin(egui::Margin { left: 8, right: 8, top: 6, bottom: 4 })).show(ui, |ui| {
        if let Some(path) = &sel_path {
            let idx = files.iter().position(|f| f["path"].as_str() == Some(path.as_str()));
            ui.horizontal(|ui| {
                ui.label(RichText::new(path).family(crate::theme::semibold()));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    if kit::btn(ui, p, "brackets", crate::i18n::t("Mở trong Code")).clicked() {
                        actions.push(Action::OpenInCode(PathBuf::from(&repo.path).join(path.replace('/', "\\"))));
                    }
                    let next = idx.and_then(|i| files.get(i + 1));
                    if kit::btn(ui, p, "chevron-right", "").on_hover_text(crate::i18n::t("File sau")).clicked() {
                        if let Some(f) = next {
                            open_file = Some((f["path"].as_str().unwrap_or("").to_string(), f["orig"].as_str().map(str::to_string), None));
                        }
                    }
                    let prev = idx.and_then(|i| i.checked_sub(1)).and_then(|i| files.get(i));
                    if kit::btn(ui, p, "chevron-left", "").on_hover_text(crate::i18n::t("File trước")).clicked() {
                        if let Some(f) = prev {
                            open_file = Some((f["path"].as_str().unwrap_or("").to_string(), f["orig"].as_str().map(str::to_string), None));
                        }
                    }
                    let rv = repo.review.as_mut().unwrap();
                    let mut v = rv.viewed.contains(path);
                    if ui.checkbox(&mut v, crate::i18n::t("Đã xem")).changed() {
                        if v {
                            rv.viewed.insert(path.clone());
                            if let Some(f) = next {
                                open_file = Some((f["path"].as_str().unwrap_or("").to_string(), f["orig"].as_str().map(str::to_string), None));
                            }
                        } else {
                            rv.viewed.remove(path);
                        }
                    }
                });
            });
            ui.add_space(4.0);
            diff_ui(ui, p, repo);
        } else {
            ui.centered_and_justified(|ui| ui.label(RichText::new(crate::i18n::t("Không có gì để review.")).color(p.fg3)));
        }
    });
    if let Some(rv) = repo.review.as_mut() {
        rv.focus_line = None;
    }
    if let Some((path, orig, line)) = open_file {
        let spec: Vec<String> = d["spec"].as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect()).unwrap_or_default();
        if let Some(rv) = repo.review.as_mut() {
            rv.sel = Some(path.clone());
            rv.focus_line = line;
            if line.is_some() {
                rv.tab = 1;
            }
        }
        repo.show_diff(ctx, DiffSel::Range { spec, path, orig });
    }
    if let Some(sha) = jump {
        repo.review = None;
        repo.select(ctx, &sha);
    }
}

fn cbr_clicked_guard() -> bool {
    false
}

/// A plain-text review report to paste into a PR or chat.
fn review_report(rv: &Review, d: &Value, head_name: &str) -> String {
    let head = if rv.head.is_empty() { format!("working tree ({head_name})") } else { rv.head.clone() };
    let st = &d["stats"];
    let mut out = format!("Review: {head} → {}\n{} commit · {} file · +{} −{}\n\n", rv.base, d["commits"].as_array().map_or(0, Vec::len), st["files"].as_u64().unwrap_or(0), st["add"].as_u64().unwrap_or(0), st["del"].as_u64().unwrap_or(0));
    out.push_str("File:\n");
    for f in d["files"].as_array().into_iter().flatten() {
        out.push_str(&format!("  {} {}  +{} −{}\n", f["st"].as_str().unwrap_or(""), f["path"].as_str().unwrap_or(""), f["add"].as_u64().unwrap_or(0), f["del"].as_u64().unwrap_or(0)));
    }
    let findings = d["findings"].as_array().cloned().unwrap_or_default();
    if !findings.is_empty() {
        out.push_str(crate::i18n::t("\nVấn đề:\n"));
        for x in &findings {
            out.push_str(&format!("  [{}] {}:{} {}\n", sev_label(x["sev"].as_str().unwrap_or("")), x["path"].as_str().unwrap_or(""), x["line"].as_u64().unwrap_or(0), crate::i18n::tf(x["msg"].as_str().unwrap_or("").to_string())));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn header() -> Vec<String> {
        ["diff --git a/f.txt b/f.txt", "index 1111111..2222222 100644", "--- a/f.txt", "+++ b/f.txt"].iter().map(|s| s.to_string()).collect()
    }

    fn lines(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    fn part(old: u64, new: u64, l: &[&str], pick: Option<&[usize]>) -> PatchPart {
        PatchPart { old, new, lines: lines(l), pick: pick.map(|p| p.iter().copied().collect()) }
    }

    const HEAD: &str = "diff --git a/f.txt b/f.txt\nindex 1111111..2222222 100644\n--- a/f.txt\n+++ b/f.txt\n";

    #[test]
    fn whole_hunk_is_kept_and_recounted() {
        let p = build_patch(&header(), &[part(1, 1, &[" a", "-b", "+B", " c", "+d"], None)], false).unwrap();
        assert_eq!(p, format!("{HEAD}@@ -1,3 +1,4 @@\n a\n-b\n+B\n c\n+d\n"));
    }

    #[test]
    fn stage_picked_lines() {
        // Only "+B": the unpicked "-b" stays as context, the unpicked "+d" is left out.
        let p = build_patch(&header(), &[part(1, 1, &[" a", "-b", "+B", " c", "+d"], Some(&[2]))], false).unwrap();
        assert_eq!(p, format!("{HEAD}@@ -1,3 +1,4 @@\n a\n b\n+B\n c\n"));
    }

    #[test]
    fn unstage_picked_lines_in_reverse() {
        // Only "-b": the unpicked "+" lines are in the index already, so they become context.
        let p = build_patch(&header(), &[part(1, 1, &[" a", "-b", "+B", " c", "+d"], Some(&[1]))], true).unwrap();
        assert_eq!(p, format!("{HEAD}@@ -1,5 +1,4 @@\n a\n-b\n B\n c\n d\n"));
    }

    #[test]
    fn nothing_picked_is_no_patch() {
        assert!(build_patch(&header(), &[part(1, 1, &[" a", "-b", "+B"], Some(&[]))], false).is_none());
        assert!(build_patch(&header(), &[part(1, 1, &[" a", " b"], None)], true).is_none());
    }

    #[test]
    fn later_hunks_move_by_the_earlier_ones() {
        let parts = [part(1, 1, &[" a", "+x", "+y", " b"], Some(&[1])), part(10, 12, &[" k", "-l", " m"], None)];
        let p = build_patch(&header(), &parts, false).unwrap();
        assert_eq!(p, format!("{HEAD}@@ -1,2 +1,3 @@\n a\n+x\n b\n@@ -10,3 +11,2 @@\n k\n-l\n m\n"));
        // Reverse: the new side is where the patch lands; the old side moves back by the delta.
        let parts = [part(1, 1, &[" a", "+x", " b"], None), part(10, 11, &[" k", "+l", " m"], None)];
        let p = build_patch(&header(), &parts, true).unwrap();
        assert_eq!(p, format!("{HEAD}@@ -1,2 +1,3 @@\n a\n+x\n b\n@@ -10,2 +11,3 @@\n k\n+l\n m\n"));
    }

    #[test]
    fn empty_ranges_count_from_the_line_before() {
        // Adding to an empty file: the old range is empty at line 0.
        let p = build_patch(&header(), &[part(0, 1, &["+a", "+b"], Some(&[0]))], false).unwrap();
        assert_eq!(p, format!("{HEAD}@@ -0,0 +1,1 @@\n+a\n"));
        // Unstaging one of two removed lines: the new side is empty.
        let p = build_patch(&header(), &[part(1, 0, &["-a", "-b"], Some(&[0]))], true).unwrap();
        assert_eq!(p, format!("{HEAD}@@ -1,1 +0,0 @@\n-a\n"));
    }

    #[test]
    fn no_newline_marker_follows_its_line() {
        let l = [" a", "-b", "\\ No newline at end of file", "+b"];
        let p = build_patch(&header(), &[part(1, 1, &l, None)], false).unwrap();
        assert_eq!(p, format!("{HEAD}@@ -1,2 +1,2 @@\n a\n-b\n\\ No newline at end of file\n+b\n"));
        // Unstage only an added line: the dropped "-b" takes its marker with it.
        let l = [" a", "-b", "\\ No newline at end of file", "+b", "+c"];
        let p = build_patch(&header(), &[part(1, 1, &l, Some(&[4]))], true).unwrap();
        assert_eq!(p, format!("{HEAD}@@ -1,2 +1,3 @@\n a\n b\n+c\n"));
    }

    #[test]
    fn crlf_content_is_kept() {
        let p = build_patch(&header(), &[part(3, 3, &[" a\r", "+x\r"], None)], false).unwrap();
        assert!(p.ends_with("@@ -3,1 +3,2 @@\n a\r\n+x\r\n"));
    }

    #[test]
    fn message_from_summary_and_description() {
        assert_eq!(compose_message("  Fix login  ", ""), "Fix login");
        assert_eq!(compose_message("Fix login", "\n  Details here\nmore\n\n"), "Fix login\n\nDetails here\nmore");
        assert_eq!(compose_message("Fix\nlogin", "  "), "Fix login");
    }

    #[test]
    fn upstream_track() {
        assert_eq!(parse_track("[ahead 2, behind 1]"), (2, 1, false));
        assert_eq!(parse_track("[ahead 3]"), (3, 0, false));
        assert_eq!(parse_track("[behind 4]"), (0, 4, false));
        assert_eq!(parse_track("[gone]"), (0, 0, true));
        assert_eq!(parse_track(""), (0, 0, false));
    }

    #[test]
    fn plurals() {
        assert_eq!(plural(1, "commit", true), "1 commit");
        assert_eq!(plural(26, "commit", true), "26 commits");
        assert_eq!(plural(0, "file", true), "0 files");
        assert_eq!(plural(3, "file", false), "3 file");
    }

    #[test]
    fn gitdir_file_lines() {
        assert_eq!(parse_gitdir("gitdir: D:/repo/.git/worktrees/feat\n"), Some("D:/repo/.git/worktrees/feat"));
        assert_eq!(parse_gitdir("\u{feff}gitdir:   ../.git/modules/sub  \r\n"), Some("../.git/modules/sub"));
        assert_eq!(parse_gitdir("gitdir:\n"), None);
        assert_eq!(parse_gitdir("ref: refs/heads/main\n"), None);
    }

    #[test]
    fn op_state_in_a_linked_worktree() {
        let root = std::env::temp_dir().join(format!("devsuite-git-test-{}-{}", std::process::id(), line!()));
        let _ = std::fs::remove_dir_all(&root);
        let (main, wt) = (root.join("main"), root.join("wt"));
        let wt_git = main.join(".git").join("worktrees").join("wt");
        std::fs::create_dir_all(&wt_git).unwrap();
        std::fs::create_dir_all(&wt).unwrap();
        // A plain repository: .git is the folder.
        assert_eq!(git_dir(&main.to_string_lossy()), main.join(".git"));
        assert_eq!(op_state(&git_dir(&main.to_string_lossy())), None);
        // The worktree's .git file, absolute then relative.
        std::fs::write(wt.join(".git"), format!("gitdir: {}\n", wt_git.to_string_lossy().replace('\\', "/"))).unwrap();
        let wt_s = wt.to_string_lossy().into_owned();
        std::fs::write(wt_git.join("MERGE_HEAD"), "0123\n").unwrap();
        assert_eq!(op_state(&git_dir(&wt_s)), Some(("Merge", "merge")));
        std::fs::write(wt.join(".git"), "gitdir: ../main/.git/worktrees/wt\n").unwrap();
        assert_eq!(op_state(&git_dir(&wt_s)), Some(("Merge", "merge")));
        std::fs::remove_file(wt_git.join("MERGE_HEAD")).unwrap();
        std::fs::create_dir_all(wt_git.join("rebase-merge")).unwrap();
        assert_eq!(op_state(&git_dir(&wt_s)), Some(("Rebase", "rebase")));
        // The main checkout knows nothing of the worktree's rebase.
        assert_eq!(op_state(&git_dir(&main.to_string_lossy())), None);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn message_search() {
        let a = "a".repeat(40);
        let b = "0123456789abcdef0123456789ABCDEF01234567";
        let hits = parse_shas(&format!("{a}\n{b}\r\n\nnot-a-sha\n{}\n", "g".repeat(40)));
        assert_eq!(hits.len(), 2);
        assert!(hits.contains(&a) && hits.contains(b));
        let args = grep_args("fix: [login]", 100);
        assert!(args.contains(&"--grep=fix: [login]".to_string()));
        assert!(args.contains(&"--fixed-strings".to_string()) && args.contains(&"--regexp-ignore-case".to_string()) && args.contains(&"--all".to_string()));
        assert_eq!(args.last().unwrap(), "--max-count=100");
    }

    #[test]
    fn upstream_choice() {
        let snap = json!({ "refs": { "remotes": [{ "name": "origin/HEAD" }, { "name": "origin/main" }, { "name": "origin/feat" }, { "name": "fork/topic" }] } });
        let r = remote_branch_names(&snap);
        assert_eq!(r, ["origin/main", "origin/feat", "fork/topic"]);
        assert_eq!(default_upstream("feat", None, "origin", &r), "origin/feat");
        assert_eq!(default_upstream("feat", Some("fork/topic"), "origin", &r), "fork/topic");
        // A gone upstream is not offered.
        assert_eq!(default_upstream("feat", Some("origin/old"), "origin", &r), "origin/feat");
        assert_eq!(default_upstream("topic", None, "origin", &r), "fork/topic");
        assert_eq!(default_upstream("new", None, "origin", &r), "origin/main");
        assert_eq!(default_upstream("new", None, "origin", &[]), "");
    }

    #[test]
    fn hunks_that_can_be_patched() {
        let h = json!({ "header": ["diff --git a/f b/f", "index 1..2 100644", "--- a/f", "+++ b/f"], "head": "@@ -1,2 +1,3 @@" });
        assert!(patchable(&h));
        let new_file = json!({ "header": ["diff --git a/f b/f", "new file mode 100644", "--- /dev/null", "+++ b/f"], "head": "@@ -0,0 +1 @@" });
        assert!(!patchable(&new_file));
        let conflict = json!({ "header": ["diff --cc f"], "head": "@@@ -1,1 -1,1 +1,5 @@@" });
        assert!(!patchable(&conflict));
    }
}
