//! Terminal, native. Each tab is a shell in a ConPTY (portable-pty); its output goes through a
//! VT parser (vt100) and the character grid is drawn by egui. No xterm.js, no WebSocket.
//!
//! Shells: PowerShell 7, Windows PowerShell, Command Prompt, Git Bash, WSL (whichever exist).
//! Keys: Ctrl+C copies when text is selected and interrupts otherwise, Ctrl+V pastes,
//! Ctrl+Shift+C / Ctrl+Shift+V always copy / paste, Shift+PageUp/PageDown and the wheel scroll back.

use crate::theme::Palette;
use eframe::egui::{self, Color32, RichText};
use portable_pty::{native_pty_system, Child, CommandBuilder, MasterPty, PtySize};
use std::io::{Read, Write};
use std::num::NonZeroU16;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

#[derive(Clone)]
struct Profile {
    id: &'static str,
    name: String,
    exe: String,
    args: Vec<String>,
}

fn on_path(exe: &str) -> Option<PathBuf> {
    std::env::var_os("PATH").and_then(|p| std::env::split_paths(&p).map(|d| d.join(exe)).find(|f| f.is_file()))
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
        let mut dirs: Vec<PathBuf> = std::env::var_os("PATH").map(|p| std::env::split_paths(&p).collect()).unwrap_or_default();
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
        v.push(Profile { id: "pwsh", name: "PowerShell 7".into(), exe: p.to_string_lossy().into_owned(), args: vec!["-NoLogo".into()] });
    }
    v.push(Profile { id: "powershell", name: "Windows PowerShell".into(), exe: "powershell.exe".into(), args: vec!["-NoLogo".into()] });
    v.push(Profile { id: "cmd", name: "Command Prompt".into(), exe: "cmd.exe".into(), args: vec![] });
    let bash = [r"C:\Program Files\Git\bin\bash.exe", r"C:\Program Files (x86)\Git\bin\bash.exe"].iter().map(PathBuf::from).find(|p| p.is_file());
    if let Some(b) = bash {
        v.push(Profile { id: "gitbash", name: "Git Bash".into(), exe: b.to_string_lossy().into_owned(), args: vec!["--login".into(), "-i".into()] });
    }
    let wsl = PathBuf::from(std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into())).join(r"System32\wsl.exe");
    if wsl.is_file() {
        v.push(Profile { id: "wsl", name: "WSL".into(), exe: wsl.to_string_lossy().into_owned(), args: vec![] });
    }
    v
}

/// PowerShell shell integration, run after the user's profile: wraps `prompt` to send
/// D (exit code of the last command), the folder (OSC 9;9), A (prompt start) and B (input
/// start), and wraps PSReadLine's `PSConsoleHostReadLine` to send C with the command line.
const PS_HOOK: &str = r#"
Import-Module PSReadLine -ErrorAction SilentlyContinue
$global:__dsPrompt = $function:prompt
function global:prompt {
  $ok = $global:?
  $code = if ($ok) { 0 } elseif ($global:LASTEXITCODE) { $global:LASTEXITCODE } else { 1 }
  $e = [char]27; $b = [char]7
  $loc = $executionContext.SessionState.Path.CurrentLocation
  $cwd = if ($loc.Provider.Name -eq 'FileSystem') { "$e]9;9;$($loc.ProviderPath)$b" } else { '' }
  $p = if ($global:__dsPrompt) { & $global:__dsPrompt } else { "PS $loc> " }
  "$e]133;D;$code$b$cwd$e]133;A$b$p$e]133;B$b"
}
if (Test-Path Function:\PSConsoleHostReadLine) {
  $global:__dsRead = $function:PSConsoleHostReadLine
  function global:PSConsoleHostReadLine {
    $line = & $global:__dsRead
    $enc = [Convert]::ToBase64String([Text.Encoding]::UTF8.GetBytes([string]$line))
    [Console]::Write("$([char]27)]133;C;$enc$([char]7)")
    $line
  }
}
"#;

/// Git Bash shell integration: what a login shell would read, then D (exit code), the folder,
/// A / B around PS1 and C with the command line (from PS0, base64).
const BASH_HOOK: &str = r#"
[ -f /etc/profile ] && . /etc/profile
if [ -f ~/.bash_profile ]; then . ~/.bash_profile; elif [ -f ~/.bash_login ]; then . ~/.bash_login; elif [ -f ~/.profile ]; then . ~/.profile; elif [ -f ~/.bashrc ]; then . ~/.bashrc; fi
__ds_prompt() {
  local c=$?
  printf '\e]133;D;%s\a\e]9;9;%s\a' "$c" "$(cygpath -w "$PWD" 2>/dev/null || pwd)"
  case "$PS1" in *'133;A'*) ;; *) PS1='\[\e]133;A\a\]'"$PS1"'\[\e]133;B\a\]' ;; esac
}
__ds_cmd() {
  local l
  l=$(HISTTIMEFORMAT= builtin history 1 | sed 's/^ *[0-9]* *//')
  printf '\e]133;C;%s\a' "$(printf '%s' "$l" | base64 -w0 2>/dev/null)"
}
PROMPT_COMMAND="__ds_prompt${PROMPT_COMMAND:+;$PROMPT_COMMAND}"
PS0='$(__ds_cmd)'
"#;

/// Writes the Git Bash rc file to the data folder; its path with forward slashes.
fn bash_hook_file() -> Option<String> {
    let p = devsuite_server::default_data_dir().join("bash-integration.sh");
    let text = BASH_HOOK.replace("\r\n", "\n");
    if std::fs::read_to_string(&p).ok().as_deref() != Some(text.as_str()) {
        std::fs::write(&p, text).ok()?;
    }
    Some(p.to_string_lossy().replace('\\', "/"))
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
    /// Scrollback length at the last mark, to notice a clear (cls drops the scrollback).
    last_sb: usize,
    /// The shell sends C with the command line (our PowerShell hook does); otherwise the
    /// command is read off the grid when Enter is pressed.
    has_c: bool,
    /// Working folder reported by the shell (OSC 9;9 or OSC 7).
    cwd: Option<PathBuf>,
    /// A command finished and the tab was not looked at since: Some(success).
    unseen: Option<bool>,
    /// A long command (10 s or more) just finished: (command, success, time), for a toast.
    note: Option<(String, bool, std::time::Duration)>,
}

/// One command: its prompt, what was typed, its output and how it ended. Lines are absolute.
#[derive(Clone, Debug, Default)]
struct Block {
    prompt: usize,
    /// Where typing starts (line, column), from mark B.
    input: Option<(usize, u16)>,
    cmd: String,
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
    fn started(&mut self, line: usize, cmd: String) {
        let Some(b) = self.blocks.last_mut().filter(|b| b.start.is_none() && b.end.is_none()) else { return };
        let cmd = cmd.trim().to_string();
        if cmd.is_empty() {
            return;
        }
        b.cmd = cmd;
        b.start = Some((line, std::time::Instant::now()));
    }

