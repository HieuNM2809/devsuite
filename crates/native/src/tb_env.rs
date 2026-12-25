//! Tiện ích → Môi trường: an environment inspector for developers.
//!
//! - The environment variables of the DevSuite process, each with where it comes from: the user's
//!   variables (HKCU\Environment), the machine's (HKLM\...\Session Manager\Environment), both, or
//!   only this process. Read-only: the registry is opened with KEY_READ and never written.
//!   Values whose names look like secrets (KEY, TOKEN, SECRET, PASSWORD, PWD) are masked until the
//!   eye is clicked.
//! - PATH, one entry per row, flagged when the folder is missing, repeats an earlier entry, or has
//!   commands that an earlier entry shadows.
//! - "which": every match of a command along PATH with PATHEXT, the one Windows runs marked.
//! - Installed developer tools found on PATH with their `--version`, run off the UI thread with a
//!   timeout.
//!
//! - Copy one variable, or every shown one, as PowerShell, cmd or bash commands.
//!
//! Read-only by default. The one exception is the user's own PATH (HKCU\Environment\Path): the
//! PATH editor works on a draft (reorder, add, drop duplicates and missing folders), and nothing is
//! written until the user has seen the diff and confirmed it. Before writing, the registry value
//! is read again (it must not have changed meanwhile) and the old value is saved to a backup file.
//! Never written during a screenshot run, never by the tests. The user's variables can also be
//! exported to a .env file and imported from one: an import shows every change (new, changed,
//! same, skipped; nothing is removed, PATH is left to the editor) and writes only the confirmed
//! rows, after a backup .env of the old values of those rows (the newest five backups are kept).
//! Names that change how other programs run (NODE_OPTIONS, PATHEXT…) start unticked, with a
//! warning. Everything else goes through
//! Windows' own dialog (rundll32 sysdm.cpl,EditEnvironmentVariables).
//! The machine PATH (HKLM) is shown read-only with the editor's flags (missing, duplicate).

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::Duration;

// ============================== logic (no egui) ==============================

/// Name parts that mark a variable's value as a secret.
pub const SECRET_MARKS: [&str; 5] = ["KEY", "TOKEN", "SECRET", "PASSWORD", "PWD"];
/// What a hidden secret shows: always the same length, so it does not give the real one away.
pub const MASK: &str = "••••••••••";
/// Windows' PATHEXT when the variable is missing.
const DEFAULT_PATHEXT: &str = ".COM;.EXE;.BAT;.CMD;.VBS;.VBE;.JS;.JSE;.WSF;.WSH;.MSC";
/// Variables Windows builds from the system value followed by the user's, instead of letting the
/// user's replace the system's.
const MERGED_VARS: [&str; 3] = ["PATH", "LIBPATH", "OS2LIBPATH"];

/// More name parts that mark a secret anywhere in the name.
const SECRET_MARKS_MORE: [&str; 2] = ["PASS", "CREDENTIAL"];

pub fn is_secret(name: &str) -> bool {
    let u = name.to_uppercase();
    // The shell's working folder (Git Bash, MSYS), not a password.
    if matches!(u.as_str(), "PWD" | "OLDPWD") {
        return false;
    }
    if SECRET_MARKS.iter().chain(SECRET_MARKS_MORE.iter()).any(|m| u.contains(m)) {
        return true;
    }
    // Marks that are only one when they are a whole part of the name (between `_`, `-`, `.`):
    // GITHUB_PAT but not PATH, SENTRY_DSN, DB_CONN / CONNECTION_STRING, AUTH / OAUTH_… but not
    // GIT_AUTHOR_NAME.
    u.split(|c: char| !c.is_ascii_alphanumeric()).any(|part| {
        part == "PAT"
            || part.ends_with("DSN")
            || part.starts_with("CONN")
            || part.ends_with("CONN")
            || ((part.starts_with("AUTH") || part.starts_with("OAUTH")) && !(part.starts_with("AUTHOR") && !part.starts_with("AUTHORIZ")))
    })
}

/// A value holding a URL with credentials in it (`scheme://user:pass@host`).
pub fn has_url_credentials(value: &str) -> bool {
    let mut rest = value;
    while let Some(i) = rest.find("://") {
        let after = &rest[i + 3..];
        let end = after.find(|c: char| c == '/' || c == '?' || c == '#' || c.is_whitespace() || c == ';' || c == '"' || c == '\'').unwrap_or(after.len());
        let authority = &after[..end];
        if let Some(at) = authority.rfind('@') {
            let userinfo = &authority[..at];
            if let Some(colon) = userinfo.find(':') {
                if colon + 1 < userinfo.len() {
                    return true;
                }
            }
        }
        rest = after;
    }
    false
}

/// A variable to mask: its name looks like a secret, or its value carries URL credentials.
pub fn is_secret_var(name: &str, value: &str) -> bool {
    is_secret(name) || has_url_credentials(value)
}

/// The value as the list shows it: masked for a secret that is not revealed (an empty value stays
/// empty, so "set but empty" still reads as such).
pub fn shown_value<'a>(name: &str, value: &'a str, reveal: bool) -> &'a str {
    if !reveal && !value.is_empty() && is_secret_var(name, value) {
        MASK
    } else {
        value
    }
}

/// Does a variable match the search? Names always count; a hidden secret's value does not, so
/// typing into the search box cannot probe a masked value.
pub fn var_matches(name: &str, value: &str, query: &str, reveal: bool) -> bool {
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        return true;
    }
    if name.to_lowercase().contains(&q) {
        return true;
    }
    (reveal || !is_secret_var(name, value)) && value.to_lowercase().contains(&q)
}

/// Splits a PATH value at `;`, as Windows does: quotes keep a `;` inside an entry and are dropped,
/// blanks around entries are trimmed, empty entries are skipped.
pub fn split_path(s: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut quoted = false;
    let mut push = |cur: &mut String| {
        let e = cur.trim();
        if !e.is_empty() {
            out.push(e.to_string());
        }
        cur.clear();
    };
    for c in s.chars() {
        match c {
            '"' => quoted = !quoted,
            ';' if !quoted => push(&mut cur),
            _ => cur.push(c),
        }
    }
    push(&mut cur);
    out
}

/// A folder in the form two PATH entries are compared in: lower case, backslashes, no trailing
/// backslash (except a drive root like `c:\`).
pub fn norm_dir(s: &str) -> String {
    let mut n = s.trim().trim_matches('"').replace('/', "\\").to_lowercase();
    while n.len() > 3 && n.ends_with('\\') {
        n.pop();
    }
    if n.len() == 2 && n.ends_with(':') {
        n.push('\\');
    }
    n
}

/// For each entry, the index of the earlier entry it repeats (None for a first occurrence).
pub fn duplicates(entries: &[String]) -> Vec<Option<usize>> {
    let mut first: HashMap<String, usize> = HashMap::new();
    entries
        .iter()
        .enumerate()
        .map(|(i, e)| {
            let k = norm_dir(e);
            match first.get(&k) {
                Some(&j) => Some(j),
                None => {
                    first.insert(k, i);
                    None
                }
            }
        })
        .collect()
}

/// PATHEXT as lower-case extensions with their dot, in order, without repeats.
pub fn parse_pathext(s: Option<&str>) -> Vec<String> {
    let s = s.filter(|s| !s.trim().is_empty()).unwrap_or(DEFAULT_PATHEXT);
    let mut out: Vec<String> = Vec::new();
    for e in s.split(';') {
        let e = e.trim().to_lowercase();
        if e.is_empty() {
            continue;
        }
        let e = if e.starts_with('.') { e } else { format!(".{e}") };
        if !out.contains(&e) {
            out.push(e);
        }
    }
    out
}

/// The lower-case extension (with its dot) of a file name, if it has one.
fn ext_of(name: &str) -> Option<String> {
    let dot = name.rfind('.')?;
    if dot == 0 || name[dot..].contains(['\\', '/']) {
        return None;
    }
    Some(name[dot..].to_lowercase())
}

/// A file name Windows runs as a command: its extension is in PATHEXT.
pub fn is_command(name: &str, pathext: &[String]) -> bool {
    ext_of(name).is_some_and(|e| pathext.contains(&e))
}

/// For each PATH entry, the commands in it that an earlier entry shadows: (file name, index of the
/// entry whose command wins). `listing` holds the file names in each entry's folder; repeated
/// entries (`dup` Some) are skipped, since every one of their commands would count.
pub fn shadowed(listing: &[Vec<String>], dup: &[Option<usize>], pathext: &[String]) -> Vec<Vec<(String, usize)>> {
    let mut winner: HashMap<String, usize> = HashMap::new();
    let mut out = Vec::with_capacity(listing.len());
    for (i, files) in listing.iter().enumerate() {
        let mut hidden = Vec::new();
        if dup.get(i).copied().flatten().is_none() {
            let mut files: Vec<&String> = files.iter().filter(|f| is_command(f, pathext)).collect();
            files.sort_by_key(|f| f.to_lowercase());
            for f in files {
                let stem = f[..f.rfind('.').unwrap_or(f.len())].to_lowercase();
                match winner.get(&stem) {
                    Some(&w) if w != i => hidden.push((f.clone(), w)),
                    Some(_) => {}
                    None => {
                        winner.insert(stem, i);
                    }
                }
            }
        }
        out.push(hidden);
    }
    out
}

/// A file a command name resolves to.
#[derive(Clone, Debug, PartialEq)]
pub struct Hit {
    pub path: PathBuf,
    /// The PATH entry it was found in (None for a name given with a folder).
    pub dir_index: Option<usize>,
    /// Windows runs it by that name (its extension is in PATHEXT). A bare `npm` next to `npm.cmd`
    /// is a shell script for Git Bash: listed, but not what cmd runs.
    pub runnable: bool,
}

/// Every file `cmd` resolves to along `dirs`, in the order Windows tries them: folder by folder,
/// and in each folder the name as typed (when it already has a PATHEXT extension) then the name
/// with each PATHEXT extension. Repeated folders are searched once. The first runnable hit is the
/// one that runs.
pub fn which(cmd: &str, dirs: &[String], pathext: &[String], exists: impl Fn(&Path) -> bool) -> Vec<Hit> {
    let cmd = cmd.trim().trim_matches('"');
    if cmd.is_empty() {
        return Vec::new();
    }
    let in_folder = |dir: &Path, idx: Option<usize>, out: &mut Vec<Hit>| {
        let own = is_command(cmd, pathext);
        let mut cands: Vec<(PathBuf, bool)> = vec![(dir.join(cmd), own)];
        for e in pathext {
            cands.push((dir.join(format!("{cmd}{e}")), true));
        }
        for (path, runnable) in cands {
            if exists(&path) && !out.iter().any(|h| h.path == path) {
                out.push(Hit { path, dir_index: idx, runnable });
            }
        }
    };
    let mut out = Vec::new();
    if cmd.contains(['\\', '/']) {
        in_folder(Path::new(""), None, &mut out);
        return out;
    }
    let mut seen = HashSet::new();
    for (i, d) in dirs.iter().enumerate() {
        if seen.insert(norm_dir(d)) {
            in_folder(Path::new(d), Some(i), &mut out);
        }
    }
    out
}

/// Expands `%NAME%` references with `lookup`, as ExpandEnvironmentStrings does: unknown names and
/// lone `%` stay as they are.
pub fn expand_env(s: &str, lookup: impl Fn(&str) -> Option<String>) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(a) = rest.find('%') {
        out.push_str(&rest[..a]);
        let after = &rest[a + 1..];
        match after.find('%') {
            Some(b) if b > 0 => {
                let name = &after[..b];
                match lookup(name) {
                    Some(v) => {
                        out.push_str(&v);
                        rest = &after[b + 1..];
                    }
                    None => {
                        out.push('%');
                        out.push_str(name);
                        rest = &after[b..];
                    }
                }
            }
            _ => {
                out.push('%');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

/// Still holds a `%NAME%` after expansion: which folder it means is not known.
pub fn has_reference(s: &str) -> bool {
    expand_env(s, |_| Some(String::new())) != s
}

/// The value of `%name%` for a PATH entry: the user's stored variables first, then the machine's,
/// then this process (whose own copy is as old as DevSuite's start). References inside a stored
/// value are followed `depth` levels.
pub fn stored_lookup(name: &str, user: &[RegVal], sys: &[RegVal], process: &dyn Fn(&str) -> Option<String>, depth: u8) -> Option<String> {
    let hit = if MERGED_VARS.iter().any(|m| m.eq_ignore_ascii_case(name)) { None } else { user.iter().chain(sys).find(|r| r.name.eq_ignore_ascii_case(name)) };
    match hit {
        // A value that names itself (`TOOLS=%TOOLS%\x`) means the one from before.
        Some(r) if r.expand && depth > 0 => Some(expand_env(&r.value, |n| if n.eq_ignore_ascii_case(name) { process(n) } else { stored_lookup(n, user, sys, process, depth - 1) })),
        Some(r) => Some(r.value.clone()),
        None => process(name),
    }
}
/// How many levels of `%NAME%` inside stored values are followed.
const REF_DEPTH: u8 = 4;

/// The drive or server a folder is on (`c:`, `\\server`): folders there wait for the same disk.
fn root_of(dir: &str) -> String {
    let d = norm_dir(dir);
    match d.strip_prefix(r"\\") {
        Some(rest) => format!(r"\\{}", rest.split('\\').next().unwrap_or("")),
        None => d.chars().take(2).collect(),
    }
}

/// A shell to copy variables for.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Shell {
    PowerShell,
    Cmd,
    Bash,
}

impl Shell {
    pub fn label(self) -> &'static str {
        match self {
            Shell::PowerShell => "PowerShell",
            Shell::Cmd => "cmd",
            Shell::Bash => "bash",
        }
    }
}

/// The command that sets `name` to `value` in `sh`, or None when that shell cannot (a bash name
/// with `(`, a cmd value over several lines). cmd has no way to write a `"` or a `%` that is safe
/// to paste: a quote ends the quoted part (what follows could run), `%NAME%` is expanded.
pub fn export_line(sh: Shell, name: &str, value: &str) -> Option<String> {
    if name.is_empty() || name.contains('=') {
        return None;
    }
    match sh {
        Shell::PowerShell => {
            // Curly single quotes end the string in PowerShell too: each is doubled.
            let v = crate::terminal::ps_single(value);
            if name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
                Some(format!("$env:{name} = '{v}'"))
            } else if !name.contains(['{', '}', '`']) {
                Some(format!("${{env:{name}}} = '{v}'"))
            } else {
                None
            }
        }
        Shell::Cmd => (!value.contains(['\n', '\r', '"', '%']) && !name.contains(['\n', '\r', '"', '%', '&', '|', '<', '>', '^'])).then(|| format!("set \"{name}={value}\"")),
        Shell::Bash => {
            let ok = name.chars().next().is_some_and(|c| c.is_ascii_alphabetic() || c == '_') && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
            ok.then(|| format!("export {name}='{}'", value.replace('\'', r"'\''")))
        }
    }
}

/// The commands for every variable, one per line, and how many could not be written for `sh`.
pub fn export_block(sh: Shell, vars: &[(&str, &str)]) -> (String, usize) {
    let mut out = Vec::new();
    let mut skipped = 0;
    for (n, v) in vars {
        match export_line(sh, n, v) {
            Some(l) => out.push(l),
            None => skipped += 1,
        }
    }
    let nl = if sh == Shell::Bash { "\n" } else { "\r\n" };
    (out.join(nl), skipped)
}

/// The variables as one JSON object, indented (for "env" in launch.json, a test fixture).
pub fn env_json(vars: &[(&str, &str)]) -> String {
    let map: serde_json::Map<String, serde_json::Value> = vars.iter().map(|(n, v)| (n.to_string(), serde_json::Value::from(*v))).collect();
    serde_json::to_string_pretty(&map).unwrap_or_default()
}

/// A PATH value from entries: joined with `;`, an entry holding a `;` in quotes.
pub fn join_path(entries: &[String]) -> String {
    entries.iter().map(|e| if e.contains(';') { format!("\"{e}\"") } else { e.clone() }).collect::<Vec<_>>().join(";")
}

/// A folder typed or pasted into the PATH editor: blanks trimmed, quotes dropped (a `"` inside
/// an entry would break how PATH is split; join_path adds quotes again where a `;` needs them).
pub fn clean_entry(s: &str) -> String {
    s.replace('"', "").trim().to_string()
}

/// What the editor knows about an entry of the draft.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct EditFlags {
    /// The folder (after `%NAME%` expansion) does not exist.
    pub missing: bool,
    /// The same folder as an earlier entry of the draft.
    pub dup_of: Option<usize>,
    /// Already in the system PATH (searched before the user's, so this entry does nothing).
    pub in_system: bool,
    /// Not known yet whether the folder exists.
    pub unknown: bool,
    /// Holds a `%NAME%` no variable gives a value for: not the same as a missing folder.
    pub unresolved: bool,
}

/// `is_dir` answers with a `bool`, or with an `Option<bool>` (None: not known yet).
pub fn edit_flags<E: Into<Option<bool>>>(entries: &[String], system: &[String], expand: impl Fn(&str) -> String, is_dir: impl Fn(&str) -> E) -> Vec<EditFlags> {
    let sys: HashSet<String> = system.iter().map(|s| norm_dir(&expand(s))).collect();
    let dirs: Vec<String> = entries.iter().map(|e| expand(e)).collect();
    let dups = duplicates(&dirs);
    dirs.iter()
        .zip(dups)
        .map(|(d, dup_of)| {
            let there: Option<bool> = is_dir(d).into();
            let unresolved = there != Some(true) && has_reference(d);
            EditFlags { missing: there == Some(false) && !unresolved, dup_of, in_system: sys.contains(&norm_dir(d)), unknown: there.is_none() && !unresolved, unresolved }
        })
        .collect()
}

/// The draft without repeated folders (the first of each kept).
pub fn drop_duplicates(entries: &[String], expand: impl Fn(&str) -> String) -> Vec<String> {
    let dirs: Vec<String> = entries.iter().map(|e| expand(e)).collect();
    entries.iter().zip(duplicates(&dirs)).filter(|(_, d)| d.is_none()).map(|(e, _)| e.clone()).collect()
}

/// Where the entry selected in `old` is in `new` (the same text), or None when it is gone.
pub fn moved_selection(old: &[String], new: &[String], sel: Option<usize>) -> Option<usize> {
    let e = old.get(sel?)?;
    new.iter().position(|x| x == e)
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum DiffKind {
    Same,
    Added,
    Removed,
    /// Still there, at another place in the order.
    Moved,
}

/// The change from `old` to `new` as a list in the new order, removed entries where they were.
/// Entries compare as folders (case, slashes). An entry that only changed place is `Moved`.
pub fn path_diff(old: &[String], new: &[String]) -> Vec<(DiffKind, String)> {
    let (a, b): (Vec<String>, Vec<String>) = (old.iter().map(|s| norm_dir(s)).collect(), new.iter().map(|s| norm_dir(s)).collect());
    // Longest common subsequence.
    let (n, m) = (a.len(), b.len());
    let mut lcs = vec![vec![0u32; m + 1]; n + 1];
    for i in (0..n).rev() {
        for j in (0..m).rev() {
            lcs[i][j] = if a[i] == b[j] { lcs[i + 1][j + 1] + 1 } else { lcs[i + 1][j].max(lcs[i][j + 1]) };
        }
    }
    let mut out = Vec::new();
    let (mut i, mut j) = (0, 0);
    while i < n || j < m {
        if i < n && j < m && a[i] == b[j] {
            out.push((DiffKind::Same, new[j].clone()));
            i += 1;
            j += 1;
        } else if j < m && (i == n || lcs[i][j + 1] >= lcs[i + 1][j]) {
            out.push((DiffKind::Added, new[j].clone()));
            j += 1;
        } else {
            out.push((DiffKind::Removed, old[i].clone()));
            i += 1;
        }
    }
    // An entry both removed and added was moved: keep it once, at its new place.
    let removed: Vec<String> = out.iter().filter(|(k, _)| *k == DiffKind::Removed).map(|(_, s)| norm_dir(s)).collect();
    let added: Vec<String> = out.iter().filter(|(k, _)| *k == DiffKind::Added).map(|(_, s)| norm_dir(s)).collect();
    out.retain(|(k, s)| !(*k == DiffKind::Removed && added.contains(&norm_dir(s))));
    for (k, s) in out.iter_mut() {
        if *k == DiffKind::Added && removed.contains(&norm_dir(s)) {
            *k = DiffKind::Moved;
        }
    }
    out
}

// ---------- .env export / import of the user's variables ----------

/// A name a .env line can carry: not empty, no blanks, control characters, `=`, `#` or quotes.
pub fn dotenv_name_ok(name: &str) -> bool {
    !name.is_empty() && !name.chars().any(|c| c.is_whitespace() || c.is_control() || matches!(c, '=' | '#' | '"' | '\'' | '`'))
}

/// A value as written in a .env file: bare when that is unambiguous, in single quotes (taken
/// literally) when it can be, else in double quotes with `\\`, `\"`, `\n`, `\r` escaped.
pub fn dotenv_quote(v: &str) -> String {
    let plain = !v.is_empty() && !v.starts_with(char::is_whitespace) && !v.ends_with(char::is_whitespace) && !v.contains(['#', '"', '\'', '\n', '\r', '`', '$']) && !v.contains(' ');
    if plain {
        return v.to_string();
    }
    if !v.contains(['\'', '\n', '\r']) {
        return format!("'{v}'");
    }
    let mut out = String::with_capacity(v.len() + 2);
    out.push('"');
    for c in v.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            _ => out.push(c),
        }
    }
    out.push('"');
    out
}

/// The variables as .env text (one `NAME=value` per line, `\n` breaks), and how many names could
/// not be written.
pub fn to_dotenv(vars: &[(&str, &str)]) -> (String, usize) {
    let mut out = String::new();
    let mut skipped = 0;
    for (n, v) in vars {
        if !dotenv_name_ok(n) {
            skipped += 1;
            continue;
        }
        out.push_str(n);
        out.push('=');
        out.push_str(&dotenv_quote(v));
        out.push('\n');
    }
    (out, skipped)
}

/// A plain variable name (`[A-Za-z_][A-Za-z0-9_.-]*`).
fn plain_name(name: &str) -> bool {
    name.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_') && name.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-'))
}

/// Only blanks or a comment after a closing quote.
fn quote_ends(rest: &str) -> bool {
    let r = rest.trim_start();
    r.is_empty() || r.starts_with('#')
}

/// [`parse_dotenv_ex`] without the doubtful names.
pub fn parse_dotenv(text: &str) -> (Vec<(String, String)>, Vec<(usize, String)>) {
    let (pairs, bad, _) = parse_dotenv_ex(text);
    (pairs, bad)
}

/// Reads .env text: `NAME=value` or `export NAME=value`, `#` comments and blank lines skipped.
/// Values may be bare (trimmed, a ` #` starts a comment), in single quotes (literal) or in double
/// quotes (`\n`, `\r`, `\t`, `\"`, `\\` escapes; other backslashes kept); both may span lines. Gives
/// the pairs in file order, the lines (1-based) that could not be read, and the names (upper case)
/// read after a quote that never closes: those lines may be pieces of the quoted value.
#[allow(clippy::type_complexity)] // Three plain lists.
pub fn parse_dotenv_ex(text: &str) -> (Vec<(String, String)>, Vec<(usize, String)>, HashSet<String>) {
    let text = text.trim_start_matches('\u{feff}');
    let lines: Vec<&str> = text.lines().collect();
    let mut out = Vec::new();
    let mut bad = Vec::new();
    let mut doubtful = HashSet::new();
    let mut open_quote = false;
    let mut i = 0;
    while i < lines.len() {
        let no = i + 1;
        let raw = lines[i].trim();
        i += 1;
        if raw.is_empty() || raw.starts_with('#') {
            continue;
        }
        let raw = raw.strip_prefix("export ").map(str::trim_start).unwrap_or(raw);
        let Some(eq) = raw.find('=') else {
            bad.push((no, raw.to_string()));
            continue;
        };
        let name = raw[..eq].trim();
        if !dotenv_name_ok(name) || (open_quote && !plain_name(name)) {
            bad.push((no, raw.to_string()));
            continue;
        }
        let rest = raw[eq + 1..].trim_start();
        let value = if let Some(body) = rest.strip_prefix('\'') {
            let resume = i;
            let mut src = body;
            let mut val = String::new();
            let closed = loop {
                if let Some(e) = src.find('\'') {
                    val.push_str(&src[..e]);
                    // On a later line, text after the quote means it opens another value.
                    break i == resume || quote_ends(&src[e + 1..]);
                }
                val.push_str(src);
                if i >= lines.len() {
                    break false;
                }
                val.push('\n');
                src = lines[i];
                i += 1;
            };
            if !closed {
                bad.push((no, raw.to_string()));
                open_quote = true;
                i = resume;
                continue;
            }
            val
        } else if let Some(body) = rest.strip_prefix('"') {
            // Collect up to the closing quote, across lines if needed. An unclosed quote must not
            // swallow the rest of the file: the lines after it are read again as their own pairs.
            let resume = i;
            let mut src = body.to_string();
            let mut val = String::new();
            let mut closed = false;
            let mut stop = false;
            loop {
                let mut chars = src.chars().peekable();
                while let Some(c) = chars.next() {
                    match c {
                        '\\' => match chars.next() {
                            Some('n') => val.push('\n'),
                            Some('r') => val.push('\r'),
                            Some('t') => val.push('\t'),
                            Some('"') => val.push('"'),
                            Some('\\') => val.push('\\'),
                            Some(o) => {
                                val.push('\\');
                                val.push(o);
                            }
                            None => val.push('\\'),
                        },
                        '"' => {
                            closed = i == resume || quote_ends(&chars.collect::<String>());
                            stop = true;
                            break;
                        }
                        _ => val.push(c),
                    }
                }
                if stop || i >= lines.len() {
                    break;
                }
                val.push('\n');
                src = lines[i].to_string();
                i += 1;
            }
            if !closed {
                bad.push((no, raw.to_string()));
                open_quote = true;
                i = resume;
                continue;
            }
            val
        } else {
            let v = match rest.find(" #").or_else(|| rest.find("\t#")) {
                Some(c) => &rest[..c],
                None => rest,
            };
            v.trim().to_string()
        };
        if open_quote {
            doubtful.insert(name.to_uppercase());
        }
        out.push((name.to_string(), value));
    }
    (out, bad, doubtful)
}

