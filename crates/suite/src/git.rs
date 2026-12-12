//! Git API for the Fork-like Git client. Runs the system `git` executable; output is parsed in the UI.
//!
//! `/git/exec` runs what the UI asks for, but only after [`check_exec_args`]: a fixed set of
//! git subcommands, no global options except a few harmless `-c` settings, and none of the
//! options that make git run another program or write a file of the caller's choosing.

use crate::{err, AppState};
use axum::{http::StatusCode, response::IntoResponse, response::Response, routing::post, Json, Router};
use serde::Deserialize;
use serde_json::json;
use std::io::Write;
use std::process::{Command, Stdio};

pub fn routes() -> Router<AppState> {
    Router::new().route("/git/exec", post(exec)).route("/git/toplevel", post(toplevel))
}

#[derive(Deserialize)]
struct ExecReq {
    repo: String,
    args: Vec<String>,
    /// Optional data written to git's stdin (e.g. a patch for `git apply --cached -`).
    #[serde(default)]
    input: Option<String>,
}

pub struct Out {
    pub code: i32,
    pub stdout: String,
    pub stderr: String,
}

/// Settings every git run gets, so output the UI parses (status, diffs, patches for
/// `git apply`) does not depend on the user's git config. User `-c` options are restricted
/// by [`check_exec_args`], so these cannot be overridden from `/git/exec`.
const BASE_CONFIG: &[&str] = &[
    "core.quotepath=false",
    "core.pager=cat",
    "color.ui=false",
    "color.diff=false",
    "color.branch=false",
    "color.status=false",
    "color.grep=false",
    "color.showBranch=false",
    "color.interactive=false",
    "color.remote=false",
    "color.push=false",
    "color.advice=false",
    "color.transport=false",
    "diff.noprefix=false",
    "diff.mnemonicPrefix=false",
    "diff.srcPrefix=a/",
    "diff.dstPrefix=b/",
    "diff.relative=false",
    "diff.suppressBlankEmpty=false",
    "log.showSignature=false",
    // `ext::<command>` remote URLs run a program; never allow them (also for submodules).
    "protocol.ext.allow=never",
];

pub fn run_git(repo: &str, args: &[String], input: Option<&str>) -> std::io::Result<Out> {
    let mut cmd = Command::new("git");
    cmd.current_dir(repo);
    for c in BASE_CONFIG {
        cmd.arg("-c").arg(c);
    }
    cmd.args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_OPTIONAL_LOCKS", "0")
        // Untranslated, stable messages for the UI's error parsing.
        .env("LC_ALL", "C")
        .env_remove("LANGUAGE")
        // No pager and no interactive editor: there is no terminal to show them in.
        .env("GIT_PAGER", "cat")
        .env("PAGER", "cat")
        .env("GIT_EDITOR", "true")
        // `repo` decides the repository, not variables inherited from a parent git process.
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .stdin(if input.is_some() { Stdio::piped() } else { Stdio::null() })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    let mut child = cmd.spawn()?;
    if let (Some(data), Some(mut stdin)) = (input, child.stdin.take()) {
        let data = data.to_string();
        std::thread::spawn(move || {
            let _ = stdin.write_all(data.as_bytes());
        });
    }
    let o = child.wait_with_output()?;
    Ok(Out {
        code: o.status.code().unwrap_or(-1),
        stdout: String::from_utf8_lossy(&o.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&o.stderr).into_owned(),
    })
}

// ================================================================== argument checks

/// Subcommands `/git/exec` may run. Not here on purpose: anything that starts other programs
/// or tools (difftool, mergetool, bisect, submodule, lfs, help, instaweb, maintenance,
/// filter-branch, send-email, credential, daemon), writes files outside the repository
/// (archive, format-patch, bundle) or searches with a pager (grep).
const SUBCOMMANDS: &[&str] = &[
    "add", "annotate", "apply", "blame", "branch", "cat-file", "check-attr", "check-ignore", "check-ref-format", "checkout",
    "cherry", "cherry-pick", "clean", "clone", "commit", "config", "count-objects", "describe", "diff", "diff-files",
    "diff-index", "diff-tree", "fetch", "for-each-ref", "fsck", "gc", "init", "log", "ls-files", "ls-remote", "ls-tree",
    "merge", "merge-base", "mv", "name-rev", "pull", "push", "range-diff", "rebase", "reflog", "remote", "reset", "restore",
    "rev-list", "rev-parse", "revert", "rm", "shortlog", "show", "show-branch", "show-ref", "stash", "status", "switch",
    "symbolic-ref", "tag", "version", "whatchanged",
];

