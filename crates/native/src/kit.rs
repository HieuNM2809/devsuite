//! Shared widgets, styled after the WebView app's CSS (`web/public/css/app.css`): toolbar buttons
//! with an icon over a label, icon buttons, section titles, primary/danger buttons, toasts and the
//! app-wide status bar text that each tool fills in.

use crate::icons;
use crate::theme::Palette;
use eframe::egui::{self, Color32, RichText, Sense, Stroke, Vec2};

pub const GREEN: Color32 = Color32::from_rgb(0x5f, 0xb7, 0x60);
pub const RED: Color32 = Color32::from_rgb(0xe5, 0x53, 0x4b);
/// Base amber for warnings. Use `warn_text` for text: plain amber is ~2.5:1 on light themes.
pub const AMBER: Color32 = Color32::from_rgb(0xd2, 0x99, 0x22);

/// Status colours for TEXT (and thin marks) that keep 4.5:1 contrast on the page background, the
/// cards and the toolbars in every theme. Use these instead of fixed greens, ambers and reds, which fail on light or dark.
pub fn ok_text(p: &Palette) -> Color32 {
    crate::theme::readable_on(GREEN, &[p.bg, p.bg2, p.panel], p.fg, 4.5)
}
pub fn warn_text(p: &Palette) -> Color32 {
    crate::theme::readable_on(AMBER, &[p.bg, p.bg2, p.panel], p.fg, 4.5)
}
pub fn bad_text(p: &Palette) -> Color32 {
    crate::theme::readable_on(RED, &[p.bg, p.bg2, p.panel], p.fg, 4.5)
}

/// Hover and press amounts (0..1) for a widget, eased over ~120 ms / 80 ms, so fills and colours
/// fade in and out instead of snapping. Also sets the pointing-hand cursor on hover.
pub fn anim(ui: &egui::Ui, resp: &egui::Response) -> (f32, f32) {
    let ctx = ui.ctx();
    let click = resp.sense.senses_click();
    let h = ctx.animate_bool_with_time(resp.id.with("fx-h"), resp.hovered() && click, 0.12);
    let d = ctx.animate_bool_with_time(resp.id.with("fx-d"), click && resp.is_pointer_button_down_on(), 0.08);
    if resp.hovered() && click {
        ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    (h, d)
}

/// Cuts text with "…" so it fits in `width` at `size`.
pub fn elide(ui: &egui::Ui, text: &str, width: f32, size: f32) -> String {
    let font = egui::FontId::proportional(size);
    elide_with(&one_line(text), width, |t| ui.fonts_mut(|f| f.layout_no_wrap(t.to_string(), font.clone(), Color32::WHITE).size().x))
}

/// The most characters of a text that is cut to one line: more than the widest window shows.
const ELIDE_CHARS: usize = 2000;

/// `text` as one line for `elide`: a line break drew a second line over the row below (it becomes a
/// space), and a huge value (a pasted file) was measured whole on every frame.
fn one_line(text: &str) -> std::borrow::Cow<'_, str> {
    let cut = text.char_indices().nth(ELIDE_CHARS).map(|(i, _)| i);
    let head = &text[..cut.unwrap_or(text.len())];
    if cut.is_none() && !head.contains(['\n', '\r', '\t']) {
        return text.into();
    }
    let mut s = head.replace("\r\n", " ").replace(['\n', '\r', '\t'], " ");
    if cut.is_some() {
        s.push('…');
    }
    s.into()
}

/// The font-free part of `elide`: `measure` gives the width of a string. Keeps the longest prefix
/// (cut between chars) that fits with "…" after it, and gives "" when not even "…" fits.
pub fn elide_with(text: &str, width: f32, mut measure: impl FnMut(&str) -> f32) -> String {
    if width.is_nan() || width <= 0.0 {
        return String::new();
    }
    if text.is_empty() || measure(text) <= width {
        return text.to_string();
    }
    // Byte offset of each char: a cut before char n keeps n chars (the whole text does not fit).
    let ends: Vec<usize> = text.char_indices().map(|(i, _)| i).collect();
    let cut = |n: usize| format!("{}…", &text[..ends[n]]);
    let (mut lo, mut hi) = (0usize, ends.len() - 1);
    while lo < hi {
        let mid = (lo + hi).div_ceil(2);
        if measure(&cut(mid)) <= width { lo = mid } else { hi = mid - 1 }
    }
    // Only "…" is left: it was never measured, and a lone "…" wider than the room would overflow.
    if lo == 0 && measure("…") > width {
        return String::new();
    }
    cut(lo)
}

/// Cuts text with "…" in the middle so it fits in `width` at `size`: for paths, URLs and ids,
/// whose end (the file name, the last segment) matters as much as their start.
#[allow(dead_code)] // New: for tools showing paths in narrow places.
pub fn elide_middle(ui: &egui::Ui, text: &str, width: f32, size: f32) -> String {
    let font = egui::FontId::proportional(size);
    // On one line, like `elide`; not shortened first, as the end of the text is kept.
    let line = if text.contains(['\n', '\r', '\t']) { text.replace("\r\n", " ").replace(['\n', '\r', '\t'], " ") } else { text.to_string() };
    elide_middle_with(&line, width, |t| ui.fonts_mut(|f| f.layout_no_wrap(t.to_string(), font.clone(), Color32::WHITE).size().x))
}

/// The font-free part of `elide_middle`: keeps as many chars as fit, split between the start and
/// the end (the end gets the odd one), cut between chars, with "…" between them. Gives "" when
/// not even "…" fits, like `elide_with`.
pub fn elide_middle_with(text: &str, width: f32, mut measure: impl FnMut(&str) -> f32) -> String {
    if width.is_nan() || width <= 0.0 {
        return String::new();
    }
    if text.is_empty() || measure(text) <= width {
        return text.to_string();
    }
    let chars: Vec<char> = text.chars().collect();
    let cut = |n: usize| {
        let head = n / 2;
        let tail = n - head;
        let mut s: String = chars[..head].iter().collect();
        s.push('…');
        s.extend(&chars[chars.len() - tail..]);
        s
    };
    // n chars kept (the whole text does not fit, so at most len - 1).
    let (mut lo, mut hi) = (0usize, chars.len() - 1);
    while lo < hi {
        let mid = (lo + hi).div_ceil(2);
        if measure(&cut(mid)) <= width { lo = mid } else { hi = mid - 1 }
    }
    if lo == 0 && measure("…") > width {
        return String::new();
    }
    cut(lo)
}

pub fn mix(a: Color32, b: Color32, t: f32) -> Color32 {
    crate::theme::mix(a, b, t)
}

/// A fill that fades in with hover and deepens a little while pressed.
fn fx_fill(p: &Palette, h: f32, d: f32) -> Color32 {
    mix(p.bg3, bg4(p), d).gamma_multiply(h.max(d))
}

/// A 2 px accent ring while the widget has the keyboard focus (Tab, arrow keys): these widgets
/// paint themselves, so egui's own focus look never shows on them. A click focuses too but shows
/// no ring, like CSS :focus-visible. Tools that paint their own widgets call it too, so every
/// keyboard focus in the app looks the same.
pub fn focus_ring(ui: &egui::Ui, p: &Palette, resp: &egui::Response, rect: egui::Rect, radius: f32) {
    if resp.focused_via().is_some_and(|d| d != egui::FocusDirection::None) {
        ui.painter().rect_stroke(rect, radius, Stroke::new(2.0, ring_color(p)), egui::StrokeKind::Inside);
    }
}

/// The accent, moved toward the text colour until a ring in it shows (3:1) on every surface and on
/// a selected row, where the plain accent sank into the selection.
fn ring_color(p: &Palette) -> Color32 {
    crate::theme::readable_on(p.accent, &[p.bg, p.bg2, p.bg3, p.panel, p.sel], p.fg, 3.0)
}

/// `.tb-btn`: icon (18 px) over an 11 px label, hover fills with bg3.
pub fn tb_btn(ui: &mut egui::Ui, p: &Palette, icon: &str, label: &str, enabled: bool) -> egui::Response {
    let font = egui::FontId::proportional(11.0);
    let w = ui.fonts_mut(|f| f.layout_no_wrap(label.into(), font.clone(), p.fg).size().x).max(30.0) + 16.0;
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w.max(46.0), 42.0), if enabled { Sense::click() } else { Sense::hover() });
    let (h, d) = if enabled { anim(ui, &resp) } else { (0.0, 0.0) };
    if h > 0.0 || d > 0.0 {
        ui.painter().rect_filled(rect, 7.0, fx_fill(p, h, d));
    }
    let fg = if enabled { mix(p.fg2, p.fg, h) } else { disabled_fg(p) };
    // The icon lifts 1 px on hover and sinks back while pressed.
    let lift = h - d * 1.5;
    icons::paint(ui, egui::Rect::from_center_size(rect.center_top() + egui::vec2(0.0, 14.0 - lift), Vec2::splat(18.0)), icon, 18.0, fg);
    ui.painter().text(rect.center_top() + egui::vec2(0.0, 32.0), egui::Align2::CENTER_CENTER, label, font, fg);
    focus_ring(ui, p, &resp, rect, 7.0);
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, enabled, label));
    resp
}

/// The contrast a disabled label keeps on the toolbar: readable (WCAG's 3:1 for icons and UI
/// text), yet clearly fainter than an enabled one (fg2 is 6:1 or more on every theme).
const DISABLED_CONTRAST: f32 = 3.0;

/// The colour of a disabled toolbar label and icon: fg2 faded toward the toolbar (`p.panel`) only
/// as far as it still reads at `DISABLED_CONTRAST`. An opaque colour, unlike the 40 % alpha it
/// replaces, which fell to ~1.85:1 on light themes.
pub fn disabled_fg(p: &Palette) -> Color32 {
    crate::theme::readable(mix(p.fg2, p.panel, 0.7), p.panel, p.fg2, DISABLED_CONTRAST)
}

/// `fg` faded toward `on` (what it is drawn on) as far as it still reads at `DISABLED_CONTRAST`.
fn faded(fg: Color32, on: Color32) -> Color32 {
    crate::theme::readable(mix(fg, on, 0.7), on, fg, DISABLED_CONTRAST)
}

/// Runs `paint` without egui's 50 % fade of a disabled ui, for widgets that paint their own
/// disabled colours: faded twice, their labels could not be read. An outer fade (a window
/// closing) stays.
fn undimmed(ui: &mut egui::Ui, paint: impl FnOnce(&mut egui::Ui)) {
    let op = ui.opacity();
    if !ui.is_enabled() {
        let alpha = ui.visuals().disabled_alpha().max(0.01);
        ui.set_opacity((op / alpha).min(1.0));
    }
    paint(ui);
    ui.set_opacity(op);
}

/// Tells screen readers what a painted button is: egui names only its own widgets.
fn name_button(resp: &egui::Response, name: &str) {
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, resp.enabled(), name));
}

/// `.tb-sep`: a 1 px divider 26 px tall.
pub fn tb_sep(ui: &mut egui::Ui, p: &Palette) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(13.0, 26.0), Sense::hover());
    ui.painter().vline(rect.center().x, rect.y_range(), Stroke::new(1.0, p.border));
}

/// `.icon-btn`: a 16 px icon in a 24 px square; `on` shows the accent state.
pub fn icon_btn(ui: &mut egui::Ui, p: &Palette, icon: &str, tip: &str) -> egui::Response {
    icon_btn_on(ui, p, icon, tip, false)
}

pub fn icon_btn_on(ui: &mut egui::Ui, p: &Palette, icon: &str, tip: &str, on: bool) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(24.0), Sense::click());
    let (h, d) = anim(ui, &resp);
    if on {
        ui.painter().rect_filled(rect, 6.0, accent_bg(p));
    } else if h > 0.0 || d > 0.0 {
        ui.painter().rect_filled(rect, 6.0, fx_fill(p, h, d));
    }
    let fg = if !ui.is_enabled() { disabled_fg(p) } else if on { p.accent } else { mix(p.fg2, p.fg, h) };
    undimmed(ui, |ui| icons::paint(ui, rect, icon, 16.0, fg));
    focus_ring(ui, p, &resp, rect, 6.0);
    name_button(&resp, tip);
    // In a disabled ui egui shows only the disabled tooltip: keep saying what the button is.
    if tip.is_empty() { resp } else { resp.on_hover_text(tip).on_disabled_hover_text(tip) }
}

/// `--accent-bg`: the accent at 22 % (dark) or 13 % (light).
pub fn accent_bg(p: &Palette) -> Color32 {
    p.accent.gamma_multiply(if p.dark { 0.22 } else { 0.13 })
}


/// `.btn.primary` as a widget, for `ui.add`, `add_enabled` and `add_sized`: the same look and
/// feedback as `primary_btn`.
pub fn primary(text: impl Into<String>, p: &Palette) -> Primary {
    Primary { text: text.into(), base: crate::theme::accent_fill(p), p: *p, min: Vec2::new(0.0, 30.0) }
}

/// See `primary`.
pub struct Primary {
    text: String,
    base: Color32,
    p: Palette,
    min: Vec2,
}

impl Primary {
    pub fn min_size(mut self, min: Vec2) -> Self {
        self.min = min;
        self
    }
}

impl egui::Widget for Primary {
    fn ui(self, ui: &mut egui::Ui) -> egui::Response {
        // A justified layout (add_sized, full-width columns) stretches the button.
        let (l, avail) = (*ui.layout(), ui.available_size());
        // Not to an unbounded width (inside a horizontal scroll area).
        let (jx, jy) = (l.horizontal_justify() && avail.x.is_finite(), l.vertical_justify() && avail.y.is_finite());
        let min = Vec2::new(if jx { avail.x } else { self.min.x }, if jy { avail.y } else { self.min.y });
        // A label wider than the size asked for is cut (full text on hover): the button grew over
        // its neighbours instead.
        let font = egui::FontId::new(13.0, crate::theme::semibold());
        let label = if jx { elide_with(&self.text, (avail.x - SOLID_MIN_PAD).max(0.0), |t| ui.fonts_mut(|f| f.layout_no_wrap(t.to_string(), font.clone(), Color32::WHITE).size().x)) } else { self.text.clone() };
        let resp = solid_btn(ui, &self.p, self.base, "", &label, min, jx.then_some(avail.x));
        if label == self.text {
            return resp;
        }
        name_button(&resp, &self.text);
        resp.on_hover_text(&self.text).on_disabled_hover_text(&self.text)
    }
}

