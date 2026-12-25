//! Native Git engine for the Git client and the Code editor. Every heavy step — parsing
//! `git status`/`for-each-ref`/`log`, laying out the commit graph, splitting diffs into hunks,
//! blame and file history — runs here in Rust; the UI only draws the result.
//! Independent git commands of one request run in parallel threads.

use crate::{err, git::run_git, AppState};
use axum::{http::StatusCode, response::IntoResponse, response::Response, routing::post, Json, Router};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::HashMap;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/git/snapshot", post(snapshot))
        .route("/git/commit", post(commit))
        .route("/git/diff", post(diff))
        .route("/git/blame", post(blame))
        .route("/git/history", post(history))
        .route("/git/gutter", post(gutter))
        .route("/git/review", post(review))
        .route("/git/show", post(show_file))
        .route("/md/render", post(markdown))
}

fn s(v: &[&str]) -> Vec<String> {
    v.iter().map(|x| x.to_string()).collect()
}

/// Runs a blocking closure on the blocking pool and turns its result into a JSON response.
async fn blocking<T: Serialize + Send + 'static>(f: impl FnOnce() -> Result<T, String> + Send + 'static) -> Response {
    match tokio::task::spawn_blocking(f).await {
        Ok(Ok(v)) => Json(v).into_response(),
        Ok(Err(e)) => err(StatusCode::BAD_REQUEST, e),
        Err(e) => err(StatusCode::INTERNAL_SERVER_ERROR, e),
    }
}

fn git_ok(repo: &str, args: Vec<String>) -> Result<String, String> {
    let o = run_git(repo, &args, None).map_err(|e| format!("cannot run git: {e}"))?;
    if o.code != 0 {
        return Err(o.stderr.trim().to_string());
    }
    Ok(o.stdout)
}

fn git_any(repo: &str, args: Vec<String>) -> (i32, String) {
    match run_git(repo, &args, None) {
        Ok(o) => (o.code, o.stdout),
        Err(_) => (-1, String::new()),
    }
}

/// Most commits one log / history request asks for (a client `limit` of `usize::MAX` used to
/// overflow `limit + 1`).
const MAX_ROWS: usize = 200_000;

/// A full object id: 40 hex digits (SHA-1) or 64 (SHA-256 repositories).
fn is_oid(s: &str) -> bool {
    (s.len() == 40 || s.len() == 64) && s.bytes().all(|b| b.is_ascii_hexdigit())
}

// ================================================================== status

#[derive(Serialize, Default)]
pub struct FileSt {
    path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    orig: Option<String>,
    st: String,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    untracked: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    conflict: bool,
}

#[derive(Serialize, Default)]
pub struct Status {
    head: Option<String>,
    oid: Option<String>,
    upstream: Option<String>,
    ahead: u32,
    behind: u32,
    staged: Vec<FileSt>,
    unstaged: Vec<FileSt>,
    conflicts: u32,
}

fn parse_status(out: &str) -> Status {
    let mut s = Status::default();
    let mut it = out.split('\0');
    while let Some(line) = it.next() {
        if line.is_empty() {
            continue;
        }
        if let Some(v) = line.strip_prefix("# branch.head ") {
            s.head = (v != "(detached)").then(|| v.to_string());
        } else if let Some(v) = line.strip_prefix("# branch.oid ") {
            s.oid = Some(v.to_string());
        } else if let Some(v) = line.strip_prefix("# branch.upstream ") {
            s.upstream = Some(v.to_string());
        } else if let Some(v) = line.strip_prefix("# branch.ab ") {
            let mut p = v.split(' ');
            s.ahead = p.next().and_then(|x| x.trim_start_matches('+').parse().ok()).unwrap_or(0);
            s.behind = p.next().and_then(|x| x.trim_start_matches('-').parse().ok()).unwrap_or(0);
        } else if line.starts_with("1 ") || line.starts_with("2 ") {
            let renamed = line.starts_with('2');
            let f: Vec<&str> = line.splitn(if renamed { 10 } else { 9 }, ' ').collect();
            let xy = f.get(1).copied().filter(|x| !x.is_empty()).unwrap_or("..").as_bytes();
            let path = f.last().copied().unwrap_or("").to_string();
            let orig = if renamed { it.next().map(str::to_string) } else { None };
            if xy[0] != b'.' {
                s.staged.push(FileSt { path: path.clone(), orig: orig.clone(), st: (xy[0] as char).to_string(), ..Default::default() });
            }
            if xy.get(1).is_some_and(|c| *c != b'.') {
                s.unstaged.push(FileSt { path, orig, st: (xy[1] as char).to_string(), ..Default::default() });
            }
        } else if line.starts_with("u ") {
            let path = line.splitn(11, ' ').nth(10).unwrap_or("").to_string();
            s.unstaged.push(FileSt { path, st: "U".into(), conflict: true, ..Default::default() });
            s.conflicts += 1;
        } else if let Some(p) = line.strip_prefix("? ") {
            s.unstaged.push(FileSt { path: p.to_string(), st: "?".into(), untracked: true, ..Default::default() });
        }
    }
    s
}

// ================================================================== refs

#[derive(Serialize)]
struct Branch {
    name: String,
    sha: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    upstream: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    track: String,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    head: bool,
}

#[derive(Serialize)]
struct RefTag {
    #[serde(rename = "type")]
    kind: &'static str,
    name: String,
}

#[derive(Serialize)]
struct Stash {
    #[serde(rename = "ref")]
    reference: String,
    sha: String,
    msg: String,
    time: i64,
}

#[derive(Serialize, Default)]
#[serde(rename_all = "camelCase")]
struct Refs {
    locals: Vec<Branch>,
    remotes: Vec<Branch>,
    tags: Vec<Branch>,
    stashes: Vec<Stash>,
    by_sha: HashMap<String, Vec<RefTag>>,
    remote_names: Vec<String>,
    remote_urls: HashMap<String, String>,
}

