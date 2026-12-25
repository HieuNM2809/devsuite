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

// fg3 (hints, counts, captions) is 11-12 px text in hundreds of places, so it is held to WCAG AA
// 4.5:1 on the background, the surfaces and the toolbar (and 3:1 on buttons): #747d87 / #7d828a read
// 3.5-4.2:1. fg2 moved one step further from fg3 so the three levels stay apart.
const LIGHT_FG: (Color32, Color32, Color32) = (hex(0x1f2328), hex(0x4f5761), hex(0x616972));
const DARK_FG: (Color32, Color32, Color32) = (hex(0xdfe1e5), hex(0xb0b4ba), hex(0x92969d));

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

// Accents are used as text (links, active tabs, matches) on bg / bg2 / panel, so they hold 4.5:1
// there; light ones also carry white button labels at 4.5:1. The dark accents cannot do both (see
// CHECKS): they are as light as text needs and `accent_fill` darkens them for white labels. The
// dark selection is deep enough for secondary text on a selected row (#2f4a7a gave 3.9:1).
pub const PRESETS: &[Palette] = &[
    light!("white", "White", 0xffffff, 0xf3f4f6, 0xe9ebee, 0xf7f8fa, 0xd8dce1, 0x2e69d6, 0xcfe0ff),
    light!("paper", "Paper (warm)", 0xfffdf8, 0xf6f1e7, 0xece5d6, 0xfaf6ee, 0xe2d9c7, 0x2e69d6, 0xcfe0ff),
    light!("mist", "Mist (soft blue)", 0xfbfcfe, 0xeef2f8, 0xe2e8f2, 0xf3f6fb, 0xd6deea, 0x2e69d6, 0xcfe0ff),
    light!("mint", "Mint", 0xfbfefc, 0xedf6f1, 0xdfeee6, 0xf3faf6, 0xd2e5da, 0x1f7d55, 0xcdeedd),
    light!("rose", "Rose", 0xfffbfc, 0xfbf0f3, 0xf4e2e8, 0xfdf5f7, 0xecd6de, 0xbb436b, 0xf6d3df),
    dark!("dark", "Dark", 0x1e1f22, 0x2b2d30, 0x313338, 0x232428, 0x3a3c41, 0x5691ff, 0x2d4671),
    dark!("midnight", "Midnight (navy)", 0x0f1626, 0x172033, 0x1e2940, 0x131b2c, 0x26324a, 0x5691ff, 0x24406e),
    dark!("graphite", "Graphite (black)", 0x121212, 0x1b1b1c, 0x232325, 0x161617, 0x2c2c2f, 0x5691ff, 0x2d4671),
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

/// The width of a check mark and of a slider handle's outline, the same in every state so that
/// hovering does not make the mark jump.
const CHECK_W: f32 = 1.8;

/// egui visuals for a palette: also used to give Strata and Relay their own colours inside a view.
pub fn visuals(p: &Palette) -> Visuals {
    let mut v = if p.dark { Visuals::dark() } else { Visuals::light() };
    v.panel_fill = p.bg;
    v.window_fill = p.bg;
    v.extreme_bg_color = p.bg;
    v.faint_bg_color = p.bg2;
    v.override_text_color = Some(p.fg);
    // Accent as text must stay readable: links on the background, the surfaces and the toolbar
    // (#2f6fe4 was 4.2:1 on White's bg2), and selected text in a text field, which egui paints in
    // selection.stroke on sel (that stroke also outlines a focused field).
    let surfaces = [p.bg, p.bg2, p.panel];
    v.hyperlink_color = readable_on(p.accent, &surfaces, p.fg, 4.5);
    v.selection.bg_fill = p.sel;
    v.selection.stroke = Stroke::new(1.0, readable(p.accent, p.sel, p.fg, 4.5));
    // egui's own "weak" text (RichText::weak, text field hints) was the text at 60 % alpha: 4.2:1
    // on White and 3.9:1 on its surfaces. The secondary text colour is held to 4.5:1 everywhere.
    v.weak_text_color = Some(p.fg2);
    // egui's warning orange and error red were 2.9:1 and 4.0:1 on White: the app's amber and red,
    // darkened (or lightened) until they read on every surface.
    v.warn_fg_color = readable_on(crate::kit::AMBER, &surfaces, p.fg, 4.5);
    v.error_fg_color = readable_on(crate::kit::RED, &surfaces, p.fg, 4.5);
    // Inline code on the button colour (egui's fixed grey 48 vanished on a dark grey custom theme).
    v.code.bg_color = p.bg3;
    // The text cursor and the IME underline in the accent, readable on a field (fields use bg).
    let caret = readable_on(p.accent, &[p.bg, p.bg2], p.fg, 3.0);
    v.text_cursor.stroke.color = caret;
    v.ime_composition.active_underline_stroke.color = caret;
    v.ime_composition.inactive_underline_stroke.color = mix(p.bg, caret, 0.5);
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
    // Unchecked boxes, radio rings and slider rails: a step above bg3 on dark themes, where bg3 in a
    // card (bg2) could hardly be seen.
    w.inactive.bg_fill = if p.dark { mix(p.bg3, p.fg, 0.08) } else { p.bg3 };
    // Combo boxes and egui buttons look like `kit::btn` beside them: bg2, bg3 on hover.
    w.inactive.weak_bg_fill = p.bg2;
    w.inactive.bg_stroke = Stroke::new(1.0, border2(p));
    // Not text (that is `override_text_color`): the combo arrow, the check mark and the outline of
    // a slider's handle. Near the text colour and 1.8 px wide: a 1 px tick in fg2 on a grey box read
    // as a disabled checkbox.
    w.inactive.fg_stroke = Stroke::new(CHECK_W, mix(p.fg2, p.fg, 0.75));
    w.inactive.corner_radius = r;
    w.hovered.bg_fill = bg4;
    w.hovered.weak_bg_fill = p.bg3;
    w.hovered.bg_stroke = Stroke::new(1.0, mix(border2(p), p.accent, 0.45));
    w.hovered.fg_stroke = Stroke::new(CHECK_W, p.fg);
    w.hovered.corner_radius = r;
    w.active.bg_fill = mix(p.bg3, p.accent, if p.dark { 0.28 } else { 0.16 });
    w.active.weak_bg_fill = w.active.bg_fill;
    w.active.bg_stroke = Stroke::new(1.0, p.accent);
    w.active.fg_stroke = Stroke::new(CHECK_W, p.fg);
    w.active.corner_radius = r;
    w.open.bg_fill = p.bg3;
    w.open.weak_bg_fill = p.bg3;
    // An open combo box kept egui's grey outline and black text: it now looks hovered.
    w.open.bg_stroke = w.hovered.bg_stroke;
    w.open.fg_stroke = Stroke::new(1.0, p.fg);
    w.open.corner_radius = r;
    v.widgets.hovered.expansion = 0.0;
    v.widgets.active.expansion = 0.0;
    v.handle_shape = egui::style::HandleShape::Circle;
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
    readable_on(c, &[bg], toward, min)
}

/// `readable` on several backgrounds at once: the first 5 % step toward `toward` that has `min`
/// contrast on all of them (for a colour drawn on the background, the surfaces and the toolbar).
pub fn readable_on(c: Color32, bgs: &[Color32], toward: Color32, min: f32) -> Color32 {
    (0..=20).map(|i| mix(c, toward, i as f32 * 0.05)).find(|x| bgs.iter().all(|b| contrast(*x, *b) >= min)).unwrap_or(toward)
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
        s.spacing.scroll = scroll_style();
        s.interaction.tooltip_delay = 0.35;
        // Tooltips wrap at a readable line length instead of egui's 500 px.
        s.spacing.tooltip_width = TOOLTIP_W;
        s.spacing.item_spacing = egui::vec2(6.0, 5.0);
        s.spacing.button_padding = egui::vec2(11.0, 4.0);
        s.spacing.interact_size.y = 26.0;
        // Also the padding of tooltips and small popups: at 4 px their text touched the border.
        s.spacing.menu_margin = egui::Margin::same(6);
        s.spacing.window_margin = egui::Margin::same(12);
        // Checkboxes and radio buttons: a 16 px box with air before its label (egui: 14 and 4).
        s.spacing.icon_width = 16.0;
        s.spacing.icon_width_inner = 9.0;
        s.spacing.icon_spacing = 6.0;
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

/// The widest a tooltip gets before it wraps (about 55 characters of 13 px text).
pub const TOOLTIP_W: f32 = 360.0;

/// Scroll bars: hidden until the pointer is over the scroll area, then a thin soft handle (text
/// colour at low opacity, so it reads on every theme without the hard black/white bar) that widens
/// to 8 px and darkens when the pointer reaches it. Rounded by the widgets' 6 px corners.
pub fn scroll_style() -> egui::style::ScrollStyle {
    egui::style::ScrollStyle {
        bar_width: 8.0,
        floating_width: 3.0,
        handle_min_length: 24.0,
        bar_inner_margin: 3.0,
        bar_outer_margin: 1.0,
        active_handle_opacity: 0.32,
        interact_handle_opacity: 0.55,
        active_background_opacity: 0.0,
        interact_background_opacity: 0.5,
        ..egui::style::ScrollStyle::floating()
    }
}

/// Fonts: Segoe UI (full Vietnamese) with emoji and symbol fallbacks, Cascadia/Consolas for mono.
pub fn install_fonts(ctx: &egui::Context) {
    use egui::{FontData, FontDefinitions, FontFamily};
    let mut fonts = FontDefinitions::default();
    let dir = std::path::Path::new(r"C:\Windows\Fonts");
    let mut add = |name: &str, file: &str, family: FontFamily, front: bool| {
        if let Ok(bytes) = std::fs::read(dir.join(file)) {
            let mut data = FontData::from_owned(bytes);
            // Segoe UI sits low in its row and Consolas high: both to the middle, so text lines up
            // with the icons and the buttons around it.
            data.tweak.y_offset_factor = if name == "consola" { 0.07 } else { -0.08 };
            fonts.font_data.insert(name.into(), std::sync::Arc::new(data));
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
    // Text boxes are monospace: symbols and emoji need a font there too.
    if fonts.font_data.contains_key("seguisym") {
        fonts.families.entry(FontFamily::Monospace).or_default().push("seguisym".into());
    }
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

/// The fill for a solid button with a white label: the accent, darkened until the label has 4.5:1
/// (WCAG AA for 13 px text). The light presets' accents already pass and come back unchanged.
pub fn accent_fill(p: &Palette) -> Color32 {
    readable(p.accent, Color32::WHITE, Color32::BLACK, 4.5)
}

/// `--bg4`: one step above bg3 (hover on buttons).
pub fn bg4(p: &Palette) -> Color32 {
    mix(p.bg3, if p.dark { Color32::WHITE } else { Color32::BLACK }, 0.05)
}

/// `--border2`: a stronger border for buttons and inputs.
pub fn border2(p: &Palette) -> Color32 {
    mix(p.border, if p.dark { Color32::WHITE } else { Color32::BLACK }, 0.14)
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
/// the background (lighter steps on dark, darker steps on light), text follows its brightness and
/// is pushed toward black / white until it reads on every surface.
pub fn customize(base: Palette, bg: Option<[u8; 3]>, accent: Option<[u8; 3]>) -> Palette {
    let mut p = base;
    if let Some([r, g, b]) = bg {
        let c = Color32::from_rgb(r, g, b);
        // Light text or dark, whichever reads better (WCAG luminance): the old gamma-space
        // `luma < 128` put light text on mid reds and blues where dark text has more contrast.
        let dark = contrast(DARK_FG.0, c) > contrast(LIGHT_FG.0, c);
        let step = if dark { Color32::WHITE } else { Color32::BLACK };
        p.dark = dark;
        p.bg = c;
        p.bg2 = shift(c, step, if dark { 0.05 } else { 0.035 });
        p.bg3 = shift(c, step, if dark { 0.09 } else { 0.07 });
        p.panel = shift(c, step, if dark { 0.03 } else { 0.022 });
        p.border = shift(c, step, if dark { 0.15 } else { 0.13 });
        let fg = if dark { DARK_FG } else { LIGHT_FG };
        let surfaces = [p.bg, p.bg2, p.bg3, p.panel];
        p.fg = readable_on(fg.0, &surfaces, step, 4.5);
        p.fg2 = readable_on(fg.1, &surfaces, p.fg, 4.5);
        p.fg3 = readable_on(fg.2, &[p.bg, p.bg2], p.fg, 4.5);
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
        return own_colours(p, Palette { accent: hex(0x7155e6), sel: hex(0xe4ddff), ..*p });
    }
    let own = Palette {
        bg: hex(0x0b0e14),
        bg2: hex(0x10141d),
        bg3: hex(0x181e2c),
        panel: hex(0x10141d),
        border: hex(0x232a3b),
        // Lighter than the light theme's violet: #7c5cff was 4.2:1 as text on the panel.
        accent: hex(0x9980ff),
        sel: hex(0x2b2f55),
        fg: hex(0xe6e8ee),
        fg2: hex(0xa3aab8),
        fg3: hex(0x7e8697),
        ..*p
    };
    own_colours(p, own)
}

/// Whether `high_contrast` made this palette: its text colour is one no preset uses.
fn is_high_contrast(p: &Palette) -> bool {
    p.fg == if p.dark { HC_FG_DARK } else { HC_FG_LIGHT }
}

/// A product's palette (`own`, built on `p`) with contrast mode kept: the colours a product sets
/// itself replaced the ones the mode had strengthened, so the mode did nothing in Database (dark)
/// and lost its borders in API (light). Colours taken over from `p` are already strong.
fn own_colours(p: &Palette, mut own: Palette) -> Palette {
    if !is_high_contrast(p) {
        return own;
    }
    let strong = high_contrast(own);
    if own.fg != p.fg {
        own.fg = strong.fg;
        own.fg2 = strong.fg2;
        own.fg3 = strong.fg3;
    }
    if own.border != p.border {
        own.border = strong.border;
    }
    own.sel = strong.sel;
    own
}

/// The palette before contrast mode (`high_contrast` of a preset, with or without the user's own
/// background and accent), so a theme made from it does not keep the mode's text and borders.
fn without_contrast(p: &Palette) -> Palette {
    if !is_high_contrast(p) {
        return *p;
    }
    let base = by_id(p.id);
    let own = |c: Color32, of: Color32| (c != of).then(|| [c.r(), c.g(), c.b()]);
    customize(base, own(p.bg, base.bg), own(p.accent, base.accent))
}

/// Relay's own colours: violet accent, a slightly blue-grey frame around white content.
pub fn relay(p: &Palette) -> Palette {
    if !PRODUCT_COLORS.load(std::sync::atomic::Ordering::Relaxed) {
        return *p;
    }
    if p.dark {
        return own_colours(p, Palette { accent: hex(0x9283ff), sel: hex(0x34305e), ..*p });
    }
    let own = Palette {
        bg: hex(0xffffff),
        bg2: hex(0xf6f7fb),
        bg3: hex(0xeef0f6),
        panel: hex(0xf6f7fb),
        // #e3e6ee was 1.249:1 on white, too faint for an outline.
        border: hex(0xe2e5ed),
        accent: hex(0x6a59df),
        sel: hex(0xe3e3f8),
        ..*p
    };
    own_colours(p, own)
}

/// The text of contrast mode, on dark and on light themes.
const HC_FG_DARK: Color32 = hex(0xf6f7f9);
const HC_FG_LIGHT: Color32 = hex(0x0b0d10);

/// Stronger text and borders: secondary text close to the main text, clearer lines.
pub fn high_contrast(mut p: Palette) -> Palette {
    p.fg = if p.dark { HC_FG_DARK } else { HC_FG_LIGHT };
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

/// White on accent is held to 3:1 here, not 4.5: on a dark theme one colour cannot be both 4.5:1
/// text on the surfaces and 4.5:1 under a white label (Dark's #5691ff is 4.5 and 3.05). Solid
/// buttons should fill with `accent_fill`, which meets 4.5. Hints are body-size text: 4.5:1.
pub const CHECKS: &[Check] = &[
    Check { key: "fg-bg", label: "Chữ trên nền", pair: |p| (p.fg, p.bg), min: 4.5 },
    Check { key: "fg-bg2", label: "Chữ trên bề mặt", pair: |p| (p.fg, p.bg2), min: 4.5 },
    Check { key: "fg-bg3", label: "Chữ trên nút", pair: |p| (p.fg, p.bg3), min: 4.5 },
    Check { key: "fg-panel", label: "Chữ trên thanh công cụ", pair: |p| (p.fg, p.panel), min: 4.5 },
    Check { key: "fg2-bg", label: "Chữ phụ trên nền", pair: |p| (p.fg2, p.bg), min: 4.5 },
    Check { key: "fg2-bg2", label: "Chữ phụ trên bề mặt", pair: |p| (p.fg2, p.bg2), min: 4.5 },
    Check { key: "fg3-bg", label: "Gợi ý trên nền", pair: |p| (p.fg3, p.bg), min: 4.5 },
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
    // from_str_radix takes a leading '+': "#+abcde" must not parse.
    if !s.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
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
    // The chosen text decides light or dark, not the background alone: white text on a mid grey is
    // a dark theme even where `customize` would pick dark text for that grey.
    p.dark = luminance(text) > luminance(bg);
    p.sel = mix(bg, accent, if p.dark { 0.32 } else { 0.2 });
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
    p.fg3 = readable(mix(text, bg, 0.5), bg, text, 4.5);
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

// ---------------------------------------------------------------------------------------------
// The theme file. Written atomically (temp file + rename). A file that cannot be read is copied to
// `native-themes.json.bad-<ms>` and the store refuses to write until the user reloads it (after
// fixing it) or chooses to overwrite it, so a broken file never silently erases every theme.

/// The saved custom themes and the state of native-themes.json.
#[derive(Default)]
struct Store {
    themes: Vec<CustomTheme>,
    /// What went wrong reading the file, for the editor's banner.
    error: Option<String>,
    /// The file is unreadable: nothing is written until `reload_store` or `overwrite_bad_store`.
    blocked: bool,
    /// The copy made of the broken file, when one could be made.
    copy: Option<std::path::PathBuf>,
}

static STORE: std::sync::Mutex<Option<Store>> = std::sync::Mutex::new(None);

fn themes_path() -> std::path::PathBuf {
    devsuite_server::default_data_dir().join("native-themes.json")
}

/// Where the store reads and writes: none in tests (they start empty and never touch the disk).
fn store_path() -> Option<std::path::PathBuf> {
    (!cfg!(test)).then(themes_path)
}

/// Whether the store may write files (not in tests, not in screenshot mode).
fn may_write() -> bool {
    !cfg!(test) && std::env::var_os("DEVSUITE_NATIVE_SHOT").is_none()
}

/// Reads a theme file: `{"themes": [...]}` (native-themes.json), a list, or a single exported
/// theme. Entries without a name or with a bad colour are skipped; a name used twice (older builds
/// saved "X" and "X ") gets a free one, so editing or deleting one theme never touches the other.
pub fn parse_themes(s: &str) -> Result<Vec<CustomTheme>, String> {
    parse_themes_counted(s).map(|(v, _)| v)
}

/// `parse_themes`, plus how many entries were skipped as invalid.
fn parse_themes_counted(s: &str) -> Result<(Vec<CustomTheme>, usize), String> {
    #[derive(serde::Deserialize)]
    #[serde(untagged)]
    enum File {
        Wrapped { themes: Vec<serde_json::Value> },
        List(Vec<serde_json::Value>),
        One(serde_json::Value),
    }
    // Notepad and other editors may save with a UTF-8 byte-order mark, which serde rejects.
    let s = s.strip_prefix('\u{feff}').unwrap_or(s);
    let file: File = serde_json::from_str(s).map_err(|e| e.to_string())?;
    let values = match file {
        File::Wrapped { themes } => themes,
        File::List(v) => v,
        File::One(v) if v.is_object() => vec![v],
        File::One(_) => return Err("not a theme file".into()),
    };
    let total = values.len();
    let list: Vec<CustomTheme> = values.into_iter().filter_map(|v| serde_json::from_value::<CustomTheme>(v).ok()).filter(CustomTheme::valid).map(|mut t| {
        t.name = t.name.trim().to_string();
        t
    }).collect();
    let skipped = total - list.len();
    let mut taken: Vec<String> = list.iter().map(|t| t.name.clone()).collect();
    let mut out: Vec<CustomTheme> = Vec::with_capacity(list.len());
    for mut t in list {
        if out.contains(&t) {
            continue;
        }
        if out.iter().any(|x| x.name == t.name) {
            t.name = unique_name(&t.name, &taken.iter().map(String::as_str).collect::<Vec<_>>());
            taken.push(t.name.clone());
        }
        out.push(t);
    }
    Ok((out, skipped))
}

/// The JSON of native-themes.json (also what an export writes, with one theme).
pub fn themes_json(themes: &[CustomTheme]) -> String {
    serde_json::to_string_pretty(&serde_json::json!({ "version": 1, "themes": themes })).unwrap_or_default()
}

/// Writes `data` to `path` through a temp file in the same folder and a rename, so a crash or a
/// full disk leaves either the old file or the new one, never half of one.
///
/// The temp file's name is unique per call (process id and a counter), so two threads saving the
/// same file at once never write into one temp file; the last rename wins with a whole file. The
/// data is flushed to disk before the rename, and the rename is retried for a moment when Windows
/// reports the target busy (an antivirus scan, OneDrive or an editor holding it open).
pub fn write_atomic(path: &std::path::Path, data: &str) -> Result<(), String> {
    use std::io::Write;
    static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    if path.file_name().is_none() {
        return Err(format!("{}: not a file path", path.display()));
    }
    if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let seq = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let tmp = path.with_file_name(format!(".{name}.tmp-{}-{seq}", std::process::id()));
    let res = (|| {
        let mut f = std::fs::OpenOptions::new().write(true).create_new(true).open(&tmp)?;
        f.write_all(data.as_bytes())?;
        f.sync_all()?;
        drop(f);
        replace_file(&tmp, path)
    })();
    if res.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    res.map_err(|e| e.to_string())
}

/// An error Windows gives while another program briefly holds a file: access denied (5), sharing
/// (32) or lock (33) violation.
fn busy_error(e: &std::io::Error) -> bool {
    e.kind() == std::io::ErrorKind::PermissionDenied || matches!(e.raw_os_error(), Some(5 | 32 | 33))
}

/// Renames `from` over `to` (replacing it), retrying for up to ~half a second while the target is
/// busy. For the atomic saves here and in `secure`.
pub(crate) fn replace_file(from: &std::path::Path, to: &std::path::Path) -> std::io::Result<()> {
    let mut wait = 10;
    loop {
        match std::fs::rename(from, to) {
            Err(e) if busy_error(&e) && wait <= 160 => {
                std::thread::sleep(std::time::Duration::from_millis(wait));
                wait *= 2;
            }
            r => return r,
        }
    }
}

/// Copies a broken theme or settings file to `<name>.bad-<ms>` next to it; returns the copy's path.
fn backup_bad(path: &std::path::Path) -> Result<std::path::PathBuf, String> {
    let mut ms = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0);
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let mut bak = path.with_file_name(format!("{name}.bad-{ms}"));
    // Never over an earlier copy.
    while bak.exists() {
        ms += 1;
        bak = path.with_file_name(format!("{name}.bad-{ms}"));
    }
    std::fs::copy(path, &bak).map_err(|e| e.to_string())?;
    Ok(bak)
}

/// Whether `copy` holds exactly what the file at `path` holds now.
fn is_copy_of(copy: &std::path::Path, path: &std::path::Path) -> bool {
    matches!((std::fs::read(copy), std::fs::read(path)), (Ok(a), Ok(b)) if a == b)
}

/// Reads the theme file at `path`. A missing or blank file is an empty store; a file that does not
/// parse (or cannot be read) blocks writing and, when `write` allows, is copied aside, unless `have`
/// is already a copy of it. Entries skipped as invalid in a file that does parse are kept in a copy
/// too, with a warning; without that copy the next save would lose them, so it blocks as well.
fn load_store(path: &std::path::Path, write: bool, have: Option<&std::path::Path>) -> Store {
    use crate::i18n::tf;
    let keep = |what: String| -> (Option<String>, Option<std::path::PathBuf>) {
        if !write {
            return (Some(what), None);
        }
        let copy = match have.filter(|c| is_copy_of(c, path)) {
            Some(c) => Ok(c.to_path_buf()),
            None => backup_bad(path),
        };
        match copy {
            Ok(b) => (Some(tf(format!("{what}. Bản gốc được giữ ở {}", b.display()))), Some(b)),
            Err(e) => (Some(tf(format!("{what}. Không tạo được bản sao: {e}"))), None),
        }
    };
    let s = match std::fs::read_to_string(path) {
        Ok(s) => s,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Store::default(),
        // Not UTF-8 (saved as ANSI or UTF-16), or held by another program.
        Err(e) => {
            let (error, copy) = keep(tf(format!("Không đọc được {}: {e}", path.display())));
            return Store { themes: Vec::new(), error, blocked: true, copy };
        }
    };
    if s.trim_start_matches('\u{feff}').trim().is_empty() {
        return Store::default();
    }
    match parse_themes_counted(&s) {
        Ok((themes, 0)) => Store { themes, ..Store::default() },
        Ok((themes, n)) => {
            let (error, copy) = keep(tf(format!("Bỏ qua {n} giao diện hỏng trong {}", path.display())));
            Store { themes, error, blocked: write && copy.is_none(), copy }
        }
        Err(e) => {
            let (error, copy) = keep(tf(format!("File giao diện {} bị hỏng ({e})", path.display())));
            Store { themes: Vec::new(), error, blocked: true, copy }
        }
    }
}

impl Store {
    /// Applies `f` to a copy of the list, writes it (to `path`, when given) and only then keeps it,
    /// so memory never runs ahead of the file. Refused while the file is blocked.
    fn update<R>(&mut self, path: Option<&std::path::Path>, f: impl FnOnce(&mut Vec<CustomTheme>) -> Result<R, String>) -> Result<R, String> {
        if self.blocked {
            return Err(crate::i18n::t("File giao diện đang bị hỏng: hãy đọc lại hoặc chọn ghi đè trước khi lưu").to_string());
        }
        let mut list = self.themes.clone();
        let r = f(&mut list)?;
        if let Some(path) = path {
            write_atomic(path, &themes_json(&list))?;
        }
        self.themes = list;
        Ok(r)
    }

    /// Reads the file again: themes in memory that the file lacks are merged in (and written).
    fn reload(&mut self, path: &std::path::Path, write: bool) -> Result<usize, String> {
        let fresh = load_store(path, write, self.copy.as_deref());
        self.copy = fresh.copy;
        if fresh.blocked {
            self.error = fresh.error.clone();
            self.blocked = true;
            return Err(fresh.error.unwrap_or_default());
        }
        let mut themes = fresh.themes;
        let missing: Vec<CustomTheme> = self.themes.iter().filter(|t| !themes.iter().any(|x| x.name == t.name)).cloned().collect();
        let merged = missing.len();
        themes.extend(missing);
        if merged > 0 && write {
            write_atomic(path, &themes_json(&themes))?;
        }
        self.themes = themes;
        self.error = fresh.error;
        self.blocked = false;
        Ok(merged)
    }

    /// Lets the next save replace the broken file at `path`, once a copy of it as it is now exists
    /// (made here when there is none yet). Returns the copy made here.
    fn allow_overwrite(&mut self, path: Option<&std::path::Path>) -> Result<Option<std::path::PathBuf>, String> {
        let mut made = None;
        if let Some(path) = path.filter(|_| self.blocked) {
            let gone = matches!(path.try_exists(), Ok(false));
            if !gone && !self.copy.as_deref().is_some_and(|c| is_copy_of(c, path)) {
                made = Some(backup_bad(path).map_err(|e| crate::i18n::tf(format!("Không tạo được bản sao nên chưa ghi đè: {e}")))?);
            }
        }
        self.blocked = false;
        self.error = None;
        self.copy = None;
        Ok(made)
    }
}

fn with_store<R>(f: impl FnOnce(&mut Store) -> R) -> R {
    let mut g = STORE.lock().unwrap_or_else(|e| e.into_inner());
    let store = g.get_or_insert_with(|| match store_path() {
        Some(p) => load_store(&p, may_write(), None),
        None => Store::default(),
    });
    f(store)
}

fn with_custom<R>(f: impl FnOnce(&mut Vec<CustomTheme>) -> R) -> R {
    with_store(|s| f(&mut s.themes))
}

/// Changes the saved list through `Store::update` and native-themes.json.
fn update_custom<R>(f: impl FnOnce(&mut Vec<CustomTheme>) -> Result<R, String>) -> Result<R, String> {
    let path = store_path().filter(|_| may_write());
    with_store(|s| s.update(path.as_deref(), f))
}

/// The problem with native-themes.json, if any, and whether saving is blocked because of it.
pub fn store_status() -> (Option<String>, bool) {
    with_store(|s| (s.error.clone(), s.blocked))
}

/// Whether a copy of the broken native-themes.json was made.
fn store_has_copy() -> bool {
    with_store(|s| s.copy.is_some())
}

/// Reads native-themes.json again (after the user fixed it). Returns how many themes from memory
/// were merged into it.
pub fn reload_store() -> Result<usize, String> {
    let Some(path) = store_path() else { return Ok(0) };
    let write = may_write();
    with_store(|s| s.reload(&path, write))
}

/// Lets the next save replace a broken native-themes.json (its copy `.bad-<ms>` stays); refused when
/// there is no copy and none can be made. Returns the copy made now, if any. Also hides a warning.
pub fn overwrite_bad_store() -> Result<Option<std::path::PathBuf>, String> {
    let path = store_path().filter(|_| may_write());
    with_store(|s| s.allow_overwrite(path.as_deref()))
}

// ---------------------------------------------------------------------------------------------
// Any settings file: the theme file's rule ("a file that cannot be read is kept, never silently
// replaced by defaults") as one helper other tools can adopt.

/// A settings file read by [`load_or_keep`].
pub(crate) struct Kept<T> {
    /// What the file holds, or `T::default()` when it is missing, blank, unreadable or broken.
    pub value: T,
    /// What went wrong (translated, saying where the broken file was copied), for a toast or a
    /// banner. None when the file was fine, missing or blank.
    pub problem: Option<String>,
    /// The file exists but could not be read or parsed: the caller must not write it until the
    /// user reloads it (after fixing it) or chooses to overwrite it.
    pub blocked: bool,
    /// Where the broken file was copied (`<name>.bad-<ms>` next to it), when it was.
    pub copy: Option<std::path::PathBuf>,
}

/// Reads the JSON settings file at `path` without ever losing it, on the model of the theme store
/// (`load_store` / `Store::update`):
///
/// - missing (`NotFound`) or blank: `T::default()`, not blocked — a first start;
/// - parses: the value, not blocked. Give `T` `#[serde(default)]` on every field (and lenient
///   enums) so a file from an older or newer build still parses;
/// - cannot be read (locked by OneDrive or an antivirus, no permission): defaults, blocked, no copy;
/// - does not parse: defaults, blocked, and (when `backup`) copied to `<name>.bad-<ms>`.
///
/// To adopt it in a tool: load with `backup` false in tests and screenshot mode
/// (`DEVSUITE_NATIVE_SHOT`), show `problem` when it is Some, write only through [`write_atomic`]
/// and only while not `blocked`, and give the user a way out: read the file again (call this again
/// with `backup: copy.is_none()`, so a second copy is not made) or overwrite it (clear `blocked`;
/// the `.bad-<ms>` copy stays).
pub(crate) fn load_or_keep<T: serde::de::DeserializeOwned + Default>(path: &std::path::Path, backup: bool) -> Kept<T> {
    use crate::i18n::tf;
    let file = path.display();
    let s = match std::fs::read_to_string(path) {
        Ok(s) => s,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Kept { value: T::default(), problem: None, blocked: false, copy: None },
        Err(e) => return Kept { value: T::default(), problem: Some(tf(format!("Không đọc được {file}: {e}"))), blocked: true, copy: None },
    };
    // Files saved by other editors may start with a UTF-8 byte-order mark, which serde rejects.
    let s = s.strip_prefix('\u{feff}').unwrap_or(&s);
    if s.trim().is_empty() {
        return Kept { value: T::default(), problem: None, blocked: false, copy: None };
    }
    match serde_json::from_str::<T>(s) {
        Ok(value) => Kept { value, problem: None, blocked: false, copy: None },
        Err(e) => {
            let what = tf(format!("File cài đặt {file} bị hỏng ({e})"));
            let (problem, copy) = if !backup {
                (what, None)
            } else {
                match backup_bad(path) {
                    Ok(b) => (tf(format!("{what}. Bản gốc được giữ ở {}", b.display())), Some(b)),
                    Err(e) => (tf(format!("{what}. Không tạo được bản sao: {e}")), None),
                }
            };
            Kept { value: T::default(), problem: Some(problem), blocked: true, copy }
        }
    }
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

/// `want` (trimmed, at most 40 characters) or, when taken, `want (2)`, `want (3)`…
pub fn unique_name(want: &str, taken: &[&str]) -> String {
    // Trimmed after the cut too: a name ending in a space was not "taken", but every save and load
    // trims it to one that is.
    let cut = |n: usize| want.trim().chars().take(n).collect::<String>().trim_end().to_string();
    let (base, full) = (cut(34), cut(40));
    if !taken.contains(&full.as_str()) {
        return full;
    }
    (2..).map(|i| format!("{base} ({i})")).find(|n| !taken.contains(&n.as_str())).unwrap_or(full)
}

fn names(l: &[CustomTheme]) -> Vec<&str> {
    l.iter().map(|t| t.name.as_str()).collect()
}

fn invalid() -> String {
    crate::i18n::t("Tên hoặc màu không hợp lệ").to_string()
}

/// Adds or replaces (same name) a theme in a list.
fn op_save(l: &mut Vec<CustomTheme>, t: &CustomTheme) -> Result<CustomTheme, String> {
    if !t.valid() {
        return Err(invalid());
    }
    let mut t = t.clone();
    t.name = t.name.trim().to_string();
    match l.iter_mut().find(|x| x.name == t.name) {
        Some(x) => *x = t.clone(),
        None => l.push(t.clone()),
    }
    Ok(t)
}

/// Renames a theme in place; the new name must be free.
fn op_rename(l: &mut [CustomTheme], old: &str, new: &str) -> Result<CustomTheme, String> {
    use crate::i18n::tf;
    let new = new.trim();
    let i = l.iter().position(|t| t.name == old).ok_or_else(|| tf(format!("Không có giao diện {old}")))?;
    if new != old && l.iter().any(|t| t.name == new) {
        return Err(tf(format!("Đã có giao diện tên {new}")));
    }
    let mut t = l[i].clone();
    t.name = new.to_string();
    if !t.valid() {
        return Err(invalid());
    }
    l[i] = t.clone();
    Ok(t)
}

/// Copies a theme under a free name, right after the original.
fn op_duplicate(l: &mut Vec<CustomTheme>, name: &str, copy_word: &str) -> Result<CustomTheme, String> {
    let i = l.iter().position(|t| t.name == name).ok_or_else(|| crate::i18n::tf(format!("Không có giao diện {name}")))?;
    let mut t = l[i].clone();
    t.name = unique_name(&format!("{name} {copy_word}"), &names(l));
    l.insert(i + 1, t.clone());
    Ok(t)
}

/// Adds imported themes: one equal to a saved theme is skipped, one whose name is taken by a
/// different theme gets a free name. Returns the themes added (with their final names).
fn op_import(l: &mut Vec<CustomTheme>, incoming: &[CustomTheme]) -> Vec<CustomTheme> {
    let mut added = Vec::new();
    for t in incoming.iter().filter(|t| t.valid()) {
        let mut t = t.clone();
        t.name = t.name.trim().to_string();
        if l.iter().any(|x| x.name == t.name && x.colors() == t.colors()) {
            continue;
        }
        t.name = unique_name(&t.name, &names(l));
        l.push(t.clone());
        added.push(t);
    }
    added
}

/// Saves a custom theme, replacing one with the same name. Returns its palette.
pub fn save_custom(t: &CustomTheme) -> Result<Palette, String> {
    let t = update_custom(|l| op_save(l, t))?;
    Ok(palette_of(&t))
}

/// Deletes a custom theme by name.
pub fn delete_custom(name: &str) -> Result<(), String> {
    update_custom(|l| {
        l.retain(|t| t.name != name);
        Ok(())
    })
}

/// Renames a custom theme. Returns its palette under the new id.
pub fn rename_custom(old: &str, new: &str) -> Result<Palette, String> {
    let t = update_custom(|l| op_rename(l, old, new))?;
    Ok(palette_of(&t))
}

/// Saves a copy of a custom theme ("<name> (bản sao)"). Returns the copy.
pub fn duplicate_custom(name: &str) -> Result<CustomTheme, String> {
    let word = crate::i18n::t("(bản sao)").to_string();
    update_custom(|l| op_duplicate(l, name, &word))
}

/// Saves imported themes (see `op_import`). Returns the ones added.
pub fn import_custom(list: &[CustomTheme]) -> Result<Vec<CustomTheme>, String> {
    update_custom(|l| Ok(op_import(l, list)))
}

// ---------------------------------------------------------------------------------------------
// Contrast suggestions.

/// For a failing check, one colour change that makes it pass: the slot (0 bg, 1 surface, 2 text,
/// 3 border, 4 accent) and its new colour, the smallest 5 % step toward black / white that works.
/// Text moves first; the surface or background only when the text cannot go further.
pub fn suggest(t: &CustomTheme, key: &str) -> Option<(usize, Color32)> {
    let c = t.colors()?;
    let check = CHECKS.iter().find(|k| k.key == key)?;
    let p = preview_palette(t);
    let ext = if p.dark { Color32::WHITE } else { Color32::BLACK };
    let other = if p.dark { Color32::BLACK } else { Color32::WHITE };
    let cands: &[(usize, Color32)] = match key {
        "fg-bg" | "fg-sel" | "fg2-bg" | "fg3-bg" | "disabled-bg" => &[(2, ext), (0, other)],
        "fg-bg2" | "fg-bg3" | "fg-panel" | "fg2-bg2" => &[(2, ext), (1, other)],
        "accent-bg" | "sel-bg" => &[(4, ext), (4, other)],
        "white-accent" => &[(4, Color32::BLACK)],
        "border-bg" => &[(3, ext), (3, other)],
        _ => &[],
    };
    for &(slot, target) in cands {
        for i in 1..=20 {
            let col = mix(c[slot], target, i as f32 * 0.05);
            let mut cc = c;
            cc[slot] = col;
            let mut tt = t.clone();
            tt.set_colors(cc);
            let (a, b) = (check.pair)(&preview_palette(&tt));
            if contrast(a, b) >= check.min {
                return Some((slot, col));
            }
        }
    }
    None
}

/// One colour change that settles every failing check it is listed for.
#[derive(Clone, Copy, PartialEq, Debug)]
struct Fix {
    slot: usize,
    color: Color32,
    /// How many of the failing checks it settles.
    count: usize,
}

/// The suggestions for `keys` (failing checks), one per slot and direction: the strongest of them
/// covers the weaker ones. A pale text colour used to list nearly the same change eight times. The
/// second value says whether some check has no single change (only auto-fix helps).
fn group_fixes(t: &CustomTheme, keys: &[&str]) -> (Vec<Fix>, bool) {
    let Some(cur) = t.colors() else { return (Vec::new(), !keys.is_empty()) };
    let mut fixes: Vec<Fix> = Vec::new();
    let mut none = false;
    for key in keys {
        let Some((slot, color)) = suggest(t, key) else {
            none = true;
            continue;
        };
        let step = |c: Color32| luminance(c) - luminance(cur[slot]);
        match fixes.iter_mut().find(|f| f.slot == slot && (step(f.color) > 0.0) == (step(color) > 0.0)) {
            Some(f) => {
                f.count += 1;
                if step(color).abs() > step(f.color).abs() {
                    f.color = color;
                }
            }
            None => fixes.push(Fix { slot, color, count: 1 }),
        }
    }
    (fixes, none)
}

// ---------------------------------------------------------------------------------------------
// The editor.

/// State of the custom theme editor: the theme being edited and the hex fields being typed.
#[derive(Clone)]
pub struct ThemeEditor {
    theme: CustomTheme,
    hex: [String; 5],
    sample: String,
    /// A saved theme waiting for "Xoá" to be confirmed.
    confirm_delete: Option<String>,
    /// A saved theme being renamed, and the name being typed.
    renaming: Option<(String, String)>,
    /// The theme as it was loaded or last saved: what "unsaved changes" are measured against.
    loaded: CustomTheme,
    /// The saved theme being edited, which saving may replace without a warning.
    editing: Option<String>,
    /// The rename field was just opened and takes the keyboard.
    focus_rename: bool,
}

/// Names of the five colour slots, in `CustomTheme::colors` order.
const SLOTS: [&str; 5] = ["Nền", "Bề mặt", "Chữ", "Viền", "Màu nhấn"];

impl ThemeEditor {
    /// Starts from a palette (the current one, a preset or a custom theme).
    pub fn new(current: &Palette) -> Self {
        let editing = current.id.strip_prefix(CUSTOM_PREFIX).map(str::to_string);
        // A free name: a second new theme used to replace the first "Giao diện của tôi" silently.
        let name = match &editing {
            Some(n) => n.clone(),
            None => with_custom(|l| unique_name(crate::i18n::t("Giao diện của tôi"), &names(l))),
        };
        // The saved theme as it was saved: `current` also has contrast mode and the Windows accent
        // in it, and saving wrote those over the theme's own colours.
        let theme = editing.as_deref().and_then(find_custom).unwrap_or_else(|| CustomTheme::from_palette(&name, &without_contrast(current)));
        let mut e = ThemeEditor {
            loaded: theme.clone(),
            theme,
            editing,
            hex: Default::default(),
            sample: crate::i18n::t("Ô nhập mẫu").to_string(),
            confirm_delete: None,
            renaming: None,
            focus_rename: false,
        };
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
            // Not over the saved theme that was being edited: this is a new one.
            None if self.editing.is_some() => with_custom(|l| unique_name(&name, &names(l))),
            None => name,
        };
        self.mark_loaded(p.id.strip_prefix(CUSTOM_PREFIX).map(str::to_string));
        self.sync_hex();
    }

    fn edit_saved(&mut self, t: &CustomTheme) {
        self.theme = t.clone();
        self.mark_loaded(Some(t.name.trim().to_string()));
        self.sync_hex();
    }

    /// The colours now shown are the starting point; `editing` is the saved theme they come from.
    fn mark_loaded(&mut self, editing: Option<String>) {
        self.loaded = self.theme.clone();
        self.editing = editing;
    }

    /// Whether the colours or the name changed since the theme was loaded or saved.
    fn unsaved(&self) -> bool {
        self.theme != self.loaded
    }

    /// Whether saving now would replace a saved theme other than the one being edited.
    fn replaces_other(&self, saved: &[&str]) -> bool {
        let name = self.theme.name.trim();
        self.editing.as_deref() != Some(name) && saved.contains(&name)
    }

    /// The preset this theme was based on, when it is a known one.
    fn base_preset(&self) -> Option<Palette> {
        PRESETS.iter().find(|p| p.id == self.theme.base).copied()
    }

    /// Puts back the colours of the preset the theme was based on, keeping its name.
    fn reset_to_base(&mut self) {
        if let Some(b) = self.base_preset() {
            let name = self.theme.name.clone();
            self.theme = CustomTheme::from_palette(&name, &b);
            self.theme.name = name;
            self.sync_hex();
        }
    }

    fn set_slot(&mut self, slot: usize, c: Color32) {
        if let Some(mut cs) = self.theme.colors() {
            cs[slot] = c;
            self.theme.set_colors(cs);
            self.sync_hex();
        }
    }

    /// Draws the editor. Returns a palette for the shell to switch to: the saved one when the user
    /// presses "Lưu và dùng", the renamed one when the theme in use is renamed, and the preset it
    /// came from when the theme in use is deleted. The shell sets its preset to `palette.id`.
    pub fn ui(&mut self, ui: &mut egui::Ui, p: &Palette) -> Option<Palette> {
        use crate::i18n::t;
        let mut out = None;
        let preview = preview_palette(&self.theme);
        // The body scrolls and the actions stay under it: in a low window the whole editor is taller
        // than the screen, and its lower half was cut off with no way to reach it. The footer's
        // height (one or two rows) is last frame's.
        let foot_id = egui::Id::NULL.with("theme-editor-footer-h");
        let foot = ui.data(|d| d.get_temp::<f32>(foot_id)).unwrap_or(48.0);
        let body_h = editor_body_h(ui.ctx().content_rect().height(), foot);
        egui::ScrollArea::vertical().id_salt("theme-editor-body").max_height(body_h).min_scrolled_height(body_h).auto_shrink([false, true]).show(ui, |ui| {
            self.store_banner(ui, p);
            self.top_row(ui, p);
            ui.add_space(8.0);
            match editor_left_w(ui.available_width()) {
                Some(left) => {
                    ui.horizontal_top(|ui| {
                        ui.spacing_mut().item_spacing.x = EDITOR_GAP;
                        ui.vertical(|ui| {
                            ui.set_width(left);
                            ui.spacing_mut().item_spacing.x = 6.0;
                            self.settings_col(ui, p, &preview);
                        });
                        ui.vertical(|ui| {
                            ui.spacing_mut().item_spacing.x = 6.0;
                            caption(ui, p, t("XEM TRƯỚC"));
                            preview_card(ui, &preview, &mut self.sample);
                        });
                    });
                }
                None => {
                    self.settings_col(ui, p, &preview);
                    ui.add_space(10.0);
                    caption(ui, p, t("XEM TRƯỚC"));
                    preview_card(ui, &preview, &mut self.sample);
                }
            }
            ui.add_space(10.0);
            ui.separator();
            self.saved_list(ui, p, &mut out);
        });
        let bottom = ui
            .scope(|ui| {
                ui.separator();
                self.actions(ui, p, &preview, &mut out);
            })
            .response
            .rect;
        // The window clips to last frame's size: when the content grew it is drawn once more, or
        // the bottom of the buttons stayed cut until the mouse moved.
        let size_id = foot_id.with("whole");
        let whole = ui.min_rect().height();
        let last = ui.data(|d| d.get_temp::<f32>(size_id)).unwrap_or(0.0);
        if (bottom.height() - foot).abs() > 0.5 || (whole - last).abs() > 0.5 {
            ui.data_mut(|d| {
                d.insert_temp(foot_id, bottom.height());
                d.insert_temp(size_id, whole);
            });
            ui.ctx().request_repaint();
        }
        out
    }

    /// The colours and their contrast checks.
    fn settings_col(&mut self, ui: &mut egui::Ui, p: &Palette, preview: &Palette) {
        use crate::i18n::t;
        caption(ui, p, t("MÀU"));
        self.color_rows(ui, preview);
        ui.add_space(8.0);
        caption(ui, p, t("ĐỘ TƯƠNG PHẢN"));
        self.contrast_ui(ui, p, preview);
    }

    /// The red banner shown while native-themes.json could not be read.
    fn store_banner(&mut self, ui: &mut egui::Ui, p: &Palette) {
        use crate::i18n::{t, tf};
        use crate::kit;
        let (err, blocked) = store_status();
        let Some(err) = err else { return };
        let bad = warn_color(p);
        egui::Frame::new().fill(bad.gamma_multiply(if p.dark { 0.16 } else { 0.08 })).stroke(Stroke::new(1.0, bad.gamma_multiply(0.6))).corner_radius(8).inner_margin(10).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(egui::RichText::new(format!("⚠ {err}")).color(p.fg));
            let copied = store_has_copy();
            if blocked {
                let text = if copied {
                    t("Chưa ghi gì vào file này để không mất giao diện đã lưu. Sửa file rồi đọc lại, hoặc ghi đè (bản sao vẫn được giữ).")
                } else {
                    t("Chưa ghi gì vào file này để không mất giao diện đã lưu. File chưa có bản sao: hãy đọc lại, hoặc ghi đè (chỉ được khi tạo được bản sao trước).")
                };
                ui.label(egui::RichText::new(text).size(12.0).color(p.fg2));
            }
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.set_min_height(30.0);
                if kit::btn(ui, p, "", t("Đọc lại")).on_hover_text(t("Đọc lại file giao diện, gộp với các giao diện đang có")).clicked() {
                    match reload_store() {
                        Ok(_) => kit::toast(ui.ctx(), kit::Kind::Ok, t("Đã đọc lại file giao diện")),
                        Err(e) => kit::toast(ui.ctx(), kit::Kind::Error, e),
                    }
                }
                if blocked {
                    let tip = if copied { t("Lần lưu tới sẽ thay file hỏng (bản sao .bad vẫn còn)") } else { t("Tạo bản sao .bad của file này, rồi lần lưu tới sẽ thay file") };
                    if kit::btn(ui, p, "", t("Ghi đè khi lưu")).on_hover_text(tip).clicked() {
                        match overwrite_bad_store() {
                            Ok(Some(copy)) => kit::toast(ui.ctx(), kit::Kind::Info, tf(format!("Đã giữ bản sao file giao diện ở {}", copy.display()))),
                            Ok(None) => {}
                            Err(e) => kit::toast(ui.ctx(), kit::Kind::Error, e),
                        }
                    }
                } else if kit::btn(ui, p, "", t("Ẩn")).clicked() {
                    // Nothing is blocked here, so nothing can fail.
                    let _ = overwrite_bad_store();
                }
            });
        });
        ui.add_space(8.0);
    }

    /// Start from…, the name, and the reset to the base preset.
    fn top_row(&mut self, ui: &mut egui::Ui, p: &Palette) {
        use crate::i18n::{t, tf};
        use crate::kit;
        // Before the row starts: the first label is placed by the row's height at that point.
        ui.spacing_mut().interact_size.y = 30.0;
        ui.horizontal_wrapped(|ui| {
            ui.label(t("Bắt đầu từ"));
            egui::ComboBox::from_id_salt("theme-editor-base").selected_text(t("Chọn giao diện…")).width(170.0).show_ui(ui, |ui| {
                for pal in all_themes() {
                    let text = if pal.id.starts_with(CUSTOM_PREFIX) { format!("★ {}", pal.label) } else { pal.label.to_string() };
                    if ui.selectable_label(false, text).clicked() {
                        self.start_from(&pal);
                    }
                }
            });
            ui.add_space(6.0);
            ui.label(t("Tên"));
            ui.add_sized([170.0, 30.0], egui::TextEdit::singleline(&mut self.theme.name).char_limit(40).align(egui::Align2::LEFT_CENTER));
            let base = self.base_preset();
            let tip = match base {
                Some(b) => tf(format!("Đặt lại năm màu theo giao diện gốc {}", b.label)),
                None => t("Không rõ giao diện gốc").to_string(),
            };
            let resp = ui.add_enabled(base.is_some(), |ui: &mut egui::Ui| kit::btn(ui, p, "", t("Về gốc"))).on_hover_text(tip);
            if resp.clicked() {
                self.reset_to_base();
            }
        });
        if with_custom(|l| self.replaces_other(&names(l))) {
            ui.add(egui::Label::new(egui::RichText::new(t("⚠ Đã có giao diện tên này: lưu sẽ thay giao diện đó. Đổi tên để giữ cả hai.")).size(12.0).color(warn_color(p))).wrap());
        }
    }

    /// One row per colour: swatch picker, hex field, name.
    fn color_rows(&mut self, ui: &mut egui::Ui, preview: &Palette) {
        let mut colors = self.theme.colors().unwrap_or([preview.bg, preview.bg2, preview.fg, preview.border, preview.accent]);
        let mut changed = false;
        for i in 0..SLOTS.len() {
            ui.horizontal(|ui| {
                ui.set_min_height(30.0);
                let mut rgb = [colors[i].r(), colors[i].g(), colors[i].b()];
                ui.spacing_mut().interact_size = egui::vec2(40.0, 30.0);
                if egui::color_picker::color_edit_button_srgb(ui, &mut rgb).changed() {
                    colors[i] = Color32::from_rgb(rgb[0], rgb[1], rgb[2]);
                    self.hex[i] = to_hex(colors[i]);
                    changed = true;
                }
                let r = ui.add_sized([86.0, 30.0], egui::TextEdit::singleline(&mut self.hex[i]).font(egui::TextStyle::Monospace).char_limit(7).align(egui::Align2::LEFT_CENTER));
                if r.changed() {
                    if let Some(c) = parse_hex(&self.hex[i]) {
                        colors[i] = c;
                        changed = true;
                    }
                }
                if r.lost_focus() {
                    self.hex[i] = to_hex(colors[i]);
                }
                ui.label(crate::i18n::t(SLOTS[i]));
            });
        }
        if changed {
            self.theme.set_colors(colors);
        }
    }

    /// The three headline ratios, then each failing check with a one-click suggestion.
    fn contrast_ui(&mut self, ui: &mut egui::Ui, p: &Palette, preview: &Palette) {
        use crate::i18n::{t, tf};
        use crate::kit;
        // Three compact lines: at the editor's 30 px control height they stood far apart.
        let row_h = std::mem::replace(&mut ui.spacing_mut().interact_size.y, 22.0);
        let headline = [("fg-bg", t("Chữ / nền")), ("fg-panel", t("Chữ / thanh công cụ")), ("accent-bg", t("Màu nhấn / nền"))];
        for (key, name) in headline {
            let Some(c) = CHECKS.iter().find(|c| c.key == key) else { continue };
            let (a, b) = (c.pair)(preview);
            let r = contrast(a, b);
            ui.horizontal(|ui| {
                ui.set_min_height(22.0);
                ui.label(egui::RichText::new(name).color(p.fg2));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    grade_chip(ui, p, r, c.min);
                    ui.label(egui::RichText::new(format!("{r:.2}:1")).monospace().color(p.fg));
                });
            });
        }
        ui.spacing_mut().interact_size.y = row_h;
        ui.add_space(4.0);
        let issues = contrast_issues(preview);
        if issues.is_empty() {
            ui.label(egui::RichText::new(format!("✓ {}", t("Mọi cặp màu đều đủ tương phản (WCAG)"))).color(ok_color(p)));
            return;
        }
        for (c, r) in &issues {
            let line = egui::RichText::new(tf(format!("⚠ {}: {:.2}:1, cần {}:1", t(c.label), r, c.min))).size(12.0).color(warn_color(p));
            ui.add(egui::Label::new(line).wrap());
        }
        ui.add_space(4.0);
        let keys: Vec<&str> = issues.iter().map(|(c, _)| c.key).collect();
        let (fixes, needs_auto) = group_fixes(&self.theme, &keys);
        let mut apply = None;
        for Fix { slot, color: col, count } in fixes {
            ui.horizontal(|ui| {
                ui.set_min_height(30.0);
                let (sw, _) = ui.allocate_exact_size(egui::vec2(14.0, 14.0), egui::Sense::hover());
                ui.painter().rect(sw, 3.0, col, Stroke::new(1.0, border2(p)), egui::StrokeKind::Inside);
                let tip = tf(format!("Đổi {} thành {}", t(SLOTS[slot]).to_lowercase(), to_hex(col)));
                if kit::btn(ui, p, "", &to_hex(col)).on_hover_text(tip).clicked() {
                    apply = Some((slot, col));
                }
                ui.label(egui::RichText::new(t(SLOTS[slot])).size(12.0).color(p.fg2));
                if count > 1 {
                    ui.label(egui::RichText::new(tf(format!("sửa {count} cảnh báo"))).size(12.0).color(p.fg3));
                }
            });
        }
        if needs_auto {
            ui.label(egui::RichText::new(t("dùng Tự sửa")).size(11.0).color(p.fg3)).on_hover_text(t("Cần đổi nhiều màu cùng lúc: bấm “Tự sửa tương phản”"));
        }
        if let Some((slot, col)) = apply {
            self.set_slot(slot, col);
        }
    }

    /// Auto-fix, save, import, export.
    fn actions(&mut self, ui: &mut egui::Ui, p: &Palette, preview: &Palette, out: &mut Option<Palette>) {
        use crate::i18n::{t, tf};
        use crate::kit;
        let has_issues = !contrast_issues(preview).is_empty();
        ui.horizontal_wrapped(|ui| {
            let save = kit::primary(t("Lưu và dùng"), p).min_size(egui::vec2(0.0, 30.0));
            if ui.add_enabled(self.theme.valid(), save).clicked() {
                match save_custom(&self.theme) {
                    Ok(pal) => {
                        self.mark_loaded(Some(self.theme.name.trim().to_string()));
                        kit::toast(ui.ctx(), kit::Kind::Ok, tf(format!("Đã lưu giao diện {}", self.theme.name.trim())));
                        *out = Some(pal);
                    }
                    Err(e) => kit::toast(ui.ctx(), kit::Kind::Error, e),
                }
            }
            let fix = ui.add_enabled(has_issues, |ui: &mut egui::Ui| kit::btn(ui, p, "", t("Tự sửa tương phản")));
            if fix.on_hover_text(t("Chỉnh nhẹ chữ, nền và màu nhấn cho đến khi đủ tương phản")).clicked() {
                self.theme = auto_fix(&self.theme);
                self.sync_hex();
            }
            ui.add_space(8.0);
            if kit::btn(ui, p, "", t("Nhập…")).on_hover_text(t("Nhập giao diện từ file JSON")).clicked() {
                let ctx = ui.ctx().clone();
                self.import(&ctx);
            }
            let export = ui.add_enabled(self.theme.valid(), |ui: &mut egui::Ui| kit::btn(ui, p, "", t("Xuất…")));
            if export.on_hover_text(t("Lưu giao diện này ra file JSON")).clicked() {
                let file = format!("{}.devsuite-theme.json", safe_file_name(&self.theme.name));
                if let Some(path) = rfd::FileDialog::new().set_title(t("Xuất giao diện")).set_file_name(file).add_filter("JSON", &["json"]).save_file() {
                    match write_atomic(&path, &themes_json(std::slice::from_ref(&self.theme))) {
                        Ok(()) => kit::toast(ui.ctx(), kit::Kind::Ok, tf(format!("Đã xuất {}", path.display()))),
                        Err(e) => kit::toast(ui.ctx(), kit::Kind::Error, e),
                    }
                }
            }
        });
    }

    fn import(&mut self, ctx: &egui::Context) {
        use crate::i18n::{t, tf};
        use crate::kit;
        let Some(path) = rfd::FileDialog::new().set_title(t("Nhập giao diện")).add_filter("JSON", &["json"]).pick_file() else { return };
        let list = match std::fs::read_to_string(&path).map_err(|e| e.to_string()).and_then(|s| parse_themes(&s)) {
            Ok(l) if !l.is_empty() => l,
            Ok(_) => return kit::toast(ctx, kit::Kind::Error, t("File không có giao diện hợp lệ")),
            Err(e) => return kit::toast(ctx, kit::Kind::Error, e),
        };
        match import_custom(&list) {
            Ok(added) if added.is_empty() => {
                self.edit_saved(&list[0]);
                kit::toast(ctx, kit::Kind::Info, t("Các giao diện này đã có sẵn"));
            }
            Ok(added) => {
                self.edit_saved(&added[0]);
                kit::toast(ctx, kit::Kind::Ok, tf(format!("Đã nhập {} giao diện", added.len())));
            }
            Err(e) => kit::toast(ctx, kit::Kind::Error, e),
        }
    }

    /// The saved custom themes: edit, duplicate, rename (inline) and delete (with confirmation).
    fn saved_list(&mut self, ui: &mut egui::Ui, p: &Palette, out: &mut Option<Palette>) {
        use crate::i18n::{t, tf};
        use crate::kit;
        let saved = with_custom(|l| l.clone());
        // Only the hint when there are none: a heading with a 0 pushed it out of a low window.
        if saved.is_empty() {
            ui.label(egui::RichText::new(t("Chưa có giao diện tuỳ chỉnh. Chỉnh màu rồi bấm “Lưu và dùng”.")).size(12.0).color(p.fg3));
            return;
        }
        ui.horizontal(|ui| {
            caption(ui, p, t("GIAO DIỆN ĐÃ LƯU"));
            kit::badge(ui, p, &saved.len().to_string());
        });
        ui.vertical(|ui| {
            for th in &saved {
                let editing = th.name == self.theme.name.trim();
                let fill = if editing { kit::accent_bg(p) } else { Color32::TRANSPARENT };
                egui::Frame::new().fill(fill).corner_radius(6).inner_margin(egui::Margin::symmetric(6, 2)).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        ui.set_min_height(30.0);
                        swatches(ui, p, th);
                        if let Some((old, new)) = self.renaming.as_mut().filter(|(o, _)| *o == th.name) {
                            let r = ui.add_sized([180.0, 30.0], egui::TextEdit::singleline(new).char_limit(40).align(egui::Align2::LEFT_CENTER));
                            // Ready to type: the field got the focus only after a click in it.
                            if std::mem::take(&mut self.focus_rename) {
                                r.request_focus();
                            }
                            let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                            let (old, new) = (old.clone(), new.clone());
                            if enter || ui.add(kit::primary(t("Đổi tên"), p).min_size(egui::vec2(0.0, 30.0))).clicked() {
                                match rename_custom(&old, &new) {
                                    Ok(pal) => {
                                        if self.theme.name.trim() == old {
                                            self.theme.name = pal.label.to_string();
                                        }
                                        if self.editing.as_deref() == Some(old.as_str()) {
                                            self.loaded.name = pal.label.to_string();
                                            self.editing = Some(pal.label.to_string());
                                        }
                                        if p.id == format!("{CUSTOM_PREFIX}{old}") {
                                            *out = Some(pal);
                                        }
                                        self.renaming = None;
                                    }
                                    Err(e) => kit::toast(ui.ctx(), kit::Kind::Error, e),
                                }
                            }
                            if kit::btn(ui, p, "", t("Huỷ")).clicked() || ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                                self.renaming = None;
                            }
                            return;
                        }
                        if self.confirm_delete.as_deref() == Some(th.name.as_str()) {
                            // A long name is cut: the question ran under its two buttons.
                            let short = kit::elide(ui, &th.name, (ui.available_width() - 330.0).max(60.0), 13.0);
                            ui.label(egui::RichText::new(tf(format!("Xoá {short}? Không hoàn tác được."))).color(warn_color(p))).on_hover_text(&th.name);
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                if kit::btn(ui, p, "", t("Huỷ")).clicked() {
                                    self.confirm_delete = None;
                                }
                                if kit::danger_btn(ui, p, "", t("Xoá")).clicked() {
                                    self.confirm_delete = None;
                                    match delete_custom(&th.name) {
                                        Ok(()) => {
                                            // Its colours stay in the editor, now as a new theme.
                                            if self.editing.as_deref() == Some(th.name.as_str()) {
                                                self.editing = None;
                                            }
                                            kit::toast(ui.ctx(), kit::Kind::Info, tf(format!("Đã xoá giao diện {}", th.name)));
                                            if p.id == th.id() {
                                                *out = Some(preset(&th.base));
                                            }
                                        }
                                        Err(e) => kit::toast(ui.ctx(), kit::Kind::Error, e),
                                    }
                                }
                            });
                            return;
                        }
                        let label = egui::RichText::new(kit::elide(ui, &th.name, (ui.available_width() - 320.0).clamp(60.0, 200.0), 13.0)).color(p.fg);
                        let label = if p.id == th.id() { label.family(semibold()) } else { label };
                        ui.label(label).on_hover_text(&th.name);
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if kit::btn(ui, p, "", t("Xoá")).clicked() {
                                self.confirm_delete = Some(th.name.clone());
                                self.renaming = None;
                            }
                            if kit::btn(ui, p, "", t("Đổi tên")).clicked() {
                                self.renaming = Some((th.name.clone(), th.name.clone()));
                                self.focus_rename = true;
                                self.confirm_delete = None;
                            }
                            if kit::btn(ui, p, "", t("Nhân bản")).clicked() {
                                match duplicate_custom(&th.name) {
                                    Ok(c) => kit::toast(ui.ctx(), kit::Kind::Ok, tf(format!("Đã tạo {}", c.name))),
                                    Err(e) => kit::toast(ui.ctx(), kit::Kind::Error, e),
                                }
                            }
                            if kit::btn(ui, p, "", t("Sửa")).clicked() {
                                self.edit_saved(th);
                            }
                        });
                    });
                });
            }
        });
    }
}