#[derive(Clone, Debug, PartialEq)]
pub enum ImportKind {
    New,
    /// Holds the value stored now.
    Change(String),
    /// Removes the variable; holds the value stored now. Never made by a .env file.
    Delete(String),
    Same,
    /// Not written, with the reason.
    Skip(&'static str),
}

impl ImportKind {
    /// Whether the registry is changed by such a row.
    fn writes(&self) -> bool {
        matches!(self, ImportKind::New | ImportKind::Change(_) | ImportKind::Delete(_))
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct ImportRow {
    pub name: String,
    pub value: String,
    pub kind: ImportKind,
    /// Written as REG_EXPAND_SZ (the stored value is, or the new one has a `%NAME%`).
    pub expand: bool,
}

/// What importing `parsed` into the user's variables `current` would do, one row per name (a
/// name given twice: the last value wins). Nothing is removed. PATH is left to the PATH editor.
pub fn import_plan(current: &[RegVal], parsed: &[(String, String)]) -> Vec<ImportRow> {
    let cur: HashMap<String, &RegVal> = current.iter().map(|r| (r.name.to_uppercase(), r)).collect();
    let mut last: HashMap<String, usize> = HashMap::new();
    for (i, (n, _)) in parsed.iter().enumerate() {
        last.insert(n.to_uppercase(), i);
    }
    let mut out = Vec::new();
    for (i, (n, v)) in parsed.iter().enumerate() {
        let key = n.to_uppercase();
        if last.get(&key) != Some(&i) {
            continue;
        }
        let has_ref = expand_env(v, |_| Some(String::new())) != *v;
        let (kind, expand) = if MERGED_VARS.contains(&key.as_str()) {
            (ImportKind::Skip("PATH chỉ sửa bằng trình sửa PATH"), false)
        } else if !dotenv_name_ok(n) {
            (ImportKind::Skip("Tên biến không hợp lệ"), false)
        } else if v.contains('\0') {
            // The registry would keep only the text before it.
            (ImportKind::Skip("Giá trị chứa ký tự NUL"), false)
        } else {
            match cur.get(&key) {
                Some(r) if r.value == *v => (ImportKind::Same, r.expand),
                Some(r) => (ImportKind::Change(r.value.clone()), r.expand || has_ref),
                None => (ImportKind::New, has_ref),
            }
        };
        // Keep the stored spelling of an existing name.
        let name = cur.get(&key).map_or_else(|| n.clone(), |r| r.name.clone());
        out.push(ImportRow { name, value: v.clone(), kind, expand });
    }
    out.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    out
}

/// Variables that change how other programs start or what code they load (a project's .env
/// with `NODE_OPTIONS=--require …` would run that file in every Node process). An import lists
/// them unticked, with a warning.
const RISKY_VARS: &[&str] = &[
    "NODE_OPTIONS", "NODE_PATH", "PATHEXT", "COMSPEC", "PSMODULEPATH", "PSEXECUTIONPOLICYPREFERENCE", "PYTHONSTARTUP", "PYTHONPATH", "PYTHONHOME", "PYTHONUSERBASE",
    "JAVA_TOOL_OPTIONS", "_JAVA_OPTIONS", "JDK_JAVA_OPTIONS", "CLASSPATH", "GIT_SSH", "GIT_SSH_COMMAND", "GIT_ASKPASS", "SSH_ASKPASS", "GIT_EXEC_PATH", "GIT_PROXY_COMMAND",
    "GIT_EDITOR", "GIT_PAGER", "GIT_TEMPLATE_DIR", "EDITOR", "VISUAL", "PAGER", "BASH_ENV", "ENV", "PROMPT_COMMAND", "PERL5OPT", "PERL5LIB", "PERLLIB", "RUBYOPT", "RUBYLIB",
    "LD_PRELOAD", "LD_LIBRARY_PATH", "DYLD_INSERT_LIBRARIES", "DOTNET_STARTUP_HOOKS", "COR_ENABLE_PROFILING", "RUSTC_WRAPPER", "RUSTC", "CARGO_BUILD_RUSTC_WRAPPER",
    "SYSTEMROOT", "WINDIR", "PROGRAMFILES", "PROGRAMDATA", "APPDATA", "LOCALAPPDATA", "USERPROFILE",
];
/// Name prefixes of the same kind (git's config by environment, .NET profilers, npm's config).
const RISKY_PREFIXES: &[&str] = &["GIT_CONFIG", "COR_PROFILER", "CORECLR_", "COMPLUS_", "NPM_CONFIG_"];

/// Whether `name` is one of the variables that change how other programs run (RISKY_VARS).
pub fn risky_var(name: &str) -> bool {
    let n = name.trim().to_uppercase();
    RISKY_VARS.contains(&n.as_str()) || RISKY_PREFIXES.iter().any(|p| n.starts_with(p))
}

/// Whether an import row starts ticked: it would write something, and its name is not risky.
pub fn import_default_pick(r: &ImportRow) -> bool {
    r.kind.writes() && !risky_var(&r.name)
}

/// The change of one user variable, for the same review as an import. `value` None: delete it;
/// `add`: a new one, which must not exist yet. The Err is a message id.
pub fn var_change(current: &[RegVal], name: &str, value: Option<&str>, add: bool) -> Result<ImportRow, &'static str> {
    let name = name.trim();
    let was = current.iter().find(|v| v.name.eq_ignore_ascii_case(name));
    if MERGED_VARS.contains(&name.to_uppercase().as_str()) {
        return Err("PATH chỉ sửa bằng trình sửa PATH");
    }
    let Some(value) = value else {
        let w = was.ok_or("Biến không còn trong registry. Đọc lại (F5).")?;
        return Ok(ImportRow { name: w.name.clone(), value: String::new(), kind: ImportKind::Delete(w.value.clone()), expand: w.expand });
    };
    if add && was.is_some() {
        return Err("Đã có biến tên này. Đóng ô này rồi sửa biến đó.");
    }
    if was.is_none() && !dotenv_name_ok(name) {
        return Err("Tên biến không hợp lệ");
    }
    if value.is_empty() {
        return Err("Giá trị trống. Muốn bỏ biến thì dùng Xoá.");
    }
    if value.contains('\0') {
        return Err("Giá trị chứa ký tự NUL");
    }
    // A REG_EXPAND_SZ stays one, also when its last `%NAME%` went.
    let expand = was.is_some_and(|w| w.expand) || expand_env(value, |_| Some(String::new())) != value;
    let kind = match was {
        Some(w) if w.value == value => ImportKind::Same,
        Some(w) => ImportKind::Change(w.value.clone()),
        None => ImportKind::New,
    };
    Ok(ImportRow { name: was.map_or(name, |w| w.name.as_str()).to_string(), value: value.to_string(), kind, expand })
}

/// File names of the .env import backups start with this.
const IMPORT_BACKUP_PREFIX: &str = "native-env-user-backup-";
/// How many import backups are kept.
const IMPORT_BACKUPS_KEPT: usize = 5;
/// The same for changes of one variable, apart so that small edits do not push out an import's.
const VAR_BACKUP_PREFIX: &str = "native-env-var-backup-";
const VAR_BACKUPS_KEPT: usize = 20;

/// The backup an import writes before it changes anything: only the rows it is about to write,
/// with the value each has now (`now`: the user's variables). A row that is new gets a comment
/// line, as there is nothing to restore but removing it. Other variables (and their secrets) are
/// not copied.
pub fn import_backup_text(now: &[RegVal], rows: &[ImportRow], stamp: &str) -> String {
    let mut out = format!("# HKCU\\Environment ({stamp}): the values before the import\n");
    let mut pairs: Vec<(&str, &str)> = Vec::new();
    for r in rows.iter().filter(|r| r.kind.writes()) {
        match now.iter().find(|v| v.name.eq_ignore_ascii_case(&r.name)) {
            Some(v) => {
                if v.expand {
                    out.push_str(&format!("# {} is REG_EXPAND_SZ\n", v.name.replace(['\r', '\n'], " ")));
                }
                if !dotenv_name_ok(&v.name) {
                    // No .env line can carry this name: kept as JSON.
                    out.push_str(&format!("# {}\n", env_json(&[(v.name.as_str(), v.value.as_str())]).replace(['\r', '\n'], " ")));
                }
                pairs.push((v.name.as_str(), v.value.as_str()));
            }
            None => out.push_str(&format!("# {} was not set\n", r.name.replace(['\r', '\n'], " "))),
        }
    }
    out.push_str(&to_dotenv(&pairs).0);
    out
}

/// The import backups among `names` (file names in the data folder) to delete so that only the
/// newest `keep` stay. The time stamp in the name sorts by time.
pub fn import_backups_to_prune(names: &[String], keep: usize) -> Vec<String> {
    backups_to_prune(names, IMPORT_BACKUP_PREFIX, ".env", keep)
}

/// File names of the user PATH backups start with this.
const PATH_BACKUP_PREFIX: &str = "native-env-path-backup-";
/// How many user PATH backups are kept.
const PATH_BACKUPS_KEPT: usize = 10;

/// The files among `names` named `<prefix><time stamp><ext>` to delete so that only the newest
/// `keep` stay (the time stamp in the name sorts by time).
pub fn backups_to_prune(names: &[String], prefix: &str, ext: &str, keep: usize) -> Vec<String> {
    let mut ours: Vec<&String> = names.iter().filter(|n| n.starts_with(prefix) && n.ends_with(ext)).collect();
    ours.sort();
    let extra = ours.len().saturating_sub(keep);
    ours.into_iter().take(extra).cloned().collect()
}

/// Deletes the older backups of one kind in `dir`, keeping the newest `keep`.
fn prune_backups(dir: &Path, prefix: &str, ext: &str, keep: usize) {
    if let Ok(rd) = std::fs::read_dir(dir) {
        let names: Vec<String> = rd.flatten().filter(|e| e.file_type().is_ok_and(|t| t.is_file())).map(|e| e.file_name().to_string_lossy().into_owned()).collect();
        for n in backups_to_prune(&names, prefix, ext, keep) {
            let _ = std::fs::remove_file(dir.join(n));
        }
    }
}

/// Where a variable of the process comes from.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Origin {
    User,
    System,
    /// Set for the user and the machine: the user's value wins.
    UserOverSystem,
    /// PATH and the like: the machine's value followed by the user's.
    Merged,
    /// In neither key: set by whatever started DevSuite (Windows itself, a shell, a terminal).
    Process,
}

/// How the process's value compares with the registry's now.
#[derive(Clone, PartialEq, Debug)]
pub enum SyncState {
    Same,
    /// The registry holds this (expanded) value now: it was changed after DevSuite started, or
    /// whatever started DevSuite set its own.
    Changed(String),
    /// In the registry but not in this process yet (added after DevSuite started).
    NotLoaded,
}

/// A value read from an Environment key.
#[derive(Clone, Debug, PartialEq)]
pub struct RegVal {
    pub name: String,
    pub value: String,
    /// REG_EXPAND_SZ: `%NAME%` references are expanded when Windows builds the environment.
    pub expand: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct VarRow {
    pub name: String,
    pub value: String,
    pub origin: Origin,
    pub sync: SyncState,
}

/// Every variable of the process with its origin, plus the registry variables the process does not
/// have yet, sorted by name. Names compare without case, as on Windows. `same` says whether a
/// process value and a registry value mean the same (short and long folder names, case).
pub fn classify(proc_vars: &[(String, String)], user: &[RegVal], sys: &[RegVal], same: impl Fn(&str, &str) -> bool) -> Vec<VarRow> {
    let env: HashMap<String, &str> = proc_vars.iter().map(|(k, v)| (k.to_uppercase(), v.as_str())).collect();
    let lookup = |n: &str| env.get(&n.to_uppercase()).map(|v| v.to_string());
    let um: HashMap<String, &RegVal> = user.iter().map(|r| (r.name.to_uppercase(), r)).collect();
    let sm: HashMap<String, &RegVal> = sys.iter().map(|r| (r.name.to_uppercase(), r)).collect();
    let reg_value = |r: &RegVal| if r.expand { expand_env(&r.value, lookup) } else { r.value.clone() };
    let origin_of = |key: &str| match (um.contains_key(key), sm.contains_key(key)) {
        (true, true) if MERGED_VARS.contains(&key) => Some(Origin::Merged),
        (true, true) => Some(Origin::UserOverSystem),
        (true, false) => Some(Origin::User),
        (false, true) => Some(Origin::System),
        _ => None,
    };
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for (name, value) in proc_vars {
        let key = name.to_uppercase();
        if !seen.insert(key.clone()) {
            continue;
        }
        let origin = origin_of(&key).unwrap_or(Origin::Process);
        let sync = match origin {
            Origin::Process | Origin::Merged => SyncState::Same,
            _ => {
                let r = um.get(&key).or_else(|| sm.get(&key)).copied();
                match r.map(reg_value) {
                    Some(rv) if !same(value, &rv) => SyncState::Changed(rv),
                    _ => SyncState::Same,
                }
            }
        };
        out.push(VarRow { name: name.clone(), value: value.clone(), origin, sync });
    }
    for r in user.iter().chain(sys.iter()) {
        let key = r.name.to_uppercase();
        if seen.insert(key.clone()) {
            let shown = um.get(&key).copied().unwrap_or(r);
            out.push(VarRow { name: shown.name.clone(), value: reg_value(shown), origin: origin_of(&key).unwrap_or(Origin::Process), sync: SyncState::NotLoaded });
        }
    }
    out.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    out
}

/// Where a PATH entry comes from.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Source {
    User,
    System,
    Process,
}

/// The source of each PATH entry: in the machine's registry Path, the user's, or neither (added by
/// whatever started DevSuite).
pub fn path_sources(entries: &[String], user: &[String], sys: &[String]) -> Vec<Source> {
    let us: HashSet<String> = user.iter().map(|e| norm_dir(e)).collect();
    // How often the machine's Path names each folder: Windows puts its entries first, so a folder
    // in both is the machine's that many times, then the user's.
    let mut ss: HashMap<String, usize> = HashMap::new();
    for e in sys {
        *ss.entry(norm_dir(e)).or_default() += 1;
    }
    entries
        .iter()
        .map(|e| {
            let k = norm_dir(e);
            let left = ss.get_mut(&k);
            let in_sys = left.is_some();
            let from_sys = left.is_some_and(|n| {
                let more = *n > 0;
                *n = n.saturating_sub(1);
                more
            });
            if from_sys || (in_sys && !us.contains(&k)) {
                Source::System
            } else if us.contains(&k) {
                Source::User
            } else {
                Source::Process
            }
        })
        .collect()
}

/// A program's output or a text file as text: UTF-16LE (what `wsl --version` prints, and what
/// Windows PowerShell's `>` writes) or UTF-8, BOM dropped.
pub fn decode_output(b: &[u8]) -> String {
    decode_text(b).0
}

/// [`decode_output`], and whether some bytes could not be read as text (each became U+FFFD).
/// Also reads UTF-16BE when it has its BOM.
pub fn decode_text(b: &[u8]) -> (String, bool) {
    if let Some(be) = b.strip_prefix(&[0xFE, 0xFF]) {
        let units: Vec<u16> = be.chunks_exact(2).map(|c| u16::from_be_bytes([c[0], c[1]])).collect();
        return (String::from_utf16_lossy(&units).replace('\0', ""), String::from_utf16(&units).is_err());
    }
    let b = b.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(b);
    let utf16 = b.starts_with(&[0xFF, 0xFE]) || (b.len() >= 4 && b.iter().skip(1).step_by(2).filter(|&&c| c == 0).count() * 2 > b.len() / 2);
    if utf16 {
        let b = b.strip_prefix(&[0xFF, 0xFE]).unwrap_or(b);
        let units: Vec<u16> = b.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
        (String::from_utf16_lossy(&units).replace('\0', ""), String::from_utf16(&units).is_err())
    } else {
        (String::from_utf8_lossy(b).into_owned(), std::str::from_utf8(b).is_err())
    }
}

/// For a file that was not all readable text: the rows that hold U+FFFD would write damaged text
/// to the registry, so they are skipped. The other rows are fine.
pub fn skip_undecoded(rows: &mut [ImportRow]) {
    for r in rows.iter_mut().filter(|r| r.kind.writes()) {
        if r.name.contains('\u{FFFD}') || r.value.contains('\u{FFFD}') {
            r.kind = ImportKind::Skip("Có ký tự không đọc được: lưu file dạng UTF-8 rồi nhập lại");
        }
    }
}

/// The first line with text in it, trimmed.
pub fn first_line(s: &str) -> &str {
    s.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("")
}

/// The first dotted version number in a line ("git version 2.45.1.windows.1" gives "2.45.1",
/// "go version go1.22.0 windows/amd64" gives "1.22.0").
pub fn extract_version(s: &str) -> Option<String> {
    let c: Vec<char> = s.chars().collect();
    let mut i = 0;
    while i < c.len() {
        if c[i].is_ascii_digit() {
            let start = i;
            let mut end = i;
            let mut parts = 1;
            while end < c.len() && c[end].is_ascii_digit() {
                end += 1;
            }
            while end + 1 < c.len() && c[end] == '.' && c[end + 1].is_ascii_digit() {
                end += 1;
                while end < c.len() && c[end].is_ascii_digit() {
                    end += 1;
                }
                parts += 1;
            }
            if parts >= 2 {
                return Some(c[start..end].iter().collect());
            }
            i = end;
        } else {
            i += 1;
        }
    }
    None
}

/// A file (or an app execution alias such as WindowsApps\python.exe) at `p`: not a folder.
/// `symlink_metadata` so a reparse point that cannot be followed still counts.
pub(crate) fn file_exists(p: &Path) -> bool {
    if demo::on() {
        return demo::has_file(&p.to_string_lossy());
    }
    std::fs::symlink_metadata(p).map(|m| !m.is_dir()).unwrap_or(false)
}

/// A developer tool the Tools view looks for.
pub struct ToolSpec {
    pub label: &'static str,
    pub cmd: &'static str,
    pub args: &'static [&'static str],
}

pub const TOOLS: &[ToolSpec] = &[
    ToolSpec { label: "Git", cmd: "git", args: &["--version"] },
    ToolSpec { label: "Node.js", cmd: "node", args: &["--version"] },
    ToolSpec { label: "npm", cmd: "npm", args: &["--version"] },
    ToolSpec { label: "pnpm", cmd: "pnpm", args: &["--version"] },
    ToolSpec { label: "Yarn", cmd: "yarn", args: &["--version"] },
    ToolSpec { label: "Bun", cmd: "bun", args: &["--version"] },
    ToolSpec { label: "Deno", cmd: "deno", args: &["--version"] },
    ToolSpec { label: "Python", cmd: "python", args: &["--version"] },
    ToolSpec { label: "pip", cmd: "pip", args: &["--version"] },
    ToolSpec { label: "rustc", cmd: "rustc", args: &["--version"] },
    ToolSpec { label: "Cargo", cmd: "cargo", args: &["--version"] },
    ToolSpec { label: "Java", cmd: "java", args: &["-version"] },
    ToolSpec { label: "Go", cmd: "go", args: &["version"] },
    ToolSpec { label: "Docker", cmd: "docker", args: &["--version"] },
    ToolSpec { label: ".NET", cmd: "dotnet", args: &["--version"] },
    ToolSpec { label: "WSL", cmd: "wsl", args: &["--version"] },
    ToolSpec { label: "GitHub CLI", cmd: "gh", args: &["--version"] },
    ToolSpec { label: "PowerShell 7", cmd: "pwsh", args: &["--version"] },
];

/// How long one tool's version command may run.
const TOOL_TIMEOUT: Duration = Duration::from_secs(8);

#[derive(Clone, Debug, PartialEq)]
pub enum ToolStatus {
    Running,
    NotFound,
    /// Ran: `version` when one was found in the output, `line` the first line of it.
    Done { path: PathBuf, version: Option<String>, line: String, code: Option<i32> },
    Timeout { path: PathBuf },
    Failed { path: PathBuf, err: String },
}

/// The checked tools as plain text for a bug report or a chat: one `Label: version  (path)` line
/// each, the output's first line when no version was found, `not_found` for tools not on PATH.
/// Tools still being checked are left out.
pub fn tools_report(rows: &[(&str, &ToolStatus)], not_found: &str) -> String {
    let mut out = Vec::new();
    for (label, st) in rows {
        let line = match st {
            ToolStatus::Running => continue,
            ToolStatus::NotFound => format!("{label}: {not_found}"),
            ToolStatus::Done { path, version, line, .. } => format!("{label}: {}  ({})", version.as_deref().unwrap_or(line.as_str()), path.display()),
            ToolStatus::Timeout { path } | ToolStatus::Failed { path, .. } => format!("{label}: ?  ({})", path.display()),
        };
        out.push(line);
    }
    out.join("\r\n")
}

/// Runs `path args` with no window and no input, and gives (exit code, stdout, stderr), or None
/// when it is still running after `limit` (it is then killed; it is our own child process).
/// A program that has exited may leave a child of its own holding the output open (a `.cmd` shim
/// that starts a server): what was printed is taken after a short wait instead of waiting for
/// that child to end.
fn run_with_timeout(path: &Path, args: &[&str], limit: Duration) -> Result<Option<(Option<i32>, Vec<u8>, Vec<u8>)>, String> {
    use std::process::{Command, Stdio};
    let mut cmd = Command::new(path);
    cmd.args(args).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    let mut child = cmd.spawn().map_err(|e| e.to_string())?;
    let out = child.stdout.take().map(read_chunks);
    let err = child.stderr.take().map(read_chunks);
    let start = std::time::Instant::now();
    let code = loop {
        match child.try_wait() {
            Ok(Some(st)) => break st.code(),
            Ok(None) if start.elapsed() > limit => {
                let _ = child.kill();
                let _ = child.wait();
                // The readers may wait on a grandchild that keeps the pipe: leave them.
                return Ok(None);
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(40)),
            Err(e) => return Err(e.to_string()),
        }
    };
    let left = limit.saturating_sub(start.elapsed());
    let until = std::time::Instant::now() + left.clamp(Duration::from_millis(200), PIPE_GRACE);
    let take = |rx: Option<std::sync::mpsc::Receiver<Vec<u8>>>| rx.map_or_else(Vec::new, |rx| collect_until(&rx, until));
    Ok(Some((code, take(out), take(err))))
}

/// The longest wait for the end of the output once the program itself has exited.
const PIPE_GRACE: Duration = Duration::from_secs(2);

/// Reads `r` on its own thread, giving each piece as it comes. The thread ends with the stream,
/// or at the next piece once nobody listens any more.
fn read_chunks(mut r: impl std::io::Read + Send + 'static) -> std::sync::mpsc::Receiver<Vec<u8>> {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut buf = [0u8; 4096];
        while let Ok(n) = r.read(&mut buf) {
            if n == 0 || tx.send(buf[..n].to_vec()).is_err() {
                break;
            }
        }
    });
    rx
}

/// The most output kept: a version line is far shorter.
const MAX_OUTPUT: usize = 1 << 20;

/// Everything received until the sender is done, the time is `until` or [`MAX_OUTPUT`] is reached,
/// whichever is first. Without the size a child that never stops printing would keep this going:
/// what is already queued is still taken after `until`.
fn collect_until(rx: &std::sync::mpsc::Receiver<Vec<u8>>, until: std::time::Instant) -> Vec<u8> {
    let mut out = Vec::new();
    while let Ok(b) = rx.recv_timeout(until.saturating_duration_since(std::time::Instant::now())) {
        out.extend(b);
        if out.len() >= MAX_OUTPUT {
            break;
        }
    }
    out
}

/// The program the Tools view may run for `cmd`: the first runnable hit in an absolute PATH
/// folder. Relative entries (".", "bin") and the current folder are never used: they resolve
/// against DevSuite's own working folder, where anyone could have left a `git.exe`.
pub(crate) fn tool_program(cmd: &str, dirs: &[String], pathext: &[String], exists: impl Fn(&Path) -> bool) -> Option<Hit> {
    let abs: Vec<String> = dirs.iter().filter(|d| Path::new(d.as_str()).is_absolute()).cloned().collect();
    which(cmd, &abs, pathext, exists).into_iter().find(|h| h.runnable && h.path.is_absolute())
}

/// Finds `tool` on PATH and runs its version command.
fn probe(tool: &ToolSpec, dirs: &[String], pathext: &[String]) -> ToolStatus {
    let Some(hit) = tool_program(tool.cmd, dirs, pathext, file_exists) else {
        return ToolStatus::NotFound;
    };
    let ran = if demo::on() { demo::tool_output(tool.cmd) } else { run_with_timeout(&hit.path, tool.args, TOOL_TIMEOUT) };
    match ran {
        Err(err) => ToolStatus::Failed { path: hit.path, err },
        Ok(None) => ToolStatus::Timeout { path: hit.path },
        Ok(Some((code, out, err))) => {
            let mut text = decode_output(&out);
            if first_line(&text).is_empty() {
                text = decode_output(&err);
            }
            let line = first_line(&text).to_string();
            let version = if code == Some(0) { extract_version(&line).or_else(|| extract_version(&text)) } else { None };
            ToolStatus::Done { path: hit.path, version, line, code }
        }
    }
}

/// The values of an Environment key, read-only.
#[cfg(windows)]
mod reg {
    use super::RegVal;

    type Hkey = isize;
    // The predefined keys are sign-extended 32-bit values.
    pub const HKCU: Hkey = 0x8000_0001u32 as i32 as isize;
    pub const HKLM: Hkey = 0x8000_0002u32 as i32 as isize;
    const KEY_READ: u32 = 0x2_0019;
    const ERROR_SUCCESS: i32 = 0;
    const ERROR_MORE_DATA: i32 = 234;
    const ERROR_NO_MORE_ITEMS: i32 = 259;
    const REG_SZ: u32 = 1;
    const REG_EXPAND_SZ: u32 = 2;

    #[link(name = "advapi32")]
    unsafe extern "system" {
        fn RegOpenKeyExW(key: Hkey, sub: *const u16, options: u32, sam: u32, out: *mut Hkey) -> i32;
        fn RegEnumValueW(key: Hkey, index: u32, name: *mut u16, name_len: *mut u32, reserved: *mut u32, ty: *mut u32, data: *mut u8, data_len: *mut u32) -> i32;
        fn RegCloseKey(key: Hkey) -> i32;
    }

    /// The string values (REG_SZ, REG_EXPAND_SZ) of `root\sub`.
    pub fn read(root: Hkey, sub: &str) -> Result<Vec<RegVal>, String> {
        let wide: Vec<u16> = sub.encode_utf16().chain(Some(0)).collect();
        let mut key: Hkey = 0;
        // SAFETY: `wide` is NUL-terminated and `key` is a valid out pointer.
        let rc = unsafe { RegOpenKeyExW(root, wide.as_ptr(), 0, KEY_READ, &mut key) };
        if rc != ERROR_SUCCESS {
            return Err(std::io::Error::from_raw_os_error(rc).to_string());
        }
        let mut out = Vec::new();
        let mut name = vec![0u16; 16_384];
        let mut data = vec![0u8; 64 * 1024];
        let mut index = 0u32;
        let result = loop {
            let mut name_len = name.len() as u32;
            let mut data_len = data.len() as u32;
            let mut ty = 0u32;
            // SAFETY: the buffers are as long as the lengths passed; the key is open.
            let rc = unsafe { RegEnumValueW(key, index, name.as_mut_ptr(), &mut name_len, std::ptr::null_mut(), &mut ty, data.as_mut_ptr(), &mut data_len) };
            match rc {
                ERROR_SUCCESS => {}
                ERROR_NO_MORE_ITEMS => break Ok(out),
                ERROR_MORE_DATA if data.len() < 16 * 1024 * 1024 => {
                    data.resize(data.len() * 4, 0);
                    continue;
                }
                rc => break Err(std::io::Error::from_raw_os_error(rc).to_string()),
            }
            index += 1;
            if ty != REG_SZ && ty != REG_EXPAND_SZ {
                continue;
            }
            let n = String::from_utf16_lossy(&name[..name_len as usize]);
            let units: Vec<u16> = data[..data_len as usize].chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
            let end = units.iter().position(|&u| u == 0).unwrap_or(units.len());
            out.push(RegVal { name: n, value: String::from_utf16_lossy(&units[..end]), expand: ty == REG_EXPAND_SZ });
        };
        // SAFETY: `key` was opened above.
        unsafe { RegCloseKey(key) };
        result
    }

    const KEY_SET_VALUE: u32 = 0x0002;

    #[link(name = "advapi32")]
    unsafe extern "system" {
        fn RegSetValueExW(key: Hkey, name: *const u16, reserved: u32, ty: u32, data: *const u8, len: u32) -> i32;
        fn RegDeleteValueW(key: Hkey, name: *const u16) -> i32;
    }

    #[link(name = "user32")]
    unsafe extern "system" {
        fn SendMessageTimeoutW(hwnd: isize, msg: u32, wparam: usize, lparam: isize, flags: u32, timeout: u32, result: *mut usize) -> isize;
    }

    /// Sets HKCU\Environment\Path. Only called after the user confirmed the diff in the PATH
    /// editor; never from tests.
    pub fn write_user_path(value: &str, expand: bool) -> Result<(), String> {
        write_user_value("Path", value, expand)
    }

    /// Sets HKCU\Environment\<name>. Only called after the user confirmed a reviewed change
    /// (the PATH editor, a .env import or one variable); never from tests.
    pub fn write_user_value(name: &str, value: &str, expand: bool) -> Result<(), String> {
        set_user_value(name, Some((value, expand)))
    }

    /// Deletes HKCU\Environment\<name>, under the same rule.
    pub fn delete_user_value(name: &str) -> Result<(), String> {
        set_user_value(name, None)
    }

    fn set_user_value(name: &str, value: Option<(&str, bool)>) -> Result<(), String> {
        if cfg!(test) {
            return Err("tests never write the registry".into());
        }
        let sub: Vec<u16> = super::USER_KEY.encode_utf16().chain(Some(0)).collect();
        let mut key: Hkey = 0;
        // SAFETY: `sub` is NUL-terminated and `key` is a valid out pointer.
        let rc = unsafe { RegOpenKeyExW(HKCU, sub.as_ptr(), 0, KEY_SET_VALUE, &mut key) };
        if rc != ERROR_SUCCESS {
            return Err(std::io::Error::from_raw_os_error(rc).to_string());
        }
        let name: Vec<u16> = name.encode_utf16().chain(Some(0)).collect();
        let rc = match value {
            Some((value, expand)) => {
                let data: Vec<u16> = value.encode_utf16().chain(Some(0)).collect();
                // SAFETY: the buffers live across the call and the length is in bytes, NUL included.
                unsafe { RegSetValueExW(key, name.as_ptr(), 0, if expand { REG_EXPAND_SZ } else { REG_SZ }, data.as_ptr() as *const u8, (data.len() * 2) as u32) }
            }
            // SAFETY: `name` is NUL-terminated and the key is open.
            None => unsafe { RegDeleteValueW(key, name.as_ptr()) },
        };
        // SAFETY: `key` was opened above.
        unsafe { RegCloseKey(key) };
        if rc != ERROR_SUCCESS {
            return Err(std::io::Error::from_raw_os_error(rc).to_string());
        }
        Ok(())
    }

    /// Tells running programs (Explorer, new terminals) that the environment changed.
    pub fn broadcast_env_change() {
        let what: Vec<u16> = "Environment".encode_utf16().chain(Some(0)).collect();
        let mut res = 0usize;
        // SAFETY: HWND_BROADCAST, WM_SETTINGCHANGE, SMTO_ABORTIFHUNG; `what` outlives the call.
        unsafe { SendMessageTimeoutW(0xffff, 0x001A, 0, what.as_ptr() as isize, 0x0002, 3000, &mut res) };
    }
}

const USER_KEY: &str = r"Environment";
const SYSTEM_KEY: &str = r"SYSTEM\CurrentControlSet\Control\Session Manager\Environment";

/// (user values, system values, errors) from the two Environment keys.
fn read_registry() -> (Vec<RegVal>, Vec<RegVal>, Vec<String>) {
    if demo::on() {
        return (demo::regs(demo::USER), demo::regs(demo::SYSTEM), Vec::new());
    }
    #[cfg(windows)]
    {
        let mut errs = Vec::new();
        let user = reg::read(reg::HKCU, USER_KEY).unwrap_or_else(|e| {
            errs.push(format!("HKCU\\{USER_KEY}: {e}"));
            Vec::new()
        });
        let sys = reg::read(reg::HKLM, SYSTEM_KEY).unwrap_or_else(|e| {
            errs.push(format!("HKLM\\{SYSTEM_KEY}: {e}"));
            Vec::new()
        });
        (user, sys, errs)
    }
    #[cfg(not(windows))]
    {
        let _ = (USER_KEY, SYSTEM_KEY);
        (Vec::new(), Vec::new(), Vec::new())
    }
}

/// The user's PATH as stored: (raw value, REG_EXPAND_SZ). A missing value is an empty PATH.
fn read_user_path() -> Result<(String, bool), String> {
    #[cfg(windows)]
    {
        let vals = read_user_vars()?;
        Ok(vals.into_iter().find(|v| v.name.eq_ignore_ascii_case("PATH")).map_or((String::new(), true), |v| (v.value, v.expand)))
    }
    #[cfg(not(windows))]
    {
        Err(t("Chỉ hỗ trợ Windows.").to_string())
    }
}