/// The least padding (both sides together) around the label of a `Primary` whose width is given.
const SOLID_MIN_PAD: f32 = 10.0;

/// The fill of a solid (white-text) button: `base` darkened a little on hover and more while
/// pressed. Always darker, never lighter, so the white label only gains contrast.
fn solid_fill(base: Color32, h: f32, d: f32) -> Color32 {
    mix(base, Color32::BLACK, h * 0.1 + d * 0.08)
}

/// A solid 30 px button with white text and an optional leading icon, painted like `btn` (hover,
/// press sink, keyboard focus ring), at least `min` large, exactly `width` wide when given.
fn solid_btn(ui: &mut egui::Ui, p: &Palette, base: Color32, icon: &str, label: &str, min: Vec2, width: Option<f32>) -> egui::Response {
    let font = egui::FontId::new(13.0, crate::theme::semibold());
    let tw = if label.is_empty() { 0.0 } else { ui.fonts_mut(|f| f.layout_no_wrap(label.to_string(), font.clone(), Color32::WHITE).size().x) };
    let iw = if icon.is_empty() { 0.0 } else { 15.0 };
    let gap = if iw > 0.0 && tw > 0.0 { 7.0 } else { 0.0 };
    let w = if tw == 0.0 { 30.0 } else { tw + iw + gap + 26.0 };
    let enabled = ui.is_enabled();
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(width.unwrap_or(w.max(min.x)), min.y.max(24.0)), Sense::click());
    let (h, d) = if enabled { anim(ui, &resp) } else { (0.0, 0.0) };
    let r = rect.translate(Vec2::new(0.0, d));
    let (fill, fg) = if enabled { (solid_fill(base, h, d), Color32::WHITE) } else { (p.bg3, faded(p.fg2, p.bg3)) };
    if !p.dark && enabled {
        ui.painter().rect_filled(r.translate(Vec2::new(0.0, 1.0)), 7.0, Color32::from_black_alpha((22.0 * (1.0 - d)) as u8));
    }
    undimmed(ui, |ui| {
        ui.painter().rect_filled(r, 7.0, fill);
        if !enabled {
            ui.painter().rect_stroke(r, 7.0, Stroke::new(1.0, p.border), egui::StrokeKind::Inside);
        }
        let mut x = r.center().x - (iw + gap + tw) / 2.0;
        if iw > 0.0 {
            icons::paint(ui, egui::Rect::from_center_size(egui::pos2(x + iw / 2.0, r.center().y), Vec2::splat(15.0)), icon, 15.0, fg);
            x += iw + gap;
        }
        if tw > 0.0 {
            ui.painter().text(egui::pos2(x, r.center().y), egui::Align2::LEFT_CENTER, label, font, fg);
        }
    });
    name_button(&resp, label);
    // White on the accent would hide a white ring: the ring sits just outside the button.
    if resp.focused_via().is_some_and(|f| f != egui::FocusDirection::None) {
        ui.painter().rect_stroke(r.expand(2.0), 9.0, Stroke::new(2.0, ring_color(p)), egui::StrokeKind::Outside);
    }
    resp
}

/// The main action of a view as a painted 30 px accent button (hover darkens, press sinks).
pub fn primary_btn(ui: &mut egui::Ui, p: &Palette, icon: &str, label: &str) -> egui::Response {
    solid_btn(ui, p, crate::theme::accent_fill(p), icon, label, Vec2::new(0.0, 30.0), None)
}

/// `RED` darkened until a white label has 4.5:1 on it (3.9:1 as it is).
fn danger_fill() -> Color32 {
    crate::theme::readable(RED, Color32::WHITE, Color32::BLACK, 4.5)
}

/// A destructive action (delete, drop, force push) as a solid red 30 px button.
pub fn danger_btn(ui: &mut egui::Ui, p: &Palette, icon: &str, label: &str) -> egui::Response {
    solid_btn(ui, p, danger_fill(), icon, label, Vec2::new(0.0, 30.0), None)
}



/// `.toolbar`: the panel-coloured strip under a tool's tabs.
pub fn toolbar_frame(p: &Palette) -> egui::Frame {
    egui::Frame::new().fill(p.panel).inner_margin(egui::Margin::symmetric(8, 3))
}

/// The empty state of a view: an icon, a title, a line of help and optional actions.
pub fn empty_state(ui: &mut egui::Ui, p: &Palette, icon: &str, title: impl Into<egui::WidgetText>, help: &str, add: impl FnOnce(&mut egui::Ui)) {
    ui.vertical_centered(|ui| {
        ui.add_space((ui.available_height() * 0.28).max(20.0));
        let (r, _) = ui.allocate_exact_size(Vec2::splat(60.0), Sense::hover());
        // A tint of the accent, not bg2: that tile vanished on the pages whose background is bg2.
        ui.painter().rect_filled(r, 14.0, accent_bg(p));
        icons::paint(ui, r, icon, 30.0, p.accent);
        ui.add_space(14.0);
        ui.label(title);
        // No empty line (and its spacing) when there is no help.
        if !help.is_empty() {
            ui.add_space(4.0);
            ui.label(RichText::new(help).color(p.fg2));
        }
        ui.add_space(12.0);
        add(ui);
    });
}

/// A row of widgets centred in the width left, for the actions of `empty_state` (whose `add`
/// runs in a centred column, where a plain `ui.horizontal` sits at the left edge). The row's
/// width is measured as it is drawn and remembered, so no width has to be guessed; a frame whose
/// width changed is redrawn at once (`request_discard`), so it never shows off centre.
#[allow(dead_code)] // New: for tools' empty states, which centre their rows by guessed widths.
pub fn centered_row<R>(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    let id = ui.next_auto_id().with("kit-centered-row");
    let last = ui.data(|d| d.get_temp::<f32>(id));
    let sizing = ui.is_sizing_pass();
    ui.horizontal(|ui| {
        let pad = if sizing { 0.0 } else { centered_pad(ui.available_width(), last) };
        ui.add_space(pad);
        let start = ui.cursor().left();
        let r = add(ui);
        let w = (ui.min_rect().right() - start).max(0.0);
        let changed = match last {
            Some(l) => (l - w).abs() > 0.5,
            None => true,
        };
        if changed && !sizing {
            ui.data_mut(|d| d.insert_temp(id, w));
            ui.ctx().request_discard("kit::centered_row measured its width");
        }
        r
    })
    .inner
}

/// The space before a row `content` wide (None: not measured yet) so it sits in the middle of
/// `avail`: never negative (a row wider than the room starts at the left edge, like any row).
fn centered_pad(avail: f32, content: Option<f32>) -> f32 {
    match content {
        Some(w) if avail.is_finite() && w.is_finite() => ((avail - w) / 2.0).max(0.0),
        _ => 0.0,
    }
}

/// The padding inside a `card`, its border and corner radius.
const CARD_PAD: f32 = 12.0;
const CARD_RADIUS: u8 = 8;
/// A card's width when the room is unbounded (in a sizing pass, an auto-sized area).
const CARD_FALLBACK_W: f32 = 420.0;

/// A bordered card (`p.bg2`, 1 px border, 8 px corners, 12 px padding) whose body is always laid
/// out top to bottom: a plain `egui::Frame` inside `ui.horizontal` or a toolbar row inherits the
/// row's layout, so its body went beside its title instead of under it. `width`: None fills the
/// width left, Some(w) takes w (never more than is left), so cards can sit side by side in a row.
#[allow(dead_code)] // New: the shared form of the cards most tools draw for themselves.
pub fn card<R>(ui: &mut egui::Ui, p: &Palette, width: Option<f32>, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    let inner = card_inner_width(ui.available_width(), width, CARD_PAD);
    egui::Frame::new()
        .fill(p.bg2)
        .stroke(Stroke::new(1.0, p.border))
        .corner_radius(CARD_RADIUS)
        .inner_margin(egui::Margin::same(CARD_PAD as i8))
        .show(ui, |ui| {
            ui.set_width(inner);
            ui.vertical(|ui| {
                ui.set_width(inner);
                add(ui)
            })
            .inner
        })
        .inner
}

/// The content width of a card with `pad` padding and a 1 px border, in `avail` (the width left)
/// for the wanted outer width `want` (None: all of `avail`). Never negative, never more than
/// `avail`, and `CARD_FALLBACK_W` (or `want`) when `avail` is unbounded.
fn card_inner_width(avail: f32, want: Option<f32>, pad: f32) -> f32 {
    let outer = match (avail.is_finite(), want) {
        (true, Some(w)) => w.min(avail),
        (true, None) => avail,
        (false, Some(w)) if w.is_finite() => w,
        (false, _) => CARD_FALLBACK_W,
    };
    (outer - 2.0 * (pad + 1.0)).max(0.0)
}

// ---------- toasts ----------

#[derive(Clone, Copy, PartialEq, Debug)]
#[allow(dead_code)]
pub enum Kind {
    Info,
    Ok,
    Error,
}

#[derive(Clone)]
struct Toast {
    kind: Kind,
    text: String,
    born: f64,
}

/// The colour of a toast's icon and side bar: blue, green or red, darkened (light themes) or
/// lightened (dark ones) until it reads at 3:1 on the toast (bg3). Kit's GREEN is 2:1 on a light
/// toast as it is.
pub fn kind_color(p: &Palette, kind: Kind) -> Color32 {
    let base = match kind {
        Kind::Info => p.accent,
        Kind::Ok => GREEN,
        Kind::Error => RED,
    };
    crate::theme::readable(base, p.bg3, p.fg, 3.0)
}

/// The icon of a toast kind.
pub fn kind_icon(kind: Kind) -> &'static str {
    match kind {
        Kind::Info => "info",
        Kind::Ok => "ok",
        Kind::Error => "alert",
    }
}

/// The most toasts on screen at once: a new one pushes out the oldest.
const TOAST_MAX: usize = 5;

/// Adds a toast to the stack: the same text again moves to the top (one toast, fresh timer) and
/// the oldest drop out past `TOAST_MAX`.
fn push_toast(list: &mut Vec<Toast>, t: Toast) {
    list.retain(|x| x.text != t.text);
    list.push(t);
    if list.len() > TOAST_MAX {
        list.drain(..list.len() - TOAST_MAX);
    }
}

/// The time toasts are born and age by, in seconds. Not egui's `i.time`, which is when the last
/// frame BEGAN: a toast raised after a file dialog that blocked the frame, or by a worker while the
/// app was idle, was born already too old and never seen.
fn clock() -> f64 {
    static START: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
    START.get_or_init(std::time::Instant::now).elapsed().as_secs_f64()
}

fn toasts_id() -> egui::Id {
    egui::Id::NULL.with("kit-toasts")
}

/// Where `toasts_ui` last drew the toasts, and how many there were.
fn toasts_rect_id() -> egui::Id {
    egui::Id::NULL.with("kit-toasts-rect")
}

/// A hovered toast's birth time after a frame of `dt` seconds: moved forward by the frame so its
/// age stands still, never into the future, and with at least a second left once the pointer
/// leaves.
fn hold_born(born: f64, now: f64, dt: f64, life: f64) -> f64 {
    (born + dt.max(0.0)).min(now).max(now - life + 1.0)
}

/// A hovered toast stops holding once the pointer has rested this long (seconds): a mouse left on
/// it would otherwise keep it, and its wake-ups, going forever.
const TOAST_HOLD_STILL: f64 = 3.0;

/// Whether a hovered toast holds its age this frame: only while the window has focus and the
/// pointer moved within `TOAST_HOLD_STILL` seconds (someone is reading it).
fn holds_toast(hovered: bool, focused: bool, still_for: f64) -> bool {
    hovered && focused && still_for < TOAST_HOLD_STILL
}

/// How long a toast stays, in seconds: errors stay longer.
fn toast_life(kind: Kind) -> f64 {
    if kind == Kind::Error { 8.0 } else { 4.0 }
}

/// The most lines of a toast: a long error (a stack trace, a server's HTML page) covered the window.
/// The notification centre keeps the whole text.
const TOAST_ROWS: usize = 8;
/// The most characters laid out for a toast, well past what `TOAST_ROWS` lines hold.
const TOAST_CHARS: usize = 3000;

/// The part of a message a toast lays out: without blank ends, at most `TOAST_CHARS` characters.
fn toast_text(text: &str) -> &str {
    let text = text.trim();
    text.char_indices().nth(TOAST_CHARS).map_or(text, |(i, _)| &text[..i])
}

impl Toast {
    /// `toast_life`, plus a second for every 20 characters past the first 80 (12 s at most): four
    /// seconds are too short to read three lines.
    fn life(&self) -> f64 {
        let long = toast_text(&self.text).chars().count().saturating_sub(80);
        toast_life(self.kind) + (long as f64 / 20.0).min(12.0)
    }
}

const TOAST_MAX_W: f32 = 420.0;

/// The widest a toast may be in a window `screen_w` wide: `TOAST_MAX_W`, less in a narrow window
/// so it does not run off the left edge (both margins kept), and never under 120 px.
fn toast_width(screen_w: f32) -> f32 {
    TOAST_MAX_W.min(screen_w - TOAST_MARGIN.x * 2.0).max(120.0)
}

/// A toast's width besides its text: 15 px, a 16 px icon, an 8 px gap and 13 px at the end.
const TOAST_CHROME_W: f32 = 52.0;
/// The space above and under a toast's text.
const TOAST_PAD_Y: f32 = 10.0;