/// The editor's two columns: the preview card's width (its border included) and the gap before it.
const PREVIEW_W: f32 = 322.0;
const EDITOR_GAP: f32 = 16.0;
/// The editor window's content width, less in a narrow window.
const EDITOR_W: f32 = 660.0;

/// The width of the settings column beside the preview, or None when the two must be stacked.
fn editor_left_w(avail: f32) -> Option<f32> {
    let left = (avail - PREVIEW_W - EDITOR_GAP).floor();
    (left >= 240.0).then_some(left)
}

/// The height the editor's body may take in a window `screen_h` tall, above a footer `foot` tall:
/// the rest is the title bar, the window's margins and some air around it.
fn editor_body_h(screen_h: f32, foot: f32) -> f32 {
    (screen_h - foot - 90.0).max(120.0)
}

/// A small grey caps heading.
fn caption(ui: &mut egui::Ui, p: &Palette, s: &str) {
    ui.label(egui::RichText::new(s).size(11.0).family(semibold()).color(p.fg3));
}

fn ok_color(p: &Palette) -> Color32 {
    readable(hex(0x1f8a5b), p.bg, p.fg, 4.5)
}

fn warn_color(p: &Palette) -> Color32 {
    readable(if p.dark { hex(0xff7b72) } else { hex(0xd1242f) }, p.bg, p.fg, 4.5)
}

