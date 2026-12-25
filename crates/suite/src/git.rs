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
    // With `-U0`, merged hunks would carry context lines and wrong line ranges.
    "diff.interHunkContext=0",
    "diff.submodule=short",
    "column.ui=never",
    // Output is read as UTF-8, whatever encoding the user's log is set to.
    "i18n.logOutputEncoding=UTF-8",
    // `ext::<command>` remote URLs run a program; never allow them (also for submodules).
    "protocol.ext.allow=never",
];

/// Most stdout one git run may produce (a `log -p` of a huge history, `cat-file` of a big
/// blob); past it the process is killed instead of filling memory.
pub const MAX_STDOUT: usize = 256 << 20;
/// Stderr is kept up to this size (the rest is read and dropped so git never blocks on it).
const MAX_STDERR: usize = 1 << 20;

/// Bytes that are not valid UTF-8 are carried in a string as U+F780..U+F7FF (U+F700 + byte),
/// and turned back into the same bytes when the string is sent to git again
/// ([`encode_lossless`]). So a hunk of a file in a legacy 8-bit encoding (TCVN3, VNI,
/// Windows-1252…) shown by `/git/diff` can be staged byte-exact with `git apply`, where
/// U+FFFD replacement characters made the patch fail or, for added lines, wrote U+FFFD into
/// the index. Real characters in that private-use range are carried as escaped bytes too, so
/// the round trip is exact for every input.
///
/// Only the patch round trip uses it ([`run_git_patch`] output, `apply` input): elsewhere a
/// real U+F780..U+F7FF character (a Nerd Font icon in a commit message or a file name) would be
/// shown as three escapes, or typed into a commit message and written to git as a stray byte.
const ESC_BASE: u32 = 0xF700;

fn is_escape(c: char) -> bool {
    (ESC_BASE + 0x80..=ESC_BASE + 0xFF).contains(&(c as u32))
}

fn push_escaped(out: &mut String, bytes: &[u8]) {
    for &b in bytes {
        out.push(char::from_u32(ESC_BASE + b as u32).unwrap_or('\u{FFFD}'));
    }
}

fn push_valid(out: &mut String, s: &str) {
    if !s.contains(is_escape) {
        out.push_str(s);
        return;
    }
    for c in s.chars() {
        if is_escape(c) {
            push_escaped(out, c.encode_utf8(&mut [0; 4]).as_bytes());
        } else {
            out.push(c);
        }
    }
}

/// Git output as a string without losing bytes that are not UTF-8 (see [`ESC_BASE`]).
pub fn decode_lossless(bytes: Vec<u8>) -> String {
    let b = match String::from_utf8(bytes) {
        Ok(s) if !s.contains(is_escape) => return s,
        Ok(s) => s.into_bytes(),
        Err(e) => e.into_bytes(),
    };
    let mut out = String::with_capacity(b.len() + 16);
    let mut rest: &[u8] = &b;
    loop {
        match std::str::from_utf8(rest) {
            Ok(s) => {
                push_valid(&mut out, s);
                break;
            }
            Err(e) => {
                let (good, bad) = rest.split_at(e.valid_up_to());
                push_valid(&mut out, std::str::from_utf8(good).unwrap_or_default());
                let n = e.error_len().unwrap_or(bad.len()).max(1);
                push_escaped(&mut out, &bad[..n]);
                rest = &bad[n..];
            }
        }
    }
    out
}

/// The bytes a string from [`decode_lossless`] came from (UTF-8 for everything else).
pub fn encode_lossless(s: &str) -> Vec<u8> {
    if !s.contains(is_escape) {
        return s.as_bytes().to_vec();
    }
    let mut out = Vec::with_capacity(s.len());
    for c in s.chars() {
        if is_escape(c) {
            out.push((c as u32 - ESC_BASE) as u8);
        } else {
            out.extend_from_slice(c.encode_utf8(&mut [0; 4]).as_bytes());
        }
    }
    out
}

