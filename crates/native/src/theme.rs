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

/// A preset by id, or a saved custom theme (`custom:<name>`); White when neither exists.
pub fn by_id(id: &str) -> Palette {
    if let Some(name) = id.strip_prefix(CUSTOM_PREFIX) {
        if let Some(t) = find_custom(name) {
            return palette_of(&t);
        }
    }
    preset(id)
}

/// A built-in preset only (White when unknown).
fn preset(id: &str) -> Palette {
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

// ---------------------------------------------------------------------------------------------
// Contrast checks, shared by the tests and the theme editor's warnings.

/// One WCAG pair every palette must meet: `key` names it for auto-fix, `label` is the Vietnamese
/// text the editor shows (through i18n::t).
#[derive(Clone, Copy)]
pub struct Check {
    pub key: &'static str,
    pub label: &'static str,
    pub pair: fn(&Palette) -> (Color32, Color32),
    pub min: f32,
}

/// White on accent (primary buttons) is held to 3:1, not 4.5: the dark presets' #4f8cff gives
/// 3.22:1, and a blue dark enough for 4.5 would cut accent text on Dark from 5.1:1 to 3.7:1.
pub const CHECKS: &[Check] = &[
    Check { key: "fg-bg", label: "Chữ trên nền", pair: |p| (p.fg, p.bg), min: 4.5 },
    Check { key: "fg-bg2", label: "Chữ trên bề mặt", pair: |p| (p.fg, p.bg2), min: 4.5 },
    Check { key: "fg-bg3", label: "Chữ trên nút", pair: |p| (p.fg, p.bg3), min: 4.5 },
    Check { key: "fg-panel", label: "Chữ trên thanh công cụ", pair: |p| (p.fg, p.panel), min: 4.5 },
    Check { key: "fg2-bg", label: "Chữ phụ trên nền", pair: |p| (p.fg2, p.bg), min: 4.5 },
    Check { key: "fg2-bg2", label: "Chữ phụ trên bề mặt", pair: |p| (p.fg2, p.bg2), min: 4.5 },
    Check { key: "fg3-bg", label: "Gợi ý trên nền", pair: |p| (p.fg3, p.bg), min: 3.0 },
    Check { key: "disabled-bg", label: "Chữ bị vô hiệu trên nền", pair: |p| (mix(p.bg, p.fg, DISABLED_ALPHA), p.bg), min: 3.0 },
    Check { key: "accent-bg", label: "Màu nhấn trên nền", pair: |p| (p.accent, p.bg), min: 3.0 },
    Check { key: "white-accent", label: "Chữ trắng trên nút chính", pair: |p| (Color32::WHITE, p.accent), min: 3.0 },
    Check { key: "sel-bg", label: "Vùng chọn so với nền", pair: |p| (p.sel, p.bg), min: 1.15 },
    Check { key: "fg-sel", label: "Chữ trên vùng chọn", pair: |p| (p.fg, p.sel), min: 4.5 },
    Check { key: "border-bg", label: "Viền so với nền", pair: |p| (p.border, p.bg), min: 1.25 },
];

/// egui's `Visuals::disabled_alpha` (0.5 in both light and dark).
const DISABLED_ALPHA: f32 = 0.5;

/// The checks a palette fails, with the ratio it has.
pub fn contrast_issues(p: &Palette) -> Vec<(Check, f32)> {
    CHECKS
        .iter()
        .filter_map(|c| {
            let (a, b) = (c.pair)(p);
            let r = contrast(a, b);
            (r < c.min).then_some((*c, r))
        })
        .collect()
}

// ---------------------------------------------------------------------------------------------
// Custom themes: a name and five colours, saved in native-themes.json.

/// Ids of custom themes in settings (`custom:<name>`), so `by_id` finds them like presets.
pub const CUSTOM_PREFIX: &str = "custom:";

/// A theme the user made: the preset it started from and its five chosen colours ("#rrggbb").
/// Every other colour (bg3, panel, secondary text, hints, selection) is derived in `palette_of`.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct CustomTheme {
    pub name: String,
    /// The preset it started from (fills nothing today, kept so a later field has a default).
    #[serde(default)]
    pub base: String,
    pub bg: String,
    pub surface: String,
    pub text: String,
    pub border: String,
    pub accent: String,
}

impl CustomTheme {
    /// A custom theme holding a palette's chosen colours.
    pub fn from_palette(name: &str, p: &Palette) -> Self {
        let base = match p.id.strip_prefix(CUSTOM_PREFIX).and_then(find_custom) {
            Some(t) => t.base,
            None => p.id.to_string(),
        };
        CustomTheme { name: name.trim().to_string(), base, bg: to_hex(p.bg), surface: to_hex(p.bg2), text: to_hex(p.fg), border: to_hex(p.border), accent: to_hex(p.accent) }
    }