/// "AAA", "AA" or "Thấp" for a ratio against the check's minimum.
fn grade(r: f32, min: f32) -> &'static str {
    if r >= 7.0 && min >= 4.5 || r >= 4.5 && min < 4.5 {
        "AAA"
    } else if r >= min {
        "AA"
    } else {
        "Thấp"
    }
}

fn grade_chip(ui: &mut egui::Ui, p: &Palette, r: f32, min: f32) {
    let g = grade(r, min);
    let c = if r >= min { ok_color(p) } else { warn_color(p) };
    // Painted at its own size, like `kit::badge`: as a Frame it took the row's whole height.
    let g = ui.painter().layout_no_wrap(crate::i18n::t(g).to_string(), egui::FontId::new(11.0, semibold()), c);
    let (rect, _) = ui.allocate_exact_size(egui::vec2(g.size().x + 12.0, 18.0), egui::Sense::hover());
    ui.painter().rect_filled(rect, 9.0, c.gamma_multiply(if p.dark { 0.2 } else { 0.12 }));
    ui.painter().galley(rect.center() - g.size() / 2.0, g, c);
}

/// The five colours of a saved theme as small overlapping dots.
fn swatches(ui: &mut egui::Ui, p: &Palette, t: &CustomTheme) {
    let (r, _) = ui.allocate_exact_size(egui::vec2(62.0, 16.0), egui::Sense::hover());
    if let Some(cs) = t.colors() {
        for (i, c) in cs.iter().enumerate() {
            let center = egui::pos2(r.left() + 8.0 + i as f32 * 11.5, r.center().y);
            ui.painter().circle(center, 7.5, *c, Stroke::new(1.0, border2(p)));
        }
    }
}