/// The width a toast's text wraps at in a toast at most `room` wide.
fn toast_text_w(room: f32) -> f32 {
    (room - TOAST_CHROME_W).max(40.0)
}

/// The toasts' bottom-right corner sits this far inside the window's (above the status bar).
const TOAST_MARGIN: Vec2 = Vec2::new(16.0, 34.0);
/// A one-line toast and the gap under it, for the estimate before the first draw.
const TOAST_ROW_H: f32 = 44.0;

/// The rect `n` toasts take before they have been drawn once (a toast raised this pass, before
/// `toasts_ui` ran): full width, one line each, in the bottom-right corner of `screen`.
fn toast_estimate(screen: egui::Rect, n: usize) -> Option<egui::Rect> {
    if n == 0 {
        return None;
    }
    let br = screen.right_bottom() - TOAST_MARGIN;
    Some(egui::Rect::from_min_max(br - egui::vec2(toast_width(screen.width()), TOAST_ROW_H * n as f32), br).intersect(screen))
}

/// The screen rect (egui points, like `Context::content_rect`) the visible toasts cover, or None
/// when no toast is showing. For native child windows egui cannot draw over, like the Calendar's
/// WebView2: hide or clip them while this is Some, or the toasts fall behind them.
///
/// Call it at the end of the pass (`Context::on_end_pass`) to get the rect drawn this pass; called
/// earlier it gives last pass's rect, grown to cover a toast raised since. Multiply by
/// `pixels_per_point` for physical pixels. Toasts still fading out count until they are gone.
#[allow(dead_code)] // For calendar.rs, which hides its WebView2 under toasts.
pub fn toast_area(ctx: &egui::Context) -> Option<egui::Rect> {
    let now = clock();
    let n = ctx.data(|d| d.get_temp::<Vec<Toast>>(toasts_id())).map_or(0, |l| l.iter().filter(|t| now - t.born < t.life()).count());
    if n == 0 {
        return None;
    }
    let drawn = ctx.data(|d| d.get_temp::<(usize, egui::Rect)>(toasts_rect_id()));
    let est = toast_estimate(ctx.content_rect(), n);
    match drawn {
        Some((m, r)) if m == n => Some(r),
        // More (or fewer) toasts than drawn: cover both, so a new one is never under the webview.
        Some((_, r)) => Some(est.map_or(r, |e| e.union(r))),
        None => est,
    }
}

// ---------- notification centre ----------

/// One entry of the notification centre: every toast, plus messages tools log without a toast.
#[derive(Clone)]
pub struct Note {
    pub kind: Kind,
    pub text: String,
    /// Unix time, seconds.
    pub at: i64,
    /// The tool that was open when it was logged.
    pub tool: String,
}

#[derive(Clone, Default)]
struct Notes {
    list: Vec<Note>,
    unread: usize,
}

fn notes_id() -> egui::Id {
    egui::Id::NULL.with("kit-notes")
}

/// Where the mouse is in this window, also while another app drags files over it (egui gets no
/// pointer events then). None when it cannot be told.
pub fn drag_pos(ctx: &egui::Context) -> Option<egui::Pos2> {
    #[cfg(windows)]
    if let Some(win) = ctx.input(|i| i.viewport().inner_rect) {
        let mut pt = windows::Win32::Foundation::POINT::default();
        if unsafe { windows::Win32::UI::WindowsAndMessaging::GetCursorPos(&mut pt) }.is_ok() {
            let ppp = ctx.pixels_per_point();
            return Some((egui::pos2(pt.x as f32 / ppp, pt.y as f32 / ppp) - win.min).to_pos2());
        }
    }
    ctx.input(|i| i.pointer.latest_pos())
}

/// The tool name new notes are tagged with (set by the shell each frame).
pub fn set_note_source(ctx: &egui::Context, tool: &str) {
    ctx.data_mut(|d| d.insert_temp(egui::Id::NULL.with("kit-note-src"), tool.to_string()));
}

/// Adds a message to the notification centre without showing a toast.
pub fn log(ctx: &egui::Context, kind: Kind, text: impl Into<String>) {
    let text = text.into();
    let tool = ctx.data(|d| d.get_temp::<String>(egui::Id::NULL.with("kit-note-src"))).unwrap_or_default();
    let at = chrono::Local::now().timestamp();
    ctx.data_mut(|d| {
        let n = d.get_temp_mut_or_default::<Notes>(notes_id());
        // The same message twice in a row counts once.
        if n.list.last().is_some_and(|l| l.text == text && at - l.at < 5) {
            return;
        }
        n.list.push(Note { kind, text, at, tool });
        n.unread += 1;
        if n.list.len() > 200 {
            n.list.remove(0);
        }
    });
}

/// The notification centre: newest last, and how many are unread.
pub fn notes(ctx: &egui::Context) -> (Vec<Note>, usize) {
    ctx.data(|d| d.get_temp::<Notes>(notes_id())).map(|n| (n.list, n.unread)).unwrap_or_default()
}

pub fn notes_read(ctx: &egui::Context) {
    ctx.data_mut(|d| d.get_temp_mut_or_default::<Notes>(notes_id()).unread = 0);
}

pub fn notes_clear(ctx: &egui::Context) {
    ctx.data_mut(|d| d.remove::<Notes>(notes_id()));
}

// ---------- loading ----------

/// How often the loading animations (skeleton shimmer, `spinner`) draw a new frame: 10 a second,
/// not egui's every-frame repaint, so a view left loading costs next to no CPU.
const ANIM_TICK: std::time::Duration = std::time::Duration::from_millis(100);

/// While the window is in the background the animations hold still, but the view is still looked
/// at once a second: a page that polls its worker only when it repaints must not stay "loading"
/// forever behind another window.
const ANIM_IDLE: std::time::Duration = std::time::Duration::from_secs(1);

/// When a loading animation wants its next frame: every `ANIM_TICK` with the focus, every
/// `ANIM_IDLE` without (and no movement then), never while minimised (restoring repaints anyway).
fn anim_wait(focused: bool, minimized: bool) -> Option<std::time::Duration> {
    if minimized {
        None
    } else if focused {
        Some(ANIM_TICK)
    } else {
        Some(ANIM_IDLE)
    }
}

/// Whether loading animations move: the window has the focus and is not minimised.
fn may_animate(ctx: &egui::Context) -> bool {
    ctx.input(|i| i.focused && !i.viewport().minimized.unwrap_or(false))
}

/// Asks for the next frame of a loading animation drawn in `rect`, only while `rect` is on screen
/// (a placeholder scrolled out of view or clipped away does not keep the app awake).
fn anim_tick(ui: &egui::Ui, rect: egui::Rect) {
    if !ui.is_rect_visible(rect) {
        return;
    }
    let (focused, minimized) = ui.input(|i| (i.focused, i.viewport().minimized.unwrap_or(false)));
    if let Some(d) = anim_wait(focused, minimized) {
        ui.ctx().request_repaint_after(d);
    }
}

/// The shimmer's brightness (0 highlight, 1 base) of row `row` at `t` seconds: a soft band that
/// runs down the rows, once every ~1.4 s.
fn shimmer_phase(t: f32, row: usize) -> f32 {
    ((t * 0.7 - row as f32 * 0.08).rem_euclid(1.0) - 0.5).abs() * 2.0
}

/// Grey placeholder bars that shimmer while data loads, instead of a bare spinner.
pub fn skeleton(ui: &mut egui::Ui, p: &Palette, rows: usize) {
    let t = ui.input(|i| i.time) as f32;
    // Inside a horizontal scroll area the width is unbounded: fall back to a card's width rather
    // than allocate an infinite row.
    let w = match ui.available_width() {
        w if w.is_finite() => w.max(0.0),
        _ => 420.0,
    };
    // bg3 on light themes too: bg2 bars were 1.1:1 on White, an empty page.
    let base = p.bg3;
    let hi = mix(base, if p.dark { Color32::WHITE } else { Color32::BLACK }, 0.05);
    let moving = may_animate(ui.ctx());
    let mut all = egui::Rect::NOTHING;
    for i in 0..rows {
        // Varied widths, like lines of real content.
        let f = [0.92, 0.7, 0.84, 0.55, 0.78, 0.63][i % 6];
        let (r, _) = ui.allocate_exact_size(egui::vec2(w, 22.0), Sense::hover());
        all = all.union(r);
        let bar = egui::Rect::from_min_size(r.min + egui::vec2(0.0, 5.0), egui::vec2(w * f, 12.0));
        // Still (the base grey) while the window is in the background.
        let phase = if moving { shimmer_phase(t, i) } else { 1.0 };
        ui.painter().rect_filled(bar, 4.0, mix(hi, base, phase));
    }
    if rows > 0 {
        anim_tick(ui, all);
    }
}

/// How many dots `spinner` draws in its ring.
const SPIN_DOTS: usize = 8;

/// The opacity of dot `i` of the spinner when dot `head` is the bright one: full at the head,
/// fading over the dots behind it (clockwise), faint for the rest.
fn spin_alpha(i: usize, head: usize) -> f32 {
    let behind = (head + SPIN_DOTS - i % SPIN_DOTS) % SPIN_DOTS;
    (1.0 - behind as f32 * 0.22).max(0.18)
}

/// A small busy indicator, `size` px square: a ring of dots whose bright one steps round 10 times
/// a second. Use it instead of `egui::Spinner`, which repaints the whole app every frame for as
/// long as it shows; this one holds still while the window is in the background.
pub fn spinner(ui: &mut egui::Ui, size: f32, color: Color32) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(size), Sense::hover());
    if ui.is_rect_visible(rect) {
        let step = if may_animate(ui.ctx()) { (ui.input(|i| i.time) / ANIM_TICK.as_secs_f64()) as usize } else { 0 };
        let head = step % SPIN_DOTS;
        let c = rect.center();
        let dot = (size * 0.11).max(1.2);
        let ring = size / 2.0 - dot;
        for i in 0..SPIN_DOTS {
            let a = std::f32::consts::TAU * i as f32 / SPIN_DOTS as f32 - std::f32::consts::FRAC_PI_2;
            ui.painter().circle_filled(c + ring * Vec2::angled(a), dot, color.gamma_multiply(spin_alpha(i, head)));
        }
        anim_tick(ui, rect);
    }
    resp
}

/// A centred loading card: skeleton lines and a line of text.
pub fn loading(ui: &mut egui::Ui, p: &Palette, text: &str) {
    ui.vertical_centered(|ui| {
        ui.add_space((ui.available_height() * 0.2).max(16.0));
        egui::Frame::new().fill(p.bg).stroke(Stroke::new(1.0, p.border)).corner_radius(10).inner_margin(18).show(ui, |ui| {
            ui.set_width(ui.available_width().min(420.0));
            ui.horizontal(|ui| {
                spinner(ui, 14.0, p.accent);
                // Wraps inside the card: a row label does not wrap by itself, so a long message
                // ("Đang gửi request… 12 s") ran out of a narrow card and was clipped.
                ui.add(egui::Label::new(RichText::new(text).color(p.fg2)).wrap().selectable(false));
            });
            ui.add_space(8.0);
            skeleton(ui, p, 5);
        });
    });
}

/// Shows a toast in the bottom-right corner for a few seconds (errors stay longer).
pub fn toast(ctx: &egui::Context, kind: Kind, text: impl Into<String>) {
    let text = crate::i18n::os_text(text.into());
    log(ctx, kind, text.clone());
    ctx.data_mut(|d| {
        push_toast(d.get_temp_mut_or_default::<Vec<Toast>>(toasts_id()), Toast { kind, text, born: clock() });
    });
    ctx.request_repaint();
}

