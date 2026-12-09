//! `devsuite-web`: runs DevSuite as a local web server and opens it in the browser.
//!   devsuite-web [--port 5180] [--no-token] [--no-open]

use devsuite_server::{random_token, router, start, Options};

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info,sqlx=warn".into()),
        )
        .init();
    let args: Vec<String> = std::env::args().collect();
    let flag = |f: &str| args.iter().any(|a| a == f);
    let port: u16 = args
        .iter()
        .position(|a| a == "--port")
        .and_then(|i| args.get(i + 1))
        .and_then(|p| p.parse().ok())
        .unwrap_or(5180);
    let token = if flag("--no-token") { None } else { Some(random_token()) };

    let state = start(Options { data_dir: None, token: token.clone(), dialog: None, window: None, embed: None }).await?;
    let services = state.services.clone();
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", port)).await?;
    let url = match &token {
        Some(t) => format!("http://127.0.0.1:{port}/?token={t}"),
        None => format!("http://127.0.0.1:{port}/"),
    };
    println!("DevSuite running at {url}");
    if !flag("--no-open") {
        #[cfg(windows)]
        let _ = std::process::Command::new("cmd").args(["/C", "start", "", &url]).spawn();
    }
    axum::serve(listener, router(state))
        .with_graceful_shutdown(async {
            let _ = tokio::signal::ctrl_c().await;
        })
        .await?;
    services.shutdown();
    Ok(())
}
