//! `devsuite-web`: runs DevSuite as a local web server and opens it in the browser.
//!   devsuite-web [--port 5180] [--no-token] [--no-open]

use devsuite_server::{random_token, router, start, Options};
use std::future::IntoFuture;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info,sqlx=warn".into()),
        )
        .init();
    let args: Vec<String> = std::env::args().collect();
    let flag = |f: &str| args.iter().any(|a| a == f);
    let port: u16 = match args.iter().position(|a| a == "--port") {
        Some(i) => args.get(i + 1).and_then(|p| p.parse().ok()).ok_or_else(|| anyhow::anyhow!("--port needs a number from 0 to 65535"))?,
        None => 5180,
    };
    let token = if flag("--no-token") { None } else { Some(random_token()) };

    // Take the port first: when it is in use, stop before a second API client is started on the
    // same data folder.
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", port)).await.map_err(|e| anyhow::anyhow!("cannot listen on port {port}: {e}"))?;
    let port = listener.local_addr()?.port(); // --port 0 picks a free one
    let state = start(Options { data_dir: None, token: token.clone(), dialog: None, window: None, embed: None }).await?;
    let services = state.services.clone();
    let url = match &token {
        Some(t) => format!("http://127.0.0.1:{port}/?token={t}"),
        None => format!("http://127.0.0.1:{port}/"),
    };
    println!("DevSuite running at {url}");
    if !flag("--no-open") {
        #[cfg(windows)]
        let _ = std::process::Command::new("cmd").args(["/C", "start", "", &url]).spawn();
    }
    let server = axum::serve(listener, router(state))
        .with_graceful_shutdown(async {
            let _ = tokio::signal::ctrl_c().await;
        })
        .into_future();
    // Ctrl+C lets running requests finish, but only briefly: a long one must not block the exit.
    let res = tokio::select! {
        r = server => r,
        _ = async {
            let _ = tokio::signal::ctrl_c().await;
            tokio::time::sleep(std::time::Duration::from_secs(3)).await;
        } => Ok(()),
    };
    services.shutdown();
    // Exit now: returning would wait for the blocking tasks of every terminal still open.
    if let Err(e) = res {
        eprintln!("server stopped: {e}");
        std::process::exit(1);
    }
    std::process::exit(0)
}