fn parse_refs(refs_out: &str, stash_out: &str, remote_out: &str) -> Refs {
    let mut r = Refs::default();
    for line in refs_out.lines() {
        let f: Vec<&str> = line.split('\x1f').collect();
        if f.len() < 6 {
            continue;
        }
        let (name, sha, up, track, head, peeled) = (f[0], f[1], f[2], f[3], f[4], f[5]);
        if let Some(n) = name.strip_prefix("refs/heads/") {
            let head = head == "*";
            r.by_sha.entry(sha.into()).or_default().push(RefTag { kind: if head { "head" } else { "local" }, name: n.into() });
            r.locals.push(Branch { name: n.into(), sha: sha.into(), upstream: up.into(), track: track.into(), head });
        } else if let Some(n) = name.strip_prefix("refs/remotes/") {
            if !n.ends_with("/HEAD") {
                r.by_sha.entry(sha.into()).or_default().push(RefTag { kind: "remote", name: n.into() });
            }
            r.remotes.push(Branch { name: n.into(), sha: sha.into(), upstream: String::new(), track: String::new(), head: false });
        } else if let Some(n) = name.strip_prefix("refs/tags/") {
            let sha = if peeled.is_empty() { sha } else { peeled };
            r.by_sha.entry(sha.into()).or_default().push(RefTag { kind: "tag", name: n.into() });
            r.tags.push(Branch { name: n.into(), sha: sha.into(), upstream: String::new(), track: String::new(), head: false });
        }
    }
    let order = |k: &str| ["head", "local", "remote", "tag"].iter().position(|x| *x == k).unwrap_or(9);
    for v in r.by_sha.values_mut() {
        v.sort_by_key(|t| order(t.kind));
    }
    for line in stash_out.lines() {
        let f: Vec<&str> = line.split('\x1f').collect();
        if f.len() >= 4 {
            r.stashes.push(Stash { reference: f[0].into(), sha: f[1].into(), msg: f[2].into(), time: f[3].parse().unwrap_or(0) });
        }
    }
    // `git remote -v`: name<TAB>url (fetch|push)
    for line in remote_out.lines() {
        let mut p = line.split('\t');
        let (Some(name), Some(rest)) = (p.next(), p.next()) else { continue };
        if !r.remote_names.iter().any(|x| x == name) {
            r.remote_names.push(name.into());
        }
        // A partial clone has its filter after it: "url (fetch) [blob:none]".
        if let Some((url, _)) = rest.rsplit_once(" (fetch)") {
            r.remote_urls.insert(name.into(), url.trim().into());
        }
    }
    r
}

// ================================================================== log + graph

#[derive(Serialize)]
pub struct Row {
    sha: String,
    parents: Vec<String>,
    author: String,
    email: String,
    time: i64,
    subject: String,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    wip: bool,
    /// Graph cell: lane of the dot and the line segments [from lane, to lane, kind, color],
    /// kind 0 = top→bottom, 1 = top→middle, 2 = middle→bottom.
    g: Graph,
}

#[derive(Serialize, Default)]
pub struct Graph {
    idx: u16,
    segs: Vec<[u16; 4]>,
}

const LOG_FORMAT: &str = "--format=%H%x1f%P%x1f%an%x1f%ae%x1f%at%x1f%s%x1e";

fn parse_log(out: &str) -> Vec<Row> {
    out.split('\x1e')
        .map(|x| x.trim_start_matches(['\n', '\r']))
        .filter(|x| !x.is_empty())
        .filter_map(|x| {
            let f: Vec<&str> = x.splitn(6, '\x1f').collect();
            (f.len() == 6).then(|| Row {
                sha: f[0].into(),
                parents: f[1].split_whitespace().map(str::to_string).collect(),
                author: f[2].into(),
                email: f[3].into(),
                time: f[4].parse().unwrap_or(0),
                subject: f[5].trim_end().into(),
                wip: false,
                g: Graph::default(),
            })
        })
        .collect()
}

/// Lays out the commit graph (rows must be in topological/date order, children first).
/// Returns the widest lane count.
pub fn layout_graph(rows: &mut [Row]) -> usize {
    let mut ids: HashMap<String, u32> = HashMap::with_capacity(rows.len() * 2);
    let id = |s: &str, ids: &mut HashMap<String, u32>| -> u32 {
        let n = ids.len() as u32;
        *ids.entry(s.to_string()).or_insert(n)
    };
    let nodes: Vec<(u32, Vec<u32>)> =
        rows.iter().map(|r| (id(&r.sha, &mut ids), r.parents.iter().map(|p| id(p, &mut ids)).collect())).collect();
    let mut lanes: Vec<Option<u32>> = Vec::new();
    let mut max = 1usize;
    let free = |lanes: &mut Vec<Option<u32>>| -> usize {
        match lanes.iter().position(|v| v.is_none()) {
            Some(i) => i,
            None => {
                lanes.push(None);
                lanes.len() - 1
            }
        }
    };
    for (row, (me, parents)) in rows.iter_mut().zip(nodes.iter()) {
        let before = lanes.clone();
        let idx = match lanes.iter().position(|v| *v == Some(*me)) {
            Some(i) => i,
            None => free(&mut lanes),
        };
        for (i, v) in lanes.iter_mut().enumerate() {
            if i != idx && *v == Some(*me) {
                *v = None;
            }
        }
        lanes[idx] = parents.first().copied();
        let mut outs = Vec::with_capacity(parents.len());
        for (k, p) in parents.iter().enumerate() {
            if k == 0 {
                outs.push(idx);
                continue;
            }
            let j = match lanes.iter().position(|v| *v == Some(*p)) {
                Some(j) => j,
                None => {
                    let j = free(&mut lanes);
                    lanes[j] = Some(*p);
                    j
                }
            };
            outs.push(j);
        }
        while lanes.last() == Some(&None) {
            lanes.pop();
        }
        let mut segs = Vec::with_capacity(before.len() + outs.len());
        for (i, v) in before.iter().enumerate() {
            let Some(v) = v else { continue };
            if v == me {
                segs.push([i as u16, idx as u16, 1, i as u16]);
            } else if lanes.get(i) == Some(&Some(*v)) {
                segs.push([i as u16, i as u16, 0, i as u16]);
            } else if let Some(j) = lanes.iter().position(|x| *x == Some(*v)) {
                segs.push([i as u16, j as u16, 0, i as u16]);
            }
        }
        for (k, j) in outs.iter().enumerate() {
            segs.push([idx as u16, *j as u16, 2, if k == 0 { idx } else { *j } as u16]);
        }
        row.g = Graph { idx: idx as u16, segs };
        max = max.max(before.len()).max(lanes.len()).max(idx + 1);
    }
    max
}

#[derive(Deserialize)]
struct SnapReq {
    repo: String,
    #[serde(default = "yes")]
    all: bool,
    #[serde(default = "default_limit")]
    limit: usize,
}
fn yes() -> bool {
    true
}
fn default_limit() -> usize {
    2000
}