/// Reads `r` to the end, keeping at most `max` bytes. Returns the bytes and whether there was
/// more. With `drain` the rest is read and dropped; without it reading stops at the limit.
fn read_capped(r: &mut impl std::io::Read, max: usize, drain: bool) -> (Vec<u8>, bool) {
    let mut out = Vec::new();
    let mut buf = [0u8; 64 * 1024];
    let mut over = false;
    loop {
        match r.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                let room = max.saturating_sub(out.len());
                out.extend_from_slice(&buf[..n.min(room)]);
                if n > room {
                    over = true;
                    if !drain {
                        break;
                    }
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(_) => break,
        }
    }
    (out, over)
}

/// Raw result of one git run, for callers that need the bytes.
pub struct RawOut {
    pub code: i32,
    pub stdout: Vec<u8>,
    pub stderr: String,
    /// stdout passed `max_stdout`: git was killed and `stdout` holds the first bytes only.
    pub truncated: bool,
}

/// Runs git; stdout is UTF-8 with invalid bytes as U+FFFD, like any text shown to the user.
pub fn run_git(repo: &str, args: &[String], input: Option<&str>) -> std::io::Result<Out> {
    let o = run_git_full(repo, args, input)?;
    Ok(Out { code: o.code, stdout: String::from_utf8_lossy(&o.stdout).into_owned(), stderr: o.stderr })
}

/// [`run_git`] for a diff whose hunks go back to `git apply`: bytes that are not UTF-8 are
/// kept as escapes (see [`ESC_BASE`]).
pub fn run_git_patch(repo: &str, args: &[String]) -> std::io::Result<Out> {
    let o = run_git_full(repo, args, None)?;
    Ok(Out { code: o.code, stdout: decode_lossless(o.stdout), stderr: o.stderr })
}

fn run_git_full(repo: &str, args: &[String], input: Option<&str>) -> std::io::Result<RawOut> {
    let o = run_git_raw(repo, args, input, MAX_STDOUT)?;
    if o.truncated {
        return Err(std::io::Error::other(format!("git output is larger than {} MiB", MAX_STDOUT >> 20)));
    }
    Ok(o)
}

/// What is written to git's stdin: a patch for `git apply` (built from [`run_git_patch`]
/// hunks) gets its escaped bytes back; any other input (a commit message) is plain UTF-8.
fn stdin_bytes(args: &[String], input: &str) -> Vec<u8> {
    let apply = subcommand_index(args).is_ok_and(|i| args[i] == "apply");
    if apply {
        encode_lossless(input)
    } else {
        input.as_bytes().to_vec()
    }
}

/// [`run_git`] with the bytes of stdout, cut at `max_stdout` (git is then killed).
pub fn run_git_raw(repo: &str, args: &[String], input: Option<&str>, max_stdout: usize) -> std::io::Result<RawOut> {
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
        // `rebase -i` would otherwise start the user's `sequence.editor` (e.g. `code --wait`)
        // with no window and wait for it forever.
        .env("GIT_SEQUENCE_EDITOR", "true")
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
        let data = stdin_bytes(args, data);
        std::thread::spawn(move || {
            let _ = stdin.write_all(&data);
        });
    }
    let mut err_pipe = child.stderr.take();
    let err_reader = std::thread::spawn(move || err_pipe.as_mut().map(|p| read_capped(p, MAX_STDERR, true).0).unwrap_or_default());
    let (stdout, truncated) = match child.stdout.take() {
        Some(mut p) => read_capped(&mut p, max_stdout, false),
        None => (Vec::new(), false),
    };
    if truncated {
        let _ = child.kill();
    }
    let status = child.wait()?;
    let stderr = err_reader.join().unwrap_or_default();
    Ok(RawOut {
        code: if truncated { -1 } else { status.code().unwrap_or(-1) },
        stdout,
        stderr: String::from_utf8_lossy(&stderr).into_owned(),
        truncated,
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
/// (`--open-files-in-pager`), let `apply` write outside the work tree (`--unsafe-paths`) or put
/// the repository data anywhere on disk (`clone/init --separate-git-dir`).
const DENY_LONG: &[&str] = &[
    "exec",
    "upload-pack",
    "receive-pack",
    "ext-diff",
    "extcmd",
    "config",
    "config-env",
    "template",
    "separate-git-dir",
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
                return Err(format!("git: -c {kv} is not allowed"));
            }
            i += 2;
        } else if GLOBAL_FLAGS.contains(&a) {
            i += 1;
        } else if a.starts_with('-') {
            return Err(format!("git: option {a} is not allowed before the subcommand"));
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
            return Err(format!("git: option -{c} is not allowed"));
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
        Err(format!("git: merge strategy not allowed: {v}"))
    }
}

