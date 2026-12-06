//! DevSuite desktop app: runs the DevSuite server in-process on a random loopback port
//! (protected by a random token) and shows the UI in a native window.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use devsuite_server::{random_token, start, DialogFn, Options, WindowFn};
use std::sync::Arc;
use tauri::{Manager, WebviewUrl, WebviewWindowBuilder};

fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info,sqlx=warn".into()),
        )
        .init();

    let token = random_token();
    let dialog: DialogFn = Arc::new(|kind: &str, name: &str| {
        let d = rfd::FileDialog::new();
        match kind {
            "folder" => d.set_title("Open folder").pick_folder(),
            "save" => d.set_title("Save as").set_file_name(name).add_filter("All files", &["*"]).save_file(),
            _ => d.set_title("Open file").add_filter("All files", &["*"]).pick_file(),
        }
    });

    let std_listener = std::net::TcpListener::bind("127.0.0.1:0")?;
    std_listener.set_nonblocking(true)?;
    let port = std_listener.local_addr()?.port();

    let app = tauri::Builder::default()
        .setup(move |app| {
            let tok = token.clone();
            let handle = app.handle().clone();
            // Separate app windows for sites that cannot be framed (Google Calendar, …).
            let wh = app.handle().clone();
            let window: WindowFn = Arc::new(move |label: &str, url: &str, title: &str| {
                let url: tauri::Url = url.parse().map_err(|e| format!("{e}"))?;
                if let Some(w) = wh.get_webview_window(label) {
                    let _ = w.unminimize();
                    let _ = w.show();
                    let _ = w.set_focus();
                    return Ok(());
                }
                let (h2, label, title) = (wh.clone(), label.to_string(), title.to_string());
                // Window creation must not block the server thread; build it from the event loop.
                wh.run_on_main_thread(move || {
                    if let Err(e) = WebviewWindowBuilder::new(&h2, &label, WebviewUrl::External(url))
                        .title(if title.is_empty() { "DevSuite" } else { &title })
                        .inner_size(1280.0, 860.0)
                        .center()
                        .build()
                    {
                        tracing::error!("cannot open window: {e}");
                    }
                })
                .map_err(|e| e.to_string())
            });
            tauri::async_runtime::spawn(async move {
                match start(Options { data_dir: None, token: Some(tok), dialog: Some(dialog), window: Some(window) }).await {
                    Ok(state) => {
                        handle.manage(state.services.clone());
                        let listener = tokio::net::TcpListener::from_std(std_listener).expect("listener");
                        if let Err(e) = axum_serve(listener, state).await {
                            tracing::error!("server stopped: {e:#}");
                        }
                    }
                    Err(e) => tracing::error!("cannot start DevSuite: {e:#}"),
                }
            });
            let url = format!("http://127.0.0.1:{port}/?token={token}");
            WebviewWindowBuilder::new(app, "main", WebviewUrl::External(url.parse()?))
                .title("DevSuite")
                .inner_size(1500.0, 940.0)
                .min_inner_size(1000.0, 640.0)
                .center()
                .build()?;
            Ok(())
        })
        .build(tauri::generate_context!())
        .map_err(|e| anyhow::anyhow!("tauri: {e}"))?;

    app.run(|handle, event| {
        if let tauri::RunEvent::Exit = event {
            if let Some(s) = handle.try_state::<Arc<devsuite_server::Services>>() {
                s.shutdown();
            }
        }
    });
    Ok(())
}

async fn axum_serve(listener: tokio::net::TcpListener, state: devsuite_server::AppState) -> anyhow::Result<()> {
    devsuite_server::serve(listener, state).await?;
    Ok(())
}