/// A theme name made safe for a file name.
fn safe_file_name(name: &str) -> String {
    let s: String = name.trim().chars().map(|c| if matches!(c, '\\' | '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|') || c.is_control() { '_' } else { c }).collect();
    if s.is_empty() { "theme".into() } else { s }
}

/// A small mock of the app in the edited colours: a toolbar on the panel, text levels and a link,
/// a field and buttons, a table with a selected row, and a highlighted code block.
fn preview_card(ui: &mut egui::Ui, pp: &Palette, sample: &mut String) {
    use crate::i18n::t;
    use crate::kit;
    ui.scope(|ui| {
        ui.style_mut().visuals = visuals(pp);
        egui::Frame::new().fill(pp.bg).stroke(Stroke::new(1.0, pp.border)).corner_radius(10).show(ui, |ui| {
            ui.set_width(320.0);
            // No gap between the strip and its line: the page colour showed through there.
            ui.spacing_mut().item_spacing.y = 0.0;
            // Toolbar strip.
            egui::Frame::new().fill(pp.panel).corner_radius(CornerRadius { nw: 10, ne: 10, sw: 0, se: 0 }).inner_margin(egui::Margin::symmetric(10, 6)).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.label(egui::RichText::new(t("Tiêu đề")).family(semibold()).size(14.0).color(pp.fg));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let _ = ui.add(kit::primary(t("Nút chính"), pp).min_size(egui::vec2(0.0, 30.0)));
                        let _ = kit::btn(ui, pp, "", t("Nút"));
                    });
                });
            });
            let (line, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 1.0), egui::Sense::hover());
            ui.painter().rect_filled(line, 0.0, pp.border);
            egui::Frame::new().inner_margin(egui::Margin { left: 12, right: 12, top: 8, bottom: 12 }).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.spacing_mut().item_spacing.y = 6.0;
                ui.label(egui::RichText::new(t("Chữ phụ: mô tả ngắn")).color(pp.fg2));
                ui.horizontal(|ui| {
                    ui.label(egui::RichText::new(t("Gợi ý: chữ mờ nhất")).size(11.0).color(pp.fg3));
                    ui.add_enabled(false, egui::Label::new(t("Chữ bị vô hiệu")));
                    let _ = ui.link(t("Một liên kết"));
                });
                ui.add_sized([ui.available_width(), 30.0], egui::TextEdit::singleline(sample).align(egui::Align2::LEFT_CENTER));
                preview_table(ui, pp);
                preview_code(ui, pp);
            });
        });
    });
}