/// The history to show from the first `git log`: its output, or what a retry gives when it failed.
/// One ref to a missing object (an interrupted fetch, a synced .git) fails the whole log although
/// HEAD is fine, so that one is tried alone (`Retry::HeadOnly`); on an unborn branch git refuses
/// HEAD, but the other branches may have a history (`Retry::NoHead`). The second value is git's
/// message when part of the history is missing. Err when there is nothing to show at all.
fn log_or_retry(first: Result<String, String>, all: bool, unborn: bool, retry: impl FnOnce(Retry) -> Result<String, String>) -> Result<(String, Option<String>), String> {
    let e = match first {
        Ok(out) => return Ok((out, None)),
        Err(e) => e,
    };
    match (unborn, all) {
        // No commit yet: an empty history is right.
        (true, false) => Ok((String::new(), None)),
        // Not an error: the first commit can still be made here.
        (true, true) => Ok(match retry(Retry::NoHead) {
            Ok(out) => (out, None),
            Err(e) => (String::new(), Some(e)),
        }),
        (false, true) => retry(Retry::HeadOnly).map(|out| (out, Some(e))),
        (false, false) => Err(e),
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Retry {
    HeadOnly,
    NoHead,
}

async fn snapshot(Json(r): Json<SnapReq>) -> Response {
    blocking(move || {
        let repo = r.repo.as_str();
        let mut log_args = s(&["log", "--date-order", "-n"]);
        let limit = r.limit.clamp(1, MAX_ROWS);
        log_args.push((limit + 1).to_string());
        log_args.push(LOG_FORMAT.into());
        let log_of = |revs: &[&str]| {
            let mut a = log_args.clone();
            a.extend(s(revs));
            a.push("--".into());
            git_ok(repo, a)
        };
        let first: &[&str] = if r.all { &["--branches", "--remotes", "--tags", "HEAD"] } else { &["HEAD"] };
        let (st, refs, stash, remotes, log) = std::thread::scope(|sc| {
            let st = sc.spawn(|| git_ok(repo, s(&["status", "--porcelain=v2", "--branch", "-z", "-uall"])));
            let refs = sc.spawn(|| {
                let list = |peeled: &str| {
                    let format = format!("--format=%(refname)%1f%(objectname)%1f%(upstream:short)%1f%(upstream:track)%1f%(HEAD)%1f{peeled}");
                    git_ok(repo, s(&["for-each-ref", &format, "refs/heads", "refs/remotes", "refs/tags"]))
                };
                // Peeling tags opens every ref's object: one that is missing fails the whole
                // list, so the refs are then listed without it.
                list("%(*objectname)").or_else(|_| list("")).unwrap_or_default()
            });
            let stash = sc.spawn(|| git_any(repo, s(&["stash", "list", "--format=%gd%x1f%H%x1f%s%x1f%ct"])).1);
            let remotes = sc.spawn(|| git_any(repo, s(&["remote", "-v"])).1);
            let log = sc.spawn(|| log_of(first));
            (st.join().unwrap(), refs.join().unwrap(), stash.join().unwrap(), remotes.join().unwrap(), log.join().unwrap())
        });
        let status = parse_status(&st?);
        let refs = parse_refs(&refs, &stash, &remotes);
        // `switch --orphan`, a fetch into a new repository.
        let unborn = status.oid.as_deref() == Some("(initial)");
        let (log, log_error) = log_or_retry(log, r.all, unborn, |how| match how {
            Retry::HeadOnly => log_of(&["HEAD"]),
            Retry::NoHead => log_of(&["--branches", "--remotes", "--tags"]),
        })?;
        let mut commits = parse_log(&log);
        let more = commits.len() > limit;
        commits.truncate(limit);
        let count = commits.len();
        let mut rows = Vec::with_capacity(commits.len() + 1);
        let n = status.staged.len() + status.unstaged.len();
        if n > 0 {
            rows.push(Row {
                sha: "WIP".into(),
                parents: status.oid.iter().filter(|o| *o != "(initial)").cloned().collect(),
                author: String::new(),
                email: String::new(),
                time: 0,
                subject: format!("Thay đổi chưa commit ({n})"),
                wip: true,
                g: Graph::default(),
            });
        }
        rows.extend(commits);
        let lanes = layout_graph(&mut rows);
        Ok(json!({ "status": status, "refs": refs, "rows": rows, "lanes": lanes, "count": count, "more": more, "logError": log_error }))
    })
    .await
}

// ================================================================== commit details

#[derive(Serialize, Clone)]
pub struct ChangedFile {
    st: String,
    path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    orig: Option<String>,
    #[serde(rename = "untrackedOf", skip_serializing_if = "Option::is_none")]
    untracked_of: Option<String>,
}

/// Parses `--name-status -z` output (optionally preceded by a commit id).
fn parse_name_status(out: &str) -> Vec<ChangedFile> {
    let t: Vec<&str> = out.split('\0').collect();
    let mut files = Vec::new();
    let mut i = 0;
    while i < t.len() {
        let code = t[i].trim();
        if code.is_empty() || is_oid(code) {
            i += 1;
            continue;
        }
        let c = code.chars().next().unwrap().to_string();
        if (c == "R" || c == "C") && i + 2 < t.len() {
            files.push(ChangedFile { st: c, orig: Some(t[i + 1].into()), path: t[i + 2].into(), untracked_of: None });
            i += 3;
        } else if i + 1 < t.len() {
            files.push(ChangedFile { st: c, orig: None, path: t[i + 1].into(), untracked_of: None });
            i += 2;
        } else {
            break;
        }
    }
    files
}

#[derive(Deserialize)]
struct CommitReq {
    repo: String,
    sha: String,
    #[serde(default)]
    stash: bool,
}

async fn commit(Json(r): Json<CommitReq>) -> Response {
    blocking(move || {
        let repo = r.repo.as_str();
        rev_arg(&r.sha)?;
        let meta = git_ok(repo, vec!["show".into(), "-s".into(), "--format=%H%x1f%P%x1f%an%x1f%ae%x1f%at%x1f%cn%x1f%ct%x1f%B".into(), r.sha.clone(), "--".into()])?;
        let f: Vec<&str> = meta.splitn(8, '\x1f').collect();
        if f.len() < 8 {
            return Err("unexpected git show output".into());
        }
        let parents: Vec<String> = f[1].split_whitespace().map(str::to_string).collect();
        let msg = f[7].trim();
        let (subject, body) = msg.split_once('\n').map(|(a, b)| (a, b.trim())).unwrap_or((msg, ""));
        let base = parents.first().cloned();
        let (files, extra) = std::thread::scope(|sc| {
            let main = sc.spawn(|| match &base {
                Some(b) => git_ok(repo, vec!["diff".into(), "--name-status".into(), "-M".into(), "-z".into(), b.clone(), r.sha.clone(), "--".into()]),
                None => git_ok(repo, vec!["diff-tree".into(), "--no-commit-id".into(), "--root".into(), "-r".into(), "--name-status".into(), "-M".into(), "-z".into(), r.sha.clone()]),
            });
            // A stash keeps untracked files in its third parent.
            let extra = sc.spawn(|| match (r.stash, parents.get(2)) {
                (true, Some(u)) => {
                    let out = git_any(repo, vec!["diff-tree".into(), "--no-commit-id".into(), "--root".into(), "-r".into(), "--name-status".into(), "-z".into(), u.clone()]).1;
                    parse_name_status(&out).into_iter().map(|mut f| {
                        f.untracked_of = Some(u.clone());
                        f
                    }).collect()
                }
                _ => Vec::new(),
            });
            (main.join().unwrap(), extra.join().unwrap())
        });
        // A failed diff is an error, never a commit without files.
        let mut files = parse_name_status(&files?);
        files.extend(extra);
        Ok(json!({
            "sha": f[0], "parents": parents, "author": f[2], "email": f[3], "time": f[4].parse::<i64>().unwrap_or(0),
            "committer": f[5], "ctime": f[6].parse::<i64>().unwrap_or(0), "subject": subject, "body": body,
            "base": base, "files": files,
        }))
    })
    .await
}

// ================================================================== diff

#[derive(Serialize)]
struct Hunk {
    /// File header lines needed to apply this hunk as a patch (diff --git, index, ---, +++, mode lines).
    header: Vec<String>,
    head: String,
    old: u32,
    new: u32,
    lines: Vec<String>,
}

#[derive(Serialize)]
struct DiffOut {
    binary: bool,
    hunks: Vec<Hunk>,
}

fn parse_hunk_head(l: &str) -> (u32, u32) {
    // @@ -a[,b] +c[,d] @@, or for a conflicted file @@@ -a,b -c,d +e,f @@@
    let mut it = l.split_whitespace().skip(1).take_while(|x| !x.starts_with("@@"));
    // `get`: a line of a `show --format` message may start with "@@ é", not a hunk head.
    let num = |x: Option<&str>| x.and_then(|v| v.get(1..)?.split(',').next()?.parse().ok()).unwrap_or(0);
    (num(it.next()), num(it.find(|x| x.starts_with('+'))))
}

/// Number of new-side lines in a hunk, from its `@@` line.
fn hunk_new_count(l: &str) -> u32 {
    let new = l.split_whitespace().skip(1).find(|x| x.starts_with('+')).unwrap_or("+0,0");
    new.split_once(',').map_or(1, |(_, n)| n.parse().unwrap_or(0))
}

fn parse_diff(text: &str) -> DiffOut {
    let mut out = DiffOut { binary: false, hunks: Vec::new() };
    let mut header: Vec<String> = Vec::new();
    let mut in_hunk = false;
    for raw in text.split('\n') {
        let l = raw.strip_suffix('\r').unwrap_or(raw);
        // "--cc" / "--combined": a file with merge conflicts.
        if ["diff --git ", "diff --cc ", "diff --combined "].iter().any(|p| raw.starts_with(p)) {
            header = vec![raw.to_string()];
            in_hunk = false;
            continue;
        }
        if raw.starts_with("@@") {
            let (old, new) = parse_hunk_head(raw);
            let keep = header
                .iter()
                .filter(|h| {
                    ["diff --git", "index ", "--- ", "+++ ", "new file mode", "deleted file mode", "old mode", "new mode"]
                        .iter()
                        .any(|p| h.starts_with(p))
                })
                .cloned()
                .collect();
            out.hunks.push(Hunk { header: keep, head: l.to_string(), old, new, lines: Vec::new() });
            in_hunk = true;
            continue;
        }
        if !in_hunk {
            if raw.starts_with("Binary files ") || raw.starts_with("GIT binary patch") {
                out.binary = true;
            }
            header.push(raw.to_string());
            continue;
        }
        if let Some(h) = out.hunks.last_mut() {
            h.lines.push(raw.to_string());
        }
    }
    // drop the empty string produced by the trailing newline
    if let Some(h) = out.hunks.last_mut() {
        if h.lines.last().is_some_and(|l| l.is_empty()) {
            h.lines.pop();
        }
    }
    out
}

#[derive(Deserialize)]
struct DiffReq {
    repo: String,
    args: Vec<String>,
}

/// `args` must start with `diff` or `show` and pass [`crate::git::check_diff_args`]; the
/// backend adds `--no-ext-diff --no-color --no-textconv` (and `--no-show-signature` for show)
/// and `run_git` pins the prefix/colour config, so hunks always apply with `git apply`.
async fn diff(Json(r): Json<DiffReq>) -> Response {
    blocking(move || {
        crate::git::check_diff_args(&r.args)?;
        // Bytes that are not UTF-8 stay exact, so a hunk of a legacy 8-bit file can be staged.
        let o = crate::git::run_git_patch(&r.repo, &crate::git::harden_diff(r.args)).map_err(|e| format!("cannot run git: {e}"))?;
        diff_result(o.code, &o.stdout, &o.stderr)
    })
    .await
}

/// Exit 1 means "there are differences" for `--no-index` / `--exit-code`; any other failure
/// with nothing on stdout is an error whose message (git's stderr) the UI shows as is.
fn diff_result(code: i32, out: &str, stderr: &str) -> Result<DiffOut, String> {
    if code != 0 && out.is_empty() {
        if code != 1 && !stderr.trim().is_empty() {
            return Err(stderr.trim_end().to_string());
        }
        return Ok(DiffOut { binary: false, hunks: Vec::new() });
    }
    Ok(parse_diff(out))
}

/// A revision taken from a request: refused when it would be read as an option.
fn rev_arg(rev: &str) -> Result<(), String> {
    if rev.trim_start().starts_with('-') {
        return Err(format!("invalid revision: {rev}"));
    }
    Ok(())
}

// ================================================================== gutter (Code editor)

#[derive(Deserialize)]
struct GutterReq {
    path: String,
}

/// Changed line ranges of a working file vs HEAD: [kind, start, count], kind 0 added, 1 modified, 2 deleted.
async fn gutter(Json(r): Json<GutterReq>) -> Response {
    blocking(move || {
        let p = std::path::Path::new(&r.path);
        let dir = p.parent().map(|d| d.to_string_lossy().into_owned()).unwrap_or_default();
        let name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        // Literal: "[id].tsx" is a file name here, not a pattern that also matches "i.tsx".
        let (code, out) = git_any(&dir, vec!["--literal-pathspecs".into(), "diff".into(), "--no-color".into(), "--no-ext-diff".into(), "--no-textconv".into(), "-U0".into(), "HEAD".into(), "--".into(), name]);
        let mut v: Vec<[u32; 3]> = Vec::new();
        if code == 0 {
            for l in out.lines().filter(|l| l.starts_with("@@")) {
                let mut it = l.split_whitespace().skip(1);
                let range = |x: Option<&str>| -> (u32, u32) {
                    let x = x.unwrap_or("+0").get(1..).unwrap_or("").to_string();
                    let mut p = x.split(',');
                    (p.next().and_then(|a| a.parse().ok()).unwrap_or(0), p.next().map(|b| b.parse().unwrap_or(1)).unwrap_or(1))
                };
                let (_, old_n) = range(it.next());
                let (start, new_n) = range(it.next());
                if new_n == 0 {
                    v.push([2, start.max(1), 0]);
                } else {
                    v.push([if old_n == 0 { 0 } else { 1 }, start, new_n]);
                }
            }
        }
        Ok(json!({ "ranges": v }))
    })
    .await
}

// ================================================================== blame

#[derive(Deserialize)]
struct BlameReq {
    repo: String,
    path: String,
    #[serde(default)]
    rev: Option<String>,
}

#[derive(Serialize, Default, Clone)]
struct BlameCommit {
    sha: String,
    author: String,
    time: i64,
    summary: String,
}

async fn blame(Json(r): Json<BlameReq>) -> Response {
    blocking(move || {
        let mut args = s(&["blame", "--line-porcelain"]);
        if let Some(rev) = r.rev.filter(|x| !x.is_empty()) {
            rev_arg(&rev)?;
            args.push(rev);
        }
        args.push("--".into());
        args.push(r.path.clone());
        let out = git_ok(&r.repo, args)?;
        let mut commits: Vec<BlameCommit> = Vec::new();
        let mut index: HashMap<String, usize> = HashMap::new();
        let mut lines: Vec<(usize, String)> = Vec::new();
        let mut cur: Option<usize> = None;
        for l in out.split('\n') {
            if let Some(text) = l.strip_prefix('\t') {
                if let Some(c) = cur.take() {
                    lines.push((c, text.strip_suffix('\r').unwrap_or(text).to_string()));
                }
            } else if cur.is_none() {
                let sha = l.split(' ').next().unwrap_or("");
                if is_oid(sha) {
                    let n = commits.len();
                    let i = *index.entry(sha.to_string()).or_insert_with(|| {
                        commits.push(BlameCommit { sha: sha.into(), ..Default::default() });
                        n
                    });
                    cur = Some(i);
                }
            } else if let Some(c) = cur {
                let bc = &mut commits[c];
                if let Some(v) = l.strip_prefix("author ") {
                    bc.author = v.into();
                } else if let Some(v) = l.strip_prefix("author-time ") {
                    bc.time = v.trim().parse().unwrap_or(0);
                } else if let Some(v) = l.strip_prefix("summary ") {
                    bc.summary = v.into();
                }
            }
        }
        Ok(json!({ "commits": commits, "lines": lines }))
    })
    .await
}

// ================================================================== file history

#[derive(Deserialize)]
struct HistReq {
    repo: String,
    path: String,
    #[serde(default = "default_hist")]
    limit: usize,
}
fn default_hist() -> usize {
    500
}

async fn history(Json(r): Json<HistReq>) -> Response {
    blocking(move || {
        let args = vec![
            "--literal-pathspecs".into(),
            "log".into(),
            "--follow".into(),
            "-M".into(),
            "--name-status".into(),
            "-n".into(),
            r.limit.clamp(1, MAX_ROWS).to_string(),
            "--format=%x1e%H%x1f%P%x1f%an%x1f%ae%x1f%at%x1f%s".into(),
            "--".into(),
            r.path.clone(),
        ];
        let out = git_ok(&r.repo, args)?;
        let mut list = Vec::new();
        for rec in out.split('\x1e').filter(|x| !x.trim().is_empty()) {
            let mut parts = rec.splitn(2, '\n');
            let f: Vec<&str> = parts.next().unwrap_or("").splitn(6, '\x1f').collect();
            if f.len() < 6 {
                continue;
            }
            // name-status line: "M\tpath" or "R100\told\tnew"
            let ns = parts.next().unwrap_or("").lines().find(|l| !l.trim().is_empty()).unwrap_or("");
            let cols: Vec<&str> = ns.split('\t').collect();
            let st = cols.first().and_then(|c| c.chars().next()).map(|c| c.to_string()).unwrap_or_else(|| "M".into());
            let (path, orig) = match cols.len() {
                3 => (cols[2].to_string(), Some(cols[1].to_string())),
                2 => (cols[1].to_string(), None),
                _ => (r.path.clone(), None),
            };
            list.push(json!({
                "sha": f[0], "parents": f[1].split_whitespace().collect::<Vec<_>>(), "author": f[2], "email": f[3],
                "time": f[4].parse::<i64>().unwrap_or(0), "subject": f[5].trim_end(), "st": st, "path": path, "orig": orig,
            }));
        }
        Ok(json!({ "commits": list }))
    })
    .await
}

// ================================================================== code review

#[derive(Deserialize)]
struct ReviewReq {
    repo: String,
    /// Target branch the change goes into (e.g. main).
    base: String,
    /// Branch / commit under review; empty = the working tree (committed + uncommitted changes).
    #[serde(default)]
    head: String,
    /// true = only the staged changes (index vs HEAD): the "analyze code before commit" check.
    #[serde(default)]
    staged: bool,
}

#[derive(Serialize)]
struct ReviewFile {
    st: String,
    path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    orig: Option<String>,
    add: u32,
    del: u32,
    binary: bool,
}

#[derive(Serialize)]
struct Finding {
    path: String,
    line: u32,
    /// "error" | "warning" | "info"
    sev: &'static str,
    rule: &'static str,
    msg: &'static str,
    text: String,
}

struct Rule {
    id: &'static str,
    sev: &'static str,
    msg: &'static str,
    re: regex::Regex,
    /// Only for these file extensions (empty = all text files).
    ext: &'static [&'static str],
}

fn rules() -> &'static [Rule] {
    static R: std::sync::OnceLock<Vec<Rule>> = std::sync::OnceLock::new();
    R.get_or_init(|| {
        let r = |id, sev, msg, pat: &str, ext| Rule { id, sev, msg, re: regex::Regex::new(pat).expect("rule regex"), ext };
        const JS: &[&str] = &["js", "jsx", "ts", "tsx", "mjs", "cjs", "vue", "svelte"];
        vec![
            r("conflict-marker", "error", "Còn dấu xung đột merge", r"^(<<<<<<<|>>>>>>>)( |$)|^=======$", &[]),
            r("private-key", "error", "Khoá riêng tư (private key) trong mã nguồn", r"-----BEGIN (RSA |EC |DSA |OPENSSH |PGP )?PRIVATE KEY", &[]),
            r("aws-key", "error", "Có vẻ là AWS access key", r"\b(AKIA|ASIA)[0-9A-Z]{16}\b", &[]),
            r("token", "error", "Có vẻ là token/API key thật (GitHub, Slack, Google, Stripe…)", r"\b(ghp_[A-Za-z0-9]{36}|github_pat_[A-Za-z0-9_]{40,}|xox[baprs]-[A-Za-z0-9-]{10,}|AIza[0-9A-Za-z_-]{35}|sk_live_[0-9A-Za-z]{20,})\b", &[]),
            r("hardcoded-secret", "warning", "Mật khẩu / secret viết cứng trong code", r#"(?i)\b(password|passwd|pwd|secret|api[_-]?key|access[_-]?token|client[_-]?secret)\b\s*[:=]\s*["'][^"'\s]{6,}["']"#, &[]),
            r("debugger", "warning", "Câu lệnh debugger", r"^\s*debugger\s*;?\s*$", JS),
            r("console-log", "warning", "console.log còn sót", r"\bconsole\.(log|debug|trace)\s*\(", JS),
            r("focused-test", "error", "Test bị focus (.only) — các test khác sẽ không chạy", r"\b(describe|it|test)\.only\s*\(", JS),
            r("dbg-macro", "warning", "dbg!() còn sót", r"\bdbg!\s*\(", &["rs"]),
            r("todo-macro", "warning", "todo!() / unimplemented!() sẽ panic khi chạy", r"\b(todo|unimplemented)!\s*\(", &["rs"]),
            r("unwrap", "info", "unwrap()/expect() có thể panic — cân nhắc xử lý lỗi", r"\.(unwrap|expect)\(", &["rs"]),
            r("php-debug", "warning", "Hàm debug PHP còn sót", r"\b(var_dump|print_r|dd|dump)\s*\(", &["php"]),
            r("py-debug", "warning", "breakpoint()/pdb còn sót", r"\b(breakpoint\(\)|pdb\.set_trace\(\)|import pdb)", &["py"]),
            r("java-print", "info", "System.out.println — nên dùng logger", r"System\.(out|err)\.print", &["java", "kt"]),
            r("go-print", "info", "fmt.Println — nên dùng logger", r"\bfmt\.Print(ln|f)?\(", &["go"]),
            r("sql-select-star", "info", "SELECT * — nên liệt kê cột cụ thể", r"(?i)\bselect\s+\*\s+from\b", &[]),
            r("eval", "warning", "eval() nguy hiểm", r"\beval\s*\(", &["js", "ts", "py", "php"]),
            r("todo", "info", "TODO / FIXME mới thêm", r"\b(TODO|FIXME|HACK|XXX)\b", &[]),
        ]
    })
}

const MAX_FINDINGS: usize = 800;

fn is_secret_file(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or("");
    name == ".env"
        || (name.starts_with(".env.") && !name.ends_with(".example") && !name.ends_with(".sample"))
        || name.ends_with(".pem")
        || name.ends_with(".pfx")
        || name.ends_with(".p12")
        || name == "id_rsa"
}

/// Secret files in a change, from the file list: a binary key store (.pfx, .p12) or an empty
/// file has no `+++` line in the patch.
fn secret_findings(files: &[ReviewFile]) -> Vec<Finding> {
    files
        .iter()
        .filter(|f| f.st != "D" && is_secret_file(&f.path))
        .map(|f| Finding { path: f.path.clone(), line: 0, sev: "error", rule: "secret-file", msg: "File bí mật (.env / khoá) không nên commit", text: String::new() })
        .collect()
}

/// Runs the review rules over the added lines of a `-U0` patch.
fn review_findings(patch: &str) -> Vec<Finding> {
    let mut out = Vec::new();
    let mut path = String::new();
    let mut ext = String::new();
    let mut line = 0u32;
    let mut trailing = 0u32;
    // Added lines still to come in this hunk: "+++ x" there is a line of code ("++ x").
    let mut left = 0u32;
    for raw in patch.split('\n') {
        let l = raw.strip_suffix('\r').unwrap_or(raw);
        if let Some(p) = l.strip_prefix("+++ ").filter(|_| left == 0) {
            // git ends a name that has a space in it with a tab.
            let p = p.strip_suffix('\t').unwrap_or(p);
            path = p.strip_prefix("b/").unwrap_or(p).to_string();
            ext = path.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
            trailing = 0;
            continue;
        }
        if l.starts_with("@@") {
            line = parse_hunk_head(l).1;
            left = hunk_new_count(l);
            continue;
        }
        if l.starts_with("diff --git") || l.starts_with("--- ") || l.starts_with("index ") {
            continue;
        }
        let Some(code) = l.strip_prefix('+') else { continue };
        left = left.saturating_sub(1);
        if out.len() >= MAX_FINDINGS {
            break;
        }
        let generated = ["min.js", "min.css", ".lock", ".svg", ".map"].iter().any(|e| path.ends_with(e));
        if !generated {
            for r in rules() {
                if (r.ext.is_empty() || r.ext.contains(&ext.as_str())) && r.re.is_match(code) {
                    out.push(Finding { path: path.clone(), line, sev: r.sev, rule: r.id, msg: r.msg, text: code.chars().take(200).collect() });
                }
            }
            if code.chars().count() > 200 && !matches!(ext.as_str(), "json" | "md" | "txt" | "csv") {
                out.push(Finding { path: path.clone(), line, sev: "info", rule: "long-line", msg: "Dòng dài hơn 200 ký tự", text: code.chars().take(120).collect() });
            }
            if code.ends_with([' ', '\t']) && !code.trim().is_empty() && ext != "md" {
                trailing += 1;
                if trailing <= 3 {
                    out.push(Finding { path: path.clone(), line, sev: "info", rule: "trailing-space", msg: "Khoảng trắng thừa cuối dòng", text: String::new() });
                }
            }
        }
        line += 1;
    }
    out
}

async fn review(Json(r): Json<ReviewReq>) -> Response {
    blocking(move || {
        let repo = r.repo.as_str();
        let head = if r.head.trim().is_empty() { None } else { Some(r.head.trim().to_string()) };
        rev_arg(&r.base)?;
        rev_arg(head.as_deref().unwrap_or(""))?;
        let tip = head.clone().unwrap_or_else(|| "HEAD".into());
        let (mb, spec, log_range) = if r.staged {
            // Staged changes only (index vs HEAD; a repo without commits compares with nothing).
            let head_sha = git_ok(repo, s(&["rev-parse", "--verify", "-q", "HEAD"])).map(|x| x.trim().to_string()).unwrap_or_default();
            let mut spec = s(&["--cached"]);
            if !head_sha.is_empty() {
                spec.push(head_sha.clone());
            }
            (head_sha, spec, String::new())
        } else {
            let mb = git_ok(repo, vec!["merge-base".into(), r.base.clone(), tip.clone()])
                .map(|s| s.trim().to_string())
                .map_err(|e| format!("no common ancestor of {} and {tip}: {e}", r.base))?;
            // Branch: changes on head since it left base. Working tree: everything since the merge
            // base, including uncommitted edits.
            let spec: Vec<String> = match &head {
                Some(h) => vec![mb.clone(), h.clone()],
                None => vec![mb.clone()],
            };
            let range = format!("{mb}..{tip}");
            (mb, spec, range)
        };
        let diff = |extra: &[&str]| {
            let mut a = s(&["diff", "-M", "--no-color", "--no-ext-diff", "--no-textconv"]);
            a.extend(s(extra));
            a.extend(spec.iter().cloned());
            // A branch may have the name of a folder ("docs"): git refuses it without "--".
            a.push("--".into());
            a
        };
        let (ns, num, patch, log) = std::thread::scope(|sc| {
            let ns = sc.spawn(|| git_ok(repo, diff(&["--name-status", "-z"])));
            let num = sc.spawn(|| git_ok(repo, diff(&["--numstat", "-z"])));
            let patch = sc.spawn(|| git_ok(repo, diff(&["-U0"])));
            let log = sc.spawn(|| if log_range.is_empty() { Ok(String::new()) } else { git_ok(repo, vec!["log".into(), LOG_FORMAT.into(), log_range.clone(), "--".into()]) });
            (ns.join().unwrap(), num.join().unwrap(), patch.join().unwrap(), log.join().unwrap())
        });
        // A failed or oversized diff is an error, never a review with nothing to report; nor is a
        // failed log one without commits.
        let (ns, num, patch, log) = (ns?, num?, patch?, log?);
        // numstat -z: "add\tdel\tpath\0", renames: "add\tdel\t\0old\0new\0"
        let mut stats: HashMap<String, (u32, u32, bool)> = HashMap::new();
        let t: Vec<&str> = num.split('\0').collect();
        let mut i = 0;
        while i < t.len() {
            let mut p = t[i].splitn(3, '\t');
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
        let files: Vec<ReviewFile> = parse_name_status(&ns)
            .into_iter()
            .map(|f| {
                let (add, del, binary) = stats.get(&f.path).copied().unwrap_or((0, 0, false));
                ReviewFile { st: f.st, path: f.path, orig: f.orig, add, del, binary }
            })
            .collect();
        let mut findings = secret_findings(&files);
        findings.extend(review_findings(&patch));
        let commits = parse_log(&log);
        let (add, del) = files.iter().fold((0, 0), |(a, d), f| (a + f.add, d + f.del));
        Ok(json!({
            "base": r.base, "head": head, "mergeBase": mb, "spec": spec,
            "commits": commits, "files": files, "findings": findings,
            "stats": { "files": files.len(), "add": add, "del": del },
        }))
    })
    .await
}

// ================================================================== file at a revision

#[derive(Deserialize)]
struct ShowReq {
    repo: String,
    /// Commit / branch / tag; "" or ":" = the index (staged version).
    #[serde(default)]
    rev: String,
    path: String,
}

/// Content of one file at a revision, for the side-by-side diff viewer.
/// `missing` = the file does not exist there (added / deleted file).
async fn show_file(Json(r): Json<ShowReq>) -> Response {
    blocking(move || {
        const LIMIT: usize = 8 * 1024 * 1024;
        let rev = r.rev.trim().trim_end_matches(':');
        rev_arg(rev)?;
        let spec = format!("{rev}:{}", r.path.replace('\\', "/"));
        // Read at most LIMIT + 1 bytes: a huge blob is not loaded whole just to be refused.
        // --no-textconv: the stored bytes, as the working file is read, and no filter program runs.
        let o = crate::git::run_git_raw(&r.repo, &["show".to_string(), "--no-textconv".to_string(), spec.clone()], None, LIMIT + 1).map_err(|e| format!("cannot run git: {e}"))?;
        if o.truncated {
            let size = git_ok(&r.repo, vec!["cat-file".into(), "-s".into(), spec]).ok().and_then(|s| s.trim().parse::<u64>().ok());
            return Ok(json!({ "missing": false, "binary": false, "tooLarge": true, "content": "", "size": size }));
        }
        if o.code != 0 {
            return Ok(json!({ "missing": true, "binary": false, "content": "" }));
        }
        if o.stdout.iter().take(8000).any(|&b| b == 0) {
            return Ok(json!({ "missing": false, "binary": true, "content": "", "size": o.stdout.len() }));
        }
        // Shown next to the working file as the editor read it, so invalid bytes are U+FFFD
        // here (not the escapes `run_git` uses for patches).
        let size = o.stdout.len();
        Ok(json!({ "missing": false, "binary": false, "content": String::from_utf8_lossy(&o.stdout), "size": size }))
    })
    .await
}

// ================================================================== markdown

#[derive(Deserialize)]
struct MdReq {
    text: String,
}

/// CommonMark + GFM tables/task lists/strikethrough. Raw HTML is shown as text and
/// script-capable URLs are neutralised, so previews of untrusted files are safe.
pub fn render_markdown(src: &str) -> String {
    use pulldown_cmark::{html, CowStr, Event, Options, Parser, Tag};
    let safe = |u: CowStr<'_>| -> CowStr<'static> {
        let l = u.trim().to_ascii_lowercase();
        if l.starts_with("javascript:") || l.starts_with("vbscript:") || (l.starts_with("data:") && !l.starts_with("data:image/")) {
            CowStr::Borrowed("#")
        } else {
            CowStr::Boxed(u.to_string().into_boxed_str())
        }
    };
    let opts = Options::ENABLE_TABLES | Options::ENABLE_TASKLISTS | Options::ENABLE_STRIKETHROUGH | Options::ENABLE_FOOTNOTES;
    let parser = Parser::new_ext(src, opts).map(|ev| match ev {
        Event::Html(t) | Event::InlineHtml(t) => Event::Text(t),
        Event::Start(Tag::Link { link_type, dest_url, title, id }) => Event::Start(Tag::Link { link_type, dest_url: safe(dest_url), title, id }),
        Event::Start(Tag::Image { link_type, dest_url, title, id }) => Event::Start(Tag::Image { link_type, dest_url: safe(dest_url), title, id }),
        e => e,
    });
    let mut out = String::with_capacity(src.len() * 3 / 2);
    html::push_html(&mut out, parser);
    out
}

async fn markdown(Json(r): Json<MdReq>) -> Response {
    blocking(move || Ok(json!({ "html": render_markdown(&r.text) }))).await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(sha: &str, parents: &[&str]) -> Row {
        Row { sha: sha.into(), parents: parents.iter().map(|x| x.to_string()).collect(), author: String::new(), email: String::new(), time: 0, subject: String::new(), wip: false, g: Graph::default() }
    }

    #[test]
    fn graph_merge() {
        // d = merge(b, c); b -> a; c -> a
        let mut rows = vec![row("d", &["b", "c"]), row("c", &["a"]), row("b", &["a"]), row("a", &[])];
        let lanes = layout_graph(&mut rows);
        assert_eq!(lanes, 2);
        assert_eq!(rows[0].g.idx, 0);
        assert_eq!(rows[1].g.idx, 1);
        assert_eq!(rows[2].g.idx, 0);
        assert_eq!(rows[3].g.idx, 0);
    }

    #[test]
    fn a_failed_log_is_never_an_empty_history() {
        let ok = |x: &str| Ok::<_, String>(x.to_string());
        let bad = |x: &str| Err::<String, _>(x.to_string());
        let none = |_: Retry| -> Result<String, String> { panic!("no retry expected") };
        assert_eq!(log_or_retry(ok("log"), true, false, none), Ok(("log".into(), None)));
        // One bad ref: HEAD's history, and what went wrong.
        let r = log_or_retry(bad("fatal: bad object origin/x"), true, false, |how| {
            assert_eq!(how, Retry::HeadOnly);
            ok("head")
        });
        assert_eq!(r, Ok(("head".into(), Some("fatal: bad object origin/x".into()))));
        // HEAD's own history cannot be read: an error.
        assert_eq!(log_or_retry(bad("a"), true, false, |_| bad("b")), Err("b".into()));
        assert_eq!(log_or_retry(bad("a"), false, false, none), Err("a".into()));
        // No commit yet: empty is right, and the other branches still show.
        assert_eq!(log_or_retry(bad("a"), false, true, none), Ok((String::new(), None)));
        let r = log_or_retry(bad("a"), true, true, |how| {
            assert_eq!(how, Retry::NoHead);
            ok("others")
        });
        assert_eq!(r, Ok(("others".into(), None)));
        assert_eq!(log_or_retry(bad("a"), true, true, |_| bad("b")), Ok((String::new(), Some("b".into()))));
    }

    #[test]
    fn status_parse() {
        let out = "# branch.oid abc\0# branch.head main\0# branch.ab +2 -1\x001 .M N... 100644 100644 100644 a b my file.txt\0? new.txt\0";
        let s = parse_status(out);
        assert_eq!(s.head.as_deref(), Some("main"));
        assert_eq!((s.ahead, s.behind), (2, 1));
        assert_eq!(s.unstaged[0].path, "my file.txt");
        assert!(s.unstaged[1].untracked);
    }

    #[test]
    fn review_rules() {
        let patch = "diff --git a/x.js b/x.js\n--- a/x.js\n+++ b/x.js\n@@ -0,0 +1,3 @@\n+const a = 1;\n+console.log(a);\n+const password = \"hunter22\";\n";
        let f = review_findings(patch);
        assert!(f.iter().any(|x| x.rule == "console-log" && x.line == 2));
        assert!(f.iter().any(|x| x.rule == "hardcoded-secret" && x.line == 3));
    }

    #[test]
    fn review_reads_odd_patches() {
        // A name with a space ends with a tab; a line "++ b" is code, not a file header.
        let patch = "diff --git a/my x.js b/my x.js\n--- a/my x.js\t\n+++ b/my x.js\t\n@@ -0,0 +1,3 @@\n+a\n+++ b\n+console.log(a);\ndiff --git a/y.js b/y.js\n--- a/y.js\n+++ b/y.js\n@@ -4 +4 @@\n-a\n+debugger\n";
        let f: Vec<_> = review_findings(patch).iter().map(|x| (x.path.clone(), x.line, x.rule)).collect();
        assert_eq!(f, vec![("my x.js".to_string(), 3, "console-log"), ("y.js".to_string(), 4, "debugger")]);
        let file = |st: &str, path: &str| ReviewFile { st: st.into(), path: path.into(), orig: None, add: 0, del: 0, binary: false };
        let f = secret_findings(&[file("A", "keys/a.pfx"), file("D", ".env"), file("A", ".env.example"), file("M", "a/.env")]);
        assert_eq!(f.iter().map(|x| x.path.as_str()).collect::<Vec<_>>(), ["keys/a.pfx", "a/.env"]);
    }

    #[test]
    fn combined_diffs_split_by_file() {
        let d = parse_diff("diff --cc a\n--- a/a\n+++ b/a\n@@@ -1,2 -3,2 +5,6 @@@ fn x\n++<<<<<<< HEAD\ndiff --cc b\n--- a/b\n+++ b/b\n@@@ -1 -1 +1,3 @@@\n++x\n");
        assert_eq!(d.hunks.len(), 2);
        assert_eq!((d.hunks[0].old, d.hunks[0].new), (1, 5));
        assert_eq!(d.hunks[0].lines, vec!["++<<<<<<< HEAD"]);
        assert_eq!(d.hunks[1].header, vec!["--- a/b", "+++ b/b"]);
    }

    #[test]
    fn partial_clone_remote_url() {
        let r = parse_refs("", "", "origin\thttps://x/y (fetch) [blob:none]\norigin\thttps://x/z (push)\n");
        assert_eq!(r.remote_names, vec!["origin"]);
        assert_eq!(r.remote_urls["origin"], "https://x/y");
    }

    #[test]
    fn diff_errors_keep_stderr() {
        assert_eq!(diff_result(128, "", "fatal: bad revision 'x'\n").err().as_deref(), Some("fatal: bad revision 'x'"));
        // no-index exit 1 = differences; empty output with exit 1 is just "no hunks"
        assert!(diff_result(1, "", "").unwrap().hunks.is_empty());
        let d = diff_result(1, "diff --git a/x b/x\n--- a/x\n+++ b/x\n@@ -1 +1 @@\n-a\n+b\n", "").unwrap();
        assert_eq!(d.hunks.len(), 1);
        assert_eq!(d.hunks[0].header.len(), 3);
        assert_eq!(d.hunks[0].lines, vec!["-a", "+b"]);
    }

    #[test]
    fn odd_hunk_heads_do_not_panic() {
        assert_eq!(parse_hunk_head("@@ -3,2 +5,4 @@ fn x"), (3, 5));
        assert_eq!(parse_hunk_head("@@ éé ñ"), (0, 0));
        assert_eq!(parse_hunk_head("@@"), (0, 0));
        let d = parse_diff("commit abc\n@@ é message line\n");
        assert_eq!((d.hunks.len(), d.hunks[0].old), (1, 0));
        // A malformed status record is skipped, not indexed.
        let s = parse_status("1 \0");
        assert!(s.staged.is_empty() && s.unstaged.is_empty());
    }

    #[test]
    fn revisions_are_not_options() {
        assert!(rev_arg("HEAD~1").is_ok());
        assert!(rev_arg("").is_ok());
        assert!(rev_arg("--output=/tmp/x").is_err());
        assert!(rev_arg(" -p").is_err());
    }

    #[test]
    fn sha256_ids() {
        assert!(is_oid(&"a".repeat(40)));
        assert!(is_oid(&"0f".repeat(32)));
        assert!(!is_oid(&"g".repeat(40)));
        assert!(!is_oid("abc"));
        let id = "1".repeat(64);
        let files = parse_name_status(&format!("{id}\0M\0a.txt\0"));
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].path, "a.txt");
    }

    #[test]
    fn md_is_safe() {
        let h = render_markdown("<script>x</script>\n\n[a](javascript:alert(1)) **b**");
        assert!(!h.contains("<script>"));
        assert!(h.contains("href=\"#\""));
        assert!(h.contains("<strong>b</strong>"));
    }
}
