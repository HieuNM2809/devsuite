//! DevSuite desktop app: runs the DevSuite server in-process on a random loopback port
//! (protected by a random token) and shows the UI in a native window.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use devsuite_server::{random_token, start, DialogFn, EmbedFn, EmbedReq, Options, WindowFn};
use std::sync::Arc;
use tauri::{AppHandle, LogicalPosition, LogicalSize, Manager, Rect, WebviewUrl, WebviewWindowBuilder};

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
            let eh = app.handle().clone();
            let embed: EmbedFn = Arc::new(move |r: EmbedReq| embed_page(&eh, r));
            tauri::async_runtime::spawn(async move {
                match start(Options { data_dir: None, token: Some(tok), dialog: Some(dialog), window: Some(window), embed: Some(embed) }).await {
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
            // A plain window with the UI as an auto-resizing child webview, so embedded pages
            // (Google Calendar, Tasks, Keep) can be placed over part of it as more child webviews.
            let win = tauri::window::WindowBuilder::new(app, "main")
                .title("DevSuite")
                .inner_size(1500.0, 940.0)
                .min_inner_size(1000.0, 640.0)
                .center()
                .build()?;
            let size = win.inner_size()?.to_logical::<f64>(win.scale_factor()?);
            win.add_child(
                tauri::webview::WebviewBuilder::new("main", WebviewUrl::External(url.parse()?)).auto_resize(),
                LogicalPosition::new(0.0, 0.0),
                size,
            )?;
            Ok(())
        })
        .build(tauri::generate_context!())
        .map_err(|e| anyhow::anyhow!("tauri: {e}"))?;

    app.run(|handle, event| {
        if let tauri::RunEvent::WindowEvent { label, event: tauri::WindowEvent::CloseRequested { .. } | tauri::WindowEvent::Destroyed, .. } = &event {
            if label == "main" {
                devsuite_server::undock_arke();
            }
        }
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

/// Child webviews over the main UI for pages that refuse iframes. Each embedded page keeps its own
/// webview (label `embed-<id>`) so switching between Calendar, Tasks and Keep keeps their state;
/// they share the app's WebView2 profile, so one Google sign-in covers all of them.
fn embed_page(app: &AppHandle, r: EmbedReq) -> Result<(), String> {
    let label = format!("embed-{}", r.id);
    let bounds = || Rect {
        position: LogicalPosition::new(r.x.max(0.0), r.y.max(0.0)).into(),
        size: LogicalSize::new(r.w.max(1.0), r.h.max(1.0)).into(),
    };
    let embeds = || app.webviews().into_iter().filter(|(l, _)| l.starts_with("embed-"));
    let e = |x: tauri::Error| x.to_string();
    match r.action.as_str() {
        "show" => {
            for (l, w) in embeds() {
                if l != label {
                    let _ = w.hide();
                }
            }
            if let Some(w) = app.get_webview(&label) {
                w.set_bounds(bounds()).map_err(e)?;
                w.show().map_err(e)?;
            } else {
                let url: tauri::Url = r.url.as_deref().ok_or("url needed")?.parse().map_err(|x| format!("{x}"))?;
                let win = app.get_window("main").ok_or("no main window")?;
                let b = bounds();
                win.add_child(tauri::webview::WebviewBuilder::new(&label, WebviewUrl::External(url)), b.position, b.size)
                    .map_err(e)?;
            }
        }
        "bounds" => {
            if let Some(w) = app.get_webview(&label) {
                w.set_bounds(bounds()).map_err(e)?;
            }
        }
        "hide" => {
            if let Some(w) = app.get_webview(&label) {
                w.hide().map_err(e)?;
            }
        }
        "hide-all" => {
            for (_, w) in embeds() {
                let _ = w.hide();
            }
        }
        "reload" => {
            if let Some(w) = app.get_webview(&label) {
                w.reload().map_err(e)?;
            }
        }
        "navigate" => {
            if let (Some(w), Some(u)) = (app.get_webview(&label), r.url.as_deref()) {
                w.navigate(u.parse().map_err(|x| format!("{x}"))?).map_err(e)?;
            }
        }
        other => return Err(format!("unknown action {other}")),
    }
    Ok(())
}
