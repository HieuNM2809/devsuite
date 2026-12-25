//! Line icons drawn from the WebView app's SVG paths (24×24, stroke 1.75, round caps), rasterised
//! once per size with resvg and tinted per use, so they stay sharp and follow the theme.
//!
//! At small sizes the stroke is kept at least ~1.1 device pixels wide (a 12 px icon would
//! otherwise get 0.875 px lines that render grey and blurry), and icons are painted on whole
//! device pixels so the texture is not resampled.

use eframe::egui::{self, Color32, Rect, Sense, TextureHandle, Vec2};
use std::collections::HashMap;

fn path(name: &str) -> &'static str {
    match name {
        // sidebar
        "database" => r#"<ellipse cx="12" cy="5" rx="8" ry="3"/><path d="M4 5v6c0 1.7 3.6 3 8 3s8-1.3 8-3V5M4 11v6c0 1.7 3.6 3 8 3s8-1.3 8-3v-6"/>"#,
        "api" => r#"<path d="M4 12h5l2-6 3 12 2-6h4"/>"#,
        "code" => r#"<path d="M8 7l-5 5 5 5M16 7l5 5-5 5M14 4l-4 16"/>"#,
        "git" => r#"<circle cx="6" cy="5" r="2.2"/><circle cx="6" cy="19" r="2.2"/><circle cx="18" cy="8" r="2.2"/><path d="M6 7.2v9.6M18 10.2c0 4-6 3-11 6.5"/>"#,
        "terminal" => r#"<rect x="3" y="4" width="18" height="16" rx="2"/><path d="M7 9l3 3-3 3M12 15h5"/>"#,
        "calendar" => r#"<rect x="3" y="5" width="18" height="16" rx="2"/><path d="M3 10h18M8 3v4M16 3v4M8 14h3v3H8z"/>"#,
        "mermaid" => r#"<rect x="3" y="3" width="7" height="5" rx="1"/><rect x="14" y="16" width="7" height="5" rx="1"/><rect x="14" y="3" width="7" height="5" rx="1"/><path d="M10 5.5h4M17.5 8v8M6.5 8v10.5H14"/>"#,
        "linux" | "server" => r#"<rect x="3" y="4" width="18" height="7" rx="1.5"/><rect x="3" y="13" width="18" height="7" rx="1.5"/><path d="M7 7.5h.01M7 16.5h.01M11 7.5h6M11 16.5h6"/>"#,
        "onedrive" | "cloud" => r#"<path d="M7 18h11a4 4 0 0 0 .6-7.96A6 6 0 0 0 7.3 9.04 4.5 4.5 0 0 0 7 18z"/>"#,
        "arke" => r#"<path d="M3 7a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z"/><path d="M13 11l3 2-3 2"/>"#,
        "moon" => r#"<path d="M20 14.5A8 8 0 0 1 9.5 4 8 8 0 1 0 20 14.5z"/>"#,
        "sun" => r#"<circle cx="12" cy="12" r="4"/><path d="M12 2v2M12 20v2M4.9 4.9l1.4 1.4M17.7 17.7l1.4 1.4M2 12h2M20 12h2M4.9 19.1l1.4-1.4M17.7 6.3l1.4-1.4"/>"#,
        // git toolbar
        "fetch" => r#"<path d="M12 4v11M7 10l5 5 5-5M5 20h14"/>"#,
        "pull" => r#"<path d="M12 3v13M6 10l6 6 6-6"/><circle cx="12" cy="20" r="1.5"/>"#,
        "push" => r#"<path d="M12 21V8M6 14l6-6 6 6"/><path d="M5 4h14"/>"#,
        "stash" => r#"<path d="M4 7h16v4H4zM6 11v8h12v-8M10 15h4"/>"#,
        "pop" => r#"<path d="M4 13h16v4H4zM12 3v7M9 7l3 3 3-3"/>"#,
        "branch" => r#"<circle cx="6" cy="5" r="2"/><circle cx="6" cy="19" r="2"/><circle cx="18" cy="7" r="2"/><path d="M6 7v10M18 9c0 4-6 3-11 7"/>"#,
        "merge" => r#"<circle cx="6" cy="5" r="2"/><circle cx="6" cy="19" r="2"/><circle cx="18" cy="15" r="2"/><path d="M6 7v10M7 6c3 6 6 8 9 9"/>"#,
        "term" => r#"<path d="M4 6l6 6-6 6M12 18h8"/>"#,
        "brackets" => r#"<path d="M8 7l-5 5 5 5M16 7l5 5-5 5"/>"#,
        "folder" => r#"<path d="M3 6h6l2 2h10v11H3z"/>"#,
        "refresh" => r#"<path d="M20 11a8 8 0 1 0-2.3 5.7M20 5v6h-6"/>"#,
        "tag" => r#"<path d="M3 12V4h8l10 10-8 8z"/><circle cx="7.5" cy="8.5" r="1.3"/>"#,
        // A cloud on a post (closed, so it does not read as a broken outline at 12 px).
        "remote" => r#"<path d="M7 16a4 4 0 0 1-.9-7.9A6 6 0 0 1 17.8 8.3 4 4 0 0 1 17.5 16z"/><path d="M12 16v4M9 20h6"/>"#,
        // A file with a plus and a minus (not the plus alone of "new-file").
        "changes" => r#"<path d="M6 3h9l4 4v14H6z"/><path d="M9.5 10.5h5M12 8v5M9.5 16.5h5"/>"#,
        "commits" => r#"<circle cx="12" cy="12" r="3"/><path d="M12 3v6M12 15v6"/>"#,
        "review" | "eye" => r#"<path d="M3 12s3.5-6 9-6 9 6 9 6-3.5 6-9 6-9-6-9-6z"/><circle cx="12" cy="12" r="2.5"/>"#,
        // generic
        "ai-claude" => r#"<path d="M12 3v18M3 12h18M5.6 5.6l12.8 12.8M18.4 5.6L5.6 18.4"/>"#,
        "ai-codex" => r#"<rect x="3" y="4" width="18" height="16" rx="4"/><path d="M7.5 9.5l3 2.5-3 2.5M12.5 15h4"/>"#,
        "ai-gemini" => r#"<path d="M12 2.5c.8 5.2 4.3 8.7 9.5 9.5-5.2.8-8.7 4.3-9.5 9.5-.8-5.2-4.3-8.7-9.5-9.5 5.2-.8 8.7-4.3 9.5-9.5z"/>"#,
        "ai-copilot" => r#"<path d="M5 10a7 7 0 0 1 14 0v4a5 5 0 0 1-5 5h-4a5 5 0 0 1-5-5z"/><circle cx="9.5" cy="12.5" r="1.2"/><circle cx="14.5" cy="12.5" r="1.2"/>"#,
        // A spark and a small plus, so it does not repeat "ai-gemini".
        "ai-agent" => r#"<path d="M10 5l1.7 4.8 4.8 1.7-4.8 1.7L10 18l-1.7-4.8-4.8-1.7 4.8-1.7z"/><path d="M18.5 2.5v5M16 5h5"/>"#,
        "chevron-left" => r#"<path d="M15 6l-6 6 6 6"/>"#,
        "first" => r#"<path d="M17 6l-6 6 6 6M7 6v12"/>"#,
        "last" => r#"<path d="M7 6l6 6-6 6M17 6v12"/>"#,
        "home" => r#"<path d="M4 11l8-7 8 7v9h-5v-6H9v6H4z"/>"#,
        "external" => r#"<path d="M14 4h6v6M20 4l-9 9M18 14v5a1 1 0 0 1-1 1H5a1 1 0 0 1-1-1V7a1 1 0 0 1 1-1h5"/>"#,
        "plus" => r#"<path d="M12 5v14M5 12h14"/>"#,
        "trash" => r#"<path d="M5 7h14M10 11v6M14 11v6M6 7l1 13h10l1-13M9 7V4h6v3"/>"#,
        "chevron-down" => r#"<path d="M6 9l6 6 6-6"/>"#,
        "chevron-right" => r#"<path d="M9 6l6 6-6 6"/>"#,
        "new-file" => r#"<path d="M6 3h8l4 4v14H6zM12 11v6M9 14h6"/>"#,
        "new-folder" => r#"<path d="M3 6h6l2 2h10v11H3zM12 11v6M9 14h6"/>"#,
        "collapse" => r#"<path d="M7 9l5-5 5 5M7 15l5 5 5-5"/>"#,
        "search" => r#"<circle cx="11" cy="11" r="6.5"/><path d="M16 16l4.5 4.5"/>"#,
        // Glyphs Code's explorer buttons pass (it maps them too; these keep any other caller right).
        "📂" => path("folder"),
        "⊟" => path("collapse"),
        "⟳" => path("refresh"),
        "🗀" => path("new-folder"),
        "🗋" => path("new-file"),
        "⑂" => path("git"),
        "x" | "close" => r#"<path d="M6 6l12 12M18 6L6 18"/>"#,
        "check" => r#"<path d="M5 12.5l4.5 4.5L19 7.5"/>"#,
        "play" => r#"<path d="M7 5l12 7-12 7z"/>"#,
        "save" => r#"<path d="M5 4h11l3 3v13H5zM8 4v5h7V4M8 20v-6h8v6"/>"#,
        "download" | "export" => r#"<path d="M12 4v11M7 10l5 5 5-5M5 20h14"/>"#,
        "upload" | "import" => r#"<path d="M12 16V5M7 10l5-5 5 5M5 20h14"/>"#,
        "copy" => r#"<rect x="8" y="8" width="12" height="12" rx="2"/><path d="M16 8V5a1 1 0 0 0-1-1H5a1 1 0 0 0-1 1v10a1 1 0 0 0 1 1h3"/>"#,
        "history" => r#"<path d="M4 12a8 8 0 1 0 2.3-5.7M4 4v5h5M12 8v4l3 2"/>"#,
        "table" => r#"<rect x="3" y="4" width="18" height="16" rx="2"/><path d="M3 10h18M3 15h18M9 4v16"/>"#,
        // A cog (the rays it had read as "sun").
        "settings" => r#"<path d="M10.31 5.21l.2-2.59h2.98l.2 2.59A7 7 0 0 1 15.61 6l1.97-1.69 2.11 2.11L18 8.39a7 7 0 0 1 .79 1.92l2.59.2v2.98l-2.59.2A7 7 0 0 1 18 15.61l1.69 1.97-2.11 2.11L15.61 18a7 7 0 0 1-1.92.79l-.2 2.59h-2.98l-.2-2.59A7 7 0 0 1 8.39 18l-1.97 1.69-2.11-2.11L6 15.61a7 7 0 0 1-.79-1.92l-2.59-.2v-2.98l2.59-.2A7 7 0 0 1 6 8.39L4.31 6.42l2.11-2.11L8.39 6a7 7 0 0 1 1.92-.79z"/><circle cx="12" cy="12" r="3"/>"#,
        "filter" => r#"<path d="M4 5h16l-6 8v6l-4-2v-4z"/>"#,
        "link" => r#"<path d="M10 14a4 4 0 0 0 5.7 0l3-3a4 4 0 0 0-5.7-5.7l-1 1M14 10a4 4 0 0 0-5.7 0l-3 3a4 4 0 0 0 5.7 5.7l1-1"/>"#,
        "file" => r#"<path d="M6 3h8l4 4v14H6z"/><path d="M14 3v4h4"/>"#,
        "edit" => r#"<path d="M4 20h4L19 9l-4-4L4 16z"/><path d="M13 7l4 4"/>"#,
        "command" => r#"<path d="M9 6a3 3 0 1 0-3 3h12a3 3 0 1 0-3-3v12a3 3 0 1 0 3-3H6a3 3 0 1 0 3 3z"/>"#,
        "lock" => r#"<rect x="5" y="11" width="14" height="10" rx="2"/><path d="M8 11V7.5a4 4 0 0 1 8 0V11M12 15v2"/>"#,
        "bell" => r#"<path d="M6 16V11a6 6 0 0 1 12 0v5l1.5 2h-15z"/><path d="M10 20.5a2.2 2.2 0 0 0 4 0"/>"#,
        "palette" => r#"<path d="M12 3a9 9 0 1 0 0 18c1.4 0 2-1 2-2 0-1.6 1-2.5 2.5-2.5H18a3 3 0 0 0 3-3C21 7.5 17 3 12 3z"/><circle cx="8" cy="11" r="1"/><circle cx="11.5" cy="7.5" r="1"/><circle cx="15.5" cy="9" r="1"/>"#,
        "vietkey" => r#"<rect x="3" y="5" width="18" height="14" rx="3"/><path d="M8.5 9l3.5 6.5L15.5 9"/>"#,
        "keyboard" => r#"<rect x="2.5" y="6" width="19" height="12" rx="2"/><path d="M6 10h.01M9.5 10h.01M13 10h.01M16.5 10h.01M6 13.5h.01M18 13.5h.01M9 14.5h6"/>"#,
        "split" => r#"<rect x="3" y="4" width="18" height="16" rx="2"/><path d="M12 4v16"/>"#,
        "swap" => r#"<path d="M4 8h14M14 4l4 4-4 4M20 16H6M10 12l-4 4 4 4"/>"#,
        "info" => r#"<circle cx="12" cy="12" r="9"/><path d="M12 11v6M12 7.5h.01"/>"#,
        // The base at 20.25 falls inside one pixel row at 16 px: at 21 it was smeared pale over two.
        "alert" => r#"<path d="M12 3.25l9.75 17H2.25z"/><path d="M12 9.5v4.75M12 17.25h.01"/>"#,
        "ok" => r#"<circle cx="12" cy="12" r="9"/><path d="M8 12.5l3 3 5-6"/>"#,
        // arrows and chevrons
        "arrow-up" => r#"<path d="M12 19V5M6 11l6-6 6 6"/>"#,
        "arrow-down" => r#"<path d="M12 5v14M6 13l6 6 6-6"/>"#,
        "arrow-left" => r#"<path d="M19 12H5M11 6l-6 6 6 6"/>"#,
        "arrow-right" => r#"<path d="M5 12h14M13 6l6 6-6 6"/>"#,
        "chevron-up" => r#"<path d="M6 15l6-6 6 6"/>"#,
        // developer utilities
        "globe" | "web" => r#"<circle cx="12" cy="12" r="9"/><path d="M3 12h18M12 3c2.5 2.6 3.8 5.6 3.8 9s-1.3 6.4-3.8 9c-2.5-2.6-3.8-5.6-3.8-9S9.5 5.6 12 3z"/>"#,
        "braces" | "json" => r#"<path d="M8 4H7a2 2 0 0 0-2 2v3.5L3 12l2 2.5V18a2 2 0 0 0 2 2h1M16 4h1a2 2 0 0 1 2 2v3.5l2 2.5-2 2.5V18a2 2 0 0 1-2 2h-1"/>"#,
        "regex" => r#"<path d="M17 3v9M13 5.2l8 4.6M21 5.2l-8 4.6"/><rect x="3.5" y="15" width="5.5" height="5.5" rx="1"/>"#,
        "hash" => r#"<path d="M9.5 4L7.5 20M16.5 4l-2 16M4.5 9h16M3.5 15h16"/>"#,
        "clock" | "time" => r#"<circle cx="12" cy="12" r="9"/><path d="M12 7v5l3.5 2"/>"#,
        "timer" => r#"<circle cx="12" cy="13.5" r="7.5"/><path d="M12 10v3.5l2 2M10 2.5h4M18.5 6.5l1.5-1.5"/>"#,
        "diff" => r#"<path d="M12 4v10M7 9h10M7 19h10"/>"#,
        "compare" => r#"<rect x="3" y="4" width="7" height="16" rx="1.5"/><rect x="14" y="4" width="7" height="16" rx="1.5"/><path d="M5.5 8.5h2M5.5 12h2M16.5 8.5h2M16.5 12h2"/>"#,
        "note" => r#"<path d="M5 4h14v10l-6 6H5z"/><path d="M13 20v-6h6M8.5 8.5h7M8.5 12h3.5"/>"#,
        "snippet" => r#"<path d="M6 3h8l4 4v14H6z"/><path d="M14 3v4h4M10.5 11.5l-2 2.25 2 2.25M13.5 11.5l2 2.25-2 2.25"/>"#,
        "markdown" => r#"<rect x="2.5" y="5" width="19" height="14" rx="2"/><path d="M6.5 15V9l2.5 3 2.5-3v6M16.5 9v6M14.5 13l2 2 2-2"/>"#,
        "text" | "type" => r#"<path d="M5 7V5h14v2M12 5v14M9 19h6"/>"#,
        "wrap" => r#"<path d="M4 6h16M4 12h13a3 3 0 0 1 0 6h-4M15 16l-2 2 2 2M4 18h5"/>"#,
        "cpu" => r#"<rect x="6" y="6" width="12" height="12" rx="1.5"/><rect x="9.5" y="9.5" width="5" height="5" rx=".5"/><path d="M9.5 2.5V6M14.5 2.5V6M9.5 18v3.5M14.5 18v3.5M2.5 9.5H6M2.5 14.5H6M18 9.5h3.5M18 14.5h3.5"/>"#,
        "activity" => r#"<path d="M3 12h4l3-8 4 16 3-8h4"/>"#,
        "list" | "log" => r#"<path d="M9 6h11M9 12h11M9 18h11"/><circle cx="4.5" cy="6" r=".5"/><circle cx="4.5" cy="12" r=".5"/><circle cx="4.5" cy="18" r=".5"/>"#,
        "menu" => r#"<path d="M4 6h16M4 12h16M4 18h16"/>"#,
        // Dots as small rings, so they stay visible at 12 px (a zero-length line is a 1 px speck).
        "more" => r#"<circle cx="5.5" cy="12" r=".9"/><circle cx="12" cy="12" r=".9"/><circle cx="18.5" cy="12" r=".9"/>"#,
        "sort" => r#"<path d="M7 4v16M3.5 16.5L7 20l3.5-3.5M13 6h8M13 12h6M13 18h3"/>"#,
        "eye-off" => r#"<path d="M3 3l18 18M10.6 6.1A9.5 9.5 0 0 1 12 6c5.5 0 9 6 9 6a15.6 15.6 0 0 1-2.7 3.4M6.6 6.6C4.3 8.2 3 12 3 12s3.5 6 9 6c1.8 0 3.4-.6 4.8-1.5M10 10a2.8 2.8 0 0 0 4 4"/>"#,
        "minus" => r#"<path d="M5 12h14"/>"#,
        "pause" => r#"<path d="M8.5 5v14M15.5 5v14"/>"#,
        "stop" => r#"<rect x="6" y="6" width="12" height="12" rx="1.5"/>"#,
        "key" => r#"<circle cx="8" cy="15" r="4"/><path d="M11 12l9-9M17 6l3 3M14.5 8.5l2 2"/>"#,
        "shield" => r#"<path d="M12 3l8 3v6c0 4.5-3.4 8-8 9-4.6-1-8-4.5-8-9V6z"/>"#,
        "image" => r#"<rect x="3" y="4" width="18" height="16" rx="2"/><circle cx="8.5" cy="9.5" r="1.5"/><path d="M21 16l-5-5-9 9"/>"#,
        "color" | "droplet" => r#"<path d="M12 3s6 6.5 6 11a6 6 0 0 1-12 0c0-4.5 6-11 6-11z"/>"#,
        "calculator" => r#"<rect x="5" y="3" width="14" height="18" rx="2"/><path d="M8 6.5h8v3.5H8zM8.5 14h.01M12 14h.01M15.5 14h.01M8.5 17.5h.01M12 17.5h.01M15.5 17.5h.01"/>"#,
        "qr" => r#"<rect x="3" y="3" width="7" height="7" rx="1"/><rect x="14" y="3" width="7" height="7" rx="1"/><rect x="3" y="14" width="7" height="7" rx="1"/><path d="M14 14h3v3h-3zM20.5 14v.01M20.5 20.5h-3M14 20.5v.01"/>"#,
        "zap" | "bolt" => r#"<path d="M13 2.5L4 14h7l-1 7.5L19 10h-7z"/>"#,
        // A mains plug: electrical power (watts), told apart from the bolt (energy, actions).
        "power" | "plug" => r#"<path d="M9 3v5M15 3v5M6 8h12v3a6 6 0 0 1-12 0zM12 17v4"/>"#,
        "star" => r#"<path d="M12 3l2.8 5.7 6.2.9-4.5 4.4 1 6.2L12 17.3l-5.5 2.9 1-6.2L3 9.6l6.2-.9z"/>"#,
        "pin" => r#"<path d="M9 3h6l-1 6 4 3v2H6v-2l4-3zM12 14v7"/>"#,
        "sliders" => r#"<path d="M4 6h9M17 6h3M4 12h3M11 12h9M4 18h11M19 18h1"/><circle cx="15" cy="6" r="2"/><circle cx="9" cy="12" r="2"/><circle cx="17" cy="18" r="2"/>"#,
        "help" => r#"<circle cx="12" cy="12" r="9"/><path d="M9.5 9.5a2.5 2.5 0 1 1 3.6 2.2c-.7.4-1.1 1-1.1 1.8v.5M12 17h.01"/>"#,
        _ => r#"<circle cx="12" cy="12" r="8"/>"#,
    }
}

