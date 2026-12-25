//! Integrated terminal: a real PTY (ConPTY on Windows) streamed over a WebSocket to xterm.js.
//! Binary frames carry terminal data; text frames carry JSON control messages ({"resize":[cols,rows]}).

use crate::AppState;
use axum::{
    extract::{
        ws::{Message, WebSocket, WebSocketUpgrade},
        Query,
    },
    response::Response,
    routing::get,
    Router,
};
use futures_util::{SinkExt, StreamExt};
use portable_pty::{native_pty_system, CommandBuilder, PtySize};
use serde::Deserialize;
use std::io::{Read, Write};

pub fn routes() -> Router<AppState> {
    Router::new().route("/term", get(term)).route("/term/profiles", get(profiles)).route("/term/agents", get(agents))
}

#[derive(Deserialize)]
struct TermQ {
    #[serde(default)]
    cwd: Option<String>,
    /// cmd | powershell | pwsh | bash | wsl; anything else = default shell.
    #[serde(default)]
    profile: Option<String>,
    #[serde(default)]
    cols: Option<u16>,
    #[serde(default)]
    rows: Option<u16>,
}

/// Shell profiles offered by the Terminal app: (program, args). Resolved on the server so the
/// UI never passes arbitrary command lines.
fn profile(name: &str) -> Option<(String, Vec<String>)> {
    match name {
        "cmd" => Some(("cmd.exe".into(), vec![])),
        "powershell" => Some(("powershell.exe".into(), vec!["-NoLogo".into()])),
        "pwsh" => Some(("pwsh.exe".into(), vec!["-NoLogo".into()])),
        "bash" => git_bash().map(|b| (b, vec!["--login".into(), "-i".into()])),
        "wsl" => Some(("wsl.exe".into(), vec![])),
        other => other.strip_prefix("ai:").and_then(agent).map(|a| agent_command(a.cmd)),
    }
}

/// AI coding agents (CLIs) the Terminal offers as one-click tabs. Fixed here: the UI only sends the id.
struct Agent {
    id: &'static str,
    name: &'static str,
    /// Command typed in the shell.
    cmd: &'static str,
    /// How to install it (shown and typed, never run by DevSuite).
    install: &'static str,
}
const AGENTS: &[Agent] = &[
    Agent { id: "claude", name: "Claude Code", cmd: "claude", install: "npm install -g @anthropic-ai/claude-code" },
    Agent { id: "codex", name: "Codex", cmd: "codex", install: "npm install -g @openai/codex" },
    Agent { id: "gemini", name: "Gemini CLI", cmd: "gemini", install: "npm install -g @google/gemini-cli" },
    Agent { id: "copilot", name: "Copilot CLI", cmd: "copilot", install: "npm install -g @github/copilot" },
    Agent { id: "qwen", name: "Qwen Code", cmd: "qwen", install: "npm install -g @qwen-code/qwen-code" },
    Agent { id: "opencode", name: "OpenCode", cmd: "opencode", install: "npm install -g opencode-ai" },
];
fn agent(id: &str) -> Option<&'static Agent> {
    AGENTS.iter().find(|a| a.id == id)
}
/// Runs the agent inside PowerShell (or the login shell elsewhere) so the shell stays open when it exits.
fn agent_command(cmd: &str) -> (String, Vec<String>) {
    if cfg!(windows) {
        let ps = if on_path("pwsh.exe") { "pwsh.exe" } else { "powershell.exe" };
        (ps.into(), vec!["-NoLogo".into(), "-NoExit".into(), "-Command".into(), cmd.into()])
    } else {
        let sh = default_shell();
        // $SHELL may contain spaces or quotes: pass it as one quoted word.
        let q = sh.replace('\'', r"'\''");
        (sh.clone(), vec!["-c".into(), format!("{cmd}; exec '{q}' -l")])
    }
}
/// True when the agent command can be found on PATH (npm installs add .cmd / .ps1 shims on Windows).
fn agent_installed(cmd: &str) -> bool {
    let mut names = vec![cmd.to_string()];
    if cfg!(windows) {
        names = vec![format!("{cmd}.exe"), format!("{cmd}.cmd"), format!("{cmd}.ps1"), format!("{cmd}.bat")];
    }
    let mut dirs: Vec<std::path::PathBuf> = std::env::var_os("PATH").map(|p| std::env::split_paths(&p).collect()).unwrap_or_default();
    if let Some(h) = dirs::home_dir() {
        dirs.push(h.join(".local").join("bin"));
    }
    if let Some(a) = dirs::data_dir() {
        dirs.push(a.join("npm"));
    }
    dirs.iter().any(|d| names.iter().any(|n| d.join(n).is_file()))
}

/// Lists the AI agents and whether each is installed.
async fn agents() -> axum::Json<serde_json::Value> {
    let list = tokio::task::spawn_blocking(|| {
        AGENTS
            .iter()
            .map(|a| serde_json::json!({ "id": a.id, "name": a.name, "cmd": a.cmd, "install": a.install, "installed": agent_installed(a.cmd) }))
            .collect::<Vec<_>>()
    })
    .await
    .unwrap_or_default();
    axum::Json(serde_json::json!({ "agents": list }))
}

