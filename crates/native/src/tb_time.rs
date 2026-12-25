//! Toolbox page "Thời gian & mã": a timestamp converter with a live clock (Unix seconds / ms / µs /
//! ns detected by size, ISO 8601, RFC 2822, written-out dates, relative inputs like "3 days ago",
//! local and UTC time, relative time, ISO week), a world clock of chosen cities (with US / EU /
//! AU / NZ daylight saving), the difference between two times (working days, optionally without
//! Vietnamese public holidays from the lunar calendar) and adding a duration, a cron explainer
//! (5 or 6 fields, described in words, the next 5–50 runs), a duration formatter (seconds,
//! "1d 2h 3m", clock and ISO 8601), adding working days, a meeting planner (the working hours of
//! 2–4 cities on a 24-hour strip, with the shared hours) and generators: UUID v4 / v7,
//! passwords with their entropy, random strings and numbers. Random bytes come from the OS
//! CSPRNG. Settings go to native-tb-time.json.
//!
//! Times are read and shown in this computer's zone, UTC, a fixed offset or a city with daylight
//! saving ([`CityTz`]): a wall time skipped by a clock change is reported, a repeated one is read
//! as its first occurrence, days are added on the wall clock, and cron runs follow Vixie cron
//! across clock changes.

use crate::i18n::{t, tf};
use crate::kit;
use crate::theme::Palette;
use chrono::{DateTime, Datelike, FixedOffset, Local, LocalResult, Months, NaiveDate, NaiveDateTime, NaiveTime, Offset, SecondsFormat, TimeDelta, TimeZone, Timelike, Utc, Weekday};
use eframe::egui::{self, Align, Color32, Layout, RichText, Stroke, Vec2};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
enum Page {
    #[default]
    Stamp,
    Diff,
    Cron,
    Gen,
    /// The meeting planner: the working hours of 2–4 cities on one day.
    Meet,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
enum DiffMode {
    #[default]
    Between,
    Add,
    /// The duration formatter: one span in every notation.
    Format,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
enum GenKind {
    #[default]
    Uuid,
    Password,
    Random,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
enum RandKind {
    #[default]
    Alnum,
    Hex,
    Digits,
    Base64Url,
    Custom,
    Number,
}

/// What the page keeps between runs (native-tb-time.json).
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
#[serde(default)]
struct Saved {
    page: Page,
    zone: Zone,
    cron: String,
    gen: GenKind,
    uuid_v7: bool,
    uuid_n: usize,
    uuid_upper: bool,
    uuid_dashes: bool,
    uuid_braces: bool,
    pw: PwOpts,
    pw_n: usize,
    rand_kind: RandKind,
    rand_len: usize,
    rand_n: usize,
    rand_upper: bool,
    rand_charset: String,
    rand_min: i64,
    rand_max: i64,
    /// The world clock's cities (ids from `CITIES`), in the order shown.
    clocks: Vec<String>,
    /// Working days also skip Vietnamese public holidays.
    vn_holidays: bool,
    /// Working days between two times count the later day too.
    incl_end: bool,
    /// How many cron runs to list.
    cron_n: usize,
    /// The meeting planner's cities (ids from `CITIES`, at most 4).
    meet: Vec<String>,
    /// The working day in the meeting planner, in whole hours (from..to).
    work_from: u32,
    work_to: u32,
}

impl Default for Saved {
    fn default() -> Self {
        Saved {
            page: Page::Stamp,
            zone: Zone::Local,
            cron: "*/15 9-17 * * 1-5".into(),
            gen: GenKind::Uuid,
            uuid_v7: false,
            uuid_n: 5,
            uuid_upper: false,
            uuid_dashes: true,
            uuid_braces: false,
            pw: PwOpts::default(),
            pw_n: 5,
            rand_kind: RandKind::Alnum,
            rand_len: 32,
            rand_n: 5,
            rand_upper: false,
            rand_charset: "abc123".into(),
            rand_min: 1,
            rand_max: 100,
            clocks: ["hanoi", "tokyo", "london", "newyork"].map(String::from).to_vec(),
            vn_holidays: true,
            incl_end: false,
            cron_n: 10,
            meet: ["hanoi", "london", "newyork"].map(String::from).to_vec(),
            work_from: 9,
            work_to: 18,
        }
    }
}

fn saved_path() -> PathBuf {
    devsuite_server::default_data_dir().join("native-tb-time.json")
}

/// Set while the settings file could not be read or parsed: it is kept as it is (a `.bad-<ms>`
/// copy is made of a broken one) and not written in this run, instead of being replaced by the
/// defaults at the first change.
static KEEP_SAVED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// The settings, and what went wrong reading them (for a toast).
fn load_saved() -> (Saved, Option<String>) {
    let k = crate::theme::load_or_keep::<Saved>(&saved_path(), !cfg!(test) && std::env::var_os("DEVSUITE_NATIVE_SHOT").is_none());
    KEEP_SAVED.store(k.blocked, std::sync::atomic::Ordering::Relaxed);
    (k.value, k.problem)
}

fn store_saved(s: &Saved) -> Result<(), String> {
    // A screenshot run never writes the user's settings, nor is a broken file written over.
    if std::env::var_os("DEVSUITE_NATIVE_SHOT").is_some() || KEEP_SAVED.load(std::sync::atomic::Ordering::Relaxed) {
        return Ok(());
    }
    let text = serde_json::to_string_pretty(s).map_err(|e| e.to_string())?;
    crate::theme::write_atomic(&saved_path(), &text)
}

pub struct State {
    s: Saved,
    loaded: bool,
    last_saved: Option<Saved>,
    /// What could not be saved: not tried again before the next change (closing tries once more).
    failed: Option<Saved>,
    dirty_at: Option<f64>,
    input: String,
    diff_mode: DiffMode,
    diff_a: String,
    diff_b: String,
    add_base: String,
    add_dur: String,
    add_sub: bool,
    cron_cache: Option<(String, Zone, usize, Result<Cron, CronError>, Vec<DateTime<FixedOffset>>)>,
    uuids: Vec<[u8; 16]>,
    uuid_key: Option<(bool, usize)>,
    uuid_text: Vec<String>,
    uuid_fmt: Option<(bool, bool, bool, usize)>,
    pws: Vec<String>,
    pw_key: Option<(PwOpts, usize)>,
    rands: Vec<String>,
    rand_key: String,
    /// The world clock shows the converter's moment instead of now.
    clock_at_input: bool,
    /// The duration formatter's input.
    fmt_in: String,
    /// The meeting planner's day, in days from today (on the first city's clock).
    meet_day: i64,
    /// The difference inputs were filled with today's start and now once (clearing both later
    /// keeps them empty).
    diff_init: bool,
    /// The filter typed in an "add a city" menu.
    city_filter: String,
    /// The unit a bare number in the converter is read in (None: detected by size).
    unit: Option<Unit>,
    /// The top of the scrolled content and the height of the view, for lists that fill it.
    view: (f32, f32),
}

/// A change made just before the app closes (or the page goes away) is still written.
impl Drop for State {
    fn drop(&mut self) {
        if self.loaded && !cfg!(test) && self.last_saved.as_ref() != Some(&self.s) {
            let _ = store_saved(&self.s);
        }
    }
}

impl Default for State {
    fn default() -> Self {
        State {
            s: Saved::default(),
            loaded: false,
            last_saved: None,
            failed: None,
            dirty_at: None,
            input: String::new(),
            diff_mode: DiffMode::Between,
            diff_a: String::new(),
            diff_b: String::new(),
            add_base: "now".into(),
            add_dur: "1d 2h 30m".into(),
            add_sub: false,
            cron_cache: None,
            uuids: Vec::new(),
            uuid_key: None,
            uuid_text: Vec::new(),
            uuid_fmt: None,
            pws: Vec::new(),
            pw_key: None,
            rands: Vec::new(),
            rand_key: String::new(),
            clock_at_input: false,
            fmt_in: "93784".into(),
            meet_day: 0,
            diff_init: false,
            city_filter: String::new(),
            unit: None,
            view: (0.0, 0.0),
        }
    }
}

// ---------- small widgets ----------

fn copy(ctx: &egui::Context, text: &str) {
    ctx.copy_text(text.to_string());
    kit::toast(ctx, kit::Kind::Ok, t("Đã chép vào bộ nhớ tạm"));
}

/// Room for a copy button at the end of a row, with the gap before it: the buttons of every row
/// then end exactly at the card's edge, under the button of its title.
const COPY_W: f32 = 24.0 + 6.0;

fn copy_btn(ui: &mut egui::Ui, p: &Palette, text: &str) {
    if kit::icon_btn(ui, p, "copy", t("Chép")).clicked() {
        copy(ui.ctx(), text);
    }
}

/// A bordered card filling the width.
fn card(ui: &mut egui::Ui, p: &Palette, add: impl FnOnce(&mut egui::Ui)) {
    egui::Frame::new().fill(p.bg2).stroke(Stroke::new(1.0, p.border)).corner_radius(8).inner_margin(egui::Margin::same(12)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        add(ui);
    });
    ui.add_space(10.0);
}

/// A card title with actions on the right. When the two did not fit on one line (measured when
/// last drawn on one), the actions go on their own line under the title instead of over it.
fn head(ui: &mut egui::Ui, p: &Palette, title: &str, right: impl FnOnce(&mut egui::Ui)) {
    let title_rt = RichText::new(title).family(crate::theme::semibold()).size(13.5).color(p.fg);
    // Keyed without digits, so a count in the title does not lose the measure.
    let key = ui.scope_id().with(("tb-time-head", title.chars().filter(|c| !c.is_ascii_digit()).collect::<String>()));
    let need: f32 = ui.data(|d| d.get_temp(key)).unwrap_or(0.0);
    if need > ui.available_width() {
        ui.horizontal(|ui| {
            ui.set_min_height(26.0);
            ui.label(title_rt);
        });
        ui.allocate_ui_with_layout(egui::vec2(ui.available_width(), 30.0), Layout::right_to_left(Align::Center), right);
    } else {
        ui.horizontal(|ui| {
            ui.set_min_height(26.0);
            let tw = ui.label(title_rt).rect.width();
            let rw = ui.with_layout(Layout::right_to_left(Align::Center), right).response.rect.width();
            let w = tw + rw + 2.0 * ui.spacing().item_spacing.x;
            if (w - need).abs() > 0.5 {
                ui.data_mut(|d| d.insert_temp(key, w));
                ui.ctx().request_repaint();
            }
        });
    }
    ui.add_space(4.0);
}

fn input(ui: &mut egui::Ui, text: &mut String, hint: &str, width: f32) -> egui::Response {
    ui.add(egui::TextEdit::singleline(text).font(egui::TextStyle::Monospace).hint_text(hint).desired_width(width).min_size(egui::vec2(0.0, 30.0)).align(egui::Align2::LEFT_CENTER))
}

/// A full-width input with a clear button and a "now" button. True when "now" was clicked.
fn input_row(ui: &mut egui::Ui, p: &Palette, text: &mut String, hint: &str) -> bool {
    let mut now = false;
    ui.allocate_ui_with_layout(egui::vec2(ui.available_width(), 30.0), Layout::right_to_left(Align::Center), |ui| {
        now = kit::btn(ui, p, "history", t("Bây giờ")).on_hover_text(t("Điền thời điểm hiện tại")).clicked();
        if !text.is_empty() && kit::icon_btn(ui, p, "trash", t("Xoá")).clicked() {
            text.clear();
        }
        input(ui, text, hint, ui.available_width());
    });
    now
}

/// A text that takes exactly `w` and cuts with "…" (full text on hover).
fn cell(ui: &mut egui::Ui, w: f32, text: RichText) {
    ui.allocate_ui_with_layout(egui::vec2(w, 26.0), Layout::left_to_right(Align::Center), |ui| {
        ui.set_min_width(w);
        ui.add(egui::Label::new(text).truncate());
    });
}

/// A row of exactly `h` that is tinted under the pointer, so the copy button at the far right of
/// a wide card is seen to belong to the text at its left.
fn row(ui: &mut egui::Ui, p: &Palette, h: f32, add: impl FnOnce(&mut egui::Ui)) {
    let bg = ui.painter().add(egui::Shape::Noop);
    let old = std::mem::replace(&mut ui.spacing_mut().interact_size.y, h);
    let r = ui
        .horizontal(|ui| {
            ui.set_min_height(h);
            add(ui);
        })
        .response
        .rect;
    ui.spacing_mut().interact_size.y = old;
    if ui.rect_contains_pointer(r) {
        ui.painter().set(bg, egui::epaint::RectShape::filled(r.expand2(egui::vec2(6.0, 1.0)), 5.0, p.bg3));
    }
}

/// Label / value rows, in two columns (read down, then right) when there is room for both.
fn kv_rows(ui: &mut egui::Ui, p: &Palette, rows: &[(String, String)]) {
    if ui.available_width() < 1000.0 || rows.len() < 2 {
        for (k, v) in rows {
            kv(ui, p, k, v);
        }
        return;
    }
    let (left, right) = rows.split_at(rows.len().div_ceil(2));
    ui.scope(|ui| {
        let gap = std::mem::replace(&mut ui.spacing_mut().item_spacing.x, 28.0);
        ui.columns(2, |cols| {
            for (ui, part) in cols.iter_mut().zip([left, right]) {
                ui.spacing_mut().item_spacing.x = gap;
                for (k, v) in part {
                    kv(ui, p, k, v);
                }
            }
        });
    });
}

/// One span of the meeting planner: how long or how far off, then its time in every city. The
/// times go on their own lines under it when they do not fit: cut, the last city was lost. What
/// is copied starts with the day: an invitation without its date is no use.
fn hours_row(ui: &mut egui::Ui, p: &Palette, lead: &str, color: Color32, text: &str, day: &str) {
    const LEAD_W: f32 = 84.0;
    let font = egui::TextStyle::Monospace.resolve(ui.style());
    let tw = ui.fonts_mut(|f| f.layout_no_wrap(text.to_string(), font, p.fg).size().x);
    let gap = ui.spacing().item_spacing.x;
    let fits = tw + 1.0 <= ui.available_width() - LEAD_W - gap - COPY_W;
    row(ui, p, 28.0, |ui| {
        cell(ui, LEAD_W, RichText::new(lead).family(crate::theme::semibold()).color(color));
        let w = (ui.available_width() - COPY_W).max(40.0);
        cell(ui, w, RichText::new(if fits { text } else { "" }).monospace().color(p.fg));
        copy_btn(ui, p, &format!("{day}: {text}"));
    });
    if !fits {
        ui.add(egui::Label::new(RichText::new(text).monospace().color(p.fg)).wrap());
        ui.add_space(4.0);
    }
}

/// "Copy all", disabled while there is nothing to copy.
fn copy_all(ui: &mut egui::Ui, p: &Palette, items: &[String]) {
    ui.add_enabled_ui(!items.is_empty(), |ui| {
        if kit::btn(ui, p, "copy", t("Chép tất cả")).clicked() {
            copy(ui.ctx(), &items.join("\n"));
        }
    });
}

/// A label / value row with a copy button; the label goes above the value when narrow.
fn kv(ui: &mut egui::Ui, p: &Palette, label: &str, value: &str) {
    let narrow = ui.available_width() < 440.0;
    if narrow {
        ui.label(RichText::new(label).size(11.5).color(p.fg3));
    }
    row(ui, p, 26.0, |ui| {
        if !narrow {
            cell(ui, 196.0, RichText::new(label).color(p.fg2));
        }
        let w = (ui.available_width() - COPY_W).max(40.0);
        cell(ui, w, RichText::new(value).monospace().color(p.fg));
        copy_btn(ui, p, value);
    });
}

/// Wakes the page after `after` so a clock on it moves, but not while the window is minimised:
/// nothing is seen then, and restoring the window repaints it anyway.
fn clock_tick(ctx: &egui::Context, after: std::time::Duration) {
    if !ctx.input(|i| i.viewport().minimized == Some(true)) {
        ctx.request_repaint_after(after);
    }
}

/// A status line: a coloured icon and a text.
fn status(ui: &mut egui::Ui, icon: &str, color: Color32, text: &str) {
    // Wrapped lines start under the text, not under the icon.
    ui.add_space(6.0);
    let old = std::mem::replace(&mut ui.spacing_mut().interact_size.y, 0.0);
    ui.horizontal_top(|ui| {
        let line = ui.fonts_mut(|f| f.row_height(&egui::FontId::proportional(12.5)));
        let (r, _) = ui.allocate_exact_size(egui::vec2(14.0, line), egui::Sense::hover());
        crate::icons::paint(ui, egui::Rect::from_center_size(r.center(), Vec2::splat(14.0)), icon, 14.0, color);
        ui.add(egui::Label::new(RichText::new(text).size(12.5).color(color)).wrap());
    });
    ui.spacing_mut().interact_size.y = old;
    ui.add_space(6.0);
}

/// A scrolling list of generated values, each with its own copy button.
fn out_list(ui: &mut egui::Ui, p: &Palette, id: &str, items: &[String], max_h: f32) {
    egui::Frame::new().fill(p.bg).stroke(Stroke::new(1.0, p.border)).corner_radius(6).inner_margin(egui::Margin::symmetric(8, 4)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        let digits = items.len().to_string().len() as f32;
        egui::ScrollArea::vertical().id_salt(("tb-time-out", id)).max_height(max_h).auto_shrink([false, true]).show_rows(ui, 28.0, items.len(), |ui, range| {
            for i in range {
                // Exactly the height given to show_rows: taller rows pushed the last ones out of reach.
                row(ui, p, 28.0, |ui| {
                    if items.len() > 1 {
                        cell(ui, 10.0 + digits * 8.0, RichText::new(format!("{}", i + 1)).size(11.5).color(p.fg3));
                    }
                    let w = (ui.available_width() - COPY_W).max(40.0);
                    cell(ui, w, RichText::new(&items[i]).monospace().size(13.5).color(p.fg));
                    copy_btn(ui, p, &items[i]);
                });
            }
        });
    });
}

fn zone_label(z: Zone) -> String {
    match z {
        Zone::Local => tf(format!("Giờ máy ({})", offset_label(Local::now().offset().fix().local_minus_utc() / 60))),
        Zone::Utc => "UTC".into(),
        Zone::Fixed(m) => offset_label(m),
        Zone::City(id) => match city_by_id(id) {
            Some(c) => city_zone_label(c, Utc::now(), crate::i18n::english()),
            None => "UTC".into(),
        },
    }
}

/// "New York · UTC-05:00", with "· DST" while daylight time is on at `when`.
fn city_zone_label(c: &City, when: DateTime<Utc>, en: bool) -> String {
    let (off, dst) = city_offset(c, when);
    format!("{} · {}{}", if en { c.en } else { c.vi }, offset_label(off), if dst { " · DST" } else { "" })
}

/// The width of the time zone list in the toolbar.
const ZONE_W: f32 = 210.0;

fn zone_combo(ui: &mut egui::Ui, zone: &mut Zone) {
    let (now, en) = (Utc::now(), crate::i18n::english());
    let label = zone_label(*zone);
    // Truncated on one line: a long city name ("Los Angeles / San Francisco · UTC-07:00 · DST")
    // would otherwise wrap and make the toolbar row taller.
    let r = egui::ComboBox::from_id_salt("tb-time-zone").width(ZONE_W).height(420.0).truncate().selected_text(label.clone()).show_ui(ui, |ui| {
        ui.selectable_value(zone, Zone::Local, zone_label(Zone::Local));
        ui.selectable_value(zone, Zone::Utc, "UTC");
        ui.separator();
        // Cities whose offset changes with daylight saving: a fixed offset is wrong half the year.
        ui.label(RichText::new(t("Thành phố (tự đổi giờ mùa hè)")).size(11.5).weak());
        for c in CITIES.iter().filter(|c| c.dst != Dst::None) {
            ui.selectable_value(zone, Zone::City(c.id), city_zone_label(c, now, en));
        }
        ui.separator();
        ui.label(RichText::new(t("Độ lệch cố định")).size(11.5).weak());
        for m in OFFSETS {
            ui.selectable_value(zone, Zone::Fixed(m), offset_label(m));
        }
    });
    r.response.on_hover_text(format!("{label}\n{}", t("Múi giờ để đọc ngày giờ không có độ lệch và để hiển thị kết quả. Chọn một thành phố để giờ mùa hè được tính đúng theo từng ngày.")));
}

/// The "add a city" button and its menu: a search field (name or offset, Enter adds the first
/// match) over the cities not in `taken`. Returns the id of the city picked.
fn city_picker(ui: &mut egui::Ui, p: &Palette, id: &str, filter: &mut String, taken: &[String], when: DateTime<Utc>, en: bool) -> Option<String> {
    let pid = egui::Id::unique(("tb-time-city-picker", id));
    let was_open = egui::Popup::is_id_open(ui.ctx(), pid);
    let resp = kit::btn(ui, p, "plus", t("Thêm thành phố…"));
    if resp.clicked() && !was_open {
        filter.clear();
    }
    let mut picked = None;
    egui::Popup::from_toggle_button_response(&resp).id(pid).align(egui::RectAlign::BOTTOM_END).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).show(|ui| {
        ui.set_width(280.0);
        let r = ui.add(egui::TextEdit::singleline(filter).hint_text(t("Tìm theo tên hoặc độ lệch (+7)…")).desired_width(f32::INFINITY).min_size(egui::vec2(0.0, 30.0)).align(egui::Align2::LEFT_CENTER));
        if !was_open || !ui.memory(|m| m.focused().is_some()) {
            r.request_focus();
        }
        let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
        let shown: Vec<(&City, i32)> = CITIES.iter().filter(|c| !taken.iter().any(|x| x == c.id)).map(|c| (c, city_offset(c, when).0)).filter(|(c, off)| city_matches(c, filter.as_str(), *off)).collect();
        if enter {
            picked = shown.first().map(|(c, _)| c.id.to_string());
        }
        ui.add_space(4.0);
        if shown.is_empty() {
            ui.label(RichText::new(t("Không có thành phố nào khớp.")).size(12.0).color(p.fg3));
        }
        egui::ScrollArea::vertical().id_salt(("tb-time-city-list", id)).max_height(300.0).show(ui, |ui| {
            for (c, off) in &shown {
                if ui.add_sized([ui.available_width(), 26.0], egui::Button::selectable(false, format!("{}  ·  {}", if en { c.en } else { c.vi }, offset_label(*off)))).clicked() {
                    picked = Some(c.id.to_string());
                }
            }
        });
        ui.label(RichText::new(t("Enter: thêm thành phố đầu tiên · Esc: đóng")).size(11.0).color(p.fg3));
    });
    if picked.is_some() {
        egui::Popup::close_id(ui.ctx(), pid);
    }
    picked
}

/// A whole-number field that is 30 px tall.
fn number<N: egui::emath::Numeric>(ui: &mut egui::Ui, v: &mut N, range: std::ops::RangeInclusive<N>, width: f32) -> egui::Response {
    ui.add_sized([width, 30.0], egui::DragValue::new(v).range(range).speed(0.3))
}

/// The label of a further field in a wrapping row. It goes to the next line together with its field
/// (`field_w` wide) and is as tall as it: alone at the start of a line it sat above its middle.
fn field_label(ui: &mut egui::Ui, p: &Palette, text: &str, field_w: f32) {
    let font = egui::TextStyle::Body.resolve(ui.style());
    let w = ui.fonts_mut(|f| f.layout_no_wrap(text.to_string(), font.clone(), p.fg2).size().x);
    if ui.available_size_before_wrap().x < 8.0 + w + ui.spacing().item_spacing.x + field_w {
        ui.end_row();
    } else {
        ui.add_space(8.0);
    }
    let (r, _) = ui.allocate_exact_size(egui::vec2(w, 30.0), egui::Sense::hover());
    ui.painter().text(r.left_center(), egui::Align2::LEFT_CENTER, text, font, p.fg2);
}

fn labeled(ui: &mut egui::Ui, p: &Palette, text: &str) {
    ui.label(RichText::new(text).color(p.fg2));
}

// ---------- the page ----------