/// The stroke width on the 24 grid for an icon `px` device pixels square: 1.75, or more when
/// that would be thinner than 1.1 device pixels.
fn stroke_width(px: u32) -> f32 {
    const MIN_DEVICE_PX: f32 = 1.1;
    (MIN_DEVICE_PX * 24.0 / px.max(1) as f32).max(1.75)
}

/// The icon as an SVG document, stroked for `px` device pixels.
fn svg(name: &str, px: u32) -> String {
    format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" width="24" height="24" fill="none" stroke="#ffffff" stroke-width="{}" stroke-linecap="round" stroke-linejoin="round">{}</svg>"##,
        stroke_width(px),
        path(name)
    )
}

/// The device-pixel-aligned square an icon of `size` points takes, centred on `center`.
fn snapped_rect(center: egui::Pos2, size: f32, ppp: f32) -> Rect {
    let px = (size * ppp).round().max(1.0);
    let min = ((center.to_vec2() * ppp - Vec2::splat(px / 2.0)).round() / ppp).to_pos2();
    Rect::from_min_size(min, Vec2::splat(px / ppp))
}

/// White, premultiplied, rasterised at `px` pixels square.
fn raster(name: &str, px: u32) -> egui::ColorImage {
    let svg = svg(name, px);
    let opt = usvg::Options::default();
    let mut pm = resvg::tiny_skia::Pixmap::new(px.max(1), px.max(1)).unwrap();
    if let Ok(tree) = usvg::Tree::from_str(&svg, &opt) {
        let s = px as f32 / 24.0;
        resvg::render(&tree, resvg::tiny_skia::Transform::from_scale(s, s), &mut pm.as_mut());
    }
    egui::ColorImage::from_rgba_premultiplied([px as usize, px as usize], pm.data())
}

