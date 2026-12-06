//! Git API for the Fork-like Git client. Runs the system `git` executable; output is parsed in the UI.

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

pub fn run_git(repo: &str, args: &[String], input: Option<&str>) -> std::io::Result<Out> {
    let mut cmd = Command::new("git");
    cmd.current_dir(repo)
        .args(["-c", "core.quotepath=false", "-c", "color.ui=false", "-c", "core.pager=cat"])
        .args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_OPTIONAL_LOCKS", "0")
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

async fn exec(Json(r): Json<ExecReq>) -> Response {
    if r.args.is_empty() {
        return err(StatusCode::BAD_REQUEST, "no git arguments");
    }
    let res = tokio::task::spawn_blocking(move || run_git(&r.repo, &r.args, r.input.as_deref())).await;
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
