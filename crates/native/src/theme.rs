//! Background presets, the same as the WebView app's appearance menu, applied to egui.

use eframe::egui::{self, Color32, CornerRadius, Stroke, Visuals};

#[derive(Clone, Copy)]
pub struct Palette {
    pub id: &'static str,
    pub label: &'static str,
    pub dark: bool,
    pub bg: Color32,
    pub bg2: Color32,
    pub bg3: Color32,
    pub panel: Color32,
    pub fg: Color32,
    pub fg2: Color32,
    pub fg3: Color32,
    pub border: Color32,
    pub accent: Color32,
    pub sel: Color32,
}

const fn hex(v: u32) -> Color32 {
    Color32::from_rgb((v >> 16) as u8, (v >> 8) as u8, v as u8)
}

const LIGHT_FG: (Color32, Color32, Color32) = (hex(0x1f2328), hex(0x57606a), hex(0x8b949e));
const DARK_FG: (Color32, Color32, Color32) = (hex(0xdfe1e5), hex(0xa8acb3), hex(0x7d828a));

macro_rules! light {
    ($id:expr, $label:expr, $bg:expr, $bg2:expr, $bg3:expr, $panel:expr, $border:expr, $accent:expr, $sel:expr) => {
        Palette { id: $id, label: $label, dark: false, bg: hex($bg), bg2: hex($bg2), bg3: hex($bg3), panel: hex($panel),
            fg: LIGHT_FG.0, fg2: LIGHT_FG.1, fg3: LIGHT_FG.2, border: hex($border), accent: hex($accent), sel: hex($sel) }
    };
}
macro_rules! dark {
    ($id:expr, $label:expr, $bg:expr, $bg2:expr, $bg3:expr, $panel:expr, $border:expr, $accent:expr, $sel:expr) => {
        Palette { id: $id, label: $label, dark: true, bg: hex($bg), bg2: hex($bg2), bg3: hex($bg3), panel: hex($panel),
            fg: DARK_FG.0, fg2: DARK_FG.1, fg3: DARK_FG.2, border: hex($border), accent: hex($accent), sel: hex($sel) }
    };
}

pub const PRESETS: &[Palette] = &[
    light!("white", "White", 0xffffff, 0xf3f4f6, 0xe9ebee, 0xf7f8fa, 0xd8dce1, 0x2f6fe4, 0xcfe0ff),
    light!("paper", "Paper (warm)", 0xfffdf8, 0xf6f1e7, 0xece5d6, 0xfaf6ee, 0xe2d9c7, 0x2f6fe4, 0xcfe0ff),
    light!("mist", "Mist (soft blue)", 0xfbfcfe, 0xeef2f8, 0xe2e8f2, 0xf3f6fb, 0xd6deea, 0x2f6fe4, 0xcfe0ff),
    light!("mint", "Mint", 0xfbfefc, 0xedf6f1, 0xdfeee6, 0xf3faf6, 0xd2e5da, 0x1f8a5b, 0xcdeedd),
    light!("rose", "Rose", 0xfffbfc, 0xfbf0f3, 0xf4e2e8, 0xfdf5f7, 0xecd6de, 0xc2456e, 0xf6d3df),
    dark!("dark", "Dark", 0x1e1f22, 0x2b2d30, 0x313338, 0x232428, 0x3a3c41, 0x4f8cff, 0x2f4a7a),
    dark!("midnight", "Midnight (navy)", 0x0f1626, 0x172033, 0x1e2940, 0x131b2c, 0x26324a, 0x4f8cff, 0x24406e),
    dark!("graphite", "Graphite (black)", 0x121212, 0x1b1b1c, 0x232325, 0x161617, 0x2c2c2f, 0x4f8cff, 0x2f4a7a),
];

pub fn by_id(id: &str) -> Palette {
    *PRESETS.iter().find(|p| p.id == id).unwrap_or(&PRESETS[0])
}