pub fn toasts_ui(ctx: &egui::Context, p: &Palette) {
    let now = clock();
    // One lock for reading and clearing: a toast raised by a worker in between was removed unseen.
    let mut list = ctx.data_mut(|d| {
        let mut list = d.get_temp::<Vec<Toast>>(toasts_id()).unwrap_or_default();
        list.retain(|t| now - t.born < t.life());
        if list.is_empty() {
            d.remove::<Vec<Toast>>(toasts_id());
            d.remove::<(usize, egui::Rect)>(toasts_rect_id());
        }
        list
    });
    if list.is_empty() {
        return;
    }
    let drawn: Vec<(String, f64)> = list.iter().map(|t| (t.text.clone(), t.born)).collect();
    let mut closed = None;
    let mut hovered = None;
    let screen = ctx.content_rect();
    let shown = list.len();
    let area = egui::Area::new(egui::Id::NULL.with("kit-toasts-area"))
        .order(egui::Order::Tooltip)
        .pivot(egui::Align2::RIGHT_BOTTOM)
        .fixed_pos(screen.right_bottom() - TOAST_MARGIN)
        .show(ctx, |ui| {
            // Right edges in line: toasts of different widths were lined up on the left, so the short
            // ones hung in the window away from its edge.
            let room = toast_width(screen.width());
            let galleys: Vec<_> = list
                .iter()
                .map(|t| {
                    let mut job = egui::text::LayoutJob::simple(toast_text(&t.text).to_string(), egui::FontId::proportional(13.0), p.fg, toast_text_w(room));
                    job.wrap.max_rows = TOAST_ROWS;
                    ui.fonts_mut(|f| f.layout_job(job))
                })
                .collect();
            let widest = galleys.iter().map(|g| g.size().x).fold(0.0, f32::max).ceil() + TOAST_CHROME_W;
            for (i, (t, g)) in list.iter().zip(galleys).enumerate() {
                let color = kind_color(p, t.kind);
                // The whole toast fades: with only its frame fading, the text stood on the page behind.
                ui.set_opacity(toast_opacity(now - t.born, t.life()));
                let h = g.size().y.max(26.0) + TOAST_PAD_Y * 2.0;
                let (row, _) = ui.allocate_exact_size(egui::vec2(widest, h), Sense::hover());
                let rect = egui::Rect::from_min_max(egui::pos2(row.right() - g.size().x.ceil() - TOAST_CHROME_W, row.top()), row.max);
                let resp = ui.interact(rect, ui.scope_id().with(("toast", i)), Sense::click());
                resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &t.text));
                let shadow = egui::epaint::Shadow { offset: [0, 8], blur: 24, spread: 0, color: Color32::from_black_alpha(if p.dark { 90 } else { 30 }) };
                let painter = ui.painter();
                painter.add(shadow.as_shape(rect, 6));
                painter.rect_filled(rect, 6.0, p.bg3);
                // The side bar is the toast's own shape cut to 4 px, so it follows the round corners.
                let bar = rect.with_max_x(rect.left() + 4.0).intersect(ui.clip_rect());
                painter.with_clip_rect(bar).rect_filled(rect, 6.0, color);
                // A click closes it: the hover outline says it is clickable.
                let edge = if resp.hovered() { mix(p.border, color, 0.6) } else { p.border };
                painter.rect_stroke(rect, 6.0, Stroke::new(1.0, edge), egui::StrokeKind::Inside);
                // The icon sits on the first line, in the middle of a one-line toast.
                let y = rect.center().y - g.size().y / 2.0;
                let line = g.size().y / g.rows.len().max(1) as f32;
                let left = rect.left() + 15.0;
                icons::paint(ui, egui::Rect::from_center_size(egui::pos2(left + 8.0, y + line / 2.0), Vec2::splat(16.0)), kind_icon(t.kind), 16.0, color);
                painter.galley(egui::pos2(left + 24.0, y), g, p.fg);
                if resp.hovered() {
                    hovered = Some(i);
                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                }
                if resp.clicked() {
                    closed = Some(i);
                }
                ui.add_space(6.0);
            }
        });
    // A toast under the pointer does not run out while it is being read.
    // The real time since the last frame: `stable_dt` is a 1/60 s guess after an idle wait, which
    // let a hovered toast run out while it was being read.
    // Not forever, though: a pointer resting on it for a while, or a window in the background,
    // lets it run out.
    if let Some(i) = hovered {
        let (dt, focused, still) = ctx.input(|i| (i.unstable_dt as f64, i.focused, i.pointer.time_since_last_movement() as f64));
        if holds_toast(true, focused, still) {
            list[i].born = hold_born(list[i].born, now, dt, list[i].life());
        }
    }
    if let Some(i) = closed {
        list.remove(i);
    }
    // For `toast_area`: the toasts and their shadow (8 px down, 24 px blur), as drawn this pass.
    let covered = area.response.rect.expand2(egui::vec2(12.0, 6.0)).translate(egui::vec2(0.0, 6.0));
    ctx.data_mut(|d| {
        d.insert_temp(toasts_rect_id(), (shown, covered));
        // A worker thread may have raised a toast while these were drawn: it is kept.
        let stored = d.get_temp_mut_or_default::<Vec<Toast>>(toasts_id());
        *stored = keep_new_toasts(list.clone(), std::mem::take(stored), &drawn, now);
    });
    let ages: Vec<(f64, f64)> = list.iter().map(|t| (now - t.born, t.life())).collect();
    if let Some(wait) = toast_wait(&ages) {
        ctx.request_repaint_after(wait);
    }
}

/// The toasts to keep after a frame: `list` (as drawn, without the one just closed) and those in
/// `stored` that were not there when the frame began (`drawn`: text and birth time of each).
fn keep_new_toasts(mut list: Vec<Toast>, stored: Vec<Toast>, drawn: &[(String, f64)], now: f64) -> Vec<Toast> {
    for t in stored {
        // One that had run out before the frame began was not drawn either: it goes.
        if now - t.born < t.life() && !drawn.iter().any(|(text, born)| *text == t.text && *born == t.born) {
            push_toast(&mut list, t);
        }
    }
    list
}

/// How long a toast takes to fade in, and to fade out at the end of its life (seconds).
const TOAST_FADE_IN: f64 = 0.18;
const TOAST_FADE_OUT: f64 = 0.3;

/// A toast's opacity at `age` seconds of a `life`: fades in, holds, fades out.
fn toast_opacity(age: f64, life: f64) -> f32 {
    let a = (age / TOAST_FADE_IN).clamp(0.0, 1.0);
    let b = ((life - age) / TOAST_FADE_OUT).clamp(0.0, 1.0);
    a.min(b) as f32
}

/// When the toasts (`(age, life)` each) need their next frame: right away while one fades in or
/// out, else when the first one starts fading out. No frames in between: a toast standing still
/// costs nothing.
fn toast_wait(toasts: &[(f64, f64)]) -> Option<std::time::Duration> {
    let frame = 1.0 / 60.0;
    toasts
        .iter()
        .map(|&(age, life)| {
            if age < TOAST_FADE_IN || age >= life - TOAST_FADE_OUT {
                frame
            } else {
                (life - TOAST_FADE_OUT - age).max(frame)
            }
        })
        .min_by(f64::total_cmp)
        .map(std::time::Duration::from_secs_f64)
}

/// A collapsible list section like the WebView app's Git sidebar ("▾ BRANCHES  2  +"): a small
/// uppercase header with a count and an optional add button. Returns (open, add clicked).
pub fn section(ui: &mut egui::Ui, p: &Palette, id: &str, title: &str, count: usize, default_open: bool, add_tip: Option<&str>) -> (bool, bool) {
    let key = egui::Id::NULL.with(("kit-section", id));
    let mut open = ui.data_mut(|d| *d.get_persisted_mut_or(key, default_open));
    let mut add = false;
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 24.0), Sense::click());
    let (h, d) = anim(ui, &resp);
    if h > 0.0 {
        ui.painter().rect_filled(rect, 5.0, fx_fill(p, h, d));
    }
    icons::paint(ui, egui::Rect::from_center_size(egui::pos2(rect.left() + 9.0, rect.center().y), Vec2::splat(12.0)), if open { "chevron-down" } else { "chevron-right" }, 12.0, p.fg3);
    let t: String = title.to_uppercase().chars().flat_map(|c| [c, '\u{200A}']).collect();
    let tfont = egui::FontId::new(11.0, crate::theme::semibold());
    let cfont = egui::FontId::proportional(11.0);
    let count_s = count.to_string();
    // The title is cut with "…" before it runs under the count and the add button (narrow sidebars).
    let count_w = ui.fonts_mut(|f| f.layout_no_wrap(count_s.clone(), cfont.clone(), p.fg3).size().x);
    let room = rect.width() - 20.0 - 6.0 - if add_tip.is_some() { 24.0 } else { 0.0 } - count_w - 8.0;
    let full = t.trim_end_matches('\u{200A}');
    let shown = elide_with(full, room, |s| ui.fonts_mut(|f| f.layout_no_wrap(s.to_string(), tfont.clone(), p.fg2).size().x));
    let resp = if shown != full { resp.on_hover_text(title) } else { resp };
    ui.painter().text(egui::pos2(rect.left() + 20.0, rect.center().y), egui::Align2::LEFT_CENTER, shown, tfont, p.fg2);
    let mut right = rect.right() - 6.0;
    if let Some(tip) = add_tip {
        let r = egui::Rect::from_center_size(egui::pos2(right - 10.0, rect.center().y), Vec2::splat(20.0));
        let b = ui.interact(r, key.with("add"), Sense::click());
        if b.hovered() {
            ui.painter().rect_filled(r, 4.0, bg4(p));
        }
        icons::paint(ui, r, "plus", 14.0, if b.hovered() { p.fg } else { p.fg3 });
        focus_ring(ui, p, &b, r, 4.0);
        name_button(&b, tip);
        add = b.on_hover_text(tip).clicked();
        right -= 24.0;
    }
    ui.painter().text(egui::pos2(right, rect.center().y), egui::Align2::RIGHT_CENTER, count_s, cfont, p.fg3);
    focus_ring(ui, p, &resp, rect, 5.0);
    name_button(&resp, title);
    if resp.clicked() && !add {
        open = !open;
        ui.data_mut(|d| d.insert_persisted(key, open));
    }
    (open, add)
}

fn bg4(p: &Palette) -> Color32 {
    crate::theme::bg4(p)
}

/// `.tree-row`: a 22 px row with an icon and a name; hover fills with bg3, `sel` with the selection.
pub fn tree_row(ui: &mut egui::Ui, p: &Palette, icon: &str, text: &str, extra: &str, strong: bool, sel: bool) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 24.0), Sense::click());
    // Selection and hover run edge to edge of the panel, as in the WebView app's lists.
    let full = egui::Rect::from_x_y_ranges(tree_band(ui.clip_rect().x_range(), rect.x_range()), rect.y_range());
    let (h, d) = anim(ui, &resp);
    if sel {
        ui.painter().rect_filled(full, 0.0, p.sel);
    } else if h > 0.0 {
        ui.painter().rect_filled(full, 0.0, fx_fill(p, h, d));
    }
    let (icon_c, extra_c) = row_colors(p, strong, sel);
    icons::paint(ui, egui::Rect::from_center_size(egui::pos2(rect.left() + 18.0, rect.center().y), Vec2::splat(14.0)), icon, 14.0, icon_c);
    let font = if strong { egui::FontId::new(13.0, crate::theme::semibold()) } else { egui::FontId::proportional(13.0) };
    let xfont = egui::FontId::proportional(11.5);
    // A name too long for the row is cut with "…" (the caller's tooltip, if any, has the rest)
    // and the grey extra after it is kept whole when it is short, else dropped: before, both ran
    // on past the panel edge and the count was clipped away.
    let room = rect.width() - TREE_TEXT_X - TREE_PAD_R;
    let measure = |t: &str, f: &egui::FontId| ui.fonts_mut(|fs| fs.layout_no_wrap(t.to_string(), f.clone(), p.fg).size().x);
    let line = one_line(text);
    let name_w = if line.is_empty() { 0.0 } else { measure(&line, &font) };
    let extra_w = if extra.is_empty() { 0.0 } else { measure(extra, &xfont) };
    let (name_room, show_extra) = tree_row_room(room, name_w, extra_w);
    let name = if name_w > name_room { elide_with(&line, name_room, |t| measure(t, &font)) } else { line.into_owned() };
    let g = ui.painter().layout_no_wrap(name, font, p.fg);
    let pos = egui::pos2(rect.left() + TREE_TEXT_X, rect.center().y - g.size().y / 2.0);
    let w = g.size().x;
    ui.painter().galley(pos, g, p.fg);
    if show_extra {
        ui.painter().text(egui::pos2(pos.x + w + TREE_EXTRA_GAP, rect.center().y), egui::Align2::LEFT_CENTER, extra, xfont, extra_c);
    }
    focus_ring(ui, p, &resp, full, 0.0);
    resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, resp.enabled(), sel, text));
    resp
}

/// How far past its row a tree row's band may reach to meet the panel's edge: an indent on the
/// left, the panel's padding and scroll bar on the right.
const TREE_BLEED_L: f32 = 64.0;
const TREE_BLEED_R: f32 = 24.0;

/// The x range of a tree row's selection band: out to the panel's edges (`clip`) when they are
/// just past the row. A list that is only part of its clip area (columns side by side in one
/// panel) keeps the band in its own row, instead of painting it across the pane next to it.
fn tree_band(clip: egui::Rangef, row: egui::Rangef) -> egui::Rangef {
    let left = if row.min - clip.min <= TREE_BLEED_L { clip.min } else { row.min };
    let right = if clip.max - row.max <= TREE_BLEED_R { clip.max } else { row.max };
    egui::Rangef::new(left, right)
}

/// Where a tree row's name starts, the room kept free at its right end, and the gap before the extra.
const TREE_TEXT_X: f32 = 32.0;
const TREE_PAD_R: f32 = 6.0;
const TREE_EXTRA_GAP: f32 = 8.0;
/// The least a name keeps before the extra gives way to it.
const TREE_NAME_MIN: f32 = 24.0;

/// The width a tree row's name may take in `room`, and whether the extra (`extra_w` wide, 0 when
/// there is none) still shows: everything when it fits; else the extra stays whole while the name
/// keeps at least `TREE_NAME_MIN`, and the name gets the whole room otherwise.
fn tree_row_room(room: f32, name_w: f32, extra_w: f32) -> (f32, bool) {
    let room = room.max(0.0);
    if extra_w <= 0.0 {
        return (room, false);
    }
    let with_extra = room - extra_w - TREE_EXTRA_GAP;
    if name_w <= with_extra || with_extra >= TREE_NAME_MIN {
        (with_extra.max(0.0), true)
    } else {
        (room, false)
    }
}

/// A tree row's icon and extra-text colours: accent or hint grey, kept at 3:1 on the selection
/// when the row is selected (the hint grey falls to 2.3:1 on the dark presets' selection).
fn row_colors(p: &Palette, strong: bool, sel: bool) -> (Color32, Color32) {
    let icon = if strong { p.accent } else { p.fg3 };
    if !sel {
        return (icon, p.fg3);
    }
    let on = |c| crate::theme::readable(c, p.sel, p.fg, 3.0);
    (on(icon), on(p.fg3))
}

/// Tabs inside a tool (request / response parts, views): the same segmented control as
/// `segmented`, so every tool switches views the same way. Returns true when the selection changed.
pub fn tabs<T: PartialEq + Copy>(ui: &mut egui::Ui, p: &Palette, value: &mut T, items: &[(T, &str)]) -> bool {
    let labels: Vec<&str> = items.iter().map(|i| i.1).collect();
    // Sibling tab bars share a scope id: tell them apart by their labels (counts left out, so the
    // pill does not jump when a count changes).
    let key = tab_key(&labels);
    let sel = items.iter().position(|i| i.0 == *value).unwrap_or(usize::MAX);
    match seg_impl(ui, p, ui.scope_id().with(key), sel, &labels, 32.0, 13.0) {
        Some(i) => {
            *value = items[i].0;
            true
        }
        None => false,
    }
}