fn texture(ctx: &egui::Context, name: &str, size: f32) -> TextureHandle {
    let px = (size * ctx.pixels_per_point()).round().max(1.0) as u32;
    let key = egui::Id::NULL.with("icon-cache");
    let cached = ctx.data_mut(|d| d.get_temp_mut_or_default::<HashMap<(String, u32), TextureHandle>>(key).get(&(name.to_string(), px)).cloned());
    if let Some(t) = cached {
        return t;
    }
    let t = ctx.load_texture(format!("icon-{name}-{px}"), raster(name, px), egui::TextureOptions::LINEAR);
    ctx.data_mut(|d| d.get_temp_mut_or_default::<HashMap<(String, u32), TextureHandle>>(key).insert((name.to_string(), px), t.clone()));
    t
}

/// Paints icon `name` centred in `rect`.
pub fn paint(ui: &egui::Ui, rect: Rect, name: &str, size: f32, color: Color32) {
    let t = texture(ui.ctx(), name, size);
    // One texel per device pixel: the same rounding as the texture, on the pixel grid.
    let r = snapped_rect(rect.center(), size, ui.ctx().pixels_per_point());
    ui.painter().image(t.id(), r, Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)), color);
}

/// An icon as a widget (no frame, no click).
pub fn show(ui: &mut egui::Ui, name: &str, size: f32, color: Color32) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(size), Sense::hover());
    paint(ui, rect, name, size, color);
    resp
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every icon name, aliases included.
    const NAMES: &[&str] = &[
        "database", "api", "code", "git", "terminal", "calendar", "mermaid", "linux", "server", "onedrive", "cloud", "arke", "moon", "sun",
        "fetch", "pull", "push", "stash", "pop", "branch", "merge", "term", "brackets", "folder", "refresh", "tag", "remote", "changes", "commits", "review", "eye",
        "ai-claude", "ai-codex", "ai-gemini", "ai-copilot", "ai-agent", "chevron-left", "first", "last", "home", "external", "plus", "trash", "chevron-down", "chevron-right",
        "new-file", "new-folder", "collapse", "search", "x", "close", "check", "play", "save", "download", "export", "upload", "import", "copy", "history", "table",
        "settings", "filter", "link", "file", "edit", "command", "lock", "bell", "palette", "vietkey", "keyboard", "split", "swap", "info", "alert", "ok",
        "arrow-up", "arrow-down", "arrow-left", "arrow-right", "chevron-up", "globe", "web", "braces", "json", "regex", "hash", "clock", "time", "timer", "diff", "compare",
        "note", "snippet", "markdown", "text", "type", "wrap", "cpu", "activity", "list", "log", "menu", "more", "sort", "eye-off", "minus", "pause", "stop", "key", "shield",
        "image", "color", "droplet", "calculator", "qr", "zap", "bolt", "power", "plug", "star", "pin", "sliders", "help",
    ];

    const FALLBACK: &str = "__no-such-icon__";

    #[test]
    fn every_icon_has_its_own_drawing() {
        for n in NAMES {
            assert_ne!(path(n), path(FALLBACK), "{n} falls back to the circle");
        }
    }

    #[test]
    fn every_icon_parses_and_draws_inside_its_box() {
        for n in NAMES {
            let tree = usvg::Tree::from_str(&svg(n, 24), &usvg::Options::default()).unwrap_or_else(|e| panic!("{n}: {e}"));
            // Inside the 24 px box (the stroke may reach 1 px past the path, as in the existing icons).
            let b = tree.root().abs_stroke_bounding_box();
            assert!(b.left() >= -0.5 && b.top() >= -0.5 && b.right() <= 24.5 && b.bottom() <= 24.5, "{n}: {b:?}");
            let img = raster(n, 24);
            let ink = img.pixels().iter().filter(|c| c.a() > 0).count();
            assert!(ink > 10, "{n}: {ink} pixels drawn");
        }
    }

    #[test]
    fn icons_are_white_so_tinting_gives_the_colour() {
        let img = raster("arrow-up", 32);
        assert!(img.pixels().iter().filter(|c| c.a() == 255).all(|c| c.r() == 255 && c.g() == 255 && c.b() == 255));
    }

    #[test]
    fn new_icons_are_not_copies_of_each_other() {
        let new = ["arrow-up", "arrow-down", "arrow-left", "arrow-right", "chevron-up", "globe", "braces", "regex", "hash", "clock", "timer", "diff", "compare", "note", "snippet", "markdown", "text", "wrap", "cpu", "activity", "list", "menu", "more", "sort", "eye-off", "minus", "pause", "stop", "key", "shield", "image", "color", "calculator", "qr", "zap", "star", "pin", "sliders", "help"];
        let mut seen = std::collections::HashMap::new();
        for n in new {
            if let Some(o) = seen.insert(path(n), n) {
                panic!("{n} draws the same as {o}");
            }
        }
        // And none of them repeats an existing icon (the arrows are not "fetch" / "upload").
        for old in ["fetch", "upload", "download", "chevron-left", "chevron-down", "chevron-right", "x", "plus", "brackets", "code", "file", "history", "settings"] {
            assert!(!seen.contains_key(path(old)), "{} repeats {old}", seen[path(old)]);
        }
    }

    #[test]
    fn every_icon_the_source_uses_is_drawn() {
        let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut files = vec![src.clone()];
        let (mut sites, mut missing, mut seen) = (0, vec![], std::collections::BTreeSet::new());
        while let Some(p) = files.pop() {
            if p.is_dir() {
                files.extend(std::fs::read_dir(&p).unwrap().map(|e| e.unwrap().path()));
                continue;
            }
            let file = p.file_name().unwrap().to_string_lossy().into_owned();
            if !file.ends_with(".rs") || file == "icons.rs" {
                continue;
            }
            for (line, name) in used_icons(&file, &std::fs::read_to_string(&p).unwrap()) {
                sites += 1;
                if path(&name) == path(FALLBACK) {
                    missing.push(format!("{file}:{line} \"{name}\""));
                }
                seen.insert(name);
            }
        }
        assert!(missing.is_empty(), "icon names with no drawing (they show the fallback circle):\n{}", missing.join("\n"));
        // The scanner still finds the calls (it would pass vacuously if it found none).
        assert!(sites > 500 && seen.len() > 80, "{sites} call sites, {} names", seen.len());
        for n in ["database", "copy", "trash", "chevron-down", "braces", "ai-claude", "settings", "info", "folder"] {
            assert!(seen.contains(n), "scanner missed {n}");
        }
    }

    #[test]
    fn scanner_reads_calls_branches_bindings_and_tables() {
        let src = r#"
            // kit::btn(ui, p, "commented-out", "x");
            fn f() {
                kit::btn(ui, p, "save", t("Lưu (Ctrl+S)"));
                crate::icons::paint(ui, egui::Rect::from_center_size(c, egui::vec2(1.0, 2.0)), if open { "chevron-down" } else { "chevron-right" }, 12.0, p.fg3);
                icons::show(ui, match k { Kind::Info => "info", Kind::Ok => "ok", _ => "alert" }, 16.0, c);
                let s = "kit::btn(ui, p, \"in-a-string\", \"\")";
                let (icon, tip) = if on { ("eye-off", t("Ẩn")) } else { ("eye", t("Hiện")) };
                let items: [(&str, &str); 2] = [("folder", "Mở"), ("file", "Tệp")];
                for (i, (icon, label)) in items.iter().enumerate() {}
                let icon = match kind { Tab::Query => "⌨", _ => "▦" };
                Sheet { name: "Git", icon: "git" };
                kit::icon_btn(ui, p, icon, tip);
                fn kit::btn(ui: &mut Ui, p: &Palette, icon: &str, label: &str) {}
            }
            fn icon(self) -> &'static str {
                match self { A => "database", B => "api" }
            }
        "#;
        let mut got: Vec<String> = used_icons("x.rs", src).into_iter().map(|(_, n)| n).collect();
        got.sort();
        let mut want = ["save", "chevron-down", "chevron-right", "info", "ok", "alert", "eye-off", "eye", "folder", "file", "git", "database", "api"];
        want.sort();
        assert_eq!(got, want);
        // Lines are counted from the start of the file.
        assert_eq!(used_icons("x.rs", "\n\nkit::btn(ui, p, \"save\", \"\");")[0], (3, "save".to_string()));
        // File-only helpers count in their file only.
        assert!(used_icons("x.rs", "group_header(ui, p, \"a\", 1, \"pin\");").is_empty());
        assert_eq!(used_icons("linux.rs", "group_header(ui, p, \"a\", 1, \"pin\");").len(), 1);
        // The toolbox's page table: the fourth cell.
        let pages = "pages! {\n    Json, tb_json, \"json\", \"braces\", \"JSON\", \"Định dạng, kiểm tra\", Dev;\n}";
        assert_eq!(used_icons("toolbox.rs", pages), vec![(2, "braces".to_string())]);
        // A helper that takes a table of (value, icon, label) rows, inline or through a binding.
        let tabs = "fn f() {\n let items = [(Tab::A, \"info\", t(\"Thông tin\")), (Tab::B, \"sliders\", \"Sửa\")];\n icon_tabs(ui, p, &mut tab, &items);\n icon_tabs(ui, p, &mut tab, &[(Tab::C, \"list\", \"x\")]);\n}";
        let mut got: Vec<String> = used_icons("tb_image.rs", tabs).into_iter().map(|(_, n)| n).collect();
        got.sort();
        assert_eq!(got, ["info", "list", "sliders"]);
        // A function that returns its icon inside a tuple.
        let style = "fn alert_style(k: K) -> (Color32, &'static str, &'static str) {\n match k { K::A => (c(1, 2), \"info\", t(\"Ghi chú\")), _ => (c(3, 4), \"bell\", t(\"x\")) }\n}";
        let got: Vec<String> = used_icons("preview.rs", style).into_iter().map(|(_, n)| n).collect();
        assert_eq!(got, ["info", "bell"]);
        // Kit's buttons with a fill, from a tool and inside kit.rs.
        assert_eq!(used_icons("x.rs", "kit::primary_btn(ui, p, \"save\", \"Lưu\"); kit::danger_btn(ui, p, \"trash\", \"Xoá\");").len(), 2);
        assert_eq!(used_icons("kit.rs", "solid_btn(ui, p, base, \"play\", label);").len(), 1);
    }

    #[test]
    fn comments_go_but_strings_with_slashes_stay() {
        let src = "a(\"http://x\") // c\n/* b /* nested */ */ 'x' '\"' &'static str";
        let s = String::from_utf8(strip_comments(src)).unwrap();
        assert_eq!(s.len(), src.len());
        assert_eq!(s.lines().map(str::trim).collect::<Vec<_>>(), ["a(\"http://x\")", "'x' '\"' &'static str"]);
    }

    #[test]
    fn small_icons_get_a_stroke_of_at_least_a_device_pixel() {
        assert_eq!(stroke_width(24), 1.75);
        assert_eq!(stroke_width(16), 1.75);
        for px in [10, 12, 13, 14, 15] {
            assert!(stroke_width(px) * px as f32 / 24.0 >= 1.099, "{px}: {}", stroke_width(px));
        }
        assert!(svg("plus", 12).contains("stroke-width=\"2.2"));
    }

    #[test]
    fn icons_land_on_whole_device_pixels() {
        for ppp in [1.0, 1.25, 1.5, 2.0] {
            for (c, size) in [(egui::pos2(10.3, 7.7), 16.0), (egui::pos2(100.5, 20.25), 13.0), (egui::pos2(0.0, 0.0), 12.0)] {
                let r = snapped_rect(c, size, ppp);
                let (x, y) = (r.min.x * ppp, r.min.y * ppp);
                assert!((x - x.round()).abs() < 1e-3 && (y - y.round()).abs() < 1e-3, "{ppp} {c:?}: {r:?}");
                assert!((r.width() * ppp - (size * ppp).round()).abs() < 1e-3);
                assert!((r.center() - c).length() * ppp <= 0.75, "{ppp} {c:?}: {r:?}");
            }
        }
    }

    #[test]
    fn power_is_its_own_icon_and_bolt_is_zap() {
        // Unit converter: Energy shows the bolt, Power the plug, so the two rows differ.
        assert_eq!(path("bolt"), path("zap"));
        assert_eq!(path("plug"), path("power"));
        for other in ["zap", "cpu", "pin", "stash", "pop"] {
            assert_ne!(path("power"), path(other), "power draws the same as {other}");
        }
    }

    #[test]
    fn look_alikes_were_split() {
        for (a, b) in [("settings", "sun"), ("ai-agent", "ai-gemini"), ("changes", "new-file"), ("remote", "cloud"), ("api", "settings")] {
            assert_ne!(path(a), path(b), "{a} draws the same as {b}");
        }
        // Code's explorer glyphs map to the line icons.
        assert_eq!(path("📂"), path("folder"));
        assert_eq!(path("⑂"), path("git"));
    }

    // ---- A small scanner for the icon names the source passes to the icon helpers. ----

    /// The calls that take an icon name: (callee, index of the icon argument, only in this file).
    const CALLS: &[(&str, usize, Option<&str>)] = &[
        ("icons::paint", 2, None),
        ("icons::show", 1, None),
        ("kit::btn", 2, None),
        ("kit::tb_btn", 2, None),
        ("kit::icon_btn", 2, None),
        ("kit::icon_btn_on", 2, None),
        ("kit::empty_state", 2, None),
        ("kit::tree_row", 2, None),
        ("kit::app_header", 2, None),
        ("kit::flat_btn", 2, None),
        ("kit::primary_btn", 2, None),
        ("kit::danger_btn", 2, None),
        ("Item::new", 0, None),
        // kit.rs calls its own helpers without the `kit::`.
        ("btn", 2, Some("kit.rs")),
        ("tb_btn", 2, Some("kit.rs")),
        ("icon_btn", 2, Some("kit.rs")),
        ("icon_btn_on", 2, Some("kit.rs")),
        ("empty_state", 2, Some("kit.rs")),
        ("tree_row", 2, Some("kit.rs")),
        ("app_header", 2, Some("kit.rs")),
        ("flat_btn", 2, Some("kit.rs")),
        ("primary_btn", 2, Some("kit.rs")),
        ("danger_btn", 2, Some("kit.rs")),
        ("solid_btn", 3, Some("kit.rs")),
        // Each tool's own icon helpers.
        ("Self::icon_btn", 1, Some("code.rs")),
        ("hl_row", 2, Some("database.rs")),
        ("toggle_btn", 2, Some("database.rs")),
        ("ref_row", 2, Some("git.rs")),
        ("group_header", 4, Some("linux.rs")),
        ("alert_chip", 3, Some("linux.rs")),
        ("rail_btn", 2, Some("main.rs")),
        ("cmd", 0, Some("main.rs")),
        ("set", 0, Some("main.rs")),
        ("tb_toggle", 2, Some("mermaid.rs")),
        ("notice", 2, Some("tb_encode.rs")),
        ("notice", 2, Some("tb_unicode.rs")),
        ("row_icon", 4, Some("tb_json.rs")),
        ("b", 1, Some("tb_markdown.rs")),
        ("status", 1, Some("tb_time.rs")),
        ("status_chip", 2, Some("tb_timer.rs")),
        ("chip_btn", 2, Some("terminal.rs")),
        ("chip_btn_on", 2, Some("terminal.rs")),
        ("group_heading", 2, Some("tb_cheat.rs")),
    ];

    /// Calls that take a table of tuples with the icon at (index, arity) in each row, given inline
    /// or through a `let` binding: (callee, argument index, position, only in this file).
    const TABLE_CALLS: &[(&str, usize, (usize, usize), Option<&str>)] = &[("icon_tabs", 3, (1, 3), Some("tb_image.rs"))];

    /// Functions whose returned tuples carry an icon at (index, arity): (name, position, file).
    const TUPLE_FNS: &[(&str, (usize, usize), Option<&str>)] = &[("alert_style", (1, 3), Some("preview.rs"))];

    fn is_ident(c: u8) -> bool {
        c.is_ascii_alphanumeric() || c == b'_'
    }

    /// The end (exclusive) of the string literal starting at `i`, if one starts there
    /// (`"…"`, `r"…"`, `r#"…"#`, `b"…"`, `br#"…"#`).
    fn str_end(b: &[u8], i: usize) -> Option<usize> {
        let prev_ident = i > 0 && is_ident(b[i - 1]);
        let mut j = i;
        if !prev_ident && b.get(j) == Some(&b'b') {
            j += 1;
        }
        if (!prev_ident || j > i) && b.get(j) == Some(&b'r') && matches!(b.get(j + 1), Some(b'"' | b'#')) {
            j += 1;
            let mut hashes = 0;
            while b.get(j) == Some(&b'#') {
                hashes += 1;
                j += 1;
            }
            if b.get(j) != Some(&b'"') {
                return None;
            }
            j += 1;
            while j < b.len() {
                if b[j] == b'"' && b.len() >= j + 1 + hashes && b[j + 1..j + 1 + hashes].iter().all(|&c| c == b'#') {
                    return Some(j + 1 + hashes);
                }
                j += 1;
            }
            return Some(b.len());
        }
        if b.get(j) != Some(&b'"') || (j == i && prev_ident) {
            return None;
        }
        j += 1;
        while j < b.len() {
            match b[j] {
                b'\\' => j += 2,
                b'"' => return Some(j + 1),
                _ => j += 1,
            }
        }
        Some(b.len())
    }

    /// The end of the char literal at `i` (`'a'`, `'\n'`, `'"'`), or None for a lifetime.
    fn char_end(b: &[u8], i: usize) -> Option<usize> {
        if b.get(i) != Some(&b'\'') {
            return None;
        }
        if b.get(i + 1) == Some(&b'\\') {
            let mut j = i + 2;
            while j < b.len() && b[j] != b'\'' {
                j += 1;
            }
            return Some(j + 1);
        }
        // One (possibly multi-byte) character, then the closing quote.
        let s = std::str::from_utf8(&b[i + 1..(i + 6).min(b.len())]).unwrap_or_else(|e| std::str::from_utf8(&b[i + 1..i + 1 + e.valid_up_to()]).unwrap());
        let c = s.chars().next()?;
        let j = i + 1 + c.len_utf8();
        (b.get(j) == Some(&b'\'')).then_some(j + 1)
    }

    /// The source with its comments blanked out (strings kept, newlines kept).
    fn strip_comments(s: &str) -> Vec<u8> {
        let b = s.as_bytes();
        let mut out = b.to_vec();
        let mut i = 0;
        while i < b.len() {
            if let Some(e) = str_end(b, i) {
                i = e;
            } else if let Some(e) = char_end(b, i) {
                i = e;
            } else if b[i..].starts_with(b"//") {
                while i < b.len() && b[i] != b'\n' {
                    out[i] = b' ';
                    i += 1;
                }
            } else if b[i..].starts_with(b"/*") {
                let mut depth = 0;
                while i < b.len() {
                    if b[i..].starts_with(b"/*") {
                        depth += 1;
                        out[i] = b' ';
                        out[i + 1] = b' ';
                        i += 2;
                    } else if b[i..].starts_with(b"*/") {
                        depth -= 1;
                        out[i] = b' ';
                        out[i + 1] = b' ';
                        i += 2;
                        if depth == 0 {
                            break;
                        }
                    } else {
                        if b[i] != b'\n' {
                            out[i] = b' ';
                        }
                        i += 1;
                    }
                }
            } else {
                i += 1;
            }
        }
        out
    }

    /// The index of the bracket closing the one at `open`.
    fn close_of(b: &[u8], open: usize) -> usize {
        let mut depth = 0i32;
        let mut i = open;
        while i < b.len() {
            if let Some(e) = str_end(b, i) {
                i = e;
                continue;
            }
            if let Some(e) = char_end(b, i) {
                i = e;
                continue;
            }
            match b[i] {
                b'(' | b'[' | b'{' => depth += 1,
                b')' | b']' | b'}' => {
                    depth -= 1;
                    if depth == 0 {
                        return i;
                    }
                }
                _ => {}
            }
            i += 1;
        }
        b.len()
    }

    /// Splits `b[from..to]` at its top-level occurrences of `sep`, as (start, end) pairs.
    fn split_top(b: &[u8], from: usize, to: usize, sep: u8) -> Vec<(usize, usize)> {
        let mut parts = vec![];
        let (mut start, mut i) = (from, from);
        while i < to {
            if let Some(e) = str_end(b, i) {
                i = e;
                continue;
            }
            if let Some(e) = char_end(b, i) {
                i = e;
                continue;
            }
            match b[i] {
                b'(' | b'[' | b'{' => {
                    i = close_of(b, i) + 1;
                    continue;
                }
                c if c == sep => {
                    parts.push((start, i));
                    start = i + 1;
                }
                _ => {}
            }
            i += 1;
        }
        if b[start..to].iter().any(|c| !c.is_ascii_whitespace()) {
            parts.push((start, to));
        }
        parts
    }

    /// The first `{` at the top level from `from` on (a for loop's body).
    fn top_brace(b: &[u8], from: usize) -> usize {
        let mut i = from;
        while i < b.len() {
            if let Some(e) = str_end(b, i) {
                i = e;
                continue;
            }
            match b[i] {
                b'{' => return i,
                b'(' | b'[' => i = close_of(b, i) + 1,
                _ => i += 1,
            }
        }
        b.len()
    }

    fn trim(b: &[u8], (mut s, mut e): (usize, usize)) -> (usize, usize) {
        while s < e && b[s].is_ascii_whitespace() {
            s += 1;
        }
        while e > s && b[e - 1].is_ascii_whitespace() {
            e -= 1;
        }
        (s, e)
    }

    /// The text of a plain string literal that is the whole of `b[s..e]`.
    fn as_literal(b: &[u8], r: (usize, usize)) -> Option<String> {
        let (s, e) = trim(b, r);
        (s < e && b[s] == b'"' && str_end(b, s) == Some(e)).then(|| String::from_utf8_lossy(&b[s + 1..e - 1]).into_owned())
    }

    /// The literals an `if … { "a" } else { "b" }` or `match … { _ => "a", }` evaluates to.
    fn branch_literals(b: &[u8], r: (usize, usize)) -> Vec<String> {
        let (s, e) = trim(b, r);
        if !(b[s..e].starts_with(b"if ") || b[s..e].starts_with(b"match ")) {
            return vec![];
        }
        let mut out = vec![];
        let mut i = s;
        while i < e {
            if b[i] == b'"' {
                let end = str_end(b, i).unwrap_or(e);
                let before = b[s..i].iter().rev().find(|c| !c.is_ascii_whitespace());
                let after = b[end..e].iter().find(|c| !c.is_ascii_whitespace());
                if matches!(before, Some(b'{' | b'>')) && matches!(after, Some(b'}' | b',') | None) {
                    out.push(String::from_utf8_lossy(&b[i + 1..end - 1]).into_owned());
                }
                i = end;
            } else {
                i += 1;
            }
        }
        out
    }

    /// The literals an argument or a binding's value gives: itself, or the branches of an if/match.
    fn value_literals(b: &[u8], r: (usize, usize)) -> Vec<String> {
        as_literal(b, r).map(|l| vec![l]).unwrap_or_else(|| branch_literals(b, r))
    }

    fn line_of(b: &[u8], i: usize) -> usize {
        b[..i].iter().filter(|&&c| c == b'\n').count() + 1
    }

    /// Positions where `word` starts as a whole identifier path (not after another ident or `.`).
    fn find_word(b: &[u8], word: &str) -> Vec<usize> {
        let w = word.as_bytes();
        let mut out = vec![];
        let mut i = 0;
        while i + w.len() <= b.len() {
            if let Some(e) = str_end(b, i) {
                i = e;
                continue;
            }
            if b[i..].starts_with(w) && (i == 0 || !is_ident(b[i - 1]) && b[i - 1] != b'.' && (word.contains("::") || b[i - 1] != b':')) && !b.get(i + w.len()).is_some_and(|&c| is_ident(c)) {
                out.push(i);
            }
            i += 1;
        }
        out
    }

    /// Where `icon` sits in a binding pattern: the (index, arity) path through nested tuples.
    fn pattern_path(b: &[u8], r: (usize, usize)) -> Option<Vec<(usize, usize)>> {
        let (mut s, e) = trim(b, r);
        for pre in [&b"mut "[..], b"&", b"ref "] {
            if b[s..e].starts_with(pre) {
                s += pre.len();
            }
        }
        let (s, e) = trim(b, (s, e));
        if &b[s..e] == b"icon" {
            return Some(vec![]);
        }
        if b.get(s) == Some(&b'(') && close_of(b, s) + 1 == e {
            let parts = split_top(b, s + 1, e - 1, b',');
            for (k, p) in parts.iter().enumerate() {
                if let Some(mut rest) = pattern_path(b, *p) {
                    rest.insert(0, (k, parts.len()));
                    return Some(rest);
                }
            }
        }
        None
    }

    /// The literals at `path` inside the tuples of `b[r]`, at any depth.
    fn tuple_literals(b: &[u8], r: (usize, usize), path: &[(usize, usize)]) -> Vec<String> {
        let Some(&(k, n)) = path.first() else { return value_literals(b, r) };
        let mut out = vec![];
        let mut i = r.0;
        while i < r.1 {
            if let Some(e) = str_end(b, i) {
                i = e;
                continue;
            }
            if b[i] == b'(' && (i == 0 || !is_ident(b[i - 1])) {
                let c = close_of(b, i);
                let parts = split_top(b, i + 1, c, b',');
                if parts.len() == n {
                    out.extend(tuple_literals(b, parts[k], &path[1..]));
                }
            }
            i += 1;
        }
        out
    }

    /// The value of `let name … = VALUE;` last bound before `at`.
    fn let_value(b: &[u8], name: &str, at: usize) -> Option<(usize, usize)> {
        let pos = find_word(b, "let").into_iter().filter(|&i| i < at).filter(|&i| {
            let (mut s, _) = trim(b, (i + 3, b.len()));
            if b[s..].starts_with(b"mut ") {
                s += 4;
            }
            b[s..].starts_with(name.as_bytes()) && !is_ident(b[s + name.len()])
        });
        let i = pos.last()?;
        let eq = (i..b.len()).find(|&j| b[j] == b'=' && b[j + 1] != b'=' && b[j - 1] != b'=')?;
        let semi = split_top(b, eq + 1, b.len(), b';').first()?.1;
        Some((eq + 1, semi))
    }

    /// Every icon name the file passes to an icon helper, with its line.
    fn used_icons(file: &str, src: &str) -> Vec<(usize, String)> {
        let b = &strip_comments(src)[..];
        let mut out: Vec<(usize, String)> = vec![];
        let mut add = |at: usize, names: Vec<String>| out.extend(names.into_iter().filter(|n| !n.is_empty()).map(|n| (line_of(b, at), n)));
        // Direct calls.
        for &(callee, arg, only) in CALLS {
            if only.is_some_and(|f| f != file) {
                continue;
            }
            for i in find_word(b, callee) {
                let after = trim(b, (i + callee.len(), b.len())).0;
                if b.get(after) != Some(&b'(') || b[..i].ends_with(b"fn ") {
                    continue;
                }
                let args = split_top(b, after + 1, close_of(b, after), b',');
                if let Some(&a) = args.get(arg) {
                    add(i, value_literals(b, a));
                }
            }
        }
        // Tables of rows: `icon_tabs(ui, p, &mut tab, &items)` or `…, &[(A, "icon", "label")])`.
        for &(callee, arg, at, only) in TABLE_CALLS {
            if only.is_some_and(|f| f != file) {
                continue;
            }
            for i in find_word(b, callee) {
                let after = trim(b, (i + callee.len(), b.len())).0;
                if b.get(after) != Some(&b'(') || b[..i].ends_with(b"fn ") {
                    continue;
                }
                let args = split_top(b, after + 1, close_of(b, after), b',');
                let Some(&a) = args.get(arg) else { continue };
                let (s, e) = trim(b, a);
                let name = String::from_utf8_lossy(&b[s..e]).trim_start_matches('&').to_string();
                let value = if !name.is_empty() && name.bytes().all(is_ident) { let_value(b, &name, i) } else { Some((s, e)) };
                if let Some(v) = value {
                    add(i, tuple_literals(b, v, &[at]));
                }
            }
        }
        // `fn alert_style(…) -> (Color32, &'static str, …) { … (c, "info", t("…")) … }`.
        for &(name, at, only) in TUPLE_FNS {
            if only.is_some_and(|f| f != file) {
                continue;
            }
            for i in find_word(b, name).into_iter().filter(|&i| b[..i].ends_with(b"fn ")) {
                let Some(open) = (i..b.len()).find(|&j| b[j] == b'{') else { continue };
                add(open, tuple_literals(b, (open + 1, close_of(b, open)), &[at]));
            }
        }
        // `icon: "name"` in struct literals.
        for i in find_word(b, "icon") {
            let (s, _) = trim(b, (i + 4, b.len()));
            if b.get(s) == Some(&b':') && b.get(s + 1) != Some(&b':') {
                if let Some(e) = str_end(b, trim(b, (s + 1, b.len())).0) {
                    add(i, as_literal(b, (s + 1, e)).into_iter().collect());
                }
            }
        }
        // `fn icon(…) -> &'static str { match … { X => "name", … } }` and `fn agent_icon`.
        for i in find_word(b, "fn") {
            let (s, _) = trim(b, (i + 2, b.len()));
            let name_end = (s..b.len()).find(|&j| !is_ident(b[j])).unwrap_or(b.len());
            let name = &b[s..name_end];
            if !(name == b"icon" || name.ends_with(b"_icon")) {
                continue;
            }
            let Some(open) = (name_end..b.len()).find(|&j| b[j] == b'{') else { continue };
            if !String::from_utf8_lossy(&b[name_end..open]).contains("-> &'static str") {
                continue;
            }
            let close = close_of(b, open);
            let mut j = open;
            while j + 1 < close {
                if b[j] == b'=' && b[j + 1] == b'>' {
                    let (vs, _) = trim(b, (j + 2, close));
                    if let Some(e) = str_end(b, vs) {
                        add(vs, as_literal(b, (vs, e)).into_iter().collect());
                    }
                }
                j += 1;
            }
        }
        // `let icon = if … { "a" } else { "b" };`, `let (icon, col) = …;` and `for (icon, …) in [(…), …]`.
        for kw in ["let", "for"] {
            for i in find_word(b, kw) {
                let stmt_end = split_top(b, i, b.len(), b';').first().map_or(b.len(), |p| p.1);
                let (pat, value) = if kw == "let" {
                    let Some(eq) = (i + 3..stmt_end).find(|&j| b[j] == b'=' && b[j + 1] != b'=' && b[j - 1] != b'=' && b[j - 1] != b'!' && b[j - 1] != b'<' && b[j - 1] != b'>') else { continue };
                    // Cut a type annotation off the pattern.
                    let pat_end = split_top(b, i + 3, eq, b':').first().map_or(eq, |p| p.1);
                    ((i + 3, pat_end), (eq + 1, stmt_end))
                } else {
                    let Some(inp) = (i + 3..b.len()).find(|&j| b[j..].starts_with(b" in ")) else { continue };
                    let body = top_brace(b, inp + 4);
                    ((i + 3, inp), (inp + 4, body))
                };
                let Some(mut path) = pattern_path(b, pat) else { continue };
                let mut value = trim(b, value);
                // `for (i, (icon, …)) in items.iter().enumerate()`: look up `items`.
                let text = String::from_utf8_lossy(&b[value.0..value.1]).into_owned();
                let head: String = text.chars().take_while(|&c| c.is_ascii_alphanumeric() || c == '_').collect();
                if !head.is_empty() && text[head.len()..].chars().all(|c| c.is_ascii_alphanumeric() || "_.()".contains(c)) && !text[head.len()..].starts_with("::") {
                    if text.contains(".enumerate()") {
                        if path.first().map(|p| p.1) != Some(2) {
                            continue;
                        }
                        path.remove(0);
                    }
                    let Some(v) = let_value(b, &head, i) else { continue };
                    value = v;
                }
                // A binding named `icon` may hold a text glyph for a label (Database's tabs): only
                // names that look like icon names count here.
                let names = tuple_literals(b, value, &path).into_iter().filter(|n| n.bytes().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')).collect();
                add(i, names);
            }
        }
        // toolbox.rs: `pages! { Variant, module, "id", "icon", "name", "desc", Group; … }`.
        if let Some(i) = find_word(b, "pages!").into_iter().find(|&i| !b[..i].ends_with(b"macro_rules! ")) {
            let open = (i..b.len()).find(|&j| b[j] == b'{').unwrap();
            for row in split_top(b, open + 1, close_of(b, open), b';') {
                if let Some(&cell) = split_top(b, row.0, row.1, b',').get(3) {
                    add(cell.0, as_literal(b, cell).into_iter().collect());
                }
            }
        }
        out
    }
}