    fn mark(&mut self, s: &vt100::Screen, kind: u8, arg: Option<&[u8]>) {
        let sb = s.scrollback_len();
        if sb < self.last_sb && sb < s.scrollback_capacity() {
            self.blocks.clear();
        }
        self.last_sb = sb;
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
            b'C' => {
                self.has_c = true;
                let cmd = arg.and_then(|a| base64::Engine::decode(&base64::engine::general_purpose::STANDARD, a).ok()).map(|v| String::from_utf8_lossy(&v).into_owned()).unwrap_or_default();
                self.started(line, cmd);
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

    /// First absolute line on screen now.
    fn top(&self, s: &vt100::Screen) -> usize {
        self.dropped + s.scrollback_len() - s.scrollback().min(s.scrollback_len())
    }
}

impl vt100::Callbacks for Cb {
    fn set_window_title(&mut self, _: &mut vt100::Screen, title: &[u8]) {
        self.title = String::from_utf8_lossy(title).into_owned();
    }

    fn unhandled_osc(&mut self, screen: &mut vt100::Screen, params: &[&[u8]]) {
        match params {
            [b"133", k, rest @ ..] if !k.is_empty() => self.mark(screen, k[0], rest.first().copied()),
            [b"9", b"9", path, ..] => {
                let p = String::from_utf8_lossy(path).trim_matches('"').to_string();
                if !p.is_empty() {
                    self.cwd = Some(PathBuf::from(p));
                }
            }
            [b"7", url, ..] => {
                // file://host/C:/path
                let u = String::from_utf8_lossy(url);
                if let Some(rest) = u.strip_prefix("file://") {
                    let path = rest.find('/').map(|i| &rest[i + 1..]).unwrap_or("");
                    if path.len() > 1 && path.as_bytes()[1] == b':' {
                        self.cwd = Some(PathBuf::from(path.replace("%20", " ")));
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
    child: Box<dyn Child + Send + Sync>,
    done: Arc<AtomicBool>,
    size: (u16, u16),
    /// Selection in visible-screen cells: (anchor, head) as (row, col).
    sel: Option<((u16, u16), (u16, u16))>,
    id: u64,
}

impl Session {
    fn spawn(ctx: &egui::Context, profile: &Profile, cwd: &Path, size: (u16, u16), id: u64) -> Result<Self, String> {
        let pair = native_pty_system().openpty(PtySize { rows: size.0, cols: size.1, pixel_width: 0, pixel_height: 0 }).map_err(|e| e.to_string())?;
        let mut cmd = CommandBuilder::new(&profile.exe);
        // Git Bash runs our rc file, which loads the usual login files and then the hook.
        let bash_rc = if profile.id == "gitbash" { bash_hook_file() } else { None };
        match &bash_rc {
            Some(rc) => {
                cmd.args(["--rcfile", rc.as_str(), "-i"]);
            }
            None => {
                cmd.args(&profile.args);
            }
        }
        cmd.cwd(cwd);
        cmd.env("TERM", "xterm-256color");
        cmd.env("COLORTERM", "truecolor");
        // Shell integration: marks around the prompt and the command so the output can be
        // split into command blocks (exit code, time, copy, rerun).
        match profile.id {
            "pwsh" | "powershell" => {
                let utf16: Vec<u8> = PS_HOOK.encode_utf16().flat_map(|u| u.to_le_bytes()).collect();
                cmd.args(["-NoExit", "-EncodedCommand", &base64::Engine::encode(&base64::engine::general_purpose::STANDARD, utf16)]);
            }
            "cmd" => {
                cmd.env("PROMPT", "$E]133;A$E\\$E]9;9;$P$E\\$P$G$E]133;B$E\\");
            }
            _ => {}
        }
        let child = pair.slave.spawn_command(cmd).map_err(|e| e.to_string())?;
        drop(pair.slave);
        let mut reader = pair.master.try_clone_reader().map_err(|e| e.to_string())?;
        let writer: Arc<Mutex<Box<dyn Write + Send>>> = Arc::new(Mutex::new(pair.master.take_writer().map_err(|e| e.to_string())?));
        let parser = Arc::new(Mutex::new(vt100::Parser::new_with_callbacks(nz(size.0), nz(size.1), 5000, Cb::default())));
        let done = Arc::new(AtomicBool::new(false));
        {
            let (parser, done, ctx, writer) = (parser.clone(), done.clone(), ctx.clone(), writer.clone());
            std::thread::Builder::new()
                .name("pty-read".into())
                .spawn(move || {
                    let mut buf = vec![0u8; 64 * 1024];
                    loop {
                        match reader.read(&mut buf) {
                            Ok(0) | Err(_) => break,
                            Ok(n) => {
                                let replies = {
                                    let mut p = parser.lock().unwrap();
                                    p.process(&buf[..n]);
                                    std::mem::take(&mut p.callbacks_mut().replies)
                                };
                                if !replies.is_empty() {
                                    let mut w = writer.lock().unwrap();
                                    let _ = w.write_all(&replies);
                                    let _ = w.flush();
                                }
                                ctx.request_repaint();
                            }
                        }
                    }
                    done.store(true, Ordering::SeqCst);
                    ctx.request_repaint();
                })
                .map_err(|e| e.to_string())?;
        }
        Ok(Self { profile: profile.clone(), cwd: cwd.to_path_buf(), parser, writer, master: pair.master, child, done, size, sel: None, id })
    }

    fn send(&mut self, b: &[u8]) {
        let mut w = self.writer.lock().unwrap();
        let _ = w.write_all(b);
        let _ = w.flush();
    }

    fn paste(&mut self, text: &str) {
        let text = text.replace("\r\n", "\r").replace('\n', "\r");
        let bracketed = self.parser.lock().unwrap().screen().bracketed_paste();
        if bracketed {
            self.send(b"\x1b[200~");
        }
        self.send(text.as_bytes());
        if bracketed {
            self.send(b"\x1b[201~");
        }
    }

    fn resize(&mut self, rows: u16, cols: u16) {
        if (rows, cols) != self.size && rows > 1 && cols > 1 {
            self.size = (rows, cols);
            self.parser.lock().unwrap().screen_mut().set_size(nz(rows), nz(cols));
            let _ = self.master.resize(PtySize { rows, cols, pixel_width: 0, pixel_height: 0 });
            self.sel = None;
        }
    }

    fn title(&self) -> String {
        if self.profile.id == "agent" {
            return self.profile.name.clone();
        }
        let t = self.parser.lock().unwrap().callbacks().title.clone();
        let t = t.trim();
        if t.is_empty() {
            self.profile.name.to_string()
        } else {
            // Shells often put the full exe path in the title.
            t.rsplit(['\\', '/']).next().unwrap_or(t).to_string()
        }
    }

    /// The folder the shell is in now (reported by the prompt), else the one it started in.
    fn cur_dir(&self) -> PathBuf {
        self.parser.lock().unwrap().callbacks().cwd.clone().filter(|d| d.is_dir()).unwrap_or_else(|| self.cwd.clone())
    }

    fn selected_text(&self) -> Option<String> {
        let (a, b) = self.sel?;
        let (s, e) = if a <= b { (a, b) } else { (b, a) };
        if s == e {
            return None;
        }
        let p = self.parser.lock().unwrap();
        Some(p.screen().contents_between(s.0, s.1, e.0, e.1 + 1)).filter(|t| !t.is_empty())
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        let _ = self.child.kill();
    }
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
    /// Saved SSH connections, and the add / edit form.
    ssh: Vec<SshHost>,
    ssh_form: Option<(Option<usize>, SshHost)>,
}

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
                if !h.contains(['*', '?', '!']) && !v.iter().any(|x| x == h) {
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
    hits: Vec<usize>,
    cur: usize,
    focus: bool,
    searched: Option<(String, bool, u64)>,
}

impl Terminal {
    pub fn new() -> Self {
        let s: Option<Saved> = std::fs::read_to_string(saved_path()).ok().and_then(|t| serde_json::from_str(t.trim_start_matches('\u{feff}')).ok());
        let profiles = profiles();
        let ssh = s.as_ref().map(|s| s.ssh.clone()).unwrap_or_default();
        let default_profile = std::env::var("DEVSUITE_NATIVE_TERM_PROFILE").ok().or_else(|| s.as_ref().map(|s| s.profile.clone())).filter(|id| profiles.iter().any(|p| p.id == id)).unwrap_or_else(|| profiles[0].id.to_string());
        Self {
            tabs: vec![],
            active: 0,
            profiles,
            font: s.map(|s| s.font).unwrap_or(13.5).clamp(9.0, 28.0),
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
            ssh_form: std::env::var("DEVSUITE_NATIVE_TERM_SSHFORM").ok().map(|_| (None, SshHost { port: 22, ..Default::default() })),
            ssh,
        }
    }

    /// A terminal for Code's bottom panel, starting in `dir`.
    pub fn embedded(dir: PathBuf) -> Self {
        let mut t = Self::new();
        t.embedded = Some(dir);
        t.next_id = 1 << 20;
        t.demo = None;
        t
    }

    pub fn is_empty(&self) -> bool {
        self.tabs.is_empty()
    }

    pub fn close_active(&mut self) {
        if !self.tabs.is_empty() {
            self.tabs.remove(self.active.min(self.tabs.len() - 1));
            self.active = self.active.min(self.tabs.len().saturating_sub(1));
        }
    }

    fn persist(&self) {
        // A screenshot run never writes the user's settings.
        if std::env::var_os("DEVSUITE_NATIVE_SHOT").is_some() {
            return;
        }
        if self.embedded.is_some() && self.ssh.is_empty() {
            // Code's panel terminal never wipes the saved SSH list.
            if let Some(old) = std::fs::read_to_string(saved_path()).ok().and_then(|t| serde_json::from_str::<Saved>(t.trim_start_matches('\u{feff}')).ok()) {
                if !old.ssh.is_empty() {
                    return;
                }
            }
        }
        let s = Saved { font: self.font, profile: self.default_profile.clone(), ssh: self.ssh.clone(), colors: colors() };
        if let Ok(t) = serde_json::to_string(&s) {
            let _ = std::fs::write(saved_path(), t);
        }
    }

    /// Opens a new tab in `dir` (used by "Open terminal here" in other tools).
    pub fn open_in(&mut self, ctx: &egui::Context, dir: &Path) {
        let id = self.default_profile.clone();
        self.new_tab(ctx, &id, dir.to_path_buf());
    }

    fn new_tab(&mut self, ctx: &egui::Context, profile_id: &str, cwd: PathBuf) {
        let Some(p) = self.profiles.iter().find(|p| p.id == profile_id).or(self.profiles.first()).cloned() else { return };
        self.spawn_profile(ctx, p, cwd);
    }

    /// Opens an ssh session in a new tab (from the Linux tool). The password, if any, is typed
    /// by the user in the terminal.
    pub fn open_ssh(&mut self, ctx: &egui::Context, title: String, args: Vec<String>) {
        let exe = on_path("ssh.exe").map(|p| p.to_string_lossy().into_owned()).unwrap_or_else(|| {
            PathBuf::from(std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into())).join(r"System32\OpenSSH\ssh.exe").to_string_lossy().into_owned()
        });
        let p = Profile { id: "ssh", name: title, exe, args };
        self.spawn_profile(ctx, p, Self::home());
    }

    fn spawn_profile(&mut self, ctx: &egui::Context, p: Profile, cwd: PathBuf) {
        let size = self.tabs.get(self.active).map(|t| t.size).unwrap_or((30, 100));
        match Session::spawn(ctx, &p, &cwd, size, self.next_id) {
            Ok(s) => {
                self.next_id += 1;
                self.tabs.push(s);
                self.active = self.tabs.len() - 1;
                self.error = None;
                self.want_focus = true;
            }
            Err(e) => self.error = Some(crate::i18n::tf(format!("Không mở được {}: {e}", p.name))),
        }
    }

    fn home() -> PathBuf {
        dirs::home_dir().unwrap_or_else(|| PathBuf::from("C:\\"))
    }

    pub fn ui(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let ctx = ui.ctx().clone();
        if self.tabs.is_empty() && self.error.is_none() {
            let id = self.default_profile.clone();
            let dir = self.embedded.clone().unwrap_or_else(Self::home);
            self.new_tab(&ctx, &id, dir);
        }
        // Long commands that finished: a toast when the tab or the window was not in view.
        let window_focused = ctx.input(|i| i.focused);
        for (i, t) in self.tabs.iter().enumerate() {
            let mut g = t.parser.lock().unwrap();
            let cb = g.callbacks_mut();
            if let Some((cmd, ok, d)) = cb.note.take() {
                if i != self.active || !window_focused {
                    let cmd: String = if cmd.chars().count() > 40 { cmd.chars().take(39).chain(['…']).collect() } else { cmd };
                    let kind = if ok { crate::kit::Kind::Ok } else { crate::kit::Kind::Error };
                    let what = if ok { crate::i18n::t("xong") } else { crate::i18n::t("lỗi") };
                    crate::kit::toast(&ctx, kind, format!("{cmd} — {what} ({})", fmt_took(d)));
                }
            }
            if i == self.active {
                cb.unseen = None;
            }
        }
        self.toolbar(ui, p, &ctx);
        if let Some(e) = &self.error {
            ui.label(RichText::new(e).color(Color32::from_rgb(0xcf, 0x22, 0x2e)));
        }
        if self.tabs.is_empty() {
            return;
        }
        self.active = self.active.min(self.tabs.len() - 1);
        if let Some(cmd) = self.demo.take() {
            let t = &mut self.tabs[self.active];
            t.send(format!("{cmd}\r").as_bytes());
        }
        if ui.input_mut(|i| i.consume_key(egui::Modifiers::CTRL | egui::Modifiers::SHIFT, egui::Key::F)) {
            let f = self.find.get_or_insert_with(Find::default);
            f.focus = true;
            f.searched = None;
        }
        self.find_bar(ui, p);
        let rect = ui.available_rect_before_wrap();
        ui.allocate_rect(rect, egui::Sense::hover());
        let want_focus = std::mem::take(&mut self.want_focus);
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
        let pair = self.split.filter(|s| s.0 == act_id || s.1 == act_id).and_then(|s| Some((pos(&self.tabs, s.0)?, pos(&self.tabs, s.1)?, s.2)));
        let panes: Vec<(usize, egui::Rect)> = match pair {
            Some((ia, ib, side)) => {
                let gap = 3.0;
                let (r1, r2) = if side {
                    let m = rect.center().x;
                    (egui::Rect::from_min_max(rect.min, egui::pos2(m - gap, rect.bottom())), egui::Rect::from_min_max(egui::pos2(m + gap, rect.top()), rect.max))
                } else {
                    let m = rect.center().y;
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
            let (rs, foc) = self.pane(ui, p, &ctx, i, r, want_focus && i == cur);
            if rs {
                restart_idx = Some(i);
            }
            if foc {
                focus_idx = Some(i);
            }
            if split_on && i == cur {
                ui.painter().hline(r.x_range(), r.top() + 1.0, egui::Stroke::new(2.0, p.accent));
            }
        }
        if let Some(i) = focus_idx {
            self.active = i;
        }
        if let Some(i) = restart_idx {
            let t = self.tabs.remove(i);
            let (prof, cwd, old) = (t.profile.clone(), t.cur_dir(), t.id);
            drop(t);
            self.spawn_profile(&ctx, prof, cwd);
            let s = self.tabs.pop().unwrap();
            let new_id = s.id;
            self.tabs.insert(i.min(self.tabs.len()), s);
            self.active = i.min(self.tabs.len() - 1);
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

    /// Splits the active tab: a new shell like it opens beside it (`side`) or below it.
    fn split_active(&mut self, ctx: &egui::Context, side: bool) {
        let Some(t) = self.tabs.get(self.active) else { return };
        let (old, prof, cwd) = (t.id, t.profile.clone(), t.cur_dir());
        if let Some(sp) = self.split.as_mut().filter(|s| s.0 == old || s.1 == old) {
            sp.2 = side;
            return;
        }
        let n = self.tabs.len();
        self.spawn_profile(ctx, prof, cwd);
        if self.tabs.len() > n {
            self.split = Some((old, self.tabs[self.active].id, side));
        }
    }

    /// One terminal: its grid in `rect`, mouse and keys. Returns (restart asked, has focus).
    fn pane(&mut self, ui: &mut egui::Ui, p: &Palette, ctx: &egui::Context, idx: usize, rect: egui::Rect, want_focus: bool) -> (bool, bool) {
        let ctx = ctx.clone();
        // The pane has its own colors: everything in it uses this palette.
        let tp = colors().palette(p);
        let p = &tp;
        let (bg, fg) = (p.bg, p.fg);
        ui.painter().rect_filled(rect, 0.0, bg);
        let font = egui::FontId::monospace(self.font);
        let (cw, rh) = ui.fonts_mut(|f| (f.glyph_width(&font, 'M'), f.row_height(&font)));
        let pad = egui::vec2(14.0, 10.0);
        let area = rect.shrink2(pad);
        let rows = ((area.height() / rh).floor() as u16).max(2);
        let cols = ((area.width() / cw).floor() as u16).max(10);
        {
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
            // Mouse selection.
            if resp.drag_started() {
                if let Some(pos) = resp.interact_pointer_pos() {
                    let c = cell_at(pos);
                    t.sel = Some((c, c));
                }
            } else if resp.dragged() {
                if let (Some(pos), Some(s)) = (resp.interact_pointer_pos(), t.sel.as_mut()) {
                    s.1 = cell_at(pos);
                }
            } else if resp.clicked() {
                t.sel = None;
            }
            if resp.double_clicked() {
                if let Some(pos) = resp.interact_pointer_pos() {
                    let (r, c) = cell_at(pos);
                    let p = t.parser.lock().unwrap();
                    let s = p.screen();
                    let word = |c: u16| s.cell(r, c).map(|x| x.contents()).is_some_and(|x| !x.is_empty() && !x.chars().all(char::is_whitespace));
                    if word(c) {
                        let (mut a, mut b) = (c, c);
                        while a > 0 && word(a - 1) {
                            a -= 1;
                        }
                        while b + 1 < cols && word(b + 1) {
                            b += 1;
                        }
                        drop(p);
                        t.sel = Some(((r, a), (r, b)));
                    }
                }
            }
            if resp.secondary_clicked() {
                // Right click: copy the selection, or paste when there is none (like Windows Terminal).
                match t.selected_text() {
                    Some(s) => {
                        ctx.copy_text(s);
                        t.sel = None;
                    }
                    None => ui.ctx().send_viewport_cmd(egui::ViewportCommand::RequestPaste),
                }
            }
            // Wheel: scrollback, or arrow keys in full-screen apps (less, vim, htop).
            if resp.hovered() {
                let dy = ui.input(|i| i.smooth_scroll_delta.y);
                if dy.abs() > 0.5 {
                    let lines = (dy / rh).round() as i32;
                    if lines != 0 {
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
            if focused {
                // Jump between commands: Ctrl+Shift+Up / Down.
                for (k, up) in [(egui::Key::ArrowUp, true), (egui::Key::ArrowDown, false)] {
                    if ui.input_mut(|i| i.consume_key(egui::Modifiers::CTRL | egui::Modifiers::SHIFT, k)) {
                        jump_block(t, up);
                    }
                }
                keyboard(ui, t, &ctx);
            }
            // Draw.
            let mut block_act = None;
            let done = t.done.load(Ordering::SeqCst);
            let sel = t.sel.map(|(a, b)| if a <= b { (a, b) } else { (b, a) });
            {
                let guard = t.parser.lock().unwrap();
                let s = guard.screen();
                draw_grid(ui, s, area, cw, rh, &font, ansi_colors(p.dark), fg, bg, sel, p.sel);
                if let Some(f) = self.find.as_ref().filter(|f| !f.query.is_empty() && !f.hits.is_empty()) {
                    // Highlight the matches on screen; the current one stronger.
                    let first = line_of_top(s);
                    let (rows_n, cols_n) = s.size();
                    let needle = if f.case { f.query.clone() } else { f.query.to_lowercase() };
                    for (r, text) in s.rows(0, cols_n.get()).enumerate().take(rows_n.get() as usize) {
                        let line = first + r;
                        if f.hits.binary_search(&line).is_err() {
                            continue;
                        }
                        let hay = if f.case { text.clone() } else { text.to_lowercase() };
                        let current = f.hits.get(f.cur) == Some(&line);
                        let mut from = 0;
                        while let Some(i) = hay[from..].find(&needle) {
                            let col = hay[..from + i].chars().count();
                            let w = needle.chars().count();
                            let rr = egui::Rect::from_min_size(egui::pos2(area.left() + col as f32 * cw, area.top() + r as f32 * rh), egui::vec2(w as f32 * cw, rh));
                            ui.painter().rect_filled(rr, 2.0, Color32::from_rgba_unmultiplied(0xf2, 0xc0, 0x37, if current { 150 } else { 70 }));
                            from += i + needle.len().max(1);
                        }
                    }
                }
                if !s.alternate_screen() {
                    block_act = blocks_overlay(ui, p, s, guard.callbacks(), area, cw, rh, t.id);
                }
                let (cr, cc) = s.cursor_position();
                if !s.hide_cursor() && s.scrollback() == 0 && !done {
                    let r = egui::Rect::from_min_size(egui::pos2(area.left() + cc as f32 * cw, area.top() + cr as f32 * rh), egui::vec2(cw, rh));
                    let blink = (ui.input(|i| i.time) * 1.9) as i64 % 2 == 0;
                    if focused {
                        if blink {
                            ui.painter().rect_filled(r, 1.0, fg.gamma_multiply(0.75));
                            if let Some(ch) = s.cell(cr, cc).map(|c| c.contents().to_string()).filter(|c| !c.is_empty()) {
                                ui.painter().text(r.left_top(), egui::Align2::LEFT_TOP, ch, font.clone(), bg);
                            }
                        }
                        ctx.request_repaint_after(std::time::Duration::from_millis(530));
                    } else {
                        ui.painter().rect_stroke(r, 1.0, egui::Stroke::new(1.0, fg.gamma_multiply(0.6)), egui::StrokeKind::Inside);
                    }
                }
                if s.scrollback() > 0 {
                    let label = crate::i18n::tf(format!("↑ lùi {} dòng", s.scrollback()));
                    let at = egui::pos2(rect.right() - 16.0, rect.top() + 12.0);
                    let galley = ui.painter().layout_no_wrap(label, egui::FontId::proportional(12.0), Color32::WHITE);
                    let r = egui::Rect::from_min_size(at - egui::vec2(galley.size().x + 16.0, 0.0), galley.size() + egui::vec2(16.0, 8.0));
                    ui.painter().rect_filled(r, 6.0, Color32::from_black_alpha(170));
                    ui.painter().galley(r.min + egui::vec2(8.0, 4.0), galley, Color32::WHITE);
                }
            }
            // Links: URLs and file paths (path:line:col) under the pointer; Ctrl+click opens.
            if let Some(h) = ui.input(|i| i.pointer.hover_pos()).filter(|h| area.contains(*h)) {
                let (r, c) = cell_at(h);
                let row_text = {
                    let g = t.parser.lock().unwrap();
                    if g.screen().alternate_screen() { None } else { g.screen().rows(0, cols).nth(r as usize) }
                };
                if let Some(link) = row_text.and_then(|line| link_at(&line, c as usize, &t.cur_dir())) {
                    let ctrl = ui.input(|i| i.modifiers.command);
                    let y = area.top() + (r as f32 + 1.0) * rh - 1.5;
                    let x0 = area.left() + link.0 as f32 * cw;
                    let x1 = area.left() + link.1 as f32 * cw;
                    let col = if ctrl { p.accent } else { p.fg3 };
                    ui.painter().hline(x0..=x1, y, egui::Stroke::new(1.0, col));
                    if ctrl {
                        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                    }
                    let tip = match &link.2 {
                        Link::Url(_) => crate::i18n::t("Ctrl+bấm để mở trong trình duyệt"),
                        Link::File(..) => crate::i18n::t("Ctrl+bấm để mở trong Code"),
                    };
                    let resp = resp.clone().on_hover_text_at_pointer(tip);
                    if ctrl && resp.clicked() {
                        match link.2 {
                            Link::Url(u) => { ctx.open_url(egui::OpenUrl::new_tab(u)); }
                            Link::File(pth, l, cc) => { ctx.data_mut(|d| d.insert_temp(egui::Id::NULL.with("open-in-code"), (pth, l, cc))); }
                        }
                    }
                }
            }
            match block_act {
                Some(BlockAct::CopyCmd(c)) => {
                    ctx.copy_text(c);
                    crate::kit::toast(&ctx, crate::kit::Kind::Ok, crate::i18n::t("Đã chép lệnh"));
                }
                Some(BlockAct::CopyOut(i)) => {
                    let text = block_output(t, i);
                    let n = text.lines().count();
                    ctx.copy_text(text);
                    crate::kit::toast(&ctx, crate::kit::Kind::Ok, crate::i18n::tf(format!("Đã chép {n} dòng output")));
                }
                Some(BlockAct::Rerun(c)) => {
                    scroll_to_bottom(t);
                    t.paste(&c);
                    t.send(b"\r");
                    resp.request_focus();
                }
                Some(BlockAct::Show(i)) => select_block(t, i),
                None => {}
            }
            let mut restart = false;
            if done {
                let r = egui::Rect::from_center_size(egui::pos2(rect.center().x, rect.bottom() - 40.0), egui::vec2(360.0, 40.0));
                let mut child = ui.new_child(egui::UiBuilder::new().max_rect(r));
                egui::Frame::new().fill(p.bg2).stroke(egui::Stroke::new(1.0, p.border)).corner_radius(8).inner_margin(egui::Margin::symmetric(12, 6)).show(&mut child, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(crate::i18n::t("Tiến trình đã kết thúc.")).color(p.fg2));
                        if ui.button(crate::i18n::t("Chạy lại")).clicked() {
                            restart = true;
                        }
                    });
                });
            }
            (restart, focused)
        }
    }

    /// The find bar over the output: matching lines, previous/next (Enter, Shift+Enter), case.
    fn find_bar(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let Some(t) = self.tabs.get(self.active) else { return };
        let Some(f) = self.find.as_mut() else { return };
        let mut close = false;
        let mut step: i32 = 0;
        crate::kit::toolbar_frame(p).show(ui, |ui| {
            ui.horizontal(|ui| {
                crate::icons::show(ui, "search", 14.0, p.fg3);
                let r = ui.add(egui::TextEdit::singleline(&mut f.query).hint_text(crate::i18n::t("Tìm trong output")).desired_width(260.0));
                if std::mem::take(&mut f.focus) {
                    r.request_focus();
                }
                if r.has_focus() {
                    let (enter, shift, esc) = ui.input(|i| (i.key_pressed(egui::Key::Enter), i.modifiers.shift, i.key_pressed(egui::Key::Escape)));
                    if enter {
                        step = if shift { -1 } else { 1 };
                        r.request_focus();
                    }
                    if esc {
                        close = true;
                    }
                } else if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    step = if ui.input(|i| i.modifiers.shift) { -1 } else { 1 };
                    r.request_focus();
                }
                if crate::kit::icon_btn_on(ui, p, "filter", crate::i18n::t("Phân biệt hoa/thường"), f.case).clicked() {
                    f.case = !f.case;
                }
                let label = if f.query.is_empty() { String::new() } else if f.hits.is_empty() { crate::i18n::t("Không có kết quả").into() } else { format!("{} / {}", f.cur + 1, f.hits.len()) };
                ui.label(RichText::new(label).size(12.0).color(p.fg2));
                if crate::kit::icon_btn(ui, p, "chevron-down", crate::i18n::t("Kết quả sau (Enter)")).clicked() {
                    step = 1;
                }
                if crate::kit::icon_btn(ui, p, "collapse", crate::i18n::t("Kết quả trước (Shift+Enter)")).clicked() {
                    step = -1;
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if crate::kit::icon_btn(ui, p, "x", crate::i18n::t("Đóng (Esc)")).clicked() {
                        close = true;
                    }
                });
            });
        });
        if close {
            self.find = None;
            self.want_focus = true;
            let mut g = t.parser.lock().unwrap();
            g.screen_mut().set_scrollback(0);
            return;
        }
        // Search again when the query changes or new output arrived.
        let mut g = t.parser.lock().unwrap();
        let max = max_scrollback(&mut g);
        TOTAL_SB.store(max, Ordering::Relaxed);
        let stamp = (g.screen().contents().len() + max) as u64;
        let key = (f.query.clone(), f.case, stamp);
        if f.searched.as_ref() != Some(&key) {
            let lines = all_lines(&mut g);
            let needle = if f.case { f.query.clone() } else { f.query.to_lowercase() };
            let new_query = f.hits.is_empty() || f.searched.as_ref().is_none_or(|k| k.0 != f.query || k.1 != f.case);
            f.hits = if needle.is_empty() { vec![] } else { lines.iter().enumerate().filter(|(_, l)| if f.case { l.contains(&needle) } else { l.to_lowercase().contains(&needle) }).map(|(i, _)| i).collect() };
            f.searched = Some(key);
            if new_query && !f.hits.is_empty() {
                // Start from the newest match, like a terminal's search.
                f.cur = f.hits.len() - 1;
                step = 0;
                reveal(&mut g, f.hits[f.cur]);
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
        let mut close = None;
        let mut new: Option<String> = None;
        let mut launch: Option<(&str, &str)> = None;
        let (mut ssh_open, mut ssh_edit, mut ssh_del) = (None::<(String, Vec<String>)>, None, None::<usize>);
        let mut split: Option<Option<bool>> = None;
        let mut hist_act: Option<BlockAct> = None;
        // Tab strip like the WebView app's: flat tabs, the active one in the terminal's colour.
        egui::Frame::new().fill(p.panel).inner_margin(egui::Margin { left: 8, right: 10, top: 6, bottom: 6 }).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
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
                    let title = t.title();
                    let title: String = if title.chars().count() > 26 { title.chars().take(25).chain(['…']).collect() } else { title };
                    let font = if on { egui::FontId::new(13.0, crate::theme::semibold()) } else { egui::FontId::proportional(13.0) };
                    // The active tab is a piece of the terminal: its colors.
                    let tp = colors().palette(p);
                    let tcol = if on { if done { tp.fg3 } else { tp.fg } } else if done { p.fg3 } else { p.fg2 };
                    let galley = ui.painter().layout_no_wrap(title, font, tcol);
                    let (rect, b) = ui.allocate_exact_size(egui::vec2(galley.size().x + 62.0, 30.0), egui::Sense::click());
                    let (h, _) = crate::kit::anim(ui, &b);
                    if on {
                        ui.painter().rect_filled(rect.translate(egui::vec2(0.0, 1.0)), 7.0, Color32::from_black_alpha(if p.dark { 50 } else { 14 }));
                        ui.painter().rect(rect, 7.0, tp.bg, egui::Stroke::new(1.0, if tp.dark == p.dark { p.border } else { tp.bg }), egui::StrokeKind::Inside);
                    } else if h > 0.0 {
                        ui.painter().rect_filled(rect, 7.0, p.bg3.gamma_multiply(h));
                    }
                    let ic = egui::Rect::from_center_size(egui::pos2(rect.left() + 17.0, rect.center().y), egui::vec2(15.0, 15.0));
                    crate::icons::paint(ui, ic, icon, 15.0, if on || agent { tint } else { crate::kit::mix(p.fg3, tint, h) });
                    let unseen = t.parser.lock().unwrap().callbacks().unseen;
                    if done {
                        ui.painter().circle_filled(egui::pos2(ic.right(), ic.bottom()), 3.0, p.fg3);
                    } else if let (false, Some(ok)) = (on, unseen) {
                        let c = egui::pos2(ic.right(), ic.bottom());
                        ui.painter().circle_filled(c, 4.5, p.panel);
                        ui.painter().circle_filled(c, 3.2, if ok { OK_GREEN } else { FAIL_RED });
                    }
                    ui.painter().galley(egui::pos2(rect.left() + 31.0, rect.center().y - galley.size().y / 2.0), galley, tcol);
                    let b = b.on_hover_text(format!("{} — {}", t.profile.name, t.cur_dir().display()));
                    if b.clicked() {
                        self.active = i;
                        self.want_focus = true;
                    }
                    if b.middle_clicked() {
                        close = Some(i);
                    }
                    let xr = egui::Rect::from_center_size(egui::pos2(rect.right() - 15.0, rect.center().y), egui::vec2(18.0, 18.0));
                    let xb = ui.interact(xr, egui::Id::NULL.with(("term-close", t.id)), egui::Sense::click());
                    if xb.hovered() {
                        ui.painter().rect_filled(xr, 5.0, crate::theme::bg4(p));
                    }
                    if on || b.hovered() || xb.hovered() {
                        crate::icons::paint(ui, xr, "x", 12.0, if xb.hovered() { p.fg } else { p.fg3 });
                    }
                    if xb.on_hover_text(crate::i18n::t("Đóng tab (Ctrl+Shift+W)")).clicked() {
                        close = Some(i);
                    }
                }
                ui.add_space(4.0);
                if crate::kit::icon_btn(ui, p, "plus", crate::i18n::t("Terminal mới (Ctrl+Shift+T)")).clicked() {
                    new = Some(self.default_profile.clone());
                }
                let more = crate::kit::icon_btn(ui, p, "chevron-down", crate::i18n::t("Chọn shell"));
                egui::Popup::menu(&more).show(|ui| {
                    ui.set_min_width(210.0);
                    for pr in &self.profiles {
                        let mark = if pr.id == self.default_profile { crate::i18n::t("  ✓ mặc định") } else { "" };
                        if ui.button(format!("{}{mark}", pr.name)).clicked() {
                            new = Some(pr.id.to_string());
                            ui.close();
                        }
                    }
                    ui.separator();
                    ui.label(RichText::new("SSH").size(11.5).color(p.fg3));
                    for (i, h) in self.ssh.iter().enumerate() {
                        let b = ui.button(format!("{}  ·  {}", h.name, h.target));
                        if b.clicked() {
                            ssh_open = Some((h.name.clone(), h.args()));
                            ui.close();
                        }
                        b.context_menu(|ui| {
                            if ui.button(crate::i18n::t("Sửa…")).clicked() {
                                ssh_edit = Some((Some(i), h.clone()));
                                ui.close();
                            }
                            if ui.button(crate::i18n::t("Xoá")).clicked() {
                                ssh_del = Some(i);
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
                    for pr in &self.profiles {
                        if ui.radio(pr.id == self.default_profile, pr.name.as_str()).clicked() {
                            self.default_profile = pr.id.to_string();
                            self.persist();
                        }
                    }
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if self.embedded.is_none() {
                        crate::kit::icon_btn(ui, p, "info", "").on_hover_text(crate::i18n::t("Ctrl+Shift+T tab mới · Ctrl+Shift+W đóng · Ctrl+= / Ctrl+- cỡ chữ · chuột phải: copy/dán"));
                    }
                    let cb = crate::kit::icon_btn(ui, p, "palette", crate::i18n::t("Màu Terminal"));
                    let mut picked: Option<Colors> = None;
                    if std::mem::take(&mut self.demo_colors) {
                        egui::Popup::open_id(ui.ctx(), egui::Popup::default_response_id(&cb));
                    }
                    egui::Popup::menu(&cb).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).show(|ui| {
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
                            ui.painter().rect(sw, 4.0, bg, egui::Stroke::new(1.0, p.border), egui::StrokeKind::Inside);
                            ui.painter().text(sw.center(), egui::Align2::CENTER_CENTER, ">_", egui::FontId::monospace(10.5), fg);
                            ui.painter().text(egui::pos2(sw.right() + 10.0, r.center().y), egui::Align2::LEFT_CENTER, name, egui::FontId::proportional(13.0), if on { p.accent } else { p.fg });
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
                    if let Some(c) = picked {
                        *colors_cell().lock().unwrap() = c;
                        self.persist();
                    }
                    if !self.tabs.is_empty() {
                        let sb = crate::kit::icon_btn(ui, p, "split", crate::i18n::t("Chia màn hình (Alt+Shift+D)"));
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
                        });
                    }
                    if let Some(t) = self.tabs.get_mut(self.active) {
                        if crate::kit::icon_btn(ui, p, "trash", crate::i18n::t("Xoá màn hình và lịch sử cuộn")).clicked() {
                            {
                                let mut g = t.parser.lock().unwrap();
                                g.screen_mut().clear_scrollback();
                                g.callbacks_mut().blocks.clear();
                            }
                            let cmd: &[u8] = if t.profile.id == "cmd" { b"cls\r" } else { b"clear\r" };
                            t.send(cmd);
                            self.want_focus = true;
                        }
                        if crate::kit::icon_btn(ui, p, "search", crate::i18n::t("Tìm trong output (Ctrl+Shift+F)")).clicked() {
                            self.find.get_or_insert_with(Find::default).focus = true;
                        }
                        // Commands run in this tab (shell integration), newest first.
                        let blocks: Vec<(usize, Block)> = t.parser.lock().unwrap().callbacks().blocks.iter().enumerate().filter(|(_, b)| b.start.is_some()).map(|(i, b)| (i, b.clone())).collect();
                        let hb = crate::kit::icon_btn(ui, p, "history", crate::i18n::t("Lệnh đã chạy (Ctrl+Shift+↑ / ↓ để nhảy giữa các lệnh)"));
                        egui::Popup::menu(&hb).show(|ui| {
                            ui.set_min_width(340.0);
                            ui.set_max_width(520.0);
                            if blocks.is_empty() {
                                ui.label(RichText::new(crate::i18n::t("Chưa có lệnh nào. PowerShell và Command Prompt tự đánh dấu từng lệnh.")).color(p.fg3));
                            }
                            egui::ScrollArea::vertical().max_height(420.0).show(ui, |ui| {
                                for (i, b) in blocks.iter().rev().take(60) {
                                    let i = *i;
                                    ui.horizontal(|ui| {
                                        let (r, _) = ui.allocate_exact_size(egui::vec2(10.0, 18.0), egui::Sense::hover());
                                        ui.painter().circle_filled(r.center(), 4.0, block_color(b, p));
                                        let cmd: String = if b.cmd.chars().count() > 60 { b.cmd.chars().take(59).chain(['…']).collect() } else { b.cmd.clone() };
                                        if ui.add(egui::Button::new(RichText::new(cmd).monospace()).frame(false)).on_hover_text(crate::i18n::t("Cuộn tới lệnh này")).clicked() {
                                            hist_act = Some(BlockAct::Show(i));
                                            ui.close();
                                        }
                                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                            if b.end.is_some() && ui.small_button("↻").on_hover_text(crate::i18n::t("Chạy lại")).clicked() {
                                                hist_act = Some(BlockAct::Rerun(b.cmd.clone()));
                                                ui.close();
                                            }
                                            if ui.small_button("⧉").on_hover_text(crate::i18n::t("Chép output")).clicked() {
                                                hist_act = Some(BlockAct::CopyOut(i));
                                                ui.close();
                                            }
                                            let info = match (b.took, b.exit) {
                                                (Some(d), Some(c)) if c != 0 => format!("exit {c} · {}", fmt_took(d)),
                                                (Some(d), _) => fmt_took(d),
                                                (None, _) => crate::i18n::t("đang chạy").to_string(),
                                            };
                                            ui.label(RichText::new(info).size(11.5).color(p.fg3));
                                        });
                                    });
                                }
                            });
                        });
                    }
                    // Quick launch for AI coding agents: each opens in a new tab, in the current tab's folder.
                    if !agents().is_empty() && self.embedded.is_none() {
                        crate::kit::tb_sep(ui, p);
                        for (cmd, label, rgb) in agents().iter().rev() {
                            if agent_btn(ui, p, label, Color32::from_rgb(rgb[0], rgb[1], rgb[2])).on_hover_text(crate::i18n::tf(format!("Mở {label} ({cmd}) trong tab mới"))).clicked() {
                                launch = Some((cmd, label));
                            }
                        }
                        ui.label(RichText::new("AI").size(11.0).family(crate::theme::semibold()).color(p.fg3));
                    }
                });
            });
        });
        if let (Some(a), Some(t)) = (hist_act, self.tabs.get_mut(self.active)) {
            match a {
                BlockAct::Show(i) => select_block(t, i),
                BlockAct::CopyOut(i) => {
                    let text = block_output(t, i);
                    let n = text.lines().count();
                    ctx.copy_text(text);
                    crate::kit::toast(ctx, crate::kit::Kind::Ok, crate::i18n::tf(format!("Đã chép {n} dòng output")));
                }
                BlockAct::Rerun(c) => {
                    scroll_to_bottom(t);
                    t.paste(&c);
                    t.send(b"\r");
                }
                BlockAct::CopyCmd(c) => ctx.copy_text(c),
            }
            self.want_focus = true;
        }
        let close_key = self.embedded.is_none() && ui.input(|i| i.modifiers.ctrl && i.modifiers.shift && i.key_pressed(egui::Key::W));
        if close_key && !self.tabs.is_empty() {
            close = Some(self.active);
        }
        let (shift_t, zoom_in, zoom_out) = ui.input(|i| {
            let cs = i.modifiers.ctrl && i.modifiers.shift;
            (cs && i.key_pressed(egui::Key::T), i.modifiers.ctrl && (i.key_pressed(egui::Key::Equals) || i.key_pressed(egui::Key::Plus)), i.modifiers.ctrl && i.key_pressed(egui::Key::Minus))
        });
        let (shift_t, zoom_in, zoom_out) = if self.embedded.is_some() { (false, false, false) } else { (shift_t, zoom_in, zoom_out) };
        if shift_t {
            new = Some(self.default_profile.clone());
        }
        if zoom_in || zoom_out {
            self.font = (self.font + if zoom_in { 1.0 } else { -1.0 }).clamp(9.0, 28.0);
            self.persist();
        }
        if let Some(i) = close {
            self.tabs.remove(i);
            self.active = self.active.min(self.tabs.len().saturating_sub(1));
            if self.tabs.is_empty() {
                self.error = Some(crate::i18n::t("Không có terminal nào đang mở. Bấm + để mở.").into());
            }
        }
        if let Some(id) = new {
            let cwd = self.tabs.get(self.active).map(|t| t.cur_dir()).unwrap_or_else(Self::home);
            self.new_tab(ctx, &id, cwd);
        }
        if let Some((cmd, label)) = launch {
            self.launch_agent(ctx, cmd, label);
        }
        if self.embedded.is_none() && ui.input_mut(|i| i.consume_key(egui::Modifiers::ALT | egui::Modifiers::SHIFT, egui::Key::D)) {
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
        if let Some(i) = ssh_del {
            if i < self.ssh.len() {
                self.ssh.remove(i);
                self.persist();
            }
        }
        if ssh_edit.is_some() {
            self.ssh_form = ssh_edit;
        }
        self.ssh_form_ui(ctx, p);
    }

    /// Add / edit an SSH connection. No password field: ssh asks for it in the terminal.
    fn ssh_form_ui(&mut self, ctx: &egui::Context, p: &Palette) {
        let Some((idx, h)) = self.ssh_form.as_mut() else { return };
        let mut act = 0; // 1 save, 2 save + connect, 3 cancel
        let r = egui::Modal::new(egui::Id::NULL.with("term-ssh-form")).frame(egui::Frame::new().fill(p.bg).stroke(egui::Stroke::new(1.0, p.border)).corner_radius(10).inner_margin(18)).show(ctx, |ui| {
            ui.set_width(420.0);
            ui.label(RichText::new(if idx.is_some() { crate::i18n::t("Sửa kết nối SSH") } else { crate::i18n::t("Kết nối SSH mới") }).family(crate::theme::semibold()).size(16.0));
            ui.add_space(8.0);
            egui::Grid::new("ssh-grid").num_columns(2).spacing([10.0, 8.0]).show(ui, |ui| {
                ui.label(crate::i18n::t("Tên"));
                ui.add(egui::TextEdit::singleline(&mut h.name).hint_text("staging-web").desired_width(300.0));
                ui.end_row();
                ui.label(crate::i18n::t("Máy"));
                ui.add(egui::TextEdit::singleline(&mut h.target).hint_text("user@10.0.0.5").desired_width(300.0));
                ui.end_row();
                ui.label(crate::i18n::t("Cổng"));
                ui.add(egui::DragValue::new(&mut h.port).range(1..=65535));
                ui.end_row();
                ui.label(crate::i18n::t("File khoá"));
                ui.horizontal(|ui| {
                    ui.add(egui::TextEdit::singleline(&mut h.key).hint_text(crate::i18n::t("tuỳ chọn, vd. ~/.ssh/id_ed25519")).desired_width(220.0));
                    if ui.button(crate::i18n::t("Chọn…")).clicked() {
                        let start = dirs::home_dir().map(|d| d.join(".ssh")).unwrap_or_default();
                        if let Some(f) = rfd::FileDialog::new().set_directory(start).pick_file() {
                            h.key = f.to_string_lossy().into_owned();
                        }
                    }
                });
                ui.end_row();
            });
            ui.add_space(6.0);
            ui.label(RichText::new(crate::i18n::t("Mật khẩu (nếu có) bạn gõ trong terminal khi ssh hỏi — DevSuite không lưu mật khẩu.")).size(12.0).color(p.fg3));
            ui.add_space(10.0);
            let ok = !h.target.trim().is_empty();
            ui.horizontal(|ui| {
                if ui.add_enabled(ok, egui::Button::new(RichText::new(crate::i18n::t("Lưu & kết nối")).color(Color32::WHITE)).fill(p.accent)).clicked() {
                    act = 2;
                }
                if ui.add_enabled(ok, egui::Button::new(crate::i18n::t("Lưu"))).clicked() {
                    act = 1;
                }
                if ui.button(crate::i18n::t("Huỷ")).clicked() {
                    act = 3;
                }
            });
        });
        if r.should_close() && act == 0 {
            act = 3;
        }
        if act == 0 {
            return;
        }
        let (idx, mut h) = self.ssh_form.take().unwrap();
        if act == 3 {
            return;
        }
        if h.name.trim().is_empty() {
            h.name = h.target.trim().to_string();
        }
        match idx {
            Some(i) if i < self.ssh.len() => self.ssh[i] = h.clone(),
            _ => self.ssh.push(h.clone()),
        }
        self.persist();
        if act == 2 {
            self.open_ssh(ctx, h.name.clone(), h.args());
        }
    }

    /// Runs an agent CLI in a new tab through PowerShell, which stays open when the agent exits.
    fn launch_agent(&mut self, ctx: &egui::Context, cmd: &str, label: &str) {
        let cwd = self.tabs.get(self.active).map(|t| t.cur_dir()).unwrap_or_else(Self::home);
        let shell = self.profiles.iter().find(|p| p.id == "pwsh").map(|p| p.exe.clone()).unwrap_or_else(|| "powershell.exe".into());
        let p = Profile { id: "agent", name: label.to_string(), exe: shell, args: vec!["-NoLogo".into(), "-NoExit".into(), "-Command".into(), cmd.to_string()] };
        self.spawn_profile(ctx, p, cwd);
    }
}

/// A small pill button with a coloured dot, for the agent quick-launch row.
fn agent_btn(ui: &mut egui::Ui, p: &Palette, label: &str, dot: Color32) -> egui::Response {
    let font = egui::FontId::new(12.0, crate::theme::semibold());
    let tw = ui.fonts_mut(|f| f.layout_no_wrap(label.to_string(), font.clone(), p.fg).size().x);
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(tw + 34.0, 26.0), egui::Sense::click());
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

/// Sends keyboard input to the shell.
fn keyboard(ui: &egui::Ui, t: &mut Session, ctx: &egui::Context) {
    let events = ui.input(|i| i.events.clone());
    let app = t.parser.lock().unwrap().screen().application_cursor();
    for e in events {
        match e {
            egui::Event::Text(s) => {
                t.sel = None;
                scroll_to_bottom(t);
                t.send(s.as_bytes());
            }
            egui::Event::Paste(s) => {
                scroll_to_bottom(t);
                t.paste(&s);
            }
            egui::Event::Copy => match t.selected_text() {
                Some(s) => {
                    ctx.copy_text(s);
                    t.sel = None;
                }
                None => t.send(b"\x03"),
            },
            egui::Event::Cut => t.send(b"\x18"),
            egui::Event::Key { key, pressed: true, modifiers: m, .. } => {
                use egui::Key as K;
                // Ctrl+Shift+C / V: always copy / paste.
                if m.ctrl && m.shift && key == K::C {
                    if let Some(s) = t.selected_text() {
                        ctx.copy_text(s);
                    }
                    continue;
                }
                if m.ctrl && m.shift && key == K::V {
                    ctx.send_viewport_cmd(egui::ViewportCommand::RequestPaste);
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
                let seq: Option<String> = match key {
                    K::Enter => Some("\r".into()),
                    K::Tab => Some(if m.shift { "\x1b[Z".into() } else { "\t".into() }),
                    K::Backspace => Some(if m.ctrl { "\x08".into() } else if m.alt { "\x1b\x7f".into() } else { "\x7f".into() }),
                    K::Escape => Some("\x1b".into()),
                    K::ArrowUp => Some(modded('A').unwrap_or_else(|| arrow('A'))),
                    K::ArrowDown => Some(modded('B').unwrap_or_else(|| arrow('B'))),
                    K::ArrowRight => Some(modded('C').unwrap_or_else(|| arrow('C'))),
                    K::ArrowLeft => Some(modded('D').unwrap_or_else(|| arrow('D'))),
                    K::Home => Some(modded('H').unwrap_or_else(|| arrow('H'))),
                    K::End => Some(modded('F').unwrap_or_else(|| arrow('F'))),
                    K::PageUp => Some("\x1b[5~".into()),
                    K::PageDown => Some("\x1b[6~".into()),
                    K::Insert => Some("\x1b[2~".into()),
                    K::Delete => Some("\x1b[3~".into()),
                    K::F1 => Some("\x1bOP".into()),
                    K::F2 => Some("\x1bOQ".into()),
                    K::F3 => Some("\x1bOR".into()),
                    K::F4 => Some("\x1bOS".into()),
                    K::F5 => Some("\x1b[15~".into()),
                    K::F6 => Some("\x1b[17~".into()),
                    K::F7 => Some("\x1b[18~".into()),
                    K::F8 => Some("\x1b[19~".into()),
                    K::F9 => Some("\x1b[20~".into()),
                    K::F10 => Some("\x1b[21~".into()),
                    K::F11 => Some("\x1b[23~".into()),
                    K::F12 => Some("\x1b[24~".into()),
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
                            _ => None,
                        }
                    }
                    // Alt+letter: ESC prefix (readline word moves etc.).
                    k if m.alt && !m.ctrl => {
                        let name = k.name();
                        name.chars().next().filter(|c| name.len() == 1 && c.is_ascii_alphanumeric()).map(|c| format!("\x1b{}", if m.shift { c } else { c.to_ascii_lowercase() }))
                    }
                    _ => None,
                };
                if let Some(s) = seq {
                    t.sel = None;
                    scroll_to_bottom(t);
                    if key == K::Enter && !m.any() {
                        enter_mark(t);
                    }
                    t.send(s.as_bytes());
                }
            }
            _ => {}
        }
    }
}

/// A link found in the terminal text.
#[derive(Debug, PartialEq)]
enum Link {
    Url(String),
    /// An existing file, with the 1-based line and column after it (path:12:5), 0 if none.
    File(PathBuf, usize, usize),
}

/// The link under column `col` of `line`: (first column, end column, link). Paths are
/// resolved against `cwd` and must exist.
fn link_at(line: &str, col: usize, cwd: &Path) -> Option<(usize, usize, Link)> {
    let chars: Vec<char> = line.chars().collect();
    if col >= chars.len() || chars[col].is_whitespace() {
        return None;
    }
    let stop = |c: char| c.is_whitespace() || "\"'<>()[]{}|`".contains(c);
    let mut a = col;
    while a > 0 && !stop(chars[a - 1]) {
        a -= 1;
    }
    let mut b = col + 1;
    while b < chars.len() && !stop(chars[b]) {
        b += 1;
    }
    let mut word: String = chars[a..b].iter().collect();
    // Trailing punctuation is not part of the link.
    while word.ends_with(['.', ',', ';', '!', '?']) || (word.ends_with(':') && !word.ends_with(":/")) {
        word.pop();
        b -= 1;
    }
    if col >= b {
        return None;
    }
    if word.starts_with("http://") || word.starts_with("https://") {
        return Some((a, b, Link::Url(word)));
    }
    // path, path:line, path:line:col, path(line,col)
    let mut parts: Vec<&str> = word.rsplitn(3, ':').collect();
    parts.reverse();
    let mut nums = vec![];
    while parts.len() > 1 && parts.last().is_some_and(|x| !x.is_empty() && x.chars().all(|c| c.is_ascii_digit())) {
        nums.insert(0, parts.pop().unwrap().parse::<usize>().unwrap_or(0));
    }
    let path_text = parts.join(":");
    if path_text.len() < 2 || !(path_text.contains(['/', '\\', '.'])) {
        return None;
    }
    let raw = PathBuf::from(path_text.replace('/', std::path::MAIN_SEPARATOR_STR));
    let full = if raw.is_absolute() { raw } else { cwd.join(raw) };
    if !full.is_file() {
        return None;
    }
    Some((a, b, Link::File(full, nums.first().copied().unwrap_or(0), nums.get(1).copied().unwrap_or(0))))
}

/// What a click on a command block asks for.
enum BlockAct {
    CopyCmd(String),
    CopyOut(usize),
    Rerun(String),
    Show(usize),
}

const OK_GREEN: Color32 = Color32::from_rgb(0x2e, 0xa0, 0x43);
const FAIL_RED: Color32 = Color32::from_rgb(0xe5, 0x48, 0x4d);

fn fmt_took(d: std::time::Duration) -> String {
    let s = d.as_secs_f32();
    if s < 1.0 {
        format!("{} ms", d.as_millis())
    } else if s < 60.0 {
        format!("{s:.1} s")
    } else {
        format!("{}m {:02}s", d.as_secs() / 60, d.as_secs() % 60)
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
/// a thin rule between commands, and on hover the command's time with copy / rerun buttons.
#[allow(clippy::too_many_arguments)]
fn blocks_overlay(ui: &egui::Ui, p: &Palette, s: &vt100::Screen, cb: &Cb, area: egui::Rect, cw: f32, rh: f32, id: u64) -> Option<BlockAct> {
    let _ = cw;
    let rows = s.size().0.get() as isize;
    let top = cb.top(s) as isize;
    let cursor = cb.abs_cursor(s) as isize;
    let outer = area.expand2(egui::vec2(14.0, 10.0));
    let hover = ui.input(|i| i.pointer.hover_pos()).filter(|h| outer.contains(*h));
    let painter = ui.painter_at(outer);
    let now = ui.input(|i| i.time);
    let mut act = None;
    let mut animate = false;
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
        if b.running() {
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
        let status = match (b.end, b.exit) {
            (None, _) => format!("⏵ {}", fmt_took(b.start.map(|(_, t)| t.elapsed()).unwrap_or_default())),
            (Some(_), Some(0)) => format!("✓ {}", b.took.map(fmt_took).unwrap_or_default()),
            (Some(_), Some(c)) => format!("✗ {c} · {}", b.took.map(fmt_took).unwrap_or_default()),
            (Some(_), None) => b.took.map(fmt_took).unwrap_or_default(),
        };
        let galley = painter.layout_no_wrap(status, egui::FontId::proportional(11.5), col);
        let btns: &[(&str, &str)] = if hovered && b.end.is_some() {
            &[("copy", "Chép lệnh"), ("file", "Chép output"), ("refresh", "Chạy lại")]
        } else if hovered {
            &[("copy", "Chép lệnh"), ("file", "Chép output")]
        } else {
            &[]
        };
        let bw = 22.0;
        let w = galley.size().x + 16.0 + btns.len() as f32 * bw + if btns.is_empty() { 0.0 } else { 6.0 };
        let h = (rh - 1.0).max(16.0);
        let ytop = if r0 >= 0 { y0 + 0.5 } else { area.top() + 0.5 };
        let pill = egui::Rect::from_min_size(egui::pos2(outer.right() - 10.0 - w, ytop), egui::vec2(w, h));
        painter.rect(pill, 6.0, p.bg2, egui::Stroke::new(1.0, p.border), egui::StrokeKind::Inside);
        painter.galley(egui::pos2(pill.left() + 8.0, pill.center().y - galley.size().y / 2.0), galley, col);
        let mut x = pill.right() - 3.0 - btns.len() as f32 * bw;
        for (k, (icon, tip)) in btns.iter().enumerate() {
            let r = egui::Rect::from_min_size(egui::pos2(x, pill.top() + 1.0), egui::vec2(bw - 2.0, h - 2.0));
            x += bw;
            let resp = ui.interact(r, egui::Id::NULL.with(("term-block", id, i, k)), egui::Sense::click()).on_hover_text(crate::i18n::t(tip));
            if resp.hovered() {
                painter.rect_filled(r, 4.0, crate::theme::bg4(p));
            }
            crate::icons::paint(ui, r.shrink(3.0), icon, 13.0, if resp.hovered() { p.fg } else { p.fg2 });
            if resp.clicked() {
                act = Some(match k {
                    0 => BlockAct::CopyCmd(b.cmd.clone()),
                    1 => BlockAct::CopyOut(i),
                    _ => BlockAct::Rerun(b.cmd.clone()),
                });
            }
        }
    }
    if animate {
        ui.ctx().request_repaint_after(std::time::Duration::from_millis(60));
    }
    act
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
    let Some((bl, bc)) = cb.blocks.last().filter(|b| b.start.is_none() && b.end.is_none()).and_then(|b| b.input) else { return };
    let top = cb.top(s);
    let (cr, cc) = s.cursor_position();
    if bl < top {
        return;
    }
    let br = (bl - top) as u16;
    let text = s.contents_between(br, bc, cr, cc);
    let line = cb.abs_cursor(s) + 1;
    p.callbacks_mut().started(line, text.replace('\n', " "));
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

/// Paints the visible grid: backgrounds first, then runs of text with the same style.
#[allow(clippy::too_many_arguments)]
fn draw_grid(ui: &egui::Ui, s: &vt100::Screen, area: egui::Rect, cw: f32, rh: f32, font: &egui::FontId, ansi: [Color32; 16], fg0: Color32, bg0: Color32, sel: Option<((u16, u16), (u16, u16))>, sel_bg: Color32) {
    let painter = ui.painter_at(area.expand(8.0));
    let (rows, cols) = s.size();
    let (rows, cols) = (rows.get(), cols.get());
    let in_sel = |r: u16, c: u16| sel.is_some_and(|(a, b)| (r, c) >= a && (r, c) <= b);
    for r in 0..rows {
        let y = area.top() + r as f32 * rh;
        let mut run = String::new();
        let mut run_x = 0.0;
        let mut run_fmt: Option<(Color32, bool, bool)> = None;
        let flush = |run: &mut String, x: f32, fmt: Option<(Color32, bool, bool)>| {
            if let Some((c, italic, underline)) = fmt {
                if !run.trim().is_empty() {
                    let mut job = egui::text::LayoutJob::single_section(std::mem::take(run), egui::TextFormat { font_id: font.clone(), color: c, italics: italic, underline: if underline { egui::Stroke::new(1.0, c) } else { egui::Stroke::NONE }, ..Default::default() });
                    job.wrap.max_width = f32::INFINITY;
                    let g = painter.layout_job(job);
                    painter.galley(egui::pos2(x, y), g, c);
                }
            }
            run.clear();
        };
        let mut c = 0;
        while c < cols {
            let Some(cell) = s.cell(r, c) else { break };
            if cell.is_wide_continuation() {
                c += 1;
                continue;
            }
            let width = if cell.is_wide() { 2 } else { 1 };
            let bold = cell.bold();
            let mut fg = color(cell.fgcolor(), &ansi, fg0, bold);
            let mut bg = color(cell.bgcolor(), &ansi, bg0, false);
            if cell.inverse() {
                std::mem::swap(&mut fg, &mut bg);
            }
            if cell.dim() {
                fg = fg.gamma_multiply(0.6);
            }
            let x = area.left() + c as f32 * cw;
            if in_sel(r, c) {
                bg = sel_bg;
            }
            if bg != bg0 {
                painter.rect_filled(egui::Rect::from_min_size(egui::pos2(x, y), egui::vec2(cw * width as f32 + 0.5, rh)), 0.0, bg);
            }
            let text = cell.contents();
            let fmt = (fg, cell.italic(), cell.underline());
            // Wide glyphs are drawn on their own so the grid stays aligned.
            if width == 2 || run_fmt != Some(fmt) {
                flush(&mut run, run_x, run_fmt);
                run_x = x;
                run_fmt = Some(fmt);
            }
            if text.is_empty() {
                run.push(' ');
            } else {
                run.push_str(text);
            }
            if width == 2 {
                flush(&mut run, run_x, run_fmt);
                run_fmt = None;
                run_x = x + cw * 2.0;
            }
            c += width;
        }
        flush(&mut run, run_x, run_fmt);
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
fn line_of_top(s: &vt100::Screen) -> usize {
    // The caller holds the lock; vt100 has no direct getter for the scrollback length, so it is
    // cached per frame by `reveal`/`all_lines`.
    TOTAL_SB.load(Ordering::Relaxed).saturating_sub(s.scrollback())
}

static TOTAL_SB: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// All lines: the scrollback (oldest first) then the screen, as plain text.
fn all_lines(p: &mut vt100::Parser<Cb>) -> Vec<String> {
    let cur = p.screen().scrollback();
    let max = max_scrollback(p);
    TOTAL_SB.store(max, Ordering::Relaxed);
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
    TOTAL_SB.store(max, Ordering::Relaxed);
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
        vt100::Parser::new_with_callbacks(nz(10), nz(60), 100, Cb::default())
    }

    #[test]
    fn links_in_text() {
        let dir = std::env::temp_dir().join("ds-term-link-test");
        std::fs::create_dir_all(dir.join("src")).unwrap();
        std::fs::write(dir.join("src").join("main.rs"), "x").unwrap();
        let line = "error at src/main.rs:12:5, see https://example.com/a.";
        let at = |s: &str| line.find(s).unwrap() + 1;
        match link_at(line, at("src/main"), &dir) {
            Some((a, _, Link::File(p, 12, 5))) => {
                assert_eq!(a, line.find("src").unwrap());
                assert!(p.ends_with("main.rs"));
            }
            other => panic!("{other:?}"),
        }
        assert_eq!(link_at(line, at("example"), &dir).map(|l| l.2), Some(Link::Url("https://example.com/a".into())));
        assert!(link_at(line, at("error"), &dir).is_none());
        assert!(link_at("nothing/here.txt", 3, &dir).is_none());
    }

    #[test]
    fn powershell_marks_make_blocks() {
        let mut p = parser();
        let c1 = base64::Engine::encode(&base64::engine::general_purpose::STANDARD, "dir");
        let c2 = base64::Engine::encode(&base64::engine::general_purpose::STANDARD, "bad");
        let feed = format!(
            "\x1b]133;D;0\x07\x1b]9;9;C:\\Windows\x07\x1b]133;A\x07PS> \x1b]133;B\x07dir\r\n\x1b]133;C;{c1}\x07a\r\nb\r\n\x1b]133;D;0\x07\x1b]133;A\x07PS> \x1b]133;B\x07bad\r\n\x1b]133;C;{c2}\x07oops\r\n\x1b]133;D;1\x07\x1b]133;A\x07PS> \x1b]133;B\x07"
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
    fn output_of_a_block() {
        let mut p = parser();
        let c = base64::Engine::encode(&base64::engine::general_purpose::STANDARD, "ls");
        p.process(format!("\x1b]133;A\x07$ \x1b]133;B\x07ls\r\n\x1b]133;C;{c}\x07one\r\ntwo\r\n\x1b]133;D;0\x07\x1b]133;A\x07$ ").as_bytes());
        let lines = all_lines(&mut p);
        let b = p.callbacks().blocks[0].clone();
        let (s0, e) = (b.start.unwrap().0, b.end.unwrap().0);
        let out: Vec<&str> = lines[s0..e].iter().map(|l| l.trim_end()).collect();
        assert_eq!(out, ["one", "two"]);
    }

    #[test]
    fn cmd_prompt_ends_the_command() {
        let mut p = parser();
        p.process(b"\x1b]133;A\x1b\\C:\\>\x1b]133;B\x1b\\");
        let line = p.callbacks().abs_cursor(p.screen()) + 1;
        p.callbacks_mut().started(line, "ver".into());
        p.process(b"ver\r\nWindows\r\n\x1b]133;A\x1b\\C:\\>\x1b]133;B\x1b\\");
        let cb = p.callbacks();
        assert_eq!(cb.blocks[0].cmd, "ver");
        assert!(cb.blocks[0].end.is_some());
        assert_eq!(cb.blocks[0].exit, None);
        assert_eq!(cb.blocks.len(), 2);
    }

    #[test]
    fn lines_stay_absolute_after_scrolling() {
        let mut p = vt100::Parser::new_with_callbacks(nz(5), nz(40), 3, Cb::default());
        for i in 0..20 {
            p.process(format!("line {i}\r\n").as_bytes());
        }
        let c = base64::Engine::encode(&base64::engine::general_purpose::STANDARD, "x");
        p.process(format!("\x1b]133;A\x07> \x1b]133;B\x07x\r\n\x1b]133;C;{c}\x07").as_bytes());
        let cb = p.callbacks();
        assert_eq!(cb.blocks[0].prompt, 20);
        assert!(cb.dropped > 0);
        assert_eq!(cb.top(p.screen()) + p.screen().cursor_position().0 as usize, 21);
    }
}