/// The id key of a tab bar: its labels without their counts ("Headers (3)" gives "Headers").
fn tab_key(labels: &[&str]) -> String {
    labels.iter().map(|l| l.split(" (").next().unwrap_or(l)).collect::<Vec<_>>().join("|")
}

/// The segmented control across the whole width (side panels): the items share it equally.
pub fn seg_fill<T: PartialEq + Copy>(ui: &mut egui::Ui, p: &Palette, value: &mut T, items: &[(T, &str)]) -> bool {
    let labels: Vec<&str> = items.iter().map(|i| i.1).collect();
    let key = tab_key(&labels);
    let sel = items.iter().position(|i| i.0 == *value).unwrap_or(usize::MAX);
    let w = ui.available_width();
    match seg_draw(ui, p, ui.scope_id().with(("seg-fill", key)), sel, &labels, 30.0, 12.5, Some(w)) {
        Some(i) => {
            *value = items[i].0;
            true
        }
        None => false,
    }
}

/// A small segmented control for a choice between a few values (settings, toggles in a toolbar).
pub fn seg<T: PartialEq + Copy>(ui: &mut egui::Ui, p: &Palette, value: &mut T, items: &[(T, &str)]) -> bool {
    let labels: Vec<&str> = items.iter().map(|i| i.1).collect();
    let sel = items.iter().position(|i| i.0 == *value).unwrap_or(usize::MAX);
    match seg_impl(ui, p, ui.scope_id().with(("seg-small", labels.join("|"))), sel, &labels, 28.0, 12.5) {
        Some(i) => {
            *value = items[i].0;
            true
        }
        None => false,
    }
}

/// The status bar at the bottom of a tool (Strata / Relay style): left and right items.
pub fn status_bar(ui: &mut egui::Ui, p: &Palette, left: &[String], right: &[String]) {
    egui::Frame::new().fill(p.panel).inner_margin(egui::Margin::symmetric(10, 3)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        // The right items go first so they always show; the left ones take the room left and are
        // cut with "…" (full text on hover) in a narrow window, instead of running under them.
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 16.0;
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                for t in right.iter().rev() {
                    ui.add(egui::Label::new(RichText::new(t).size(11.5).color(p.fg2)).wrap_mode(egui::TextWrapMode::Extend));
                }
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    for t in left {
                        ui.add(egui::Label::new(RichText::new(t).size(11.5).color(p.fg2)).truncate());
                    }
                });
            });
        });
    });
}

/// The height of every tool's header bar: a 30 px control row with 7 px above and below.
pub const HEADER_H: f32 = 44.0;
/// Left and right padding of the header bar.
const HEADER_PAD_X: f32 = 12.0;
/// The logo square, its corner radius and the icon in it.
const HEADER_LOGO: f32 = 26.0;
const HEADER_LOGO_ICON: f32 = 16.0;
/// The product name.
const HEADER_TITLE_SIZE: f32 = 15.5;
/// The longest the product name may get, as a share of the bar (then it is cut with "…").
const HEADER_TITLE_MAX: f32 = 0.35;
/// Between the name and the first of `add`'s widgets, and between those widgets.
const HEADER_GAP: f32 = 10.0;
const HEADER_ITEM_GAP: f32 = 8.0;

/// A product header bar (Strata's / Relay's top bar): coloured logo square, name, then
/// whatever `add` puts on the row.
///
/// Every tool's header looks the same: `HEADER_H` tall whatever `add` puts in it, 12 px padding at
/// both ends, a 26 px logo with a 16 px icon, the name in 15.5 px bold, and `add`'s widgets
/// vertically centred, 8 px apart, at the 30 px control height. A right-to-left layout inside
/// `add` puts its widgets against the same 12 px right edge in every tool. Widgets taller than
/// the bar are clipped rather than growing it.
pub fn app_header(ui: &mut egui::Ui, p: &Palette, icon: &str, name: &str, accent: Color32, add: impl FnOnce(&mut egui::Ui)) {
    // No gap under the bar: the 5 px item spacing left a strip of page colour between the bar's line
    // and the toolbar below. Allocated without it rather than moved back up by it, so a caller that
    // already set its spacing to 0 gets the same place.
    let gap_y = std::mem::take(&mut ui.spacing_mut().item_spacing.y);
    let (bar, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), HEADER_H), Sense::hover());
    ui.spacing_mut().item_spacing.y = gap_y;
    ui.painter().rect_filled(bar, 0.0, p.panel);
    let inner = bar.shrink2(Vec2::new(HEADER_PAD_X, 0.0));
    let mut row = ui.new_child(egui::UiBuilder::new().max_rect(inner).layout(egui::Layout::left_to_right(egui::Align::Center)));
    row.set_clip_rect(bar.intersect(ui.clip_rect()));
    row.spacing_mut().item_spacing.x = HEADER_ITEM_GAP;
    row.spacing_mut().interact_size.y = 30.0;
    let (r, _) = row.allocate_exact_size(Vec2::splat(HEADER_LOGO), Sense::hover());
    row.painter().rect_filled(r, 6.0, accent);
    icons::paint(&row, r, icon, HEADER_LOGO_ICON, Color32::WHITE);
    let font = egui::FontId::new(HEADER_TITLE_SIZE, crate::theme::bold());
    let title = elide_with(name, inner.width() * HEADER_TITLE_MAX, |t| row.fonts_mut(|f| f.layout_no_wrap(t.to_string(), font.clone(), p.fg).size().x));
    let resp = row.add(egui::Label::new(RichText::new(&title).font(font.clone()).color(p.fg)).selectable(false).wrap_mode(egui::TextWrapMode::Extend));
    if title != name {
        resp.on_hover_text(name);
    }
    row.add_space(HEADER_GAP - HEADER_ITEM_GAP);
    add(&mut row);
    ui.painter().hline(bar.x_range(), bar.bottom() - 0.5, Stroke::new(1.0, p.border));
}

/// `.btn` with a leading icon, flat until hovered (header buttons like "+ Connection").
pub fn flat_btn(ui: &mut egui::Ui, p: &Palette, icon: &str, label: &str) -> egui::Response {
    let font = egui::FontId::proportional(13.0);
    // An empty label gives a 28 px square with the icon in the middle (it sat 4 px left of it).
    let w = if label.is_empty() { 28.0 } else { ui.fonts_mut(|f| f.layout_no_wrap(label.to_string(), font.clone(), p.fg).size().x) + 36.0 };
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, 28.0), Sense::click());
    let (h, d) = anim(ui, &resp);
    if h > 0.0 || d > 0.0 {
        ui.painter().rect_filled(rect, 6.0, fx_fill(p, h, d));
    }
    let icon_x = if label.is_empty() { rect.center().x } else { rect.left() + 14.0 };
    let (icon_c, fg) = if ui.is_enabled() { (mix(p.fg2, p.accent, h), p.fg) } else { (disabled_fg(p), disabled_fg(p)) };
    undimmed(ui, |ui| {
        icons::paint(ui, egui::Rect::from_center_size(egui::pos2(icon_x, rect.center().y), Vec2::splat(15.0)), icon, 15.0, icon_c);
        if !label.is_empty() {
            ui.painter().text(egui::pos2(rect.left() + 26.0, rect.center().y), egui::Align2::LEFT_CENTER, label, font, fg);
        }
    });
    name_button(&resp, label);
    focus_ring(ui, p, &resp, rect, 6.0);
    resp
}

/// `.badge`: a small rounded count.
pub fn badge(ui: &mut egui::Ui, p: &Palette, text: &str) -> egui::Response {
    // Painted at its own size: as a Frame in a row it took the row's whole height, a tall pill.
    // One line always, and at least as wide as tall, so a single digit sits in a circle.
    let g = ui.painter().layout_no_wrap(text.to_string(), egui::FontId::proportional(11.0), p.fg2);
    let (rect, resp) = ui.allocate_exact_size(Vec2::new((g.size().x + 12.0).max(BADGE_H), BADGE_H), Sense::hover());
    ui.painter().rect_filled(rect, BADGE_H / 2.0, p.bg3);
    ui.painter().galley(rect.center() - g.size() / 2.0, g, p.fg2);
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, text));
    resp
}

/// The height of a `badge`, whatever row it sits in.
const BADGE_H: f32 = 18.0;

/// An outlined button with an optional leading icon: the fill fades in on hover, the border takes
/// the accent, and it sinks 1 px while pressed. `label` may be empty for an icon-only square.
pub fn btn(ui: &mut egui::Ui, p: &Palette, icon: &str, label: &str) -> egui::Response {
    let font = egui::FontId::proportional(13.0);
    let tw = if label.is_empty() { 0.0 } else { ui.fonts_mut(|f| f.layout_no_wrap(label.to_string(), font.clone(), p.fg).size().x) };
    let iw = if icon.is_empty() { 0.0 } else { 15.0 };
    let gap = if iw > 0.0 && tw > 0.0 { 7.0 } else { 0.0 };
    let w = if tw == 0.0 { 30.0 } else { tw + iw + gap + 24.0 };
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, 30.0), Sense::click());
    let (h, d) = anim(ui, &resp);
    let r = rect.translate(Vec2::new(0.0, d));
    let enabled = ui.is_enabled();
    let fill = mix(mix(p.bg2, p.bg3, h), bg4(p), d);
    let stroke = if enabled { mix(crate::theme::border2(p), p.accent, h * 0.7) } else { p.border };
    // The label in the text colour: in fg2 an enabled button looked disabled.
    let (fg, icon_c) = if enabled { (p.fg, mix(p.fg2, p.accent, h)) } else { (faded(p.fg2, p.bg2), faded(p.fg2, p.bg2)) };
    if !p.dark && enabled {
        ui.painter().rect_filled(r.translate(Vec2::new(0.0, 1.0)), 7.0, Color32::from_black_alpha((14.0 * (1.0 - d)) as u8));
    }
    undimmed(ui, |ui| {
        ui.painter().rect(r, 7.0, fill, Stroke::new(1.0, stroke), egui::StrokeKind::Inside);
        let mut x = r.center().x - (iw + gap + tw) / 2.0;
        if iw > 0.0 {
            icons::paint(ui, egui::Rect::from_center_size(egui::pos2(x + iw / 2.0, r.center().y), Vec2::splat(15.0)), icon, 15.0, icon_c);
            x += iw + gap;
        }
        if tw > 0.0 {
            ui.painter().text(egui::pos2(x, r.center().y), egui::Align2::LEFT_CENTER, label, font, fg);
        }
    });
    name_button(&resp, label);
    focus_ring(ui, p, &resp, r, 7.0);
    resp
}

/// A segmented control: the items sit in a rounded track and the selected one is a raised pill
/// that slides between them. Returns the newly picked index.
pub fn segmented(ui: &mut egui::Ui, p: &Palette, id: &str, selected: usize, items: &[&str]) -> Option<usize> {
    seg_impl(ui, p, egui::Id::NULL.with(("seg", id)), selected, items, 32.0, 13.0)
}

/// The one segmented look of the app: a grey rounded track, the selected item a white (or
/// raised, in dark themes) pill with accent text, the others grey text that darkens on hover.
fn seg_impl(ui: &mut egui::Ui, p: &Palette, key: egui::Id, selected: usize, items: &[&str], h: f32, size: f32) -> Option<usize> {
    seg_draw(ui, p, key, selected, items, h, size, None)
}

#[allow(clippy::too_many_arguments)]
fn seg_draw(ui: &mut egui::Ui, p: &Palette, key: egui::Id, selected: usize, items: &[&str], h: f32, size: f32, fill: Option<f32>) -> Option<usize> {
    let font = egui::FontId::new(size, crate::theme::semibold());
    let padx = if h < 31.0 { 22.0 } else { 26.0 };
    let inset = 3.0;
    let measure = |t: &str| ui.fonts_mut(|f| f.layout_no_wrap(t.to_string(), font.clone(), p.fg).size().x);
    let texts: Vec<f32> = items.iter().map(|t| measure(t)).collect();
    // A control wider than its room (a narrow pane, a crowded toolbar row) shrinks to the room and
    // cuts its labels with "…" (full text on hover), instead of being clipped at the right edge.
    let fill = fill.or_else(|| {
        let natural = texts.iter().map(|t| t + padx).sum::<f32>() + inset * 2.0;
        seg_shrink(natural, seg_room(ui), items.len())
    });
    let (widths, total) = match fill {
        // Exactly the requested width, whatever the labels need.
        Some(total) => (fill_widths(&texts, total - inset * 2.0, padx), total.max(0.0)),
        None => {
            let w: Vec<f32> = texts.iter().map(|t| t + padx).collect();
            let sum = w.iter().sum::<f32>() + inset * 2.0;
            (w, sum)
        }
    };
    // A label wider than its cell (less the smallest padding) is cut with "…" and shows in full on hover.
    let labels: Vec<String> = items
        .iter()
        .zip(&texts)
        .zip(&widths)
        .map(|((t, tw), w)| if *tw <= w - SEG_MIN_PAD + 0.5 { t.to_string() } else { elide_with(t, w - SEG_MIN_PAD, &measure) })
        .collect();
    let (track, _) = ui.allocate_exact_size(Vec2::new(total, h), Sense::hover());
    // The theme's own tone: a fixed cold grey looked foreign on Paper, Mint and Rose.
    ui.painter().rect_filled(track, (h / 3.4).round(), p.bg3);
    let mut x = track.left() + inset;
    let mut cells = Vec::new();
    for w in &widths {
        cells.push(egui::Rect::from_min_size(egui::pos2(x, track.top() + inset), Vec2::new(*w, h - inset * 2.0)));
        x += w;
    }
    let radius = (h / 4.4).round();
    let (pill_fill, on_fg) = seg_pill(p);
    if let Some(r) = cells.get(selected) {
        // Animated as offsets from the track, not screen x: a control that moves (window resize,
        // scrolling, a right-aligned toolbar) keeps its pill under the selected item instead of
        // sliding after it.
        let ctx = ui.ctx();
        let l = track.left() + ctx.animate_value_with_time(key.with("l"), r.left() - track.left(), 0.2);
        let rr = track.left() + ctx.animate_value_with_time(key.with("r"), r.right() - track.left(), 0.2);
        let pill = egui::Rect::from_min_max(egui::pos2(l, r.top()), egui::pos2(rr.max(l), r.bottom()));
        ui.painter().rect_filled(pill.translate(Vec2::new(0.0, 1.0)), radius, Color32::from_black_alpha(if p.dark { 60 } else { 18 }));
        ui.painter().rect_filled(pill, radius, pill_fill);
    }
    let mut picked = None;
    for (i, r) in cells.iter().enumerate() {
        let resp = ui.interact(*r, key.with(i), Sense::click());
        let (hv, _) = anim(ui, &resp);
        let on = i == selected;
        let fg = if on { on_fg } else { mix(p.fg2, p.fg, hv) };
        resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::Tab, resp.enabled(), on, items[i]));
        ui.painter().with_clip_rect(r.intersect(ui.clip_rect())).text(r.center(), egui::Align2::CENTER_CENTER, &labels[i], font.clone(), fg);
        focus_ring(ui, p, &resp, *r, radius);
        let resp = if labels[i] != items[i] { resp.on_hover_text(items[i]) } else { resp };
        if resp.clicked() && !on {
            picked = Some(i);
        }
    }
    picked
}