impl State {
    pub fn ui(&mut self, ui: &mut egui::Ui, p: &Palette) {
        if !self.loaded {
            self.loaded = true;
            let (s, problem) = load_saved();
            self.s = s;
            self.last_saved = Some(self.s.clone());
            if let Some(m) = problem {
                kit::toast(ui.ctx(), kit::Kind::Error, m);
            }
            // Screenshot runs only: states that are not saved, so a data folder cannot set them.
            if std::env::var_os("DEVSUITE_NATIVE_SHOT").is_some() {
                self.input = std::env::var("DEVSUITE_NATIVE_TIME_INPUT").unwrap_or_default();
                match std::env::var("DEVSUITE_NATIVE_TIME_DIFF").as_deref() {
                    Ok("add") => self.diff_mode = DiffMode::Add,
                    Ok("format") => self.diff_mode = DiffMode::Format,
                    _ => {}
                }
                if let Ok(a) = std::env::var("DEVSUITE_NATIVE_TIME_A") {
                    self.diff_a = a.clone();
                    self.add_base = a;
                }
                if let Ok(b) = std::env::var("DEVSUITE_NATIVE_TIME_B") {
                    self.diff_b = b.clone();
                    self.add_dur = b.clone();
                    self.fmt_in = b;
                }
            }
        }
        let en = crate::i18n::english();
        ui.spacing_mut().interact_size.y = 30.0;
        // No gap between the toolbar, its border and the page (a strip of page colour showed there).
        let gap = std::mem::replace(&mut ui.spacing_mut().item_spacing.y, 0.0);
        egui::Frame::new().fill(p.panel).inner_margin(egui::Margin { left: 12, right: 12, top: 6, bottom: 6 }).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = gap;
            ui.horizontal_wrapped(|ui| {
                kit::seg(ui, p, &mut self.s.page, &[(Page::Stamp, t("Dấu thời gian")), (Page::Diff, t("Khoảng thời gian")), (Page::Cron, "Cron"), (Page::Meet, t("Lịch họp")), (Page::Gen, t("Bộ tạo"))]);
                // The duration formatter knows no zone either.
                let format = self.s.page == Page::Diff && self.diff_mode == DiffMode::Format;
                if !matches!(self.s.page, Page::Gen | Page::Meet) && !format {
                    // The icon goes to the next line together with its list, not alone at the end of this one.
                    if ui.available_size_before_wrap().x < 6.0 + 14.0 + ZONE_W + 3.0 * ui.spacing().item_spacing.x {
                        ui.end_row();
                    } else {
                        ui.add_space(6.0);
                    }
                    // As tall as the list: at the start of a row a small icon sat above its middle.
                    let (r, _) = ui.allocate_exact_size(egui::vec2(14.0, 30.0), egui::Sense::hover());
                    crate::icons::paint(ui, egui::Rect::from_center_size(r.center(), egui::Vec2::splat(14.0)), "calendar", 14.0, p.fg3);
                    zone_combo(ui, &mut self.s.zone);
                }
            });
        });
        let y = ui.cursor().top();
        ui.painter().hline(ui.max_rect().x_range(), y + 0.5, Stroke::new(1.0, p.border));
        ui.add_space(1.0);
        let view_h = ui.available_height();
        egui::ScrollArea::vertical().id_salt("tb-time-scroll").auto_shrink([false, false]).show(ui, |ui| {
            self.view = (ui.cursor().top(), view_h);
            ui.spacing_mut().item_spacing.y = gap;
            egui::Frame::new().inner_margin(egui::Margin::same(12)).show(ui, |ui| {
                ui.set_width(ui.available_width());
                match self.s.page {
                    Page::Stamp => self.stamp_ui(ui, p, en),
                    Page::Diff => self.diff_ui(ui, p, en),
                    Page::Cron => self.cron_ui(ui, p, en),
                    Page::Gen => self.gen_ui(ui, p, en),
                    Page::Meet => self.meet_ui(ui, p, en),
                }
            });
        });
        self.persist(ui.ctx());
    }

    /// The height from here to the bottom of the view (when scrolled to the top), at least 360:
    /// a long list of results fills a tall window instead of stopping half way down.
    fn list_height(&self, ui: &egui::Ui) -> f32 {
        (self.view.1 - (ui.cursor().top() - self.view.0) - 26.0).max(360.0)
    }

    fn persist(&mut self, ctx: &egui::Context) {
        if self.last_saved.as_ref() == Some(&self.s) || self.failed.as_ref() == Some(&self.s) {
            self.dirty_at = None;
            return;
        }
        let now = ctx.input(|i| i.time);
        let at = *self.dirty_at.get_or_insert(now);
        if now - at > 0.8 {
            match store_saved(&self.s) {
                Ok(()) => (self.last_saved, self.failed) = (Some(self.s.clone()), None),
                Err(e) => {
                    self.failed = Some(self.s.clone());
                    kit::toast(ctx, kit::Kind::Error, tf(format!("Không lưu được cài đặt của trang này: {}. Sẽ thử lại khi có thay đổi mới hoặc khi đóng trang.", e)));
                }
            }
            self.dirty_at = None;
        } else {
            ctx.request_repaint_after(std::time::Duration::from_millis(900));
        }
    }

    // ---- timestamps ----

    fn stamp_ui(&mut self, ui: &mut egui::Ui, p: &Palette, en: bool) {
        let now = Utc::now();
        let zone = self.s.zone;
        // Wake up just after the next whole second, so the clock ticks on time.
        clock_tick(ui.ctx(), std::time::Duration::from_millis(1005 - now.timestamp_subsec_millis().min(1000) as u64));
        card(ui, p, |ui| {
            head(ui, p, t("Bây giờ"), |_| {});
            let z = in_zone(now, zone);
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new(z.format("%H:%M:%S").to_string()).family(egui::FontFamily::Monospace).size(30.0).color(p.fg));
                ui.add_space(8.0);
                ui.vertical(|ui| {
                    let date = if en { z.format("%Y-%m-%d").to_string() } else { z.format("%d/%m/%Y").to_string() };
                    ui.label(RichText::new(format!("{}, {date}", weekday_name(z.weekday(), en))).color(p.fg));
                    ui.label(RichText::new(zone_label(zone)).size(11.5).color(p.fg3));
                });
            });
            ui.add_space(6.0);
            let iw = z.iso_week();
            kv_rows(
                ui,
                p,
                &[
                    (t("Unix (giây)").to_string(), now.timestamp().to_string()),
                    (t("Unix (mili giây)").to_string(), now.timestamp_millis().to_string()),
                    ("ISO 8601 (UTC)".to_string(), now.to_rfc3339_opts(SecondsFormat::Secs, true)),
                    (t("Tuần ISO · ngày trong năm").to_string(), format!("{}-W{:02}-{} · {}", iw.year(), iw.week(), z.weekday().number_from_monday(), z.ordinal())),
                ],
            );
        });

        // The converter comes before the world clock: in a small window its field was below the fold.
        self.convert_ui(ui, p, en, now);
        let typed = parse_instant_as(&self.input, now, zone, self.unit).ok().map(|x| x.0);
        self.world_clock(ui, p, en, now, typed);
    }

    /// The converter's field and, under it, the moment in every notation.
    fn convert_ui(&mut self, ui: &mut egui::Ui, p: &Palette, en: bool, now: DateTime<Utc>) {
        let zone = self.s.zone;
        // A pasted column of timestamps: the one-line field joins its lines with spaces.
        let text = self.input.clone();
        let list = instant_list(&text, now, zone);
        let bad = list.iter().filter(|x| x.1.is_none()).count();
        card(ui, p, |ui| {
            head(ui, p, t("Chuyển đổi"), |_| {});
            if input_row(ui, p, &mut self.input, t("Số Unix, ISO 8601, RFC 2822 hoặc 2024-05-01 10:00")) {
                // Seconds: a unit picked for an earlier number would misread it.
                self.input = now.timestamp().to_string();
                self.unit = None;
            }
            ui.add_space(4.0);
            if self.input.trim().is_empty() {
                // A cleared input starts over with the unit guessed by size.
                self.unit = None;
                ui.label(RichText::new(t("Ví dụ (bấm để thử):")).size(12.0).color(p.fg3));
                ui.horizontal_wrapped(|ui| {
                    for ex in ["1700000000", "1700000000123", "2024-05-01T10:00:00Z", "Wed, 01 May 2024 10:00:00 +0700", "2024-05-01 10:00", "1 May 2024 10:00", "3 days ago", if en { "yesterday" } else { "hôm qua" }, "+2h 30m", "14:30", "01ARYZ6S41TSV4RRFFQ69G5FAV"] {
                        if kit::btn(ui, p, "", ex).clicked() {
                            self.input = ex.into();
                        }
                    }
                });
                ui.label(RichText::new(t("Dán cả một cột cũng được: mỗi thời điểm thành một dòng kết quả.")).size(12.0).color(p.fg3));
                return;
            }
            if !list.is_empty() {
                // The units are detected per line; one picked for an earlier number must not stay hidden.
                self.unit = None;
                status(ui, "ok", kit::ok_text(p), &tf(format!("Đã nhận dạng: {} thời điểm", list.len() - bad)));
                if bad > 0 {
                    ui.label(RichText::new(tf(format!("{} mục không đọc được", bad))).size(12.5).color(kit::bad_text(p)));
                }
                if list.len() == LIST_MAX {
                    ui.label(RichText::new(tf(format!("Chỉ đọc {LIST_MAX} thời điểm đầu tiên"))).size(12.0).color(p.fg3));
                }
                return;
            }
            match parse_instant_as(&self.input, now, zone, self.unit) {
                Ok((_, src)) => status(ui, "ok", kit::ok_text(p), &tf(format!("Đã nhận dạng: {}", src.label(en)))),
                Err(e) => status(ui, "alert", kit::bad_text(p), parse_error_text(e, en)),
            }
            // A bare number: its unit can be chosen when the guess by size is wrong (a date before
            // 1973 in milliseconds, an 8-digit number that is not a date…).
            if is_bare_number(&self.input) {
                ui.add_space(2.0);
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new(t("Đọc số này theo:")).size(12.0).color(p.fg3));
                    kit::seg(ui, p, &mut self.unit, &[(None, t("Tự động")), (Some(Unit::Seconds), t("giây")), (Some(Unit::Millis), "ms"), (Some(Unit::Micros), "µs"), (Some(Unit::Nanos), "ns")]);
                })
                .response
                .on_hover_text(t("Tự động: dưới 10¹¹ là giây, dưới 10¹⁴ là mili giây, dưới 10¹⁷ là micro giây, lớn hơn là nano giây; 8 chữ số như 20240501 là ngày."));
                // What the number would be in each unit, so the right one is easy to spot.
                let cur = match parse_instant_as(&self.input, now, zone, self.unit) {
                    Ok((_, Source::Unix(u))) => Some(u),
                    _ => self.unit,
                };
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing.x = 12.0;
                    for (u, d) in unit_readings(&self.input) {
                        let name = match u {
                            Unit::Seconds => t("giây"),
                            Unit::Millis => "ms",
                            Unit::Micros => "µs",
                            Unit::Nanos => "ns",
                        };
                        let when = d.map_or_else(|| "—".to_string(), |d| in_zone(d, zone).format("%Y-%m-%d %H:%M").to_string());
                        let on = cur == Some(u);
                        let r = ui.add(egui::Label::new(RichText::new(format!("{name}: {when}")).monospace().size(11.5).color(if on { p.fg } else { p.fg3 })).sense(egui::Sense::click()));
                        if r.on_hover_text(t("Bấm để đọc số này theo đơn vị này")).clicked() {
                            self.unit = Some(u);
                        }
                    }
                });
            }
        });

        if !list.is_empty() {
            self.list_card(ui, p, en, &list);
            return;
        }
        let Ok((dt, _)) = parse_instant_as(&self.input, now, zone, self.unit) else { return };
        card(ui, p, |ui| {
            head(ui, p, t("Kết quả"), |ui| {
                if kit::btn(ui, p, "copy", t("Chép tất cả")).clicked() {
                    let all = stamp_rows(dt, now, zone, en).iter().map(|(k, v)| format!("{k}: {v}")).collect::<Vec<_>>().join("\n");
                    copy(ui.ctx(), &all);
                }
            });
            kv_rows(ui, p, &stamp_rows(dt, now, zone, en));
        });
    }

    /// Several pasted timestamps: each one, its time in the chosen zone and the time since the one
    /// before it (what a log's column of Unix times is pasted for). One that cannot be read keeps
    /// its place, so the copied column still fits beside the pasted one.
    fn list_card(&self, ui: &mut egui::Ui, p: &Palette, en: bool, list: &[(&str, Option<DateTime<Utc>>)]) {
        let zone = self.s.zone;
        let iso = |d: DateTime<Utc>| in_zone(d, zone).to_rfc3339_opts(SecondsFormat::AutoSi, false);
        card(ui, p, |ui| {
            head(ui, p, t("Kết quả"), |ui| {
                if kit::btn(ui, p, "copy", t("Chép tất cả")).clicked() {
                    // Tab-separated, so it pastes into a spreadsheet as two columns.
                    let all = list.iter().map(|(src, d)| format!("{src}\t{}", d.map_or(String::new(), iso))).collect::<Vec<_>>().join("\n");
                    copy(ui.ctx(), &all);
                }
            });
            ui.label(RichText::new(zone_label(zone)).size(11.5).color(p.fg3));
            ui.add_space(4.0);
            egui::ScrollArea::vertical().id_salt("tb-time-list").max_height(420.0).auto_shrink([false, true]).show_rows(ui, 26.0, list.len(), |ui, range| {
                for i in range {
                    let (src, d) = list[i];
                    row(ui, p, 26.0, |ui| {
                        let w = ui.available_width() - 40.0;
                        let narrow = w < 560.0;
                        cell(ui, if narrow { w * 0.38 } else { (w * 0.3).min(300.0) }, RichText::new(src).monospace().color(p.fg2));
                        let Some(d) = d else {
                            let rest = (ui.available_width() - COPY_W).max(40.0);
                            cell(ui, rest, RichText::new(t("không đọc được")).size(12.5).color(kit::bad_text(p)));
                            return;
                        };
                        let z = in_zone(d, zone);
                        let rest = ui.available_width() - COPY_W;
                        cell(ui, if narrow { rest } else { (rest - 150.0).min(340.0) }.max(40.0), RichText::new(human(&z, en)).monospace().color(p.fg));
                        if !narrow {
                            let before = list[..i].iter().rev().find_map(|x| x.1);
                            let gap = before.map_or(String::new(), |b| signed_span((d - b).num_milliseconds()));
                            let rest = (ui.available_width() - COPY_W).max(40.0);
                            cell(ui, rest, RichText::new(gap).monospace().size(12.0).color(p.fg3));
                        }
                        copy_btn(ui, p, &iso(d));
                    });
                }
            });
        });
    }

    /// The world clock: the chosen cities at this moment, or at the converter's moment.
    fn world_clock(&mut self, ui: &mut egui::Ui, p: &Palette, en: bool, now: DateTime<Utc>, typed: Option<DateTime<Utc>>) {
        /// Room for "00:00:00" at 16 px.
        const CLOCK_W: f32 = 82.0;
        let at_input = self.clock_at_input && typed.is_some();
        let when = if at_input { typed.unwrap_or(now) } else { now };
        let base_date = in_zone(when, self.s.zone).date_naive();
        card(ui, p, |ui| {
            head(ui, p, t("Giờ thế giới"), |ui| {
                if let Some(id) = city_picker(ui, p, "clock", &mut self.city_filter, &self.s.clocks, when, en) {
                    self.s.clocks.push(id);
                }
                if !self.s.clocks.is_empty() && kit::icon_btn(ui, p, "copy", t("Chép giờ của mọi thành phố")).clicked() {
                    copy(ui.ctx(), &clock_lines(&self.s.clocks, when, en).join("\n"));
                }
                ui.add_enabled_ui(typed.is_some(), |ui| {
                    kit::seg(ui, p, &mut self.clock_at_input, &[(false, t("Bây giờ")), (true, t("Thời điểm đã nhập"))]);
                })
                .response
                .on_disabled_hover_text(t("Nhập một thời điểm ở ô Chuyển đổi để xem nó ở các thành phố"));
            });
            if self.s.clocks.is_empty() {
                status(ui, "info", p.fg3, t("Chưa chọn thành phố nào. Dùng \"Thêm thành phố…\" ở trên."));
                return;
            }
            let mut remove = None;
            let mut up = None;
            let n = self.s.clocks.len();
            for (i, id) in self.s.clocks.iter().enumerate() {
                let Some(c) = city_by_id(id) else { continue };
                let (off, dst) = city_offset(c, when);
                let local = when.with_timezone(&FixedOffset::east_opt(off * 60).unwrap_or(FixedOffset::east_opt(0).unwrap()));
                let shift = day_shift(base_date, local.date_naive());
                let date = if en { local.format("%a %Y-%m-%d").to_string() } else { format!("{} {}", weekday_name(local.weekday(), false), local.format("%d/%m")) };
                let day = match shift {
                    0 => String::new(),
                    -1 => format!(" · {}", t("Hôm qua")),
                    1 => format!(" · {}", t("Ngày mai")),
                    n => format!(" · {}", tf(format!("{n:+} ngày"))),
                };
                let date_col = if shift == 0 { p.fg2 } else { p.accent };
                // Narrow: name, time and buttons on the line, the date under them (a date column
                // there would push the buttons past the right edge).
                let narrow = ui.available_width() < 400.0;
                row(ui, p, 28.0, |ui| {
                    let w = ui.available_width();
                    let gap = ui.spacing().item_spacing.x;
                    let name_w = if narrow { (w - CLOCK_W - 2.0 * 24.0 - 3.0 * gap).max(60.0) } else { (w * 0.28).clamp(110.0, 240.0) };
                    cell(ui, name_w, RichText::new(if en { c.en } else { c.vi }).color(p.fg));
                    cell(ui, CLOCK_W, RichText::new(local.format("%H:%M:%S").to_string()).monospace().size(16.0).color(p.fg));
                    // The buttons at the end: close, and "up" when there are several cities.
                    let btns = 24.0 + if n > 1 { 24.0 + gap } else { 0.0 };
                    let rest = (ui.available_width() - btns - gap).max(60.0);
                    let wide = rest > 260.0;
                    // Not across a wide card: the offset stands near its date.
                    let date_w = if wide { (rest - 126.0 - gap).min(280.0) } else { rest };
                    if !narrow {
                        // No room for the offset column: the offset follows the date.
                        let off_text = if wide { String::new() } else { format!(" · {}", offset_label(off)) };
                        cell(ui, date_w, RichText::new(format!("{date}{day}{off_text}")).size(12.5).color(date_col));
                    }
                    if wide && !narrow {
                        let lab = if dst { format!("{} · DST", offset_label(off)) } else { offset_label(off) };
                        ui.allocate_ui_with_layout(egui::vec2(126.0, 26.0), Layout::left_to_right(Align::Center), |ui| {
                            ui.set_min_width(126.0);
                            let r = ui.add(egui::Label::new(RichText::new(lab).size(11.5).color(p.fg3)).truncate());
                            if dst {
                                r.on_hover_text(t("Đang theo giờ mùa hè"));
                            }
                        });
                    }
                    ui.add_space((ui.available_width() - btns).max(0.0));
                    if i > 0 {
                        if kit::icon_btn(ui, p, "chevron-up", t("Đưa lên")).clicked() {
                            up = Some(i);
                        }
                    } else if n > 1 {
                        // The width of the missing "up" button, so the close buttons line up.
                        ui.add_space(24.0 + ui.spacing().item_spacing.x);
                    }
                    if kit::icon_btn(ui, p, "close", t("Bỏ thành phố")).clicked() {
                        remove = Some(i);
                    }
                });
                if narrow {
                    let lab = if dst { format!("{} · DST", offset_label(off)) } else { offset_label(off) };
                    ui.add(egui::Label::new(RichText::new(format!("{date}{day} · {lab}")).size(12.0).color(date_col)).truncate());
                }
            }
            if let Some(i) = remove {
                self.s.clocks.remove(i);
            }
            if let Some(i) = up {
                self.s.clocks.swap(i, i - 1);
            }
            ui.add_space(2.0);
            ui.label(RichText::new(t("Giờ mùa hè (DST) theo quy tắc hiện hành của Mỹ, EU, Úc và New Zealand; ngày lệch so với múi giờ đã chọn.")).size(11.5).color(p.fg3));
        });
    }

    // ---- differences and durations ----

    fn diff_ui(&mut self, ui: &mut egui::Ui, p: &Palette, en: bool) {
        // Whole seconds: "now" gave results such as 20:14:04.358456400.
        let now = Utc::now();
        let now = now.with_nanosecond(0).unwrap_or(now);
        let zone = self.s.zone;
        let now_text = in_zone(now, zone).format("%Y-%m-%d %H:%M:%S").to_string();
        ui.horizontal_wrapped(|ui| {
            kit::seg(ui, p, &mut self.diff_mode, &[(DiffMode::Between, t("Khoảng cách giữa hai mốc")), (DiffMode::Add, t("Cộng / trừ thời lượng")), (DiffMode::Format, t("Đổi định dạng thời lượng"))]);
        });
        ui.add_space(8.0);
        let hint = t("Số Unix, ISO 8601, RFC 2822 hoặc 2024-05-01 10:00");
        match self.diff_mode {
            DiffMode::Between => {
                if !self.diff_init && self.diff_a.is_empty() && self.diff_b.is_empty() {
                    self.diff_a = in_zone(now, zone).format("%Y-%m-%d 00:00:00").to_string();
                    self.diff_b = now_text.clone();
                }
                self.diff_init = true;
                let mut parsed = [None, None];
                card(ui, p, |ui| {
                    for (i, (label, text)) in [(t("Từ"), &mut self.diff_a), (t("Đến"), &mut self.diff_b)].into_iter().enumerate() {
                        labeled(ui, p, label);
                        if input_row(ui, p, text, hint) {
                            *text = now_text.clone();
                        }
                        parsed[i] = parse_line(ui, p, text, now, zone, en);
                        if i == 0 {
                            ui.add_space(6.0);
                        }
                    }
                    ui.add_space(4.0);
                    ui.horizontal_wrapped(|ui| {
                        if kit::btn(ui, p, "swap", t("Đổi chỗ")).clicked() {
                            std::mem::swap(&mut self.diff_a, &mut self.diff_b);
                        }
                        ui.add_space(8.0);
                        ui.checkbox(&mut self.s.vn_holidays, t("Trừ ngày lễ Việt Nam"))
                            .on_hover_text(t("Tết Dương lịch, Tết Nguyên đán (5 ngày), Giỗ Tổ 10/3 âm lịch, 30/4, 1/5, 27/7 (từ 2027), 1–2/9, 24/11 (từ 2026). Không tính ngày nghỉ bù và lịch hoán đổi hằng năm."));
                        ui.add_space(8.0);
                        ui.checkbox(&mut self.s.incl_end, t("Tính cả ngày cuối")).on_hover_text(t("Số ngày làm việc gồm cả ngày của mốc sau: từ thứ Hai đến thứ Sáu là 5 ngày thay vì 4."));
                    });
                });
                let [Some(a), Some(b)] = parsed else { return };
                let (vn, incl) = (self.s.vn_holidays, self.s.incl_end);
                card(ui, p, |ui| {
                    let rows = diff_rows(a, b, zone, en, vn, incl);
                    head(ui, p, t("Chênh lệch"), |ui| {
                        if kit::btn(ui, p, "copy", t("Chép tất cả")).clicked() {
                            copy(ui.ctx(), &rows.iter().map(|(k, v)| format!("{k}: {v}")).collect::<Vec<_>>().join("\n"));
                        }
                    });
                    kv_rows(ui, p, &rows);
                });
                if vn {
                    let (from, to) = day_span(in_zone(a, zone).date_naive(), in_zone(b, zone).date_naive(), incl);
                    holiday_card(ui, p, en, from, to);
                }
            }
            DiffMode::Add => {
                let mut base = None;
                let mut terms = None;
                card(ui, p, |ui| {
                    labeled(ui, p, t("Mốc thời gian"));
                    if input_row(ui, p, &mut self.add_base, hint) {
                        self.add_base = now_text.clone();
                    }
                    base = parse_line(ui, p, &self.add_base, now, zone, en);
                    ui.add_space(6.0);
                    ui.horizontal_wrapped(|ui| {
                        labeled(ui, p, t("Thời lượng"));
                        let mut sub = self.add_sub;
                        kit::seg(ui, p, &mut sub, &[(false, t("Cộng")), (true, t("Trừ"))]);
                        self.add_sub = sub;
                    });
                    input(ui, &mut self.add_dur, "1y 2mo 3w 4d 5h 6m 7s · P1DT2H", ui.available_width());
                    terms = parse_duration(&self.add_dur);
                    if self.add_dur.trim().is_empty() {
                        status(ui, "info", p.fg3, t("Đơn vị: y (năm), mo (tháng), w (tuần), d (ngày), h (giờ), m (phút), s (giây), ms; hoặc ISO 8601 như P1DT2H."));
                    } else if terms.is_none() {
                        status(ui, "alert", kit::bad_text(p), t("Không đọc được thời lượng. Ví dụ: 1d 2h 30m, -90m, 2 tuần, P1Y2M."));
                    } else {
                        status(ui, "ok", kit::ok_text(p), t("Năm, tháng, tuần, ngày cộng theo lịch (31/01 + 1 tháng = 28 hoặc 29/02; qua lúc đổi giờ mùa hè vẫn giữ giờ), giờ, phút, giây cộng đúng số giây."));
                    }
                    if terms.as_deref().and_then(whole_days).is_some() {
                        ui.checkbox(&mut self.s.vn_holidays, t("Ngày làm việc: trừ ngày lễ Việt Nam"));
                    }
                });
                let (Some(b), Some(terms)) = (base, terms) else { return };
                let vn = self.s.vn_holidays;
                card(ui, p, |ui| match add_duration(b, &terms, zone, self.add_sub) {
                    Some(r) => {
                        let mut rows = result_rows(r, now, zone, en);
                        // Whole days can also be counted as working days.
                        if let Some(days) = whole_days(&terms) {
                            let days = if self.add_sub { -days } else { days };
                            let wall = in_zone(b, zone).naive_local();
                            if let Some(d) = add_working_days(wall.date(), days, vn).and_then(|d| from_naive(d.and_time(wall.time()), zone)) {
                                let label = if vn { tf(format!("{} ngày làm việc (trừ lễ)", days.abs())) } else { tf(format!("{} ngày làm việc (thứ Hai–Sáu)", days.abs())) };
                                rows.push((label, human(&in_zone(d, zone), en)));
                            }
                        }
                        head(ui, p, t("Kết quả"), |ui| {
                            if kit::btn(ui, p, "copy", t("Chép tất cả")).clicked() {
                                copy(ui.ctx(), &rows.iter().map(|(k, v)| format!("{k}: {v}")).collect::<Vec<_>>().join("\n"));
                            }
                        });
                        kv_rows(ui, p, &rows);
                    }
                    None => status(ui, "alert", kit::bad_text(p), t("Kết quả nằm ngoài khoảng ngày giờ hợp lệ.")),
                });
            }
            DiffMode::Format => self.format_ui(ui, p, en),
        }
        // Only the fields on screen: the hidden "now" of the other mode woke the page every second.
        let shown: &[&String] = match self.diff_mode {
            DiffMode::Between => &[&self.diff_a, &self.diff_b],
            DiffMode::Add => &[&self.add_base],
            DiffMode::Format => &[],
        };
        if shown.iter().any(|s| s.trim().eq_ignore_ascii_case("now")) {
            clock_tick(ui.ctx(), std::time::Duration::from_secs(1));
        }
    }

    /// The duration formatter: seconds, "1d 2h 3m", a clock or ISO 8601 in, every notation out.
    fn format_ui(&mut self, ui: &mut egui::Ui, p: &Palette, en: bool) {
        let parsed = parse_span_ms(&self.fmt_in);
        card(ui, p, |ui| {
            labeled(ui, p, t("Thời lượng"));
            ui.allocate_ui_with_layout(egui::vec2(ui.available_width(), 30.0), Layout::right_to_left(Align::Center), |ui| {
                if !self.fmt_in.is_empty() && kit::icon_btn(ui, p, "trash", t("Xoá")).clicked() {
                    self.fmt_in.clear();
                }
                input(ui, &mut self.fmt_in, "93784 · 1d 2h 3m 4s · 26:03:04 · PT26H3M4S", ui.available_width());
            });
            ui.add_space(4.0);
            if self.fmt_in.trim().is_empty() {
                status(ui, "info", p.fg3, t("Số giây (90, 1.5), đồng hồ (1:02:03, 02:03), đơn vị (1d 2h 3m, 90 phút) hoặc ISO 8601 (PT1H30M)."));
            } else if parsed.is_none() {
                status(ui, "alert", kit::bad_text(p), t("Không đọc được thời lượng. Ví dụ: 1d 2h 30m, -90m, 2 tuần, P1Y2M."));
            } else if parsed.is_some_and(|x| x.1) {
                status(ui, "info", p.fg3, t("Năm tính là 365 ngày, tháng là 30 ngày."));
            }
            ui.add_space(2.0);
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new(t("Ví dụ:")).size(12.0).color(p.fg3));
                for ex in ["3600", "1.5", "1:30:00", "1d 2h 3m 4s", if en { "90 min" } else { "90 phút" }, "PT1H30M", "P2W", "-45m"] {
                    if kit::btn(ui, p, "", ex).clicked() {
                        self.fmt_in = ex.into();
                    }
                }
            });
        });
        let Some((ms, _)) = parsed else { return };
        let rows = span_rows(ms, en);
        card(ui, p, |ui| {
            head(ui, p, t("Kết quả"), |ui| {
                if kit::btn(ui, p, "copy", t("Chép tất cả")).clicked() {
                    copy(ui.ctx(), &rows.iter().map(|(k, v)| format!("{k}: {v}")).collect::<Vec<_>>().join("\n"));
                }
            });
            kv_rows(ui, p, &rows);
        });
    }

    // ---- meeting planner ----

    fn meet_ui(&mut self, ui: &mut egui::Ui, p: &Palette, en: bool) {
        let now = Utc::now();
        self.s.meet.retain(|id| city_by_id(id).is_some());
        self.s.meet.truncate(MEET_MAX);
        if self.s.work_to <= self.s.work_from {
            self.s.work_to = (self.s.work_from + 1).min(24);
            self.s.work_from = self.s.work_from.min(self.s.work_to - 1);
        }
        let cities: Vec<&'static City> = self.s.meet.iter().filter_map(|id| city_by_id(id)).collect();
        // "Today" is the first city's today.
        let today = match cities.first() {
            Some(c) => (now.naive_utc() + TimeDelta::minutes(city_offset(c, now).0 as i64)).date(),
            None => in_zone(now, self.s.zone).date_naive(),
        };
        // Alt+← / Alt+→ move a day when no field has the keyboard.
        if ui.memory(|m| m.focused().is_none()) {
            let (back, fwd) = ui.input_mut(|i| (i.consume_key(egui::Modifiers::ALT, egui::Key::ArrowLeft), i.consume_key(egui::Modifiers::ALT, egui::Key::ArrowRight)));
            self.meet_day += i64::from(fwd) - i64::from(back);
        }
        self.meet_day = self.meet_day.clamp(-3650, 3650);
        let day = today.checked_add_signed(TimeDelta::days(self.meet_day)).unwrap_or(today);
        let day_text = format!("{}, {}", weekday_name(day.weekday(), en), if en { day.format("%Y-%m-%d") } else { day.format("%d/%m/%Y") });
        card(ui, p, |ui| {
            head(ui, p, t("Lên lịch họp"), |ui| {
                let mut add = None;
                ui.add_enabled_ui(self.s.meet.len() < MEET_MAX, |ui| {
                    add = city_picker(ui, p, "meet", &mut self.city_filter, &self.s.meet, now, en);
                })
                .response
                .on_disabled_hover_text(t("Tối đa 4 thành phố"));
                if let Some(id) = add {
                    self.s.meet.push(id);
                }
            });
            let mut remove = None;
            ui.horizontal_wrapped(|ui| {
                for (i, c) in cities.iter().enumerate() {
                    let r = kit::btn(ui, p, "close", if en { c.en } else { c.vi });
                    if r.on_hover_text(if i == 0 { t("Thành phố mốc (hàng giờ theo thành phố này) · bấm để bỏ") } else { t("Bỏ thành phố") }).clicked() {
                        remove = Some(i);
                    }
                }
                if cities.is_empty() {
                    ui.label(RichText::new(t("Chưa chọn thành phố nào.")).color(p.fg3));
                }
            });
            if let Some(i) = remove {
                self.s.meet.remove(i);
            }
            ui.add_space(6.0);
            ui.horizontal_wrapped(|ui| {
                if kit::icon_btn(ui, p, "chevron-left", t("Ngày trước (Alt+←)")).clicked() {
                    self.meet_day -= 1;
                }
                ui.label(RichText::new(&day_text).family(crate::theme::semibold()).color(p.fg))
                    .on_hover_text(t("Phím tắt: Alt+← ngày trước, Alt+→ ngày sau"));
                if kit::icon_btn(ui, p, "chevron-right", t("Ngày sau (Alt+→)")).clicked() {
                    self.meet_day += 1;
                }
                if ui.add_enabled(self.meet_day != 0, |ui: &mut egui::Ui| kit::btn(ui, p, "calendar", t("Hôm nay"))).clicked() {
                    self.meet_day = 0;
                }
                field_label(ui, p, t("Giờ làm việc"), 48.0 + 6.0 + 10.0 + 6.0 + 48.0);
                number(ui, &mut self.s.work_from, 0..=23, 48.0);
                labeled(ui, p, "–");
                number(ui, &mut self.s.work_to, 1..=24, 48.0);
            });
        });
        if cities.len() < 2 {
            card(ui, p, |ui| status(ui, "info", p.fg3, t("Chọn ít nhất 2 thành phố để tìm giờ làm việc chung.")));
            return;
        }
        let (from, to) = (self.s.work_from, self.s.work_to);
        let slots = meeting_slots(&cities, day, from, to);
        let runs = overlap_runs(&slots);
        card(ui, p, |ui| {
            head(ui, p, &tf(format!("Giờ làm việc {from}:00–{to}:00, thứ Hai–Sáu")), |_| {});
            if let Some(text) = meet_strip(ui, p, en, &cities, &slots, now) {
                copy(ui.ctx(), &text);
            }
            ui.add_space(6.0);
            ui.horizontal_wrapped(|ui| {
                // Each swatch and its name are one piece, and the gap is between them only: a space
                // after the last one made the card wider than a narrow pane.
                ui.spacing_mut().item_spacing.x = 14.0;
                let font = egui::FontId::proportional(11.5);
                for (fill, text) in [(kit::GREEN, t("Giờ chung")), (kit::mix(p.bg3, kit::GREEN, 0.45), t("Giờ làm việc")), (off_hours(p), t("Ngoài giờ")), (kit::RED, t("Bây giờ"))] {
                    let w = ui.fonts_mut(|f| f.layout_no_wrap(text.to_string(), font.clone(), p.fg3).size().x);
                    let (r, _) = ui.allocate_exact_size(egui::vec2(12.0 + 6.0 + w, 18.0), egui::Sense::hover());
                    ui.painter().rect_filled(egui::Rect::from_center_size(egui::pos2(r.left() + 6.0, r.center().y), Vec2::splat(12.0)), 3.0, fill);
                    ui.painter().text(egui::pos2(r.left() + 18.0, r.center().y), egui::Align2::LEFT_CENTER, text, font.clone(), p.fg3);
                }
            });
        });
        card(ui, p, |ui| {
            let lines: Vec<String> = runs.iter().map(|&(a, b)| run_text(&cities, &slots, a, b, en)).collect();
            head(ui, p, &tf(format!("Khung giờ chung ({})", runs.len())), |ui| {
                if !lines.is_empty() && kit::btn(ui, p, "copy", t("Chép tất cả")).clicked() {
                    copy(ui.ctx(), &format!("{day_text}\n{}", lines.join("\n")));
                }
            });
            if lines.is_empty() {
                status(ui, "info", p.fg3, t("Không có giờ làm việc chung trong ngày này. Thử nới giờ làm việc hoặc chọn ngày khác."));
                // The next best: the hours that take everyone the least out of the working day.
                let near = nearest_hours(&slots, from, to, 3);
                if !near.is_empty() {
                    ui.add_space(4.0);
                    labeled(ui, p, t("Giờ ít lệch nhất so với giờ làm việc:"));
                }
                for (h, off) in near {
                    let lead = tf(format!("lệch {} giờ", trim_float(f64::from(off) / 60.0, 2)));
                    hours_row(ui, p, &lead, kit::warn_text(p), &run_text(&cities, &slots, h, h + 1, en), &day_text);
                }
            }
            for (i, l) in lines.iter().enumerate() {
                let (a, b) = runs[i];
                hours_row(ui, p, &tf(format!("{} giờ", b - a)), kit::ok_text(p), l, &day_text);
            }
        });
        // The "now" marker moves.
        clock_tick(ui.ctx(), std::time::Duration::from_secs(30));
    }

    // ---- cron ----

    fn cron_ui(&mut self, ui: &mut egui::Ui, p: &Palette, en: bool) {
        let now = Utc::now();
        let zone = self.s.zone;
        card(ui, p, |ui| {
            head(ui, p, t("Biểu thức cron"), |ui| copy_btn(ui, p, &self.s.cron));
            input(ui, &mut self.s.cron, "*/5 * * * *", ui.available_width());
            ui.add_space(6.0);
            ui.label(RichText::new(t("Mẫu nhanh:")).size(12.0).color(p.fg3));
            ui.horizontal_wrapped(|ui| {
                let presets: [(&str, &str); 8] = [
                    (t("Mỗi phút"), "* * * * *"),
                    (t("Mỗi 5 phút"), "*/5 * * * *"),
                    (t("Mỗi giờ"), "0 * * * *"),
                    (t("9:00 thứ Hai–Sáu"), "0 9 * * 1-5"),
                    (t("Nửa đêm"), "0 0 * * *"),
                    (t("Ngày 1 hằng tháng"), "0 0 1 * *"),
                    (t("Chủ Nhật hằng tuần"), "0 0 * * 0"),
                    (t("Mỗi 30 giây"), "*/30 * * * * *"),
                ];
                for (label, expr) in presets {
                    if kit::btn(ui, p, "", label).on_hover_text(expr).clicked() {
                        self.s.cron = expr.into();
                    }
                }
            });
        });

        // Parse when the text or zone changes; find the runs again once the first one has passed.
        let count = cron_count(self.s.cron_n);
        let stale = match &self.cron_cache {
            Some((e, z, n, _, runs)) => *e != self.s.cron || *z != zone || *n != count || runs.first().is_some_and(|r| r.with_timezone(&Utc) <= now),
            None => true,
        };
        if stale {
            let parsed = parse_cron(&self.s.cron);
            let runs = parsed.as_ref().map(|c| runs_in(c, now, zone, count)).unwrap_or_default();
            self.cron_cache = Some((self.s.cron.clone(), zone, count, parsed, runs));
        }
        let mut new_count = count;
        let Some((_, _, _, parsed, runs)) = &self.cron_cache else { return };
        let c = match parsed {
            Ok(c) => c,
            Err(e) => {
                card(ui, p, |ui| status(ui, "alert", kit::bad_text(p), &e.text(en)));
                cron_help(ui, p, true);
                return;
            }
        };
        card(ui, p, |ui| {
            let fields = if c.has_seconds { t("Hợp lệ · 6 trường (có giây)") } else { t("Hợp lệ · 5 trường") };
            status(ui, "ok", kit::ok_text(p), fields);
            ui.add_space(4.0);
            let words = c.describe(en);
            ui.horizontal(|ui| {
                let w = (ui.available_width() - COPY_W).max(40.0);
                ui.allocate_ui_with_layout(egui::vec2(w, 26.0), Layout::left_to_right(Align::Center), |ui| {
                    ui.set_min_width(w);
                    ui.add(egui::Label::new(RichText::new(&words).size(16.0).family(crate::theme::semibold()).color(p.fg)).wrap());
                });
                copy_btn(ui, p, &words);
            });
            if !c.command.is_empty() {
                kv(ui, p, t("Lệnh"), &c.command);
            }
        });
        // The runs come before the field table: they were below the fold in a small window.
        card(ui, p, |ui| {
            let lines: Vec<String> = runs.iter().map(|r| r.to_rfc3339_opts(SecondsFormat::Secs, false)).collect();
            head(ui, p, &tf(format!("{} lần chạy tiếp theo", runs.len())), |ui| {
                if !lines.is_empty() && kit::btn(ui, p, "copy", t("Chép tất cả")).clicked() {
                    copy(ui.ctx(), &lines.join("\n"));
                }
                kit::seg(ui, p, &mut new_count, &[(5, "5"), (10, "10"), (20, "20"), (50, "50")]);
                ui.label(RichText::new(t("Số lần:")).size(12.0).color(p.fg3));
            });
            ui.label(RichText::new(tf(format!("Theo {}", zone_label(zone)))).size(11.5).color(p.fg3));
            ui.add_space(4.0);
            if runs.is_empty() {
                status(ui, "info", p.fg3, t("Không có lần chạy nào trong 10 năm tới (ví dụ ngày 30/02)."));
            }
            // A clock change among the runs: each shows its offset, and the change is pointed out.
            let mixed = runs.windows(2).any(|w| w[0].offset() != w[1].offset());
            if mixed {
                status(ui, "info", p.fg3, t("Có lần đổi giờ trong danh sách (tính như Vixie cron): khi vặn đồng hồ lên, lịch giờ cố định rơi vào giờ bị bỏ qua chạy ngay sau lúc đổi; khi vặn lùi, lịch có * ở phút hoặc giờ chạy cả hai lượt của giờ lặp lại, lịch giờ cố định chỉ chạy một lần."));
            }
            for (i, r) in runs.iter().enumerate() {
                row(ui, p, 26.0, |ui| {
                    cell(ui, 24.0, RichText::new(format!("{}", i + 1)).size(11.5).color(p.fg3));
                    let narrow = ui.available_width() < 420.0;
                    let rel = relative_fine((r.with_timezone(&Utc) - now).num_seconds(), en);
                    // The relative time stands right after the date, not across a wide card from it.
                    let w = if narrow { ui.available_width() - COPY_W } else { (ui.available_width() - COPY_W - 160.0).min(320.0) }.max(40.0);
                    let text = if mixed { format!("{} ({})", human(r, en), offset_label(r.offset().local_minus_utc() / 60)) } else { human(r, en) };
                    cell(ui, w, RichText::new(text).monospace().color(p.fg));
                    if !narrow {
                        let rest = (ui.available_width() - COPY_W).max(40.0);
                        cell(ui, rest, RichText::new(rel).size(12.0).color(p.fg3));
                    }
                    copy_btn(ui, p, &lines[i]);
                });
            }
        });
        card(ui, p, |ui| {
            head(ui, p, t("Các trường"), |_| {});
            let mut kinds = vec![];
            if c.has_seconds {
                kinds.push((FieldKind::Second, &c.sec));
            }
            kinds.extend([(FieldKind::Minute, &c.min), (FieldKind::Hour, &c.hour), (FieldKind::Dom, &c.dom), (FieldKind::Month, &c.mon), (FieldKind::Dow, &c.dow)]);
            let w = ui.available_width();
            let (w1, w2) = ((w * 0.3).clamp(90.0, 160.0), (w * 0.22).clamp(60.0, 140.0));
            for (k, f) in kinds {
                row(ui, p, 26.0, |ui| {
                    cell(ui, w1, RichText::new(k.name(en)).color(p.fg2));
                    cell(ui, w2, RichText::new(&f.src).monospace().color(p.accent));
                    let rest = ui.available_width().max(40.0);
                    cell(ui, rest, RichText::new(values_text(f, k, en)).color(p.fg));
                });
            }
        });
        self.s.cron_n = new_count;
        cron_help(ui, p, false);
        // The relative times and the first run move with the clock: every second while one of
        // them counts seconds, else at the next whole minute.
        let first = runs.first().map(|r| r.with_timezone(&Utc));
        clock_tick(ui.ctx(), cron_wake(now, first, c.has_seconds));
    }

    // ---- generators ----

    fn gen_ui(&mut self, ui: &mut egui::Ui, p: &Palette, en: bool) {
        ui.horizontal_wrapped(|ui| {
            kit::seg(ui, p, &mut self.s.gen, &[(GenKind::Uuid, "UUID"), (GenKind::Password, t("Mật khẩu")), (GenKind::Random, t("Chuỗi ngẫu nhiên"))]);
            ui.label(RichText::new(t("Ctrl+Enter: tạo lại")).size(11.5).color(p.fg3));
        });
        ui.add_space(8.0);
        let again = ui.input_mut(|i| i.consume_shortcut(&egui::KeyboardShortcut::new(egui::Modifiers::COMMAND, egui::Key::Enter)));
        match self.s.gen {
            GenKind::Uuid => self.uuid_ui(ui, p, again),
            GenKind::Password => self.pw_ui(ui, p, en, again),
            GenKind::Random => self.rand_ui(ui, p, en, again),
        }
    }

    fn uuid_ui(&mut self, ui: &mut egui::Ui, p: &Palette, again: bool) {
        let mut again = again;
        card(ui, p, |ui| {
            ui.horizontal_wrapped(|ui| {
                kit::seg(ui, p, &mut self.s.uuid_v7, &[(false, t("v4 · ngẫu nhiên")), (true, t("v7 · theo thời gian"))]);
                field_label(ui, p, t("Số lượng"), 64.0);
                number(ui, &mut self.s.uuid_n, 1..=1000, 64.0);
            });
            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                // Further apart than a box and its own label.
                ui.spacing_mut().item_spacing.x = 16.0;
                ui.checkbox(&mut self.s.uuid_upper, t("Chữ hoa"));
                ui.checkbox(&mut self.s.uuid_dashes, t("Có gạch nối"));
                ui.checkbox(&mut self.s.uuid_braces, t("Ngoặc { }"));
            });
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                again |= ui.add(kit::primary(t("Tạo mới"), p).min_size(egui::vec2(0.0, 30.0))).clicked();
                copy_all(ui, p, &self.uuid_text);
            });
        });
        let key = (self.s.uuid_v7, self.s.uuid_n.clamp(1, 1000));
        if again || self.uuid_key != Some(key) {
            self.uuid_key = Some(key);
            self.uuids = make_uuids(key.0, key.1).unwrap_or_else(|| {
                kit::toast(ui.ctx(), kit::Kind::Error, t("Không lấy được số ngẫu nhiên từ hệ điều hành."));
                Vec::new()
            });
            self.uuid_fmt = None;
        }
        let fmt = (self.s.uuid_upper, self.s.uuid_dashes, self.s.uuid_braces, self.uuids.len());
        if self.uuid_fmt != Some(fmt) {
            self.uuid_fmt = Some(fmt);
            self.uuid_text = self.uuids.iter().map(|b| format_uuid(b, fmt.0, fmt.1, fmt.2)).collect();
        }
        if !self.uuid_text.is_empty() {
            out_list(ui, p, "uuid", &self.uuid_text, self.list_height(ui));
        }
    }

    fn pw_ui(&mut self, ui: &mut egui::Ui, p: &Palette, en: bool, again: bool) {
        let mut again = again;
        card(ui, p, |ui| {
            ui.horizontal_wrapped(|ui| {
                labeled(ui, p, t("Độ dài"));
                // The rail was the card's own colour, and the handle as tall as a button.
                let old = ui.style().clone();
                ui.spacing_mut().slider_width = 200.0;
                ui.spacing_mut().interact_size.y = 20.0;
                ui.visuals_mut().widgets.inactive.bg_fill = crate::theme::border2(p);
                ui.visuals_mut().selection.bg_fill = p.accent;
                ui.add(egui::Slider::new(&mut self.s.pw.len, 4..=128).show_value(false).trailing_fill(true));
                ui.set_style(old);
                number(ui, &mut self.s.pw.len, 4..=128, 56.0);
                field_label(ui, p, t("Số lượng"), 56.0);
                number(ui, &mut self.s.pw_n, 1..=50, 56.0);
            });
            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = 16.0;
                ui.checkbox(&mut self.s.pw.lower, "a–z");
                ui.checkbox(&mut self.s.pw.upper, "A–Z");
                ui.checkbox(&mut self.s.pw.digits, "0–9");
                ui.checkbox(&mut self.s.pw.symbols, "!@#$…").on_hover_text(SYMBOLS);
                ui.checkbox(&mut self.s.pw.no_ambiguous, t("Bỏ ký tự dễ nhầm")).on_hover_text(AMBIGUOUS.chars().map(|c| c.to_string()).collect::<Vec<_>>().join(" "));
            });
            ui.add_space(6.0);
            let pool = self.s.pw.pool();
            if pool == 0 {
                status(ui, "alert", kit::bad_text(p), t("Chọn ít nhất một nhóm ký tự."));
            } else {
                strength_bar(ui, p, entropy_bits(pool, self.s.pw.len), pool, en);
            }
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                again |= ui.add(kit::primary(t("Tạo mới"), p).min_size(egui::vec2(0.0, 30.0))).clicked();
                copy_all(ui, p, &self.pws);
            });
        });
        self.s.pw.len = self.s.pw.len.clamp(4, 128);
        let key = (self.s.pw.clone(), self.s.pw_n.clamp(1, 50));
        if again || self.pw_key.as_ref() != Some(&key) {
            let mut rng = os_rng();
            self.pws = (0..key.1).filter_map(|_| gen_password(&key.0, &mut rng)).collect();
            if rng.failed {
                self.pws.clear();
                kit::toast(ui.ctx(), kit::Kind::Error, t("Không lấy được số ngẫu nhiên từ hệ điều hành."));
            }
            self.pw_key = Some(key);
        }
        if !self.pws.is_empty() {
            out_list(ui, p, "pw", &self.pws, self.list_height(ui));
        }
    }

    fn rand_ui(&mut self, ui: &mut egui::Ui, p: &Palette, en: bool, again: bool) {
        let mut again = again;
        card(ui, p, |ui| {
            ui.horizontal_wrapped(|ui| {
                kit::seg(
                    ui,
                    p,
                    &mut self.s.rand_kind,
                    &[(RandKind::Alnum, t("Chữ và số")), (RandKind::Hex, "Hex"), (RandKind::Digits, t("Chữ số")), (RandKind::Base64Url, "Base64url"), (RandKind::Custom, t("Tự chọn")), (RandKind::Number, t("Số nguyên"))],
                );
            });
            ui.add_space(6.0);
            ui.horizontal_wrapped(|ui| {
                if self.s.rand_kind == RandKind::Number {
                    labeled(ui, p, t("Từ"));
                    ui.add_sized([120.0, 30.0], egui::DragValue::new(&mut self.s.rand_min).speed(1.0));
                    labeled(ui, p, t("đến"));
                    ui.add_sized([120.0, 30.0], egui::DragValue::new(&mut self.s.rand_max).speed(1.0));
                } else {
                    labeled(ui, p, t("Độ dài"));
                    number(ui, &mut self.s.rand_len, 1..=4096, 64.0);
                    if self.s.rand_kind == RandKind::Hex {
                        ui.checkbox(&mut self.s.rand_upper, t("Chữ hoa"));
                    }
                }
                field_label(ui, p, t("Số lượng"), 64.0);
                number(ui, &mut self.s.rand_n, 1..=1000, 64.0);
            });
            if self.s.rand_kind == RandKind::Custom {
                ui.add_space(4.0);
                labeled(ui, p, t("Bộ ký tự"));
                input(ui, &mut self.s.rand_charset, t("Các ký tự được dùng, ví dụ abc123"), ui.available_width());
            }
            ui.add_space(6.0);
            if self.s.rand_kind != RandKind::Number {
                let cs = rand_charset(&self.s);
                let n = {
                    let mut v: Vec<char> = cs.chars().collect();
                    v.sort_unstable();
                    v.dedup();
                    v.len()
                };
                if n == 0 {
                    status(ui, "alert", kit::bad_text(p), t("Bộ ký tự đang trống."));
                } else {
                    strength_bar(ui, p, entropy_bits(n, self.s.rand_len), n, en);
                }
                ui.add_space(6.0);
            }
            ui.horizontal(|ui| {
                again |= ui.add(kit::primary(t("Tạo mới"), p).min_size(egui::vec2(0.0, 30.0))).clicked();
                copy_all(ui, p, &self.rands);
            });
        });
        let s = &self.s;
        let key = format!("{:?}|{}|{}|{}|{}|{}|{}", s.rand_kind, s.rand_len, s.rand_n, s.rand_upper, s.rand_charset, s.rand_min, s.rand_max);
        if again || self.rand_key != key {
            self.rand_key = key;
            let mut rng = os_rng();
            let n = s.rand_n.clamp(1, 1000);
            self.rands = if s.rand_kind == RandKind::Number {
                (0..n).map(|_| rng.range_i64(s.rand_min, s.rand_max).to_string()).collect()
            } else {
                let cs = rand_charset(s);
                (0..n).filter_map(|_| random_string(&cs, s.rand_len.clamp(1, 4096), &mut rng)).collect()
            };
            if rng.failed {
                self.rands.clear();
                kit::toast(ui.ctx(), kit::Kind::Error, t("Không lấy được số ngẫu nhiên từ hệ điều hành."));
            }
        }
        if !self.rands.is_empty() {
            out_list(ui, p, "rand", &self.rands, self.list_height(ui));
        }
    }
}