    /// The palette id settings keep for this theme.
    pub fn id(&self) -> String {
        format!("{CUSTOM_PREFIX}{}", self.name)
    }

    fn colors(&self) -> Option<[Color32; 5]> {
        Some([parse_hex(&self.bg)?, parse_hex(&self.surface)?, parse_hex(&self.text)?, parse_hex(&self.border)?, parse_hex(&self.accent)?])
    }

    fn set_colors(&mut self, c: [Color32; 5]) {
        self.bg = to_hex(c[0]);
        self.surface = to_hex(c[1]);
        self.text = to_hex(c[2]);
        self.border = to_hex(c[3]);
        self.accent = to_hex(c[4]);
    }

    fn valid(&self) -> bool {
        let n = self.name.trim();
        !n.is_empty() && n.chars().count() <= 40 && self.colors().is_some()
    }
}

/// "#rrggbb" (alpha dropped).
pub fn to_hex(c: Color32) -> String {
    format!("#{:02x}{:02x}{:02x}", c.r(), c.g(), c.b())
}

/// "#rrggbb", "rrggbb" or "#rgb".
pub fn parse_hex(s: &str) -> Option<Color32> {
    let s = s.trim().trim_start_matches('#');
    let s: String = match s.len() {
        3 => s.chars().flat_map(|c| [c, c]).collect(),
        6 => s.to_string(),
        _ => return None,
    };
    let v = u32::from_str_radix(&s, 16).ok()?;
    Some(hex(v))
}

/// Names of saved themes as `&'static str` for `Palette::id`/`label`; each name is leaked once.
fn intern(s: &str) -> &'static str {
    static NAMES: std::sync::Mutex<Vec<&'static str>> = std::sync::Mutex::new(Vec::new());
    let mut names = NAMES.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(n) = names.iter().find(|n| **n == s) {
        return n;
    }
    let n: &'static str = Box::leak(s.to_string().into_boxed_str());
    names.push(n);
    n
}

/// The full palette of a saved custom theme (id `custom:<name>`, label its name).
pub fn palette_of(t: &CustomTheme) -> Palette {
    palette_with(t, intern(&t.id()), intern(t.name.trim()))
}

/// The custom theme's colours, derived the way `customize` derives a custom background: the
/// background picks light or dark and the selection, the surface gives bg2 / bg3 / panel, and the
/// secondary text and hints are the text blended toward the background, kept readable. The
/// result goes through `visuals`, `bg4`, `border2`, `strata`, `relay` and `high_contrast` like any
/// preset, so the whole app follows it.
fn palette_with(t: &CustomTheme, id: &'static str, label: &'static str) -> Palette {
    let fallback = preset(&t.base);
    let [bg, surface, text, border, accent] = t.colors().unwrap_or([fallback.bg, fallback.bg2, fallback.fg, fallback.border, fallback.accent]);
    let mut p = customize(fallback, Some([bg.r(), bg.g(), bg.b()]), Some([accent.r(), accent.g(), accent.b()]));
    let step = if p.dark { Color32::WHITE } else { Color32::BLACK };
    p.id = id;
    p.label = label;
    p.bg2 = surface;
    p.bg3 = shift(surface, step, if p.dark { 0.045 } else { 0.035 });
    p.panel = mix(bg, surface, 0.5);
    p.border = border;
    p.fg = text;
    // Like the presets: secondary text about a quarter of the way to the background, hints half.
    let fg2 = mix(text, bg, 0.28);
    p.fg2 = readable(readable(fg2, bg, text, 4.5), surface, text, 4.5);
    p.fg3 = readable(mix(text, bg, 0.5), bg, text, 3.0);
    p
}

/// The palette shown while editing (not interned: the name changes with every key).
fn preview_palette(t: &CustomTheme) -> Palette {
    palette_with(t, "custom:preview", "Preview")
}