/// A three-column table on the surface: a header, plain rows and one selected row.
fn preview_table(ui: &mut egui::Ui, pp: &Palette) {
    use crate::i18n::t;
    let w = ui.available_width();
    let rows: [[&str; 3]; 4] = [[t("Tên"), t("Trạng thái"), t("Cỡ")], ["orders", t("Sẵn sàng"), "12 MB"], ["users", t("Đang chạy"), "3 MB"], ["logs", t("Lỗi"), "820 KB"]];
    let (rect, _) = ui.allocate_exact_size(egui::vec2(w, 24.0 * rows.len() as f32), egui::Sense::hover());
    let painter = ui.painter_at(rect);
    painter.rect(rect, 6.0, pp.bg2, Stroke::new(1.0, pp.border), egui::StrokeKind::Inside);
    let cols = [10.0, w * 0.45, w * 0.76];
    for (i, row) in rows.iter().enumerate() {
        let r = egui::Rect::from_min_size(rect.min + egui::vec2(0.0, 24.0 * i as f32), egui::vec2(w, 24.0));
        if i == 0 {
            painter.rect_filled(r.shrink(1.0), CornerRadius { nw: 5, ne: 5, sw: 0, se: 0 }, pp.bg3);
        } else if i == 2 {
            painter.rect_filled(r.shrink2(egui::vec2(3.0, 1.0)), 4.0, pp.sel);
        }
        if i > 0 {
            painter.hline(r.left() + 1.0..=r.right() - 1.0, r.top(), Stroke::new(1.0, pp.border));
        }
        for (j, cell) in row.iter().enumerate() {
            let (font, color) = if i == 0 { (egui::FontId::new(11.5, semibold()), pp.fg2) } else if j == 0 { (egui::FontId::monospace(12.0), pp.fg) } else { (egui::FontId::proportional(12.5), if i == 3 && j == 1 { crate::kit::bad_text(pp) } else { pp.fg2 }) };
            let color = if i == 2 { pp.fg } else { color };
            painter.text(egui::pos2(r.left() + cols[j], r.center().y), egui::Align2::LEFT_CENTER, *cell, font, color);
        }
    }
}