/// Long options refused for every subcommand (also as git's accepted abbreviations).
/// They run a program (`--exec`, `--upload-pack`, `--receive-pack`, `--ext-diff`, `--extcmd`),
/// set config in a new repository (`clone --config`), install hooks (`--template`), write a
/// file (`--output`, `--output-directory`, `apply --build-fake-ancestor`), open a pager
/// (`--open-files-in-pager`) or let `apply` write outside the work tree (`--unsafe-paths`).
const DENY_LONG: &[&str] = &[
    "exec",
    "upload-pack",
    "receive-pack",
    "ext-diff",
    "extcmd",
    "config",
    "config-env",
    "template",
    "output",
    "output-directory",
    "open-files-in-pager",
    "unsafe-paths",
    "build-fake-ancestor",
];

/// Extra long options `/git/diff` refuses: they change the diff text the UI parses and
/// turns back into patches for `git apply`.
const DIFF_DENY_LONG: &[&str] = &[
    "color", "color-words", "color-moved", "word-diff", "word-diff-regex", "no-prefix", "src-prefix", "dst-prefix", "line-prefix",
    "relative", "textconv",
];

/// `-c key=value` before the subcommand: only settings that cannot start a program.
fn global_config_ok(kv: &str) -> bool {
    let Some((key, value)) = kv.split_once('=') else { return false };
    let key = key.trim().to_ascii_lowercase();
    match key.as_str() {
        // The UI passes `-c core.editor=true` to `rebase/merge --continue`.
        "core.editor" | "sequence.editor" => matches!(value, "true" | ":"),
        "core.quotepath" | "core.autocrlf" | "core.safecrlf" | "user.name" | "user.email" | "commit.gpgsign" | "tag.gpgsign" | "merge.ff"
        | "merge.conflictstyle" | "pull.rebase" | "pull.ff" | "push.default" | "push.autosetupremote" | "init.defaultbranch"
        | "diff.noprefix" | "diff.mnemonicprefix" | "diff.renames" | "diff.algorithm" | "rebase.autostash" | "rebase.autosquash"
        | "rebase.updaterefs" | "fetch.prune" => true,
        _ => key.starts_with("color.") || key.starts_with("advice."),
    }
}

/// Global options allowed before the subcommand besides `-c`.
const GLOBAL_FLAGS: &[&str] = &["--no-pager", "-P", "--literal-pathspecs", "--no-optional-locks", "--no-replace-objects"];

/// Index of the subcommand in `args`, after checking the global options in front of it.
fn subcommand_index(args: &[String]) -> Result<usize, String> {
    let mut i = 0;
    while i < args.len() {
        let a = args[i].as_str();
        if a == "-c" {
            let kv = args.get(i + 1).map(String::as_str).unwrap_or("");
            if !global_config_ok(kv) {
                return Err(format!("git: không cho phép -c {kv}"));
            }
            i += 2;
        } else if GLOBAL_FLAGS.contains(&a) {
            i += 1;
        } else if a.starts_with('-') {
            return Err(format!("git: không cho phép tuỳ chọn {a} trước lệnh con"));
        } else {
            return Ok(i);
        }
    }
    Err("no git arguments".into())
}

/// Whether `--name[=value]` names one of `deny` (git accepts any unambiguous prefix of a
/// long option, so a prefix of a denied name is refused too).
fn long_denied(arg: &str, deny: &[&str]) -> Option<String> {
    let name = arg.strip_prefix("--")?.split('=').next().unwrap_or("").to_ascii_lowercase();
    if name.is_empty() {
        return None;
    }
    deny.iter().find(|d| d.starts_with(name.as_str())).map(|d| format!("--{d}"))
}