/// The theme with its colours nudged, a little at a time, until every check in `CHECKS` passes:
/// text toward black / white first (keeping hue where `readable` can), then the surface or
/// background away from the text, the accent toward the contrast it lacks, and the border out of
/// the background. Gives up after a fixed number of rounds (the editor then still warns).
pub fn auto_fix(t: &CustomTheme) -> CustomTheme {
    let mut t = t.clone();
    let Some(mut c) = t.colors() else { return t };
    for _ in 0..60 {
        t.set_colors(c);
        let p = preview_palette(&t);
        let issues = contrast_issues(&p);
        if issues.is_empty() {
            break;
        }
        let ext = if p.dark { Color32::WHITE } else { Color32::BLACK };
        let other = if p.dark { Color32::BLACK } else { Color32::WHITE };
        let at_ext = contrast(c[2], ext) < 1.05;
        let [bg, surface, text, border, accent] = c;
        let key = issues[0].0.key;
        let min = issues[0].0.min;
        match key {
            "fg-bg" | "fg-bg2" | "fg-bg3" | "fg-panel" | "fg-sel" => {
                let on = match key {
                    "fg-bg" => p.bg,
                    "fg-bg2" => p.bg2,
                    "fg-bg3" => p.bg3,
                    "fg-panel" => p.panel,
                    _ => p.sel,
                };
                if !at_ext {
                    c[2] = readable(text, on, ext, min);
                } else if matches!(key, "fg-bg2" | "fg-bg3" | "fg-panel") {
                    c[1] = mix(surface, other, 0.2);
                } else {
                    c[0] = mix(bg, other, 0.2);
                }
            }
            "fg2-bg" | "fg2-bg2" | "fg3-bg" | "disabled-bg" => {
                if !at_ext {
                    c[2] = mix(text, ext, 0.25);
                } else if key == "fg2-bg2" {
                    c[1] = mix(surface, other, 0.2);
                } else {
                    c[0] = mix(bg, other, 0.2);
                }
            }
            "accent-bg" | "white-accent" => {
                let mut a = accent;
                if contrast(a, bg) < 3.0 {
                    a = readable(a, bg, ext, 3.0);
                }
                if contrast(Color32::WHITE, a) < 3.0 {
                    a = readable(a, Color32::WHITE, Color32::BLACK, 3.0);
                }
                // Both cannot hold on this background (a mid-grey dark one): move the background.
                if contrast(a, bg) < 3.0 {
                    c[0] = mix(bg, other, 0.2);
                }
                c[4] = a;
            }
            "sel-bg" => c[4] = mix(accent, ext, 0.15),
            "border-bg" => c[3] = readable(border, bg, ext, min),
            _ => break,
        }
    }
    t.set_colors(c);
    t
}

static CUSTOM: std::sync::Mutex<Option<Vec<CustomTheme>>> = std::sync::Mutex::new(None);

fn themes_path() -> std::path::PathBuf {
    devsuite_server::default_data_dir().join("native-themes.json")
}

/// Reads a theme file: `{"themes": [...]}` (native-themes.json), a list, or a single exported
/// theme. Entries without a name or with a bad colour are skipped.
pub fn parse_themes(s: &str) -> Result<Vec<CustomTheme>, String> {
    #[derive(serde::Deserialize)]
    #[serde(untagged)]
    enum File {
        Wrapped { themes: Vec<serde_json::Value> },
        List(Vec<serde_json::Value>),
        One(serde_json::Value),
    }
    let file: File = serde_json::from_str(s).map_err(|e| e.to_string())?;
    let values = match file {
        File::Wrapped { themes } => themes,
        File::List(v) => v,
        File::One(v) => vec![v],
    };
    Ok(values.into_iter().filter_map(|v| serde_json::from_value::<CustomTheme>(v).ok()).filter(CustomTheme::valid).map(|mut t| {
        t.name = t.name.trim().to_string();
        t
    }).collect())
}

/// The JSON of native-themes.json (also what an export writes, with one theme).
pub fn themes_json(themes: &[CustomTheme]) -> String {
    serde_json::to_string_pretty(&serde_json::json!({ "version": 1, "themes": themes })).unwrap_or_default()
}

fn with_custom<R>(f: impl FnOnce(&mut Vec<CustomTheme>) -> R) -> R {
    let mut g = CUSTOM.lock().unwrap_or_else(|e| e.into_inner());
    let list = g.get_or_insert_with(|| {
        if cfg!(test) {
            return Vec::new();
        }
        std::fs::read_to_string(themes_path()).ok().and_then(|s| parse_themes(&s).ok()).unwrap_or_default()
    });
    f(list)
}

/// Writes native-themes.json (never in tests or in screenshot mode).
fn persist(list: &[CustomTheme]) -> Result<(), String> {
    if cfg!(test) || std::env::var_os("DEVSUITE_NATIVE_SHOT").is_some() {
        return Ok(());
    }
    let path = themes_path();
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    std::fs::write(&path, themes_json(list)).map_err(|e| e.to_string())
}

fn find_custom(name: &str) -> Option<CustomTheme> {
    with_custom(|l| l.iter().find(|t| t.name == name).cloned())
}

/// Saved custom themes, by name, as palettes ready to apply (id `custom:<name>`).
pub fn custom_themes() -> Vec<(String, Palette)> {
    with_custom(|l| l.clone()).iter().map(|t| (t.name.clone(), palette_of(t))).collect()
}

/// Presets first, then the custom themes: everything a theme menu can list.
pub fn all_themes() -> Vec<Palette> {
    PRESETS.iter().copied().chain(custom_themes().into_iter().map(|(_, p)| p)).collect()
}

