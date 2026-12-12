//! Shared widgets, styled after the WebView app's CSS (`web/public/css/app.css`): toolbar buttons
//! with an icon over a label, icon buttons, section titles, primary/danger buttons, toasts and the
//! app-wide status bar text that each tool fills in.

use crate::icons;
use crate::theme::Palette;
use eframe::egui::{self, Color32, CornerRadius, RichText, Sense, Stroke, Vec2};

pub const GREEN: Color32 = Color32::from_rgb(0x5f, 0xb7, 0x60);
pub const RED: Color32 = Color32::from_rgb(0xe5, 0x53, 0x4b);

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
    elide_with(text, width, |t| ui.fonts_mut(|f| f.layout_no_wrap(t.to_string(), font.clone(), Color32::WHITE).size().x))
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

pub fn mix(a: Color32, b: Color32, t: f32) -> Color32 {
    crate::theme::mix(a, b, t)
}

/// A fill that fades in with hover and deepens a little while pressed.
fn fx_fill(p: &Palette, h: f32, d: f32) -> Color32 {
    mix(p.bg3, bg4(p), d).gamma_multiply(h.max(d))
}

/// A 2 px accent ring while the widget has the keyboard focus (Tab, arrow keys): these widgets
/// paint themselves, so egui's own focus look never shows on them. A click focuses too but shows
/// no ring, like CSS :focus-visible.
fn focus_ring(ui: &egui::Ui, p: &Palette, resp: &egui::Response, rect: egui::Rect, radius: f32) {
    if resp.focused_via().is_some_and(|d| d != egui::FocusDirection::None) {
        ui.painter().rect_stroke(rect, radius, Stroke::new(2.0, p.accent), egui::StrokeKind::Inside);
    }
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
    let mut fg = mix(p.fg2, p.fg, h);
    if !enabled {
        fg = fg.gamma_multiply(0.4);
    }
    // The icon lifts 1 px on hover and sinks back while pressed.
    let lift = h - d * 1.5;
    icons::paint(ui, egui::Rect::from_center_size(rect.center_top() + egui::vec2(0.0, 14.0 - lift), Vec2::splat(18.0)), icon, 18.0, fg);
    ui.painter().text(rect.center_top() + egui::vec2(0.0, 32.0), egui::Align2::CENTER_CENTER, label, font, fg);
    focus_ring(ui, p, &resp, rect, 7.0);
    resp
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
    let fg = if on { p.accent } else { mix(p.fg2, p.fg, h) };
    icons::paint(ui, egui::Rect::from_center_size(rect.center(), Vec2::splat(16.0 - d * 1.5)), icon, 16.0, fg);
    focus_ring(ui, p, &resp, rect, 6.0);
    if tip.is_empty() { resp } else { resp.on_hover_text(tip) }
}

/// `--accent-bg`: the accent at 22 % (dark) or 13 % (light).
pub fn accent_bg(p: &Palette) -> Color32 {
    p.accent.gamma_multiply(if p.dark { 0.22 } else { 0.13 })
}


/// `.btn.primary`.
pub fn primary(text: impl Into<String>, p: &Palette) -> egui::Button<'static> {
    egui::Button::new(RichText::new(text.into()).color(Color32::WHITE)).fill(p.accent).stroke(Stroke::new(1.0, p.accent)).corner_radius(5)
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
        ui.painter().rect_filled(r, 14.0, p.bg2);
        icons::paint(ui, r, icon, 30.0, p.accent);
        ui.add_space(14.0);
        ui.label(title);
        ui.add_space(4.0);
        ui.label(RichText::new(help).color(p.fg2));
        ui.add_space(12.0);
        add(ui);
    });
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