/// Walks a short-option cluster (`-abc`, `-bvalue`) like git does. Letters in `deny` are
/// refused; a letter in `takes_value` ends the cluster (the rest, or the next argument, is
/// its value), which is returned with the letter so callers can check it.
fn short_cluster(arg: &str, next: Option<&str>, deny: &[char], takes_value: &[char]) -> Result<Option<(char, String)>, String> {
    let Some(body) = arg.strip_prefix('-').filter(|b| !b.is_empty() && !b.starts_with('-')) else { return Ok(None) };
    for (pos, c) in body.char_indices() {
        if deny.contains(&c) {
            return Err(format!("git: không cho phép tuỳ chọn -{c}"));
        }
        if takes_value.contains(&c) {
            let rest = &body[pos + c.len_utf8()..];
            let v = if rest.is_empty() { next.unwrap_or("").to_string() } else { rest.to_string() };
            return Ok(Some((c, v)));
        }
    }
    Ok(None)
}

const STRATEGIES: &[&str] = &["ort", "recursive", "resolve", "octopus", "ours", "subtree"];

fn strategy_ok(v: &str) -> Result<(), String> {
    if STRATEGIES.contains(&v) {
        Ok(())
    } else {
        Err(format!("git: merge strategy không được phép: {v}"))
    }
}

/// `git config`: reading anything is fine; writing only a few keys that cannot run programs
/// (core.pager, core.sshCommand, alias.*, credential.helper… are refused).
fn check_config(rest: &[String]) -> Result<(), String> {
    const READ: &[&str] = &["--get", "--get-all", "--get-regexp", "--get-urlmatch", "--list", "-l", "get", "list"];
    const WRITE_FLAGS: &[&str] = &["--local", "--global", "--worktree", "--add", "--unset", "--unset-all", "--replace-all"];
    const WRITE_KEYS: &[&str] = &[
        "user.name", "user.email", "pull.rebase", "pull.ff", "push.default", "push.autosetupremote", "init.defaultbranch", "core.autocrlf",
        "fetch.prune", "merge.ff", "rebase.autostash", "commit.gpgsign",
    ];
    let opts_end = rest.iter().position(|a| a == "--").unwrap_or(rest.len());
    if rest[..opts_end].iter().any(|a| a == "--edit" || a == "-e" || a.starts_with("--ed")) {
        return Err("git: không cho phép git config --edit".into());
    }
    // Flags anywhere; `get` / `list` (git 2.46 syntax) only as the first word.
    let first_word = rest.iter().find(|a| !a.starts_with('-')).map(String::as_str);
    if rest.iter().any(|a| a.starts_with('-') && READ.contains(&a.as_str())) || matches!(first_word, Some("get" | "list")) {
        return Ok(());
    }
    for a in rest.iter().filter(|a| a.starts_with('-') && *a != "--") {
        if !WRITE_FLAGS.contains(&a.as_str()) {
            return Err(format!("git: không cho phép git config {a}"));
        }
    }
    let mut positional = rest.iter().filter(|a| !a.starts_with('-'));
    let mut key = positional.next().map(String::as_str).unwrap_or("");
    if key == "set" || key == "unset" {
        key = positional.next().map(String::as_str).unwrap_or("");
    }
    if key.is_empty() {
        return Err("git: thiếu khoá cho git config".into());
    }
    if !WRITE_KEYS.contains(&key.to_ascii_lowercase().as_str()) {
        return Err(format!("git: không cho phép ghi cấu hình {key}"));
    }
    Ok(())
}

fn check_sub_args(sub: &str, rest: &[String], extra_deny: &[&str]) -> Result<(), String> {
    if sub == "config" {
        return check_config(rest);
    }
    // After `--` git reads only paths.
    let end = rest.iter().position(|a| a == "--").unwrap_or(rest.len());
    let opts = &rest[..end];
    for (i, a) in opts.iter().enumerate() {
        let next = opts.get(i + 1).map(String::as_str);
        if a.len() >= 5 && a[..5].eq_ignore_ascii_case("ext::") {
            return Err("git: không cho phép remote dạng ext::".into());
        }
        if a.starts_with("--") {
            if let Some(d) = long_denied(a, DENY_LONG).or_else(|| long_denied(a, extra_deny)) {
                return Err(format!("git: không cho phép tuỳ chọn {d}"));
            }
            if matches!(sub, "merge" | "pull" | "rebase" | "cherry-pick" | "revert") {
                if let Some(v) = a.strip_prefix("--strategy=") {
                    strategy_ok(v)?;
                } else if a == "--strategy" {
                    strategy_ok(next.unwrap_or(""))?;
                }
            }
            continue;
        }
        let picked = match sub {
            // clone: -u <upload-pack>, -c <key=value> (config of the new repository)
            "clone" => short_cluster(a, next, &['u', 'c'], &['o', 'b', 'j'])?,
            "ls-remote" => short_cluster(a, next, &['u'], &['o'])?,
            // rebase: -x <command>
            "rebase" => short_cluster(a, next, &['x'], &['s', 'X', 'C'])?,
            "merge" | "pull" => short_cluster(a, next, &[], &['s', 'X', 'm', 'F'])?,
            _ => None,
        };
        if let (Some(('s', v)), "rebase" | "merge" | "pull") = (picked, sub) {
            strategy_ok(&v)?;
        }
    }
    Ok(())
}