/// Saves a custom theme, replacing one with the same name. Returns its palette.
pub fn save_custom(t: &CustomTheme) -> Result<Palette, String> {
    if !t.valid() {
        return Err(crate::i18n::t("Tên hoặc màu không hợp lệ").to_string());
    }
    let mut t = t.clone();
    t.name = t.name.trim().to_string();
    let list = with_custom(|l| {
        match l.iter_mut().find(|x| x.name == t.name) {
            Some(x) => *x = t.clone(),
            None => l.push(t.clone()),
        }
        l.clone()
    });
    persist(&list)?;
    Ok(palette_of(&t))
}

/// Deletes a custom theme by name.
pub fn delete_custom(name: &str) -> Result<(), String> {
    let list = with_custom(|l| {
        l.retain(|t| t.name != name);
        l.clone()
    });
    persist(&list)
}

// ---------------------------------------------------------------------------------------------
// The editor.

/// State of the custom theme editor: the theme being edited and the hex fields being typed.
#[derive(Clone)]
pub struct ThemeEditor {
    theme: CustomTheme,
    hex: [String; 5],
    sample: String,
}

impl ThemeEditor {
    /// Starts from a palette (the current one, a preset or a custom theme).
    pub fn new(current: &Palette) -> Self {
        let name = match current.id.strip_prefix(CUSTOM_PREFIX) {
            Some(n) => n.to_string(),
            None => crate::i18n::t("Giao diện của tôi").to_string(),
        };
        let mut e = ThemeEditor { theme: CustomTheme::from_palette(&name, current), hex: Default::default(), sample: crate::i18n::t("Ô nhập mẫu").to_string() };
        e.sync_hex();
        e
    }

    fn sync_hex(&mut self) {
        let t = &self.theme;
        self.hex = [t.bg.clone(), t.surface.clone(), t.text.clone(), t.border.clone(), t.accent.clone()];
    }

    fn start_from(&mut self, p: &Palette) {
        let name = std::mem::take(&mut self.theme.name);
        self.theme = CustomTheme::from_palette(&name, p);
        self.theme.name = match p.id.strip_prefix(CUSTOM_PREFIX) {
            Some(n) => n.to_string(),
            None => name,
        };
        self.sync_hex();
    }