/// The selected pill of a segmented control and its label: white on light themes; on dark ones a
/// step clearly above the track (bg4 could hardly be told from it), the accent lightened to read
/// at 4.5:1 on it.
fn seg_pill(p: &Palette) -> (Color32, Color32) {
    let pill = if p.dark { mix(p.bg3, Color32::WHITE, 0.1) } else { Color32::WHITE };
    (pill, crate::theme::readable(p.accent, pill, p.fg, 4.5))
}

/// The smallest padding a segmented cell keeps around its label (the natural one is 22–26 px).
const SEG_MIN_PAD: f32 = 10.0;
/// The narrowest a cell gets when a segmented control shrinks: room for a letter or two and "…".
const SEG_CELL_MIN: f32 = SEG_MIN_PAD + 22.0;

/// The width a segmented control may take where it is drawn: the rest of the row, or a whole line
/// in a wrapping row (where it moves to the next line first). None in a sizing pass, whose room
/// is not the real one.
fn seg_room(ui: &egui::Ui) -> Option<f32> {
    if ui.is_sizing_pass() {
        return None;
    }
    let l = ui.layout();
    Some(if l.is_horizontal() && l.main_wrap() { ui.max_rect().width() } else { ui.available_width() })
}

/// The width a segmented control `natural` wide with `n` items shrinks to in `room`, or None when
/// it fits (or the room is unknown or unbounded). Never under `SEG_CELL_MIN` a cell: in a row
/// with almost no room left it overflows a little rather than turn into a row of "…".
fn seg_shrink(natural: f32, room: Option<f32>, n: usize) -> Option<f32> {
    let room = room.filter(|r| r.is_finite())?;
    if n == 0 || natural <= room + 0.5 {
        return None;
    }
    let floor = n as f32 * SEG_CELL_MIN + 6.0;
    let w = room.max(floor);
    (w < natural).then_some(w)
}