/// The syntax help of the cron page: closed under a good expression, open under an error, when it
/// is needed most (each remembers its own state).
fn cron_help(ui: &mut egui::Ui, p: &Palette, error: bool) {
    card(ui, p, |ui| {
        let (open, _) = kit::section(ui, p, if error { "tb-time-cron-help-error" } else { "tb-time-cron-help" }, t("Cú pháp"), 8, error, None);
        if open {
            let rows: [(&str, &str); 8] = [
                ("*", t("mọi giá trị")),
                ("5", t("đúng giá trị 5")),
                ("1,15", t("danh sách giá trị")),
                ("1-5", t("khoảng giá trị")),
                ("*/10", t("mỗi 10 đơn vị")),
                ("0-30/5", t("mỗi 5 đơn vị trong khoảng")),
                ("JAN-DEC · SUN-SAT", t("tên tháng, tên thứ (0 và 7 đều là Chủ Nhật)")),
                ("@hourly @daily @weekly @monthly @yearly", t("viết tắt")),
            ];
            ui.label(RichText::new(t("5 trường: phút giờ ngày tháng thứ. 6 trường: thêm giây ở đầu.")).color(p.fg2));
            let w = if ui.available_width() >= 560.0 { 290.0 } else { 150.0 };
            ui.label(RichText::new(t("Khi cả ngày trong tháng và thứ đều bị giới hạn, chỉ cần khớp một trong hai.")).color(p.fg2));
            ui.add_space(4.0);
            for (a, b) in rows {
                ui.horizontal(|ui| {
                    cell(ui, w, RichText::new(a).monospace().color(p.accent));
                    ui.label(RichText::new(b).color(p.fg));
                });
            }
        }
    });
}

/// A five-step strength meter with the entropy in bits.
fn strength_bar(ui: &mut egui::Ui, p: &Palette, bits: f64, pool: usize, en: bool) {
    let level = strength(bits);
    let colors = [kit::RED, Color32::from_rgb(0xe8, 0x8a, 0x3c), Color32::from_rgb(0xd9, 0xb3, 0x2b), kit::GREEN, Color32::from_rgb(0x2f, 0x9e, 0x6e)];
    ui.horizontal_wrapped(|ui| {
        let (r, _) = ui.allocate_exact_size(Vec2::new(150.0, 8.0), egui::Sense::hover());
        let w = (r.width() - 4.0 * 3.0) / 5.0;
        for i in 0..5 {
            let seg = egui::Rect::from_min_size(egui::pos2(r.left() + i as f32 * (w + 3.0), r.top()), Vec2::new(w, r.height()));
            ui.painter().rect_filled(seg, 3.0, if i <= level { colors[level] } else { p.bg3 });
        }
        ui.label(RichText::new(strength_label(level, en)).family(crate::theme::semibold()).color(crate::theme::readable(colors[level], p.bg, p.fg, 4.5)));
        ui.label(RichText::new(tf(format!("≈ {} bit · {} ký tự khả dụng", bits.round() as i64, pool))).size(12.0).color(p.fg2));
    });
}

fn rand_charset(s: &Saved) -> String {
    match s.rand_kind {
        RandKind::Alnum => format!("{UPPER}{LOWER}{DIGITS}"),
        RandKind::Hex if s.rand_upper => "0123456789ABCDEF".into(),
        RandKind::Hex => "0123456789abcdef".into(),
        RandKind::Digits => DIGITS.into(),
        RandKind::Base64Url => format!("{UPPER}{LOWER}{DIGITS}-_"),
        RandKind::Custom => s.rand_charset.clone(),
        RandKind::Number => String::new(),
    }
}

/// `n` UUIDs; v7 ones are sorted so the batch is in time order.
fn make_uuids(v7: bool, n: usize) -> Option<Vec<[u8; 16]>> {
    let mut rng = os_rng();
    let ms = Utc::now().timestamp_millis().max(0) as u64;
    let mut out: Vec<[u8; 16]> = (0..n)
        .map(|_| {
            if v7 {
                let mut r = [0u8; 10];
                rng.bytes(&mut r);
                uuid_v7(ms, r)
            } else {
                let mut r = [0u8; 16];
                rng.bytes(&mut r);
                uuid_v4(r)
            }
        })
        .collect();
    if rng.failed {
        return None;
    }
    if v7 {
        out.sort_unstable();
    }
    Some(out)
}

/// Reads an input and shows what it was read as (or the error) under it.
fn parse_line(ui: &mut egui::Ui, p: &Palette, text: &str, now: DateTime<Utc>, zone: Zone, en: bool) -> Option<DateTime<Utc>> {
    if text.trim().is_empty() {
        return None;
    }
    match parse_instant(text, now, zone) {
        Ok((d, _)) => {
            ui.label(RichText::new(human(&in_zone(d, zone), en)).size(12.0).color(p.fg3));
            Some(d)
        }
        Err(e) => {
            status(ui, "alert", kit::bad_text(p), parse_error_text(e, en));
            None
        }
    }
}

/// How long until the cron page must be drawn again: every second while the first run is under
/// two minutes away (its relative time counts seconds, and the list moves on when it passes) or
/// the expression has seconds; otherwise just after the next whole minute, when the "in n
/// minutes" texts change.
fn cron_wake(now: DateTime<Utc>, first: Option<DateTime<Utc>>, seconds: bool) -> std::time::Duration {
    if seconds || first.is_some_and(|f| (f - now).num_seconds() < 120) {
        return std::time::Duration::from_secs(1);
    }
    let into = u64::from(now.second()) * 1000 + u64::from(now.timestamp_subsec_millis().min(999));
    std::time::Duration::from_millis(60_000 - into + 20)
}

fn runs_in(c: &Cron, now: DateTime<Utc>, zone: Zone, n: usize) -> Vec<DateTime<FixedOffset>> {
    match zone {
        Zone::Local => c.next_runs(&now.with_timezone(&Local), &Local, n).into_iter().map(|d| d.fixed_offset()).collect(),
        Zone::Utc => c.next_runs(&now, &Utc, n).into_iter().map(|d| d.fixed_offset()).collect(),
        Zone::Fixed(m) => match FixedOffset::east_opt(m * 60) {
            Some(tz) => c.next_runs(&now.with_timezone(&tz), &tz, n),
            None => Vec::new(),
        },
        Zone::City(id) => match city_by_id(id) {
            Some(city) => {
                let tz = CityTz(city);
                c.next_runs(&now.with_timezone(&tz), &tz, n).into_iter().map(|d| d.fixed_offset()).collect()
            }
            None => Vec::new(),
        },
    }
}

/// The label of a moment's time in `zone`, with the offset of that moment: the zone list's own
/// label has today's, wrong for a summer date in winter, and was too long for the column.
fn zone_time_label(z: &DateTime<FixedOffset>, zone: Zone, en: bool) -> String {
    let off = offset_label(z.offset().local_minus_utc() / 60);
    match zone {
        Zone::Local => tf(format!("Giờ máy ({off})")),
        Zone::Utc => t("Giờ UTC").to_string(),
        Zone::Fixed(_) => tf(format!("Giờ theo {off}")),
        Zone::City(id) => tf(format!("Giờ theo {}", city_by_id(id).map_or("UTC", |c| short_name(c, en)))),
    }
}

/// ISO 8601 with the offset of the moment itself; None in UTC, which has its own row.
fn iso_local_row(z: &DateTime<FixedOffset>, zone: Zone) -> Option<(String, String)> {
    (zone != Zone::Utc).then(|| (format!("ISO 8601 ({})", offset_label(z.offset().local_minus_utc() / 60)), z.to_rfc3339_opts(SecondsFormat::AutoSi, false)))
}

/// The converter's rows (label, value).
fn stamp_rows(dt: DateTime<Utc>, now: DateTime<Utc>, zone: Zone, en: bool) -> Vec<(String, String)> {
    let z = in_zone(dt, zone);
    let mut rows = vec![
        (t("Unix (giây)").to_string(), dt.timestamp().to_string()),
        (t("Unix (mili giây)").to_string(), dt.timestamp_millis().to_string()),
        (t("Unix (micro giây)").to_string(), dt.timestamp_micros().to_string()),
        (t("Unix (nano giây)").to_string(), to_nanos(dt).to_string()),
        ("ISO 8601 (UTC)".to_string(), dt.to_rfc3339_opts(SecondsFormat::AutoSi, true)),
        ("RFC 2822".to_string(), rfc2822(&z).unwrap_or_else(|| t("— (chỉ cho năm 0–9999)").to_string())),
        ("HTTP (RFC 7231)".to_string(), http_date(dt).unwrap_or_else(|| t("— (chỉ cho năm 0–9999)").to_string())),
        ("Discord".to_string(), format!("<t:{}:F>", dt.timestamp())),
        (zone_time_label(&z, zone, en), human(&z, en)),
    ];
    if let Some(iso) = iso_local_row(&z, zone) {
        rows.insert(5, iso);
    }
    if zone != Zone::Utc {
        rows.push((t("Giờ UTC").to_string(), human(&dt.fixed_offset(), en)));
    }
    rows.push((t("Tương đối").to_string(), relative_fine((dt - now).num_seconds(), en)));
    rows.push((t("Ngày trong năm · tuần ISO").to_string(), format!("{} · W{:02}", z.ordinal(), z.iso_week().week())));
    let (excel, ticks, filetime) = (excel_serial(dt), dotnet_ticks(dt), windows_filetime(dt));
    rows.push((t("Excel / OLE (số ngày)").to_string(), trim_float(excel, 6)));
    if let Some(v) = ticks {
        rows.push((".NET ticks".to_string(), v.to_string()));
    }
    if let Some(v) = filetime {
        rows.push(("Windows FILETIME".to_string(), v.to_string()));
    }
    rows
}

/// The world clock as text, one city a line: "Tokyo: 16:05 · Monday 2026-12-14 · UTC+09:00".
pub fn clock_lines(ids: &[String], when: DateTime<Utc>, en: bool) -> Vec<String> {
    ids.iter()
        .filter_map(|id| city_by_id(id))
        .filter_map(|c| {
            let (off, dst) = city_offset(c, when);
            let local = when.naive_utc().checked_add_signed(TimeDelta::minutes(off as i64))?;
            let date = if en { local.format("%Y-%m-%d").to_string() } else { local.format("%d/%m/%Y").to_string() };
            let dst = if dst { " DST" } else { "" };
            Some(format!("{}: {} · {} {date} · {}{dst}", if en { c.en } else { c.vi }, local.format("%H:%M"), weekday_name(local.weekday(), en), offset_label(off)))
        })
        .collect()
}

/// The rows for a moment that was worked out (an addition).
fn result_rows(dt: DateTime<Utc>, now: DateTime<Utc>, zone: Zone, en: bool) -> Vec<(String, String)> {
    let z = in_zone(dt, zone);
    let mut rows = vec![
        (zone_time_label(&z, zone, en), human(&z, en)),
        ("ISO 8601 (UTC)".to_string(), dt.to_rfc3339_opts(SecondsFormat::AutoSi, true)),
        (t("Unix (giây)").to_string(), dt.timestamp().to_string()),
        (t("Unix (mili giây)").to_string(), dt.timestamp_millis().to_string()),
        (t("Tương đối").to_string(), relative_fine((dt - now).num_seconds(), en)),
    ];
    if let Some(iso) = iso_local_row(&z, zone) {
        rows.insert(1, iso);
    }
    rows
}

/// The Vietnamese public holidays between two dates (all of the later date's year when the span
/// is shorter), in a collapsible list.
fn holiday_card(ui: &mut egui::Ui, p: &Palette, en: bool, a: NaiveDate, b: NaiveDate) {
    let (a, b) = if a <= b { (a, b) } else { (b, a) };
    // `b` is the day after the last one counted: 1 January does not bring in its year.
    let last = b.pred_opt().unwrap_or(b).max(a).year();
    let (from, to) = if last - a.year() > 3 { (last, last) } else { (a.year(), last) };
    let days: Vec<(NaiveDate, &str, &str)> = (from..=to).flat_map(vn_holidays).collect();
    card(ui, p, |ui| {
        let title = if from == to { tf(format!("Ngày lễ Việt Nam năm {from}")) } else { tf(format!("Ngày lễ Việt Nam {from}–{to}")) };
        let (open, _) = kit::section(ui, p, "tb-time-vn-holidays", &title, days.len(), false, None);
        if !open {
            return;
        }
        for (d, vi, en_name) in &days {
            let inside = *d >= a && *d < b;
            let weekend = d.weekday().num_days_from_monday() >= 5;
            ui.horizontal(|ui| {
                ui.set_min_height(24.0);
                let date = if en { d.format("%Y-%m-%d").to_string() } else { d.format("%d/%m/%Y").to_string() };
                cell(ui, 96.0, RichText::new(date).monospace().color(if inside { p.fg } else { p.fg3 }));
                cell(ui, 90.0, RichText::new(weekday_name(d.weekday(), en)).size(12.5).color(if weekend { p.fg3 } else { p.fg2 }));
                let note = if weekend { format!("{} · {}", if en { *en_name } else { *vi }, t("cuối tuần")) } else { (if en { *en_name } else { *vi }).to_string() };
                ui.add(egui::Label::new(RichText::new(note).color(if inside { p.fg } else { p.fg3 })).truncate());
            });
        }
        ui.label(RichText::new(t("Ngày màu nhạt nằm ngoài khoảng đang tính. Tết và Giỗ Tổ tính theo âm lịch Việt Nam (UTC+7).")).size(11.5).color(p.fg3));
    });
}

/// The rows for the difference between two moments.
fn diff_rows(a: DateTime<Utc>, b: DateTime<Utc>, zone: Zone, en: bool, vn: bool, incl: bool) -> Vec<(String, String)> {
    let (za, zb) = (in_zone(a, zone).naive_local(), in_zone(b, zone).naive_local());
    let (from, to) = day_span(za.date(), zb.date(), incl);
    let d = b - a;
    let ms = d.num_milliseconds();
    let secs = ms as f64 / 1000.0;
    let sign = if ms < 0 { "−" } else { "" };
    let (y, m, rest) = calendar_diff(za, zb);
    let mut rows = vec![
        (t("Theo lịch").to_string(), format!("{sign}{}", calendar_words(za, zb, en))),
        (t("Thời lượng").to_string(), span_words_ms(ms, en)),
        ("ISO 8601".to_string(), format!("{}{}", if ms < 0 { "-" } else { "" }, iso_duration(y, m, rest))),
        (t("Tổng số tuần").to_string(), trim_float(secs / 604_800.0, 4)),
        (t("Tổng số ngày").to_string(), trim_float(secs / 86_400.0, 4)),
        (t("Tổng số giờ").to_string(), trim_float(secs / 3600.0, 4)),
        (t("Tổng số phút").to_string(), trim_float(secs / 60.0, 3)),
        (t("Tổng số giây").to_string(), trim_float(secs, 3)),
        (t("Tổng số mili giây").to_string(), ms.to_string()),
        (t("Ngày làm việc (thứ Hai–Sáu)").to_string(), business_days(from, to).to_string()),
    ];
    if vn {
        if let Some((n, skipped)) = vn_business_days(from, to) {
            rows.push((t("Ngày làm việc (trừ lễ)").to_string(), tf(format!("{n} (bỏ {skipped} ngày lễ rơi vào thứ Hai–Sáu)"))));
        }
    }
    rows
}

/// The duration formatter's rows (label, value) for a span in milliseconds.
fn span_rows(ms: i64, en: bool) -> Vec<(String, String)> {
    let secs = ms as f64 / 1000.0;
    vec![
        (t("Viết gọn").to_string(), compact_span(ms)),
        (t("Bằng chữ").to_string(), span_words_ms(ms, en)),
        (t("Đồng hồ (giờ:phút:giây)").to_string(), clock_span(ms)),
        ("ISO 8601".to_string(), iso_span(ms)),
        (t("Tổng số giây").to_string(), trim_float(secs, 3)),
        (t("Tổng số mili giây").to_string(), ms.to_string()),
        (t("Tổng số phút").to_string(), trim_float(secs / 60.0, 4)),
        (t("Tổng số giờ").to_string(), trim_float(secs / 3600.0, 4)),
        (t("Tổng số ngày").to_string(), trim_float(secs / 86_400.0, 4)),
    ]
}

/// The planner's cells outside working hours: p.bg3 alone was hard to tell from the card.
fn off_hours(p: &Palette) -> Color32 {
    kit::mix(p.bg3, p.fg3, if p.dark { 0.16 } else { 0.08 })
}

/// The first of a city's names: "Hà Nội" of "Hà Nội / TP.HCM", where there is no room for both.
fn short_name(c: &City, en: bool) -> &'static str {
    let name = if en { c.en } else { c.vi };
    name.split(" / ").next().unwrap_or(name)
}

/// The meeting planner's 24-hour strip: one row per city, one column per hour of the first city's
/// day; shared hours in green, the hovered column with every city's time in a tooltip. A click on
/// a column gives that hour in every city as text (to copy).
fn meet_strip(ui: &mut egui::Ui, p: &Palette, en: bool, cities: &[&City], slots: &[MeetSlot], now: DateTime<Utc>) -> Option<String> {
    let w = ui.available_width();
    let name_w = (w * 0.22).clamp(80.0, 180.0);
    let cw = ((w - name_w) / 24.0).max(8.0);
    let (row_h, gap) = (26.0, 4.0);
    let rows = cities.len() + 1;
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(name_w + cw * 24.0, rows as f32 * (row_h + gap)), egui::Sense::click());
    let painter = ui.painter_at(rect.expand(2.0));
    let col_x = |h: usize| rect.left() + name_w + h as f32 * cw;
    let hovered = resp.hover_pos().map(|pos| ((pos.x - rect.left() - name_w) / cw).floor()).filter(|c| (0.0..24.0).contains(c)).map(|c| c as usize);
    let small = egui::FontId::monospace(10.5);
    for (r, c) in cities.iter().enumerate() {
        let y = rect.top() + r as f32 * (row_h + gap);
        let full = if en { c.en } else { c.vi };
        let name = if kit::elide(ui, full, name_w - 8.0, 12.5) == full { full.to_string() } else { kit::elide(ui, short_name(c, en), name_w - 8.0, 12.5).to_string() };
        painter.text(egui::pos2(rect.left(), y + row_h / 2.0), egui::Align2::LEFT_CENTER, name, egui::FontId::proportional(12.5), p.fg);
        for (h, s) in slots.iter().enumerate() {
            let cell = &s.cells[r];
            let cr = egui::Rect::from_min_size(egui::pos2(col_x(h) + 1.0, y), Vec2::new(cw - 2.0, row_h));
            let fill = if s.all {
                kit::GREEN
            } else if cell.work {
                kit::mix(p.bg3, kit::GREEN, 0.45)
            } else {
                off_hours(p)
            };
            painter.rect_filled(cr, 3.0, fill);
            if cw >= 17.0 {
                let fg = if s.all { Color32::from_rgb(12, 40, 18) } else if cell.work { p.fg } else { p.fg3 };
                let txt = if cell.local.minute() == 0 || cw < 34.0 { cell.local.hour().to_string() } else { cell.local.format("%H:%M").to_string() };
                painter.text(cr.center(), egui::Align2::CENTER_CENTER, txt, small.clone(), fg);
            }
            // A new local day starts in this column.
            if h > 0 && slots[h - 1].cells[r].local.date() != cell.local.date() {
                painter.vline(col_x(h), cr.y_range(), Stroke::new(2.0, p.accent));
            }
        }
    }
    // The last row: the shared hours.
    let y = rect.top() + cities.len() as f32 * (row_h + gap);
    painter.text(egui::pos2(rect.left(), y + row_h / 2.0), egui::Align2::LEFT_CENTER, t("Giờ chung"), egui::FontId::new(12.5, crate::theme::semibold()), p.fg2);
    for (h, s) in slots.iter().enumerate() {
        let cr = egui::Rect::from_min_size(egui::pos2(col_x(h) + 1.0, y + row_h / 2.0 - 4.0), Vec2::new(cw - 2.0, 8.0));
        painter.rect_filled(cr, 4.0, if s.all { kit::GREEN } else { off_hours(p) });
    }
    if let Some(h) = hovered {
        let col = egui::Rect::from_min_max(egui::pos2(col_x(h), rect.top() - 1.0), egui::pos2(col_x(h + 1), rect.bottom() - gap + 1.0));
        painter.rect_stroke(col, 4.0, Stroke::new(1.5, p.accent), egui::StrokeKind::Outside);
    }
    // Now, if it falls on this day.
    if let Some(first) = slots.first() {
        let off = (now - first.utc).num_seconds() as f32 / 3600.0;
        if (0.0..24.0).contains(&off) {
            let x = rect.left() + name_w + off * cw;
            painter.vline(x, egui::Rangef::new(rect.top() - 2.0, rect.bottom() - gap), Stroke::new(2.0, kit::RED));
        }
    }
    let Some(h) = hovered else {
        // Over the names: the full one, which may be shortened.
        let row = resp.hover_pos().map(|pos| ((pos.y - rect.top()) / (row_h + gap)).max(0.0) as usize);
        if let Some(c) = row.and_then(|r| cities.get(r)) {
            resp.on_hover_text(if en { c.en } else { c.vi });
        }
        return None;
    };
    let s = slots.get(h)?;
    let lines: Vec<String> = cities
        .iter()
        .zip(&s.cells)
        .map(|(c, cell)| {
            let date = if en { cell.local.format("%Y-%m-%d").to_string() } else { cell.local.format("%d/%m").to_string() };
            format!("{}: {} · {} {date}", if en { c.en } else { c.vi }, cell.local.format("%H:%M"), weekday_name(cell.local.weekday(), en))
        })
        .collect();
    let clicked = resp.clicked();
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    resp.on_hover_ui(|ui| {
        for (l, cell) in lines.iter().zip(&s.cells) {
            let mark = if cell.work { format!(" · {}", t("trong giờ làm việc")) } else { String::new() };
            ui.label(format!("{l}{mark}"));
        }
        ui.label(RichText::new(format!("UTC {}", s.utc.format("%H:%M"))).size(11.5).weak());
        ui.label(RichText::new(t("Bấm để chép giờ này của mọi thành phố")).size(11.5).weak());
    });
    clicked.then(|| lines.join("\n"))
}

// ======================================================================================
// Logic: no egui below this line (unit tested).
// ======================================================================================

// ---------- time zones ----------

/// The zone that naive inputs are read in and results are shown in: this computer's local time,
/// UTC, a fixed offset (minutes east of UTC), or a city of `CITIES` with its daylight saving rule
/// (no tz database: the rules of [`Dst`]).
// Saved through `ZoneRepr` by hand: a serde derive would borrow the `&'static str` from the input.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Zone {
    #[default]
    Local,
    Utc,
    Fixed(i32),
    /// A city id from `CITIES`.
    City(&'static str),
}

/// How a [`Zone`] is saved (the same JSON as before cities were added); an unknown city id loads
/// as the local zone.
#[derive(Serialize, Deserialize)]
enum ZoneRepr {
    Local,
    Utc,
    Fixed(i32),
    City(String),
}

impl Serialize for Zone {
    fn serialize<S: serde::Serializer>(&self, ser: S) -> Result<S::Ok, S::Error> {
        ZoneRepr::from(*self).serialize(ser)
    }
}

impl<'de> Deserialize<'de> for Zone {
    fn deserialize<D: serde::Deserializer<'de>>(de: D) -> Result<Self, D::Error> {
        ZoneRepr::deserialize(de).map(Zone::from)
    }
}

impl From<ZoneRepr> for Zone {
    fn from(r: ZoneRepr) -> Self {
        match r {
            ZoneRepr::Local => Zone::Local,
            ZoneRepr::Utc => Zone::Utc,
            ZoneRepr::Fixed(m) => Zone::Fixed(m.clamp(-14 * 60, 14 * 60)),
            ZoneRepr::City(id) => city_by_id(&id).map_or(Zone::Local, |c| Zone::City(c.id)),
        }
    }
}

impl From<Zone> for ZoneRepr {
    fn from(z: Zone) -> Self {
        match z {
            Zone::Local => ZoneRepr::Local,
            Zone::Utc => ZoneRepr::Utc,
            Zone::Fixed(m) => ZoneRepr::Fixed(m),
            Zone::City(id) => ZoneRepr::City(id.to_string()),
        }
    }
}

/// A city's time zone for chrono: its standard offset and its daylight saving rule, so wall-clock
/// times in a clock change are found to be skipped (spring) or repeated (autumn).
#[derive(Clone, Copy, Debug)]
pub struct CityTz(pub &'static City);

/// The offset of a [`CityTz`] at one moment.
#[derive(Clone, Copy, Debug)]
pub struct CityOffset {
    city: &'static City,
    off: FixedOffset,
}

impl Offset for CityOffset {
    fn fix(&self) -> FixedOffset {
        self.off
    }
}

impl std::fmt::Display for CityOffset {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.off.fmt(f)
    }
}

impl CityTz {
    fn offset(&self, min: i32) -> CityOffset {
        CityOffset { city: self.0, off: FixedOffset::east_opt(min * 60).unwrap_or(FixedOffset::east_opt(0).unwrap()) }
    }
}

impl TimeZone for CityTz {
    type Offset = CityOffset;

    fn from_offset(o: &CityOffset) -> Self {
        CityTz(o.city)
    }

    fn offset_from_local_date(&self, local: &NaiveDate) -> LocalResult<CityOffset> {
        self.offset_from_local_datetime(&local.and_time(NaiveTime::MIN))
    }

    fn offset_from_local_datetime(&self, local: &NaiveDateTime) -> LocalResult<CityOffset> {
        let c = self.0;
        // A wall time is valid with an offset when the city has that offset at the instant it names.
        let fits = |m: i32| local.checked_sub_signed(TimeDelta::minutes(m as i64)).is_some_and(|u| city_offset(c, Utc.from_utc_datetime(&u)).0 == m);
        let dst = c.dst != Dst::None && fits(c.std + 60);
        match (dst, fits(c.std)) {
            // The earlier instant (daylight time) first, as chrono expects.
            (true, true) => LocalResult::Ambiguous(self.offset(c.std + 60), self.offset(c.std)),
            (true, false) => LocalResult::Single(self.offset(c.std + 60)),
            (false, true) => LocalResult::Single(self.offset(c.std)),
            (false, false) => LocalResult::None,
        }
    }

    fn offset_from_utc_date(&self, utc: &NaiveDate) -> CityOffset {
        self.offset_from_utc_datetime(&utc.and_time(NaiveTime::MIN))
    }

    fn offset_from_utc_datetime(&self, utc: &NaiveDateTime) -> CityOffset {
        self.offset(city_offset(self.0, Utc.from_utc_datetime(utc)).0)
    }
}

/// The fixed offsets offered in the zone menu (minutes east of UTC).
pub const OFFSETS: [i32; 38] = [
    -720, -660, -600, -570, -540, -480, -420, -360, -300, -240, -210, -180, -120, -60, 0, 60, 120, 180, 210, 240, 270, 300, 330, 345, 360, 390, 420, 480, 525, 540, 570, 600,
    630, 660, 720, 765, 780, 840,
];

/// "UTC+07:00", "UTC−03:30".
pub fn offset_label(min: i32) -> String {
    let sign = if min < 0 { '-' } else { '+' };
    let a = min.abs();
    format!("UTC{sign}{:02}:{:02}", a / 60, a % 60)
}

/// An instant seen in a zone, as a fixed-offset date time.
pub fn in_zone(dt: DateTime<Utc>, z: Zone) -> DateTime<FixedOffset> {
    match z {
        Zone::Local => dt.with_timezone(&Local).fixed_offset(),
        Zone::Utc => dt.fixed_offset(),
        Zone::Fixed(m) => dt.with_timezone(&FixedOffset::east_opt(m * 60).unwrap_or(FixedOffset::east_opt(0).unwrap())),
        Zone::City(id) => match city_by_id(id) {
            Some(c) => dt.with_timezone(&CityTz(c)).fixed_offset(),
            None => dt.fixed_offset(),
        },
    }
}

/// The instant of a wall-clock time in a zone (the earlier one when the clock is set back; None
/// in a gap when it is set forward).
pub fn from_naive(n: NaiveDateTime, z: Zone) -> Option<DateTime<Utc>> {
    match z {
        Zone::Local => Local.from_local_datetime(&n).earliest().map(|d| d.with_timezone(&Utc)),
        Zone::Utc => Some(Utc.from_utc_datetime(&n)),
        Zone::Fixed(m) => FixedOffset::east_opt(m * 60)?.from_local_datetime(&n).single().map(|d| d.with_timezone(&Utc)),
        Zone::City(id) => CityTz(city_by_id(id)?).from_local_datetime(&n).earliest().map(|d| d.with_timezone(&Utc)),
    }
}