    /// Draws the editor. Returns the saved palette when the user presses "Lưu và dùng": the shell
    /// then sets its preset to `palette.id` (and clears its own custom bg / accent).
    pub fn ui(&mut self, ui: &mut egui::Ui, p: &Palette) -> Option<Palette> {
        use crate::i18n::{t, tf};
        use crate::kit;
        let mut out = None;
        let label = |ui: &mut egui::Ui, s: &str| ui.label(egui::RichText::new(s).size(11.0).family(semibold()).color(p.fg3));

        // Start from a preset or a saved theme.
        ui.horizontal(|ui| {
            ui.set_min_height(30.0);
            ui.label(t("Bắt đầu từ"));
            egui::ComboBox::from_id_salt("theme-editor-base").selected_text(t("Chọn…")).width(190.0).show_ui(ui, |ui| {
                for pal in all_themes() {
                    let text = if pal.id.starts_with(CUSTOM_PREFIX) { format!("★ {}", pal.label) } else { pal.label.to_string() };
                    if ui.selectable_label(false, text).clicked() {
                        self.start_from(&pal);
                    }
                }
            });
            ui.label(t("Tên"));
            ui.add_sized([180.0, 30.0], egui::TextEdit::singleline(&mut self.theme.name).char_limit(40).align(egui::Align2::LEFT_CENTER));
        });
        ui.add_space(6.0);

        let preview = preview_palette(&self.theme);
        let issues = contrast_issues(&preview);
        ui.horizontal_top(|ui| {
            // Colour pickers.
            ui.vertical(|ui| {
                ui.set_width(250.0);
                label(ui, t("MÀU"));
                let names = [t("Nền"), t("Bề mặt"), t("Chữ"), t("Viền"), t("Màu nhấn")];
                let mut colors = self.theme.colors().unwrap_or([preview.bg, preview.bg2, preview.fg, preview.border, preview.accent]);
                let mut changed = false;
                for (i, name) in names.iter().enumerate() {
                    ui.horizontal(|ui| {
                        ui.set_min_height(30.0);
                        let mut rgb = [colors[i].r(), colors[i].g(), colors[i].b()];
                        if egui::color_picker::color_edit_button_srgb(ui, &mut rgb).changed() {
                            colors[i] = Color32::from_rgb(rgb[0], rgb[1], rgb[2]);
                            self.hex[i] = to_hex(colors[i]);
                            changed = true;
                        }
                        let r = ui.add_sized([84.0, 26.0], egui::TextEdit::singleline(&mut self.hex[i]).font(egui::TextStyle::Monospace).char_limit(7).align(egui::Align2::LEFT_CENTER));
                        if r.changed() {
                            if let Some(c) = parse_hex(&self.hex[i]) {
                                colors[i] = c;
                                changed = true;
                            }
                        }
                        if r.lost_focus() {
                            self.hex[i] = to_hex(colors[i]);
                        }
                        ui.label(*name);
                    });
                }
                if changed {
                    self.theme.set_colors(colors);
                }
            });
            ui.add_space(8.0);
            ui.vertical(|ui| {
                label(ui, t("XEM TRƯỚC"));
                preview_card(ui, &preview, &mut self.sample);
            });
        });

        // Contrast warnings.
        ui.add_space(6.0);
        label(ui, t("ĐỘ TƯƠNG PHẢN"));
        let (ok_c, bad_c) = (readable(hex(0x1f8a5b), p.bg, p.fg, 4.5), readable(if p.dark { hex(0xff7b72) } else { hex(0xd1242f) }, p.bg, p.fg, 4.5));
        if issues.is_empty() {
            ui.label(egui::RichText::new(format!("✓ {}", t("Mọi cặp màu đều đủ tương phản (WCAG)"))).color(ok_c));
        } else {
            for (c, r) in &issues {
                ui.label(egui::RichText::new(tf(format!("⚠ {}: {:.2}:1, cần {}:1", t(c.label), r, c.min))).color(bad_c));
            }
        }

        // Actions.
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            if ui.add_enabled(!issues.is_empty(), kit::primary(t("Tự sửa tương phản"), p).min_size(egui::vec2(0.0, 30.0))).on_hover_text(t("Chỉnh nhẹ chữ, nền và màu nhấn cho đến khi đủ tương phản")).clicked() {
                self.theme = auto_fix(&self.theme);
                self.sync_hex();
            }
            let save = kit::primary(t("Lưu và dùng"), p).min_size(egui::vec2(0.0, 30.0));
            if ui.add_enabled(self.theme.valid(), save).clicked() {
                match save_custom(&self.theme) {
                    Ok(pal) => {
                        kit::toast(ui.ctx(), kit::Kind::Ok, tf(format!("Đã lưu giao diện {}", self.theme.name.trim())));
                        out = Some(pal);
                    }
                    Err(e) => kit::toast(ui.ctx(), kit::Kind::Error, e),
                }
            }
            if kit::btn(ui, p, "", t("Nhập…")).on_hover_text(t("Nhập giao diện từ file JSON")).clicked() {
                if let Some(path) = rfd::FileDialog::new().set_title(t("Nhập giao diện")).add_filter("JSON", &["json"]).pick_file() {
                    match std::fs::read_to_string(&path).map_err(|e| e.to_string()).and_then(|s| parse_themes(&s)) {
                        Ok(list) if !list.is_empty() => {
                            let n = list.len();
                            let mut err = None;
                            for th in &list {
                                if let Err(e) = save_custom(th) {
                                    err = Some(e);
                                }
                            }
                            self.theme = list[0].clone();
                            self.sync_hex();
                            match err {
                                Some(e) => kit::toast(ui.ctx(), kit::Kind::Error, e),
                                None => kit::toast(ui.ctx(), kit::Kind::Ok, tf(format!("Đã nhập {n} giao diện"))),
                            }
                        }
                        Ok(_) => kit::toast(ui.ctx(), kit::Kind::Error, t("File không có giao diện hợp lệ")),
                        Err(e) => kit::toast(ui.ctx(), kit::Kind::Error, e),
                    }
                }
            }
            if kit::btn(ui, p, "", t("Xuất…")).on_hover_text(t("Lưu giao diện này ra file JSON")).clicked() && self.theme.valid() {
                let file = format!("{}.devsuite-theme.json", self.theme.name.trim().replace(['\\', '/', ':', '*', '?', '"', '<', '>', '|'], "_"));
                if let Some(path) = rfd::FileDialog::new().set_title(t("Xuất giao diện")).set_file_name(file).add_filter("JSON", &["json"]).save_file() {
                    match std::fs::write(&path, themes_json(std::slice::from_ref(&self.theme))) {
                        Ok(()) => kit::toast(ui.ctx(), kit::Kind::Ok, tf(format!("Đã xuất {}", path.display()))),
                        Err(e) => kit::toast(ui.ctx(), kit::Kind::Error, e.to_string()),
                    }
                }
            }
            let saved = find_custom(self.theme.name.trim()).is_some();
            if saved && kit::btn(ui, p, "", t("Xoá")).on_hover_text(t("Xoá giao diện tuỳ chỉnh này")).clicked() {
                match delete_custom(self.theme.name.trim()) {
                    Ok(()) => kit::toast(ui.ctx(), kit::Kind::Info, tf(format!("Đã xoá giao diện {}", self.theme.name.trim()))),
                    Err(e) => kit::toast(ui.ctx(), kit::Kind::Error, e),
                }
            }
        });
        out
    }
}