fn toasts_id() -> egui::Id {
    egui::Id::NULL.with("kit-toasts")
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

/// Grey placeholder bars that shimmer while data loads, instead of a bare spinner.
pub fn skeleton(ui: &mut egui::Ui, p: &Palette, rows: usize) {
    let t = ui.input(|i| i.time) as f32;
    let w = ui.available_width();
    let base = if p.dark { p.bg3 } else { p.bg2 };
    let hi = mix(base, if p.dark { Color32::WHITE } else { Color32::BLACK }, 0.05);
    for i in 0..rows {
        // Varied widths, like lines of real content.
        let f = [0.92, 0.7, 0.84, 0.55, 0.78, 0.63][i % 6];
        let (r, _) = ui.allocate_exact_size(egui::vec2(w, 22.0), Sense::hover());
        let bar = egui::Rect::from_min_size(r.min + egui::vec2(0.0, 5.0), egui::vec2(w * f, 12.0));
        let phase = ((t * 0.9 - i as f32 * 0.08).rem_euclid(1.0) - 0.5).abs() * 2.0;
        ui.painter().rect_filled(bar, 4.0, mix(hi, base, phase));
    }
    ui.ctx().request_repaint_after(std::time::Duration::from_millis(40));
}

/// A centred loading card: skeleton lines and a line of text.
pub fn loading(ui: &mut egui::Ui, p: &Palette, text: &str) {
    ui.vertical_centered(|ui| {
        ui.add_space((ui.available_height() * 0.2).max(16.0));
        egui::Frame::new().fill(p.bg).stroke(Stroke::new(1.0, p.border)).corner_radius(10).inner_margin(18).show(ui, |ui| {
            ui.set_width(ui.available_width().min(420.0));
            ui.horizontal(|ui| {
                ui.add(egui::Spinner::new().size(14.0).color(p.accent));
                ui.label(RichText::new(text).color(p.fg2));
            });
            ui.add_space(8.0);
            skeleton(ui, p, 5);
        });
    });
}

/// Shows a toast in the bottom-right corner for a few seconds (errors stay longer).
pub fn toast(ctx: &egui::Context, kind: Kind, text: impl Into<String>) {
    let now = ctx.input(|i| i.time);
    let text = text.into();
    log(ctx, kind, text.clone());
    ctx.data_mut(|d| {
        let list = d.get_temp_mut_or_default::<Vec<Toast>>(toasts_id());
        list.retain(|t| t.text != text);
        list.push(Toast { kind, text, born: now });
        if list.len() > 5 {
            list.remove(0);
        }
    });
    ctx.request_repaint();
}

pub fn toasts_ui(ctx: &egui::Context, p: &Palette) {
    let now = ctx.input(|i| i.time);
    let mut list = ctx.data_mut(|d| d.get_temp::<Vec<Toast>>(toasts_id())).unwrap_or_default();
    list.retain(|t| now - t.born < if t.kind == Kind::Error { 8.0 } else { 4.0 });
    if list.is_empty() {
        ctx.data_mut(|d| d.remove::<Vec<Toast>>(toasts_id()));
        return;
    }
    let mut closed = None;
    let screen = ctx.content_rect();
    egui::Area::new(egui::Id::NULL.with("kit-toasts-area"))
        .order(egui::Order::Tooltip)
        .pivot(egui::Align2::RIGHT_BOTTOM)
        .fixed_pos(screen.right_bottom() - egui::vec2(16.0, 34.0))
        .show(ctx, |ui| {
            ui.set_max_width(420.0);
            for (i, t) in list.iter().enumerate() {
                let age = (now - t.born) as f32;
                let fade = (age / 0.18).min(1.0);
                let color = match t.kind {
                    Kind::Info => p.accent,
                    Kind::Ok => GREEN,
                    Kind::Error => RED,
                };
                let r = egui::Frame::new()
                    .fill(p.bg3)
                    .stroke(Stroke::new(1.0, p.border))
                    .corner_radius(6)
                    .shadow(egui::epaint::Shadow { offset: [0, 8], blur: 24, spread: 0, color: Color32::from_black_alpha(if p.dark { 90 } else { 30 }) })
                    .inner_margin(egui::Margin { left: 14, right: 12, top: 9, bottom: 9 })
                    .multiply_with_opacity(fade)
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            icons::show(ui, match t.kind { Kind::Info => "info", Kind::Ok => "ok", Kind::Error => "alert" }, 16.0, color);
                            ui.add(egui::Label::new(&t.text).wrap());
                        });
                    });
                let bar = egui::Rect::from_min_size(r.response.rect.min, egui::vec2(4.0, r.response.rect.height()));
                ui.painter().rect_filled(bar, CornerRadius { nw: 6, sw: 6, ne: 0, se: 0 }, color);
                if r.response.interact(Sense::click()).clicked() {
                    closed = Some(i);
                }
                ui.add_space(6.0);
            }
        });
    if let Some(i) = closed {
        list.remove(i);
    }
    ctx.data_mut(|d| d.insert_temp(toasts_id(), list));
    ctx.request_repaint_after(std::time::Duration::from_millis(250));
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
    ui.painter().text(egui::pos2(rect.left() + 20.0, rect.center().y), egui::Align2::LEFT_CENTER, t, egui::FontId::new(11.0, crate::theme::semibold()), p.fg2);
    let mut right = rect.right() - 6.0;
    if let Some(tip) = add_tip {
        let r = egui::Rect::from_center_size(egui::pos2(right - 10.0, rect.center().y), Vec2::splat(20.0));
        let b = ui.interact(r, key.with("add"), Sense::click());
        if b.hovered() {
            ui.painter().rect_filled(r, 4.0, bg4(p));
        }
        icons::paint(ui, r, "plus", 14.0, if b.hovered() { p.fg } else { p.fg3 });
        focus_ring(ui, p, &b, r, 4.0);
        add = b.on_hover_text(tip).clicked();
        right -= 24.0;
    }
    ui.painter().text(egui::pos2(right, rect.center().y), egui::Align2::RIGHT_CENTER, count.to_string(), egui::FontId::proportional(11.0), p.fg3);
    focus_ring(ui, p, &resp, rect, 5.0);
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
    let full = egui::Rect::from_x_y_ranges(ui.clip_rect().x_range(), rect.y_range());
    let (h, d) = anim(ui, &resp);
    if sel {
        ui.painter().rect_filled(full, 0.0, p.sel);
    } else if h > 0.0 {
        ui.painter().rect_filled(full, 0.0, fx_fill(p, h, d));
    }
    icons::paint(ui, egui::Rect::from_center_size(egui::pos2(rect.left() + 18.0, rect.center().y), Vec2::splat(14.0)), icon, 14.0, if strong { p.accent } else { p.fg3 });
    let font = if strong { egui::FontId::new(13.0, crate::theme::semibold()) } else { egui::FontId::proportional(13.0) };
    let g = ui.painter().layout_no_wrap(text.to_string(), font, p.fg);
    let pos = egui::pos2(rect.left() + 32.0, rect.center().y - g.size().y / 2.0);
    let w = g.size().x;
    ui.painter().galley(pos, g, p.fg);
    if !extra.is_empty() {
        ui.painter().text(egui::pos2(pos.x + w + 8.0, rect.center().y), egui::Align2::LEFT_CENTER, extra, egui::FontId::proportional(11.5), p.fg3);
    }
    focus_ring(ui, p, &resp, full, 0.0);
    resp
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
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 16.0;
            for t in left {
                ui.label(RichText::new(t).size(11.5).color(p.fg2));
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                for t in right.iter().rev() {
                    ui.label(RichText::new(t).size(11.5).color(p.fg2));
                }
            });
        });
    });
}