// ---------- timestamps ----------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unit {
    Seconds,
    Millis,
    Micros,
    Nanos,
}

impl Unit {
    fn nanos(self) -> i128 {
        match self {
            Unit::Seconds => 1_000_000_000,
            Unit::Millis => 1_000_000,
            Unit::Micros => 1_000,
            Unit::Nanos => 1,
        }
    }
}

/// How an input was read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    Unix(Unit),
    Iso,
    Rfc2822,
    /// A date / time without an offset, read in the chosen zone.
    Naive,
    Now,
    /// "3 days ago", "in 2h", "yesterday", "14:30"…
    Relative,
    /// JavaScript's `Date.toString()`: "Wed May 01 2024 10:00:00 GMT+0700 (Indochina Time)".
    JsDate,
    /// An id that carries its creation time.
    Id(IdKind),
}

/// The ids whose creation time can be read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IdKind {
    /// Version 1, 6 or 7.
    Uuid(u8),
    Ulid,
    /// MongoDB's 12-byte ObjectId.
    ObjectId,
}

impl Source {
    pub fn label(self, en: bool) -> &'static str {
        match (self, en) {
            (Source::Unix(Unit::Seconds), false) => "Unix (giây)",
            (Source::Unix(Unit::Seconds), true) => "Unix (seconds)",
            (Source::Unix(Unit::Millis), false) => "Unix (mili giây)",
            (Source::Unix(Unit::Millis), true) => "Unix (milliseconds)",
            (Source::Unix(Unit::Micros), false) => "Unix (micro giây)",
            (Source::Unix(Unit::Micros), true) => "Unix (microseconds)",
            (Source::Unix(Unit::Nanos), false) => "Unix (nano giây)",
            (Source::Unix(Unit::Nanos), true) => "Unix (nanoseconds)",
            (Source::Iso, _) => "ISO 8601 / RFC 3339",
            (Source::Rfc2822, _) => "RFC 2822",
            (Source::Naive, false) => "Ngày giờ (theo múi giờ đã chọn)",
            (Source::Naive, true) => "Date and time (in the chosen zone)",
            (Source::Now, false) => "Bây giờ",
            (Source::Now, true) => "Now",
            (Source::Relative, false) => "Thời gian tương đối (tính từ bây giờ)",
            (Source::Relative, true) => "Relative time (from now)",
            (Source::JsDate, _) => "JavaScript Date",
            (Source::Id(IdKind::Uuid(1)), _) => "UUID v1",
            (Source::Id(IdKind::Uuid(6)), _) => "UUID v6",
            (Source::Id(IdKind::Uuid(_)), _) => "UUID v7",
            (Source::Id(IdKind::Ulid), _) => "ULID",
            (Source::Id(IdKind::ObjectId), _) => "MongoDB ObjectId",
        }
    }
}

/// The unit of a bare Unix number, from its size: under 1e11 seconds (to year 5138), then
/// milliseconds, microseconds and nanoseconds.
pub fn detect_unit(int_part: u128) -> Unit {
    if int_part < 100_000_000_000 {
        Unit::Seconds
    } else if int_part < 100_000_000_000_000 {
        Unit::Millis
    } else if int_part < 100_000_000_000_000_000 {
        Unit::Micros
    } else {
        Unit::Nanos
    }
}

/// Nanoseconds since the epoch as an instant.
pub fn from_nanos(ns: i128) -> Option<DateTime<Utc>> {
    let secs = i64::try_from(ns.div_euclid(1_000_000_000)).ok()?;
    let sub = ns.rem_euclid(1_000_000_000) as u32;
    DateTime::from_timestamp(secs, sub)
}

/// Nanoseconds since the epoch.
pub fn to_nanos(dt: DateTime<Utc>) -> i128 {
    dt.timestamp() as i128 * 1_000_000_000 + dt.timestamp_subsec_nanos() as i128
}

/// RFC 2822, which only has room for years 0 to 9999 (chrono panics outside them).
pub fn rfc2822(d: &DateTime<FixedOffset>) -> Option<String> {
    (0..=9999).contains(&d.year()).then(|| d.to_rfc2822())
}

/// An HTTP date (RFC 7231 IMF-fixdate, for headers and cookies): "Wed, 01 May 2024 03:00:00 GMT".
pub fn http_date(dt: DateTime<Utc>) -> Option<String> {
    (0..=9999).contains(&dt.year()).then(|| dt.format("%a, %d %b %Y %H:%M:%S GMT").to_string())
}

/// The Excel / OLE Automation date: days since 1899-12-30, the time of day as the fraction.
pub fn excel_serial(dt: DateTime<Utc>) -> f64 {
    to_nanos(dt) as f64 / 86_400e9 + 25_569.0
}

/// .NET `DateTime.Ticks` (100 ns since 0001-01-01 UTC); None before year 1.
pub fn dotnet_ticks(dt: DateTime<Utc>) -> Option<i64> {
    let v = to_nanos(dt).div_euclid(100) + 621_355_968_000_000_000;
    (v >= 0).then(|| i64::try_from(v).ok()).flatten()
}

/// Windows FILETIME (100 ns since 1601-01-01 UTC); None before 1601.
pub fn windows_filetime(dt: DateTime<Utc>) -> Option<i64> {
    let v = to_nanos(dt).div_euclid(100) + 116_444_736_000_000_000;
    (v >= 0).then(|| i64::try_from(v).ok()).flatten()
}

/// A Unix number ("1700000000", "-86400", "1700000000123", "1700000000.25"), unit detected.
fn parse_unix(s: &str) -> Option<(i128, Unit)> {
    parse_unix_as(s, None)
}

/// [`parse_unix`] in a given unit (None: detected by size). Too large a number saturates, which
/// then reads as out of range.
fn parse_unix_as(s: &str, force: Option<Unit>) -> Option<(i128, Unit)> {
    let s: String = s.chars().filter(|c| *c != '_').collect();
    let (neg, body) = match s.strip_prefix('-') {
        Some(b) => (true, b),
        None => (false, s.strip_prefix('+').unwrap_or(&s)),
    };
    let (int, frac) = match body.split_once('.') {
        Some((i, f)) => (i, f),
        None => (body, ""),
    };
    if int.is_empty() || !int.bytes().all(|b| b.is_ascii_digit()) || !frac.bytes().all(|b| b.is_ascii_digit()) || int.len() > 80 {
        return None;
    }
    // Past u128 the value saturates, so a huge number reads as out of range, not as a bad format.
    let iv: u128 = int.parse().unwrap_or(u128::MAX);
    let unit = force.unwrap_or_else(|| detect_unit(iv));
    let un = unit.nanos();
    let mut ns = i128::try_from(iv).unwrap_or(i128::MAX).saturating_mul(un);
    // The fraction is a fraction of the unit; digits past a nanosecond are dropped.
    let mut scale = un;
    for d in frac.bytes() {
        scale /= 10;
        if scale == 0 {
            break;
        }
        ns = ns.saturating_add((d - b'0') as i128 * scale);
    }
    Some((if neg { -ns } else { ns }, unit))
}

/// An 8-digit date such as "20240501" (years 1900–2199), which reads better as a date than as
/// Unix seconds in 1970.
fn compact_date(s: &str) -> Option<NaiveDate> {
    if s.len() != 8 || !s.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    NaiveDate::parse_from_str(s, "%Y%m%d").ok().filter(|d| (1900..=2199).contains(&d.year()))
}

/// Whether the input is a bare number, which can be read in a chosen Unix unit.
pub fn is_bare_number(s: &str) -> bool {
    parse_unix(unquote(s).trim_end_matches(',')).is_some()
}

/// A bare number read in each Unix unit: the moment it names, or None when that is out of range.
/// Empty when the input is not a bare number.
pub fn unit_readings(s: &str) -> Vec<(Unit, Option<DateTime<Utc>>)> {
    let s = unquote(s).trim_end_matches(',');
    if parse_unix(s).is_none() {
        return Vec::new();
    }
    [Unit::Seconds, Unit::Millis, Unit::Micros, Unit::Nanos]
        .into_iter()
        .map(|u| (u, parse_unix_as(s, Some(u)).and_then(|(ns, _)| from_nanos(ns)).filter(|d| in_range(*d))))
        .collect()
}

const NAIVE_FORMATS: [&str; 8] = ["%Y-%m-%dT%H:%M:%S%.f", "%Y-%m-%d %H:%M:%S%.f", "%Y-%m-%dT%H:%M", "%Y-%m-%d %H:%M", "%Y/%m/%d %H:%M:%S%.f", "%Y/%m/%d %H:%M", "%d/%m/%Y %H:%M:%S%.f", "%d/%m/%Y %H:%M"];
const DATE_FORMATS: [&str; 4] = ["%Y-%m-%d", "%Y/%m/%d", "%d/%m/%Y", "%Y%m%d"];
const OFFSET_FORMATS: [&str; 10] = ["%Y-%m-%dT%H:%M:%S%.f%:z", "%Y-%m-%d %H:%M%:z", "%Y-%m-%d %H:%M:%S%.f%:z", "%Y-%m-%d %H:%M:%S%.f %:z", "%Y-%m-%dT%H:%M%:z", "%Y-%m-%dT%H:%M:%S%.f%z", "%Y-%m-%d %H:%M:%S%.f %z", "%d/%b/%Y:%H:%M:%S %z", "%Y-%m-%d %H:%M:%S%.f%#z", "%Y-%m-%dT%H:%M:%S%.f%#z"];

/// The text without the quotes or brackets around it, as pasted from JSON, code or a log:
/// `"2024-05-01T10:00:00Z",`, `'…'`, `[01/May/2024:10:00:00 +0700]`.
pub fn unquote(s: &str) -> &str {
    let s = s.trim();
    let b = s.trim_end_matches([',', ';']).trim_end();
    for (open, close) in [('"', '"'), ('\'', '\''), ('`', '`'), ('[', ']')] {
        if let Some(x) = b.strip_prefix(open).and_then(|x| x.strip_suffix(close)) {
            return x.trim();
        }
    }
    s
}

/// Reads a timestamp in any of the supported forms. Naive date / times are read in `zone`.
pub fn parse_instant(input: &str, now: DateTime<Utc>, zone: Zone) -> Result<(DateTime<Utc>, Source), &'static str> {
    parse_instant_as(input, now, zone, None)
}

/// [`parse_instant`] with a bare number read in `unit` (None: its unit is detected by size, and
/// an 8-digit "20240501" is a date).
pub fn parse_instant_as(input: &str, now: DateTime<Utc>, zone: Zone, unit: Option<Unit>) -> Result<(DateTime<Utc>, Source), &'static str> {
    let r = parse_instant_any(input, now, zone, unit)?;
    if in_range(r.0) { Ok(r) } else { Err("range") }
}

/// Whether a moment is in years 1 to 9999 (UTC): the range every output here can show, and
/// far enough from chrono's limits that moving it by a time zone cannot overflow.
pub fn in_range(d: DateTime<Utc>) -> bool {
    (1..=9999).contains(&d.year())
}

/// `parse_instant` without the year range check.
fn parse_instant_any(input: &str, now: DateTime<Utc>, zone: Zone, unit: Option<Unit>) -> Result<(DateTime<Utc>, Source), &'static str> {
    // "1700000000," is a line of JSON.
    let s = unquote(input).trim_end_matches(',').trim_end();
    if s.is_empty() {
        return Err("empty");
    }
    let low = s.to_lowercase();
    if matches!(low.as_str(), "now" | "bây giờ" | "bay gio") {
        return Ok((now, Source::Now));
    }
    // GNU date's "@1700000000" and Discord's "<t:1700000000:R>": Unix seconds.
    let secs = s.strip_prefix('@').or_else(|| s.strip_prefix("<t:").and_then(|b| b.strip_suffix('>')).map(|b| b.split(':').next().unwrap_or(b)));
    if let Some(n) = secs {
        let (ns, unit) = parse_unix_as(n.trim(), Some(Unit::Seconds)).ok_or("format")?;
        return from_nanos(ns).map(|d| (d, Source::Unix(unit))).ok_or("range");
    }
    if let (None, Some(d)) = (unit, compact_date(s)) {
        return from_naive(d.and_time(NaiveTime::MIN), zone).map(|d| (d, Source::Naive)).ok_or("gap");
    }
    if let Some((ns, unit)) = parse_unix_as(s, unit) {
        return from_nanos(ns).map(|d| (d, Source::Unix(unit))).ok_or("range");
    }
    if let Some(r) = id_time(s) {
        return r.map(|(d, k)| (d, Source::Id(k)));
    }
    if let Ok(d) = DateTime::parse_from_rfc3339(s) {
        return Ok((d.with_timezone(&Utc), Source::Iso));
    }
    // "…Z" without seconds, "…+0700", "… +07:00", "… UTC" / "… GMT", PostgreSQL's "…+00".
    let zfix = if s.ends_with('Z') || s.ends_with('z') {
        format!("{}+00:00", &s[..s.len() - 1])
    } else if let Some(b) = s.strip_suffix(" UTC").or_else(|| s.strip_suffix(" GMT")) {
        format!("{}+00:00", b.trim_end())
    } else {
        s.to_string()
    };
    for f in OFFSET_FORMATS {
        if let Ok(d) = DateTime::parse_from_str(&zfix, f) {
            return Ok((d.with_timezone(&Utc), Source::Iso));
        }
    }
    if let Ok(d) = DateTime::parse_from_rfc2822(s) {
        return Ok((d.with_timezone(&Utc), Source::Rfc2822));
    }
    for f in NAIVE_FORMATS {
        if let Ok(n) = NaiveDateTime::parse_from_str(s, f) {
            return from_naive(n, zone).map(|d| (d, Source::Naive)).ok_or("gap");
        }
    }
    for f in DATE_FORMATS {
        if let Ok(d) = NaiveDate::parse_from_str(s, f) {
            return from_naive(d.and_time(NaiveTime::MIN), zone).map(|d| (d, Source::Naive)).ok_or("gap");
        }
    }
    for f in WORD_FORMATS {
        if let Ok(n) = NaiveDateTime::parse_from_str(s, f) {
            return from_naive(n, zone).map(|d| (d, Source::Naive)).ok_or("gap");
        }
    }
    for f in WORD_DATES {
        if let Ok(d) = NaiveDate::parse_from_str(s, f) {
            return from_naive(d.and_time(NaiveTime::MIN), zone).map(|d| (d, Source::Naive)).ok_or("gap");
        }
    }
    if let Some(d) = parse_relative(s, now, zone) {
        return Ok((d, Source::Relative));
    }
    // A bare time that today's clock change skips.
    if bare_time(&low).is_some() {
        return Err("gap");
    }
    // JavaScript's Date.toString(), with or without the zone name in brackets.
    let js = match s.rfind(" (") {
        Some(i) if s.ends_with(')') => &s[..i],
        _ => s,
    };
    if let Ok(d) = DateTime::parse_from_str(js.trim_end(), "%a %b %d %Y %H:%M:%S GMT%z") {
        return Ok((d.with_timezone(&Utc), Source::JsDate));
    }
    // Log lines (Python logging, log4j) write the milliseconds after a comma: "10:00:00,123".
    if let Some((a, b)) = s.rsplit_once(',') {
        let t = a.as_bytes();
        let clock = t.len() >= 3 && t[t.len() - 3] == b':' && t[t.len() - 2..].iter().all(u8::is_ascii_digit);
        if clock && (1..=9).contains(&b.len()) && b.bytes().all(|c| c.is_ascii_digit()) {
            return parse_instant_any(&format!("{a}.{b}"), now, zone, unit);
        }
    }
    Err("format")
}

/// The most timestamps read from one pasted list.
const LIST_MAX: usize = 1000;

/// How many of the words at the start of `w` (ranges in `s`) make one timestamp: "2024-05-01
/// 10:00:00", with milliseconds after a comma and an offset or UTC, holds spaces; all else is one word.
fn moment_words(s: &str, w: &[(usize, usize)]) -> usize {
    let word = |k: usize| w.get(k).map_or("", |r| s[r.0..r.1].trim_matches(|c: char| matches!(c, '"' | '\'' | '`')));
    let gap = |k: usize| w.get(k).map_or("", |r| &s[w[k - 1].1..r.0]);
    let blank = |k: usize| !gap(k).is_empty() && gap(k).trim().is_empty();
    let digits = |x: &str| x.bytes().filter(u8::is_ascii_digit).count();
    let date = word(0).len() == 10 && digits(word(0)) == 8 && word(0).contains(['-', '/']);
    if !(date && blank(1) && word(1).starts_with(|c: char| c.is_ascii_digit()) && word(1).contains(':')) {
        return 1;
    }
    let mut n = 2;
    if gap(n) == "," && word(n).len() == 3 && digits(word(n)) == 3 {
        n += 1;
    }
    let z = word(n);
    let offset = z.starts_with(['+', '-']) && digits(z) == 4 && matches!(z.len(), 5 | 6);
    if blank(n) && (offset || matches!(z, "UTC" | "GMT")) {
        n += 1;
    }
    n
}

/// Several timestamps in one input, separated by spaces, commas or semicolons, each with its
/// moment (None: unreadable, such as a NULL or the column's name). Empty unless two or more, and
/// more than half of them, can be read; at most [`LIST_MAX`] are taken.
pub fn instant_list(s: &str, now: DateTime<Utc>, zone: Zone) -> Vec<(&str, Option<DateTime<Utc>>)> {
    // Cheap and sure first: one timestamp with spaces in it is not a list.
    if !s.trim().contains([' ', '\t', '\n', ',', ';']) || parse_instant(s, now, zone).is_ok() {
        return Vec::new();
    }
    let mut out = Vec::new();
    let mut words: Vec<(usize, usize)> = Vec::new();
    let mut start = None;
    for (i, c) in s.char_indices().chain([(s.len(), ' ')]) {
        if !(c.is_whitespace() || matches!(c, ',' | ';' | '[' | ']')) {
            start = start.or(Some(i));
        } else if let Some(a) = start.take() {
            words.push((a, i));
        }
        // A timestamp has four words at most.
        if words.len() >= 4 * LIST_MAX {
            break;
        }
    }
    let mut i = 0;
    while i < words.len() && out.len() < LIST_MAX {
        let n = moment_words(s, &words[i..]);
        let tok = unquote(&s[words[i].0..words[i + n - 1].1]);
        i += n;
        if tok.is_empty() {
            continue;
        }
        // An id (24 characters or more) may hold few digits; else a short number is a piece of a date ("1 May 2024"), not a moment.
        let digits = tok.bytes().filter(u8::is_ascii_digit).count();
        let whole = tok.len() >= 24 || digits >= 8;
        out.push((tok, if whole { parse_instant(tok, now, zone).ok().map(|x| x.0) } else { None }));
    }
    let good = out.iter().filter(|x| x.1.is_some()).count();
    if good < 2 || good * 2 <= out.len() { Vec::new() } else { out }
}

/// "+5m 3s", "−2h", "0s": the time since the line before.
fn signed_span(ms: i64) -> String {
    let s = compact_span(ms);
    if ms > 0 {
        format!("+{s}")
    } else {
        s.replacen('-', "−", 1)
    }
}

/// The creation time inside an id: UUID v1 / v6 / v7 (with or without dashes, braces or
/// "urn:uuid:"), ULID, MongoDB ObjectId. None when the text is no such id; Err("uuid") for a UUID
/// of a version without a time.
fn id_time(s: &str) -> Option<Result<(DateTime<Utc>, IdKind), &'static str>> {
    // Everything below indexes bytes.
    if !s.is_ascii() {
        return None;
    }
    let body = s.strip_prefix("urn:uuid:").unwrap_or(s);
    let body = body.strip_prefix('{').and_then(|b| b.strip_suffix('}')).unwrap_or(body);
    let b = body.as_bytes();
    let hex = if b.len() == 36 && [8, 13, 18, 23].iter().all(|&i| b[i] == b'-') { body.replace('-', "") } else { body.to_string() };
    let is_hex = hex.bytes().all(|c| c.is_ascii_hexdigit());
    if hex.len() == 32 && is_hex {
        let v = u128::from_str_radix(&hex, 16).ok()?;
        // 100 ns ticks since 1582-10-15, the start of the Gregorian calendar.
        let gregorian = |ticks: u128| from_nanos((ticks as i128 - 0x01b2_1dd2_1381_4000) * 100);
        let (low, mid, high) = (v >> 96, v >> 80 & 0xffff, v >> 64 & 0xfff);
        let version = (v >> 76 & 0xf) as u8;
        let when = match version {
            _ if v >> 62 & 3 != 2 => None,
            1 => gregorian(high << 48 | mid << 32 | low),
            6 => gregorian(low << 28 | mid << 12 | high),
            7 => from_nanos((v >> 80) as i128 * 1_000_000),
            _ => None,
        };
        return Some(when.map(|d| (d, IdKind::Uuid(version))).ok_or("uuid"));
    }
    if s.len() == 24 && is_hex {
        let secs = i64::from_str_radix(&s[..8], 16).ok()?;
        return Some(DateTime::from_timestamp(secs, 0).map(|d| (d, IdKind::ObjectId)).ok_or("range"));
    }
    // ULID: 26 Crockford base-32 digits (no I, L, O, U), the first ten are milliseconds in 48 bits.
    if s.len() == 26 && s.as_bytes()[0] <= b'7' {
        let mut ms = 0i128;
        for (i, c) in s.bytes().enumerate() {
            let d = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ".iter().position(|x| *x == c.to_ascii_uppercase())?;
            if i < 10 {
                ms = ms * 32 + d as i128;
            }
        }
        return Some(from_nanos(ms * 1_000_000).map(|d| (d, IdKind::Ulid)).ok_or("range"));
    }
    None
}

/// The message for a parse error.
pub fn parse_error_text(e: &str, en: bool) -> &'static str {
    match (e, en) {
        ("uuid", false) => "UUID này không chứa thời gian (chỉ UUID v1, v6 và v7 có).",
        ("uuid", true) => "This UUID holds no time (only UUID v1, v6 and v7 do).",
        ("range", false) => "Ngoài khoảng hỗ trợ: chỉ đọc được năm 1 đến 9999.",
        ("range", true) => "Out of range: only years 1 to 9999 are supported.",
        ("gap", false) => "Giờ này không tồn tại trong múi giờ đã chọn (đổi giờ mùa hè).",
        ("gap", true) => "This time does not exist in the chosen zone (daylight saving change).",
        (_, false) => "Không nhận dạng được. Dùng số Unix, ISO 8601 (2024-05-01T10:00:00Z), RFC 2822, 2024-05-01 10:00, 1 May 2024 hoặc tương đối (3 ngày trước, hôm qua, +2h).",
        (_, true) => "Not recognised. Use a Unix number, ISO 8601 (2024-05-01T10:00:00Z), RFC 2822, 2024-05-01 10:00, 1 May 2024 or relative (3 days ago, yesterday, +2h).",
    }
}

const WEEKDAYS_VI: [&str; 7] = ["Thứ Hai", "Thứ Ba", "Thứ Tư", "Thứ Năm", "Thứ Sáu", "Thứ Bảy", "Chủ Nhật"];
const WEEKDAYS_EN: [&str; 7] = ["Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday", "Sunday"];
const MONTHS_EN: [&str; 12] = ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"];

pub fn weekday_name(w: Weekday, en: bool) -> &'static str {
    let i = w.num_days_from_monday() as usize;
    if en { WEEKDAYS_EN[i] } else { WEEKDAYS_VI[i] }
}

/// "Thứ Sáu, 12/12/2026 14:03:05" / "Friday, 2026-12-12 14:03:05" (with ".123" when there are
/// milliseconds).
pub fn human(d: &DateTime<FixedOffset>, en: bool) -> String {
    let ms = d.timestamp_subsec_millis();
    let frac = if d.timestamp_subsec_nanos() == 0 { String::new() } else { format!(".{ms:03}") };
    let day = weekday_name(d.weekday(), en);
    if en {
        format!("{day}, {} {}{frac}", d.format("%Y-%m-%d"), d.format("%H:%M:%S"))
    } else {
        format!("{day}, {} {}{frac}", d.format("%d/%m/%Y"), d.format("%H:%M:%S"))
    }
}

fn plural(n: i64, one: &str, many: &str) -> String {
    if n == 1 { format!("1 {one}") } else { format!("{n} {many}") }
}

/// "3 giờ trước" / "3 hours ago", "2 ngày nữa" / "in 2 days". `delta` is then − now, in seconds.
pub fn relative(delta: i64, en: bool) -> String {
    let a = delta.unsigned_abs() as i64;
    if a < 5 {
        return if en { "just now".into() } else { "vừa xong".into() };
    }
    let (n, vi, one, many) = if a < 60 {
        (a, "giây", "second", "seconds")
    } else if a < 3600 {
        (a / 60, "phút", "minute", "minutes")
    } else if a < 86_400 {
        (a / 3600, "giờ", "hour", "hours")
    } else if a < 30 * 86_400 {
        (a / 86_400, "ngày", "day", "days")
    } else if a < 365 * 86_400 {
        (a / (30 * 86_400), "tháng", "month", "months")
    } else {
        (a / (365 * 86_400), "năm", "year", "years")
    };
    match (delta < 0, en) {
        (true, true) => format!("{} ago", plural(n, one, many)),
        (false, true) => format!("in {}", plural(n, one, many)),
        (true, false) => format!("{n} {vi} trước"),
        (false, false) => format!("{n} {vi} nữa"),
    }
}

/// [`relative`] with the next smaller unit from an hour to a month away, so runs 15 minutes apart
/// do not all read "in 1 hour": "1 giờ 22 phút nữa" / "in 2 days 3 hours".
pub fn relative_fine(delta: i64, en: bool) -> String {
    let a = delta.unsigned_abs() as i64;
    let (secs, vi, one, many) = if (3600..86_400).contains(&a) {
        (60, "phút", "minute", "minutes")
    } else if (86_400..30 * 86_400).contains(&a) {
        (3600, "giờ", "hour", "hours")
    } else {
        return relative(delta, en);
    };
    let big = if a < 86_400 { 3600 } else { 86_400 };
    let (n, m) = (a / big, a % big / secs);
    if m == 0 {
        return relative(delta, en);
    }
    let (bvi, bone, bmany) = if big == 3600 { ("giờ", "hour", "hours") } else { ("ngày", "day", "days") };
    match (delta < 0, en) {
        (true, true) => format!("{} {} ago", plural(n, bone, bmany), plural(m, one, many)),
        (false, true) => format!("in {} {}", plural(n, bone, bmany), plural(m, one, many)),
        (true, false) => format!("{n} {bvi} {m} {vi} trước"),
        (false, false) => format!("{n} {bvi} {m} {vi} nữa"),
    }
}

/// A span of seconds in words: "2 ngày 3 giờ 4 phút 5 giây" / "2 days 3 hours 4 minutes 5 seconds".
pub fn span_words(secs: i64, en: bool) -> String {
    let a = secs.unsigned_abs() as i64;
    let parts = [(a / 86_400, "ngày", "day", "days"), (a % 86_400 / 3600, "giờ", "hour", "hours"), (a % 3600 / 60, "phút", "minute", "minutes"), (a % 60, "giây", "second", "seconds")];
    let mut out: Vec<String> = parts.iter().filter(|p| p.0 > 0).map(|&(n, vi, one, many)| if en { plural(n, one, many) } else { format!("{n} {vi}") }).collect();
    if out.is_empty() {
        out.push(if en { "0 seconds".into() } else { "0 giây".into() });
    }
    let s = out.join(" ");
    if secs < 0 { format!("−{s}") } else { s }
}

/// [`span_words`] of milliseconds: "1 second 500 ms" (whole seconds said "0 seconds" for 0.5 s).
pub fn span_words_ms(ms: i64, en: bool) -> String {
    let frac = ms.unsigned_abs() % 1000;
    if frac == 0 {
        return span_words(ms / 1000, en);
    }
    if ms.unsigned_abs() < 1000 {
        return format!("{}{frac} ms", if ms < 0 { "−" } else { "" });
    }
    format!("{} {frac} ms", span_words(ms / 1000, en))
}

/// The calendar difference between two wall-clock times (a ≤ b): whole months, then the rest.
pub fn calendar_diff(a: NaiveDateTime, b: NaiveDateTime) -> (i64, i64, TimeDelta) {
    let (a, b) = if a <= b { (a, b) } else { (b, a) };
    let mut months = (b.year() as i64 - a.year() as i64) * 12 + b.month() as i64 - a.month() as i64;
    let add = |m: i64| a.checked_add_months(Months::new(m.max(0) as u32));
    while months > 0 && add(months).is_none_or(|x| x > b) {
        months -= 1;
    }
    let base = add(months.max(0)).unwrap_or(a);
    (months.max(0) / 12, months.max(0) % 12, b - base)
}

/// "1 năm 2 tháng 3 ngày 04:05:06" / "1 year 2 months 3 days 04:05:06".
pub fn calendar_words(a: NaiveDateTime, b: NaiveDateTime, en: bool) -> String {
    let (y, m, rest) = calendar_diff(a, b);
    let s = rest.num_seconds();
    let d = s / 86_400;
    let mut out = Vec::new();
    for (n, vi, one, many) in [(y, "năm", "year", "years"), (m, "tháng", "month", "months"), (d, "ngày", "day", "days")] {
        if n > 0 {
            out.push(if en { plural(n, one, many) } else { format!("{n} {vi}") });
        }
    }
    let ms = rest.subsec_millis();
    let frac = if ms > 0 { format!(".{ms:03}") } else { String::new() };
    out.push(format!("{:02}:{:02}:{:02}{frac}", s % 86_400 / 3600, s % 3600 / 60, s % 60));
    out.join(" ")
}

/// Weekdays (Monday to Friday) from date a up to but not including date b.
pub fn business_days(a: NaiveDate, b: NaiveDate) -> i64 {
    let (a, b) = if a <= b { (a, b) } else { (b, a) };
    let days = (b - a).num_days();
    let mut n = days / 7 * 5;
    let start = a.weekday().num_days_from_monday() as i64;
    for i in 0..days % 7 {
        if (start + i) % 7 < 5 {
            n += 1;
        }
    }
    n
}

/// Two dates in order as a half-open span for counting days; `incl` takes the later day in.
pub fn day_span(a: NaiveDate, b: NaiveDate, incl: bool) -> (NaiveDate, NaiveDate) {
    let (a, b) = if a <= b { (a, b) } else { (b, a) };
    (a, if incl { b.succ_opt().unwrap_or(b) } else { b })
}

/// One term of a duration: an amount of a unit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DurUnit {
    Year,
    Month,
    Week,
    Day,
    Hour,
    Minute,
    Second,
    Milli,
}

fn dur_unit(name: &str) -> Option<DurUnit> {
    Some(match name.to_lowercase().as_str() {
        "y" | "yr" | "yrs" | "year" | "years" | "năm" | "nam" => DurUnit::Year,
        "mo" | "mon" | "month" | "months" | "tháng" | "thang" | "th" => DurUnit::Month,
        "w" | "wk" | "week" | "weeks" | "tuần" | "tuan" => DurUnit::Week,
        "d" | "day" | "days" | "ngày" | "ngay" => DurUnit::Day,
        "h" | "hr" | "hrs" | "hour" | "hours" | "giờ" | "gio" => DurUnit::Hour,
        "m" | "min" | "mins" | "minute" | "minutes" | "phút" | "phut" | "p" => DurUnit::Minute,
        "s" | "sec" | "secs" | "second" | "seconds" | "giây" | "giay" => DurUnit::Second,
        "ms" | "millis" | "millisecond" | "milliseconds" => DurUnit::Milli,
        _ => return None,
    })
}

/// Adds one read term: `int` of `u`, and a decimal part ("1.5h") as exact milliseconds. None for a
/// decimal year or month, which has no exact length.
fn push_term(out: &mut Vec<(i64, DurUnit)>, int: &str, frac: Option<&str>, u: DurUnit, sign: i64) -> Option<()> {
    let n: i64 = int.parse().ok()?;
    out.push((n * sign, u));
    let Some(f) = frac else { return Some(()) };
    let k: i64 = match u {
        DurUnit::Year | DurUnit::Month => return None,
        DurUnit::Week => 604_800_000,
        DurUnit::Day => 86_400_000,
        DurUnit::Hour => 3_600_000,
        DurUnit::Minute => 60_000,
        DurUnit::Second => 1000,
        DurUnit::Milli => 1,
    };
    // Nine digits are far below a millisecond even of a week.
    let f = &f[..f.len().min(9)];
    let (v, scale) = (f.parse::<i64>().ok()?, 10i64.pow(f.len() as u32));
    let ms = (v * k + scale / 2) / scale;
    if ms > 0 {
        out.push((ms * sign, DurUnit::Milli));
    }
    Some(())
}

/// Reads "1.5h", "PT1.5S", "1y 2mo 3w 4d 5h 6m 7s 8ms", "-90m", "2 ngày 3 giờ" or ISO 8601 "P1Y2M3DT4H5M6S" / "PT90M" / "P2W".
pub fn parse_duration(s: &str) -> Option<Vec<(i64, DurUnit)>> {
    let s = s.trim();
    let (neg, body) = match s.strip_prefix('-') {
        Some(b) => (true, b.trim_start()),
        None => (false, s.strip_prefix('+').unwrap_or(s).trim_start()),
    };
    let sign = if neg { -1 } else { 1 };
    let up = body.to_uppercase();
    if up.starts_with('P') && up.len() > 1 && up.is_ascii() {
        let mut out = Vec::new();
        let mut num = String::new();
        // The digits after a decimal point (ISO 8601 allows a comma too).
        let mut frac: Option<String> = None;
        let mut time = false;
        for c in up[1..].chars() {
            match c {
                'T' if num.is_empty() => time = true,
                '0'..='9' => frac.as_mut().unwrap_or(&mut num).push(c),
                '.' | ',' if frac.is_none() && !num.is_empty() => frac = Some(String::new()),
                _ => {
                    let u = match (c, time) {
                        ('Y', false) => DurUnit::Year,
                        ('M', false) => DurUnit::Month,
                        ('W', false) => DurUnit::Week,
                        ('D', false) => DurUnit::Day,
                        ('H', true) => DurUnit::Hour,
                        ('M', true) => DurUnit::Minute,
                        ('S', true) => DurUnit::Second,
                        _ => return None,
                    };
                    push_term(&mut out, &num, frac.take().as_deref(), u, sign)?;
                    num.clear();
                }
            }
        }
        return (num.is_empty() && !out.is_empty()).then_some(out);
    }
    let mut out = Vec::new();
    let chars: Vec<char> = body.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        if chars[i].is_whitespace() || chars[i] == ',' {
            i += 1;
            continue;
        }
        // A term's own sign counts by itself ("-1d -2h" is 26 hours back, "-1d +2h" 22); one
        // without takes the sign in front of it all ("-1d 2h").
        let mut term_sign = sign;
        if chars[i] == '-' || chars[i] == '+' {
            if neg && out.is_empty() {
                // "--1d", "-+1d"
                return None;
            }
            term_sign = if chars[i] == '-' { -1 } else { 1 };
            i += 1;
        }
        let st = i;
        while i < chars.len() && chars[i].is_ascii_digit() {
            i += 1;
        }
        if st == i {
            return None;
        }
        let int: String = chars[st..i].iter().collect();
        let mut frac = None;
        if i + 1 < chars.len() && chars[i] == '.' && chars[i + 1].is_ascii_digit() {
            let fs = i + 1;
            i = fs;
            while i < chars.len() && chars[i].is_ascii_digit() {
                i += 1;
            }
            frac = Some(chars[fs..i].iter().collect::<String>());
        }
        while i < chars.len() && chars[i].is_whitespace() {
            i += 1;
        }
        let us = i;
        while i < chars.len() && chars[i].is_alphabetic() {
            i += 1;
        }
        let u = dur_unit(&chars[us..i].iter().collect::<String>())?;
        push_term(&mut out, &int, frac.as_deref(), u, term_sign)?;
    }
    (!out.is_empty()).then_some(out)
}