/// The cell widths of a segmented control that must fill exactly `avail` (its width less the
/// track's inset), for labels `texts` wide and the natural padding `padx`. Always sums to `avail`
/// (0 when that is negative):
/// - every label fits an equal share with its padding: equal shares;
/// - else, they fit with at least `SEG_MIN_PAD`: each gets its label plus an equal part of the
///   room left, so the padding shrinks evenly and no label is cut;
/// - else, the short labels keep their label plus `SEG_MIN_PAD` and the long ones split what is
///   left equally (and are cut with "…" by the caller).
fn fill_widths(texts: &[f32], avail: f32, padx: f32) -> Vec<f32> {
    let n = texts.len();
    if n == 0 {
        return vec![];
    }
    let avail = avail.max(0.0);
    let share = avail / n as f32;
    if texts.iter().all(|t| t + padx <= share) {
        return vec![share; n];
    }
    let need: Vec<f32> = texts.iter().map(|t| t + SEG_MIN_PAD).collect();
    let sum: f32 = need.iter().sum();
    if sum <= avail {
        let extra = (avail - sum) / n as f32;
        return need.iter().map(|w| w + extra).collect();
    }
    // Water-filling: the largest cap with the cells min(need, cap) still inside `avail`.
    let mut sorted = need.clone();
    sorted.sort_by(f32::total_cmp);
    let mut left = avail;
    let mut cap = share;
    for (k, w) in sorted.iter().enumerate() {
        let c = left / (n - k) as f32;
        if *w >= c {
            cap = c;
            break;
        }
        left -= w;
    }
    need.iter().map(|w| w.min(cap)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One unit per char, like a monospace font.
    fn mono(t: &str) -> f32 {
        t.chars().count() as f32
    }

    #[test]
    fn mix_blends_opaque_colours() {
        let (a, b) = (Color32::from_rgb(10, 20, 30), Color32::from_rgb(210, 120, 30));
        assert_eq!(mix(a, b, 0.0), a);
        assert_eq!(mix(a, b, 1.0), b);
        assert_eq!(mix(a, b, 0.5), Color32::from_rgb(110, 70, 30));
        assert_eq!(mix(a, b, 0.25), Color32::from_rgb(60, 45, 30));
        // 127.5 rounds up.
        assert_eq!(mix(Color32::BLACK, Color32::WHITE, 0.5), Color32::from_gray(128));
        // t outside 0..1 is clamped.
        assert_eq!(mix(a, b, -1.0), a);
        assert_eq!(mix(a, b, 3.0), b);
    }

    #[test]
    fn mix_keeps_translucent_colours() {
        let half_red = Color32::from_rgba_unmultiplied(255, 0, 0, 128);
        assert_eq!(mix(Color32::TRANSPARENT, half_red, 1.0), half_red);
        assert_eq!(mix(half_red, Color32::TRANSPARENT, 0.0), half_red);
        // Halfway to transparent: a quarter-opaque red, still pure red (premultiplied r == a).
        assert_eq!(mix(Color32::TRANSPARENT, half_red, 0.5), Color32::from_rgba_premultiplied(64, 0, 0, 64));
        let soft = Color32::from_white_alpha(40);
        assert_eq!(mix(soft, soft, 0.3), soft);
    }

    #[test]
    fn fx_fill_fades_in_on_hover_and_deepens_when_pressed() {
        for p in crate::theme::PRESETS {
            assert_eq!(fx_fill(p, 0.0, 0.0), Color32::TRANSPARENT);
            assert_eq!(fx_fill(p, 1.0, 0.0), p.bg3);
            assert_eq!(fx_fill(p, 1.0, 1.0), bg4(p));
            // A press without hover (touch) still shows the pressed fill.
            assert_eq!(fx_fill(p, 0.0, 1.0), bg4(p));
            assert!(fx_fill(p, 0.5, 0.0).a() < 255);
        }
    }

    #[test]
    fn accent_bg_is_a_faint_accent() {
        for p in crate::theme::PRESETS {
            let c = accent_bg(p);
            let want = if p.dark { 0.22 } else { 0.13 };
            assert!((c.a() as f32 / 255.0 - want).abs() < 0.005, "{}: alpha {}", p.id, c.a());
        }
    }

    #[test]
    fn tree_bands_stay_in_their_list() {
        let r = egui::Rangef::new;
        // A panel with 8 px padding (and a row indented in it): edge to edge.
        assert_eq!(tree_band(r(64.0, 334.0), r(72.0, 326.0)), r(64.0, 334.0));
        assert_eq!(tree_band(r(64.0, 334.0), r(108.0, 326.0)), r(64.0, 334.0));
        // A list in the left part of a wide pane: only its own row.
        assert_eq!(tree_band(r(300.0, 1920.0), r(300.0, 496.0)), r(300.0, 496.0));
        assert_eq!(tree_band(r(300.0, 1920.0), r(1500.0, 1910.0)), r(1500.0, 1920.0));
    }

    #[test]
    fn painted_buttons_and_pills_read_on_every_theme() {
        use crate::theme::contrast;
        assert!(contrast(Color32::WHITE, danger_fill()) >= 4.5);
        for p in all_palettes() {
            let (pill, fg) = seg_pill(&p);
            assert!(contrast(fg, pill) >= 4.5, "{}: selected segment {:.2}", p.id, contrast(fg, pill));
            // The other labels, on the track.
            assert!(contrast(p.fg2, p.bg3) >= 4.5, "{}: segment label {:.2}", p.id, contrast(p.fg2, p.bg3));
            for on in [p.bg2, p.bg3] {
                let c = faded(p.fg2, on);
                assert!(contrast(c, on) >= DISABLED_CONTRAST, "{}: disabled label", p.id);
                assert!(contrast(c, on) < contrast(p.fg, on), "{}: disabled looks enabled", p.id);
            }
        }
    }

    /// The header ends where the next widget starts, with the default spacing and with none; a
    /// badge keeps its height in a tall row.
    #[test]
    fn header_leaves_no_gap_and_badges_keep_their_height() {
        let p = crate::theme::PRESETS[0];
        let ctx = egui::Context::default();
        crate::theme::install_fonts(&ctx);
        let mut seen = Vec::new();
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
            for gap in [5.0, 0.0] {
                ui.scope(|ui| {
                    ui.spacing_mut().item_spacing.y = gap;
                    let top = ui.cursor().top();
                    app_header(ui, &p, "zap", "Test", p.accent, |_| {});
                    seen.push((ui.cursor().top() - top, ui.spacing().item_spacing.y - gap));
                });
            }
            ui.horizontal(|ui| {
                ui.set_min_height(40.0);
                seen.push((badge(ui, &p, "0").rect.height(), 0.0));
            });
        });
        out.textures_delta.clear();
        assert!(seen.len() >= 3);
        for (i, (a, b)) in seen.iter().enumerate() {
            let want = if i % 3 == 2 { BADGE_H } else { HEADER_H };
            assert!((a - want).abs() < 0.01 && b.abs() < 0.01, "{i}: {a} {b}");
        }
    }

    #[test]
    fn tab_key_leaves_out_counts() {
        assert_eq!(tab_key(&["Headers (3)", "Body", "Tests (2/5)"]), "Headers|Body|Tests");
        assert_eq!(tab_key(&["Headers (3)", "Body"]), tab_key(&["Headers (12)", "Body"]));
        assert_ne!(tab_key(&["Headers", "Body"]), tab_key(&["Body", "Headers"]));
        assert_eq!(tab_key(&[]), "");
    }

    fn sum(w: &[f32]) -> f32 {
        w.iter().sum()
    }

    fn close(a: f32, b: f32) -> bool {
        (a - b).abs() < 1e-3
    }

    #[test]
    fn fill_widths_share_equally_when_every_label_fits() {
        assert_eq!(fill_widths(&[40.0, 60.0, 50.0], 300.0, 22.0), vec![100.0; 3]);
        // Exactly the share with its padding still counts as fitting.
        assert_eq!(fill_widths(&[78.0, 10.0], 200.0, 22.0), vec![100.0; 2]);
        assert!(fill_widths(&[], 300.0, 22.0).is_empty());
    }

    #[test]
    fn fill_widths_shrink_the_padding_before_cutting_labels() {
        // "Environments" needs 100 + 22 > a third of 300: every cell keeps its label and an even
        // part of the room left, so none is cut and the total stays 300.
        let w = fill_widths(&[70.0, 100.0, 50.0], 300.0, 22.0);
        assert!(close(sum(&w), 300.0), "{w:?}");
        let extra = (300.0 - (70.0 + 100.0 + 50.0)) / 3.0;
        for (w, t) in w.iter().zip([70.0, 100.0, 50.0]) {
            assert!(close(*w, t + extra));
            assert!(*w - t >= SEG_MIN_PAD);
        }
        // Just enough room for the smallest padding.
        let w = fill_widths(&[70.0, 100.0, 50.0], 250.0, 22.0);
        assert!(close(sum(&w), 250.0));
        assert!(w.iter().zip([70.0, 100.0, 50.0]).all(|(w, t)| close(*w, t + SEG_MIN_PAD)));
    }

    #[test]
    fn fill_widths_cut_only_the_long_labels_when_room_runs_out() {
        // 200 for labels 30, 40 and 200: the short two keep label + padding, the long one gets the rest.
        let w = fill_widths(&[30.0, 40.0, 200.0], 200.0, 22.0);
        assert!(close(sum(&w), 200.0), "{w:?}");
        assert!(close(w[0], 40.0) && close(w[1], 50.0) && close(w[2], 110.0), "{w:?}");
        // Two long labels split what is left equally.
        let w = fill_widths(&[30.0, 200.0, 300.0], 200.0, 22.0);
        assert!(close(sum(&w), 200.0), "{w:?}");
        assert!(close(w[0], 40.0) && close(w[1], 80.0) && close(w[2], 80.0), "{w:?}");
        // All too long: equal shares.
        let w = fill_widths(&[300.0, 200.0, 250.0], 150.0, 22.0);
        assert_eq!(w, vec![50.0; 3]);
    }

    #[test]
    fn fill_widths_always_keep_the_requested_total() {
        let cases: [&[f32]; 5] = [&[10.0], &[90.0, 12.0], &[50.0, 50.0, 50.0, 50.0], &[5.0, 500.0, 7.0], &[120.0, 80.0, 64.0, 33.0, 210.0]];
        for texts in cases {
            for avail in [0.0, 1.0, 37.5, 120.0, 240.0, 333.0, 1000.0] {
                let w = fill_widths(texts, avail, 22.0);
                assert_eq!(w.len(), texts.len());
                assert!(close(sum(&w), avail), "{texts:?} in {avail}: {w:?}");
                assert!(w.iter().all(|w| *w >= 0.0));
            }
        }
        // A negative width (a panel narrower than the inset) gives empty cells, not negative ones.
        assert_eq!(fill_widths(&[10.0, 20.0], -6.0, 22.0), vec![0.0; 2]);
    }

    #[test]
    fn disabled_labels_read_but_look_disabled() {
        for base in crate::theme::PRESETS {
            for p in [*base, crate::theme::high_contrast(*base)] {
                let c = disabled_fg(&p);
                let on = crate::theme::contrast(c, p.panel);
                let enabled = crate::theme::contrast(p.fg2, p.panel);
                assert!(on >= DISABLED_CONTRAST, "{}: disabled {on:.2}:1", p.id);
                assert!(on <= enabled * 0.75, "{}: disabled {on:.2}:1 vs enabled {enabled:.2}:1", p.id);
                assert_eq!(c.a(), 255, "{}: opaque", p.id);
            }
        }
    }

    /// Every palette the app shows: presets, their high-contrast forms and Strata's / Relay's.
    fn all_palettes() -> Vec<Palette> {
        crate::theme::PRESETS.iter().flat_map(|p| [*p, crate::theme::high_contrast(*p), crate::theme::strata(p), crate::theme::relay(p)]).collect()
    }

    #[test]
    fn toast_colours_read_on_the_toast() {
        for p in all_palettes() {
            for k in [Kind::Info, Kind::Ok, Kind::Error] {
                let c = kind_color(&p, k);
                assert!(crate::theme::contrast(c, p.bg3) >= 3.0, "{} {k:?}", p.id);
            }
            // The three kinds stay told apart.
            assert_ne!(kind_color(&p, Kind::Ok), kind_color(&p, Kind::Error), "{}", p.id);
        }
        assert_ne!(kind_icon(Kind::Info), kind_icon(Kind::Ok));
        assert_ne!(kind_icon(Kind::Ok), kind_icon(Kind::Error));
    }

    fn toast(text: &str, born: f64) -> Toast {
        Toast { kind: Kind::Info, text: text.into(), born }
    }

    #[test]
    fn toast_stack_keeps_the_newest_and_no_duplicates() {
        let mut l = Vec::new();
        for i in 0..8 {
            push_toast(&mut l, toast(&format!("t{i}"), i as f64));
        }
        assert_eq!(l.len(), TOAST_MAX);
        assert_eq!(l.iter().map(|t| t.text.as_str()).collect::<Vec<_>>(), ["t3", "t4", "t5", "t6", "t7"]);
        // The same text again moves to the top with a fresh timer, still one toast.
        push_toast(&mut l, toast("t4", 20.0));
        assert_eq!(l.len(), TOAST_MAX);
        assert_eq!(l.last().map(|t| (t.text.as_str(), t.born)), Some(("t4", 20.0)));
        assert_eq!(l.iter().filter(|t| t.text == "t4").count(), 1);
    }

    #[test]
    fn toasts_raised_during_a_frame_are_kept() {
        let (a, b) = (toast("a", 10.0), toast("b", 11.0));
        let drawn = [("a".to_string(), 10.0), ("b".to_string(), 11.0)];
        // "a" was clicked away while a worker raised "c".
        let kept = keep_new_toasts(vec![b.clone()], vec![a, b, toast("c", 11.5)], &drawn, 11.5);
        assert_eq!(kept.iter().map(|t| t.text.as_str()).collect::<Vec<_>>(), ["b", "c"]);
        // One that ran out before the frame does not come back.
        assert!(keep_new_toasts(vec![], vec![toast("old", -1000.0)], &[], 11.5).is_empty());
    }

    #[test]
    fn toasts_raised_outside_a_frame_are_seen() {
        // The frame's time (0 here, no frame has run) is not what a toast is born at.
        let ctx = egui::Context::default();
        let before = clock();
        super::toast(&ctx, Kind::Error, "after a dialog");
        let list = ctx.data(|d| d.get_temp::<Vec<Toast>>(toasts_id())).unwrap();
        assert!(list[0].born >= before && list[0].born <= clock());
        assert!(toast_area(&ctx).is_some());
    }

    #[test]
    fn popups_name_the_place_they_opened_at() {
        let at = |x: f32| Some(egui::Rect::from_min_size(egui::pos2(x, 0.0), egui::vec2(700.0, 500.0)));
        // Opened for the first time: no place, also while it is moved.
        let s = popup_start(None, 10, None);
        assert_eq!(s, PopupStart { pass: 10, rect: None });
        assert_eq!(popup_start(Some(s), 11, at(5.0)).rect, None);
        // Opened again later: where it was last seen, and fixed there while it moves on.
        let s = popup_start(Some(s), 40, at(5.0));
        assert_eq!(s.rect, at(5.0));
        let s = popup_start(Some(s), 41, at(90.0));
        assert_eq!(s, PopupStart { pass: 41, rect: at(5.0) });
        // Twice in one pass changes nothing.
        assert_eq!(popup_start(Some(s), 41, at(95.0)), s);
    }

    #[test]
    fn elided_text_is_one_line() {
        assert!(matches!(one_line("một dòng"), std::borrow::Cow::Borrowed("một dòng")));
        assert_eq!(one_line("a\r\nb\nc\td"), "a b c d");
        let long = "ế".repeat(ELIDE_CHARS + 1);
        let cut = one_line(&long);
        assert_eq!(cut.chars().count(), ELIDE_CHARS + 1);
        assert!(cut.ends_with('…'));
    }

    #[test]
    fn long_toasts_stay_longer_and_are_cut() {
        assert_eq!(toast_text("  hai dòng\n"), "hai dòng");
        // Cut by characters, never inside one.
        assert_eq!(toast_text(&"ệ".repeat(TOAST_CHARS + 5)).chars().count(), TOAST_CHARS);
        assert_eq!(toast("short", 0.0).life(), toast_life(Kind::Info));
        assert_eq!(toast(&"x".repeat(80), 0.0).life(), 4.0);
        assert_eq!(toast(&"x".repeat(120), 0.0).life(), 6.0);
        assert_eq!(toast(&"x".repeat(100_000), 0.0).life(), 16.0);
        // The text left once the icon, its gap, the padding and the border are taken off.
        assert_eq!(toast_text_w(TOAST_MAX_W), 368.0);
        assert_eq!(toast_text_w(20.0), 40.0);
    }

    #[test]
    fn focus_rings_show_on_every_surface() {
        for p in all_palettes() {
            for on in [p.bg, p.bg2, p.bg3, p.panel, p.sel] {
                assert!(crate::theme::contrast(ring_color(&p), on) >= 3.0, "{}", p.id);
            }
        }
    }

    #[test]
    fn hovered_toasts_hold_their_age() {
        let life = 4.0;
        // Age 2 s stays 2 s over a 16 ms frame.
        let born = hold_born(8.0, 10.016, 0.016, life);
        assert!((10.016 - born - 2.0).abs() < 1e-9);
        // Never born in the future.
        assert_eq!(hold_born(9.99, 10.0, 0.5, life), 10.0);
        // At least a second left once the pointer leaves.
        assert_eq!(hold_born(5.0, 10.0, 0.016, life), 7.0);
        assert!(10.0 - hold_born(5.0, 10.0, 0.016, life) < life);
    }

    #[test]
    fn hovered_toasts_stop_holding_when_nobody_reads_them() {
        assert!(holds_toast(true, true, 0.5));
        assert!(!holds_toast(false, true, 0.5));
        // Pointer resting for a while, or the window in the background: the toast runs out.
        assert!(!holds_toast(true, true, TOAST_HOLD_STILL + 0.1));
        assert!(!holds_toast(true, false, 0.5));
    }

    #[test]
    fn solid_buttons_darken_so_white_text_keeps_contrast() {
        for p in all_palettes() {
            for base in [crate::theme::accent_fill(&p), RED] {
                let rest = crate::theme::contrast(Color32::WHITE, solid_fill(base, 0.0, 0.0));
                let hover = crate::theme::contrast(Color32::WHITE, solid_fill(base, 1.0, 0.0));
                let press = crate::theme::contrast(Color32::WHITE, solid_fill(base, 1.0, 1.0));
                assert_eq!(solid_fill(base, 0.0, 0.0), base);
                assert!(rest < hover && hover < press, "{}: {rest:.2} {hover:.2} {press:.2}", p.id);
                assert!(rest >= 3.0, "{}: white on {:?} is {rest:.2}", p.id, base);
            }
        }
    }

    #[test]
    fn selected_tree_rows_keep_icons_and_hints_readable() {
        for p in all_palettes() {
            for strong in [false, true] {
                let (icon, extra) = row_colors(&p, strong, true);
                assert!(crate::theme::contrast(icon, p.sel) >= 3.0, "{} icon", p.id);
                assert!(crate::theme::contrast(extra, p.sel) >= 3.0, "{} extra", p.id);
                // Unselected rows keep the plain colours.
                assert_eq!(row_colors(&p, strong, false), (if strong { p.accent } else { p.fg3 }, p.fg3));
            }
        }
    }

    #[test]
    fn loading_animations_tick_slowly_and_rest_when_hidden() {
        use std::time::Duration;
        // Focused: 10 frames a second at most, never egui's every frame.
        assert_eq!(anim_wait(true, false), Some(ANIM_TICK));
        assert!(ANIM_TICK >= Duration::from_millis(90));
        // In the background: a slow look only, so a polling page still finishes loading.
        assert_eq!(anim_wait(false, false), Some(ANIM_IDLE));
        assert!(ANIM_IDLE >= Duration::from_secs(1));
        // Minimised: nothing at all.
        assert_eq!(anim_wait(true, true), None);
        assert_eq!(anim_wait(false, true), None);
    }

    #[test]
    fn shimmer_and_spinner_stay_in_range() {
        for row in 0..12 {
            for k in 0..200 {
                let ph = shimmer_phase(k as f32 * 0.037, row);
                assert!((0.0..=1.0).contains(&ph), "{ph}");
            }
        }
        for head in 0..SPIN_DOTS {
            assert_eq!(spin_alpha(head, head), 1.0);
            for i in 0..SPIN_DOTS {
                let a = spin_alpha(i, head);
                assert!((0.18..=1.0).contains(&a));
                // The dot just behind the head is brighter than the one two behind.
                if i == (head + SPIN_DOTS - 1) % SPIN_DOTS {
                    assert!(a > spin_alpha((head + SPIN_DOTS - 2) % SPIN_DOTS, head));
                }
            }
        }
    }

    #[test]
    fn toasts_fade_in_and_out() {
        let life = 4.0;
        assert_eq!(toast_opacity(0.0, life), 0.0);
        assert!(toast_opacity(0.09, life) > 0.4 && toast_opacity(0.09, life) < 0.6);
        assert_eq!(toast_opacity(1.0, life), 1.0);
        assert!(toast_opacity(life - 0.15, life) < 0.6);
        assert_eq!(toast_opacity(life, life), 0.0);
        assert_eq!(toast_opacity(life + 3.0, life), 0.0);
    }

    #[test]
    fn toasts_repaint_only_while_they_change() {
        let frame = std::time::Duration::from_secs_f64(1.0 / 60.0);
        assert_eq!(toast_wait(&[]), None);
        // Fading in or out: every frame.
        assert_eq!(toast_wait(&[(0.05, 4.0)]), Some(frame));
        assert_eq!(toast_wait(&[(3.9, 4.0)]), Some(frame));
        // Standing still: one wake-up when the fade-out starts.
        let w = toast_wait(&[(1.0, 4.0)]).unwrap().as_secs_f64();
        assert!((w - (4.0 - TOAST_FADE_OUT - 1.0)).abs() < 1e-9);
        // The soonest of several.
        let w = toast_wait(&[(1.0, 8.0), (2.0, 4.0)]).unwrap().as_secs_f64();
        assert!((w - (4.0 - TOAST_FADE_OUT - 2.0)).abs() < 1e-9);
    }

    #[test]
    fn errors_stay_longer_than_other_toasts() {
        assert!(toast_life(Kind::Error) > toast_life(Kind::Info));
        assert_eq!(toast_life(Kind::Info), toast_life(Kind::Ok));
    }

    #[test]
    fn toast_estimate_sits_in_the_bottom_right_corner() {
        let screen = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(1200.0, 800.0));
        assert_eq!(toast_estimate(screen, 0), None);
        let one = toast_estimate(screen, 1).unwrap();
        assert_eq!(one.right_bottom(), egui::pos2(1200.0 - TOAST_MARGIN.x, 800.0 - TOAST_MARGIN.y));
        assert_eq!(one.width(), TOAST_MAX_W);
        assert_eq!(one.height(), TOAST_ROW_H);
        let three = toast_estimate(screen, 3).unwrap();
        assert!(three.contains_rect(one) && close(three.height(), TOAST_ROW_H * 3.0));
        // Never outside a small window.
        let small = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(300.0, 120.0));
        let r = toast_estimate(small, 5).unwrap();
        assert!(small.contains_rect(r), "{r:?}");
    }

    #[test]
    fn elide_keeps_text_that_fits() {
        assert_eq!(elide_with("abc", 3.0, mono), "abc");
        assert_eq!(elide_with("abc", 99.0, mono), "abc");
        assert_eq!(elide_with("", 5.0, mono), "");
    }

    #[test]
    fn elide_cuts_to_the_longest_prefix_that_fits() {
        assert_eq!(elide_with("abcdef", 5.0, mono), "abcd…");
        assert_eq!(elide_with("abcdef", 5.9, mono), "abcd…");
        assert_eq!(elide_with("abcdef", 4.0, mono), "abc…");
        assert_eq!(elide_with("abcdef", 2.0, mono), "a…");
        // Cuts between chars, not inside a multi-byte Vietnamese letter.
        assert_eq!(elide_with("Tiếng Việt", 6.0, mono), "Tiếng…");
        assert_eq!(elide_with("ệệệệ", 3.0, mono), "ệệ…");
        // Proportional widths: "W" is three units wide.
        let wide = |t: &str| t.chars().map(|c| if c == 'W' { 3.0 } else { 1.0 }).sum::<f32>();
        assert_eq!(elide_with("aWWb", 4.0, wide), "a…");
        assert_eq!(elide_with("aWWb", 7.5, wide), "aW…");
    }

    #[test]
    fn elide_gives_nothing_when_even_the_ellipsis_does_not_fit() {
        assert_eq!(elide_with("abc", 1.0, mono), "…");
        assert_eq!(elide_with("abc", 0.5, mono), "");
        assert_eq!(elide_with("abc", 0.0, mono), "");
        assert_eq!(elide_with("abc", -3.0, mono), "");
        assert_eq!(elide_with("abc", f32::NAN, mono), "");
    }

    #[test]
    fn elide_middle_keeps_both_ends() {
        assert_eq!(elide_middle_with("abc", 3.0, mono), "abc");
        assert_eq!(elide_middle_with("", 3.0, mono), "");
        // 5 units: 4 chars and "…", split 2 / 2.
        assert_eq!(elide_middle_with("abcdefgh", 5.0, mono), "ab…gh");
        // An odd count gives the end the extra char (the file name matters most).
        assert_eq!(elide_middle_with("abcdefgh", 4.0, mono), "a…gh");
        assert_eq!(elide_middle_with("abcdefgh", 2.0, mono), "…h");
        assert_eq!(elide_middle_with("abcdefgh", 1.0, mono), "…");
        assert_eq!(elide_middle_with("abcdefgh", 0.5, mono), "");
        assert_eq!(elide_middle_with("abcdefgh", f32::NAN, mono), "");
        // Cuts between chars of Vietnamese text, never inside a letter.
        assert_eq!(elide_middle_with("D:\\Tài liệu\\Báo cáo.txt", 9.0, mono), "D:\\T….txt");
        assert_eq!(elide_middle_with("ệệệệệệ", 5.0, mono), "ệệ…ệệ");
        // Long text: a binary search, not a measure per char.
        let text = "x".repeat(1000);
        let mut calls = 0;
        let out = elide_middle_with(&text, 101.0, |t| {
            calls += 1;
            mono(t)
        });
        assert_eq!(out.chars().count(), 101);
        assert!(calls <= 12, "{calls} measurements");
    }

    #[test]
    fn tree_rows_cut_the_name_and_keep_a_short_extra() {
        // Everything fits.
        assert_eq!(tree_row_room(200.0, 80.0, 20.0), (200.0 - 20.0 - TREE_EXTRA_GAP, true));
        // No extra: the name has the whole room.
        assert_eq!(tree_row_room(200.0, 500.0, 0.0), (200.0, false));
        // A long name is cut so the count still shows.
        assert_eq!(tree_row_room(100.0, 500.0, 20.0), (100.0 - 20.0 - TREE_EXTRA_GAP, true));
        // Too little room for both: the extra gives way.
        assert_eq!(tree_row_room(40.0, 500.0, 20.0), (40.0, false));
        // A short name fits beside the extra even in a small room.
        assert_eq!(tree_row_room(40.0, 10.0, 20.0), (40.0 - 20.0 - TREE_EXTRA_GAP, true));
        // A panel narrower than the indent gives no room, not a negative one.
        assert_eq!(tree_row_room(-10.0, 50.0, 0.0), (0.0, false));
        assert_eq!(tree_row_room(-10.0, 0.0, 20.0).0, 0.0);
    }

    #[test]
    fn centered_rows_sit_in_the_middle() {
        assert_eq!(centered_pad(300.0, Some(100.0)), 100.0);
        // Not measured yet: drawn from the left once, then centred.
        assert_eq!(centered_pad(300.0, None), 0.0);
        // Wider than the room: from the left edge, never a negative space.
        assert_eq!(centered_pad(100.0, Some(300.0)), 0.0);
        assert_eq!(centered_pad(f32::INFINITY, Some(10.0)), 0.0);
        assert_eq!(centered_pad(300.0, Some(f32::NAN)), 0.0);
    }

    #[test]
    fn cards_fit_the_room_left() {
        // Fill: the room less padding and border on both sides.
        assert_eq!(card_inner_width(500.0, None, 12.0), 474.0);
        // A fixed width, and never more than is left.
        assert_eq!(card_inner_width(500.0, Some(200.0), 12.0), 174.0);
        assert_eq!(card_inner_width(150.0, Some(200.0), 12.0), 124.0);
        // Narrower than its padding: no room, not a negative one.
        assert_eq!(card_inner_width(10.0, None, 12.0), 0.0);
        // Unbounded room: the wanted width, else a sensible card width.
        assert_eq!(card_inner_width(f32::INFINITY, Some(300.0), 12.0), 274.0);
        assert_eq!(card_inner_width(f32::INFINITY, None, 12.0), CARD_FALLBACK_W - 26.0);
        assert_eq!(card_inner_width(f32::NAN, None, 12.0), CARD_FALLBACK_W - 26.0);
    }

    #[test]
    fn segmented_controls_shrink_only_when_they_do_not_fit() {
        assert_eq!(seg_shrink(300.0, Some(400.0), 3), None);
        // Within half a pixel counts as fitting (rounding of the room).
        assert_eq!(seg_shrink(300.0, Some(299.6), 3), None);
        assert_eq!(seg_shrink(300.0, Some(200.0), 3), Some(200.0));
        // Almost no room: each cell keeps its minimum.
        assert_eq!(seg_shrink(300.0, Some(50.0), 3), Some(3.0 * SEG_CELL_MIN + 6.0));
        // Already under that minimum: left as it is.
        assert_eq!(seg_shrink(90.0, Some(50.0), 3), None);
        // Unknown or unbounded room, or no items.
        assert_eq!(seg_shrink(300.0, None, 3), None);
        assert_eq!(seg_shrink(300.0, Some(f32::INFINITY), 3), None);
        assert_eq!(seg_shrink(300.0, Some(10.0), 0), None);
    }

    #[test]
    fn toasts_fit_narrow_windows() {
        assert_eq!(toast_width(1200.0), TOAST_MAX_W);
        assert_eq!(toast_width(300.0), 300.0 - TOAST_MARGIN.x * 2.0);
        assert_eq!(toast_width(50.0), 120.0);
        let small = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(300.0, 400.0));
        let r = toast_estimate(small, 1).unwrap();
        assert!(r.left() >= TOAST_MARGIN.x - 0.01, "{r:?}");
    }

    #[test]
    fn elide_measures_a_few_times_only() {
        let text = "x".repeat(1000);
        let mut calls = 0;
        let out = elide_with(&text, 100.0, |t| {
            calls += 1;
            mono(t)
        });
        assert_eq!(out.chars().count(), 100);
        // One for the whole text, then a binary search over 1000 cut points.
        assert!(calls <= 12, "{calls} measurements");
    }
}