/// A few lines of Rust highlighted with the app's code colours, on the surface.
fn preview_code(ui: &mut egui::Ui, pp: &Palette) {
    let code = "// tổng các đơn hàng\nfn total(items: &[Order]) -> u64 {\n    items.iter().map(|o| o.price * 2).sum()\n}\nlet msg = \"xin chào\";";
    let colors = crate::syntax::Colors::new(pp.dark, pp.fg);
    let job = crate::syntax::job(code, crate::syntax::Lang::Rust, &colors, &egui::FontId::monospace(11.0));
    egui::Frame::new().fill(pp.bg2).stroke(Stroke::new(1.0, pp.border)).corner_radius(6).inner_margin(egui::Margin::symmetric(10, 8)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.add(egui::Label::new(job).extend());
    });
}

/// The editor without state in the shell: the state lives in egui memory until `reset_editor`.
pub fn editor_ui(ui: &mut egui::Ui, current: &Palette) -> Option<Palette> {
    let id = egui::Id::NULL.with("theme-editor-state");
    let mut ed = ui.ctx().data(|d| d.get_temp::<ThemeEditor>(id)).unwrap_or_else(|| {
        let mut ed = ThemeEditor::new(current);
        // Screenshot runs: DEVSUITE_NATIVE_THEME_EDITOR=rename|delete|taken opens that state.
        if std::env::var_os("DEVSUITE_NATIVE_SHOT").is_some() {
            let first = with_custom(|l| l.first().map(|t| t.name.clone())).unwrap_or_default();
            match std::env::var("DEVSUITE_NATIVE_THEME_EDITOR").as_deref() {
                Ok("rename") => ed.renaming = Some((first.clone(), first)),
                Ok("delete") => ed.confirm_delete = Some(first),
                Ok("taken") => ed.theme.name = first,
                _ => {}
            }
        }
        ed
    });
    let out = ed.ui(ui, current);
    ui.ctx().data_mut(|d| d.insert_temp(id, ed));
    out
}

/// Forgets the editor's state, so the next `editor_ui` starts from the then-current palette.
pub fn reset_editor(ctx: &egui::Context) {
    ctx.data_mut(|d| d.remove::<ThemeEditor>(egui::Id::NULL.with("theme-editor-state")));
}