/// Adds a duration: years, months, weeks and days on the wall clock of `zone` (31 Jan + 1 month =
/// 28/29 Feb; 10:00 + 1 day is 10:00 the next day even across a daylight saving change), then
/// hours, minutes and seconds as exact time (as ISO 8601 / Temporal do).
pub fn add_duration(t: DateTime<Utc>, terms: &[(i64, DurUnit)], zone: Zone, negate: bool) -> Option<DateTime<Utc>> {
    let sg = if negate { -1 } else { 1 };
    let mut months: i64 = 0;
    let mut days: i64 = 0;
    let mut ms: i64 = 0;
    for &(n, u) in terms {
        let n = n.checked_mul(sg)?;
        match u {
            DurUnit::Year => months = months.checked_add(n.checked_mul(12)?)?,
            DurUnit::Month => months = months.checked_add(n)?,
            DurUnit::Week => days = days.checked_add(n.checked_mul(7)?)?,
            DurUnit::Day => days = days.checked_add(n)?,
            DurUnit::Hour => ms = ms.checked_add(n.checked_mul(3_600_000)?)?,
            DurUnit::Minute => ms = ms.checked_add(n.checked_mul(60_000)?)?,
            DurUnit::Second => ms = ms.checked_add(n.checked_mul(1000)?)?,
            DurUnit::Milli => ms = ms.checked_add(n)?,
        }
    }
    let mut t = t;
    if months != 0 || days != 0 {
        let wall = in_zone(t, zone).naive_local();
        let m = Months::new(u32::try_from(months.unsigned_abs()).ok()?);
        let moved = if months >= 0 { wall.checked_add_months(m)? } else { wall.checked_sub_months(m)? };
        let moved = moved.checked_add_signed(TimeDelta::try_days(days)?)?;
        // The zone is asked again: a wall time skipped by a clock change moves an hour on.
        t = from_naive(moved, zone).or_else(|| from_naive(moved.checked_add_signed(TimeDelta::hours(1))?, zone))?;
    }
    t.checked_add_signed(TimeDelta::try_milliseconds(ms)?).filter(|d| in_range(*d))
}

// ---------- relative inputs ----------

/// Midnight of the day `days` from today, on the wall clock of `zone`.
fn day_start(now: DateTime<Utc>, zone: Zone, days: i64) -> Option<DateTime<Utc>> {
    let d = in_zone(now, zone).date_naive().checked_add_signed(TimeDelta::try_days(days)?)?;
    from_naive(d.and_time(NaiveTime::MIN), zone).or_else(|| from_naive(d.and_hms_opt(1, 0, 0)?, zone))
}

/// "14:30", "14:30:15", "2:30 pm".
fn bare_time(s: &str) -> Option<NaiveTime> {
    ["%H:%M:%S", "%H:%M", "%I:%M:%S %p", "%I:%M %p"].iter().find_map(|f| NaiveTime::parse_from_str(s, f).ok())
}

/// "today", "yesterday", "tomorrow" (and the Vietnamese words), "3 days ago", "2 giờ trước",
/// "in 2h", "1 tuần nữa", "sau 3 ngày", "+1d", "-90m", "now + 2h", "now-1w"; also a bare time
/// "14:30" or "14:30:15" (today, in `zone`).
pub fn parse_relative(s: &str, now: DateTime<Utc>, zone: Zone) -> Option<DateTime<Utc>> {
    let low = s.trim().to_lowercase();
    let low = low.as_str();
    match low {
        "today" | "hôm nay" | "hom nay" => return day_start(now, zone, 0),
        "yesterday" | "hôm qua" | "hom qua" => return day_start(now, zone, -1),
        "tomorrow" | "ngày mai" | "ngay mai" => return day_start(now, zone, 1),
        "ngày kia" | "ngay kia" => return day_start(now, zone, 2),
        "hôm kia" | "hom kia" => return day_start(now, zone, -2),
        _ => {}
    }
    if let Some(tm) = bare_time(low) {
        return from_naive(in_zone(now, zone).date_naive().and_time(tm), zone);
    }
    let (body, back) = if let Some(b) = low.strip_suffix(" ago") {
        (b, true)
    } else if let Some(b) = low.strip_suffix(" trước").or_else(|| low.strip_suffix(" truoc")) {
        (b, true)
    } else if let Some(b) = low.strip_prefix("in ").or_else(|| low.strip_prefix("sau ")) {
        (b, false)
    } else if let Some(b) = low.strip_suffix(" nữa").or_else(|| low.strip_suffix(" nua")).or_else(|| low.strip_suffix(" later")) {
        (b, false)
    } else if let Some(b) = low.strip_prefix("now").or_else(|| low.strip_prefix("bây giờ")) {
        let b = b.trim_start();
        if !(b.starts_with('+') || b.starts_with('-')) {
            return None;
        }
        (b, false)
    } else if low.starts_with('+') || low.starts_with('-') {
        (low, false)
    } else {
        return None;
    };
    let terms = parse_duration(body)?;
    add_duration(now, &terms, zone, back)
}

/// More written-out date forms, tried after the ISO ones: "1 May 2024", "May 1, 2024 10:00",
/// "01.05.2024", "01-05-2024 10:00:00".
const WORD_FORMATS: [&str; 15] = ["%Y-%m-%d %I:%M:%S %p", "%Y-%m-%d %I:%M %p", "%b %d, %Y %I:%M:%S %p", "%b %d, %Y %I:%M %p", "%d %b %Y %H:%M:%S", "%d %b %Y %H:%M", "%b %d, %Y %H:%M:%S", "%b %d, %Y %H:%M", "%b %d %Y %H:%M:%S", "%d.%m.%Y %H:%M:%S", "%d.%m.%Y %H:%M", "%d-%m-%Y %H:%M:%S", "%d-%m-%Y %H:%M", "%d %B %Y %H:%M", "%B %d, %Y %H:%M"];
const WORD_DATES: [&str; 7] = ["%d %b %Y", "%b %d, %Y", "%b %d %Y", "%d %B %Y", "%B %d, %Y", "%d.%m.%Y", "%d-%m-%Y"];

// ---------- world clock ----------

/// The daylight saving rule of a city (no tz database: the rules in use since 2007).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dst {
    None,
    /// European Union and UK: last Sunday of March 01:00 UTC to last Sunday of October 01:00 UTC.
    Eu,
    /// USA and Canada: second Sunday of March 02:00 to first Sunday of November 02:00.
    Us,
    /// British Columbia: the US rule until 8 March 2026, daylight time all year since then.
    Bc,
    /// South-east Australia: first Sunday of October to first Sunday of April, 02:00 standard.
    AuSouth,
    /// New Zealand: last Sunday of September to first Sunday of April, 02:00 standard.
    Nz,
}

#[derive(Debug)]
pub struct City {
    pub id: &'static str,
    pub vi: &'static str,
    pub en: &'static str,
    /// Standard offset, minutes east of UTC.
    pub std: i32,
    pub dst: Dst,
}

const fn city(id: &'static str, vi: &'static str, en: &'static str, std: i32, dst: Dst) -> City {
    City { id, vi, en, std, dst }
}

pub const CITIES: &[City] = &[
    city("hanoi", "Hà Nội / TP.HCM", "Hanoi / Ho Chi Minh City", 420, Dst::None),
    city("bangkok", "Bangkok", "Bangkok", 420, Dst::None),
    city("jakarta", "Jakarta", "Jakarta", 420, Dst::None),
    city("singapore", "Singapore", "Singapore", 480, Dst::None),
    city("kualalumpur", "Kuala Lumpur", "Kuala Lumpur", 480, Dst::None),
    city("manila", "Manila", "Manila", 480, Dst::None),
    city("beijing", "Bắc Kinh / Thượng Hải", "Beijing / Shanghai", 480, Dst::None),
    city("hongkong", "Hồng Kông", "Hong Kong", 480, Dst::None),
    city("taipei", "Đài Bắc", "Taipei", 480, Dst::None),
    city("seoul", "Seoul", "Seoul", 540, Dst::None),
    city("tokyo", "Tokyo", "Tokyo", 540, Dst::None),
    city("sydney", "Sydney", "Sydney", 600, Dst::AuSouth),
    city("melbourne", "Melbourne", "Melbourne", 600, Dst::AuSouth),
    city("auckland", "Auckland", "Auckland", 720, Dst::Nz),
    city("delhi", "New Delhi / Mumbai", "New Delhi / Mumbai", 330, Dst::None),
    city("dubai", "Dubai", "Dubai", 240, Dst::None),
    city("moscow", "Moskva", "Moscow", 180, Dst::None),
    city("istanbul", "Istanbul", "Istanbul", 180, Dst::None),
    city("utc", "UTC", "UTC", 0, Dst::None),
    city("london", "London", "London", 0, Dst::Eu),
    city("paris", "Paris", "Paris", 60, Dst::Eu),
    city("berlin", "Berlin", "Berlin", 60, Dst::Eu),
    city("amsterdam", "Amsterdam", "Amsterdam", 60, Dst::Eu),
    city("helsinki", "Helsinki", "Helsinki", 120, Dst::Eu),
    city("saopaulo", "São Paulo", "São Paulo", -180, Dst::None),
    city("newyork", "New York", "New York", -300, Dst::Us),
    city("toronto", "Toronto", "Toronto", -300, Dst::Us),
    city("chicago", "Chicago", "Chicago", -360, Dst::Us),
    city("denver", "Denver", "Denver", -420, Dst::Us),
    city("losangeles", "Los Angeles / San Francisco", "Los Angeles / San Francisco", -480, Dst::Us),
    city("phnompenh", "Phnôm Pênh", "Phnom Penh", 420, Dst::None),
    city("vientiane", "Viêng Chăn", "Vientiane", 420, Dst::None),
    city("yangon", "Yangon", "Yangon", 390, Dst::None),
    city("dhaka", "Dhaka", "Dhaka", 360, Dst::None),
    city("kathmandu", "Kathmandu", "Kathmandu", 345, Dst::None),
    city("karachi", "Karachi", "Karachi", 300, Dst::None),
    city("tehran", "Tehran", "Tehran", 210, Dst::None),
    city("riyadh", "Riyadh", "Riyadh", 180, Dst::None),
    city("nairobi", "Nairobi", "Nairobi", 180, Dst::None),
    city("johannesburg", "Johannesburg", "Johannesburg", 120, Dst::None),
    city("lagos", "Lagos", "Lagos", 60, Dst::None),
    city("perth", "Perth", "Perth", 480, Dst::None),
    city("brisbane", "Brisbane", "Brisbane", 600, Dst::None),
    city("athens", "Athens", "Athens", 120, Dst::Eu),
    city("kyiv", "Kyiv", "Kyiv", 120, Dst::Eu),
    city("stockholm", "Stockholm", "Stockholm", 60, Dst::Eu),
    city("warsaw", "Warszawa", "Warsaw", 60, Dst::Eu),
    city("zurich", "Zürich", "Zurich", 60, Dst::Eu),
    city("rome", "Roma", "Rome", 60, Dst::Eu),
    city("madrid", "Madrid", "Madrid", 60, Dst::Eu),
    city("dublin", "Dublin", "Dublin", 0, Dst::Eu),
    city("lisbon", "Lisboa", "Lisbon", 0, Dst::Eu),
    city("buenosaires", "Buenos Aires", "Buenos Aires", -180, Dst::None),
    city("bogota", "Bogotá", "Bogotá", -300, Dst::None),
    city("mexicocity", "Thành phố Mexico", "Mexico City", -360, Dst::None),
    city("phoenix", "Phoenix", "Phoenix", -420, Dst::None),
    city("vancouver", "Vancouver", "Vancouver", -480, Dst::Bc),
    city("anchorage", "Anchorage", "Anchorage", -540, Dst::Us),
    city("honolulu", "Honolulu", "Honolulu", -600, Dst::None),
];

pub fn city_by_id(id: &str) -> Option<&'static City> {
    CITIES.iter().find(|c| c.id == id)
}

/// "+7", "-3:30", "+5:45": an offset as people type it.
fn short_offset(min: i32) -> String {
    let a = min.abs();
    let sign = if min < 0 { '-' } else { '+' };
    if a % 60 == 0 { format!("{sign}{}", a / 60) } else { format!("{sign}{}:{:02}", a / 60, a % 60) }
}

/// Whether a city matches what was typed in the city search: part of its Vietnamese or English
/// name or id (case and Vietnamese marks ignored), or its UTC offset `off` ("+7", "utc+7",
/// "UTC+05:30", "-5").
pub fn city_matches(c: &City, query: &str, off: i32) -> bool {
    let fold = |s: &str| s.chars().map(crate::palette::fold).collect::<String>();
    let q = fold(query.trim());
    if q.is_empty() {
        return true;
    }
    if fold(c.vi).contains(&q) || fold(c.en).contains(&q) || c.id.contains(&q) {
        return true;
    }
    let label = offset_label(off).to_lowercase();
    if q.len() > 4 && label.starts_with(&q) {
        return true;
    }
    let bare = q.trim_start_matches("utc").trim_start_matches("gmt").trim();
    if !(bare.starts_with('+') || bare.starts_with('-')) {
        return false;
    }
    let short = short_offset(off);
    short == bare || short.starts_with(&format!("{bare}:")) || label.trim_start_matches("utc") == bare
}

/// The n-th (1-based) Sunday of a month.
fn nth_sunday(y: i32, m: u32, n: u8) -> Option<NaiveDate> {
    NaiveDate::from_weekday_of_month_opt(y, m, Weekday::Sun, n)
}

fn last_sunday(y: i32, m: u32) -> Option<NaiveDate> {
    nth_sunday(y, m, 5).or_else(|| nth_sunday(y, m, 4))
}

/// Whether daylight saving time is on at `t` for a city with standard offset `std` minutes.
pub fn dst_on(rule: Dst, std: i32, t: DateTime<Utc>) -> bool {
    // Every transition is compared on the standard-time wall clock.
    let Some(wall) = t.naive_utc().checked_add_signed(TimeDelta::minutes(std as i64)) else { return false };
    let y = wall.year();
    let at = |d: Option<NaiveDate>, h: u32| d.and_then(|d| d.and_hms_opt(h, 0, 0));
    let (start, end) = match rule {
        Dst::None => return false,
        Dst::Eu => {
            let shift = TimeDelta::minutes(std as i64);
            (at(last_sunday(y, 3), 1).map(|x| x + shift), at(last_sunday(y, 10), 1).map(|x| x + shift))
        }
        // The autumn change is at 02:00 daylight time, which is 01:00 standard.
        Dst::Bc if y > 2026 => return true,
        Dst::Bc if y == 2026 => return at(nth_sunday(y, 3, 2), 2).is_some_and(|s| wall >= s),
        Dst::Us | Dst::Bc => (at(nth_sunday(y, 3, 2), 2), at(nth_sunday(y, 11, 1), 1)),
        Dst::AuSouth => (at(nth_sunday(y, 10, 1), 2), at(nth_sunday(y, 4, 1), 2)),
        Dst::Nz => (at(last_sunday(y, 9), 2), at(nth_sunday(y, 4, 1), 2)),
    };
    let (Some(start), Some(end)) = (start, end) else { return false };
    if start < end { wall >= start && wall < end } else { wall >= start || wall < end }
}

/// A city's offset at `t`, in minutes east of UTC, and whether that is daylight time.
pub fn city_offset(c: &City, t: DateTime<Utc>) -> (i32, bool) {
    let on = dst_on(c.dst, c.std, t);
    (c.std + if on { 60 } else { 0 }, on)
}

/// Whole days between the calendar date of `a` and that of `b` (−1 for "yesterday").
pub fn day_shift(a: NaiveDate, b: NaiveDate) -> i64 {
    (b - a).num_days()
}

// ---------- Vietnamese lunar calendar and public holidays ----------

/// Julian day number of a Gregorian date.
fn jd(d: NaiveDate) -> i64 {
    d.num_days_from_ce() as i64 + 1_721_425
}

fn from_jd(j: i64) -> Option<NaiveDate> {
    NaiveDate::from_num_days_from_ce_opt(i32::try_from(j - 1_721_425).ok()?)
}

/// The day (Julian day number, local to `tz` hours) of the k-th new moon after 1900-01-01
/// (the astronomical algorithm used by Hồ Ngọc Đức's Vietnamese calendar).
fn new_moon_day(k: i64, tz: f64) -> i64 {
    use std::f64::consts::PI;
    let k = k as f64;
    let t = k / 1236.85;
    let (t2, t3) = (t * t, t * t * t);
    let dr = PI / 180.0;
    let mut jd1 = 2_415_020.759_33 + 29.530_588_68 * k + 0.000_117_8 * t2 - 0.000_000_155 * t3;
    jd1 += 0.000_33 * ((166.56 + 132.87 * t - 0.009_173 * t2) * dr).sin();
    let m = 359.2242 + 29.105_356_08 * k - 0.000_033_3 * t2 - 0.000_003_47 * t3;
    let mpr = 306.0253 + 385.816_918_06 * k + 0.010_730_6 * t2 + 0.000_012_36 * t3;
    let f = 21.2964 + 390.670_506_46 * k - 0.001_652_8 * t2 - 0.000_002_39 * t3;
    let mut c1 = (0.1734 - 0.000_393 * t) * (m * dr).sin() + 0.0021 * (2.0 * dr * m).sin();
    c1 = c1 - 0.4068 * (mpr * dr).sin() + 0.0161 * (dr * 2.0 * mpr).sin();
    c1 -= 0.0004 * (dr * 3.0 * mpr).sin();
    c1 = c1 + 0.0104 * (dr * 2.0 * f).sin() - 0.0051 * (dr * (m + mpr)).sin();
    c1 = c1 - 0.0074 * (dr * (m - mpr)).sin() + 0.0004 * (dr * (2.0 * f + m)).sin();
    c1 = c1 - 0.0004 * (dr * (2.0 * f - m)).sin() - 0.0006 * (dr * (2.0 * f + mpr)).sin();
    c1 = c1 + 0.0010 * (dr * (2.0 * f - mpr)).sin() + 0.0005 * (dr * (2.0 * mpr + m)).sin();
    let delta_t = if t < -11.0 { 0.001 + 0.000_839 * t + 0.000_226_1 * t2 - 0.000_008_45 * t3 - 0.000_000_081 * t * t3 } else { -0.000_278 + 0.000_265 * t + 0.000_262 * t2 };
    (jd1 + c1 - delta_t + 0.5 + tz / 24.0).floor() as i64
}

/// The sun's longitude at the start of a day, as one of 12 sectors of 30°.
fn sun_sector(day: i64, tz: f64) -> i64 {
    use std::f64::consts::PI;
    let t = (day as f64 - 0.5 - tz / 24.0 - 2_451_545.0) / 36_525.0;
    let t2 = t * t;
    let dr = PI / 180.0;
    let m = 357.529_10 + 35_999.050_30 * t - 0.000_155_9 * t2 - 0.000_000_48 * t * t2;
    let l0 = 280.466_45 + 36_000.769_83 * t + 0.000_303_2 * t2;
    let mut dl = (1.914_600 - 0.004_817 * t - 0.000_014 * t2) * (dr * m).sin();
    dl += (0.019_993 - 0.000_101 * t) * (dr * 2.0 * m).sin() + 0.000_290 * (dr * 3.0 * m).sin();
    let mut l = (l0 + dl) * dr;
    l -= PI * 2.0 * (l / (PI * 2.0)).floor();
    (l / PI * 6.0).floor() as i64
}

const SYNODIC: f64 = 29.530_588_853;
const NM_EPOCH: f64 = 2_415_021.076_998_695;

/// The first day of the 11th lunar month (the one with the winter solstice) of year `y`.
fn lunar_month_11(y: i32, tz: f64) -> Option<i64> {
    let off = jd(NaiveDate::from_ymd_opt(y, 12, 31)?) - 2_415_021;
    let k = (off as f64 / SYNODIC).floor() as i64;
    let nm = new_moon_day(k, tz);
    Some(if sun_sector(nm, tz) >= 9 { new_moon_day(k - 1, tz) } else { nm })
}

fn leap_month_offset(a11: i64, tz: f64) -> i64 {
    let k = ((a11 as f64 - NM_EPOCH) / SYNODIC + 0.5).floor() as i64;
    let mut i = 1;
    let mut arc = sun_sector(new_moon_day(k + i, tz), tz);
    loop {
        let last = arc;
        i += 1;
        arc = sun_sector(new_moon_day(k + i, tz), tz);
        if arc == last || i >= 14 {
            break;
        }
    }
    i - 1
}

/// The solar date of a (non-leap) lunar date in Vietnam (UTC+7).
pub fn lunar_to_solar(day: u32, month: u32, year: i32) -> Option<NaiveDate> {
    let tz = 7.0;
    let (a11, b11) = if month < 11 { (lunar_month_11(year - 1, tz)?, lunar_month_11(year, tz)?) } else { (lunar_month_11(year, tz)?, lunar_month_11(year + 1, tz)?) };
    let k = (0.5 + (a11 as f64 - NM_EPOCH) / SYNODIC).floor() as i64;
    let mut off = month as i64 - 11;
    if off < 0 {
        off += 12;
    }
    if b11 - a11 > 365 && off >= leap_month_offset(a11, tz) {
        off += 1;
    }
    from_jd(new_moon_day(k + off, tz) + day as i64 - 1)
}

/// Vietnam's public holidays of a year (Labour Code 2019): New Year, Tết (the last day of the
/// lunar year and the first four of the new one), Hùng Kings (10/3 lunar), 30/4, 1/5, and 2/9 with
/// 1/9; 24/11 since 2026 (Resolution 28/2026/QH16) and 27/7 since 2027 (Law 52/2026/QH16). Substitute days and the government's yearly swaps are not included.
pub fn vn_holidays(year: i32) -> Vec<(NaiveDate, &'static str, &'static str)> {
    let mut v = Vec::new();
    let mut fixed = |m: u32, d: u32, vi: &'static str, en: &'static str| {
        if let Some(x) = NaiveDate::from_ymd_opt(year, m, d) {
            v.push((x, vi, en));
        }
    };
    fixed(1, 1, "Tết Dương lịch", "New Year's Day");
    fixed(4, 30, "Ngày Giải phóng miền Nam", "Reunification Day");
    fixed(5, 1, "Quốc tế Lao động", "Labour Day");
    if year >= 2027 {
        fixed(7, 27, "Ngày Thương binh – Liệt sĩ", "War Invalids and Martyrs Day");
    }
    if year >= 2026 {
        fixed(11, 24, "Ngày Văn hoá Việt Nam", "Vietnam Culture Day");
    }
    fixed(9, 1, "Quốc khánh (ngày liền kề)", "National Day (adjacent day)");
    fixed(9, 2, "Quốc khánh", "National Day");
    if let Some(tet) = lunar_to_solar(1, 1, year) {
        for i in -1..=3 {
            v.push((tet + TimeDelta::days(i), "Tết Nguyên đán", "Lunar New Year (Tết)"));
        }
    }
    if let Some(h) = lunar_to_solar(10, 3, year) {
        v.push((h, "Giỗ Tổ Hùng Vương", "Hung Kings' Day"));
    }
    v.sort_by_key(|x| x.0);
    v
}

/// Working days (Monday to Friday, not a Vietnamese public holiday) from date a up to but not
/// including date b, and how many weekday holidays were skipped. None for spans over 200 years.
pub fn vn_business_days(a: NaiveDate, b: NaiveDate) -> Option<(i64, i64)> {
    let (a, b) = if a <= b { (a, b) } else { (b, a) };
    if (b - a).num_days() > 200 * 366 {
        return None;
    }
    let mut off: std::collections::HashSet<NaiveDate> = std::collections::HashSet::new();
    for y in a.year()..=b.year() {
        off.extend(vn_holidays(y).into_iter().map(|h| h.0));
    }
    let skipped = off.iter().filter(|d| **d >= a && **d < b && d.weekday().num_days_from_monday() < 5).count() as i64;
    Some((business_days(a, b) - skipped, skipped))
}

// ---------- cron ----------

