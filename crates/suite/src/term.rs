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
    Router::new().route("/term", get(term)).route("/term/profiles", get(profiles))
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
        _ => None,
    }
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
    axum::Json(serde_json::json!({ "profiles": out }))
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

async fn term(ws: WebSocketUpgrade, Query(q): Query<TermQ>) -> Response {
    ws.on_upgrade(move |socket| async move {
        if let Err(e) = run(socket, q).await {
            tracing::warn!("terminal: {e:#}");
        }
    })
}

async fn run(socket: WebSocket, q: TermQ) -> anyhow::Result<()> {
    let size = PtySize { rows: q.rows.unwrap_or(24), cols: q.cols.unwrap_or(80), pixel_width: 0, pixel_height: 0 };
    let pair = native_pty_system().openpty(size)?;
    let (shell, args) = q
        .profile
        .as_deref()
        .and_then(profile)
        .unwrap_or_else(|| (default_shell(), vec![]));
    let mut cmd = CommandBuilder::new(&shell);
    cmd.args(&args);
    if let Some(cwd) = q.cwd.filter(|c| std::path::Path::new(c).is_dir()) {
        cmd.cwd(cwd);
    } else if let Some(h) = dirs::home_dir() {
        cmd.cwd(h);
    }
    cmd.env("TERM", "xterm-256color");
    cmd.env("COLORTERM", "truecolor");
    let mut child = pair.slave.spawn_command(cmd)?;
    drop(pair.slave);
    let mut reader = pair.master.try_clone_reader()?;
    let mut writer = pair.master.take_writer()?;
    let master = pair.master;

    let (out_tx, mut out_rx) = tokio::sync::mpsc::channel::<Vec<u8>>(64);
    std::thread::spawn(move || {
        let mut buf = [0u8; 16384];
        loop {
            match reader.read(&mut buf) {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    if out_tx.blocking_send(buf[..n].to_vec()).is_err() {
                        break;
                    }
                }
            }
        }
    });

    let (mut sink, mut stream) = socket.split();
    let send_task = tokio::spawn(async move {
        while let Some(chunk) = out_rx.recv().await {
            if sink.send(Message::Binary(chunk.into())).await.is_err() {
                break;
            }
        }
        let _ = sink.send(Message::Close(None)).await;
    });

    while let Some(Ok(msg)) = stream.next().await {
        match msg {
            Message::Binary(b) => {
                if writer.write_all(&b).is_err() {
                    break;
                }
                let _ = writer.flush();
            }
            Message::Text(t) => {
                if let Ok(v) = serde_json::from_str::<serde_json::Value>(t.as_str()) {
                    if let Some(r) = v.get("resize").and_then(|r| r.as_array()) {
                        let cols = r.first().and_then(|x| x.as_u64()).unwrap_or(80) as u16;
                        let rows = r.get(1).and_then(|x| x.as_u64()).unwrap_or(24) as u16;
                        let _ = master.resize(PtySize { rows, cols, pixel_width: 0, pixel_height: 0 });
                    } else if let Some(d) = v.get("data").and_then(|d| d.as_str()) {
                        let _ = writer.write_all(d.as_bytes());
                        let _ = writer.flush();
                    }
                }
            }
            Message::Close(_) => break,
            _ => {}
        }
    }
    let _ = child.kill();
    drop(writer);
    drop(master);
    send_task.abort();
    Ok(())
}
