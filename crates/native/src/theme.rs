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

// fg3 is one step darker than GitHub's #8b949e: that reads at 2.996:1 on Mist and Rose, under 3:1.
const LIGHT_FG: (Color32, Color32, Color32) = (hex(0x1f2328), hex(0x57606a), hex(0x8a939d));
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
    ctx.data_mut(|d| d.insert_temp(egui::Id::NULL.with("theme-palette"), *p));
    let v = visuals(p);
    ctx.set_visuals_of(egui::Theme::Light, v.clone());
    ctx.set_visuals_of(egui::Theme::Dark, v);
    apply_rest(ctx, p);
}

/// egui visuals for a palette: also used to give Strata and Relay their own colours inside a view.
pub fn visuals(p: &Palette) -> Visuals {
    let mut v = if p.dark { Visuals::dark() } else { Visuals::light() };
    v.panel_fill = p.bg;
    v.window_fill = p.bg;
    v.extreme_bg_color = p.bg;
    v.faint_bg_color = p.bg2;
    v.override_text_color = Some(p.fg);
    // Accent as text must stay readable: links on the background, and selected text in a text
    // field, which egui paints in selection.stroke on sel (that stroke also outlines a focused field).
    v.hyperlink_color = readable(p.accent, p.bg, p.fg, 4.5);
    v.selection.bg_fill = p.sel;
    v.selection.stroke = Stroke::new(1.0, readable(p.accent, p.sel, p.fg, 4.5));
    v.window_stroke = Stroke::new(1.0, p.border);
    v.window_corner_radius = CornerRadius::same(10);
    v.menu_corner_radius = CornerRadius::same(8);
    // Button and input look from the WebView app's .btn/.input: bg3 fill, 5 px corners.
    let r = CornerRadius::same(6);
    v.interact_cursor = Some(egui::CursorIcon::PointingHand);
    let bg4 = bg4(p);
    let w = &mut v.widgets;
    w.noninteractive.bg_fill = p.bg;
    w.noninteractive.weak_bg_fill = p.bg;
    w.noninteractive.bg_stroke = Stroke::new(1.0, p.border);
    w.noninteractive.fg_stroke = Stroke::new(1.0, p.fg);
    w.noninteractive.corner_radius = r;
    w.inactive.bg_fill = p.bg3;
    w.inactive.weak_bg_fill = p.bg3;
    w.inactive.bg_stroke = Stroke::new(1.0, border2(p));
    w.inactive.fg_stroke = Stroke::new(1.0, p.fg);
    w.inactive.corner_radius = r;
    w.hovered.bg_fill = bg4;
    w.hovered.weak_bg_fill = bg4;
    w.hovered.bg_stroke = Stroke::new(1.0, mix(border2(p), p.accent, 0.45));
    w.hovered.fg_stroke = Stroke::new(1.0, p.fg);
    w.hovered.corner_radius = r;
    w.active.bg_fill = mix(p.bg3, p.accent, if p.dark { 0.28 } else { 0.16 });
    w.active.weak_bg_fill = w.active.bg_fill;
    w.active.bg_stroke = Stroke::new(1.0, p.accent);
    w.active.fg_stroke = Stroke::new(1.0, p.fg);
    w.active.corner_radius = r;
    w.open.bg_fill = p.bg3;
    w.open.weak_bg_fill = p.bg3;
    w.open.corner_radius = r;
    v.widgets.hovered.expansion = 0.0;
    v.widgets.active.expansion = 0.0;
    v
}

/// Linear blend of two colours (t = 0 gives a, 1 gives b).
pub fn mix(a: Color32, b: Color32, t: f32) -> Color32 {
    // Color32 channels are already premultiplied: blend them as they are (premultiplying them again
    // darkened translucent colours), with t kept in 0..1 so the result stays valid.
    let t = t.clamp(0.0, 1.0);
    let l = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
    Color32::from_rgba_premultiplied(l(a.r(), b.r()), l(a.g(), b.g()), l(a.b(), b.b()), l(a.a(), b.a()))
}

/// WCAG relative luminance of a colour (0 black to 1 white; alpha ignored).
pub fn luminance(c: Color32) -> f32 {
    let lin = |v: u8| {
        let s = v as f32 / 255.0;
        if s <= 0.04045 { s / 12.92 } else { ((s + 0.055) / 1.055).powf(2.4) }
    };
    0.2126 * lin(c.r()) + 0.7152 * lin(c.g()) + 0.0722 * lin(c.b())
}

/// WCAG contrast ratio of two colours, 1 to 21 (4.5 for body text, 3 for large text and icons).
pub fn contrast(a: Color32, b: Color32) -> f32 {
    let (x, y) = (luminance(a), luminance(b));
    (x.max(y) + 0.05) / (x.min(y) + 0.05)
}