fn git_bash() -> Option<String> {
    let mut c = vec![
        std::path::PathBuf::from(r"C:\Program Files\Git\bin\bash.exe"),
        std::path::PathBuf::from(r"C:\Program Files (x86)\Git\bin\bash.exe"),
    ];
    if let Some(l) = dirs::data_local_dir() {
        c.push(l.join(r"Programs\Git\bin\bash.exe"));
    }
    c.into_iter().find(|p| p.is_file()).map(|p| p.to_string_lossy().into_owned())
}

fn on_path(exe: &str) -> bool {
    std::env::var_os("PATH").map(|p| std::env::split_paths(&p).any(|d| d.join(exe).is_file())).unwrap_or(false)
}

/// Lists the shells available on this machine.
async fn profiles() -> axum::Json<serde_json::Value> {
    // PATH lookups touch the disk; keep them off the async workers.
    let out = tokio::task::spawn_blocking(profile_list).await.unwrap_or_default();
    axum::Json(serde_json::json!({ "profiles": out }))
}

fn profile_list() -> Vec<serde_json::Value> {
    let mut out = vec![];
    if cfg!(windows) {
        out.push(serde_json::json!({ "id": "cmd", "name": "Command Prompt" }));
        out.push(serde_json::json!({ "id": "powershell", "name": "Windows PowerShell" }));
        if on_path("pwsh.exe") {
            out.push(serde_json::json!({ "id": "pwsh", "name": "PowerShell 7" }));
        }
        if git_bash().is_some() {
            out.push(serde_json::json!({ "id": "bash", "name": "Git Bash" }));
        }
        if on_path("wsl.exe") {
            out.push(serde_json::json!({ "id": "wsl", "name": "WSL" }));
        }
    } else {
        out.push(serde_json::json!({ "id": "default", "name": default_shell() }));
    }
    out
}

fn default_shell() -> String {
    if cfg!(windows) {
        // Prefer PowerShell 7 when installed.
        let has_pwsh = std::env::var_os("PATH")
            .map(|p| std::env::split_paths(&p).any(|d| d.join("pwsh.exe").is_file()))
            .unwrap_or(false);
        if has_pwsh { "pwsh.exe".into() } else { "powershell.exe".into() }
    } else {
        std::env::var("SHELL").unwrap_or_else(|_| "/bin/bash".into())
    }
}

/// Largest WebSocket message accepted from the terminal UI (keystrokes and pastes).
const MAX_WS_MESSAGE: usize = 4 * 1024 * 1024;

/// Terminal size from the client, kept in a range ConPTY / ptys accept.
fn clamp_size(cols: Option<u64>, rows: Option<u64>) -> PtySize {
    let c = |v: Option<u64>, def: u16| v.map(|x| x.clamp(2, 1000) as u16).unwrap_or(def);
    PtySize { rows: c(rows, 24), cols: c(cols, 80), pixel_width: 0, pixel_height: 0 }
}

async fn term(ws: WebSocketUpgrade, Query(q): Query<TermQ>) -> Response {
    ws.max_message_size(MAX_WS_MESSAGE).max_frame_size(MAX_WS_MESSAGE).on_upgrade(move |socket| async move {
        if let Err(e) = run(socket, q).await {
            tracing::warn!("terminal: {e:#}");
        }
    })
}

/// Opens the pty and starts the shell (blocking: process creation, PATH lookups).
#[allow(clippy::type_complexity)]
fn spawn_shell(
    q: TermQ,
) -> anyhow::Result<(Box<dyn portable_pty::MasterPty + Send>, Box<dyn portable_pty::Child + Send + Sync>, Box<dyn Read + Send>, Box<dyn Write + Send>)> {
    let size = clamp_size(q.cols.map(u64::from), q.rows.map(u64::from));
    let pair = native_pty_system().openpty(size)?;
    let (shell, args) = q
        .profile
        .as_deref()
        .and_then(profile)
        .unwrap_or_else(|| (default_shell(), vec![]));
    let mut cmd = CommandBuilder::new(&shell);
    cmd.args(&args);
    // Network / device paths are never used as the working folder.
    if let Some(cwd) = q.cwd.and_then(|c| crate::fsapi::safe_path(&c).ok()).filter(|c| c.is_dir()) {
        cmd.cwd(cwd);
    } else if let Some(h) = dirs::home_dir() {
        cmd.cwd(h);
    }
    cmd.env("TERM", "xterm-256color");
    cmd.env("COLORTERM", "truecolor");
    let child = pair.slave.spawn_command(cmd)?;
    drop(pair.slave);
    let reader = pair.master.try_clone_reader()?;
    let writer = pair.master.take_writer()?;
    Ok((pair.master, child, reader, writer))
}