/// Validates `/git/exec` arguments. Allowed: optional global `-c` settings from a small list
/// (e.g. `-c core.editor=true`) and `--no-pager`, then one of [`SUBCOMMANDS`] with any
/// arguments except those in [`DENY_LONG`], per-command dangerous short options
/// (`clone -u/-c`, `ls-remote -u`, `rebase -x`), non-built-in merge strategies, `ext::` URLs
/// and `git config` writes outside a few safe keys.
pub fn check_exec_args(args: &[String]) -> Result<(), String> {
    let i = subcommand_index(args)?;
    let sub = args[i].as_str();
    if !SUBCOMMANDS.contains(&sub) {
        return Err(format!("git: lệnh con không được phép: {sub}"));
    }
    check_sub_args(sub, &args[i + 1..], &[])
}

/// Validates `/git/diff` arguments: `diff` or `show` first, then the same checks as
/// `/git/exec` plus no options that change the diff format ([`DIFF_DENY_LONG`]).
pub fn check_diff_args(args: &[String]) -> Result<(), String> {
    let sub = args.first().map(String::as_str).unwrap_or("");
    if sub != "diff" && sub != "show" {
        return Err("only diff/show".into());
    }
    check_sub_args(sub, &args[1..], DIFF_DENY_LONG)
}

/// Adds `--no-ext-diff` after a `diff`/`show`/`log` subcommand so `diff.external` and
/// gitattributes diff drivers never run.
pub fn harden_exec(args: Vec<String>) -> Vec<String> {
    let Ok(i) = subcommand_index(&args) else { return args };
    if !matches!(args[i].as_str(), "diff" | "show" | "log") {
        return args;
    }
    let mut out = args;
    out.insert(i + 1, "--no-ext-diff".into());
    out
}

/// `/git/diff` arguments with the options that keep its output a plain, applicable patch:
/// no external diff, no colour, no textconv filters (and no signature for `show`).
pub fn harden_diff(args: Vec<String>) -> Vec<String> {
    let mut out = Vec::with_capacity(args.len() + 4);
    let mut it = args.into_iter();
    let Some(sub) = it.next() else { return out };
    let show = sub == "show";
    out.push(sub);
    out.extend(["--no-ext-diff", "--no-color", "--no-textconv"].map(String::from));
    if show {
        out.push("--no-show-signature".into());
    }
    out.extend(it);
    out
}

async fn exec(Json(r): Json<ExecReq>) -> Response {
    if r.args.is_empty() {
        return err(StatusCode::BAD_REQUEST, "no git arguments");
    }
    if let Err(e) = check_exec_args(&r.args) {
        return err(StatusCode::BAD_REQUEST, e);
    }
    let args = harden_exec(r.args);
    let res = tokio::task::spawn_blocking(move || run_git(&r.repo, &args, r.input.as_deref())).await;
    match res {
        Ok(Ok(o)) => Json(json!({ "code": o.code, "stdout": o.stdout, "stderr": o.stderr })).into_response(),
        Ok(Err(e)) => err(StatusCode::BAD_REQUEST, format!("cannot run git: {e}")),
        Err(e) => err(StatusCode::INTERNAL_SERVER_ERROR, e),
    }
}

#[derive(Deserialize)]
struct TopReq {
    path: String,
}