/// `c` moved toward `toward` in 5 % steps until it has `min` contrast on `bg`: an accent keeps its
/// hue but gets dark (or light) enough to read as text.
pub fn readable(c: Color32, bg: Color32, toward: Color32, min: f32) -> Color32 {
    (0..=20).map(|i| mix(c, toward, i as f32 * 0.05)).find(|x| contrast(*x, bg) >= min).unwrap_or(toward)
}

fn apply_rest(ctx: &egui::Context, p: &Palette) {
    ctx.set_theme(if p.dark { egui::Theme::Dark } else { egui::Theme::Light });
    ctx.all_styles_mut(|s| {
        s.animation_time = 0.14;
        s.visuals.widgets.hovered.expansion = 0.0;
        s.visuals.widgets.active.expansion = 0.0;
        s.visuals.popup_shadow = egui::epaint::Shadow { offset: [0, 6], blur: 20, spread: 0, color: Color32::from_black_alpha(if p.dark { 110 } else { 36 }) };
        s.visuals.window_shadow = egui::epaint::Shadow { offset: [0, 10], blur: 32, spread: 0, color: Color32::from_black_alpha(if p.dark { 120 } else { 40 }) };
        s.visuals.selection.bg_fill = p.sel;
        s.spacing.scroll = egui::style::ScrollStyle::floating();
        s.spacing.scroll.bar_width = 8.0;
        s.interaction.tooltip_delay = 0.35;
        s.spacing.item_spacing = egui::vec2(6.0, 5.0);
        s.spacing.button_padding = egui::vec2(11.0, 4.0);
        s.spacing.interact_size.y = 26.0;
        s.spacing.menu_margin = egui::Margin::same(4);
        // 13 px UI text like the WebView app (body 13, small 11, mono 12.5).
        use egui::{FontFamily, FontId, TextStyle};
        s.text_styles = [
            (TextStyle::Small, FontId::new(11.0, FontFamily::Proportional)),
            (TextStyle::Body, FontId::new(13.0, FontFamily::Proportional)),
            (TextStyle::Button, FontId::new(13.0, FontFamily::Proportional)),
            (TextStyle::Heading, FontId::new(18.0, FontFamily::Proportional)),
            (TextStyle::Monospace, FontId::new(12.5, FontFamily::Monospace)),
        ]
        .into();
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
    // Semibold and bold, like the WebView app's font-weight 600/700 headings.
    add("seguisb", "seguisb.ttf", semibold(), true);
    add("seguisym-sb", "seguisym.ttf", semibold(), false);
    add("segoeuib", "segoeuib.ttf", bold(), true);
    add("seguisym-b", "seguisym.ttf", bold(), false);
    add("segoeui-sb-fallback", "segoeui.ttf", semibold(), false);
    add("segoeui-b-fallback", "segoeui.ttf", bold(), false);
    // egui panics on an empty family: fall back to the built-in font when Segoe UI is missing.
    for fam in [semibold(), bold()] {
        let base = fonts.families.get(&FontFamily::Proportional).cloned().unwrap_or_default();
        let list = fonts.families.entry(fam).or_default();
        if list.is_empty() {
            *list = base;
        }
    }
    ctx.set_fonts(fonts);
}

/// `--bg4`: one step above bg3 (hover on buttons).
pub fn bg4(p: &Palette) -> Color32 {
    mix(p.bg3, if p.dark { Color32::WHITE } else { Color32::BLACK }, if p.dark { 0.05 } else { 0.05 })
}

/// `--border2`: a stronger border for buttons and inputs.
pub fn border2(p: &Palette) -> Color32 {
    mix(p.border, if p.dark { Color32::WHITE } else { Color32::BLACK }, 0.08)
}

/// The preset applied last (for widgets that are not handed the palette).
pub fn current(ctx: &egui::Context) -> Palette {
    ctx.data(|d| d.get_temp::<Palette>(egui::Id::NULL.with("theme-palette"))).unwrap_or(PRESETS[0])
}

/// Segoe UI Semibold (font-weight 600).
pub fn semibold() -> egui::FontFamily {
    egui::FontFamily::Name("semibold".into())
}

/// Segoe UI Bold (font-weight 700).
pub fn bold() -> egui::FontFamily {
    egui::FontFamily::Name("bold".into())
}

static PRODUCT_COLORS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

/// false: Database and API follow the shared background instead of Strata's / Relay's colours.
pub fn set_product_colors(on: bool) {
    PRODUCT_COLORS.store(on, std::sync::atomic::Ordering::Relaxed);
}

fn shift(c: Color32, toward: Color32, t: f32) -> Color32 {
    mix(c, toward, t)
}

/// A preset with the user's own background and / or accent: the other surfaces are derived from
/// the background (lighter steps on dark, darker steps on light), text follows its brightness.
pub fn customize(base: Palette, bg: Option<[u8; 3]>, accent: Option<[u8; 3]>) -> Palette {
    let mut p = base;
    if let Some([r, g, b]) = bg {
        let c = Color32::from_rgb(r, g, b);
        let lum = 0.2126 * r as f32 + 0.7152 * g as f32 + 0.0722 * b as f32;
        let dark = lum < 128.0;
        let step = if dark { Color32::WHITE } else { Color32::BLACK };
        p.dark = dark;
        p.bg = c;
        p.bg2 = shift(c, step, if dark { 0.05 } else { 0.035 });
        p.bg3 = shift(c, step, if dark { 0.09 } else { 0.07 });
        p.panel = shift(c, step, if dark { 0.03 } else { 0.022 });
        p.border = shift(c, step, if dark { 0.15 } else { 0.13 });
        let fg = if dark { DARK_FG } else { LIGHT_FG };
        p.fg = fg.0;
        p.fg2 = fg.1;
        p.fg3 = fg.2;
        p.sel = mix(c, p.accent, if dark { 0.32 } else { 0.2 });
    }
    if let Some([r, g, b]) = accent {
        p.accent = Color32::from_rgb(r, g, b);
        p.sel = mix(p.bg, p.accent, if p.dark { 0.32 } else { 0.2 });
    }
    p
}

/// Strata DB Studio's own colours (from the WebView app): a deep navy in dark mode.
pub fn strata(p: &Palette) -> Palette {
    if !PRODUCT_COLORS.load(std::sync::atomic::Ordering::Relaxed) {
        return *p;
    }
    if !p.dark {
        return Palette { accent: hex(0x7c5cff), sel: hex(0xe4ddff), ..*p };
    }
    Palette {
        bg: hex(0x0b0e14),
        bg2: hex(0x10141d),
        bg3: hex(0x181e2c),
        panel: hex(0x10141d),
        border: hex(0x232a3b),
        accent: hex(0x7c5cff),
        sel: hex(0x2b2f55),
        fg: hex(0xe6e8ee),
        fg2: hex(0xa3aab8),
        fg3: hex(0x6f788a),
        ..*p
    }
}

/// Relay's own colours: violet accent, a slightly blue-grey frame around white content.
pub fn relay(p: &Palette) -> Palette {
    if !PRODUCT_COLORS.load(std::sync::atomic::Ordering::Relaxed) {
        return *p;
    }
    if p.dark {
        return Palette { accent: hex(0x8b7bff), sel: hex(0x34305e), ..*p };
    }
    Palette {
        bg: hex(0xffffff),
        bg2: hex(0xf6f7fb),
        bg3: hex(0xeef0f6),
        panel: hex(0xf6f7fb),
        // #e3e6ee was 1.249:1 on white, too faint for an outline.
        border: hex(0xe2e5ed),
        accent: hex(0x6e5ce8),
        sel: hex(0xe3e3f8),
        ..*p
    }
}

/// Stronger text and borders: secondary text close to the main text, clearer lines.
pub fn high_contrast(mut p: Palette) -> Palette {
    p.fg = if p.dark { Color32::from_rgb(0xf6, 0xf7, 0xf9) } else { Color32::from_rgb(0x0b, 0x0d, 0x10) };
    p.fg2 = mix(p.fg2, p.fg, 0.6);
    p.fg3 = mix(p.fg3, p.fg, 0.5);
    p.border = mix(p.border, p.fg, 0.35);
    p.sel = mix(p.sel, p.accent, 0.25);
    p
}

/// Spacing for "compact", "normal" or "comfy" (after `apply`).
pub fn set_density(ctx: &egui::Context, density: &str) {
    let (gap, pad, h) = match density {
        "compact" => (egui::vec2(5.0, 3.0), egui::vec2(8.0, 2.0), 22.0),
        "comfy" => (egui::vec2(8.0, 7.0), egui::vec2(13.0, 6.0), 30.0),
        _ => (egui::vec2(6.0, 5.0), egui::vec2(11.0, 4.0), 26.0),
    };
    ctx.all_styles_mut(|s| {
        s.spacing.item_spacing = gap;
        s.spacing.button_padding = pad;
        s.spacing.interact_size.y = h;
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every palette the app can show: each preset, Strata's and Relay's versions of it, and its
    /// high-contrast variant.
    fn palettes() -> Vec<(String, Palette)> {
        let mut out = Vec::new();
        for p in PRESETS {
            out.push((p.id.to_string(), *p));
            out.push((format!("strata({})", p.id), strata(p)));
            out.push((format!("relay({})", p.id), relay(p)));
            out.push((format!("high_contrast({})", p.id), high_contrast(*p)));
        }
        out
    }

    #[test]
    fn contrast_matches_wcag() {
        assert!((luminance(Color32::WHITE) - 1.0).abs() < 1e-5);
        assert!(luminance(Color32::BLACK).abs() < 1e-6);
        assert!((contrast(Color32::BLACK, Color32::WHITE) - 21.0).abs() < 1e-3);
        assert_eq!(contrast(Color32::WHITE, Color32::BLACK), contrast(Color32::BLACK, Color32::WHITE));
        // Known values: #777 on white is 4.48:1, #767676 (the lightest grey that passes 4.5) 4.54:1.
        assert!((contrast(hex(0x777777), Color32::WHITE) - 4.48).abs() < 0.01);
        assert!((contrast(hex(0x767676), Color32::WHITE) - 4.54).abs() < 0.01);
        assert!((contrast(hex(0x2f6fe4), hex(0x2f6fe4)) - 1.0).abs() < 1e-6);
    }

    #[test]
    fn palettes_meet_wcag_contrast() {
        type Pair = fn(&Palette) -> (Color32, Color32);
        // White on accent (primary buttons) is held to 3:1, not 4.5: the dark presets' #4f8cff gives
        // 3.22:1, and a blue dark enough for 4.5 would cut accent text on Dark from 5.1:1 to 3.7:1.
        let checks: &[(&str, Pair, f32)] = &[
            ("fg on bg", |p| (p.fg, p.bg), 4.5),
            ("fg on bg2", |p| (p.fg, p.bg2), 4.5),
            ("fg on bg3", |p| (p.fg, p.bg3), 4.5),
            ("fg on panel", |p| (p.fg, p.panel), 4.5),
            ("fg2 on bg", |p| (p.fg2, p.bg), 4.5),
            ("fg2 on bg2", |p| (p.fg2, p.bg2), 4.5),
            ("fg3 (hints) on bg", |p| (p.fg3, p.bg), 3.0),
            ("accent text on bg", |p| (p.accent, p.bg), 3.0),
            ("white on accent", |p| (Color32::WHITE, p.accent), 3.0),
            ("sel against bg", |p| (p.sel, p.bg), 1.15),
            ("fg on sel", |p| (p.fg, p.sel), 4.5),
            ("border against bg", |p| (p.border, p.bg), 1.25),
        ];
        let mut fails = Vec::new();
        for (name, p) in palettes() {
            for (what, pair, min) in checks {
                let (a, b) = pair(&p);
                let c = contrast(a, b);
                if c < *min {
                    fails.push(format!("{name}: {what} is {c:.3}, needs {min}"));
                }
            }
        }
        assert!(fails.is_empty(), "contrast too low:\n{}", fails.join("\n"));
    }

    #[test]
    fn visuals_keep_accent_text_readable() {
        for (name, p) in palettes() {
            let v = visuals(&p);
            let link = v.hyperlink_color;
            let sel_text = v.selection.stroke.color;
            assert!(contrast(link, p.bg) >= 4.5, "{name}: link {:.2}", contrast(link, p.bg));
            assert!(contrast(sel_text, p.sel) >= 4.5, "{name}: selected text {:.2}", contrast(sel_text, p.sel));
            // The same stroke outlines a focused text field, and the accent rings a focused button.
            assert!(contrast(sel_text, p.bg) >= 3.0, "{name}: focused field outline");
            assert!(contrast(v.widgets.active.bg_stroke.color, p.bg) >= 3.0, "{name}: focus ring");
            // A disabled label (egui fades it to disabled_alpha) should still be legible.
            let disabled = mix(p.bg, p.fg, v.disabled_alpha);
            assert!(contrast(disabled, p.bg) >= 3.0, "{name}: disabled text {:.2}", contrast(disabled, p.bg));
        }
    }

    #[test]
    fn readable_keeps_colours_that_already_pass() {
        let (accent, bg) = (hex(0x4f8cff), hex(0x1e1f22));
        assert_eq!(readable(accent, bg, DARK_FG.0, 4.5), accent);
        // #2f6fe4 on its light selection #cfe0ff is 3.49:1: darkened toward fg, still a blue.
        let r = readable(hex(0x2f6fe4), hex(0xcfe0ff), LIGHT_FG.0, 4.5);
        assert!(contrast(r, hex(0xcfe0ff)) >= 4.5);
        assert!(r.b() > r.r() && r.b() > r.g(), "{r:?} is no longer blue");
        // Nothing to reach: falls back to the target colour.
        assert_eq!(readable(hex(0x808080), hex(0x808080), hex(0x808080), 4.5), hex(0x808080));
    }
}