/// `git config`, accepted only in exact shapes, because git stops reading options at the first
/// non-option word: `config core.fsmonitor calc.exe --get` *writes* the key (with "--get" as a
/// value pattern), so a read flag anywhere is not enough.
///
/// * Reads: scope flags, then `--get | --get-all | --get-regexp | --get-urlmatch | -l | --list`
///   (or the 2.46 `get` / `list` subcommand), then only non-dash words (key, pattern).
/// * Writes: flags from a short list, then optionally `set` / `unset`, then `<key>` from a few
///   keys that cannot run programs and at most two non-dash words (value, value pattern). A bare
///   `<key>` is a read of that key.
fn check_config(rest: &[String]) -> Result<(), String> {
    const READ: &[&str] = &["--get", "--get-all", "--get-regexp", "--get-urlmatch", "--list", "-l"];
    const SCOPE: &[&str] = &["--local", "--global", "--system", "--worktree", "--show-origin", "--show-scope", "--name-only", "-z", "--null", "--includes", "--no-includes"];
    const WRITE_FLAGS: &[&str] = &["--local", "--global", "--worktree", "--add", "--unset", "--unset-all", "--replace-all"];
    const WRITE_KEYS: &[&str] = &[
        "user.name", "user.email", "pull.rebase", "pull.ff", "push.default", "push.autosetupremote", "init.defaultbranch", "core.autocrlf",
        "fetch.prune", "merge.ff", "rebase.autostash", "commit.gpgsign",
    ];
    let dash = |a: &String| a.starts_with('-');
    // Leading scope flags may precede either form.
    let lead = rest.iter().take_while(|a| SCOPE.contains(&a.as_str()) || WRITE_FLAGS.contains(&a.as_str())).count();
    let tail = &rest[lead..];
    let only_words = |w: &[String]| -> Result<(), String> {
        match w.iter().find(|a| dash(a)) {
            Some(a) => Err(format!("git: config option {a} is only allowed before the key")),
            None => Ok(()),
        }
    };
    // ---- reads
    if let Some(first) = tail.first() {
        let lead_scopes_only = rest[..lead].iter().all(|a| SCOPE.contains(&a.as_str()));
        if READ.contains(&first.as_str()) && lead_scopes_only {
            return only_words(&tail[1..]);
        }
        if (first == "get" || first == "list") && lead == 0 {
            // `git config get [--global] key`: options of the subcommand come before the words.
            let opts = tail[1..].iter().take_while(|a| SCOPE.contains(&a.as_str())).count();
            return only_words(&tail[1 + opts..]);
        }
    }
    // ---- writes
    for a in &rest[..lead] {
        if !WRITE_FLAGS.contains(&a.as_str()) {
            return Err(format!("git: config option {a} is not allowed here"));
        }
    }
    let mut words = tail;
    if let Some(w) = words.first().filter(|w| *w == "set" || *w == "unset") {
        if lead > 0 {
            return Err(format!("git: config {w} must come first"));
        }
        words = &words[1..];
        let opts = words.iter().take_while(|a| WRITE_FLAGS.contains(&a.as_str())).count();
        words = &words[opts..];
    }
    let Some(key) = words.first() else { return Err("git: config needs a key".into()) };
    if dash(key) {
        return Err(format!("git: config option {key} is not allowed"));
    }
    let values = &words[1..];
    only_words(values)?;
    if values.len() > 2 {
        return Err("git: too many config arguments".into());
    }
    if !WRITE_KEYS.contains(&key.to_ascii_lowercase().as_str()) {
        // A bare key with no flags and no value is a read.
        if lead == 0 && values.is_empty() && tail.first() == Some(key) {
            return Ok(());
        }
        return Err(format!("git: writing config {key} is not allowed"));
    }
    Ok(())
}