/// The number of cron runs to list: one of the offered counts (5, 10, 20, 50).
pub fn cron_count(n: usize) -> usize {
    match n {
        0..=5 => 5,
        6..=10 => 10,
        11..=20 => 20,
        _ => 50,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Item {
    /// "*" or "*/n".
    Any(u32),
    Val(u32),
    /// "a-b" or "a-b/n".
    Range(u32, u32, u32),
    /// "a/n": from a to the end, every n.
    From(u32, u32),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Field {
    pub src: String,
    pub items: Vec<Item>,
    /// Bit v set when the value v matches.
    pub bits: u64,
    /// The field starts with "*" or "?" (for the day-of-month / day-of-week rule).
    pub star: bool,
}

impl Field {
    pub fn has(&self, v: u32) -> bool {
        self.bits >> v & 1 == 1
    }

    pub fn values(&self, kind: FieldKind) -> Vec<u32> {
        let (lo, hi) = kind.bounds();
        (lo..=hi.min(63)).filter(|v| self.has(*v)).collect()
    }

    fn single(&self) -> Option<u32> {
        match self.items.as_slice() {
            [Item::Val(v)] => Some(*v),
            _ => None,
        }
    }

    fn all_vals(&self) -> Option<Vec<u32>> {
        self.items.iter().map(|i| if let Item::Val(v) = i { Some(*v) } else { None }).collect()
    }

    fn is_every(&self) -> bool {
        self.items == [Item::Any(1)]
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FieldKind {
    Second,
    Minute,
    Hour,
    Dom,
    Month,
    Dow,
}

impl FieldKind {
    pub fn bounds(self) -> (u32, u32) {
        match self {
            FieldKind::Second | FieldKind::Minute => (0, 59),
            FieldKind::Hour => (0, 23),
            FieldKind::Dom => (1, 31),
            FieldKind::Month => (1, 12),
            // 7 is Sunday too; folded onto 0 after parsing.
            FieldKind::Dow => (0, 7),
        }
    }

    pub fn name(self, en: bool) -> &'static str {
        match (self, en) {
            (FieldKind::Second, false) => "giây",
            (FieldKind::Second, true) => "second",
            (FieldKind::Minute, false) => "phút",
            (FieldKind::Minute, true) => "minute",
            (FieldKind::Hour, false) => "giờ",
            (FieldKind::Hour, true) => "hour",
            (FieldKind::Dom, false) => "ngày trong tháng",
            (FieldKind::Dom, true) => "day of month",
            (FieldKind::Month, false) => "tháng",
            (FieldKind::Month, true) => "month",
            (FieldKind::Dow, false) => "thứ trong tuần",
            (FieldKind::Dow, true) => "day of week",
        }
    }

    fn names(self) -> &'static [&'static str] {
        match self {
            FieldKind::Month => &["JAN", "FEB", "MAR", "APR", "MAY", "JUN", "JUL", "AUG", "SEP", "OCT", "NOV", "DEC"],
            FieldKind::Dow => &["SUN", "MON", "TUE", "WED", "THU", "FRI", "SAT"],
            _ => &[],
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CronError {
    Empty,
    FieldCount(usize),
    Reboot,
    Bad(FieldKind, String),
    Range(FieldKind, u32),
    Step(FieldKind, String),
    Unsupported(FieldKind, String),
}

impl CronError {
    pub fn text(&self, en: bool) -> String {
        match self {
            CronError::Empty => if en { "Enter a cron expression." } else { "Nhập biểu thức cron." }.into(),
            CronError::FieldCount(n) => {
                if en {
                    format!("Need 5 fields (minute hour day month weekday) or 6 (with seconds first), got {n}.")
                } else {
                    format!("Cần 5 trường (phút giờ ngày tháng thứ) hoặc 6 (thêm giây ở đầu), đang có {n}.")
                }
            }
            CronError::Reboot => if en { "@reboot runs at start-up, not on a schedule." } else { "@reboot chạy khi khởi động, không theo lịch." }.into(),
            CronError::Bad(k, t) if backwards(t, *k).is_some() => {
                let fix = backwards(t, *k).unwrap_or_default();
                if en {
                    format!("Field {}: the range \"{t}\" runs backwards. Write {fix} instead.", k.name(true))
                } else {
                    format!("Trường {}: khoảng \"{t}\" bị ngược. Hãy viết {fix}.", k.name(false))
                }
            }
            CronError::Unsupported(FieldKind::Dom, t) if t.eq_ignore_ascii_case("L") => {
                if en {
                    "Field day of month: \"L\" (last day) is not standard cron. Use 28-31 and let the command check that tomorrow is the 1st: [ \"$(date -d tomorrow +\\%d)\" = 01 ] && …".into()
                } else {
                    "Trường ngày trong tháng: \"L\" (ngày cuối tháng) không có trong cron chuẩn. Dùng 28-31 và để lệnh kiểm tra ngày mai là mùng 1: [ \"$(date -d tomorrow +\\%d)\" = 01 ] && …".into()
                }
            }
            CronError::Bad(k, t) => {
                if en {
                    format!("Field {}: \"{t}\" is not valid.", k.name(true))
                } else {
                    format!("Trường {}: \"{t}\" không hợp lệ.", k.name(false))
                }
            }
            CronError::Range(k, v) => {
                let (lo, hi) = k.bounds();
                if en {
                    format!("Field {}: {v} is outside {lo}–{hi}.", k.name(true))
                } else {
                    format!("Trường {}: {v} nằm ngoài {lo}–{hi}.", k.name(false))
                }
            }
            CronError::Step(k, t) => {
                if en {
                    format!("Field {}: bad step \"{t}\".", k.name(true))
                } else {
                    format!("Trường {}: bước nhảy \"{t}\" không hợp lệ.", k.name(false))
                }
            }
            CronError::Unsupported(k, t) => {
                if en {
                    format!("Field {}: \"{t}\" (L, W, #) is not supported.", k.name(true))
                } else {
                    format!("Trường {}: \"{t}\" (L, W, #) chưa được hỗ trợ.", k.name(false))
                }
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Cron {
    pub has_seconds: bool,
    pub sec: Field,
    pub min: Field,
    pub hour: Field,
    pub dom: Field,
    pub mon: Field,
    pub dow: Field,
    /// What follows the schedule in a pasted crontab line ("" for a bare expression).
    pub command: String,
}

fn cron_value(tok: &str, kind: FieldKind) -> Result<u32, CronError> {
    let up = tok.to_ascii_uppercase();
    if let Some(i) = kind.names().iter().position(|n| *n == up) {
        return Ok(if kind == FieldKind::Month { i as u32 + 1 } else { i as u32 });
    }
    if tok.is_empty() || !tok.bytes().all(|b| b.is_ascii_digit()) || tok.len() > 4 {
        return Err(CronError::Bad(kind, tok.into()));
    }
    let v: u32 = tok.parse().map_err(|_| CronError::Bad(kind, tok.into()))?;
    let (lo, hi) = kind.bounds();
    if v < lo || v > hi {
        return Err(CronError::Range(kind, v));
    }
    Ok(v)
}

/// The two ranges that a backwards one stands for: "22-5" hours is "22-23,0-5", "FRI-SUN" is
/// "5-6,0". None when `part` is not a backwards range.
fn backwards(part: &str, kind: FieldKind) -> Option<String> {
    let (a, b) = part.split_once('-')?;
    let (a, b) = (cron_value(a, kind).ok()?, cron_value(b, kind).ok()?);
    if a <= b {
        return None;
    }
    let (lo, hi) = (kind.bounds().0, if kind == FieldKind::Dow { 6 } else { kind.bounds().1 });
    let run = |x: u32, y: u32| if x >= y { x.to_string() } else { format!("{x}-{y}") };
    Some(format!("{},{}", run(a, hi), run(lo, b)))
}

fn parse_field(src: &str, kind: FieldKind) -> Result<Field, CronError> {
    let (lo, hi) = kind.bounds();
    let mut items = Vec::new();
    let mut bits: u64 = 0;
    for part in src.split(',') {
        if part.is_empty() {
            return Err(CronError::Bad(kind, src.into()));
        }
        let up = part.to_ascii_uppercase();
        // JUL and WED hold the letters too; anything else with L, W or # is Quartz syntax.
        let stripped = up.replace("JUL", "").replace("WED", "");
        if stripped.contains('L') || stripped.contains('W') || stripped.contains('#') {
            return Err(CronError::Unsupported(kind, part.into()));
        }
        let (base, step) = match part.split_once('/') {
            Some((b, s)) => {
                let n: u32 = s.parse().map_err(|_| CronError::Step(kind, part.into()))?;
                if n == 0 || n > hi.max(1) {
                    return Err(CronError::Step(kind, part.into()));
                }
                (b, Some(n))
            }
            None => (part, None),
        };
        let item = if base == "*" || base == "?" {
            if base == "?" && !matches!(kind, FieldKind::Dom | FieldKind::Dow) {
                return Err(CronError::Bad(kind, part.into()));
            }
            Item::Any(step.unwrap_or(1))
        } else if let Some((a, b)) = base.split_once('-') {
            let (a, b) = (cron_value(a, kind)?, cron_value(b, kind)?);
            if a > b {
                return Err(CronError::Bad(kind, part.into()));
            }
            Item::Range(a, b, step.unwrap_or(1))
        } else {
            let v = cron_value(base, kind)?;
            match step {
                Some(n) => Item::From(v, n),
                None => Item::Val(v),
            }
        };
        let (a, b, n) = match item {
            Item::Any(n) => (lo, if kind == FieldKind::Dow { 6 } else { hi }, n),
            Item::Val(v) => (v, v, 1),
            Item::Range(a, b, n) => (a, b, n),
            Item::From(a, n) => (a, if kind == FieldKind::Dow { 6 } else { hi }, n),
        };
        let mut v = a;
        while v <= b {
            bits |= 1 << v;
            v += n;
        }
        items.push(item);
    }
    if kind == FieldKind::Dow && bits & (1 << 7) != 0 {
        bits = (bits & !(1 << 7)) | 1;
    }
    let star = src.starts_with('*') || src.starts_with('?');
    Ok(Field { src: src.into(), items, bits, star })
}

/// Splits a pasted crontab line into its schedule and its command ("" when there is none). Only
/// what cannot be meant as a sixth field is a command, so a mistyped field is still reported.
fn split_command(line: &str) -> (&str, &str) {
    let mut starts = Vec::new();
    let mut prev_space = true;
    for (i, c) in line.char_indices() {
        if prev_space && !c.is_whitespace() {
            starts.push(i);
        }
        prev_space = c.is_whitespace();
    }
    let n = if line.starts_with('@') { 1 } else { 5 };
    let Some(&at) = starts.get(n) else { return (line, "") };
    let word = line[at..].split_whitespace().next().unwrap_or("");
    let letters = word.chars().any(char::is_alphabetic);
    // A path, a file name, a variable…; or a word followed by more words ("root /usr/bin/x").
    let path = letters && (word.contains(['.', '~', '$', '=', '_', '\\', ':']) || word.starts_with('/'));
    let day = |w: &str| {
        let up = w.to_ascii_uppercase();
        WEEKDAYS_EN.iter().any(|d| *d == w || d.to_ascii_uppercase().starts_with(&up) && up.len() >= 3)
    };
    let plain = word.len() > 1 && word.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') && word.starts_with(|c: char| c.is_ascii_alphabetic());
    let words = starts.len() > n + 1 && plain && !word.split('-').all(day);
    if n == 1 || path || words { (line[..at].trim_end(), &line[at..]) } else { (line, "") }
}

/// Reads a 5-field (minute hour day month weekday) or 6-field (second first) expression, or a
/// macro (@hourly, @daily, @weekly, @monthly, @yearly).
pub fn parse_cron(expr: &str) -> Result<Cron, CronError> {
    let e = unquote(expr);
    let (e, command) = split_command(e);
    let e = match e.to_ascii_lowercase().as_str() {
        "" => return Err(CronError::Empty),
        "@yearly" | "@annually" => "0 0 1 1 *",
        "@monthly" => "0 0 1 * *",
        "@weekly" => "0 0 * * 0",
        "@daily" | "@midnight" => "0 0 * * *",
        "@hourly" => "0 * * * *",
        "@reboot" => return Err(CronError::Reboot),
        _ => e,
    };
    let f: Vec<&str> = e.split_whitespace().collect();
    let (has_seconds, rest) = match f.len() {
        5 => (false, &f[..]),
        6 => (true, &f[1..]),
        n => return Err(CronError::FieldCount(n)),
    };
    let sec = if has_seconds { parse_field(f[0], FieldKind::Second)? } else { parse_field("0", FieldKind::Second)? };
    Ok(Cron {
        has_seconds,
        sec,
        min: parse_field(rest[0], FieldKind::Minute)?,
        hour: parse_field(rest[1], FieldKind::Hour)?,
        dom: parse_field(rest[2], FieldKind::Dom)?,
        mon: parse_field(rest[3], FieldKind::Month)?,
        dow: parse_field(rest[4], FieldKind::Dow)?,
        command: command.into(),
    })
}

impl Cron {
    /// Vixie cron: when both day fields are restricted a day matching either runs; otherwise both
    /// must match (a "*" one matches every day).
    pub fn day_matches(&self, d: NaiveDate) -> bool {
        let dom = self.dom.has(d.day());
        let dow = self.dow.has(d.weekday().num_days_from_sunday());
        if self.dom.star || self.dow.star { dom && dow } else { dom || dow }
    }

    /// Whether the minute or the hour field starts with "*": Vixie cron's "wildcard" jobs, which
    /// clock changes treat differently from jobs at a fixed time.
    fn wildcard(&self) -> bool {
        self.min.star || self.hour.star
    }

    /// The first run strictly after `after`, on the wall clock of `tz`, with clock changes
    /// handled as Vixie cron and cronie do: when the clock goes forward, a fixed-time job whose
    /// time was skipped runs right after the change and a wildcard job just goes on; in the hour
    /// repeated when the clock goes back, a wildcard job ("*/15 * * * *") runs in both passes and a
    /// fixed-time job only in the first.
    pub fn next_after<Tz: TimeZone>(&self, after: &DateTime<Tz>, tz: &Tz) -> Option<DateTime<Tz>> {
        let n = after.naive_local();
        let wild = self.wildcard();
        // In the first pass of a repeated hour the second pass is still to come: search the wall
        // clock again from `fold` earlier, keeping the earliest instant after `after`.
        let fold = match tz.from_local_datetime(&n) {
            LocalResult::Ambiguous(a, b) if wild && a == *after => i64::from(a.offset().fix().local_minus_utc() - b.offset().fix().local_minus_utc()).max(0),
            _ => 0,
        };
        let limit = n.year() + 9;
        let mut t = n.checked_sub_signed(TimeDelta::seconds(fold))?;
        t = t.with_nanosecond(0)? + TimeDelta::seconds(1);
        if !self.has_seconds && t.second() != 0 {
            t = t.with_second(0)? + TimeDelta::minutes(1);
        }
        let end = n + TimeDelta::seconds(fold);
        let mut best: Option<DateTime<Tz>> = None;
        loop {
            let Some(w) = self.next_wall(t, limit) else { return best };
            let single = match tz.from_local_datetime(&w) {
                LocalResult::Single(x) => Some(x),
                LocalResult::Ambiguous(a, b) => {
                    let both = if wild { vec![a, b] } else { vec![a] };
                    for x in both {
                        if x > *after && best.as_ref().is_none_or(|b| x < *b) {
                            best = Some(x);
                        }
                    }
                    None
                }
                // Skipped by the clock going forward: a fixed-time job runs at the change.
                LocalResult::None if !wild => (1..=180).find_map(|m| tz.from_local_datetime(&(w.with_second(0)? + TimeDelta::minutes(m))).earliest()),
                LocalResult::None => None,
            };
            if let Some(x) = single.filter(|x| *x > *after) {
                return Some(match best {
                    Some(b) if b < x => b,
                    _ => x,
                });
            }
            // Outside a fold the first match is the answer; inside one, every wall time of the
            // repeated hour has been seen once past `end`.
            if best.is_some() && (fold == 0 || w >= end) {
                return best;
            }
            // Skipped by a clock change (or not after `after`): try the next second.
            t = w + TimeDelta::seconds(1);
        }
    }

    /// The first wall-clock time at or after `t` that the expression matches (no later than the
    /// year `limit`).
    fn next_wall(&self, mut t: NaiveDateTime, limit: i32) -> Option<NaiveDateTime> {
        let midnight = |d: NaiveDate| d.and_time(NaiveTime::MIN);
        while t.year() <= limit {
            if !self.mon.has(t.month()) {
                let (y, m) = if t.month() == 12 { (t.year() + 1, 1) } else { (t.year(), t.month() + 1) };
                t = midnight(NaiveDate::from_ymd_opt(y, m, 1)?);
                continue;
            }
            if !self.day_matches(t.date()) {
                t = midnight(t.date().succ_opt()?);
                continue;
            }
            if !self.hour.has(t.hour()) {
                t = t.with_minute(0)?.with_second(0)? + TimeDelta::hours(1);
                continue;
            }
            if !self.min.has(t.minute()) {
                t = t.with_second(0)? + TimeDelta::minutes(1);
                continue;
            }
            if !self.sec.has(t.second()) {
                t += TimeDelta::seconds(1);
                continue;
            }
            return Some(t);
        }
        None
    }

    pub fn next_runs<Tz: TimeZone>(&self, after: &DateTime<Tz>, tz: &Tz, n: usize) -> Vec<DateTime<Tz>> {
        let mut out = Vec::with_capacity(n);
        let mut cur = after.clone();
        while out.len() < n {
            match self.next_after(&cur, tz) {
                Some(x) => {
                    cur = x.clone();
                    out.push(x);
                }
                None => break,
            }
        }
        out
    }

    /// The expression in words, in Vietnamese or English.
    pub fn describe(&self, en: bool) -> String {
        let mut parts: Vec<String> = Vec::new();
        let sec_zero = self.sec.single() == Some(0);
        let hhmm = |h: u32, m: u32, s: Option<u32>| match s {
            Some(s) if s != 0 => format!("{h:02}:{m:02}:{s:02}"),
            _ => format!("{h:02}:{m:02}"),
        };
        let sec_single = self.sec.single();
        match (self.min.single(), self.hour.all_vals()) {
            (Some(m), Some(hs)) if sec_single.is_some() => {
                let times: Vec<String> = hs.iter().map(|h| hhmm(*h, m, sec_single)).collect();
                parts.push(format!("{} {}", if en { "at" } else { "lúc" }, join_list(&times, en)));
            }
            _ => {
                if !sec_zero {
                    if let Some(s) = sec_single {
                        parts.push(if en { format!("at second {s}") } else { format!("vào giây {s}") });
                    } else {
                        parts.push(field_phrase(&self.sec, FieldKind::Second, en));
                    }
                }
                if self.min.is_every() {
                    if sec_zero {
                        parts.push(if en { "every minute".into() } else { "mỗi phút".into() });
                    } else if sec_single.is_some() {
                        if let Some(last) = parts.last_mut() {
                            last.push_str(if en { " of every minute" } else { " của mỗi phút" });
                        }
                    }
                } else if let (Some(m), Some(hs)) = (self.min.single(), self.hour.all_vals()) {
                    // Seconds vary, minute and hours fixed: "during 08:30".
                    let times: Vec<String> = hs.iter().map(|h| hhmm(*h, m, None)).collect();
                    parts.push(format!("{} {}", if en { "during" } else { "trong phút" }, join_list(&times, en)));
                } else {
                    parts.push(field_phrase(&self.min, FieldKind::Minute, en));
                }
                if self.hour.all_vals().is_none() || self.min.single().is_none() {
                    if self.hour.is_every() {
                        if self.min.single().is_some() {
                            if let Some(last) = parts.last_mut() {
                                last.push_str(if en { " of every hour" } else { " của mỗi giờ" });
                            }
                        }
                    } else {
                        parts.push(field_phrase(&self.hour, FieldKind::Hour, en));
                    }
                }
            }
        }
        let dom_r = !self.dom.star || !self.dom.is_every();
        let dow_r = !self.dow.star || !self.dow.is_every();
        let dom_p = field_phrase(&self.dom, FieldKind::Dom, en);
        let dow_p = field_phrase(&self.dow, FieldKind::Dow, en);
        match (dom_r, dow_r) {
            (true, true) if !self.dom.star && !self.dow.star => parts.push(format!("{dom_p} {} {dow_p}", if en { "or" } else { "hoặc" })),
            (true, true) => {
                parts.push(dom_p);
                parts.push(dow_p);
            }
            (true, false) => parts.push(dom_p),
            (false, true) => parts.push(dow_p),
            (false, false) => {
                if self.mon.is_every() && self.hour.all_vals().is_some() && self.min.single().is_some() {
                    parts.push(if en { "every day".into() } else { "mỗi ngày".into() });
                }
            }
        }
        if !self.mon.is_every() {
            parts.push(field_phrase(&self.mon, FieldKind::Month, en));
        }
        let s = parts.join(", ");
        let mut c = s.chars();
        match c.next() {
            Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
            None => s,
        }
    }
}

fn join_list(items: &[String], en: bool) -> String {
    match items {
        [] => String::new(),
        [a] => a.clone(),
        _ => format!("{} {} {}", items[..items.len() - 1].join(", "), if en { "and" } else { "và" }, items[items.len() - 1]),
    }
}

fn value_name(v: u32, kind: FieldKind, en: bool) -> String {
    match kind {
        FieldKind::Month if en => MONTHS_EN[(v as usize).clamp(1, 12) - 1].into(),
        FieldKind::Month => format!("tháng {v}"),
        FieldKind::Dow => {
            let i = (v % 7) as usize;
            // Sunday first in cron, Monday first in the tables.
            let w = (i + 6) % 7;
            if en { WEEKDAYS_EN[w].into() } else { WEEKDAYS_VI[w].into() }
        }
        _ => v.to_string(),
    }
}

/// Units for "every n …".
fn unit_words(kind: FieldKind, en: bool) -> (&'static str, &'static str) {
    match (kind, en) {
        (FieldKind::Second, false) => ("giây", "giây"),
        (FieldKind::Second, true) => ("second", "seconds"),
        (FieldKind::Minute, false) => ("phút", "phút"),
        (FieldKind::Minute, true) => ("minute", "minutes"),
        (FieldKind::Hour, false) => ("giờ", "giờ"),
        (FieldKind::Hour, true) => ("hour", "hours"),
        (FieldKind::Dom, false) => ("ngày", "ngày"),
        (FieldKind::Dom, true) => ("day", "days"),
        (FieldKind::Month, false) => ("tháng", "tháng"),
        (FieldKind::Month, true) => ("month", "months"),
        (FieldKind::Dow, false) => ("ngày", "ngày"),
        (FieldKind::Dow, true) => ("day", "days"),
    }
}

/// One field in words: "mỗi 5 phút", "vào phút 0, 15 và 30", "vào Thứ Hai đến Thứ Sáu".
fn field_phrase(f: &Field, kind: FieldKind, en: bool) -> String {
    let (one, many) = unit_words(kind, en);
    let every = |n: u32| if en { if n == 1 { format!("every {one}") } else { format!("every {n} {many}") } } else if n == 1 { format!("mỗi {one}") } else { format!("mỗi {n} {many}") };
    let name = |v: u32| value_name(v, kind, en);
    let range = |a: u32, b: u32| if en { format!("{} through {}", name(a), name(b)) } else { format!("{} đến {}", name(a), name(b)) };
    let plain = f.items.iter().all(|i| matches!(i, Item::Val(_) | Item::Range(_, _, 1)));
    let texts: Vec<String> = f
        .items
        .iter()
        .map(|i| match *i {
            Item::Any(n) => every(n),
            Item::Val(v) => name(v),
            Item::Range(a, b, 1) => range(a, b),
            Item::Range(a, b, n) => if en { format!("{}, {} through {}", every(n), name(a), name(b)) } else { format!("{}, từ {} đến {}", every(n), name(a), name(b)) },
            Item::From(a, n) => if en { format!("{} starting at {}", every(n), name(a)) } else { format!("{} bắt đầu từ {}", every(n), name(a)) },
        })
        .collect();
    let list = join_list(&texts, en);
    if !plain {
        return list;
    }
    match (kind, en) {
        (FieldKind::Second, false) => format!("vào giây {list}"),
        (FieldKind::Second, true) => format!("at second {list}"),
        (FieldKind::Minute, false) => format!("vào phút {list}"),
        (FieldKind::Minute, true) => format!("at minute {list}"),
        (FieldKind::Hour, false) => format!("trong giờ {list}"),
        (FieldKind::Hour, true) => format!("during hour {list}"),
        (FieldKind::Dom, false) => format!("vào ngày {list} trong tháng"),
        (FieldKind::Dom, true) => format!("on day {list} of the month"),
        (FieldKind::Month, false) => format!("trong {list}"),
        (FieldKind::Month, true) => format!("in {list}"),
        (FieldKind::Dow, false) => format!("vào {list}"),
        (FieldKind::Dow, true) => format!("on {list}"),
    }
}

/// The matching values of a field, short: "0, 15, 30, 45", "1–5", "mọi giá trị".
pub fn values_text(f: &Field, kind: FieldKind, en: bool) -> String {
    let vals = f.values(kind);
    let (lo, hi) = kind.bounds();
    let hi = if kind == FieldKind::Dow { 6 } else { hi };
    if vals.len() as u32 == hi - lo + 1 {
        return if en { "every value".into() } else { "mọi giá trị".into() };
    }
    // A weekday by its name: "1–5" does not say which day a week starts on.
    let name = |v: u32| if kind == FieldKind::Dow { value_name(v, kind, en) } else { v.to_string() };
    // Runs of three or more as "a–b".
    let mut out: Vec<String> = Vec::new();
    let mut i = 0;
    while i < vals.len() {
        let mut j = i;
        while j + 1 < vals.len() && vals[j + 1] == vals[j] + 1 {
            j += 1;
        }
        if j >= i + 2 {
            out.push(format!("{}–{}", name(vals[i]), name(vals[j])));
        } else {
            for v in &vals[i..=j] {
                out.push(name(*v));
            }
        }
        i = j + 1;
    }
    out.join(", ")
}

// ---------- random ----------

/// Fills `buf` from the operating system's CSPRNG (BCryptGenRandom on Windows, /dev/urandom
/// elsewhere). False when it is not available: callers never fall back to a weak generator.
pub fn os_random(buf: &mut [u8]) -> bool {
    #[cfg(windows)]
    {
        #[link(name = "bcrypt")]
        unsafe extern "system" {
            fn BCryptGenRandom(alg: *mut std::ffi::c_void, buf: *mut u8, len: u32, flags: u32) -> i32;
        }
        const BCRYPT_USE_SYSTEM_PREFERRED_RNG: u32 = 2;
        for chunk in buf.chunks_mut(u32::MAX as usize) {
            // SAFETY: the pointer and length describe a live, writable buffer.
            let st = unsafe { BCryptGenRandom(std::ptr::null_mut(), chunk.as_mut_ptr(), chunk.len() as u32, BCRYPT_USE_SYSTEM_PREFERRED_RNG) };
            if st != 0 {
                return false;
            }
        }
        true
    }
    #[cfg(not(windows))]
    {
        use std::io::Read;
        std::fs::File::open("/dev/urandom").and_then(|mut f| f.read_exact(buf)).is_ok()
    }
}

/// Random numbers from a source of bytes (the OS CSPRNG; fixed bytes in tests).
pub struct Rng<F: FnMut(&mut [u8]) -> bool> {
    fill: F,
    buf: [u8; 256],
    pos: usize,
    pub failed: bool,
}

impl<F: FnMut(&mut [u8]) -> bool> Rng<F> {
    pub fn new(fill: F) -> Self {
        Rng { fill, buf: [0; 256], pos: 256, failed: false }
    }

    pub fn bytes(&mut self, out: &mut [u8]) {
        for b in out {
            if self.pos == self.buf.len() {
                if !(self.fill)(&mut self.buf) {
                    self.failed = true;
                }
                self.pos = 0;
            }
            *b = self.buf[self.pos];
            self.pos += 1;
        }
    }

    pub fn u64(&mut self) -> u64 {
        let mut b = [0u8; 8];
        self.bytes(&mut b);
        u64::from_le_bytes(b)
    }

    /// A uniform number in 0..n (rejection sampling, no modulo bias). n must be > 0.
    pub fn below(&mut self, n: u64) -> u64 {
        let zone = u64::MAX - (u64::MAX % n + 1) % n;
        loop {
            let x = self.u64();
            if x <= zone || self.failed {
                return x % n;
            }
        }
    }

    /// A uniform number in lo..=hi.
    pub fn range_i64(&mut self, lo: i64, hi: i64) -> i64 {
        let (lo, hi) = if lo <= hi { (lo, hi) } else { (hi, lo) };
        let span = (hi as i128 - lo as i128 + 1) as u128;
        if span > u64::MAX as u128 {
            return self.u64() as i64;
        }
        (lo as i128 + self.below(span as u64) as i128) as i64
    }
}

pub fn os_rng() -> Rng<fn(&mut [u8]) -> bool> {
    Rng::new(os_random as fn(&mut [u8]) -> bool)
}

// ---------- UUID ----------

/// A version 4 UUID from 16 random bytes.
pub fn uuid_v4(mut b: [u8; 16]) -> [u8; 16] {
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    b
}

/// A version 7 UUID: 48-bit Unix milliseconds, then random bits (RFC 9562).
pub fn uuid_v7(ms: u64, rand: [u8; 10]) -> [u8; 16] {
    let mut b = [0u8; 16];
    b[..6].copy_from_slice(&ms.to_be_bytes()[2..]);
    b[6..].copy_from_slice(&rand);
    b[6] = (b[6] & 0x0f) | 0x70;
    b[8] = (b[8] & 0x3f) | 0x80;
    b
}

pub fn uuid_version(b: &[u8; 16]) -> u8 {
    b[6] >> 4
}

/// "550e8400-e29b-41d4-a716-446655440000", upper case, without dashes or in braces.
pub fn format_uuid(b: &[u8; 16], upper: bool, dashes: bool, braces: bool) -> String {
    let mut s = String::with_capacity(38);
    if braces {
        s.push('{');
    }
    for (i, x) in b.iter().enumerate() {
        if dashes && matches!(i, 4 | 6 | 8 | 10) {
            s.push('-');
        }
        if upper {
            s.push_str(&format!("{x:02X}"));
        } else {
            s.push_str(&format!("{x:02x}"));
        }
    }
    if braces {
        s.push('}');
    }
    s
}

// ---------- passwords and random strings ----------

pub const LOWER: &str = "abcdefghijklmnopqrstuvwxyz";
pub const UPPER: &str = "ABCDEFGHIJKLMNOPQRSTUVWXYZ";
pub const DIGITS: &str = "0123456789";
pub const SYMBOLS: &str = "!@#$%^&*()-_=+[]{};:,.<>?/~";
/// Characters that look alike in many fonts.
pub const AMBIGUOUS: &str = "0Oo1lI|";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PwOpts {
    pub len: usize,
    pub lower: bool,
    pub upper: bool,
    pub digits: bool,
    pub symbols: bool,
    pub no_ambiguous: bool,
}

impl Default for PwOpts {
    fn default() -> Self {
        PwOpts { len: 20, lower: true, upper: true, digits: true, symbols: true, no_ambiguous: false }
    }
}

impl PwOpts {
    /// The chosen character sets (ambiguous characters removed when asked).
    pub fn sets(&self) -> Vec<Vec<char>> {
        [(self.lower, LOWER), (self.upper, UPPER), (self.digits, DIGITS), (self.symbols, SYMBOLS)]
            .iter()
            .filter(|(on, _)| *on)
            .map(|(_, s)| s.chars().filter(|c| !(self.no_ambiguous && AMBIGUOUS.contains(*c))).collect::<Vec<char>>())
            .filter(|v| !v.is_empty())
            .collect()
    }

    pub fn pool(&self) -> usize {
        self.sets().iter().map(|s| s.len()).sum()
    }
}

/// Entropy in bits of `len` characters drawn uniformly from `pool`.
pub fn entropy_bits(pool: usize, len: usize) -> f64 {
    if pool < 2 { 0.0 } else { len as f64 * (pool as f64).log2() }
}

/// 0 very weak … 4 very strong.
pub fn strength(bits: f64) -> usize {
    match bits {
        b if b < 28.0 => 0,
        b if b < 36.0 => 1,
        b if b < 60.0 => 2,
        b if b < 128.0 => 3,
        _ => 4,
    }
}

pub fn strength_label(level: usize, en: bool) -> &'static str {
    let vi = ["Rất yếu", "Yếu", "Khá", "Mạnh", "Rất mạnh"];
    let e = ["Very weak", "Weak", "Fair", "Strong", "Very strong"];
    if en { e[level.min(4)] } else { vi[level.min(4)] }
}

/// A password with at least one character of each chosen set (when it is long enough), the
/// rest from all of them, shuffled.
pub fn gen_password<F: FnMut(&mut [u8]) -> bool>(o: &PwOpts, rng: &mut Rng<F>) -> Option<String> {
    let sets = o.sets();
    if sets.is_empty() || o.len == 0 {
        return None;
    }
    let all: Vec<char> = sets.iter().flatten().copied().collect();
    let mut out: Vec<char> = Vec::with_capacity(o.len);
    if o.len >= sets.len() {
        for s in &sets {
            out.push(s[rng.below(s.len() as u64) as usize]);
        }
    }
    while out.len() < o.len {
        out.push(all[rng.below(all.len() as u64) as usize]);
    }
    for i in (1..out.len()).rev() {
        let j = rng.below(i as u64 + 1) as usize;
        out.swap(i, j);
    }
    Some(out.into_iter().collect())
}

/// `len` characters drawn uniformly from `charset` (duplicates removed).
pub fn random_string<F: FnMut(&mut [u8]) -> bool>(charset: &str, len: usize, rng: &mut Rng<F>) -> Option<String> {
    // In order, without repeats (a set: a pasted text of 100 000 characters must not take seconds).
    let mut seen = std::collections::HashSet::new();
    let cs: Vec<char> = charset.chars().filter(|c| seen.insert(*c)).collect();
    if cs.is_empty() {
        return None;
    }
    Some((0..len).map(|_| cs[rng.below(cs.len() as u64) as usize]).collect())
}

/// An ISO 8601 duration from a calendar difference: "P1Y2M3DT4H5M6S", "PT0S" when empty.
pub fn iso_duration(y: i64, m: i64, rest: TimeDelta) -> String {
    let s = rest.num_seconds();
    let (d, h, mi, sec) = (s / 86_400, s % 86_400 / 3600, s % 3600 / 60, s % 60);
    let mut out = String::from("P");
    for (n, u) in [(y, 'Y'), (m, 'M'), (d, 'D')] {
        if n != 0 {
            out.push_str(&format!("{n}{u}"));
        }
    }
    let ms = rest.subsec_millis();
    if h != 0 || mi != 0 || sec != 0 || ms != 0 || out.len() == 1 {
        out.push('T');
        for (n, u) in [(h, 'H'), (mi, 'M')] {
            if n != 0 {
                out.push_str(&format!("{n}{u}"));
            }
        }
        if ms != 0 {
            out.push_str(format!("{sec}.{ms:03}").trim_end_matches('0'));
            out.push('S');
        } else if sec != 0 || out.ends_with('T') {
            out.push_str(&format!("{sec}S"));
        }
    }
    out
}

/// A number with at most `places` decimals, trailing zeros dropped: 1.5, 2, 0.0417.
pub fn trim_float(x: f64, places: usize) -> String {
    let s = format!("{x:.places$}");
    if s.contains('.') { s.trim_end_matches('0').trim_end_matches('.').to_string() } else { s }
}

// ---------- duration formatter ----------

/// Reads a span for the duration formatter, in milliseconds: a bare number of seconds ("90",
/// "1.5"), a clock ("1:02:03" is h:m:s, "02:03" is m:s, the last part may have a fraction) or
/// any form `parse_duration` reads ("1d 2h", "90 phút", "PT90M"). Years and months count as 365
/// and 30 days; the bool says one was used.
pub fn parse_span_ms(s: &str) -> Option<(i64, bool)> {
    let s = s.trim();
    let (neg, body) = match s.strip_prefix('-') {
        Some(b) => (true, b.trim_start()),
        None => (false, s.strip_prefix('+').unwrap_or(s).trim_start()),
    };
    if body.is_empty() {
        return None;
    }
    let sg: i64 = if neg { -1 } else { 1 };
    let number = |p: &str| -> Option<f64> {
        let ok = !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit() || b == b'.') && p.bytes().filter(|b| *b == b'.').count() <= 1 && p != ".";
        ok.then(|| p.parse::<f64>().ok()).flatten().filter(|x| x.is_finite() && *x < 9.0e12)
    };
    if let Some(x) = number(body) {
        return Some(((x * 1000.0).round() as i64 * sg, false));
    }
    if body.contains(':') {
        let parts: Vec<&str> = body.split(':').collect();
        let n = parts.len();
        if !(2..=3).contains(&n) {
            return None;
        }
        let mut ms: i64 = 0;
        for (i, part) in parts.iter().enumerate() {
            let x = number(part)?;
            let last = i + 1 == n;
            if !last && part.contains('.') {
                return None;
            }
            // Minutes and seconds after the first part stay under 60.
            if i > 0 && x >= 60.0 {
                return None;
            }
            let unit = match n - i {
                3 => 3_600_000.0,
                2 => 60_000.0,
                _ => 1000.0,
            };
            // `as i64` would saturate silently: a too-big clock is not read at all.
            let v = (x * unit).round();
            if v >= i64::MAX as f64 {
                return None;
            }
            ms = ms.checked_add(v as i64)?;
        }
        return Some((ms * sg, false));
    }
    let mut approx = false;
    let mut ms: i64 = 0;
    // With its sign: a term's own sign must not be turned round by the one in front.
    for (n, u) in parse_duration(s)? {
        let k: i64 = match u {
            DurUnit::Year => {
                approx = true;
                365 * 86_400_000
            }
            DurUnit::Month => {
                approx = true;
                30 * 86_400_000
            }
            DurUnit::Week => 604_800_000,
            DurUnit::Day => 86_400_000,
            DurUnit::Hour => 3_600_000,
            DurUnit::Minute => 60_000,
            DurUnit::Second => 1000,
            DurUnit::Milli => 1,
        };
        ms = ms.checked_add(n.checked_mul(k)?)?;
    }
    Some((ms, approx))
}

fn sign_of(ms: i64) -> &'static str {
    if ms < 0 { "-" } else { "" }
}

/// "1d 2h 3m 4s 500ms", "0s".
pub fn compact_span(ms: i64) -> String {
    let a = ms.unsigned_abs();
    let parts = [(a / 86_400_000, "d"), (a / 3_600_000 % 24, "h"), (a / 60_000 % 60, "m"), (a / 1000 % 60, "s"), (a % 1000, "ms")];
    let v: Vec<String> = parts.iter().filter(|x| x.0 > 0).map(|(n, u)| format!("{n}{u}")).collect();
    if v.is_empty() { "0s".into() } else { format!("{}{}", sign_of(ms), v.join(" ")) }
}

/// "26:03:04", "00:00:01.500" (hours can pass 24).
pub fn clock_span(ms: i64) -> String {
    let a = ms.unsigned_abs();
    let frac = if a % 1000 == 0 { String::new() } else { format!(".{:03}", a % 1000) };
    format!("{}{:02}:{:02}:{:02}{frac}", sign_of(ms), a / 3_600_000, a / 60_000 % 60, a / 1000 % 60)
}

/// ISO 8601 with days as the largest unit: "P1DT2H3M4.5S", "PT0S", "-PT30M".
pub fn iso_span(ms: i64) -> String {
    let a = ms.unsigned_abs();
    let (d, h, m, s, f) = (a / 86_400_000, a / 3_600_000 % 24, a / 60_000 % 60, a / 1000 % 60, a % 1000);
    let mut out = format!("{}P", sign_of(ms));
    if d > 0 {
        out.push_str(&format!("{d}D"));
    }
    if h + m + s + f > 0 || d == 0 {
        out.push('T');
        if h > 0 {
            out.push_str(&format!("{h}H"));
        }
        if m > 0 {
            out.push_str(&format!("{m}M"));
        }
        if s + f > 0 || out.ends_with('T') {
            let secs = if f == 0 { s.to_string() } else { format!("{s}.{f:03}").trim_end_matches('0').to_string() };
            out.push_str(&format!("{secs}S"));
        }
    }
    out
}

/// The total days of a duration made only of days and weeks (None when it has other units).
pub fn whole_days(terms: &[(i64, DurUnit)]) -> Option<i64> {
    terms.iter().try_fold(0i64, |acc, &(n, u)| match u {
        DurUnit::Day => acc.checked_add(n),
        DurUnit::Week => acc.checked_add(n.checked_mul(7)?),
        _ => None,
    })
}

/// The date `n` working days after `d` (before it when n < 0): Monday to Friday, and with `vn`
/// not a Vietnamese public holiday. None past 50 000 working days.
pub fn add_working_days(d: NaiveDate, n: i64, vn: bool) -> Option<NaiveDate> {
    if n.unsigned_abs() > 50_000 {
        return None;
    }
    let step = TimeDelta::days(n.signum());
    let mut left = n.abs();
    let mut cur = d;
    let mut year = None;
    let mut off: std::collections::HashSet<NaiveDate> = std::collections::HashSet::new();
    while left > 0 {
        cur = cur.checked_add_signed(step)?;
        if vn && year != Some(cur.year()) {
            year = Some(cur.year());
            off = vn_holidays(cur.year()).into_iter().map(|h| h.0).collect();
        }
        if cur.weekday().num_days_from_monday() < 5 && !off.contains(&cur) {
            left -= 1;
        }
    }
    Some(cur)
}

// ---------- meeting planner ----------

/// The most cities the meeting planner compares.
pub const MEET_MAX: usize = 4;

/// One city at one hour of the planner.
#[derive(Clone, Debug, PartialEq)]
pub struct MeetCell {
    pub local: NaiveDateTime,
    /// The whole hour starting here is inside the working day (Monday to Friday).
    pub work: bool,
}

/// One hour of the planner's day, seen in every city.
#[derive(Clone, Debug, PartialEq)]
pub struct MeetSlot {
    pub utc: DateTime<Utc>,
    pub cells: Vec<MeetCell>,
    /// Working hours in every city.
    pub all: bool,
}

/// The 24 hours of `day` on the first city's clock, each seen in every city, and whether it is a
/// working hour there (`from` to `to` o'clock, Monday to Friday, daylight saving applied).
pub fn meeting_slots(cities: &[&City], day: NaiveDate, from: u32, to: u32) -> Vec<MeetSlot> {
    let Some(first) = cities.first() else { return Vec::new() };
    let Some(noon) = day.and_hms_opt(12, 0, 0) else { return Vec::new() };
    // The first city's offset on that day, taken at its noon.
    let off0 = city_offset(first, Utc.from_utc_datetime(&(noon - TimeDelta::minutes(first.std as i64)))).0;
    let start = Utc.from_utc_datetime(&(day.and_time(NaiveTime::MIN) - TimeDelta::minutes(off0 as i64)));
    (0..24)
        .map(|h| {
            let utc = start + TimeDelta::hours(h);
            let cells: Vec<MeetCell> = cities
                .iter()
                .map(|c| {
                    let local = utc.naive_utc() + TimeDelta::minutes(city_offset(c, utc).0 as i64);
                    let m = local.hour() * 60 + local.minute();
                    let work = local.weekday().num_days_from_monday() < 5 && m >= from * 60 && m + 60 <= to * 60;
                    MeetCell { local, work }
                })
                .collect();
            let all = cells.iter().all(|c| c.work);
            MeetSlot { utc, cells, all }
        })
        .collect()
}

/// The runs of consecutive shared hours, as (first slot, slot after the last).
pub fn overlap_runs(slots: &[MeetSlot]) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let mut start = None;
    for (i, s) in slots.iter().enumerate() {
        match (s.all, start) {
            (true, None) => start = Some(i),
            (false, Some(a)) => {
                out.push((a, i));
                start = None;
            }
            _ => {}
        }
    }
    if let Some(a) = start {
        out.push((a, slots.len()));
    }
    out
}

/// For a day without shared hours: up to `n` hours that take the cities the least out of their
/// working day, as (slot, how far the worst-off city is from it in minutes), best first. Hours
/// that are on a weekend somewhere are left out.
pub fn nearest_hours(slots: &[MeetSlot], from: u32, to: u32, n: usize) -> Vec<(usize, u32)> {
    let (from, to) = (from as i64 * 60, to as i64 * 60);
    let mut v: Vec<(i64, i64, usize)> = slots
        .iter()
        .enumerate()
        .filter(|(_, s)| !s.cells.is_empty() && s.cells.iter().all(|c| c.local.weekday().num_days_from_monday() < 5))
        .map(|(i, s)| {
            let off = s.cells.iter().map(|c| {
                let m = i64::from(c.local.hour() * 60 + c.local.minute());
                // Before the day starts or after it ends, whichever is closer around the clock.
                if m < from {
                    (from - m).min(m + 60 + 1440 - to)
                } else if m + 60 > to {
                    (m + 60 - to).min(from + 1440 - m)
                } else {
                    0
                }
            });
            (off.clone().max().unwrap_or(0), off.sum(), i)
        })
        .collect();
    v.sort_unstable();
    v.into_iter().take(n).map(|(worst, _, i)| (i, worst as u32)).collect()
}

/// A run of shared hours in every city: "Hà Nội 14:00–16:00 · London 08:00–10:00"; a city that is
/// on another date than the first says so ("New York 21:00–22:00 (−1 ngày)").
pub fn run_text(cities: &[&City], slots: &[MeetSlot], a: usize, b: usize, en: bool) -> String {
    if a >= b || b > slots.len() {
        return String::new();
    }
    cities
        .iter()
        .enumerate()
        .map(|(i, c)| {
            let s = slots[a].cells[i].local;
            let e = slots[b - 1].cells[i].local + TimeDelta::hours(1);
            let day = match day_shift(slots[a].cells[0].local.date(), s.date()) {
                0 => String::new(),
                n => format!(" ({}{} {})", if n < 0 { '−' } else { '+' }, n.abs(), if en { "day" } else { "ngày" }),
            };
            format!("{} {}–{}{day}", if en { c.en } else { c.vi }, s.format("%H:%M"), e.format("%H:%M"))
        })
        .collect::<Vec<_>>()
        .join(" · ")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn utc(y: i32, mo: u32, d: u32, h: u32, mi: u32, s: u32) -> DateTime<Utc> {
        Utc.with_ymd_and_hms(y, mo, d, h, mi, s).unwrap()
    }

    fn now() -> DateTime<Utc> {
        utc(2026, 12, 12, 7, 0, 0)
    }

    // ---- timestamps ----

    #[test]
    fn unix_units_are_detected_by_size() {
        let t = utc(2023, 11, 14, 22, 13, 20);
        for (s, unit) in [("1700000000", Unit::Seconds), ("1700000000000", Unit::Millis), ("1700000000000000", Unit::Micros), ("1700000000000000000", Unit::Nanos)] {
            assert_eq!(parse_instant(s, now(), Zone::Utc), Ok((t, Source::Unix(unit))), "{s}");
        }
        assert_eq!(parse_instant("0", now(), Zone::Utc).unwrap().0, utc(1970, 1, 1, 0, 0, 0));
        assert_eq!(parse_instant("-86400", now(), Zone::Utc).unwrap().0, utc(1969, 12, 31, 0, 0, 0));
        assert_eq!(parse_instant("1_700_000_000", now(), Zone::Utc).unwrap().0, t);
    }

    #[test]
    fn unix_fractions_keep_sub_seconds() {
        let (d, _) = parse_instant("1700000000.25", now(), Zone::Utc).unwrap();
        assert_eq!(d.timestamp_subsec_millis(), 250);
        let (d, src) = parse_instant("1700000000123.5", now(), Zone::Utc).unwrap();
        assert_eq!(src, Source::Unix(Unit::Millis));
        assert_eq!(d.timestamp_subsec_nanos(), 123_500_000);
        let (d, _) = parse_instant("-1.5", now(), Zone::Utc).unwrap();
        assert_eq!(to_nanos(d), -1_500_000_000);
    }

    #[test]
    fn iso_and_rfc2822_inputs() {
        let t = utc(2024, 5, 1, 3, 0, 0);
        assert_eq!(parse_instant("2024-05-01T03:00:00Z", now(), Zone::Local), Ok((t, Source::Iso)));
        assert_eq!(parse_instant("2024-05-01T10:00:00+07:00", now(), Zone::Local), Ok((t, Source::Iso)));
        assert_eq!(parse_instant("2024-05-01 10:00:00+0700", now(), Zone::Local).unwrap().0, t);
        assert_eq!(parse_instant("2024-05-01T03:00Z", now(), Zone::Local).unwrap().0, t);
        assert_eq!(parse_instant("2024-05-01T03:00:00.250Z", now(), Zone::Local).unwrap().0.timestamp_subsec_millis(), 250);
        assert_eq!(parse_instant("Wed, 01 May 2024 10:00:00 +0700", now(), Zone::Local), Ok((t, Source::Rfc2822)));
    }

    #[test]
    fn naive_inputs_use_the_chosen_zone() {
        let ict = Zone::Fixed(420);
        let t = utc(2024, 5, 1, 3, 0, 0);
        for s in ["2024-05-01 10:00:00", "2024-05-01T10:00", "2024-05-01 10:00", "01/05/2024 10:00", "2024/05/01 10:00:00"] {
            assert_eq!(parse_instant(s, now(), ict), Ok((t, Source::Naive)), "{s}");
        }
        assert_eq!(parse_instant("2024-05-01", now(), Zone::Utc).unwrap().0, utc(2024, 5, 1, 0, 0, 0));
        assert_eq!(parse_instant("2024-05-01 10:00:00.5", now(), Zone::Utc).unwrap().0.timestamp_subsec_millis(), 500);
    }

    #[test]
    fn now_and_errors() {
        assert_eq!(parse_instant(" now ", now(), Zone::Utc), Ok((now(), Source::Now)));
        assert_eq!(parse_instant("bây giờ", now(), Zone::Utc).unwrap().1, Source::Now);
        assert_eq!(parse_instant("", now(), Zone::Utc), Err("empty"));
        assert_eq!(parse_instant("hello", now(), Zone::Utc), Err("format"));
        assert_eq!(parse_instant("2024-13-01", now(), Zone::Utc), Err("format"));
        assert_eq!(parse_instant("99999999999999999999999999", now(), Zone::Utc), Err("range"));
    }

    #[test]
    fn outputs_format() {
        let d = in_zone(utc(2026, 12, 12, 7, 3, 5), Zone::Fixed(420));
        assert_eq!(human(&d, false), "Thứ Bảy, 12/12/2026 14:03:05");
        assert_eq!(human(&d, true), "Saturday, 2026-12-12 14:03:05");
        assert_eq!(offset_label(420), "UTC+07:00");
        assert_eq!(offset_label(-210), "UTC-03:30");
        assert_eq!(offset_label(0), "UTC+00:00");
    }

    #[test]
    fn relative_words() {
        assert_eq!(relative(-3 * 3600 - 20, false), "3 giờ trước");
        assert_eq!(relative(-3 * 3600, true), "3 hours ago");
        assert_eq!(relative(2 * 86_400 + 5, false), "2 ngày nữa");
        assert_eq!(relative(60, true), "in 1 minute");
        assert_eq!(relative(2, false), "vừa xong");
        assert_eq!(relative(-400 * 86_400, true), "1 year ago");
        assert_eq!(relative(-45 * 86_400, false), "1 tháng trước");
    }

    #[test]
    fn spans_and_calendar_differences() {
        assert_eq!(span_words(93_784, false), "1 ngày 2 giờ 3 phút 4 giây");
        assert_eq!(span_words(3600, true), "1 hour");
        assert_eq!(span_words(0, true), "0 seconds");
        let a = NaiveDate::from_ymd_opt(2024, 1, 31).unwrap().and_hms_opt(10, 0, 0).unwrap();
        let b = NaiveDate::from_ymd_opt(2025, 3, 1).unwrap().and_hms_opt(12, 30, 15).unwrap();
        let (y, m, rest) = calendar_diff(a, b);
        assert_eq!((y, m), (1, 1));
        // 2024-01-31 + 13 months = 2025-02-28; then 1 day 02:30:15.
        assert_eq!(rest.num_seconds(), 86_400 + 2 * 3600 + 30 * 60 + 15);
        assert_eq!(calendar_words(b, a, false), "1 năm 1 tháng 1 ngày 02:30:15");
        assert_eq!(calendar_words(a, a, true), "00:00:00");
        let mon = NaiveDate::from_ymd_opt(2026, 12, 7).unwrap();
        assert_eq!(business_days(mon, mon + TimeDelta::days(7)), 5);
        assert_eq!(business_days(mon, mon + TimeDelta::days(12)), 10);
        assert_eq!(business_days(mon + TimeDelta::days(5), mon + TimeDelta::days(7)), 0);
    }

    #[test]
    fn iso_durations_and_numbers() {
        assert_eq!(iso_duration(1, 2, TimeDelta::seconds(3 * 86_400 + 4 * 3600 + 5 * 60 + 6)), "P1Y2M3DT4H5M6S");
        assert_eq!(iso_duration(0, 0, TimeDelta::zero()), "PT0S");
        assert_eq!(iso_duration(0, 0, TimeDelta::seconds(90 * 60)), "PT1H30M");
        assert_eq!(iso_duration(0, 1, TimeDelta::zero()), "P1M");
        assert_eq!(trim_float(1.5, 4), "1.5");
        assert_eq!(trim_float(2.0, 4), "2");
        assert_eq!(trim_float(1.0 / 24.0, 4), "0.0417");
    }

    #[test]
    fn durations_parse_and_add() {
        assert_eq!(parse_duration("1y 2mo 3w 4d 5h 6m 7s 8ms"), Some(vec![(1, DurUnit::Year), (2, DurUnit::Month), (3, DurUnit::Week), (4, DurUnit::Day), (5, DurUnit::Hour), (6, DurUnit::Minute), (7, DurUnit::Second), (8, DurUnit::Milli)]));
        assert_eq!(parse_duration("-90m"), Some(vec![(-90, DurUnit::Minute)]));
        assert_eq!(parse_duration("2 ngày 3 giờ"), Some(vec![(2, DurUnit::Day), (3, DurUnit::Hour)]));
        assert_eq!(parse_duration("P1Y2M3DT4H5M6S"), Some(vec![(1, DurUnit::Year), (2, DurUnit::Month), (3, DurUnit::Day), (4, DurUnit::Hour), (5, DurUnit::Minute), (6, DurUnit::Second)]));
        assert_eq!(parse_duration("PT90M"), Some(vec![(90, DurUnit::Minute)]));
        assert_eq!(parse_duration("2x"), None);
        assert_eq!(parse_duration(""), None);
        assert_eq!(parse_duration("P"), None);
        let t = utc(2024, 1, 31, 10, 0, 0);
        assert_eq!(add_duration(t, &parse_duration("1mo").unwrap(), Zone::Utc, false), Some(utc(2024, 2, 29, 10, 0, 0)));
        assert_eq!(add_duration(t, &parse_duration("1d 2h").unwrap(), Zone::Utc, true), Some(utc(2024, 1, 30, 8, 0, 0)));
        // Months on the wall clock of UTC+7: 31 Jan 23:00 there is still January.
        let late = utc(2024, 1, 31, 16, 0, 0);
        assert_eq!(add_duration(late, &[(1, DurUnit::Month)], Zone::Fixed(420), false), Some(utc(2024, 2, 29, 16, 0, 0)));
    }

    #[test]
    fn relative_inputs() {
        let n = now();
        assert_eq!(parse_instant("3 days ago", n, Zone::Utc), Ok((n - TimeDelta::days(3), Source::Relative)));
        assert_eq!(parse_instant("2 giờ trước", n, Zone::Utc).unwrap().0, n - TimeDelta::hours(2));
        assert_eq!(parse_instant("in 2h 30m", n, Zone::Utc).unwrap().0, n + TimeDelta::minutes(150));
        assert_eq!(parse_instant("1 tuần nữa", n, Zone::Utc).unwrap().0, n + TimeDelta::weeks(1));
        assert_eq!(parse_instant("sau 3 ngày", n, Zone::Utc).unwrap().0, n + TimeDelta::days(3));
        assert_eq!(parse_instant("+1d", n, Zone::Utc).unwrap().0, n + TimeDelta::days(1));
        assert_eq!(parse_instant("-90m", n, Zone::Utc).unwrap().0, n - TimeDelta::minutes(90));
        assert_eq!(parse_instant("now - 1w", n, Zone::Utc).unwrap().0, n - TimeDelta::weeks(1));
        assert_eq!(parse_instant("1 month ago", n, Zone::Utc).unwrap().0, utc(2026, 11, 12, 7, 0, 0));
        // Day words are midnight in the chosen zone: 07:00 UTC is 14:00 on the 12th at UTC+7.
        assert_eq!(parse_instant("hôm qua", n, Zone::Utc).unwrap().0, utc(2026, 12, 11, 0, 0, 0));
        assert_eq!(parse_instant("Today", n, Zone::Utc).unwrap().0, utc(2026, 12, 12, 0, 0, 0));
        assert_eq!(parse_instant("tomorrow", n, Zone::Fixed(420)).unwrap().0, utc(2026, 12, 12, 17, 0, 0));
        assert_eq!(parse_instant("14:30", n, Zone::Utc).unwrap().0, utc(2026, 12, 12, 14, 30, 0));
        assert_eq!(parse_instant("14:30:15", n, Zone::Fixed(420)).unwrap().0, utc(2026, 12, 12, 7, 30, 15));
        // A bare negative number is still a Unix time.
        assert_eq!(parse_instant("-86400", n, Zone::Utc).unwrap().1, Source::Unix(Unit::Seconds));
        assert_eq!(parse_instant("3 bananas ago", n, Zone::Utc), Err("format"));
        assert_eq!(parse_instant("now 5", n, Zone::Utc), Err("format"));
    }

    #[test]
    fn written_out_dates() {
        let t = utc(2024, 5, 1, 10, 0, 0);
        for s in ["1 May 2024 10:00", "01 May 2024 10:00:00", "May 1, 2024 10:00", "01.05.2024 10:00", "01-05-2024 10:00:00", "1 may 2024 10:00"] {
            assert_eq!(parse_instant(s, now(), Zone::Utc), Ok((t, Source::Naive)), "{s}");
        }
        for s in ["1 May 2024", "May 1, 2024", "01.05.2024", "01-05-2024", "1 May 2024"] {
            assert_eq!(parse_instant(s, now(), Zone::Utc).unwrap().0, utc(2024, 5, 1, 0, 0, 0), "{s}");
        }
        assert_eq!(parse_instant("2024-05-01 10:00:00 UTC", now(), Zone::Fixed(420)), Ok((t, Source::Iso)));
        assert_eq!(parse_instant("2024-05-01 10:00 GMT", now(), Zone::Fixed(420)).unwrap().0, t);
        // Apache / nginx access log time.
        assert_eq!(parse_instant("01/May/2024:17:00:00 +0700", now(), Zone::Utc).unwrap().0, t);
    }

    #[test]
    fn daylight_saving_rules() {
        let city = |id| city_by_id(id).unwrap();
        assert_eq!(city_offset(city("london"), utc(2026, 7, 1, 12, 0, 0)), (60, true));
        assert_eq!(city_offset(city("london"), utc(2026, 1, 15, 12, 0, 0)), (0, false));
        // EU 2026: 29 March 01:00 UTC to 25 October 01:00 UTC.
        assert!(!dst_on(Dst::Eu, 60, utc(2026, 3, 29, 0, 59, 59)));
        assert!(dst_on(Dst::Eu, 60, utc(2026, 3, 29, 1, 0, 0)));
        assert!(dst_on(Dst::Eu, 60, utc(2026, 10, 25, 0, 59, 59)));
        assert!(!dst_on(Dst::Eu, 60, utc(2026, 10, 25, 1, 0, 0)));
        // USA 2026: 8 March 02:00 EST (07:00 UTC) to 1 November 02:00 EDT (06:00 UTC).
        assert!(!dst_on(Dst::Us, -300, utc(2026, 3, 8, 6, 59, 59)));
        assert!(dst_on(Dst::Us, -300, utc(2026, 3, 8, 7, 0, 0)));
        assert!(dst_on(Dst::Us, -300, utc(2026, 11, 1, 5, 59, 59)));
        assert!(!dst_on(Dst::Us, -300, utc(2026, 11, 1, 6, 0, 0)));
        assert_eq!(city_offset(city("losangeles"), utc(2026, 7, 1, 0, 0, 0)), (-420, true));
        // Southern hemisphere: summer in January.
        assert_eq!(city_offset(city("sydney"), utc(2026, 1, 15, 0, 0, 0)), (660, true));
        assert_eq!(city_offset(city("sydney"), utc(2026, 7, 15, 0, 0, 0)), (600, false));
        assert_eq!(city_offset(city("auckland"), utc(2026, 1, 15, 0, 0, 0)), (780, true));
        assert_eq!(city_offset(city("hanoi"), utc(2026, 7, 1, 0, 0, 0)), (420, false));
        // Ids are unique and the default list exists.
        let mut ids: Vec<&str> = CITIES.iter().map(|c| c.id).collect();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), CITIES.len());
        assert!(Saved::default().clocks.iter().all(|id| city_by_id(id).is_some()));
        let d = |y, m, dd| NaiveDate::from_ymd_opt(y, m, dd).unwrap();
        assert_eq!(day_shift(d(2026, 12, 12), d(2026, 12, 11)), -1);
        assert_eq!(day_shift(d(2026, 12, 31), d(2027, 1, 1)), 1);
    }

    #[test]
    fn lunar_new_year_and_hung_kings_day() {
        let d = |y, m, dd| NaiveDate::from_ymd_opt(y, m, dd).unwrap();
        for (y, tet) in [(2020, d(2020, 1, 25)), (2023, d(2023, 1, 22)), (2024, d(2024, 2, 10)), (2025, d(2025, 1, 29)), (2026, d(2026, 2, 17)), (2027, d(2027, 2, 6))] {
            assert_eq!(lunar_to_solar(1, 1, y), Some(tet), "Tết {y}");
        }
        // 2020 and 2023 have a leap month (4 and 2).
        assert_eq!(lunar_to_solar(10, 3, 2020), Some(d(2020, 4, 2)));
        assert_eq!(lunar_to_solar(10, 3, 2023), Some(d(2023, 4, 29)));
        assert_eq!(lunar_to_solar(10, 3, 2024), Some(d(2024, 4, 18)));
        assert_eq!(lunar_to_solar(10, 3, 2025), Some(d(2025, 4, 7)));
    }

    #[test]
    fn vietnamese_holidays_and_working_days() {
        let d = |y, m, dd| NaiveDate::from_ymd_opt(y, m, dd).unwrap();
        let h = vn_holidays(2026);
        // 24/11 is a day off since 2026, 27/7 since 2027.
        assert_eq!((vn_holidays(2025).len(), h.len(), vn_holidays(2027).len()), (11, 12, 13));
        assert!(h.iter().any(|y| y.0 == d(2026, 11, 24)));
        for x in [d(2026, 1, 1), d(2026, 2, 16), d(2026, 2, 20), d(2026, 4, 30), d(2026, 5, 1), d(2026, 9, 1), d(2026, 9, 2)] {
            assert!(h.iter().any(|y| y.0 == x), "{x}");
        }
        assert!(h.windows(2).all(|w| w[0].0 <= w[1].0));
        // January 2026: 22 weekdays, New Year's Day is a Thursday.
        assert_eq!(vn_business_days(d(2026, 1, 1), d(2026, 2, 1)), Some((21, 1)));
        // The Tết week of 2026 (16–20 February, Monday to Friday) has no working day.
        assert_eq!(vn_business_days(d(2026, 2, 16), d(2026, 2, 21)), Some((0, 5)));
        assert_eq!(vn_business_days(d(2026, 2, 21), d(2026, 2, 16)), Some((0, 5)));
        assert_eq!(vn_business_days(d(2026, 3, 2), d(2026, 3, 9)), Some((5, 0)));
        assert_eq!(cron_count(0), 5);
        assert_eq!(cron_count(10), 10);
        assert_eq!(cron_count(17), 20);
        assert_eq!(cron_count(999), 50);
    }

    // ---- cron ----

    fn runs(expr: &str, after: DateTime<Utc>, n: usize) -> Vec<String> {
        parse_cron(expr).unwrap().next_runs(&after, &Utc, n).iter().map(|d| d.format("%Y-%m-%d %H:%M:%S").to_string()).collect()
    }

    #[test]
    fn cron_parses_fields() {
        let c = parse_cron("*/15 9-17 * * 1-5").unwrap();
        assert!(!c.has_seconds);
        assert_eq!(c.min.values(FieldKind::Minute), vec![0, 15, 30, 45]);
        assert_eq!(c.hour.values(FieldKind::Hour), (9..=17).collect::<Vec<_>>());
        assert_eq!(c.dow.values(FieldKind::Dow), vec![1, 2, 3, 4, 5]);
        assert_eq!(c.sec.values(FieldKind::Second), vec![0]);
        let c = parse_cron("0 0 12 * JAN,jul MON-FRI").unwrap();
        assert!(c.has_seconds);
        assert_eq!(c.mon.values(FieldKind::Month), vec![1, 7]);
        assert_eq!(c.dow.values(FieldKind::Dow), vec![1, 2, 3, 4, 5]);
        // 7 is Sunday.
        assert_eq!(parse_cron("0 0 * * 7").unwrap().dow.values(FieldKind::Dow), vec![0]);
        assert_eq!(parse_cron("0 0 * * 5-7").unwrap().dow.values(FieldKind::Dow), vec![0, 5, 6]);
        assert_eq!(parse_cron("5/20 * * * *").unwrap().min.values(FieldKind::Minute), vec![5, 25, 45]);
        assert_eq!(parse_cron("0 0 ? * WED").unwrap().dow.values(FieldKind::Dow), vec![3]);
        assert_eq!(parse_cron("@weekly").unwrap(), parse_cron("0 0 * * 0").unwrap());
        assert_eq!(parse_cron("@hourly").unwrap(), parse_cron("0 * * * *").unwrap());
    }

    #[test]
    fn cron_rejects_bad_expressions() {
        assert_eq!(parse_cron(""), Err(CronError::Empty));
        assert_eq!(parse_cron("* * * *"), Err(CronError::FieldCount(4)));
        assert_eq!(parse_cron("* * * * * * *"), Err(CronError::FieldCount(7)));
        assert_eq!(parse_cron("60 * * * *"), Err(CronError::Range(FieldKind::Minute, 60)));
        assert_eq!(parse_cron("* 24 * * *"), Err(CronError::Range(FieldKind::Hour, 24)));
        assert_eq!(parse_cron("* * 0 * *"), Err(CronError::Range(FieldKind::Dom, 0)));
        assert_eq!(parse_cron("*/0 * * * *"), Err(CronError::Step(FieldKind::Minute, "*/0".into())));
        assert!(matches!(parse_cron("5-1 * * * *"), Err(CronError::Bad(FieldKind::Minute, _))));
        assert!(matches!(parse_cron("a * * * *"), Err(CronError::Bad(FieldKind::Minute, _))));
        assert!(matches!(parse_cron("1,,2 * * * *"), Err(CronError::Bad(..))));
        assert!(matches!(parse_cron("? * * * *"), Err(CronError::Bad(..))));
        assert!(matches!(parse_cron("0 0 L * *"), Err(CronError::Unsupported(FieldKind::Dom, _))));
        assert!(matches!(parse_cron("0 0 * * 5#3"), Err(CronError::Unsupported(FieldKind::Dow, _))));
        assert_eq!(parse_cron("@reboot"), Err(CronError::Reboot));
        assert!(CronError::FieldCount(3).text(false).contains("đang có 3"));
        assert!(CronError::Range(FieldKind::Hour, 24).text(true).contains("0–23"));
    }

    #[test]
    fn cron_next_runs_from_a_fixed_time() {
        // Saturday 2026-12-12 07:00:00 UTC.
        let t = now();
        assert_eq!(runs("*/15 * * * *", t, 3), ["2026-12-12 07:15:00", "2026-12-12 07:30:00", "2026-12-12 07:45:00"]);
        assert_eq!(runs("0 9 * * 1-5", t, 3), ["2026-12-14 09:00:00", "2026-12-15 09:00:00", "2026-12-16 09:00:00"]);
        assert_eq!(runs("0 0 1 * *", t, 2), ["2027-01-01 00:00:00", "2027-02-01 00:00:00"]);
        assert_eq!(runs("30 8 29 2 *", t, 2), ["2028-02-29 08:30:00", "2032-02-29 08:30:00"]);
        assert_eq!(runs("*/20 * * * * *", t, 3), ["2026-12-12 07:00:20", "2026-12-12 07:00:40", "2026-12-12 07:01:00"]);
        // A time in the middle of a minute moves to the next whole minute.
        assert_eq!(runs("* * * * *", utc(2026, 12, 12, 7, 0, 30), 1), ["2026-12-12 07:01:00"]);
        // Both day fields restricted: either matches (13th or a Friday).
        assert_eq!(runs("0 0 13 * 5", t, 3), ["2026-12-13 00:00:00", "2026-12-18 00:00:00", "2026-12-25 00:00:00"]);
        // One restricted with "*": both must match.
        assert_eq!(runs("0 0 * 12 5", t, 2), ["2026-12-18 00:00:00", "2026-12-25 00:00:00"]);
        assert_eq!(runs("59 23 31 12 *", t, 1), ["2026-12-31 23:59:00"]);
        // Never: 30 February.
        assert!(runs("0 0 30 2 *", t, 1).is_empty());
    }

    #[test]
    fn cron_runs_in_a_fixed_offset() {
        let tz = FixedOffset::east_opt(7 * 3600).unwrap();
        let after = now().with_timezone(&tz); // 14:00 at UTC+7
        let c = parse_cron("0 9 * * *").unwrap();
        let r = c.next_runs(&after, &tz, 2);
        assert_eq!(r[0].to_rfc3339(), "2026-12-13T09:00:00+07:00");
        assert_eq!(r[1].to_rfc3339(), "2026-12-14T09:00:00+07:00");
    }

    #[test]
    fn cron_describes_in_both_languages() {
        let d = |e: &str, en: bool| parse_cron(e).unwrap().describe(en);
        assert_eq!(d("* * * * *", false), "Mỗi phút");
        assert_eq!(d("* * * * *", true), "Every minute");
        assert_eq!(d("*/5 * * * *", false), "Mỗi 5 phút");
        assert_eq!(d("0 9 * * 1-5", false), "Lúc 09:00, vào Thứ Hai đến Thứ Sáu");
        assert_eq!(d("0 9 * * 1-5", true), "At 09:00, on Monday through Friday");
        assert_eq!(d("0 * * * *", false), "Vào phút 0 của mỗi giờ");
        assert_eq!(d("0 * * * *", true), "At minute 0 of every hour");
        assert_eq!(d("@daily", false), "Lúc 00:00, mỗi ngày");
        assert_eq!(d("0 8,12,18 * * *", true), "At 08:00, 12:00 and 18:00, every day");
        assert_eq!(d("*/15 9-17 * * 1-5", false), "Mỗi 15 phút, trong giờ 9 đến 17, vào Thứ Hai đến Thứ Sáu");
        assert_eq!(d("0 0 1 1 *", true), "At 00:00, on day 1 of the month, in January");
        assert_eq!(d("0 0 1 1 *", false), "Lúc 00:00, vào ngày 1 trong tháng, trong tháng 1");
        assert_eq!(d("*/30 * * * * *", false), "Mỗi 30 giây");
        assert_eq!(d("15 * * * * *", true), "At second 15 of every minute");
        assert_eq!(d("30 15 10 * * *", false), "Lúc 10:15:30, mỗi ngày");
        assert_eq!(d("0 0 13 * 5", false), "Lúc 00:00, vào ngày 13 trong tháng hoặc vào Thứ Sáu");
        assert_eq!(d("0 12 */2 * *", true), "At 12:00, every 2 days");
    }

    #[test]
    fn cron_value_lists() {
        let c = parse_cron("0,1,2,3,10,20 * * * *").unwrap();
        assert_eq!(values_text(&c.min, FieldKind::Minute, false), "0–3, 10, 20");
        assert_eq!(values_text(&c.hour, FieldKind::Hour, true), "every value");
        assert_eq!(values_text(&c.dow, FieldKind::Dow, false), "mọi giá trị");
    }

    // ---- random ----

    /// A counter "random" source, so results are fixed.
    fn counter() -> Rng<impl FnMut(&mut [u8]) -> bool> {
        let mut n: u8 = 0;
        Rng::new(move |b: &mut [u8]| {
            for x in b {
                *x = n;
                n = n.wrapping_add(37);
            }
            true
        })
    }

    #[test]
    fn os_random_gives_bytes() {
        let mut a = [0u8; 32];
        let mut b = [0u8; 32];
        assert!(os_random(&mut a));
        assert!(os_random(&mut b));
        assert_ne!(a, b);
        let mut r = os_rng();
        for _ in 0..1000 {
            assert!(r.below(10) < 10);
            let x = r.range_i64(-5, 5);
            assert!((-5..=5).contains(&x));
        }
        assert!(!r.failed);
        let _ = r.range_i64(i64::MIN, i64::MAX);
    }

    #[test]
    fn uuid_versions_and_format() {
        let b = uuid_v4([0xff; 16]);
        assert_eq!(uuid_version(&b), 4);
        assert_eq!(b[8] >> 6, 0b10);
        let s = format_uuid(&b, false, true, false);
        assert_eq!(s, "ffffffff-ffff-4fff-bfff-ffffffffffff");
        assert_eq!(format_uuid(&uuid_v4([0; 16]), true, false, false), "00000000000040008000000000000000");
        assert_eq!(format_uuid(&uuid_v4([0xab; 16]), true, true, true), "{ABABABAB-ABAB-4BAB-ABAB-ABABABABABAB}");
        let ms = now().timestamp_millis() as u64;
        let v7 = uuid_v7(ms, [0; 10]);
        assert_eq!(uuid_version(&v7), 7);
        assert_eq!(v7[8] >> 6, 0b10);
        let mut back = [0u8; 8];
        back[2..].copy_from_slice(&v7[..6]);
        assert_eq!(u64::from_be_bytes(back), ms);
        let s = format_uuid(&v7, false, true, false);
        assert_eq!(s.len(), 36);
        assert_eq!(&s[14..15], "7");
        assert!(s.starts_with(&format!("{:08x}-{:04x}", ms >> 16, ms & 0xffff)));
        // Random v4 from the OS: dashes at 8, 13, 18, 23; version and variant set.
        let mut raw = [0u8; 16];
        assert!(os_random(&mut raw));
        let s = format_uuid(&uuid_v4(raw), false, true, false);
        let dash: Vec<usize> = s.char_indices().filter(|c| c.1 == '-').map(|c| c.0).collect();
        assert_eq!(dash, [8, 13, 18, 23]);
        assert_eq!(&s[14..15], "4");
        assert!(matches!(&s[19..20], "8" | "9" | "a" | "b"));
    }

    #[test]
    fn password_entropy() {
        let o = PwOpts::default();
        assert_eq!(o.pool(), 26 + 26 + 10 + SYMBOLS.chars().count());
        let bits = entropy_bits(o.pool(), 20);
        assert!((bits - 20.0 * (o.pool() as f64).log2()).abs() < 1e-9);
        assert!((entropy_bits(10, 4) - 13.2877).abs() < 1e-3);
        assert!((entropy_bits(16, 32) - 128.0).abs() < 1e-9);
        assert_eq!(entropy_bits(1, 50), 0.0);
        assert_eq!(strength(13.3), 0);
        assert_eq!(strength(40.0), 2);
        assert_eq!(strength(128.0), 4);
        let o = PwOpts { len: 12, lower: true, upper: true, digits: true, symbols: false, no_ambiguous: true };
        assert_eq!(o.pool(), 62 - AMBIGUOUS.chars().filter(|c| c.is_alphanumeric()).count());
    }

    #[test]
    fn passwords_have_every_set() {
        let o = PwOpts { len: 16, lower: true, upper: true, digits: true, symbols: true, no_ambiguous: true };
        let mut r = os_rng();
        for _ in 0..200 {
            let p = gen_password(&o, &mut r).unwrap();
            assert_eq!(p.chars().count(), 16);
            assert!(p.chars().any(|c| c.is_ascii_lowercase()));
            assert!(p.chars().any(|c| c.is_ascii_uppercase()));
            assert!(p.chars().any(|c| c.is_ascii_digit()));
            assert!(p.chars().any(|c| SYMBOLS.contains(c)));
            assert!(!p.chars().any(|c| AMBIGUOUS.contains(c)));
        }
        let none = PwOpts { lower: false, upper: false, digits: false, symbols: false, ..PwOpts::default() };
        assert_eq!(gen_password(&none, &mut r), None);
        let digits = PwOpts { len: 6, lower: false, upper: false, digits: true, symbols: false, no_ambiguous: false };
        let p = gen_password(&digits, &mut counter()).unwrap();
        assert!(p.chars().all(|c| c.is_ascii_digit()) && p.len() == 6);
    }

    #[test]
    fn random_strings() {
        let mut r = os_rng();
        let s = random_string("0123456789abcdef", 64, &mut r).unwrap();
        assert_eq!(s.len(), 64);
        assert!(s.chars().all(|c| c.is_ascii_hexdigit()));
        assert_eq!(random_string("", 5, &mut r), None);
        assert_eq!(random_string("aaa", 4, &mut r).as_deref(), Some("aaaa"));
        assert_eq!(random_string("đ", 2, &mut r).as_deref(), Some("đđ"));
    }

    // ---- duration formatter ----

    #[test]
    fn spans_are_read_in_every_notation() {
        assert_eq!(parse_span_ms("93784"), Some((93_784_000, false)));
        assert_eq!(parse_span_ms("1.5"), Some((1500, false)));
        assert_eq!(parse_span_ms("1:02:03"), Some((3_723_000, false)));
        assert_eq!(parse_span_ms("02:03"), Some((123_000, false)));
        assert_eq!(parse_span_ms("0:00:01.25"), Some((1250, false)));
        assert_eq!(parse_span_ms("1d 2h 3m 4s"), Some((93_784_000, false)));
        assert_eq!(parse_span_ms("PT1H30M"), Some((5_400_000, false)));
        assert_eq!(parse_span_ms("90 phút"), Some((5_400_000, false)));
        assert_eq!(parse_span_ms("-45m"), Some((-2_700_000, false)));
        assert_eq!(parse_span_ms("500ms"), Some((500, false)));
        assert_eq!(parse_span_ms("1y"), Some((365 * 86_400_000, true)));
        assert_eq!(parse_span_ms("P1M"), Some((30 * 86_400_000, true)));
        for bad in ["", "-", "abc", ".", "1:60", "1:2:3:4", "1.5:00", "1..2", "inf"] {
            assert_eq!(parse_span_ms(bad), None, "{bad}");
        }
    }

    #[test]
    fn spans_are_written_in_every_notation() {
        assert_eq!(compact_span(93_784_500), "1d 2h 3m 4s 500ms");
        assert_eq!(compact_span(0), "0s");
        assert_eq!(compact_span(-60_000), "-1m");
        assert_eq!(clock_span(93_784_000), "26:03:04");
        assert_eq!(clock_span(1500), "00:00:01.500");
        assert_eq!(clock_span(-3_600_000), "-01:00:00");
        assert_eq!(iso_span(93_784_500), "P1DT2H3M4.5S");
        assert_eq!(iso_span(0), "PT0S");
        assert_eq!(iso_span(86_400_000), "P1D");
        assert_eq!(iso_span(-1_800_000), "-PT30M");
        assert_eq!(iso_span(10_250), "PT10.25S");
        // What is written is read back.
        for ms in [1000, 93_784_000, 86_400_000, 59_000, 3_600_000 * 30] {
            assert_eq!(parse_span_ms(&iso_span(ms)).map(|x| x.0), Some(ms));
            assert_eq!(parse_span_ms(&compact_span(ms)).map(|x| x.0), Some(ms));
        }
    }

    #[test]
    fn working_days_are_added() {
        let d = |y, m, dd| NaiveDate::from_ymd_opt(y, m, dd).unwrap();
        // 2026-12-11 is a Friday.
        assert_eq!(add_working_days(d(2026, 12, 11), 1, false), Some(d(2026, 12, 14)));
        assert_eq!(add_working_days(d(2026, 12, 14), -1, false), Some(d(2026, 12, 11)));
        assert_eq!(add_working_days(d(2026, 12, 12), 0, false), Some(d(2026, 12, 12)));
        assert_eq!(add_working_days(d(2026, 12, 11), 5, false), Some(d(2026, 12, 18)));
        // 30/4 and 1/5 are holidays.
        assert_eq!(add_working_days(d(2026, 4, 29), 1, true), Some(d(2026, 5, 4)));
        assert_eq!(add_working_days(d(2026, 4, 29), 1, false), Some(d(2026, 4, 30)));
        assert_eq!(add_working_days(d(2026, 1, 1), 100_000, false), None);
        assert_eq!(whole_days(&[(2, DurUnit::Week), (1, DurUnit::Day)]), Some(15));
        assert_eq!(whole_days(&[(1, DurUnit::Day), (1, DurUnit::Hour)]), None);
    }

    // ---- meeting planner ----

    fn cities(ids: &[&str]) -> Vec<&'static City> {
        ids.iter().map(|i| city_by_id(i).unwrap()).collect()
    }

    #[test]
    fn meeting_overlaps() {
        let mon = NaiveDate::from_ymd_opt(2026, 12, 14).unwrap();
        let hl = cities(&["hanoi", "london"]);
        let s = meeting_slots(&hl, mon, 9, 18);
        assert_eq!(s.len(), 24);
        assert_eq!(s[0].utc, utc(2026, 12, 13, 17, 0, 0));
        assert_eq!(overlap_runs(&s), vec![(16, 18)]);
        assert_eq!(run_text(&hl, &s, 16, 18, true), "Hanoi / Ho Chi Minh City 16:00–18:00 · London 09:00–11:00");
        // New York has no hour in common with Hanoi.
        assert_eq!(overlap_runs(&meeting_slots(&cities(&["hanoi", "london", "newyork"]), mon, 9, 18)), vec![]);
        assert_eq!(overlap_runs(&meeting_slots(&cities(&["london", "newyork"]), mon, 9, 18)), vec![(14, 18)]);
        assert_eq!(overlap_runs(&meeting_slots(&cities(&["hanoi", "tokyo"]), mon, 9, 18)), vec![(9, 16)]);
        // Half-hour offsets: a whole hour must fit in the working day.
        assert_eq!(overlap_runs(&meeting_slots(&cities(&["hanoi", "delhi"]), mon, 9, 18)), vec![(11, 18)]);
        // Between the US and the EU daylight saving changes the gap is 4 hours.
        let mar = NaiveDate::from_ymd_opt(2026, 3, 16).unwrap();
        assert_eq!(overlap_runs(&meeting_slots(&cities(&["london", "newyork"]), mar, 9, 18)), vec![(13, 18)]);
        // Weekends have no working hours.
        let sat = NaiveDate::from_ymd_opt(2026, 12, 12).unwrap();
        assert!(meeting_slots(&cities(&["hanoi", "tokyo"]), sat, 9, 18).iter().all(|x| !x.all));
        assert!(meeting_slots(&[], mon, 9, 18).is_empty());
        assert_eq!(run_text(&hl, &s, 3, 3, true), "");
    }

    #[test]
    fn the_least_bad_hours_are_found() {
        let mon = NaiveDate::from_ymd_opt(2026, 12, 14).unwrap();
        let s = meeting_slots(&cities(&["hanoi", "london", "newyork"]), mon, 9, 18);
        // 19:00 in Hanoi is 07:00 in New York: both two hours out.
        assert_eq!(nearest_hours(&s, 9, 18, 3), vec![(19, 120), (18, 180), (20, 180)]);
        let sat = NaiveDate::from_ymd_opt(2026, 12, 12).unwrap();
        assert!(nearest_hours(&meeting_slots(&cities(&["hanoi", "tokyo"]), sat, 9, 18), 9, 18, 3).is_empty());
        assert!(nearest_hours(&[], 9, 18, 3).is_empty());
    }

    #[test]
    fn ids_give_their_creation_time() {
        let t = utc(2022, 2, 22, 19, 22, 22);
        // The examples of RFC 9562, the ULID specification and the MongoDB manual.
        for (s, v) in [("017F22E2-79B0-7CC3-98C4-DC0C0C07398F", 7), ("C232AB00-9414-11EC-B3C8-9F6BDECED846", 1), ("{1ec9414c-232a-6b00-b3c8-9f6bdeced846}", 6), ("urn:uuid:017f22e279b07cc398c4dc0c0c07398f", 7)] {
            assert_eq!(parse_instant(s, now(), Zone::Utc), Ok((t, Source::Id(IdKind::Uuid(v)))), "{s}");
        }
        let (d, src) = parse_instant("01ARYZ6S41TSV4RRFFQ69G5FAV", now(), Zone::Utc).unwrap();
        assert_eq!((d.timestamp_millis(), src), (1_469_918_176_385, Source::Id(IdKind::Ulid)));
        assert_eq!(parse_instant("507f1f77bcf86cd799439011", now(), Zone::Utc), Ok((utc(2012, 10, 17, 21, 13, 27), Source::Id(IdKind::ObjectId))));
        // A random UUID has no time, and near misses are not ids.
        assert_eq!(parse_instant("550e8400-e29b-41d4-a716-446655440000", now(), Zone::Utc), Err("uuid"));
        assert_eq!(parse_instant("01ARYZ6S41TSV4RRFFQ69G5FAU", now(), Zone::Utc), Err("format"));
        assert_eq!(parse_instant("{}", now(), Zone::Utc), Err("format"));
        assert_eq!(parse_instant("đđđđđđđđđđđđđ", now(), Zone::Utc), Err("format"));
    }

    #[test]
    fn relative_times_with_two_units() {
        assert_eq!(relative_fine(4920, false), "1 giờ 22 phút nữa");
        assert_eq!(relative_fine(-3660, true), "1 hour 1 minute ago");
        assert_eq!(relative_fine(7200, true), "in 2 hours");
        assert_eq!(relative_fine(2 * 86_400 + 3 * 3600 + 59, true), "in 2 days 3 hours");
        assert_eq!(relative_fine(600, false), "10 phút nữa");
        assert_eq!(relative_fine(40 * 86_400, false), "1 tháng nữa");
        assert_eq!(relative_fine(i64::MIN, true), relative(i64::MIN, true));
    }

    #[test]
    fn weekday_values_are_named() {
        let c = parse_cron("0 9 * * 1-5").unwrap();
        assert_eq!(values_text(&c.dow, FieldKind::Dow, false), "Thứ Hai–Thứ Sáu");
        let c = parse_cron("0 9 * * 0,6").unwrap();
        assert_eq!(values_text(&c.dow, FieldKind::Dow, true), "Sunday, Saturday");
    }

    #[test]
    fn overlap_runs_close_at_the_end() {
        let mon = NaiveDate::from_ymd_opt(2026, 12, 14).unwrap();
        let s = meeting_slots(&cities(&["hanoi", "bangkok"]), mon, 0, 24);
        assert_eq!(overlap_runs(&s), vec![(0, 24)]);
    }

    #[test]
    fn saved_settings_without_the_planner_still_load() {
        let s: Saved = serde_json::from_str(r#"{"page":"Cron"}"#).unwrap();
        assert_eq!(s.page, Page::Cron);
        assert_eq!((s.work_from, s.work_to, s.meet.len()), (9, 18, 3));
        let back: Saved = serde_json::from_str(&serde_json::to_string(&Saved { page: Page::Meet, ..Saved::default() }).unwrap()).unwrap();
        assert_eq!(back.page, Page::Meet);
    }

    #[test]
    fn other_epochs_and_far_years() {
        let t = utc(2024, 1, 1, 12, 0, 0);
        assert_eq!(trim_float(excel_serial(t), 6), "45292.5");
        assert_eq!(dotnet_ticks(t), Some(638_397_072_000_000_000));
        assert_eq!(windows_filetime(utc(1970, 1, 1, 0, 0, 0)), Some(116_444_736_000_000_000));
        assert_eq!(windows_filetime(utc(1600, 12, 31, 23, 59, 59)), None);
        assert_eq!(dotnet_ticks(utc(1, 1, 1, 0, 0, 0)), Some(0));
        // RFC 2822 has no room for five-digit years (chrono would panic).
        let far = from_nanos(1_000_000_000_000_000_000_000).unwrap();
        assert!(far.year() > 9999);
        assert_eq!(rfc2822(&far.fixed_offset()), None);
        assert!(rfc2822(&t.fixed_offset()).is_some());
        assert!(stamp_rows(far, now(), Zone::Utc, true).len() > 10);
        // Years outside 1..=9999 are not read (the world clock overflowed near chrono's limit),
        // and the helpers that shift by an offset do not panic there.
        for s in ["+262142-12-31T23:59:59Z", "1000000000000000000000", "-99999999999999", "now + 9000y"] {
            assert!(parse_instant(s, now(), Zone::Utc).is_err(), "{s}");
        }
        assert!(parse_instant("9999-12-31T23:59:59Z", now(), Zone::Utc).is_ok());
        assert!(parse_instant("0001-01-01T00:00:00Z", now(), Zone::Utc).is_ok());
        let max = DateTime::<Utc>::MAX_UTC;
        assert!(!dst_on(Dst::Us, -300, max));
        // Vancouver stays on daylight time since 8 March 2026.
        assert!(!dst_on(Dst::Bc, -480, utc(2026, 1, 15, 12, 0, 0)) && !dst_on(Dst::Bc, -480, utc(2025, 12, 1, 12, 0, 0)));
        assert!(dst_on(Dst::Bc, -480, utc(2026, 12, 25, 12, 0, 0)) && dst_on(Dst::Bc, -480, utc(2027, 1, 15, 12, 0, 0)));
        assert!(!dst_on(Dst::Eu, 120, max));
        let _ = city_offset(city_by_id("auckland").unwrap(), max);
        assert_eq!(clock_lines(&["auckland".to_string(), "losangeles".to_string()], max, true).len(), 1);
        assert_eq!(add_duration(now(), &[(9000, DurUnit::Year)], Zone::Utc, false), None);
        // A clock too long for i64 milliseconds is not read (it used to saturate).
        assert_eq!(parse_span_ms("99999999999999999999:00:00"), None);
    }

    #[test]
    fn cities_are_found_by_name_or_offset() {
        let c = |id| city_by_id(id).unwrap();
        assert!(city_matches(c("hanoi"), "ha noi", 420));
        assert!(city_matches(c("hanoi"), "HÀ NỘI", 420));
        assert!(city_matches(c("hanoi"), "ho chi", 420));
        assert!(city_matches(c("tokyo"), "", 540));
        assert!(city_matches(c("hanoi"), "+7", 420));
        assert!(city_matches(c("hanoi"), "UTC+7", 420));
        assert!(city_matches(c("hanoi"), "utc+07:00", 420));
        assert!(!city_matches(c("hanoi"), "+1", 420));
        assert!(!city_matches(c("hanoi"), "paris", 420));
        assert!(city_matches(c("delhi"), "+5", 330));
        assert!(city_matches(c("delhi"), "+5:30", 330));
        assert!(city_matches(c("newyork"), "-5", -300));
        assert!(!city_matches(c("newyork"), "+5", -300));
        assert!(city_matches(c("mexicocity"), "mexico", -360));
        assert_eq!(short_offset(-210), "-3:30");
        let lines = clock_lines(&["tokyo".to_string(), "nowhere".to_string(), "london".to_string()], utc(2026, 7, 1, 23, 30, 0), true);
        assert_eq!(lines, vec!["Tokyo: 08:30 · Thursday 2026-07-02 · UTC+09:00".to_string(), "London: 00:30 · Thursday 2026-07-02 · UTC+01:00 DST".to_string()]);
    }

    // ---- daylight saving in named zones ----

    fn ny() -> Zone {
        Zone::City("newyork")
    }

    fn naive(y: i32, mo: u32, d: u32, h: u32, mi: u32) -> NaiveDateTime {
        NaiveDate::from_ymd_opt(y, mo, d).unwrap().and_hms_opt(h, mi, 0).unwrap()
    }

    #[test]
    fn city_zones_know_skipped_and_repeated_hours() {
        let tz = CityTz(city_by_id("newyork").unwrap());
        // 2026: clocks go forward 8 March 02:00 EST and back 1 November 02:00 EDT.
        assert!(matches!(tz.from_local_datetime(&naive(2026, 3, 8, 2, 30)), LocalResult::None));
        assert!(matches!(tz.from_local_datetime(&naive(2026, 11, 1, 1, 30)), LocalResult::Ambiguous(..)));
        assert!(matches!(tz.from_local_datetime(&naive(2026, 7, 1, 12, 0)), LocalResult::Single(_)));
        assert_eq!(from_naive(naive(2026, 3, 8, 2, 30), ny()), None);
        assert_eq!(parse_instant("2026-03-08 02:30", now(), ny()), Err("gap"));
        // A repeated time is its first occurrence (daylight time).
        assert_eq!(from_naive(naive(2026, 11, 1, 1, 30), ny()), Some(utc(2026, 11, 1, 5, 30, 0)));
        assert_eq!(in_zone(utc(2026, 7, 1, 12, 0, 0), ny()).offset().local_minus_utc(), -4 * 3600);
        assert_eq!(in_zone(utc(2026, 1, 15, 12, 0, 0), ny()).offset().local_minus_utc(), -5 * 3600);
        assert_eq!(in_zone(utc(2026, 7, 1, 12, 0, 0), ny()).format("%H:%M").to_string(), "08:00");
        // Southern hemisphere: Sydney's clock goes back 5 April 2026 03:00 AEDT.
        let syd = Zone::City("sydney");
        assert_eq!(from_naive(naive(2026, 4, 5, 2, 30), syd), Some(utc(2026, 4, 4, 15, 30, 0)));
        assert_eq!(in_zone(utc(2026, 1, 15, 0, 0, 0), syd).offset().local_minus_utc(), 11 * 3600);
    }

    #[test]
    fn city_zones_are_saved_by_id() {
        let s = Saved { zone: ny(), ..Saved::default() };
        let json = serde_json::to_string(&s).unwrap();
        assert!(json.contains(r#""zone":{"City":"newyork"}"#), "{json}");
        let back: Saved = serde_json::from_str(&json).unwrap();
        assert_eq!(back.zone, ny());
        // Files from before cities keep their zone; an unknown city is the local zone.
        let old: Saved = serde_json::from_str(r#"{"zone":{"Fixed":420}}"#).unwrap();
        assert_eq!(old.zone, Zone::Fixed(420));
        let old: Saved = serde_json::from_str(r#"{"zone":"Utc"}"#).unwrap();
        assert_eq!(old.zone, Zone::Utc);
        let gone: Saved = serde_json::from_str(r#"{"zone":{"City":"atlantis"}}"#).unwrap();
        assert_eq!(gone.zone, Zone::Local);
    }

    #[test]
    fn days_are_added_on_the_wall_clock() {
        // 7 March 12:00 EST + 1 day is 8 March 12:00 EDT, 23 hours later; + 24 h is 13:00.
        let t = utc(2026, 3, 7, 17, 0, 0);
        assert_eq!(add_duration(t, &[(1, DurUnit::Day)], ny(), false), Some(utc(2026, 3, 8, 16, 0, 0)));
        assert_eq!(add_duration(t, &[(24, DurUnit::Hour)], ny(), false), Some(utc(2026, 3, 8, 17, 0, 0)));
        assert_eq!(add_duration(t, &[(1, DurUnit::Week)], ny(), false), Some(utc(2026, 3, 14, 16, 0, 0)));
        assert_eq!(add_duration(utc(2026, 3, 9, 16, 0, 0), &[(1, DurUnit::Day)], ny(), true), Some(utc(2026, 3, 8, 16, 0, 0)));
        // Landing in the skipped hour moves an hour on: 02:30 → 03:30 EDT.
        assert_eq!(add_duration(utc(2026, 3, 7, 7, 30, 0), &[(1, DurUnit::Day)], ny(), false), Some(utc(2026, 3, 8, 7, 30, 0)));
        // "1 day ago" across the autumn change.
        let n = utc(2026, 11, 1, 17, 0, 0); // 12:00 EST
        assert_eq!(parse_instant("1 day ago", n, ny()).unwrap().0, utc(2026, 10, 31, 16, 0, 0));
        // Fixed zones are unchanged: a day is 24 hours there.
        assert_eq!(add_duration(t, &[(1, DurUnit::Day)], Zone::Fixed(-300), false), Some(utc(2026, 3, 8, 17, 0, 0)));
    }

    fn city_runs(expr: &str, after: DateTime<Utc>, n: usize) -> Vec<String> {
        let tz = CityTz(city_by_id("newyork").unwrap());
        parse_cron(expr).unwrap().next_runs(&after.with_timezone(&tz), &tz, n).iter().map(|d| d.with_timezone(&Utc).format("%m-%d %H:%M").to_string()).collect()
    }

    #[test]
    fn cron_follows_vixie_across_clock_changes() {
        // Spring: a fixed-time job in the skipped hour runs at the change (03:00 EDT = 07:00 UTC).
        assert_eq!(city_runs("30 2 * * *", utc(2026, 3, 7, 17, 0, 0), 2), ["03-08 07:00", "03-09 06:30"]);
        // A wildcard job just goes on: 01:30 EST, then 03:00 EDT.
        assert_eq!(city_runs("*/30 * * * *", utc(2026, 3, 8, 6, 15, 0), 2), ["03-08 06:30", "03-08 07:00"]);
        // Autumn: a wildcard job runs in both passes of 01:00–02:00, every 30 minutes of real time.
        assert_eq!(city_runs("*/30 * * * *", utc(2026, 11, 1, 4, 45, 0), 5), ["11-01 05:00", "11-01 05:30", "11-01 06:00", "11-01 06:30", "11-01 07:00"]);
        // Starting inside the second pass.
        assert_eq!(city_runs("*/30 * * * *", utc(2026, 11, 1, 6, 10, 0), 2), ["11-01 06:30", "11-01 07:00"]);
        // A fixed-time job in the repeated hour runs once, in the first pass.
        assert_eq!(city_runs("30 1 * * *", utc(2026, 10, 31, 16, 0, 0), 2), ["11-01 05:30", "11-02 06:30"]);
        assert_eq!(city_runs("30 1 * * *", utc(2026, 11, 1, 6, 10, 0), 1), ["11-02 06:30"]);
    }

    #[test]
    fn cron_page_wakes_only_when_its_text_changes() {
        let n = utc(2026, 12, 12, 7, 0, 30);
        let s = std::time::Duration::from_secs(1);
        assert_eq!(cron_wake(n, Some(n + TimeDelta::minutes(10)), false), std::time::Duration::from_millis(30_020));
        assert_eq!(cron_wake(n, None, false), std::time::Duration::from_millis(30_020));
        assert_eq!(cron_wake(n, Some(n + TimeDelta::seconds(90)), false), s);
        assert_eq!(cron_wake(n, Some(n + TimeDelta::minutes(10)), true), s);
    }

    #[test]
    fn numbers_can_be_read_in_a_chosen_unit() {
        let n = now();
        // Eight digits that make a date are a date; otherwise still Unix seconds.
        assert_eq!(parse_instant("20240501", n, Zone::Utc), Ok((utc(2024, 5, 1, 0, 0, 0), Source::Naive)));
        assert_eq!(parse_instant("17000000", n, Zone::Utc).unwrap().1, Source::Unix(Unit::Seconds));
        assert_eq!(parse_instant("22000101", n, Zone::Utc).unwrap().1, Source::Unix(Unit::Seconds));
        let (d, src) = parse_instant_as("20240501", n, Zone::Utc, Some(Unit::Seconds)).unwrap();
        assert_eq!((d.timestamp(), src), (20_240_501, Source::Unix(Unit::Seconds)));
        let (d, src) = parse_instant_as("1700000000", n, Zone::Utc, Some(Unit::Millis)).unwrap();
        assert_eq!((d.timestamp_millis(), src), (1_700_000_000, Source::Unix(Unit::Millis)));
        assert_eq!(parse_instant_as("1700000000000", n, Zone::Utc, Some(Unit::Seconds)), Err("range"));
        // A huge number in seconds saturates instead of overflowing.
        assert_eq!(parse_instant_as(&"9".repeat(30), n, Zone::Utc, Some(Unit::Seconds)), Err("range"));
        assert_eq!(parse_instant_as(&format!("-{}", "9".repeat(30)), n, Zone::Utc, Some(Unit::Seconds)), Err("range"));
        // Above i128::MAX (but still a u128) it does not wrap round to a negative number.
        assert_eq!(parse_instant_as(&"3".repeat(39), n, Zone::Utc, Some(Unit::Nanos)), Err("range"));
        // Other inputs ignore the unit.
        assert_eq!(parse_instant_as("2024-05-01T03:00:00Z", n, Zone::Utc, Some(Unit::Nanos)).unwrap().1, Source::Iso);
        assert!(is_bare_number(" 1700000000 ") && is_bare_number("-1.5") && !is_bare_number("2024-05-01") && !is_bare_number(""));
    }

    #[test]
    fn more_input_forms_are_read() {
        let n = now();
        let at = utc(2023, 11, 14, 22, 13, 20);
        assert_eq!(parse_instant("@1700000000", n, Zone::Local), Ok((at, Source::Unix(Unit::Seconds))));
        assert_eq!(parse_instant("<t:1700000000:R>", n, Zone::Local), Ok((at, Source::Unix(Unit::Seconds))));
        assert_eq!(parse_instant("<t:1700000000>", n, Zone::Local).unwrap().0, at);
        assert_eq!(parse_instant("@", n, Zone::Utc), Err("format"));
        assert_eq!(parse_instant("@99999999999999999", n, Zone::Utc), Err("range"));
        let js = parse_instant("Wed May 01 2024 10:00:00 GMT+0700 (Indochina Time)", n, Zone::Utc);
        assert_eq!(js, Ok((utc(2024, 5, 1, 3, 0, 0), Source::JsDate)));
        assert_eq!(parse_instant("Wed May 01 2024 10:00:00 GMT+0000", n, Zone::Local).unwrap().0, utc(2024, 5, 1, 10, 0, 0));
        let log = parse_instant("2024-05-01 10:00:00,250", n, Zone::Utc).unwrap();
        assert_eq!((log.0.timestamp_subsec_millis(), log.1), (250, Source::Naive));
        // A comma elsewhere is not a fraction.
        assert!(parse_instant("May 1, 2024", n, Zone::Utc).is_ok());
        assert!(parse_instant("1,5", n, Zone::Utc).is_err());
        let rows = stamp_rows(utc(2024, 5, 1, 3, 0, 0), n, Zone::Utc, true);
        assert!(rows.iter().any(|(k, v)| k == "HTTP (RFC 7231)" && v == "Wed, 01 May 2024 03:00:00 GMT"));
        assert!(rows.iter().any(|(k, v)| k == "Discord" && v == "<t:1714532400:F>"));
        assert_eq!(http_date(from_nanos(1_000_000_000_000_000_000_000).unwrap()), None);
    }

    #[test]
    fn adding_up_to_chronos_last_hour_does_not_panic() {
        // 23:30 New York on the last day chrono knows: an hour later overflows; it is None, not a panic.
        let years = i64::from(NaiveDate::MAX.year() - 2026);
        assert_eq!(add_duration(utc(2027, 1, 1, 4, 30, 0), &[(years, DurUnit::Year)], ny(), false), None);
        // A long custom character set is read quickly and without repeats.
        let big: String = (0..200_000u32).filter_map(|i| char::from_u32(0x4e00 + i % 20_000)).collect();
        let mut rng = counter();
        let s = random_string(&big, 8, &mut rng).unwrap();
        assert_eq!(s.chars().count(), 8);
        assert_eq!(random_string("aab", 4, &mut counter()).unwrap().chars().filter(|c| !"ab".contains(*c)).count(), 0);
    }

    #[test]
    fn a_number_is_shown_in_every_unit() {
        let r = unit_readings(" 1700000000 ");
        assert_eq!(r.iter().map(|x| x.0).collect::<Vec<_>>(), [Unit::Seconds, Unit::Millis, Unit::Micros, Unit::Nanos]);
        assert_eq!(r[0].1, Some(utc(2023, 11, 14, 22, 13, 20)));
        assert_eq!(r[1].1.map(|d| d.timestamp_millis()), Some(1_700_000_000));
        assert_eq!(r[3].1.map(|d| d.timestamp_nanos_opt()), Some(Some(1_700_000_000)));
        // Too large in seconds is out of range there, but still a date in nanoseconds.
        let r = unit_readings("1700000000000000000");
        assert_eq!(r[0].1, None);
        assert_eq!(r[3].1, Some(utc(2023, 11, 14, 22, 13, 20)));
        // Not a bare number: nothing to show.
        assert!(unit_readings("2024-05-01").is_empty() && unit_readings("").is_empty());
    }

    #[test]
    fn durations_take_decimals() {
        assert_eq!(parse_duration("1.5h"), Some(vec![(1, DurUnit::Hour), (1_800_000, DurUnit::Milli)]));
        assert_eq!(parse_duration("-0.5d"), Some(vec![(0, DurUnit::Day), (-43_200_000, DurUnit::Milli)]));
        assert_eq!(parse_duration("2.0d"), Some(vec![(2, DurUnit::Day)]));
        // A term's own sign is absolute; a term without one takes the leading sign.
        let now = utc(2024, 5, 10, 12, 0, 0);
        for (s, h) in [("-1d -2h", -26), ("-1d-2h", -26), ("-1d +2h", -22), ("-1d 2h", -26), ("1d -2h", 22), ("+1d -2h", 22), ("+1d 2h", 26)] {
            assert_eq!(parse_span_ms(s), Some((h * 3_600_000, false)), "{s}");
            if s.starts_with(['-', '+']) {
                let want = now + TimeDelta::hours(h);
                assert_eq!(parse_relative(s, now, Zone::Utc), Some(want), "{s}");
                assert_eq!(parse_relative(&format!("now{s}"), now, Zone::Utc), Some(want), "now{s}");
            }
        }
        assert_eq!(parse_duration("--1d"), None);
        assert_eq!(parse_span_ms("- -1d"), None);
        for (s, ms) in [("PT1.5S", 1500), ("PT0,25S", 250), ("P1DT2H3M4.5S", 93_784_500), ("1.5 giờ", 5_400_000), ("0.5w", 302_400_000), ("1.25s 10ms", 1260)] {
            assert_eq!(parse_span_ms(s), Some((ms, false)), "{s}");
        }
        for bad in ["1.5y", "P1.5M", "1.h", "PT.5S", "PT1.2.3S", "PT1.S", "1..5h"] {
            assert_eq!(parse_duration(bad), None, "{bad}");
        }
        assert_eq!(parse_span_ms(&iso_span(-10_250)), Some((-10_250, false)));
        assert_eq!(span_words_ms(1500, true), "1 second 500 ms");
        assert_eq!(span_words_ms(-500, false), "−500 ms");
        assert_eq!(span_words_ms(60_000, true), "1 minute");
    }

    #[test]
    fn pasted_text_loses_its_quotes() {
        let n = now();
        let at = utc(2024, 5, 1, 10, 0, 0);
        for s in ["\"2024-05-01T10:00:00Z\",", "'2024-05-01 10:00'", "[01/May/2024:10:00:00 +0000]", "1714557600,", "\"1714557600\"", "2024-05-01 10:00 AM", "May 1, 2024 10:00 am"] {
            assert_eq!(parse_instant(s, n, Zone::Utc).map(|x| x.0), Ok(at), "{s}");
        }
        assert!(is_bare_number("\"1714557600\",") && unit_readings("1714557600,").len() == 4);
        assert_eq!(unquote("\""), "\"");
        assert_eq!(parse_instant("2:30 pm", n, Zone::Utc).map(|x| x.0), Ok(utc(2026, 12, 12, 14, 30, 0)));
        // 02:30 on the day New York's clocks go forward does not exist.
        assert_eq!(parse_instant("02:30", utc(2026, 3, 8, 12, 0, 0), ny()), Err("gap"));
    }

    #[test]
    fn crontab_lines_keep_their_command() {
        let cmd = |e: &str| parse_cron(e).map(|c| (c.has_seconds, c.command));
        assert_eq!(cmd("0 5 * * * /usr/bin/backup.sh --all"), Ok((false, "/usr/bin/backup.sh --all".into())));
        assert_eq!(cmd("0 5 * * *\troot  /usr/bin/x"), Ok((false, "root  /usr/bin/x".into())));
        assert_eq!(cmd("*/5 * * * * php artisan schedule:run"), Ok((false, "php artisan schedule:run".into())));
        assert_eq!(cmd("@daily /opt/x.sh"), Ok((false, "/opt/x.sh".into())));
        assert_eq!(cmd("\"0 5 * * 1\""), Ok((false, String::new())));
        assert_eq!(cmd("0 0 12 * * MON-FRI"), Ok((true, String::new())));
        // A mistyped sixth field is an error, not a command.
        assert!(matches!(parse_cron("0 0 9 * * MONDAY"), Err(CronError::Bad(FieldKind::Dow, _))));
        assert_eq!(parse_cron("0 0 9 ? * MON-FRI 2026"), Err(CronError::FieldCount(7)));
        assert_eq!(parse_cron("0 0 9 * * 8"), Err(CronError::Range(FieldKind::Dow, 8)));
        assert!(parse_cron("0 5 * * * đi /ở").is_err());
    }

    #[test]
    fn backwards_ranges_are_explained() {
        assert_eq!(backwards("22-5", FieldKind::Hour).as_deref(), Some("22-23,0-5"));
        assert_eq!(backwards("FRI-SUN", FieldKind::Dow).as_deref(), Some("5-6,0"));
        assert_eq!(backwards("12-2", FieldKind::Month).as_deref(), Some("12,1-2"));
        assert_eq!(backwards("1-5", FieldKind::Dow), None);
        assert_eq!(backwards("x-5", FieldKind::Hour), None);
        assert!(parse_cron("0 22-5 * * *").unwrap_err().text(true).contains("22-23,0-5"));
        assert!(parse_cron("0 0 L * *").unwrap_err().text(true).contains("28-31"));
    }

    #[test]
    fn cron_at_month_ends_and_leap_years() {
        // The 31st skips the shorter months.
        assert_eq!(runs("0 0 31 * *", utc(2027, 1, 31, 0, 0, 0), 3), ["2027-03-31 00:00:00", "2027-05-31 00:00:00", "2027-07-31 00:00:00"]);
        // 2100 is not a leap year: eight years between two runs.
        assert_eq!(runs("0 0 29 2 *", utc(2096, 1, 1, 0, 0, 0), 2), ["2096-02-29 00:00:00", "2104-02-29 00:00:00"]);
        assert_eq!(runs("59 23 28-31 2 *", utc(2028, 2, 1, 0, 0, 0), 3), ["2028-02-28 23:59:00", "2028-02-29 23:59:00", "2029-02-28 23:59:00"]);
        assert_eq!(runs("* * * * *", utc(2026, 12, 31, 23, 59, 0), 1), ["2027-01-01 00:00:00"]);
    }

    #[test]
    fn the_last_day_can_count_as_a_working_day() {
        let d = |dd| NaiveDate::from_ymd_opt(2026, 12, dd).unwrap();
        let count = |a, b, incl| {
            let (a, b) = day_span(a, b, incl);
            business_days(a, b)
        };
        // Monday 14 to Friday 18 December 2026.
        assert_eq!((count(d(14), d(18), false), count(d(14), d(18), true)), (4, 5));
        assert_eq!(count(d(18), d(14), true), 5);
        assert_eq!((count(d(14), d(14), true), count(d(12), d(12), true)), (1, 0));
    }

    #[test]
    fn a_pasted_column_is_a_list() {
        let list = |s: &str| instant_list(s, now(), Zone::Utc).iter().map(|x| x.1.map_or(-1, |d| d.timestamp())).collect::<Vec<_>>();
        assert_eq!(list("1700000000 1700000060"), [1_700_000_000, 1_700_000_060]);
        assert_eq!(list("[1700000000, 1700000060]"), [1_700_000_000, 1_700_000_060]);
        assert_eq!(list("\"2024-05-01T10:00:00Z\", 1700000000123,"), [1_714_557_600, 1_700_000_000]);
        // ULIDs with only two digits in them.
        assert_eq!(list("01HXABCDEFGHJKMNPQRSTVWXYZ 01HXABCDEFGHJKMNPQRSTVWXYZ").len(), 2);
        assert_eq!(list(&"1700000000 ".repeat(LIST_MAX + 5)).len(), LIST_MAX);
        // One moment, or anything unreadable among them, is not a list.
        assert!(list("1700000000").is_empty() && list("1700000000,").is_empty());
        assert!(list("1 May 2024").is_empty() && list("2024-05-01 10:00").is_empty());
        assert!(list("1700000000 xin chào").is_empty() && list("12 34").is_empty());
        // What a database or a log writes holds spaces; an unreadable line keeps its place.
        assert_eq!(list("2024-05-01 10:00:00 2024-05-01 10:00:05"), [1_714_557_600, 1_714_557_605]);
        assert_eq!(list("\"2024-05-01 10:00:00\", \"2024-05-01 17:00:00 +0700\""), [1_714_557_600, 1_714_557_600]);
        assert_eq!(list("2024-05-01 10:00:00,123  2024-05-01 10:00:05 UTC 1714557606"), [1_714_557_600, 1_714_557_605, 1_714_557_606]);
        assert_eq!(list("2024-05-01 2024-05-02"), [1_714_521_600, 1_714_608_000]);
        assert_eq!(list("created_at 1700000000 NULL 1700000060 1700000061"), [-1, 1_700_000_000, -1, 1_700_000_060, 1_700_000_061]);
        assert!(list("một hai 1700000000 1700000060").is_empty());
        assert_eq!(signed_span(303_000), "+5m 3s");
        assert_eq!(signed_span(-7_200_000), "−2h");
        assert_eq!(signed_span(0), "0s");
    }

    #[test]
    fn postgres_offsets_without_minutes() {
        let get = |s: &str| parse_instant(s, now(), Zone::Utc).map(|x| x.0);
        assert_eq!(get("2024-05-01 10:00:00+07"), Ok(utc(2024, 5, 1, 3, 0, 0)));
        assert_eq!(get("2024-05-01 10:00:00.5-05").map(|d| d.timestamp_millis()), Ok(utc(2024, 5, 1, 15, 0, 0).timestamp_millis() + 500));
        assert_eq!(get("2024-05-01T10:00:00+00"), Ok(utc(2024, 5, 1, 10, 0, 0)));
    }

    #[test]
    fn calendar_differences_keep_milliseconds() {
        let a = naive(2024, 5, 1, 10, 0);
        let b = a + TimeDelta::milliseconds(1500);
        assert_eq!(calendar_words(a, b, true), "00:00:01.500");
        assert_eq!(iso_duration(0, 0, b - a), "PT1.5S");
        assert_eq!(iso_duration(0, 1, TimeDelta::milliseconds(20)), "P1MT0.02S");
    }

    #[test]
    fn meeting_text_marks_another_day() {
        let mon = NaiveDate::from_ymd_opt(2026, 12, 14).unwrap();
        let c = cities(&["hanoi", "newyork"]);
        // 09:00 on Monday in Hanoi is 21:00 on Sunday in New York.
        assert_eq!(run_text(&c, &meeting_slots(&c, mon, 9, 18), 9, 10, true), "Hanoi / Ho Chi Minh City 09:00–10:00 · New York 21:00–22:00 (−1 day)");
    }
}