/// Writes the confirmed user PATH: checks the stored value is still `expected`, keeps the old
/// value in a backup file, writes, and tells running programs. Gives the backup file's path.
fn apply_user_path(expected: &str, value: &str, expand: bool) -> Result<PathBuf, String> {
    if std::env::var_os("DEVSUITE_NATIVE_SHOT").is_some() {
        return Err(t("Không ghi trong chế độ chụp màn hình.").to_string());
    }
    let (now, _) = read_user_path()?;
    if now != expected {
        return Err(t("PATH của người dùng vừa bị thay đổi ở nơi khác. Đóng trình sửa, đọc lại (F5) rồi sửa lại.").to_string());
    }
    let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S");
    let data = devsuite_server::default_data_dir();
    let backup = data.join(format!("{PATH_BACKUP_PREFIX}{stamp}.txt"));
    crate::theme::write_atomic(&backup, &format!("HKCU\\Environment\\Path ({})\r\n{expected}\r\n", if expand { "REG_EXPAND_SZ" } else { "REG_SZ" }))?;
    // One backup per write: keep only the newest few.
    prune_backups(&data, PATH_BACKUP_PREFIX, ".txt", PATH_BACKUPS_KEPT);
    #[cfg(windows)]
    {
        reg::write_user_path(value, expand)?;
        std::thread::spawn(reg::broadcast_env_change);
        Ok(backup)
    }
    #[cfg(not(windows))]
    {
        let _ = value;
        Err(t("Chỉ hỗ trợ Windows.").to_string())
    }
}

/// The user's variables as stored in HKCU\Environment.
fn read_user_vars() -> Result<Vec<RegVal>, String> {
    if demo::on() {
        return Ok(demo::regs(demo::USER));
    }
    #[cfg(windows)]
    {
        reg::read(reg::HKCU, USER_KEY)
    }
    #[cfg(not(windows))]
    {
        Err(t("Chỉ hỗ trợ Windows.").to_string())
    }
}

/// Writes the confirmed rows of a .env import, or the change of one variable (`one`): checks every value it changes is still what the
/// review showed, keeps the old values of those rows in a backup .env file (the newest five are
/// kept), writes, and tells running
/// programs. Gives the backup file's path. Never in a screenshot run, never from the tests.
/// On failure: the message and how many variables were already written (a write can fail midway,
/// after some rows went in; those are then told to running programs too).
fn apply_import(rows: &[ImportRow], one: bool) -> Result<PathBuf, (String, usize)> {
    if std::env::var_os("DEVSUITE_NATIVE_SHOT").is_some() || cfg!(test) {
        return Err((t("Không ghi trong chế độ chụp màn hình.").to_string(), 0));
    }
    let now = read_user_vars().map_err(|e| (e, 0))?;
    for r in rows {
        let cur = now.iter().find(|v| v.name.eq_ignore_ascii_case(&r.name)).map(|v| v.value.as_str());
        let expected = match &r.kind {
            ImportKind::New => None,
            ImportKind::Change(old) | ImportKind::Delete(old) => Some(old.as_str()),
            _ => continue,
        };
        if cur != expected {
            return Err((tf(format!("Biến {} vừa bị thay đổi ở nơi khác. Đọc lại (F5) rồi nhập lại.", r.name)), 0));
        }
    }
    let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S").to_string();
    let data = devsuite_server::default_data_dir();
    let (prefix, keep) = if one { (VAR_BACKUP_PREFIX, VAR_BACKUPS_KEPT) } else { (IMPORT_BACKUP_PREFIX, IMPORT_BACKUPS_KEPT) };
    let backup = data.join(format!("{prefix}{stamp}.env"));
    crate::theme::write_atomic(&backup, &import_backup_text(&now, rows, &stamp)).map_err(|e| (e, 0))?;
    // Keep only the newest few (older ones held every variable, secrets included).
    prune_backups(&data, prefix, ".env", keep);
    #[cfg(windows)]
    {
        let mut written = 0;
        for r in rows.iter().filter(|r| r.kind.writes()) {
            // The type stored now counts too: it may have become REG_EXPAND_SZ since the review.
            let expand = r.expand || now.iter().any(|v| v.expand && v.name.eq_ignore_ascii_case(&r.name));
            let res = if matches!(r.kind, ImportKind::Delete(_)) { reg::delete_user_value(&r.name) } else { reg::write_user_value(&r.name, &r.value, expand) };
            if let Err(e) = res {
                if written > 0 {
                    std::thread::spawn(reg::broadcast_env_change);
                }
                return Err((tf(format!("{}: {e} (bản sao lưu: {})", r.name, backup.display())), written));
            }
            written += 1;
        }
        std::thread::spawn(reg::broadcast_env_change);
        Ok(backup)
    }
    #[cfg(not(windows))]
    {
        Err((t("Chỉ hỗ trợ Windows.").to_string(), 0))
    }
}

/// A value worth asking the file system about: one absolute path on a drive (`C:\…`). Network
/// paths (`\\server\share`) are left out: an offline share can stall the read for half a minute.
pub fn local_path_like(v: &str) -> bool {
    let b = v.as_bytes();
    b.len() >= 3 && b.len() < 1024 && b[0].is_ascii_alphabetic() && b[1] == b':' && (b[2] == b'\\' || b[2] == b'/') && !v.contains([';', '\n', '\r', '"', '*', '?', '<', '>', '|'])
}

/// The local paths a value names that do not exist (`exists` asks the file system): the value
/// itself when it is one path, or each entry of a `;` list (CLASSPATH, PSModulePath…). A value
/// that looks like a command line (`C:\x\vim.exe -f`) is not a path and is never flagged, nor is
/// anything that is not an absolute path on a drive.
pub fn missing_paths(value: &str, exists: impl Fn(&str) -> bool) -> Vec<String> {
    let looks_like_args = |s: &str| s.contains(" -") || s.contains(" /");
    let parts: Vec<String> = if value.contains(';') { split_path(value) } else { vec![value.trim().trim_matches('"').to_string()] };
    let mut out: Vec<String> = Vec::new();
    for p in parts {
        if local_path_like(&p) && !looks_like_args(&p) && !exists(&p) && !out.iter().any(|o| o.eq_ignore_ascii_case(&p)) {
            out.push(p);
        }
    }
    out
}

/// A process value and a registry value mean the same: equal without case, or the same existing
/// file or folder (TEMP is often an 8.3 short name in the process, a long one in the registry).
fn same_value(a: &str, b: &str) -> bool {
    let (a, b) = (a.trim(), b.trim());
    if a.eq_ignore_ascii_case(b) || a.to_lowercase() == b.to_lowercase() {
        return true;
    }
    if demo::on() || !local_path_like(a) || !local_path_like(b) {
        return false;
    }
    match (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
        (Ok(x), Ok(y)) => x == y,
        _ => false,
    }
}

/// One PATH entry, analysed.
#[derive(Clone, Debug)]
pub struct PathEntry {
    /// As written in PATH.
    pub raw: String,
    /// With `%NAME%` expanded: the folder searched.
    pub dir: String,
    pub exists: bool,
    pub dup_of: Option<usize>,
    pub shadowed: Vec<(String, usize)>,
    pub commands: usize,
    pub source: Source,
}

/// Everything read in one go, off the UI thread.
pub struct Snapshot {
    pub vars: Vec<VarRow>,
    pub path: Vec<PathEntry>,
    pub pathext: Vec<String>,
    pub errors: Vec<String>,
    pub at: String,
    pub took_ms: u128,
    /// The machine PATH as stored (HKLM), one entry each, and the editor flags of each entry.
    pub sys_path: Vec<String>,
    pub sys_flags: Vec<EditFlags>,
    /// `sys_path` with `%NAME%` expanded.
    pub sys_dirs: Vec<String>,
    /// By variable name: the local paths its value names that do not exist.
    pub broken: HashMap<String, Vec<String>>,
}

impl Snapshot {
    /// The folders searched, in order.
    pub fn dirs(&self) -> Vec<String> {
        self.path.iter().map(|e| e.dir.clone()).collect()
    }
}

/// Whether a folder exists (in the made-up machine during a demo run).
fn dir_exists(d: &str) -> bool {
    if demo::on() { demo::has_dir(d) } else { Path::new(d).is_dir() }
}

/// The names of the files in a folder; empty when it cannot be read.
fn dir_files(d: &str) -> Vec<String> {
    if demo::on() {
        return demo::files(d);
    }
    std::fs::read_dir(d)
        .map(|rd| rd.flatten().filter(|e| e.file_type().map(|t| !t.is_dir()).unwrap_or(false)).map(|e| e.file_name().to_string_lossy().into_owned()).collect())
        .unwrap_or_default()
}

/// The variables of this process (the made-up ones during a demo run).
fn process_vars() -> Vec<(String, String)> {
    if demo::on() {
        return demo::process_vars();
    }
    std::env::vars_os().map(|(k, v)| (k.to_string_lossy().into_owned(), v.to_string_lossy().into_owned())).collect()
}

fn load() -> Snapshot {
    let t0 = std::time::Instant::now();
    let proc_vars = process_vars();
    let env: HashMap<String, String> = proc_vars.iter().map(|(k, v)| (k.to_uppercase(), v.clone())).collect();
    let lookup = |n: &str| env.get(&n.to_uppercase()).cloned();
    let (user, sys, errors) = read_registry();
    let vars = classify(&proc_vars, &user, &sys, same_value);

    let pathext = parse_pathext(env.get("PATHEXT").map(String::as_str));
    let raws = split_path(env.get("PATH").map(String::as_str).unwrap_or(""));
    let dirs: Vec<String> = raws.iter().map(|r| expand_env(r, lookup)).collect();
    let dups = duplicates(&dirs);
    let reg_path = |vals: &[RegVal]| -> Vec<String> {
        vals.iter().filter(|r| r.name.eq_ignore_ascii_case("PATH")).flat_map(|r| split_path(&if r.expand { expand_env(&r.value, lookup) } else { r.value.clone() })).collect()
    };
    let sources = path_sources(&dirs, &reg_path(&user), &reg_path(&sys));
    let mut exists = Vec::with_capacity(dirs.len());
    let listing: Vec<Vec<String>> = dirs
        .iter()
        .zip(&dups)
        .map(|(d, dup)| {
            let is_dir = dir_exists(d);
            exists.push(is_dir);
            if dup.is_some() || !is_dir {
                return Vec::new();
            }
            dir_files(d)
        })
        .collect();
    let shadow = shadowed(&listing, &dups, &pathext);
    let path = raws
        .into_iter()
        .enumerate()
        .map(|(i, raw)| PathEntry {
            raw,
            dir: dirs[i].clone(),
            exists: exists[i],
            dup_of: dups[i],
            shadowed: shadow[i].clone(),
            commands: listing[i].iter().filter(|f| is_command(f, &pathext)).count(),
            source: sources[i],
        })
        .collect();
    let sys_path: Vec<String> = sys.iter().filter(|r| r.name.eq_ignore_ascii_case("PATH")).flat_map(|r| split_path(&r.value)).collect();
    // As stored now, not as DevSuite got it at its start.
    let stored = |e: &str| expand_env(e, |n| stored_lookup(n, &[], &sys, &lookup, REF_DEPTH));
    let sys_dirs: Vec<String> = sys_path.iter().map(|e| stored(e)).collect();
    let sys_flags = edit_flags(&sys_path, &[], stored, dir_exists);
    let broken: HashMap<String, Vec<String>> = vars
        .iter()
        .filter_map(|r| {
            let m = missing_paths(&r.value, |p| if demo::on() { demo::has_dir(p) || demo::has_file(p) } else { Path::new(p).exists() });
            (!m.is_empty()).then(|| (r.name.clone(), m))
        })
        .collect();
    Snapshot { vars, path, pathext, errors, sys_path, sys_flags, sys_dirs, broken, at: chrono::Local::now().format("%H:%M:%S").to_string(), took_ms: t0.elapsed().as_millis() }
}

/// A made-up machine for screenshots: `DEVSUITE_NATIVE_ENV_DEMO=<state>`, honoured only together
/// with DEVSUITE_NATIVE_SHOT. While it is on, nothing is read from this PC (no environment,
/// registry, folder or program); the state names what the page opens on (see `State::open_demo`).
mod demo {
    use super::{expand_env, norm_dir, RegVal};
    use std::sync::OnceLock;

    pub fn state() -> Option<&'static str> {
        static STATE: OnceLock<Option<String>> = OnceLock::new();
        STATE
            .get_or_init(|| {
                std::env::var_os("DEVSUITE_NATIVE_SHOT")?;
                std::env::var("DEVSUITE_NATIVE_ENV_DEMO").ok()
            })
            .as_deref()
    }

    pub fn on() -> bool {
        state().is_some()
    }

    /// (name, value, REG_EXPAND_SZ)
    type Reg = (&'static str, &'static str, bool);

    pub const USER: &[Reg] = &[
        ("ANDROID_HOME", r"C:\Android\Sdk", false),
        ("DATABASE_URL", "postgres://app:not-a-real-password@db.example.com:5432/shop", false),
        ("DEMO_API_TOKEN", "made-up-value-for-a-screenshot", false),
        ("JAVA_HOME", r"C:\Java\jdk-21", false),
        ("JAVA_TOOL_OPTIONS", "-Xms256m -Xmx4g -Dfile.encoding=UTF-8 -Duser.timezone=Asia/Ho_Chi_Minh -XX:+UseG1GC -Djava.net.preferIPv4Stack=true", false),
        ("MOTD", "first line\nsecond line", false),
        ("NEW_FLAG", "1", false),
        ("NODE_OPTIONS", "--max-old-space-size=4096", false),
        ("Path", r"%USERPROFILE%\.cargo\bin;C:\Python312\;C:\Python312\Scripts\;%APPDATA%\npm;C:\Program Files\Git\cmd;C:\Gone\bin;C:\python312;%USERPROFILE%\AppData\Local\Programs\A tool with a rather long folder name\resources\app\bin", true),
        ("TEMP", r"%USERPROFILE%\AppData\Local\Temp", true),
    ];

    pub const SYSTEM: &[Reg] = &[
        ("ComSpec", r"%SystemRoot%\system32\cmd.exe", true),
        ("NUMBER_OF_PROCESSORS", "16", false),
        ("OS", "Windows_NT", false),
        ("Path", r"%SystemRoot%\system32;%SystemRoot%;C:\Program Files\Git\cmd;C:\Program Files\nodejs\;C:\Program Files\dotnet\;C:\Program Files\Docker\Docker\resources\bin;C:\OldTools\bin;c:\program files\git\cmd\", true),
        ("PATHEXT", ".COM;.EXE;.BAT;.CMD;.PS1", false),
        ("TEMP", r"%SystemRoot%\TEMP", true),
    ];

    /// Set by Windows for the session, or different from the registry.
    const PROCESS: &[(&str, &str)] = &[
        ("APPDATA", r"C:\Users\demo\AppData\Roaming"),
        ("COMPUTERNAME", "DEMO-PC"),
        ("JAVA_HOME", r"C:\Java\jdk-17"),
        ("SESSIONNAME", "Console"),
        ("SystemRoot", r"C:\Windows"),
        ("USERNAME", "demo"),
        ("USERPROFILE", r"C:\Users\demo"),
    ];

    /// Every folder that exists, with its files.
    const DIRS: &[(&str, &[&str])] = &[
        (r"C:\Windows", &["explorer.exe", "notepad.exe"]),
        (r"C:\Windows\system32", &["cmd.exe", "curl.exe", "notepad.exe", "where.exe", "wsl.exe"]),
        (r"C:\Program Files\Git\cmd", &["git.exe", "git-gui.exe", "gitk.exe"]),
        (r"C:\Program Files\nodejs", &["node.exe", "npm", "npm.cmd", "npx", "npx.cmd"]),
        (r"C:\Program Files\dotnet", &["dotnet.exe"]),
        (r"C:\Program Files\Docker\Docker\resources\bin", &["docker.exe", "docker-compose.exe"]),
        (r"C:\Users\demo", &[]),
        (r"C:\Users\demo\.cargo\bin", &["cargo.exe", "rustc.exe", "rustup.exe"]),
        (r"C:\Users\demo\AppData\Local\Temp", &[]),
        (r"C:\Users\demo\AppData\Local\Programs\A tool with a rather long folder name\resources\app\bin", &["tool.cmd"]),
        (r"C:\Users\demo\AppData\Roaming", &[]),
        (r"C:\Users\demo\AppData\Roaming\npm", &["npm", "npm.cmd", "pnpm", "pnpm.cmd", "yarn.cmd"]),
        (r"C:\Python312", &["python.exe", "pythonw.exe"]),
        (r"C:\Python312\Scripts", &["pip.exe"]),
        (r"C:\Java\jdk-17", &[]),
        (r"C:\Java\jdk-21", &[]),
    ];

    pub const DOTENV: &str = "API_BASE=https://api.example.com\nDEMO_API_TOKEN=another-made-up-value\nJAVA_HOME=C:\\Java\\jdk-21\nNODE_OPTIONS=--inspect\nPATH=C:\\x\nthis line is not a variable\n";

    pub fn regs(list: &[Reg]) -> Vec<RegVal> {
        list.iter().map(|(n, v, expand)| RegVal { name: n.to_string(), value: v.to_string(), expand: *expand }).collect()
    }

    /// What Windows would give the process: the machine's values, the user's over them, PATH joined,
    /// then the session's own. NEW_FLAG is left out: it was "added after DevSuite started".
    pub fn process_vars() -> Vec<(String, String)> {
        let session = |n: &str| PROCESS.iter().find(|(k, _)| k.eq_ignore_ascii_case(n)).map(|(_, v)| v.to_string());
        let mut out: Vec<(String, String)> = PROCESS.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
        for (name, value, expand) in USER.iter().chain(SYSTEM) {
            if *name == "NEW_FLAG" || *name == "Path" || out.iter().any(|(k, _)| k.eq_ignore_ascii_case(name)) {
                continue;
            }
            out.push((name.to_string(), if *expand { expand_env(value, session) } else { value.to_string() }));
        }
        let path: Vec<String> = SYSTEM.iter().chain(USER).filter(|r| r.0 == "Path").map(|r| expand_env(r.1, session)).collect();
        out.push(("Path".to_string(), path.join(";")));
        out
    }

    pub fn files(dir: &str) -> Vec<String> {
        let key = norm_dir(dir);
        DIRS.iter().find(|(d, _)| norm_dir(d) == key).map(|(_, f)| f.iter().map(|x| x.to_string()).collect()).unwrap_or_default()
    }

    pub fn has_dir(dir: &str) -> bool {
        let key = norm_dir(dir);
        DIRS.iter().any(|(d, _)| norm_dir(d) == key)
    }

    pub fn has_file(path: &str) -> bool {
        path.rsplit_once('\\').is_some_and(|(dir, name)| files(dir).iter().any(|f| f.eq_ignore_ascii_case(name)))
    }

    /// What a tool's version command printed: an answer, an error, a failure and a timeout.
    #[allow(clippy::type_complexity)] // The type of run_with_timeout.
    pub fn tool_output(cmd: &str) -> Result<Option<(Option<i32>, Vec<u8>, Vec<u8>)>, String> {
        let (code, text) = match cmd {
            "git" => (0, "git version 2.47.1.windows.1"),
            "node" => (0, "v22.12.0"),
            "npm" => (0, "10.9.0"),
            "python" => (0, "Python 3.12.8"),
            "pip" => (0, "pip 24.3.1 from C:\\Python312\\Lib\\site-packages\\pip (python 3.12)"),
            "rustc" => (0, "rustc 1.83.0 (90b35a623 2024-11-26)"),
            "cargo" => (0, "cargo 1.83.0 (5ffbef321 2024-10-29)"),
            "docker" => (1, "error during connect: the Docker daemon is not running on this made-up machine"),
            "yarn" => return Err("made-up error".to_string()),
            "pnpm" => return Ok(None),
            _ => (0, "1.0.0"),
        };
        Ok(Some((Some(code), text.as_bytes().to_vec(), Vec::new())))
    }
}

// ============================== UI ==============================

use crate::i18n::{t, tf};
use crate::kit;
use crate::tb_net::{bar_row, btn_on, btn_w, slot, trailing};
use crate::theme::Palette;
use eframe::egui::{self, Color32, RichText, Sense, Stroke, Vec2};
use std::sync::mpsc::{self, Receiver};
use std::sync::Arc;

const ROW_H: f32 = 30.0;

#[derive(Clone, Copy, PartialEq, Eq, Default)]
enum Tab {
    #[default]
    Vars,
    Path,
    Which,
    Tools,
}

#[derive(Clone, Copy, PartialEq, Eq, Default)]
enum OriginFilter {
    #[default]
    All,
    User,
    System,
    Process,
}

#[derive(Default)]
pub struct State {
    tab: Tab,
    snap: Option<Arc<Snapshot>>,
    load_rx: Option<Receiver<Snapshot>>,

    search: String,
    origin: OriginFilter,
    reveal_all: bool,
    revealed: HashSet<String>,
    /// Only the variables whose registry value differs from DevSuite's (or not loaded yet).
    stale_only: bool,
    /// Only the variables whose value names a local path that does not exist.
    broken_only: bool,
    open_var: Option<String>,

    path_problems: bool,
    open_path: Option<usize>,
    /// Scroll the PATH list to the open entry once (after a jump from Tìm lệnh).
    scroll_path: bool,

    which_q: String,
    which_for: String,
    which_rx: Option<Receiver<(String, Vec<Hit>)>>,
    which_res: Option<(String, Vec<Hit>)>,
    which_focus: bool,

    tools: Vec<ToolStatus>,
    tools_rx: Option<Receiver<(usize, ToolStatus)>>,

    focus_search: bool,
    /// Filter of the PATH list.
    path_q: String,
    /// The user PATH editor, while open.
    editor: Option<PathEditor>,
    /// The PATH tab shows the PATH in use, or the machine PATH as stored.
    path_view: PathView,
    export_dlg: Option<ExportDlg>,
    import_dlg: Option<ImportDlg>,
    var_dlg: Option<VarDlg>,
    /// The variable that was right-clicked: egui ties an open menu to the row's place in the list,
    /// which another read (F5) can give to another variable.
    menu_var: Option<VarRow>,
}

#[derive(Clone, Copy, PartialEq, Eq, Default)]
enum PathView {
    #[default]
    Active,
    System,
}

/// The "export the user's variables as .env" dialog.
struct ExportDlg {
    vars: Vec<RegVal>,
    secrets: bool,
}

/// The form of one user variable: a new one, or the one to change. It hands over to the review of
/// an import (ImportDlg), which writes, and waits behind it.
struct VarDlg {
    add: bool,
    name: String,
    value: String,
    /// The value when the form opened.
    was: String,
    reveal: bool,
    focus: bool,
    err: Option<String>,
}

/// A .env import, or the change of one variable, being reviewed. Nothing is written until "Ghi" is pressed.
struct ImportDlg {
    file: String,
    rows: Vec<ImportRow>,
    /// Which New / Change rows to write.
    pick: Vec<bool>,
    bad: Vec<(usize, String)>,
    /// How many writable rows were read after a quote that never closes.
    doubtful: usize,
    reveal: bool,
    err: Option<String>,
    done: bool,
    /// The only row is a change made by hand, not read from a file.
    one: bool,
}

impl ImportDlg {
    fn new(file: String, text: &str, damaged: bool, current: &[RegVal]) -> Self {
        let (parsed, bad, doubt) = parse_dotenv_ex(text);
        let mut rows = import_plan(current, &parsed);
        if damaged {
            skip_undecoded(&mut rows);
        }
        let unsure = |r: &ImportRow| doubt.contains(&r.name.to_uppercase());
        let pick = rows.iter().map(|r| import_default_pick(r) && !unsure(r)).collect();
        let doubtful = rows.iter().filter(|r| r.kind.writes() && unsure(r)).count();
        ImportDlg { file, rows, pick, bad, doubtful, reveal: false, err: None, done: false, one: false }
    }

    fn one(row: ImportRow, reveal: bool) -> Self {
        ImportDlg { file: format!("HKCU\\{USER_KEY}"), rows: vec![row], pick: vec![true], bad: Vec::new(), doubtful: 0, reveal, err: None, done: false, one: true }
    }
}

/// A draft of the user's PATH. Nothing is written until the reviewed diff is confirmed.
struct PathEditor {
    /// The stored value when the editor opened (checked again before writing).
    orig: String,
    orig_expand: bool,
    orig_entries: Vec<String>,
    entries: Vec<String>,
    /// The draft before each change, for Ctrl+Z.
    undo: Vec<Vec<String>>,
    flags: Vec<EditFlags>,
    /// The system PATH folders (for "already in the system PATH").
    system: Vec<String>,
    /// The stored variables, to expand `%NAME%` with.
    user_vars: Vec<RegVal>,
    sys_vars: Vec<RegVal>,
    /// Whether each (expanded) folder exists, as far as the worker threads have answered: a folder
    /// on a share that is offline takes half a minute.
    exists: HashMap<String, bool>,
    asking: HashSet<String>,
    exists_ch: (mpsc::Sender<(String, bool)>, Receiver<(String, bool)>),
    add: String,
    sel: Option<usize>,
    review: bool,
    err: Option<String>,
    /// "Close" was pressed on a changed draft: until this time (egui seconds) a second press
    /// throws the draft away.
    leave_at: Option<f64>,
}

/// How long the second press that throws a PATH draft away is waited for.
const LEAVE_SECS: f64 = 4.0;

/// A variable of DevSuite's own environment.
fn process_var(name: &str) -> Option<String> {
    if demo::on() {
        return demo::process_vars().into_iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v);
    }
    std::env::var(name).ok()
}

impl PathEditor {
    /// `%NAME%` expanded with the stored variables, then DevSuite's own.
    fn expand(&self, s: &str) -> String {
        expand_env(s, |n| stored_lookup(n, &self.user_vars, &self.sys_vars, &process_var, REF_DEPTH))
    }

    /// After a change of the draft: asks about its folders again and sets the flags from what is
    /// known so far.
    fn refresh(&mut self, ctx: &egui::Context) {
        self.ask_folders(ctx);
        self.set_flags();
        if self.sel.is_some_and(|i| i >= self.entries.len()) {
            self.sel = self.entries.len().checked_sub(1);
        }
    }

    fn set_flags(&mut self) {
        self.flags = edit_flags(&self.entries, &self.system, |s| self.expand(s), |d| self.exists.get(d).copied());
    }

    /// Looks for the draft's folders on worker threads, one for each drive or server, so that an
    /// offline share holds up neither the window nor the other folders.
    fn ask_folders(&mut self, ctx: &egui::Context) {
        let dirs: HashSet<String> = self.entries.iter().map(|e| self.expand(e)).filter(|d| !self.asking.contains(d)).collect();
        if demo::on() {
            self.exists.extend(dirs.into_iter().map(|d| (d.clone(), dir_exists(&d))));
            return;
        }
        let mut by_root: HashMap<String, Vec<String>> = HashMap::new();
        for d in dirs {
            self.asking.insert(d.clone());
            by_root.entry(root_of(&d)).or_default().push(d);
        }
        for list in by_root.into_values() {
            let (tx, ctx) = (self.exists_ch.0.clone(), ctx.clone());
            std::thread::spawn(move || {
                for d in list {
                    let there = dir_exists(&d);
                    // The editor was closed.
                    if tx.send((d, there)).is_err() {
                        return;
                    }
                    ctx.request_repaint();
                }
            });
        }
    }

    /// Takes the answers that have come in.
    fn poll_folders(&mut self) {
        let mut any = false;
        while let Ok((d, there)) = self.exists_ch.1.try_recv() {
            self.asking.remove(&d);
            self.exists.insert(d, there);
            any = true;
        }
        if any {
            self.set_flags();
        }
    }

    /// A new list for the draft; the selection stays on its folder, or goes when that is gone.
    fn replace_entries(&mut self, new: Vec<String>) {
        self.sel = moved_selection(&self.entries, &new, self.sel);
        self.entries = new;
    }

    fn changed(&self) -> bool {
        self.entries != self.orig_entries
    }

    fn value(&self) -> String {
        join_path(&self.entries)
    }
}

fn copy(ctx: &egui::Context, text: impl Into<String>, what: String) {
    ctx.copy_text(text.into());
    kit::toast(ctx, kit::Kind::Ok, what);
}

/// The toast after copying a value: says so when the value is one the page hides.
fn copied_value(name: &str, masked: bool) -> String {
    if masked { tf(format!("Đã sao chép giá trị thật (đang ẩn) của {name}")) } else { tf(format!("Đã sao chép giá trị của {name}")) }
}

fn origin_label(o: Origin) -> &'static str {
    match o {
        Origin::User => t("Người dùng"),
        Origin::System => t("Hệ thống"),
        Origin::UserOverSystem => t("Người dùng ⟶ ghi đè"),
        Origin::Merged => t("Hệ thống + Người dùng"),
        Origin::Process => t("Tiến trình này"),
    }
}

fn origin_tip(o: Origin) -> &'static str {
    match o {
        Origin::User => t("Đặt trong HKCU\\Environment (biến của người dùng)."),
        Origin::System => t("Đặt trong HKLM\\…\\Session Manager\\Environment (biến của hệ thống)."),
        Origin::UserOverSystem => t("Có ở cả người dùng và hệ thống: giá trị của người dùng được dùng."),
        Origin::Merged => t("Windows ghép giá trị hệ thống rồi đến giá trị người dùng."),
        Origin::Process => t("Không có trong registry: do Windows hoặc chương trình mở DevSuite đặt."),
    }
}

fn source_label(s: Source) -> &'static str {
    match s {
        Source::User => t("Người dùng"),
        Source::System => t("Hệ thống"),
        Source::Process => t("Tiến trình này"),
    }
}

/// A small rounded label painted at `pos` (left-centre), returning its width.
fn paint_badge(ui: &egui::Ui, p: &Palette, pos: egui::Pos2, text: &str, color: Color32) -> f32 {
    let font = egui::FontId::proportional(11.0);
    let g = ui.painter().layout_no_wrap(text.to_string(), font, color);
    let r = egui::Rect::from_min_size(egui::pos2(pos.x, pos.y - 9.0), egui::vec2(g.size().x + 12.0, 18.0));
    ui.painter().rect_filled(r, 9.0, kit::mix(p.bg, color, if p.dark { 0.2 } else { 0.12 }));
    ui.painter().galley(egui::pos2(r.left() + 6.0, r.center().y - g.size().y / 2.0), g, color);
    r.width()
}