/// Options of `clone` / `init` that take the next argument as their value, so the positional
/// words (URL, target folder) can be told apart.
const CLONE_VALUE_LONG: &[&str] = &[
    "--origin", "--branch", "--depth", "--shallow-since", "--shallow-exclude", "--reference", "--reference-if-able", "--jobs", "--filter",
    "--server-option", "--bundle-uri", "--ref-format", "--revision", "--object-format", "--initial-branch",
];
const CLONE_VALUE_SHORT: &[&str] = &["-o", "-b", "-j"];

/// Positional words of a `clone` / `init` argument list (after the subcommand).
fn positionals(rest: &[String]) -> Vec<&str> {
    let mut out = Vec::new();
    let mut i = 0;
    let mut opts = true;
    while i < rest.len() {
        let a = rest[i].as_str();
        if opts && a == "--" {
            opts = false;
        } else if opts && a.starts_with('-') && a.len() > 1 {
            if CLONE_VALUE_LONG.contains(&a) || CLONE_VALUE_SHORT.contains(&a) {
                i += 1;
            }
        } else {
            out.push(a);
        }
        i += 1;
    }
    out
}

/// The folder `clone` / `init` creates must stay inside the folder the caller runs git in
/// (`repo`, the folder the user picked): a relative path, no "..", no drive, no colon. That is
/// stricter than a deny list of Startup / system folders, which can never be complete.
fn target_dir_ok(dir: &str) -> Result<(), String> {
    let b = dir.as_bytes();
    let bad = dir.is_empty()
        || b[0] == b'/'
        || b[0] == b'\\'
        || dir.contains(':')
        || dir.contains('\0')
        || dir.split(['/', '\\']).any(|c| c == "..");
    if bad {
        Err(format!("git: target folder must be inside the current folder: {dir}"))
    } else {
        Ok(())
    }
}

/// Folders git must never create a repository in, whatever the caller asks: Windows, Program
/// Files, ProgramData and every Startup folder (files there run at sign-in).
pub fn forbidden_repo_dir(repo: &str) -> bool {
    // Compared component by component: "C:\\.\Windows." is the Windows folder too.
    let norm = |s: &str| {
        let s = s.replace('/', "\\").to_lowercase();
        let s = s.strip_prefix("\\\\?\\").unwrap_or(&s);
        s.split('\\').map(|c| c.trim_end_matches(['.', ' '])).filter(|c| !c.is_empty()).collect::<Vec<_>>().join("\\")
    };
    let r = norm(repo);
    if r.contains("\\start menu\\programs\\startup") {
        return true;
    }
    let under = |base: &str| {
        let b = norm(base);
        !b.is_empty() && (r == b || r.starts_with(&format!("{b}\\")))
    };
    ["WINDIR", "SystemRoot", "ProgramFiles", "ProgramFiles(x86)", "ProgramW6432", "ProgramData"]
        .iter()
        .filter_map(|v| std::env::var(v).ok())
        .any(|b| under(&b))
}

/// Whether `clone` / `init` run in `repo` would create a repository in a forbidden folder:
/// the folder itself (links and ".." resolved) or a target below it (`init Windows/x` in C:\).
fn forbidden_target(repo: &str, rest: &[String]) -> bool {
    let real = std::fs::canonicalize(repo).map(|p| p.to_string_lossy().into_owned()).unwrap_or_else(|_| repo.to_string());
    forbidden_repo_dir(repo) || forbidden_repo_dir(&real) || positionals(rest).iter().any(|d| forbidden_repo_dir(&format!("{real}\\{d}")))
}