/// The editor in its own window ("Tuỳ chỉnh giao diện"). Closing it resets the editor, unless it
/// holds unsaved changes.
pub fn editor_window(ctx: &egui::Context, open: &mut bool, current: &Palette) -> Option<Palette> {
    // Screenshot runs open it with DEVSUITE_NATIVE_THEME_EDITOR=1.
    let mut shot = std::env::var_os("DEVSUITE_NATIVE_SHOT").is_some() && std::env::var_os("DEVSUITE_NATIVE_THEME_EDITOR").is_some();
    let open = if shot { &mut shot } else { open };
    if !*open {
        return None;
    }
    let mut out = None;
    let screen = ctx.content_rect();
    let w = EDITOR_W.min(screen.width() - 40.0).max(200.0);
    let title = egui::RichText::new(crate::i18n::t("Tuỳ chỉnh giao diện")).font(egui::FontId::new(15.0, semibold()));
    let win = egui::Window::new(title).id(egui::Id::NULL.with("theme-editor-window")).open(open).collapsible(false).resizable(false);
    win.pivot(egui::Align2::CENTER_CENTER).default_pos(screen.center()).default_width(w).show(ctx, |ui| {
        ui.set_width(w);
        out = editor_ui(ui, current);
    });
    if !*open {
        // Colours closed by mistake (the window's ×) are not lost: they are there on reopening.
        let id = egui::Id::NULL.with("theme-editor-state");
        if let Some(mut e) = ctx.data(|d| d.get_temp::<ThemeEditor>(id)).filter(|e| e.unsaved()) {
            // Only the colours: a half-done delete or rename does not wait for the next opening.
            e.confirm_delete = None;
            e.renaming = None;
            ctx.data_mut(|d| d.insert_temp(id, e));
            crate::kit::toast(ctx, crate::kit::Kind::Info, crate::i18n::t("Màu chưa lưu vẫn được giữ: mở lại trình chỉnh giao diện để làm tiếp"));
        } else {
            reset_editor(ctx);
        }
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
    fn the_editor_fits_small_windows() {
        // Side by side at its own width, stacked when the preview leaves no room for the settings.
        assert_eq!(editor_left_w(EDITOR_W), Some(322.0));
        assert_eq!(editor_left_w(578.0), Some(240.0));
        assert_eq!(editor_left_w(577.0), None);
        // The minimum window (900x600) holds the body, the footer and the title bar.
        assert_eq!(editor_body_h(600.0, 48.0), 462.0);
        assert_eq!(editor_body_h(200.0, 48.0), 120.0);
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

    /// Pairs beyond `CHECKS` that the shared widgets draw: text on the toolbar, on buttons and on
    /// hovered buttons, hints on surfaces, the accent on surfaces and on the segmented pill.
    #[test]
    fn palettes_meet_wcag_on_every_surface() {
        let pill = |p: &Palette| if p.dark { bg4(p) } else { Color32::WHITE };
        let pairs: &[(&str, fn(&Palette) -> (Color32, Color32), f32)] = &[
            ("fg-bg4", |p| (p.fg, bg4(p)), 4.5),
            ("fg2-panel", |p| (p.fg2, p.panel), 4.5),
            ("fg2-bg3", |p| (p.fg2, p.bg3), 4.5),
            ("fg2-bg4", |p| (p.fg2, bg4(p)), 4.5),
            ("fg3-bg2", |p| (p.fg3, p.bg2), 3.0),
            ("fg3-bg3", |p| (p.fg3, p.bg3), 3.0),
            ("fg3-panel", |p| (p.fg3, p.panel), 3.0),
            ("accent-bg2", |p| (p.accent, p.bg2), 3.0),
            ("accent-panel", |p| (p.accent, p.panel), 3.0),
        ];
        let mut fails = Vec::new();
        for (name, p) in palettes() {
            for (key, pair, min) in pairs {
                let (a, b) = pair(&p);
                let r = contrast(a, b);
                if r < *min {
                    fails.push(format!("{name}: {key} is {r:.3}, needs {min}"));
                }
            }
            let r = contrast(p.accent, pill(&p));
            if r < 3.0 {
                fails.push(format!("{name}: accent on the segmented pill is {r:.3}"));
            }
        }
        assert!(fails.is_empty(), "contrast too low:\n{}", fails.join("\n"));
    }

    /// WCAG AA for text (4.5:1) wherever the shared widgets put it in a built-in theme: main and
    /// secondary text on every surface and the selection, hints and accent text on the background,
    /// the surfaces and the toolbar, plus white labels on solid buttons.
    #[test]
    fn built_in_themes_meet_wcag_aa_for_text() {
        let mut all = palettes();
        for p in PRESETS {
            all.push((format!("high_contrast(strata({}))", p.id), high_contrast(strata(p))));
            all.push((format!("high_contrast(relay({}))", p.id), high_contrast(relay(p))));
        }
        let mut fails = Vec::new();
        for (name, p) in all {
            let mut need = |what: &str, a: Color32, b: Color32, min: f32| {
                let r = contrast(a, b);
                if r < min {
                    fails.push(format!("{name}: {what} is {r:.3}, needs {min}"));
                }
            };
            for (s, on) in [("bg", p.bg), ("bg2", p.bg2), ("bg3", p.bg3), ("panel", p.panel), ("bg4", bg4(&p)), ("sel", p.sel)] {
                need(&format!("fg on {s}"), p.fg, on, 4.5);
                need(&format!("fg2 on {s}"), p.fg2, on, 4.5);
            }
            for (s, on) in [("bg", p.bg), ("bg2", p.bg2), ("panel", p.panel)] {
                need(&format!("fg3 on {s}"), p.fg3, on, 4.5);
                need(&format!("accent on {s}"), p.accent, on, 4.5);
            }
            need("fg3 on bg3", p.fg3, p.bg3, 3.0);
            need("fg3 on sel", p.fg3, p.sel, 3.0);
            need("white on accent_fill", Color32::WHITE, accent_fill(&p), 4.5);
            if !p.dark {
                // Light accents carry white labels as they are.
                need("white on accent", Color32::WHITE, p.accent, 4.5);
                assert_eq!(accent_fill(&p), p.accent, "{name}");
            }
        }
        assert!(fails.is_empty(), "below WCAG AA:\n{}", fails.join("\n"));
    }

    #[test]
    fn accent_fill_keeps_the_hue() {
        for p in PRESETS.iter().filter(|p| p.dark) {
            let f = accent_fill(p);
            assert!(contrast(Color32::WHITE, f) >= 4.5, "{}", p.id);
            // Darker than the accent, still blue.
            assert!(luminance(f) < luminance(p.accent) && f.b() > f.r() && f.b() > f.g(), "{}: {f:?}", p.id);
        }
    }

    #[test]
    fn hints_stay_fainter_than_secondary_text() {
        for (name, p) in palettes() {
            assert!(contrast(p.fg3, p.bg) < contrast(p.fg2, p.bg), "{name}");
            assert!(contrast(p.fg2, p.bg) < contrast(p.fg, p.bg), "{name}");
        }
    }

    #[test]
    fn scroll_bars_float_and_stay_soft() {
        let s = scroll_style();
        assert!(s.floating && s.foreground_color);
        assert_eq!(s.dormant_handle_opacity, 0.0);
        assert!(s.active_handle_opacity < s.interact_handle_opacity && s.interact_handle_opacity < 1.0);
        assert!(s.floating_width < s.bar_width);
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
        // A sign is not a hex digit, though from_str_radix would accept one.
        assert_eq!(parse_hex("#+abcde"), None);
        assert_eq!(parse_hex("-abcde"), None);
        assert_eq!(parse_hex("#ééé"), None);
        assert_eq!(parse_hex(""), None);
    }

    #[test]
    fn theme_files_with_a_byte_order_mark_load() {
        let a = theme("Ocean", 0x0f1b2d, 0x16243a, 0xe6edf5, 0x2a3a55, 0x3fa7ff);
        let json = format!("\u{feff}{}", themes_json(std::slice::from_ref(&a)));
        assert_eq!(parse_themes(&json).unwrap(), vec![a.clone()]);
        let dir = temp_dir("bom");
        let path = dir.join("native-themes.json");
        std::fs::write(&path, &json).unwrap();
        let st = load_store(&path, true, None);
        assert!(!st.blocked && st.error.is_none(), "{:?}", st.error);
        assert_eq!(st.themes, vec![a]);
        // A file holding only a BOM is as blank as an empty one.
        std::fs::write(&path, "\u{feff}\n").unwrap();
        let st = load_store(&path, true, None);
        assert!(!st.blocked && st.themes.is_empty() && bad_copies(&dir).is_empty());
        let _ = std::fs::remove_dir_all(dir);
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

    /// The egui colours `visuals` sets beyond the palette: weak text and hints, warning and error
    /// text, links on every surface, inline code, the text cursor, the open combo box, the scroll
    /// bar handle and the outline that marks a text field.
    #[test]
    fn egui_visuals_stay_readable() {
        let mut fails = Vec::new();
        let mut need = |name: &str, what: &str, a: Color32, b: Color32, min: f32| {
            let r = contrast(a, b);
            if r < min {
                fails.push(format!("{name}: {what} is {r:.2}, needs {min}"));
            }
        };
        let s = scroll_style();
        for (name, p) in palettes() {
            let v = visuals(&p);
            for (sname, surface) in [("bg", p.bg), ("bg2", p.bg2), ("panel", p.panel)] {
                need(&name, &format!("weak text on {sname}"), v.weak_text_color(), surface, 4.5);
                need(&name, &format!("warning on {sname}"), v.warn_fg_color, surface, 4.5);
                need(&name, &format!("error on {sname}"), v.error_fg_color, surface, 4.5);
                need(&name, &format!("link on {sname}"), v.hyperlink_color, surface, 4.5);
            }
            need(&name, "weak text on buttons", v.weak_text_color(), p.bg3, 4.5);
            need(&name, "code text", p.fg, v.code.bg_color, 4.5);
            need(&name, "text cursor", v.text_cursor.stroke.color, v.text_edit_bg_color(), 3.0);
            need(&name, "open combo text", v.widgets.open.fg_stroke.color, v.widgets.open.bg_fill, 4.5);
            // Hints stay fainter than the text they hint at.
            assert!(contrast(v.weak_text_color(), p.bg) < contrast(p.fg, p.bg), "{name}");
            // The scroll handle is the text colour at an opacity over the background: visible while
            // the pointer is over the area, clear (3:1) once it is on the bar.
            need(&name, "scroll handle", mix(p.bg, p.fg, s.active_handle_opacity), p.bg, 1.9);
            need(&name, "scroll handle (hovered)", mix(p.bg, p.fg, s.interact_handle_opacity), p.bg, 3.0);
            // Field and button outlines are soft by design but must not vanish.
            need(&name, "field outline", v.widgets.inactive.bg_stroke.color, v.text_edit_bg_color(), 1.4);
            need(&name, "hovered outline", v.widgets.hovered.bg_stroke.color, p.bg, 1.8);
            // Warning and error text stay a warm hue (red over blue) after being made readable.
            for c in [v.warn_fg_color, v.error_fg_color] {
                assert!(c.r() > c.b(), "{name}: {c:?} lost its hue");
            }
        }
        assert!(fails.is_empty(), "contrast too low:\n{}", fails.join("\n"));
    }

    #[test]
    fn contrast_mode_reaches_the_product_colours() {
        let all = |p: &Palette| [p.bg, p.bg2, p.bg3, p.panel, p.fg, p.fg2, p.fg3, p.border, p.accent, p.sel];
        for p in PRESETS {
            let hc = high_contrast(*p);
            assert!(is_high_contrast(&hc) && !is_high_contrast(p), "{}", p.id);
            // The same as strengthening the product's own palette, each colour once.
            assert_eq!(all(&strata(&hc)), all(&high_contrast(strata(p))), "strata {}", p.id);
            assert_eq!(all(&relay(&hc)), all(&high_contrast(relay(p))), "relay {}", p.id);
        }
    }

    #[test]
    fn check_marks_look_enabled() {
        for (name, p) in palettes() {
            let w = visuals(&p).widgets.inactive;
            assert!(w.fg_stroke.width > 1.5, "{name}");
            assert!(contrast(w.fg_stroke.color, w.bg_fill) >= 6.0, "{name}: tick {:.2}", contrast(w.fg_stroke.color, w.bg_fill));
            assert!(contrast(w.fg_stroke.color, w.bg_fill) > contrast(p.fg2, w.bg_fill), "{name}");
        }
    }

    #[test]
    fn customized_backgrounds_keep_text_readable() {
        // A spread of backgrounds from black to white, greys and saturated colours.
        let mut bgs: Vec<u32> = (0..=255u32).step_by(17).map(|g| g * 0x010101).collect();
        bgs.extend([0xc06060, 0x2f6fe4, 0x1f8a5b, 0xffe14d, 0x7c5cff, 0xff8800, 0x00ff00, 0x0000ff, 0xff0000, 0x336699]);
        for v in bgs {
            let c = hex(v);
            let p = customize(PRESETS[0], Some([c.r(), c.g(), c.b()]), None);
            // Light or dark: whichever text reads better.
            assert_eq!(p.dark, contrast(DARK_FG.0, c) > contrast(LIGHT_FG.0, c), "{}", to_hex(c));
            assert!(contrast(p.fg, p.bg) >= 4.5, "{}: text {:.2}", to_hex(c), contrast(p.fg, p.bg));
            assert!(contrast(p.fg2, p.bg) >= 4.5, "{}: secondary {:.2}", to_hex(c), contrast(p.fg2, p.bg));
            assert!(contrast(p.fg3, p.bg) >= 3.0, "{}: hints {:.2}", to_hex(c), contrast(p.fg3, p.bg));
        }
        // Clearly light or dark backgrounds keep the presets' own text colours.
        for (v, fg) in [(0xffffff, LIGHT_FG), (0xf0f0f0, LIGHT_FG), (0x101010, DARK_FG), (0x20242a, DARK_FG)] {
            let c = hex(v);
            let p = customize(PRESETS[0], Some([c.r(), c.g(), c.b()]), None);
            assert_eq!((p.fg, p.fg2, p.fg3), fg, "{v:06x}");
            assert!(contrast_issues(&p).is_empty(), "{v:06x}: {:?}", contrast_issues(&p).iter().map(|(c, r)| format!("{} {r:.2}", c.key)).collect::<Vec<_>>());
        }
        // Only the accent: the background and text are the preset's.
        let p = customize(PRESETS[5], None, Some([0xff, 0x88, 0x00]));
        assert_eq!((p.bg, p.fg, p.dark), (PRESETS[5].bg, PRESETS[5].fg, true));
        assert_eq!(p.accent, hex(0xff8800));
    }

    #[test]
    fn custom_theme_text_decides_light_or_dark() {
        // White text on a mid grey that `customize` alone would call light.
        let p = palette_of(&theme("Slate", 0x8a8a8a, 0x909090, 0xffffff, 0x9a9a9a, 0x2f6fe4));
        assert!(p.dark);
        assert!(luminance(p.bg3) > luminance(p.bg2), "bg3 steps toward the text");
        // Dark text on the same grey is light.
        let p = palette_of(&theme("Slate2", 0x8a8a8a, 0x909090, 0x101010, 0x9a9a9a, 0x2f6fe4));
        assert!(!p.dark);
        assert!(luminance(p.bg3) < luminance(p.bg2));
    }

    #[test]
    fn readable_on_meets_every_background() {
        let bgs = [hex(0xffffff), hex(0xf3f4f6), hex(0xe9ebee)];
        let c = readable_on(hex(0x2f6fe4), &bgs, LIGHT_FG.0, 4.5);
        assert!(bgs.iter().all(|b| contrast(c, *b) >= 4.5));
        // The smallest step: one step less fails on at least one background.
        assert_eq!(readable_on(c, &bgs, LIGHT_FG.0, 4.5), c);
        assert_eq!(readable(hex(0x2f6fe4), bgs[0], LIGHT_FG.0, 4.5), readable_on(hex(0x2f6fe4), &bgs[..1], LIGHT_FG.0, 4.5));
        assert_eq!(readable_on(hex(0x2f6fe4), &[], LIGHT_FG.0, 4.5), hex(0x2f6fe4));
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

    /// A fresh empty folder under the system temp dir for one test.
    fn temp_dir(tag: &str) -> std::path::PathBuf {
        let ms = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let d = std::env::temp_dir().join(format!("devsuite-theme-test-{tag}-{}-{ms}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn bad_copies(dir: &std::path::Path) -> Vec<std::path::PathBuf> {
        std::fs::read_dir(dir).unwrap().filter_map(|e| e.ok()).map(|e| e.path()).filter(|p| p.file_name().unwrap().to_string_lossy().starts_with("native-themes.json.bad-")).collect()
    }

    #[test]
    fn atomic_write_replaces_and_leaves_no_temp_file() {
        let dir = temp_dir("atomic");
        let path = dir.join("sub").join("native-themes.json");
        write_atomic(&path, "one").unwrap();
        write_atomic(&path, "two").unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "two");
        let files: Vec<_> = std::fs::read_dir(path.parent().unwrap()).unwrap().filter_map(|e| e.ok()).map(|e| e.file_name()).collect();
        assert_eq!(files.len(), 1, "{files:?}");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn atomic_writes_from_many_threads_never_mix() {
        let dir = temp_dir("atomic-threads");
        let path = dir.join("native-x.json");
        // Each thread writes its own letter, long enough that two writers in one temp file would mix.
        let handles: Vec<_> = (0..4u8)
            .map(|k| {
                let path = path.clone();
                std::thread::spawn(move || {
                    let body = String::from((b'a' + k) as char).repeat(64 * 1024);
                    for _ in 0..10 {
                        // A rename can lose to another for longer than the retries under this
                        // contention; what matters is that the file is always whole.
                        let _ = write_atomic(&path, &body);
                    }
                })
            })
            .collect();
        handles.into_iter().for_each(|h| h.join().unwrap());
        let s = std::fs::read_to_string(&path).unwrap();
        assert_eq!(s.len(), 64 * 1024);
        let first = s.chars().next().unwrap();
        assert!(s.chars().all(|c| c == first), "mixed contents");
        let files: Vec<_> = std::fs::read_dir(&dir).unwrap().filter_map(|e| e.ok()).map(|e| e.file_name()).collect();
        assert_eq!(files.len(), 1, "temp files left: {files:?}");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn atomic_write_refuses_a_folder_path() {
        assert!(write_atomic(std::path::Path::new(".."), "x").is_err());
    }

    #[test]
    fn missing_or_blank_file_is_an_empty_store() {
        let dir = temp_dir("missing");
        let path = dir.join("native-themes.json");
        let s = load_store(&path, true, None);
        assert!(s.themes.is_empty() && s.error.is_none() && !s.blocked);
        std::fs::write(&path, "  \n").unwrap();
        let s = load_store(&path, true, None);
        assert!(s.themes.is_empty() && !s.blocked);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn corrupt_file_is_kept_and_never_overwritten() {
        let dir = temp_dir("corrupt");
        let path = dir.join("native-themes.json");
        let a = theme("Ocean", 0x0f1b2d, 0x16243a, 0xe6edf5, 0x2a3a55, 0x3fa7ff);
        let broken = format!("{}\n,,garbage", themes_json(std::slice::from_ref(&a)));
        std::fs::write(&path, &broken).unwrap();

        let mut s = load_store(&path, true, None);
        assert!(s.blocked && s.themes.is_empty());
        assert!(s.error.as_deref().unwrap_or("").contains(".bad-"), "{:?}", s.error);
        let copies = bad_copies(&dir);
        assert_eq!(copies.len(), 1);
        assert_eq!(std::fs::read_to_string(&copies[0]).unwrap(), broken);

        // Saving is refused and the broken file is untouched.
        let b = theme("Sand", 0xfbf6ec, 0xf1e9d8, 0x2b2620, 0xdccfb5, 0xb5571d);
        assert!(s.update(Some(&path), |l| op_save(l, &b)).is_err());
        assert!(s.themes.is_empty());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), broken);

        // Reloading a still-broken file stays blocked and makes no second copy.
        assert!(s.reload(&path, true).is_err());
        assert!(s.blocked);
        assert_eq!(bad_copies(&dir).len(), 1);

        // The user fixes the file: reload reads it and unblocks.
        std::fs::write(&path, themes_json(std::slice::from_ref(&a))).unwrap();
        assert_eq!(s.reload(&path, true).unwrap(), 0);
        assert!(!s.blocked && s.error.is_none());
        assert_eq!(s.themes, vec![a.clone()]);
        s.update(Some(&path), |l| op_save(l, &b)).unwrap();
        assert_eq!(parse_themes(&std::fs::read_to_string(&path).unwrap()).unwrap(), vec![a.clone(), b.clone()]);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn overwrite_after_corruption_writes_only_when_unblocked() {
        let dir = temp_dir("overwrite");
        let path = dir.join("native-themes.json");
        std::fs::write(&path, "{not json").unwrap();
        let mut s = load_store(&path, true, None);
        assert!(s.blocked);
        assert_eq!(s.allow_overwrite(Some(&path)), Ok(None));
        let b = theme("Sand", 0xfbf6ec, 0xf1e9d8, 0x2b2620, 0xdccfb5, 0xb5571d);
        s.update(Some(&path), |l| op_save(l, &b)).unwrap();
        assert_eq!(parse_themes(&std::fs::read_to_string(&path).unwrap()).unwrap(), vec![b]);
        assert_eq!(std::fs::read_to_string(&bad_copies(&dir)[0]).unwrap(), "{not json");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn skipped_entries_are_backed_up_without_blocking() {
        let dir = temp_dir("partial");
        let path = dir.join("native-themes.json");
        let s = r##"{"themes":[{"name":"Ok","bg":"#fff","surface":"#eee","text":"#111","border":"#ccc","accent":"#06c"},{"name":"Bad","bg":"nope"}]}"##;
        std::fs::write(&path, s).unwrap();
        let st = load_store(&path, true, None);
        assert!(!st.blocked);
        assert_eq!(st.themes.len(), 1);
        assert!(st.error.is_some());
        assert_eq!(bad_copies(&dir).len(), 1);
        // Screenshot / read-only mode: no copy is written.
        let dir2 = temp_dir("partial-ro");
        let path2 = dir2.join("native-themes.json");
        std::fs::write(&path2, "[1, 2").unwrap();
        let st = load_store(&path2, false, None);
        assert!(st.blocked);
        assert!(bad_copies(&dir2).is_empty());
        let _ = std::fs::remove_dir_all(dir);
        let _ = std::fs::remove_dir_all(dir2);
    }

    #[test]
    fn a_file_that_cannot_be_read_is_copied_before_it_is_replaced() {
        let dir = temp_dir("not-utf8");
        let path = dir.join("native-themes.json");
        // "Nền" saved as Windows-1258: not UTF-8.
        let ansi = b"{\"themes\":[{\"name\":\"N\xea\xccn\"}]}";
        std::fs::write(&path, ansi).unwrap();
        let mut s = load_store(&path, true, None);
        assert!(s.blocked && s.copy.is_some());
        assert_eq!(std::fs::read(&bad_copies(&dir)[0]).unwrap(), ansi);
        // Edited since, still broken: the old copy is not a copy of it any more.
        std::fs::write(&path, "{still not json").unwrap();
        let copy = s.allow_overwrite(Some(&path)).unwrap().unwrap();
        assert_eq!(std::fs::read_to_string(copy).unwrap(), "{still not json");
        assert!(!s.blocked && s.error.is_none());
        assert_eq!(bad_copies(&dir).len(), 2);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn no_copy_no_overwrite() {
        let dir = temp_dir("no-copy");
        // A folder in the file's place can be neither read nor copied, like a locked file.
        let path = dir.join("native-themes.json");
        std::fs::create_dir(&path).unwrap();
        let mut s = load_store(&path, true, None);
        assert!(s.blocked && s.copy.is_none());
        assert!(s.allow_overwrite(Some(&path)).is_err());
        assert!(s.blocked && s.error.is_some());
        // Once readable but broken, reading it again makes the copy that was missing.
        std::fs::remove_dir(&path).unwrap();
        std::fs::write(&path, "{not json").unwrap();
        assert!(s.reload(&path, true).is_err());
        assert!(s.copy.is_some());
        assert_eq!(s.allow_overwrite(Some(&path)), Ok(None));
        // Gone: nothing to lose.
        let mut s = Store { blocked: true, ..Store::default() };
        assert_eq!(s.allow_overwrite(Some(&dir.join("gone.json"))), Ok(None));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn repeated_names_in_a_file_get_free_ones() {
        let a = theme("X", 0x101418, 0x181e24, 0xe8eaed, 0x2c343c, 0x5aa9ff);
        let mut b = theme("X", 0xffffff, 0xf3f4f6, 0x1f2328, 0xd8dce1, 0x2f6fe4);
        b.name = "X ".into();
        let mut c = b.clone();
        c.name = "X (2)".into();
        // "X (2)" keeps its name (settings may name it); the second "X" goes round it. The same
        // theme twice is one theme, not a broken entry.
        let (l, skipped) = parse_themes_counted(&themes_json(&[a.clone(), b.clone(), c, a.clone()])).unwrap();
        assert_eq!(names(&l), vec!["X", "X (3)", "X (2)"]);
        assert_eq!(skipped, 0);
        assert_eq!(l[0], a);
        assert_eq!(l[1].colors(), b.colors());
    }

    #[test]
    fn contrast_mode_stays_out_of_an_edited_theme() {
        for p in PRESETS.iter() {
            let hc = high_contrast(*p);
            assert_eq!(CustomTheme::from_palette("T", &without_contrast(&hc)), CustomTheme::from_palette("T", p), "{}", p.id);
            assert_eq!(ThemeEditor::new(&hc).theme.text, to_hex(p.fg), "{}", p.id);
        }
        // With the user's own background and accent.
        let own = customize(PRESETS[0], Some([0x20, 0x30, 0x40]), Some([0xff, 0x88, 0x00]));
        assert_eq!(CustomTheme::from_palette("T", &without_contrast(&high_contrast(own))), CustomTheme::from_palette("T", &own));
        // A saved theme is edited as saved, whatever the palette on screen has on top. (The list of
        // saved themes is shared by the tests: a name of its own, removed again.)
        let t = theme("contrast-test", 0x101418, 0x181e24, 0xe8eaed, 0x2c343c, 0x5aa9ff);
        with_custom(|l| l.push(t.clone()));
        let e = ThemeEditor::new(&high_contrast(customize(palette_of(&t), None, Some([1, 2, 3]))));
        with_custom(|l| l.retain(|x| x.name != t.name));
        assert_eq!(e.theme, t);
        assert!(!e.unsaved());
        assert_eq!(e.editing.as_deref(), Some("contrast-test"));
    }

    #[test]
    fn non_theme_json_is_an_error() {
        assert!(parse_themes("42").is_err());
        assert!(parse_themes("\"x\"").is_err());
        assert_eq!(parse_themes_counted(r#"{"themes": []}"#).unwrap().0.len(), 0);
    }

    #[test]
    fn reload_merges_themes_missing_from_the_file() {
        let dir = temp_dir("merge");
        let path = dir.join("native-themes.json");
        let a = theme("A", 0x101418, 0x181e24, 0xe8eaed, 0x2c343c, 0x5aa9ff);
        let b = theme("B", 0xffffff, 0xf3f4f6, 0x1f2328, 0xd8dce1, 0x2f6fe4);
        std::fs::write(&path, themes_json(std::slice::from_ref(&a))).unwrap();
        let mut s = Store { themes: vec![b.clone()], ..Store::default() };
        assert_eq!(s.reload(&path, true).unwrap(), 1);
        assert_eq!(s.themes, vec![a.clone(), b.clone()]);
        assert_eq!(parse_themes(&std::fs::read_to_string(&path).unwrap()).unwrap(), vec![a, b]);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn the_editor_knows_what_saving_replaces() {
        let mut e = ThemeEditor::new(&PRESETS[0]);
        assert!(!e.unsaved());
        e.theme.name = "Mine".into();
        assert!(e.unsaved());
        assert!(e.replaces_other(&["Mine", "Other"]));
        assert!(!e.replaces_other(&["Other"]));
        // Editing "Mine" itself: saving over it is what is wanted, over "Other" is not.
        let mine = e.theme.clone();
        e.edit_saved(&mine);
        assert!(!e.unsaved());
        assert!(!e.replaces_other(&["Mine", "Other"]));
        e.theme.name = " Other ".into();
        assert!(e.replaces_other(&["Mine", "Other"]));
    }

    #[test]
    fn unique_names() {
        assert_eq!(unique_name(" X ", &[]), "X");
        assert_eq!(unique_name("X", &["X"]), "X (2)");
        assert_eq!(unique_name("X", &["X", "X (2)"]), "X (3)");
        // Cut right after a space: "N " would be trimmed to the taken "N" on saving.
        let n39 = "b".repeat(39);
        let copy = unique_name(&format!("{n39} (copy)"), &[n39.as_str()]);
        assert_eq!(copy, format!("{} (2)", "b".repeat(34)));
        assert_eq!(unique_name(&format!("{} {}", "c".repeat(33), "d".repeat(9)), &[format!("{} dddddd", "c".repeat(33)).as_str()]), format!("{} (2)", "c".repeat(33)));
        let long = "a".repeat(50);
        let n = unique_name(&long, &[]);
        assert_eq!(n.chars().count(), 40);
        let n2 = unique_name(&long, &[n.as_str()]);
        assert!(n2.chars().count() <= 40 && n2.ends_with("(2)"), "{n2}");
    }

    #[test]
    fn list_operations() {
        let a = theme("A", 0x101418, 0x181e24, 0xe8eaed, 0x2c343c, 0x5aa9ff);
        let b = theme("B", 0xffffff, 0xf3f4f6, 0x1f2328, 0xd8dce1, 0x2f6fe4);
        let mut l = vec![a.clone(), b.clone()];
        // Duplicate goes right after the original, under a free name.
        let c = op_duplicate(&mut l, "A", "(copy)").unwrap();
        assert_eq!(c.name, "A (copy)");
        assert_eq!(names(&l), vec!["A", "A (copy)", "B"]);
        let c2 = op_duplicate(&mut l, "A", "(copy)").unwrap();
        assert_eq!(c2.name, "A (copy) (2)");
        assert!(op_duplicate(&mut l, "Nope", "(copy)").is_err());
        // Rename keeps the position; taken or empty names are refused.
        let r = op_rename(&mut l, "B", " Bee ").unwrap();
        assert_eq!(r.name, "Bee");
        assert_eq!(l.last().unwrap().name, "Bee");
        assert_eq!(l.last().unwrap().colors(), b.colors());
        assert!(op_rename(&mut l, "Bee", "A").is_err());
        assert!(op_rename(&mut l, "Bee", "  ").is_err());
        assert!(op_rename(&mut l, "Bee", "Bee").is_ok());
        // Import: identical themes are skipped, name clashes get a free name.
        let mut a_changed = a.clone();
        a_changed.accent = "#ff8800".into();
        let new = theme("New", 0x000000, 0x111111, 0xeeeeee, 0x333333, 0x4f8cff);
        let added = op_import(&mut l, &[a.clone(), a_changed, new]);
        let added: Vec<&str> = added.iter().map(|t| t.name.as_str()).collect();
        assert_eq!(added, vec!["A (2)", "New"]);
        assert_eq!(l.iter().find(|t| t.name == "A").unwrap().accent, a.accent);
    }

    #[test]
    fn suggestions_fix_the_check_they_are_for() {
        let cases = [
            theme("Muddy", 0x808080, 0x858585, 0x9a9a9a, 0x828282, 0x8a8a8a),
            theme("Lemon", 0xffffff, 0xf3f4f6, 0x1f2328, 0xd8dce1, 0xffe14d),
            theme("Navy", 0x0b1020, 0x2a3350, 0x3a4560, 0x0c1122, 0x0000ff),
            theme("Pale", 0xffffff, 0xf3f4f6, 0x1f2328, 0xd8dce1, 0x8fb8ff),
            theme("Faint", 0xffffff, 0xf3f4f6, 0x9a9a9a, 0xfafafa, 0x2f6fe4),
        ];
        let (mut tried, mut none) = (0, Vec::new());
        for t in &cases {
            for (c, _) in contrast_issues(&preview_palette(t)) {
                // Some need two colours to move (grey text on a mid-grey background): auto-fix does those.
                let Some((slot, col)) = suggest(t, c.key) else {
                    none.push(format!("{} {}", t.name, c.key));
                    continue;
                };
                let mut cs = t.colors().unwrap();
                cs[slot] = col;
                let mut f = t.clone();
                f.set_colors(cs);
                let (a, b) = (c.pair)(&preview_palette(&f));
                assert!(contrast(a, b) >= c.min, "{}: {} still {:.2}", t.name, c.key, contrast(a, b));
                tried += 1;
            }
        }
        assert!(tried >= 8 && none.len() <= 3, "{tried} fixed, none for {none:?}");
        // The Lemon accent is fixed by darkening the accent, not by touching the text.
        let (slot, _) = suggest(&cases[1], "accent-bg").unwrap();
        assert_eq!(slot, 4);
        // Every single-colour problem of a good theme has a suggestion.
        for t in &cases[1..] {
            for (c, _) in contrast_issues(&preview_palette(t)) {
                assert!(suggest(t, c.key).is_some(), "{}: {}", t.name, c.key);
            }
        }
        // Nothing to suggest for an unknown key.
        assert!(suggest(&cases[0], "nope").is_none());
    }

    #[test]
    fn grouped_fixes_settle_all_their_checks() {
        let pale = theme("Pale", 0xfffbfc, 0xfbf0f3, 0x8a8f96, 0xecd6de, 0xf0a0b8);
        let issues = |t: &CustomTheme| contrast_issues(&preview_palette(t)).into_iter().map(|(c, _)| c.key).collect::<Vec<_>>();
        let keys = issues(&pale);
        let (fixes, none) = group_fixes(&pale, &keys);
        assert!(!none);
        // One change per slot, and together they stand for every warning.
        let mut slots: Vec<usize> = fixes.iter().map(|f| f.slot).collect();
        slots.sort_unstable();
        slots.dedup();
        assert_eq!(slots.len(), fixes.len());
        assert_eq!(fixes.iter().map(|f| f.count).sum::<usize>(), keys.len());
        // Applying the text fix leaves no text warning behind.
        let fix = fixes.iter().find(|f| f.slot == 2).expect("the text is too pale");
        assert!(fix.count > 1);
        let mut fixed = pale.clone();
        let mut c = fixed.colors().unwrap();
        c[2] = fix.color;
        fixed.set_colors(c);
        let left = issues(&fixed);
        assert!(!left.iter().any(|k| k.starts_with("fg") || *k == "disabled-bg"), "{left:?}");
        assert_eq!(group_fixes(&pale, &[]), (vec![], false));
    }

    #[test]
    fn grades() {
        assert_eq!(grade(7.5, 4.5), "AAA");
        assert_eq!(grade(5.0, 4.5), "AA");
        assert_eq!(grade(4.0, 4.5), "Thấp");
        assert_eq!(grade(4.6, 3.0), "AAA");
        assert_eq!(grade(3.2, 3.0), "AA");
    }

    #[test]
    fn safe_file_names() {
        assert_eq!(safe_file_name(" a/b:c "), "a_b_c");
        assert_eq!(safe_file_name("  "), "theme");
    }

    #[derive(serde::Deserialize, Default, Debug, PartialEq)]
    struct Prefs {
        #[serde(default)]
        n: u32,
    }

    #[test]
    fn load_or_keep_reads_good_missing_and_blank_files() {
        let dir = temp_dir("keep-ok");
        let path = dir.join("native-x.json");
        let k = load_or_keep::<Prefs>(&path, true);
        assert!(k.value == Prefs::default() && k.problem.is_none() && !k.blocked);
        std::fs::write(&path, " \n").unwrap();
        let k = load_or_keep::<Prefs>(&path, true);
        assert!(k.problem.is_none() && !k.blocked);
        std::fs::write(&path, r#"{"n": 7, "later": true}"#).unwrap();
        let k = load_or_keep::<Prefs>(&path, true);
        assert!(k.value.n == 7 && k.problem.is_none() && !k.blocked && k.copy.is_none());
        // A byte-order mark from another editor is not damage.
        std::fs::write(&path, "\u{feff}{\"n\": 8}").unwrap();
        let k = load_or_keep::<Prefs>(&path, true);
        assert!(k.value.n == 8 && k.problem.is_none() && !k.blocked && k.copy.is_none());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn load_or_keep_keeps_a_broken_file_and_blocks() {
        let dir = temp_dir("keep-bad");
        let path = dir.join("native-x.json");
        std::fs::write(&path, r#"{"n": 7,,"#).unwrap();
        // No copy when backups are off (tests, screenshot mode), still blocked.
        let k = load_or_keep::<Prefs>(&path, false);
        assert!(k.blocked && k.copy.is_none() && k.value == Prefs::default() && k.problem.is_some());
        let k = load_or_keep::<Prefs>(&path, true);
        assert!(k.blocked);
        let copy = k.copy.expect("copied aside");
        assert!(copy.file_name().unwrap().to_string_lossy().starts_with("native-x.json.bad-"));
        assert_eq!(std::fs::read_to_string(&copy).unwrap(), r#"{"n": 7,,"#);
        assert!(k.problem.unwrap().contains(".bad-"));
        // The original is left alone.
        assert_eq!(std::fs::read_to_string(&path).unwrap(), r#"{"n": 7,,"#);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn load_or_keep_blocks_on_a_read_error() {
        let dir = temp_dir("keep-unreadable");
        // A folder where the file should be: reading it fails with something other than NotFound.
        let path = dir.join("native-x.json");
        std::fs::create_dir_all(&path).unwrap();
        let k = load_or_keep::<Prefs>(&path, true);
        assert!(k.blocked && k.problem.is_some() && k.copy.is_none());
        let _ = std::fs::remove_dir_all(dir);
    }
}