fn badge_width(ui: &egui::Ui, text: &str) -> f32 {
    ui.fonts_mut(|f| f.layout_no_wrap(text.to_string(), egui::FontId::proportional(11.0), Color32::WHITE).size().x) + 12.0
}

/// Cuts `text` to `width` in `font`.
fn elide_font(ui: &egui::Ui, text: &str, width: f32, font: &egui::FontId) -> String {
    kit::elide_with(text, width, |s| ui.fonts_mut(|f| f.layout_no_wrap(s.to_string(), font.clone(), Color32::WHITE).size().x))
}

/// The width `kit::seg` gives `labels`.
pub(crate) fn seg_w(ui: &egui::Ui, labels: &[&str]) -> f32 {
    let font = egui::FontId::new(12.5, crate::theme::semibold());
    labels.iter().map(|l| ui.fonts_mut(|f| f.layout_no_wrap(l.to_string(), font.clone(), Color32::WHITE).size().x) + 22.0).sum::<f32>() + 6.0
}

/// `kit::tb_sep` when a control `next` px wide still fits after it: at the end of a line it was
/// left hanging with nothing to separate.
fn sep_before(ui: &mut egui::Ui, p: &Palette, next: f32) {
    if ui.available_size_before_wrap().x > 13.0 + next + 2.0 * ui.spacing().item_spacing.x {
        kit::tb_sep(ui, p);
    }
}

/// The search field: a 30 px rounded box with a magnifier and a clear button.
pub(crate) fn search_box(ui: &mut egui::Ui, p: &Palette, id: Option<egui::Id>, text: &mut String, hint: &str, width: f32, focus: bool) -> egui::Response {
    slot(ui, width, egui::Layout::left_to_right(egui::Align::Center), |ui| {
        let rect = ui.max_rect();
        let back = ui.painter().add(egui::Shape::Noop);
        ui.add_space(8.0);
        crate::icons::show(ui, "search", 14.0, p.fg3);
        let clear_w = if text.is_empty() { 8.0 } else { 34.0 };
        let mut edit = egui::TextEdit::singleline(text).align(egui::Align2::LEFT_CENTER).hint_text(hint).frame(egui::Frame::NONE).desired_width((ui.available_width() - clear_w).max(40.0));
        if let Some(id) = id {
            edit = edit.id(id);
        }
        let r = ui.add(edit);
        if focus {
            r.request_focus();
        }
        // egui drops the focus on Escape before the field is drawn: lost_focus sees the key.
        if (r.has_focus() || r.lost_focus()) && ui.input(|i| i.key_pressed(egui::Key::Escape)) {
            text.clear();
        }
        if !text.is_empty() && kit::icon_btn(ui, p, "close", t("Xoá (Esc)")).clicked() {
            text.clear();
        }
        let line = if r.has_focus() { p.accent } else { crate::theme::border2(p) };
        ui.painter().set(back, egui::epaint::RectShape::new(rect, 7.0, p.bg, Stroke::new(1.0, line), egui::StrokeKind::Inside));
        r
    })
}

/// A row's background: hover and open states, edge to edge.
fn row_bg(ui: &egui::Ui, p: &Palette, rect: egui::Rect, resp: &egui::Response, open: bool) {
    let (h, _) = kit::anim(ui, resp);
    if open {
        ui.painter().rect_filled(rect, 6.0, p.sel.gamma_multiply(if p.dark { 0.5 } else { 0.6 }));
    } else if h > 0.0 {
        ui.painter().rect_filled(rect, 6.0, p.bg2.gamma_multiply(h));
    }
}

/// A child Ui over the right end of a row, laid out right to left, for its buttons.
fn row_buttons(ui: &mut egui::Ui, rect: egui::Rect, width: f32) -> egui::Ui {
    let r = egui::Rect::from_min_max(egui::pos2(rect.right() - width, rect.top()), rect.right_bottom());
    let mut c = ui.new_child(egui::UiBuilder::new().max_rect(r.shrink2(Vec2::new(4.0, 0.0))).layout(egui::Layout::right_to_left(egui::Align::Center)));
    c.spacing_mut().item_spacing.x = 2.0;
    c
}

fn open_folder(ctx: &egui::Context, dir: &str) {
    if let Err(e) = std::process::Command::new("explorer").arg(dir).spawn() {
        kit::toast(ctx, kit::Kind::Error, tf(format!("Không mở được thư mục: {e}")));
    }
}

fn reveal_file(ctx: &egui::Context, path: &Path) {
    #[cfg(windows)]
    let r = {
        use std::os::windows::process::CommandExt;
        std::process::Command::new("explorer").raw_arg(format!("/select,\"{}\"", path.display())).spawn()
    };
    #[cfg(not(windows))]
    let r = std::process::Command::new("xdg-open").arg(path.parent().unwrap_or(path)).spawn();
    if let Err(e) = r {
        kit::toast(ctx, kit::Kind::Error, tf(format!("Không mở được thư mục: {e}")));
    }
}

fn open_env_dialog(ctx: &egui::Context) {
    match std::process::Command::new("rundll32.exe").arg("sysdm.cpl,EditEnvironmentVariables").spawn() {
        Ok(_) => kit::toast(ctx, kit::Kind::Info, t("Sau khi lưu thay đổi, mở lại DevSuite để nhận biến mới.")),
        Err(e) => kit::toast(ctx, kit::Kind::Error, tf(format!("Không mở được hộp thoại Biến môi trường: {e}"))),
    }
}

impl State {
    /// Opens the made-up machine on the state a screenshot asked for: vars, open, stale, path,
    /// syspath, edit, leave, review, which, tools, export, import, varedit, varadd, varreview or vardelete.
    fn open_demo(&mut self, ctx: &egui::Context, name: &str) {
        // A fixed time: two shots of the same state are the same picture.
        let snap = Arc::new(Snapshot { at: "09:41:00".to_string(), took_ms: 12, ..load() });
        self.snap = Some(snap.clone());
        match name {
            "open" => self.open_var = Some("ANDROID_HOME".to_string()),
            "stale" => self.open_var = Some("JAVA_HOME".to_string()),
            "path" => {
                self.tab = Tab::Path;
                self.open_path = Some(11);
            }
            "syspath" => {
                self.tab = Tab::Path;
                self.path_view = PathView::System;
            }
            "edit" | "leave" | "review" => {
                self.tab = Tab::Path;
                self.open_editor(ctx, &snap);
                if let Some(ed) = self.editor.as_mut() {
                    ed.entries.swap(0, 1);
                    ed.entries.remove(3);
                    ed.entries.push(r"D:\new\tools".to_string());
                    ed.sel = Some(1);
                    ed.refresh(ctx);
                    ed.review = name == "review";
                    ed.leave_at = (name == "leave").then_some(f64::INFINITY);
                }
            }
            "which" => {
                self.tab = Tab::Which;
                self.which_q = "npm".to_string();
            }
            "tools" => self.tab = Tab::Tools,
            "export" => self.export_dlg = read_user_vars().ok().map(|vars| ExportDlg { vars, secrets: false }),
            "varedit" => self.open_var(ctx, "TEMP", false),
            "varadd" => self.var_dlg = Some(VarDlg { add: true, name: "DEMO_TOKEN".to_string(), value: "made-up".to_string(), was: String::new(), reveal: false, focus: true, err: None }),
            "varreview" => self.review_var(ctx, "ANDROID_HOME", Some(r"D:\Android\Sdk"), false, false),
            "vardelete" => self.review_var(ctx, "NODE_OPTIONS", None, false, false),
            "import" => self.import_dlg = read_user_vars().ok().map(|cur| ImportDlg::new(r"C:\Users\demo\project\.env".to_string(), demo::DOTENV, false, &cur)),
            _ => {}
        }
    }

