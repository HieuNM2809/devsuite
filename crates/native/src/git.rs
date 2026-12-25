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
use std::sync::Arc;

const LANE_COLORS: [u32; 8] = [0x2f6fe4, 0x2ea043, 0xd2992e, 0xc2456e, 0x8957e5, 0x1f9bb5, 0xe36209, 0x6e7781];
const ROW_H: f32 = 26.0;
const LANE_W: f32 = 14.0;

fn lane_color(i: u16) -> Color32 {
    let v = LANE_COLORS[i as usize % LANE_COLORS.len()];
    Color32::from_rgb((v >> 16) as u8, (v >> 8) as u8, v as u8)
}

/// A lane's colour for the theme: a little lighter on dark backgrounds, where the deeper
/// tones (the grey and the blue) would sink in.
fn lane_color_on(i: u16, dark: bool) -> Color32 {
    let c = lane_color(i);
    if dark {
        kit::mix(c, Color32::WHITE, 0.22)
    } else {
        c
    }
}

/// Blame age weights, one per commit time: 1.0 for the newest, 0.0 for the oldest, ranked by
/// distinct time so one very old commit does not wash all the others out.
fn age_weights(times: &[i64]) -> Vec<f32> {
    let mut uniq: Vec<i64> = times.to_vec();
    uniq.sort_unstable();
    uniq.dedup();
    let n = uniq.len();
    times
        .iter()
        .map(|t| if n <= 1 { 1.0 } else { uniq.binary_search(t).unwrap_or(0) as f32 / (n - 1) as f32 })
        .collect()
}

/// For each blame line (its commit index), how far it is into its block of lines from the same
/// commit: 0 on the block's first line.
fn block_offsets(owners: &[usize]) -> Vec<usize> {
    let mut out = Vec::with_capacity(owners.len());
    for (i, o) in owners.iter().enumerate() {
        out.push(if i > 0 && owners[i - 1] == *o { out[i - 1] + 1 } else { 0 });
    }
    out
}

/// The row after a ↑ / ↓ (or Page / Home / End) step of `delta` in a list of `len` rows;
/// nothing picked yet starts at the top. None when the list is empty or nothing moves.
fn step_row(len: usize, cur: Option<usize>, delta: i64) -> Option<usize> {
    if len == 0 {
        return None;
    }
    let next = match cur {
        None => 0,
        Some(c) => (c as i64 + delta).clamp(0, len as i64 - 1) as usize,
    };
    (Some(next) != cur).then_some(next)
}

/// The scroll offset that brings row `[top, top + h]` into a view `view_h` tall now scrolled
/// to `offset`; None when it is already in view.
fn scroll_for_row(offset: f32, view_h: f32, top: f32, h: f32) -> Option<f32> {
    if top < offset {
        Some(top)
    } else if top + h > offset + view_h {
        Some((top + h - view_h).max(0.0))
    } else {
        None
    }
}

/// How many columns a line takes in the monospace views, where a tab is drawn as 4 spaces.
fn text_cols(s: &str) -> usize {
    s.chars().map(|c| if c == '\t' { 4 } else { 1 }).sum()
}

/// A path cut from the front so its end (the file name) stays readable: "…/src/git.rs". When
/// not even "…/name" fits, the name itself is cut at its end.
fn path_tail_with(path: &str, width: f32, mut measure: impl FnMut(&str) -> f32) -> String {
    if measure(path) <= width {
        return path.to_string();
    }
    let parts: Vec<&str> = path.split('/').collect();
    for k in 1..parts.len() {
        let tail = parts[k..].join("/");
        if tail.trim_matches('/').is_empty() {
            break;
        }
        let t = format!("…/{tail}");
        if measure(&t) <= width {
            return t;
        }
    }
    let name = parts.iter().rev().find(|s| !s.is_empty()).copied().unwrap_or(path);
    kit::elide_with(name, width, measure)
}

/// `path_tail_with` in the body font (semibold for headers), for file rows and diff headers.
fn path_tail(ui: &egui::Ui, path: &str, width: f32, semibold: bool) -> String {
    let mut font = egui::TextStyle::Body.resolve(ui.style());
    if semibold {
        font.family = crate::theme::semibold();
    }
    path_tail_with(path, width, |t| ui.fonts_mut(|f| f.layout_no_wrap(t.to_string(), font.clone(), Color32::WHITE).size().x))
}

/// A dialog is open (this tool's or the app's): its keys are not the Git tool's shortcuts.
/// egui keeps the top modal layer of the last frame, which is soon enough for key handling.
fn modal_open(ctx: &egui::Context) -> bool {
    ctx.memory(|m| m.top_modal_layer().is_some())
}

/// The commit message being written in a repository, kept in native-git.json so closing the
/// app (or the tab) does not lose it.
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
struct Draft {
    #[serde(default)]
    summary: String,
    #[serde(default)]
    description: String,
}

/// At most this many repositories keep a draft.
const DRAFT_MAX: usize = 50;
/// Seconds a changed message waits before it is written (at most one write a second while typing).
const DRAFT_DELAY: std::time::Duration = std::time::Duration::from_secs(1);

/// Records `repo`'s message in `drafts` (an empty one removes it); true when the map changed.
fn store_draft(drafts: &mut std::collections::BTreeMap<String, Draft>, repo: &str, summary: &str, description: &str) -> bool {
    let changed = if summary.trim().is_empty() && description.trim().is_empty() {
        drafts.remove(repo).is_some()
    } else {
        let d = Draft { summary: summary.to_string(), description: description.to_string() };
        drafts.insert(repo.to_string(), d.clone()).as_ref() != Some(&d)
    };
    while drafts.len() > DRAFT_MAX {
        let Some(k) = drafts.keys().find(|k| k.as_str() != repo).cloned() else { break };
        drafts.remove(&k);
    }
    changed
}

/// The saved active tab among the repositories still there: the same one by path, else the
/// first (an index alone would point at another repository once an earlier one is gone).
fn kept_active(saved: &[String], active: usize, kept: &[&str]) -> usize {
    saved.get(active).and_then(|a| kept.iter().position(|k| k == a)).unwrap_or(0)
}

/// Why undoing the last commit needs a confirmation, if it does: it is already on the upstream,
/// and / or it is a merge (`reset --soft HEAD~1` keeps only the first parent, so the merged
/// branch's changes come back as staged changes and the merge itself is gone).
fn undo_warning(pushed: bool, merge: bool) -> Option<String> {
    let mut parts: Vec<&str> = Vec::new();
    if merge {
        parts.push(crate::i18n::t("Commit cuối là một merge commit. Hoàn tác nó chỉ giữ cha thứ nhất: mọi thay đổi của branch đã merge sẽ thành thay đổi đã stage, và lần merge biến mất (phải merge lại nếu muốn)."));
    }
    if pushed {
        parts.push(crate::i18n::t("Commit cuối đã có trên upstream. Hoàn tác nó làm branch lệch với remote (sau đó phải force push)."));
    }
    if parts.is_empty() {
        return None;
    }
    parts.push(crate::i18n::t("Vẫn hoàn tác?"));
    Some(parts.join("\n\n"))
}

/// A full commit id: 40 hex digits, or 64 in a SHA-256 repository.
fn is_oid(s: &str) -> bool {
    (s.len() == 40 || s.len() == 64) && s.bytes().all(|b| b.is_ascii_hexdigit())
}

/// The graph's right-hand columns, measured from the row's right edge: SHA, date, author.
const GRAPH_LEADS: [f32; 4] = [0.0, 70.0, 200.0, 350.0];
/// The room the description keeps after the lanes before a column is dropped.
const GRAPH_DESC_MIN: f32 = 160.0;

/// How many of the graph's right-hand columns fit a row `width` wide with lanes `graph_w` wide:
/// 3 = SHA, date and author; 2 drops the author, 1 the date too, 0 shows the description only.
fn graph_cols(width: f32, graph_w: f32) -> usize {
    (0..GRAPH_LEADS.len()).rev().find(|&n| width - 8.0 - GRAPH_LEADS[n] - 12.0 >= graph_w + 6.0 + GRAPH_DESC_MIN).unwrap_or(0)
}

/// The tab a pending close question points at after tab `closed` is removed.
fn close_ask_after(ask: Option<usize>, closed: usize) -> Option<usize> {
    match ask {
        Some(j) if j == closed => None,
        Some(j) if j > closed => Some(j - 1),
        a => a,
    }
}

/// A finished command that made a commit: "Commit", or its step "Commit 1/2" of Commit & Push.
fn is_commit_label(l: &str) -> bool {
    l == "Commit" || l.strip_prefix("Commit ").is_some_and(|r| r.contains('/') && r.chars().all(|c| c.is_ascii_digit() || c == '/'))
}

/// Commit & Push: the commit (message on stdin), then a push to the upstream, or to `remote`
/// setting the upstream when there is none yet.
fn commit_push_steps(msg: String, upstream: bool, remote: &str) -> Vec<Step> {
    let push: Vec<String> = if upstream { vec!["push".into()] } else { vec!["push".into(), "-u".into(), remote.into(), "HEAD".into()] };
    vec![("Commit".into(), vec!["commit".into(), "-F".into(), "-".into()], Some(msg)), ("Push".into(), push, None)]
}

/// Staging every change, before the commit when nothing was staged by hand.
fn stage_all_step() -> Step {
    ("Stage".into(), vec!["add".into(), "-A".into()], None)
}

/// The web page of commit `sha` on the host of a remote URL (https, ssh:// or scp-style
/// "git@host:owner/repo.git"): GitHub, Gitea and the like, GitLab, Bitbucket, Azure DevOps.
/// None for local paths and URLs with no host and repository path. Credentials and ssh ports
/// are left out.
fn web_commit_url(remote: &str, sha: &str) -> Option<String> {
    let u = remote.trim();
    if sha.is_empty() || !sha.bytes().all(|b| b.is_ascii_hexdigit()) || u.contains('\\') || u.chars().any(char::is_whitespace) {
        return None;
    }
    let (scheme, rest, keep_port) = if let Some(r) = u.strip_prefix("https://") {
        ("https", r.to_string(), true)
    } else if let Some(r) = u.strip_prefix("http://") {
        ("http", r.to_string(), true)
    } else if let Some(r) = u.strip_prefix("ssh://").or_else(|| u.strip_prefix("git://")) {
        ("https", r.to_string(), false)
    } else if u.contains("://") {
        return None;
    } else {
        // scp-style; "C:/repos/x" is a local path (a one-letter "host").
        let (host, path) = u.split_once(':')?;
        if host.len() <= 1 || host.contains('/') {
            return None;
        }
        ("https", format!("{host}/{path}"), false)
    };
    let (auth, path) = rest.split_once('/')?;
    let mut host = auth.rsplit('@').next().unwrap_or(auth).to_string();
    if !keep_port {
        if let Some((h, _)) = host.split_once(':') {
            host = h.to_string();
        }
    }
    let path = path.trim_matches('/');
    let mut path = path.strip_suffix(".git").unwrap_or(path).trim_end_matches('/').to_string();
    if host.is_empty() || path.is_empty() || host.starts_with(':') {
        return None;
    }
    if host.eq_ignore_ascii_case("ssh.dev.azure.com") {
        // "v3/org/project/repo" over ssh is "org/project/_git/repo" on the web.
        let parts: Vec<&str> = path.split('/').collect();
        let [_, org, project, repo] = parts.as_slice() else { return None };
        host = "dev.azure.com".into();
        path = format!("{org}/{project}/_git/{repo}");
    }
    let lower = host.to_ascii_lowercase();
    let page = if lower.contains("gitlab") {
        "-/commit"
    } else if lower.contains("bitbucket") {
        "commits"
    } else {
        "commit"
    };
    Some(format!("{scheme}://{host}/{path}/{page}/{sha}"))
}

// ------------------------------------------------------------------ merge commits: parent picker

/// `git revert` / `git cherry-pick` of a merge commit against parent `n` (1-based, `-m n`).
fn mainline_args(op: &str, n: usize, sha: &str) -> Vec<String> {
    let mut a = vec![op.to_string()];
    if op == "revert" {
        a.push("--no-edit".into());
    }
    a.extend(["-m".to_string(), n.max(1).to_string(), sha.to_string()]);
    a
}

/// How a merge commit's parent is shown in the picker: number, short SHA, the branches pointing
/// at it and its subject.
fn parent_label(n: usize, sha: &str, refs: &[String], subject: &str) -> String {
    let mut s = format!("{n}. {}", short(sha));
    if !refs.is_empty() {
        s.push_str(&format!("  [{}]", refs.join(", ")));
    }
    if !subject.is_empty() {
        s.push_str(&format!("  {subject}"));
    }
    s
}

// ------------------------------------------------------------------ rewrite unpushed commits

/// One git command of a multi-step run: (label, arguments, stdin).
type Step = (String, Vec<String>, Option<String>);

/// A commit offered for rewriting: not on any remote yet.
#[derive(Clone, Debug, PartialEq)]
struct PlanCommit {
    sha: String,
    parents: Vec<String>,
    author: String,
    time: i64,
    /// The whole message (subject, blank line, body).
    msg: String,
}

impl PlanCommit {
    fn subject(&self) -> &str {
        self.msg.lines().next().unwrap_or("")
    }
}

/// `git log` format the plan reads: one record per commit, ended by \x1e.
const PLAN_LOG_FORMAT: &str = "--format=%H%x1f%P%x1f%an%x1f%at%x1f%B%x1e";
/// At most this many unpushed commits are offered.
const PLAN_MAX: usize = 30;

fn parse_plan_log(out: &str) -> Vec<PlanCommit> {
    out.split('\x1e')
        .filter_map(|rec| {
            let rec = rec.trim_start_matches(['\r', '\n']);
            let f: Vec<&str> = rec.splitn(5, '\x1f').collect();
            (f.len() == 5 && is_oid(f[0])).then(|| PlanCommit {
                sha: f[0].to_string(),
                parents: f[1].split_whitespace().map(str::to_string).collect(),
                author: f[2].to_string(),
                time: f[3].trim().parse().unwrap_or(0),
                msg: f[4].replace("\r\n", "\n").trim_end().to_string(),
            })
        })
        .collect()
}

/// From `git log HEAD --not --remotes` (newest first): the commit to rebuild on and the commits
/// to rewrite, oldest first. A root commit cannot be rewritten this way: it becomes the base.
fn plan_from_log(mut commits: Vec<PlanCommit>) -> Result<(String, Vec<PlanCommit>), String> {
    if commits.is_empty() {
        return Err(crate::i18n::t("Không có commit nào chưa push để sắp xếp lại.").to_string());
    }
    if commits.iter().any(|c| c.parents.len() > 1) {
        return Err(crate::i18n::t("Trong các commit chưa push có merge commit: sắp xếp lại sẽ làm phẳng lần merge đó. Hãy dùng git rebase trong Terminal.").to_string());
    }
    commits.truncate(PLAN_MAX);
    let base = match commits.last().and_then(|c| c.parents.first()).cloned() {
        Some(b) => b,
        None => {
            let root = commits.pop().map(|c| c.sha).unwrap_or_default();
            if commits.is_empty() {
                return Err(crate::i18n::t("Chỉ có commit gốc của repository: không có gì để sắp xếp lại.").to_string());
            }
            root
        }
    };
    commits.reverse();
    Ok((base, commits))
}

/// What happens to a commit of the plan.
#[derive(Clone, Copy, Debug, PartialEq)]
enum PlanAct {
    Pick,
    Reword,
    /// Into the commit kept before it, both messages kept.
    Squash,
    /// Into the commit kept before it, its own message dropped.
    Fixup,
    Drop,
}

impl PlanAct {
    fn word(self) -> &'static str {
        match self {
            PlanAct::Pick => "pick",
            PlanAct::Reword => "reword",
            PlanAct::Squash => "squash",
            PlanAct::Fixup => "fixup",
            PlanAct::Drop => "drop",
        }
    }
}

#[derive(Clone, Debug)]
struct PlanItem {
    c: PlanCommit,
    act: PlanAct,
    /// The new message, for Reword.
    msg: String,
}

/// The history-rewrite plan for the unpushed commits of `branch`, shown and confirmed before
/// anything runs.
struct RewritePlan {
    branch: String,
    /// The branch tip before the rewrite (to go back to).
    orig: String,
    base: String,
    items: Vec<PlanItem>,
    /// The commits' SHAs in their original order, oldest first.
    order: Vec<String>,
    req: Option<Pending>,
    error: Option<String>,
}

impl RewritePlan {
    fn reset(&mut self) {
        let order = self.order.clone();
        self.items.sort_by_key(|i| order.iter().position(|s| *s == i.c.sha));
        for it in &mut self.items {
            it.act = PlanAct::Pick;
            it.msg = it.c.msg.clone();
        }
    }
}

/// The git commands carrying out a plan: build the kept commits again on `base` in a detached
/// HEAD (cherry-pick, amend for reword / squash / fixup), then point `branch` at the result.
/// The branch itself does not move until the very last step, so stopping half way loses nothing.
fn plan_steps(branch: &str, base: &str, items: &[PlanItem], order: &[String]) -> Result<Vec<Step>, String> {
    let label = crate::i18n::t("Viết lại lịch sử").to_string();
    let s = |args: &[&str], input: Option<String>| -> Step { (label.clone(), args.iter().map(|a| a.to_string()).collect(), input) };
    if items.iter().all(|i| i.act == PlanAct::Drop) {
        return Err(crate::i18n::t("Phải giữ lại ít nhất một commit.").to_string());
    }
    let unchanged = items.iter().all(|i| i.act == PlanAct::Pick || (i.act == PlanAct::Reword && i.msg.trim() == i.c.msg.trim()));
    let original_order = items.iter().map(|i| &i.c.sha).eq(order.iter());
    if unchanged && original_order {
        return Err(crate::i18n::t("Kế hoạch chưa thay đổi gì.").to_string());
    }
    let mut out = vec![s(&["checkout", "--detach", base], None)];
    // The message of the commit being built, for squash.
    let mut cur: Option<String> = None;
    for it in items {
        let sha = it.c.sha.as_str();
        match it.act {
            PlanAct::Drop => {}
            PlanAct::Pick => {
                out.push(s(&["cherry-pick", "--allow-empty", sha], None));
                cur = Some(it.c.msg.clone());
            }
            PlanAct::Reword => {
                let m = it.msg.trim().to_string();
                if m.is_empty() {
                    return Err(crate::i18n::tf(format!("Message mới của {} đang trống.", short(sha))));
                }
                out.push(s(&["cherry-pick", "--allow-empty", sha], None));
                out.push(s(&["commit", "--amend", "--allow-empty", "-F", "-"], Some(m.clone())));
                cur = Some(m);
            }
            PlanAct::Squash | PlanAct::Fixup => {
                let Some(prev) = cur.as_ref() else {
                    return Err(crate::i18n::tf(format!("{} không có commit nào phía trên để gộp vào.", short(sha))));
                };
                out.push(s(&["cherry-pick", "-n", sha], None));
                if it.act == PlanAct::Squash {
                    let m = format!("{}\n\n{}", prev.trim_end(), it.c.msg.trim_end());
                    out.push(s(&["commit", "--amend", "--allow-empty", "-F", "-"], Some(m.clone())));
                    cur = Some(m);
                } else {
                    out.push(s(&["commit", "--amend", "--allow-empty", "--no-edit"], None));
                }
            }
        }
    }
    out.push(s(&["checkout", "-B", branch], None));
    Ok(out)
}

/// The plan as git's own todo list, for the confirmation.
fn plan_summary(items: &[PlanItem]) -> String {
    items
        .iter()
        .map(|it| {
            let subj = if it.act == PlanAct::Reword { it.msg.lines().next().unwrap_or("").to_string() } else { it.c.subject().to_string() };
            format!("{:<7} {}  {}", it.act.word(), short(&it.c.sha), subj)
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// A rewrite that stopped half way (a conflict, an empty commit, a hook): where it came from,
/// the step that failed and the steps after it.
struct Stuck {
    branch: String,
    orig: String,
    failed: Step,
    rest: Vec<Step>,
    /// HEAD when it stopped.
    head: String,
    /// The failed pick had begun (conflicts, or git remembers it as under way), rather than being
    /// refused before it changed anything.
    started: bool,
    /// A cancel threw its half-done step away and then could not check the branch out: only the
    /// way back is left, as going on would lose that step's changes.
    undone: bool,
    expect: Option<(String, usize)>,
}

/// What a rewrite must have built before its branch moves: the commit it starts on, and how
/// many commits stand on it (one per `cherry-pick` that commits).
fn rewrite_expect(steps: &[Step]) -> Option<(String, usize)> {
    let base = steps.first().filter(|s| s.1.len() == 3 && s.1[0] == "checkout" && s.1[1] == "--detach")?.1[2].clone();
    Some((base, steps.iter().filter(|s| s.1[0] == "cherry-pick" && s.1[1] != "-n").count()))
}

/// How a stopped rewrite goes on.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Resume {
    /// The pick stopped on conflicts, now resolved: committed.
    Continue,
    /// The pick has nothing left to change: committed empty.
    Empty,
    /// The failed step is done: on with the ones after it.
    Next,
    /// It changed nothing: run it again.
    Retry,
}

/// `picking`: CHERRY_PICK_HEAD is the failed step's commit; `clean`: no tracked file differs
/// from HEAD; `started`: see `Stuck`; `moved`: HEAD is one commit further since.
fn resume_how(failed: &[String], picking: bool, clean: bool, started: bool, moved: bool) -> Resume {
    if failed.first().map(String::as_str) != Some("cherry-pick") {
        return Resume::Retry;
    }
    if failed.iter().any(|a| a == "-n") {
        // It leaves no CHERRY_PICK_HEAD; resolved, its changes wait in the index for the amend.
        return if started { Resume::Next } else { Resume::Retry };
    }
    match (picking, started && moved) {
        (true, _) if clean => Resume::Empty,
        (true, _) => Resume::Continue,
        // Continued by hand in a terminal. A commit made after a pick that never began is
        // another one: the pick still has to run.
        (false, true) => Resume::Next,
        (false, false) => Resume::Retry,
    }
}

/// The arguments to run instead of the failed step's own, if any.
fn resume_args(how: Resume) -> Option<Vec<String>> {
    matches!(how, Resume::Continue | Resume::Empty).then(|| keep_message_args("CHERRY_PICK_HEAD"))
}

/// Commits what is staged with the author and the whole message of `rev`. The `--continue` of a
/// cherry-pick or rebase cleans the message as if it came from an editor: lines starting with
/// "#" are lost.
fn keep_message_args(rev: &str) -> Vec<String> {
    ["commit", "--allow-empty", "--allow-empty-message", "--cleanup=whitespace", "-C", rev].iter().map(|s| s.to_string()).collect()
}

/// Whether `--continue` would drop lines of the message `orig`, and `merge_msg` (git's
/// MERGE_MSG) is that message with nothing but comments added after it (the list of conflicts):
/// a line added by `-x` or `-s` is not to be lost either.
fn message_at_risk(merge_msg: &str, orig: &str) -> bool {
    orig.lines().any(|l| l.starts_with('#')) && merge_msg.trim().strip_prefix(orig.trim()).is_some_and(|rest| rest.is_empty() || rest.starts_with(['\n', '\r']) && rest.lines().all(|l| l.trim().is_empty() || l.starts_with('#')))
}

/// Enter pressed now, not held down since before (key repeat).
fn enter_pressed(events: &[egui::Event]) -> bool {
    events.iter().any(|e| matches!(e, egui::Event::Key { key: egui::Key::Enter, pressed: true, repeat: false, .. }))
}

// ------------------------------------------------------------------ commit message helpers

/// Conventional Commits types: (type, what it is for).
fn cc_types() -> [(&'static str, &'static str); 11] {
    [
        ("feat", crate::i18n::t("Tính năng mới")),
        ("fix", crate::i18n::t("Sửa lỗi")),
        ("docs", crate::i18n::t("Tài liệu")),
        ("style", crate::i18n::t("Định dạng, không đổi logic")),
        ("refactor", crate::i18n::t("Tái cấu trúc, không đổi hành vi")),
        ("perf", crate::i18n::t("Hiệu năng")),
        ("test", crate::i18n::t("Kiểm thử")),
        ("build", crate::i18n::t("Build, thư viện phụ thuộc")),
        ("ci", "CI"),
        ("chore", crate::i18n::t("Việc vặt, không đổi mã chạy")),
        ("revert", crate::i18n::t("Hoàn tác commit trước")),
    ]
}

/// A Conventional Commits header: `type(scope)!: description`.
#[derive(Debug, PartialEq, Default, Clone)]
struct CcHeader {
    ty: String,
    scope: String,
    breaking: bool,
    desc: String,
}

fn parse_cc(summary: &str) -> Option<CcHeader> {
    let (head, desc) = summary.split_once(':')?;
    let (head, breaking) = match head.strip_suffix('!') {
        Some(h) => (h, true),
        None => (head, false),
    };
    let (ty, scope) = match head.split_once('(') {
        Some((t, rest)) => (t, rest.strip_suffix(')')?),
        None => (head, ""),
    };
    let ok = |s: &str| s.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '/'));
    (!ty.is_empty() && ty.chars().all(|c| c.is_ascii_alphabetic()) && ok(scope) && !scope.contains(' ')).then(|| CcHeader { ty: ty.to_string(), scope: scope.to_string(), breaking, desc: desc.trim_start().to_string() })
}

/// The summary with its Conventional Commits prefix set to `ty(scope)!`: an existing prefix is
/// replaced, otherwise the prefix goes in front.
fn cc_apply(summary: &str, ty: &str, scope: &str, breaking: bool) -> String {
    let desc = parse_cc(summary).map(|h| h.desc).unwrap_or_else(|| summary.trim_start().to_string());
    let scope = scope.trim();
    let mut s = ty.to_string();
    if !scope.is_empty() {
        s.push_str(&format!("({scope})"));
    }
    if breaking {
        s.push('!');
    }
    format!("{s}: {desc}")
}

/// Hints for a message that follows Conventional Commits (empty when it looks right).
fn cc_hints(summary: &str, description: &str) -> Vec<&'static str> {
    let mut out = Vec::new();
    let Some(h) = parse_cc(summary.trim()) else {
        if !summary.trim().is_empty() {
            out.push(crate::i18n::t("Thiếu tiền tố type: (ví dụ feat: hoặc fix(api):)"));
        }
        return out;
    };
    if !cc_types().iter().any(|(t, _)| *t == h.ty) {
        out.push(crate::i18n::t("Type lạ: thường dùng feat, fix, docs, refactor, perf, test, build, ci, chore, revert"));
    }
    if h.desc.trim().is_empty() {
        out.push(crate::i18n::t("Thiếu mô tả sau dấu hai chấm"));
    }
    if h.desc.trim_end().ends_with('.') {
        out.push(crate::i18n::t("Không cần dấu chấm cuối dòng tóm tắt"));
    }
    if h.breaking && !description.contains("BREAKING CHANGE") {
        out.push(crate::i18n::t("Có ! (thay đổi phá vỡ): nên giải thích trong mô tả bằng dòng BREAKING CHANGE:"));
    }
    out
}

/// The longest line of a text, in characters (commit bodies wrap at 72).
fn longest_line(text: &str) -> usize {
    text.lines().map(|l| l.chars().count()).max().unwrap_or(0)
}

/// A template as (summary, description): `#` comment lines are left out (as git does with
/// `commit.template`), the first remaining line is the summary.
fn split_template(t: &str) -> (String, String) {
    let lines: Vec<&str> = t.lines().filter(|l| !l.starts_with('#')).collect();
    let summary = lines.first().map(|s| s.trim_end().to_string()).unwrap_or_default();
    let rest = lines.get(1..).unwrap_or(&[]).join("\n");
    (summary, rest.trim_matches(['\n', '\r']).trim_end().to_string())
}

/// Commit templates and helper settings, kept in native-git.json.
#[derive(Default)]
struct CommitPrefs {
    templates: Vec<String>,
    conventional: bool,
    /// The diff pane's context lines and whitespace switch (see `Repo::diff_ctx`).
    diff_ctx: u32,
    diff_ws: bool,
    /// See `Repo::one_branch`.
    one_branch: bool,
    dirty: bool,
}

/// A template action waiting for confirmation.
enum TplAsk {
    /// Replace the message being written with this template.
    Use(String),
    Delete(usize),
}

// ------------------------------------------------------------------ .gitignore quick add

/// The `.gitignore` lines offered for an untracked path: the file itself, every file with its
/// extension, and each folder it is in (outermost last). Paths are anchored at the root.
fn ignore_candidates(path: &str) -> Vec<String> {
    let raw = path.replace('\\', "/");
    // An untracked folder shows as "dir/": it is offered as a folder pattern.
    let dir_entry = raw.ends_with('/');
    let path = raw.trim_matches('/');
    if path.is_empty() {
        return Vec::new();
    }
    let mut out = Vec::new();
    out.push(if dir_entry { format!("/{path}/") } else { format!("/{path}") });
    let name = path.rsplit('/').next().unwrap_or(path);
    if !dir_entry {
        if let Some((stem, ext)) = name.rsplit_once('.') {
            if !stem.is_empty() && !ext.is_empty() && !ext.contains(' ') {
                out.push(format!("*.{ext}"));
            }
        }
    }
    let parts: Vec<&str> = path.split('/').collect();
    for k in (1..parts.len()).rev() {
        out.push(format!("/{}/", parts[..k].join("/")));
    }
    out.dedup();
    out
}

/// `.gitignore` text with `pattern` added on its own line (keeping the file's line ending);
/// None when the exact line is there already.
fn append_ignore(text: &str, pattern: &str) -> Option<String> {
    if text.lines().any(|l| l.trim() == pattern) {
        return None;
    }
    let nl = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let mut out = text.to_string();
    if !out.is_empty() && !out.ends_with('\n') {
        out.push_str(nl);
    }
    out.push_str(pattern);
    out.push_str(nl);
    Some(out)
}

/// How a `.gitignore` file's bytes are text, so an edit writes them back the same way.
#[derive(Clone, Copy, Debug, PartialEq)]
enum IgnoreEnc {
    Utf8 { bom: bool },
    Utf16 { le: bool },
    /// Not UTF-8 (an ANSI code page): each byte is kept as it is.
    Bytes,
}

/// The text of a `.gitignore` file and its encoding. Bytes that are not UTF-8 map one to one onto
/// chars U+0000..U+00FF, so they come back unchanged; a UTF-16 file must be valid UTF-16.
fn decode_ignore(raw: &[u8]) -> Option<(String, IgnoreEnc)> {
    let utf16 = |le: bool, b: &[u8]| -> Option<String> {
        if b.len() % 2 != 0 {
            return None;
        }
        let units: Vec<u16> = b.chunks_exact(2).map(|c| if le { u16::from_le_bytes([c[0], c[1]]) } else { u16::from_be_bytes([c[0], c[1]]) }).collect();
        String::from_utf16(&units).ok()
    };
    if let Some(rest) = raw.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
        return std::str::from_utf8(rest).ok().map(|s| (s.to_string(), IgnoreEnc::Utf8 { bom: true }));
    }
    if let Some(rest) = raw.strip_prefix(&[0xFF, 0xFE]) {
        return utf16(true, rest).map(|s| (s, IgnoreEnc::Utf16 { le: true }));
    }
    if let Some(rest) = raw.strip_prefix(&[0xFE, 0xFF]) {
        return utf16(false, rest).map(|s| (s, IgnoreEnc::Utf16 { le: false }));
    }
    match std::str::from_utf8(raw) {
        Ok(s) => Some((s.to_string(), IgnoreEnc::Utf8 { bom: false })),
        Err(_) => Some((raw.iter().map(|&b| b as char).collect(), IgnoreEnc::Bytes)),
    }
}

/// `text` as bytes in `enc`; None when a char cannot be written that way.
fn encode_ignore(text: &str, enc: IgnoreEnc) -> Option<Vec<u8>> {
    Some(match enc {
        IgnoreEnc::Utf8 { bom } => [if bom { &[0xEF, 0xBB, 0xBF][..] } else { &[][..] }, text.as_bytes()].concat(),
        IgnoreEnc::Utf16 { le: true } => [0xFF, 0xFE].into_iter().chain(text.encode_utf16().flat_map(u16::to_le_bytes)).collect(),
        IgnoreEnc::Utf16 { le: false } => [0xFE, 0xFF].into_iter().chain(text.encode_utf16().flat_map(u16::to_be_bytes)).collect(),
        IgnoreEnc::Bytes => text.chars().map(|c| u8::try_from(c as u32).ok()).collect::<Option<Vec<u8>>>()?,
    })
}

/// A `.gitignore` file's bytes with `pattern` added on its own line, keeping the file's encoding
/// (BOM included) and line endings. Ok(None) when the line is there already; Err when the file
/// cannot be kept as it is (broken UTF-16, or a non-ASCII pattern for a file that is not UTF-8).
fn append_ignore_bytes(raw: &[u8], pattern: &str) -> Result<Option<Vec<u8>>, ()> {
    let (text, enc) = decode_ignore(raw).ok_or(())?;
    if enc == IgnoreEnc::Bytes && !pattern.is_ascii() {
        return Err(());
    }
    match append_ignore(&text, pattern) {
        None => Ok(None),
        Some(out) => encode_ignore(&out, enc).map(Some).ok_or(()),
    }
}

// ------------------------------------------------------------------ worktrees and submodules

#[derive(Clone, Debug, PartialEq)]
struct Worktree {
    path: PathBuf,
    branch: Option<String>,
    sha: String,
    main: bool,
    locked: bool,
    /// The folder is gone (`git worktree prune` would drop it).
    missing: bool,
}

/// A `HEAD` file: the branch ("ref: refs/heads/x") or the detached SHA.
fn parse_head_file(text: &str) -> (Option<String>, String) {
    let t = text.trim();
    match t.strip_prefix("ref:") {
        Some(r) => (Some(r.trim().trim_start_matches("refs/heads/").to_string()), String::new()),
        None => (None, t.to_string()),
    }
}

/// The repository's worktrees, read from the git directory (no git run): the main one, then
/// each linked one in `<common>/worktrees/*`. `git_dir` may itself be a linked worktree's.
fn list_worktrees(git_dir: &std::path::Path) -> Vec<Worktree> {
    let read = |p: PathBuf| std::fs::read_to_string(p).ok();
    let common = match read(git_dir.join("commondir")) {
        Some(c) => {
            let c = PathBuf::from(c.trim());
            lexical(&if c.is_absolute() { c } else { git_dir.join(c) })
        }
        None => git_dir.to_path_buf(),
    };
    let mut out = Vec::new();
    if common.file_name().is_some_and(|n| n == ".git") {
        if let Some(main) = common.parent() {
            let (branch, sha) = parse_head_file(&read(common.join("HEAD")).unwrap_or_default());
            out.push(Worktree { path: main.to_path_buf(), branch, sha, main: true, locked: false, missing: !main.exists() });
        }
    }
    let mut linked: Vec<Worktree> = std::fs::read_dir(common.join("worktrees"))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let d = e.path();
            let gitdir = read(d.join("gitdir"))?;
            let dot = PathBuf::from(gitdir.trim());
            let dot = lexical(&if dot.is_absolute() { dot } else { d.join(dot) });
            let path = dot.parent()?.to_path_buf();
            let (branch, sha) = parse_head_file(&read(d.join("HEAD")).unwrap_or_default());
            Some(Worktree { missing: !path.exists(), path, branch, sha, main: false, locked: d.join("locked").exists() })
        })
        .collect();
    linked.sort_by(|a, b| a.path.cmp(&b.path));
    out.extend(linked);
    out
}

/// A path with its "." and ".." parts worked out on paper (no file system access, so no
/// \\?\ prefix as `canonicalize` would add on Windows).
fn lexical(p: &std::path::Path) -> PathBuf {
    use std::path::Component;
    let mut out = PathBuf::new();
    for c in p.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => {
                if !out.pop() {
                    out.push("..");
                }
            }
            c => out.push(c),
        }
    }
    out
}

/// Two folder paths name the same place (case and slashes aside, as on Windows).
fn same_dir(a: &std::path::Path, b: &str) -> bool {
    let n = |s: &str| s.replace('\\', "/").trim_end_matches('/').to_lowercase();
    n(&a.to_string_lossy()) == n(b)
}

#[derive(Clone, Debug, PartialEq, Default)]
struct Submodule {
    name: String,
    path: String,
    url: String,
    branch: Option<String>,
    /// The commit the superproject records (`git ls-files -s`), once read.
    sha: Option<String>,
    /// Checked out (has its own `.git`); looked up when the list is read, not every frame.
    ready: bool,
}

/// `.gitmodules`: `[submodule "name"]` sections with path / url / branch.
fn parse_gitmodules(text: &str) -> Vec<Submodule> {
    let mut out: Vec<Submodule> = Vec::new();
    for line in text.trim_start_matches('\u{feff}').lines() {
        let l = line.trim();
        if l.starts_with('#') || l.starts_with(';') || l.is_empty() {
            continue;
        }
        if let Some(h) = l.strip_prefix('[').and_then(|h| h.strip_suffix(']')) {
            let name = h.trim().strip_prefix("submodule").map(|n| n.trim().trim_matches('"').to_string());
            if let Some(name) = name {
                out.push(Submodule { name, ..Default::default() });
            }
            continue;
        }
        let (Some(s), Some((k, v))) = (out.last_mut(), l.split_once('=')) else { continue };
        let v = v.trim().trim_matches('"').to_string();
        match k.trim().to_ascii_lowercase().as_str() {
            "path" => s.path = v.replace('\\', "/"),
            "url" => s.url = v,
            "branch" => s.branch = Some(v),
            _ => {}
        }
    }
    // .gitmodules comes with the repository, so its paths are not trusted: only plain relative
    // paths inside the repository are kept. An absolute / UNC path ("//host/share") would make
    // Windows contact that server when the folder is looked at; ".." would leave the repository.
    out.retain(|s| safe_rel_path(&s.path));
    out
}

/// A plain relative path inside the repository ("/"-separated): not empty, not rooted, no
/// drive or stream ":", no ".." (or empty) parts.
fn safe_rel_path(p: &str) -> bool {
    !p.is_empty() && !p.starts_with(['/', '\\']) && !p.contains([':', '\\', '\0']) && p.trim_end_matches('/').split('/').all(|c| !c.is_empty() && c != "..")
}

/// `git ls-files -s -z`: the gitlinks (mode 160000) as path → recorded commit.
fn parse_gitlinks(out: &str) -> std::collections::HashMap<String, String> {
    out.split('\0')
        .filter_map(|e| {
            let (meta, path) = e.trim_start_matches(['\r', '\n']).split_once('\t')?;
            let mut m = meta.split_whitespace();
            (m.next()? == "160000").then_some(())?;
            Some((path.to_string(), m.next()?.to_string()))
        })
        .collect()
}

/// One file of `git diff --name-status -z` (and its `--numstat -z` counts).
#[derive(Clone, Debug, PartialEq, Default)]
struct CmpFile {
    st: String,
    path: String,
    orig: Option<String>,
    add: u64,
    del: u64,
    binary: bool,
}

/// `git diff --name-status -z`: "M\0path\0", renames and copies "R100\0old\0new\0".
fn parse_name_status_z(out: &str) -> Vec<CmpFile> {
    let t: Vec<&str> = out.split('\0').collect();
    let mut files = Vec::new();
    let mut i = 0;
    while i < t.len() {
        let code = t[i].trim();
        let Some(c) = code.chars().next() else {
            i += 1;
            continue;
        };
        let st = c.to_string();
        if (c == 'R' || c == 'C') && i + 2 < t.len() {
            files.push(CmpFile { st, orig: Some(t[i + 1].to_string()), path: t[i + 2].to_string(), ..Default::default() });
            i += 3;
        } else if i + 1 < t.len() && !t[i + 1].is_empty() {
            files.push(CmpFile { st, path: t[i + 1].to_string(), ..Default::default() });
            i += 2;
        } else {
            break;
        }
    }
    files
}

/// `git diff --numstat -z`: "add\tdel\tpath\0", renames "add\tdel\t\0old\0new\0", binary files
/// "-\t-\tpath". Counts by (new) path.
fn parse_numstat_z(out: &str) -> std::collections::HashMap<String, (u64, u64, bool)> {
    let mut stats = std::collections::HashMap::new();
    let t: Vec<&str> = out.split('\0').collect();
    let mut i = 0;
    while i < t.len() {
        let mut p = t[i].trim_start_matches(['\n', '\r']).splitn(3, '\t');
        let (Some(a), Some(d), Some(path)) = (p.next(), p.next(), p.next()) else {
            i += 1;
            continue;
        };
        let bin = a == "-";
        let (a, d) = (a.parse().unwrap_or(0), d.parse().unwrap_or(0));
        if path.is_empty() && i + 2 < t.len() {
            stats.insert(t[i + 2].to_string(), (a, d, bin));
            i += 3;
        } else {
            stats.insert(path.to_string(), (a, d, bin));
            i += 1;
        }
    }
    stats
}

/// A commit of a comparison: on the left side only (`<`, in A not in B) or the right (`>`).
#[derive(Clone, Debug, PartialEq)]
struct CmpCommit {
    left: bool,
    sha: String,
    author: String,
    time: i64,
    subject: String,
}

/// The `git log --left-right` format the comparison reads.
const CMP_LOG_FORMAT: &str = "--format=%m%H%x1f%an%x1f%at%x1f%s";

fn parse_cmp_log(out: &str) -> Vec<CmpCommit> {
    out.lines()
        .filter_map(|l| {
            let l = l.trim_end_matches('\r');
            let mut ch = l.chars();
            let side = ch.next()?;
            let f: Vec<&str> = ch.as_str().splitn(4, '\x1f').collect();
            (f.len() == 4 && is_oid(f[0])).then(|| CmpCommit { left: side == '<', sha: f[0].to_string(), author: f[1].to_string(), time: f[2].trim().parse().unwrap_or(0), subject: f[3].to_string() })
        })
        .collect()
}

/// The revisions `git diff` compares: A and B directly (`a b`), or B since it left A
/// (`a...b`, from their merge base). An empty B is the working tree.
fn cmp_spec(a: &str, b: &str, three_dot: bool) -> Vec<String> {
    match (b.is_empty(), three_dot) {
        (true, false) => vec![a.to_string()],
        (true, true) => vec!["--merge-base".to_string(), a.to_string()],
        (false, false) => vec![a.to_string(), b.to_string()],
        (false, true) => vec![format!("{a}...{b}")],
    }
}

/// A revision typed or picked for a comparison: not empty-looking garbage and never something
/// git would read as an option.
fn rev_ok(r: &str) -> bool {
    let r = r.trim();
    !r.is_empty() && !r.starts_with('-') && !r.chars().any(char::is_whitespace)
}

/// The folder a clone of `url` goes into: its last part without ".git", as git names it. Also
/// for a local path ("D:\repos\app") and scp-style URLs ("git@host:team/app.git"); None when
/// nothing usable is left ("", ".", "..", "-x" that git would read as an option).
fn clone_name(url: &str) -> Option<String> {
    let last = url.trim().trim_end_matches(['/', '\\']).rsplit(['/', '\\', ':']).next()?;
    let name = last.strip_suffix(".git").unwrap_or(last).trim();
    let bad = name.is_empty() || name == "." || name == ".." || name.starts_with('-') || name.contains(['<', '>', '"', '|', '?', '*']);
    (!bad).then(|| name.to_string())
}

/// The confirmation shown before pushing `branch`: where it goes and how many commits go with it.
fn push_confirm_text(branch: &str, upstream: Option<&str>, ahead: u64, remote: &str) -> String {
    match upstream {
        Some(up) if ahead > 0 => crate::i18n::tf(format!("Push {} của {branch} lên {up}?", count_word(ahead as usize, "commit"))),
        Some(up) => crate::i18n::tf(format!("Push {branch} lên {up}? Theo lần fetch cuối, không có commit mới để gửi.")),
        None => crate::i18n::tf(format!("Push {branch} lên {remote} và đặt upstream? Branch sẽ xuất hiện trên remote cho mọi người.")),
    }
}

/// What HEAD is like, for the actions that need a commit, a branch, an upstream or a remote.
#[derive(Clone, Copy, Debug, Default)]
struct HeadState {
    /// A new repository: HEAD names a branch with no commit yet (`branch.oid (initial)`).
    unborn: bool,
    /// HEAD is a commit, not a branch.
    detached: bool,
    /// The branch tracks a remote branch (`# branch.upstream` in the status).
    upstream: bool,
    /// At least one remote is configured.
    remote: bool,
}

/// Actions that cannot run in every HEAD state.
#[derive(Clone, Copy, Debug, PartialEq)]
enum HeadOp {
    Push,
    Pull,
    Stash,
    /// A new branch or tag at HEAD.
    NewRef,
    /// Its box is greyed out by the page itself; the tests cover the reason.
    #[cfg_attr(not(test), allow(dead_code))]
    Amend,
    /// Compare / review against HEAD.
    Compare,
}

/// Why `op` cannot run now, if it cannot: said on hover over the greyed-out control (and in a
/// toast for a shortcut) instead of letting git fail with "not a valid object name 'HEAD'".
fn head_blocker(op: HeadOp, s: HeadState) -> Option<&'static str> {
    let unborn = crate::i18n::t("Chưa có commit nào: tạo commit đầu tiên trước.");
    match op {
        HeadOp::Pull if s.detached => Some(crate::i18n::t("Đang ở detached HEAD: checkout một branch trước.")),
        HeadOp::Pull if !s.upstream => Some(crate::i18n::t("Branch chưa có upstream: đặt upstream hoặc push trước.")),
        HeadOp::Pull => None,
        _ if s.unborn => Some(unborn),
        HeadOp::Push if s.detached => Some(crate::i18n::t("Đang ở detached HEAD: checkout một branch trước.")),
        HeadOp::Push if !s.remote => Some(crate::i18n::t("Chưa có remote nào: thêm remote trước (Thêm → Thêm remote…).")),
        _ => None,
    }
}

/// The warning before leaving a detached HEAD whose `n` newest commits are on no branch, tag or
/// remote: after a checkout they can only be found again through the reflog.
fn orphan_warning(n: usize, sha: &str) -> Option<String> {
    (n > 0).then(|| crate::i18n::tf(format!("HEAD đang tách rời ({}) và có {} không thuộc branch, tag hay remote nào. Rời khỏi đây thì chỉ còn tìm lại được qua reflog: tạo branch trước nếu muốn giữ. Vẫn checkout?", short(sha), count_word(n, "commit"))))
}

/// `git rev-list --count` of the commits reachable from HEAD only.
const ORPHAN_ARGS: [&str; 7] = ["rev-list", "--count", "HEAD", "--not", "--branches", "--tags", "--remotes"];

/// Unstaging one file: `restore --staged` needs a HEAD to restore from, so a repository with no
/// commit yet takes the file out of the index with `reset` (which treats HEAD as empty there).
fn unstage_args(path: &str, unborn: bool) -> Vec<String> {
    if unborn {
        vec!["reset".into(), "-q".into(), "--".into(), path.into()]
    } else {
        vec!["restore".into(), "--staged".into(), "--".into(), path.into()]
    }
}

/// `path` as a pathspec that matches that one file: `[id].tsx` is also a pattern, so
/// `git clean -- "[x].t"` would delete `x.t` as well.
fn lit(path: &str) -> String {
    format!(":(literal){path}")
}

/// Unstages one file; a staged rename has two sides in the index, both put back.
fn unstage_file(path: &str, orig: Option<&str>, unborn: bool) -> Vec<String> {
    let mut a = unstage_args(&lit(path), unborn);
    a.extend(orig.map(lit));
    a
}

/// Whether `git restore` only drops the edits of this unstaged entry. For a file added with
/// `git add -N` (A, or R / C when git sees a rename) the index holds nothing: restoring it would
/// empty the only copy.
fn can_drop(f: &Value) -> bool {
    let on = |k: &str| f[k].as_bool().unwrap_or(false);
    !on("untracked") && !on("conflict") && !matches!(f["st"].as_str(), Some("A" | "R" | "C"))
}

/// Drops the unstaged edits of the files named on stdin.
const DROP_ARGS: [&str; 4] = ["--literal-pathspecs", "restore", "--pathspec-from-file=-", "--pathspec-file-nul"];

/// Stashes only the files named on stdin, staged or not.
fn stash_files_args(message: &str) -> Vec<String> {
    let mut a: Vec<String> = ["--literal-pathspecs", "stash", "push", "-u"].map(String::from).into();
    if !message.trim().is_empty() {
        a.extend(["-m".to_string(), message.trim().to_string()]);
    }
    a.extend(["--pathspec-from-file=-", "--pathspec-file-nul"].map(String::from));
    a
}

/// Whether one of the `marks` is part of a staged rename or deletion. Git then makes the stash but
/// fails to take the files out of the working tree, so such files are not stashed on their own.
fn stash_would_stop(staged: &[Value], marks: &std::collections::BTreeSet<String>) -> bool {
    staged.iter().any(|f| matches!(f["st"].as_str(), Some("R" | "D")) && ["path", "orig"].iter().any(|k| f[*k].as_str().is_some_and(|p| marks.contains(p))))
}

/// Where a file changed in commit `sha` can be taken from: (revision, name) of the version in the
/// commit, and of the one before it (a renamed file by its old name).
fn restore_sources<'a>(st: &str, path: &'a str, orig: Option<&'a str>, sha: &'a str, parent: Option<&'a str>) -> [Option<(&'a str, &'a str)>; 2] {
    let before = parent.filter(|_| !matches!(st, "A" | "C")).map(|p| (p, orig.filter(|_| st == "R").unwrap_or(path)));
    [(st != "D").then_some((sha, path)), before]
}

/// The menu entries for `restore_sources`; the confirmation to show when one is clicked.
fn restore_menu(ui: &mut egui::Ui, sources: [Option<(&str, &str)>; 2]) -> Option<Prompt> {
    let labels = [crate::i18n::t("Khôi phục file về bản này…"), crate::i18n::t("Khôi phục file về bản trước commit này…")];
    let mut out = None;
    for (src, label) in sources.into_iter().zip(labels) {
        let Some((rev, file)) = src else { continue };
        if ui.button(label).clicked() {
            let text = crate::i18n::tf(format!("Đưa {file} về bản ở commit {}? Nội dung hiện tại của file, kể cả thay đổi chưa commit, sẽ bị ghi đè. Không thể hoàn tác.", short(rev)));
            out = Some(Prompt::confirm(text, crate::i18n::t("Khôi phục file"), &["restore", &format!("--source={rev}"), "--", &lit(file)]));
            ui.close();
        }
    }
    out
}

/// A merge message without the "# Conflicts:" list git put at its end, which `commit --no-edit`
/// would keep. The user's own lines with "#" stay. None when there is no such list.
fn without_conflicts(msg: &str) -> Option<String> {
    let lines: Vec<&str> = msg.lines().collect();
    let (at, mark) = lines.iter().enumerate().rev().find_map(|(i, l)| Some((i, l.strip_suffix(" Conflicts:").filter(|c| !c.is_empty() && !c.contains(' '))?)))?;
    let file = format!("{mark}\t");
    let mut rest = lines[at + 1..].iter().filter(|l| !l.is_empty()).peekable();
    rest.peek()?;
    if !rest.all(|l| l.starts_with(file.as_str())) {
        return None;
    }
    let kept = lines[..at].join("\n");
    let kept = kept.trim_end();
    (!kept.is_empty()).then(|| format!("{kept}\n"))
}

/// How many picks a `sequencer/todo` still holds; the first is the one in progress.
fn picks_left(todo: &str) -> usize {
    todo.lines().filter(|l| !l.trim().is_empty() && !l.starts_with('#')).count()
}

/// Where HEAD was before: one line of its reflog.
#[derive(Debug, PartialEq)]
struct HeadMove {
    sha: String,
    time: i64,
    /// "commit: …", "checkout: moving from a to b", "reset: …".
    what: String,
    subject: String,
}

/// The dialog listing where HEAD was.
struct RefLog {
    req: Option<Pending>,
    items: Vec<HeadMove>,
    error: Option<String>,
}

const REFLOG_ARGS: [&str; 6] = ["reflog", "show", "--date=unix", "--max-count=200", "--format=%H%x1f%gd%x1f%gs%x1f%s", "HEAD"];

/// The output of `REFLOG_ARGS`, newest first.
fn parse_reflog(out: &str) -> Vec<HeadMove> {
    out.lines()
        .filter_map(|l| {
            let mut f = l.splitn(4, '\x1f');
            let (sha, at) = (f.next()?, f.next()?);
            let time = at.rsplit_once("@{")?.1.trim_end_matches('}').parse().unwrap_or(0);
            is_oid(sha).then(|| HeadMove { sha: sha.to_string(), time, what: f.next().unwrap_or("").to_string(), subject: f.next().unwrap_or("").to_string() })
        })
        .collect()
}

/// The arguments (paths NUL-separated on stdin) that stage or unstage many files at once, by
/// their exact names. `reset` with paths leaves a merge in progress alone.
fn many_args(stage: bool) -> Vec<&'static str> {
    let mut a = if stage { vec!["--literal-pathspecs", "add"] } else { vec!["--literal-pathspecs", "reset", "-q"] };
    a.extend(["--pathspec-from-file=-", "--pathspec-file-nul"]);
    a
}

/// A click on file `path` of a list in `order`: Ctrl adds or removes it, Shift takes every file
/// from `anchor` (the one shown or last clicked) to it, a plain click only moves the anchor.
fn mark_click(marks: &mut std::collections::BTreeSet<String>, anchor: &mut Option<String>, order: &[&str], path: &str, ctrl: bool, shift: bool) {
    let at = |p: &str| order.iter().position(|x| *x == p);
    if shift {
        if !ctrl {
            marks.clear();
        }
        let Some(to) = at(path) else { return };
        let from = anchor.as_deref().and_then(at).unwrap_or(to);
        marks.extend(order[from.min(to)..=from.max(to)].iter().map(|x| x.to_string()));
        anchor.get_or_insert_with(|| path.to_string());
        return;
    }
    if ctrl {
        // The first Ctrl+click joins the file already shown.
        if marks.is_empty() {
            marks.extend(anchor.as_deref().filter(|a| *a != path && at(a).is_some()).map(str::to_string));
        }
        if !marks.remove(path) {
            marks.insert(path.to_string());
        }
    } else {
        marks.clear();
    }
    *anchor = Some(path.to_string());
}

/// Whether the stash `reference` ("stash@{0}") is the commit `sha` right now.
fn stash_is(repo: &str, reference: &str, sha: &str) -> bool {
    is_oid(sha) && devsuite_server::git::run_git(repo, &["rev-parse".into(), "--verify".into(), "-q".into(), reference.into()], None).is_ok_and(|o| o.code == 0 && o.stdout.trim() == sha)
}

/// Whether a confirmed command can lose something: a red button that Enter does not press.
/// Merging, pushing, cherry-picking… only add.
fn risky(args: &[String]) -> bool {
    let has = |l: &[&str]| args.iter().any(|a| l.contains(&a.as_str()) || a.starts_with("--force"));
    match args.first().map(String::as_str) {
        Some("merge" | "cherry-pick" | "revert") => has(&["--abort"]),
        Some("push") => has(&["-f", "-d", "--delete"]),
        Some("stash") => args.get(1).map(String::as_str) != Some("push"),
        _ => true,
    }
}

/// How tall the two lists of changed files are in `total`: each what it needs when both fit, else
/// a short one leaves its room to the other. Never under two rows.
fn list_shares(total: f32, a: f32, b: f32) -> (f32, f32) {
    let half = total / 2.0;
    let (x, y) = if a + b <= total {
        (a, b)
    } else if a <= half {
        (a, total - a)
    } else if b <= half {
        (total - b, b)
    } else {
        (half, half)
    };
    let min = 2.0 * (FILE_ROW_H + 1.0);
    (x.max(min.min(a)), y.max(min.min(b)))
}

/// Whether `name` has every word of the filter in it, whatever the case.
fn name_match(name: &str, filter: &str) -> bool {
    let name = name.to_lowercase();
    filter.to_lowercase().split_whitespace().all(|w| name.contains(w))
}

/// The header for a patch of some hunks of a renamed file: both sides get the new name, so
/// unstaging a hunk leaves the rename staged.
fn same_name_header(header: &[String]) -> Vec<String> {
    let side = |p: &str| header.iter().find_map(|l| l.strip_prefix(p)).map(|x| x.trim_end_matches(['\t', '\r']).to_string());
    let (Some(old), Some(new)) = (side("--- "), side("+++ ")) else { return header.to_vec() };
    let as_old = if new.starts_with('"') { new.replacen("\"b/", "\"a/", 1) } else { new.replacen("b/", "a/", 1) };
    if old == "/dev/null" || new == "/dev/null" || old == as_old {
        return header.to_vec();
    }
    header
        .iter()
        .map(|l| match l {
            l if l.starts_with("diff --git ") => format!("diff --git {as_old} {new}"),
            // A name with a space ends with a tab, or git would cut it there.
            l if l.starts_with("--- ") => format!("--- {as_old}{}", if new.contains(' ') { "\t" } else { "" }),
            l => l.clone(),
        })
        .collect()
}

/// A picture file the diff pane can show (SVG is text and has a normal diff).
fn is_picture(path: &str) -> bool {
    let ext = path.rsplit_once('.').map(|x| x.1.to_ascii_lowercase()).unwrap_or_default();
    matches!(ext.as_str(), "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "ico")
}

/// Where one side of a picture's diff is read from.
#[derive(Clone, Debug, PartialEq)]
enum PicSrc {
    /// `<rev>:<path>`; ":path" is the index.
    Rev(String),
    /// The path at the merge base of two revisions.
    Base(String, String, String),
    /// The working tree.
    Work(String),
}

/// The two sides (before, after) of the diff `sel` shows; `orig` is the name before a rename.
fn pic_sources(sel: &DiffSel, orig: Option<&str>) -> [Option<PicSrc>; 2] {
    let rev = |r: &str, p: &str| Some(PicSrc::Rev(format!("{r}:{p}")));
    match sel {
        DiffSel::Commit { sha, base, path } => [base.as_deref().and_then(|b| rev(b, orig.unwrap_or(path))), rev(sha, path)],
        DiffSel::Unstaged { path, untracked: true } => [None, Some(PicSrc::Work(path.clone()))],
        DiffSel::Unstaged { path, .. } => [rev("", path), Some(PicSrc::Work(path.clone()))],
        DiffSel::Staged { path } => [rev("HEAD", orig.unwrap_or(path)), rev("", path)],
        DiffSel::Range { spec, path, orig } => {
            let old = orig.as_deref().unwrap_or(path);
            let work = Some(PicSrc::Work(path.clone()));
            match spec.as_slice() {
                [m, a] if m == "--merge-base" => [Some(PicSrc::Base(a.clone(), "HEAD".into(), old.to_string())), work],
                [a, b] => [rev(a, old), rev(b, path)],
                [one] => match one.split_once("...") {
                    Some((a, b)) => [Some(PicSrc::Base(a.into(), b.into(), old.to_string())), rev(b, path)],
                    None => [rev(one, old), work],
                },
                _ => [None, None],
            }
        }
    }
}

/// A decoded picture: its pixels, format, size in pixels and in bytes.
type PicData = (egui::ColorImage, String, [u32; 2], u64);

/// Pictures over this size are not decoded.
const PIC_MAX: usize = 24 << 20;

/// Reads and decodes one side; None when the file is not there. Runs on its own thread.
fn load_pic(repo: &str, src: &PicSrc) -> Option<Result<PicData, String>> {
    let git = |args: &[&str]| devsuite_server::git::run_git_raw(repo, &args.iter().map(|s| s.to_string()).collect::<Vec<_>>(), None, PIC_MAX + 1);
    let show = |spec: &str| git(&["show", "--no-textconv", spec]).ok().filter(|o| o.code == 0 || o.truncated).map(|o| o.stdout);
    let bytes = match src {
        PicSrc::Rev(spec) => show(spec)?,
        PicSrc::Base(a, b, path) => {
            let o = git(&["merge-base", a, b]).ok().filter(|o| o.code == 0)?;
            show(&format!("{}:{path}", String::from_utf8_lossy(&o.stdout).trim()))?
        }
        PicSrc::Work(path) => {
            let full = PathBuf::from(repo).join(path);
            // Not read at all when it is too big.
            if std::fs::metadata(&full).ok()?.len() > PIC_MAX as u64 {
                return Some(Err(crate::i18n::t("Hình quá lớn để xem ở đây").to_string()));
            }
            match std::fs::read(&full) {
                Ok(b) => b,
                Err(e) => return Some(Err(e.to_string())),
            }
        }
    };
    if bytes.len() > PIC_MAX {
        return Some(Err(crate::i18n::t("Hình quá lớn để xem ở đây").to_string()));
    }
    if bytes.starts_with(b"version https://git-lfs") {
        return Some(Err(crate::i18n::t("Con trỏ Git LFS: hình chưa được tải về máy này").to_string()));
    }
    Some(crate::apix::decode_image(&bytes).map(|(img, fmt, size)| (img, fmt, size, bytes.len() as u64)))
}

/// One side of a picture's diff, ready to draw.
struct Pic {
    tex: egui::TextureHandle,
    /// "PNG · 120×80 · 3.2 KB"
    about: String,
}

/// The picture behind a binary diff, before and after.
#[derive(Default)]
struct Pics {
    req: Option<std::sync::mpsc::Receiver<[Option<Result<PicData, String>>; 2]>>,
    sides: Option<[Option<Result<Pic, String>>; 2]>,
}

/// The remote to push to: "origin" when there is one, else the first; "origin" when none is known.
fn pick_remote(names: &[String]) -> String {
    names.iter().find(|n| *n == "origin").or_else(|| names.first()).cloned().unwrap_or_else(|| "origin".into())
}

/// A history filter split into its parts: `author:name` and `path:part/of/a/path` (or `file:`)
/// narrow the list, the rest is matched against subject, author and SHA as before.
#[derive(Debug, Default, PartialEq)]
struct Query {
    text: String,
    author: Option<String>,
    path: Option<String>,
}

fn parse_query(q: &str) -> Query {
    let mut out = Query::default();
    let mut rest: Vec<&str> = Vec::new();
    for tok in q.split_whitespace() {
        let lower = tok.to_lowercase();
        let val = |n: usize| tok.get(n..).filter(|v| !v.is_empty()).map(str::to_string);
        if let Some(v) = lower.starts_with("author:").then(|| val(7)).flatten() {
            out.author = Some(v);
        } else if let Some(v) = (lower.starts_with("path:") || lower.starts_with("file:")).then(|| val(5)).flatten() {
            out.path = Some(v);
        } else {
            rest.push(tok);
        }
    }
    out.text = rest.join(" ");
    out
}

/// `git log` arguments that list the commits (on every branch) touching a path that contains
/// `part`, case-insensitive. Glob characters in `part` are taken literally.
fn path_args(part: &str, max: usize) -> Vec<String> {
    let mut lit = String::new();
    for c in part.trim().replace('\\', "/").trim_matches('/').chars() {
        if matches!(c, '*' | '?' | '[' | ']' | '\\') {
            lit.push('\\');
        }
        lit.push(c);
    }
    vec!["log".into(), "--all".into(), "--format=%H".into(), format!("--max-count={max}"), "--".into(), format!(":(icase)*{lit}*")]
}

/// `git for-each-ref --format=%(refname:short)%09%(ahead-behind:HEAD)`: each ref's commits not
/// in HEAD (ahead) and HEAD's commits not in it (behind).
fn parse_ahead_behind(out: &str) -> std::collections::HashMap<String, (u64, u64)> {
    out.lines()
        .filter_map(|l| {
            let (name, ab) = l.trim_end_matches('\r').split_once('\t')?;
            let (a, b) = ab.trim().split_once(' ')?;
            Some((name.to_string(), (a.parse().ok()?, b.parse().ok()?)))
        })
        .collect()
}

/// The hover line saying how a branch stands against the current one.
fn ahead_behind_text(head: &str, ahead: u64, behind: u64) -> String {
    match (ahead, behind) {
        (0, 0) => crate::i18n::tf(format!("Trùng với {head}")),
        (a, 0) => crate::i18n::tf(format!("Hơn {head} {a} commit")),
        (0, b) => crate::i18n::tf(format!("Kém {head} {b} commit")),
        (a, b) => crate::i18n::tf(format!("Hơn {head} {a} commit, kém {b} commit")),
    }
}

/// The Git tool's own keyboard shortcuts.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Shortcut {
    Search,
    Fetch,
    Pull,
    Push,
    Stash,
    NewBranch,
    NewTag,
    Changes,
    /// Pick HEAD's commit in the graph.
    Head,
}

/// The shortcut for a key press, if any. Keys the app uses itself (Ctrl+Alt+…, Ctrl+digits,
/// Ctrl+Shift+N, F1) are left alone.
fn shortcut_of(ctrl: bool, shift: bool, alt: bool, key: egui::Key) -> Option<Shortcut> {
    use egui::Key as K;
    if !ctrl || alt {
        return None;
    }
    Some(match (shift, key) {
        (false, K::F) => Shortcut::Search,
        (true, K::F) => Shortcut::Fetch,
        (true, K::L) => Shortcut::Pull,
        (true, K::P) => Shortcut::Push,
        (true, K::S) => Shortcut::Stash,
        (false, K::B) => Shortcut::NewBranch,
        (true, K::T) => Shortcut::NewTag,
        (true, K::U) => Shortcut::Changes,
        (true, K::H) => Shortcut::Head,
        _ => return None,
    })
}

/// Whether a shortcut may fire while a text field has keyboard focus: only Ctrl+F (search),
/// so typing a commit message never stashes, pushes or opens dialogs.
fn shortcut_while_typing(s: Shortcut) -> bool {
    s == Shortcut::Search
}

/// Every key the Git tool answers to, for the shortcuts card: (keys, what they do).
fn shortcut_help() -> Vec<(&'static str, &'static str)> {
    vec![
        ("Ctrl+F", crate::i18n::t("Tìm commit (author:, path: để lọc theo tác giả, đường dẫn)")),
        ("F5", crate::i18n::t("Làm mới")),
        ("↑ ↓  PgUp PgDn  Home End", crate::i18n::t("Chọn commit trong đồ thị")),
        ("Ctrl+Click", crate::i18n::t("So sánh commit được nhấp với commit đang chọn")),
        ("Ctrl+Shift+U", crate::i18n::t("Thay đổi chưa commit")),
        ("Ctrl+Shift+H", crate::i18n::t("Đến commit HEAD")),
        ("Ctrl+Enter", crate::i18n::t("Commit (khi đang gõ message)")),
        ("Ctrl+Shift+Enter", crate::i18n::t("Commit & Push (khi đang gõ message)")),
        ("Ctrl+Shift+F", "Fetch"),
        ("Ctrl+Shift+L", crate::i18n::t("Pull (chỉ fast-forward)")),
        ("Ctrl+Shift+P", crate::i18n::t("Push (hỏi trước)")),
        ("Ctrl+Shift+S", "Stash"),
        ("Ctrl+B", crate::i18n::t("Branch mới tại HEAD")),
        ("Ctrl+Shift+T", crate::i18n::t("Tag mới tại HEAD")),
        ("Esc", crate::i18n::t("Đóng khung xem / xoá ô tìm")),
    ]
}

/// Fills (badges, bars) only: text takes `kit::bad_text` / `kit::ok_text`, which stay readable.
fn red() -> Color32 {
    Color32::from_rgb(0xcf, 0x22, 0x2e)
}
fn green() -> Color32 {
    Color32::from_rgb(0x2e, 0xa0, 0x43)
}

/// In a wrapped row, goes to the next line when a `w` wide widget does not fit on this one. A
/// widget in a child ui (`add_enabled_ui`) does not wrap by itself: it ran past the edge and
/// pushed the whole pane wider, over its neighbour.
fn wrap_for(ui: &mut egui::Ui, w: f32) {
    if ui.layout().main_wrap && ui.cursor().left() > ui.max_rect().left() + 0.5 && ui.available_size_before_wrap().x < w {
        ui.end_row();
        let h = ui.spacing().interact_size.y;
        ui.set_row_height(h);
    }
}

/// `kit::btn` that is greyed out and inert unless `on`.
fn btn_if(ui: &mut egui::Ui, p: &Palette, on: bool, label: &str) -> egui::Response {
    let tw = text_w(ui, label);
    wrap_for(ui, tw + 24.0);
    ui.add_enabled(on, |ui: &mut egui::Ui| kit::btn(ui, p, "", label))
}

/// `kit::primary_btn` that is greyed out and inert unless `on`.
fn primary_if(ui: &mut egui::Ui, p: &Palette, on: bool, label: &str) -> egui::Response {
    let tw = text_w(ui, label);
    wrap_for(ui, tw + 30.0);
    ui.add_enabled(on, |ui: &mut egui::Ui| kit::primary_btn(ui, p, "", label))
}

/// The width of a 13 px label.
fn text_w(ui: &egui::Ui, text: &str) -> f32 {
    ui.fonts_mut(|f| f.layout_no_wrap(text.to_string(), egui::FontId::proportional(13.0), Color32::WHITE).size().x)
}

/// A row of 30 px controls. The height is set before the row starts: a row that begins lower
/// leaves its first widgets 2 px above the taller ones after them.
fn row30<R>(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    ui.scope(|ui| {
        ui.spacing_mut().interact_size.y = 30.0;
        ui.horizontal(add).inner
    })
    .inner
}

/// `row30` that wraps to more lines.
fn row30_wrapped<R>(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    ui.scope(|ui| {
        ui.spacing_mut().interact_size.y = 30.0;
        ui.horizontal_wrapped(add).inner
    })
    .inner
}

/// The right end of a header: its buttons, from the right edge. Returns the area left of them
/// for `bar_left`, so the two never overlap however narrow the window.
fn bar_right(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui)) -> egui::Rect {
    let full = ui.available_rect_before_wrap();
    let line = egui::Rect::from_min_size(full.min, egui::vec2(full.width(), 30.0));
    let mut r = ui.new_child(egui::UiBuilder::new().id_salt("bar-right").max_rect(line).layout(egui::Layout::right_to_left(egui::Align::Center)));
    r.spacing_mut().item_spacing.x = 8.0;
    r.spacing_mut().interact_size.y = 30.0;
    add(&mut r);
    let used = r.min_rect().width();
    egui::Rect::from_min_max(full.min, Pos2::new((full.right() - used - 12.0).max(full.left() + 60.0), full.bottom()))
}

/// The left part of a header, wrapping inside `area` (see `bar_right`).
fn bar_left(ui: &mut egui::Ui, area: egui::Rect, add: impl FnOnce(&mut egui::Ui)) {
    ui.scope_builder(egui::UiBuilder::new().max_rect(area), |ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        row30_wrapped(ui, add);
    });
}

/// A full-width bar with what follows right under it (no gap showing the page behind) and, with
/// `line`, a rule along its bottom edge.
fn flush<R>(ui: &mut egui::Ui, p: &Palette, frame: egui::Frame, line: bool, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    let gap = ui.spacing().item_spacing.y;
    ui.spacing_mut().item_spacing.y = 0.0;
    let r = frame.show(ui, |ui| {
        ui.spacing_mut().item_spacing.y = gap;
        ui.set_width(ui.available_width());
        add(ui)
    });
    ui.spacing_mut().item_spacing.y = gap;
    if line {
        let b = r.response.rect;
        ui.painter().hline(b.x_range(), b.bottom() - 0.5, Stroke::new(1.0, p.border));
    }
    r.inner
}

/// The widest a list beside a diff may be: in a narrow window the diff keeps 300 px.
fn list_max(ui: &egui::Ui) -> f32 {
    (ui.available_width() - 300.0).max(220.0)
}

/// Below this width a list and its diff take turns instead of standing side by side (split view).
const TWO_PANES_MIN: f32 = 480.0;
/// Below this width the sidebar opens over the page, from a button, instead of beside it.
const SIDEBAR_MIN: f32 = 640.0;

fn diff_side_id(id: &str) -> egui::Id {
    egui::Id::NULL.with(("git-diff-side", id))
}

/// In a pane too narrow for a list beside its diff: the switch between the two, and whether the
/// diff is the one shown. None when both fit.
fn list_or_diff(ui: &mut egui::Ui, p: &Palette, id: &str) -> Option<bool> {
    if ui.available_width() >= TWO_PANES_MIN {
        return None;
    }
    let mut diff = ui.data(|d| d.get_temp::<bool>(diff_side_id(id))).unwrap_or(false);
    egui::Frame::new().inner_margin(egui::Margin { left: 8, right: 8, top: 6, bottom: 0 }).show(ui, |ui| {
        row30(ui, |ui| kit::seg(ui, p, &mut diff, &[(false, crate::i18n::t("Danh sách")), (true, crate::i18n::t("Khác biệt"))]));
    });
    show_side(ui.ctx(), id, diff);
    Some(diff)
}

/// Shows the diff (or the list) of a narrow pane.
fn show_side(ctx: &egui::Context, id: &str, diff: bool) {
    ctx.data_mut(|d| d.insert_temp(diff_side_id(id), diff));
}

/// The panel of a list with a diff to its right, or as wide as the pane when it is `alone`.
fn list_panel(ui: &egui::Ui, id: &str, width: f32, alone: bool) -> egui::Panel {
    if alone {
        egui::Panel::left((id.to_string(), "alone")).resizable(false).exact_size(ui.available_width())
    } else {
        egui::Panel::left(id.to_string()).resizable(true).default_size(width).max_size(list_max(ui))
    }
}

/// How far down to move text of `font`, centred on a row, so its digits stand on the same line as
/// centred text of `with`: fonts sit at different heights in their rows.
fn level(painter: &egui::Painter, font: &egui::FontId, with: &egui::FontId) -> f32 {
    let foot = |f: &egui::FontId| {
        let g = painter.layout_no_wrap("0".to_string(), f.clone(), Color32::WHITE);
        g.mesh_bounds.bottom() - g.size().y / 2.0
    };
    let d = foot(with) - foot(font);
    if d.is_finite() { d.clamp(-4.0, 4.0) } else { 0.0 }
}

/// A short SHA in a row of 13 px text, standing on that text's line.
fn sha_label(ui: &mut egui::Ui, p: &Palette, sha: &str) -> egui::Response {
    let font = egui::FontId::monospace(12.0);
    let g = ui.painter().layout_no_wrap(sha.to_string(), font.clone(), p.fg3);
    let (rect, r) = ui.allocate_exact_size(g.size(), egui::Sense::hover());
    let dy = level(ui.painter(), &font, &egui::FontId::proportional(13.0));
    ui.painter().galley(rect.min + egui::vec2(0.0, dy), g, p.fg3);
    r
}

/// A file's path for a tooltip, with the name it had before a rename.
fn renamed(orig: Option<&str>, path: &str) -> String {
    match orig {
        Some(o) => format!("{o} → {path}"),
        None => path.to_string(),
    }
}

/// The height of `file_row`.
const FILE_ROW_H: f32 = 26.0;

/// A row of a changed-files list: the status badge, the file name and its folder in grey, with
/// the selection across the whole row.
fn file_row(ui: &mut egui::Ui, p: &Palette, st: &str, path: &str, sel: bool) -> egui::Response {
    let (rect, r) = ui.allocate_exact_size(egui::vec2(ui.available_width(), FILE_ROW_H), egui::Sense::click());
    if sel {
        ui.painter().rect_filled(rect, 5.0, p.sel);
    } else if ui.rect_contains_pointer(rect) {
        ui.painter().rect_filled(rect, 5.0, p.bg3);
    }
    let (c, t) = badge(st);
    let b = egui::Rect::from_center_size(Pos2::new(rect.left() + 12.0, rect.center().y), egui::vec2(16.0, 16.0));
    ui.painter().rect_filled(b, 4.0, c);
    ui.painter().text(b.center(), egui::Align2::CENTER_CENTER, t, egui::FontId::proportional(10.5), Color32::WHITE);
    let (dir, name) = path.rsplit_once('/').unwrap_or(("", path));
    // An untracked folder comes as "dir/": shown whole.
    let (dir, name) = if name.is_empty() { ("", path) } else { (dir, name) };
    let (x, right) = (rect.left() + 26.0, rect.right() - 6.0);
    let cut = |text: &str, size: f32, color: Color32, w: f32| {
        let mut job = egui::text::LayoutJob::simple_singleline(text.to_string(), egui::FontId::proportional(size), color);
        job.wrap = egui::text::TextWrapping::truncate_at_width(w.max(20.0));
        ui.painter().layout_job(job)
    };
    let g = cut(name, 13.0, p.fg, right - x);
    let dx = x + g.size().x + 8.0;
    ui.painter().galley(Pos2::new(x, rect.center().y - g.size().y / 2.0), g, p.fg);
    if !dir.is_empty() && dx + 30.0 < right {
        let color = if sel { crate::theme::readable(p.fg3, p.sel, p.fg, 4.5) } else { p.fg3 };
        let g = cut(dir, 11.5, color, right - dx);
        ui.painter().galley(Pos2::new(dx, rect.center().y - g.size().y / 2.0), g, color);
    }
    kit::focus_ring(ui, p, &r, rect, 5.0);
    r
}

/// A remote branch's remote and branch name. A remote's own name may hold a "/": the longest
/// configured one that fits wins, else the part before the first "/".
fn split_remote<'a>(name: &'a str, remotes: &[String]) -> Option<(&'a str, &'a str)> {
    let known = remotes.iter().filter(|r| name.strip_prefix(r.as_str()).is_some_and(|x| x.len() > 1 && x.starts_with('/'))).map(String::len).max();
    match known {
        Some(n) => Some((&name[..n], &name[n + 1..])),
        None => name.split_once('/'),
    }
}

/// The checkout of a remote branch: the local branch of that name when there is one (`--track`
/// would fail: it already exists), else a new local branch that tracks it.
fn remote_checkout(name: &str, local: &str, locals: &[String]) -> Vec<String> {
    if locals.iter().any(|l| l == local) {
        vec!["checkout".into(), local.into(), "--".into()]
    } else {
        vec!["checkout".into(), "--track".into(), name.into()]
    }
}

/// What to blame to see a file as it was before the commit `sha`, from the file's history: the
/// commit's first parent and the file's name there. None when the commit created the file (or
/// is not in the history).
fn blame_before(history: &Value, sha: &str) -> Option<(String, String)> {
    let c = history["commits"].as_array()?.iter().find(|c| c["sha"] == sha)?;
    if c["st"] == "A" {
        return None;
    }
    let parent = c["parents"][0].as_str()?;
    let path = c["orig"].as_str().or_else(|| c["path"].as_str())?;
    Some((parent.to_string(), path.to_string()))
}

/// What the diff pane shows.
#[derive(Clone, Debug, PartialEq, Hash)]
enum DiffSel {
    Commit { sha: String, base: Option<String>, path: String },
    Unstaged { path: String, untracked: bool },
    Staged { path: String },
    /// A file in a review / branch comparison: `git diff -M <spec> -- path`.
    Range { spec: Vec<String>, path: String, orig: Option<String> },
}

/// A WIP diff whose hunks and lines are staged / unstaged / discarded as patches: it must stay
/// a diff `git apply` takes, so whitespace is never ignored there.
fn diff_sel_patches(sel: &DiffSel) -> bool {
    matches!(sel, DiffSel::Unstaged { .. } | DiffSel::Staged { .. })
}

/// The context lines offered: git's 3, more, or the whole file (0).
const DIFF_CONTEXTS: [u32; 4] = [3, 10, 30, 0];

/// `git diff` / `git show` options for `ctx` lines of context (0 = the whole file) and
/// ignoring whitespace changes.
fn diff_opt_args(ctx: u32, ignore_ws: bool) -> Vec<String> {
    let mut a = Vec::new();
    match ctx {
        3 => {}
        0 => a.push("--unified=1000000".to_string()),
        n => a.push(format!("--unified={n}")),
    }
    if ignore_ws {
        a.push("--ignore-all-space".to_string());
    }
    a
}

/// One row of the diff pane: the gap before a hunk (not the first), a hunk's header, or one of
/// its lines with its old / new line numbers.
#[derive(Clone, Copy, Debug, PartialEq)]
enum DiffRow {
    Gap,
    Head(usize),
    Line { hunk: usize, line: usize, old: Option<u64>, new: Option<u64> },
}

/// The line of the new file that row `k` stands for: its own, else (a removed line) the next line
/// kept in the hunk, else the one before.
fn code_line(rows: &[DiffRow], k: usize) -> usize {
    let new = |r: &DiffRow| if let DiffRow::Line { new, .. } = r { *new } else { None };
    let line = |r: &&DiffRow| matches!(r, DiffRow::Line { .. });
    let after = rows[k..].iter().take_while(line).find_map(new);
    after.or_else(|| rows[..k].iter().rev().take_while(line).find_map(new)).unwrap_or(1).max(1) as usize
}

/// The diff pane's rows, worked out once per diff so a long diff only lays out the rows in view,
/// and its longest line in columns (a tab as 4) for the horizontal scroll.
fn diff_rows(hunks: &[Value]) -> (Vec<DiffRow>, usize) {
    let mut out = Vec::new();
    let mut longest = 0;
    for (hi, h) in hunks.iter().enumerate() {
        if hi > 0 {
            out.push(DiffRow::Gap);
        }
        out.push(DiffRow::Head(hi));
        // The header row holds the "Stage khối" buttons after the text.
        longest = longest.max(h["head"].as_str().map_or(0, |s| s.chars().count()) + 30);
        let (mut o, mut n) = (h["old"].as_u64().unwrap_or(0), h["new"].as_u64().unwrap_or(0));
        // A conflict's diff ("@@@") has a column of signs per side: only the new number means anything.
        let signs = h["head"].as_str().map_or(0, |s| s.chars().take_while(|c| *c == '@').count()).saturating_sub(1);
        for (li, l) in h["lines"].as_array().into_iter().flatten().enumerate() {
            let l = l.as_str().unwrap_or("");
            longest = longest.max(text_cols(l) + 1);
            let (old, new) = match l.chars().next() {
                Some(c) if signs > 1 && c != '\\' => {
                    let gone = l.chars().take(signs).any(|c| c == '-');
                    n += !gone as u64;
                    (None, (!gone).then(|| n - 1))
                }
                Some('+') => {
                    n += 1;
                    (None, Some(n - 1))
                }
                Some('-') => {
                    o += 1;
                    (Some(o - 1), None)
                }
                // "\ No newline at end of file" is not a line of the file.
                Some('\\') => (None, None),
                _ => {
                    o += 1;
                    n += 1;
                    (Some(o - 1), Some(n - 1))
                }
            };
            out.push(DiffRow::Line { hunk: hi, line: li, old, new });
        }
    }
    (out, longest)
}

/// The height of a diff row: a hunk's header holds 30 px buttons.
fn diff_row_h(r: &DiffRow) -> f32 {
    match r {
        DiffRow::Gap => 8.0,
        DiffRow::Head(_) => 34.0,
        DiffRow::Line { .. } => 18.0,
    }
}

/// Where each row starts, and the total height at the end.
fn row_tops(heights: impl Iterator<Item = f32>) -> Vec<f32> {
    let mut y = 0.0;
    let mut out = vec![0.0];
    for h in heights {
        y += h;
        out.push(y);
    }
    out
}

/// The rows (see `row_tops`) that show between `from` and `to`.
fn rows_between(tops: &[f32], from: f32, to: f32) -> std::ops::Range<usize> {
    let n = tops.len().saturating_sub(1);
    let a = tops.partition_point(|t| *t <= from).saturating_sub(1).min(n);
    let b = tops.partition_point(|t| *t < to).min(n);
    a..b.max(a)
}

/// What differs between an old line and the line that replaced it, as byte ranges: all but their
/// common start and end. None when they have too little in common for that to help.
fn changed_span(a: &str, b: &str) -> Option<(std::ops::Range<usize>, std::ops::Range<usize>)> {
    if a == b {
        return None;
    }
    let head: usize = a.chars().zip(b.chars()).take_while(|(x, y)| x == y).map(|(x, _)| x.len_utf8()).sum();
    let tail: usize = a[head..].chars().rev().zip(b[head..].chars().rev()).take_while(|(x, y)| x == y).map(|(x, _)| x.len_utf8()).sum();
    // Indentation alone is not "in common".
    let same = a[..head].trim_start().len() + a[a.len() - tail..].trim_end().len();
    if same * 3 < a.trim().len().max(b.trim().len()) {
        return None;
    }
    Some((head..a.len() - tail, head..b.len() - tail))
}

/// The changed part of every line that was edited rather than added or removed: a run of "-"
/// followed by as many "+" is read as those lines edited one by one. Keys: (hunk, line); the
/// ranges count from after the sign.
fn edited_spans(hunks: &[Value]) -> std::collections::HashMap<(usize, usize), std::ops::Range<usize>> {
    let mut out = std::collections::HashMap::new();
    for (hi, h) in hunks.iter().enumerate() {
        let lines: Vec<&str> = h["lines"].as_array().into_iter().flatten().map(|l| l.as_str().unwrap_or("")).collect();
        let run = |from: usize, sign: char| lines[from..].iter().take_while(|l| l.starts_with(sign)).count();
        let mut i = 0;
        while i < lines.len() {
            let del = run(i, '-');
            if del == 0 {
                i += 1;
                continue;
            }
            let add = run(i + del, '+');
            if add == del {
                for k in i..i + del {
                    // A very long line (minified code) is not worth it.
                    if lines[k].len().max(lines[k + del].len()) > 2000 {
                        continue;
                    }
                    if let Some((a, b)) = changed_span(&lines[k][1..], &lines[k + del][1..]) {
                        out.insert((hi, k), a);
                        out.insert((hi, k + del), b);
                    }
                }
            }
            i += del + add;
        }
    }
    out
}

/// The diff shown, with its rows ready.
struct DiffData {
    v: Value,
    rows: Vec<DiffRow>,
    tops: Vec<f32>,
    longest: usize,
    edits: std::collections::HashMap<(usize, usize), std::ops::Range<usize>>,
}

impl DiffData {
    fn new(v: Value) -> Self {
        let hunks = v["hunks"].as_array().map_or(&[][..], Vec::as_slice);
        let (rows, _) = diff_rows(hunks);
        // Only the code scrolls sideways: a hunk's header is cut at the view's edge.
        let longest = hunks.iter().flat_map(|h| h["lines"].as_array().into_iter().flatten()).map(|l| text_cols(l.as_str().unwrap_or("")) + 1).max().unwrap_or(0);
        let (tops, edits) = (row_tops(rows.iter().map(diff_row_h)), edited_spans(hunks));
        Self { v, rows, tops, longest, edits }
    }
}

/// The diff as patch text (to paste into a chat or `git apply`): each file's header once, then
/// its hunks.
fn diff_text(hunks: &[Value]) -> String {
    let mut out = String::new();
    let mut last_header: Option<Vec<String>> = None;
    for h in hunks {
        let header = json_lines(&h["header"]);
        if last_header.as_ref() != Some(&header) {
            for l in &header {
                out.push_str(l.trim_end_matches(['\r', '\n']));
                out.push('\n');
            }
            last_header = Some(header);
        }
        out.push_str(h["head"].as_str().unwrap_or(""));
        out.push('\n');
        for l in json_lines(&h["lines"]) {
            out.push_str(&l);
            out.push('\n');
        }
    }
    out
}

/// Code review / branch comparison: what `head` (a branch, or the working tree when empty)
/// changes compared with `base`, from their merge base. Data from `/git/review`.
struct Review {
    base: String,
    head: String,
    req: Option<Pending>,
    data: Option<Arc<Value>>,
    /// 0 files, 1 findings, 2 commits
    tab: u8,
    sel: Option<String>,
    viewed: std::collections::HashSet<String>,
    focus_line: Option<u64>,
    /// Bring the picked file's row into view (it was picked with a key or a button).
    reveal: bool,
}

impl Review {
    fn new(base: String, head: String) -> Self {
        Self { base, head, req: None, data: None, tab: 0, sel: None, viewed: Default::default(), focus_line: None, reveal: false }
    }
}

/// Two commits / branches compared with `git diff a b` (or `a...b`): the files that differ, the
/// commits on each side, and a file's diff. Data from `/git/exec`.
struct Compare {
    a: String,
    /// Empty = the working tree.
    b: String,
    three_dot: bool,
    files_req: Option<Pending>,
    num_req: Option<Pending>,
    log_req: Option<Pending>,
    files: Option<Vec<CmpFile>>,
    stats: std::collections::HashMap<String, (u64, u64, bool)>,
    commits: Option<Vec<CmpCommit>>,
    error: Option<String>,
    sel: Option<String>,
    /// Bring the picked file's row into view (it was picked with a key or a button).
    reveal: bool,
    /// 0 files, 1 commits
    tab: u8,
    /// Text boxes for typing a SHA / ref not in the pickers.
    edit_a: String,
    edit_b: String,
}

impl Compare {
    fn spec(&self) -> Vec<String> {
        cmp_spec(&self.a, &self.b, self.three_dot)
    }
}

struct Repo {
    path: String,
    /// Shared, so a frame borrows it instead of copying thousands of rows.
    snap: Option<Arc<Value>>,
    snap_req: Option<Pending>,
    selected: Option<String>,
    detail: Option<Arc<Value>>,
    detail_req: Option<Pending>,
    diff_sel: Option<DiffSel>,
    diff: Option<Arc<DiffData>>,
    diff_req: Option<Pending>,
    /// The diff on screen is from before a command that just ran: its hunks wait for the new one.
    diff_stale: bool,
    /// The picture shown for a binary diff.
    pics: Pics,
    /// The sidebar's filter for branches, remotes and tags.
    ref_filter: String,
    /// Diff options: context lines (3 = git's default, 0 = the whole file) and ignoring
    /// whitespace (read-only diffs only: a patch built from it would not apply).
    diff_ctx: u32,
    diff_ws: bool,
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
    /// The message Amend loaded from the last commit: unticking takes it out again if untouched.
    amend_msg: Option<(String, String)>,
    /// HEAD when Amend was ticked: it is about that commit only.
    amend_oid: Option<String>,
    /// `msg_req` reads the message for Amend (not one brought back by an undo).
    msg_amend: bool,
    /// The message boxes when the running commit started: what is typed since then stays.
    sent: Option<(String, String)>,
    /// Files marked with Ctrl / Shift+click in the staged (true) or unstaged list, and the last
    /// one clicked, where a Shift+click range starts.
    marks: std::collections::BTreeSet<String>,
    marks_staged: bool,
    mark_anchor: Option<String>,
    /// A narrow pane (split view) shows one thing at a time: the branches or the graph, the
    /// files or their diff.
    narrow_refs: bool,
    narrow_diff: bool,
    /// A file was clicked in the details this frame (also the one already shown).
    file_click: bool,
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
    compare: Option<Compare>,
    /// The graph's last scroll offset and view height, to keep the row picked with ↑ / ↓ in view.
    graph_view: (f32, f32),
    graph_scroll: Option<f32>,
    /// Why the last snapshot failed, while there is none to show.
    snap_err: Option<String>,
    /// The `path:` search: (path part, request) and the last result (path part, matching SHAs).
    path_req: Option<(String, Pending)>,
    path_hits: Option<(String, std::collections::HashSet<String>)>,
    /// Each branch's commits ahead of / behind HEAD (`for-each-ref %(ahead-behind:HEAD)`).
    ab_req: Option<Pending>,
    ahead_behind: std::collections::HashMap<String, (u64, u64)>,
    /// Ctrl+F: put the cursor in the history filter on the next frame.
    focus_filter: bool,
    /// The unpushed-commits plan being edited.
    plan: Option<RewritePlan>,
    /// Commands still to run of a multi-step run, and how many it had.
    steps: std::collections::VecDeque<Step>,
    steps_total: usize,
    /// The history rewrite running now: (branch, tip before).
    rewrite: Option<(String, String)>,
    stuck: Option<Stuck>,
    /// The step running now, and what to run in its place when it is being continued.
    step: Option<Step>,
    step_args: Option<Vec<String>>,
    /// See `rewrite_expect`.
    expect: Option<(String, usize)>,
    /// Linked worktrees and submodules (read-only lists in the sidebar).
    worktrees: Vec<Worktree>,
    submodules: Vec<Submodule>,
    sub_req: Option<Pending>,
    /// A folder to open in a new repository tab (a worktree or submodule).
    open_req: Option<String>,
    /// Conventional Commits helper fields.
    cc: CcHeader,
    tpl_ask: Option<TplAsk>,
    /// In a detached HEAD: how many of its commits are on no branch, tag or remote (read after
    /// each snapshot), so leaving it can warn first.
    orphans: Option<usize>,
    orphan_req: Option<Pending>,
    /// The message as last written to the drafts, and when it first differed since (egui time).
    /// The graph shows only what HEAD reaches (the same in every tab, kept in `Saved`).
    one_branch: bool,
    /// A commit to scroll to once the graph is read again.
    reveal_next: Option<String>,
    reflog: Option<RefLog>,
    draft_seen: (String, String),
    draft_at: Option<std::time::Instant>,
}

/// A small dialog asking for a name / mode / confirmation before running git.
struct Prompt {
    kind: PKind,
    /// The stash it acts on, (stash@{n}, SHA): checked again right before running.
    stash: Option<(String, String)>,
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
    /// `git stash branch <name> <stash>`: a new branch at the stash's base with it applied.
    StashBranch { stash: String },
    /// Stash these files only; `both`: one of them has staged and unstaged changes.
    StashFiles { names: Vec<String>, both: bool },
    /// Set a branch's upstream without pushing; `a` is the remote branch picked.
    Upstream { branch: String },
    /// `input` goes to git's stdin (a patch for `git apply`).
    Confirm { text: String, label: String, args: Vec<String>, input: Option<String> },
    /// Revert / cherry-pick a merge commit: pick the parent (mainline) it is measured against;
    /// `a` holds the 1-based parent number. `parents` are the picker's labels.
    Mainline { op: &'static str, sha: String, subject: String, parents: Vec<String> },
    /// Several git commands in a row, stopping at the first that fails. `rewrite` is (branch,
    /// tip before) when they rewrite a branch's history.
    Steps { text: String, label: String, steps: Vec<Step>, rewrite: Option<(String, String)> },
}

impl Prompt {
    fn new(kind: PKind) -> Self {
        let a = match &kind {
            PKind::Rename { old } => old.clone(),
            PKind::Reset { .. } => "mixed".into(),
            PKind::Mainline { .. } => "1".into(),
            _ => String::new(),
        };
        Self { kind, stash: None, a, b: String::new(), flag: true, focused: false }
    }
    fn on_stash(mut self, reference: &str, sha: &str) -> Self {
        self.stash = Some((reference.to_string(), sha.to_string()));
        self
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

/// File history or blame, shown in the details pane instead of the commit details.
struct FileView {
    kind: ViewKind,
    path: String,
    /// The file's name now: `path` may be the one it had at `rev`, before a rename.
    now: String,
    /// Blame at this commit instead of the working tree.
    rev: Option<String>,
    /// "Blame before this commit": its SHA, and the file's history being read to find the
    /// parent and the name the file had there.
    before: Option<(String, Pending)>,
    req: Option<Pending>,
    data: Option<Arc<Value>>,
    /// Why it could not be read (shown in the pane instead of an empty one).
    error: Option<String>,
    sel: Option<String>,
}

/// The first 8 characters (a short SHA). Never cuts inside a character: a typed revision or a
/// ref name can hold non-ASCII text.
fn short(s: &str) -> &str {
    match s.char_indices().nth(8) {
        Some((i, _)) => &s[..i],
        None => s,
    }
}

/// Why `name` cannot be a branch, tag or remote name (git's `check-ref-format` rules), if it
/// cannot. A leading "-" matters most: git would read the name as an option (`git tag -d …`).
fn ref_name_error(name: &str) -> Option<&'static str> {
    let n = name.trim();
    if n.is_empty() {
        return None;
    }
    if n.starts_with('-') {
        return Some(crate::i18n::t("Tên không được bắt đầu bằng dấu -"));
    }
    if n.chars().any(|c| c.is_whitespace() || c.is_control() || "~^:?*[\\".contains(c)) {
        return Some(crate::i18n::t("Tên không được chứa khoảng trắng hay các ký tự ~ ^ : ? * [ \\"));
    }
    if n.contains("..") || n.contains("@{") || n.contains("//") || n == "@" || n == "HEAD" {
        return Some(crate::i18n::t("Tên không được là HEAD, @ hay chứa .. @{ //"));
    }
    if n.starts_with('/') || n.ends_with('/') || n.ends_with('.') || n.ends_with(".lock") || n.split('/').any(|c| c.starts_with('.')) {
        return Some(crate::i18n::t("Tên không được bắt đầu hay kết thúc bằng / hoặc ., kết thúc bằng .lock, hay có phần bắt đầu bằng ."));
    }
    None
}

/// Whether a planned rewrite of `branch` (tip `orig` when planned) may start now: HEAD is still
/// that branch at that commit, no tracked file is changed (`status --porcelain
/// --untracked-files=no` output) and no merge / rebase / cherry-pick is half done.
fn rewrite_check(head: &str, on: &str, status: &str, branch: &str, orig: &str, op: bool) -> Result<(), &'static str> {
    if op {
        Err(crate::i18n::t("Đang dở một merge / rebase / cherry-pick: xong hoặc huỷ nó trước."))
    } else if on != branch || head != orig {
        Err(crate::i18n::t("Branch đã đổi từ lúc mở kế hoạch (commit mới, checkout hay pull). Mở lại kế hoạch để xem các commit hiện tại."))
    } else if !status.trim().is_empty() {
        Err(crate::i18n::t("Có thay đổi chưa commit: commit hoặc stash trước."))
    } else {
        Ok(())
    }
}

/// The active tab after tab `closed` is removed (`len` tabs left): the same repository when it
/// is still open, else the one that took the closed tab's place.
fn tab_after_close(active: usize, closed: usize, len: usize) -> usize {
    let a = if closed < active { active - 1 } else { active };
    a.min(len.saturating_sub(1))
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
/// to always matches. Hunk headers are recounted. None when nothing is picked, or when the picked
/// lines would leave a line without a final newline in the middle of the file.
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
        let is_picked = |i: usize| part.pick.as_ref().is_none_or(|s| s.contains(&i));
        // Whether "\ No newline at end of file" follows the line: it ends its side of the file.
        let last_line = |i: usize| part.lines.get(i + 1).is_some_and(|l| l.starts_with('\\'));
        let added = |from: usize, want: bool| -> Vec<usize> { (from..part.lines.len()).filter(|&j| part.lines[j].starts_with('+') && is_picked(j) == want).collect() };
        // Reverse: bringing back an old last line with no newline while new lines stay after it would
        // glue them together. Its own '+' twin (only the newline differs) goes with it; anything
        // else cannot be a patch.
        let mut twin = None;
        if let Some(i) = (0..part.lines.len()).find(|&i| part.lines[i].starts_with('-') && last_line(i)) {
            let is_twin = |j: usize| !last_line(j) && part.lines[j][1..].trim_end_matches('\r') == part.lines[i][1..].trim_end_matches('\r');
            if reverse && is_picked(i) {
                match added(i + 1, false).as_slice() {
                    [] => {}
                    [j] if is_twin(*j) => twin = Some(*j),
                    _ => return None,
                }
            } else if !reverse && !is_picked(i) && added(i + 1, true).into_iter().any(is_twin) {
                // Forward: staging the twin alone would keep the line twice.
                twin = Some(i);
            }
        }
        for (i, l) in part.lines.iter().enumerate() {
            let picked = is_picked(i) || twin == Some(i);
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
                // The old last line has no newline and a picked line comes after it: it gets one.
                Some('-') if !reverse && last_line(i) && !added(i + 1, true).is_empty() => {
                    // The newline of the lines after it (CRLF or LF).
                    let cr = if !rest.ends_with('\r') && part.lines[added(i + 1, true)[0]].ends_with('\r') { "\r" } else { "" };
                    body.push_str(&format!("{l}\n{}\n+{rest}{cr}", part.lines[i + 1]));
                    oc += 1;
                    nc += 1;
                    // Its marker is written already.
                    kept = false;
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
    out.lines().map(str::trim).filter(|l| is_oid(l)).map(str::to_string).collect()
}

/// `git log` arguments that find commits whose whole message (subject and body) contains `q`,
/// case-insensitive and taken literally, on every branch.
fn grep_args(q: &str, max: usize) -> Vec<String> {
    vec!["log".into(), "--all".into(), "--regexp-ignore-case".into(), "--extended-regexp".into(), format!("--grep={}", grep_pattern(q)), "--format=%H".into(), format!("--max-count={max}")]
}

/// `q` as a literal, case-insensitive extended regex for `git log --grep`. The backend runs git
/// with LC_ALL=C, where `--regexp-ignore-case` folds ASCII letters only, so each non-ASCII
/// letter with an upper / lower pair becomes a group of both ("sửa" → "s(ử|Ử)a", "Đ" → "(đ|Đ)").
/// Groups, not brackets: in the C locale a bracket would match single bytes of the UTF-8.
fn grep_pattern(q: &str) -> String {
    let mut out = String::new();
    for c in q.chars() {
        if c.is_ascii() {
            if "\\.^$|?*+()[]{}".contains(c) {
                out.push('\\');
            }
            out.push(c);
            continue;
        }
        let (lo, up): (Vec<char>, Vec<char>) = (c.to_lowercase().collect(), c.to_uppercase().collect());
        match (lo.as_slice(), up.as_slice()) {
            ([l], [u]) if l != u => out.push_str(&format!("({l}|{u})")),
            _ => out.push(c),
        }
    }
    out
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
            diff_stale: false,
            pics: Pics::default(),
            ref_filter: String::new(),
            diff_ctx: 3,
            diff_ws: false,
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
            amend_msg: None,
            amend_oid: None,
            msg_amend: false,
            sent: None,
            marks: Default::default(),
            marks_staged: false,
            mark_anchor: None,
            narrow_refs: false,
            narrow_diff: false,
            file_click: false,
            review: None,
            merge: None,
            drag: None,
            drop_menu: None,
            git_dir: PathBuf::new(),
            deep: false,
            filter_at: 0.0,
            deep_req: None,
            deep_hits: None,
            compare: None,
            graph_view: (0.0, 0.0),
            graph_scroll: None,
            snap_err: None,
            path_req: None,
            path_hits: None,
            ab_req: None,
            ahead_behind: Default::default(),
            focus_filter: false,
            plan: None,
            steps: Default::default(),
            steps_total: 0,
            step: None,
            step_args: None,
            expect: None,
            rewrite: None,
            stuck: None,
            worktrees: Vec::new(),
            submodules: Vec::new(),
            sub_req: None,
            open_req: None,
            cc: CcHeader { ty: "feat".into(), ..Default::default() },
            tpl_ask: None,
            orphans: None,
            orphan_req: None,
            one_branch: false,
            reveal_next: None,
            reflog: None,
            draft_seen: (String::new(), String::new()),
            draft_at: None,
        };
        r.git_dir = git_dir(&r.path);
        r.refresh(ctx);
        r
    }

    /// What closing this tab would lose, if anything: a command still running, or merge editor
    /// choices not saved.
    fn close_risk(&self) -> Option<String> {
        if let Some((label, _)) = &self.op_req {
            Some(crate::i18n::tf(format!("{label} vẫn đang chạy. Đóng tab sẽ không dừng lệnh, nhưng kết quả và các bước còn lại sẽ không được xử lý.")))
        } else if !self.steps.is_empty() || self.stuck.is_some() {
            Some(crate::i18n::t("Một chuỗi lệnh git đang chạy dở; đóng tab sẽ bỏ các bước còn lại.").to_string())
        } else if self.merge.as_ref().is_some_and(crate::gitmerge::Merge::dirty) {
            Some(crate::i18n::t("Trình gộp 3 bên còn lựa chọn hoặc chỉnh sửa chưa lưu; chúng sẽ mất.").to_string())
        } else {
            None
        }
    }

    fn name(&self) -> String {
        PathBuf::from(&self.path).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| self.path.clone())
    }

    fn refresh(&mut self, ctx: &egui::Context) {
        self.snap_req = Some(backend::post(ctx, "/git/snapshot", json!({ "repo": self.path, "all": !self.one_branch, "limit": self.limit })));
        self.load_links(ctx);
    }

    /// Worktrees (from the git directory) and submodules (`.gitmodules`, then the commits the
    /// superproject records for them). Read only.
    fn load_links(&mut self, ctx: &egui::Context) {
        self.worktrees = list_worktrees(&self.git_dir);
        let known: std::collections::HashMap<String, String> = self.submodules.iter().filter_map(|s| s.sha.clone().map(|h| (s.path.clone(), h))).collect();
        self.submodules = parse_gitmodules(&std::fs::read_to_string(PathBuf::from(&self.path).join(".gitmodules")).unwrap_or_default());
        for s in &mut self.submodules {
            s.sha = known.get(&s.path).cloned();
            // Paths here passed safe_rel_path: they stay inside the repository.
            s.ready = PathBuf::from(&self.path).join(s.path.replace('/', "\\")).join(".git").exists();
        }
        if !self.submodules.is_empty() && self.sub_req.is_none() {
            let mut args: Vec<String> = vec!["ls-files".into(), "-s".into(), "-z".into(), "--".into()];
            args.extend(self.submodules.iter().map(|s| s.path.clone()));
            self.sub_req = Some(backend::post(ctx, "/git/exec", json!({ "repo": self.path, "args": args })));
        }
    }

    /// Why the unpushed commits cannot be rewritten now, if they cannot.
    fn plan_blocker(&self) -> Option<&'static str> {
        let Some(snap) = self.snap.as_ref() else { return Some(crate::i18n::t("Đang đọc repository…")) };
        let st = &snap["status"];
        if self.op_req.is_some() || !self.steps.is_empty() {
            Some(crate::i18n::t("Đang chạy…"))
        } else if st["head"].as_str().is_none() {
            Some(crate::i18n::t("Đang ở detached HEAD: checkout một branch trước."))
        } else if self.unborn() {
            Some(crate::i18n::t("Chưa có commit nào: tạo commit đầu tiên trước."))
        } else if op_state(&self.git_dir).is_some() || self.stuck.is_some() {
            Some(crate::i18n::t("Đang dở một merge / rebase / cherry-pick: xong hoặc huỷ nó trước."))
        } else if !st["staged"].as_array().is_none_or(Vec::is_empty) || st["unstaged"].as_array().is_some_and(|a| a.iter().any(|f| !f["untracked"].as_bool().unwrap_or(false))) {
            Some(crate::i18n::t("Có thay đổi chưa commit: commit hoặc stash trước."))
        } else {
            None
        }
    }

    /// Runs a quick git command and waits for its output.
    fn run(&self, args: &[&str]) -> Result<String, String> {
        let a: Vec<String> = args.iter().map(|s| s.to_string()).collect();
        match devsuite_server::git::run_git(&self.path, &a, None) {
            Ok(o) if o.code == 0 => Ok(o.stdout),
            Ok(o) => Err(o.stderr.trim().to_string()),
            Err(e) => Err(e.to_string()),
        }
    }

    /// Checked again right before a planned rewrite starts, straight from git rather than the
    /// last snapshot: the branch may have moved, or files been edited, while the plan was open.
    fn rewrite_guard(&self, branch: &str, orig: &str) -> Result<(), String> {
        if let Some(why) = self.plan_blocker() {
            return Err(why.to_string());
        }
        let run = |args: &[&str]| self.run(args);
        let head = run(&["rev-parse", "HEAD"])?;
        let at = run(&["symbolic-ref", "-q", "--short", "HEAD"]).unwrap_or_default();
        let status = run(&["status", "--porcelain", "--untracked-files=no"])?;
        rewrite_check(head.trim(), at.trim(), status.as_str(), branch, orig, op_state(&self.git_dir).is_some()).map_err(str::to_string)
    }

    /// Opens the plan for the current branch's unpushed commits (loads them first).
    fn open_plan(&mut self, ctx: &egui::Context) {
        if let Some(why) = self.plan_blocker() {
            kit::toast(ctx, kit::Kind::Error, why);
            return;
        }
        let branch = self.head_name();
        let orig = self.snap.as_ref().and_then(|s| s["status"]["oid"].as_str()).unwrap_or("").to_string();
        let args: Vec<String> = vec!["log".into(), PLAN_LOG_FORMAT.into(), format!("--max-count={}", PLAN_MAX + 1), "HEAD".into(), "--not".into(), "--remotes".into(), "--".into()];
        let req = backend::post(ctx, "/git/exec", json!({ "repo": self.path, "args": args }));
        self.plan = Some(RewritePlan { branch, orig, base: String::new(), items: Vec::new(), order: Vec::new(), req: Some(req), error: None });
    }

    /// Starts a multi-step run; each step runs after the one before succeeds.
    fn start_steps(&mut self, ctx: &egui::Context, steps: Vec<Step>, rewrite: Option<(String, String)>) {
        if self.op_req.is_some() {
            kit::toast(ctx, kit::Kind::Error, crate::i18n::t("Đang chạy…"));
            return;
        }
        self.plan = None;
        // Cancelling a stopped rewrite keeps it until its last step succeeded (see `poll`).
        if rewrite.is_some() {
            self.stuck = None;
        }
        self.steps_total = steps.len();
        self.expect = rewrite.as_ref().and_then(|_| rewrite_expect(&steps));
        self.step_args = None;
        self.steps = steps.into();
        self.rewrite = rewrite;
        self.next_step(ctx);
    }

    /// "Continue" of a stopped merge / rebase / cherry-pick / revert that is not one of our own
    /// rewrites. Where git would drop message lines starting with "#", the commit is made first.
    fn continue_op(&mut self, ctx: &egui::Context, name: &str, cmd: &str) {
        if cmd == "merge" {
            match std::fs::read_to_string(self.git_dir.join("MERGE_MSG")).ok().and_then(|m| without_conflicts(&m)) {
                Some(m) => self.git_input(ctx, "Merge", &["commit", "-F", "-"], Some(m)),
                None => self.git(ctx, "Merge", &["commit", "--no-edit"]),
            }
            return;
        }
        let args = ["-c", "core.editor=true", cmd, "--continue"];
        let Some(commit) = self.keep_message(cmd) else {
            self.git(ctx, name, &args);
            return;
        };
        let mut steps: Vec<Step> = vec![(name.to_string(), commit, None)];
        // A rebase goes on. So do several picks, but not after the last one: its commit ends them,
        // and "--continue" would fail although all is done.
        if cmd == "rebase" || std::fs::read_to_string(self.git_dir.join("sequencer").join("todo")).is_ok_and(|t| picks_left(&t) > 1) {
            steps.push((name.to_string(), args.iter().map(|a| a.to_string()).collect(), None));
        }
        self.start_steps(ctx, steps, None);
    }

    /// A rebase or a history rewrite is running: git's "ours" is then the branch the commits go
    /// onto, "theirs" the user's own commit.
    fn rebasing(&self) -> bool {
        self.stuck.is_some() || matches!(op_state(&self.git_dir), Some((_, "rebase")))
    }

    /// Opens the list of where HEAD was.
    fn open_reflog(&mut self, ctx: &egui::Context) {
        let req = backend::post(ctx, "/git/exec", json!({ "repo": self.path, "args": REFLOG_ARGS }));
        self.reflog = Some(RefLog { req: Some(req), items: Vec::new(), error: None });
    }

    /// Shows commit `sha` in the graph, back from a review, comparison, file view or merge.
    fn jump_to(&mut self, ctx: &egui::Context, sha: &str) {
        if !self.leave_merge(ctx) {
            return;
        }
        self.narrow_refs = false;
        self.review = None;
        self.compare = None;
        self.view = None;
        self.select(ctx, sha);
        self.reveal(ctx, sha);
    }

    /// The commit to make before `<cmd> --continue` so the message stays whole, when that is needed.
    fn keep_message(&self, cmd: &str) -> Option<Vec<String>> {
        let rb = self.git_dir.join("rebase-merge");
        let rev = match cmd {
            "cherry-pick" => "CHERRY_PICK_HEAD",
            // Stopped on a plain pick: not on "edit", nor inside a squash / fixup.
            "rebase" if rb.join("stopped-sha").exists() && !rb.join("amend").exists() && !rb.join("current-fixups").exists() => "REBASE_HEAD",
            _ => return None,
        };
        let st = &self.snap.as_ref()?["status"];
        // Nothing staged (committed by hand already), or edits git wants staged first: its own words.
        if st["staged"].as_array().is_none_or(Vec::is_empty) || st["unstaged"].as_array().is_some_and(|a| a.iter().any(|f| !f["untracked"].as_bool().unwrap_or(false))) {
            return None;
        }
        let orig = self.run(&["log", "-1", "--no-show-signature", "--format=%B", rev]).ok()?;
        let msg = std::fs::read_to_string(self.git_dir.join("MERGE_MSG")).ok()?;
        message_at_risk(&msg, &orig).then(|| keep_message_args(rev))
    }

    /// Unticks Amend and takes the last commit's message out again if it was not touched.
    fn drop_amend(&mut self) {
        self.amend = false;
        self.amend_oid = None;
        if std::mem::take(&mut self.msg_amend) {
            self.msg_req = None;
        }
        if self.amend_msg.take().is_some_and(|m| m.0 == self.message && m.1 == self.description) {
            self.message.clear();
            self.description.clear();
        }
    }

    /// Goes on with a stopped rewrite: the failed step is finished or run again, never skipped.
    fn resume_rewrite(&mut self, ctx: &egui::Context) {
        if self.op_req.is_some() {
            kit::toast(ctx, kit::Kind::Error, crate::i18n::t("Đang chạy…"));
            return;
        }
        let Some(s) = self.stuck.take() else { return };
        let args = &s.failed.1;
        let last = args.iter().any(|a| a == "-B");
        let now = self.run(&["rev-parse", "HEAD"]).unwrap_or_default().trim().to_string();
        let moved = now != s.head && self.run(&["rev-parse", "HEAD^"]).is_ok_and(|x| x.trim() == s.head);
        let on_branch = self.run(&["symbolic-ref", "-q", "HEAD"]).is_ok();
        // Another branch or commit checked out meanwhile: the steps would rewrite that one.
        if now.is_empty() || (on_branch && (!last || now != s.head)) || (args[0] == "cherry-pick" && now != s.head && !moved) {
            let why = crate::i18n::tf(format!("HEAD đã chuyển đi nơi khác từ lúc dừng nên không tiếp tục được. Huỷ để quay về {}.", s.branch));
            kit::toast(ctx, kit::Kind::Error, why.clone());
            self.output = Some((why, true));
            self.stuck = Some(s);
            return;
        }
        let picking = self.picking(args);
        let clean = self.run(&["status", "--porcelain", "--untracked-files=no"]).is_ok_and(|o| o.trim().is_empty());
        let how = resume_how(args, picking, clean, s.started, moved);
        let mut steps = s.rest;
        if how != Resume::Next {
            steps.insert(0, s.failed);
        }
        self.plan = None;
        self.steps_total = steps.len();
        self.steps = steps.into();
        self.rewrite = Some((s.branch, s.orig));
        self.expect = s.expect;
        self.step_args = resume_args(how);
        self.next_step(ctx);
    }

    /// A step failed: what is left is kept for "continue". Nothing is, when not even the first
    /// checkout happened.
    fn stop_steps(&mut self) {
        let rest: Vec<Step> = self.steps.drain(..).collect();
        self.steps_total = 0;
        self.step_args = None;
        let (rewrite, step, expect) = (self.rewrite.take(), self.step.take(), self.expect.take());
        let (Some((branch, orig)), Some(failed)) = (rewrite, step) else { return };
        if failed.1.iter().any(|a| a == "--detach") && self.run(&["symbolic-ref", "-q", "HEAD"]).is_ok() {
            return;
        }
        let head = self.run(&["rev-parse", "HEAD"]).unwrap_or_default().trim().to_string();
        let started = self.picking(&failed.1) || self.run(&["ls-files", "-u"]).is_ok_and(|o| !o.trim().is_empty());
        self.stuck = Some(Stuck { branch, orig, failed, rest, head, started, undone: false, expect });
    }

    /// git is in the middle of the pick `args` runs.
    fn picking(&self, args: &[String]) -> bool {
        std::fs::read_to_string(self.git_dir.join("CHERRY_PICK_HEAD")).is_ok_and(|h| Some(h.trim()) == args.last().map(String::as_str))
    }

    /// Before the branch moves to what the rewrite built: all of its commits are there, and the
    /// branch is still where the rewrite found it.
    fn check_built(&self) -> Result<(), String> {
        let (Some((branch, orig)), Some((base, want))) = (&self.rewrite, &self.expect) else { return Ok(()) };
        let got = self.run(&["rev-list", "--count", &format!("{base}..HEAD")])?;
        let got = got.trim();
        if got != want.to_string() {
            return Err(crate::i18n::tf(format!("Bản viết lại có {got} commit thay vì {want} như kế hoạch nên {branch} chưa bị đổi. Huỷ để quay về {branch}.")));
        }
        let tip = self.run(&["rev-parse", &format!("refs/heads/{branch}")])?;
        let head = self.run(&["rev-parse", "HEAD"])?;
        // Already at HEAD: the last step ran, only a hook after it failed.
        if tip.trim() != orig && tip.trim() != head.trim() {
            return Err(crate::i18n::tf(format!("{branch} đã đổi từ lúc bắt đầu viết lại nên không bị ghi đè. Huỷ để quay về {branch}.")));
        }
        Ok(())
    }

    fn next_step(&mut self, ctx: &egui::Context) {
        let Some(step) = self.steps.pop_front() else { return };
        self.step = Some(step.clone());
        let (label, args, input) = step;
        if args.iter().any(|a| a == "-B") {
            if let Err(why) = self.check_built() {
                self.stop_steps();
                kit::toast(ctx, kit::Kind::Error, why.clone());
                self.output = Some((why, true));
                self.refresh(ctx);
                return;
            }
        }
        let (args, input) = match self.step_args.take() {
            Some(a) => (a, None),
            None => (args, input),
        };
        let n = self.steps_total - self.steps.len();
        let label = if self.steps_total > 1 { format!("{label} {n}/{}", self.steps_total) } else { label };
        let a: Vec<&str> = args.iter().map(String::as_str).collect();
        self.git_input(ctx, &label, &a, input);
    }

    /// The confirmation for reverting / cherry-picking `sha`: a merge commit asks which parent
    /// is the mainline.
    fn pick_prompt(&self, op: &'static str, sha: &str, subject: &str) -> Prompt {
        let head = self.head_name();
        let rows = self.snap.as_ref().and_then(|s| s["rows"].as_array());
        let parents: Vec<String> = rows.and_then(|a| a.iter().find(|r| r["sha"] == sha)).and_then(|r| r["parents"].as_array()).map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect()).unwrap_or_default();
        if parents.len() > 1 {
            let by_sha = self.snap.as_ref().map(|s| s["refs"]["bySha"].clone()).unwrap_or(Value::Null);
            let labels = parents
                .iter()
                .enumerate()
                .map(|(i, ps)| {
                    let subj = rows.and_then(|a| a.iter().find(|r| r["sha"] == ps.as_str())).and_then(|r| r["subject"].as_str()).unwrap_or("");
                    let refs: Vec<String> = by_sha.get(ps).and_then(Value::as_array).map(|a| a.iter().filter_map(|t| t["name"].as_str()).map(str::to_string).collect()).unwrap_or_default();
                    parent_label(i + 1, ps, &refs, subj)
                })
                .collect();
            return Prompt::new(PKind::Mainline { op, sha: sha.to_string(), subject: subject.to_string(), parents: labels });
        }
        if op == "revert" {
            Prompt::confirm(crate::i18n::tf(format!("Tạo commit đảo ngược {} \"{}\" trên {head}?", short(sha), subject)), "Revert", &["revert", "--no-edit", sha])
        } else {
            Prompt::confirm(crate::i18n::tf(format!("Cherry-pick {} \"{}\" vào {head}?", short(sha), subject)), "Cherry-pick", &["cherry-pick", sha])
        }
    }

    fn select(&mut self, ctx: &egui::Context, sha: &str) {
        self.selected = Some(sha.to_string());
        self.diff_sel = None;
        self.diff = None;
        self.diff_req = None;
        self.picked.clear();
        self.anchor = None;
        self.detail = None;
        self.detail_req = None;
        if sha != "WIP" {
            let stash = self.snap.as_ref().and_then(|s| s["refs"]["stashes"].as_array()).is_some_and(|a| a.iter().any(|x| x["sha"] == sha));
            self.detail_req = Some(backend::post(ctx, "/git/commit", json!({ "repo": self.path, "sha": sha, "stash": stash })));
        }
    }

    /// The name before a rename of the file `sel` shows, from the loaded commit or status.
    fn orig_of(&self, sel: &DiffSel) -> Option<String> {
        let (files, path) = match sel {
            DiffSel::Commit { sha, path, .. } => (&self.detail.as_ref().filter(|d| d["sha"] == sha.as_str())?["files"], path),
            DiffSel::Staged { path } => (&self.snap.as_ref()?["status"]["staged"], path),
            DiffSel::Range { orig, .. } => return orig.clone(),
            DiffSel::Unstaged { .. } => return None,
        };
        files.as_array()?.iter().find(|f| f["path"] == path.as_str())?["orig"].as_str().map(str::to_string)
    }

    /// Reads both sides of the picture on its own thread.
    fn load_pics(&mut self, ctx: &egui::Context) {
        let Some(sel) = &self.diff_sel else { return };
        let (repo, ctx, src) = (self.path.clone(), ctx.clone(), pic_sources(sel, self.orig_of(sel).as_deref()));
        let (tx, rx) = std::sync::mpsc::channel();
        self.pics.req = Some(rx);
        std::thread::spawn(move || {
            let _ = tx.send(src.map(|s| s.and_then(|s| load_pic(&repo, &s))));
            ctx.request_repaint();
        });
    }

    /// Shows the diff `sel`. The same one again (a refresh, another number of context lines)
    /// stays on screen until the new one is read, with the picked lines if nothing changed.
    fn show_diff(&mut self, ctx: &egui::Context, sel: DiffSel) {
        let same = self.diff.is_some() && self.diff_sel.as_ref() == Some(&sel);
        // Both names of a renamed file: with the new one alone git shows a whole new file.
        let orig = self.orig_of(&sel).map(|o| lit(&o));
        let mut args: Vec<String> = match &sel {
            DiffSel::Commit { sha, base: Some(b), path } => vec!["diff".into(), "-M".into(), b.clone(), sha.clone(), "--".into(), lit(path)],
            DiffSel::Commit { sha, base: None, path } => vec!["show".into(), "--format=".into(), sha.clone(), "--".into(), lit(path)],
            DiffSel::Unstaged { path, untracked: true } => vec!["diff".into(), "--no-index".into(), "--".into(), "/dev/null".into(), path.clone()],
            DiffSel::Unstaged { path, .. } => vec!["diff".into(), "--".into(), lit(path)],
            DiffSel::Staged { path } => vec!["diff".into(), "--cached".into(), "-M".into(), "--".into(), lit(path)],
            DiffSel::Range { spec, path, .. } => {
                let mut a: Vec<String> = vec!["diff".into(), "-M".into(), "--no-color".into()];
                a.extend(spec.iter().cloned());
                a.push("--".into());
                a.push(lit(path));
                a
            }
        };
        args.extend(orig);
        // Right after the subcommand, before any revision or "--".
        let ws = self.diff_ws && !diff_sel_patches(&sel);
        args.splice(1..1, diff_opt_args(self.diff_ctx, ws));
        self.diff_sel = Some(sel);
        if !same {
            self.diff = None;
            self.pics = Pics::default();
            self.picked.clear();
            self.anchor = None;
        }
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
        self.msg_amend = false;
        self.msg_req = Some(backend::post(ctx, "/git/commit", json!({ "repo": self.path, "sha": sha })));
    }

    /// Undoes the last commit and keeps its changes staged (`reset --soft HEAD~1`); its message
    /// comes back into the commit box. Asks first when the commit is already on the upstream.
    fn undo_commit(&mut self, ctx: &egui::Context) {
        let st = self.snap.as_ref().map(|s| s["status"].clone()).unwrap_or(Value::Null);
        let pushed = st["upstream"].is_string() && st["ahead"].as_u64() == Some(0);
        let label = crate::i18n::t("Hoàn tác commit");
        match undo_warning(pushed, self.head_is_merge()) {
            Some(text) => self.prompt = Some(Prompt::confirm(text, label, &["reset", "--soft", "HEAD~1"])),
            None => self.git(ctx, label, &["reset", "--soft", "HEAD~1"]),
        }
    }

    /// HEAD is a merge commit (more than one parent among the loaded rows).
    fn head_is_merge(&self) -> bool {
        let Some(s) = self.snap.as_ref() else { return false };
        let Some(oid) = s["status"]["oid"].as_str() else { return false };
        s["rows"].as_array().and_then(|a| a.iter().find(|r| r["sha"] == oid)).and_then(|r| r["parents"].as_array()).is_some_and(|p| p.len() > 1)
    }

    /// The stash entry with this commit SHA: (ref like "stash@{0}", message).
    fn stash_of(&self, sha: &str) -> Option<(String, String)> {
        let a = self.snap.as_ref()?["refs"]["stashes"].as_array()?;
        a.iter().find(|x| x["sha"] == sha).map(|x| (x["ref"].as_str().unwrap_or("").to_string(), x["msg"].as_str().unwrap_or("").to_string()))
    }

    /// Opens the comparison of `a` with `b` (empty = the working tree).
    fn start_compare(&mut self, ctx: &egui::Context, a: String, b: String, three_dot: bool) {
        if !self.leave_merge(ctx) {
            return;
        }
        self.narrow_refs = false;
        self.view = None;
        self.review = None;
        self.diff_sel = None;
        self.diff = None;
        self.diff_req = None;
        let (edit_a, edit_b) = (a.clone(), b.clone());
        let mut c = Compare { a, b, three_dot, files_req: None, num_req: None, log_req: None, files: None, stats: Default::default(), commits: None, error: None, sel: None, reveal: false, tab: 0, edit_a, edit_b };
        if !rev_ok(&c.a) || !(c.b.is_empty() || rev_ok(&c.b)) {
            c.error = Some(crate::i18n::t("Revision không hợp lệ.").to_string());
            self.compare = Some(c);
            return;
        }
        let spec = c.spec();
        let diff = |extra: &[&str]| {
            let mut a: Vec<String> = vec!["diff".into(), "-M".into(), "--no-color".into()];
            a.extend(extra.iter().map(|s| s.to_string()));
            a.extend(spec.iter().cloned());
            a.push("--".into());
            a
        };
        c.files_req = Some(backend::post(ctx, "/git/exec", json!({ "repo": self.path, "args": diff(&["--name-status", "-z"]) })));
        c.num_req = Some(backend::post(ctx, "/git/exec", json!({ "repo": self.path, "args": diff(&["--numstat", "-z"]) })));
        let tip = if c.b.is_empty() { "HEAD".to_string() } else { c.b.clone() };
        let log: Vec<String> = vec!["log".into(), "--left-right".into(), "--max-count=1000".into(), CMP_LOG_FORMAT.into(), format!("{}...{tip}", c.a), "--".into()];
        c.log_req = Some(backend::post(ctx, "/git/exec", json!({ "repo": self.path, "args": log })));
        self.compare = Some(c);
    }

    /// Scrolls the graph so this commit's row shows (when the list is not filtered). One that is
    /// not on the current branch brings the other branches back.
    fn reveal(&mut self, ctx: &egui::Context, sha: &str) {
        let k = self.snap.as_ref().and_then(|s| s["rows"].as_array()).and_then(|a| a.iter().position(|r| r["sha"] == sha));
        if k.is_none() && self.one_branch && is_oid(sha) && self.stash_of(sha).is_none() {
            self.one_branch = false;
            self.reveal_next = Some(sha.to_string());
            kit::toast(ctx, kit::Kind::Info, crate::i18n::t("Commit này không thuộc branch hiện tại: đồ thị hiện lại mọi branch."));
            self.refresh(ctx);
            return;
        }
        let Some(k) = k.filter(|_| self.filter.trim().is_empty()) else { return };
        let (off, h) = self.graph_view;
        if scroll_for_row(off, h, k as f32 * ROW_H, ROW_H).is_some() {
            self.graph_scroll = Some((k as f32 * ROW_H - h / 2.0).max(0.0));
        }
    }

    /// Picks HEAD's commit and scrolls the graph to it, back from a review, comparison or file
    /// view. A filter is cleared first: it could hide HEAD's row.
    fn goto_head(&mut self, ctx: &egui::Context) {
        if self.refuse(ctx, HeadOp::NewRef) {
            return;
        }
        let Some(oid) = self.snap.as_ref().and_then(|s| s["status"]["oid"].as_str()).filter(|o| is_oid(o)).map(str::to_string) else { return };
        // Those show a diff of their own in the same pane: the commit is read again after them.
        let other = self.review.is_some() || self.compare.is_some() || self.view.is_some();
        self.review = None;
        self.compare = None;
        self.view = None;
        self.narrow_refs = false;
        self.filter.clear();
        if other || self.selected.as_deref() != Some(oid.as_str()) {
            self.select(ctx, &oid);
        }
        self.reveal(ctx, &oid);
    }

    fn rerun_compare(&mut self, ctx: &egui::Context) {
        if let Some(c) = self.compare.as_ref() {
            let (a, b, t) = (c.a.clone(), c.b.clone(), c.three_dot);
            self.start_compare(ctx, a, b, t);
        }
    }

    /// Shows one file of the comparison in the diff pane.
    fn compare_file(&mut self, ctx: &egui::Context, path: String, orig: Option<String>) {
        let Some(c) = self.compare.as_mut() else { return };
        c.sel = Some(path.clone());
        let spec = c.spec();
        self.show_diff(ctx, DiffSel::Range { spec, path, orig });
    }

    /// HEAD has a parent, so the last commit can be undone.
    fn can_undo(&self) -> bool {
        let Some(s) = self.snap.as_ref() else { return false };
        let Some(oid) = s["status"]["oid"].as_str().filter(|o| is_oid(o)) else { return false };
        // Not among the loaded rows: let git decide.
        s["rows"].as_array().and_then(|a| a.iter().find(|r| r["sha"] == oid)).is_none_or(|r| r["parents"].as_array().is_some_and(|p| !p.is_empty()))
    }

    fn open_merge(&mut self, path: &str) {
        match crate::gitmerge::Merge::open(&self.path, path) {
            Ok(mut m) => {
                m.rebase = self.rebasing();
                self.merge = Some(m);
                // In a narrow pane the sidebar would hide it.
                self.narrow_refs = false;
                self.review = None;
                self.compare = None;
            }
            Err(e) => self.output = Some((e, true)),
        }
    }

    fn first_conflict(&self) -> Option<String> {
        let st = &self.snap.as_ref()?["status"];
        ["unstaged", "staged"].iter().flat_map(|k| st[*k].as_array().into_iter().flatten()).find(|f| f["conflict"].as_bool().unwrap_or(false)).and_then(|f| f["path"].as_str()).map(str::to_string)
    }

    fn open_view(&mut self, ctx: &egui::Context, kind: ViewKind, path: String) {
        self.open_view_at(ctx, kind, path, None);
    }

    /// File history (`git log --follow`), or blame at `rev` (None = the working tree).
    fn open_view_at(&mut self, ctx: &egui::Context, kind: ViewKind, path: String, rev: Option<String>) {
        let req = match kind {
            ViewKind::History => backend::post(ctx, "/git/history", json!({ "repo": self.path, "path": path })),
            ViewKind::Blame => backend::post(ctx, "/git/blame", json!({ "repo": self.path, "path": path, "rev": rev })),
        };
        self.review = None;
        self.compare = None;
        self.view = Some(FileView { kind, now: path.clone(), path, rev, before: None, req: Some(req), data: None, error: None, sel: None });
        self.diff_sel = None;
        self.diff = None;
        self.diff_req = None;
    }

    /// `open_view_at` from an open view: `path` may be an older name of the same file.
    fn reopen_view(&mut self, ctx: &egui::Context, kind: ViewKind, path: String, rev: Option<String>) {
        let now = self.view.as_ref().map(|v| v.now.clone());
        self.open_view_at(ctx, kind, path, rev);
        if let (Some(v), Some(now)) = (self.view.as_mut(), now) {
            v.now = now;
        }
    }

    /// Before something else takes the place of the three-way merge editor: closes it, or says
    /// why not (false) when it holds choices or edits not saved yet.
    fn leave_merge(&mut self, ctx: &egui::Context) -> bool {
        if self.merge.as_ref().is_some_and(crate::gitmerge::Merge::dirty) {
            kit::toast(ctx, kit::Kind::Info, crate::i18n::t("Trình gộp 3 bên còn thay đổi chưa lưu: lưu hoặc quay lại trước."));
            return false;
        }
        self.merge = None;
        true
    }

    /// Opens the review view comparing `head` (empty = working tree) with `base`.
    fn start_review(&mut self, ctx: &egui::Context, base: String, head: String) {
        if !self.leave_merge(ctx) {
            return;
        }
        self.narrow_refs = false;
        self.view = None;
        self.compare = None;
        self.diff_sel = None;
        self.diff = None;
        self.diff_req = None;
        let mut r = Review::new(base, head);
        r.req = Some(backend::post(ctx, "/git/review", json!({ "repo": self.path, "base": r.base, "head": r.head })));
        self.review = Some(r);
    }

    /// Runs the review again; `keep` (the same two sides, run again) keeps the files ticked as
    /// viewed and the file shown.
    fn rerun_review(&mut self, ctx: &egui::Context, keep: bool) {
        if let Some(r) = self.review.as_ref() {
            let (b, h) = (r.base.clone(), r.head.clone());
            let kept = keep.then(|| (r.viewed.clone(), r.sel.clone()));
            self.start_review(ctx, b, h);
            if let (Some(n), Some((viewed, sel))) = (self.review.as_mut(), kept) {
                n.viewed = viewed;
                n.sel = sel;
            }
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

    /// HEAD's state from the last snapshot; None while there is none.
    fn head_state(&self) -> Option<HeadState> {
        let s = self.snap.as_ref()?;
        let st = &s["status"];
        let oid = st["oid"].as_str().unwrap_or("");
        Some(HeadState {
            unborn: oid == "(initial)",
            detached: st["head"].as_str().is_none() && !oid.is_empty() && oid != "(initial)",
            upstream: st["upstream"].as_str().is_some_and(|u| !u.is_empty()),
            remote: !self.remote_names().is_empty(),
        })
    }

    /// Why `op` cannot run now (see `head_blocker`); None before the first snapshot.
    fn blocker(&self, op: HeadOp) -> Option<&'static str> {
        self.head_state().and_then(|s| head_blocker(op, s))
    }

    fn detached(&self) -> bool {
        self.head_state().is_some_and(|s| s.detached)
    }

    fn unborn(&self) -> bool {
        self.head_state().is_some_and(|s| s.unborn)
    }

    /// The warning before leaving a detached HEAD with commits on no branch, if there are some.
    fn leave_warning(&self) -> Option<String> {
        if !self.detached() {
            return None;
        }
        let oid = self.snap.as_ref().and_then(|s| s["status"]["oid"].as_str()).unwrap_or("");
        orphan_warning(self.orphans.unwrap_or(0), oid)
    }

    /// Runs a `git checkout …`, asking first when it would leave commits made in a detached
    /// HEAD on no branch.
    fn checkout(&mut self, ctx: &egui::Context, args: &[&str]) {
        match self.leave_warning() {
            Some(text) => self.prompt = Some(Prompt::confirm(text, "Checkout", args)),
            None => self.git(ctx, "Checkout", args),
        }
    }

    /// The configured remotes (`git remote`), then any other remote seen only in branch names.
    fn remote_names(&self) -> Vec<String> {
        let Some(s) = self.snap.as_ref() else { return Vec::new() };
        let mut v: Vec<String> = s["refs"]["remoteNames"].as_array().into_iter().flatten().filter_map(Value::as_str).map(str::to_string).collect();
        for n in remote_branch_names(s) {
            if let Some((r, _)) = n.split_once('/') {
                if !v.iter().any(|x| x == r) {
                    v.push(r.to_string());
                }
            }
        }
        v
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

    /// The remote to push to (for push -u and remote deletes): origin, else the first configured
    /// one, also one added but never fetched (it has no remote branches yet).
    fn remote(&self) -> String {
        pick_remote(&self.remote_names())
    }

    /// The URL of the remote the current branch tracks (else `remote()`), read from the local
    /// config (`git remote get-url`, no network).
    fn remote_url(&self) -> Option<String> {
        let names = self.remote_names();
        let tracked = self.snap.as_ref().and_then(|s| s["status"]["upstream"].as_str()).and_then(|u| names.iter().find(|n| u.strip_prefix(n.as_str()).is_some_and(|r| r.starts_with('/'))).cloned());
        let name = tracked.unwrap_or_else(|| self.remote());
        let out = devsuite_server::git::run_git(&self.path, &["remote".into(), "get-url".into(), "--".into(), name], None).ok()?;
        let url = out.stdout.trim();
        (out.code == 0 && !url.is_empty()).then(|| url.to_string())
    }

    /// Opens commit `sha` on the remote's website, or says why it cannot.
    fn open_on_web(&self, ctx: &egui::Context, sha: &str) {
        match self.remote_url().and_then(|u| web_commit_url(&u, sha)) {
            Some(url) => ctx.open_url(egui::OpenUrl::new_tab(url)),
            None => kit::toast(ctx, kit::Kind::Error, crate::i18n::t("Remote không có trang web nhận ra được (GitHub, GitLab, Bitbucket, Azure DevOps, Gitea).")),
        }
    }

    /// When `op` cannot run now: says why in a toast and returns true (for shortcuts and menu
    /// rows that cannot be greyed out).
    fn refuse(&self, ctx: &egui::Context, op: HeadOp) -> bool {
        let why = self.blocker(op);
        if let Some(w) = why {
            kit::toast(ctx, kit::Kind::Error, w);
        }
        why.is_some()
    }

    /// Whether `reference` still is the stash `sha`: a stash made or dropped elsewhere since the
    /// last refresh moves the numbers. If not, says so and reads the repository again.
    fn stash_still(&mut self, ctx: &egui::Context, reference: &str, sha: &str) -> bool {
        let same = stash_is(&self.path, reference, sha);
        if !same {
            kit::toast(ctx, kit::Kind::Error, crate::i18n::tf(format!("Danh sách stash đã thay đổi: {reference} không còn là stash đã chọn. Chưa chạy gì; hãy chọn lại.")));
            self.refresh(ctx);
        }
        same
    }

    /// `git stash <op> <reference>`, only while that is still the stash `sha`.
    fn stash_run(&mut self, ctx: &egui::Context, op: &str, reference: &str, sha: &str) {
        if self.op_req.is_some() || self.stash_still(ctx, reference, sha) {
            self.git(ctx, &format!("Stash {op}"), &["stash", op, reference]);
        }
    }

    /// Pops the newest stash of the list on screen.
    fn stash_pop_newest(&mut self, ctx: &egui::Context) {
        let first = self.snap.as_ref().and_then(|s| s["refs"]["stashes"].as_array()).and_then(|a| a.first()).map(|x| (x["ref"].as_str().unwrap_or("").to_string(), x["sha"].as_str().unwrap_or("").to_string()));
        if let Some((reference, sha)) = first {
            self.stash_run(ctx, "pop", &reference, &sha);
        }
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
        self.path_search(ctx);
        let q = parse_query(&self.filter).text;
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

    /// The `path:` part of the filter: the commits touching a matching path (`git log -- <path>`),
    /// searched once the filter has rested, one search at a time like `deep_search`.
    fn path_search(&mut self, ctx: &egui::Context) {
        let Some(part) = parse_query(&self.filter).path else { return };
        if self.path_req.is_some() || self.path_hits.as_ref().is_some_and(|(h, _)| *h == part) {
            return;
        }
        let wait = 0.35 - (ctx.input(|i| i.time) - self.filter_at);
        if wait > 0.0 {
            ctx.request_repaint_after(std::time::Duration::from_secs_f64(wait));
            return;
        }
        let req = backend::post(ctx, "/git/exec", json!({ "repo": self.path, "args": path_args(&part, 5000) }));
        self.path_req = Some((part, req));
    }

    /// Asks before pushing the current branch: where to and how many commits.
    fn confirm_push(&mut self) {
        let st = self.snap.as_ref().map(|s| s["status"].clone()).unwrap_or(Value::Null);
        let head = self.head_name();
        let remote = self.remote();
        let up = st["upstream"].as_str().map(str::to_string);
        let text = push_confirm_text(&head, up.as_deref(), st["ahead"].as_u64().unwrap_or(0), &remote);
        self.prompt = Some(match up {
            Some(_) => Prompt::confirm(text, "Push", &["push"]),
            None => Prompt::confirm(text, "Push", &["push", "-u", &remote, "HEAD"]),
        });
    }

    /// Reads how far each branch is ahead of / behind HEAD. Older git (before 2.41) has no
    /// `%(ahead-behind)`: then the hover text simply leaves it out.
    fn load_ahead_behind(&mut self, ctx: &egui::Context) {
        let args = ["for-each-ref", "--format=%(refname:short)%09%(ahead-behind:HEAD)", "refs/heads", "refs/remotes"];
        self.ab_req = Some(backend::post(ctx, "/git/exec", json!({ "repo": self.path, "args": args })));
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
        let found = self.path_req.as_ref().and_then(|(q, p)| p.poll().map(|r| (q.clone(), r)));
        if let Some((q, r)) = found {
            self.path_req = None;
            let hits = match r {
                Ok(v) if v["code"].as_i64() == Some(0) => parse_shas(v["stdout"].as_str().unwrap_or("")),
                Ok(v) => {
                    self.output = Some((crate::i18n::tf(format!("Tìm theo đường dẫn lỗi: {}", v["stderr"].as_str().unwrap_or("").trim())), true));
                    Default::default()
                }
                Err(e) => {
                    self.output = Some((crate::i18n::tf(format!("Tìm theo đường dẫn lỗi: {e}")), true));
                    Default::default()
                }
            };
            self.path_hits = Some((q, hits));
        }
        if let Some(r) = self.sub_req.as_ref().and_then(Pending::poll) {
            self.sub_req = None;
            let links = r.ok().filter(|v| v["code"].as_i64() == Some(0)).map(|v| parse_gitlinks(v["stdout"].as_str().unwrap_or(""))).unwrap_or_default();
            for s in &mut self.submodules {
                s.sha = links.get(&s.path).cloned();
            }
        }
        if let Some(pl) = self.plan.as_mut() {
            if let Some(r) = pl.req.as_ref().and_then(Pending::poll) {
                pl.req = None;
                let commits = match r {
                    Ok(v) if v["code"].as_i64() == Some(0) => Ok(parse_plan_log(v["stdout"].as_str().unwrap_or(""))),
                    Ok(v) => Err(v["stderr"].as_str().unwrap_or("").trim().to_string()),
                    Err(e) => Err(e),
                };
                match commits.and_then(plan_from_log) {
                    Ok((base, commits)) => {
                        pl.base = base;
                        pl.order = commits.iter().map(|c| c.sha.clone()).collect();
                        pl.items = commits.into_iter().map(|c| PlanItem { msg: c.msg.clone(), c, act: PlanAct::Pick }).collect();
                    }
                    Err(e) => pl.error = Some(e),
                }
            }
        }
        if let Some(l) = self.reflog.as_mut() {
            if let Some(r) = l.req.as_ref().and_then(Pending::poll) {
                l.req = None;
                match r {
                    Ok(v) if v["code"].as_i64() == Some(0) => l.items = parse_reflog(v["stdout"].as_str().unwrap_or("")),
                    Ok(v) => l.error = Some(v["stderr"].as_str().unwrap_or("").trim().to_string()),
                    Err(e) => l.error = Some(e),
                }
            }
        }
        if let Some(r) = self.orphan_req.as_ref().and_then(Pending::poll) {
            self.orphan_req = None;
            self.orphans = r.ok().filter(|v| v["code"].as_i64() == Some(0)).and_then(|v| v["stdout"].as_str().and_then(|s| s.trim().parse().ok()));
        }
        if let Some(r) = self.ab_req.as_ref().and_then(Pending::poll) {
            self.ab_req = None;
            self.ahead_behind = r.ok().filter(|v| v["code"].as_i64() == Some(0)).map(|v| parse_ahead_behind(v["stdout"].as_str().unwrap_or(""))).unwrap_or_default();
        }
        if let Some(r) = self.snap_req.as_ref().and_then(Pending::poll) {
            self.snap_req = None;
            let stale = std::mem::take(&mut self.diff_stale);
            if let Err(e) = &r {
                self.snap_err = Some(e.clone());
            }
            match r {
                Ok(v) => {
                    // A broken branch or tag: only the history of HEAD could be read. Said once.
                    if let Some(e) = v["logError"].as_str().filter(|e| self.snap.as_ref().is_none_or(|s| s["logError"].as_str() != Some(*e))) {
                        crate::kit::toast(ctx, crate::kit::Kind::Error, crate::i18n::tf(format!("Có nhánh hoặc tag hỏng nên chỉ hiện lịch sử của HEAD: {e}")));
                    }
                    self.snap = Some(Arc::new(v));
                    self.snap_err = None;
                    if let Some(sha) = self.reveal_next.take() {
                        self.reveal(ctx, &sha);
                    }
                    self.load_ahead_behind(ctx);
                    // A detached HEAD: count its commits on no branch, so leaving can warn.
                    self.orphans = None;
                    self.orphan_req = self.detached().then(|| backend::post(ctx, "/git/exec", json!({ "repo": self.path, "args": ORPHAN_ARGS })));
                    // HEAD moved (a checkout, a commit made elsewhere): Amend was about another commit.
                    if self.amend && self.amend_oid.as_deref() != self.snap.as_ref().and_then(|s| s["status"]["oid"].as_str()) {
                        self.drop_amend();
                    }
                    // New commits may match: search again.
                    self.deep_hits = None;
                    self.path_hits = None;
                    let first = self.snap.as_ref().and_then(|s| s["rows"][0]["sha"].as_str()).map(str::to_string);
                    // A stash shown in the details stays shown while it exists.
                    // So do the uncommitted changes while a message is being written (an amend with a
                    // clean working tree).
                    let writing = self.selected.as_deref() == Some("WIP") && (self.amend || !self.message.trim().is_empty());
                    let still = writing || self.selected.as_ref().is_some_and(|sel| self.snap.as_ref().and_then(|s| s["rows"].as_array()).is_some_and(|a| a.iter().any(|x| x["sha"] == sel.as_str())) || self.stash_of(sel).is_some());
                    if !still {
                        if let Some(f) = first {
                            if self.review.is_some() || self.compare.is_some() || self.view.is_some() {
                                // The diff on screen belongs to that view; closing it selects the row.
                                self.selected = Some(f);
                                self.detail = None;
                                self.detail_req = None;
                            } else {
                                self.select(ctx, &f);
                            }
                        }
                    } else if self.selected.as_deref() == Some("WIP") {
                        if let Some(sel) = self.diff_sel.clone() {
                            // A file fully staged / unstaged leaves its list: show another one.
                            if self.wip_has(&sel) {
                                self.show_diff(ctx, sel);
                                self.diff_stale = stale;
                            } else {
                                self.diff_sel = None;
                                self.diff = None;
                                self.diff_req = None;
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
                    Ok(d) => v.data = Some(Arc::new(d)),
                    Err(e) => v.error = Some(e),
                }
            }
        }
        let found = self.view.as_mut().and_then(|v| {
            let (sha, r) = v.before.as_ref().and_then(|(s, p)| p.poll().map(|r| (s.clone(), r)))?;
            v.before = None;
            Some((sha, r))
        });
        match found {
            Some((sha, Ok(h))) => match blame_before(&h, &sha) {
                Some((parent, path)) => self.reopen_view(ctx, ViewKind::Blame, path, Some(parent)),
                None => kit::toast(ctx, kit::Kind::Info, crate::i18n::tf(format!("Không có bản cũ hơn: file được tạo ở commit {}.", short(&sha)))),
            },
            Some((_, Err(e))) => kit::toast(ctx, kit::Kind::Error, e),
            None => {}
        }
        if let Some(rv) = self.review.as_mut() {
            if let Some(r) = rv.req.as_ref().and_then(Pending::poll) {
                rv.req = None;
                match r {
                    Ok(d) => {
                        rv.data = Some(Arc::new(d));
                        // The file shown before a re-run, while it is still changed; else the first.
                        let files = rv.data.as_ref().and_then(|d| d["files"].as_array().cloned()).unwrap_or_default();
                        let first = files.iter().find(|f| rv.sel.is_some() && f["path"].as_str() == rv.sel.as_deref()).or_else(|| files.first()).and_then(|f| f.as_object().cloned());
                        if let Some(f) = first {
                            let path = f.get("path").and_then(Value::as_str).unwrap_or("").to_string();
                            let orig = f.get("orig").and_then(Value::as_str).map(str::to_string);
                            let spec: Vec<String> = rv.data.as_ref().and_then(|d| d["spec"].as_array()).map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect()).unwrap_or_default();
                            rv.sel = Some(path.clone());
                            self.show_diff(ctx, DiffSel::Range { spec, path, orig });
                        }
                    }
                    Err(e) => {
                        rv.data = Some(Arc::new(json!({ "error": e })));
                    }
                }
            }
        }
        if let Some(c) = self.compare.as_mut() {
            // git's own message when a revision does not exist.
            let fail = |v: &Value| v["code"].as_i64() != Some(0) && !v["stderr"].as_str().unwrap_or("").trim().is_empty();
            let mut first: Option<(String, Option<String>)> = None;
            if let Some(r) = c.files_req.as_ref().and_then(Pending::poll) {
                c.files_req = None;
                match r {
                    Ok(v) if fail(&v) => c.error = Some(v["stderr"].as_str().unwrap_or("").trim().to_string()),
                    Ok(v) => {
                        let files = parse_name_status_z(v["stdout"].as_str().unwrap_or(""));
                        first = files.first().map(|f| (f.path.clone(), f.orig.clone()));
                        c.files = Some(files);
                    }
                    Err(e) => c.error = Some(e),
                }
            }
            if let Some(r) = c.num_req.as_ref().and_then(Pending::poll) {
                c.num_req = None;
                if let Ok(v) = r {
                    c.stats = parse_numstat_z(v["stdout"].as_str().unwrap_or(""));
                }
            }
            if let Some(r) = c.log_req.as_ref().and_then(Pending::poll) {
                c.log_req = None;
                // Unrelated histories have no merge base: no commits listed, the diff still works.
                c.commits = Some(r.ok().filter(|v| v["code"].as_i64() == Some(0)).map(|v| parse_cmp_log(v["stdout"].as_str().unwrap_or(""))).unwrap_or_default());
            }
            if let Some((path, orig)) = first {
                self.compare_file(ctx, path, orig);
            }
        }
        if let Some(r) = self.detail_req.as_ref().and_then(Pending::poll) {
            self.detail_req = None;
            match r {
                Ok(v) => self.detail = Some(Arc::new(v)),
                Err(e) => self.output = Some((e, true)),
            }
        }
        if let Some(r) = self.diff_req.as_ref().and_then(Pending::poll) {
            self.diff_req = None;
            match r {
                Ok(v) => {
                    // Unchanged (the window only got its focus back): the picked lines stay.
                    if self.diff.as_ref().is_none_or(|d| d.v != v) {
                        self.picked.clear();
                        self.anchor = None;
                        self.diff = Some(Arc::new(DiffData::new(v)));
                    }
                }
                Err(e) => {
                    self.diff = None;
                    self.output = Some((e, true));
                }
            }
            self.diff_stale = false;
            let picture = matches!(&self.diff_sel, Some(DiffSel::Commit { path, .. } | DiffSel::Unstaged { path, .. } | DiffSel::Staged { path } | DiffSel::Range { path, .. }) if is_picture(path));
            // Also one only renamed or moved: its diff has no hunks at all.
            if picture && self.diff.as_ref().is_some_and(|d| d.v["binary"] == true || d.rows.is_empty()) {
                self.load_pics(ctx);
            }
        }
        match self.pics.req.as_ref().map(|r| r.try_recv()) {
            Some(Ok(sides)) => {
                self.pics.req = None;
                self.pics.sides = Some(sides.map(|s| {
                    s.map(|r| {
                        r.map(|(img, fmt, [w, h], n)| Pic { tex: ctx.load_texture("git-pic", img, egui::TextureOptions::LINEAR), about: format!("{fmt} · {w}×{h} · {}", crate::onedrive::fmt_size(n)) })
                    })
                }));
            }
            Some(Err(std::sync::mpsc::TryRecvError::Disconnected)) => {
                self.pics.req = None;
                self.pics.sides = Some([None, None]);
            }
            _ => {}
        }
        if let Some(r) = self.msg_req.as_ref().and_then(Pending::poll) {
            self.msg_req = None;
            self.msg_amend = false;
            match r {
                // Never over what the user has typed meanwhile.
                Ok(v) if self.message.trim().is_empty() && self.description.trim().is_empty() => {
                    self.message = v["subject"].as_str().unwrap_or("").to_string();
                    self.description = v["body"].as_str().unwrap_or("").to_string();
                    self.amend_msg = self.amend.then(|| (self.message.clone(), self.description.clone()));
                }
                Ok(_) => {}
                Err(e) => self.output = Some((e, true)),
            }
        }
        let done = self.op_req.as_ref().and_then(|(l, p)| p.poll().map(|r| (l.clone(), r)));
        if let Some((label, r)) = done {
            self.op_req = None;
            self.diff_stale = self.diff_sel.as_ref().is_some_and(diff_sel_patches);
            match r {
                Ok(v) => {
                    let code = v["code"].as_i64().unwrap_or(-1);
                    let text = format!("{}{}", v["stdout"].as_str().unwrap_or(""), v["stderr"].as_str().unwrap_or("")).trim().to_string();
                    // The commit is made (also as the first step of Commit & Push): its message is done.
                    // The next one, if typed while a slow hook ran, stays.
                    if code == 0 && is_commit_label(&label) {
                        if self.sent.take().is_none_or(|s| s.0 == self.message && s.1 == self.description) {
                            self.message.clear();
                            self.description.clear();
                        }
                        self.amend = false;
                        self.amend_oid = None;
                    }
                    // Only the cancel of a stopped rewrite runs steps while there is one.
                    if code == 0 && self.steps_total > 0 && self.rewrite.is_none() {
                        if self.steps.is_empty() {
                            self.stuck = None;
                        } else if let Some(s) = self.stuck.as_mut() {
                            s.undone = true;
                        }
                    }
                    if code == 0 && !self.steps.is_empty() {
                        // A multi-step run goes on; the result shows once it is done.
                        self.next_step(ctx);
                        return;
                    }
                    if code != 0 && self.steps_total > 0 {
                        self.stop_steps();
                    }
                    if code == 0 {
                        self.steps_total = 0;
                        if let Some((branch, orig)) = self.rewrite.take() {
                            self.output = Some((crate::i18n::tf(format!("Đã viết lại {branch}. Bản trước ở {} — Reset branch về commit đó nếu muốn lấy lại.", short(&orig))), false));
                            kit::toast(ctx, kit::Kind::Ok, crate::i18n::tf(format!("Đã viết lại {branch}")));
                            self.refresh(ctx);
                            return;
                        }
                        if label == crate::i18n::t("Hoàn tác commit") && self.amend {
                            self.drop_amend();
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
                    self.stop_steps();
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
    prefs: CommitPrefs,
    /// A repository tab asked to close while it has work that would be lost.
    close_ask: Option<usize>,
    /// The window had focus last frame (a refresh runs when it comes back, like other git apps).
    had_focus: bool,
    /// The saved file could not be read or kept aside: it is not written this run.
    save_blocked: bool,
    /// Commit messages being written, by repository path (see `Draft`).
    drafts: std::collections::BTreeMap<String, Draft>,
}

#[derive(serde::Serialize, serde::Deserialize)]
struct Saved {
    #[serde(default)]
    open: Vec<String>,
    #[serde(default)]
    active: usize,
    #[serde(default)]
    recent: Vec<String>,
    /// Commit message templates the user saved.
    #[serde(default)]
    templates: Vec<String>,
    /// The Conventional Commits helper is shown under the commit summary.
    #[serde(default)]
    conventional: bool,
    /// The diff pane's context lines (3 = git's default, 0 = the whole file).
    #[serde(default = "default_diff_ctx")]
    diff_context: u32,
    #[serde(default)]
    diff_ignore_ws: bool,
    /// The graph shows only the current branch.
    #[serde(default)]
    graph_one_branch: bool,
    /// Unfinished commit messages, by repository path.
    #[serde(default)]
    drafts: std::collections::BTreeMap<String, Draft>,
}

fn default_diff_ctx() -> u32 {
    3
}

// By hand: a derived default would give 0 context lines, which means the whole file.
impl Default for Saved {
    fn default() -> Self {
        Self { open: Vec::new(), active: 0, recent: Vec::new(), templates: Vec::new(), conventional: false, diff_context: default_diff_ctx(), diff_ignore_ws: false, graph_one_branch: false, drafts: Default::default() }
    }
}

/// Puts the saved draft of the repository, if any, in its commit box.
fn restore_draft(drafts: &std::collections::BTreeMap<String, Draft>, r: &mut Repo) {
    if let Some(d) = drafts.get(&r.path) {
        r.message = d.summary.clone();
        r.description = d.description.clone();
        if let Some(h) = parse_cc(&r.message) {
            r.cc = h;
        }
    }
    r.draft_seen = (r.message.clone(), r.description.clone());
}

/// A saved context-lines value, when it is one the pane offers.
fn diff_ctx_or_default(n: u32) -> u32 {
    if DIFF_CONTEXTS.contains(&n) { n } else { 3 }
}

fn saved_path() -> PathBuf {
    devsuite_server::default_data_dir().join("native-git.json")
}

impl Git {
    /// Work that closing DevSuite would cut off (see `ToolHooks` in main.rs).
    pub fn busy(&self) -> Option<String> {
        let running = |r: &&Repo| r.op_req.is_some() || !r.steps.is_empty() || r.stuck.is_some() || r.merge.as_ref().is_some_and(crate::gitmerge::Merge::dirty);
        let mut v: Vec<String> = self.repos.iter().filter(running).map(|r| r.name()).collect();
        if let Some((d, _)) = &self.clone_req {
            v.push(d.display().to_string());
        }
        (!v.is_empty()).then(|| v.join(", "))
    }

    /// Writes what is only in memory yet, now.
    pub fn flush(&mut self) {
        let mut changed = false;
        for r in &self.repos {
            changed |= store_draft(&mut self.drafts, &r.path, &r.message, &r.description);
        }
        if changed {
            self.save();
        }
    }

    pub fn new(ctx: &egui::Context) -> Self {
        // A file that cannot be read is kept aside (or, when that fails, never written over).
        let loaded = crate::code::load_settings::<Saved>(&saved_path());
        if let Some(e) = &loaded.error {
            kit::toast(ctx, kit::Kind::Error, e.clone());
        }
        let save_blocked = loaded.blocked;
        let s = loaded.value;
        let saved_open = s.open.clone();
        let mut repos: Vec<Repo> = s.open.into_iter().filter(|p| PathBuf::from(p).join(".git").exists()).map(|p| Repo::new(ctx, p)).collect();
        let active = kept_active(&saved_open, s.active, &repos.iter().map(|r| r.path.as_str()).collect::<Vec<_>>());
        let drafts = s.drafts;
        for r in &mut repos {
            restore_draft(&drafts, r);
        }
        let clone_dir = s.recent.first().and_then(|r| PathBuf::from(r).parent().map(|p| p.to_string_lossy().into_owned())).unwrap_or_else(|| dirs::home_dir().unwrap_or_default().to_string_lossy().into_owned());
        let prefs = CommitPrefs { templates: s.templates, conventional: s.conventional, diff_ctx: diff_ctx_or_default(s.diff_context), diff_ws: s.diff_ignore_ws, one_branch: s.graph_one_branch, dirty: false };
        let mut g = Self { opening: repos.is_empty(), repos, active, recent: s.recent, open_path: String::new(), clone_url: String::new(), clone_dir, clone_req: None, open_err: None, prefs, close_ask: None, had_focus: true, save_blocked, drafts };
        // Test switch: DEVSUITE_NATIVE_GIT_REPO=<path> shows that repository without saving the list.
        if let Ok(path) = std::env::var("DEVSUITE_NATIVE_GIT_REPO") {
            g.repos.push(Repo::new(ctx, path));
            g.active = g.repos.len() - 1;
            g.opening = false;
        }
        // Test switch: DEVSUITE_NATIVE_GIT_DEMO=blame=<path> | history=<path> | branch | reset | open
        // | commit=<full sha> | review=<base>..<head> | tabs | reflog
        if let (Ok(d), Some(r)) = (std::env::var("DEVSUITE_NATIVE_GIT_DEMO"), g.repos.get_mut(g.active)) {
            match d.split_once('=') {
                Some(("blame", f)) => r.open_view(ctx, ViewKind::Blame, f.into()),
                Some(("history", f)) => r.open_view(ctx, ViewKind::History, f.into()),
                _ if d == "branch" => r.prompt = Some(Prompt::new(PKind::Branch { from: "HEAD".into() })),
                _ if d == "reset" => r.prompt = Some(Prompt::new(PKind::Reset { to: "HEAD~1".into() })),
                _ if d == "open" => g.opening = true,
                _ if d == "reflog" => r.open_reflog(ctx),
                Some(("commit", s)) => r.select(ctx, s),
                Some(("review", s)) => {
                    let (a, b) = s.split_once("..").unwrap_or((s, ""));
                    r.start_review(ctx, a.into(), b.into());
                }
                _ if d == "tabs" => {
                    let path = r.path.clone();
                    g.repos.extend((0..11).map(|_| Repo::new(ctx, path.clone())));
                    g.active = g.repos.len() - 1;
                }
                Some(("merge", f)) => r.open_merge(f),
                // refs=<filter of the sidebar>, file=<path of a changed file>
                Some(("refs", f)) => {
                    r.ref_filter = f.into();
                    r.narrow_refs = true;
                }
                Some(("file", f)) => {
                    r.selected = Some("WIP".into());
                    r.show_diff(ctx, DiffSel::Unstaged { path: f.into(), untracked: false });
                }
                Some(("compare", s)) => {
                    let (a, b) = s.split_once("..").unwrap_or((s, ""));
                    r.start_compare(ctx, a.into(), b.into(), false);
                }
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
        if self.save_blocked || std::env::var_os("DEVSUITE_NATIVE_SHOT").is_some() {
            return;
        }
        let s = Saved { open: self.repos.iter().map(|r| r.path.clone()).collect(), active: self.active, recent: self.recent.clone(), templates: self.prefs.templates.clone(), conventional: self.prefs.conventional, diff_context: self.prefs.diff_ctx, diff_ignore_ws: self.prefs.diff_ws, graph_one_branch: self.prefs.one_branch, drafts: self.drafts.clone() };
        let _ = crate::theme::write_atomic(&saved_path(), &serde_json::to_string_pretty(&s).unwrap_or_default());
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
            let mut r = Repo::new(ctx, top.clone());
            restore_draft(&self.drafts, &mut r);
            self.repos.push(r);
            self.active = self.repos.len() - 1;
        }
        self.recent.retain(|r| !r.eq_ignore_ascii_case(&top));
        self.recent.insert(0, top);
        self.recent.truncate(15);
        self.opening = false;
        self.save();
        Ok(())
    }

    /// Writes changed commit messages to the drafts once they have rested `DRAFT_DELAY`.
    fn sync_drafts(&mut self, ctx: &egui::Context) {
        let mut changed = false;
        for r in &mut self.repos {
            if r.message == r.draft_seen.0 && r.description == r.draft_seen.1 {
                r.draft_at = None;
                continue;
            }
            // By the clock, not egui's time: that stands still while the window is minimised, so the
            // draft was never written and another frame was asked for every second.
            let wait = DRAFT_DELAY.saturating_sub(r.draft_at.get_or_insert_with(std::time::Instant::now).elapsed());
            if !wait.is_zero() {
                ctx.request_repaint_after(wait);
                continue;
            }
            changed |= store_draft(&mut self.drafts, &r.path, &r.message, &r.description);
            r.draft_seen = (r.message.clone(), r.description.clone());
            r.draft_at = None;
        }
        if changed {
            self.save();
        }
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

    /// Opens the repository a file is in, at the file's history or blame. False, with a message,
    /// when there is none.
    pub fn open_file(&mut self, ctx: &egui::Context, path: &std::path::Path, blame: bool) -> bool {
        let (dir, name) = (path.parent().unwrap_or(path).to_string_lossy(), path.file_name().unwrap_or_default().to_string_lossy());
        // Asked of git, not cut from the path: that may go through a junction or a mapped drive.
        let run = |args: &[&str]| devsuite_server::git::run_git(&dir, &args.iter().map(|a| a.to_string()).collect::<Vec<_>>(), None).ok().filter(|o| o.code == 0).map(|o| o.stdout);
        let Some(prefix) = run(&["rev-parse", "--show-prefix"]) else {
            kit::toast(ctx, kit::Kind::Info, crate::i18n::tf(format!("{name} không nằm trong git repository nào")));
            return false;
        };
        let rel = format!("{}{name}", prefix.trim_end_matches(['\r', '\n']));
        if run(&["ls-files", "--error-unmatch", "--", &format!(":(literal){name}")]).is_none() {
            kit::toast(ctx, kit::Kind::Info, crate::i18n::tf(format!("{name} chưa được git theo dõi nên chưa có lịch sử")));
            return false;
        }
        if let Err(e) = self.open(ctx, &dir) {
            kit::toast(ctx, kit::Kind::Error, e);
            return false;
        }
        let active = self.active;
        if let Some(r) = self.repos.get_mut(active) {
            r.open_view(ctx, if blame { ViewKind::Blame } else { ViewKind::History }, rel);
        }
        true
    }

    /// Takes the results of what runs in the background and starts the next command of a run of
    /// several. Called every frame, also while another tool is on screen: Commit & Push still
    /// pushes and a history rewrite is not left half built.
    pub fn poll(&mut self, ctx: &egui::Context) {
        for r in &mut self.repos {
            r.poll(ctx);
        }
        let cloned = self.clone_req.as_ref().and_then(|(d, p)| p.poll().map(|r| (d.clone(), r)));
        if let Some((dest, r)) = cloned {
            self.clone_req = None;
            match r {
                Ok(v) if v["code"].as_i64() == Some(0) => {
                    if let Err(e) = self.open(ctx, &dest.to_string_lossy()) {
                        self.open_err = Some(e);
                    }
                }
                Ok(v) => self.open_err = Some(crate::i18n::tf(format!("Clone thất bại: {}", v["stderr"].as_str().unwrap_or("").trim()))),
                Err(e) => self.open_err = Some(crate::i18n::tf(format!("Clone thất bại: {e}"))),
            }
        }
        self.sync_drafts(ctx);
    }

    pub fn ui(&mut self, ui: &mut egui::Ui, p: &Palette, actions: &mut Vec<Action>) {
        let ctx = ui.ctx().clone();
        self.poll(&ctx);
        // Repository tabs
        let mut close = None;
        let mut pick = None;
        // Flat repository tabs, like the WebView app's: the active one joins the view below.
        let seen = egui::Id::NULL.with("git-tab-seen");
        let moved = ctx.memory(|m| m.data.get_temp::<usize>(seen)) != Some(self.active);
        ctx.memory_mut(|m| m.data.insert_temp(seen, self.active));
        flush(ui, p, egui::Frame::new().fill(p.panel), false, |ui| {
            ui.spacing_mut().interact_size.y = 32.0;
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 0.0;
                // More tabs than fit scroll sideways (the wheel does it too); "+" stays in view.
                ui.style_mut().always_scroll_the_only_direction = true;
                let room = (ui.available_width() - 36.0).max(80.0);
                egui::ScrollArea::horizontal().id_salt("git-tabs").max_width(room).scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden).show(ui, |ui| ui.horizontal(|ui| {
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
                    if on && moved {
                        b.scroll_to_me(None);
                    }
                    ui.painter().vline(rect.right() - 0.5, rect.y_range(), Stroke::new(1.0, p.border));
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
                }));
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
            match self.repos.get(i).and_then(Repo::close_risk) {
                Some(_) => self.close_ask = Some(i),
                None => self.close_tab(i),
            }
        }
        self.close_ask_ui(&ctx, p);
        // Back in the window after working elsewhere (an editor, a terminal): read the repository again.
        let focus = ctx.input(|i| i.viewport().focused).unwrap_or(true);
        if focus && !self.had_focus && !self.opening {
            if let Some(r) = self.repos.get_mut(self.active).filter(|r| r.snap_req.is_none() && r.op_req.is_none()) {
                r.refresh(&ctx);
            }
        }
        self.had_focus = focus;
        if self.opening || self.repos.is_empty() {
            self.open_ui(ui, p, &ctx);
            return;
        }
        let repo = &mut self.repos[self.active];
        // The diff options are the same in every tab and kept for next time.
        (repo.diff_ctx, repo.diff_ws) = (self.prefs.diff_ctx, self.prefs.diff_ws);
        if repo.one_branch != self.prefs.one_branch {
            repo.one_branch = self.prefs.one_branch;
            repo.refresh(&ctx);
        }
        repo_ui(ui, p, repo, &ctx, actions, &mut self.prefs);
        if let Some(r) = self.repos.get(self.active) {
            if (r.diff_ctx, r.diff_ws, r.one_branch) != (self.prefs.diff_ctx, self.prefs.diff_ws, self.prefs.one_branch) {
                (self.prefs.diff_ctx, self.prefs.diff_ws, self.prefs.one_branch) = (r.diff_ctx, r.diff_ws, r.one_branch);
                self.prefs.dirty = true;
            }
        }
        // A worktree or submodule asked to be opened in its own tab.
        if let Some(path) = self.repos.get_mut(self.active).and_then(|r| r.open_req.take()) {
            self.open_folder(&ctx, &path);
        }
        if std::mem::take(&mut self.prefs.dirty) {
            self.save();
        }
    }

    fn close_tab(&mut self, i: usize) {
        if i >= self.repos.len() {
            return;
        }
        // The message being written stays for when the repository is opened again.
        let r = self.repos.remove(i);
        store_draft(&mut self.drafts, &r.path, &r.message, &r.description);
        self.active = tab_after_close(self.active, i, self.repos.len());
        // A close question open for another tab keeps asking about that same tab.
        self.close_ask = close_ask_after(self.close_ask, i);
        self.opening = self.repos.is_empty();
        self.save();
    }

    /// Asks before closing a tab that has a command running or a merge not saved.
    fn close_ask_ui(&mut self, ctx: &egui::Context, p: &Palette) {
        let Some(i) = self.close_ask else { return };
        let Some((name, why)) = self.repos.get(i).and_then(|r| r.close_risk().map(|w| (r.name(), w))) else {
            // The risk went away (the command finished): nothing to ask any more.
            self.close_ask = None;
            return;
        };
        let mut answer = None;
        let m = egui::Modal::new(egui::Id::NULL.with("git-close-ask")).frame(egui::Frame::new().fill(p.bg).stroke(Stroke::new(1.0, p.border)).corner_radius(10).inner_margin(18)).show(ctx, |ui| {
            ui.set_width(420.0);
            ui.label(RichText::new(crate::i18n::tf(format!("Đóng {name}?"))).family(crate::theme::semibold()).size(16.0));
            ui.add_space(6.0);
            ui.add(egui::Label::new(RichText::new(why).color(p.fg2)).wrap());
            ui.add_space(14.0);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if kit::danger_btn(ui, p, "", crate::i18n::t("Vẫn đóng")).clicked() {
                    answer = Some(true);
                }
                if kit::btn(ui, p, "", crate::i18n::t("Huỷ")).clicked() {
                    answer = Some(false);
                }
            });
        });
        if m.should_close() && answer.is_none() {
            answer = Some(false);
        }
        match answer {
            Some(true) => {
                self.close_ask = None;
                self.close_tab(i);
            }
            Some(false) => self.close_ask = None,
            None => {}
        }
    }

    fn open_ui(&mut self, ui: &mut egui::Ui, p: &Palette, ctx: &egui::Context) {
        // Scrolls: fifteen recent repositories are taller than a small window.
        egui::ScrollArea::vertical().id_salt("git-open").auto_shrink(false).show(ui, |ui| egui::Frame::new().inner_margin(24).show(ui, |ui| {
            // No wider than the pane: in split view the boxes and buttons ran off the right edge.
            ui.set_max_width(ui.available_width().min(640.0));
            let full = ui.available_width();
            let room = (full - 24.0).max(80.0);
            let gap = ui.spacing().item_spacing.x;
            // Every row ends at the same right edge: the box takes what its buttons leave, or a whole
            // line where that would be too little.
            let fit = |rest: f32| if full - rest >= 200.0 { full - rest } else { room };
            let (choose, open_w) = (crate::i18n::t("Chọn…"), crate::i18n::t("Mở"));
            let bold_w = |ui: &egui::Ui, t: &str| ui.fonts_mut(|f| f.layout_no_wrap(t.to_string(), egui::FontId::new(13.0, crate::theme::semibold()), Color32::WHITE).size().x) + 26.0;
            let open_rest = text_w(ui, choose) + 46.0 + bold_w(ui, open_w) + 2.0 * gap + if self.repos.is_empty() { 0.0 } else { text_w(ui, crate::i18n::t("Huỷ")) + 24.0 + gap };
            let clone_rest = text_w(ui, crate::i18n::t("vào thư mục")) + 30.0 + bold_w(ui, "Clone") + 3.0 * gap;
            ui.label(RichText::new(crate::i18n::t("Mở repository")).family(crate::theme::semibold()).size(18.0));
            ui.add_space(8.0);
            let mut go = None;
            row30_wrapped(ui, |ui| {
                let r = ui.add(egui::TextEdit::singleline(&mut self.open_path).align(egui::Align2::LEFT_CENTER).hint_text("D:\\path\\to\\repo").desired_width(fit(open_rest)).min_size(egui::vec2(0.0, 30.0)));
                if kit::btn(ui, p, "folder", choose).on_hover_text(crate::i18n::t("Chọn thư mục repository")).clicked() {
                    if let Some(d) = pick_dir(&self.open_path) {
                        self.open_path = d.clone();
                        // A repository opens at once; another folder waits for Open or Init.
                        if PathBuf::from(&d).join(".git").exists() {
                            go = Some(d);
                        }
                    }
                }
                if (r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter))) | kit::primary_btn(ui, p, "", open_w).clicked() {
                    go = Some(self.open_path.clone());
                }
                if !self.repos.is_empty() && kit::btn(ui, p, "", crate::i18n::t("Huỷ")).clicked() {
                    self.opening = false;
                }
                let dir = PathBuf::from(self.open_path.trim());
                if dir.is_dir() && !dir.join(".git").exists() && kit::btn(ui, p, "", crate::i18n::t("Khởi tạo ở đây")).on_hover_text(crate::i18n::t("git init trong thư mục này")).clicked() {
                    match devsuite_server::git::run_git(self.open_path.trim(), &["init".into()], None) {
                        Ok(o) if o.code == 0 => go = Some(self.open_path.clone()),
                        Ok(o) => self.open_err = Some(o.stderr),
                        Err(e) => self.open_err = Some(e.to_string()),
                    }
                }
            });
            ui.add_space(16.0);
            ui.label(RichText::new("Clone").family(crate::theme::semibold()).size(15.0));
            ui.add_space(4.0);
            ui.add(egui::TextEdit::singleline(&mut self.clone_url).align(egui::Align2::LEFT_CENTER).hint_text("https://github.com/owner/repo.git").desired_width(full).min_size(egui::vec2(0.0, 30.0)));
            row30_wrapped(ui, |ui| {
                ui.label(RichText::new(crate::i18n::t("vào thư mục")).color(p.fg2));
                ui.add(egui::TextEdit::singleline(&mut self.clone_dir).align(egui::Align2::LEFT_CENTER).desired_width(fit(clone_rest)).min_size(egui::vec2(0.0, 30.0)));
                if kit::btn(ui, p, "folder", "").on_hover_text(crate::i18n::t("Chọn thư mục chứa bản clone")).clicked() {
                    if let Some(d) = pick_dir(&self.clone_dir) {
                        self.clone_dir = d;
                    }
                }
                let url = self.clone_url.trim().to_string();
                let name = clone_name(&url).unwrap_or_default();
                let busy = self.clone_req.is_some();
                let parent = PathBuf::from(self.clone_dir.trim());
                // git refuses a folder that has files in it: said before it runs.
                let taken = !name.is_empty() && std::fs::read_dir(parent.join(&name)).is_ok_and(|mut d| d.next().is_some());
                let why = if busy {
                    None
                } else if name.is_empty() {
                    Some(crate::i18n::t("Nhập URL của repository"))
                } else if !parent.is_dir() {
                    Some(crate::i18n::t("Thư mục đích không tồn tại"))
                } else if taken {
                    Some(crate::i18n::t("Đã có một thư mục không trống trùng tên ở đó"))
                } else {
                    None
                };
                let cb = primary_if(ui, p, !busy && why.is_none(), "Clone");
                let cb = match why {
                    Some(w) => cb.on_disabled_hover_text(w),
                    None => cb.on_hover_text(parent.join(&name).to_string_lossy().into_owned()),
                };
                if cb.clicked() {
                    let dest = PathBuf::from(self.clone_dir.trim()).join(&name);
                    self.open_err = None;
                    self.clone_req = Some((dest, backend::post(ctx, "/git/exec", json!({ "repo": self.clone_dir.trim(), "args": ["clone", "--", url, name] }))));
                }
                if busy {
                    ui.spinner();
                    ui.label(RichText::new(crate::i18n::t("Đang clone…")).color(p.fg2));
                }
            });
            // Above the recent list: under fifteen rows it was out of view.
            if let Some(e) = &self.open_err {
                ui.add_space(8.0);
                ui.add(egui::Label::new(RichText::new(e.trim()).color(kit::bad_text(p))).wrap());
            }
            let mut forget: Option<String> = None;
            if !self.recent.is_empty() {
                ui.add_space(16.0);
                ui.label(RichText::new(crate::i18n::t("Gần đây")).family(crate::theme::semibold()).size(15.0));
                ui.add_space(2.0);
                for r in &self.recent {
                    let name = r.rsplit(['\\', '/']).find(|x| !x.is_empty()).unwrap_or(r);
                    let (rect, b) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 30.0), egui::Sense::click());
                    let over = ui.rect_contains_pointer(rect);
                    if over {
                        ui.painter().rect_filled(rect, 6.0, p.bg3);
                        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                    }
                    icons::paint(ui, egui::Rect::from_center_size(Pos2::new(rect.left() + 16.0, rect.center().y), egui::Vec2::splat(15.0)), "git", 15.0, p.fg3);
                    let name = kit::elide(ui, name, 240.0, 13.0);
                    let nr = ui.painter().text(Pos2::new(rect.left() + 32.0, rect.center().y), egui::Align2::LEFT_CENTER, name, egui::FontId::proportional(13.0), p.fg);
                    let path = kit::elide_middle(ui, r, rect.right() - nr.right() - 46.0, 12.0);
                    ui.painter().text(Pos2::new(nr.right() + 12.0, rect.center().y), egui::Align2::LEFT_CENTER, path, egui::FontId::proportional(12.0), p.fg3);
                    kit::focus_ring(ui, p, &b, rect, 6.0);
                    if over {
                        let at = egui::Rect::from_min_max(Pos2::new(rect.right() - 27.0, rect.top()), rect.max);
                        let mut x = ui.new_child(egui::UiBuilder::new().id_salt(("git-forget", r)).max_rect(at).layout(egui::Layout::left_to_right(egui::Align::Center)));
                        if kit::icon_btn(&mut x, p, "x", crate::i18n::t("Bỏ khỏi danh sách")).clicked() {
                            forget = Some(r.clone());
                        }
                    }
                    if b.on_hover_text(r).clicked() {
                        go = Some(r.clone());
                    }
                }
            }
            if let Some(r) = forget {
                self.recent.retain(|x| *x != r);
                self.save();
            }
            if let Some(path) = go {
                match self.open(ctx, &path) {
                    Ok(()) => self.open_err = None,
                    Err(e) => self.open_err = Some(e),
                }
            }
        }));
    }
}

/// The folder picker, starting at `from` when that is a folder.
fn pick_dir(from: &str) -> Option<String> {
    let mut d = rfd::FileDialog::new();
    if std::path::Path::new(from.trim()).is_dir() {
        d = d.set_directory(from.trim());
    }
    d.pick_folder().map(|x| x.to_string_lossy().into_owned())
}

fn repo_ui(ui: &mut egui::Ui, p: &Palette, repo: &mut Repo, ctx: &egui::Context, actions: &mut Vec<Action>, prefs: &mut CommitPrefs) {
    let busy = repo.op_req.is_some();
    // Half of a split window: one pane at a time, and the less used buttons in the More menu.
    let narrow = ui.available_width() < SIDEBAR_MIN;
    // Toolbar, like the WebView app's: icon-over-label buttons in groups.
    flush(ui, p, kit::toolbar_frame(p), true, |ui| {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            let compact = ui.available_width() < 720.0;
            let st = repo.snap.as_ref().map(|s| s["status"].clone()).unwrap_or(Value::Null);
            let has_upstream = st["upstream"].as_str().is_some();
            if kit::tb_btn(ui, p, "fetch", "Fetch", !busy).on_hover_text("git fetch --all --prune").clicked() {
                repo.git(ctx, "Fetch", &["fetch", "--all", "--prune"]);
            }
            // Greyed out, with the reason on hover, when HEAD cannot do it (no commit yet,
            // detached, no upstream / remote) rather than letting git fail.
            let why = |op: HeadOp| repo.blocker(op);
            let tip = |r: egui::Response, why: Option<&str>, ok: &str| -> egui::Response { r.on_hover_text(why.unwrap_or(ok)) };
            let (pull_no, push_no, stash_no, ref_no) = (why(HeadOp::Pull), why(HeadOp::Push), why(HeadOp::Stash), why(HeadOp::NewRef));
            if tip(kit::tb_btn(ui, p, "pull", "Pull", !busy && pull_no.is_none()), pull_no, crate::i18n::t("Chỉ fast-forward (--ff-only)")).clicked() {
                repo.git(ctx, "Pull", &["pull", "--ff-only"]);
            }
            if tip(kit::tb_btn(ui, p, "push", "Push", !busy && push_no.is_none()), push_no, if has_upstream { crate::i18n::t("Push lên upstream") } else { crate::i18n::t("Push và đặt upstream") }).clicked() {
                repo.confirm_push();
            }
            let stashes = repo.snap.as_ref().and_then(|s| s["refs"]["stashes"].as_array()).map_or(0, Vec::len);
            if !narrow {
                kit::tb_sep(ui, p);
                if tip(kit::tb_btn(ui, p, "stash", "Stash", !busy && stash_no.is_none()), stash_no, crate::i18n::t("Cất thay đổi (git stash), gồm cả file chưa track")).clicked() {
                    repo.git(ctx, "Stash", &["stash", "push", "-u"]);
                }
                if kit::tb_btn(ui, p, "pop", "Pop", !busy && stashes > 0).on_hover_text(if stashes > 0 { crate::i18n::t("Áp dụng và bỏ stash mới nhất") } else { crate::i18n::t("Chưa có stash. Ctrl+Shift+S cất thay đổi đang làm.") }).clicked() {
                    repo.stash_pop_newest(ctx);
                }
                kit::tb_sep(ui, p);
                if tip(kit::tb_btn(ui, p, "branch", "Branch", !busy && ref_no.is_none()), ref_no, crate::i18n::t("Branch mới tại HEAD")).clicked() {
                    repo.prompt = Some(Prompt::new(PKind::Branch { from: "HEAD".into() }));
                }
                if tip(kit::tb_btn(ui, p, "tag", "Tag", !busy && ref_no.is_none()), ref_no, crate::i18n::t("Tag mới tại HEAD")).clicked() {
                    repo.prompt = Some(Prompt::new(PKind::Tag { at: "HEAD".into() }));
                }
            }
            let more = kit::tb_btn(ui, p, "chevron-down", crate::i18n::t("Thêm"), !busy);
            egui::Popup::menu(&more).show(|ui| {
                let item = |ui: &mut egui::Ui, label: &str, why: Option<&str>| -> bool {
                    let r = ui.add_enabled(why.is_none(), egui::Button::new(label));
                    match why {
                        Some(w) => r.on_disabled_hover_text(w).clicked(),
                        None => r.clicked(),
                    }
                };
                if narrow {
                    if item(ui, "Stash", stash_no) {
                        repo.git(ctx, "Stash", &["stash", "push", "-u"]);
                    }
                    if item(ui, "Stash pop", (stashes == 0).then(|| crate::i18n::t("Chưa có stash. Ctrl+Shift+S cất thay đổi đang làm."))) {
                        repo.stash_pop_newest(ctx);
                    }
                    if item(ui, crate::i18n::t("Branch mới tại HEAD"), ref_no) {
                        repo.prompt = Some(Prompt::new(PKind::Branch { from: "HEAD".into() }));
                    }
                    if item(ui, crate::i18n::t("Tag mới tại HEAD"), ref_no) {
                        repo.prompt = Some(Prompt::new(PKind::Tag { at: "HEAD".into() }));
                    }
                    ui.separator();
                }
                if item(ui, "Pull (rebase)…", pull_no) {
                    repo.prompt = Some(Prompt::confirm(crate::i18n::t("Pull rồi rebase các commit local chưa push lên branch remote? Các commit đó sẽ được viết lại (SHA mới)."), "Pull", &["pull", "--rebase"]));
                }
                if item(ui, "Pull (merge)", pull_no) {
                    repo.git(ctx, "Pull", &["pull", "--no-rebase"]);
                }
                // Force push only rewrites an upstream the branch already has.
                if item(ui, "Force push (with lease)…", push_no.or(pull_no)) {
                    repo.prompt = Some(Prompt::confirm(crate::i18n::t("Ghi đè branch trên remote bằng branch local? Commit người khác push sau lần fetch cuối vẫn được giữ (--force-with-lease)."), "Force push", &["push", "--force-with-lease"]));
                }
                ui.separator();
                if item(ui, crate::i18n::t("Stash kèm lời nhắn…"), stash_no) {
                    repo.prompt = Some(Prompt::new(PKind::Stash));
                }
                if ui.add_enabled(repo.can_undo(), egui::Button::new(crate::i18n::t("Hoàn tác commit cuối"))).on_hover_text(crate::i18n::t("Bỏ commit cuối, giữ thay đổi của nó ở trạng thái stage (git reset --soft HEAD~1)")).clicked() {
                    repo.undo_commit(ctx);
                }
                let blocker = repo.plan_blocker();
                let b = ui.add_enabled(blocker.is_none(), egui::Button::new(crate::i18n::t("Sắp xếp lại commit chưa push…")));
                let b = match blocker {
                    Some(why) => b.on_disabled_hover_text(why),
                    None => b.on_hover_text(crate::i18n::t("Đổi thứ tự, gộp, sửa message hoặc bỏ các commit chưa push; xem kế hoạch và xác nhận trước khi chạy")),
                };
                if b.clicked() {
                    repo.open_plan(ctx);
                }
                if item(ui, crate::i18n::t("Các vị trí trước của HEAD (reflog)…"), ref_no) {
                    repo.open_reflog(ctx);
                }
                ui.separator();
                if ui.button(crate::i18n::t("Thêm remote…")).clicked() {
                    repo.prompt = Some(Prompt::new(PKind::Remote));
                }
                let no_remote = repo.remote_names().is_empty().then(|| crate::i18n::t("Chưa có remote nào: thêm remote trước (Thêm → Thêm remote…)."));
                if item(ui, crate::i18n::t("Push tất cả tag"), no_remote) {
                    let r = repo.remote();
                    let n = repo.snap.as_ref().and_then(|s| s["refs"]["tags"].as_array()).map_or(0, Vec::len);
                    repo.prompt = Some(Prompt::confirm(crate::i18n::tf(format!("Push mọi tag ở máy này ({n}) lên {r}?")), "Push tags", &["push", &r, "--tags"]));
                }
                ui.separator();
                if ui.button(crate::i18n::t("Sửa .gitignore")).clicked() {
                    actions.push(Action::OpenInCode(PathBuf::from(&repo.path).join(".gitignore")));
                }
            });
            // A narrow window leaves these out (the repository tab's menu has them) so Refresh
            // and the branch name keep their place at the right edge.
            if !compact {
                kit::tb_sep(ui, p);
                if kit::tb_btn(ui, p, "term", "Terminal", true).on_hover_text(crate::i18n::t("Mở terminal tại repository này")).clicked() {
                    actions.push(Action::OpenTerminal(PathBuf::from(&repo.path)));
                }
                if kit::tb_btn(ui, p, "brackets", "Code", true).on_hover_text(crate::i18n::t("Mở repository này trong Code")).clicked() {
                    actions.push(Action::OpenInCode(PathBuf::from(&repo.path)));
                }
            }
            if busy {
                ui.add_space(8.0);
                ui.spinner();
                ui.label(RichText::new(repo.op_req.as_ref().map(|(l, _)| format!("{l}…")).unwrap_or_default()).color(p.fg2));
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if kit::tb_btn(ui, p, "refresh", crate::i18n::t("Làm mới"), repo.snap_req.is_none()).on_hover_text(crate::i18n::t("Làm mới (F5)")).clicked() || (repo.snap_req.is_none() && ui.input(|i| i.key_pressed(egui::Key::F5))) {
                    repo.refresh(ctx);
                }
                if !narrow {
                    kit::tb_btn(ui, p, "keyboard", crate::i18n::t("Phím tắt"), true).on_hover_ui(|ui| shortcuts_card(ui, p));
                }
                ui.add_space(6.0);
                let (ahead, behind) = (st["ahead"].as_u64().unwrap_or(0), st["behind"].as_u64().unwrap_or(0));
                let mut text = match (st["head"].as_str(), st["oid"].as_str()) {
                    (Some(h), _) => h.to_string(),
                    (None, Some(o)) => crate::i18n::tf(format!("{} · detached", short(o))),
                    (None, None) => "…".to_string(),
                };
                if ahead + behind > 0 {
                    text = format!("{text}  ↑{ahead} ↓{behind}");
                }
                // The current branch, laid out like the toolbar buttons beside it: an 18 px icon
                // over an 11 px label in a 42 px tall cell.
                let font = egui::FontId::proportional(11.0);
                // No wider than the room the toolbar buttons leave, so it never draws over them.
                let room = (ui.available_width() - 20.0).clamp(40.0, 220.0);
                let mut shown = kit::elide(ui, &text, room, 11.0);
                if shown != text && st["head"].as_str().is_none() {
                    // A detached HEAD: the SHA whole; the bar below says it is detached.
                    shown = kit::elide(ui, short(st["oid"].as_str().unwrap_or("")), room, 11.0);
                }
                let (text, full) = (shown, text);
                let tw = ui.fonts_mut(|f| f.layout_no_wrap(text.clone(), font.clone(), p.fg2).size().x);
                let (rect, resp) = ui.allocate_exact_size(egui::vec2(tw.max(30.0) + 16.0, 42.0), egui::Sense::hover());
                icons::paint(ui, egui::Rect::from_center_size(rect.center_top() + egui::vec2(0.0, 14.0), egui::Vec2::splat(18.0)), "branch", 18.0, p.fg2);
                ui.painter().text(rect.center_top() + egui::vec2(0.0, 32.0), egui::Align2::CENTER_CENTER, &text, font, p.fg2);
                match st["upstream"].as_str() {
                    Some(up) => {
                        resp.on_hover_text(format!("{full}\n→ {up}"));
                    }
                    None if text != full => {
                        resp.on_hover_text(full);
                    }
                    None => {}
                }
            });
        });
    });
    flush(ui, p, egui::Frame::new().fill(p.bg).inner_margin(egui::Margin::symmetric(8, 6)), false, |ui| {
        row30(ui, |ui| {
            if narrow {
                // The sidebar has no room of its own here.
                if kit::icon_btn_on(ui, p, "list", crate::i18n::t("Branch, tag và stash"), repo.narrow_refs).clicked() {
                    repo.narrow_refs = !repo.narrow_refs;
                }
            } else {
                icons::show(ui, "search", 14.0, p.fg3);
            }
            let hint = if repo.deep { crate::i18n::t("Tìm trong tiêu đề, nội dung message, tác giả, SHA…") } else { crate::i18n::t("Lọc theo tiêu đề, tác giả, SHA…") };
            let fr = ui.add(egui::TextEdit::singleline(&mut repo.filter).align(egui::Align2::LEFT_CENTER).hint_text(hint).desired_width(if narrow { (ui.available_width() - 5.0 * (24.0 + ui.spacing().item_spacing.x)).max(80.0) } else { (ui.available_width() * 0.4).clamp(160.0, 320.0) }).min_size(egui::vec2(0.0, 30.0)));
            if std::mem::take(&mut repo.focus_filter) {
                fr.request_focus();
            }
            // Esc in the box empties it.
            if fr.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                repo.filter.clear();
            }
            let fr = fr.on_hover_text(crate::i18n::t("Ctrl+F. Thêm author:tên để lọc theo tác giả, path:thư-mục/file để chỉ hiện commit sửa đường dẫn đó."));
            if fr.changed() {
                repo.filter_at = ui.input(|i| i.time);
            }
            if !repo.filter.is_empty() && kit::icon_btn(ui, p, "x", crate::i18n::t("Xoá bộ lọc")).clicked() {
                repo.filter.clear();
            }
            let no_head = repo.blocker(HeadOp::NewRef);
            let hb = ui.add_enabled(no_head.is_none(), |ui: &mut egui::Ui| kit::icon_btn(ui, p, "home", crate::i18n::t("Đến commit HEAD (Ctrl+Shift+H). Xoá bộ lọc nếu đang lọc.")));
            if let Some(w) = no_head {
                hb.on_disabled_hover_text(w);
            } else if hb.clicked() {
                repo.goto_head(ctx);
            }
            let tip = if repo.one_branch { crate::i18n::t("Đang chỉ hiện lịch sử của branch hiện tại. Bấm để hiện mọi branch.") } else { crate::i18n::t("Chỉ hiện lịch sử của branch hiện tại") };
            if kit::icon_btn_on(ui, p, "branch", tip, repo.one_branch).clicked() {
                repo.one_branch = !repo.one_branch;
                repo.graph_scroll = Some(0.0);
                repo.refresh(ctx);
            }
            let was = repo.deep;
            if !narrow {
                kit::seg(ui, p, &mut repo.deep, &[(false, crate::i18n::t("Tiêu đề commit")), (true, crate::i18n::t("Cả nội dung"))]);
            } else if kit::icon_btn_on(ui, p, "text", crate::i18n::t("Tìm trong cả nội dung message"), repo.deep).clicked() {
                repo.deep = !repo.deep;
            }
            if repo.deep != was {
                // Search at once when switched on.
                repo.filter_at = 0.0;
            }
            repo.deep_search(ctx);
            let query = parse_query(&repo.filter);
            if let Some(part) = &query.path {
                if repo.path_req.is_some() {
                    ui.spinner();
                } else if let Some((_, hits)) = repo.path_hits.as_ref().filter(|(h, _)| h == part && !narrow) {
                    ui.label(RichText::new(crate::i18n::tf(format!("{} commit sửa đường dẫn", hits.len()))).size(12.0).color(p.fg3)).on_hover_text(format!("path: {part}"));
                }
            }
            let q = query.text.as_str();
            if repo.deep && q.chars().count() >= 2 {
                if repo.deep_req.is_some() {
                    ui.spinner();
                } else if let Some((_, hits)) = repo.deep_hits.as_ref().filter(|(h, _)| h == q && !narrow) {
                    // Matches outside the loaded commits cannot be shown: say how many.
                    let loaded = repo.snap.as_ref().and_then(|s| s["rows"].as_array()).map_or(0, |a| a.iter().filter(|r| r["sha"].as_str().is_some_and(|s| hits.contains(s))).count());
                    let text = if hits.len() > loaded { crate::i18n::tf(format!("{} khớp nội dung, {} ngoài phần đã tải", hits.len(), hits.len() - loaded)) } else { crate::i18n::tf(format!("{} khớp nội dung", hits.len())) };
                    ui.label(RichText::new(text).size(12.0).color(p.fg3));
                }
            }
            // Commits only: the WIP row is not one.
            let shown = repo.snap.as_ref().and_then(|s| s["rows"].as_array()).map_or(0, |a| a.iter().filter(|r| !r["wip"].as_bool().unwrap_or(false)).count());
            if narrow {
                if shown >= repo.limit && ui.add_enabled(repo.snap_req.is_none(), |ui: &mut egui::Ui| kit::icon_btn(ui, p, "download", crate::i18n::t("Tải thêm"))).clicked() {
                    repo.limit += 3000;
                    repo.refresh(ctx);
                }
                return;
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                // Nothing to count until the repository is read ("0 commit" looked empty).
                if repo.snap.is_some() {
                    ui.label(RichText::new(count_word(shown, "commit")).size(12.0).color(p.fg3));
                }
                if shown >= repo.limit && btn_if(ui, p, repo.snap_req.is_none(), crate::i18n::t("Tải thêm")).clicked() {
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
                ui.add(egui::Label::new(RichText::new(m).size(12.0).color(if *e { kit::bad_text(p) } else { p.fg2 })).wrap());
            });
        }
        if hide {
            repo.output = None;
        }
        if repo.stuck.is_some() {
            stuck_ui(ui, p, repo, busy);
        } else if let Some((name, cmd)) = op_state(&repo.git_dir) {
            let conflicts = repo.snap.as_ref().and_then(|s| s["status"]["conflicts"].as_u64()).unwrap_or(0);
            egui::Frame::new().fill(Color32::from_rgb(0xd2, 0x99, 0x22).gamma_multiply(0.18)).corner_radius(6).inner_margin(egui::Margin::symmetric(10, 6)).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    let text = if conflicts > 0 { crate::i18n::tf(format!("Đang {name} — {conflicts} file xung đột. Giải quyết, stage rồi tiếp tục.")) } else { crate::i18n::tf(format!("Đang {name} — sẵn sàng tiếp tục.")) };
                    // Buttons first, from the right: a long message is cut instead of pushing them out.
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if btn_if(ui, p, !busy, crate::i18n::t("Huỷ bỏ")).clicked() {
                            repo.prompt = Some(Prompt::confirm(crate::i18n::tf(format!("Huỷ {} và quay về trạng thái trước?", name.to_lowercase())), crate::i18n::t("Huỷ bỏ"), &[cmd, "--abort"]));
                        }
                        // Already open: opening it again would drop its choices.
                        if conflicts > 0 && repo.merge.is_none() && merge_btn(ui, p, !busy).clicked() {
                            if let Some(f) = repo.first_conflict() {
                                repo.open_merge(&f);
                            }
                        }
                        if cmd == "rebase" && btn_if(ui, p, !busy, "Skip").clicked() {
                            repo.prompt = Some(Prompt::confirm(crate::i18n::t("Bỏ qua commit đang rebase? Commit này sẽ không còn trên branch, cùng phần xung đột đã giải quyết cho nó."), "Rebase skip", &["rebase", "--skip"]));
                        }
                        let go = primary_if(ui, p, !busy && conflicts == 0, crate::i18n::t("Tiếp tục"));
                        let go = if conflicts > 0 { go.on_disabled_hover_text(crate::i18n::t("Còn file xung đột: giải quyết và stage chúng trước")) } else { go };
                        if go.clicked() {
                            repo.continue_op(ctx, name, cmd);
                        }
                        bar_label(ui, &text);
                    });
                });
            });
        } else if repo.detached() && repo.steps.is_empty() && repo.rewrite.is_none() {
            // (A history rewrite runs on a detached HEAD on purpose: no bar for that.)
            detached_ui(ui, p, repo, busy);
        }
    });
    prompt_ui(ctx, p, repo);
    plan_ui(ctx, p, repo);
    reflog_ui(ctx, p, repo);
    let Some(snap) = repo.snap.clone() else {
        match repo.snap_err.clone().filter(|_| repo.snap_req.is_none()) {
            // The repository could not be read (moved, deleted, not a repository any more).
            Some(e) => {
                let mut retry = false;
                let title = RichText::new(crate::i18n::t("Không đọc được repository")).family(crate::theme::semibold()).size(15.0);
                kit::empty_state(ui, p, "alert", title, &e, |ui| retry = kit::btn(ui, p, "refresh", crate::i18n::t("Thử lại")).clicked());
                if retry {
                    repo.snap_err = None;
                    repo.refresh(ctx);
                }
            }
            None => kit::loading(ui, p, crate::i18n::t("Đang đọc repository…")),
        }
        return;
    };
    shortcuts(ctx, repo);

    // Branches: no frame line of its own, the panel already draws one on its right.
    if narrow && repo.narrow_refs {
        let place = |r: &Repo| (r.selected.clone(), r.view.is_some(), r.review.is_some(), r.compare.is_some(), r.diff_sel.is_some());
        let was = place(repo);
        egui::CentralPanel::default().frame(egui::Frame::new().fill(p.panel).inner_margin(6)).show(ui, |ui| {
            egui::ScrollArea::vertical().id_salt("git-refs-narrow").auto_shrink(false).show(ui, |ui| refs_ui(ui, p, repo, &snap, ctx));
        });
        // Something was picked: show it.
        let now = place(repo);
        if now != was && ui.input(|i| i.pointer.any_released() || i.key_pressed(egui::Key::Enter) || i.key_pressed(egui::Key::Space)) {
            repo.narrow_refs = false;
        }
        return;
    }
    if !narrow {
        egui::Panel::left("git-refs").resizable(true).default_size(250.0).max_size((ui.available_width() * 0.45).max(250.0)).frame(egui::Frame::new().fill(p.panel).inner_margin(6)).show(ui, |ui| {
            egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| refs_ui(ui, p, repo, &snap, ctx));
        });
    }
    if repo.merge.is_some() {
        let busy = repo.op_req.is_some();
        let mut out = None;
        egui::CentralPanel::default().frame(egui::Frame::new().fill(p.bg).inner_margin(10)).show(ui, |ui| {
            if let Some(m) = repo.merge.as_mut() {
                out = crate::gitmerge::ui(ui, p, m, busy);
            }
        });
        match out {
            Some(crate::gitmerge::Out::Close) => {
                repo.merge = None;
                // Taking a whole side ran git from inside the editor: the conflict list is old.
                repo.refresh(ctx);
            }
            Some(crate::gitmerge::Out::Save(text)) => {
                let path = repo.merge.as_ref().map(|m| m.path.clone()).unwrap_or_default();
                let full = PathBuf::from(&repo.path).join(path.replace('/', "\\"));
                // Written whole or not at all: a half-written source file is worse than none.
                match crate::code::save_file(&full, text.as_bytes()) {
                    Ok(()) => {
                        repo.merge = None;
                        repo.git(ctx, &crate::i18n::t("Đã giải quyết"), &["add", "--", &lit(&path)]);
                    }
                    Err(e) => {
                        kit::toast(ctx, kit::Kind::Error, crate::i18n::tf(format!("Không lưu được {path}: {e}")));
                        repo.output = Some((format!("{}: {e}", full.display()), true));
                    }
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
    if repo.compare.is_some() {
        egui::CentralPanel::default().frame(egui::Frame::new().fill(p.bg)).show(ui, |ui| compare_ui(ui, p, repo, ctx, actions));
        return;
    }
    // Details under the graph: files on the left, the diff on the right (like the WebView app).
    // A little over half: the two file lists and the commit box need the height more.
    let detail_h = (ui.available_height() * 0.55).max(350.0).min((ui.available_height() - 130.0).max(220.0));
    egui::Panel::bottom("git-detail").resizable(true).default_size(detail_h).max_size((ui.available_height() - 110.0).max(220.0)).frame(egui::Frame::new().fill(p.bg)).show(ui, |ui| {
        if repo.view.is_some() {
            view_ui(ui, p, repo, ctx, actions);
            return;
        }
        let mut files_pane = |ui: &mut egui::Ui, repo: &mut Repo| {
            if repo.selected.as_deref() == Some("WIP") {
                wip_pane(ui, p, repo, &snap, ctx, actions, prefs);
            } else {
                egui::ScrollArea::vertical().id_salt("git-detail-scroll").auto_shrink(false).show(ui, |ui| detail_ui(ui, p, repo, ctx, actions));
            }
        };
        if narrow {
            // Side by side both would be too thin to read: a switch, and picking a file shows it.
            flush(ui, p, egui::Frame::new().fill(p.bg).inner_margin(egui::Margin { left: 10, right: 10, top: 8, bottom: 0 }), false, |ui| {
                kit::seg(ui, p, &mut repo.narrow_diff, &[(false, crate::i18n::t("Danh sách file")), (true, crate::i18n::t("Khác biệt"))]);
            });
            if !repo.narrow_diff || repo.diff_sel.is_none() {
                repo.file_click = false;
                egui::CentralPanel::default().frame(egui::Frame::new().fill(p.bg).inner_margin(egui::Margin::symmetric(10, 8))).show(ui, |ui| files_pane(ui, repo));
                if repo.file_click && repo.diff_sel.is_some() {
                    repo.narrow_diff = true;
                }
                return;
            }
        } else {
            egui::Panel::left("git-detail-files").resizable(true).default_size(340.0).max_size(list_max(ui)).frame(egui::Frame::new().fill(p.bg).inner_margin(egui::Margin::symmetric(10, 8))).show(ui, |ui| files_pane(ui, repo));
        }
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

/// A bar's message in the room its buttons left: one line, cut with "…", whole on hover.
fn bar_label(ui: &mut egui::Ui, text: &str) {
    ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
        let font = egui::FontId::new(13.0, crate::theme::semibold());
        let shown = kit::elide_with(text, ui.available_width() - 4.0, |t| ui.fonts_mut(|f| f.layout_no_wrap(t.to_string(), font.clone(), Color32::WHITE).size().x));
        let r = ui.label(RichText::new(&shown).family(crate::theme::semibold()));
        if shown != text {
            r.on_hover_text(text);
        }
    });
}

/// "Open the 3-way merge tool" in a bar: an icon where the words would push the message out.
fn merge_btn(ui: &mut egui::Ui, p: &Palette, on: bool) -> egui::Response {
    let label = crate::i18n::t("Mở trình gộp 3 bên");
    if ui.available_width() >= 460.0 { btn_if(ui, p, on, label) } else { ui.add_enabled(on, |ui: &mut egui::Ui| kit::btn(ui, p, "merge", "")).on_hover_text(label) }
}

/// The bar shown on a detached HEAD: where HEAD is, how many of its commits are on no branch, and
/// the two ways out (a new branch here keeps them; going back to the last branch asks first when
/// it would leave them behind).
fn detached_ui(ui: &mut egui::Ui, p: &Palette, repo: &mut Repo, busy: bool) {
    let oid = repo.snap.as_ref().and_then(|s| s["status"]["oid"].as_str()).unwrap_or("").to_string();
    let mut text = crate::i18n::tf(format!("Detached HEAD tại {} — commit mới sẽ không thuộc branch nào.", short(&oid)));
    // Where the whole message does not fit, what matters most: the commits that could be lost.
    let mut brief = format!("Detached HEAD · {}", short(&oid));
    if let Some(n) = repo.orphans.filter(|n| *n > 0) {
        let only = crate::i18n::tf(format!("{} chỉ có ở đây.", count_word(n, "commit")));
        text = format!("{text} {only}");
        brief = format!("{brief} — {only}");
    }
    let (mut branch, mut back) = (false, false);
    egui::Frame::new().fill(p.accent.gamma_multiply(if p.dark { 0.16 } else { 0.08 })).stroke(Stroke::new(1.0, p.accent.gamma_multiply(0.5))).corner_radius(6).inner_margin(egui::Margin::symmetric(10, 6)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        row30(ui, |ui| {
            icons::show(ui, "branch", 14.0, p.accent);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                back = btn_if(ui, p, !busy, crate::i18n::t("Về branch trước")).on_hover_text("git checkout -").clicked();
                branch = primary_if(ui, p, !busy, crate::i18n::t("Tạo branch tại đây…")).on_hover_text(crate::i18n::t("Giữ các commit này trên một branch mới và checkout nó")).clicked();
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    let room = ui.available_width() - 4.0;
                    let shown = kit::elide(ui, if text_w(ui, &text) <= room { &text } else { &brief }, room, 13.0);
                    let r = ui.label(RichText::new(&shown).color(p.fg));
                    if shown != text {
                        r.on_hover_text(&text);
                    }
                });
            });
        });
    });
    if branch {
        repo.prompt = Some(Prompt::new(PKind::Branch { from: "HEAD".into() }));
    } else if back {
        let ctx = ui.ctx().clone();
        repo.checkout(&ctx, &["checkout", "-"]);
    }
}

/// The Git tool's keyboard shortcuts (see `shortcut_of`). Not while a dialog, a menu or the
/// three-way merge editor is open.
fn shortcuts(ctx: &egui::Context, repo: &mut Repo) {
    if repo.prompt.is_some() || repo.drop_menu.is_some() || repo.merge.is_some() || egui::Popup::is_any_open(ctx) || modal_open(ctx) {
        return;
    }
    // A focused text field keeps its keys (Ctrl+Shift+S while typing a commit message must not stash).
    let typing = ctx.memory(|m| m.focused().is_some());
    let hit = ctx.input_mut(|i| {
        let found = i.events.iter().find_map(|e| match e {
            egui::Event::Key { key, pressed: true, modifiers, .. } => shortcut_of(modifiers.command, modifiers.shift, modifiers.alt, *key).filter(|s| !typing || shortcut_while_typing(*s)).map(|s| (s, *modifiers, *key)),
            _ => None,
        });
        let (s, m, k) = found?;
        i.consume_key(m, k);
        Some(s)
    });
    let Some(s) = hit else { return };
    let busy = repo.op_req.is_some();
    match s {
        Shortcut::Search => {
            repo.focus_filter = true;
            ctx.request_repaint();
        }
        Shortcut::Changes => {
            repo.review = None;
            repo.compare = None;
            repo.view = None;
            repo.narrow_refs = false;
            repo.select(ctx, "WIP");
            repo.reveal(ctx, "WIP");
        }
        Shortcut::Head => repo.goto_head(ctx),
        // A command already running: `git` says so with a toast.
        Shortcut::Fetch => repo.git(ctx, "Fetch", &["fetch", "--all", "--prune"]),
        // HEAD cannot do it (no commit yet, detached, no upstream): a toast says why.
        Shortcut::Pull if repo.refuse(ctx, HeadOp::Pull) => {}
        Shortcut::Push | Shortcut::Stash | Shortcut::NewBranch | Shortcut::NewTag if !busy && repo.refuse(ctx, head_op_of(s)) => {}
        Shortcut::Pull => repo.git(ctx, "Pull", &["pull", "--ff-only"]),
        Shortcut::Stash if !busy => repo.prompt = Some(Prompt::confirm(crate::i18n::t("Cất mọi thay đổi đang làm (gồm cả file chưa track) vào stash?"), "Stash", &["stash", "push", "-u"])),
        Shortcut::Push if !busy => repo.confirm_push(),
        Shortcut::NewBranch if !busy => repo.prompt = Some(Prompt::new(PKind::Branch { from: "HEAD".into() })),
        Shortcut::NewTag if !busy => repo.prompt = Some(Prompt::new(PKind::Tag { at: "HEAD".into() })),
        _ => {}
    }
}

/// The HEAD check a shortcut needs before it runs.
fn head_op_of(s: Shortcut) -> HeadOp {
    match s {
        Shortcut::Push => HeadOp::Push,
        Shortcut::Pull => HeadOp::Pull,
        Shortcut::Stash => HeadOp::Stash,
        _ => HeadOp::NewRef,
    }
}

/// The card listing the shortcuts, shown on hover over the toolbar's keyboard button.
fn shortcuts_card(ui: &mut egui::Ui, p: &Palette) {
    ui.label(RichText::new(crate::i18n::t("Phím tắt")).family(crate::theme::semibold()));
    ui.add_space(4.0);
    egui::Grid::new("git-shortcuts").num_columns(2).spacing([14.0, 5.0]).show(ui, |ui| {
        for (keys, what) in shortcut_help() {
            ui.label(RichText::new(keys).monospace().size(12.0).color(p.accent));
            ui.label(RichText::new(what).size(12.5).color(p.fg2));
            ui.end_row();
        }
    });
}

/// A sidebar ref row whose name, then the grey text after it, is cut with "…" at the panel
/// edge; the full text (and `tip`) shows on hover.
fn ref_row(ui: &mut egui::Ui, p: &Palette, icon: &str, name: &str, extra: &str, strong: bool, sel: bool, tip: Option<String>) -> egui::Response {
    // tree_row draws the name 32 px in, the extra 8 px after it; semibold runs a little wider.
    let room = ui.available_width() - 38.0 - if strong { 6.0 } else { 0.0 };
    let name_w = ui.fonts_mut(|f| f.layout_no_wrap(name.to_string(), egui::FontId::proportional(13.0), p.fg).size().x);
    let (n, e) = if name_w > room {
        // Cut in the middle: branches named "feature/ORD-101-…-step-1" differ at both ends.
        (kit::elide_middle(ui, name, room, 13.0), String::new())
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
    let r = kit::tree_row(ui, p, icon, &n, &e, strong, sel);
    match tip {
        Some(t) => r.on_hover_text(t),
        None => r,
    }
}

fn refs_ui(ui: &mut egui::Ui, p: &Palette, repo: &mut Repo, snap: &Value, ctx: &egui::Context) {
    let refs = &snap["refs"];
    let mut action: Option<(String, Vec<String>)> = None;
    let mut jump: Option<String> = None;
    let mut stash_act: Option<(&str, String, String)> = None;
    let mut prompt: Option<Prompt> = None;
    let mut compare: Option<(String, String)> = None;
    let mut cmp: Option<(String, String)> = None;
    let remote = repo.remote();
    let head_name = repo.head_name();
    let remote_branches = remote_branch_names(snap);
    let n = |k: &str| refs[k].as_array().map_or(0, Vec::len);
    let changes = snap["status"]["unstaged"].as_array().map_or(0, Vec::len) + snap["status"]["staged"].as_array().map_or(0, Vec::len);
    let on_wip = repo.selected.as_deref() == Some("WIP");
    let on_review = repo.review.is_some();
    let on_compare = repo.compare.is_some();
    let mode = on_review || on_compare || repo.merge.is_some();
    if kit::tree_row(ui, p, "changes", crate::i18n::t("Thay đổi chưa commit"), &if changes > 0 { changes.to_string() } else { String::new() }, false, on_wip && !mode).clicked() {
        jump = Some("WIP".into());
    }
    if kit::tree_row(ui, p, "commits", crate::i18n::t("Tất cả commit"), "", false, !on_wip && repo.view.is_none() && !mode).clicked() {
        // Back to the graph, keeping the commit that was picked.
        jump = repo.selected.clone().filter(|s| s != "WIP").or_else(|| snap["rows"].as_array().and_then(|r| r.iter().find(|x| x["sha"].as_str() != Some("WIP"))).and_then(|x| x["sha"].as_str()).map(str::to_string));
    }
    if kit::tree_row(ui, p, "review", "Review code", "", false, on_review).on_hover_text(crate::i18n::t("Review thay đổi (working tree hoặc branch) trước khi merge vào branch đích: file, vấn đề tự phát hiện, commit")).clicked() && !repo.refuse(ctx, HeadOp::Compare) {
        let (b, h) = repo.default_review();
        repo.start_review(ctx, b, h);
    }
    if kit::tree_row(ui, p, "compare", crate::i18n::t("So sánh"), "", false, on_compare).on_hover_text(crate::i18n::t("So sánh hai branch hoặc commit: file khác nhau, diff từng file và commit mỗi bên. Ctrl+nhấp một commit trong đồ thị để so sánh với commit đang chọn.")).clicked() && !on_compare && !repo.refuse(ctx, HeadOp::Compare) {
        let head = repo.head_name();
        let other = repo.default_base();
        let other = if other == head { repo.ref_names().into_iter().find(|n| *n != head).unwrap_or_else(|| "HEAD".into()) } else { other };
        repo.start_compare(ctx, other, head, false);
    }
    ui.add_space(6.0);
    // With many refs: a box that filters the three lists below (closed ones too).
    if n("locals") + n("remotes") + n("tags") > 12 || !repo.ref_filter.is_empty() {
        row30(ui, |ui| {
            let clear = if repo.ref_filter.is_empty() { 0.0 } else { 24.0 + ui.spacing().item_spacing.x };
            let r = ui.add(egui::TextEdit::singleline(&mut repo.ref_filter).align(egui::Align2::LEFT_CENTER).hint_text(crate::i18n::t("Lọc branch, tag…")).desired_width((ui.available_width() - clear - 10.0).max(60.0)).min_size(egui::vec2(0.0, 30.0)));
            if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                repo.ref_filter.clear();
            }
            if clear > 0.0 && kit::icon_btn(ui, p, "x", crate::i18n::t("Xoá bộ lọc")).clicked() {
                repo.ref_filter.clear();
            }
        });
        ui.add_space(2.0);
    }
    let filter = repo.ref_filter.trim().to_string();
    let filtering = !filter.is_empty();
    let shown = |k: &str| -> Vec<&Value> { refs[k].as_array().into_iter().flatten().filter(|b| !filtering || name_match(b["name"].as_str().unwrap_or(""), &filter)).collect() };
    let (mut locals, remotes_shown, tags_shown) = (shown("locals"), shown("remotes"), shown("tags"));
    // The current branch first, whatever its name: it may be far down a long list.
    locals.sort_by_key(|b| !b["head"].as_bool().unwrap_or(false));
    // While filtering, a section with no match is left out.
    let hidden = |n: usize| filtering && n == 0;
    if hidden(locals.len() + remotes_shown.len() + tags_shown.len()) {
        ui.label(RichText::new(crate::i18n::t("Không có branch, remote hay tag nào khớp.")).size(12.0).color(p.fg3));
        ui.add_space(4.0);
    }
    let (open, add) = if hidden(locals.len()) { (false, false) } else { kit::section(ui, p, "branches", "Branches", locals.len(), true, Some(crate::i18n::t("Branch mới tại HEAD"))) };
    if add && !repo.refuse(ctx, HeadOp::NewRef) {
        prompt = Some(Prompt::new(PKind::Branch { from: "HEAD".into() }));
    }
    if open || filtering {
        for b in locals {
            let name = b["name"].as_str().unwrap_or("").to_string();
            let head = b["head"].as_bool().unwrap_or(false);
            let (ahead, behind, gone) = parse_track(b["track"].as_str().unwrap_or(""));
            let track = if gone {
                crate::i18n::t("mất upstream").to_string()
            } else {
                [(ahead, '↑'), (behind, '↓')].iter().filter(|x| x.0 > 0).map(|(n, c)| format!("{c}{n}")).collect::<Vec<_>>().join(" ")
            };
            let up = b["upstream"].as_str().filter(|u| !u.is_empty()).map(|up| format!("→ {up}"));
            let vs = if head { None } else { repo.ahead_behind.get(&name).map(|(a, bh)| ahead_behind_text(&head_name, *a, *bh)) };
            let tip = match (up, vs) {
                (Some(u), Some(v)) => Some(format!("{u}\n{v}")),
                (u, v) => u.or(v),
            };
            let r = ref_row(ui, p, "branch", &name, &track, head, false, tip);
            if r.clicked() {
                jump = b["sha"].as_str().map(str::to_string);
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
                    // Asks first, like the drag-and-drop merge: a misclick would rewrite the working tree.
                    prompt = Some(Prompt::confirm(crate::i18n::tf(format!("Merge {} vào {}?", name, head_name)), "Merge", &["merge", "--no-edit", &name]));
                    ui.close();
                }
                if !head && ui.button(crate::i18n::tf(format!("Rebase branch hiện tại lên {name}"))).clicked() {
                    prompt = Some(Prompt::confirm(crate::i18n::tf(format!("Rebase branch hiện tại lên {name}?")), "Rebase", &["rebase", &name]));
                    ui.close();
                }
                if !head && ui.button(crate::i18n::tf(format!("So sánh {name} với branch hiện tại"))).clicked() {
                    cmp = Some((repo.head_name(), name.clone()));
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
                    let text = crate::i18n::tf(format!("Push branch {name} lên {remote} (và đặt upstream)?"));
                    prompt = Some(Prompt::confirm(text, "Push", &["push", "-u", &remote, &name]));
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
                if ui.button(crate::i18n::t("Sao chép tên")).clicked() {
                    ui.ctx().copy_text(name.clone());
                    ui.close();
                }
            });
        }
    }
    let (open, add) = if hidden(remotes_shown.len()) { (false, false) } else { kit::section(ui, p, "remotes", "Remotes", remotes_shown.len(), true, Some(crate::i18n::t("Thêm remote"))) };
    if add {
        prompt = Some(Prompt::new(PKind::Remote));
    }
    if open || filtering {
        let local_names: Vec<String> = refs["locals"].as_array().into_iter().flatten().filter_map(|b| b["name"].as_str()).map(str::to_string).collect();
        let remote_names = repo.remote_names();
        for b in remotes_shown {
            let name = b["name"].as_str().unwrap_or("").to_string();
            let vs = repo.ahead_behind.get(&name).map(|(a, bh)| ahead_behind_text(&head_name, *a, *bh));
            let r = ref_row(ui, p, "remote", &name, "", false, false, vs);
            let parts = split_remote(&name, &remote_names).map(|x| (x.0.to_string(), x.1.to_string()));
            let checkout = parts.as_ref().filter(|x| x.1 != "HEAD").map(|x| remote_checkout(&name, &x.1, &local_names));
            if r.clicked() {
                jump = b["sha"].as_str().map(str::to_string);
            }
            if let Some(args) = checkout.as_ref().filter(|_| r.double_clicked()) {
                action = Some(("Checkout".into(), args.clone()));
            }
            r.context_menu(|ui| {
                if let Some((rem, local)) = parts {
                    if let Some(args) = checkout {
                        if ui.button(crate::i18n::tf(format!("Checkout thành {local}"))).clicked() {
                            action = Some(("Checkout".into(), args));
                            ui.close();
                        }
                    }
                    if ui.button(crate::i18n::tf(format!("Merge {name} vào branch hiện tại"))).clicked() {
                        // Asks first, like the drag-and-drop merge: a misclick would rewrite the working tree.
                        prompt = Some(Prompt::confirm(crate::i18n::tf(format!("Merge {} vào {}?", name, head_name)), "Merge", &["merge", "--no-edit", &name]));
                        ui.close();
                    }
                    if ui.button(crate::i18n::tf(format!("So sánh {name} với branch hiện tại"))).clicked() {
                        cmp = Some((repo.head_name(), name.clone()));
                        ui.close();
                    }
                    ui.separator();
                    if ui.button(crate::i18n::t("Branch mới từ đây…")).clicked() {
                        prompt = Some(Prompt::new(PKind::Branch { from: name.clone() }));
                        ui.close();
                    }
                    if ui.button(crate::i18n::t("Sao chép tên")).clicked() {
                        ui.ctx().copy_text(name.clone());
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
    let (open, add) = if hidden(tags_shown.len()) { (false, false) } else { kit::section(ui, p, "tags", "Tags", tags_shown.len(), false, Some(crate::i18n::t("Tag mới tại HEAD"))) };
    if add && !repo.refuse(ctx, HeadOp::NewRef) {
        prompt = Some(Prompt::new(PKind::Tag { at: "HEAD".into() }));
    }
    if open || filtering {
        if n("tags") == 0 && !filtering {
            ui.label(RichText::new(crate::i18n::t("Chưa có tag. Ctrl+Shift+T tạo tag tại HEAD.")).size(11.5).color(p.fg3));
        }
        for b in tags_shown {
            let name = b["name"].as_str().unwrap_or("").to_string();
            let r = ref_row(ui, p, "tag", &name, "", false, false, None);
            if r.clicked() {
                jump = b["sha"].as_str().map(str::to_string);
            }
            r.context_menu(|ui| {
                if ui.button(crate::i18n::tf(format!("Push lên {remote}"))).clicked() {
                    prompt = Some(Prompt::confirm(crate::i18n::tf(format!("Push tag {name} lên {remote}?")), "Push tag", &["push", &remote, &format!("refs/tags/{name}")]));
                    ui.close();
                }
                if ui.button("Checkout").clicked() {
                    action = Some(("Checkout".into(), vec!["checkout".into(), name.clone()]));
                    ui.close();
                }
                if ui.button(crate::i18n::tf(format!("So sánh {name} với branch hiện tại"))).clicked() {
                    cmp = Some((name.clone(), repo.head_name()));
                    ui.close();
                }
                if ui.button(crate::i18n::t("Branch mới từ đây…")).clicked() {
                    prompt = Some(Prompt::new(PKind::Branch { from: name.clone() }));
                    ui.close();
                }
                if ui.button(crate::i18n::t("Sao chép tên")).clicked() {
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
        if stash_n == 0 {
            ui.label(RichText::new(crate::i18n::t("Chưa có stash. Ctrl+Shift+S cất thay đổi đang làm.")).size(11.5).color(p.fg3));
        }
        for s in refs["stashes"].as_array().into_iter().flatten() {
            let reference = s["ref"].as_str().unwrap_or("").to_string();
            let sha = s["sha"].as_str().unwrap_or("").to_string();
            let on = repo.selected.as_deref() == Some(sha.as_str()) && repo.review.is_none() && repo.compare.is_none();
            let hint = crate::i18n::t("Nhấp để xem thay đổi trước khi áp dụng");
            let tip = match s["time"].as_i64().filter(|t| *t > 0) {
                Some(t) => format!("{} ({})\n{hint}", fmt_date(t), rel_date(t)),
                None => hint.to_string(),
            };
            let r = ref_row(ui, p, "stash", &reference, s["msg"].as_str().unwrap_or(""), false, on, Some(tip));
            if r.clicked() {
                jump = Some(sha.clone());
            }
            r.context_menu(|ui| {
                if ui.button(crate::i18n::t("Xem thay đổi")).clicked() {
                    jump = Some(sha.clone());
                    ui.close();
                }
                ui.separator();
                if ui.button(crate::i18n::t("Áp dụng")).clicked() {
                    stash_act = Some(("apply", reference.clone(), sha.clone()));
                    ui.close();
                }
                if ui.button("Pop").clicked() {
                    stash_act = Some(("pop", reference.clone(), sha.clone()));
                    ui.close();
                }
                if ui.button(crate::i18n::t("Áp dụng vào branch mới…")).on_hover_text(crate::i18n::t("Tạo branch từ commit lúc cất stash, áp dụng stash ở đó rồi bỏ nó: không xung đột với thay đổi mới hơn (git stash branch)")).clicked() {
                    prompt = Some(Prompt::new(PKind::StashBranch { stash: reference.clone() }).on_stash(&reference, &sha));
                    ui.close();
                }
                if ui.button(crate::i18n::t("Sao chép lời nhắn")).clicked() {
                    ui.ctx().copy_text(s["msg"].as_str().unwrap_or("").to_string());
                    ui.close();
                }
                ui.separator();
                if ui.button(crate::i18n::t("Bỏ…")).clicked() {
                    prompt = Some(Prompt::confirm(crate::i18n::tf(format!("Bỏ {reference}? Thay đổi trong đó sẽ mất.")), crate::i18n::t("Bỏ"), &["stash", "drop", &reference]).on_stash(&reference, &sha));
                    ui.close();
                }
            });
        }
    }
    links_ui(ui, p, repo);
    if let Some((op, reference, sha)) = stash_act {
        repo.stash_run(ctx, op, &reference, &sha);
    }
    if prompt.is_some() {
        repo.prompt = prompt;
    }
    if let Some(sha) = jump {
        repo.jump_to(ctx, &sha);
    }
    if let Some((a, b)) = cmp {
        repo.start_compare(ctx, a, b, false);
    }
    if let Some((b, h)) = compare {
        repo.start_review(ctx, b, h);
    }
    if let Some((label, args)) = action {
        let a: Vec<&str> = args.iter().map(String::as_str).collect();
        if a.first() == Some(&"checkout") {
            // Leaving a detached HEAD with commits on no branch asks first.
            repo.checkout(ctx, &a);
        } else {
            repo.git(ctx, &label, &a);
        }
    }
}

/// The sidebar's read-only Worktrees (when there is more than the main one) and Submodules
/// sections. Double-click opens one in its own tab.
fn links_ui(ui: &mut egui::Ui, p: &Palette, repo: &mut Repo) {
    let mut open: Option<String> = None;
    let menu = |ui: &mut egui::Ui, path: &str, can_open: bool, open: &mut Option<String>| {
        if ui.add_enabled(can_open, egui::Button::new(crate::i18n::t("Mở trong tab mới"))).clicked() {
            *open = Some(path.to_string());
            ui.close();
        }
        if ui.add_enabled(can_open, egui::Button::new(crate::i18n::t("Hiện trong Explorer"))).clicked() {
            let _ = devsuite_server::onedrive::open_in_shell(std::path::Path::new(path), false);
            ui.close();
        }
        if ui.button(crate::i18n::t("Sao chép đường dẫn")).clicked() {
            ui.ctx().copy_text(path.to_string());
            ui.close();
        }
    };
    if repo.worktrees.len() > 1 {
        let (open_sec, _) = kit::section(ui, p, "worktrees", "Worktrees", repo.worktrees.len(), false, None);
        if open_sec {
            for w in &repo.worktrees {
                let path = w.path.to_string_lossy().replace('/', "\\");
                let name = w.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| path.clone());
                let here = same_dir(&w.path, &repo.path);
                let mut extra = w.branch.clone().unwrap_or_else(|| short(&w.sha).to_string());
                if w.main {
                    extra = crate::i18n::tf(format!("{extra} · chính"));
                }
                if w.locked {
                    extra = crate::i18n::tf(format!("{extra} · đã khoá"));
                }
                if w.missing {
                    extra = crate::i18n::tf(format!("{extra} · thiếu thư mục"));
                }
                let tip = if here { crate::i18n::tf(format!("{path}\nĐang mở ở tab này")) } else { crate::i18n::tf(format!("{path}\nNhấp đúp để mở trong tab mới")) };
                let r = ref_row(ui, p, "folder", &name, &extra, here, false, Some(tip));
                let can = !here && !w.missing;
                if r.double_clicked() && can {
                    open = Some(path.clone());
                }
                r.context_menu(|ui| menu(ui, &path, can, &mut open));
            }
        }
    }
    if !repo.submodules.is_empty() {
        let (open_sec, _) = kit::section(ui, p, "submodules", "Submodules", repo.submodules.len(), false, None);
        if open_sec {
            for s in &repo.submodules {
                let full = PathBuf::from(&repo.path).join(s.path.replace('/', "\\"));
                let path = full.to_string_lossy().into_owned();
                let ready = s.ready;
                let sha = s.sha.as_deref().map(short).unwrap_or("").to_string();
                let extra = match (ready, sha.is_empty()) {
                    (true, _) => sha,
                    (false, true) => crate::i18n::t("chưa khởi tạo").to_string(),
                    (false, false) => crate::i18n::tf(format!("{sha} · chưa khởi tạo")),
                };
                let mut tip = format!("{}\n{}", s.path, s.url);
                if let Some(b) = &s.branch {
                    tip.push_str(&format!("\nbranch: {b}"));
                }
                tip.push('\n');
                tip.push_str(if ready { crate::i18n::t("Nhấp đúp để mở trong tab mới") } else { crate::i18n::t("Chưa khởi tạo: chạy git submodule update --init trong Terminal") });
                let r = ref_row(ui, p, "git", &s.path, &extra, false, false, Some(tip));
                if r.double_clicked() && ready {
                    open = Some(path.clone());
                }
                r.context_menu(|ui| {
                    menu(ui, &path, ready, &mut open);
                    if ui.button(crate::i18n::t("Sao chép URL")).clicked() {
                        ui.ctx().copy_text(s.url.clone());
                        ui.close();
                    }
                });
            }
        }
    }
    if open.is_some() {
        repo.open_req = open;
    }
}

fn graph_ui(ui: &mut egui::Ui, p: &Palette, repo: &mut Repo, snap: &Value, ctx: &egui::Context) {
    let rows: &[Value] = snap["rows"].as_array().map_or(&[][..], Vec::as_slice);
    let query = parse_query(&repo.filter);
    let f = query.text.to_lowercase();
    let author = query.author.as_ref().map(|a| a.to_lowercase());
    // Commits whose whole message matched (`git log --grep`), when that search is on.
    let deep = repo.deep_hits.as_ref().filter(|(q, _)| repo.deep && q.to_lowercase() == f).map(|(_, h)| h);
    // Commits touching the `path:` part; none yet while it is being searched.
    let by_path = query.path.as_ref().map(|part| repo.path_hits.as_ref().filter(|(q, _)| q == part).map(|(_, h)| h));
    let idx: Vec<usize> = (0..rows.len())
        .filter(|&i| {
            let r = &rows[i];
            let sha = r["sha"].as_str().unwrap_or("");
            let text = f.is_empty() || r["subject"].as_str().unwrap_or("").to_lowercase().contains(&f) || r["author"].as_str().unwrap_or("").to_lowercase().contains(&f) || sha.starts_with(&f) || deep.is_some_and(|h| h.contains(sha));
            let who = author.as_ref().is_none_or(|a| r["author"].as_str().unwrap_or("").to_lowercase().contains(a.as_str()));
            let path = by_path.is_none_or(|h| h.is_some_and(|h| h.contains(sha)));
            text && who && path
        })
        .collect();
    let filtered = !f.is_empty() || query.author.is_some() || query.path.is_some();
    let lanes = snap["lanes"].as_u64().unwrap_or(1).max(1) as f32;
    let graph_w = if !filtered { (lanes * LANE_W + 10.0).min(220.0) } else { 0.0 };
    let by_sha = &snap["refs"]["bySha"];
    let mut click = None;
    let mut prompt: Option<Prompt> = None;
    let mut undo = false;
    let head_oid = snap["status"]["oid"].as_str().unwrap_or("").to_string();
    let can_undo = repo.can_undo();
    let wip_n = snap["status"]["staged"].as_array().map_or(0, Vec::len) + snap["status"]["unstaged"].as_array().map_or(0, Vec::len);
    let (mut drag_start, mut drop_target) = (None::<String>, None::<String>);
    ui.spacing_mut().item_spacing.y = 0.0;
    // Column header, like the WebView app's commit table.
    let [_, col_sha, col_date, col_author] = GRAPH_LEADS;
    // A narrow graph drops the author, then the date, then the SHA (they show on hover) rather
    // than drawing them over the lanes and the message.
    // Ref badges stand before the message: room for one of them too.
    let cols = graph_cols(ui.available_width(), graph_w + 120.0);
    let lead = GRAPH_LEADS[cols];
    {
        let (hr, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 22.0), egui::Sense::hover());
        let painter = ui.painter();
        painter.rect_filled(hr, 0.0, p.panel);
        painter.hline(hr.x_range(), hr.bottom() - 0.5, Stroke::new(1.0, p.border));
        let font = egui::FontId::proportional(11.5);
        let right = hr.right() - 8.0;
        painter.text(Pos2::new(hr.left() + 10.0, hr.center().y), egui::Align2::LEFT_CENTER, crate::i18n::t("Mô tả"), font.clone(), p.fg3);
        if cols >= 3 {
            painter.text(Pos2::new(right - col_author, hr.center().y), egui::Align2::LEFT_CENTER, crate::i18n::t("Tác giả"), font.clone(), p.fg3);
        }
        if cols >= 2 {
            painter.text(Pos2::new(right - col_date, hr.center().y), egui::Align2::LEFT_CENTER, crate::i18n::t("Ngày"), font.clone(), p.fg3);
        }
        if cols >= 1 {
            painter.text(Pos2::new(right - col_sha, hr.center().y), egui::Align2::LEFT_CENTER, "SHA", font, p.fg3);
        }
    }
    if idx.is_empty() {
        let title = |t: &str| RichText::new(t.to_string()).family(crate::theme::semibold()).size(15.0);
        if filtered {
            let searching = repo.deep && repo.deep_req.is_some();
            let help = if searching {
                crate::i18n::t("Đang tìm trong nội dung message…")
            } else if query.path.is_some() && repo.path_req.is_some() {
                crate::i18n::t("Đang tìm commit sửa đường dẫn này…")
            } else if query.path.is_some() || query.author.is_some() {
                crate::i18n::t("Không commit nào đã tải khớp mọi điều kiện (author:, path: và phần chữ còn lại). Bấm Tải thêm để xem commit cũ hơn.")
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
    // ↑ / ↓ (Page Up / Down, Home / End) move the selection; the details follow. Not while
    // typing, in a dialog or in a file view (it has its own list).
    let sel_pos = repo.selected.as_deref().and_then(|s| idx.iter().position(|&i| rows[i]["sha"] == s));
    let page = ((repo.graph_view.1 / ROW_H).floor() as i64 - 1).max(1);
    let keys_free = ctx.memory(|m| m.focused().is_none()) && repo.prompt.is_none() && repo.drop_menu.is_none() && repo.view.is_none() && repo.drag.is_none() && !modal_open(ctx);
    let delta = if keys_free {
        ui.input_mut(|i| {
            [(egui::Key::ArrowDown, 1), (egui::Key::ArrowUp, -1), (egui::Key::PageDown, page), (egui::Key::PageUp, -page), (egui::Key::End, i64::MAX / 4), (egui::Key::Home, -(i64::MAX / 4))]
                .into_iter()
                .find(|(k, _)| i.consume_key(egui::Modifiers::NONE, *k))
                .map(|x| x.1)
        })
    } else {
        None
    };
    if let Some(k) = delta.and_then(|d| step_row(idx.len(), sel_pos, d)) {
        click = rows[idx[k]]["sha"].as_str().map(str::to_string);
        let (off, view_h) = repo.graph_view;
        if let Some(o) = scroll_for_row(off, view_h, k as f32 * ROW_H, ROW_H) {
            repo.graph_scroll = Some(o);
        }
    }
    // Per repository: another tab's scroll position means nothing here.
    let mut area = egui::ScrollArea::vertical().id_salt(("git-graph", repo.path.clone())).auto_shrink(false);
    let mut web: Option<String> = None;
    if let Some(o) = repo.graph_scroll.take() {
        area = area.vertical_scroll_offset(o);
    }
    let ctrl = ui.input(|i| i.modifiers.command);
    let mut cmp_with: Option<(String, String)> = None;
    let picked = repo.selected.clone().filter(|s| s != "WIP");
    let sha_font = egui::FontId::monospace(11.5);
    let sha_dy = level(ui.painter(), &sha_font, &egui::FontId::proportional(12.5));
    let out = area.show_rows(ui, ROW_H, idx.len(), |ui, range| {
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
                painter.rect_filled(egui::Rect::from_min_size(rect.min, egui::vec2(3.0, rect.height())), 0.0, p.accent);
            } else if resp.hovered() {
                painter.rect_filled(rect, 0.0, if p.dark { p.bg3 } else { p.bg2 });
            }
            // Graph: lanes go straight down; a lane that moves over, a branch leaving a commit
            // and a merge coming in are drawn as smooth curves.
            if graph_w > 0.0 {
                let gp = painter.with_clip_rect(egui::Rect::from_x_y_ranges(rect.left()..=rect.left() + graph_w, rect.y_range()));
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
                        let stroke = Stroke::new(1.8, lane_color_on(v[3], p.dark));
                        if (a.x - b.x).abs() < 0.5 {
                            gp.line_segment([a, b], stroke);
                        } else {
                            let ym = (a.y + b.y) / 2.0;
                            gp.add(egui::epaint::CubicBezierShape::from_points_stroke([a, Pos2::new(a.x, ym), Pos2::new(b.x, ym), b], false, Color32::TRANSPARENT, stroke));
                        }
                    }
                }
                let lane = r["g"]["idx"].as_u64().unwrap_or(0) as u16;
                let c = Pos2::new(x(lane), mid);
                let col = lane_color_on(lane, p.dark);
                let ring = if sel { p.sel } else { p.bg };
                if r["wip"].as_bool().unwrap_or(false) {
                    gp.circle(c, 4.5, ring, Stroke::new(1.6, p.fg3));
                } else if r["parents"].as_array().is_some_and(|a| a.len() > 1) {
                    // A merge commit: a hollow ring in the lane's colour.
                    gp.circle(c, 4.8, ring, Stroke::new(2.2, col));
                } else {
                    gp.circle(c, 4.5, col, Stroke::new(1.5, ring));
                }
                if sha == head_oid {
                    // HEAD: an outer ring.
                    gp.circle_stroke(c, 7.5, Stroke::new(1.4, col));
                }
            }
            // Text
            let right = rect.right() - 8.0;
            // The Description column ends where Author starts. Ref badges stay inside it, keep
            // room for the start of the message and fold the rest into "+N".
            let desc_end = right - lead - 12.0;
            let desc = painter.with_clip_rect(egui::Rect::from_x_y_ranges(rect.left()..=desc_end.max(rect.left()), rect.y_range()));
            let mut tx = rect.left() + graph_w + 6.0;
            let mid_y = rect.center().y;
            // A tooltip already shown for this row (the refs one): the columns' one waits.
            let mut tipped = false;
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
                    tipped = true;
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
                if cols >= 2 {
                    let dr = painter.text(Pos2::new(right - col_date, mid_y), egui::Align2::LEFT_CENTER, &date, egui::FontId::proportional(12.5), p.fg2);
                    if ui.rect_contains_pointer(dr) {
                        tipped = true;
                        egui::Tooltip::always_open(ui.ctx().clone(), ui.layer_id(), egui::Id::NULL.with(("git-date", sha)), egui::PopupAnchor::Pointer).show(|ui| ui.label(fmt_date(t)));
                    }
                }
                if cols >= 1 {
                    painter.text(Pos2::new(right - col_sha, mid_y + sha_dy), egui::Align2::LEFT_CENTER, short(sha), sha_font.clone(), p.fg3);
                }
                let author = r["author"].as_str().unwrap_or("");
                if cols >= 3 {
                    let mut aj = egui::text::LayoutJob::simple_singleline(author.to_string(), egui::FontId::proportional(12.5), p.fg2);
                    aj.wrap = egui::text::TextWrapping::truncate_at_width(col_author - col_date - 12.0);
                    let ag = painter.layout_job(aj);
                    painter.galley(Pos2::new(right - col_author, mid_y - ag.size().y / 2.0), ag, p.fg2);
                } else if !tipped && repo.drag.is_none() && ui.rect_contains_pointer(rect) {
                    // The columns left out: on hover.
                    egui::Tooltip::always_open(ui.ctx().clone(), ui.layer_id(), egui::Id::NULL.with(("git-meta", sha)), egui::PopupAnchor::Pointer).show(|ui| ui.label(format!("{}  ·  {author}  ·  {}", short(sha), fmt_date(t))));
                }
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
                match picked.as_deref() {
                    // Ctrl+click: compare the commit picked before with this one.
                    Some(a) if ctrl && sha != "WIP" && a != sha => cmp_with = Some((a.to_string(), sha.to_string())),
                    _ => click = Some(sha.to_string()),
                }
            }
            if sha != "WIP" {
                let sha_s = sha.to_string();
                resp.context_menu(|ui| {
                    if let Some(a) = picked.as_ref().filter(|a| **a != sha_s) {
                        if ui.button(crate::i18n::tf(format!("So sánh {} với commit này", short(a)))).on_hover_text(crate::i18n::t("Ctrl+nhấp cũng so sánh với commit đang chọn")).clicked() {
                            cmp_with = Some((a.clone(), sha_s.clone()));
                            ui.close();
                        }
                    }
                    if ui.button(crate::i18n::t("So sánh với working tree")).clicked() {
                        cmp_with = Some((sha_s.clone(), String::new()));
                        ui.close();
                    }
                    ui.separator();
                    if ui.button(crate::i18n::t("Checkout commit này (detached)…")).clicked() {
                        let mut text = crate::i18n::tf(format!("Checkout {} ở trạng thái detached HEAD? Commit tạo ra sau đó không thuộc branch nào cho tới khi bạn tạo branch.", short(&sha_s)));
                        // Already detached with commits of its own: they would be left behind.
                        if let Some(w) = repo.leave_warning() {
                            text = format!("{text}\n\n{w}");
                        }
                        prompt = Some(Prompt::confirm(text, "Checkout", &["checkout", &sha_s]));
                        ui.close();
                    }
                    let merge = r["parents"].as_array().is_some_and(|a| a.len() > 1);
                    let tip = |r: egui::Response| if merge { r.on_hover_text(crate::i18n::t("Merge commit: chọn cha làm mốc (-m)")) } else { r };
                    if tip(ui.button("Cherry-pick…")).clicked() {
                        prompt = Some(repo.pick_prompt("cherry-pick", &sha_s, subj));
                        ui.close();
                    }
                    if tip(ui.button("Revert…")).clicked() {
                        prompt = Some(repo.pick_prompt("revert", &sha_s, subj));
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
                    if ui.button(crate::i18n::t("Sao chép SHA")).clicked() {
                        ui.ctx().copy_text(sha_s.clone());
                        ui.close();
                    }
                    if ui.button(crate::i18n::t("Sao chép nội dung commit")).clicked() {
                        // The full message when this commit's details are loaded, else its subject.
                        let msg = repo.detail.as_ref().filter(|d| d["sha"] == sha_s.as_str()).map(|d| compose_message(d["subject"].as_str().unwrap_or(""), d["body"].as_str().unwrap_or(""))).unwrap_or_else(|| subj.to_string());
                        ui.ctx().copy_text(msg);
                        ui.close();
                    }
                    if ui.button(crate::i18n::t("Mở commit trên web")).on_hover_text(crate::i18n::t("Trang của commit trên GitHub, GitLab, Bitbucket… theo URL của remote")).clicked() {
                        web = Some(sha_s.clone());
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
        // A release outside the window may never be reported: no button held ends the drag too.
        // Only a real release over a row drops.
        let (released, held) = ctx.input(|i| (i.pointer.any_released(), i.pointer.any_down()));
        if released || !held {
            repo.drag = None;
            if let (true, Some(t), Some(pos)) = (released, drop_target, ctx.pointer_hover_pos()) {
                if t != src {
                    repo.drop_menu = Some((src, t, pos));
                }
            }
        }
    }
    repo.graph_view = (out.state.clamped_offset().y, out.inner_rect.height());
    drop_menu_ui(ctx, p, repo, rows, by_sha);
    if let Some(s) = click {
        // A file view shows its own diff: picking a commit goes back to the commit's details.
        repo.view = None;
        repo.select(ctx, &s);
    }
    if let Some((a, b)) = cmp_with {
        repo.start_compare(ctx, a, b, false);
    }
    if prompt.is_some() {
        repo.prompt = prompt;
    }
    if undo {
        repo.undo_commit(ctx);
    }
    if let Some(sha) = web {
        repo.open_on_web(ctx, &sha);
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
            ui.set_width(340.0);
            ui.add(egui::Label::new(RichText::new(format!("{} → {}", short(&src), dst_label)).family(crate::theme::semibold())).truncate());
            ui.add(egui::Label::new(RichText::new(subj(&src)).size(12.0).color(p.fg2)).truncate());
            ui.separator();
            // Rows as in every other menu, not buttons each as wide as its text.
            egui::containers::menu::menu_style(ui.style_mut());
            ui.with_layout(egui::Layout::top_down_justified(egui::Align::Min), |ui| {
            if ui.button(crate::i18n::tf(format!("Cherry-pick {} vào {head}", short(&src)))).clicked() {
                pick = Some(repo.pick_prompt("cherry-pick", &src, &subj(&src)));
            }
            // Dropped on the current branch itself: nothing to rebase it onto.
            if dst_branch.as_ref() != Some(&head) && ui.button(crate::i18n::tf(format!("Rebase {head} lên {dst_label}"))).clicked() {
                pick = Some(Prompt::confirm(crate::i18n::tf(format!("Rebase {head} lên {dst_label}? Các commit của {head} sẽ được viết lại.")), "Rebase", &["rebase", &dst]));
            }
            if let Some(b) = src_branch.as_ref().filter(|b| **b != head) {
                if ui.button(crate::i18n::tf(format!("Rebase {b} lên {dst_label}"))).clicked() {
                    let mut text = crate::i18n::tf(format!("Rebase {b} lên {dst_label}? Git sẽ checkout {b} trước."));
                    if let Some(w) = repo.leave_warning() {
                        text = format!("{text}\n\n{w}");
                    }
                    pick = Some(Prompt::confirm(text, "Rebase", &["rebase", &dst, b]));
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
            kit::skeleton(ui, p, 6);
        }
        return;
    };
    let sha = d["sha"].as_str().unwrap_or("").to_string();
    // A stash: what it holds, with apply / pop / drop right here, so it is read before applying.
    let stash = repo.stash_of(&sha);
    let mut stash_act: Option<(&str, String)> = None;
    if let Some((reference, _)) = &stash {
        egui::Frame::new().fill(p.accent.gamma_multiply(if p.dark { 0.16 } else { 0.08 })).stroke(Stroke::new(1.0, p.accent.gamma_multiply(0.5))).corner_radius(6).inner_margin(egui::Margin::symmetric(8, 6)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                icons::show(ui, "stash", 14.0, p.accent);
                ui.label(RichText::new(reference).family(crate::theme::semibold()));
                ui.label(RichText::new(crate::i18n::t("Xem trước — chưa áp dụng")).size(12.0).color(p.fg2));
            });
            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                let busy = repo.op_req.is_some();
                if primary_if(ui, p, !busy, crate::i18n::t("Áp dụng")).on_hover_text(crate::i18n::t("Áp dụng vào working tree, giữ stash (git stash apply)")).clicked() {
                    stash_act = Some(("apply", reference.clone()));
                }
                if btn_if(ui, p, !busy, "Pop").on_hover_text(crate::i18n::t("Áp dụng rồi bỏ stash (git stash pop)")).clicked() {
                    stash_act = Some(("pop", reference.clone()));
                }
                // Icons where the words would send the last button to a row of its own.
                let (to_branch, drop) = (crate::i18n::t("Áp dụng vào branch mới…"), crate::i18n::t("Bỏ…"));
                let gap = ui.spacing().item_spacing.x;
                let words = ui.available_width() >= text_w(ui, crate::i18n::t("Áp dụng")) * 1.1 + text_w(ui, "Pop") + text_w(ui, to_branch) + text_w(ui, drop) + 98.0 + 3.0 * gap;
                let small = |ui: &mut egui::Ui, icon: &str, label: &str| if words { btn_if(ui, p, !busy, label) } else { ui.add_enabled(!busy, |ui: &mut egui::Ui| kit::btn(ui, p, icon, "")).on_hover_text(label) };
                if small(ui, "branch", to_branch).on_hover_text(crate::i18n::t("Tạo branch từ commit lúc cất stash, áp dụng stash ở đó rồi bỏ nó: không xung đột với thay đổi mới hơn (git stash branch)")).clicked() {
                    repo.prompt = Some(Prompt::new(PKind::StashBranch { stash: reference.clone() }).on_stash(reference, &sha));
                }
                if small(ui, "trash", drop).clicked() {
                    repo.prompt = Some(Prompt::confirm(crate::i18n::tf(format!("Bỏ {reference}? Thay đổi trong đó sẽ mất.")), crate::i18n::t("Bỏ"), &["stash", "drop", reference]).on_stash(reference, &sha));
                }
            });
        });
        ui.add_space(6.0);
    }
    ui.label(RichText::new(d["subject"].as_str().unwrap_or("")).family(crate::theme::semibold()).size(15.0));
    let body = d["body"].as_str().unwrap_or("");
    if !body.is_empty() {
        ui.label(RichText::new(body).color(p.fg2));
    }
    // Who on one line, then when with the buttons at the right edge: wrapped, they landed anywhere.
    let who = format!("{} <{}>", d["author"].as_str().unwrap_or(""), d["email"].as_str().unwrap_or(""));
    ui.add(egui::Label::new(RichText::new(who).size(12.0).color(p.fg2)).truncate());
    let roomy = ui.available_width() >= 320.0;
    row30(ui, |ui| {
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            // A stash is not on any remote.
            if stash.is_none() && !repo.remote_names().is_empty() && kit::btn(ui, p, "external", if roomy { "Web" } else { "" }).on_hover_text(crate::i18n::t("Mở commit trên web")).clicked() {
                repo.open_on_web(ctx, &sha);
            }
            if kit::btn(ui, p, "copy", if roomy { sha.get(..10).unwrap_or(&sha) } else { short(&sha) }).on_hover_text(crate::i18n::t("Sao chép SHA")).clicked() {
                ui.ctx().copy_text(sha.clone());
                kit::toast(ui.ctx(), kit::Kind::Ok, crate::i18n::t("Đã sao chép SHA"));
            }
            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                ui.add(egui::Label::new(RichText::new(fmt_date(d["time"].as_i64().unwrap_or(0))).size(12.0).color(p.fg3)).truncate());
            });
        });
    });
    let parents = d["parents"].as_array().map_or(0, Vec::len);
    if parents > 1 && stash.is_none() {
        ui.label(RichText::new(crate::i18n::tf(format!("Merge commit ({parents} cha) — file và diff so với cha thứ nhất."))).size(12.0).color(p.fg3));
    }
    ui.separator();
    let base = d["base"].as_str().map(str::to_string);
    let files: &[Value] = d["files"].as_array().map_or(&[][..], Vec::as_slice);
    // (path, the stash's untracked-files commit when the file is one of those)
    let mut pick: Option<(String, Option<String>)> = None;
    let mut view: Option<(ViewKind, String)> = None;
    let mut restore: Option<Prompt> = None;
    if files.is_empty() {
        ui.label(RichText::new(if stash.is_some() { crate::i18n::t("Stash này trống.") } else { crate::i18n::t("Commit này không đổi file nào.") }).size(12.0).color(p.fg3));
    } else {
        ui.label(RichText::new(count_word(files.len(), "file")).size(12.0).color(p.fg3));
    }
    let gap = std::mem::replace(&mut ui.spacing_mut().item_spacing.y, 1.0);
    // As tall as the pane allows; the pane itself scrolls for a long message above the list.
    let list_h = (ui.clip_rect().height() - 110.0).max(160.0);
    egui::ScrollArea::vertical().id_salt("commit-files").max_height(list_h).auto_shrink([false, true]).show_rows(ui, FILE_ROW_H, files.len(), |ui, range| {
        for f in &files[range] {
            let path = f["path"].as_str().unwrap_or("").to_string();
            let untracked = f["untrackedOf"].as_str().map(str::to_string);
            let sel = matches!(&repo.diff_sel, Some(DiffSel::Commit { path: p2, .. }) if *p2 == path);
            {
                let r = file_row(ui, p, if untracked.is_some() { "?" } else { f["st"].as_str().unwrap_or("M") }, &path, sel);
                let r = match untracked.is_some().then(|| crate::i18n::t("File chưa track được cất trong stash")) {
                    Some(n) => r.on_hover_text(format!("{path}\n{n}")),
                    None => r.on_hover_text(renamed(f["orig"].as_str(), &path)),
                };
                if r.clicked() {
                    pick = Some((path.clone(), untracked.clone()));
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
                    if ui.button(crate::i18n::t("Sao chép đường dẫn")).clicked() {
                        ui.ctx().copy_text(path.clone());
                        ui.close();
                    }
                    // A stash is applied, not picked file by file.
                    if stash.is_none() {
                        ui.separator();
                        restore = restore_menu(ui, restore_sources(f["st"].as_str().unwrap_or("M"), &path, f["orig"].as_str(), &sha, base.as_deref())).or(restore.take());
                    }
                });
            }
        }
    });
    ui.spacing_mut().item_spacing.y = gap;
    if restore.is_some() {
        repo.prompt = restore;
    }
    if let Some((k, path)) = view {
        repo.open_view(ctx, k, path);
        return;
    }
    if pick.is_some() {
        repo.file_click = true;
    }
    if pick.is_none() && repo.diff_sel.is_none() && repo.diff_req.is_none() {
        pick = files.first().map(|f| (f["path"].as_str().unwrap_or("").to_string(), f["untrackedOf"].as_str().map(str::to_string)));
    }
    match pick {
        // An untracked file of a stash lives in the stash's third parent, added there.
        Some((path, Some(u))) => repo.show_diff(ctx, DiffSel::Commit { sha: u, base: None, path }),
        Some((path, None)) => repo.show_diff(ctx, DiffSel::Commit { sha: sha.clone(), base, path }),
        None => {}
    }
    if let Some((op, reference)) = stash_act {
        repo.stash_run(ctx, op, &reference, &sha);
    }
}

/// The uncommitted changes: the file lists scroll and the commit box stays at the bottom, in
/// view. A pane too low for both scrolls as a whole.
fn wip_pane(ui: &mut egui::Ui, p: &Palette, repo: &mut Repo, snap: &Value, ctx: &egui::Context, actions: &mut Vec<Action>, prefs: &mut CommitPrefs) {
    let area = ui.available_rect_before_wrap();
    // A low pane gets a shorter box, so it and the lists are both in view.
    let compact = area.height() < 460.0;
    // The box's height, as it was drawn last (hints and a long description make it taller).
    let id = egui::Id::NULL.with(("git-composer-h", compact));
    let box_h = ui.ctx().memory(|m| m.data.get_temp::<f32>(id)).unwrap_or(if compact { 116.0 } else { 176.0 });
    let lists_h = area.height() - box_h - 4.0;
    let h = if lists_h >= 80.0 {
        egui::ScrollArea::vertical().id_salt("git-detail-scroll").auto_shrink(false).max_height(lists_h).show(ui, |ui| wip_ui(ui, p, repo, snap, ctx, actions));
        // Painted at the bottom without growing the pane when its height changes.
        let at = egui::Rect::from_min_max(Pos2::new(area.left(), area.bottom() - box_h), area.max);
        let mut ui = ui.new_child(egui::UiBuilder::new().id_salt("git-composer").max_rect(at).layout(egui::Layout::top_down(egui::Align::Min)));
        composer_ui(&mut ui, p, repo, snap, ctx, prefs, compact);
        ui.min_rect().height()
    } else {
        let out = egui::ScrollArea::vertical().id_salt("git-detail-scroll").auto_shrink(false).show(ui, |ui| {
            wip_ui(ui, p, repo, snap, ctx, actions);
            ui.scope(|ui| composer_ui(ui, p, repo, snap, ctx, prefs, compact)).response.rect.height()
        });
        out.inner
    };
    if (h - box_h).abs() > 0.5 {
        ui.ctx().memory_mut(|m| m.data.insert_temp(id, h));
        ui.ctx().request_repaint();
    }
}

fn wip_ui(ui: &mut egui::Ui, p: &Palette, repo: &mut Repo, snap: &Value, ctx: &egui::Context, actions: &mut Vec<Action>) {
    let st = &snap["status"];
    let unstaged: &[Value] = st["unstaged"].as_array().map_or(&[][..], Vec::as_slice);
    let staged: &[Value] = st["staged"].as_array().map_or(&[][..], Vec::as_slice);
    let mut sel: Option<DiffSel> = None;
    let mut action: Option<(String, Vec<String>)> = None;
    let busy = repo.op_req.is_some();
    let mut auto: Option<DiffSel> = None;
    let mut view: Option<(ViewKind, String)> = None;
    let mut prompt: Option<Prompt> = None;
    let mut ignore: Option<String> = None;
    let mut merge_open: Option<String> = None;
    // No commit yet: `restore --staged`, stash and amend need one.
    let unborn = repo.unborn();
    if unborn {
        repo.amend = false;
    }
    if repo.diff_sel.is_none() && repo.diff_req.is_none() {
        if let Some(f) = unstaged.first() {
            auto = Some(DiffSel::Unstaged { path: f["path"].as_str().unwrap_or("").into(), untracked: f["untracked"].as_bool().unwrap_or(false) });
        } else if let Some(f) = staged.first() {
            auto = Some(DiffSel::Staged { path: f["path"].as_str().unwrap_or("").into() });
        }
    }
    // Both headers stay in view: a list scrolls on its own once it is taller than its share.
    let natural = |n: usize| if n == 0 { 18.0 } else { n as f32 * (FILE_ROW_H + 1.0) };
    let total = ui.clip_rect().height() - 72.0 - 5.0 * ui.spacing().item_spacing.y;
    let (unstaged_h, staged_h) = list_shares(total, natural(unstaged.len()), natural(staged.len()));
    // `git reset` without paths also forgets a merge or cherry-pick in progress.
    let in_op = op_state(&repo.git_dir).is_some() || st["conflicts"].as_u64().unwrap_or(0) > 0;
    let mut unstage_all = false;
    // Many files picked with Ctrl / Shift+click; the ones no longer in the list drop out.
    if !repo.marks.is_empty() {
        let there: std::collections::HashSet<&str> = if repo.marks_staged { staged } else { unstaged }.iter().filter_map(|f| f["path"].as_str()).collect();
        repo.marks.retain(|m| there.contains(m.as_str()));
    }
    let mut clicked: Option<(bool, String, egui::Modifiers)> = None;
    // (staging, discarding) the marked files.
    let mut bulk: Option<bool> = None;
    let mut bulk_drop = false;
    let mut bulk_stash = false;
    let rebase = repo.rebasing();
    let mut list = |ui: &mut egui::Ui, title: &str, items: &[Value], staged_list: bool, list_h: f32, repo: &Repo| {
        let marked = if repo.marks_staged == staged_list { repo.marks.len() } else { 0 };
        row30(ui, |ui| {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if marked > 0 {
                    let label = if staged_list { crate::i18n::tf(format!("Bỏ stage {marked} file")) } else { crate::i18n::tf(format!("Stage {marked} file")) };
                    if btn_if(ui, p, !busy, &label).clicked() {
                        bulk = Some(!staged_list);
                    }
                    let tip = crate::i18n::tf(format!("Stash {marked} file đã chọn…"));
                    let r = ui.add_enabled(!busy && !unborn, |ui: &mut egui::Ui| kit::btn(ui, p, "stash", "")).on_hover_text(&tip);
                    if r.clicked() {
                        bulk_stash = true;
                    }
                } else if !items.is_empty() {
                    if staged_list {
                        if btn_if(ui, p, !busy, crate::i18n::t("Bỏ stage tất cả")).clicked() {
                            if in_op {
                                unstage_all = true;
                            } else {
                                action = Some((crate::i18n::t("Bỏ stage").into(), vec!["reset".into(), "-q".into()]));
                            }
                        }
                    } else {
                        let conflicts = items.iter().filter(|f| f["conflict"].as_bool().unwrap_or(false)).count();
                        let all = crate::i18n::t("Stage tất cả");
                        if btn_if(ui, p, !busy, all).clicked() {
                            if conflicts > 0 {
                                // Staging marks them resolved, conflict markers and all.
                                prompt = Some(Prompt::confirm(crate::i18n::tf(format!("Còn {conflicts} file xung đột. Stage tất cả sẽ đánh dấu chúng là đã giải quyết, kể cả khi còn dấu <<<<<<< trong file. Vẫn stage?")), "Stage", &["add", "-A"]));
                            } else {
                                action = Some(("Stage".into(), vec!["add".into(), "-A".into()]));
                            }
                        }
                        // `restore` refuses unmerged paths, so not during a conflict.
                        let edited: Vec<&str> = items.iter().filter(|f| can_drop(f)).filter_map(|f| f["path"].as_str()).collect();
                        // An icon where the words would push the list's title out.
                        let drop_all = crate::i18n::t("Huỷ tất cả…");
                        let words = ui.available_width() >= text_w(ui, drop_all) + 24.0 + text_w(ui, &format!("{title} ({})", items.len())) * 1.1 + 20.0;
                        let drop_btn = |ui: &mut egui::Ui| if words { btn_if(ui, p, !busy, drop_all) } else { ui.add_enabled(!busy, |ui: &mut egui::Ui| kit::btn(ui, p, "trash", "")).on_hover_text(drop_all) };
                        if !edited.is_empty() && conflicts == 0 && drop_btn(ui).clicked() {
                            prompt = Some(Prompt::confirm_input(crate::i18n::t("Huỷ mọi thay đổi chưa stage trong các file đã track? File chưa track và phần đã stage được giữ. Không thể hoàn tác."), crate::i18n::t("Huỷ thay đổi"), &DROP_ARGS, edited.join("\0")));
                        }
                    }
                }
                // Last, in the room the buttons left.
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    ui.add(egui::Label::new(RichText::new(format!("{title} ({})", items.len())).family(crate::theme::semibold())).truncate()).on_hover_text(crate::i18n::t("Nhấp đúp vào file để stage hoặc bỏ stage. Ctrl+nhấp hoặc Shift+nhấp để chọn nhiều file."));
                });
            });
        });
        if items.is_empty() {
            let text = if staged_list { crate::i18n::t("Chưa stage file nào — nhấp đúp vào một file ở trên.") } else { crate::i18n::t("Không có thay đổi chưa stage.") };
            ui.label(RichText::new(text).size(12.0).color(p.fg3));
        }
        // Only the rows in view are laid out: a folder of thousands of new files stays smooth.
        let gap = std::mem::replace(&mut ui.spacing_mut().item_spacing.y, 1.0);
        egui::ScrollArea::vertical().id_salt(title).max_height(list_h).min_scrolled_height(0.0).auto_shrink([false, true]).show_rows(ui, FILE_ROW_H, items.len(), |ui, range| {
            for f in &items[range] {
                let path = f["path"].as_str().unwrap_or("").to_string();
                let untracked = f["untracked"].as_bool().unwrap_or(false);
                let orig = f["orig"].as_str().filter(|_| staged_list);
                let me = if staged_list { DiffSel::Staged { path: path.clone() } } else { DiffSel::Unstaged { path: path.clone(), untracked } };
                {
                    let conflict = f["conflict"].as_bool().unwrap_or(false);
                    let is_marked = marked > 0 && repo.marks.contains(&path);
                    let on = if marked > 0 { is_marked } else { repo.diff_sel.as_ref() == Some(&me) };
                    let r = file_row(ui, p, if untracked { "?" } else if conflict { "!" } else { f["st"].as_str().unwrap_or("M") }, &path, on);
                    let r = r.on_hover_text(renamed(orig, &path));
                    // On the row under the pointer: stage / unstage it; on a conflict always the
                    // merge editor. Over the text, on the row's own colour.
                    let at = egui::Rect::from_min_max(Pos2::new(r.rect.right() - 28.0, r.rect.top()), r.rect.max);
                    let mut b = ui.new_child(egui::UiBuilder::new().id_salt("row-act").max_rect(at).layout(egui::Layout::right_to_left(egui::Align::Center)));
                    let over = ui.rect_contains_pointer(r.rect);
                    if conflict || (over && !busy) {
                        b.painter().rect_filled(at, 5.0, if on { p.sel } else if over { p.bg3 } else { p.bg });
                        b.add_space(2.0);
                        if conflict {
                            if kit::icon_btn(&mut b, p, "merge", crate::i18n::t("Mở trình gộp 3 bên")).clicked() {
                                merge_open = Some(path.clone());
                            }
                        } else if staged_list {
                            if kit::icon_btn(&mut b, p, "minus", crate::i18n::t("Bỏ stage")).clicked() {
                                action = Some((crate::i18n::t("Bỏ stage").into(), unstage_file(&path, orig, unborn)));
                            }
                        } else if kit::icon_btn(&mut b, p, "plus", "Stage").clicked() {
                            action = Some(("Stage".into(), vec!["add".into(), "--".into(), lit(&path)]));
                        }
                    }
                    let mods = ui.input(|i| i.modifiers);
                    if r.clicked() {
                        sel = Some(me.clone());
                        clicked = Some((staged_list, path.clone(), mods));
                    }
                    if mods.command || mods.shift {
                        // Two quick clicks while picking files do not stage one.
                    } else if r.double_clicked() && conflict {
                        // Staging would mark it resolved as it is.
                        merge_open = Some(path.clone());
                    } else if r.double_clicked() {
                        action = Some(if staged_list {
                            (crate::i18n::t("Bỏ stage").into(), unstage_file(&path, orig, unborn))
                        } else {
                            ("Stage".into(), vec!["add".into(), "--".into(), lit(&path)])
                        });
                    }
                    r.context_menu(|ui| {
                        if is_marked && marked > 1 {
                            // The menu of many files at once.
                            let label = if staged_list { crate::i18n::tf(format!("Bỏ stage {marked} file")) } else { crate::i18n::tf(format!("Stage {marked} file")) };
                            if ui.add_enabled(!busy, egui::Button::new(label)).clicked() {
                                bulk = Some(!staged_list);
                                ui.close();
                            }
                            if !staged_list && ui.add_enabled(!busy, egui::Button::new(crate::i18n::t("Huỷ thay đổi…"))).clicked() {
                                bulk_drop = true;
                                ui.close();
                            }
                            if ui.add_enabled(!busy && !unborn, egui::Button::new(crate::i18n::tf(format!("Stash {marked} file đã chọn…")))).clicked() {
                                bulk_stash = true;
                                ui.close();
                            }
                            return;
                        }
                        if ui.button(crate::i18n::t("Mở trong Code")).clicked() {
                            actions.push(Action::OpenInCode(PathBuf::from(&repo.path).join(path.replace('/', "\\"))));
                            ui.close();
                        }
                        if ui.button(crate::i18n::t("Sao chép đường dẫn")).clicked() {
                            ui.ctx().copy_text(path.clone());
                            ui.close();
                        }
                        if conflict {
                            if ui.button(crate::i18n::t("Mở trình gộp 3 bên")).clicked() {
                                merge_open = Some(path.clone());
                                ui.close();
                            }
                            // In a rebase "ours" is not the user's: said by what it is.
                            let (mine, other) = if rebase { (crate::i18n::t("Dùng bản của nền mới (ours)"), crate::i18n::t("Dùng bản của commit đang áp dụng (theirs)")) } else { (crate::i18n::t("Dùng bản của mình (ours)"), crate::i18n::t("Dùng bản của họ (theirs)")) };
                            if ui.button(mine).clicked() {
                                let text = if rebase {
                                    crate::i18n::tf(format!("Dùng bản của nền mới (ours) cho {path}? Thay đổi của commit đang áp dụng trong file này sẽ bị bỏ. Nội dung file hiện tại, kể cả phần đã giải quyết bằng tay, sẽ bị ghi đè. Không thể hoàn tác."))
                                } else {
                                    crate::i18n::tf(format!("Dùng bản của mình (ours) cho {path}? Nội dung file hiện tại, kể cả phần đã giải quyết bằng tay, sẽ bị ghi đè. Không thể hoàn tác."))
                                };
                                prompt = Some(Prompt::confirm(text, crate::i18n::t("Dùng ours"), &["checkout", "--ours", "--", &lit(&path)]));
                                ui.close();
                            }
                            if ui.button(other).clicked() {
                                let text = if rebase {
                                    crate::i18n::tf(format!("Dùng bản của commit đang áp dụng (theirs) cho {path}? Nội dung file hiện tại, kể cả phần đã giải quyết bằng tay, sẽ bị ghi đè. Không thể hoàn tác."))
                                } else {
                                    crate::i18n::tf(format!("Dùng bản của họ (theirs) cho {path}? Nội dung file hiện tại, kể cả phần đã giải quyết bằng tay, sẽ bị ghi đè. Không thể hoàn tác."))
                                };
                                prompt = Some(Prompt::confirm(text, crate::i18n::t("Dùng theirs"), &["checkout", "--theirs", "--", &lit(&path)]));
                                ui.close();
                            }
                            if ui.button(crate::i18n::t("Đánh dấu đã giải quyết")).clicked() {
                                action = Some((crate::i18n::t("Đã giải quyết").into(), vec!["add".into(), "--".into(), lit(&path)]));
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
                                action = Some((crate::i18n::t("Bỏ stage").into(), unstage_file(&path, orig, unborn)));
                                ui.close();
                            }
                        } else {
                            if ui.button("Stage").clicked() {
                                action = Some(("Stage".into(), vec!["add".into(), "--".into(), lit(&path)]));
                                ui.close();
                            }
                            if can_drop(f) && ui.button(crate::i18n::t("Huỷ thay đổi…")).clicked() {
                                prompt = Some(Prompt::confirm(crate::i18n::tf(format!("Huỷ thay đổi trong {path}? Không thể hoàn tác.")), crate::i18n::t("Huỷ thay đổi"), &["restore", "--", &lit(&path)]));
                                ui.close();
                            }
                            if untracked {
                                ui.menu_button(crate::i18n::t("Thêm vào .gitignore"), |ui| {
                                    let existing = repo_ignores(&repo.path);
                                    for pat in ignore_candidates(&path) {
                                        let has = existing.iter().any(|l| l.trim() == pat);
                                        let r = ui.add_enabled(!has, egui::Button::new(RichText::new(&pat).monospace()));
                                        let r = if has { r.on_disabled_hover_text(crate::i18n::t("Đã có trong .gitignore")) } else { r };
                                        if r.clicked() {
                                            ignore = Some(pat.clone());
                                            ui.close();
                                        }
                                    }
                                });
                                if ui.button(crate::i18n::t("Xoá file…")).clicked() {
                                    prompt = Some(Prompt::confirm(crate::i18n::tf(format!("Xoá file chưa track {path}? File không nằm trong git nên không khôi phục được.")), crate::i18n::t("Xoá"), &["clean", "-f", "--", &lit(&path)]));
                                    ui.close();
                                }
                            }
                        }
                    });
                }
            }
        });
        ui.spacing_mut().item_spacing.y = gap;
    };
    list(ui, crate::i18n::t("Chưa stage"), unstaged, false, unstaged_h, repo);
    ui.separator();
    list(ui, crate::i18n::t("Đã stage"), staged, true, staged_h, repo);
    if let Some((side, path, m)) = clicked {
        repo.file_click = !m.command && !m.shift;
        let items = if side { staged } else { unstaged };
        // Conflicts are resolved one by one: staging many would mark them done unread.
        let order: Vec<&str> = items.iter().filter(|f| !f["conflict"].as_bool().unwrap_or(false)).filter_map(|f| f["path"].as_str()).collect();
        if repo.marks_staged != side {
            repo.marks.clear();
            repo.mark_anchor = None;
            repo.marks_staged = side;
        }
        // A range starts at the file shown when none was clicked yet.
        if repo.mark_anchor.is_none() {
            repo.mark_anchor = match &repo.diff_sel {
                Some(DiffSel::Staged { path }) if side => Some(path.clone()),
                Some(DiffSel::Unstaged { path, .. }) if !side => Some(path.clone()),
                _ => None,
            };
        }
        if order.contains(&path.as_str()) || !(m.command || m.shift) {
            mark_click(&mut repo.marks, &mut repo.mark_anchor, &order, &path, m.command, m.shift);
        }
    }
    if let Some(stage) = bulk {
        // A staged rename goes back with both of its names.
        let names: Vec<&str> = if stage { unstaged } else { staged }.iter().filter(|f| f["path"].as_str().is_some_and(|x| repo.marks.contains(x))).flat_map(|f| [f["path"].as_str(), f["orig"].as_str().filter(|_| !stage)]).flatten().collect();
        let input = names.join("\0");
        repo.git_input(ctx, if stage { "Stage" } else { crate::i18n::t("Bỏ stage") }, &many_args(stage), Some(input));
    }
    if bulk_drop {
        let names: Vec<&str> = unstaged.iter().filter(|f| can_drop(f)).filter_map(|f| f["path"].as_str()).filter(|x| repo.marks.contains(*x)).collect();
        if names.is_empty() {
            kit::toast(ctx, kit::Kind::Info, crate::i18n::t("Các file đã chọn đều chưa được track: không có thay đổi để huỷ."));
        } else {
            let text = crate::i18n::tf(format!("Huỷ thay đổi chưa stage trong {} file đã chọn? File chưa track được giữ. Không thể hoàn tác.", names.len()));
            prompt = Some(Prompt::confirm_input(text, crate::i18n::t("Huỷ thay đổi"), &DROP_ARGS, names.join("\0")));
        }
    }
    // Never with an empty list: git would stash everything.
    if bulk_stash && !repo.marks.is_empty() {
        if stash_would_stop(staged, &repo.marks) {
            kit::toast(ctx, kit::Kind::Info, crate::i18n::t("Có file đã stage dạng xoá hoặc đổi tên: git không stash riêng được. Bỏ stage file đó trước, hoặc stash tất cả."));
        } else {
            let in_list = |l: &[Value], n: &String| l.iter().any(|f| f["path"].as_str() == Some(n.as_str()));
            let both = repo.marks.iter().any(|n| in_list(staged, n) && in_list(unstaged, n));
            prompt = Some(Prompt::new(PKind::StashFiles { names: repo.marks.iter().cloned().collect(), both }));
        }
    }
    if unstage_all {
        // By name, a rename with both of its names; the merge (and its conflicts) stays.
        let names: Vec<&str> = staged.iter().flat_map(|f| [f["path"].as_str(), f["orig"].as_str()]).flatten().collect();
        repo.git_input(ctx, crate::i18n::t("Bỏ stage"), &["--literal-pathspecs", "reset", "-q", "--pathspec-from-file=-", "--pathspec-file-nul"], Some(names.join("\0")));
    }
    if let Some(pat) = ignore {
        let gi = PathBuf::from(&repo.path).join(".gitignore");
        // Only a missing file is empty: a locked or unreadable one is left alone, not replaced.
        let raw = match std::fs::read(&gi) {
            Ok(b) => Ok(b),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
            Err(e) => Err(crate::i18n::tf(format!("Không đọc được {}: {e}", gi.display()))),
        };
        let added = raw.and_then(|raw| append_ignore_bytes(&raw, &pat).map_err(|()| crate::i18n::tf(format!("{} dùng bảng mã DevSuite không giữ được; hãy sửa file bằng tay", gi.display()))));
        match added {
            Ok(Some(bytes)) => {
                repo.output = Some(match crate::code::save_file(&gi, &bytes) {
                    Ok(()) => (crate::i18n::tf(format!("Đã thêm {pat} vào .gitignore")), false),
                    Err(e) => (crate::i18n::tf(format!("Không ghi được .gitignore: {e}")), true),
                });
                repo.refresh(ctx);
            }
            Ok(None) => kit::toast(ctx, kit::Kind::Info, crate::i18n::tf(format!("{pat} đã có trong .gitignore"))),
            Err(e) => {
                kit::toast(ctx, kit::Kind::Error, e.clone());
                repo.output = Some((e, true));
            }
        }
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
    if let Some(s) = sel.or(auto) {
        repo.show_diff(ctx, s);
    }
}

/// The commit box: templates, the message and the commit buttons.
fn composer_ui(ui: &mut egui::Ui, p: &Palette, repo: &mut Repo, snap: &Value, ctx: &egui::Context, prefs: &mut CommitPrefs, compact: bool) {
    let st = &snap["status"];
    let staged: &[Value] = st["staged"].as_array().map_or(&[][..], Vec::as_slice);
    let dirty = !staged.is_empty() || st["unstaged"].as_array().is_some_and(|a| !a.is_empty());
    let busy = repo.op_req.is_some();
    let unborn = repo.unborn();
    let mut stash = false;
    ui.separator();
    // Templates and the Conventional Commits switch above the message (in a low pane a button
    // beside it).
    if !compact {
        commit_tools_ui(ui, p, repo, prefs, false);
    }
    if prefs.conventional {
        conventional_ui(ui, repo);
    }
    // Summary line with a character count (72 is the usual limit), description under it.
    let mut typing = false;
    let amber = kit::warn_text(p);
    row30(ui, |ui| {
        let n = repo.message.chars().count();
        let w = (ui.available_width() - 52.0 - if compact { 30.0 + ui.spacing().item_spacing.x } else { 0.0 }).max(80.0);
        let r = ui.add(egui::TextEdit::singleline(&mut repo.message).align(egui::Align2::LEFT_CENTER).hint_text(if prefs.conventional { "feat(scope): …" } else { crate::i18n::t("Tóm tắt commit") }).id(egui::Id::NULL.with(("git-commit-summary", &repo.path))).desired_width(w).min_size(egui::vec2(0.0, 30.0)));
        typing |= r.has_focus();
        if r.changed() {
            // Typing a prefix by hand updates the helper's fields.
            if let Some(h) = parse_cc(&repo.message) {
                repo.cc = h;
            }
        }
        let color = if n > 72 { amber } else if n > 50 { p.fg2 } else { p.fg3 };
        ui.label(RichText::new(format!("{n}/72")).size(11.5).color(color)).on_hover_text(crate::i18n::t("Dòng tóm tắt nên ngắn hơn 72 ký tự (lý tưởng dưới 50)"));
        if compact {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| commit_tools_ui(ui, p, repo, prefs, true));
        }
    });
    // A long description scrolls in its box rather than pushing the file lists away.
    egui::ScrollArea::vertical().id_salt("git-commit-desc").max_height(if compact { 48.0 } else { 110.0 }).min_scrolled_height(0.0).auto_shrink([false, true]).show(ui, |ui| {
        typing |= ui.add(egui::TextEdit::multiline(&mut repo.description).id(egui::Id::NULL.with(("git-commit-body", &repo.path))).hint_text(crate::i18n::t("Mô tả (tuỳ chọn)")).desired_rows(if compact { 1 } else { 2 }).desired_width(f32::INFINITY)).has_focus();
    });
    // What could be better about the message, only when something is: the Conventional hints and a
    // body line over git's usual 72 columns. One line each, cut with "…" (whole on hover).
    let mut hints: Vec<String> = if prefs.conventional { cc_hints(&repo.message, &repo.description).into_iter().map(str::to_string).collect() } else { Vec::new() };
    let long = longest_line(&repo.description);
    if long > 72 {
        let lines = repo.description.lines().count();
        hints.push(crate::i18n::tf(format!("Mô tả: {lines} dòng, dài nhất {long}/72")));
    }
    if compact && hints.len() > 1 {
        hints = vec![hints.join("  ·  ")];
    }
    if !hints.is_empty() {
        ui.scope(|ui| {
            ui.spacing_mut().item_spacing.y = 2.0;
            for h in &hints {
                ui.add(egui::Label::new(RichText::new(h).size(11.5).color(amber)).truncate());
            }
        });
    }
    let (commit_key, push_key) = ui.input(|i| {
        let k = typing && i.modifiers.command && i.key_pressed(egui::Key::Enter);
        (k && !i.modifiers.shift, k && i.modifiers.shift)
    });
    let mut commit: Option<(Vec<String>, String)> = None;
    let mut commit_push: Option<Vec<Step>> = None;
    // Where Commit & Push pushes; the first commit of a new repository may push too.
    let upstream = st["upstream"].as_str().filter(|u| !u.is_empty()).map(str::to_string);
    let remote = repo.remote();
    let push_no = repo.head_state().and_then(|s| head_blocker(HeadOp::Push, HeadState { unborn: false, ..s }));
    let mut undo = false;
    let can_undo = repo.can_undo();
    // Stash and Undo are in the toolbar too: a narrow pane leaves them there and keeps one row.
    let wide = ui.available_width() >= 540.0;
    // Nothing staged by hand: one click commits every change, as other git apps do. Not during a
    // merge or with conflicts, where staging means "resolved".
    let all = !repo.amend && staged.is_empty() && dirty && st["conflicts"].as_u64().unwrap_or(0) == 0 && op_state(&repo.git_dir).is_none();
    // A commit now would land inside a stopped history rewrite, on its detached HEAD.
    let stuck = repo.stuck.is_some();
    row30_wrapped(ui, |ui| {
        let can = !busy && !stuck && (repo.amend || !staged.is_empty() || all) && !repo.message.trim().is_empty();
        let label = if repo.amend {
            crate::i18n::t("Sửa commit cuối").to_string()
        } else if all {
            crate::i18n::t("Commit tất cả").to_string()
        } else if staged.is_empty() {
            "Commit".to_string()
        } else {
            format!("Commit {}", count_word(staged.len(), "file"))
        };
        // "Commit & Push" is an icon where its words would send Amend to a second row.
        let one_row = ui.available_width() >= text_w(ui, &label) + text_w(ui, crate::i18n::t("Commit & Push")) + text_w(ui, "Amend") + 96.0;
        // Not clickable yet: a plain grey button that stays readable (a disabled accent button
        // fades to white on pale blue), saying what is missing.
        let why = if busy {
            crate::i18n::t("Đang chạy…")
        } else if stuck {
            crate::i18n::t("Đang dở viết lại lịch sử: bấm Tiếp tục hoặc Huỷ ở thanh phía trên trước.")
        } else if !repo.amend && staged.is_empty() && !all {
            crate::i18n::t("Chưa có file nào được stage")
        } else if repo.message.trim().is_empty() {
            crate::i18n::t("Nhập tóm tắt commit")
        } else if all {
            crate::i18n::t("Stage mọi thay đổi, kể cả file mới, rồi commit (Ctrl+Enter)")
        } else {
            "Ctrl+Enter"
        };
        let resp = if can {
            ui.add(kit::primary(label, p))
        } else {
            ui.add(egui::Button::new(RichText::new(label).color(p.fg2)).fill(p.bg3).sense(egui::Sense::hover()).corner_radius(7).min_size(egui::vec2(0.0, 30.0)))
        };
        if resp.on_hover_text(why).clicked() || (can && commit_key) {
            let mut args = vec!["commit".to_string()];
            if repo.amend {
                args.push("--amend".into());
            }
            // The message goes in on stdin, kept exactly as written.
            args.extend(["-F".to_string(), "-".to_string()]);
            commit = Some((args, compose_message(&repo.message, &repo.description)));
        }
        let push_why = if repo.amend { Some(crate::i18n::t("Sửa commit đã push cần force push: dùng Force push (with lease) trong menu Thêm")) } else { push_no };
        let both = crate::i18n::t("Commit & Push");
        let pb = if one_row { btn_if(ui, p, can && push_why.is_none(), both) } else { ui.add_enabled(can && push_why.is_none(), |ui: &mut egui::Ui| kit::btn(ui, p, "push", "")) };
        let pb = match push_why {
            Some(w) => pb.on_disabled_hover_text(format!("{both}\n{w}")),
            None if !can => pb.on_disabled_hover_text(format!("{both}\n{why}")),
            None => pb.on_hover_text(match &upstream {
                Some(up) => crate::i18n::tf(format!("Commit rồi push lên {up} (Ctrl+Shift+Enter)")),
                None => crate::i18n::tf(format!("Commit rồi push lên {remote} và đặt upstream (Ctrl+Shift+Enter)")),
            }),
        };
        if pb.clicked() || (can && push_why.is_none() && push_key) {
            commit_push = Some(commit_push_steps(compose_message(&repo.message, &repo.description), upstream.is_some(), &remote));
        }
        let no_head = unborn.then(|| crate::i18n::t("Chưa có commit nào: tạo commit đầu tiên trước."));
        let ar = ui.add_enabled(!unborn, egui::Checkbox::new(&mut repo.amend, "Amend"));
        let ar = match no_head {
            Some(w) => ar.on_disabled_hover_text(w),
            None => ar.on_hover_text(crate::i18n::t("Thay commit cuối (message và file đã stage)")),
        };
        if ar.changed() && !repo.amend {
            // The last commit's message, untouched, goes again: the next commit needs its own.
            repo.drop_amend();
        }
        if ar.changed() && repo.amend {
            repo.amend_oid = st["oid"].as_str().map(str::to_string);
        }
        if ar.changed() && repo.amend && repo.message.trim().is_empty() && repo.description.trim().is_empty() {
            if let Some(oid) = st["oid"].as_str().filter(|o| is_oid(o)) {
                let oid = oid.to_string();
                repo.load_message(ctx, &oid);
                repo.msg_amend = true;
            }
        }
        if !wide {
            return;
        }
        // Staged-only changes are stashed too.
        let sr = btn_if(ui, p, !busy && !unborn && dirty, "Stash");
        let sr = match no_head {
            Some(w) => sr.on_disabled_hover_text(w),
            None => sr.on_hover_text(crate::i18n::t("Cất thay đổi (git stash), gồm cả file chưa track")),
        };
        if sr.clicked() {
            stash = true;
        }
        if btn_if(ui, p, !busy && can_undo, crate::i18n::t("Hoàn tác commit cuối")).on_hover_text(crate::i18n::t("Bỏ commit cuối, giữ thay đổi của nó ở trạng thái stage (git reset --soft HEAD~1)")).clicked() {
            undo = true;
        }
    });
    if stash {
        repo.git(ctx, "Stash", &["stash", "push", "-u"]);
    }
    // Asked of git itself: a click that also brings the window back comes before the refresh.
    if commit.is_some() && repo.amend && repo.amend_oid.as_deref() != repo.run(&["rev-parse", "HEAD"]).ok().as_deref().map(str::trim) {
        commit = None;
        repo.drop_amend();
        kit::toast(ctx, kit::Kind::Error, crate::i18n::t("HEAD đã đổi từ lúc bật Amend nên chưa sửa commit nào. Xem lại commit cuối rồi bật lại Amend nếu cần."));
        repo.refresh(ctx);
    }
    if commit.is_some() || commit_push.is_some() {
        repo.sent = Some((repo.message.clone(), repo.description.clone()));
    }
    if let Some((args, msg)) = commit {
        if all {
            repo.start_steps(ctx, vec![stage_all_step(), ("Commit".into(), args, Some(msg))], None);
        } else {
            let a: Vec<&str> = args.iter().map(String::as_str).collect();
            repo.git_input(ctx, "Commit", &a, Some(msg));
        }
    } else if let Some(mut steps) = commit_push {
        if all {
            steps.insert(0, stage_all_step());
        }
        repo.start_steps(ctx, steps, None);
    }
    if undo {
        repo.undo_commit(ctx);
    }
}

/// The repository's `.gitignore` lines (to grey out patterns already there).
fn repo_ignores(repo: &str) -> Vec<String> {
    let raw = std::fs::read(PathBuf::from(repo).join(".gitignore")).unwrap_or_default();
    decode_ignore(&raw).map(|(t, _)| t.lines().map(str::to_string).collect()).unwrap_or_default()
}

/// The repository's `commit.template` file, if it sets one: `~/` is the home folder, a relative
/// path is taken from the work tree (as git does).
fn repo_commit_template(repo: &str) -> Option<String> {
    let out = devsuite_server::git::run_git(repo, &["config".into(), "--get".into(), "commit.template".into()], None).ok()?;
    let raw = out.stdout.trim();
    if out.code != 0 || raw.is_empty() {
        return None;
    }
    let path = match raw.strip_prefix("~/").or_else(|| raw.strip_prefix("~\\")) {
        Some(rest) => dirs::home_dir()?.join(rest),
        None => {
            let p = PathBuf::from(raw);
            if p.is_absolute() { p } else { PathBuf::from(repo).join(p) }
        }
    };
    std::fs::read_to_string(path).ok()
}

/// Puts a template in the commit box.
fn use_template(repo: &mut Repo, text: &str) {
    let (s, d) = split_template(text);
    repo.message = s;
    repo.description = d;
    if let Some(h) = parse_cc(&repo.message) {
        repo.cc = h;
    }
}

/// The row above the commit message: templates (saved ones, the repository's commit.template,
/// save the current message) and the Conventional Commits switch. `compact`: an icon with the
/// switch in its menu.
fn commit_tools_ui(ui: &mut egui::Ui, p: &Palette, repo: &mut Repo, prefs: &mut CommitPrefs, compact: bool) {
    let empty = repo.message.trim().is_empty() && repo.description.trim().is_empty();
    let mut pick: Option<String> = None;
    row30(ui, |ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        let b = kit::btn(ui, p, "note", if compact { "" } else { crate::i18n::t("Mẫu") }).on_hover_text(crate::i18n::t("Mẫu message commit"));
        egui::Popup::menu(&b).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).show(|ui| {
            ui.set_min_width(300.0);
            ui.label(RichText::new(crate::i18n::t("Mẫu đã lưu")).size(12.0).color(p.fg3));
            if prefs.templates.is_empty() {
                ui.label(RichText::new(crate::i18n::t("Chưa có mẫu nào. Soạn một message rồi lưu nó làm mẫu.")).size(12.0).color(p.fg3));
            }
            for (i, t) in prefs.templates.iter().enumerate() {
                ui.horizontal(|ui| {
                    let first = t.lines().next().unwrap_or("").to_string();
                    let shown = kit::elide(ui, if first.trim().is_empty() { "…" } else { &first }, 240.0, 13.0);
                    if ui.add(egui::Button::new(shown).min_size(egui::vec2(250.0, 24.0))).on_hover_text(t).clicked() {
                        pick = Some(t.clone());
                        ui.close();
                    }
                    if kit::icon_btn(ui, p, "trash", crate::i18n::t("Xoá mẫu")).clicked() {
                        repo.tpl_ask = Some(TplAsk::Delete(i));
                        ui.close();
                    }
                });
            }
            ui.separator();
            if ui.button(crate::i18n::t("Mẫu của repo (commit.template)")).clicked() {
                match repo_commit_template(&repo.path) {
                    Some(t) => pick = Some(t),
                    None => kit::toast(ui.ctx(), kit::Kind::Info, crate::i18n::t("Repository này không đặt commit.template")),
                }
                ui.close();
            }
            let current = compose_message(&repo.message, &repo.description);
            let can = !current.is_empty() && !prefs.templates.contains(&current);
            if ui.add_enabled(can, egui::Button::new(crate::i18n::t("Lưu message hiện tại làm mẫu"))).clicked() {
                prefs.templates.push(current);
                prefs.dirty = true;
                kit::toast(ui.ctx(), kit::Kind::Ok, crate::i18n::t("Đã lưu mẫu"));
                ui.close();
            }
            if compact {
                ui.separator();
                conventional_switch(ui, prefs);
            }
        });
        if !compact {
            conventional_switch(ui, prefs);
        }
    });
    if let Some(t) = pick {
        if empty {
            use_template(repo, &t);
        } else {
            repo.tpl_ask = Some(TplAsk::Use(t));
        }
    }
    // Confirmations: replacing what is typed, deleting a template.
    let Some(ask) = repo.tpl_ask.as_ref() else { return };
    let (title, text, ok) = match ask {
        TplAsk::Use(_) => (crate::i18n::t("Thay message đang soạn?"), crate::i18n::t("Message và mô tả đang soạn sẽ được thay bằng mẫu này.").to_string(), crate::i18n::t("Thay")),
        TplAsk::Delete(i) => (
            crate::i18n::t("Xoá mẫu?"),
            crate::i18n::tf(format!("Xoá mẫu \"{}\"? Không thể hoàn tác.", prefs.templates.get(*i).and_then(|t| t.lines().next()).unwrap_or(""))),
            crate::i18n::t("Xoá"),
        ),
    };
    let mut answer: Option<bool> = None;
    let m = egui::Modal::new(egui::Id::NULL.with("git-tpl-ask")).frame(egui::Frame::new().fill(p.bg).stroke(Stroke::new(1.0, p.border)).corner_radius(10).inner_margin(18)).show(ui.ctx(), |ui| {
        ui.set_width(400.0);
        ui.label(RichText::new(title).family(crate::theme::semibold()).size(16.0));
        ui.add_space(6.0);
        ui.add(egui::Label::new(RichText::new(text).color(p.fg2)).wrap());
        ui.add_space(14.0);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if kit::danger_btn(ui, p, "", ok).clicked() {
                answer = Some(true);
            }
            if kit::btn(ui, p, "", crate::i18n::t("Huỷ")).clicked() {
                answer = Some(false);
            }
        });
    });
    if m.should_close() && answer.is_none() {
        answer = Some(false);
    }
    match (answer, repo.tpl_ask.take()) {
        (Some(true), Some(TplAsk::Use(t))) => use_template(repo, &t),
        (Some(true), Some(TplAsk::Delete(i))) => {
            if i < prefs.templates.len() {
                prefs.templates.remove(i);
                prefs.dirty = true;
            }
        }
        (None, a) => repo.tpl_ask = a,
        _ => {}
    }
}

fn conventional_switch(ui: &mut egui::Ui, prefs: &mut CommitPrefs) {
    prefs.dirty |= ui.checkbox(&mut prefs.conventional, "Conventional Commits").on_hover_text(crate::i18n::t("Chọn type, scope và đánh dấu thay đổi phá vỡ; gợi ý theo quy ước conventionalcommits.org")).changed();
}

/// The Conventional Commits helper: type, scope and the breaking-change mark, written into the
/// summary's prefix as they change.
fn conventional_ui(ui: &mut egui::Ui, repo: &mut Repo) {
    let mut changed = false;
    row30(ui, |ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        let types = cc_types();
        egui::ComboBox::from_id_salt("git-cc-type").width(96.0).selected_text(RichText::new(if repo.cc.ty.is_empty() { "type" } else { repo.cc.ty.as_str() }).monospace()).show_ui(ui, |ui| {
            for (t, what) in types {
                let r = ui.selectable_label(repo.cc.ty == t, RichText::new(format!("{t:<9}")).monospace()).on_hover_text(what);
                if r.clicked() && repo.cc.ty != t {
                    repo.cc.ty = t.to_string();
                    changed = true;
                }
            }
        });
        // The scope takes what the switch after it leaves, so the row stays on one line.
        let scope_w = (ui.available_width() - text_w(ui, crate::i18n::t("Phá vỡ (!)")) - 36.0).clamp(50.0, 160.0);
        let r = ui.add(egui::TextEdit::singleline(&mut repo.cc.scope).align(egui::Align2::LEFT_CENTER).hint_text("scope").desired_width(scope_w).min_size(egui::vec2(0.0, 30.0))).on_hover_text(crate::i18n::t("Phạm vi (tuỳ chọn), ví dụ api, ui, git"));
        if r.changed() {
            repo.cc.scope.retain(|c| !c.is_whitespace() && c != '(' && c != ')' && c != ':');
            changed = true;
        }
        if ui.checkbox(&mut repo.cc.breaking, crate::i18n::t("Phá vỡ (!)")).on_hover_text(crate::i18n::t("Thay đổi không tương thích ngược: thêm ! sau type và một dòng BREAKING CHANGE: trong mô tả")).changed() {
            changed = true;
            if repo.cc.breaking && !repo.description.contains("BREAKING CHANGE") {
                if !repo.description.trim().is_empty() {
                    repo.description = format!("{}\n\n", repo.description.trim_end());
                }
                repo.description.push_str("BREAKING CHANGE: ");
            }
        }
    });
    if changed {
        repo.message = cc_apply(&repo.message, &repo.cc.ty, &repo.cc.scope, repo.cc.breaking);
    }
}

/// The plan editor for the unpushed commits: each commit's action, the order (↑ / ↓), a new
/// message for reword. "Review" turns the plan into a confirmation listing what will run;
/// nothing touches the branch before that is confirmed.
fn plan_ui(ctx: &egui::Context, p: &Palette, repo: &mut Repo) {
    // The confirmation is open on top: wait for it (Cancel comes back here).
    if repo.prompt.is_some() {
        return;
    }
    let busy = repo.op_req.is_some();
    let Some(pl) = repo.plan.as_mut() else { return };
    let mut close = false;
    let mut review: Option<Prompt> = None;
    let m = egui::Modal::new(egui::Id::NULL.with("git-plan")).frame(egui::Frame::new().fill(p.bg).stroke(Stroke::new(1.0, p.border)).corner_radius(10).inner_margin(18)).show(ctx, |ui| {
        ui.set_width(680.0);
        ui.horizontal(|ui| {
            icons::show(ui, "commits", 16.0, p.accent);
            ui.label(RichText::new(crate::i18n::t("Sắp xếp lại commit chưa push")).family(crate::theme::semibold()).size(16.0));
        });
        ui.add_space(4.0);
        if let Some(e) = &pl.error {
            ui.add(egui::Label::new(RichText::new(e).color(p.fg2)).wrap());
            ui.add_space(12.0);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| close = kit::btn(ui, p, "", crate::i18n::t("Đóng")).clicked());
            return;
        }
        if pl.req.is_some() {
            kit::loading(ui, p, crate::i18n::t("Đang đọc commit chưa push…"));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| close = kit::btn(ui, p, "", crate::i18n::t("Huỷ")).clicked());
            return;
        }
        let n = pl.items.len();
        ui.add(egui::Label::new(RichText::new(crate::i18n::tf(format!("{} trên {} chưa có trên remote nào, cũ nhất ở trên. Branch chỉ đổi sau khi bạn xem lại và xác nhận.", count_word(n, "commit"), pl.branch))).color(p.fg2)).wrap());
        ui.add_space(8.0);
        let mut mv: Option<(usize, usize)> = None;
        egui::ScrollArea::vertical().id_salt("git-plan-list").max_height(380.0).auto_shrink([false, true]).show(ui, |ui| {
            for i in 0..n {
                let it = &mut pl.items[i];
                egui::Frame::new().fill(if it.act == PlanAct::Drop { p.bg2 } else { p.bg }).stroke(Stroke::new(1.0, p.border)).corner_radius(6).inner_margin(egui::Margin::symmetric(6, 4)).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    row30(ui, |ui| {
                        ui.spacing_mut().item_spacing.x = 4.0;
                        if ui.add_enabled(i > 0, |ui: &mut egui::Ui| kit::btn(ui, p, "arrow-up", "")).on_hover_text(crate::i18n::t("Lên trên (cũ hơn)")).clicked() {
                            mv = Some((i, i - 1));
                        }
                        if ui.add_enabled(i + 1 < n, |ui: &mut egui::Ui| kit::btn(ui, p, "arrow-down", "")).on_hover_text(crate::i18n::t("Xuống dưới (mới hơn)")).clicked() {
                            mv = Some((i, i + 1));
                        }
                        ui.add_space(4.0);
                        kit::seg(ui, p, &mut it.act, &[(PlanAct::Pick, "pick"), (PlanAct::Reword, "reword"), (PlanAct::Squash, "squash"), (PlanAct::Fixup, "fixup"), (PlanAct::Drop, "drop")]);
                        ui.add_space(4.0);
                        sha_label(ui, p, short(&it.c.sha));
                        let subj = it.c.subject().to_string();
                        let room = ui.available_width() - 4.0;
                        let shown = kit::elide(ui, &subj, room, 13.0);
                        let mut t = RichText::new(&shown).color(if it.act == PlanAct::Drop { p.fg3 } else { p.fg });
                        if it.act == PlanAct::Drop {
                            t = t.strikethrough();
                        }
                        ui.label(t).on_hover_text(format!("{}\n{} — {}", it.c.msg, it.c.author, fmt_date(it.c.time)));
                    });
                    if it.act == PlanAct::Reword {
                        ui.add(egui::TextEdit::multiline(&mut it.msg).desired_rows(3).desired_width(f32::INFINITY).hint_text(crate::i18n::t("Message mới")));
                        let first = it.msg.lines().next().map_or(0, |l| l.chars().count());
                        ui.label(RichText::new(format!("{first}/72")).size(11.5).color(if first > 72 { kit::warn_text(p) } else { p.fg3 }));
                    }
                });
                ui.add_space(3.0);
            }
        });
        if let Some((a, b)) = mv {
            pl.items.swap(a, b);
        }
        ui.add_space(4.0);
        ui.add(egui::Label::new(RichText::new(crate::i18n::t("pick: giữ · reword: sửa message · squash: gộp vào commit phía trên, giữ cả hai message · fixup: gộp, bỏ message của nó · drop: bỏ commit")).size(11.5).color(p.fg3)).wrap());
        let steps = plan_steps(&pl.branch, &pl.base, &pl.items, &pl.order);
        if let Err(e) = &steps {
            ui.add_space(4.0);
            ui.label(RichText::new(e).size(12.5).color(kit::warn_text(p)));
        }
        ui.add_space(12.0);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let ok = steps.is_ok() && !busy;
            if ui.add_enabled(ok, kit::primary(crate::i18n::t("Xem lại…"), p).min_size(egui::vec2(0.0, 30.0))).clicked() {
                if let Ok(steps) = steps {
                    let drops = pl.items.iter().filter(|i| i.act == PlanAct::Drop).count();
                    let mut text = crate::i18n::tf(format!("Viết lại {} commit chưa push của {}:", pl.items.len(), pl.branch));
                    text.push_str("\n\n");
                    text.push_str(&plan_summary(&pl.items));
                    text.push_str("\n\n");
                    text.push_str(&crate::i18n::tf(format!("Các commit giữ lại sẽ có SHA mới. Bản cũ của {} ở {}: nếu cần, Reset branch về đó để lấy lại.", pl.branch, short(&pl.orig))));
                    if drops > 0 {
                        text.push_str("\n");
                        text.push_str(&crate::i18n::tf(format!("{drops} commit bị bỏ sẽ không còn trên branch.")));
                    }
                    review = Some(Prompt::new(PKind::Steps { text, label: crate::i18n::t("Viết lại lịch sử").into(), steps, rewrite: Some((pl.branch.clone(), pl.orig.clone())) }));
                }
            }
            if kit::btn(ui, p, "", crate::i18n::t("Huỷ")).clicked() {
                close = true;
            }
            if kit::btn(ui, p, "refresh", crate::i18n::t("Đặt lại")).on_hover_text(crate::i18n::t("Về thứ tự ban đầu, mọi commit là pick")).clicked() {
                pl.reset();
            }
        });
    });
    if close || (m.should_close() && review.is_none()) {
        repo.plan = None;
    } else if review.is_some() {
        repo.prompt = review;
    }
}

/// Where HEAD was, newest first: a commit no branch holds any more can be looked at, or kept
/// with a new branch.
fn reflog_ui(ctx: &egui::Context, p: &Palette, repo: &mut Repo) {
    if repo.prompt.is_some() {
        return;
    }
    let Some(l) = repo.reflog.as_ref() else { return };
    let mut close = false;
    let mut open: Option<String> = None;
    let mut branch: Option<String> = None;
    let width = (ctx.content_rect().width() - 80.0).clamp(300.0, 680.0);
    let m = egui::Modal::new(egui::Id::NULL.with("git-reflog")).frame(egui::Frame::new().fill(p.bg).stroke(Stroke::new(1.0, p.border)).corner_radius(10).inner_margin(18)).show(ctx, |ui| {
        ui.set_width(width);
        ui.horizontal(|ui| {
            icons::show(ui, "commits", 16.0, p.accent);
            ui.label(RichText::new(crate::i18n::t("Các vị trí trước của HEAD")).family(crate::theme::semibold()).size(16.0));
        });
        ui.add_space(4.0);
        ui.add(egui::Label::new(RichText::new(crate::i18n::t("Commit không còn thuộc branch nào (sau reset, rebase hay rời detached HEAD) vẫn có ở đây một thời gian. Tạo branch tại đó để giữ lại.")).size(12.5).color(p.fg2)).wrap());
        ui.add_space(8.0);
        if l.req.is_some() {
            kit::loading(ui, p, crate::i18n::t("Đang đọc…"));
        } else if let Some(e) = &l.error {
            ui.add(egui::Label::new(RichText::new(e).color(kit::bad_text(p))).wrap());
        } else if l.items.is_empty() {
            ui.label(RichText::new(crate::i18n::t("Repository này chưa ghi vị trí nào của HEAD.")).color(p.fg3));
        } else {
            let wide = width >= 560.0;
            let list_h = (ctx.content_rect().height() - 260.0).clamp(120.0, 420.0);
            ui.spacing_mut().item_spacing.y = 4.0;
            egui::ScrollArea::vertical().id_salt("git-reflog-list").max_height(list_h).auto_shrink([false, true]).show_rows(ui, 30.0, l.items.len(), |ui, range| {
                for e in &l.items[range] {
                    row30(ui, |ui| {
                        ui.spacing_mut().item_spacing.x = 8.0;
                        sha_label(ui, p, short(&e.sha));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            ui.add_space(8.0);
                            if kit::btn(ui, p, "branch", if wide { crate::i18n::t("Tạo branch…") } else { "" }).on_hover_text(crate::i18n::t("Tạo branch tại commit này")).clicked() {
                                branch = Some(e.sha.clone());
                            }
                            if kit::btn(ui, p, "eye", "").on_hover_text(crate::i18n::t("Xem commit này")).clicked() {
                                open = Some(e.sha.clone());
                            }
                            if wide {
                                ui.label(RichText::new(rel_date(e.time)).size(12.0).color(p.fg3)).on_hover_text(fmt_date(e.time));
                            }
                            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                                let shown = kit::elide(ui, &e.what, ui.available_width() - 4.0, 13.0);
                                ui.label(RichText::new(shown).color(p.fg)).on_hover_text(format!("{}\n{}\n{}", e.what, e.subject, fmt_date(e.time)));
                            });
                        });
                    });
                }
            });
        }
        ui.add_space(12.0);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| close = kit::btn(ui, p, "", crate::i18n::t("Đóng")).clicked());
    });
    if let Some(sha) = branch {
        repo.reflog = None;
        repo.prompt = Some(Prompt::new(PKind::Branch { from: sha }));
    } else if let Some(sha) = open {
        repo.reflog = None;
        repo.jump_to(ctx, &sha);
    } else if close || m.should_close() {
        repo.reflog = None;
    }
}

/// A history rewrite that stopped half way (conflict, empty commit): continue once resolved,
/// or go back to the branch as it was (it has not moved).
fn stuck_ui(ui: &mut egui::Ui, p: &Palette, repo: &mut Repo, busy: bool) {
    let Some(s) = repo.stuck.as_ref() else { return };
    let conflicts = repo.snap.as_ref().and_then(|s| s["status"]["conflicts"].as_u64()).unwrap_or(0);
    // The failed step runs again too.
    let (branch, left, undone) = (s.branch.clone(), s.rest.len() + 1, s.undone);
    let mut cont = false;
    let mut back = false;
    egui::Frame::new().fill(Color32::from_rgb(0xd2, 0x99, 0x22).gamma_multiply(0.18)).corner_radius(6).inner_margin(egui::Margin::symmetric(10, 6)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            let text = if conflicts > 0 {
                crate::i18n::tf(format!("Viết lại {branch} dừng giữa chừng — {conflicts} file xung đột. Giải quyết, stage rồi tiếp tục; {branch} chưa bị đổi."))
            } else {
                crate::i18n::tf(format!("Viết lại {branch} dừng giữa chừng ({} lệnh còn lại); {branch} chưa bị đổi.", left))
            };
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                back = btn_if(ui, p, !busy, &crate::i18n::tf(format!("Huỷ, quay về {branch}…"))).clicked();
                // Already open: opening it again would drop its choices.
                if conflicts > 0 && repo.merge.is_none() && merge_btn(ui, p, !busy).clicked() {
                    if let Some(f) = repo.first_conflict() {
                        repo.open_merge(&f);
                    }
                }
                let go = primary_if(ui, p, !busy && conflicts == 0 && !undone, crate::i18n::t("Tiếp tục"));
                cont = (if undone { go.on_disabled_hover_text(crate::i18n::tf(format!("Phần làm dở đã bị bỏ khi huỷ: chỉ còn quay về {branch}."))) } else if conflicts > 0 { go.on_disabled_hover_text(crate::i18n::t("Còn file xung đột: giải quyết và stage chúng trước")) } else { go }).clicked();
                bar_label(ui, &text);
            });
        });
    });
    let ctx = ui.ctx().clone();
    if cont {
        repo.resume_rewrite(&ctx);
    } else if back {
        let label = crate::i18n::t("Huỷ viết lại").to_string();
        // Only the detached work in progress is thrown away: the branch never moved. `reset
        // --merge` (not --hard) drops the half-done pick but keeps edits not staged, and stops
        // rather than overwrite one; checkout then carries them over or refuses.
        let steps = vec![(label.clone(), vec!["reset".into(), "--merge".into(), "-q".into()], None), (label.clone(), vec!["checkout".into(), branch.clone()], None)];
        let mut text = crate::i18n::tf(format!("Bỏ phần đã viết lại dở (đang ở detached HEAD) và checkout lại {branch} như trước khi bắt đầu? {branch} không bị đổi."));
        let edited = repo.snap.as_ref().and_then(|s| s["status"]["unstaged"].as_array()).is_some_and(|a| a.iter().any(|f| !f["untracked"].as_bool().unwrap_or(false) && !f["conflict"].as_bool().unwrap_or(false)));
        if edited {
            text.push_str("\n\n");
            text.push_str(crate::i18n::t("Có file đã sửa chưa stage: chúng được giữ lại; nếu git không giữ được, lệnh dừng thay vì xoá chúng."));
        }
        repo.prompt = Some(Prompt::new(PKind::Steps { text, label, steps, rewrite: None }));
    }
}

fn prompt_ui(ctx: &egui::Context, p: &Palette, repo: &mut Repo) {
    // Another command still running: wait for it rather than refuse the click.
    let busy = repo.op_req.is_some();
    let remotes = repo.snap.as_ref().map(|s| remote_branch_names(s)).unwrap_or_default();
    let repo_head = repo.head_name();
    // Names already taken, to say so before git refuses.
    let names_of = |k: &str| -> Vec<String> { repo.snap.as_ref().and_then(|s| s["refs"][k].as_array()).map(|a| a.iter().filter_map(|r| r["name"].as_str()).map(str::to_string).collect()).unwrap_or_default() };
    let (local_names, tag_names) = (names_of("locals"), names_of("tags"));
    // Configured remotes too, also one added but not fetched yet (no remote branches).
    let remote_names = repo.remote_names();
    // Leaving a detached HEAD whose commits are on no branch: said in the dialogs that check
    // another commit out.
    let leave = repo.leave_warning();
    let oid = repo.snap.as_ref().and_then(|s| s["status"]["oid"].as_str()).unwrap_or("").to_string();
    if leave.is_some() {
        // Where the stash was made (`b`): a branch started right here loses nothing.
        let base = match &repo.prompt {
            Some(Prompt { kind: PKind::StashBranch { .. }, stash: Some((_, sha)), focused: false, .. }) => repo.run(&["rev-parse", &format!("{sha}^1")]).ok(),
            _ => None,
        };
        if let (Some(b), Some(pr)) = (base, repo.prompt.as_mut()) {
            pr.b = b.trim().to_string();
        }
    }
    let Some(pr) = repo.prompt.as_mut() else { return };
    let mut go: Option<(String, Vec<String>, Option<String>)> = None;
    let mut go_steps: Option<(Vec<Step>, Option<(String, String)>)> = None;
    let mut cancel = false;
    let input = match &pr.kind {
        PKind::Confirm { input, .. } => input.clone(),
        PKind::StashFiles { names, .. } => Some(names.join("\0")),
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
            PKind::StashFiles { .. } => crate::i18n::t("Stash các file đã chọn"),
            PKind::StashBranch { .. } => crate::i18n::t("Áp dụng stash vào branch mới"),
            PKind::Upstream { .. } => crate::i18n::t("Đặt upstream"),
            PKind::Confirm { label, .. } | PKind::Steps { label, .. } => label.as_str(),
            PKind::Mainline { op: "revert", .. } => crate::i18n::t("Revert merge commit"),
            PKind::Mainline { .. } => crate::i18n::t("Cherry-pick merge commit"),
        };
        ui.label(RichText::new(title).family(crate::theme::semibold()).size(16.0));
        ui.add_space(8.0);
        let focus = !pr.focused;
        pr.focused = true;
        let field = |ui: &mut egui::Ui, v: &mut String, hint: &str, first: bool| {
            let r = ui.add(egui::TextEdit::singleline(v).align(egui::Align2::LEFT_CENTER).hint_text(hint).desired_width(f32::INFINITY).min_size(egui::vec2(0.0, 30.0)));
            if first && focus {
                r.request_focus();
            }
        };
        // A name that git would refuse (or read as an option), or one already taken: said under
        // the field, and the button stays off.
        let name_problem = |ui: &mut egui::Ui, n: &str, taken: &[String], taken_msg: &str| -> bool {
            let why = ref_name_error(n).or_else(|| taken.iter().any(|t| t == n).then_some(taken_msg));
            if let Some(w) = why {
                ui.label(RichText::new(w).size(12.0).color(kit::bad_text(p)));
            }
            why.is_some()
        };
        let leaving = |ui: &mut egui::Ui, leaves: bool| -> bool {
            let Some(w) = leave.as_ref().filter(|_| leaves) else { return false };
            ui.add_space(4.0);
            ui.add(egui::Label::new(RichText::new(w).color(kit::bad_text(p))).wrap());
            true
        };
        let (ok, label, args, danger): (bool, String, Vec<String>, bool) = match &pr.kind {
            PKind::Branch { from } => {
                ui.label(RichText::new(if from == "HEAD" { crate::i18n::t("Bắt đầu từ commit hiện tại").to_string() } else { crate::i18n::tf(format!("Bắt đầu từ {}", short(from))) }).color(p.fg2));
                field(ui, &mut pr.a, "feature/my-branch", true);
                let n = pr.a.trim().to_string();
                let bad = name_problem(ui, &n, &local_names, crate::i18n::t("Đã có branch tên này"));
                ui.checkbox(&mut pr.flag, crate::i18n::t("Checkout sau khi tạo"));
                let lose = leaving(ui, pr.flag && from != "HEAD" && *from != oid);
                let args = if pr.flag { vec!["checkout".into(), "-b".into(), n.clone(), from.clone()] } else { vec!["branch".into(), n.clone(), from.clone()] };
                (!n.is_empty() && !bad, crate::i18n::t("Tạo branch").into(), args, lose)
            }
            PKind::Tag { at } => {
                ui.label(RichText::new(if at == "HEAD" { crate::i18n::t("Tại commit hiện tại").to_string() } else { crate::i18n::tf(format!("Tại {}", short(at))) }).color(p.fg2));
                field(ui, &mut pr.a, "v1.0.0", true);
                let n = pr.a.trim().to_string();
                let bad = name_problem(ui, &n, &tag_names, crate::i18n::t("Đã có tag tên này"));
                field(ui, &mut pr.b, crate::i18n::t("Message (tuỳ chọn: tạo annotated tag)"), false);
                let args = if pr.b.trim().is_empty() { vec!["tag".into(), n.clone(), at.clone()] } else { vec!["tag".into(), "-a".into(), n.clone(), "-m".into(), pr.b.trim().into(), at.clone()] };
                (!n.is_empty() && !bad, crate::i18n::t("Tạo tag").into(), args, false)
            }
            PKind::Rename { old } => {
                field(ui, &mut pr.a, "new-name", true);
                let n = pr.a.trim().to_string();
                let others: Vec<String> = local_names.iter().filter(|x| *x != old).cloned().collect();
                let bad = name_problem(ui, &n, &others, crate::i18n::t("Đã có branch tên này"));
                (!n.is_empty() && n != *old && !bad, crate::i18n::t("Đổi tên").into(), vec!["branch".into(), "-m".into(), old.clone(), n], false)
            }
            PKind::Reset { to } => {
                ui.label(RichText::new(crate::i18n::tf(format!("Đưa branch hiện tại về {}.", short(to)))).color(p.fg2));
                ui.add_space(4.0);
                ui.radio_value(&mut pr.a, "soft".into(), crate::i18n::t("Soft — giữ mọi thay đổi ở trạng thái stage"));
                ui.radio_value(&mut pr.a, "mixed".into(), crate::i18n::t("Mixed — giữ thay đổi trong working tree, chưa stage"));
                ui.radio_value(&mut pr.a, "hard".into(), crate::i18n::t("Hard — XOÁ mọi thay đổi"));
                let hard = pr.a == "hard";
                if hard {
                    ui.label(RichText::new(crate::i18n::t("Thay đổi chưa commit và các commit sau đó trên branch này sẽ mất.")).color(kit::bad_text(p)));
                }
                (true, "Reset".into(), vec!["reset".into(), format!("--{}", pr.a), to.clone()], hard)
            }
            PKind::Remote => {
                field(ui, &mut pr.a, "origin", true);
                field(ui, &mut pr.b, "https://github.com/owner/repo.git", false);
                let (n, u) = (pr.a.trim().to_string(), pr.b.trim().to_string());
                let bad = name_problem(ui, &n, &remote_names, crate::i18n::t("Đã có remote tên này"));
                // A URL starting with "-" would be read by git as an option.
                let bad_url = u.starts_with('-');
                if bad_url {
                    ui.label(RichText::new(crate::i18n::t("URL không được bắt đầu bằng dấu -")).size(12.0).color(kit::bad_text(p)));
                }
                (!n.is_empty() && !u.is_empty() && !bad && !bad_url,crate::i18n::t("Thêm remote").into(), vec!["remote".into(), "add".into(), n, u], false)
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
            PKind::StashFiles { names, both } => {
                ui.add(egui::Label::new(RichText::new(crate::i18n::tf(format!("Cất {} file đã chọn vào stash; các file khác giữ nguyên.", names.len()))).color(p.fg2)).wrap()).on_hover_text(names.iter().take(20).cloned().collect::<Vec<_>>().join("\n"));
                if *both {
                    ui.add(egui::Label::new(RichText::new(crate::i18n::t("File mới stage một phần được cất cả file, gồm phần đã stage và chưa stage.")).color(kit::warn_text(p))).wrap());
                }
                field(ui, &mut pr.a, crate::i18n::t("Lời nhắn (tuỳ chọn)"), true);
                (true, "Stash".into(), stash_files_args(&pr.a), false)
            }
            PKind::StashBranch { stash } => {
                ui.add(egui::Label::new(RichText::new(crate::i18n::tf(format!("Tạo branch tại commit lúc cất {stash}, checkout nó, áp dụng stash rồi bỏ stash."))).color(p.fg2)).wrap());
                field(ui, &mut pr.a, "feature/from-stash", true);
                let n = pr.a.trim().to_string();
                let bad = name_problem(ui, &n, &local_names, crate::i18n::t("Đã có branch tên này"));
                let lose = leaving(ui, pr.b != oid);
                (!n.is_empty() && !bad, crate::i18n::t("Tạo branch").into(), vec!["stash".into(), "branch".into(), n, stash.clone()], lose)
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
                (true, label.clone(), args.clone(), risky(args))
            }
            PKind::Mainline { op, sha, subject, parents } => {
                let head = repo_head.clone();
                let what = if *op == "revert" { crate::i18n::tf(format!("Tạo commit đảo ngược merge {} \"{subject}\" trên {head}.", short(sha))) } else { crate::i18n::tf(format!("Cherry-pick merge {} \"{subject}\" vào {head}.", short(sha))) };
                ui.add(egui::Label::new(RichText::new(what).color(p.fg2)).wrap());
                ui.add_space(6.0);
                ui.label(RichText::new(crate::i18n::t("Lấy thay đổi so với cha nào (mainline, -m)?")).family(crate::theme::semibold()));
                for (i, l) in parents.iter().enumerate() {
                    ui.radio_value(&mut pr.a, (i + 1).to_string(), RichText::new(l).monospace().size(12.0));
                }
                ui.add_space(4.0);
                ui.add(egui::Label::new(RichText::new(crate::i18n::t("Thường chọn cha 1: branch đã nhận lần merge. Khi đó thay đổi mà branch kia mang vào được đảo ngược (revert) hoặc sao chép sang (cherry-pick).")).size(12.0).color(p.fg3)).wrap());
                let n: usize = pr.a.parse().unwrap_or(1);
                let label = if *op == "revert" { "Revert" } else { "Cherry-pick" };
                (n >= 1 && n <= parents.len(), label.to_string(), mainline_args(op, n, sha), *op == "revert")
            }
            PKind::Steps { text, label, steps, .. } => {
                ui.add(egui::Label::new(text.as_str()).wrap());
                ui.add_space(6.0);
                ui.label(RichText::new(crate::i18n::tf(format!("{} lệnh git, dừng ở lệnh đầu tiên lỗi.", steps.len()))).size(12.0).color(p.fg3));
                (true, label.clone(), Vec::new(), true)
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
                // Enter on its own means "go": not the one that opened the dialog, nor one pressed
                // on Cancel or another control (a text field gives its focus up on Enter).
                let enter = !focus && ui.ctx().memory(|m| m.focused().is_none()) && ui.input(|i| enter_pressed(&i.events));
                let ok = ok && !busy;
                let b = ui.add_enabled_ui(ok, |ui| if danger { kit::danger_btn(ui, p, "", &label) } else { kit::primary_btn(ui, p, "", &label) }).inner;
                if b.clicked() || (ok && enter && !danger) {
                    match &pr.kind {
                        PKind::Steps { steps, rewrite, .. } => go_steps = Some((steps.clone(), rewrite.clone())),
                        _ => go = Some((label.clone(), args.clone(), input.clone())),
                    }
                }
                if kit::btn(ui, p, "", crate::i18n::t("Huỷ")).clicked() {
                    cancel = true;
                }
            });
        });
    });
    if m.should_close() {
        cancel = true;
    }
    if cancel {
        repo.prompt = None;
    } else if let Some((steps, rewrite)) = go_steps {
        // A new rewrite: make sure nothing changed while the plan was open.
        let guard = rewrite.as_ref().map_or(Ok(()), |(branch, orig)| repo.rewrite_guard(branch, orig));
        repo.prompt = None;
        match guard {
            Ok(()) => repo.start_steps(ctx, steps, rewrite),
            Err(why) => {
                kit::toast(ctx, kit::Kind::Error, why.clone());
                repo.output = Some((crate::i18n::tf(format!("Không viết lại lịch sử: {why}")), true));
                repo.refresh(ctx);
            }
        }
    } else if let Some((label, args, input)) = go {
        let stash = repo.prompt.take().and_then(|pr| pr.stash);
        if stash.is_some_and(|(reference, sha)| !repo.stash_still(ctx, &reference, &sha)) {
            return;
        }
        let a: Vec<&str> = args.iter().map(String::as_str).collect();
        repo.git_input(ctx, &label, &a, input);
    }
}

fn view_ui(ui: &mut egui::Ui, p: &Palette, repo: &mut Repo, ctx: &egui::Context, actions: &mut Vec<Action>) {
    let Some(v) = repo.view.as_ref() else { return };
    let (kind, path, now, rev, data, loading, vsel, error) = (v.kind, v.path.clone(), v.now.clone(), v.rev.clone(), v.data.clone(), v.req.is_some(), v.sel.clone(), v.error.clone());
    let searching = v.before.is_some();
    let mut close = false;
    let mut select: Option<String> = None;
    let mut reopen: Option<(ViewKind, String, Option<String>)> = None;
    let mut before: Option<String> = None;
    let mut restore: Option<Prompt> = None;
    // Header: back, the view's name and file, switch to the other view, open in Code.
    flush(ui, p, egui::Frame::new().fill(p.panel).inner_margin(egui::Margin::symmetric(8, 5)), true, |ui| {
        row30(ui, |ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            if kit::btn(ui, p, "chevron-left", crate::i18n::t("Quay lại")).on_hover_text(crate::i18n::t("Về chi tiết commit (Esc)")).clicked() || (ctx.memory(|m| m.focused().is_none()) && repo.prompt.is_none() && !egui::Popup::is_any_open(ctx) && !modal_open(ctx) && ui.input(|i| i.key_pressed(egui::Key::Escape))) {
                close = true;
            }
            icons::show(ui, if kind == ViewKind::History { "commits" } else { "branch" }, 15.0, p.accent);
            let title = match (&kind, &rev) {
                (ViewKind::History, _) => crate::i18n::t("Lịch sử file").to_string(),
                (ViewKind::Blame, Some(r)) => crate::i18n::tf(format!("Blame tại {}", short(r))),
                (ViewKind::Blame, None) => "Blame".to_string(),
            };
            ui.label(RichText::new(title).family(crate::theme::semibold()).size(14.0));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                // The other two buttons are about the file as it is now, whatever its name was here.
                if kit::btn(ui, p, "brackets", crate::i18n::t("Mở trong Code")).clicked() {
                    actions.push(Action::OpenInCode(PathBuf::from(&repo.path).join(now.replace('/', "\\"))));
                }
                let other = if kind == ViewKind::History { ViewKind::Blame } else { ViewKind::History };
                if kit::btn(ui, p, "", if other == ViewKind::Blame { "Blame" } else { crate::i18n::t("Lịch sử file") }).clicked() {
                    reopen = Some((other, now.clone(), None));
                }
                if kind == ViewKind::Blame && rev.is_some() && kit::btn(ui, p, "", crate::i18n::t("Blame bản hiện tại")).clicked() {
                    reopen = Some((ViewKind::Blame, now.clone(), None));
                }
                if searching {
                    ui.spinner();
                }
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    let shown = path_tail(ui, &path, ui.available_width() - 4.0, false);
                    let r = ui.label(RichText::new(&shown).color(p.fg2));
                    if shown != path {
                        r.on_hover_text(&path);
                    }
                });
            });
        });
    });
    if let Some((k, f, r)) = reopen {
        repo.reopen_view(ctx, k, f, r);
        return;
    }
    if close {
        repo.view = None;
        if let Some(sel) = repo.selected.clone() {
            repo.select(ctx, &sel);
        }
        return;
    }
    let Some(d) = data else {
        if loading {
            kit::loading(ui, p, crate::i18n::t("Đang đọc…"));
        } else if let Some(e) = error {
            let mut retry = false;
            kit::empty_state(ui, p, "alert", RichText::new(crate::i18n::t("Không đọc được")).family(crate::theme::semibold()).size(15.0), &e, |ui| retry = kit::btn(ui, p, "refresh", crate::i18n::t("Thử lại")).clicked());
            if retry {
                repo.reopen_view(ctx, kind, path, rev);
            }
        }
        return;
    };
    match kind {
        ViewKind::History => {
            let commits = d["commits"].as_array().cloned().unwrap_or_default();
            if commits.is_empty() {
                kit::empty_state(ui, p, "commits", RichText::new(crate::i18n::t("Chưa có commit nào sửa file này")).family(crate::theme::semibold()).size(15.0), crate::i18n::t("File mới chưa commit, hoặc đường dẫn không còn trong lịch sử."), |_| {});
                return;
            }
            let cur = vsel.as_deref().and_then(|s| commits.iter().position(|c| c["sha"] == s));
            let mut pick: Option<usize> = if cur.is_none() { Some(0) } else { None };
            let mut scroll_to: Option<usize> = None;
            // ↑ / ↓ move through the file's commits; the diff follows.
            if ctx.memory(|m| m.focused().is_none()) && repo.prompt.is_none() && !modal_open(ctx) {
                let delta = ui.input_mut(|i| if i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowDown) { 1 } else if i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowUp) { -1 } else { 0 });
                if let Some(k) = (delta != 0).then(|| step_row(commits.len(), cur, delta)).flatten() {
                    pick = Some(k);
                    scroll_to = Some(k);
                }
            }
            let side = list_or_diff(ui, p, "history");
            if side != Some(true) {
                list_panel(ui, "git-file-history", 340.0, side.is_some()).frame(egui::Frame::new().fill(p.bg).inner_margin(egui::Margin { left: 6, right: 6, top: 6, bottom: 6 })).show(ui, |ui| {
                ui.label(RichText::new(crate::i18n::tf(format!("{} — ↑↓ để duyệt, nhấp đúp để mở commit", count_word(commits.len(), "commit")))).size(11.5).color(p.fg3));
                ui.add_space(4.0);
                egui::ScrollArea::vertical().id_salt("file-history").auto_shrink(false).show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    for (k, c) in commits.iter().enumerate() {
                        let sha = c["sha"].as_str().unwrap_or("");
                        let on = cur == Some(k);
                        let (rect, r) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 40.0), egui::Sense::click());
                        let (h, _) = kit::anim(ui, &r);
                        let painter = ui.painter_at(rect);
                        if on {
                            painter.rect_filled(rect, 5.0, p.sel);
                        } else if h > 0.0 {
                            painter.rect_filled(rect, 5.0, p.bg3.gamma_multiply(h));
                        }
                        let st = c["st"].as_str().unwrap_or("M");
                        let b = egui::Rect::from_center_size(Pos2::new(rect.left() + 14.0, rect.top() + 13.0), egui::vec2(16.0, 16.0));
                        let (bc, bt) = badge(st);
                        painter.rect_filled(b, 4.0, bc);
                        painter.text(b.center(), egui::Align2::CENTER_CENTER, bt, egui::FontId::proportional(10.5), Color32::WHITE);
                        let mut job = egui::text::LayoutJob::simple_singleline(c["subject"].as_str().unwrap_or("").to_string(), egui::FontId::proportional(13.0), p.fg);
                        job.wrap = egui::text::TextWrapping::truncate_at_width(rect.width() - 34.0);
                        let g = painter.layout_job(job);
                        painter.galley(Pos2::new(rect.left() + 28.0, rect.top() + 13.0 - g.size().y / 2.0), g, p.fg);
                        let mut meta = format!("{}  ·  {}  ·  {}", short(sha), c["author"].as_str().unwrap_or(""), rel_date(c["time"].as_i64().unwrap_or(0)));
                        if let Some(o) = c["orig"].as_str().filter(|_| st == "R") {
                            meta = format!("{meta}  ·  {o} →");
                        }
                        let mut mj = egui::text::LayoutJob::simple_singleline(meta, egui::FontId::proportional(11.5), p.fg3);
                        mj.wrap = egui::text::TextWrapping::truncate_at_width(rect.width() - 34.0);
                        let mg = painter.layout_job(mj);
                        painter.galley(Pos2::new(rect.left() + 28.0, rect.top() + 29.0 - mg.size().y / 2.0), mg, p.fg3);
                        let r = r.on_hover_text(format!("{}\n{} — {}", c["subject"].as_str().unwrap_or(""), c["author"].as_str().unwrap_or(""), fmt_date(c["time"].as_i64().unwrap_or(0))));
                        if r.clicked() {
                            pick = Some(k);
                        }
                        if r.double_clicked() {
                            select = Some(sha.to_string());
                        }
                        if scroll_to == Some(k) {
                            ui.scroll_to_rect(rect, None);
                        }
                        r.context_menu(|ui| {
                            if ui.button(crate::i18n::t("Mở commit trong đồ thị")).clicked() {
                                select = Some(sha.to_string());
                                ui.close();
                            }
                            if ui.button(crate::i18n::t("Blame tại commit này")).clicked() {
                                reopen = Some((ViewKind::Blame, c["path"].as_str().unwrap_or(&path).to_string(), Some(sha.to_string())));
                                ui.close();
                            }
                            if ui.button(crate::i18n::t("Sao chép SHA")).clicked() {
                                ui.ctx().copy_text(sha.to_string());
                                ui.close();
                            }
                            ui.separator();
                            restore = restore_menu(ui, restore_sources(st, c["path"].as_str().unwrap_or(&path), c["orig"].as_str(), sha, c["parents"][0].as_str())).or(restore.take());
                        });
                    }
                });
                });
            }
            if side == Some(false) && pick.is_some() && cur.is_some() && ui.input(|i| i.pointer.any_click()) {
                show_side(ctx, "history", true);
            }
            if let Some(k) = pick.filter(|k| Some(*k) != cur) {
                let c = &commits[k];
                let sha = c["sha"].as_str().unwrap_or("").to_string();
                let fpath = c["path"].as_str().unwrap_or(&path).to_string();
                let orig = c["orig"].as_str().map(str::to_string);
                let parent = c["parents"][0].as_str().map(str::to_string);
                if let Some(v) = repo.view.as_mut() {
                    v.sel = Some(sha.clone());
                }
                // The file's change in that commit, renames followed (diff with the first parent).
                match parent {
                    Some(par) => repo.show_diff(ctx, DiffSel::Range { spec: vec![par, sha], path: fpath, orig }),
                    None => repo.show_diff(ctx, DiffSel::Commit { sha, base: None, path: fpath }),
                }
            }
            if side != Some(false) {
                egui::CentralPanel::default().frame(egui::Frame::new().fill(p.bg).inner_margin(egui::Margin { left: 8, right: 8, top: 6, bottom: 4 })).show(ui, |ui| {
                if let Some(c) = cur.map(|k| &commits[k]) {
                    let sha = c["sha"].as_str().unwrap_or("");
                    // Narrow: the list's own menu has Blame too, the commit's subject needs the room.
                    let wide = ui.available_width() >= 420.0;
                    row30(ui, |ui| {
                        ui.spacing_mut().item_spacing.x = 8.0;
                        sha_label(ui, p, short(sha));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if kit::btn(ui, p, "commits", crate::i18n::t("Mở commit")).on_hover_text(crate::i18n::t("Chọn commit này trong đồ thị")).clicked() {
                                select = Some(sha.to_string());
                            }
                            if wide && kit::btn(ui, p, "", crate::i18n::t("Blame tại đây")).clicked() {
                                reopen = Some((ViewKind::Blame, c["path"].as_str().unwrap_or(&path).to_string(), Some(sha.to_string())));
                            }
                            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                                let s = c["subject"].as_str().unwrap_or("");
                                let shown = kit::elide(ui, s, ui.available_width() - 4.0, 13.0);
                                let r = ui.label(RichText::new(&shown).family(crate::theme::semibold()));
                                if shown != s {
                                    r.on_hover_text(s);
                                }
                            });
                        });
                    });
                    ui.add_space(4.0);
                }
                diff_ui(ui, p, repo);
                });
            }
        }
        ViewKind::Blame => blame_ui(ui, p, &d, &mut select, &mut before),
    }
    if restore.is_some() {
        repo.prompt = restore;
    }
    if let Some((k, f, r)) = reopen {
        repo.reopen_view(ctx, k, f, r);
    } else if let Some(sha) = before {
        // The history follows renames: it knows the parent and the file's name there.
        let req = backend::post(ctx, "/git/history", json!({ "repo": repo.path, "path": now }));
        if let Some(v) = repo.view.as_mut() {
            v.before = Some((sha, req));
        }
    } else if let Some(sha) = select {
        repo.view = None;
        repo.select(ctx, &sha);
        // Bring it into view in the graph.
        repo.reveal(ctx, &sha);
    }
}

/// Blame: a gutter per block of lines from one commit (an age bar — the newer, the stronger the
/// accent — then the SHA, author and date, the summary under them), the line numbers and the
/// text. Clicking a block's gutter opens its commit; its menu blames the file `before` that commit.
fn blame_ui(ui: &mut egui::Ui, p: &Palette, d: &Value, select: &mut Option<String>, before: &mut Option<String>) {
    let commits: &[Value] = d["commits"].as_array().map_or(&[][..], Vec::as_slice);
    let lines: &[Value] = d["lines"].as_array().map_or(&[][..], Vec::as_slice);
    if lines.is_empty() || commits.is_empty() {
        kit::empty_state(ui, p, "branch", RichText::new(crate::i18n::t("File trống")).family(crate::theme::semibold()).size(15.0), "", |_| {});
        return;
    }
    let owners: Vec<usize> = lines.iter().map(|l| (l[0].as_u64().unwrap_or(0) as usize).min(commits.len() - 1)).collect();
    let offsets = block_offsets(&owners);
    let weights = age_weights(&commits.iter().map(|c| c["time"].as_i64().unwrap_or(0)).collect::<Vec<_>>());
    let uncommitted = |c: &Value| c["sha"].as_str().is_none_or(|s| s.starts_with("0000000"));
    // Legend: old → new.
    ui.horizontal(|ui| {
        ui.add_space(8.0);
        ui.label(RichText::new(crate::i18n::t("Cũ")).size(11.5).color(p.fg3));
        for k in 0..6 {
            let (r, _) = ui.allocate_exact_size(egui::vec2(14.0, 8.0), egui::Sense::hover());
            ui.painter().rect_filled(r, 2.0, p.accent.gamma_multiply(0.12 + 0.88 * k as f32 / 5.0));
        }
        ui.label(RichText::new(crate::i18n::t("Mới")).size(11.5).color(p.fg3));
        ui.add_space(12.0);
        ui.label(RichText::new(crate::i18n::tf(format!("{} dòng · {} — nhấp vào cột trái để mở commit", lines.len(), count_word(commits.len(), "commit")))).size(11.5).color(p.fg3));
    });
    let row_h = 18.0;
    let font = egui::FontId::monospace(12.5);
    let ann_w = 260.0;
    let hover_block = ui.ctx().memory(|m| m.data.get_temp::<usize>(egui::Id::NULL.with("git-blame-hover")));
    let mut hovered: Option<usize> = None;
    // Before `show_rows`, which counts the spacing in each row's height: set inside, the last rows
    // in view were missing and the list was longer than its lines.
    ui.spacing_mut().item_spacing.y = 0.0;
    egui::ScrollArea::both().id_salt("blame").auto_shrink(false).show_rows(ui, row_h, lines.len(), |ui, range| {
        for i in range {
            let ci = owners[i];
            let text = lines[i][1].as_str().unwrap_or("");
            let c = &commits[ci];
            let off = offsets[i];
            // Tabs are drawn as 4 spaces: counted the same, so a tab-indented line scrolls to its end.
            let w = (ann_w + 60.0 + text_cols(text) as f32 * 7.6).max(ui.available_width());
            let (rect, _) = ui.allocate_exact_size(egui::vec2(w, row_h), egui::Sense::hover());
            let gutter = egui::Rect::from_min_size(rect.min, egui::vec2(ann_w, row_h));
            let painter = ui.painter_at(rect);
            let new = uncommitted(c);
            let wt = if new { 1.0 } else { weights[ci] };
            let tint = if new { Color32::from_rgb(0xd2, 0x99, 0x22) } else { p.accent };
            let gr = ui.interact(gutter, egui::Id::NULL.with(("git-blame-gutter", i)), if new { egui::Sense::hover() } else { egui::Sense::click() });
            if gr.hovered() {
                hovered = Some(ci);
            }
            let hot = hover_block == Some(ci);
            painter.rect_filled(gutter, 0.0, tint.gamma_multiply((if p.dark { 0.05 } else { 0.03 }) + 0.10 * wt + if hot { 0.08 } else { 0.0 }));
            // The age bar.
            painter.rect_filled(egui::Rect::from_min_size(rect.min, egui::vec2(4.0, row_h)), 0.0, tint.gamma_multiply(0.15 + 0.85 * wt));
            if off == 0 {
                painter.hline(rect.x_range(), rect.top() + 0.5, Stroke::new(1.0, p.border.gamma_multiply(0.7)));
                let sha = c["sha"].as_str().unwrap_or("");
                let who = if new { crate::i18n::t("Chưa commit").to_string() } else { format!("{}  {}", short(sha), c["author"].as_str().unwrap_or("")) };
                let date = if new { String::new() } else { rel_date(c["time"].as_i64().unwrap_or(0)) };
                let dg = painter.layout_no_wrap(date, egui::FontId::proportional(11.5), p.fg3);
                let mut job = egui::text::LayoutJob::simple_singleline(who, egui::FontId::proportional(12.0), p.fg);
                job.wrap = egui::text::TextWrapping::truncate_at_width(ann_w - 22.0 - dg.size().x);
                let g = painter.layout_job(job);
                painter.galley(Pos2::new(rect.left() + 10.0, rect.center().y - g.size().y / 2.0), g, p.fg);
                painter.galley(Pos2::new(rect.left() + ann_w - 6.0 - dg.size().x, rect.center().y - dg.size().y / 2.0), dg, p.fg3);
            } else if off == 1 && !new {
                // The block's second line: the commit's summary.
                let mut job = egui::text::LayoutJob::simple_singleline(c["summary"].as_str().unwrap_or("").to_string(), egui::FontId::proportional(11.5), p.fg2);
                job.wrap = egui::text::TextWrapping::truncate_at_width(ann_w - 16.0);
                let g = painter.layout_job(job);
                painter.galley(Pos2::new(rect.left() + 10.0, rect.center().y - g.size().y / 2.0), g, p.fg2);
            }
            painter.text(Pos2::new(rect.left() + ann_w + 40.0, rect.center().y), egui::Align2::RIGHT_CENTER, (i + 1).to_string(), font.clone(), p.fg3);
            painter.text(Pos2::new(rect.left() + ann_w + 52.0, rect.center().y), egui::Align2::LEFT_CENTER, text.replace('\t', "    "), font.clone(), p.fg);
            if new {
                gr.on_hover_text(crate::i18n::t("Dòng chưa commit"));
                continue;
            }
            if gr.hovered() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            }
            let gr = gr.on_hover_text(format!("{}\n{} — {}\n{}", c["summary"].as_str().unwrap_or(""), c["author"].as_str().unwrap_or(""), fmt_date(c["time"].as_i64().unwrap_or(0)), crate::i18n::t("Nhấp để mở commit")));
            if gr.clicked() {
                *select = c["sha"].as_str().map(str::to_string);
            }
            gr.context_menu(|ui| {
                if ui.button(crate::i18n::t("Mở commit trong đồ thị")).clicked() {
                    *select = c["sha"].as_str().map(str::to_string);
                    ui.close();
                }
                if ui.button(crate::i18n::t("Blame trước commit này")).on_hover_text(crate::i18n::t("Ai viết dòng này trước lần sửa đó: blame file ở commit cha, theo cả tên cũ của file")).clicked() {
                    *before = c["sha"].as_str().map(str::to_string);
                    ui.close();
                }
                if ui.button(crate::i18n::t("Sao chép SHA")).clicked() {
                    ui.ctx().copy_text(c["sha"].as_str().unwrap_or("").to_string());
                    ui.close();
                }
            });
        }
    });
    ui.ctx().memory_mut(|m| match hovered {
        Some(h) => {
            m.data.insert_temp(egui::Id::NULL.with("git-blame-hover"), h);
        }
        None => {
            m.data.remove::<usize>(egui::Id::NULL.with("git-blame-hover"));
        }
    });
}

/// The left part of the diff bar: what to do with the picked lines, or how to pick them. Returns
/// the choice for the picked lines, as `diff_ui`'s `act`.
fn pick_bar(ui: &mut egui::Ui, p: &Palette, repo: &mut Repo, stage: bool, busy: bool) -> Option<(Option<usize>, bool)> {
    ui.spacing_mut().item_spacing.x = 6.0;
    if repo.picked.is_empty() {
        let hint = crate::i18n::t("Nhấp vào dòng +/− để chọn, Shift+nhấp để chọn một dải.");
        ui.add(egui::Label::new(RichText::new(hint).size(11.5).color(p.fg3)).truncate());
        return None;
    }
    let mut act = None;
    let n = repo.picked.len();
    let label = if stage { crate::i18n::tf(format!("Stage {n} dòng")) } else { crate::i18n::tf(format!("Bỏ stage {n} dòng")) };
    if btn_if(ui, p, !busy, &label).clicked() {
        act = Some((None, false));
    }
    if stage && btn_if(ui, p, !busy, &crate::i18n::tf(format!("Huỷ {n} dòng…"))).clicked() {
        act = Some((None, true));
    }
    if kit::btn(ui, p, "x", "").on_hover_text(crate::i18n::t("Bỏ chọn")).clicked() {
        repo.picked.clear();
        repo.anchor = None;
    }
    act
}

/// "Open in Code": an icon with a tooltip where the row is short of room.
fn code_btn(ui: &mut egui::Ui, p: &Palette, wide: bool) -> egui::Response {
    let t = crate::i18n::t("Mở trong Code");
    if wide { kit::btn(ui, p, "brackets", t) } else { kit::btn(ui, p, "brackets", "").on_hover_text(t) }
}

/// The "ignore whitespace" switch; true when it was changed.
fn ws_box(ui: &mut egui::Ui, repo: &mut Repo, read_only: bool) -> bool {
    let label = crate::i18n::t("Bỏ qua khoảng trắng");
    let r = ui.add_enabled(read_only, egui::Checkbox::new(&mut repo.diff_ws, label));
    let r = if read_only { r.on_hover_text("git diff --ignore-all-space") } else { r.on_disabled_hover_text(crate::i18n::t("Không dùng cho thay đổi chưa commit: stage từng khối cần diff đầy đủ")) };
    r.changed()
}

/// A picture before and after: side by side, or one over the other in a narrow pane.
fn pics_ui(ui: &mut egui::Ui, p: &Palette, repo: &Repo) {
    let Some(sides) = &repo.pics.sides else {
        kit::skeleton(ui, p, 8);
        return;
    };
    let [old, new] = sides;
    let (all, _) = ui.allocate_exact_size(ui.available_size(), egui::Sense::hover());
    let gap = 12.0;
    let cells = match (old, new) {
        (Some(_), Some(_)) if all.width() >= 420.0 => {
            let (l, r) = all.split_left_right_at_fraction(0.5);
            [l.with_max_x(l.right() - gap / 2.0), r.with_min_x(r.left() + gap / 2.0)]
        }
        (Some(_), Some(_)) => {
            let (t, b) = all.split_top_bottom_at_fraction(0.5);
            [t.with_max_y(t.bottom() - gap / 2.0), b.with_min_y(b.top() + gap / 2.0)]
        }
        _ => [all, all],
    };
    if old.is_none() && new.is_none() {
        ui.painter().text(all.center(), egui::Align2::CENTER_CENTER, crate::i18n::t("File nhị phân."), egui::FontId::proportional(13.0), p.fg3);
        return;
    }
    for (title, side, cell) in [(crate::i18n::t("Hình cũ"), old, cells[0]), (crate::i18n::t("Hình mới"), new, cells[1])] {
        let Some(side) = side else { continue };
        let painter = ui.painter_at(cell);
        let t = painter.text(Pos2::new(cell.left(), cell.top() + 10.0), egui::Align2::LEFT_CENTER, title, egui::FontId::new(13.0, crate::theme::semibold()), p.fg);
        let area = cell.with_min_y((cell.top() + 26.0).min(cell.bottom()));
        match side {
            Ok(pic) => {
                let about = kit::elide(ui, &pic.about, cell.right() - t.right() - 10.0, 12.0);
                painter.text(Pos2::new(t.right() + 8.0, cell.top() + 10.0), egui::Align2::LEFT_CENTER, about, egui::FontId::proportional(12.0), p.fg3);
                let size = pic.tex.resolution_vec2();
                // Never larger than it is; a tiny one still shows.
                let scale = (area.width() / size.x.max(1.0)).min(area.height() / size.y.max(1.0)).min(1.0);
                let r = egui::Rect::from_min_size(area.min, (size * scale).max(egui::Vec2::splat(1.0)));
                checkerboard(&painter, r.intersect(ui.clip_rect()));
                painter.image(pic.tex.id(), r, egui::Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)), Color32::WHITE);
                painter.rect_stroke(r, 0.0, Stroke::new(1.0, p.border), egui::StrokeKind::Inside);
            }
            Err(e) => {
                let g = painter.layout(e.clone(), egui::FontId::proportional(13.0), p.fg2, area.width());
                painter.galley(area.min, g, p.fg2);
            }
        }
    }
}

/// Light and dark squares, so the clear parts of a picture show in both themes.
fn checkerboard(painter: &egui::Painter, r: egui::Rect) {
    if !r.is_positive() {
        return;
    }
    const SQ: f32 = 10.0;
    // On whole pixels: a filled rectangle is moved to them, a mesh is not, and its squares stood
    // out of the edge as a row of dashes.
    let r = egui::emath::GuiRounding::round_to_pixels(r, painter.pixels_per_point());
    painter.rect_filled(r, 0.0, Color32::from_gray(0xf4));
    let mut mesh = egui::Mesh::default();
    for y in 0..(r.height() / SQ).ceil().max(0.0) as i32 {
        for x in (y % 2..(r.width() / SQ).ceil().max(0.0) as i32).step_by(2) {
            let at = r.min + egui::vec2(x as f32, y as f32) * SQ;
            mesh.add_colored_rect(egui::Rect::from_min_size(at, egui::Vec2::splat(SQ)).intersect(r), Color32::from_gray(0xd4));
        }
    }
    painter.add(mesh);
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
    // A diff read again stays on screen meanwhile.
    if repo.diff.is_none() && repo.diff_req.is_some() {
        kit::skeleton(ui, p, 8);
        return;
    }
    let Some(dd) = repo.diff.clone() else {
        // The uncommitted changes of a clean working tree.
        let clean = repo.snap.as_ref().is_some_and(|s| ["staged", "unstaged"].iter().all(|k| s["status"][*k].as_array().is_none_or(Vec::is_empty)));
        if clean && repo.selected.as_deref() == Some("WIP") {
            ui.centered_and_justified(|ui| ui.label(RichText::new(crate::i18n::t("Không có thay đổi")).color(p.fg3)));
        }
        return;
    };
    let d = &dd.v;
    if repo.pics.req.is_some() || repo.pics.sides.is_some() {
        pics_ui(ui, p, repo);
        return;
    }
    if d["binary"].as_bool().unwrap_or(false) {
        ui.label(RichText::new(crate::i18n::t("File nhị phân.")).color(p.fg2));
        return;
    }
    let hunks: &[Value] = d["hunks"].as_array().map_or(&[][..], Vec::as_slice);
    // Hunks and lines of the WIP diffs can be staged / unstaged / discarded on their own.
    let mode = match &repo.diff_sel {
        Some(DiffSel::Unstaged { untracked: false, .. }) => Some(PatchMode::Stage),
        Some(DiffSel::Staged { .. }) => Some(PatchMode::Unstage),
        _ => None,
    };
    let read_only = repo.diff_sel.as_ref().is_some_and(|s| !diff_sel_patches(s));
    let stage = mode == Some(PatchMode::Stage);
    let ok: Vec<bool> = hunks.iter().map(|h| mode.is_some() && patchable(h)).collect();
    let busy = repo.op_req.is_some() || repo.diff_stale;
    // (one hunk, or None for the picked lines; discard)
    let mut act: Option<(Option<usize>, bool)> = None;
    let mut reload = false;
    // The bar: context lines, whitespace and copy on the right; picking lines on the left, or on
    // a row of its own in a narrow pane (always there, so picking a line does not move the diff).
    let room = ui.available_width();
    let patches = ok.contains(&true);
    let two_rows = patches && room < 620.0;
    let ws_w = text_w(ui, crate::i18n::t("Bỏ qua khoảng trắng")) + 20.0;
    let narrow = room < ws_w + 184.0;
    let ws_below = read_only && room < ws_w + 126.0;
    row30(ui, |ui| {
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            if !hunks.is_empty() && kit::btn(ui, p, "copy", "").on_hover_text(crate::i18n::t("Sao chép diff của file này dạng patch")).clicked() {
                ui.ctx().copy_text(diff_text(hunks));
                kit::toast(ui.ctx(), kit::Kind::Ok, crate::i18n::t("Đã sao chép diff"));
            }
            // A patch built from a diff that ignores whitespace would not apply: WIP diffs keep it.
            // Always with its words: a narrow pane shortens the context list, or gives it a row.
            if !ws_below && (read_only || !narrow) {
                reload |= ws_box(ui, repo, read_only);
            }
            let ctx_label = |n: u32| if n == 0 { crate::i18n::t("Cả file").to_string() } else { crate::i18n::tf(format!("{n} dòng ngữ cảnh")) };
            let tight = narrow && read_only;
            let now = if tight && repo.diff_ctx > 0 { format!("±{}", repo.diff_ctx) } else { ctx_label(repo.diff_ctx) };
            egui::ComboBox::from_id_salt("git-diff-ctx").width(if tight { 78.0 } else { 130.0 }).selected_text(now).show_ui(ui, |ui| {
                for n in DIFF_CONTEXTS {
                    if ui.selectable_value(&mut repo.diff_ctx, n, ctx_label(n)).changed() {
                        reload = true;
                    }
                }
            })
            .response
            .on_hover_text(crate::i18n::t("Số dòng không đổi hiện quanh mỗi thay đổi"));
            if patches && !two_rows {
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| act = pick_bar(ui, p, repo, stage, busy));
            }
        });
    });
    if ws_below {
        reload |= row30(ui, |ui| ws_box(ui, repo, read_only));
    }
    if two_rows {
        act = row30(ui, |ui| pick_bar(ui, p, repo, stage, busy));
    }
    if reload {
        if let Some(sel) = repo.diff_sel.clone() {
            let ctx = ui.ctx().clone();
            repo.show_diff(&ctx, sel);
        }
        return;
    }
    if hunks.is_empty() {
        let text = if repo.diff_ws && read_only { crate::i18n::t("Chỉ khác khoảng trắng") } else { crate::i18n::t("Không có thay đổi") };
        ui.centered_and_justified(|ui| ui.label(RichText::new(text).color(p.fg3)));
        return;
    }
    ui.add_space(2.0);
    let (add_bg, del_bg) = if p.dark {
        (Color32::from_rgba_unmultiplied(46, 160, 67, 45), Color32::from_rgba_unmultiplied(248, 81, 73, 45))
    } else {
        (Color32::from_rgb(0xe6, 0xff, 0xec), Color32::from_rgb(0xff, 0xeb, 0xe9))
    };
    // The part of an edited line that changed, stronger than the line's own colour.
    let (add_hi, del_hi) = if p.dark {
        (Color32::from_rgba_unmultiplied(46, 160, 67, 110), Color32::from_rgba_unmultiplied(248, 81, 73, 105))
    } else {
        (Color32::from_rgb(0xab, 0xf2, 0xbc), Color32::from_rgb(0xff, 0xc9, 0xc4))
    };
    let font = egui::FontId::monospace(12.5);
    let shift = ui.input(|i| i.modifiers.shift);
    let rows = &dd.rows;
    let tops = &dd.tops;
    // The file's name now, for "open in Code": a file view may show an older one.
    let code_path = match (&repo.view, &repo.diff_sel) {
        (Some(v), _) => v.now.clone(),
        (_, Some(DiffSel::Commit { path, .. } | DiffSel::Unstaged { path, .. } | DiffSel::Staged { path } | DiffSel::Range { path, .. })) => path.clone(),
        _ => String::new(),
    };
    // The hunk buttons' width, the same on every header.
    let (stage_label, drop_label) = (if stage { crate::i18n::t("Stage khối") } else { crate::i18n::t("Bỏ stage khối") }, crate::i18n::t("Huỷ khối…"));
    // A narrow pane has icons, or the buttons would cover the hunk's line numbers.
    let words = room >= 460.0;
    let acts_w = if words { text_w(ui, stage_label) + 24.0 + if stage { text_w(ui, drop_label) + 30.0 } else { 0.0 } } else if stage { 66.0 } else { 30.0 };
    let head_font = egui::FontId::monospace(12.0);
    let head_dy = level(ui.painter(), &head_font, &egui::FontId::proportional(13.0));
    // Wide enough for the longest line, so it scrolls sideways instead of being cut.
    let width = ui.available_width().max(80.0 + dd.longest as f32 * 7.6 + 24.0);
    ui.spacing_mut().item_spacing.y = 0.0;
    // Per file: another one starts at its top instead of where the last one was scrolled to.
    let mut area = egui::ScrollArea::both().id_salt(("diff", &repo.path, &repo.diff_sel)).auto_shrink(false);
    // A review finding picked: bring its line to the middle (only the rows in view are drawn).
    if let Some(f) = focus {
        if let Some(k) = rows.iter().position(|r| matches!(r, DiffRow::Line { new: Some(n), .. } if *n == f)) {
            area = area.vertical_scroll_offset((tops[k] - ui.available_height() / 2.0).max(0.0));
        }
    }
    area.show_viewport(ui, |ui, view| {
        let origin = ui.max_rect().min;
        ui.set_min_size(egui::vec2(width, tops.last().copied().unwrap_or(0.0)));
        let (view_left, view_right) = (ui.clip_rect().left(), ui.clip_rect().right());
        // Only the rows in view; they differ in height, so their tops were worked out once.
        for k in rows_between(tops, view.min.y, view.max.y) {
            let rect = egui::Rect::from_min_size(origin + egui::vec2(0.0, tops[k]), egui::vec2(width, tops[k + 1] - tops[k]));
            match rows[k] {
                DiffRow::Gap => {}
                DiffRow::Head(hi) => {
                    ui.painter().rect_filled(rect, 0.0, p.accent.gamma_multiply(if p.dark { 0.12 } else { 0.07 }));
                    let head = hunks[hi]["head"].as_str().unwrap_or("");
                    // The buttons stand at the right edge of the view, the text (cut with "…") at its
                    // left: both stay when the diff is scrolled sideways.
                    let end = if ok[hi] { view_right - acts_w - 16.0 } else { view_right - 8.0 };
                    let mut job = egui::text::LayoutJob::simple_singleline(head.to_string(), head_font.clone(), p.accent);
                    job.wrap = egui::text::TextWrapping::truncate_at_width((end - view_left - 10.0).max(20.0));
                    let g = ui.painter().layout_job(job);
                    if g.elided {
                        ui.interact(egui::Rect::from_x_y_ranges(view_left..=end.max(view_left), rect.y_range()), ui.scope_id().with(("diff-head", hi)), egui::Sense::hover()).on_hover_text(RichText::new(head).monospace());
                    }
                    ui.painter().galley(Pos2::new(view_left + 2.0, rect.center().y - g.size().y / 2.0 + head_dy), g, p.accent);
                    if ok[hi] {
                        let bar = egui::Rect::from_min_size(Pos2::new(end, rect.top()), egui::vec2(acts_w + 8.0, rect.height()));
                        let mut b = ui.new_child(egui::UiBuilder::new().id_salt(("diff-acts", hi)).max_rect(bar).layout(egui::Layout::left_to_right(egui::Align::Center)));
                        b.spacing_mut().item_spacing.x = 6.0;
                        let hunk_btn = |ui: &mut egui::Ui, icon: &str, label: &str| if words { btn_if(ui, p, !busy, label) } else { ui.add_enabled(!busy, |ui: &mut egui::Ui| kit::btn(ui, p, icon, "")).on_hover_text(label) };
                        if hunk_btn(&mut b, if stage { "plus" } else { "minus" }, stage_label).clicked() {
                            act = Some((Some(hi), false));
                        }
                        if stage && hunk_btn(&mut b, "trash", drop_label).clicked() {
                            act = Some((Some(hi), true));
                        }
                    }
                }
                DiffRow::Line { hunk: hi, line: li, old, new } => {
                    let l = hunks[hi]["lines"][li].as_str().unwrap_or("");
                    let (kind, text) = l.split_at(l.chars().next().map_or(0, char::len_utf8));
                    let bg = match kind {
                        "+" => add_bg,
                        "-" => del_bg,
                        _ => Color32::TRANSPARENT,
                    };
                    let pickable = ok[hi] && (kind == "+" || kind == "-");
                    let resp = ui.interact(rect, ui.scope_id().with(("diff-line", k)), if pickable { egui::Sense::click() } else { egui::Sense::CLICK });
                    resp.context_menu(|ui| {
                        let line = code_line(rows, k);
                        let file = PathBuf::from(&repo.path).join(code_path.replace('/', "\\"));
                        let r = ui.add_enabled(file.is_file(), egui::Button::new(crate::i18n::tf(format!("Mở dòng {line} trong Code")))).on_disabled_hover_text(crate::i18n::t("File không còn trên đĩa"));
                        // Only the unstaged diff ends at the file on the disk.
                        let r = if matches!(&repo.diff_sel, Some(DiffSel::Unstaged { .. })) { r } else { r.on_hover_text(crate::i18n::t("Mở file như đang có trên đĩa: dòng này có thể đã dời chỗ so với bản đang xem")) };
                        if r.clicked() {
                            // Read by the main window, as for a file link in the terminal.
                            ui.ctx().data_mut(|d| d.insert_temp(egui::Id::NULL.with("open-in-code"), (file, line, 1usize)));
                            ui.close();
                        }
                    });
                    if pickable && resp.clicked() {
                        match repo.anchor.filter(|a| shift && a.0 == hi) {
                            // Shift+click: every change line from the last clicked one to this one.
                            Some(a) => {
                                for j in a.1.min(li)..=a.1.max(li) {
                                    if hunks[hi]["lines"][j].as_str().is_some_and(|x| x.starts_with(['+', '-'])) {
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
                    } else if pickable && resp.hovered() {
                        painter.rect_filled(rect, 0.0, p.accent.gamma_multiply(0.08));
                    }
                    if pickable && resp.hovered() {
                        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                    }
                    if kind == "+" {
                        let line = new.unwrap_or(0);
                        let here: Vec<&(u64, String, String)> = marks.iter().filter(|m| m.0 == line).collect();
                        if let Some(m) = here.first() {
                            let c = sev_color(&m.1);
                            painter.rect_filled(egui::Rect::from_min_size(rect.min, egui::vec2(3.0, rect.height())), 0.0, c);
                            // At the right edge of the view, also on a row wider than it.
                            let x = view_right.min(rect.right()) - 8.0;
                            painter.text(Pos2::new(x, rect.center().y), egui::Align2::RIGHT_CENTER, format!("⚠ {}", m.2), egui::FontId::proportional(11.5), crate::theme::readable(c, p.bg, p.fg, 4.5));
                            let tip = here.iter().map(|m| format!("{}: {}", sev_label(&m.1), m.2)).collect::<Vec<_>>().join("\n");
                            resp.clone().on_hover_text(tip);
                        }
                    }
                    let y = rect.center().y;
                    let num = |n: Option<u64>| n.map(|n| n.to_string()).unwrap_or_default();
                    painter.text(Pos2::new(rect.left() + 34.0, y), egui::Align2::RIGHT_CENTER, num(old), font.clone(), p.fg3);
                    painter.text(Pos2::new(rect.left() + 72.0, y), egui::Align2::RIGHT_CENTER, num(new), font.clone(), p.fg3);
                    let color = if kind == "\\" { p.fg3 } else { p.fg };
                    match dd.edits.get(&(hi, li)).filter(|e| !e.is_empty()) {
                        Some(e) => {
                            let mut job = egui::text::LayoutJob::default();
                            let mut fmt = egui::TextFormat::simple(font.clone(), color);
                            job.append(&format!("{kind} {}", text[..e.start].replace('\t', "    ")), 0.0, fmt.clone());
                            fmt.background = if kind == "+" { add_hi } else { del_hi };
                            job.append(&text[e.clone()].replace('\t', "    "), 0.0, fmt.clone());
                            fmt.background = Color32::TRANSPARENT;
                            job.append(&text[e.end..].replace('\t', "    "), 0.0, fmt);
                            job.wrap.max_width = f32::INFINITY;
                            let g = painter.layout_job(job);
                            painter.galley(Pos2::new(rect.left() + 80.0, y - g.size().y / 2.0), g, color);
                        }
                        None => {
                            painter.text(Pos2::new(rect.left() + 80.0, y), egui::Align2::LEFT_CENTER, format!("{kind} {}", text.replace('\t', "    ")), font.clone(), color);
                        }
                    }
                }
            }
        }
    });
    let Some((which, discard)) = act else { return };
    let Some(first) = which.or_else(|| ok.iter().position(|x| *x)) else { return };
    let header = same_name_header(&json_lines(&hunks[first]["header"]));
    let part = |hi: usize, pick: Option<std::collections::BTreeSet<usize>>| PatchPart { old: hunks[hi]["old"].as_u64().unwrap_or(0), new: hunks[hi]["new"].as_u64().unwrap_or(0), lines: json_lines(&hunks[hi]["lines"]), pick };
    let parts: Vec<PatchPart> = match which {
        Some(hi) => vec![part(hi, None)],
        None => (0..hunks.len()).filter(|hi| ok[*hi]).map(|hi| part(hi, Some(repo.picked.iter().filter(|x| x.0 == hi).map(|x| x.1).collect()))).collect(),
    };
    // Discarding undoes the change in the working tree: the patch goes in reverse, like unstaging.
    let ctx = ui.ctx().clone();
    let Some(patch) = build_patch(&header, &parts, discard || !stage) else {
        kit::toast(&ctx, kit::Kind::Error, crate::i18n::t("Dòng cuối cũ không có ký tự xuống dòng nên không thể tách riêng các dòng này: hãy chọn cả các dòng + ngay sau nó."));
        return;
    };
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

/// A file status's badge colour and letter ("?" = untracked, shown as U).
fn badge(st: &str) -> (Color32, &'static str) {
    match st {
        "A" => (green(), "A"),
        "?" => (green(), "U"),
        "D" => (red(), "D"),
        "!" => (red(), "!"),
        "R" => (Color32::from_rgb(0x89, 0x57, 0xe5), "R"),
        "C" => (Color32::from_rgb(0x89, 0x57, 0xe5), "C"),
        "T" => (Color32::from_rgb(0x1f, 0x9b, 0xb5), "T"),
        _ => (Color32::from_rgb(0xd2, 0x99, 0x22), "M"),
    }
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
    let prompt_open = repo.prompt.is_some();
    let mut rerun = false;
    // Run again as it is (not other sides): the viewed ticks stay.
    let mut again = false;
    let mut close = false;
    let mut open_file: Option<(String, Option<String>, Option<u64>)> = None;
    let mut jump: Option<String> = None;
    {
        let rv = repo.review.as_mut().unwrap();
        flush(ui, p, egui::Frame::new().fill(p.panel).inner_margin(egui::Margin::symmetric(10, 8)), true, |ui| {
            let room = bar_right(ui, |ui| {
                if kit::btn(ui, p, "x", crate::i18n::t("Đóng")).on_hover_text("Esc").clicked() || (ctx.memory(|m| m.focused().is_none()) && !prompt_open && !egui::Popup::is_any_open(ctx) && !modal_open(ctx) && ui.input(|i| i.key_pressed(egui::Key::Escape))) {
                    close = true;
                }
                if let Some(d) = rv.data.as_ref().filter(|d| d["error"].is_null()) {
                    if kit::btn(ui, p, "copy", "").on_hover_text(crate::i18n::t("Sao chép báo cáo")).clicked() {
                        ctx.copy_text(review_report(rv, d, &head_name));
                        kit::toast(ctx, kit::Kind::Ok, crate::i18n::t("Đã sao chép báo cáo review"));
                    }
                }
            });
            // Wrapped: in a narrow window the pickers go to a second line instead of pushing Close out.
            let cw = ((room.width() - 260.0) / 2.0).clamp(100.0, 210.0);
            bar_left(ui, room, |ui| {
                icons::show(ui, "review", 16.0, p.accent);
                ui.label(RichText::new("Review").family(crate::theme::bold()).size(14.0));
                let wt = crate::i18n::tf(format!("Working tree ({head_name} + chưa commit)"));
                let before = (rv.base.clone(), rv.head.clone());
                egui::ComboBox::from_id_salt("rv-head").width(cw).truncate().selected_text(if rv.head.is_empty() { wt.clone() } else { rv.head.clone() }).show_ui(ui, |ui| {
                    ui.selectable_value(&mut rv.head, String::new(), wt.clone());
                    for n in &names {
                        ui.selectable_value(&mut rv.head, n.clone(), n);
                    }
                });
                ui.label(RichText::new(crate::i18n::t("→ vào")).color(p.fg2));
                egui::ComboBox::from_id_salt("rv-base").width(cw).truncate().selected_text(rv.base.clone()).show_ui(ui, |ui| {
                    for n in &names {
                        ui.selectable_value(&mut rv.base, n.clone(), n);
                    }
                });
                if before != (rv.base.clone(), rv.head.clone()) {
                    rerun = true;
                }
                if ui.add_enabled(!rv.head.is_empty(), |ui: &mut egui::Ui| kit::btn(ui, p, "swap", "")).on_hover_text(crate::i18n::t("Đổi chiều so sánh")).on_disabled_hover_text(crate::i18n::t("Working tree chỉ có thể là bên được so sánh, không phải bản gốc")).clicked() {
                    std::mem::swap(&mut rv.base, &mut rv.head);
                    rerun = true;
                }
                if kit::btn(ui, p, "refresh", "").on_hover_text(crate::i18n::t("Chạy lại")).clicked() {
                    again = true;
                }
                if let Some(d) = rv.data.as_ref().filter(|d| d["error"].is_null()) {
                    let st = &d["stats"];
                    let total = d["files"].as_array().map_or(0, Vec::len);
                    let head = format!("{} · {}", count_word(d["commits"].as_array().map_or(0, Vec::len), "commit"), count_word(st["files"].as_u64().unwrap_or(0) as usize, "file"));
                    let seen = crate::i18n::tf(format!("· đã xem {}/{}", rv.viewed.len().min(total), total));
                    stats_label(ui, p, &head, st["add"].as_u64().unwrap_or(0), st["del"].as_u64().unwrap_or(0), &seen);
                }
            });
        });
    }
    if close {
        repo.review = None;
        repo.diff_sel = None;
        repo.diff = None;
        repo.diff_req = None;
        if let Some(s) = repo.selected.clone() {
            repo.select(ctx, &s);
        }
        return;
    }
    if rerun || again {
        repo.rerun_review(ctx, !rerun);
        return;
    }
    let rv = repo.review.as_mut().unwrap();
    let Some(d) = rv.data.clone() else {
        kit::loading(ui, p, crate::i18n::t("Đang phân tích thay đổi…"));
        return;
    };
    if let Some(e) = d["error"].as_str() {
        kit::empty_state(ui, p, "alert", RichText::new(crate::i18n::t("Không so sánh được")).family(crate::theme::semibold()).size(15.0), &crate::i18n::tf(e.to_string()), |_| {});
        return;
    }
    let files = d["files"].as_array().cloned().unwrap_or_default();
    let findings = d["findings"].as_array().cloned().unwrap_or_default();
    let commits = d["commits"].as_array().cloned().unwrap_or_default();
    // ↑ / ↓ move through the files.
    if rv.tab == 0 && ctx.memory(|m| m.focused().is_none()) && !prompt_open && !modal_open(ctx) {
        let delta = ui.input_mut(|i| if i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowDown) { 1 } else if i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowUp) { -1 } else { 0 });
        let cur = rv.sel.as_deref().and_then(|s| files.iter().position(|f| f["path"].as_str() == Some(s)));
        if let Some(f) = (delta != 0).then(|| step_row(files.len(), cur, delta)).flatten().map(|k| &files[k]) {
            open_file = Some((f["path"].as_str().unwrap_or("").to_string(), f["orig"].as_str().map(str::to_string), None));
        }
    }
    let side = list_or_diff(ui, p, "review");
    if side != Some(true) {
        list_panel(ui, "rv-list", 360.0, side.is_some()).frame(egui::Frame::new().fill(p.panel).stroke(Stroke::new(1.0, p.border)).inner_margin(egui::Margin::symmetric(6, 6))).show(ui, |ui| {
        let mut tab = rv.tab;
        kit::tabs(ui, p, &mut tab, &[(0u8, &crate::i18n::tf(format!("File ({})", files.len()))), (1u8, &crate::i18n::tf(format!("Vấn đề ({})", findings.len()))), (2u8, &crate::i18n::tf(format!("Commit ({})", commits.len())))]);
        rv.tab = tab;
        ui.add_space(4.0);
        egui::ScrollArea::vertical().id_salt("rv-scroll").auto_shrink(false).show(ui, |ui| match rv.tab {
            0 => {
                if files.is_empty() {
                    ui.label(RichText::new(crate::i18n::tf(format!("Không có khác biệt giữa {} và {}.", if rv.head.is_empty() { "working tree" } else { &rv.head }, rv.base))).color(p.fg3));
                }
                // Rows as close as in the commit details' list.
                ui.spacing_mut().item_spacing.y = 1.0;
                for f in &files {
                    let path = f["path"].as_str().unwrap_or("").to_string();
                    let st = f["st"].as_str().unwrap_or("M");
                    let sel = rv.sel.as_deref() == Some(path.as_str());
                    let viewed = rv.viewed.contains(&path);
                    let (rect, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 26.0), egui::Sense::click());
                    if sel && std::mem::take(&mut rv.reveal) {
                        ui.scroll_to_rect(rect, None);
                    }
                    // Rows out of view cost nothing more: a review can hold thousands of files.
                    if !ui.is_rect_visible(rect) {
                        continue;
                    }
                    let n_find = findings.iter().filter(|x| x["path"].as_str() == Some(path.as_str())).count();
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
                    // right side first (findings + stats): the name and folder take the room left.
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
                    let mut job = egui::text::LayoutJob::simple_singleline(name, egui::FontId::proportional(13.0), fg);
                    job.wrap = egui::text::TextWrapping::truncate_at_width((rx - x - 8.0).max(20.0));
                    let g = ui.painter().layout_job(job);
                    let gw = g.size().x;
                    ui.painter().galley(egui::pos2(x, rect.center().y - g.size().y / 2.0), g, fg);
                    // The folder on one line after the name, cut with "…" (it used to wrap under it).
                    if !dir.is_empty() && x + gw + 8.0 < rx - 30.0 {
                        let mut dj = egui::text::LayoutJob::simple_singleline(dir, egui::FontId::proportional(11.5), p.fg3);
                        dj.wrap = egui::text::TextWrapping::truncate_at_width(rx - x - gw - 16.0);
                        let dg = ui.painter().layout_job(dj);
                        ui.painter().galley(egui::pos2(x + gw + 8.0, rect.center().y - dg.size().y / 2.0), dg, p.fg3);
                    }
                    let resp = resp.on_hover_text(match f["orig"].as_str() { Some(o) => format!("{o} → {path}"), None => path.clone() });
                    if resp.clicked() {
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
                for (k, x) in sorted.iter().enumerate() {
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
                    let r = ui.interact(resp.response.rect, egui::Id::NULL.with(("rv-find", k, path, line)), egui::Sense::click());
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
                    // The hover band goes under the text: painted after it, it greyed the text out.
                    let band = ui.painter().add(egui::Shape::Noop);
                    let resp = egui::Frame::new().inner_margin(egui::Margin::symmetric(6, 4)).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.label(c["subject"].as_str().unwrap_or(""));
                        ui.label(RichText::new(format!("{} · {} · {}", short(sha), c["author"].as_str().unwrap_or(""), rel_date(c["time"].as_i64().unwrap_or(0)))).size(11.5).color(p.fg3));
                    });
                    let r = ui.interact(resp.response.rect, egui::Id::NULL.with(("rv-commit", sha)), egui::Sense::click());
                    if r.hovered() {
                        ui.painter().set(band, egui::epaint::RectShape::filled(resp.response.rect, 5.0, p.bg3.gamma_multiply(0.6)));
                    }
                    if r.on_hover_text(crate::i18n::t("Xem commit trong đồ thị")).clicked() {
                        jump = Some(sha.to_string());
                    }
                }
            }
        });
        });
    }
    // Diff of the selected file
    let sel_path = rv.sel.clone();
    if side != Some(false) {
        egui::CentralPanel::default().frame(egui::Frame::new().fill(p.bg).inner_margin(egui::Margin { left: 8, right: 8, top: 6, bottom: 4 })).show(ui, |ui| {
        if let Some(path) = &sel_path {
            let idx = files.iter().position(|f| f["path"].as_str() == Some(path.as_str()));
            let wide = ui.available_width() >= 460.0;
            row30(ui, |ui| {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    if code_btn(ui, p, wide).clicked() {
                        actions.push(Action::OpenInCode(PathBuf::from(&repo.path).join(path.replace('/', "\\"))));
                    }
                    let next = idx.and_then(|i| files.get(i + 1));
                    if ui.add_enabled(next.is_some(), |ui: &mut egui::Ui| kit::btn(ui, p, "chevron-right", "")).on_hover_text(crate::i18n::t("File sau (↓)")).clicked() {
                        if let Some(f) = next {
                            open_file = Some((f["path"].as_str().unwrap_or("").to_string(), f["orig"].as_str().map(str::to_string), None));
                        }
                    }
                    let prev = idx.and_then(|i| i.checked_sub(1)).and_then(|i| files.get(i));
                    if ui.add_enabled(prev.is_some(), |ui: &mut egui::Ui| kit::btn(ui, p, "chevron-left", "")).on_hover_text(crate::i18n::t("File trước (↑)")).clicked() {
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
                    // The path in the room the buttons left: a long one is cut, whole on hover.
                    ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                        let shown = path_tail(ui, path, ui.available_width() - 4.0, true);
                        let r = ui.label(RichText::new(&shown).family(crate::theme::semibold()));
                        if shown != *path {
                            r.on_hover_text(path.as_str());
                        }
                    });
                });
            });
            ui.add_space(4.0);
            diff_ui(ui, p, repo);
        } else {
            ui.centered_and_justified(|ui| ui.label(RichText::new(crate::i18n::t("Không có gì để review.")).color(p.fg3)));
        }
        });
    }
    // The finding's line is scrolled to once its diff is on screen, not while it is loading.
    if repo.diff_req.is_none() && repo.diff.is_some() {
        if let Some(rv) = repo.review.as_mut() {
            rv.focus_line = None;
        }
    }
    if let Some((path, orig, line)) = open_file {
        let spec: Vec<String> = d["spec"].as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect()).unwrap_or_default();
        if let Some(rv) = repo.review.as_mut() {
            rv.sel = Some(path.clone());
            rv.reveal = true;
            rv.focus_line = line;
            if line.is_some() {
                rv.tab = 1;
            }
        }
        repo.show_diff(ctx, DiffSel::Range { spec, path, orig });
        if ui.input(|i| i.pointer.any_click()) {
            show_side(ctx, "review", true);
        }
    }
    if let Some(sha) = jump {
        repo.review = None;
        repo.select(ctx, &sha);
        repo.reveal(ctx, &sha);
    }
}

/// "3 commits · 16 files · +17 −1 · …" as one piece: separate labels broke between the numbers
/// at the end of a row.
fn stats_label(ui: &mut egui::Ui, p: &Palette, head: &str, add: u64, del: u64, tail: &str) {
    let mut job = egui::text::LayoutJob::default();
    for (text, color) in [(format!("{head} · "), p.fg2), (format!("+{add} "), kit::ok_text(p)), (format!("−{del}"), kit::bad_text(p)), (format!(" {tail}"), p.fg2)] {
        job.append(&text, 0.0, egui::TextFormat::simple(egui::FontId::proportional(13.0), color));
    }
    let w = ui.fonts_mut(|f| f.layout_job(job.clone()).size().x);
    wrap_for(ui, w);
    ui.add(egui::Label::new(job).extend());
}

/// A revision picker for the comparison: the refs, plus a box to type a SHA / ref. Returns true
/// when the value changed.
fn rev_picker(ui: &mut egui::Ui, id: &str, value: &mut String, edit: &mut String, names: &[String], wt: Option<&str>, width: f32) -> bool {
    let before = value.clone();
    let shown = if value.is_empty() { wt.unwrap_or("").to_string() } else if is_oid(value) { short(value).to_string() } else { value.clone() };
    egui::ComboBox::from_id_salt(id).width(width).height(360.0).truncate().selected_text(shown).show_ui(ui, |ui| {
        let r = ui.add(egui::TextEdit::singleline(edit).align(egui::Align2::LEFT_CENTER).hint_text(crate::i18n::t("SHA, branch, tag, HEAD~2…")).desired_width(220.0));
        if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) && rev_ok(edit) {
            *value = edit.trim().to_string();
            ui.close();
        }
        ui.separator();
        if let Some(w) = wt {
            ui.selectable_value(value, String::new(), w);
        }
        // What is typed also filters the list.
        let typed = edit.trim().to_string();
        for n in names.iter().filter(|n| typed == before || name_match(n, &typed)) {
            ui.selectable_value(value, n.clone(), n);
        }
    });
    *value != before
}

/// The comparison view: A and B pickers, direct (`a b`) or since they parted (`a...b`), the files
/// that differ (or the commits on each side) on the left and the picked file's diff on the right.
fn compare_ui(ui: &mut egui::Ui, p: &Palette, repo: &mut Repo, ctx: &egui::Context, actions: &mut Vec<Action>) {
    let mut names = repo.ref_names();
    names.insert(0, "HEAD".into());
    let head_name = repo.head_name();
    let repo_path = repo.path.clone();
    let prompt_open = repo.prompt.is_some();
    let wt = crate::i18n::tf(format!("Working tree ({head_name} + chưa commit)"));
    let (mut rerun, mut close) = (false, false);
    let mut open_file: Option<(String, Option<String>)> = None;
    let mut jump: Option<String> = None;
    let mut view: Option<(ViewKind, String)> = None;
    {
        let c = repo.compare.as_mut().unwrap();
        flush(ui, p, egui::Frame::new().fill(p.panel).inner_margin(egui::Margin::symmetric(10, 8)), true, |ui| {
            let room = bar_right(ui, |ui| {
                if kit::btn(ui, p, "x", crate::i18n::t("Đóng")).on_hover_text("Esc").clicked() || (ctx.memory(|m| m.focused().is_none()) && !prompt_open && !egui::Popup::is_any_open(ctx) && !modal_open(ctx) && ui.input(|i| i.key_pressed(egui::Key::Escape))) {
                    close = true;
                }
            });
            let cw = ((room.width() - 230.0) / 2.0).clamp(100.0, 200.0);
            bar_left(ui, room, |ui| {
                icons::show(ui, "compare", 16.0, p.accent);
                ui.label(RichText::new(crate::i18n::t("So sánh")).family(crate::theme::bold()).size(14.0));
                rerun |= rev_picker(ui, "cmp-a", &mut c.a, &mut c.edit_a, &names, None, cw);
                ui.label(RichText::new(if c.three_dot { "…" } else { "→" }).color(p.fg2));
                rerun |= rev_picker(ui, "cmp-b", &mut c.b, &mut c.edit_b, &names, Some(&wt), cw);
                if ui.add_enabled(!c.b.is_empty(), |ui: &mut egui::Ui| kit::btn(ui, p, "swap", "")).on_hover_text(crate::i18n::t("Đổi chiều so sánh")).on_disabled_hover_text(crate::i18n::t("Working tree chỉ có thể là bên được so sánh, không phải bản gốc")).clicked() {
                    std::mem::swap(&mut c.a, &mut c.b);
                    rerun = true;
                }
                let was = c.three_dot;
                kit::seg(ui, p, &mut c.three_dot, &[(false, crate::i18n::t("Trực tiếp")), (true, crate::i18n::t("Từ điểm chung"))]);
                if c.three_dot != was {
                    rerun = true;
                }
                if kit::btn(ui, p, "refresh", "").on_hover_text(crate::i18n::t("Chạy lại")).clicked() {
                    rerun = true;
                }
                if let Some(files) = c.files.as_ref() {
                    let (add, del) = files.iter().fold((0, 0), |(a, d), f| {
                        let s = c.stats.get(&f.path).copied().unwrap_or_default();
                        (a + s.0, d + s.1)
                    });
                    stats_label(ui, p, &count_word(files.len(), "file"), add, del, "");
                }
            });
            let help = if c.three_dot { crate::i18n::t("Thay đổi của B kể từ lúc tách khỏi A (git diff A...B) — như một pull request.") } else { crate::i18n::t("Khác biệt trực tiếp giữa hai bản (git diff A B).") };
            ui.label(RichText::new(help).size(11.5).color(p.fg3));
        });
    }
    if close {
        repo.compare = None;
        repo.diff_sel = None;
        repo.diff = None;
        repo.diff_req = None;
        if let Some(s) = repo.selected.clone() {
            repo.select(ctx, &s);
        }
        return;
    }
    if rerun {
        repo.rerun_compare(ctx);
        return;
    }
    let c = repo.compare.as_mut().unwrap();
    if let Some(e) = c.error.clone() {
        kit::empty_state(ui, p, "compare", RichText::new(crate::i18n::t("Không so sánh được")).family(crate::theme::semibold()).size(15.0), &e, |_| {});
        return;
    }
    let Some(files) = c.files.clone() else {
        kit::loading(ui, p, crate::i18n::t("Đang so sánh…"));
        return;
    };
    let commits = c.commits.clone().unwrap_or_default();
    let idx = c.sel.as_deref().and_then(|s| files.iter().position(|f| f.path == s));
    // ↑ / ↓ move through the files.
    if c.tab == 0 && ctx.memory(|m| m.focused().is_none()) && !prompt_open && !modal_open(ctx) {
        let delta = ui.input_mut(|i| if i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowDown) { 1 } else if i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowUp) { -1 } else { 0 });
        if let Some(k) = (delta != 0).then(|| step_row(files.len(), idx, delta)).flatten() {
            open_file = Some((files[k].path.clone(), files[k].orig.clone()));
        }
    }
    let (a_label, b_label) = (if is_oid(&c.a) { short(&c.a).to_string() } else { c.a.clone() }, if c.b.is_empty() { "working tree".to_string() } else if is_oid(&c.b) { short(&c.b).to_string() } else { c.b.clone() });
    let side = list_or_diff(ui, p, "compare");
    if side != Some(true) {
        list_panel(ui, "cmp-list", 360.0, side.is_some()).frame(egui::Frame::new().fill(p.panel).stroke(Stroke::new(1.0, p.border)).inner_margin(egui::Margin::symmetric(6, 6))).show(ui, |ui| {
        let mut tab = c.tab;
        let (fl, cl) = (crate::i18n::tf(format!("File ({})", files.len())), crate::i18n::tf(format!("Commit ({})", commits.len())));
        kit::tabs(ui, p, &mut tab, &[(0u8, fl.as_str()), (1u8, cl.as_str())]);
        c.tab = tab;
        ui.add_space(4.0);
        egui::ScrollArea::vertical().id_salt("cmp-scroll").auto_shrink(false).show(ui, |ui| {
            if c.tab == 0 {
                if files.is_empty() {
                    ui.label(RichText::new(crate::i18n::tf(format!("Không có khác biệt giữa {a_label} và {b_label}."))).color(p.fg3));
                }
                ui.spacing_mut().item_spacing.y = 1.0;
                for f in &files {
                    let on = c.sel.as_deref() == Some(f.path.as_str());
                    let (rect, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 26.0), egui::Sense::click());
                    if on && std::mem::take(&mut c.reveal) {
                        ui.scroll_to_rect(rect, None);
                    }
                    if !ui.is_rect_visible(rect) {
                        continue;
                    }
                    let (h, _) = kit::anim(ui, &resp);
                    if on {
                        ui.painter().rect_filled(rect, 5.0, p.sel);
                    } else if h > 0.0 {
                        ui.painter().rect_filled(rect, 5.0, p.bg3.gamma_multiply(h));
                    }
                    let (bc, bt) = badge(&f.st);
                    let b = egui::Rect::from_center_size(Pos2::new(rect.left() + 12.0, rect.center().y), egui::vec2(16.0, 16.0));
                    ui.painter().rect_filled(b, 4.0, bc);
                    ui.painter().text(b.center(), egui::Align2::CENTER_CENTER, bt, egui::FontId::proportional(10.5), Color32::WHITE);
                    let (add, del, bin) = c.stats.get(&f.path).copied().unwrap_or_default();
                    let stat = if bin { "bin".to_string() } else { format!("+{add} −{del}") };
                    let sg = ui.painter().layout_no_wrap(stat, egui::FontId::proportional(11.5), p.fg3);
                    let rx = rect.right() - 6.0 - sg.size().x;
                    ui.painter().galley(Pos2::new(rx, rect.center().y - sg.size().y / 2.0), sg, p.fg3);
                    let (dir, name) = f.path.rsplit_once('/').map(|(d, n)| (d.to_string(), n.to_string())).unwrap_or((String::new(), f.path.clone()));
                    let x = rect.left() + 26.0;
                    let mut job = egui::text::LayoutJob::simple_singleline(name, egui::FontId::proportional(13.0), p.fg);
                    job.wrap = egui::text::TextWrapping::truncate_at_width((rx - x - 8.0).max(20.0));
                    let g = ui.painter().layout_job(job);
                    let gw = g.size().x;
                    ui.painter().galley(Pos2::new(x, rect.center().y - g.size().y / 2.0), g, p.fg);
                    if !dir.is_empty() && x + gw + 8.0 < rx - 30.0 {
                        let mut dj = egui::text::LayoutJob::simple_singleline(dir, egui::FontId::proportional(11.5), p.fg3);
                        dj.wrap = egui::text::TextWrapping::truncate_at_width(rx - x - gw - 16.0);
                        let dg = ui.painter().layout_job(dj);
                        ui.painter().galley(Pos2::new(x + gw + 8.0, rect.center().y - dg.size().y / 2.0), dg, p.fg3);
                    }
                    let resp = resp.on_hover_text(match &f.orig { Some(o) => format!("{o} → {}", f.path), None => f.path.clone() });
                    if resp.clicked() {
                        open_file = Some((f.path.clone(), f.orig.clone()));
                    }
                    resp.context_menu(|ui| {
                        if ui.button(crate::i18n::t("Mở trong Code")).clicked() {
                            actions.push(Action::OpenInCode(PathBuf::from(&repo_path).join(f.path.replace('/', "\\"))));
                            ui.close();
                        }
                        if ui.button(crate::i18n::t("Lịch sử file")).clicked() {
                            view = Some((ViewKind::History, f.path.clone()));
                            ui.close();
                        }
                        if ui.button("Blame").clicked() {
                            view = Some((ViewKind::Blame, f.path.clone()));
                            ui.close();
                        }
                        if ui.button(crate::i18n::t("Sao chép đường dẫn")).clicked() {
                            ui.ctx().copy_text(f.path.clone());
                            ui.close();
                        }
                    });
                }
            } else {
                if c.commits.is_none() {
                    ui.spinner();
                } else if commits.is_empty() {
                    ui.label(RichText::new(crate::i18n::t("Hai bên không có commit riêng nào (hoặc không có điểm chung).")).color(p.fg3));
                }
                for (left, title) in [(false, crate::i18n::tf(format!("Chỉ có ở {b_label}"))), (true, crate::i18n::tf(format!("Chỉ có ở {a_label}")))] {
                    let side: Vec<&CmpCommit> = commits.iter().filter(|x| x.left == left).collect();
                    if side.is_empty() {
                        continue;
                    }
                    ui.label(RichText::new(format!("{title} ({})", side.len())).family(crate::theme::semibold()).size(12.5).color(p.fg2));
                    for x in side {
                        // The hover band goes under the text: painted after it, it greyed the text out.
                        let band = ui.painter().add(egui::Shape::Noop);
                        let resp = egui::Frame::new().inner_margin(egui::Margin::symmetric(6, 4)).show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.add(egui::Label::new(x.subject.as_str()).truncate());
                            ui.label(RichText::new(format!("{} · {} · {}", short(&x.sha), x.author, rel_date(x.time))).size(11.5).color(p.fg3));
                        });
                        let r = ui.interact(resp.response.rect, egui::Id::NULL.with(("cmp-commit", &x.sha)), egui::Sense::click());
                        if r.hovered() {
                            ui.painter().set(band, egui::epaint::RectShape::filled(resp.response.rect, 5.0, p.bg3.gamma_multiply(0.6)));
                        }
                        if r.on_hover_text(crate::i18n::t("Xem commit trong đồ thị")).clicked() {
                            jump = Some(x.sha.clone());
                        }
                    }
                    ui.add_space(6.0);
                }
            }
        });
        });
    }
    let sel_path = c.sel.clone();
    if side != Some(false) {
        egui::CentralPanel::default().frame(egui::Frame::new().fill(p.bg).inner_margin(egui::Margin { left: 8, right: 8, top: 6, bottom: 4 })).show(ui, |ui| {
        let Some(path) = &sel_path else {
            ui.centered_and_justified(|ui| ui.label(RichText::new(crate::i18n::t("Chọn một file để xem diff")).color(p.fg3)));
            return;
        };
        let wide = ui.available_width() >= 460.0;
        row30(ui, |ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if code_btn(ui, p, wide).clicked() {
                    actions.push(Action::OpenInCode(PathBuf::from(&repo.path).join(path.replace('/', "\\"))));
                }
                let next = idx.and_then(|i| files.get(i + 1));
                if ui.add_enabled(next.is_some(), |ui: &mut egui::Ui| kit::btn(ui, p, "chevron-right", "")).on_hover_text(crate::i18n::t("File sau (↓)")).clicked() {
                    if let Some(f) = next {
                        open_file = Some((f.path.clone(), f.orig.clone()));
                    }
                }
                let prev = idx.and_then(|i| i.checked_sub(1)).and_then(|i| files.get(i));
                if ui.add_enabled(prev.is_some(), |ui: &mut egui::Ui| kit::btn(ui, p, "chevron-left", "")).on_hover_text(crate::i18n::t("File trước (↑)")).clicked() {
                    if let Some(f) = prev {
                        open_file = Some((f.path.clone(), f.orig.clone()));
                    }
                }
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    // Cut from the front: the file name stays.
                    let shown = path_tail(ui, path, ui.available_width() - 4.0, true);
                    let r = ui.label(RichText::new(&shown).family(crate::theme::semibold()));
                    if shown != *path {
                        r.on_hover_text(path.as_str());
                    }
                });
            });
        });
        ui.add_space(4.0);
        diff_ui(ui, p, repo);
        });
    }
    if let Some((k, path)) = view {
        repo.open_view(ctx, k, path);
        return;
    }
    if let Some((path, orig)) = open_file {
        repo.compare_file(ctx, path, orig);
        if let Some(c) = repo.compare.as_mut() {
            c.reveal = true;
        }
        if ui.input(|i| i.pointer.any_click()) {
            show_side(ctx, "compare", true);
        }
    }
    if let Some(sha) = jump {
        repo.compare = None;
        repo.select(ctx, &sha);
        repo.reveal(ctx, &sha);
    }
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
    fn no_newline_line_is_not_glued_to_the_next() {
        // "a\nlast" (no final newline) became "a\nlast\nnew".
        let l = [" a", "-last", "\\ No newline at end of file", "+last", "+new"];
        // Staging only "+new": the old last line gets its newline.
        let p = build_patch(&header(), &[part(1, 1, &l, Some(&[4]))], false).unwrap();
        assert_eq!(p, format!("{HEAD}@@ -1,2 +1,3 @@\n a\n-last\n\\ No newline at end of file\n+last\n+new\n"));
        // Staging nothing after it leaves it as it is.
        let p = build_patch(&header(), &[part(1, 1, &["-a", "-last", "\\ No newline at end of file", "+new"], Some(&[0]))], false).unwrap();
        assert_eq!(p, format!("{HEAD}@@ -1,2 +1,1 @@\n-a\n last\n\\ No newline at end of file\n"));
        // Discarding only "-last" would glue it to a line that stays: refused.
        assert!(build_patch(&header(), &[part(1, 1, &l, Some(&[1]))], true).is_none());
        // Only the newline was added: its twin goes with it.
        let p = build_patch(&header(), &[part(1, 1, &l[..4], Some(&[1]))], true).unwrap();
        assert_eq!(p, format!("{HEAD}@@ -1,2 +1,2 @@\n a\n-last\n\\ No newline at end of file\n+last\n"));
        let p = build_patch(&header(), &[part(1, 1, &l, Some(&[1, 4]))], true).unwrap();
        assert_eq!(p, format!("{HEAD}@@ -1,2 +1,3 @@\n a\n-last\n\\ No newline at end of file\n+last\n+new\n"));
        // Staging only its twin adds the newline, not the line a second time.
        let p = build_patch(&header(), &[part(1, 1, &l, Some(&[3]))], false).unwrap();
        assert_eq!(p, format!("{HEAD}@@ -1,2 +1,2 @@\n a\n-last\n\\ No newline at end of file\n+last\n"));
        // CRLF: the old last line gets the line end the file uses.
        let p = build_patch(&header(), &[part(1, 1, &[" a\r", "-last", "\\ No newline at end of file", "+last\r", "+new\r"], Some(&[4]))], false).unwrap();
        assert_eq!(p, format!("{HEAD}@@ -1,2 +1,3 @@\n a\r\n-last\n\\ No newline at end of file\n+last\r\n+new\r\n"));
        // Another last line in its place, kept: refused.
        assert!(build_patch(&header(), &[part(1, 1, &["-last", "\\ No newline at end of file", "+other"], Some(&[0]))], true).is_none());
    }

    #[test]
    fn clicks_mark_files() {
        let order = ["a", "b", "c", "d"];
        let (mut m, mut at) = (std::collections::BTreeSet::new(), None);
        let has = |m: &std::collections::BTreeSet<String>| m.iter().cloned().collect::<String>();
        mark_click(&mut m, &mut at, &order, "a", false, false);
        assert_eq!((has(&m).as_str(), at.as_deref()), ("", Some("a")));
        // The first Ctrl+click joins the file shown; again takes one out.
        mark_click(&mut m, &mut at, &order, "c", true, false);
        assert_eq!(has(&m), "ac");
        mark_click(&mut m, &mut at, &order, "a", true, false);
        assert_eq!(has(&m), "c");
        // Shift: from the last one clicked, either way, replacing or (with Ctrl) adding.
        mark_click(&mut m, &mut at, &order, "b", false, true);
        assert_eq!((has(&m).as_str(), at.as_deref()), ("ab", Some("a")));
        mark_click(&mut m, &mut at, &order, "d", true, true);
        assert_eq!(has(&m), "abcd");
        // A file or anchor no longer in the list.
        at = Some("gone".into());
        mark_click(&mut m, &mut at, &order, "d", false, true);
        assert_eq!(has(&m), "d");
        mark_click(&mut m, &mut at, &order, "zz", false, true);
        assert_eq!(has(&m), "");
        mark_click(&mut m, &mut at, &order, "b", false, false);
        assert_eq!((has(&m).as_str(), at.as_deref()), ("", Some("b")));
    }

    /// A stash is acted on only while its number still means the same stash; many files are
    /// staged and unstaged by exact name. Throwaway repository only.
    #[test]
    fn stash_numbers_and_many_files_in_a_temp_repo() {
        let dir = std::env::temp_dir().join(format!("devsuite-git-test-{}-{}", std::process::id(), line!()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.to_string_lossy().into_owned();
        let run = |a: &[&str], input: Option<&str>| devsuite_server::git::run_git(&path, &a.iter().map(|s| s.to_string()).collect::<Vec<_>>(), input).unwrap();
        let git = |a: &[&str]| run(a, None);
        if git(&["init", "-q", "-b", "main"]).code != 0 {
            let _ = std::fs::remove_dir_all(&dir);
            return; // No git on this machine.
        }
        git(&["config", "user.name", "t"]);
        git(&["config", "user.email", "t@t"]);
        std::fs::write(dir.join("a.txt"), "1").unwrap();
        git(&["add", "-A"]);
        git(&["commit", "-q", "-m", "one"]);
        std::fs::write(dir.join("a.txt"), "2").unwrap();
        git(&["stash", "push", "-q"]);
        let first = git(&["rev-parse", "stash@{0}"]).stdout.trim().to_string();
        assert!(stash_is(&path, "stash@{0}", &first));
        std::fs::write(dir.join("a.txt"), "3").unwrap();
        git(&["stash", "push", "-q"]);
        assert!(!stash_is(&path, "stash@{0}", &first), "the number moved");
        assert!(stash_is(&path, "stash@{1}", &first));
        assert!(!stash_is(&path, "stash@{9}", &first) && !stash_is(&path, "stash@{0}", ""));
        // "[x].t" is one file, not a pattern that takes "x.t" too.
        for f in ["[x].t", "x.t", "tệp.t"] {
            std::fs::write(dir.join(f), "n").unwrap();
        }
        let staged = || {
            let mut v: Vec<String> = git(&["diff", "--cached", "--name-only", "-z"]).stdout.split('\0').filter(|s| !s.is_empty()).map(str::to_string).collect();
            v.sort();
            v
        };
        let out = run(&many_args(true), Some("[x].t\0tệp.t"));
        assert_eq!(out.code, 0, "{}", out.stderr);
        assert_eq!(staged(), ["[x].t", "tệp.t"]);
        let out = run(&many_args(false), Some("[x].t"));
        assert_eq!(out.code, 0, "{}", out.stderr);
        assert_eq!(staged(), ["tệp.t"]);
        let _ = std::fs::remove_dir_all(&dir);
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
        assert!(args.contains(&"--grep=fix: \\[login\\]".to_string()));
        assert!(args.contains(&"--extended-regexp".to_string()) && args.contains(&"--regexp-ignore-case".to_string()) && args.contains(&"--all".to_string()));
        assert_eq!(args.last().unwrap(), "--max-count=100");
    }

    #[test]
    fn a_stopped_rewrite_never_skips_its_step() {
        let v = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let (pick, fold, amend) = (v(&["cherry-pick", "--allow-empty", "abc"]), v(&["cherry-pick", "-n", "abc"]), v(&["commit", "--amend", "-F", "-"]));
        // (picking, clean, started, moved)
        assert_eq!(resume_how(&amend, false, false, false, false), Resume::Retry, "a hook refused the amend");
        assert_eq!(resume_how(&pick, false, true, false, false), Resume::Retry, "the pick never started");
        assert_eq!(resume_how(&pick, true, false, true, false), Resume::Continue);
        assert_eq!(resume_how(&pick, true, true, true, false), Resume::Empty);
        assert_eq!(resume_how(&pick, false, true, true, true), Resume::Next, "continued by hand");
        assert_eq!(resume_how(&pick, false, true, false, true), Resume::Retry, "refused, then an unrelated commit");
        assert_eq!(resume_how(&fold, false, false, true, false), Resume::Next);
        assert_eq!(resume_how(&fold, false, true, false, false), Resume::Retry);
        assert_eq!(resume_how(&v(&["checkout", "-B", "main"]), false, true, false, false), Resume::Retry);
        assert!(resume_args(Resume::Retry).is_none() && resume_args(Resume::Next).is_none());
        assert_eq!(resume_args(Resume::Continue), Some(keep_message_args("CHERRY_PICK_HEAD")));
        assert_eq!(resume_args(Resume::Empty), Some(keep_message_args("CHERRY_PICK_HEAD")));
        let s = |a: &[&str]| -> Step { (String::new(), v(a), None) };
        let steps = [s(&["checkout", "--detach", "base"]), s(&["cherry-pick", "--allow-empty", "a"]), s(&["cherry-pick", "-n", "b"]), s(&["commit", "--amend"]), s(&["cherry-pick", "--allow-empty", "c"]), s(&["checkout", "-B", "main"])];
        assert_eq!(rewrite_expect(&steps), Some(("base".to_string(), 2)));
        assert_eq!(rewrite_expect(&steps[1..]), None);
    }

    #[test]
    fn remote_branch_checkout() {
        let v = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(split_remote("origin/feature/x", &v(&["origin"])), Some(("origin", "feature/x")));
        assert_eq!(split_remote("team/fork/main", &v(&["team", "team/fork"])), Some(("team/fork", "main")));
        assert_eq!(split_remote("up/main", &v(&["origin"])), Some(("up", "main")));
        assert_eq!(split_remote("origin2/main", &v(&["origin"])), Some(("origin2", "main")));
        assert_eq!(split_remote("main", &v(&["origin"])), None);
        assert_eq!(remote_checkout("origin/main", "main", &v(&["main"])), v(&["checkout", "main", "--"]));
        assert_eq!(remote_checkout("origin/new", "new", &v(&["main"])), v(&["checkout", "--track", "origin/new"]));
    }

    #[test]
    fn blame_before_follows_renames() {
        let h = json!({ "commits": [
            { "sha": "c3", "parents": ["c2"], "st": "R", "path": "new.rs", "orig": "old.rs" },
            { "sha": "c2", "parents": ["c1", "x"], "st": "M", "path": "old.rs", "orig": null },
            { "sha": "c1", "parents": ["c0"], "st": "A", "path": "old.rs", "orig": null },
        ] });
        assert_eq!(blame_before(&h, "c3"), Some(("c2".to_string(), "old.rs".to_string())));
        assert_eq!(blame_before(&h, "c2"), Some(("c1".to_string(), "old.rs".to_string())));
        assert_eq!(blame_before(&h, "c1"), None);
        assert_eq!(blame_before(&h, "zz"), None);
    }

    #[test]
    fn blame_age_weights_rank_by_time() {
        let w = age_weights(&[100, 300, 200, 300]);
        assert_eq!(w, vec![0.0, 1.0, 0.5, 1.0]);
        // One very old commit does not squash the others together.
        let w = age_weights(&[1, 1_000_000, 1_000_100, 1_000_200]);
        assert!((w[1] - 1.0 / 3.0).abs() < 1e-6 && (w[2] - 2.0 / 3.0).abs() < 1e-6);
        assert_eq!(age_weights(&[5, 5]), vec![1.0, 1.0]);
        assert!(age_weights(&[]).is_empty());
    }

    #[test]
    fn blame_blocks() {
        assert_eq!(block_offsets(&[0, 0, 0, 1, 0, 0, 2]), vec![0, 1, 2, 0, 0, 1, 0]);
        assert!(block_offsets(&[]).is_empty());
    }

    #[test]
    fn keyboard_steps() {
        assert_eq!(step_row(5, None, 1), Some(0));
        assert_eq!(step_row(5, Some(0), 1), Some(1));
        assert_eq!(step_row(5, Some(0), -1), None, "already at the top");
        assert_eq!(step_row(5, Some(4), 1), None);
        assert_eq!(step_row(5, Some(1), 10), Some(4), "page down stops at the end");
        assert_eq!(step_row(5, Some(3), -(i64::MAX / 4)), Some(0), "home");
        assert_eq!(step_row(0, None, 1), None);
        // Keeping the row in view.
        assert_eq!(scroll_for_row(100.0, 200.0, 150.0, 26.0), None);
        assert_eq!(scroll_for_row(100.0, 200.0, 52.0, 26.0), Some(52.0));
        assert_eq!(scroll_for_row(100.0, 200.0, 290.0, 26.0), Some(116.0));
        assert_eq!(scroll_for_row(0.0, 0.0, 0.0, 26.0), Some(26.0 - 0.0));
    }

    #[test]
    fn short_sha_never_cuts_a_character() {
        assert_eq!(short("0123456789abcdef"), "01234567");
        assert_eq!(short("abc"), "abc");
        assert_eq!(short("nhánh-mới-ở-đây"), "nhánh-mớ");
        assert_eq!(short(""), "");
    }

    #[test]
    fn ref_names_git_would_refuse() {
        for ok in ["feature/login", "v1.0.0", "fix-123", "Nhánh", "a.b", ""] {
            assert!(ref_name_error(ok).is_none(), "{ok}");
        }
        for bad in ["-d", "--force", "a b", "a~1", "a^", "a:b", "a?", "a*", "a[", "a\\b", "a..b", "a@{1}", "a//b", "@", "HEAD", "/a", "a/", "a.", "a.lock", ".a", "x/.y", "a\tb"] {
            assert!(ref_name_error(bad).is_some(), "{bad}");
        }
    }

    #[test]
    fn rewrite_starts_only_where_it_was_planned() {
        let o = "a".repeat(40);
        assert!(rewrite_check(&o, "main", "", "main", &o, false).is_ok());
        assert!(rewrite_check(&"b".repeat(40), "main", "", "main", &o, false).is_err(), "new commit meanwhile");
        assert!(rewrite_check(&o, "other", "", "main", &o, false).is_err(), "checked out elsewhere");
        assert!(rewrite_check(&o, "", "", "main", &o, false).is_err(), "detached");
        assert!(rewrite_check(&o, "main", " M src/a.rs\n", "main", &o, false).is_err(), "edited meanwhile");
        assert!(rewrite_check(&o, "main", "", "main", &o, true).is_err(), "merge half done");
    }

    #[test]
    fn closing_a_tab_keeps_the_same_repository_active() {
        // Tabs 0..3, active 2.
        assert_eq!(tab_after_close(2, 0, 3), 1, "a tab to the left closed");
        assert_eq!(tab_after_close(2, 3, 3), 2, "a tab to the right closed");
        assert_eq!(tab_after_close(2, 2, 3), 2, "the active one closed: the next takes its place");
        assert_eq!(tab_after_close(3, 3, 3), 2, "the last one closed: the one before");
        assert_eq!(tab_after_close(0, 0, 0), 0, "none left");
    }

    #[test]
    fn undoing_a_merge_or_pushed_commit_asks() {
        assert!(undo_warning(false, false).is_none());
        let m = undo_warning(false, true).unwrap();
        assert!(m.contains("merge commit") && !m.contains("upstream"));
        let both = undo_warning(true, true).unwrap();
        assert!(both.contains("merge commit") && both.contains("upstream"));
        assert!(undo_warning(true, false).unwrap().contains("upstream"));
    }

    #[test]
    fn compare_name_status_and_numstat() {
        let ns = "M\0src/a.rs\0R087\0old/b.rs\0new/b.rs\0A\0c d.txt\0D\0gone\0C100\0x\0y\0";
        let f = parse_name_status_z(ns);
        assert_eq!(f.len(), 5);
        assert_eq!((f[0].st.as_str(), f[0].path.as_str(), f[0].orig.as_deref()), ("M", "src/a.rs", None));
        assert_eq!((f[1].st.as_str(), f[1].path.as_str(), f[1].orig.as_deref()), ("R", "new/b.rs", Some("old/b.rs")));
        assert_eq!(f[2].path, "c d.txt");
        assert_eq!((f[4].st.as_str(), f[4].orig.as_deref()), ("C", Some("x")));
        assert!(parse_name_status_z("").is_empty());
        assert!(parse_name_status_z("M\0").is_empty(), "cut short");
        let n = parse_numstat_z("3\t1\tsrc/a.rs\0-\t-\timg.png\0005\t2\t\0old/b.rs\0new/b.rs\0");
        assert_eq!(n.get("src/a.rs"), Some(&(3, 1, false)));
        assert_eq!(n.get("img.png"), Some(&(0, 0, true)));
        assert_eq!(n.get("new/b.rs"), Some(&(5, 2, false)));
        assert_eq!(n.len(), 3);
    }

    #[test]
    fn compare_log_and_spec() {
        let a = "a".repeat(40);
        let b = "b".repeat(40);
        let out = format!("<{a}\x1fAn\x1f1700000000\x1ffix: x \x1f y\r\n>{b}\x1fBình\x1f1700000100\x1fthêm\nbad line\n");
        let c = parse_cmp_log(&out);
        assert_eq!(c.len(), 2);
        assert!(c[0].left && !c[1].left);
        assert_eq!((c[0].sha.as_str(), c[0].time, c[0].subject.as_str()), (a.as_str(), 1_700_000_000, "fix: x \x1f y"));
        assert_eq!(c[1].author, "Bình");
        assert!(parse_cmp_log("").is_empty());
        assert_eq!(cmp_spec("main", "dev", false), vec!["main", "dev"]);
        assert_eq!(cmp_spec("main", "dev", true), vec!["main...dev"]);
        assert_eq!(cmp_spec("main", "", false), vec!["main"]);
        assert_eq!(cmp_spec("main", "", true), vec!["--merge-base", "main"]);
        assert!(rev_ok("HEAD~2") && rev_ok("origin/main") && rev_ok(&a));
        assert!(!rev_ok("") && !rev_ok("--output=x") && !rev_ok("a b") && !rev_ok("  "));
    }

    #[test]
    fn diff_rows_of_different_heights() {
        // A 34 px header, two 18 px lines, an 8 px gap, a header.
        let tops = row_tops([34.0, 18.0, 18.0, 8.0, 34.0].into_iter());
        assert_eq!(tops, [0.0, 34.0, 52.0, 70.0, 78.0, 112.0]);
        assert_eq!(rows_between(&tops, 0.0, 200.0), 0..5);
        assert_eq!(rows_between(&tops, 33.0, 53.0), 0..3);
        // A row's top edge belongs to it, not to the row above.
        assert_eq!(rows_between(&tops, 34.0, 52.0), 1..2);
        assert_eq!(rows_between(&tops, 500.0, 600.0), 5..5);
        assert_eq!(rows_between(&row_tops(std::iter::empty()), 0.0, 100.0), 0..0);
    }

    #[test]
    fn changed_part_of_edited_lines() {
        assert_eq!(changed_span("let a = 1;", "let a = 25;"), Some((8..9, 8..10)));
        // Text put in: nothing marked on the old side.
        assert_eq!(changed_span("foo(a)", "foo(a, b)"), Some((5..5, 5..8)));
        // Ranges stay on character boundaries (ố and ồ share their first two bytes).
        assert_eq!(changed_span("tên số một", "tên sồ một"), Some((6..9, 6..9)));
        // Nothing in common but the indentation; the same line twice.
        assert_eq!(changed_span("        alpha", "        wxyz!"), None);
        assert_eq!(changed_span("same", "same"), None);
        // Repeated characters never make the start and the end overlap.
        assert_eq!(changed_span("aaa", "aaaa"), Some((3..3, 3..4)));
        let h = vec![json!({ "lines": [" k", "-let a = 1;", "-let b = 1;", "+let a = 2;", "+let b = 3;", "-gone here", " k", "+new"] })];
        let e = edited_spans(&h);
        assert_eq!(e.len(), 4);
        assert_eq!((e[&(0, 1)].clone(), e[&(0, 3)].clone(), e[&(0, 4)].clone()), (8..9, 8..9, 8..9));
        assert!(edited_spans(&[json!({})]).is_empty());
    }

    #[test]
    fn diff_rows_and_options() {
        let hunks = vec![
            json!({ "header": ["diff --git a/f b/f", "--- a/f", "+++ b/f"], "head": "@@ -3,3 +3,3 @@", "old": 3, "new": 3, "lines": [" a", "-b", "+B\tx", "\\ No newline at end of file"] }),
            json!({ "header": ["diff --git a/f b/f", "--- a/f", "+++ b/f"], "head": "@@ -20,1 +20,2 @@", "old": 20, "new": 20, "lines": [" k", "+l"] }),
        ];
        let (rows, longest) = diff_rows(&hunks);
        let line = |hunk, line, old, new| DiffRow::Line { hunk, line, old, new };
        assert_eq!(
            rows,
            vec![
                DiffRow::Head(0),
                line(0, 0, Some(3), Some(3)),
                line(0, 1, Some(4), None),
                line(0, 2, None, Some(4)),
                line(0, 3, None, None),
                DiffRow::Gap,
                DiffRow::Head(1),
                line(1, 0, Some(20), Some(20)),
                line(1, 1, None, Some(21)),
            ]
        );
        // The widest row: a hunk header with room for its buttons.
        assert_eq!(longest, "@@ -20,1 +20,2 @@".len() + 30);
        assert_eq!(diff_rows(&[]), (Vec::new(), 0));
        // A tab counts as 4 columns, a wide line as its characters.
        let (_, w) = diff_rows(&[json!({ "head": "", "lines": ["+\t\tẞ".to_string() + &"x".repeat(100)] })]);
        assert_eq!(w, 1 + 8 + 1 + 100 + 1);
        // The patch text: the file's header once, then each hunk.
        let t = diff_text(&hunks);
        assert_eq!(t.matches("diff --git").count(), 1);
        assert!(t.starts_with("diff --git a/f b/f\n--- a/f\n+++ b/f\n@@ -3,3 +3,3 @@\n a\n-b\n+B\tx\n"));
        assert!(t.ends_with("@@ -20,1 +20,2 @@\n k\n+l\n"));
        // Options: git's default context adds nothing; whitespace only when asked.
        assert!(diff_opt_args(3, false).is_empty());
        assert_eq!(diff_opt_args(10, true), ["--unified=10", "--ignore-all-space"]);
        assert_eq!(diff_opt_args(0, false), ["--unified=1000000"]);
        assert!(diff_sel_patches(&DiffSel::Staged { path: "a".into() }) && diff_sel_patches(&DiffSel::Unstaged { path: "a".into(), untracked: true }));
        assert!(!diff_sel_patches(&DiffSel::Commit { sha: "x".into(), base: None, path: "a".into() }));
        assert_eq!(diff_ctx_or_default(10), 10);
        assert_eq!(diff_ctx_or_default(7), 3);
        // A missing settings file keeps git's 3 lines (0 would be the whole file).
        assert_eq!(Saved::default().diff_context, 3);
        let s: Saved = serde_json::from_str("{}").unwrap();
        assert_eq!((s.diff_context, s.diff_ignore_ws), (3, false));
    }

    #[test]
    fn clone_folder_names() {
        assert_eq!(clone_name("https://github.com/owner/repo.git").as_deref(), Some("repo"));
        assert_eq!(clone_name("https://github.com/owner/repo/").as_deref(), Some("repo"));
        assert_eq!(clone_name("git@github.com:team/app.git").as_deref(), Some("app"));
        assert_eq!(clone_name("git@host:app").as_deref(), Some("app"));
        // A local path: its folder name, never a rooted "\repos\app".
        assert_eq!(clone_name("D:\\repos\\app").as_deref(), Some("app"));
        assert_eq!(clone_name("D:\\repos\\app.git\\").as_deref(), Some("app"));
        assert_eq!(clone_name("  https://x/dự-án.git ").as_deref(), Some("dự-án"));
        for bad in ["", "   ", "https://x/..", "https://x/.", "https://x/-upload", "C:", "https://x/.git", "https://x/a*b"] {
            assert_eq!(clone_name(bad), None, "{bad}");
        }
    }

    #[test]
    fn badges() {
        assert_eq!(badge("?").1, "U");
        assert_eq!(badge("R").1, "R");
        assert_eq!(badge("X").1, "M");
        assert_eq!(lane_color_on(0, false), lane_color(0));
        assert_ne!(lane_color_on(7, true), lane_color(7));
    }

    #[test]
    fn vietnamese_message_search_ignores_case() {
        // LC_ALL=C folds ASCII only: non-ASCII letters carry both cases themselves.
        assert_eq!(grep_pattern("Sửa lỗi"), "S(ử|Ử)a l(ỗ|Ỗ)i");
        assert_eq!(grep_pattern("đăng nhập"), "(đ|Đ)(ă|Ă)ng nh(ậ|Ậ)p");
        assert_eq!(grep_pattern("SỬA"), "S(ử|Ử)A");
        // Taken literally: regex characters are escaped; no-case characters stay as they are.
        assert_eq!(grep_pattern("a.b*(c)|[d]{2}^$\\?+"), "a\\.b\\*\\(c\\)\\|\\[d\\]\\{2\\}\\^\\$\\\\\\?\\+");
        assert_eq!(grep_pattern("→ 漢字 ✓"), "→ 漢字 ✓");
        assert_eq!(grep_pattern(""), "");
        // The same pattern for both spellings.
        assert_eq!(grep_pattern("sửa").to_lowercase(), grep_pattern("SỬA").to_lowercase());
        let re = |q: &str| grep_pattern(q);
        assert!(re("Đ").contains('đ') && re("đ").contains('Đ'));
    }

    #[test]
    fn single_files_and_risky_commands() {
        assert_eq!(unstage_file("b.t", Some("a.t"), false), ["restore", "--staged", "--", ":(literal)b.t", ":(literal)a.t"]);
        assert_eq!(unstage_file("b.t", None, true), ["reset", "-q", "--", ":(literal)b.t"]);
        let risk = |a: &[&str]| risky(&a.iter().map(|s| s.to_string()).collect::<Vec<_>>());
        for safe in [&["push"][..], &["push", "-u", "origin", "HEAD"], &["merge", "--no-edit", "x"], &["cherry-pick", "a"], &["stash", "push", "-u"]] {
            assert!(!risk(safe), "{safe:?}");
        }
        for bad in [&["push", "--force-with-lease"][..], &["push", "origin", "--delete", "x"], &["merge", "--abort"], &["stash", "drop", "stash@{0}"], &["restore", "--", "."], &["branch", "-D", "x"], &["rebase", "x"], &["add", "-A"], &[]] {
            assert!(risk(bad), "{bad:?}");
        }
    }

    #[test]
    fn changed_file_lists_share_the_room() {
        assert_eq!(list_shares(300.0, 100.0, 150.0), (100.0, 150.0));
        assert_eq!(list_shares(300.0, 100.0, 900.0), (100.0, 200.0));
        assert_eq!(list_shares(300.0, 900.0, 18.0), (282.0, 18.0));
        assert_eq!(list_shares(300.0, 900.0, 900.0), (150.0, 150.0));
        // Too low for both: two rows each, one when there is only one.
        assert_eq!(list_shares(20.0, 900.0, 27.0), (54.0, 27.0));
    }

    #[test]
    fn ref_filter_words() {
        assert!(name_match("feature/ORD-101-Thanh-Toán", "ord toán"));
        assert!(!name_match("feature/ORD-101", "ord 102"));
        assert!(name_match("main", ""));
    }

    #[test]
    fn renamed_file_patch_header() {
        let h = lines(&["diff --git a/old.rs b/new.rs", "index 1..2 100644", "--- a/old.rs", "+++ b/new.rs"]);
        assert_eq!(same_name_header(&h), ["diff --git a/new.rs b/new.rs", "index 1..2 100644", "--- a/new.rs", "+++ b/new.rs"]);
        let same = lines(&["diff --git a/b/f b/b/f", "--- a/b/f", "+++ b/b/f"]);
        assert_eq!(same_name_header(&same), same);
        let new = lines(&["diff --git a/f b/f", "new file mode 100644", "--- /dev/null", "+++ b/f"]);
        assert_eq!(same_name_header(&new), new);
        let spaces = lines(&["diff --git a/o b/a b", "--- a/o", "+++ b/a b\t"]);
        assert_eq!(same_name_header(&spaces), ["diff --git a/a b b/a b", "--- a/a b\t", "+++ b/a b\t"]);
    }

    #[test]
    fn picture_sides() {
        assert!(is_picture("a/Logo.PNG") && !is_picture("a/logo.svg") && !is_picture("png"));
        let rev = |s: &str| Some(PicSrc::Rev(s.into()));
        let work = Some(PicSrc::Work("n.png".into()));
        let range = |spec: &[&str]| DiffSel::Range { spec: spec.iter().map(|s| s.to_string()).collect(), path: "n.png".into(), orig: Some("o.png".into()) };
        assert_eq!(pic_sources(&DiffSel::Commit { sha: "s".into(), base: Some("b".into()), path: "n.png".into() }, Some("o.png")), [rev("b:o.png"), rev("s:n.png")]);
        assert_eq!(pic_sources(&DiffSel::Commit { sha: "s".into(), base: None, path: "n.png".into() }, None), [None, rev("s:n.png")]);
        assert_eq!(pic_sources(&DiffSel::Unstaged { path: "n.png".into(), untracked: false }, None), [rev(":n.png"), work.clone()]);
        assert_eq!(pic_sources(&DiffSel::Staged { path: "n.png".into() }, None), [rev("HEAD:n.png"), rev(":n.png")]);
        assert_eq!(pic_sources(&range(&["a"]), None), [rev("a:o.png"), work.clone()]);
        assert_eq!(pic_sources(&range(&["a", "b"]), None), [rev("a:o.png"), rev("b:n.png")]);
        assert_eq!(pic_sources(&range(&["a...b"]), None), [Some(PicSrc::Base("a".into(), "b".into(), "o.png".into())), rev("b:n.png")]);
        assert_eq!(pic_sources(&range(&["--merge-base", "a"]), None), [Some(PicSrc::Base("a".into(), "HEAD".into(), "o.png".into())), work]);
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

    #[test]
    fn query_operators() {
        assert_eq!(parse_query("  fix login "), Query { text: "fix login".into(), author: None, path: None });
        assert_eq!(parse_query("author:Hieu fix Path:src/git.rs"), Query { text: "fix".into(), author: Some("Hieu".into()), path: Some("src/git.rs".into()) });
        assert_eq!(parse_query("file:main.rs"), Query { text: String::new(), author: None, path: Some("main.rs".into()) });
        // An operator with nothing after it is plain text.
        assert_eq!(parse_query("author: x"), Query { text: "author: x".into(), author: None, path: None });
        assert_eq!(parse_query("sửa path:thư-mục"), Query { text: "sửa".into(), author: None, path: Some("thư-mục".into()) });
    }

    #[test]
    fn path_search_args() {
        let a = path_args("src\\git.rs", 10);
        assert_eq!(a, ["log", "--all", "--format=%H", "--max-count=10", "--", ":(icase)*src/git.rs*"]);
        // Glob characters are literal.
        assert_eq!(path_args("/a*b?[c]/", 5).last().unwrap(), ":(icase)*a\\*b\\?\\[c\\]*");
    }

    #[test]
    fn ahead_behind_lines() {
        let m = parse_ahead_behind("main\t0 0\nfeature/x\t3 1\r\norigin/main\t0 2\nbroken\n");
        assert_eq!(m.len(), 3);
        assert_eq!(m["feature/x"], (3, 1));
        assert_eq!(m["origin/main"], (0, 2));
        // Older git leaves the atom empty.
        assert!(parse_ahead_behind("main\t\n").is_empty());
        assert_eq!(ahead_behind_text("main", 0, 0), "Trùng với main");
        assert_eq!(ahead_behind_text("main", 2, 0), "Hơn main 2 commit");
        assert_eq!(ahead_behind_text("main", 0, 4), "Kém main 4 commit");
        assert_eq!(ahead_behind_text("main", 2, 4), "Hơn main 2 commit, kém 4 commit");
    }

    #[test]
    fn push_confirmation_says_where() {
        assert_eq!(push_confirm_text("main", Some("origin/main"), 3, "origin"), "Push 3 commit của main lên origin/main?");
        assert!(push_confirm_text("main", Some("origin/main"), 0, "origin").contains("không có commit mới"));
        assert!(push_confirm_text("feat", None, 0, "origin").starts_with("Push feat lên origin và đặt upstream"));
    }

    #[test]
    fn shortcut_keys() {
        use egui::Key as K;
        assert_eq!(shortcut_of(true, false, false, K::F), Some(Shortcut::Search));
        assert_eq!(shortcut_of(true, true, false, K::F), Some(Shortcut::Fetch));
        assert_eq!(shortcut_of(true, true, false, K::P), Some(Shortcut::Push));
        assert_eq!(shortcut_of(true, false, false, K::B), Some(Shortcut::NewBranch));
        // Without Ctrl, or with Alt (the app's own Ctrl+Alt+P / L), nothing.
        assert_eq!(shortcut_of(false, false, false, K::F), None);
        assert_eq!(shortcut_of(true, false, true, K::P), None);
        assert_eq!(shortcut_of(true, false, false, K::P), None);
        // The app's Ctrl+Shift+N stays the app's.
        assert_eq!(shortcut_of(true, true, false, K::N), None);
        // While typing only Ctrl+F still works.
        assert!(shortcut_while_typing(Shortcut::Search));
        for s in [Shortcut::Fetch, Shortcut::Pull, Shortcut::Push, Shortcut::Stash, Shortcut::NewBranch, Shortcut::NewTag, Shortcut::Changes] {
            assert!(!shortcut_while_typing(s), "{s:?}");
        }
        // Every shortcut is listed on the card.
        let keys: Vec<&str> = shortcut_help().iter().map(|x| x.0).collect();
        for k in ["Ctrl+F", "Ctrl+Shift+F", "Ctrl+Shift+L", "Ctrl+Shift+P", "Ctrl+Shift+S", "Ctrl+B", "Ctrl+Shift+T", "Ctrl+Shift+U"] {
            assert!(keys.contains(&k), "{k}");
        }
    }

    #[test]
    fn merge_parent_picker_args() {
        let sha = "a".repeat(40);
        assert_eq!(mainline_args("revert", 2, &sha), ["revert", "--no-edit", "-m", "2", sha.as_str()]);
        assert_eq!(mainline_args("cherry-pick", 1, &sha), ["cherry-pick", "-m", "1", sha.as_str()]);
        assert_eq!(mainline_args("revert", 0, &sha)[3], "1", "never -m 0");
        assert_eq!(parent_label(1, &sha, &["main".into()], "fix x"), "1. aaaaaaaa  [main]  fix x");
        assert_eq!(parent_label(2, &sha, &[], ""), "2. aaaaaaaa");
    }

    fn pc(sha: char, parents: &[char], msg: &str) -> PlanCommit {
        PlanCommit { sha: sha.to_string().repeat(40), parents: parents.iter().map(|c| c.to_string().repeat(40)).collect(), author: "t".into(), time: 0, msg: msg.into() }
    }

    fn items(v: &[(&PlanCommit, PlanAct)]) -> Vec<PlanItem> {
        v.iter().map(|(c, a)| PlanItem { c: (*c).clone(), act: *a, msg: c.msg.clone() }).collect()
    }

    #[test]
    fn plan_log_and_base() {
        let a = "a".repeat(40);
        let b = "b".repeat(40);
        let out = format!("{b}\x1f{a}\x1fAn\x1f1700000100\x1ftwo\r\n\r\nbody\n\x1e\n{a}\x1f\x1fAn\x1f1700000000\x1fone\n\x1e\n");
        let c = parse_plan_log(&out);
        assert_eq!(c.len(), 2);
        assert_eq!((c[0].subject(), c[0].msg.as_str(), c[0].parents.len()), ("two", "two\n\nbody", 1));
        assert!(c[1].parents.is_empty());
        // The root commit becomes the base; the rest oldest first.
        let (base, list) = plan_from_log(vec![pc('c', &['b'], "3"), pc('b', &['a'], "2"), pc('a', &[], "1")]).unwrap();
        assert_eq!(base, "a".repeat(40));
        assert_eq!(list.iter().map(|x| x.msg.as_str()).collect::<Vec<_>>(), ["2", "3"]);
        let (base, list) = plan_from_log(vec![pc('c', &['b'], "3")]).unwrap();
        assert_eq!((base.as_str(), list.len()), ("b".repeat(40).as_str(), 1));
        assert!(plan_from_log(vec![]).is_err());
        assert!(plan_from_log(vec![pc('a', &[], "root")]).is_err());
        assert!(plan_from_log(vec![pc('m', &['a', 'b'], "merge")]).is_err());
        // At most PLAN_MAX: the newest ones.
        let many: Vec<PlanCommit> = (0..40).map(|i| PlanCommit { sha: format!("{i:040}"), parents: vec![format!("{:040}", i + 1)], author: String::new(), time: 0, msg: i.to_string() }).collect();
        let (base, list) = plan_from_log(many).unwrap();
        assert_eq!(list.len(), PLAN_MAX);
        assert_eq!(base, format!("{:040}", PLAN_MAX));
        assert_eq!(list.last().unwrap().msg, "0");
    }

    #[test]
    fn plan_to_git_steps() {
        let (one, two, three) = (pc('1', &['0'], "one"), pc('2', &['1'], "two"), pc('3', &['2'], "three"));
        let order: Vec<String> = [&one, &two, &three].iter().map(|c| c.sha.clone()).collect();
        let args = |s: &[Step]| s.iter().map(|x| x.1.join(" ")).collect::<Vec<_>>();
        // Nothing changed: nothing to run.
        assert!(plan_steps("main", "base", &items(&[(&one, PlanAct::Pick), (&two, PlanAct::Pick), (&three, PlanAct::Pick)]), &order).is_err());
        // Reordered.
        let s = plan_steps("main", "base", &items(&[(&two, PlanAct::Pick), (&one, PlanAct::Pick), (&three, PlanAct::Pick)]), &order).unwrap();
        let cp = |c: &PlanCommit| format!("cherry-pick --allow-empty {}", c.sha);
        assert_eq!(args(&s), vec!["checkout --detach base".to_string(), cp(&two), cp(&one), cp(&three), "checkout -B main".to_string()]);
        // Squash, fixup, drop and reword.
        let mut it = items(&[(&one, PlanAct::Reword), (&two, PlanAct::Squash), (&three, PlanAct::Drop)]);
        it[0].msg = "  one, better \n".into();
        let s = plan_steps("main", "base", &it, &order).unwrap();
        assert_eq!(s.len(), 6);
        assert_eq!(s[2].1.join(" "), "commit --amend --allow-empty -F -");
        assert_eq!(s[2].2.as_deref(), Some("one, better"));
        assert_eq!(s[3].1.join(" "), format!("cherry-pick -n {}", two.sha));
        assert_eq!(s[4].2.as_deref(), Some("one, better\n\ntwo"));
        assert_eq!(s.last().unwrap().1.join(" "), "checkout -B main");
        let s = plan_steps("main", "base", &items(&[(&one, PlanAct::Pick), (&two, PlanAct::Fixup), (&three, PlanAct::Pick)]), &order).unwrap();
        assert_eq!(s[3].1.join(" "), "commit --amend --allow-empty --no-edit");
        assert!(s[3].2.is_none());
        // Squash with nothing kept above it, everything dropped, an empty new message.
        assert!(plan_steps("main", "base", &items(&[(&one, PlanAct::Drop), (&two, PlanAct::Squash), (&three, PlanAct::Pick)]), &order).is_err());
        assert!(plan_steps("main", "base", &items(&[(&one, PlanAct::Drop), (&two, PlanAct::Drop), (&three, PlanAct::Drop)]), &order).is_err());
        let mut it = items(&[(&one, PlanAct::Reword), (&two, PlanAct::Pick), (&three, PlanAct::Pick)]);
        it[0].msg = " \n".into();
        assert!(plan_steps("main", "base", &it, &order).is_err());
        // A reword that keeps the same text is no change.
        assert!(plan_steps("main", "base", &items(&[(&one, PlanAct::Reword), (&two, PlanAct::Pick), (&three, PlanAct::Pick)]), &order).is_err());
        let sum = plan_summary(&items(&[(&one, PlanAct::Pick), (&two, PlanAct::Drop)]));
        assert_eq!(sum, format!("pick    11111111  one\ndrop    22222222  two"));
    }

    #[test]
    fn conventional_commits() {
        assert_eq!(parse_cc("feat(api)!: add x"), Some(CcHeader { ty: "feat".into(), scope: "api".into(), breaking: true, desc: "add x".into() }));
        assert_eq!(parse_cc("fix: y").map(|h| (h.ty, h.scope, h.breaking)), Some(("fix".into(), String::new(), false)));
        assert_eq!(parse_cc("Fix the thing"), None);
        assert_eq!(parse_cc("see: http://x"), Some(CcHeader { ty: "see".into(), scope: String::new(), breaking: false, desc: "http://x".into() }));
        assert_eq!(parse_cc("a b: c"), None);
        assert_eq!(parse_cc("feat(a b): c"), None);
        assert_eq!(cc_apply("add login", "feat", "", false), "feat: add login");
        assert_eq!(cc_apply("feat: add login", "fix", "auth", true), "fix(auth)!: add login");
        assert_eq!(cc_apply("fix(auth)!: add login", "fix", " ", false), "fix: add login");
        assert_eq!(cc_apply("", "docs", "", false), "docs: ");
        assert!(cc_hints("feat: add x", "").is_empty());
        assert_eq!(cc_hints("add x", "").len(), 1);
        assert!(cc_hints("", "").is_empty());
        assert_eq!(cc_hints("feat: add x.", "").len(), 1);
        assert_eq!(cc_hints("feat!: drop y", "").len(), 1);
        assert!(cc_hints("feat!: drop y", "BREAKING CHANGE: y is gone").is_empty());
        assert_eq!(cc_hints("wip: ", "").len(), 2, "unknown type and no description");
        assert_eq!(longest_line("ab\nabcdé\n"), 5);
        assert_eq!(longest_line(""), 0);
    }

    #[test]
    fn templates_split() {
        assert_eq!(split_template("feat: \n\nWhy:\n"), ("feat:".to_string(), "Why:".to_string()));
        assert_eq!(split_template("# comment\nSummary\n# more\n\nBody\nline 2\n"), ("Summary".to_string(), "Body\nline 2".to_string()));
        assert_eq!(split_template(""), (String::new(), String::new()));
        // A saved template round-trips through compose_message.
        let t = compose_message("fix(x): y", "Refs: #1");
        let (s, d) = split_template(&t);
        assert_eq!(compose_message(&s, &d), t);
    }

    #[test]
    fn gitignore_quick_add() {
        assert_eq!(ignore_candidates("build/out/app.log"), ["/build/out/app.log", "*.log", "/build/out/", "/build/"]);
        assert_eq!(ignore_candidates("notes.txt"), ["/notes.txt", "*.txt"]);
        assert_eq!(ignore_candidates(".env"), ["/.env"], "a dot file has no extension to ignore");
        assert_eq!(ignore_candidates("tmp/"), ["/tmp/"]);
        assert_eq!(ignore_candidates("out/build.d/"), ["/out/build.d/", "/out/"], "a folder gets no *.ext");
        assert_eq!(ignore_candidates("a\\b\\c.rs"), ["/a/b/c.rs", "*.rs", "/a/b/", "/a/"]);
        assert!(ignore_candidates("").is_empty());
        assert_eq!(append_ignore("", "/x"), Some("/x\n".into()));
        assert_eq!(append_ignore("a\nb", "*.log"), Some("a\nb\n*.log\n".into()));
        assert_eq!(append_ignore("a\r\n", "/x"), Some("a\r\n/x\r\n".into()));
        assert_eq!(append_ignore("a\n  /x  \n", "/x"), None);
    }

    #[test]
    fn gitignore_keeps_encoding() {
        // UTF-8 with a BOM and CRLF: both stay; an existing line is found past the BOM.
        let bom = b"\xEF\xBB\xBF/x\r\nb\r\n";
        assert_eq!(append_ignore_bytes(bom, "*.log").unwrap().unwrap(), b"\xEF\xBB\xBF/x\r\nb\r\n*.log\r\n");
        assert_eq!(append_ignore_bytes(bom, "/x"), Ok(None));
        assert_eq!(append_ignore_bytes(b"", "/x").unwrap().unwrap(), b"/x\n");
        // UTF-16 LE / BE (as Windows PowerShell 5 writes it).
        let le: Vec<u8> = [0xFF, 0xFE].into_iter().chain("a\r\n".encode_utf16().flat_map(u16::to_le_bytes)).collect();
        let want: Vec<u8> = [0xFF, 0xFE].into_iter().chain("a\r\n/x\r\n".encode_utf16().flat_map(u16::to_le_bytes)).collect();
        assert_eq!(append_ignore_bytes(&le, "/x").unwrap().unwrap(), want);
        let be: Vec<u8> = [0xFE, 0xFF].into_iter().chain("a\n".encode_utf16().flat_map(u16::to_be_bytes)).collect();
        let want: Vec<u8> = [0xFE, 0xFF].into_iter().chain("a\n/é\n".encode_utf16().flat_map(u16::to_be_bytes)).collect();
        assert_eq!(append_ignore_bytes(&be, "/é").unwrap().unwrap(), want);
        assert_eq!(append_ignore_bytes(&[0xFF, 0xFE, b'a'], "/x"), Err(()), "odd UTF-16 is not rewritten");
        // An ANSI file: its bytes stay as they are; only an ASCII pattern can be added.
        let ansi = b"caf\xE9/\n";
        assert_eq!(append_ignore_bytes(ansi, "*.log").unwrap().unwrap(), b"caf\xE9/\n*.log\n");
        assert_eq!(append_ignore_bytes(ansi, "/é"), Err(()));
        assert_eq!(decode_ignore(ansi).map(|(t, _)| t.lines().count()), Some(1));
    }

    #[test]
    fn columns_and_path_tails() {
        assert_eq!(text_cols("\tab"), 6);
        assert_eq!(text_cols("ẞé"), 2);
        assert_eq!(text_cols(""), 0);
        // One unit per char: the front goes first, a part at a time, the file name stays.
        let m = |t: &str| t.chars().count() as f32;
        let p = "crates/native/src/git.rs";
        assert_eq!(path_tail_with(p, 30.0, m), p);
        assert_eq!(path_tail_with(p, 20.0, m), "…/native/src/git.rs");
        assert_eq!(path_tail_with(p, 12.0, m), "…/src/git.rs");
        assert_eq!(path_tail_with(p, 8.0, m), "…/git.rs");
        assert_eq!(path_tail_with(p, 5.0, m), "git.…");
        assert_eq!(path_tail_with("verylongname.rs", 5.0, m), "very…");
        assert_eq!(path_tail_with("thư-mục/tệp-dài.txt", 13.0, m), "…/tệp-dài.txt");
        // An untracked folder ("dir/") keeps its last name.
        assert_eq!(path_tail_with("a/b/", 3.0, m), "b");
    }

    #[test]
    fn only_edits_of_tracked_files_are_dropped() {
        let f = |st: &str| json!({ "path": "n", "st": st });
        assert!(can_drop(&f("M")) && can_drop(&f("D")) && can_drop(&f("T")));
        // `git add -N`: the index is empty, restoring would empty the file.
        assert!(!can_drop(&f("A")) && !can_drop(&f("R")) && !can_drop(&f("C")));
        assert!(!can_drop(&json!({ "path": "n", "st": "?", "untracked": true })));
        assert!(!can_drop(&json!({ "path": "n", "st": "U", "conflict": true })));
    }

    #[test]
    fn stashing_some_files() {
        assert_eq!(stash_files_args(" "), vec!["--literal-pathspecs", "stash", "push", "-u", "--pathspec-from-file=-", "--pathspec-file-nul"]);
        assert_eq!(stash_files_args("a b ")[4..6], ["-m".to_string(), "a b".to_string()]);
        let staged = [json!({ "path": "new", "orig": "old", "st": "R" }), json!({ "path": "gone", "st": "D" }), json!({ "path": "m", "st": "M" })];
        let stop = |n: &str| stash_would_stop(&staged, &[n.to_string()].into());
        assert!(stop("new") && stop("old") && stop("gone"));
        assert!(!stop("m") && !stop("other"));
    }

    #[test]
    fn versions_a_file_can_go_back_to() {
        assert_eq!(restore_sources("M", "f", None, "s", Some("p")), [Some(("s", "f")), Some(("p", "f"))]);
        assert_eq!(restore_sources("R", "new", Some("old"), "s", Some("p")), [Some(("s", "new")), Some(("p", "old"))]);
        assert_eq!(restore_sources("A", "f", None, "s", Some("p")), [Some(("s", "f")), None]);
        assert_eq!(restore_sources("D", "f", None, "s", Some("p")), [None, Some(("p", "f"))]);
        // The first commit has nothing before it.
        assert_eq!(restore_sources("A", "f", None, "s", None), [Some(("s", "f")), None]);
        assert!(risky(&["restore".into(), "--source=s".into()]), "asked with a red button");
    }

    #[test]
    fn a_merge_message_loses_only_gits_list() {
        assert_eq!(without_conflicts("Merge branch 'side'\n\n# Conflicts:\n#\tf\n#\tg\n").as_deref(), Some("Merge branch 'side'\n"));
        assert_eq!(without_conflicts("Merge x\n\n#1 kept\n\n# Conflicts:\n#\tf\n").as_deref(), Some("Merge x\n\n#1 kept\n"));
        // Another comment character.
        assert_eq!(without_conflicts("M\n\n; Conflicts:\n;\tf\n").as_deref(), Some("M\n"));
        // No list, the user's own words after it, or nothing else.
        assert_eq!(without_conflicts("Merge x\n"), None);
        assert_eq!(without_conflicts("M\n# Conflicts:\n"), None);
        assert_eq!(without_conflicts("M\n# Conflicts:\n#\tf\nmore\n"), None);
        assert_eq!(without_conflicts("# Conflicts:\n#\tf\n"), None);
    }

    #[test]
    fn picks_still_to_do() {
        assert_eq!(picks_left("pick a5951fe #71 x\npick 4ab8eca y\n"), 2);
        assert_eq!(picks_left("pick a6d2f18 #73 x\n\n# a comment\n"), 1);
        assert_eq!(picks_left(""), 0);
    }

    #[test]
    fn head_positions() {
        let sha = "a".repeat(40);
        let out = format!("{sha}\x1fHEAD@{{1700000000}}\x1freset: moving to HEAD~1\x1ffix: x\nnot a line\n{sha}\x1fHEAD@{{5}}\x1f\x1f\n");
        let l = parse_reflog(&out);
        assert_eq!(l.len(), 2);
        assert_eq!(l[0], HeadMove { sha: sha.clone(), time: 1_700_000_000, what: "reset: moving to HEAD~1".into(), subject: "fix: x".into() });
        assert_eq!((l[1].time, l[1].what.as_str()), (5, ""));
    }

    #[test]
    fn a_diff_row_names_its_line_in_the_file() {
        let hunks = [json!({ "head": "@@ -4,4 +4,3 @@", "old": 4, "new": 4, "lines": [" a", "-b", "-c", "+B", " d"] }), json!({ "head": "@@ -9 +8,0 @@", "old": 9, "new": 8, "lines": ["-z"] })];
        let rows = diff_rows(&hunks).0;
        // Rows: 0 the header, 1-5 the lines, 6 the gap, 7 the header, 8 the line.
        assert_eq!((1..=5).map(|k| code_line(&rows, k)).collect::<Vec<_>>(), vec![4, 5, 5, 5, 6]);
        assert_eq!(code_line(&rows, 8), 1);
        // A conflict's diff: a line gone from either side is not in the file.
        let rows = diff_rows(&[json!({ "head": "@@@ -1,2 -1,2 +1,3 @@@", "old": 1, "new": 1, "lines": ["  a", "- b", " -c", "++d", " +e"] })]).0;
        let new: Vec<Option<u64>> = rows.iter().filter_map(|r| if let DiffRow::Line { new, .. } = r { Some(*new) } else { None }).collect();
        assert_eq!(new, vec![Some(1), None, None, Some(2), Some(3)]);
    }

    #[test]
    fn commit_message_drafts() {
        let mut d = std::collections::BTreeMap::new();
        assert!(store_draft(&mut d, "R", "fix", ""));
        assert!(!store_draft(&mut d, "R", "fix", ""), "same text: nothing to write");
        assert_eq!(d["R"], Draft { summary: "fix".into(), description: String::new() });
        assert!(store_draft(&mut d, "R", "fix", "body"));
        // An emptied message is no draft.
        assert!(store_draft(&mut d, "R", "  ", "\n"));
        assert!(d.is_empty());
        assert!(!store_draft(&mut d, "R", "", ""));
        // A cap, and the repository just written keeps its draft.
        for i in 0..DRAFT_MAX + 5 {
            store_draft(&mut d, &format!("r{i}"), "x", "");
        }
        assert_eq!(d.len(), DRAFT_MAX);
        assert!(d.contains_key(&format!("r{}", DRAFT_MAX + 4)));
        // Saved and read back; an old file without drafts still reads.
        let s: Saved = serde_json::from_str("{\"drafts\":{\"D:\\\\r\":{\"summary\":\"s\"}}}").unwrap();
        assert_eq!(s.drafts["D:\\r"], Draft { summary: "s".into(), description: String::new() });
        assert!(serde_json::from_str::<Saved>("{}").unwrap().drafts.is_empty());
    }

    #[test]
    fn saved_active_tab_follows_its_repository() {
        let saved: Vec<String> = ["a", "b", "c"].iter().map(|s| s.to_string()).collect();
        assert_eq!(kept_active(&saved, 2, &["a", "b", "c"]), 2);
        assert_eq!(kept_active(&saved, 2, &["a", "c"]), 1, "b is gone: c is still the active one");
        assert_eq!(kept_active(&saved, 1, &["a", "c"]), 0, "the active one is gone");
        assert_eq!(kept_active(&saved, 9, &["a"]), 0);
        assert_eq!(kept_active(&saved, 0, &[]), 0);
        // Go to HEAD.
        assert_eq!(shortcut_of(true, true, false, egui::Key::H), Some(Shortcut::Head));
        assert!(!shortcut_while_typing(Shortcut::Head));
        assert!(shortcut_help().iter().any(|x| x.0 == "Ctrl+Shift+H"));
    }

    #[test]
    fn saved_list_fields_default() {
        let s: Saved = serde_json::from_str("{\"templates\":[\"x\"]}").unwrap();
        assert!(s.open.is_empty() && s.active == 0 && s.recent.is_empty());
        assert_eq!(s.templates, ["x"]);
    }

    #[test]
    fn submodules_and_gitlinks() {
        let gm = "\u{feff}[submodule \"libs/a\"]\n\tpath = libs/a\n\turl = https://example.invalid/a.git\n; note\n[submodule \"b\"]\n  path=vendor\\b\n  url = ../b.git\n  branch = main\n[core]\n  bare = false\n[submodule \"nopath\"]\n url = x\n";
        let s = parse_gitmodules(gm);
        assert_eq!(s.len(), 2);
        assert_eq!((s[0].name.as_str(), s[0].path.as_str(), s[0].url.as_str(), s[0].branch.as_deref()), ("libs/a", "libs/a", "https://example.invalid/a.git", None));
        assert_eq!((s[1].path.as_str(), s[1].branch.as_deref()), ("vendor/b", Some("main")));
        // Paths that would leave the repository (or reach a network share) are dropped.
        let evil = "[submodule \"a\"]\npath = //attacker/share/x\n[submodule \"b\"]\npath = \\\\attacker\\share\n[submodule \"c\"]\npath = ../outside\n[submodule \"d\"]\npath = C:/Windows\n[submodule \"e\"]\npath = libs/../../x\n[submodule \"f\"]\npath = /abs\n[submodule \"g\"]\npath = ok/sub/\n";
        let s = parse_gitmodules(evil);
        assert_eq!(s.iter().map(|x| x.path.as_str()).collect::<Vec<_>>(), ["ok/sub/"]);
        for bad in ["", "..", "a/..", "a//b", "c:x", "a:stream", "/x", "\\x", "a\\b"] {
            assert!(!safe_rel_path(bad), "{bad}");
        }
        for ok in ["a", "libs/a", "a.b/c", "..a/b", "a/"] {
            assert!(safe_rel_path(ok), "{ok}");
        }
        let sha = "c".repeat(40);
        let links = parse_gitlinks(&format!("160000 {sha} 0\tlibs/a\0100644 {} 0\tREADME.md\0", "d".repeat(40)));
        assert_eq!(links.len(), 1);
        assert_eq!(links["libs/a"], sha);
        assert_eq!(parse_head_file("ref: refs/heads/feat/x\n"), (Some("feat/x".into()), String::new()));
        assert_eq!(parse_head_file(&format!("{sha}\n")), (None, sha.clone()));
        assert!(same_dir(std::path::Path::new("D:\\Repo\\x\\"), "d:/repo/X"));
        assert!(!same_dir(std::path::Path::new("D:\\Repo\\x"), "D:/Repo/y"));
        assert_eq!(lexical(std::path::Path::new("C:/r/.git/worktrees/wt/../..")), PathBuf::from("C:/r/.git"));
        assert_eq!(lexical(std::path::Path::new("a/./b/../c")), PathBuf::from("a/c"));
    }

    #[test]
    fn worktrees_from_the_git_dir() {
        let root = std::env::temp_dir().join(format!("devsuite-git-test-{}-{}", std::process::id(), line!()));
        let _ = std::fs::remove_dir_all(&root);
        let (main, wt) = (root.join("main"), root.join("wt"));
        let g = main.join(".git");
        std::fs::create_dir_all(g.join("worktrees").join("wt")).unwrap();
        std::fs::create_dir_all(g.join("worktrees").join("gone")).unwrap();
        std::fs::create_dir_all(&wt).unwrap();
        std::fs::write(g.join("HEAD"), "ref: refs/heads/main\n").unwrap();
        let wg = g.join("worktrees").join("wt");
        std::fs::write(wg.join("gitdir"), format!("{}\n", wt.join(".git").to_string_lossy().replace('\\', "/"))).unwrap();
        std::fs::write(wg.join("HEAD"), format!("{}\n", "e".repeat(40))).unwrap();
        std::fs::write(wg.join("commondir"), "../..\n").unwrap();
        std::fs::write(wg.join("locked"), "").unwrap();
        let gone = g.join("worktrees").join("gone");
        std::fs::write(gone.join("gitdir"), format!("{}\n", root.join("missing").join(".git").to_string_lossy())).unwrap();
        std::fs::write(gone.join("HEAD"), "ref: refs/heads/old\n").unwrap();
        let check = |list: Vec<Worktree>| {
            assert_eq!(list.len(), 3);
            assert!(list[0].main && list[0].branch.as_deref() == Some("main") && same_dir(&list[0].path, &main.to_string_lossy()));
            let w = list.iter().find(|w| same_dir(&w.path, &wt.to_string_lossy())).unwrap();
            assert!(w.locked && !w.missing && w.branch.is_none() && w.sha == "e".repeat(40));
            let gone = list.iter().find(|w| w.branch.as_deref() == Some("old")).unwrap();
            assert!(gone.missing);
        };
        // From the main checkout, and from inside the linked worktree (its own git dir).
        check(list_worktrees(&g));
        check(list_worktrees(&wg));
        // A repository with no linked worktrees: just the main one.
        std::fs::remove_dir_all(g.join("worktrees")).unwrap();
        assert_eq!(list_worktrees(&g).len(), 1);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// Real git: a rewrite stopped by a lock, a file in the way or a conflict goes on with every
    /// commit in it, the same way `stop_steps` and `resume_rewrite` do.
    #[test]
    fn a_stopped_rewrite_goes_on_in_a_temp_repo() {
        let root = std::env::temp_dir().join(format!("devsuite-git-test-{}-{}", std::process::id(), line!()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let run = |a: &[String], input: Option<&str>| devsuite_server::git::run_git(&root.to_string_lossy(), a, input).unwrap();
        let git = |a: &[&str]| run(&a.iter().map(|s| s.to_string()).collect::<Vec<_>>(), None);
        if git(&["init", "-q", "-b", "main"]).code != 0 {
            let _ = std::fs::remove_dir_all(&root);
            return; // No git on this machine.
        }
        for (k, v) in [("user.name", "t"), ("user.email", "t@t"), ("commit.gpgsign", "false"), ("core.autocrlf", "false")] {
            git(&["config", k, v]);
        }
        let write = |file: &str, text: &str| std::fs::write(root.join(file), text).unwrap();
        for (file, text, msg) in [("base", "0\n", "base"), ("one", "1\n", "one"), ("two", "2\n", "two"), ("base", "3\n", "three"), ("base", "4\n", "four")] {
            write(file, text);
            git(&["add", "-A"]);
            git(&["commit", "-q", "-m", msg]);
        }
        let tip = git(&["rev-parse", "HEAD"]).stdout.trim().to_string();
        let log = git(&["log", PLAN_LOG_FORMAT, "HEAD", "--"]);
        let (base, commits) = plan_from_log(parse_plan_log(&log.stdout)).unwrap();
        let order: Vec<String> = commits.iter().map(|c| c.sha.clone()).collect();
        let items = |acts: [(usize, PlanAct); 4]| -> Vec<PlanItem> { acts.iter().map(|(i, act)| PlanItem { c: commits[*i].clone(), act: *act, msg: commits[*i].msg.clone() }).collect() };
        // Runs a plan; `before` spoils a step, `after` clears the way once it has stopped.
        let play = |plan: &[PlanItem], before: &dyn Fn(usize), after: &dyn Fn()| -> (Vec<Resume>, usize, String) {
            git(&["checkout", "-q", "-f", "-B", "main", &tip]);
            let steps = plan_steps("main", &base, plan, &order).unwrap();
            let want = rewrite_expect(&steps).unwrap().1;
            let (mut k, mut swap, mut how) = (0, None, Vec::new());
            while k < steps.len() {
                if how.is_empty() {
                    before(k);
                }
                let args = &steps[k].1;
                if args.contains(&"-B".to_string()) {
                    assert_eq!(git(&["rev-list", "--count", &format!("{base}..HEAD")]).stdout.trim(), want.to_string());
                }
                let (a, input) = match swap.take() {
                    Some(a) => (a, None),
                    None => (args.clone(), steps[k].2.clone()),
                };
                if run(&a, input.as_deref()).code == 0 {
                    k += 1;
                    continue;
                }
                assert!(how.len() < 5, "stopped again and again at {args:?}");
                let head = git(&["rev-parse", "HEAD"]).stdout;
                let in_pick = || std::fs::read_to_string(root.join(".git/CHERRY_PICK_HEAD")).is_ok_and(|h| Some(h.trim()) == args.last().map(String::as_str));
                let started = in_pick() || !git(&["ls-files", "-u"]).stdout.trim().is_empty();
                after();
                let picking = in_pick();
                let clean = git(&["status", "--porcelain", "--untracked-files=no"]).stdout.trim().is_empty();
                let moved = git(&["rev-parse", "HEAD"]).stdout != head;
                let r = resume_how(args, picking, clean, started, moved);
                how.push(r);
                swap = resume_args(r);
                if r == Resume::Next {
                    k += 1;
                }
            }
            (how, want, git(&["log", "--reverse", "--format=%s", "main"]).stdout.replace('\n', " ").trim().to_string())
        };
        use PlanAct::{Drop, Fixup, Pick, Squash};
        // The amend of a squash cannot take the index lock: run again, "two" is not lost.
        let lock = root.join(".git/index.lock");
        let r = play(&items([(0, Pick), (1, Squash), (2, Pick), (3, Pick)]), &|k| if k == 3 { std::fs::write(&lock, "").unwrap() }, &|| std::fs::remove_file(&lock).unwrap());
        assert_eq!(r, (vec![Resume::Retry], 3, "base one three four".to_string()));
        assert!(root.join("two").exists());
        assert!(git(&["log", "--format=%B", "-1", "main~2"]).stdout.contains("two"));
        // An untracked file in the way of a pick: it runs again, "two" is not dropped.
        let r = play(&items([(0, Pick), (1, Pick), (3, Drop), (2, Pick)]), &|k| if k == 2 { write("two", "mine") }, &|| std::fs::remove_file(root.join("two")).unwrap());
        assert_eq!(r, (vec![Resume::Retry], 3, "base one two three".to_string()));
        // Swapped edits of one line: both picks conflict and are resolved.
        let resolve = |text: &'static str| {
            let (write, git) = (&write, &git);
            move || {
                write("base", text);
                git(&["add", "base"]);
            }
        };
        let r = play(&items([(0, Pick), (1, Pick), (3, Pick), (2, Drop)]), &|_| {}, &resolve("4\n"));
        assert_eq!(r, (vec![Resume::Continue], 3, "base one two four".to_string()));
        // Resolved to what was there already: kept as an empty commit.
        let r = play(&items([(0, Pick), (1, Pick), (3, Pick), (2, Drop)]), &|_| {}, &resolve("0\n"));
        assert_eq!(r, (vec![Resume::Empty], 3, "base one two four".to_string()));
        // A fixup's conflict leaves no CHERRY_PICK_HEAD: once resolved the amend takes it.
        let r = play(&items([(0, Pick), (3, Fixup), (1, Pick), (2, Drop)]), &|_| {}, &resolve("4\n"));
        assert_eq!(r, (vec![Resume::Next], 2, "base one two".to_string()));
        assert_eq!(std::fs::read_to_string(root.join("base")).unwrap(), "4\n");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn messages_that_continue_would_cut() {
        let orig = "Two\n\n# Why\nbecause\n#123 ref\n";
        assert!(message_at_risk(orig, orig));
        assert!(message_at_risk("Two\n\n# Why\nbecause\n#123 ref\n\n# Conflicts:\n#\tf\n", orig));
        assert!(message_at_risk("#77 fix\n\n# Conflicts:\n#\tf\n", "#77 fix\n\n"));
        assert!(!message_at_risk("Two\n\n# Conflicts:\n#\tf\n", "Two\n"), "nothing to lose");
        assert!(!message_at_risk("#77 fix\n\n(cherry picked from commit abc)\n", "#77 fix\n"), "-x");
        assert!(!message_at_risk("#77 fixed\n", "#77 fix\n"), "another message");
    }

    #[test]
    fn enter_counts_once() {
        let key = |key, pressed, repeat| egui::Event::Key { key, physical_key: None, pressed, repeat, modifiers: egui::Modifiers::NONE };
        assert!(enter_pressed(&[key(egui::Key::A, true, false), key(egui::Key::Enter, true, false)]));
        assert!(!enter_pressed(&[key(egui::Key::Enter, true, true)]), "held down");
        assert!(!enter_pressed(&[key(egui::Key::Enter, false, false)]), "let go");
        assert!(!enter_pressed(&[]));
    }

    /// Going on after a conflict keeps the lines starting with "#" and the author, by real git on
    /// a throwaway repository: a pick resolved, a pick resolved to nothing, and a rebase.
    #[test]
    fn continuing_keeps_the_whole_message_in_a_temp_repo() {
        let root = std::env::temp_dir().join(format!("devsuite-git-test-{}-{}", std::process::id(), line!()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let run = |a: &[String], input: Option<&str>| devsuite_server::git::run_git(&root.to_string_lossy(), a, input).unwrap();
        let v = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let git = |a: &[&str]| run(&v(a), None);
        if git(&["init", "-q", "-b", "main"]).code != 0 {
            let _ = std::fs::remove_dir_all(&root);
            return; // No git on this machine.
        }
        for (k, val) in [("user.name", "t"), ("user.email", "t@t"), ("commit.gpgsign", "false"), ("core.autocrlf", "false")] {
            git(&["config", k, val]);
        }
        let msg = "Two\n\n# Why\nbecause\n#123 ref";
        let put = |text: &str| {
            std::fs::write(root.join("f"), text).unwrap();
            git(&["add", "-A"]);
        };
        put("0\n");
        git(&["commit", "-q", "-m", "base"]);
        git(&["checkout", "-q", "-b", "side"]);
        put("1\n");
        assert_eq!(run(&v(&["commit", "-q", "--author=A <a@a>", "--cleanup=whitespace", "-F", "-"]), Some(msg)).code, 0);
        git(&["checkout", "-q", "main"]);
        put("2\n");
        git(&["commit", "-q", "-m", "other"]);
        let merge_msg = || std::fs::read_to_string(root.join(".git/MERGE_MSG")).unwrap();
        let last = || git(&["log", "-1", "--format=%an|%B"]).stdout.trim().to_string();
        for (text, how) in [("3\n", Resume::Continue), ("2\n", Resume::Empty)] {
            git(&["checkout", "-q", "--detach", "main"]);
            assert_ne!(git(&["cherry-pick", "--allow-empty", "side"]).code, 0);
            assert!(message_at_risk(&merge_msg(), msg), "{}", merge_msg());
            put(text);
            let out = run(&resume_args(how).unwrap(), None);
            assert_eq!(out.code, 0, "{}", out.stderr);
            assert_eq!(last(), format!("A|{msg}"));
            assert!(!root.join(".git/CHERRY_PICK_HEAD").exists());
            assert_eq!(git(&["rev-list", "--count", "main..HEAD"]).stdout.trim(), "1");
        }
        git(&["checkout", "-q", "side"]);
        assert_ne!(git(&["rebase", "main"]).code, 0);
        assert!(root.join(".git/rebase-merge/stopped-sha").exists() && !root.join(".git/rebase-merge/amend").exists());
        assert!(message_at_risk(&merge_msg(), msg), "{}", merge_msg());
        put("3\n");
        assert_eq!(run(&keep_message_args("REBASE_HEAD"), None).code, 0);
        assert_eq!(git(&["-c", "core.editor=true", "rebase", "--continue"]).code, 0);
        assert_eq!(last(), format!("A|{msg}"));
        assert_eq!(git(&["symbolic-ref", "--short", "HEAD"]).stdout.trim(), "side");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A plan carried out by real git on a throwaway repository with a throwaway "remote":
    /// reorder, reword, squash and drop, then the branch keeps its upstream.
    #[test]
    fn plan_runs_in_a_temp_repo() {
        let root = std::env::temp_dir().join(format!("devsuite-git-test-{}-{}", std::process::id(), line!()));
        let _ = std::fs::remove_dir_all(&root);
        let (remote, work) = (root.join("remote"), root.join("work"));
        std::fs::create_dir_all(&remote).unwrap();
        std::fs::create_dir_all(&work).unwrap();
        let run = |dir: &std::path::Path, a: &[&str], input: Option<&str>| {
            let args: Vec<String> = a.iter().map(|s| s.to_string()).collect();
            devsuite_server::git::run_git(&dir.to_string_lossy(), &args, input).unwrap()
        };
        if run(&remote, &["init", "-q", "--bare"], None).code != 0 {
            let _ = std::fs::remove_dir_all(&root);
            return; // No git on this machine.
        }
        let git = |a: &[&str]| run(&work, a, None);
        git(&["init", "-q", "-b", "main"]);
        git(&["config", "user.name", "t"]);
        git(&["config", "user.email", "t@t"]);
        let commit = |file: &str, msg: &str| {
            std::fs::write(work.join(file), file).unwrap();
            git(&["add", "-A"]);
            git(&["commit", "-q", "-m", msg]);
        };
        commit("base", "base");
        git(&["remote", "add", "origin", &remote.to_string_lossy()]);
        assert_eq!(git(&["push", "-q", "-u", "origin", "main"]).code, 0);
        for f in ["one", "two", "three", "four"] {
            commit(f, f);
        }
        let log = git(&["log", PLAN_LOG_FORMAT, "--max-count=31", "HEAD", "--not", "--remotes", "--"]);
        let (base, commits) = plan_from_log(parse_plan_log(&log.stdout)).unwrap();
        assert_eq!(commits.iter().map(|c| c.subject()).collect::<Vec<_>>(), ["one", "two", "three", "four"]);
        let order: Vec<String> = commits.iter().map(|c| c.sha.clone()).collect();
        let mut it: Vec<PlanItem> = commits.into_iter().map(|c| PlanItem { msg: c.msg.clone(), c, act: PlanAct::Pick }).collect();
        // four first, one reworded, two squashed into it, three dropped.
        it.rotate_right(1);
        it[1].act = PlanAct::Reword;
        it[1].msg = "one, reworded".into();
        it[2].act = PlanAct::Squash;
        it[3].act = PlanAct::Drop;
        for (_, args, input) in plan_steps("main", &base, &it, &order).unwrap() {
            let a: Vec<&str> = args.iter().map(String::as_str).collect();
            let out = run(&work, &a, input.as_deref());
            assert_eq!(out.code, 0, "{args:?}: {}", out.stderr);
        }
        let out = git(&["log", "--format=%s|%b", "-3"]);
        let lines: Vec<&str> = out.stdout.lines().filter(|l| !l.is_empty()).collect();
        assert_eq!(lines, ["one, reworded|two", "four|", "base|"]);
        assert!(!work.join("three").exists() && work.join("two").exists());
        let st = git(&["status", "-sb"]);
        assert!(st.stdout.starts_with("## main...origin/main [ahead 2]"), "{}", st.stdout);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The `path:` search and the ahead / behind read, run by real git on a throwaway repository.
    #[test]
    fn path_search_and_ahead_behind_in_a_temp_repo() {
        let root = std::env::temp_dir().join(format!("devsuite-git-test-{}-{}", std::process::id(), line!()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("Src")).unwrap();
        let dir = root.to_string_lossy().into_owned();
        let git = |a: &[&str]| {
            let args: Vec<String> = a.iter().map(|s| s.to_string()).collect();
            devsuite_server::git::run_git(&dir, &args, None).unwrap()
        };
        if git(&["init", "-q", "-b", "main"]).code != 0 {
            let _ = std::fs::remove_dir_all(&root);
            return; // No git on this machine.
        }
        let commit = |msg: &str| git(&["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-q", "-m", msg]);
        std::fs::write(root.join("Src").join("Main.rs"), "a").unwrap();
        git(&["add", "-A"]);
        commit("one");
        std::fs::write(root.join("readme.md"), "b").unwrap();
        git(&["add", "-A"]);
        commit("two");
        git(&["branch", "side", "HEAD~1"]);
        let a: Vec<String> = path_args("src/main", 100);
        let out = devsuite_server::git::run_git(&dir, &a, None).unwrap();
        assert_eq!(parse_shas(&out.stdout).len(), 1, "{}", out.stderr);
        let ab = git(&["for-each-ref", "--format=%(refname:short)%09%(ahead-behind:HEAD)", "refs/heads"]);
        if ab.code == 0 {
            let m = parse_ahead_behind(&ab.stdout);
            assert_eq!(m.get("side"), Some(&(0, 1)));
            assert_eq!(m.get("main"), Some(&(0, 0)));
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn head_state_blocks_what_git_would_refuse() {
        let normal = HeadState { unborn: false, detached: false, upstream: true, remote: true };
        for op in [HeadOp::Push, HeadOp::Pull, HeadOp::Stash, HeadOp::NewRef, HeadOp::Amend, HeadOp::Compare] {
            assert_eq!(head_blocker(op, normal), None, "{op:?}");
        }
        let unborn = HeadState { unborn: true, upstream: false, remote: true, ..normal };
        for op in [HeadOp::Push, HeadOp::Stash, HeadOp::NewRef, HeadOp::Amend, HeadOp::Compare] {
            assert!(head_blocker(op, unborn).is_some(), "{op:?}");
        }
        // Pull says what it misses: the upstream.
        assert_eq!(head_blocker(HeadOp::Pull, unborn), head_blocker(HeadOp::Pull, HeadState { upstream: false, ..normal }));
        let detached = HeadState { detached: true, upstream: false, ..normal };
        assert!(head_blocker(HeadOp::Push, detached).is_some() && head_blocker(HeadOp::Pull, detached).is_some());
        // A detached HEAD can still stash, tag, branch, amend and compare.
        for op in [HeadOp::Stash, HeadOp::NewRef, HeadOp::Amend, HeadOp::Compare] {
            assert_eq!(head_blocker(op, detached), None, "{op:?}");
        }
        let no_remote = HeadState { remote: false, upstream: false, ..normal };
        assert!(head_blocker(HeadOp::Push, no_remote).is_some());
        assert!(head_blocker(HeadOp::Pull, no_remote).is_some());
        assert_eq!(head_blocker(HeadOp::Stash, no_remote), None);
    }

    #[test]
    fn leaving_a_detached_head_and_remotes() {
        assert_eq!(orphan_warning(0, "0123456789abcdef"), None);
        let w = orphan_warning(2, "0123456789abcdef").unwrap();
        assert!(w.contains("01234567") && !w.contains("012345678"), "{w}");
        assert_eq!(unstage_args("a b.txt", false), ["restore", "--staged", "--", "a b.txt"]);
        assert_eq!(unstage_args("-x", true), ["reset", "-q", "--", "-x"]);
        let v = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(pick_remote(&v(&["upstream", "origin"])), "origin");
        assert_eq!(pick_remote(&v(&["upstream", "fork"])), "upstream");
        assert_eq!(pick_remote(&[]), "origin");
    }

    /// A new repository (unstage without HEAD) and a detached HEAD with a commit of its own (the
    /// orphan count), run by real git on a throwaway repository.
    #[test]
    fn unborn_and_detached_in_a_temp_repo() {
        let root = std::env::temp_dir().join(format!("devsuite-git-test-{}-{}", std::process::id(), line!()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let dir = root.to_string_lossy().into_owned();
        let run = |a: &[String]| devsuite_server::git::run_git(&dir, a, None).unwrap();
        let git = |a: &[&str]| run(&a.iter().map(|s| s.to_string()).collect::<Vec<_>>());
        if git(&["init", "-q", "-b", "main"]).code != 0 {
            let _ = std::fs::remove_dir_all(&root);
            return; // No git on this machine.
        }
        std::fs::write(root.join("a.txt"), "a").unwrap();
        git(&["add", "-A"]);
        assert!(git(&["status", "--porcelain=v2", "--branch"]).stdout.contains("# branch.oid (initial)"));
        // `restore --staged` cannot run before the first commit; the unborn form can.
        assert_ne!(run(&unstage_args("a.txt", false)).code, 0);
        assert_eq!(run(&unstage_args("a.txt", true)).code, 0);
        assert!(git(&["status", "--porcelain"]).stdout.starts_with("??"));
        git(&["add", "-A"]);
        let commit = |msg: &str| git(&["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-q", "-m", msg]);
        assert_eq!(commit("one").code, 0);
        assert_eq!(run(&unstage_args("a.txt", false)).code, 0);
        git(&["checkout", "-q", "--detach"]);
        let count = || git(&ORPHAN_ARGS).stdout.trim().parse::<usize>().unwrap();
        assert_eq!(count(), 0);
        std::fs::write(root.join("b.txt"), "b").unwrap();
        git(&["add", "-A"]);
        commit("two");
        assert_eq!(count(), 1);
        git(&["branch", "keep"]);
        assert_eq!(count(), 0);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn oids_columns_and_close_questions() {
        assert!(is_oid(&"a".repeat(40)) && is_oid(&"0F".repeat(32)));
        assert!(!is_oid(&"a".repeat(39)) && !is_oid(&"g".repeat(40)) && !is_oid("WIP") && !is_oid(""));
        // A SHA-256 repository's ids are read too.
        let sha = "b".repeat(64);
        assert_eq!(parse_shas(&format!("{sha}\r\n{}\nnot-a-sha\n", "c".repeat(40))).len(), 2);
        assert_eq!(parse_cmp_log(&format!(">{sha}\x1ft\x1f5\x1fs\n"))[0].sha, sha);
        // Columns drop author first, then date, then SHA; the description keeps 160 px.
        assert_eq!(graph_cols(1000.0, 50.0), 3);
        assert_eq!(graph_cols(586.0, 50.0), 3);
        assert_eq!(graph_cols(585.0, 50.0), 2);
        assert_eq!(graph_cols(500.0, 50.0), 2);
        assert_eq!(graph_cols(350.0, 50.0), 1);
        assert_eq!(graph_cols(250.0, 50.0), 0);
        assert_eq!(graph_cols(100.0, 50.0), 0);
        assert_eq!(graph_cols(500.0, 0.0), 2, "a filtered list has no lanes");
        assert_eq!(close_ask_after(Some(3), 1), Some(2));
        assert_eq!(close_ask_after(Some(1), 1), None);
        assert_eq!(close_ask_after(Some(0), 2), Some(0));
        assert_eq!(close_ask_after(None, 0), None);
    }

    #[test]
    fn commit_and_push() {
        assert!(is_commit_label("Commit") && is_commit_label("Commit 1/2"));
        assert!(!is_commit_label("Commit 3 file") && !is_commit_label("Push 2/2") && !is_commit_label("Commits") && !is_commit_label("Viết lại lịch sử 1/4"));
        let s = commit_push_steps("m".into(), true, "origin");
        assert_eq!(s.len(), 2);
        assert_eq!((s[0].0.as_str(), s[0].1.clone(), s[0].2.as_deref()), ("Commit", vec!["commit".to_string(), "-F".into(), "-".into()], Some("m")));
        assert_eq!((s[1].0.as_str(), s[1].1.clone(), s[1].2.clone()), ("Push", vec!["push".to_string()], None));
        assert_eq!(commit_push_steps("m".into(), false, "fork")[1].1, ["push", "-u", "fork", "HEAD"]);
        assert!(shortcut_help().iter().any(|x| x.0 == "Ctrl+Shift+Enter"));
    }

    #[test]
    fn commit_pages_on_the_web() {
        let s = "a1b2c3d";
        let w = |u: &str| web_commit_url(u, s);
        assert_eq!(w("https://github.com/o/r.git").as_deref(), Some("https://github.com/o/r/commit/a1b2c3d"));
        assert_eq!(w("git@github.com:o/r.git").as_deref(), Some("https://github.com/o/r/commit/a1b2c3d"));
        assert_eq!(w(" https://github.com/o/r/ ").as_deref(), Some("https://github.com/o/r/commit/a1b2c3d"));
        assert_eq!(w("ssh://git@gitlab.example.com:2222/g/sub/p.git").as_deref(), Some("https://gitlab.example.com/g/sub/p/-/commit/a1b2c3d"));
        assert_eq!(w("https://user:tok@bitbucket.org/team/r.git").as_deref(), Some("https://bitbucket.org/team/r/commits/a1b2c3d"));
        assert_eq!(w("http://gitea.local:3000/o/r").as_deref(), Some("http://gitea.local:3000/o/r/commit/a1b2c3d"));
        assert_eq!(w("git@ssh.dev.azure.com:v3/org/proj/repo").as_deref(), Some("https://dev.azure.com/org/proj/_git/repo/commit/a1b2c3d"));
        assert_eq!(w("https://org@dev.azure.com/org/proj/_git/repo").as_deref(), Some("https://dev.azure.com/org/proj/_git/repo/commit/a1b2c3d"));
        for local in ["C:\\repos\\x", "C:/repos/x", "/srv/git/x.git", "../b.git", "file:///x/y", "https://github.com/", "https://github.com", "git@host:", ""] {
            assert_eq!(w(local), None, "{local}");
        }
        assert_eq!(web_commit_url("https://github.com/o/r", "WIP"), None);
        assert_eq!(web_commit_url("https://github.com/o/r", ""), None);
    }

    /// Commit & Push carried out by real git: the first push sets the upstream; the remote's URL
    /// is read back for the web link. Throwaway repositories only.
    #[test]
    fn commit_and_push_in_a_temp_repo() {
        let root = std::env::temp_dir().join(format!("devsuite-git-test-{}-{}", std::process::id(), line!()));
        let _ = std::fs::remove_dir_all(&root);
        let (remote, work) = (root.join("remote"), root.join("work"));
        std::fs::create_dir_all(&remote).unwrap();
        std::fs::create_dir_all(&work).unwrap();
        let run = |dir: &std::path::Path, a: &[&str], input: Option<&str>| {
            let args: Vec<String> = a.iter().map(|s| s.to_string()).collect();
            devsuite_server::git::run_git(&dir.to_string_lossy(), &args, input).unwrap()
        };
        if run(&remote, &["init", "-q", "--bare"], None).code != 0 {
            let _ = std::fs::remove_dir_all(&root);
            return; // No git on this machine.
        }
        let git = |a: &[&str]| run(&work, a, None);
        git(&["init", "-q", "-b", "main"]);
        git(&["config", "user.name", "t"]);
        git(&["config", "user.email", "t@t"]);
        let url = remote.to_string_lossy().into_owned();
        git(&["remote", "add", "origin", &url]);
        let got = git(&["remote", "get-url", "--", "origin"]);
        assert_eq!((got.code, got.stdout.trim()), (0, url.as_str()), "{}", got.stderr);
        assert_eq!(web_commit_url(&url, "abc"), None, "a local remote has no web page");
        let step = |steps: Vec<Step>| {
            for (_, args, input) in steps {
                let a: Vec<&str> = args.iter().map(String::as_str).collect();
                let out = run(&work, &a, input.as_deref());
                assert_eq!(out.code, 0, "{args:?}: {}", out.stderr);
            }
        };
        std::fs::write(work.join("a.txt"), "a").unwrap();
        git(&["add", "-A"]);
        step(commit_push_steps("first\n\nbody".into(), false, "origin"));
        let st = git(&["status", "-sb"]);
        assert!(st.stdout.starts_with("## main...origin/main\n") || st.stdout.starts_with("## main...origin/main\r\n"), "{}", st.stdout);
        std::fs::write(work.join("b.txt"), "b").unwrap();
        git(&["add", "-A"]);
        step(commit_push_steps("second".into(), true, "origin"));
        let head = git(&["rev-parse", "HEAD"]).stdout.trim().to_string();
        assert!(is_oid(&head));
        // --git-dir: machines with safe.bareRepository=explicit refuse to run inside a bare repository.
        assert_eq!(run(&root, &["--git-dir", &url, "rev-parse", "main"], None).stdout.trim(), head);
        assert_eq!(git(&["log", "-1", "--format=%B", "HEAD~1"]).stdout.trim_end(), "first\n\nbody");
        let _ = std::fs::remove_dir_all(&root);
    }
}
