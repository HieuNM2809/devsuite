//! Line icons drawn from the WebView app's SVG paths (24×24, stroke 1.7, round caps), rasterised
//! once per size with resvg and tinted per use, so they stay sharp and follow the theme.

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
        "remote" => r#"<path d="M4 15a5 5 0 0 1 3-9 6 6 0 0 1 11 2 4 4 0 0 1 0 8H7"/>"#,
        "changes" => r#"<path d="M6 3h9l4 4v14H6z"/><path d="M10 13h5M12.5 10.5v5"/>"#,
        "commits" => r#"<circle cx="12" cy="12" r="3"/><path d="M12 3v6M12 15v6"/>"#,
        "review" | "eye" => r#"<path d="M3 12s3.5-6 9-6 9 6 9 6-3.5 6-9 6-9-6-9-6z"/><circle cx="12" cy="12" r="2.5"/>"#,
        // generic
        "ai-claude" => r#"<path d="M12 3v18M3 12h18M5.6 5.6l12.8 12.8M18.4 5.6L5.6 18.4"/>"#,
        "ai-codex" => r#"<rect x="3" y="4" width="18" height="16" rx="4"/><path d="M7.5 9.5l3 2.5-3 2.5M12.5 15h4"/>"#,
        "ai-gemini" => r#"<path d="M12 2.5c.8 5.2 4.3 8.7 9.5 9.5-5.2.8-8.7 4.3-9.5 9.5-.8-5.2-4.3-8.7-9.5-9.5 5.2-.8 8.7-4.3 9.5-9.5z"/>"#,
        "ai-copilot" => r#"<path d="M5 10a7 7 0 0 1 14 0v4a5 5 0 0 1-5 5h-4a5 5 0 0 1-5-5z"/><circle cx="9.5" cy="12.5" r="1.2"/><circle cx="14.5" cy="12.5" r="1.2"/>"#,
        "ai-agent" => r#"<path d="M12 3l2.2 6.8L21 12l-6.8 2.2L12 21l-2.2-6.8L3 12l6.8-2.2z"/>"#,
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
        "x" | "close" => r#"<path d="M6 6l12 12M18 6L6 18"/>"#,
        "check" => r#"<path d="M5 12.5l4.5 4.5L19 7.5"/>"#,
        "play" => r#"<path d="M7 5l12 7-12 7z"/>"#,
        "save" => r#"<path d="M5 4h11l3 3v13H5zM8 4v5h7V4M8 20v-6h8v6"/>"#,
        "download" | "export" => r#"<path d="M12 4v11M7 10l5 5 5-5M5 20h14"/>"#,
        "upload" | "import" => r#"<path d="M12 16V5M7 10l5-5 5 5M5 20h14"/>"#,
        "copy" => r#"<rect x="8" y="8" width="12" height="12" rx="2"/><path d="M16 8V5a1 1 0 0 0-1-1H5a1 1 0 0 0-1 1v10a1 1 0 0 0 1 1h3"/>"#,
        "history" => r#"<path d="M4 12a8 8 0 1 0 2.3-5.7M4 4v5h5M12 8v4l3 2"/>"#,
        "table" => r#"<rect x="3" y="4" width="18" height="16" rx="2"/><path d="M3 10h18M3 15h18M9 4v16"/>"#,
        "settings" => r#"<circle cx="12" cy="12" r="3"/><path d="M12 2v3M12 19v3M4.2 4.2l2.1 2.1M17.7 17.7l2.1 2.1M2 12h3M19 12h3M4.2 19.8l2.1-2.1M17.7 6.3l2.1-2.1"/>"#,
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
        "alert" => r#"<path d="M12 3l10 18H2z"/><path d="M12 10v5M12 18h.01"/>"#,
        "ok" => r#"<circle cx="12" cy="12" r="9"/><path d="M8 12.5l3 3 5-6"/>"#,
        _ => r#"<circle cx="12" cy="12" r="8"/>"#,
    }
}

/// White, premultiplied, rasterised at `px` pixels square.
fn raster(name: &str, px: u32) -> egui::ColorImage {
    let svg = format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" width="24" height="24" fill="none" stroke="#ffffff" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round">{}</svg>"##,
        path(name)
    );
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
    let r = Rect::from_center_size(rect.center(), Vec2::splat(size));
    ui.painter().image(t.id(), r, Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)), color);
}

/// An icon as a widget (no frame, no click).
pub fn show(ui: &mut egui::Ui, name: &str, size: f32, color: Color32) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(size), Sense::hover());
    paint(ui, rect, name, size, color);
    resp
}