/// A small mock of the app in the edited colours: text levels, a link, a selected row, a field,
/// a button and a primary button on a surface.
fn preview_card(ui: &mut egui::Ui, pp: &Palette, sample: &mut String) {
    use crate::i18n::t;
    ui.scope(|ui| {
        ui.style_mut().visuals = visuals(pp);
        egui::Frame::new().fill(pp.bg).stroke(Stroke::new(1.0, pp.border)).corner_radius(10).inner_margin(12).show(ui, |ui| {
            ui.set_width(300.0);
            ui.label(egui::RichText::new(t("Tiêu đề")).family(semibold()).size(15.0).color(pp.fg));
            ui.label(egui::RichText::new(t("Chữ phụ: mô tả ngắn")).color(pp.fg2));
            ui.label(egui::RichText::new(t("Gợi ý: chữ mờ nhất")).size(11.0).color(pp.fg3));
            ui.add_enabled(false, egui::Label::new(t("Chữ bị vô hiệu")));
            let _ = ui.link(t("Một liên kết"));
            let (r, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 24.0), egui::Sense::hover());
            ui.painter().rect_filled(r, 5.0, pp.sel);
            ui.painter().text(egui::pos2(r.left() + 8.0, r.center().y), egui::Align2::LEFT_CENTER, t("Dòng đang chọn"), egui::FontId::proportional(13.0), pp.fg);
            ui.add_space(4.0);
            egui::Frame::new().fill(pp.bg2).stroke(Stroke::new(1.0, pp.border)).corner_radius(8).inner_margin(8).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.add_sized([ui.available_width(), 26.0], egui::TextEdit::singleline(sample).align(egui::Align2::LEFT_CENTER));
                ui.horizontal(|ui| {
                    let _ = crate::kit::btn(ui, pp, "", t("Nút"));
                    let _ = ui.add(crate::kit::primary(t("Nút chính"), pp).min_size(egui::vec2(0.0, 30.0)));
                    let _ = ui.add(egui::Button::new(egui::RichText::new(t("Bề mặt")).color(pp.fg2)).fill(pp.panel).stroke(Stroke::new(1.0, border2(pp))).min_size(egui::vec2(0.0, 30.0)));
                });
            });
        });
    });
}

/// The editor without state in the shell: the state lives in egui memory until `reset_editor`.
pub fn editor_ui(ui: &mut egui::Ui, current: &Palette) -> Option<Palette> {
    let id = egui::Id::NULL.with("theme-editor-state");
    let mut ed = ui.ctx().data(|d| d.get_temp::<ThemeEditor>(id)).unwrap_or_else(|| ThemeEditor::new(current));
    let out = ed.ui(ui, current);
    ui.ctx().data_mut(|d| d.insert_temp(id, ed));
    out
}

/// Forgets the editor's state, so the next `editor_ui` starts from the then-current palette.
pub fn reset_editor(ctx: &egui::Context) {
    ctx.data_mut(|d| d.remove::<ThemeEditor>(egui::Id::NULL.with("theme-editor-state")));
}