/// A product header bar (Strata's / Relay's top bar): coloured logo square, name, then
/// whatever `add` puts on the row.
pub fn app_header(ui: &mut egui::Ui, p: &Palette, icon: &str, name: &str, accent: Color32, add: impl FnOnce(&mut egui::Ui)) {
    egui::Frame::new().fill(p.panel).inner_margin(egui::Margin::symmetric(12, 6)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            let (r, _) = ui.allocate_exact_size(Vec2::splat(26.0), Sense::hover());
            ui.painter().rect_filled(r, 6.0, accent);
            icons::paint(ui, r, icon, 16.0, Color32::WHITE);
            ui.label(RichText::new(name).family(crate::theme::bold()).size(15.5));
            ui.add_space(10.0);
            add(ui);
        });
    });
    let y = ui.cursor().top();
    ui.painter().hline(ui.max_rect().x_range(), y, Stroke::new(1.0, p.border));
}

/// `.btn` with a leading icon, flat until hovered (header buttons like "+ Connection").
pub fn flat_btn(ui: &mut egui::Ui, p: &Palette, icon: &str, label: &str) -> egui::Response {
    let font = egui::FontId::proportional(13.0);
    let w = ui.fonts_mut(|f| f.layout_no_wrap(label.to_string(), font.clone(), p.fg).size().x) + 36.0;
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, 28.0), Sense::click());
    let (h, d) = anim(ui, &resp);
    if h > 0.0 || d > 0.0 {
        ui.painter().rect_filled(rect, 6.0, fx_fill(p, h, d));
    }
    icons::paint(ui, egui::Rect::from_center_size(egui::pos2(rect.left() + 14.0, rect.center().y), Vec2::splat(15.0)), icon, 15.0, mix(p.fg2, p.accent, h));
    ui.painter().text(egui::pos2(rect.left() + 26.0, rect.center().y), egui::Align2::LEFT_CENTER, label, font, p.fg);
    focus_ring(ui, p, &resp, rect, 6.0);
    resp
}