/// Applies a preset to egui: backgrounds, text, borders, accent and rounded, airy widgets.
pub fn apply(ctx: &egui::Context, p: &Palette) {
    let mut v = if p.dark { Visuals::dark() } else { Visuals::light() };
    v.panel_fill = p.bg;
    v.window_fill = p.bg;
    v.extreme_bg_color = p.bg;
    v.faint_bg_color = p.bg2;
    v.override_text_color = Some(p.fg);
    v.hyperlink_color = p.accent;
    v.selection.bg_fill = p.sel;
    v.selection.stroke = Stroke::new(1.0, p.accent);
    v.window_stroke = Stroke::new(1.0, p.border);
    v.window_corner_radius = CornerRadius::same(10);
    v.menu_corner_radius = CornerRadius::same(8);
    let r = CornerRadius::same(7);
    let w = &mut v.widgets;
    w.noninteractive.bg_fill = p.bg;
    w.noninteractive.weak_bg_fill = p.bg;
    w.noninteractive.bg_stroke = Stroke::new(1.0, p.border);
    w.noninteractive.fg_stroke = Stroke::new(1.0, p.fg);
    w.noninteractive.corner_radius = r;
    w.inactive.bg_fill = p.bg2;
    w.inactive.weak_bg_fill = p.bg2;
    w.inactive.bg_stroke = Stroke::new(1.0, p.border);
    w.inactive.fg_stroke = Stroke::new(1.0, p.fg);
    w.inactive.corner_radius = r;
    w.hovered.bg_fill = p.bg3;
    w.hovered.weak_bg_fill = p.bg3;
    w.hovered.bg_stroke = Stroke::new(1.0, p.accent.gamma_multiply(0.7));
    w.hovered.fg_stroke = Stroke::new(1.0, p.fg);
    w.hovered.corner_radius = r;
    w.active.bg_fill = p.sel;
    w.active.weak_bg_fill = p.sel;
    w.active.bg_stroke = Stroke::new(1.0, p.accent);
    w.active.fg_stroke = Stroke::new(1.0, p.fg);
    w.active.corner_radius = r;
    w.open.bg_fill = p.bg3;
    w.open.weak_bg_fill = p.bg3;
    w.open.corner_radius = r;
    ctx.set_visuals_of(egui::Theme::Light, v.clone());
    ctx.set_visuals_of(egui::Theme::Dark, v);
    ctx.set_theme(if p.dark { egui::Theme::Dark } else { egui::Theme::Light });
    ctx.all_styles_mut(|s| {
        s.animation_time = 0.14;
        s.visuals.widgets.hovered.expansion = 1.0;
        s.visuals.widgets.active.expansion = 0.5;
        s.visuals.popup_shadow = egui::epaint::Shadow { offset: [0, 6], blur: 20, spread: 0, color: Color32::from_black_alpha(if p.dark { 110 } else { 36 }) };
        s.visuals.window_shadow = egui::epaint::Shadow { offset: [0, 10], blur: 32, spread: 0, color: Color32::from_black_alpha(if p.dark { 120 } else { 40 }) };
        s.visuals.selection.bg_fill = p.sel;
        s.spacing.scroll = egui::style::ScrollStyle::floating();
        s.spacing.scroll.bar_width = 8.0;
        s.interaction.tooltip_delay = 0.35;
        s.spacing.item_spacing = egui::vec2(8.0, 6.0);
        s.spacing.button_padding = egui::vec2(10.0, 5.0);
        s.spacing.interact_size.y = 28.0;
    });
}

/// Fonts: Segoe UI (full Vietnamese) with emoji and symbol fallbacks, Cascadia/Consolas for mono.
pub fn install_fonts(ctx: &egui::Context) {
    use egui::{FontData, FontDefinitions, FontFamily};
    let mut fonts = FontDefinitions::default();
    let dir = std::path::Path::new(r"C:\Windows\Fonts");
    let mut add = |name: &str, file: &str, family: FontFamily, front: bool| {
        if let Ok(bytes) = std::fs::read(dir.join(file)) {
            fonts.font_data.insert(name.into(), std::sync::Arc::new(FontData::from_owned(bytes)));
            let list = fonts.families.entry(family).or_default();
            if front {
                list.insert(0, name.into());
            } else {
                list.push(name.into());
            }
        }
    };
    add("segoeui", "segoeui.ttf", FontFamily::Proportional, true);
    add("seguisym", "seguisym.ttf", FontFamily::Proportional, false);
    add("consola", "consola.ttf", FontFamily::Monospace, true);
    add("segoeui-mono-fallback", "segoeui.ttf", FontFamily::Monospace, false);
    ctx.set_fonts(fonts);
}