/// The editor in its own window ("Tuỳ chỉnh giao diện"). Closing it resets the editor.
pub fn editor_window(ctx: &egui::Context, open: &mut bool, current: &Palette) -> Option<Palette> {
    if !*open {
        return None;
    }
    let mut out = None;
    egui::Window::new(crate::i18n::t("Tuỳ chỉnh giao diện")).id(egui::Id::NULL.with("theme-editor-window")).open(open).collapsible(false).resizable(false).default_width(600.0).show(ctx, |ui| {
        out = editor_ui(ui, current);
    });
    if !*open {
        reset_editor(ctx);
    }
    out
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
        // The same checks the theme editor warns about (CHECKS).
        let mut fails = Vec::new();
        for (name, p) in palettes() {
            for (c, r) in contrast_issues(&p) {
                fails.push(format!("{name}: {} is {r:.3}, needs {}", c.key, c.min));
            }
        }
        assert!(fails.is_empty(), "contrast too low:\n{}", fails.join("\n"));
    }

    #[test]
    fn disabled_alpha_matches_egui() {
        assert_eq!(Visuals::light().disabled_alpha, DISABLED_ALPHA);
        assert_eq!(Visuals::dark().disabled_alpha, DISABLED_ALPHA);
    }

    fn theme(name: &str, bg: u32, surface: u32, text: u32, border: u32, accent: u32) -> CustomTheme {
        let mut t = CustomTheme { name: name.into(), base: "white".into(), bg: String::new(), surface: String::new(), text: String::new(), border: String::new(), accent: String::new() };
        t.set_colors([hex(bg), hex(surface), hex(text), hex(border), hex(accent)]);
        t
    }

    #[test]
    fn hex_round_trips() {
        assert_eq!(to_hex(hex(0x2f6fe4)), "#2f6fe4");
        assert_eq!(parse_hex("#2f6fe4"), Some(hex(0x2f6fe4)));
        assert_eq!(parse_hex(" 2F6FE4 "), Some(hex(0x2f6fe4)));
        assert_eq!(parse_hex("#abc"), Some(hex(0xaabbcc)));
        assert_eq!(parse_hex("#12345"), None);
        assert_eq!(parse_hex("#zzzzzz"), None);
    }

    #[test]
    fn custom_theme_json_round_trips() {
        let a = theme("Ocean", 0x0f1b2d, 0x16243a, 0xe6edf5, 0x2a3a55, 0x3fa7ff);
        let b = theme("Sand", 0xfbf6ec, 0xf1e9d8, 0x2b2620, 0xdccfb5, 0xb5571d);
        let json = themes_json(&[a.clone(), b.clone()]);
        assert_eq!(parse_themes(&json).unwrap(), vec![a.clone(), b.clone()]);
        // An exported single theme, a bare list and a bare object all import.
        assert_eq!(parse_themes(&serde_json::to_string(&a).unwrap()).unwrap(), vec![a.clone()]);
        assert_eq!(parse_themes(&serde_json::to_string(&vec![b.clone()]).unwrap()).unwrap(), vec![b.clone()]);
        // A missing `base` defaults; bad entries are skipped; broken JSON is an error.
        let s = r##"{"themes":[{"name":" X ","bg":"#fff","surface":"#eee","text":"#111","border":"#ccc","accent":"#06c"},
            {"name":"","bg":"#fff","surface":"#eee","text":"#111","border":"#ccc","accent":"#06c"},
            {"name":"Bad","bg":"nope","surface":"#eee","text":"#111","border":"#ccc","accent":"#06c"},
            {"name":"Partial"}]}"##;
        let got = parse_themes(s).unwrap();
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].name, "X");
        assert_eq!(got[0].base, "");
        assert!(parse_themes("{not json").is_err());
    }

    #[test]
    fn custom_palette_is_derived_like_presets() {
        // A theme made from a preset's own colours keeps those colours and passes every check.
        for p in PRESETS {
            let t = CustomTheme::from_palette("Copy", p);
            let c = preview_palette(&t);
            assert_eq!(c.dark, p.dark, "{}", p.id);
            assert_eq!((c.bg, c.bg2, c.fg, c.border, c.accent), (p.bg, p.bg2, p.fg, p.border, p.accent), "{}", p.id);
            let issues: Vec<_> = contrast_issues(&c).iter().map(|(k, r)| format!("{} {r:.2}", k.key)).collect();
            assert!(issues.is_empty(), "{}: {issues:?}", p.id);
            // And its derived variants (Strata, Relay, high contrast) stay readable too.
            for v in [strata(&c), relay(&c), high_contrast(c)] {
                assert!(contrast_issues(&v).is_empty(), "{}: variant fails", p.id);
            }
        }
        let t = theme("Night", 0x101418, 0x181e24, 0xe8eaed, 0x2c343c, 0x5aa9ff);
        let p = palette_of(&t);
        assert_eq!(p.id, "custom:Night");
        assert_eq!(p.label, "Night");
        assert!(p.dark);
        // Secondary text and hints are derived readable even though the user never picks them.
        assert!(contrast(p.fg2, p.bg) >= 4.5 && contrast(p.fg2, p.bg2) >= 4.5);
        assert!(contrast(p.fg3, p.bg) >= 3.0);
        assert!(contrast(p.fg3, p.bg) < contrast(p.fg2, p.bg) && contrast(p.fg2, p.bg) < contrast(p.fg, p.bg));
        // bg3 one step from the surface, the panel between bg and surface, like the presets.
        assert!(luminance(p.bg3) > luminance(p.bg2) && luminance(p.panel) >= luminance(p.bg));
        let l = palette_of(&theme("Day", 0xffffff, 0xf2f3f5, 0x1a1a1a, 0xd5d8dc, 0x2f6fe4));
        assert!(!l.dark && luminance(l.bg3) < luminance(l.bg2));
    }

    #[test]
    fn contrast_issues_flag_bad_custom_palettes() {
        // Grey text on grey: fails body text, hints and the border.
        let p = preview_palette(&theme("Muddy", 0x808080, 0x858585, 0x9a9a9a, 0x828282, 0x8a8a8a));
        let keys: Vec<&str> = contrast_issues(&p).iter().map(|(c, _)| c.key).collect();
        for k in ["fg-bg", "fg-bg2", "accent-bg", "border-bg"] {
            assert!(keys.contains(&k), "{k} not flagged in {keys:?}");
        }
        // A yellow accent on white: accent text and white-on-accent both fail.
        let p = preview_palette(&theme("Lemon", 0xffffff, 0xf3f4f6, 0x1f2328, 0xd8dce1, 0xffe14d));
        let keys: Vec<&str> = contrast_issues(&p).iter().map(|(c, _)| c.key).collect();
        assert!(keys.contains(&"accent-bg") && keys.contains(&"white-accent"), "{keys:?}");
        assert!(!keys.contains(&"fg-bg"));
    }

    #[test]
    fn auto_fix_reaches_the_thresholds() {
        let mut cases = vec![
            theme("Muddy", 0x808080, 0x858585, 0x9a9a9a, 0x828282, 0x8a8a8a),
            theme("Lemon", 0xffffff, 0xf3f4f6, 0x1f2328, 0xd8dce1, 0xffe14d),
            theme("Navy", 0x0b1020, 0x2a3350, 0x3a4560, 0x0c1122, 0x0000ff),
            theme("Mid", 0x777777, 0x6a6a6a, 0xffffff, 0x777777, 0x4f8cff),
            theme("Inverted", 0xffffff, 0x202020, 0x1f2328, 0xffffff, 0x2f6fe4),
            theme("Same", 0x336699, 0x336699, 0x336699, 0x336699, 0x336699),
            theme("Black", 0x000000, 0x000000, 0x000000, 0x000000, 0x000000),
            theme("White", 0xffffff, 0xffffff, 0xffffff, 0xffffff, 0xffffff),
        ];
        // Plus a deterministic spread of random themes.
        let mut s: u32 = 0x9e3779b9;
        let mut next = || {
            s ^= s << 13;
            s ^= s >> 17;
            s ^= s << 5;
            s & 0xffffff
        };
        for i in 0..400 {
            cases.push(theme(&format!("R{i}"), next(), next(), next(), next(), next()));
        }
        let mut fails = Vec::new();
        for t in &cases {
            let fixed = auto_fix(t);
            assert_eq!(fixed.name, t.name);
            let issues = contrast_issues(&preview_palette(&fixed));
            if !issues.is_empty() {
                let what: Vec<_> = issues.iter().map(|(c, r)| format!("{} {r:.2}", c.key)).collect();
                fails.push(format!("{} {:?} -> {:?}: {what:?}", t.name, t.colors().map(|c| c.map(to_hex)), fixed.colors().map(|c| c.map(to_hex))));
            }
        }
        assert!(fails.is_empty(), "{} of {} not fixed:\n{}", fails.len(), cases.len(), fails.join("\n"));
    }

    #[test]
    fn auto_fix_keeps_good_themes_unchanged() {
        for p in PRESETS {
            let t = CustomTheme::from_palette("Keep", p);
            assert_eq!(auto_fix(&t), t, "{}", p.id);
        }
        // A small failure moves the accent, keeping it blue.
        let t = theme("Pale", 0xffffff, 0xf3f4f6, 0x1f2328, 0xd8dce1, 0x8fb8ff);
        let f = auto_fix(&t);
        let a = parse_hex(&f.accent).unwrap();
        assert!(a.b() > a.r() && a.b() > a.g(), "{}", f.accent);
        assert_eq!((f.bg.as_str(), f.text.as_str()), ("#ffffff", "#1f2328"));
    }

    #[test]
    fn saved_custom_themes_resolve_by_id() {
        let t = theme("Test-resolve", 0x101418, 0x181e24, 0xe8eaed, 0x2c343c, 0x5aa9ff);
        let p = save_custom(&t).unwrap();
        assert_eq!(p.id, "custom:Test-resolve");
        let back = by_id(&t.id());
        assert_eq!((back.id, back.bg, back.accent, back.dark), (p.id, p.bg, p.accent, true));
        assert!(custom_themes().iter().any(|(n, _)| n == "Test-resolve"));
        assert!(all_themes().iter().any(|x| x.id == "custom:Test-resolve"));
        // Saving the same name again replaces it.
        let mut t2 = t.clone();
        t2.accent = "#ff8800".into();
        save_custom(&t2).unwrap();
        assert_eq!(by_id(&t.id()).accent, hex(0xff8800));
        assert_eq!(custom_themes().iter().filter(|(n, _)| n == "Test-resolve").count(), 1);
        delete_custom("Test-resolve").unwrap();
        assert_eq!(by_id(&t.id()).id, "white");
        assert!(save_custom(&theme("  ", 0, 0, 0, 0, 0)).is_err());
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