    fn reload(&mut self, ctx: &egui::Context) {
        let (tx, rx) = mpsc::channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(load());
            ctx.request_repaint();
        });
        self.load_rx = Some(rx);
        // The which result and the tools depend on PATH: run them again on the new snapshot.
        self.which_for.clear();
        self.which_res = None;
        if !self.tools.is_empty() {
            self.tools.clear();
        }
    }

    fn poll(&mut self, ctx: &egui::Context) {
        if let Some(rx) = &self.load_rx {
            match rx.try_recv() {
                Ok(s) => {
                    self.snap = Some(Arc::new(s));
                    self.load_rx = None;
                    if self.open_path.is_some_and(|i| i >= self.snap.as_ref().map_or(0, |s| s.path.len())) {
                        self.open_path = None;
                    }
                }
                Err(mpsc::TryRecvError::Disconnected) => self.load_rx = None,
                Err(mpsc::TryRecvError::Empty) => {}
            }
        }
        if let Some(rx) = &self.which_rx {
            match rx.try_recv() {
                Ok(r) => {
                    if r.0 == self.which_for {
                        self.which_res = Some(r);
                        self.which_rx = None;
                    }
                }
                Err(mpsc::TryRecvError::Disconnected) => self.which_rx = None,
                Err(mpsc::TryRecvError::Empty) => {}
            }
        }
        if let Some(rx) = &self.tools_rx {
            loop {
                match rx.try_recv() {
                    Ok((i, s)) => {
                        if let Some(slot) = self.tools.get_mut(i) {
                            *slot = s;
                        }
                    }
                    Err(mpsc::TryRecvError::Empty) => break,
                    Err(mpsc::TryRecvError::Disconnected) => {
                        self.tools_rx = None;
                        break;
                    }
                }
            }
        }
        let _ = ctx;
    }

    fn start_tools(&mut self, ctx: &egui::Context) {
        let Some(s) = &self.snap else { return };
        let dirs = Arc::new(s.dirs());
        let pathext = Arc::new(s.pathext.clone());
        let (tx, rx) = mpsc::channel();
        self.tools = vec![ToolStatus::Running; TOOLS.len()];
        for i in 0..TOOLS.len() {
            let (tx, dirs, pathext, ctx) = (tx.clone(), dirs.clone(), pathext.clone(), ctx.clone());
            std::thread::spawn(move || {
                let st = probe(&TOOLS[i], &dirs, &pathext);
                let _ = tx.send((i, st));
                ctx.request_repaint();
            });
        }
        self.tools_rx = Some(rx);
    }

    fn start_which(&mut self, ctx: &egui::Context) {
        // While PATH is read again, wait for the new snapshot instead of searching the old one.
        if self.load_rx.is_some() {
            return;
        }
        let q = self.which_q.trim().to_string();
        if q == self.which_for {
            return;
        }
        self.which_for = q.clone();
        if q.is_empty() {
            self.which_res = None;
            self.which_rx = None;
            return;
        }
        let Some(s) = &self.snap else { return };
        let (dirs, pathext) = (s.dirs(), s.pathext.clone());
        let (tx, rx) = mpsc::channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let hits = which(&q, &dirs, &pathext, file_exists);
            let _ = tx.send((q, hits));
            ctx.request_repaint();
        });
        self.which_rx = Some(rx);
    }

    pub fn ui(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let ctx = ui.ctx().clone();
        self.poll(&ctx);
        if self.snap.is_none() && self.load_rx.is_none() {
            match demo::state() {
                Some(name) => self.open_demo(&ctx, name),
                None => self.reload(&ctx),
            }
        }
        if ui.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::F)) {
            if self.tab == Tab::Tools || (self.tab == Tab::Path && self.editor.is_some()) {
                self.tab = Tab::Vars;
            }
            self.focus_search = true;
        }
        if self.editor.is_none() && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::F5)) {
            self.reload(&ctx);
        }

        self.toolbar(ui, p, &ctx);
        let Some(snap) = self.snap.clone() else {
            kit::loading(ui, p, t("Đang đọc biến môi trường…"));
            return;
        };
        egui::Frame::new().inner_margin(egui::Margin { left: 12, right: 12, top: 8, bottom: 6 }).show(ui, |ui| {
            ui.set_width(ui.available_width());
            for e in &snap.errors {
                ui.label(RichText::new(tf(format!("Không đọc được registry: {e}"))).size(12.0).color(kit::bad_text(p)));
            }
            match self.tab {
                Tab::Vars => self.vars_ui(ui, p, &ctx, &snap),
                Tab::Path => self.path_ui(ui, p, &ctx, &snap),
                Tab::Which => self.which_ui(ui, p, &ctx, &snap),
                Tab::Tools => self.tools_ui(ui, p, &ctx, &snap),
            }
        });
        self.export_ui(&ctx, p);
        self.var_ui(&ctx, p);
        self.import_ui(&ctx, p);
    }

    fn toolbar(&mut self, ui: &mut egui::Ui, p: &Palette, ctx: &egui::Context) {
        let (nv, np) = self.snap.as_ref().map_or((0, 0), |s| (s.vars.len(), s.path.len()));
        let narrow = ui.available_width() < 760.0;
        kit::toolbar_frame(p).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                // As tall as the tabs, so the buttons at the right line up with them.
                ui.set_min_height(32.0);
                let l_vars = if nv > 0 { tf(format!("Biến ({nv})")) } else { t("Biến").to_string() };
                let l_path = if np > 0 { format!("PATH ({np})") } else { "PATH".to_string() };
                let before = self.tab;
                // The tabs shrink to what the buttons leave: in a split view they ran under them.
                let right = if narrow { 2.0 * 30.0 + 18.0 } else { 0.0 };
                ui.scope(|ui| {
                    ui.set_max_width((ui.available_width() - right).max(120.0));
                    kit::tabs(ui, p, &mut self.tab, &[(Tab::Vars, &l_vars), (Tab::Path, &l_path), (Tab::Which, t("Tìm lệnh")), (Tab::Tools, t("Công cụ"))]);
                });
                if self.tab != before && self.tab == Tab::Which {
                    self.which_focus = true;
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    let open_label = if narrow { "" } else { t("Mở Biến môi trường của Windows") };
                    if kit::btn(ui, p, "external", open_label).on_hover_text(t("Mở hộp thoại Biến môi trường của Windows, nơi sửa được cả biến hệ thống")).clicked() {
                        open_env_dialog(ctx);
                    }
                    let busy = self.load_rx.is_some();
                    let r = kit::btn(ui, p, "refresh", "").on_hover_text(t("Đọc lại (F5)"));
                    if r.clicked() && !busy {
                        self.reload(ctx);
                    }
                    if busy {
                        ui.add(egui::Spinner::new().size(14.0).color(p.accent));
                    }
                });
            });
        });
        ui.painter().hline(ui.min_rect().x_range(), ui.min_rect().bottom(), Stroke::new(1.0, p.border));
    }

    // ---------- variables ----------

    fn vars_ui(&mut self, ui: &mut egui::Ui, p: &Palette, ctx: &egui::Context, snap: &Snapshot) {
        let w = ui.available_width();
        if self.stale_only && snap.vars.iter().all(|r| r.sync == SyncState::Same) {
            self.stale_only = false;
        }
        if self.broken_only && snap.broken.is_empty() {
            self.broken_only = false;
        }
        bar_row(ui, true, |ui| {
            ui.spacing_mut().item_spacing = Vec2::new(8.0, 6.0);
            // The search takes what the filter and the eye leave, or a line of its own: with a
            // guessed width the eye was pushed alone onto a second line.
            let rest = w - seg_w(ui, &[t("Tất cả"), t("Người dùng"), t("Hệ thống"), t("Tiến trình này")]) - 24.0 - 2.0 * 8.0 - 1.0;
            let sw = if rest < 180.0 { w } else { rest.min(460.0) };
            let focus = std::mem::take(&mut self.focus_search);
            search_box(ui, p, None, &mut self.search, t("Tìm theo tên hoặc giá trị (Ctrl+F)"), sw, focus);
            kit::seg(ui, p, &mut self.origin, &[(OriginFilter::All, t("Tất cả")), (OriginFilter::User, t("Người dùng")), (OriginFilter::System, t("Hệ thống")), (OriginFilter::Process, t("Tiến trình này"))]);
            let (icon, tip) = if self.reveal_all { ("eye-off", t("Ẩn mọi giá trị bí mật")) } else { ("eye", t("Hiện mọi giá trị bí mật")) };
            if kit::icon_btn_on(ui, p, icon, tip, self.reveal_all).clicked() {
                self.reveal_all = !self.reveal_all;
                if !self.reveal_all {
                    self.revealed.clear();
                }
            }
        });
        ui.add_space(6.0);

        let rows: Vec<&VarRow> = snap
            .vars
            .iter()
            .filter(|r| match self.origin {
                OriginFilter::All => true,
                OriginFilter::User => matches!(r.origin, Origin::User | Origin::UserOverSystem | Origin::Merged),
                OriginFilter::System => matches!(r.origin, Origin::System | Origin::UserOverSystem | Origin::Merged),
                OriginFilter::Process => r.origin == Origin::Process,
            })
            .filter(|r| !self.stale_only || r.sync != SyncState::Same)
            .filter(|r| !self.broken_only || snap.broken.contains_key(&r.name))
            .filter(|r| {
                let reveal = self.reveal_all || self.revealed.contains(&r.name);
                // The registry's newer value counts too.
                var_matches(&r.name, &r.value, &self.search, reveal) || matches!(&r.sync, SyncState::Changed(reg) if var_matches(&r.name, reg, &self.search, reveal))
            })
            .collect();
        let secrets = snap.vars.iter().filter(|r| is_secret_var(&r.name, &r.value)).count();
        let stale = snap.vars.iter().filter(|r| r.sync != SyncState::Same).count();

        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 14.0;
            ui.label(RichText::new(tf(format!("{} / {} biến", rows.len(), snap.vars.len()))).size(12.0).color(p.fg2));
            if secrets > 0 {
                let s = if self.reveal_all { tf(format!("{secrets} bí mật đang hiện")) } else { tf(format!("{secrets} bí mật được ẩn")) };
                ui.label(RichText::new(s).size(12.0).color(p.fg3));
            }
            ui.label(RichText::new(tf(format!("Đọc lúc {} · {} ms", snap.at, snap.took_ms))).size(12.0).color(p.fg3));
            let nb = snap.broken.len();
            if nb > 0 {
                let label = if self.broken_only { t("Xem mọi biến").to_string() } else { tf(format!("{nb} biến trỏ tới đường dẫn không tồn tại")) };
                let r = ui.add(egui::Label::new(RichText::new(label).size(12.0).color(kit::warn_text(p)).underline()).sense(Sense::click()).selectable(false));
                if r.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(t("Bấm để chỉ xem các biến có giá trị là thư mục hoặc tệp không còn tồn tại (vd. JAVA_HOME trỏ tới bản JDK đã gỡ).")).clicked() {
                    self.broken_only = !self.broken_only;
                }
            }
        });
        // Copy every shown variable as shell commands (hidden secrets are left out). Wraps in a
        // narrow pane instead of clipping the import / export buttons.
        bar_row(ui, true, |ui| {
            ui.spacing_mut().item_spacing = Vec2::new(6.0, 6.0);
            ui.label(RichText::new(tf(format!("Sao chép {} biến đang hiện dạng:", rows.len()))).size(12.0).color(p.fg2));
            for sh in [Shell::PowerShell, Shell::Cmd, Shell::Bash] {
                if kit::btn(ui, p, "copy", sh.label()).on_hover_text(t("Mỗi biến một lệnh; giá trị bí mật đang ẩn không được chép.")).clicked() {
                    let shown: Vec<(&str, &str)> = rows.iter().filter(|r| !is_secret_var(&r.name, &r.value) || self.reveal_all || self.revealed.contains(&r.name)).map(|r| (r.name.as_str(), r.value.as_str())).collect();
                    let hidden = rows.len() - shown.len();
                    let (text, skipped) = export_block(sh, &shown);
                    let mut msg = tf(format!("Đã sao chép {} lệnh {}", shown.len() - skipped, sh.label()));
                    if hidden > 0 {
                        msg += &tf(format!(" · bỏ {hidden} bí mật đang ẩn"));
                    }
                    if skipped > 0 {
                        msg += &tf(format!(" · bỏ {skipped} biến {} không đặt được", sh.label()));
                    }
                    copy(ctx, text, msg);
                }
            }
            if kit::btn(ui, p, "copy", "JSON").on_hover_text(t("Một đối tượng JSON gồm tên và giá trị, vd. cho \"env\" trong launch.json; giá trị bí mật đang ẩn không được chép.")).clicked() {
                let shown: Vec<(&str, &str)> = rows.iter().filter(|r| !is_secret_var(&r.name, &r.value) || self.reveal_all || self.revealed.contains(&r.name)).map(|r| (r.name.as_str(), r.value.as_str())).collect();
                let hidden = rows.len() - shown.len();
                let mut msg = tf(format!("Đã sao chép {} biến dạng JSON", shown.len()));
                if hidden > 0 {
                    msg += &tf(format!(" · bỏ {hidden} bí mật đang ẩn"));
                }
                copy(ctx, env_json(&shown), msg);
            }
            sep_before(ui, p, btn_w(ui, t("Thêm biến…")));
            if kit::btn(ui, p, "plus", t("Thêm biến…")).on_hover_text(t("Thêm một biến của người dùng (HKCU\\Environment)")).clicked() {
                self.var_dlg = Some(VarDlg { add: true, name: String::new(), value: String::new(), was: String::new(), reveal: false, focus: true, err: None });
            }
            if kit::btn(ui, p, "export", t("Xuất .env…")).on_hover_text(t("Lưu các biến của người dùng (HKCU\\Environment) thành file .env")).clicked() {
                match read_user_vars() {
                    Ok(vars) => self.export_dlg = Some(ExportDlg { vars, secrets: false }),
                    Err(e) => kit::toast(ctx, kit::Kind::Error, tf(format!("Không đọc được biến của người dùng: {e}"))),
                }
            }
            if kit::btn(ui, p, "import", t("Nhập .env…")).on_hover_text(t("Đọc một file .env, xem khác biệt với biến của người dùng rồi mới ghi")).clicked() {
                self.start_import(ctx);
            }
        });
        if stale > 0 {
            ui.add_space(4.0);
            egui::Frame::new().fill(kit::mix(p.bg, kit::AMBER, 0.12)).corner_radius(6).inner_margin(egui::Margin::symmetric(10, 6)).show(ui, |ui| {
                ui.set_width(ui.available_width());
                let text = RichText::new(tf(format!("{stale} biến khác với registry. DevSuite nhận biến môi trường lúc khởi động: mở lại DevSuite để dùng giá trị mới."))).size(12.0).color(p.fg);
                let label = if self.stale_only { t("Xem mọi biến") } else { t("Chỉ xem các biến này") };
                // The button ends the line, or has its own under the text: after a wrapped text
                // it stood in the middle of the second line.
                let wide = ui.available_width() >= 860.0;
                let mut flip = false;
                bar_row(ui, false, |ui| {
                    crate::icons::show(ui, "info", 14.0, kit::warn_text(p));
                    if wide {
                        ui.label(text);
                        let need = btn_w(ui, label);
                        flip = trailing(ui, need, |ui| kit::btn(ui, p, "filter", label).clicked());
                    } else {
                        ui.add(egui::Label::new(text).wrap());
                    }
                });
                if !wide {
                    flip = kit::btn(ui, p, "filter", label).clicked();
                }
                if flip {
                    self.stale_only = !self.stale_only;
                }
            });
        }
        ui.add_space(6.0);

        if rows.is_empty() {
            kit::empty_state(ui, p, "search", RichText::new(t("Không có biến nào khớp")).size(15.0).color(p.fg), t("Thử từ khoá khác hoặc chọn \"Tất cả\"."), |ui| {
                if kit::btn(ui, p, "close", t("Xoá bộ lọc")).clicked() {
                    self.search.clear();
                    self.origin = OriginFilter::All;
                    self.stale_only = false;
                    self.broken_only = false;
                }
            });
            return;
        }
        // Room for the eye in every row when one has it, so the badges line up.
        let eyes = rows.iter().any(|r| is_secret_var(&r.name, &r.value));
        egui::ScrollArea::vertical().id_salt("env-vars").auto_shrink([false; 2]).show(ui, |ui| {
            for r in rows {
                let missing = snap.broken.get(&r.name).map(Vec::as_slice).unwrap_or(&[]);
                self.var_row(ui, p, ctx, r, missing, eyes);
            }
        });
    }

    #[allow(clippy::too_many_arguments)]
    fn var_row(&mut self, ui: &mut egui::Ui, p: &Palette, ctx: &egui::Context, r: &VarRow, missing: &[String], eyes: bool) {
        let w = ui.available_width();
        let open = self.open_var.as_deref() == Some(r.name.as_str());
        let secret = is_secret_var(&r.name, &r.value);
        let reveal = self.reveal_all || self.revealed.contains(&r.name);
        let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, ROW_H), Sense::click());
        row_bg(ui, p, rect, &resp, open);
        let mono = egui::FontId::monospace(12.5);
        let btn_w = if eyes { 82.0 } else { 56.0 };
        let badge = origin_label(r.origin);
        let show_badge = w > 520.0;
        let bw = if show_badge { badge_width(ui, badge) + 8.0 } else { 0.0 };
        let name_w = (w * 0.32).clamp(90.0, 260.0);
        let x = rect.left() + 8.0;
        let cy = rect.center().y;
        let name_col = match r.sync {
            SyncState::Same => p.fg,
            _ => kit::warn_text(p),
        };
        // Room at the end of the name column for the "missing path" mark.
        let mark_w = if missing.is_empty() { 0.0 } else { 16.0 };
        let name = elide_font(ui, &r.name, name_w - 12.0 - mark_w, &mono);
        let name_cut = name != r.name;
        ui.painter().text(egui::pos2(x, cy), egui::Align2::LEFT_CENTER, name, mono.clone(), name_col);
        if !missing.is_empty() {
            let ir = egui::Rect::from_center_size(egui::pos2(x + name_w - 12.0 - mark_w / 2.0 + 4.0, cy), Vec2::splat(13.0));
            crate::icons::paint(ui, ir, "alert", 13.0, kit::warn_text(p));
            let tip = if secret && !reveal { t("Giá trị trỏ tới đường dẫn không tồn tại.").to_string() } else { tf(format!("Không tồn tại: {}", missing.join("; "))) };
            ui.interact(ir.expand(3.0), resp.id.with("missing"), Sense::hover()).on_hover_text(tip);
        }
        let vx = x + name_w;
        let vw = (rect.right() - btn_w - bw - vx - 8.0).max(0.0);
        let shown = shown_value(&r.name, &r.value, reveal);
        let first = shown.lines().next().unwrap_or("");
        // A value over several lines shows its first one, marked as cut.
        let first = if shown.contains(['\n', '\r']) { format!("{} …", first.trim_end()) } else { first.to_string() };
        let val = if shown.is_empty() { t("(trống)").to_string() } else { elide_font(ui, &first, vw, &mono) };
        ui.painter().text(egui::pos2(vx, cy), egui::Align2::LEFT_CENTER, val, mono, if shown.is_empty() { p.fg3 } else { p.fg2 });
        if show_badge {
            let col = match r.origin {
                Origin::User | Origin::UserOverSystem => p.accent,
                Origin::Merged => p.accent,
                Origin::System => p.fg2,
                Origin::Process => p.fg3,
            };
            let bx = rect.right() - btn_w - bw;
            let br = egui::Rect::from_min_size(egui::pos2(bx, rect.top()), egui::vec2(bw, ROW_H));
            paint_badge(ui, p, egui::pos2(bx, cy), badge, col);
            ui.interact(br, resp.id.with("badge"), Sense::hover()).on_hover_text(origin_tip(r.origin));
        }
        let mut b = row_buttons(ui, rect, btn_w);
        if kit::icon_btn(&mut b, p, "copy", t("Sao chép giá trị")).clicked() {
            copy(ctx, r.value.clone(), copied_value(&r.name, secret && !reveal));
        }
        if kit::icon_btn(&mut b, p, "type", t("Sao chép tên")).clicked() {
            copy(ctx, r.name.clone(), tf(format!("Đã sao chép tên {}", r.name)));
        }
        if secret {
            let (icon, tip) = if reveal { ("eye-off", t("Ẩn giá trị")) } else { ("eye", t("Hiện giá trị")) };
            if kit::icon_btn_on(&mut b, p, icon, tip, reveal).clicked() {
                if reveal {
                    self.revealed.remove(&r.name);
                    if self.reveal_all {
                        self.reveal_all = false;
                        // Keep the others revealed: only this one goes back to hidden.
                        for v in self.snap.as_ref().map(|s| s.vars.as_slice()).unwrap_or(&[]) {
                            if is_secret_var(&v.name, &v.value) && v.name != r.name {
                                self.revealed.insert(v.name.clone());
                            }
                        }
                    }
                } else {
                    self.revealed.insert(r.name.clone());
                }
            }
        }
        if resp.clicked() {
            self.open_var = if open { None } else { Some(r.name.clone()) };
        }
        if resp.secondary_clicked() {
            self.menu_var = Some(r.clone());
        }
        resp.context_menu(|ui| {
            let Some(r) = &self.menu_var else { return };
            let masked = is_secret_var(&r.name, &r.value) && !self.reveal_all && !self.revealed.contains(&r.name);
            if ui.button(t("Sao chép tên")).clicked() {
                copy(ctx, r.name.clone(), tf(format!("Đã sao chép tên {}", r.name)));
                ui.close();
            }
            if ui.button(t("Sao chép giá trị")).clicked() {
                copy(ctx, r.value.clone(), copied_value(&r.name, masked));
                ui.close();
            }
            if ui.button(t("Sao chép TÊN=giá trị")).clicked() {
                copy(ctx, format!("{}={}", r.name, r.value), copied_value(&r.name, masked));
                ui.close();
            }
        });
        // The full name when the row had to cut it.
        let resp = if name_cut { resp.on_hover_text(RichText::new(&r.name).monospace()) } else { resp };
        let resp = match &r.sync {
            SyncState::Changed(_) => resp.on_hover_text(t("Giá trị trong registry khác giá trị DevSuite đang dùng.")),
            SyncState::NotLoaded => resp.on_hover_text(t("Có trong registry nhưng DevSuite chưa nạp: mở lại DevSuite.")),
            SyncState::Same => resp,
        };
        let _ = resp;
        if open {
            self.var_details(ui, p, ctx, r, reveal, missing);
        }
    }

    fn var_details(&mut self, ui: &mut egui::Ui, p: &Palette, ctx: &egui::Context, r: &VarRow, reveal: bool, missing: &[String]) {
        egui::Frame::new().fill(p.bg2).corner_radius(6).inner_margin(egui::Margin::symmetric(12, 8)).outer_margin(egui::Margin { left: 8, right: 4, top: 2, bottom: 6 }).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new(&r.name).monospace().strong().color(p.fg));
                ui.label(RichText::new(origin_label(r.origin)).size(12.0).color(p.fg2)).on_hover_text(origin_tip(r.origin));
                match &r.sync {
                    SyncState::Changed(_) => {
                        ui.label(RichText::new(t("Khác registry")).size(12.0).color(kit::warn_text(p)));
                    }
                    SyncState::NotLoaded => {
                        ui.label(RichText::new(t("Chưa nạp vào DevSuite")).size(12.0).color(kit::warn_text(p)));
                    }
                    SyncState::Same => {}
                }
            });
            ui.add_space(4.0);
            let shown = shown_value(&r.name, &r.value, reveal);
            let parts = split_path(shown);
            if shown.contains(';') && parts.len() > 1 {
                for (i, part) in parts.iter().enumerate() {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(format!("{:>2}", i + 1)).monospace().color(p.fg3));
                        ui.add(egui::Label::new(RichText::new(part).monospace().color(p.fg)).wrap());
                    });
                }
            } else if shown.is_empty() {
                ui.label(RichText::new(t("(trống)")).color(p.fg3));
            } else {
                ui.add(egui::Label::new(RichText::new(shown).monospace().color(p.fg)).wrap());
            }
            if let SyncState::Changed(reg) = &r.sync {
                ui.add_space(6.0);
                ui.label(RichText::new(t("Giá trị trong registry:")).size(12.0).color(p.fg2));
                ui.add(egui::Label::new(RichText::new(shown_value(&r.name, reg, reveal)).monospace().color(p.fg2)).wrap());
            }
            if !missing.is_empty() {
                ui.add_space(6.0);
                ui.horizontal_wrapped(|ui| {
                    crate::icons::show(ui, "alert", 13.0, kit::warn_text(p));
                    ui.label(RichText::new(tf(format!("Đường dẫn không tồn tại ({}): chương trình dùng biến này có thể lỗi.", missing.len()))).size(12.0).color(kit::warn_text(p)));
                });
                // The value itself when it is one path: it is already written above.
                let same = missing.len() == 1 && missing[0] == r.value.trim();
                if !same && (reveal || !is_secret_var(&r.name, &r.value)) {
                    for m in missing {
                        ui.add(egui::Label::new(RichText::new(m).monospace().size(12.0).color(kit::warn_text(p))).wrap());
                    }
                }
            }
            ui.add_space(6.0);
            if matches!(r.origin, Origin::User | Origin::UserOverSystem) && !MERGED_VARS.contains(&r.name.to_uppercase().as_str()) {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    if kit::btn(ui, p, "edit", t("Sửa…")).on_hover_text(t("Đổi giá trị lưu trong registry của biến này")).clicked() {
                        self.open_var(ctx, &r.name, reveal);
                    }
                    if kit::btn(ui, p, "trash", t("Xoá…")).on_hover_text(t("Xoá biến này khỏi các biến của người dùng (có hỏi lại)")).clicked() {
                        self.review_var(ctx, &r.name, None, false, reveal);
                    }
                });
                ui.add_space(6.0);
            }
            bar_row(ui, true, |ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                ui.label(RichText::new(t("Sao chép lệnh đặt biến:")).size(12.0).color(p.fg2));
                for sh in [Shell::PowerShell, Shell::Cmd, Shell::Bash] {
                    match export_line(sh, &r.name, &r.value) {
                        Some(line) => {
                            // The command holds the real value: say so when it is hidden.
                            let masked = is_secret_var(&r.name, &r.value) && !reveal;
                            let tip = if masked { tf(format!("{}\n(giá trị bí mật thật sẽ được chép)", export_line(sh, &r.name, MASK).unwrap_or_default())) } else { line.clone() };
                            if kit::btn(ui, p, "copy", sh.label()).on_hover_text(tip).clicked() {
                                let msg = if masked { tf(format!("Đã sao chép lệnh {} cho {} (kèm giá trị bí mật thật)", sh.label(), r.name)) } else { tf(format!("Đã sao chép lệnh {} cho {}", sh.label(), r.name)) };
                                copy(ctx, line, msg);
                            }
                        }
                        None => {
                            btn_on(ui, p, false, "copy", sh.label()).on_disabled_hover_text(tf(format!("{} không đặt được biến này (tên hoặc giá trị không hợp lệ ở shell đó).", sh.label())));
                        }
                    }
                }
                if r.name.eq_ignore_ascii_case("PATH") {
                    ui.add_space(8.0);
                    if kit::btn(ui, p, "arrow-right", t("Xem trong thẻ PATH")).clicked() {
                        self.tab = Tab::Path;
                    }
                }
            });
        });
    }

    // ---------- PATH ----------

    fn path_ui(&mut self, ui: &mut egui::Ui, p: &Palette, ctx: &egui::Context, snap: &Snapshot) {
        if self.editor.is_some() {
            // A jump from Tìm lệnh lands on the open editor: drop the pending scroll so it does
            // not fire much later, when that row is opened by hand.
            self.scroll_path = false;
            self.editor_ui(ui, p, ctx, snap);
            return;
        }
        if self.path_view == PathView::System {
            self.sys_path_ui(ui, p, ctx, snap);
            return;
        }
        let missing = snap.path.iter().filter(|e| !e.exists).count();
        let dups = snap.path.iter().filter(|e| e.dup_of.is_some()).count();
        let shadow = snap.path.iter().filter(|e| !e.shadowed.is_empty()).count();
        // The pane's width, not what is left of the row after the switch.
        let w = ui.available_width();
        bar_row(ui, true, |ui| {
            ui.spacing_mut().item_spacing = Vec2::new(8.0, 6.0);
            kit::seg(ui, p, &mut self.path_view, &[(PathView::Active, t("Đang dùng")), (PathView::System, t("Hệ thống (HKLM)"))]);
            let focus = std::mem::take(&mut self.focus_search);
            search_box(ui, p, None, &mut self.path_q, t("Lọc thư mục… (Ctrl+F)"), if w < 560.0 { w } else { 240.0 }, focus);
            kit::seg(ui, p, &mut self.path_problems, &[(false, t("Tất cả")), (true, t("Có vấn đề"))]);
            if kit::btn(ui, p, "edit", t("Sửa PATH người dùng…"))
                .on_hover_text(t("Mở bản nháp PATH của người dùng (HKCU): đổi thứ tự, thêm, bỏ mục trùng hoặc thư mục không tồn tại. Chỉ ghi sau khi bạn xem thay đổi và xác nhận."))
                .clicked()
            {
                self.open_editor(ctx, snap);
            }
            if kit::btn(ui, p, "copy", t("Sao chép PATH")).on_hover_text(t("Sao chép mỗi mục trên một dòng")).clicked() {
                let text = snap.path.iter().map(|e| e.raw.as_str()).collect::<Vec<_>>().join("\r\n");
                copy(ctx, text, t("Đã sao chép PATH").to_string());
            }
        });
        ui.add_space(4.0);
        // A line of their own: after the buttons they broke in the middle of a phrase.
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 14.0;
            let chip = |ui: &mut egui::Ui, n: usize, label: String, col: Color32| {
                let c = if n == 0 { p.fg3 } else { col };
                ui.label(RichText::new(label).size(12.0).color(c));
            };
            ui.label(RichText::new(tf(format!("{} mục", snap.path.len()))).size(12.0).color(p.fg2));
            chip(ui, missing, tf(format!("{missing} thư mục không tồn tại")), kit::bad_text(p));
            chip(ui, dups, tf(format!("{dups} mục trùng")), kit::warn_text(p));
            chip(ui, shadow, tf(format!("{shadow} mục có lệnh bị che")), kit::warn_text(p));
        });
        ui.add_space(6.0);
        if snap.path.is_empty() {
            kit::empty_state(ui, p, "folder", RichText::new(t("PATH đang trống")).size(15.0).color(p.fg), t("Tiến trình DevSuite không có biến PATH."), |_| {});
            return;
        }
        let q = self.path_q.trim().to_lowercase();
        let rows: Vec<usize> = (0..snap.path.len())
            .filter(|&i| !self.path_problems || { let e = &snap.path[i]; !e.exists || e.dup_of.is_some() || !e.shadowed.is_empty() })
            .filter(|&i| q.is_empty() || snap.path[i].dir.to_lowercase().contains(&q) || snap.path[i].raw.to_lowercase().contains(&q))
            .collect();
        if rows.is_empty() && !q.is_empty() {
            kit::empty_state(ui, p, "search", RichText::new(t("Không có thư mục nào khớp")).size(15.0).color(p.fg), t("Thử một phần khác của đường dẫn."), |ui| {
                if kit::btn(ui, p, "close", t("Xoá bộ lọc")).clicked() {
                    self.path_q.clear();
                }
            });
            return;
        }
        if rows.is_empty() {
            kit::empty_state(ui, p, "ok", RichText::new(t("PATH không có vấn đề")).size(15.0).color(p.fg), t("Mọi thư mục đều tồn tại, không trùng và không có lệnh bị che."), |_| {});
            return;
        }
        egui::ScrollArea::vertical().id_salt("env-path").auto_shrink([false; 2]).show(ui, |ui| {
            for i in rows {
                self.path_row(ui, p, ctx, snap, i);
            }
        });
    }

    fn path_row(&mut self, ui: &mut egui::Ui, p: &Palette, ctx: &egui::Context, snap: &Snapshot, i: usize) {
        let e = &snap.path[i];
        let w = ui.available_width();
        let open = self.open_path == Some(i);
        let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, ROW_H), Sense::click());
        if open && std::mem::take(&mut self.scroll_path) {
            ui.scroll_to_rect(rect, Some(egui::Align::Center));
        }
        row_bg(ui, p, rect, &resp, open);
        let cy = rect.center().y;
        let mono = egui::FontId::monospace(12.5);
        ui.painter().text(egui::pos2(rect.left() + 30.0, cy), egui::Align2::RIGHT_CENTER, format!("{}", i + 1), egui::FontId::monospace(11.5), p.fg3);
        let (icon, col, tip) = if !e.exists {
            ("alert", kit::bad_text(p), t("Thư mục không tồn tại"))
        } else if e.dup_of.is_some() {
            ("copy", kit::warn_text(p), t("Trùng với một mục phía trước"))
        } else if !e.shadowed.is_empty() {
            ("eye-off", kit::warn_text(p), t("Có lệnh bị mục phía trước che"))
        } else {
            ("check", kit::ok_text(p), t("Không có vấn đề"))
        };
        let ir = egui::Rect::from_center_size(egui::pos2(rect.left() + 46.0, cy), Vec2::splat(14.0));
        crate::icons::paint(ui, ir, icon, 14.0, col);
        ui.interact(ir.expand(4.0), resp.id.with("flag"), Sense::hover()).on_hover_text(tip);
        let btn_w = 56.0;
        let show_badge = w > 480.0;
        let badge = source_label(e.source);
        // One width for every row, so the notes before the badges line up too.
        let bw = if show_badge { [Source::User, Source::System, Source::Process].iter().map(|s| badge_width(ui, source_label(*s))).fold(0.0f32, f32::max) + 8.0 } else { 0.0 };
        let mut flags = Vec::new();
        if let Some(j) = e.dup_of {
            flags.push(tf(format!("trùng #{}", j + 1)));
        }
        if !e.shadowed.is_empty() {
            flags.push(tf(format!("{} lệnh bị che", e.shadowed.len())));
        }
        let flag_text = flags.join(" · ");
        let fw = if flag_text.is_empty() || w < 420.0 { 0.0 } else { ui.fonts_mut(|f| f.layout_no_wrap(flag_text.clone(), egui::FontId::proportional(11.5), p.fg3).size().x) + 12.0 };
        let px = rect.left() + 60.0;
        let pw = (rect.right() - btn_w - bw - fw - px - 6.0).max(0.0);
        let text = if e.raw != e.dir { &e.raw } else { &e.dir };
        let shown = elide_font(ui, text, pw, &mono);
        let tc = if !e.exists { kit::bad_text(p) } else if e.dup_of.is_some() { p.fg3 } else { p.fg };
        ui.painter().text(egui::pos2(px, cy), egui::Align2::LEFT_CENTER, shown, mono, tc);
        if fw > 0.0 {
            ui.painter().text(egui::pos2(px + pw + 6.0, cy), egui::Align2::LEFT_CENTER, &flag_text, egui::FontId::proportional(11.5), kit::warn_text(p));
        }
        if show_badge {
            let col = match e.source {
                Source::User => p.accent,
                Source::System => p.fg2,
                Source::Process => p.fg3,
            };
            let own = badge_width(ui, badge);
            paint_badge(ui, p, egui::pos2(rect.right() - btn_w - 8.0 - own, cy), badge, col);
        }
        let mut b = row_buttons(ui, rect, btn_w);
        if kit::icon_btn(&mut b, p, "copy", t("Sao chép đường dẫn")).clicked() {
            copy(ctx, e.dir.clone(), t("Đã sao chép đường dẫn").to_string());
        }
        b.add_enabled_ui(e.exists, |b| {
            if kit::icon_btn(b, p, "folder", t("Mở trong Explorer")).clicked() {
                open_folder(ctx, &e.dir);
            }
        });
        if resp.clicked() {
            self.open_path = if open { None } else { Some(i) };
        }
        if open {
            egui::Frame::new().fill(p.bg2).corner_radius(6).inner_margin(egui::Margin::symmetric(12, 8)).outer_margin(egui::Margin { left: 8, right: 4, top: 2, bottom: 6 }).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.add(egui::Label::new(RichText::new(&e.dir).monospace().color(p.fg)).wrap());
                if e.raw != e.dir {
                    ui.label(RichText::new(tf(format!("Ghi trong PATH: {}", e.raw))).size(12.0).color(p.fg2));
                }
                ui.label(RichText::new(tf(format!("Nguồn: {}", source_label(e.source)))).size(12.0).color(p.fg2));
                if !e.exists {
                    ui.label(RichText::new(t("Thư mục không tồn tại: Windows bỏ qua mục này.")).size(12.0).color(kit::bad_text(p)));
                }
                if let Some(j) = e.dup_of {
                    ui.label(RichText::new(tf(format!("Trùng với mục #{}: lần xuất hiện này không có tác dụng.", j + 1))).size(12.0).color(kit::warn_text(p)));
                } else if e.exists {
                    ui.label(RichText::new(tf(format!("{} lệnh chạy được (theo PATHEXT).", e.commands))).size(12.0).color(p.fg2));
                }
                if !e.shadowed.is_empty() {
                    ui.add_space(4.0);
                    ui.label(RichText::new(t("Lệnh bị mục phía trước che (Windows chạy bản ở mục kia):")).size(12.0).color(p.fg2));
                    const MAX: usize = 40;
                    for (f, wi) in e.shadowed.iter().take(MAX) {
                        let wdir = snap.path.get(*wi).map(|w| w.dir.as_str()).unwrap_or("");
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(f).monospace().color(p.fg));
                            ui.label(RichText::new(format!("→ #{} {}", wi + 1, wdir)).size(12.0).color(p.fg3));
                        });
                    }
                    if e.shadowed.len() > MAX {
                        ui.label(RichText::new(tf(format!("… và {} lệnh nữa", e.shadowed.len() - MAX))).size(12.0).color(p.fg3));
                    }
                }
            });
        }
    }

    /// The machine PATH (HKLM) as stored, read-only, with the same flags as the user PATH editor.
    fn sys_path_ui(&mut self, ui: &mut egui::Ui, p: &Palette, ctx: &egui::Context, snap: &Snapshot) {
        let missing = snap.sys_flags.iter().filter(|f| f.missing).count();
        let dups = snap.sys_flags.iter().filter(|f| f.dup_of.is_some()).count();
        let w = ui.available_width();
        bar_row(ui, true, |ui| {
            ui.spacing_mut().item_spacing = Vec2::new(8.0, 6.0);
            kit::seg(ui, p, &mut self.path_view, &[(PathView::Active, t("Đang dùng")), (PathView::System, t("Hệ thống (HKLM)"))]);
            let focus = std::mem::take(&mut self.focus_search);
            search_box(ui, p, None, &mut self.path_q, t("Lọc thư mục… (Ctrl+F)"), if w < 560.0 { w } else { 240.0 }, focus);
            kit::seg(ui, p, &mut self.path_problems, &[(false, t("Tất cả")), (true, t("Có vấn đề"))]);
            if kit::btn(ui, p, "copy", t("Sao chép PATH")).on_hover_text(t("Sao chép mỗi mục trên một dòng")).clicked() {
                copy(ctx, snap.sys_path.join("\r\n"), t("Đã sao chép PATH hệ thống").to_string());
            }
        });
        ui.add_space(4.0);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 14.0;
            ui.label(RichText::new(tf(format!("{} mục", snap.sys_path.len()))).size(12.0).color(p.fg2));
            ui.label(RichText::new(tf(format!("{missing} thư mục không tồn tại"))).size(12.0).color(if missing > 0 { kit::bad_text(p) } else { p.fg3 }));
            ui.label(RichText::new(tf(format!("{dups} mục trùng"))).size(12.0).color(if dups > 0 { kit::warn_text(p) } else { p.fg3 }));
        });
        ui.add_space(4.0);
        egui::Frame::new().fill(p.bg2).corner_radius(6).inner_margin(egui::Margin::symmetric(10, 6)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                crate::icons::show(ui, "info", 14.0, p.fg3);
                ui.label(RichText::new(t("Chỉ xem: HKLM\\…\\Session Manager\\Environment\\Path, được tìm trước PATH của người dùng. Sửa bằng hộp thoại Biến môi trường của Windows (cần quyền Administrator).")).size(12.0).color(p.fg2));
            });
        });
        ui.add_space(6.0);
        if snap.sys_path.is_empty() {
            kit::empty_state(ui, p, "folder", RichText::new(t("PATH hệ thống đang trống")).size(15.0).color(p.fg), t("Không đọc được giá trị Path của máy, hoặc nó trống."), |_| {});
            return;
        }
        let q = self.path_q.trim().to_lowercase();
        let rows: Vec<usize> = (0..snap.sys_path.len())
            .filter(|&i| !self.path_problems || snap.sys_flags.get(i).is_some_and(|f| f.missing || f.unresolved || f.dup_of.is_some()))
            .filter(|&i| q.is_empty() || snap.sys_path[i].to_lowercase().contains(&q) || snap.sys_dirs[i].to_lowercase().contains(&q))
            .collect();
        if rows.is_empty() {
            let (title, help) = if q.is_empty() { (t("PATH không có vấn đề"), t("Mọi thư mục đều tồn tại và không trùng.")) } else { (t("Không có thư mục nào khớp"), t("Thử một phần khác của đường dẫn.")) };
            kit::empty_state(ui, p, if q.is_empty() { "ok" } else { "search" }, RichText::new(title).size(15.0).color(p.fg), help, |ui| {
                if !q.is_empty() && kit::btn(ui, p, "close", t("Xoá bộ lọc")).clicked() {
                    self.path_q.clear();
                }
            });
            return;
        }
        egui::ScrollArea::vertical().id_salt("env-sys-path").auto_shrink([false; 2]).show(ui, |ui| {
            for i in rows {
                let f = snap.sys_flags.get(i).cloned().unwrap_or_default();
                let (raw, dir) = (&snap.sys_path[i], &snap.sys_dirs[i]);
                let w = ui.available_width();
                let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, ROW_H), Sense::hover());
                row_bg(ui, p, rect, &resp, false);
                let cy = rect.center().y;
                ui.painter().text(egui::pos2(rect.left() + 30.0, cy), egui::Align2::RIGHT_CENTER, format!("{}", i + 1), egui::FontId::monospace(11.5), p.fg3);
                let (icon, col, tip) = if f.missing {
                    ("alert", kit::bad_text(p), t("Thư mục không tồn tại"))
                } else if f.unresolved {
                    ("alert", kit::warn_text(p), t("Có %TÊN% không biến nào đặt giá trị: chưa biết là thư mục nào"))
                } else if f.dup_of.is_some() {
                    ("copy", kit::warn_text(p), t("Trùng với một mục phía trước"))
                } else {
                    ("check", kit::ok_text(p), t("Không có vấn đề"))
                };
                let ir = egui::Rect::from_center_size(egui::pos2(rect.left() + 46.0, cy), Vec2::splat(14.0));
                crate::icons::paint(ui, ir, icon, 14.0, col);
                ui.interact(ir.expand(4.0), resp.id.with("flag"), Sense::hover()).on_hover_text(tip);
                let btn_w = 56.0;
                let note = f.dup_of.map(|j| tf(format!("trùng #{}", j + 1))).unwrap_or_default();
                let nw = if note.is_empty() { 0.0 } else { ui.fonts_mut(|fo| fo.layout_no_wrap(note.clone(), egui::FontId::proportional(11.5), p.fg3).size().x) + 12.0 };
                let mono = egui::FontId::monospace(12.5);
                let px = rect.left() + 60.0;
                let pw = (rect.right() - btn_w - nw - px - 6.0).max(0.0);
                let tc = if f.missing { kit::bad_text(p) } else if f.dup_of.is_some() { p.fg3 } else { p.fg };
                ui.painter().text(egui::pos2(px, cy), egui::Align2::LEFT_CENTER, elide_font(ui, raw, pw, &mono), mono, tc);
                if nw > 0.0 {
                    ui.painter().text(egui::pos2(px + pw + 6.0, cy), egui::Align2::LEFT_CENTER, &note, egui::FontId::proportional(11.5), kit::warn_text(p));
                }
                let mut b = row_buttons(ui, rect, btn_w);
                if kit::icon_btn(&mut b, p, "copy", t("Sao chép đường dẫn")).clicked() {
                    copy(ctx, dir.clone(), t("Đã sao chép đường dẫn").to_string());
                }
                b.add_enabled_ui(!f.missing && !f.unresolved, |b| {
                    if kit::icon_btn(b, p, "folder", t("Mở trong Explorer")).clicked() {
                        open_folder(ctx, dir);
                    }
                });
                if raw != dir {
                    resp.on_hover_text(format!("= {dir}"));
                }
            }
        });
    }

    // ---------- .env export / import ----------

    fn export_ui(&mut self, ctx: &egui::Context, p: &Palette) {
        let Some(dlg) = self.export_dlg.as_mut() else { return };
        let shown: Vec<&RegVal> = dlg.vars.iter().filter(|v| !MERGED_VARS.contains(&v.name.to_uppercase().as_str())).collect();
        let secret_n = shown.iter().filter(|v| is_secret_var(&v.name, &v.value)).count();
        let pairs: Vec<(&str, &str)> = shown.iter().filter(|v| dlg.secrets || !is_secret_var(&v.name, &v.value)).map(|v| (v.name.as_str(), v.value.as_str())).collect();
        let (text, skipped) = to_dotenv(&pairs);
        let mut close = false;
        let m = egui::Modal::new(egui::Id::NULL.with("env-export")).frame(egui::Frame::new().fill(p.bg).stroke(Stroke::new(1.0, p.border)).corner_radius(10).inner_margin(18)).show(ctx, |ui| {
            ui.set_width(600.0_f32.min(ctx.content_rect().width() - 60.0));
            ui.label(RichText::new(t("Xuất biến của người dùng (.env)")).family(crate::theme::semibold()).size(15.0));
            ui.add_space(4.0);
            ui.label(RichText::new(tf(format!("HKCU\\Environment · {} biến sẽ được xuất · PATH không xuất (dùng thẻ PATH)", pairs.len() - skipped))).size(12.0).color(p.fg2));
            if skipped > 0 {
                ui.label(RichText::new(tf(format!("Bỏ {skipped} biến có tên không ghi được vào .env"))).size(12.0).color(kit::warn_text(p)));
            }
            if secret_n > 0 {
                ui.checkbox(&mut dlg.secrets, tf(format!("Kèm {secret_n} giá trị bí mật (file sẽ chứa chúng ở dạng văn bản thường, không mã hoá)")));
            }
            ui.add_space(6.0);
            egui::Frame::new().fill(p.bg2).corner_radius(6).inner_margin(8).show(ui, |ui| {
                ui.set_width(ui.available_width());
                egui::ScrollArea::vertical().max_height(300.0).show(ui, |ui| {
                    if text.is_empty() {
                        ui.label(RichText::new(t("(không có biến nào)")).color(p.fg3));
                    }
                    for line in text.lines() {
                        let (n, v) = line.split_once('=').unwrap_or((line, ""));
                        let v = if is_secret(n) || has_url_credentials(v) { MASK } else { v };
                        ui.add(egui::Label::new(RichText::new(format!("{n}={v}")).monospace().size(12.0).color(p.fg)).truncate());
                    }
                });
            });
            ui.add_space(12.0);
            ui.horizontal(|ui| {
                let can = !text.is_empty();
                ui.add_enabled_ui(can, |ui| {
                    if ui.add(kit::primary(t("Lưu file…"), p).min_size(Vec2::new(0.0, 30.0))).clicked() {
                        if std::env::var_os("DEVSUITE_NATIVE_SHOT").is_some() {
                            kit::toast(ctx, kit::Kind::Info, t("Không ghi trong chế độ chụp màn hình."));
                        } else if let Some(path) = rfd::FileDialog::new().set_title(t("Lưu file .env")).set_file_name("user.env").add_filter(".env", &["env"]).save_file() {
                            // Atomic: a failed save never leaves a half-written .env over an
                            // existing file.
                            match crate::theme::write_atomic(&path, &text) {
                                Ok(()) => {
                                    kit::toast(ctx, kit::Kind::Ok, tf(format!("Đã lưu {} biến vào {}", pairs.len() - skipped, path.display())));
                                    close = true;
                                }
                                Err(e) => kit::toast(ctx, kit::Kind::Error, tf(format!("Không lưu được: {e}"))),
                            }
                        }
                    }
                    if kit::btn(ui, p, "copy", t("Sao chép")).clicked() {
                        let msg = if dlg.secrets && secret_n > 0 { t("Đã sao chép .env (kèm giá trị bí mật thật)") } else { t("Đã sao chép .env") };
                        copy(ctx, text.clone(), msg.to_string());
                    }
                });
                if kit::btn(ui, p, "", t("Đóng")).clicked() {
                    close = true;
                }
            });
        });
        if close || m.should_close() {
            self.export_dlg = None;
        }
    }

    fn start_import(&mut self, ctx: &egui::Context) {
        let Some(path) = rfd::FileDialog::new().set_title(t("Nhập file .env")).add_filter(".env", &["env", "txt"]).add_filter(t("Tất cả file"), &["*"]).pick_file() else { return };
        let (text, damaged) = match std::fs::metadata(&path) {
            Ok(m) if m.len() > 1 << 20 => {
                kit::toast(ctx, kit::Kind::Error, t("File quá lớn cho một file .env (trên 1 MB)."));
                return;
            }
            _ => match std::fs::read(&path) {
                // A .env saved by Windows PowerShell 5.1 (`>`, Out-File) is UTF-16.
                Ok(b) => decode_text(&b),
                Err(e) => {
                    kit::toast(ctx, kit::Kind::Error, tf(format!("Không đọc được file: {e}")));
                    return;
                }
            },
        };
        let current = match read_user_vars() {
            Ok(v) => v,
            Err(e) => {
                kit::toast(ctx, kit::Kind::Error, tf(format!("Không đọc được biến của người dùng: {e}")));
                return;
            }
        };
        self.import_dlg = Some(ImportDlg::new(path.display().to_string(), &text, damaged, &current));
    }

    /// Opens the form on the value stored now, not on the one the list was read with.
    fn open_var(&mut self, ctx: &egui::Context, name: &str, reveal: bool) {
        match read_user_vars().map(|v| v.into_iter().find(|v| v.name.eq_ignore_ascii_case(name))) {
            Ok(Some(v)) => self.var_dlg = Some(VarDlg { add: false, name: v.name, was: v.value.clone(), value: v.value, reveal, focus: true, err: None }),
            Ok(None) => kit::toast(ctx, kit::Kind::Error, t("Biến không còn trong registry. Đọc lại (F5).")),
            Err(e) => kit::toast(ctx, kit::Kind::Error, tf(format!("Không đọc được biến của người dùng: {e}"))),
        }
    }

    /// Puts one change (None: a delete) before the user, against the registry as it is now.
    fn review_var(&mut self, ctx: &egui::Context, name: &str, value: Option<&str>, add: bool, reveal: bool) {
        let err = match read_user_vars().map(|cur| var_change(&cur, name, value, add)) {
            Ok(Ok(row)) if row.kind == ImportKind::Same => t("Registry đang có đúng giá trị này").to_string(),
            Ok(Ok(row)) => return self.import_dlg = Some(ImportDlg::one(row, reveal)),
            Ok(Err(why)) => t(why).to_string(),
            Err(e) => tf(format!("Không đọc được biến của người dùng: {e}")),
        };
        match self.var_dlg.as_mut() {
            Some(d) => d.err = Some(err),
            None => kit::toast(ctx, kit::Kind::Error, err),
        }
    }

    fn var_ui(&mut self, ctx: &egui::Context, p: &Palette) {
        if self.import_dlg.is_some() {
            return;
        }
        let Some(dlg) = self.var_dlg.as_mut() else { return };
        let mut answer = None;
        let m = egui::Modal::new(egui::Id::NULL.with("env-var")).frame(egui::Frame::new().fill(p.bg).stroke(Stroke::new(1.0, p.border)).corner_radius(10).inner_margin(18)).show(ctx, |ui| {
            ui.set_width(560.0_f32.min(ctx.content_rect().width() - 60.0));
            ui.label(RichText::new(if dlg.add { t("Thêm biến của người dùng") } else { t("Sửa biến của người dùng") }).family(crate::theme::semibold()).size(15.0));
            ui.add_space(8.0);
            if dlg.add {
                ui.label(RichText::new(t("Tên biến")).size(12.0).color(p.fg2));
                let r = ui.add(egui::TextEdit::singleline(&mut dlg.name).align(egui::Align2::LEFT_CENTER).font(egui::TextStyle::Monospace).desired_width(f32::INFINITY).min_size(Vec2::new(0.0, 30.0)));
                if std::mem::take(&mut dlg.focus) {
                    r.request_focus();
                }
            } else {
                ui.add(egui::Label::new(RichText::new(&dlg.name).monospace().strong().color(p.fg)).wrap());
            }
            // The stored value may carry a password that the typed one no longer has.
            let secret = is_secret_var(&dlg.name, &dlg.value) || is_secret_var(&dlg.name, &dlg.was);
            ui.horizontal(|ui| {
                ui.set_min_height(30.0);
                ui.label(RichText::new(t("Giá trị")).size(12.0).color(p.fg2));
                if secret && kit::icon_btn_on(ui, p, if dlg.reveal { "eye-off" } else { "eye" }, if dlg.reveal { t("Ẩn giá trị") } else { t("Hiện giá trị") }, dlg.reveal).clicked() {
                    dlg.reveal = !dlg.reveal;
                }
            });
            // Only a value that already has several lines keeps them: a pasted line end would
            // otherwise go into the variable unseen.
            let lines = dlg.was.contains(['\n', '\r']);
            egui::ScrollArea::vertical().max_height(180.0).show(ui, |ui| {
                let mut te = egui::TextEdit::multiline(&mut dlg.value).font(egui::TextStyle::Monospace).desired_width(f32::INFINITY).desired_rows(3).password(secret && !dlg.reveal);
                if !lines {
                    te = te.return_key(None);
                }
                let r = ui.add(te);
                if std::mem::take(&mut dlg.focus) {
                    r.request_focus();
                }
            });
            if !lines && dlg.value.contains(['\n', '\r']) {
                dlg.value.retain(|c| !matches!(c, '\n' | '\r'));
            }
            if let Some(e) = &dlg.err {
                ui.add_space(4.0);
                ui.add(egui::Label::new(RichText::new(e).size(12.0).color(kit::bad_text(p))).wrap());
            }
            ui.add_space(12.0);
            ui.horizontal(|ui| {
                let ready = !dlg.name.trim().is_empty() && dlg.value != dlg.was;
                if ui.add_enabled(ready, kit::primary(t("Xem lại…"), p)).on_disabled_hover_text(if dlg.add { t("Nhập tên và giá trị trước") } else { t("Giá trị chưa đổi") }).clicked() {
                    answer = Some(true);
                }
                if kit::btn(ui, p, "", t("Huỷ")).clicked() {
                    answer = Some(false);
                }
            });
        });
        // A click beside the form does not throw away what was typed.
        if m.should_close() && !(dlg.value != dlg.was && m.backdrop_response.clicked()) {
            answer = answer.or(Some(false));
        }
        match answer {
            Some(true) => {
                dlg.err = None;
                let (name, value, add, reveal) = (dlg.name.clone(), dlg.value.clone(), dlg.add, dlg.reveal);
                self.review_var(ctx, &name, Some(&value), add, reveal);
            }
            Some(false) => self.var_dlg = None,
            None => {}
        }
    }

    /// The review of an import: every row with its change; only the ticked ones are written, and
    /// only after "Ghi vào registry".
    fn import_ui(&mut self, ctx: &egui::Context, p: &Palette) {
        let Some(dlg) = self.import_dlg.as_mut() else { return };
        let mut answer = None;
        let m = egui::Modal::new(egui::Id::NULL.with("env-import")).frame(egui::Frame::new().fill(p.bg).stroke(Stroke::new(1.0, p.border)).corner_radius(10).inner_margin(18)).show(ctx, |ui| {
            ui.set_width(680.0_f32.min(ctx.content_rect().width() - 60.0));
            let delete = dlg.rows.iter().any(|r| matches!(r.kind, ImportKind::Delete(_)));
            ui.label(RichText::new(if delete { t("Xoá biến của người dùng?") } else if dlg.one { t("Ghi thay đổi này?") } else { t("Nhập biến của người dùng từ .env?") }).family(crate::theme::semibold()).size(15.0));
            ui.add(egui::Label::new(RichText::new(&dlg.file).monospace().size(11.5).color(p.fg3)).truncate());
            let n = |k: fn(&ImportKind) -> bool| dlg.rows.iter().filter(|r| k(&r.kind)).count();
            let (new, chg, same, skip) = (n(|k| *k == ImportKind::New), n(|k| matches!(k, ImportKind::Change(_))), n(|k| *k == ImportKind::Same), n(|k| matches!(k, ImportKind::Skip(_))));
            ui.horizontal_wrapped(|ui| {
                if !dlg.one {
                    ui.label(RichText::new(tf(format!("thêm {new}, đổi {chg}, giống {same}, bỏ qua {skip}"))).size(12.0).color(p.fg2));
                }
                let has_secret = dlg.rows.iter().any(|r| is_secret_var(&r.name, &r.value) || matches!(&r.kind, ImportKind::Change(old) | ImportKind::Delete(old) if is_secret_var(&r.name, old)));
                if has_secret {
                    let (icon, tip) = if dlg.reveal { ("eye-off", t("Ẩn giá trị bí mật")) } else { ("eye", t("Hiện giá trị bí mật")) };
                    if kit::icon_btn_on(ui, p, icon, tip, dlg.reveal).clicked() {
                        dlg.reveal = !dlg.reveal;
                    }
                }
            });
            if !dlg.bad.is_empty() {
                let mut lines = dlg.bad.iter().take(8).map(|(l, _)| l.to_string()).collect::<Vec<_>>().join(", ");
                if dlg.bad.len() > 8 {
                    lines.push_str(", …");
                }
                ui.label(RichText::new(tf(format!("Dòng không đọc được: {lines}"))).size(12.0).color(kit::warn_text(p)));
            }
            if dlg.doubtful > 0 {
                ui.label(RichText::new(tf(format!("Có dấu nháy mở mà không đóng: {} biến đọc được sau đó chưa được chọn, vì có thể là một phần của giá trị trong nháy.", dlg.doubtful))).size(12.0).color(kit::warn_text(p)));
            }
            let risky = dlg.rows.iter().filter(|r| r.kind.writes() && risky_var(&r.name)).count();
            if risky > 0 {
                ui.horizontal_wrapped(|ui| {
                    crate::icons::show(ui, "alert", 14.0, kit::warn_text(p));
                    let text = if dlg.one { t("Biến này đổi cách chương trình khác chạy: xem kỹ trước khi ghi.").to_string() } else { tf(format!("Chưa chọn {risky} biến có thể đổi cách chương trình khác chạy (vd. NODE_OPTIONS, PATHEXT). Chỉ chọn nếu bạn tin file này.")) };
                    ui.label(RichText::new(text).size(12.0).color(kit::warn_text(p)));
                });
            }
            ui.add_space(6.0);
            egui::Frame::new().fill(p.bg2).corner_radius(6).inner_margin(8).show(ui, |ui| {
                ui.set_width(ui.available_width());
                egui::ScrollArea::vertical().max_height(320.0).show(ui, |ui| {
                    if dlg.rows.is_empty() {
                        ui.label(RichText::new(t("File không có biến nào.")).color(p.fg3));
                    }
                    // One name column, so the values line up.
                    let mono = egui::TextStyle::Monospace.resolve(ui.style());
                    let widest = dlg.rows.iter().map(|r| ui.fonts_mut(|f| f.layout_no_wrap(r.name.clone(), mono.clone(), p.fg).size().x)).fold(0.0f32, f32::max);
                    let name_w = (widest + 21.0).min(ui.available_width() * 0.4);
                    for (i, r) in dlg.rows.iter().enumerate() {
                        let reveal = dlg.reveal;
                        ui.horizontal(|ui| {
                            ui.set_min_height(26.0);
                            let writable = r.kind.writes();
                            if !dlg.one {
                                ui.add_enabled_ui(writable, |ui| ui.checkbox(&mut dlg.pick[i], ""));
                            }
                            let (mark, col) = match &r.kind {
                                ImportKind::New => ("+", kit::ok_text(p)),
                                ImportKind::Change(_) => ("~", kit::warn_text(p)),
                                ImportKind::Delete(_) => ("−", kit::bad_text(p)),
                                ImportKind::Same => ("=", p.fg3),
                                ImportKind::Skip(_) => ("×", p.fg3),
                            };
                            ui.label(RichText::new(mark).monospace().strong().color(col));
                            ui.allocate_ui_with_layout(Vec2::new(name_w, 24.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
                                ui.set_min_width(name_w);
                                let risky = writable && !dlg.one && risky_var(&r.name);
                                let room = name_w - if risky { 21.0 } else { 0.0 };
                                ui.scope(|ui| {
                                    ui.set_max_width(room);
                                    ui.add(egui::Label::new(RichText::new(&r.name).monospace().color(if writable { p.fg } else { p.fg3 })).truncate());
                                });
                                if risky {
                                    crate::icons::show(ui, "alert", 13.0, kit::warn_text(p)).on_hover_text(t("Biến này đổi cách chương trình khác chạy (có thể chạy mã lạ). Chỉ chọn nếu bạn tin file này."));
                                }
                            });
                            let newv = shown_value(&r.name, &r.value, reveal);
                            let text = match &r.kind {
                                ImportKind::Change(old) => format!("{}  →  {}", shown_value(&r.name, old, reveal), newv),
                                ImportKind::Delete(old) => shown_value(&r.name, old, reveal).to_string(),
                                ImportKind::Skip(why) => format!("{newv}  ({})", t(*why)),
                                _ => newv.to_string(),
                            };
                            // One change has room to be read whole.
                            let text = egui::Label::new(RichText::new(text).monospace().size(12.0).color(p.fg2));
                            ui.add(if dlg.one { text.wrap() } else { text.truncate() });
                        });
                    }
                });
            });
            ui.add_space(8.0);
            ui.label(RichText::new(if dlg.one { t("Giá trị cũ được lưu ra một file sao lưu .env trước khi ghi (giữ 20 bản mới nhất). Chương trình đang chạy (cả DevSuite) giữ giá trị cũ cho tới khi mở lại.") } else { t("Không biến nào bị xoá: chỉ thêm hoặc đổi các dòng được chọn. Giá trị cũ của các dòng đó được lưu ra một file sao lưu .env trước khi ghi (giữ 5 bản mới nhất). Chương trình đang chạy (cả DevSuite) giữ giá trị cũ cho tới khi mở lại.") }).size(12.0).color(p.fg2));
            if let Some(e) = &dlg.err {
                ui.add_space(4.0);
                ui.label(RichText::new(e).color(kit::bad_text(p)));
            }
            ui.add_space(12.0);
            let count = dlg.pick.iter().zip(&dlg.rows).filter(|(on, r)| **on && r.kind.writes()).count();
            ui.horizontal(|ui| {
                ui.add_enabled_ui(count > 0, |ui| {
                    if delete {
                        if kit::danger_btn(ui, p, "trash", t("Xoá biến này")).clicked() {
                            answer = Some(true);
                        }
                    } else if ui.add(kit::primary(tf(format!("Ghi {count} biến vào registry")), p).min_size(Vec2::new(0.0, 30.0))).clicked() {
                        answer = Some(true);
                    }
                });
                if kit::btn(ui, p, "", t("Huỷ")).clicked() {
                    answer = Some(false);
                }
            });
        });
        if m.should_close() && answer.is_none() {
            answer = Some(false);
        }
        match answer {
            Some(true) => {
                let rows: Vec<ImportRow> = dlg.rows.iter().zip(&dlg.pick).filter(|(_, on)| **on).map(|(r, _)| r.clone()).collect();
                match apply_import(&rows, dlg.one) {
                    Ok(backup) if rows.iter().any(|r| matches!(r.kind, ImportKind::Delete(_))) => {
                        kit::toast(ctx, kit::Kind::Ok, tf(format!("Đã xoá biến {}. Bản sao lưu: {}", dlg.rows[0].name, backup.display())));
                        dlg.done = true;
                    }
                    Ok(backup) => {
                        kit::toast(ctx, kit::Kind::Ok, tf(format!("Đã ghi {} biến. Bản sao lưu: {}. Mở lại terminal / DevSuite để dùng giá trị mới.", rows.len(), backup.display())));
                        dlg.done = true;
                    }
                    // Some rows went in before the failure: the review no longer matches the
                    // registry, so close it, say what happened and read everything again.
                    Err((e, written)) if written > 0 => {
                        kit::toast(ctx, kit::Kind::Error, tf(format!("Đã ghi {written} / {} biến rồi gặp lỗi: {e}", rows.len())));
                        dlg.done = true;
                    }
                    Err((e, _)) => dlg.err = Some(e),
                }
            }
            Some(false) => self.import_dlg = None,
            None => {}
        }
        if self.import_dlg.as_ref().is_some_and(|d| d.done) {
            self.import_dlg = None;
            self.var_dlg = None;
            self.reload(ctx);
        }
    }

    // ---------- user PATH editor ----------

    fn open_editor(&mut self, ctx: &egui::Context, snap: &Snapshot) {
        match read_user_path() {
            Ok((orig, orig_expand)) => {
                let entries = split_path(&orig);
                // The stored machine PATH, not the running one: an entry added after DevSuite
                // started counts too.
                let system = snap.sys_dirs.clone();
                // Read now, as PATH is: an installer may have added a variable and its entry since
                // DevSuite started.
                let (user_vars, sys_vars, _) = read_registry();
                let mut ed = PathEditor { orig, orig_expand, orig_entries: entries.clone(), entries, undo: Vec::new(), flags: Vec::new(), system, user_vars, sys_vars, exists: HashMap::new(), asking: HashSet::new(), exists_ch: mpsc::channel(), add: String::new(), sel: None, review: false, err: None, leave_at: None };
                ed.refresh(ctx);
                self.editor = Some(ed);
            }
            Err(e) => kit::toast(ctx, kit::Kind::Error, tf(format!("Không đọc được PATH của người dùng: {e}"))),
        }
    }

    fn editor_ui(&mut self, ui: &mut egui::Ui, p: &Palette, ctx: &egui::Context, snap: &Snapshot) {
        let Some(ed) = self.editor.as_mut() else { return };
        ed.poll_folders();
        let mut close = false;
        let mut edited = false;
        let before = ed.entries.clone();
        // The selection moved without a click: bring its row into view.
        let mut follow = false;
        let now = ctx.input(|i| i.time);
        if ed.leave_at.is_some_and(|t| now >= t) || !ed.changed() {
            ed.leave_at = None;
        }
        egui::Frame::new().fill(kit::accent_bg(p)).stroke(Stroke::new(1.0, p.accent.gamma_multiply(0.5))).corner_radius(6).inner_margin(egui::Margin::symmetric(10, 6)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                crate::icons::show(ui, "edit", 14.0, p.accent);
                ui.label(RichText::new(t("Bản nháp PATH của người dùng (HKCU\\Environment). Chưa có gì được ghi: bấm \"Xem thay đổi…\" để xem và xác nhận.")).size(12.0).color(p.fg));
            });
        });
        ui.add_space(6.0);
        let dups = ed.flags.iter().filter(|f| f.dup_of.is_some()).count();
        let missing = ed.flags.iter().filter(|f| f.missing).count();
        let in_sys = ed.flags.iter().filter(|f| f.in_system && f.dup_of.is_none()).count();
        bar_row(ui, true, |ui| {
            ui.spacing_mut().item_spacing = Vec2::new(6.0, 6.0);
            // Everything on one line when it fits, else the folder field takes the first line.
            let (l_dup, l_miss) = (tf(format!("Bỏ mục trùng ({dups})")), tf(format!("Bỏ thư mục không tồn tại ({missing})")));
            let sure = ed.leave_at.is_some();
            let close_label = if sure { t("Bỏ bản nháp?") } else { t("Đóng trình sửa") };
            let need = btn_w(ui, t("Xem thay đổi…")) + btn_w(ui, close_label) + 12.0;
            let adding = 30.0 + btn_w(ui, t("Thêm thư mục")) + 2.0 * 6.0 + 1.0;
            let rest = 13.0 + btn_w(ui, &l_dup) + btn_w(ui, &l_miss) + btn_w(ui, t("Hoàn tác hết")) + need + 5.0 * 6.0;
            let one_line = ui.available_width() - adding - rest;
            let w = if one_line >= 180.0 { one_line.min(360.0) } else { (ui.available_width() - adding).max(140.0) };
            let r = ui.add(egui::TextEdit::singleline(&mut ed.add).align(egui::Align2::LEFT_CENTER).hint_text(t("Thêm thư mục, vd: C:\\tools\\bin")).font(egui::FontId::monospace(12.5)).desired_width(w).min_size(Vec2::new(0.0, 30.0)));
            let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            if kit::btn(ui, p, "folder", "").on_hover_text(t("Chọn thư mục…")).clicked() {
                if let Some(d) = rfd::FileDialog::new().set_title(t("Thêm thư mục vào PATH")).pick_folder() {
                    ed.add = d.display().to_string();
                }
            }
            let new = clean_entry(&ed.add);
            if (kit::btn(ui, p, "plus", t("Thêm thư mục")).clicked() || enter) && !new.is_empty() {
                let key = norm_dir(&ed.expand(&new));
                if let Some(i) = ed.entries.iter().position(|e| norm_dir(&ed.expand(e)) == key) {
                    kit::toast(ctx, kit::Kind::Info, tf(format!("Thư mục này đã có ở mục #{}", i + 1)));
                    ed.sel = Some(i);
                    follow = true;
                } else {
                    // After the selected entry, else at the end.
                    let at = ed.sel.map_or(ed.entries.len(), |i| i + 1);
                    if !Path::new(&ed.expand(&new)).is_absolute() {
                        kit::toast(ctx, kit::Kind::Info, t("Đường dẫn tương đối: mỗi chương trình sẽ tìm nó theo thư mục làm việc của mình. Nên dùng đường dẫn đầy đủ, vd: C:\\tools\\bin."));
                    }
                    ed.entries.insert(at, new);
                    ed.sel = Some(at);
                    follow = true;
                    ed.add.clear();
                    edited = true;
                }
            }
            if one_line >= 180.0 {
                kit::tb_sep(ui, p);
            }
            if btn_on(ui, p, dups > 0, "copy", &l_dup).on_hover_text(t("Giữ lần xuất hiện đầu tiên của mỗi thư mục")).clicked() {
                let kept = drop_duplicates(&ed.entries, |s| ed.expand(s));
                ed.replace_entries(kept);
                edited = true;
            }
            if btn_on(ui, p, missing > 0, "alert", &l_miss).clicked() {
                let keep: Vec<String> = ed.entries.iter().zip(&ed.flags).filter(|(_, f)| !f.missing).map(|(e, _)| e.clone()).collect();
                ed.replace_entries(keep);
                edited = true;
            }
            if btn_on(ui, p, ed.changed(), "history", t("Hoàn tác hết")).on_hover_text(t("Trả lại PATH như lúc mở trình sửa. Ctrl+Z chỉ hoàn tác thay đổi gần nhất.")).on_disabled_hover_text(t("Chưa có thay đổi nào")).clicked() {
                ed.replace_entries(ed.orig_entries.clone());
                edited = true;
            }
            trailing(ui, need, |ui| {
                let can = ed.changed();
                ui.add_enabled_ui(can, |ui| {
                    if ui.add(kit::primary(t("Xem thay đổi…"), p).min_size(Vec2::new(0.0, 30.0))).on_hover_text(t("Xem khác biệt trước khi ghi")).on_disabled_hover_text(t("Chưa có thay đổi nào")).clicked() {
                        ed.review = true;
                        ed.err = None;
                    }
                });
                // A changed draft is thrown away only on a second press.
                let r = if sure { kit::danger_btn(ui, p, "close", close_label) } else { kit::btn(ui, p, "close", close_label) };
                if r.on_hover_text(if sure { t("Bấm lần nữa để bỏ các thay đổi chưa ghi") } else { t("Bỏ bản nháp, không ghi gì") }).clicked() {
                    if sure || !can {
                        close = true;
                    } else {
                        ed.leave_at = Some(now + LEAVE_SECS);
                        ctx.request_repaint_after(Duration::from_secs_f64(LEAVE_SECS + 0.05));
                    }
                }
            });
        });
        ui.add_space(4.0);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 14.0;
            ui.label(RichText::new(tf(format!("{} mục", ed.entries.len()))).size(12.0).color(p.fg2));
            ui.label(RichText::new(tf(format!("{missing} thư mục không tồn tại"))).size(12.0).color(if missing > 0 { kit::bad_text(p) } else { p.fg3 }));
            ui.label(RichText::new(tf(format!("{dups} mục trùng"))).size(12.0).color(if dups > 0 { kit::warn_text(p) } else { p.fg3 }));
            ui.label(RichText::new(tf(format!("{in_sys} mục đã có trong PATH hệ thống"))).size(12.0).color(if in_sys > 0 { kit::warn_text(p) } else { p.fg3 }));
            crate::icons::show(ui, "keyboard", 14.0, p.fg3).on_hover_text(t("Phím tắt khi đã chọn một dòng:\nAlt+↑ / Alt+↓  chuyển lên / xuống\nDelete  bỏ mục\n↑ / ↓  chọn dòng trên / dưới\nCtrl+Z  hoàn tác thay đổi gần nhất"));
        });
        ui.add_space(6.0);

        // Keyboard on the selected entry (not while typing).
        let typing = ctx.memory(|m| m.focused().is_some());
        if let (Some(i), false, false) = (ed.sel, typing, ed.review) {
            let (alt_up, alt_down, up, down, del) = ui.input(|inp| {
                let alt = inp.modifiers.alt;
                (alt && inp.key_pressed(egui::Key::ArrowUp), alt && inp.key_pressed(egui::Key::ArrowDown), !alt && inp.key_pressed(egui::Key::ArrowUp), !alt && inp.key_pressed(egui::Key::ArrowDown), inp.key_pressed(egui::Key::Delete))
            });
            if alt_up && i > 0 {
                ed.entries.swap(i, i - 1);
                ed.sel = Some(i - 1);
                edited = true;
            } else if alt_down && i + 1 < ed.entries.len() {
                ed.entries.swap(i, i + 1);
                ed.sel = Some(i + 1);
                edited = true;
            } else if up {
                ed.sel = Some(i.saturating_sub(1));
            } else if down {
                ed.sel = Some((i + 1).min(ed.entries.len().saturating_sub(1)));
            } else if del && i < ed.entries.len() {
                ed.entries.remove(i);
                edited = true;
            }
            follow |= alt_up || alt_down || up || down;
        }

        if ed.entries.is_empty() {
            kit::empty_state(ui, p, "folder", RichText::new(t("PATH của người dùng đang trống")).size(15.0).color(p.fg), t("Thêm một thư mục ở trên, hoặc Hoàn tác hết."), |_| {});
        }
        let mut act: Option<(usize, i32)> = None; // (index, -1 up / +1 down / 0 remove)
        egui::ScrollArea::vertical().id_salt("env-path-editor").auto_shrink([false; 2]).show(ui, |ui| {
            for i in 0..ed.entries.len() {
                let f = ed.flags.get(i).cloned().unwrap_or_default();
                let w = ui.available_width();
                let open = ed.sel == Some(i);
                let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, ROW_H), Sense::click());
                if open && follow {
                    ui.scroll_to_rect(rect, None);
                }
                row_bg(ui, p, rect, &resp, open);
                let cy = rect.center().y;
                ui.painter().text(egui::pos2(rect.left() + 30.0, cy), egui::Align2::RIGHT_CENTER, format!("{}", i + 1), egui::FontId::monospace(11.5), p.fg3);
                let (icon, col, tip) = if f.missing {
                    ("alert", kit::bad_text(p), t("Thư mục không tồn tại"))
                } else if f.unresolved {
                    ("alert", kit::warn_text(p), t("Có %TÊN% không biến nào đặt giá trị: chưa biết là thư mục nào"))
                } else if f.dup_of.is_some() {
                    ("copy", kit::warn_text(p), t("Trùng với một mục phía trước"))
                } else if f.in_system {
                    ("info", kit::warn_text(p), t("Đã có trong PATH hệ thống (được tìm trước): mục này không có tác dụng"))
                } else if f.unknown {
                    ("clock", p.fg3, t("Đang kiểm tra thư mục có tồn tại không…"))
                } else {
                    ("check", kit::ok_text(p), t("Không có vấn đề"))
                };
                let ir = egui::Rect::from_center_size(egui::pos2(rect.left() + 46.0, cy), Vec2::splat(14.0));
                crate::icons::paint(ui, ir, icon, 14.0, col);
                ui.interact(ir.expand(4.0), resp.id.with("flag"), Sense::hover()).on_hover_text(tip);
                let btn_w = 92.0;
                let mut note = String::new();
                if let Some(j) = f.dup_of {
                    note = tf(format!("trùng #{}", j + 1));
                }
                let mono = egui::FontId::monospace(12.5);
                let nw = if note.is_empty() { 0.0 } else { ui.fonts_mut(|fo| fo.layout_no_wrap(note.clone(), egui::FontId::proportional(11.5), p.fg3).size().x) + 12.0 };
                let px = rect.left() + 60.0;
                let pw = (rect.right() - btn_w - nw - px - 6.0).max(0.0);
                let tc = if f.missing { kit::bad_text(p) } else if f.dup_of.is_some() { p.fg3 } else { p.fg };
                ui.painter().text(egui::pos2(px, cy), egui::Align2::LEFT_CENTER, elide_font(ui, &ed.entries[i], pw, &mono), mono, tc);
                if nw > 0.0 {
                    ui.painter().text(egui::pos2(px + pw + 6.0, cy), egui::Align2::LEFT_CENTER, &note, egui::FontId::proportional(11.5), kit::warn_text(p));
                }
                let mut b = row_buttons(ui, rect, btn_w);
                if kit::icon_btn(&mut b, p, "trash", t("Bỏ mục (Delete)")).clicked() {
                    act = Some((i, 0));
                }
                b.add_enabled_ui(i + 1 < ed.entries.len(), |b| {
                    if kit::icon_btn(b, p, "arrow-down", t("Xuống (Alt+↓)")).clicked() {
                        act = Some((i, 1));
                    }
                });
                b.add_enabled_ui(i > 0, |b| {
                    if kit::icon_btn(b, p, "arrow-up", t("Lên (Alt+↑): được tìm trước")).clicked() {
                        act = Some((i, -1));
                    }
                });
                if resp.clicked() {
                    ed.sel = Some(i);
                    ctx.memory_mut(|m| m.surrender_focus(m.focused().unwrap_or(egui::Id::NULL)));
                }
                let raw_expanded = ed.expand(&ed.entries[i]);
                if raw_expanded != ed.entries[i] {
                    resp.on_hover_text(format!("= {raw_expanded}"));
                }
            }
        });
        match act {
            Some((i, 0)) => {
                ed.entries.remove(i);
                // The selection stays on the folder it was on.
                ed.sel = ed.sel.map(|k| if k > i { k - 1 } else { k });
                edited = true;
            }
            Some((i, d)) => {
                let j = (i as i32 + d) as usize;
                ed.entries.swap(i, j);
                ed.sel = Some(j);
                edited = true;
            }
            None => {}
        }
        if edited && ed.entries != before {
            ed.undo.push(before);
        }
        // Not while a text field has the focus: there Ctrl+Z undoes the typing.
        if !typing && !ed.review && ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::Z)) {
            if let Some(old) = ed.undo.pop() {
                ed.replace_entries(old);
                edited = true;
            }
        }
        if edited {
            ed.refresh(ctx);
            ed.leave_at = None;
        }
        if ed.review {
            Self::review_ui(ed, ctx, p);
        }
        let written = ed.review && ed.err.as_deref() == Some("");
        let _ = snap;
        if written {
            // Read everything again: the registry now holds the new PATH.
            self.reload(ctx);
            close = true;
        }
        if close {
            self.editor = None;
        }
    }

    /// The confirmation dialog: the diff, then the write on "Ghi".
    fn review_ui(ed: &mut PathEditor, ctx: &egui::Context, p: &Palette) {
        let diff = path_diff(&ed.orig_entries, &ed.entries);
        let value = ed.value();
        let expand = ed.orig_expand || value.contains('%');
        let mut answer = None;
        let m = egui::Modal::new(egui::Id::NULL.with("env-path-review")).frame(egui::Frame::new().fill(p.bg).stroke(Stroke::new(1.0, p.border)).corner_radius(10).inner_margin(18)).show(ctx, |ui| {
            ui.set_width(620.0_f32.min(ctx.content_rect().width() - 60.0));
            ui.label(RichText::new(t("Ghi PATH của người dùng?")).family(crate::theme::semibold()).size(15.0));
            ui.add_space(4.0);
            let (add, rem, mov) = (diff.iter().filter(|d| d.0 == DiffKind::Added).count(), diff.iter().filter(|d| d.0 == DiffKind::Removed).count(), diff.iter().filter(|d| d.0 == DiffKind::Moved).count());
            ui.label(RichText::new(tf(format!("HKCU\\Environment\\Path · thêm {add}, bỏ {rem}, đổi chỗ {mov} · {} ký tự", value.chars().count()))).size(12.0).color(p.fg2));
            ui.add_space(8.0);
            egui::Frame::new().fill(p.bg2).corner_radius(6).inner_margin(8).show(ui, |ui| {
                ui.set_width(ui.available_width());
                egui::ScrollArea::vertical().max_height(320.0).show(ui, |ui| {
                    for (k, s) in &diff {
                        let (mark, col) = match k {
                            DiffKind::Same => ("  ", p.fg2),
                            DiffKind::Added => ("+ ", kit::ok_text(p)),
                            DiffKind::Removed => ("− ", kit::bad_text(p)),
                            DiffKind::Moved => ("↕ ", kit::warn_text(p)),
                        };
                        let mut text = RichText::new(s).monospace().size(12.0).color(col);
                        if *k == DiffKind::Removed {
                            text = text.strikethrough();
                        }
                        // The mark in a column of its own: a long folder wraps beside it.
                        ui.horizontal_top(|ui| {
                            ui.spacing_mut().item_spacing.x = 0.0;
                            ui.label(RichText::new(mark).monospace().size(12.0).color(col));
                            ui.add(egui::Label::new(text).wrap());
                        });
                    }
                });
            });
            ui.add_space(8.0);
            if ed.entries.is_empty() {
                ui.label(RichText::new(t("PATH của người dùng sẽ trống: các lệnh cài cho riêng bạn (npm, pip, cargo…) sẽ không chạy được theo tên.")).size(12.0).color(kit::bad_text(p)));
            }
            if value.chars().count() > 2047 {
                ui.label(RichText::new(t("PATH dài hơn 2047 ký tự: một số chương trình cũ có thể cắt bớt.")).size(12.0).color(kit::warn_text(p)));
            }
            ui.label(RichText::new(t("Giá trị cũ được lưu vào một file sao lưu trước khi ghi. Chương trình đang chạy (cả DevSuite) giữ PATH cũ cho tới khi mở lại.")).size(12.0).color(p.fg2));
            if let Some(e) = ed.err.as_deref().filter(|e| !e.is_empty()) {
                ui.add_space(4.0);
                ui.label(RichText::new(e).color(kit::bad_text(p)));
            }
            ui.add_space(12.0);
            ui.horizontal(|ui| {
                if ui.add(kit::primary(t("Ghi vào registry"), p).min_size(Vec2::new(0.0, 30.0))).clicked() {
                    answer = Some(true);
                }
                if kit::btn(ui, p, "", t("Quay lại sửa")).clicked() {
                    answer = Some(false);
                }
            });
        });
        if m.should_close() && answer.is_none() {
            answer = Some(false);
        }
        match answer {
            Some(true) => match apply_user_path(&ed.orig, &value, expand) {
                Ok(backup) => {
                    kit::toast(ctx, kit::Kind::Ok, tf(format!("Đã ghi PATH của người dùng. Bản cũ: {}. Mở lại terminal / DevSuite để dùng PATH mới.", backup.display())));
                    // Empty error: written (the caller closes the editor).
                    ed.err = Some(String::new());
                }
                Err(e) => ed.err = Some(e),
            },
            Some(false) => {
                ed.review = false;
                ed.err = None;
            }
            None => {}
        }
    }

    // ---------- which ----------

    fn which_ui(&mut self, ui: &mut egui::Ui, p: &Palette, ctx: &egui::Context, snap: &Snapshot) {
        let w = ui.available_width();
        bar_row(ui, true, |ui| {
            ui.spacing_mut().item_spacing = Vec2::new(8.0, 6.0);
            let focus = std::mem::take(&mut self.which_focus) | std::mem::take(&mut self.focus_search);
            search_box(ui, p, None, &mut self.which_q, t("Tên lệnh, ví dụ git"), if w < 520.0 { w } else { (w - 300.0).clamp(220.0, 420.0) }, focus);
            for c in ["git", "node", "python", "cargo", "npm"] {
                if kit::btn(ui, p, "", c).clicked() {
                    self.which_q = c.to_string();
                }
            }
        });
        self.start_which(ctx);
        ui.add_space(6.0);
        ui.label(RichText::new(tf(format!("PATHEXT: {}", snap.pathext.iter().map(|e| e.to_uppercase()).collect::<Vec<_>>().join(" ")))).size(12.0).color(p.fg3));
        ui.add_space(6.0);
        if self.which_for.is_empty() && !self.which_q.trim().is_empty() {
            // A reload is under way (start_which waits for it).
            ui.horizontal(|ui| {
                ui.add(egui::Spinner::new().size(14.0).color(p.accent));
                ui.label(RichText::new(t("Đang tìm…")).color(p.fg2));
            });
            return;
        }
        if self.which_for.is_empty() {
            kit::empty_state(ui, p, "search", RichText::new(t("Tìm một lệnh trong PATH")).size(15.0).color(p.fg), t("Gõ tên lệnh để xem mọi tệp khớp theo thứ tự PATH và PATHEXT."), |_| {});
            return;
        }
        let Some((q, hits)) = self.which_res.as_ref().filter(|r| r.0 == self.which_for) else {
            ui.horizontal(|ui| {
                ui.add(egui::Spinner::new().size(14.0).color(p.accent));
                ui.label(RichText::new(t("Đang tìm…")).color(p.fg2));
            });
            return;
        };
        if hits.is_empty() {
            kit::empty_state(ui, p, "search", RichText::new(tf(format!("Không tìm thấy \"{q}\" trong PATH"))).size(15.0).color(p.fg), t("Lệnh chưa được cài, hoặc thư mục của nó chưa có trong PATH."), |_| {});
            return;
        }
        let winner = hits.iter().position(|h| h.runnable);
        let count = hits.len();
        ui.label(RichText::new(tf(format!("{count} kết quả cho \"{q}\""))).size(12.0).color(p.fg2));
        ui.add_space(4.0);
        let hits = hits.clone();
        // One width for the badge column, so the paths line up whatever the language.
        let label_of = |k: usize, h: &Hit| if Some(k) == winner { t("Được dùng") } else if !h.runnable { t("Không chạy trực tiếp") } else { t("Bị che") };
        let badge_w = hits.iter().enumerate().map(|(k, h)| badge_width(ui, label_of(k, h))).fold(0.0f32, f32::max);
        let mut jump: Option<usize> = None;
        egui::ScrollArea::vertical().id_salt("env-which").auto_shrink([false; 2]).show(ui, |ui| {
            for (k, h) in hits.iter().enumerate() {
                let w = ui.available_width();
                let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, ROW_H), Sense::hover());
                row_bg(ui, p, rect, &resp, false);
                let cy = rect.center().y;
                let col = if Some(k) == winner {
                    kit::ok_text(p)
                } else if !h.runnable {
                    kit::warn_text(p)
                } else {
                    p.fg3
                };
                let lw = paint_badge(ui, p, egui::pos2(rect.left() + 6.0, cy), label_of(k, h), col);
                let bx = rect.left() + 6.0 + if w > 460.0 { badge_w } else { lw } + 8.0;
                let idx = h.dir_index.map(|i| format!("#{}", i + 1)).unwrap_or_default();
                let mono = egui::FontId::monospace(12.5);
                let btn_w = 56.0;
                let iw = if idx.is_empty() { 0.0 } else { 36.0 };
                let shown = elide_font(ui, &h.path.display().to_string(), (rect.right() - btn_w - iw - bx).max(0.0), &mono);
                ui.painter().text(egui::pos2(bx, cy), egui::Align2::LEFT_CENTER, shown, mono, if Some(k) == winner { p.fg } else { p.fg2 });
                if let (false, Some(di)) = (idx.is_empty(), h.dir_index) {
                    let ir = egui::Rect::from_min_max(egui::pos2(rect.right() - btn_w - iw, rect.top()), egui::pos2(rect.right() - btn_w, rect.bottom()));
                    let r = ui.interact(ir, resp.id.with("dir"), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(tf(format!("Mục #{} của PATH: bấm để xem trong thẻ PATH", di + 1)));
                    let c = if r.hovered() { p.accent } else { p.fg3 };
                    ui.painter().text(egui::pos2(ir.right() - 4.0, cy), egui::Align2::RIGHT_CENTER, idx, egui::FontId::monospace(11.5), c);
                    if r.clicked() {
                        jump = Some(di);
                    }
                }
                let mut b = row_buttons(ui, rect, btn_w);
                if kit::icon_btn(&mut b, p, "copy", t("Sao chép đường dẫn")).clicked() {
                    copy(ctx, h.path.display().to_string(), t("Đã sao chép đường dẫn").to_string());
                }
                if kit::icon_btn(&mut b, p, "folder", t("Hiện trong Explorer")).clicked() {
                    reveal_file(ctx, &h.path);
                }
                if !h.runnable {
                    resp.on_hover_text(t("Phần mở rộng không có trong PATHEXT: cmd và PowerShell không chạy tệp này theo tên (thường là script cho Git Bash)."));
                }
            }
        });
        if let Some(i) = jump {
            self.tab = Tab::Path;
            self.path_view = PathView::Active;
            self.path_q.clear();
            self.path_problems = false;
            self.open_path = Some(i);
            self.scroll_path = true;
        }
    }

    // ---------- tools ----------

    fn tools_ui(&mut self, ui: &mut egui::Ui, p: &Palette, ctx: &egui::Context, _snap: &Snapshot) {
        if self.tools.is_empty() && self.load_rx.is_none() {
            self.start_tools(ctx);
        }
        // No list yet: PATH is being read again, and every tool is checked after it.
        let running = if self.tools.is_empty() { TOOLS.len() } else { self.tools.iter().filter(|s| **s == ToolStatus::Running).count() };
        let found = self.tools.iter().filter(|s| matches!(s, ToolStatus::Done { .. } | ToolStatus::Timeout { .. } | ToolStatus::Failed { .. })).count();
        bar_row(ui, true, |ui| {
            ui.spacing_mut().item_spacing = Vec2::new(10.0, 6.0);
            let r = btn_on(ui, p, running == 0, "refresh", t("Kiểm tra lại"));
            if r.clicked() {
                self.start_tools(ctx);
            }
            let can = running == 0 && !self.tools.is_empty();
            let r = btn_on(ui, p, can, "copy", t("Sao chép báo cáo"));
            let r = if can { r.on_hover_text(t("Mỗi công cụ một dòng: phiên bản và đường dẫn, để dán vào báo lỗi hoặc tin nhắn")) } else { r.on_disabled_hover_text(t("Chờ kiểm tra xong")) };
            if r.clicked() {
                let rows: Vec<(&str, &ToolStatus)> = TOOLS.iter().zip(&self.tools).map(|(s, st)| (s.label, st)).collect();
                copy(ctx, tools_report(&rows, t("không có trong PATH")), t("Đã sao chép báo cáo công cụ").to_string());
            }
            if running > 0 {
                ui.add(egui::Spinner::new().size(14.0).color(p.accent));
                ui.label(RichText::new(tf(format!("Đang kiểm tra {running} công cụ…"))).size(12.0).color(p.fg2));
            } else {
                ui.label(RichText::new(tf(format!("Tìm thấy {found} / {} công cụ trong PATH", TOOLS.len()))).size(12.0).color(p.fg2));
            }
        });
        ui.add_space(8.0);
        let mut copy_req = None;
        let mut find_req: Option<&'static str> = None;
        egui::ScrollArea::vertical().id_salt("env-tools").auto_shrink([false; 2]).show(ui, |ui| {
            for (i, spec) in TOOLS.iter().enumerate() {
                let st = self.tools.get(i).cloned().unwrap_or(ToolStatus::Running);
                let w = ui.available_width();
                let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, 44.0), Sense::hover());
                row_bg(ui, p, rect, &resp, false);
                let top = rect.top() + 14.0;
                let bottom = rect.top() + 32.0;
                let x = rect.left() + 10.0;
                let cmd_line = format!("{} {}", spec.cmd, spec.args.join(" "));
                let (dot, ver, ver_col, sub) = match &st {
                    ToolStatus::Running => (p.fg3, t("Đang kiểm tra…").to_string(), p.fg3, cmd_line.clone()),
                    ToolStatus::NotFound => (p.fg3, t("Không có trong PATH").to_string(), p.fg3, cmd_line.clone()),
                    ToolStatus::Done { path, version: Some(v), .. } => (kit::ok_text(p), v.clone(), p.fg, path.display().to_string()),
                    ToolStatus::Done { path, version: None, line, code } => {
                        let msg = if line.is_empty() { tf(format!("Lỗi (mã {})", code.map_or("?".to_string(), |c| c.to_string()))) } else { line.clone() };
                        (kit::warn_text(p), msg, kit::warn_text(p), path.display().to_string())
                    }
                    ToolStatus::Timeout { path } => (kit::warn_text(p), tf(format!("Quá {} giây, đã dừng", TOOL_TIMEOUT.as_secs())), kit::warn_text(p), path.display().to_string()),
                    ToolStatus::Failed { path, err } => (kit::bad_text(p), tf(format!("Không chạy được: {err}")), kit::bad_text(p), path.display().to_string()),
                };
                ui.painter().circle_filled(egui::pos2(x + 4.0, top), 4.0, dot);
                let name_font = egui::FontId::new(13.5, crate::theme::semibold());
                ui.painter().text(egui::pos2(x + 16.0, top), egui::Align2::LEFT_CENTER, spec.label, name_font, p.fg);
                let vx = x + 16.0 + (w * 0.22).clamp(70.0, 130.0);
                let has_copy = matches!(&st, ToolStatus::Done { line, .. } if !line.is_empty());
                let has_find = matches!(st, ToolStatus::Done { .. } | ToolStatus::Timeout { .. } | ToolStatus::Failed { .. });
                let btn_w = if has_copy || has_find { 60.0 } else { 8.0 };
                // A message is a sentence, only a version is code.
                let vfont = if matches!(&st, ToolStatus::Done { version: Some(_), .. }) { egui::FontId::monospace(12.5) } else { egui::FontId::proportional(12.5) };
                let vtext = elide_font(ui, &ver, (rect.right() - btn_w - vx).max(0.0), &vfont);
                ui.painter().text(egui::pos2(vx, top), egui::Align2::LEFT_CENTER, vtext, vfont, ver_col);
                let sfont = egui::FontId::monospace(11.5);
                let stext = elide_font(ui, &sub, (rect.right() - btn_w - x - 16.0).max(0.0), &sfont);
                ui.painter().text(egui::pos2(x + 16.0, bottom), egui::Align2::LEFT_CENTER, stext, sfont, p.fg3);
                if has_copy || has_find {
                    let mut b = row_buttons(ui, rect, btn_w);
                    if let (true, ToolStatus::Done { line, .. }) = (has_copy, &st) {
                        let full = format!("{line}\n{sub}");
                        if kit::icon_btn(&mut b, p, "copy", t("Sao chép phiên bản")).clicked() {
                            copy_req = Some(full.clone());
                        }
                        resp.on_hover_text(full);
                    } else {
                        // The search button keeps its column.
                        b.add_space(26.0);
                    }
                    // Every copy on PATH, not only the one that runs (two Pythons, an old Node).
                    if has_find && kit::icon_btn(&mut b, p, "search", t("Tìm mọi bản trong PATH (thẻ Tìm lệnh)")).clicked() {
                        find_req = Some(spec.cmd);
                    }
                }
            }
        });
        if let Some(text) = copy_req {
            copy(ctx, text, t("Đã sao chép phiên bản").to_string());
        }
        if let Some(cmd) = find_req {
            self.tab = Tab::Which;
            self.which_q = cmd.to_string();
            self.which_focus = true;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn demo_machine_is_off_by_default_and_consistent() {
        // The tests never set the switch: every reader goes to its normal path.
        assert!(!demo::on());
        let vars = demo::process_vars();
        let get = |n: &str| vars.iter().find(|(k, _)| k == n).map(|(_, v)| v.as_str());
        assert_eq!(get("TEMP"), Some(r"C:\Users\demo\AppData\Local\Temp"));
        assert_eq!(get("NEW_FLAG"), None);
        // PATH: the machine's 8 entries, then the user's 8, all expanded.
        let path = split_path(get("Path").unwrap());
        assert_eq!(path.len(), 16);
        assert!(path.iter().all(|e| !e.contains('%')));
        let rows = classify(&vars, &demo::regs(demo::USER), &demo::regs(demo::SYSTEM), |a, b| a == b);
        let row = |n: &str| rows.iter().find(|r| r.name == n).unwrap();
        assert_eq!(row("JAVA_HOME").sync, SyncState::Changed(r"C:\Java\jdk-21".to_string()));
        assert_eq!(row("NEW_FLAG").sync, SyncState::NotLoaded);
        assert_eq!(row("TEMP").origin, Origin::UserOverSystem);
        assert_eq!(row("Path").origin, Origin::Merged);
        assert!(demo::has_dir(r"c:\program files\nodejs\") && !demo::has_dir(r"C:\Gone\bin"));
        assert!(demo::has_file(r"C:\Python312\PYTHON.exe") && !demo::has_file(r"C:\Python312\pip.exe"));
        // The command searched for in the demo has a winner, a hidden copy and a script.
        let hits = which("npm", &path, &parse_pathext(get("PATHEXT")), |p| demo::has_file(&p.to_string_lossy()));
        assert_eq!(hits.iter().filter(|h| h.runnable).count(), 2);
        assert_eq!(hits.iter().filter(|h| !h.runnable).count(), 2);
    }

    fn s(v: &[&str]) -> Vec<String> {
        v.iter().map(|x| x.to_string()).collect()
    }

    #[test]
    fn text_that_is_not_utf8_is_not_imported_damaged() {
        // "TEN=caf\xE9" is Windows-1252; the other line is plain ASCII.
        let (text, damaged) = decode_text(b"TEN=caf\xE9\nOK=1\n");
        assert!(damaged);
        let mut rows = import_plan(&[], &parse_dotenv(&text).0);
        skip_undecoded(&mut rows);
        let kind = |n: &str| rows.iter().find(|r| r.name == n).unwrap().kind.clone();
        assert!(matches!(kind("TEN"), ImportKind::Skip(_)));
        assert_eq!(kind("OK"), ImportKind::New);
        assert_eq!(decode_text("A=é".as_bytes()), ("A=é".to_string(), false));
        // UTF-16 with a BOM, both byte orders.
        let le: Vec<u8> = [0xFF, 0xFE].into_iter().chain("A=é".encode_utf16().flat_map(u16::to_le_bytes)).collect();
        let be: Vec<u8> = [0xFE, 0xFF].into_iter().chain("A=é".encode_utf16().flat_map(u16::to_be_bytes)).collect();
        assert_eq!(decode_text(&le), ("A=é".to_string(), false));
        assert_eq!(decode_text(&be), ("A=é".to_string(), false));
    }

    #[test]
    fn output_is_taken_while_someone_still_holds_the_pipe() {
        let (tx, rx) = mpsc::channel();
        tx.send(b"v1.2".to_vec()).unwrap();
        tx.send(b".3\n".to_vec()).unwrap();
        // `tx` lives on, as a grandchild's copy of the pipe does.
        assert_eq!(collect_until(&rx, std::time::Instant::now() + Duration::from_millis(50)), b"v1.2.3\n".to_vec());
        drop(tx);
        assert!(collect_until(&rx, std::time::Instant::now() + Duration::from_secs(60)).is_empty());
        let all = read_chunks(std::io::Cursor::new(vec![7u8; 10_000]));
        assert_eq!(collect_until(&all, std::time::Instant::now() + Duration::from_secs(60)).len(), 10_000);
        // A child that never stops printing: the size ends it.
        let endless = read_chunks(std::io::repeat(b'x'));
        let got = collect_until(&endless, std::time::Instant::now() + Duration::from_secs(60)).len();
        assert!((MAX_OUTPUT..MAX_OUTPUT + 4096).contains(&got), "{got}");
    }

    #[test]
    fn a_folder_in_both_paths_is_the_machines_first_then_the_users() {
        let entries = s(&[r"C:\git", r"C:\x", r"c:\git\", r"C:\GIT", r"C:\y"]);
        let got = path_sources(&entries, &s(&[r"C:\git"]), &s(&[r"C:\git", r"C:\x", r"C:\git"]));
        assert_eq!(got, vec![Source::System, Source::System, Source::System, Source::User, Source::Process]);
        // Only in the machine's: never the user's, however often it comes.
        assert_eq!(path_sources(&s(&["a", "a"]), &[], &s(&["a"])), vec![Source::System, Source::System]);
    }

    #[test]
    fn the_editor_selection_follows_its_folder() {
        let old = s(&["a", "b", "a", "c"]);
        assert_eq!(moved_selection(&old, &s(&["a", "b", "c"]), Some(3)), Some(2));
        // The repeated entry was dropped: the one that was kept is selected.
        assert_eq!(moved_selection(&old, &s(&["a", "b", "c"]), Some(2)), Some(0));
        assert_eq!(moved_selection(&old, &s(&["a", "c"]), Some(1)), None);
        assert_eq!(moved_selection(&old, &old, None), None);
        assert_eq!(moved_selection(&old, &old, Some(9)), None);
    }

    #[test]
    fn split_path_handles_quotes_blanks_and_empties() {
        assert_eq!(split_path(r"C:\a;;  C:\b ;"), s(&[r"C:\a", r"C:\b"]));
        assert_eq!(split_path(r#""C:\with;semi";C:\x"#), s(&[r"C:\with;semi", r"C:\x"]));
        assert_eq!(split_path(""), Vec::<String>::new());
        assert_eq!(split_path(";;"), Vec::<String>::new());
    }

    #[test]
    fn norm_dir_ignores_case_slashes_and_trailing_backslash() {
        assert_eq!(norm_dir(r"C:\Program Files\Git\cmd\"), r"c:\program files\git\cmd");
        assert_eq!(norm_dir("c:/tools/"), r"c:\tools");
        assert_eq!(norm_dir(r"C:\"), r"c:\");
        assert_eq!(norm_dir("D:"), r"d:\");
        assert_eq!(norm_dir(r#""C:\x""#), r"c:\x");
    }

    #[test]
    fn duplicates_point_at_the_first_occurrence() {
        let e = s(&[r"C:\a", r"C:\B", r"c:\A\", "C:/b", r"C:\c"]);
        assert_eq!(duplicates(&e), vec![None, None, Some(0), Some(1), None]);
    }

    #[test]
    fn pathext_parsing() {
        assert_eq!(parse_pathext(Some(".EXE;.cmd;;BAT;.exe")), s(&[".exe", ".cmd", ".bat"]));
        let d = parse_pathext(None);
        assert_eq!(d.first().map(String::as_str), Some(".com"));
        assert!(d.contains(&".exe".to_string()));
        assert_eq!(parse_pathext(Some("  ")), d);
    }

    #[test]
    fn commands_by_extension() {
        let px = parse_pathext(Some(".EXE;.CMD"));
        assert!(is_command("git.EXE", &px));
        assert!(is_command("npm.cmd", &px));
        assert!(!is_command("npm", &px));
        assert!(!is_command("readme.txt", &px));
        assert!(!is_command(".exe", &px));
    }

    #[test]
    fn shadowing_finds_commands_hidden_by_earlier_entries() {
        let px = parse_pathext(Some(".EXE;.CMD;.BAT"));
        let listing = vec![
            s(&["git.exe", "notes.txt"]),        // 0
            s(&["Git.cmd", "node.exe", "npm"]),  // 1: git hidden by 0
            s(&["git.exe"]),                     // 2: duplicate of 0, skipped
            s(&["node.exe", "node.bat", "x.exe"]), // 3: node (both) hidden by 1
        ];
        let dup = vec![None, None, Some(0), None];
        let sh = shadowed(&listing, &dup, &px);
        assert!(sh[0].is_empty());
        assert_eq!(sh[1], vec![("Git.cmd".to_string(), 0)]);
        assert!(sh[2].is_empty());
        assert_eq!(sh[3], vec![("node.bat".to_string(), 1), ("node.exe".to_string(), 1)]);
    }

    #[test]
    fn shadowing_ignores_two_extensions_in_one_folder() {
        let px = parse_pathext(Some(".EXE;.CMD"));
        let sh = shadowed(&[s(&["tool.exe", "tool.cmd"])], &[None], &px);
        assert!(sh[0].is_empty());
    }

    fn fake_fs(files: &[&str]) -> impl Fn(&Path) -> bool {
        let set: HashSet<String> = files.iter().map(|f| f.to_lowercase()).collect();
        move |p: &Path| set.contains(&p.to_string_lossy().to_lowercase())
    }

    #[test]
    fn which_follows_path_order_then_pathext_order() {
        let px = parse_pathext(Some(".COM;.EXE;.BAT;.CMD"));
        let dirs = s(&[r"C:\a", r"C:\b", r"C:\A\", r"C:\c"]);
        let fs = fake_fs(&[r"C:\b\git.cmd", r"C:\b\git.exe", r"C:\c\git.exe", r"C:\a\git", r"C:\A\\git.exe"]);
        let hits = which("git", &dirs, &px, fs);
        let paths: Vec<String> = hits.iter().map(|h| h.path.display().to_string()).collect();
        assert_eq!(paths, s(&[r"C:\a\git", r"C:\b\git.exe", r"C:\b\git.cmd", r"C:\c\git.exe"]));
        assert!(!hits[0].runnable, "a bare file without a PATHEXT extension does not run");
        assert_eq!(hits.iter().position(|h| h.runnable), Some(1));
        assert_eq!(hits[1].dir_index, Some(1));
        assert_eq!(hits[3].dir_index, Some(3));
    }

    #[test]
    fn which_with_an_extension_tries_the_exact_name_first() {
        let px = parse_pathext(Some(".EXE;.CMD"));
        let dirs = s(&[r"C:\n"]);
        let hits = which("npm.cmd", &dirs, &px, fake_fs(&[r"C:\n\npm.cmd"]));
        assert_eq!(hits.len(), 1);
        assert!(hits[0].runnable);
        // An extension outside PATHEXT is found but not runnable.
        let hits = which("script.ps1", &dirs, &px, fake_fs(&[r"C:\n\script.ps1"]));
        assert_eq!(hits.len(), 1);
        assert!(!hits[0].runnable);
    }

    #[test]
    fn which_edge_cases() {
        let px = parse_pathext(Some(".EXE"));
        assert!(which("   ", &s(&[r"C:\a"]), &px, |_| true).is_empty());
        assert!(which("nothing", &s(&[r"C:\a"]), &px, |_| false).is_empty());
        let hits = which(r"C:\tools\x", &s(&[r"C:\a"]), &px, fake_fs(&[r"C:\tools\x.exe"]));
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].dir_index, None);
    }

    #[test]
    fn secrets_are_detected_and_masked() {
        for n in ["GITHUB_TOKEN", "openai_api_key", "AWS_SECRET_ACCESS_KEY", "DB_PASSWORD", "PGPWD", "KeyVault"] {
            assert!(is_secret(n), "{n}");
        }
        for n in ["PATH", "USERNAME", "TEMP", "NUMBER_OF_PROCESSORS"] {
            assert!(!is_secret(n), "{n}");
        }
        assert_eq!(shown_value("API_KEY", "sk-123", false), MASK);
        assert_eq!(shown_value("API_KEY", "sk-123", true), "sk-123");
        assert_eq!(shown_value("API_KEY", "", false), "");
        assert_eq!(shown_value("PATH", "C:\\x", false), "C:\\x");
        // The mask does not tell the length.
        assert_eq!(shown_value("TOKEN", "a", false), shown_value("TOKEN", "a much longer secret value", false));
    }

    #[test]
    fn more_secret_names_and_url_credentials() {
        for n in ["GITHUB_PAT", "SMTP_PASS", "AUTH", "OAUTH_CLIENT", "AUTHORIZATION_HEADER", "AZURE_CREDENTIALS", "DB_CONN", "CONNECTION_STRING", "SENTRY_DSN", "PG.DSN"] {
            assert!(is_secret(n), "{n}");
        }
        for n in ["PATH", "PATHEXT", "GIT_AUTHOR_NAME", "PATTERN", "HOME", "OS", "PWD", "OLDPWD", "pwd"] {
            assert!(!is_secret(n), "{n}");
        }
        assert!(has_url_credentials("postgres://app:s3cret@db.local:5432/x"));
        assert!(has_url_credentials("proxy=http://u:p@10.0.0.1:8080"));
        assert!(!has_url_credentials("https://user@github.com/repo"), "no password");
        assert!(!has_url_credentials("https://example.com/a@b:c"), "@ in the path is not userinfo");
        assert!(!has_url_credentials(r"C:\Users\me"));
        assert!(!has_url_credentials("http://:@host"));
        // A credentials URL in any variable is masked, and its value is not searchable.
        assert!(is_secret_var("HTTP_PROXY", "http://u:p@proxy:3128"));
        assert_eq!(shown_value("HTTP_PROXY", "http://u:p@proxy:3128", false), MASK);
        assert!(!var_matches("HTTP_PROXY", "http://u:p@proxy:3128", "proxy:3128", false));
        assert_eq!(shown_value("HTTP_PROXY", "http://proxy:3128", false), "http://proxy:3128");
    }

    #[test]
    fn dotenv_round_trip() {
        let vars = [
            ("PLAIN", r"C:\tools"),
            ("SPACED", r"C:\Program Files\x"),
            ("QUOTE", "it's \"q\""),
            ("LINES", "a\nb"),
            ("EMPTY", ""),
            ("HASH", "a #b"),
            ("BACK", "x\\ny"),
        ];
        let (text, skipped) = to_dotenv(&vars);
        assert_eq!(skipped, 0);
        assert!(text.contains("PLAIN=C:\\tools\n"));
        assert!(text.contains("SPACED='C:\\Program Files\\x'\n"));
        let (back, bad) = parse_dotenv(&text);
        assert!(bad.is_empty(), "{bad:?}");
        let want: Vec<(String, String)> = vars.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect();
        assert_eq!(back, want);
        assert_eq!(to_dotenv(&[("BAD NAME", "x"), ("A=B", "y"), ("OK", "1")]), ("OK=1\n".to_string(), 2));
    }

    #[test]
    fn dotenv_round_trip_unusual_values() {
        let vars = [
            ("TÊN", "Nguyễn Văn Ánh"),
            ("TAB_END", "a\t"),
            ("LEAD", "  x"),
            ("DOLLAR", "$HOME/bin"),
            ("CRLF", "a\r\nb"),
            ("BOTH", "it's\nhere"),
            ("BACKTICK", "`x`"),
            ("TAB_HASH", "a\t#b"),
        ];
        let (text, skipped) = to_dotenv(&vars);
        assert_eq!(skipped, 0);
        // Every value stays on its own line.
        assert_eq!(text.lines().count(), vars.len());
        let (back, bad) = parse_dotenv(&text);
        assert!(bad.is_empty(), "{bad:?}");
        let want: Vec<(String, String)> = vars.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect();
        assert_eq!(back, want);
    }

    #[test]
    fn dotenv_parsing() {
        let text = "\u{feff}# comment\n\nexport A=1\nB = two words # note\nC=\"multi\nline\"\nD='lit\\n'\nnot a pair\nE=\"open\n";
        let (v, bad) = parse_dotenv(text);
        let get = |n: &str| v.iter().find(|x| x.0 == n).map(|x| x.1.as_str());
        assert_eq!(get("A"), Some("1"));
        assert_eq!(get("B"), Some("two words"));
        assert_eq!(get("C"), Some("multi\nline"));
        assert_eq!(get("D"), Some("lit\\n"));
        assert_eq!(get("E"), None);
        assert_eq!(bad.iter().map(|b| b.0).collect::<Vec<_>>(), vec![8, 9]);
    }

    #[test]
    fn import_plan_marks_new_changed_same_and_skipped() {
        let cur = vec![rv("JAVA_HOME", r"C:\jdk17", false), rv("Path", r"C:\me", true), rv("Keep", "1", false), rv("TOOLS", r"%USERPROFILE%\t", true)];
        let parsed: Vec<(String, String)> = [("java_home", r"C:\jdk21"), ("KEEP", "1"), ("NEW", "%HOME%\\x"), ("PATH", r"C:\evil"), ("DUP", "a"), ("DUP", "b"), ("TOOLS", r"C:\t")]
            .iter()
            .map(|(a, b)| (a.to_string(), b.to_string()))
            .collect();
        let plan = import_plan(&cur, &parsed);
        let get = |n: &str| plan.iter().find(|r| r.name.eq_ignore_ascii_case(n)).unwrap();
        assert_eq!(get("JAVA_HOME").kind, ImportKind::Change(r"C:\jdk17".into()));
        assert_eq!(get("JAVA_HOME").name, "JAVA_HOME", "the stored spelling is kept");
        assert_eq!(get("Keep").kind, ImportKind::Same);
        assert_eq!(get("NEW").kind, ImportKind::New);
        assert!(get("NEW").expand, "a %NAME% reference is written as REG_EXPAND_SZ");
        assert!(matches!(get("PATH").kind, ImportKind::Skip(_)));
        assert_eq!(plan.iter().filter(|r| r.name == "DUP").count(), 1);
        assert_eq!(get("DUP").value, "b", "the last value wins");
        assert!(get("TOOLS").expand, "an expandable value stays expandable");
    }

    #[test]
    fn risky_import_names_start_unticked() {
        for n in ["NODE_OPTIONS", "node_options", "PATHEXT", "ComSpec", "PSModulePath", "PYTHONSTARTUP", "PYTHONPATH", "JAVA_TOOL_OPTIONS", "GIT_SSH_COMMAND", "GIT_CONFIG_COUNT", "GIT_CONFIG_KEY_0", "COR_PROFILER_PATH", "npm_config_script_shell"] {
            assert!(risky_var(n), "{n}");
        }
        for n in ["JAVA_HOME", "API_URL", "GOPATH", "NODE_ENV", "MY_GIT_SSH"] {
            assert!(!risky_var(n), "{n}");
        }
        let row = |n: &str, kind: ImportKind| ImportRow { name: n.into(), value: "x".into(), kind, expand: false };
        assert!(import_default_pick(&row("JAVA_HOME", ImportKind::New)));
        assert!(import_default_pick(&row("JAVA_HOME", ImportKind::Change("y".into()))));
        assert!(!import_default_pick(&row("NODE_OPTIONS", ImportKind::New)));
        assert!(!import_default_pick(&row("GIT_SSH_COMMAND", ImportKind::Change("ssh".into()))));
        assert!(!import_default_pick(&row("KEEP", ImportKind::Same)));
    }

    #[test]
    fn import_backup_holds_only_the_changed_rows() {
        let now = vec![rv("API_TOKEN", "secret-not-touched", false), rv("JAVA_HOME", r"C:\jdk17", false), rv("Keep", "1", false)];
        let rows = vec![
            ImportRow { name: "JAVA_HOME".into(), value: r"C:\jdk21".into(), kind: ImportKind::Change(r"C:\jdk17".into()), expand: false },
            ImportRow { name: "NEW_ONE".into(), value: "x".into(), kind: ImportKind::New, expand: false },
            ImportRow { name: "Keep".into(), value: "1".into(), kind: ImportKind::Same, expand: false },
        ];
        let text = import_backup_text(&now, &rows, "20261213-101010");
        assert!(text.contains("JAVA_HOME="), "{text}");
        assert!(text.contains("jdk17"), "{text}");
        assert!(text.contains("# NEW_ONE was not set"), "{text}");
        assert!(!text.contains("API_TOKEN") && !text.contains("secret-not-touched") && !text.contains("Keep="), "{text}");
        let (parsed, bad) = parse_dotenv(&text);
        assert!(bad.is_empty());
        assert_eq!(parsed, vec![("JAVA_HOME".to_string(), r"C:\jdk17".to_string())]);
    }

    #[test]
    fn import_backups_keep_the_newest_five() {
        let mut names: Vec<String> = (1..=7).map(|d| format!("native-env-user-backup-2026120{d}-120000.env")).collect();
        names.push("native-env-path-backup-20260101-000000.txt".into());
        names.push("other.env".into());
        names.reverse();
        let gone = import_backups_to_prune(&names, 5);
        assert_eq!(gone, vec!["native-env-user-backup-20261201-120000.env".to_string(), "native-env-user-backup-20261202-120000.env".to_string()]);
        assert!(import_backups_to_prune(&names[..3], 5).is_empty());
    }

    #[test]
    fn tools_never_run_from_relative_path_entries() {
        let dirs: Vec<String> = [".", "bin", r"C:\Git\cmd"].map(String::from).to_vec();
        let ext = vec![".exe".to_string()];
        let exists = |p: &Path| p.file_name().is_some_and(|n| n == "git.exe");
        let hit = tool_program("git", &dirs, &ext, exists).unwrap();
        assert_eq!(hit.path, PathBuf::from(r"C:\Git\cmd\git.exe"));
        assert!(tool_program("git", &dirs[..2], &ext, exists).is_none());
    }

    #[test]
    fn powershell_export_doubles_curly_quotes() {
        assert_eq!(export_line(Shell::PowerShell, "MSG", "a\u{2019};calc;\u{2018}"), Some("$env:MSG = 'a\u{2019}\u{2019};calc;\u{2018}\u{2018}'".into()));
    }

    #[test]
    fn import_never_writes_in_tests() {
        let rows = vec![ImportRow { name: "DEVSUITE_TEST_NEVER".into(), value: "1".into(), kind: ImportKind::New, expand: false }];
        assert!(apply_import(&rows, false).is_err());
    }

    #[test]
    fn one_variable_keeps_its_type_and_refuses_what_it_cannot_hold() {
        let cur = vec![rv("Tools", r"%USERPROFILE%\t", true), rv("PLAIN", "a", false)];
        let r = var_change(&cur, "TOOLS", Some(r"C:\t"), false).unwrap();
        assert_eq!((r.name.as_str(), r.expand, r.kind), ("Tools", true, ImportKind::Change(r"%USERPROFILE%\t".into())));
        assert_eq!(var_change(&cur, "PLAIN", Some("a"), false).unwrap().kind, ImportKind::Same);
        assert!(!var_change(&cur, "PLAIN", Some("b"), false).unwrap().expand);
        assert!(var_change(&cur, "PLAIN", Some(r"%TEMP%\b"), false).unwrap().expand);
        assert_eq!(var_change(&cur, "plain", None, false).unwrap().kind, ImportKind::Delete("a".into()));
        assert!(var_change(&cur, "GONE", None, false).is_err());
        assert_eq!(var_change(&cur, " NEW ", Some("1"), true).unwrap().name, "NEW");
        for (n, v) in [("plain", "1"), ("path", "x"), ("A=B", "1"), ("", "1"), ("N", ""), ("N", "a\0b")] {
            assert!(var_change(&cur, n, Some(v), true).is_err(), "{n}");
        }
        assert!(var_change(&[rv("Path", "a", true)], "Path", None, false).is_err());
    }

    #[test]
    fn the_backup_of_a_deleted_variable_holds_its_value_and_type() {
        let now = vec![rv("T", r"%X%\a b", true), rv("My Var", "kept", false)];
        let rows: Vec<ImportRow> = now.iter().map(|v| var_change(&now, &v.name, None, false).unwrap()).collect();
        let text = import_backup_text(&now, &rows, "s");
        assert!(text.contains("# T is REG_EXPAND_SZ\n") && text.contains("T='%X%\\a b'\n"), "{text}");
        // No .env line can carry this name.
        assert!(text.contains("My Var") && text.contains("kept"), "{text}");
    }

    #[test]
    fn search_never_matches_a_hidden_secret_value() {
        assert!(var_matches("API_KEY", "sk-123", "api", false));
        assert!(!var_matches("API_KEY", "sk-123", "sk-1", false));
        assert!(var_matches("API_KEY", "sk-123", "sk-1", true));
        assert!(var_matches("HOME", "C:\\Users\\me", "users", false));
        assert!(var_matches("HOME", "x", "  ", false));
    }

    #[test]
    fn expand_env_like_windows() {
        let look = |n: &str| match n.to_uppercase().as_str() {
            "SYSTEMROOT" => Some(r"C:\Windows".to_string()),
            "USERPROFILE" => Some(r"C:\Users\me".to_string()),
            _ => None,
        };
        assert_eq!(expand_env(r"%SystemRoot%\system32", look), r"C:\Windows\system32");
        assert_eq!(expand_env(r"%USERPROFILE%\a;%NOPE%\b", look), r"C:\Users\me\a;%NOPE%\b");
        assert_eq!(expand_env("100%", look), "100%");
        assert_eq!(expand_env("%%", look), "%%");
        assert_eq!(expand_env("%NOPE%SystemRoot%", look), r"%NOPEC:\Windows");
    }

    fn rv(n: &str, v: &str, expand: bool) -> RegVal {
        RegVal { name: n.into(), value: v.into(), expand }
    }

    #[test]
    fn classify_origins_and_sync() {
        let proc_vars = vec![
            ("Path".to_string(), r"C:\Windows;C:\me".to_string()),
            ("TEMP".to_string(), r"C:\Users\me\Temp".to_string()),
            ("JAVA_HOME".to_string(), r"C:\jdk17".to_string()),
            ("OS".to_string(), "Windows_NT".to_string()),
            ("USERPROFILE".to_string(), r"C:\Users\me".to_string()),
            ("SESSIONNAME".to_string(), "Console".to_string()),
        ];
        let user = vec![rv("Path", r"C:\me", false), rv("TEMP", r"%USERPROFILE%\Temp", true), rv("JAVA_HOME", r"C:\jdk21", false), rv("NEW_ONE", "1", false)];
        let sys = vec![rv("Path", r"C:\Windows", false), rv("TEMP", r"C:\Windows\Temp", true), rv("OS", "Windows_NT", false)];
        let rows = classify(&proc_vars, &user, &sys, |a, b| a.eq_ignore_ascii_case(b));
        let get = |n: &str| rows.iter().find(|r| r.name == n).unwrap();
        assert_eq!(get("Path").origin, Origin::Merged);
        assert_eq!(get("Path").sync, SyncState::Same);
        assert_eq!(get("TEMP").origin, Origin::UserOverSystem);
        assert_eq!(get("TEMP").sync, SyncState::Same, "the user's expanded value matches");
        assert_eq!(get("JAVA_HOME").origin, Origin::User);
        assert_eq!(get("JAVA_HOME").sync, SyncState::Changed(r"C:\jdk21".into()));
        assert_eq!(get("OS").origin, Origin::System);
        assert_eq!(get("SESSIONNAME").origin, Origin::Process);
        assert_eq!(get("NEW_ONE").sync, SyncState::NotLoaded);
        assert_eq!(get("NEW_ONE").origin, Origin::User);
        // Sorted by name without case.
        let names: Vec<&str> = rows.iter().map(|r| r.name.as_str()).collect();
        let mut sorted = names.clone();
        sorted.sort_by_key(|n| n.to_lowercase());
        assert_eq!(names, sorted);
    }

    #[test]
    fn path_sources_by_registry() {
        let e = s(&[r"C:\Windows\system32", r"C:\Users\me\bin\", r"C:\from\shell"]);
        let src = path_sources(&e, &s(&[r"c:\users\me\bin"]), &s(&[r"C:\WINDOWS\System32"]));
        assert_eq!(src, vec![Source::System, Source::User, Source::Process]);
    }

    #[test]
    fn decode_and_versions() {
        let wide: Vec<u8> = "WSL version: 2.0.9.0\r\n".encode_utf16().flat_map(|u| u.to_le_bytes()).collect();
        assert_eq!(first_line(&decode_output(&wide)), "WSL version: 2.0.9.0");
        let mut bom = vec![0xFF, 0xFE];
        bom.extend_from_slice(&wide);
        assert_eq!(first_line(&decode_output(&bom)), "WSL version: 2.0.9.0");
        assert_eq!(decode_output(b"\xEF\xBB\xBFv20.11.0\n"), "v20.11.0\n");
        assert_eq!(first_line("\n\n  git version 2.45.1.windows.1  \n"), "git version 2.45.1.windows.1");
        let cases = [
            ("git version 2.45.1.windows.1", "2.45.1"),
            ("v20.11.0", "20.11.0"),
            ("Python 3.12.1", "3.12.1"),
            ("go version go1.22.0 windows/amd64", "1.22.0"),
            ("openjdk version \"21.0.2\" 2024-01-16", "21.0.2"),
            ("Docker version 24.0.7, build afdd53b", "24.0.7"),
            ("rustc 1.80.0 (051478957 2024-07-21)", "1.80.0"),
            ("10.2.4", "10.2.4"),
        ];
        for (line, v) in cases {
            assert_eq!(extract_version(line).as_deref(), Some(v), "{line}");
        }
        assert_eq!(extract_version("Python was not found; run without arguments"), None);
        assert_eq!(extract_version("build 42"), None);
    }

    #[test]
    fn cmd_commands_never_break_out_of_their_quotes() {
        assert_eq!(export_line(Shell::Cmd, "OPTS", r#""C:\a b" & calc & "x""#), None);
        assert_eq!(export_line(Shell::Cmd, "A", r"%TEMP%\x"), None);
        assert_eq!(export_line(Shell::Cmd, "A&calc", "x"), None);
        assert_eq!(export_line(Shell::Cmd, "ProgramFiles(x86)", r"C:\P"), Some(r#"set "ProgramFiles(x86)=C:\P""#.into()));
        assert_eq!(export_block(Shell::Cmd, &[("A", "1"), ("B", "50%")]), ("set \"A=1\"".to_string(), 1));
    }

    #[test]
    fn a_quoted_key_over_several_lines_leaves_no_pieces() {
        let key = "-----BEGIN PRIVATE KEY-----\nMIIEvQ\nq1Zx9w==\n-----END PRIVATE KEY-----";
        for q in ['\'', '"'] {
            let (v, bad, doubt) = parse_dotenv_ex(&format!("KEY={q}{key}{q} # note\nB=2\n"));
            assert_eq!(v, vec![("KEY".to_string(), key.to_string()), ("B".to_string(), "2".to_string())], "{q}");
            assert!(bad.is_empty() && doubt.is_empty(), "{q}");
        }
        // Never closed: what follows is listed, unticked, and only under plain names.
        let dlg = ImportDlg::new("x".into(), "A=1\nKEY='begin\nq1Zx9w==\nab+/c==\nB=2\n", false, &[]);
        let on = |n: &str| dlg.rows.iter().position(|r| r.name == n).map(|i| dlg.pick[i]);
        assert_eq!((on("A"), on("q1Zx9w"), on("B"), on("KEY"), on("ab+/c")), (Some(true), Some(false), Some(false), None, None));
        assert_eq!(dlg.bad.iter().map(|b| b.0).collect::<Vec<_>>(), vec![2, 4]);
        assert_eq!(dlg.doubtful, 2);
        // The quote found further on opens another value: it does not close this one.
        let (v, bad) = parse_dotenv("A='open\nC=3\nD='x'\n");
        assert_eq!(v, vec![("C".to_string(), "3".to_string()), ("D".to_string(), "x".to_string())]);
        assert_eq!(bad.iter().map(|b| b.0).collect::<Vec<_>>(), vec![1]);
    }

    #[test]
    fn path_entries_use_the_stored_variables_first() {
        let user = vec![rv("NVM_HOME", r"%BASE%\nvm", true), rv("BASE", r"D:\new", false), rv("LOOP", r"%LOOP%\x", true), rv("Path", "never", true)];
        let sys = vec![rv("BASE", r"C:\sys", false), rv("JAVA", r"C:\jdk", false)];
        let process = |n: &str| match n.to_uppercase().as_str() {
            "BASE" => Some(r"C:\old".to_string()),
            "HOME" => Some(r"C:\me".to_string()),
            "LOOP" => Some(r"C:\l".to_string()),
            "PATH" => Some("p".to_string()),
            _ => None,
        };
        let ex = |s: &str| expand_env(s, |n| stored_lookup(n, &user, &sys, &process, REF_DEPTH));
        assert_eq!(ex("%nvm_home%"), r"D:\new\nvm", "set after DevSuite started");
        assert_eq!(ex(r"%JAVA%\bin;%HOME%"), r"C:\jdk\bin;C:\me");
        assert_eq!(ex("%LOOP%"), r"C:\l\x");
        assert_eq!(ex("%PATH%"), "p");
        assert_eq!(ex("%NOPE%"), "%NOPE%");
        // Two that name each other end too.
        let (a, b) = (rv("A", "%B%", true), rv("B", "%A%", true));
        assert!(stored_lookup("A", &[a, b], &[], &|_| None, REF_DEPTH).is_some());
    }

    #[test]
    fn unknown_and_unresolved_folders_are_not_missing() {
        let e = s(&[r"\\server\tools", "%NOPE%", r"C:\gone", r"C:\ok"]);
        let known = |d: &str| match d {
            r"\\server\tools" => None,
            r"C:\ok" => Some(true),
            _ => Some(false),
        };
        let f = edit_flags(&e, &[], |x| x.to_string(), known);
        assert_eq!(f.iter().map(|f| (f.missing, f.unknown, f.unresolved)).collect::<Vec<_>>(), vec![(false, true, false), (false, false, true), (true, false, false), (false, false, false)]);
        assert_eq!(root_of(r"\\Server\tools\bin"), r"\\server");
        assert_eq!(root_of(r"C:\Windows"), "c:");
        assert_eq!(root_of(""), "");
    }

    #[test]
    fn copy_as_shell_commands() {
        assert_eq!(export_line(Shell::PowerShell, "JAVA_HOME", r"C:\jdk"), Some(r"$env:JAVA_HOME = 'C:\jdk'".into()));
        assert_eq!(export_line(Shell::PowerShell, "MSG", "it's"), Some("$env:MSG = 'it''s'".into()));
        assert_eq!(export_line(Shell::PowerShell, "ProgramFiles(x86)", r"C:\P"), Some(r"${env:ProgramFiles(x86)} = 'C:\P'".into()));
        assert_eq!(export_line(Shell::Cmd, "A", "x & y"), Some("set \"A=x & y\"".into()));
        assert_eq!(export_line(Shell::Cmd, "A", "two\nlines"), None);
        assert_eq!(export_line(Shell::Bash, "MSG", "it's"), Some(r"export MSG='it'\''s'".into()));
        assert_eq!(export_line(Shell::Bash, "ProgramFiles(x86)", "x"), None);
        assert_eq!(export_line(Shell::Bash, "1ABC", "x"), None);
        assert_eq!(export_line(Shell::Bash, "_ok1", "$HOME"), Some("export _ok1='$HOME'".into()), "single quotes: no expansion");
        assert_eq!(export_line(Shell::Cmd, "=C:", "x"), None);
        let (text, skipped) = export_block(Shell::Bash, &[("A", "1"), ("B(x)", "2"), ("C", "3")]);
        assert_eq!(text, "export A='1'\nexport C='3'");
        assert_eq!(skipped, 1);
        assert_eq!(export_block(Shell::Cmd, &[("A", "1"), ("C", "3")]).0, "set \"A=1\"\r\nset \"C=3\"");
    }

    #[test]
    fn json_copy_keeps_every_value() {
        assert_eq!(env_json(&[]), "{}");
        let text = env_json(&[("A", "C:\\x \"y\""), ("Tên", "dòng 1\ndòng 2")]);
        let back: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert_eq!(back["A"], "C:\\x \"y\"");
        assert_eq!(back["Tên"], "dòng 1\ndòng 2");
    }

    #[test]
    fn join_path_round_trips_with_split() {
        let e = s(&[r"C:\a", r"C:\with;semi", r"%USERPROFILE%\bin"]);
        let v = join_path(&e);
        assert_eq!(v, r#"C:\a;"C:\with;semi";%USERPROFILE%\bin"#);
        assert_eq!(split_path(&v), e);
        assert_eq!(join_path(&[]), "");
    }

    #[test]
    fn editor_flags_and_dedupe() {
        let expand = |s: &str| expand_env(s, |n| (n.eq_ignore_ascii_case("HOME")).then(|| r"C:\Users\me".to_string()));
        let entries = s(&[r"%HOME%\bin", r"C:\Users\me\bin\", r"C:\gone", r"C:\Windows\System32"]);
        let flags = edit_flags(&entries, &s(&[r"C:\WINDOWS\system32"]), expand, |d| !d.contains("gone"));
        assert_eq!(flags[0], EditFlags::default());
        assert_eq!(flags[1].dup_of, Some(0), "same folder once expanded");
        assert!(flags[2].missing);
        assert!(flags[3].in_system);
        assert_eq!(drop_duplicates(&entries, expand), s(&[r"%HOME%\bin", r"C:\gone", r"C:\Windows\System32"]));
    }

    #[test]
    fn only_local_drive_paths_reach_the_file_system() {
        assert!(local_path_like(r"C:\Users\me\AppData\Local\Temp"));
        assert!(local_path_like(r"C:\PROGRA~1"));
        assert!(local_path_like("d:/tools"));
        // An offline share could stall the read.
        assert!(!local_path_like(r"\\server\share\home"));
        assert!(!local_path_like(r"\\?\C:\x"));
        assert!(!local_path_like("C:"));
        assert!(!local_path_like(r"relative\dir"));
        assert!(!local_path_like(r"C:\a;C:\b"));
        assert!(!local_path_like(""));
        assert!(!local_path_like(&format!("C:\\{}", "x".repeat(2000))));
    }

    #[test]
    fn editor_entries_lose_their_quotes() {
        assert_eq!(clean_entry(r#"  "C:\Program Files\Git\cmd"  "#), r"C:\Program Files\Git\cmd");
        assert_eq!(clean_entry(r#"C:\a"b"#), r"C:\ab");
        assert_eq!(clean_entry(r#" "" "#), "");
        assert_eq!(clean_entry("%USERPROFILE%\\bin"), "%USERPROFILE%\\bin");
    }

    #[test]
    fn import_skips_control_names_and_nul_values() {
        assert!(!dotenv_name_ok("A\u{1}B"));
        assert!(!dotenv_name_ok("A\u{7f}"));
        assert!(dotenv_name_ok("TÊN_BIẾN"));
        let plan = import_plan(&[], &[("OK".into(), "1".into()), ("NUL".into(), "a\0b".into()), ("BAD\u{1}".into(), "x".into())]);
        let kind = |n: &str| plan.iter().find(|r| r.name == n).map(|r| r.kind.clone());
        assert_eq!(kind("OK"), Some(ImportKind::New));
        assert!(matches!(kind("NUL"), Some(ImportKind::Skip(_))));
        assert!(matches!(kind("BAD\u{1}"), Some(ImportKind::Skip(_))));
        assert!(plan.iter().filter(|r| r.name != "OK").all(|r| !import_default_pick(r)));
    }

    #[test]
    fn an_unclosed_quote_does_not_swallow_the_rest_of_the_file() {
        let (v, bad) = parse_dotenv("A=1\nB=\"open\nC=3\nD='x'\n");
        let names: Vec<&str> = v.iter().map(|x| x.0.as_str()).collect();
        assert_eq!(names, vec!["A", "C", "D"]);
        assert_eq!(bad.iter().map(|b| b.0).collect::<Vec<_>>(), vec![2]);
        // A closed quote over several lines still works.
        let (v, bad) = parse_dotenv("M=\"a\nb\"\nN=2");
        assert!(bad.is_empty());
        assert_eq!(v, vec![("M".to_string(), "a\nb".to_string()), ("N".to_string(), "2".to_string())]);
    }

    #[test]
    fn a_utf16_env_file_reads_like_utf8() {
        // What `"A=1\r\nB='x y'" > a.env` gives in Windows PowerShell 5.1: UTF-16LE with a BOM.
        let mut b = vec![0xFF, 0xFE];
        b.extend("A=1\r\nB='x y'\r\n".encode_utf16().flat_map(|u| u.to_le_bytes()));
        let (v, bad) = parse_dotenv(&decode_output(&b));
        assert!(bad.is_empty(), "{bad:?}");
        assert_eq!(v, vec![("A".to_string(), "1".to_string()), ("B".to_string(), "x y".to_string())]);
        // UTF-8 with a BOM, and Vietnamese text, are kept.
        let (v, _) = parse_dotenv(&decode_output("\u{feff}TÊN=Việt\n".as_bytes()));
        assert_eq!(v, vec![("TÊN".to_string(), "Việt".to_string())]);
    }

    #[test]
    fn path_backups_keep_the_newest_ten() {
        let mut names: Vec<String> = (10..=21).map(|d| format!("native-env-path-backup-202612{d}-120000.txt")).collect();
        names.push("native-env-user-backup-20260101-000000.env".into());
        let gone = backups_to_prune(&names, PATH_BACKUP_PREFIX, ".txt", PATH_BACKUPS_KEPT);
        assert_eq!(gone, vec!["native-env-path-backup-20261210-120000.txt".to_string(), "native-env-path-backup-20261211-120000.txt".to_string()]);
    }

    #[test]
    fn missing_paths_in_values() {
        let there = |p: &str| !p.to_lowercase().contains("gone");
        assert_eq!(missing_paths(r"C:\jdk-gone", there), s(&[r"C:\jdk-gone"]));
        assert!(missing_paths(r"C:\jdk21", there).is_empty());
        assert_eq!(missing_paths(r#""C:\gone dir""#, there), s(&[r"C:\gone dir"]));
        // Lists: each entry, once.
        assert_eq!(missing_paths(r"C:\a;C:\gone\x;c:\GONE\x;relative;D:\b", there), s(&[r"C:\gone\x"]));
        // Not paths: command lines, URLs, words, network shares.
        assert!(missing_paths(r"C:\gone\vim.exe -f", there).is_empty());
        assert!(missing_paths(r"C:\gone\code.exe /wait", there).is_empty());
        assert!(missing_paths("https://gone.example.com", there).is_empty());
        assert!(missing_paths("gone", there).is_empty());
        assert!(missing_paths(r"\\server\gone", there).is_empty());
        assert!(missing_paths("", there).is_empty());
    }

    #[test]
    fn tools_report_lines() {
        let git = ToolStatus::Done { path: PathBuf::from(r"C:\Git\cmd\git.exe"), version: Some("2.45.1".into()), line: "git version 2.45.1.windows.1".into(), code: Some(0) };
        let odd = ToolStatus::Done { path: PathBuf::from(r"C:\x\py.exe"), version: None, line: "Python was not found".into(), code: Some(9009) };
        let slow = ToolStatus::Timeout { path: PathBuf::from(r"C:\d\docker.exe") };
        let rows = [("Git", &git), ("Deno", &ToolStatus::NotFound), ("Python", &odd), ("Docker", &slow), ("Go", &ToolStatus::Running)];
        assert_eq!(
            tools_report(&rows, "not on PATH"),
            "Git: 2.45.1  (C:\\Git\\cmd\\git.exe)\r\nDeno: not on PATH\r\nPython: Python was not found  (C:\\x\\py.exe)\r\nDocker: ?  (C:\\d\\docker.exe)"
        );
        assert_eq!(tools_report(&[], "x"), "");
    }

    #[test]
    fn path_diff_marks_added_removed_and_moved() {
        let old = s(&[r"C:\a", r"C:\b", r"C:\c", r"C:\d"]);
        let new = s(&[r"C:\c", r"C:\a", r"C:\B\", r"C:\e"]);
        let d = path_diff(&old, &new);
        use DiffKind::*;
        let kinds: Vec<(DiffKind, &str)> = d.iter().map(|(k, v)| (*k, v.as_str())).collect();
        // c moved to the front; a and b (case / slash only) unchanged; d removed; e added.
        assert!(kinds.contains(&(Moved, r"C:\c")));
        assert!(kinds.contains(&(Same, r"C:\a")));
        assert!(kinds.contains(&(Same, r"C:\B\")));
        assert!(kinds.contains(&(Removed, r"C:\d")));
        assert!(kinds.contains(&(Added, r"C:\e")));
        assert_eq!(d.len(), 5, "nothing listed twice: {kinds:?}");
        // The new order is kept for everything that stays.
        let kept: Vec<&str> = kinds.iter().filter(|k| k.0 != Removed).map(|k| k.1).collect();
        assert_eq!(kept, vec![r"C:\c", r"C:\a", r"C:\B\", r"C:\e"]);
        assert!(path_diff(&old, &old).iter().all(|(k, _)| *k == Same));
        assert_eq!(path_diff(&[], &s(&["x"])), vec![(Added, "x".to_string())]);
        assert_eq!(path_diff(&s(&["x"]), &[]), vec![(Removed, "x".to_string())]);
    }
}