/// The OS window id [`popup_window`] uses for `key`: for bringing that window to the front
/// (`ctx.send_viewport_cmd_to(id, ViewportCommand::Focus)`) from elsewhere.
pub fn popup_viewport_id(key: &(impl std::hash::Hash + std::fmt::Debug)) -> egui::ViewportId {
    egui::ViewportId(egui::Id::NULL.with(("devsuite-popup", key)))
}

/// What happened to a window from [`popup_window`] this frame.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PopupEvent {
    /// Still open.
    Open,
    /// The user clicked "back to the main window" (or pressed Ctrl+Alt+P in it).
    Back,
    /// The user closed the window (its close button or Alt+F4).
    Closed,
}

/// Where a window from [`popup_window`] was opened, and the pass it was last shown in.
#[derive(Clone, Copy, PartialEq, Debug)]
struct PopupStart {
    pass: u64,
    rect: Option<egui::Rect>,
}

/// The place the window's builder names in pass `pass`: fixed while the window stays open, `last`
/// (where it was last seen) when it opens again.
fn popup_start(prev: Option<PopupStart>, pass: u64, last: Option<egui::Rect>) -> PopupStart {
    match prev {
        Some(s) if pass.saturating_sub(s.pass) <= 1 => PopupStart { pass, rect: s.rect },
        _ => PopupStart { pass, rect: last },
    }
}

/// A separate OS window for one piece of a tool (a Toolbox page, a query tab, a terminal tab…),
/// with the same look as the whole-tool popouts: a 30 px bar with an icon, the title, a "keep on
/// top" pin and a "back to the main window" button, then `add` fills the rest.
///
/// Call it every frame while the piece is popped out, from the tool's `popups` (which `main.rs`
/// calls every frame even when the tool is hidden), never from inside the tool's normal `ui`.
/// `key` must be unique and stable for that piece (e.g. `("db-tab", tab_id)`). The window's size,
/// position and pin are remembered for the session under `key`. Screenshot runs open nothing.
pub fn popup_window(ctx: &egui::Context, p: &Palette, key: impl std::hash::Hash + std::fmt::Debug, icon: &str, title: &str, mut add: impl FnMut(&mut egui::Ui)) -> PopupEvent {
    if std::env::var_os("DEVSUITE_NATIVE_SHOT").is_some() {
        return PopupEvent::Open;
    }
    let id = popup_viewport_id(&key);
    let mem = egui::Id::NULL.with(("devsuite-popup-rect", id));
    let pin_id = egui::Id::NULL.with(("devsuite-popup-pin", id));
    let top = ctx.data(|d| d.get_temp::<bool>(pin_id)).unwrap_or(false);
    let mut b = egui::ViewportBuilder::default()
        .with_title(format!("{title} · DevSuite"))
        .with_inner_size([760.0, 560.0])
        .with_min_inner_size([360.0, 240.0])
        .with_window_level(if top { egui::WindowLevel::AlwaysOnTop } else { egui::WindowLevel::Normal });
    // Only the place it opened at: egui moves the window whenever the builder's place changes, so
    // naming the live one sent it back a frame during every drag, and undid a maximise.
    let start_id = egui::Id::NULL.with(("devsuite-popup-start", id));
    let pass = ctx.cumulative_pass_nr_for(egui::ViewportId::ROOT);
    let start = ctx.data_mut(|d| {
        let s = popup_start(d.get_temp(start_id), pass, d.get_temp(mem));
        d.insert_temp(start_id, s);
        s
    });
    if let Some(r) = start.rect {
        b = b.with_position(r.min).with_inner_size(r.size());
    }
    let title = title.to_string();
    let p = *p;
    ctx.show_viewport_immediate(id, b, |ui, _class| {
        let (closed, outer, inner, unusual) = ui.ctx().input(|i| {
            let v = i.viewport();
            // Not the size of a minimised or maximised window: it opens again at its normal one.
            (v.close_requested(), v.outer_rect, v.inner_rect, v.minimized.unwrap_or(false) || v.maximized.unwrap_or(false) || v.fullscreen.unwrap_or(false))
        });
        if let (Some(o), Some(n), false) = (outer, inner, unusual) {
            if n.width() > 100.0 && n.height() > 100.0 {
                ctx.data_mut(|d| d.insert_temp(mem, egui::Rect::from_min_size(o.min, n.size())));
            }
        }
        let area = ui.max_rect();
        ui.painter().rect_filled(area, 0.0, p.bg);
        let head = egui::Rect::from_min_size(area.min, egui::vec2(area.width(), 30.0));
        ui.painter().rect_filled(head, 0.0, p.panel);
        ui.painter().hline(head.x_range(), head.bottom() - 0.5, Stroke::new(1.0, p.border));
        let mut ev = if closed { PopupEvent::Closed } else { PopupEvent::Open };
        let mut hu = ui.new_child(egui::UiBuilder::new().max_rect(head.shrink2(egui::vec2(10.0, 0.0))).id_salt(("popup-head", id)).layout(egui::Layout::left_to_right(egui::Align::Center)));
        icons::show(&mut hu, icon, 15.0, p.accent);
        let room = (hu.available_width() - 70.0).max(40.0);
        // Measured in the semibold it is drawn in (wider than the regular face), tooltip only when cut.
        let tfont = egui::FontId::new(12.5, crate::theme::semibold());
        let shown = elide_with(&title, room, |t| hu.fonts_mut(|f| f.layout_no_wrap(t.to_string(), tfont.clone(), p.fg).size().x));
        let cut = shown != title;
        let r = hu.label(RichText::new(shown).font(tfont).color(p.fg));
        if cut {
            r.on_hover_text(title.as_str());
        }
        hu.with_layout(egui::Layout::right_to_left(egui::Align::Center), |hu| {
            hu.spacing_mut().item_spacing.x = 2.0;
            if icon_btn(hu, &p, "external", &crate::i18n::t("Đưa về cửa sổ chính (Ctrl+Alt+P)")).clicked() {
                ev = PopupEvent::Back;
            }
            let pin_tip = if top { crate::i18n::t("Thôi giữ trên cùng") } else { crate::i18n::t("Luôn ở trên cùng") };
            let pin = icon_btn(hu, &p, "pin", &pin_tip);
            if top {
                hu.painter().circle_filled(pin.rect.right_top() + egui::vec2(-5.0, 5.0), 2.5, p.accent);
            }
            if pin.clicked() {
                ctx.data_mut(|d| d.insert_temp(pin_id, !top));
                ctx.send_viewport_cmd_to(id, egui::ViewportCommand::WindowLevel(if top { egui::WindowLevel::Normal } else { egui::WindowLevel::AlwaysOnTop }));
            }
        });
        if ui.ctx().input_mut(|i| i.consume_key(egui::Modifiers::CTRL | egui::Modifiers::ALT, egui::Key::P)) {
            ev = PopupEvent::Back;
        }
        let body = egui::Rect::from_min_max(egui::pos2(area.min.x, head.bottom()), area.max);
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(body).id_salt(("popup-body", id)).layout(egui::Layout::top_down(egui::Align::Min)));
        child.set_clip_rect(body);
        add(&mut child);
        ev
    })
}