fn check_sub_args(sub: &str, rest: &[String], extra_deny: &[&str]) -> Result<(), String> {
    if sub == "config" {
        return check_config(rest);
    }
    // Every argument is checked, also after `--`: git takes a `--` that follows an option
    // with a value as that value and keeps reading options (`fetch -o -- --upload-pack=X .`).
    // A path that really is named like a denied option cannot be used through this API.
    for (i, a) in rest.iter().enumerate() {
        let next = rest.get(i + 1).map(String::as_str);
        if a.len() >= 5 && a.is_char_boundary(5) && a[..5].eq_ignore_ascii_case("ext::") {
            return Err("git: ext:: remotes are not allowed".into());
        }
        if a.starts_with("--") {
            if let Some(d) = long_denied(a, DENY_LONG).or_else(|| long_denied(a, extra_deny)) {
                return Err(format!("git: option {d} is not allowed"));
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
    match sub {
        "clone" => {
            // Every word after the first: the value of an abbreviated or clustered option
            // (`--dep 1 url dir`, `-qb dev url dir`) is counted as a word and shifts the target.
            for dir in positionals(rest).iter().skip(1) {
                target_dir_ok(dir)?;
            }
        }
        "init" => {
            for dir in positionals(rest) {
                target_dir_ok(dir)?;
            }
        }
        _ => {}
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
        return Err(format!("git: subcommand not allowed: {sub}"));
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
    if let Ok(i) = subcommand_index(&r.args) {
        if matches!(r.args[i].as_str(), "clone" | "init") && forbidden_target(&r.repo, &r.args[i + 1..]) {
            return err(StatusCode::BAD_REQUEST, "git: cannot create a repository in a system or Startup folder");
        }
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
            &["config", "user.email", "a@b.c"],
            &["config", "--global", "user.name", "A B"],
            &["diff", "--no-color", "--no-index", "--", "NUL", "a.txt"],
            &["config", "user.name"],
            &["config", "--global", "--get", "user.name"],
            &["config", "get", "--global", "user.name"],
            &["config", "--get-regexp", "^user\\."],
            &["config", "--unset", "user.email"],
            &["config", "set", "user.name", "A B"],
            &["add", "--", "a.txt"],
            &["clone", "https://example.com/a.git", "sub/dir"],
            &["clone", "--origin", "up", "C:/src/local-repo", "copy"],
            &["init", "newrepo"],
            &["init", "-b", "main"],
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
    fn reviewed_bypasses_refused() {
        // 1) git stops reading options at the first word: these write the key.
        for a in [
            &["config", "core.fsmonitor", "calc.exe", "--get"][..],
            &["config", "user.name", "--get"],
            &["config", "core.pager", "evil", "-l"],
            &["config", "core.pager", "evil", "--list"],
            &["config", "core.fsmonitor", "calc.exe", "--get-all"],
            &["config", "--global", "core.fsmonitor", "calc.exe", "--get"],
            &["config", "--get", "user.name", "--global"],
            &["config", "get", "user.name", "--file=x"],
            &["config", "user.name", "x", "--file=y"],
            &["config", "--add", "core.fsmonitor", "evil"],
            &["config", "set", "--global", "core.pager", "evil"],
            &["config", "user.name", "a", "b", "c"],
            &["config", "--edit"],
            &["config"],
        ] {
            assert!(!ok(a), "config bypass should be refused: {a:?}");
        }
        // 2) a `--` taken as an option value does not end option parsing.
        for a in [
            &["fetch", "-o", "--", "--upload-pack=X", "."][..],
            &["fetch", "--", "--upload-pack=X"],
            &["push", "--", "--receive-pack=X"],
            &["clone", "-o", "--", "-u", "X", "u"],
            &["clone", "--", "ext::sh -c evil"],
            &["rebase", "--onto", "--", "--exec=X"],
            &["commit", "-m", "--", "--template=/tmp/hooks"],
            &["apply", "--", "--unsafe-paths"],
            &["init", "--", "--template=/tmp/hooks"],
        ] {
            assert!(!ok(a), "option after -- should be refused: {a:?}");
        }
        // 3) clone / init stay inside the current folder.
        for a in [
            &["clone", "--separate-git-dir=C:/x", "https://example.com/a.git"][..],
            &["clone", "--separate-git-dir", "C:/x", "https://example.com/a.git"],
            &["clone", "--sep=C:/x", "https://example.com/a.git"],
            &["init", "--separate-git-dir", "/tmp/x"],
            &["clone", "https://example.com/a.git", "C:/Users/me/AppData/Roaming/Microsoft/Windows/Start Menu/Programs/Startup/x"],
            &["clone", "https://example.com/a.git", "/etc/x"],
            &["clone", "https://example.com/a.git", "..\\..\\x"],
            &["clone", "https://example.com/a.git", "a/../../x"],
            &["clone", "https://example.com/a.git", "\\\\server\\share\\x"],
            &["clone", "-b", "dev", "https://example.com/a.git", "D:x"],
            &["init", "C:/Windows/x"],
            &["init", "../x"],
            &["init", "--", "/x"],
            // The value of an abbreviated / clustered option must not hide the target.
            &["clone", "--dep", "1", "repo", "C:/evil"],
            &["clone", "-qb", "dev", "repo", "../x"],
            &["init", "-qb", "main", "../x"],
        ] {
            assert!(!ok(a), "target outside the folder should be refused: {a:?}");
        }
    }

    #[test]
    fn system_folders_are_not_repo_targets() {
        assert!(forbidden_repo_dir("C:\\Users\\me\\AppData\\Roaming\\Microsoft\\Windows\\Start Menu\\Programs\\Startup"));
        assert!(forbidden_repo_dir("C:/ProgramData/Microsoft/Windows/Start Menu/Programs/StartUp/x"));
        if let Ok(w) = std::env::var("WINDIR") {
            assert!(forbidden_repo_dir(&w));
            assert!(forbidden_repo_dir(&format!("{w}\\System32")));
            assert!(!forbidden_repo_dir(&format!("{w}-not")));
            assert!(forbidden_repo_dir(&format!("\\\\?\\{w}\\.\\x")));
            assert!(forbidden_repo_dir(&format!("{w}.\\x")));
            if let Some((root, name)) = w.rsplit_once('\\') {
                assert!(forbidden_target(&format!("{root}\\"), &v(&[&format!("{name}/x")])));
            }
        }
        assert!(!forbidden_repo_dir("D:\\src\\project"));
        assert_eq!(positionals(&v(&["-b", "dev", "--depth", "1", "u", "d"])), vec!["u", "d"]);
        assert_eq!(positionals(&v(&["--", "-x"])), vec!["-x"]);
    }

    #[test]
    fn errors_are_english() {
        for a in [&["x"][..], &["config", "core.pager", "x"], &["fetch", "--upload-pack=x"], &["-C", "x", "status"], &["merge", "-s", "evil"]] {
            let e = check_exec_args(&v(a)).unwrap_err();
            assert!(e.is_ascii(), "{e}");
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
    fn output_round_trips_bytes() {
        // Valid UTF-8 is passed through untouched.
        assert_eq!(decode_lossless("Tiếng Việt\n".as_bytes().to_vec()), "Tiếng Việt\n");
        // Windows-1252 / TCVN3 bytes and a cut UTF-8 sequence survive the trip.
        for bytes in [
            &b"caf\xe9 \xff\xfe\n+line \xc3"[..],
            b"\xe1\xba",
            b"ok",
            b"",
            "\u{F7A0} real private-use char".as_bytes(),
            b"\xef\x9e\xa0\x80",
        ] {
            let s = decode_lossless(bytes.to_vec());
            assert_eq!(encode_lossless(&s), bytes, "{s:?}");
        }
        let s = decode_lossless(b"caf\xe9".to_vec());
        assert_eq!(s, "caf\u{F7E9}");
        assert_eq!(encode_lossless("plain é"), "plain é".as_bytes());
    }

    #[test]
    fn only_patches_are_byte_escaped() {
        // A Nerd Font icon in a commit message stays the same character.
        let icon = "fix \u{F7A0} build";
        assert_eq!(stdin_bytes(&v(&["commit", "-F", "-"]), icon), icon.as_bytes());
        assert_eq!(stdin_bytes(&v(&["-c", "core.editor=true", "commit", "--amend", "-F", "-"]), icon), icon.as_bytes());
        // A hunk of a Windows-1252 file goes back to git as the original bytes.
        let patch = decode_lossless(b"+caf\xe9\n".to_vec());
        assert_eq!(stdin_bytes(&v(&["apply", "--cached", "-"]), &patch), b"+caf\xe9\n");
        assert_eq!(stdin_bytes(&v(&["--no-pager", "apply", "-R", "-"]), &patch), b"+caf\xe9\n");
    }

    #[test]
    fn capped_reads() {
        let (b, over) = read_capped(&mut &b"0123456789"[..], 4, true);
        assert_eq!((b.as_slice(), over), (&b"0123"[..], true));
        let (b, over) = read_capped(&mut &b"0123"[..], 4, false);
        assert_eq!((b.as_slice(), over), (&b"0123"[..], false));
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