async fn run(mut socket: WebSocket, q: TermQ) -> anyhow::Result<()> {
    let (master, mut child, mut reader, mut writer) = match tokio::task::spawn_blocking(move || spawn_shell(q)).await? {
        Ok(s) => s,
        Err(e) => {
            // Say why in the tab: a shell that is not installed used to leave it empty.
            let _ = socket.send(Message::Binary(format!("\r\n\x1b[31mKhông mở được shell: {e:#}\x1b[0m\r\n").into_bytes().into())).await;
            return Err(e);
        }
    };
    // ConPTY keeps the output pipe open after the shell exits, so the reader never sees EOF and
    // `exit` used to leave a dead, silent tab. Watch the process itself instead.
    let mut killer = child.clone_killer();
    let (exit_tx, mut exit_rx) = tokio::sync::oneshot::channel::<()>();
    tokio::task::spawn_blocking(move || {
        // Also reaps the shell, so it does not stay a zombie / keep its process handle open.
        let _ = child.wait();
        let _ = exit_tx.send(());
    });

    let (out_tx, mut out_rx) = tokio::sync::mpsc::channel::<Vec<u8>>(64);
    std::thread::spawn(move || {
        let mut buf = [0u8; 16384];
        let mut page_gone = false;
        loop {
            match reader.read(&mut buf) {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    // Keep reading (and dropping) after the page has gone: closing the pseudo
                    // console waits until its last output is read, before Windows 11 24H2.
                    if !page_gone {
                        page_gone = out_tx.blocking_send(buf[..n].to_vec()).is_err();
                    }
                }
            }
        }
    });

    // Writes to the pty block when the shell is not reading; do them on their own thread so a
    // busy shell never stalls an async worker. Bounded: a flood of input waits instead of growing.
    let (in_tx, mut in_rx) = tokio::sync::mpsc::channel::<Vec<u8>>(256);
    std::thread::spawn(move || {
        while let Some(b) = in_rx.blocking_recv() {
            if writer.write_all(&b).is_err() {
                break;
            }
            let _ = writer.flush();
        }
    });

    let (mut sink, mut stream) = socket.split();
    let mut send_task = tokio::spawn(async move {
        while let Some(chunk) = out_rx.recv().await {
            if sink.send(Message::Binary(chunk.into())).await.is_err() {
                break;
            }
        }
        let _ = sink.send(Message::Close(None)).await;
    });

    let mut exited = false;
    loop {
        let msg = tokio::select! {
            m = stream.next() => match m {
                Some(Ok(m)) => m,
                _ => break,
            },
            _ = &mut exit_rx => {
                exited = true;
                break;
            }
        };
        let input = match msg {
            Message::Binary(b) => b.to_vec(),
            Message::Text(t) => {
                let Ok(v) = serde_json::from_str::<serde_json::Value>(t.as_str()) else { continue };
                if let Some(r) = v.get("resize").and_then(|r| r.as_array()) {
                    let size = clamp_size(r.first().and_then(|x| x.as_u64()), r.get(1).and_then(|x| x.as_u64()));
                    let _ = master.resize(size);
                    continue;
                }
                match v.get("data").and_then(|d| d.as_str()) {
                    Some(d) => d.as_bytes().to_vec(),
                    None => continue,
                }
            }
            Message::Close(_) => break,
            _ => continue,
        };
        // The queue is full while the shell does not read: its exit must still be noticed here.
        tokio::select! {
            r = in_tx.send(input) => if r.is_err() {
                break;
            },
            _ = &mut exit_rx => {
                exited = true;
                break;
            }
        }
    }
    if !exited {
        let _ = killer.kill();
    }
    drop(in_tx);
    // Closing the pseudo console also ends programs the shell started (ConPTY sends them
    // CTRL_CLOSE_EVENT; a Unix pty hangs them up) and ends the output pipe. It can block until
    // those programs are gone, so not on an async worker.
    std::thread::spawn(move || drop(master));
    if exited {
        // Let the shell's last words and the Close frame reach the page, which then shows that
        // the process ended.
        if tokio::time::timeout(std::time::Duration::from_secs(2), &mut send_task).await.is_err() {
            send_task.abort();
        }
    } else {
        send_task.abort();
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_are_clamped() {
        let s = clamp_size(None, None);
        assert_eq!((s.cols, s.rows), (80, 24));
        let s = clamp_size(Some(0), Some(0));
        assert_eq!((s.cols, s.rows), (2, 2));
        // 70000 used to wrap around to 4464 with `as u16`.
        let s = clamp_size(Some(70_000), Some(u64::MAX));
        assert_eq!((s.cols, s.rows), (1000, 1000));
        let s = clamp_size(Some(120), Some(40));
        assert_eq!((s.cols, s.rows), (120, 40));
    }

    #[test]
    fn profiles_are_fixed() {
        // The UI only names a profile; unknown names never become a command line.
        assert!(profile("calc.exe").is_none());
        assert!(profile("ai:../../evil").is_none());
        assert!(profile("ai:claude").is_some());
        assert!(profile("cmd").is_some());
    }
}