/// Returns the repository root containing `path`, or null.
async fn toplevel(Json(r): Json<TopReq>) -> Response {
    let res = tokio::task::spawn_blocking(move || run_git(&r.path, &["rev-parse".into(), "--show-toplevel".into()], None)).await;
    let top = match res {
        Ok(Ok(o)) if o.code == 0 => Some(o.stdout.trim().to_string()),
        _ => None,
    };
    Json(json!({ "toplevel": top })).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(a: &[&str]) -> Vec<String> {
        a.iter().map(|s| s.to_string()).collect()
    }
    fn ok(a: &[&str]) -> bool {
        check_exec_args(&v(a)).is_ok()
    }

    #[test]
    fn ui_commands_pass() {
        for a in [
            &["status", "--porcelain=v2", "--branch", "-z", "-uall"][..],
            &["log", "--grep", "fix", "--format=%H", "-n", "50"],
            &["log", "--grep=fix", "-i", "--all"],
            &["branch", "--set-upstream-to=origin/main", "main"],
            &["branch", "-u", "origin/main"],
            &["apply", "--cached", "--whitespace=nowarn", "-"],
            &["apply", "--cached", "-R", "--whitespace=nowarn", "-"],
            &["apply", "-R", "--whitespace=nowarn", "-"],
            &["reset", "--soft", "HEAD~1"],
            &["reset", "--hard", "abc123"],
            &["-c", "core.editor=true", "rebase", "--continue"],
            &["-c", "core.editor=true", "merge", "--no-edit", "--ff-only", "feature"],
            &["commit", "--amend", "-F", "-"],
            &["commit", "--no-edit"],
            &["push", "-u", "origin", "HEAD"],
            &["push", "--force-with-lease"],
            &["push", "origin", "--delete", "refs/tags/v1"],
            &["pull", "--rebase"],
            &["pull", "--ff-only"],
            &["fetch", "--all", "--prune"],
            &["fetch", ".", "origin/main:main"],
            &["clone", "https://example.com/a.git", "a"],
            &["clone", "-b", "dev", "--depth", "1", "https://example.com/a.git"],
            &["stash", "push", "-u", "-m", "wip"],
            &["stash", "pop", "stash@{0}"],
            &["checkout", "--track", "origin/x"],
            &["checkout", "--ours", "--", "a.txt"],
            &["restore", "--staged", "--", "a.txt"],
            &["clean", "-f", "--", "x"],
            &["rm", "--cached", "-r", "-q", "--", "x"],
            &["remote", "add", "origin", "git@github.com:a/b.git"],
            &["remote", "set-url", "origin", "https://example.com/a.git"],
            &["tag", "-a", "v1", "-m", "release", "HEAD"],
            &["rebase", "-i", "--autosquash", "main"],
            &["rebase", "--onto", "main", "a", "b"],
            &["merge", "-s", "ours", "x"],
            &["merge", "-Xtheirs", "x"],
            &["cherry-pick", "-x", "abc"],
            &["revert", "--no-edit", "-m", "1", "abc"],
            &["rev-parse", "--abbrev-ref", "HEAD"],
            &["init"],
            &["config", "--get", "user.name"],
            &["config", "--list"],
            &["config", "get", "user.name"],
            &["config", "user.name", "--get"],
            &["config", "user.email", "a@b.c"],
            &["config", "--global", "user.name", "A B"],
            &["diff", "--no-color", "--no-index", "--", "NUL", "a.txt"],
            // after `--` everything is a path
            &["add", "--", "--output=x"],
        ] {
            assert!(ok(a), "should pass: {a:?} -> {:?}", check_exec_args(&v(a)));
        }
    }

    #[test]
    fn program_runners_refused() {
        for a in [
            &["-c", "core.pager=sh -c evil", "log"][..],
            &["-c", "alias.x=!evil", "x"],
            &["-c", "core.sshCommand=evil", "fetch"],
            &["-c", "core.editor=vim", "commit"],
            &["-c", "core.fsmonitor=evil", "status"],
            &["-c", "credential.helper=!evil", "push"],
            &["-c"],
            &["--exec-path=/tmp", "status"],
            &["-C", "/tmp", "status"],
            &["--git-dir=/tmp/x", "status"],
            &["--config-env=core.pager=X", "log"],
            &["-p", "log"],
            &["difftool"],
            &["mergetool"],
            &["bisect", "run", "evil"],
            &["submodule", "foreach", "evil"],
            &["archive", "--remote=x", "HEAD"],
            &["format-patch", "-o", "/tmp", "HEAD~1"],
            &["grep", "-O", "x"],
            &["help", "-w", "log"],
            &["x"],
            &["fetch", "--upload-pack=evil", "origin"],
            &["fetch", "--upload-p=evil", "origin"],
            &["pull", "--upload-pack", "evil"],
            &["ls-remote", "--upload-pack=evil", "origin"],
            &["ls-remote", "-u", "evil", "origin"],
            &["clone", "--upload-pack=evil", "u"],
            &["clone", "-u", "evil", "u"],
            &["clone", "-qu", "evil", "u"],
            &["clone", "-c", "core.fsmonitor=evil", "u"],
            &["clone", "--config", "core.fsmonitor=evil", "u"],
            &["clone", "--template=/tmp/hooks", "u"],
            &["clone", "ext::sh -c evil", "d"],
            &["clone", "EXT::sh -c evil", "d"],
            &["fetch", "ext::sh -c evil"],
            &["remote", "add", "x", "ext::sh -c evil"],
            &["init", "--template", "/tmp/hooks"],
            &["push", "--receive-pack=evil"],
            &["push", "--exec=evil"],
            &["rebase", "--exec", "evil", "main"],
            &["rebase", "-x", "evil", "main"],
            &["rebase", "-ix", "evil", "main"],
            &["rebase", "--exec=evil", "main"],
            &["rebase", "-s", "../../evil", "main"],
            &["merge", "-sevil", "x"],
            &["merge", "--strategy=evil", "x"],
            &["pull", "--strategy", "evil"],
            &["cherry-pick", "--strategy=evil", "abc"],
            &["log", "--output=/tmp/x"],
            &["log", "--out=/tmp/x"],
            &["diff", "--output", "/tmp/x"],
            &["show", "--ext-diff", "HEAD"],
            &["apply", "--unsafe-paths", "-"],
            &["apply", "--build-fake-ancestor=/tmp/x", "-"],
            &["config", "core.pager", "evil"],
            &["config", "alias.x", "!evil"],
            &["config", "--file", ".git/config", "core.pager", "evil"],
            &["config", "-f", "user.name", "core.pager", "evil"],
            &["config", "--edit"],
            &["config", "core.pager", "list"],
            &["config", "core.pager", "get"],
            &["config", "set", "core.sshCommand", "evil"],
        ] {
            assert!(!ok(a), "should be refused: {a:?}");
        }
    }

    #[test]
    fn diff_args() {
        assert!(check_diff_args(&v(&["diff", "--cached", "-M", "--", "a"])).is_ok());
        assert!(check_diff_args(&v(&["show", "--format=", "abc", "--", "a"])).is_ok());
        assert!(check_diff_args(&v(&["diff", "--no-index", "--", "/dev/null", "a"])).is_ok());
        assert!(check_diff_args(&v(&["log", "-p"])).is_err());
        assert!(check_diff_args(&v(&["diff", "--output=/tmp/x"])).is_err());
        assert!(check_diff_args(&v(&["diff", "--no-prefix"])).is_err());
        assert!(check_diff_args(&v(&["diff", "--color=always"])).is_err());
        assert!(check_diff_args(&v(&["diff", "--word-diff"])).is_err());
        assert!(check_diff_args(&v(&["diff", "--textconv"])).is_err());
        assert_eq!(
            harden_diff(v(&["show", "--format=", "abc"])),
            v(&["show", "--no-ext-diff", "--no-color", "--no-textconv", "--no-show-signature", "--format=", "abc"])
        );
        assert_eq!(harden_diff(v(&["diff", "--", "a"])), v(&["diff", "--no-ext-diff", "--no-color", "--no-textconv", "--", "a"]));
    }

    #[test]
    fn exec_hardening() {
        assert_eq!(harden_exec(v(&["diff", "HEAD"])), v(&["diff", "--no-ext-diff", "HEAD"]));
        assert_eq!(harden_exec(v(&["--no-pager", "log", "-p"])), v(&["--no-pager", "log", "--no-ext-diff", "-p"]));
        assert_eq!(harden_exec(v(&["status"])), v(&["status"]));
    }

    #[test]
    fn abbreviations() {
        assert_eq!(long_denied("--upl=x", DENY_LONG).as_deref(), Some("--upload-pack"));
        assert!(long_denied("--output-indicator-new=x", DENY_LONG).is_none());
        assert!(long_denied("--onto", DENY_LONG).is_none());
        assert!(long_denied("--continue", DENY_LONG).is_none());
        assert!(long_denied("--tags", DENY_LONG).is_none());
        assert!(long_denied("--rebase", DENY_LONG).is_none());
        assert!(long_denied("--unset-upstream", DENY_LONG).is_none());
    }
}