/// `.badge`: a small rounded count.
pub fn badge(ui: &mut egui::Ui, p: &Palette, text: &str) -> egui::Response {
    egui::Frame::new().fill(p.bg3).corner_radius(9).inner_margin(egui::Margin::symmetric(6, 0)).show(ui, |ui| ui.label(RichText::new(text).size(11.0).color(p.fg2))).response
}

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
    let fill = mix(mix(p.bg2, p.bg3, h), bg4(p), d);
    let stroke = mix(crate::theme::border2(p), p.accent, h * 0.7);
    if !p.dark {
        ui.painter().rect_filled(r.translate(Vec2::new(0.0, 1.0)), 7.0, Color32::from_black_alpha((14.0 * (1.0 - d)) as u8));
    }
    ui.painter().rect(r, 7.0, fill, Stroke::new(1.0, stroke), egui::StrokeKind::Inside);
    let fg = mix(p.fg2, p.fg, h);
    let mut x = r.center().x - (iw + gap + tw) / 2.0;
    if iw > 0.0 {
        icons::paint(ui, egui::Rect::from_center_size(egui::pos2(x + iw / 2.0, r.center().y), Vec2::splat(15.0)), icon, 15.0, mix(fg, p.accent, h));
        x += iw + gap;
    }
    if tw > 0.0 {
        ui.painter().text(egui::pos2(x, r.center().y), egui::Align2::LEFT_CENTER, label, font, fg);
    }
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
    let mut widths: Vec<f32> = items.iter().map(|t| ui.fonts_mut(|f| f.layout_no_wrap(t.to_string(), font.clone(), p.fg).size().x) + padx).collect();
    if let Some(total) = fill {
        // Share the width; when the labels need more, keep their own widths.
        let share = (total - inset * 2.0) / items.len().max(1) as f32;
        if widths.iter().all(|w| *w <= share) {
            widths = vec![share; items.len()];
        }
    }
    let total: f32 = widths.iter().sum::<f32>() + inset * 2.0;
    let (track, _) = ui.allocate_exact_size(Vec2::new(total, h), Sense::hover());
    let track_fill = if p.dark { p.bg3 } else { mix(p.bg3, Color32::from_rgb(0xe6, 0xe8, 0xec), 0.6) };
    ui.painter().rect_filled(track, (h / 3.4).round(), track_fill);
    let mut x = track.left() + inset;
    let mut cells = Vec::new();
    for w in &widths {
        cells.push(egui::Rect::from_min_size(egui::pos2(x, track.top() + inset), Vec2::new(*w, h - inset * 2.0)));
        x += w;
    }
    let radius = (h / 4.4).round();
    if let Some(r) = cells.get(selected) {
        let ctx = ui.ctx();
        let l = ctx.animate_value_with_time(key.with("l"), r.left(), 0.2);
        let rr = ctx.animate_value_with_time(key.with("r"), r.right(), 0.2);
        let pill = egui::Rect::from_min_max(egui::pos2(l, r.top()), egui::pos2(rr, r.bottom()));
        ui.painter().rect_filled(pill.translate(Vec2::new(0.0, 1.0)), radius, Color32::from_black_alpha(if p.dark { 60 } else { 18 }));
        ui.painter().rect_filled(pill, radius, if p.dark { bg4(p) } else { Color32::WHITE });
    }
    let mut picked = None;
    for (i, r) in cells.iter().enumerate() {
        let resp = ui.interact(*r, key.with(i), Sense::click());
        let (hv, _) = anim(ui, &resp);
        let on = i == selected;
        let fg = if on { p.accent } else { mix(p.fg2, p.fg, hv) };
        ui.painter().text(r.center(), egui::Align2::CENTER_CENTER, items[i], font.clone(), fg);
        focus_ring(ui, p, &resp, *r, radius);
        if resp.clicked() && !on {
            picked = Some(i);
        }
    }
    picked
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
    fn tab_key_leaves_out_counts() {
        assert_eq!(tab_key(&["Headers (3)", "Body", "Tests (2/5)"]), "Headers|Body|Tests");
        assert_eq!(tab_key(&["Headers (3)", "Body"]), tab_key(&["Headers (12)", "Body"]));
        assert_ne!(tab_key(&["Headers", "Body"]), tab_key(&["Body", "Headers"]));
        assert_eq!(tab_key(&[]), "");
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
