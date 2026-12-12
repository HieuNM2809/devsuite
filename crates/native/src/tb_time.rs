//! Toolbox page "Thời gian & mã": a timestamp converter with a live clock (Unix seconds / ms / µs /
//! ns detected by size, ISO 8601, RFC 2822, local and UTC time, relative time), the difference
//! between two times and adding a duration, a cron explainer (5 or 6 fields, described in words,
//! the next 10 runs) and generators: UUID v4 / v7, passwords with their entropy, random strings
//! and numbers. Random bytes come from the OS CSPRNG. Settings go to native-tb-time.json.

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
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
enum DiffMode {
    #[default]
    Between,
    Add,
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
        }
    }
}

fn saved_path() -> PathBuf {
    devsuite_server::default_data_dir().join("native-tb-time.json")
}

fn load_saved() -> Saved {
    std::fs::read_to_string(saved_path()).ok().and_then(|t| serde_json::from_str::<Saved>(t.trim_start_matches('\u{feff}')).ok()).unwrap_or_default()
}

fn store_saved(s: &Saved) {
    // A screenshot run never writes the user's settings.
    if std::env::var_os("DEVSUITE_NATIVE_SHOT").is_some() {
        return;
    }
    if let Ok(t) = serde_json::to_string_pretty(s) {
        let _ = std::fs::write(saved_path(), t);
    }
}

pub struct State {
    s: Saved,
    loaded: bool,
    last_saved: Option<Saved>,
    dirty_at: Option<f64>,
    input: String,
    diff_mode: DiffMode,
    diff_a: String,
    diff_b: String,
    add_base: String,
    add_dur: String,
    add_sub: bool,
    cron_cache: Option<(String, Zone, Result<Cron, CronError>, Vec<DateTime<FixedOffset>>)>,
    uuids: Vec<[u8; 16]>,
    uuid_key: Option<(bool, usize)>,
    uuid_text: Vec<String>,
    uuid_fmt: Option<(bool, bool, bool, usize)>,
    pws: Vec<String>,
    pw_key: Option<(PwOpts, usize)>,
    rands: Vec<String>,
    rand_key: String,
}

impl Default for State {
    fn default() -> Self {
        State {
            s: Saved::default(),
            loaded: false,
            last_saved: None,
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
        }
    }
}

// ---------- small widgets ----------

fn copy(ctx: &egui::Context, text: &str) {
    ctx.copy_text(text.to_string());
    kit::toast(ctx, kit::Kind::Ok, t("Đã chép vào bộ nhớ tạm"));
}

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

/// A card title with actions on the right.
fn head(ui: &mut egui::Ui, p: &Palette, title: &str, right: impl FnOnce(&mut egui::Ui)) {
    ui.horizontal(|ui| {
        ui.set_min_height(26.0);
        ui.label(RichText::new(title).family(crate::theme::semibold()).size(13.5).color(p.fg));
        ui.with_layout(Layout::right_to_left(Align::Center), right);
    });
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

/// A label / value row with a copy button; the label goes above the value when narrow.
fn kv(ui: &mut egui::Ui, p: &Palette, label: &str, value: &str) {
    let narrow = ui.available_width() < 440.0;
    if narrow {
        ui.label(RichText::new(label).size(11.5).color(p.fg3));
    }
    ui.horizontal(|ui| {
        ui.set_min_height(26.0);
        if !narrow {
            cell(ui, 180.0, RichText::new(label).color(p.fg2));
        }
        let w = (ui.available_width() - 32.0).max(40.0);
        cell(ui, w, RichText::new(value).monospace().color(p.fg));
        copy_btn(ui, p, value);
    });
}

/// A status line: a coloured icon and a text.
fn status(ui: &mut egui::Ui, icon: &str, color: Color32, text: &str) {
    ui.horizontal_wrapped(|ui| {
        crate::icons::show(ui, icon, 14.0, color);
        ui.label(RichText::new(text).size(12.5).color(color));
    });
}

/// A scrolling list of generated values, each with its own copy button.
fn out_list(ui: &mut egui::Ui, p: &Palette, id: &str, items: &[String]) {
    egui::Frame::new().fill(p.bg).stroke(Stroke::new(1.0, p.border)).corner_radius(6).inner_margin(egui::Margin::symmetric(8, 4)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        let digits = items.len().to_string().len() as f32;
        egui::ScrollArea::vertical().id_salt(("tb-time-out", id)).max_height(360.0).auto_shrink([false, true]).show_rows(ui, 28.0, items.len(), |ui, range| {
            for i in range {
                ui.horizontal(|ui| {
                    ui.set_min_height(28.0);
                    if items.len() > 1 {
                        cell(ui, 10.0 + digits * 8.0, RichText::new(format!("{}", i + 1)).size(11.5).color(p.fg3));
                    }
                    let w = (ui.available_width() - 32.0).max(40.0);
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
    }
}

fn zone_combo(ui: &mut egui::Ui, zone: &mut Zone) {
    egui::ComboBox::from_id_salt("tb-time-zone").width(170.0).selected_text(zone_label(*zone)).show_ui(ui, |ui| {
        ui.selectable_value(zone, Zone::Local, zone_label(Zone::Local));
        ui.selectable_value(zone, Zone::Utc, "UTC");
        ui.separator();
        for m in OFFSETS {
            ui.selectable_value(zone, Zone::Fixed(m), offset_label(m));
        }
    })
    .response
    .on_hover_text(t("Múi giờ để đọc ngày giờ không có độ lệch và để hiển thị kết quả"));
}

/// A whole-number field that is 30 px tall.
fn number<N: egui::emath::Numeric>(ui: &mut egui::Ui, v: &mut N, range: std::ops::RangeInclusive<N>, width: f32) -> egui::Response {
    ui.add_sized([width, 30.0], egui::DragValue::new(v).range(range).speed(0.3))
}

fn labeled(ui: &mut egui::Ui, p: &Palette, text: &str) {
    ui.label(RichText::new(text).color(p.fg2));
}

// ---------- the page ----------

impl State {
    pub fn ui(&mut self, ui: &mut egui::Ui, p: &Palette) {
        if !self.loaded {
            self.loaded = true;
            self.s = load_saved();
            self.last_saved = Some(self.s.clone());
        }
        let en = crate::i18n::english();
        ui.spacing_mut().interact_size.y = 30.0;
        egui::Frame::new().fill(p.panel).inner_margin(egui::Margin { left: 12, right: 12, top: 6, bottom: 6 }).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                kit::seg(ui, p, &mut self.s.page, &[(Page::Stamp, t("Dấu thời gian")), (Page::Diff, t("Khoảng thời gian")), (Page::Cron, "Cron"), (Page::Gen, t("Bộ tạo"))]);
                if self.s.page != Page::Gen {
                    ui.add_space(6.0);
                    crate::icons::show(ui, "calendar", 14.0, p.fg3);
                    zone_combo(ui, &mut self.s.zone);
                }
            });
        });
        let y = ui.cursor().top();
        ui.painter().hline(ui.max_rect().x_range(), y, Stroke::new(1.0, p.border));
        egui::ScrollArea::vertical().id_salt("tb-time-scroll").auto_shrink([false, false]).show(ui, |ui| {
            egui::Frame::new().inner_margin(egui::Margin::same(12)).show(ui, |ui| {
                ui.set_width(ui.available_width());
                match self.s.page {
                    Page::Stamp => self.stamp_ui(ui, p, en),
                    Page::Diff => self.diff_ui(ui, p, en),
                    Page::Cron => self.cron_ui(ui, p, en),
                    Page::Gen => self.gen_ui(ui, p, en),
                }
            });
        });
        self.persist(ui.ctx());
    }

    fn persist(&mut self, ctx: &egui::Context) {
        if self.last_saved.as_ref() == Some(&self.s) {
            self.dirty_at = None;
            return;
        }
        let now = ctx.input(|i| i.time);
        let at = *self.dirty_at.get_or_insert(now);
        if now - at > 0.8 {
            store_saved(&self.s);
            self.last_saved = Some(self.s.clone());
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
        ui.ctx().request_repaint_after(std::time::Duration::from_millis(1005 - now.timestamp_subsec_millis().min(1000) as u64));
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
            kv(ui, p, t("Unix (giây)"), &now.timestamp().to_string());
            kv(ui, p, t("Unix (mili giây)"), &now.timestamp_millis().to_string());
            kv(ui, p, "ISO 8601 (UTC)", &now.to_rfc3339_opts(SecondsFormat::Secs, true));
        });

        card(ui, p, |ui| {
            head(ui, p, t("Chuyển đổi"), |_| {});
            if input_row(ui, p, &mut self.input, t("Số Unix, ISO 8601, RFC 2822 hoặc 2024-05-01 10:00")) {
                self.input = now.timestamp().to_string();
            }
            ui.add_space(4.0);
            if self.input.trim().is_empty() {
                ui.label(RichText::new(t("Ví dụ (bấm để thử):")).size(12.0).color(p.fg3));
                ui.horizontal_wrapped(|ui| {
                    for ex in ["1700000000", "1700000000123", "2024-05-01T10:00:00Z", "Wed, 01 May 2024 10:00:00 +0700", "2024-05-01 10:00"] {
                        if kit::btn(ui, p, "", ex).clicked() {
                            self.input = ex.into();
                        }
                    }
                });
                return;
            }
            match parse_instant(&self.input, now, zone) {
                Ok((_, src)) => status(ui, "ok", kit::GREEN, &tf(format!("Đã nhận dạng: {}", src.label(en)))),
                Err(e) => status(ui, "alert", kit::RED, parse_error_text(e, en)),
            }
        });

        let Ok((dt, _)) = parse_instant(&self.input, now, zone) else { return };
        card(ui, p, |ui| {
            head(ui, p, t("Kết quả"), |ui| {
                if kit::btn(ui, p, "copy", t("Chép tất cả")).clicked() {
                    let all = stamp_rows(dt, now, zone, en).iter().map(|(k, v)| format!("{k}: {v}")).collect::<Vec<_>>().join("\n");
                    copy(ui.ctx(), &all);
                }
            });
            for (k, v) in stamp_rows(dt, now, zone, en) {
                kv(ui, p, &k, &v);
            }
        });
    }

    // ---- differences and durations ----

    fn diff_ui(&mut self, ui: &mut egui::Ui, p: &Palette, en: bool) {
        let now = Utc::now();
        let zone = self.s.zone;
        let now_text = in_zone(now, zone).format("%Y-%m-%d %H:%M:%S").to_string();
        ui.horizontal_wrapped(|ui| {
            kit::seg(ui, p, &mut self.diff_mode, &[(DiffMode::Between, t("Khoảng cách giữa hai mốc")), (DiffMode::Add, t("Cộng / trừ thời lượng"))]);
        });
        ui.add_space(8.0);
        let hint = t("Số Unix, ISO 8601, RFC 2822 hoặc 2024-05-01 10:00");
        match self.diff_mode {
            DiffMode::Between => {
                if self.diff_a.is_empty() && self.diff_b.is_empty() {
                    self.diff_a = in_zone(now, zone).format("%Y-%m-%d 00:00:00").to_string();
                    self.diff_b = now_text.clone();
                }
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
                    if kit::btn(ui, p, "swap", t("Đổi chỗ")).clicked() {
                        std::mem::swap(&mut self.diff_a, &mut self.diff_b);
                    }
                });
                let [Some(a), Some(b)] = parsed else { return };
                card(ui, p, |ui| {
                    let rows = diff_rows(a, b, zone, en);
                    head(ui, p, t("Chênh lệch"), |ui| {
                        if kit::btn(ui, p, "copy", t("Chép tất cả")).clicked() {
                            copy(ui.ctx(), &rows.iter().map(|(k, v)| format!("{k}: {v}")).collect::<Vec<_>>().join("\n"));
                        }
                    });
                    for (k, v) in &rows {
                        kv(ui, p, k, v);
                    }
                });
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
                        status(ui, "alert", kit::RED, t("Không đọc được thời lượng. Ví dụ: 1d 2h 30m, -90m, 2 tuần, P1Y2M."));
                    } else {
                        status(ui, "ok", kit::GREEN, t("Năm và tháng cộng theo lịch (31/01 + 1 tháng = 28 hoặc 29/02), phần còn lại cộng đúng số giây."));
                    }
                });
                let (Some(b), Some(terms)) = (base, terms) else { return };
                card(ui, p, |ui| match add_duration(b, &terms, zone, self.add_sub) {
                    Some(r) => {
                        let rows = result_rows(r, now, zone, en);
                        head(ui, p, t("Kết quả"), |ui| {
                            if kit::btn(ui, p, "copy", t("Chép tất cả")).clicked() {
                                copy(ui.ctx(), &rows.iter().map(|(k, v)| format!("{k}: {v}")).collect::<Vec<_>>().join("\n"));
                            }
                        });
                        for (k, v) in &rows {
                            kv(ui, p, k, v);
                        }
                    }
                    None => status(ui, "alert", kit::RED, t("Kết quả nằm ngoài khoảng ngày giờ hợp lệ.")),
                });
            }
        }
        if [&self.diff_a, &self.diff_b, &self.add_base].iter().any(|s| s.trim().eq_ignore_ascii_case("now")) {
            ui.ctx().request_repaint_after(std::time::Duration::from_secs(1));
        }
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
        let stale = match &self.cron_cache {
            Some((e, z, _, runs)) => *e != self.s.cron || *z != zone || runs.first().is_some_and(|r| r.with_timezone(&Utc) <= now),
            None => true,
        };
        if stale {
            let parsed = parse_cron(&self.s.cron);
            let runs = parsed.as_ref().map(|c| runs_in(c, now, zone)).unwrap_or_default();
            self.cron_cache = Some((self.s.cron.clone(), zone, parsed, runs));
        }
        let Some((_, _, parsed, runs)) = &self.cron_cache else { return };
        let c = match parsed {
            Ok(c) => c,
            Err(e) => {
                card(ui, p, |ui| status(ui, "alert", kit::RED, &e.text(en)));
                return;
            }
        };
        card(ui, p, |ui| {
            let fields = if c.has_seconds { t("Hợp lệ · 6 trường (có giây)") } else { t("Hợp lệ · 5 trường") };
            status(ui, "ok", kit::GREEN, fields);
            ui.add_space(4.0);
            let words = c.describe(en);
            ui.horizontal(|ui| {
                let w = (ui.available_width() - 32.0).max(40.0);
                ui.allocate_ui_with_layout(egui::vec2(w, 26.0), Layout::left_to_right(Align::Center), |ui| {
                    ui.set_min_width(w);
                    ui.add(egui::Label::new(RichText::new(&words).size(16.0).family(crate::theme::semibold()).color(p.fg)).wrap());
                });
                copy_btn(ui, p, &words);
            });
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
                ui.horizontal(|ui| {
                    ui.set_min_height(26.0);
                    cell(ui, w1, RichText::new(k.name(en)).color(p.fg2));
                    cell(ui, w2, RichText::new(&f.src).monospace().color(p.accent));
                    let rest = ui.available_width().max(40.0);
                    cell(ui, rest, RichText::new(values_text(f, k, en)).color(p.fg));
                });
            }
        });
        card(ui, p, |ui| {
            let lines: Vec<String> = runs.iter().map(|r| r.to_rfc3339_opts(SecondsFormat::Secs, false)).collect();
            head(ui, p, &tf(format!("{} lần chạy tiếp theo", runs.len())), |ui| {
                if !lines.is_empty() && kit::btn(ui, p, "copy", t("Chép tất cả")).clicked() {
                    copy(ui.ctx(), &lines.join("\n"));
                }
            });
            ui.label(RichText::new(tf(format!("Theo {}", zone_label(zone)))).size(11.5).color(p.fg3));
            ui.add_space(4.0);
            if runs.is_empty() {
                status(ui, "info", p.fg3, t("Không có lần chạy nào trong 10 năm tới (ví dụ ngày 30/02)."));
            }
            for (i, r) in runs.iter().enumerate() {
                ui.horizontal(|ui| {
                    ui.set_min_height(26.0);
                    cell(ui, 24.0, RichText::new(format!("{}", i + 1)).size(11.5).color(p.fg3));
                    let narrow = ui.available_width() < 420.0;
                    let rel = relative((r.with_timezone(&Utc) - now).num_seconds(), en);
                    let w = (ui.available_width() - 32.0 - if narrow { 0.0 } else { 130.0 }).max(40.0);
                    cell(ui, w, RichText::new(human(r, en)).monospace().color(p.fg));
                    if !narrow {
                        cell(ui, 126.0, RichText::new(rel).size(12.0).color(p.fg3));
                    }
                    copy_btn(ui, p, &lines[i]);
                });
            }
        });
        card(ui, p, |ui| {
            let (open, _) = kit::section(ui, p, "tb-time-cron-help", t("Cú pháp"), 0, false, None);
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
                ui.label(RichText::new(t("Khi cả ngày trong tháng và thứ đều bị giới hạn, chỉ cần khớp một trong hai.")).color(p.fg2));
                ui.add_space(4.0);
                for (a, b) in rows {
                    ui.horizontal(|ui| {
                        cell(ui, 150.0, RichText::new(a).monospace().color(p.accent));
                        ui.label(RichText::new(b).color(p.fg));
                    });
                }
            }
        });
        // The relative times and the first run move with the clock.
        ui.ctx().request_repaint_after(std::time::Duration::from_secs(1));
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
                ui.add_space(8.0);
                labeled(ui, p, t("Số lượng"));
                number(ui, &mut self.s.uuid_n, 1..=1000, 64.0);
            });
            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                ui.checkbox(&mut self.s.uuid_upper, t("Chữ hoa"));
                ui.checkbox(&mut self.s.uuid_dashes, t("Có gạch nối"));
                ui.checkbox(&mut self.s.uuid_braces, t("Ngoặc { }"));
            });
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                again |= ui.add(kit::primary(t("Tạo mới"), p).min_size(egui::vec2(0.0, 30.0))).clicked();
                if kit::btn(ui, p, "copy", t("Chép tất cả")).clicked() {
                    copy(ui.ctx(), &self.uuid_text.join("\n"));
                }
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
            out_list(ui, p, "uuid", &self.uuid_text);
        }
    }

    fn pw_ui(&mut self, ui: &mut egui::Ui, p: &Palette, en: bool, again: bool) {
        let mut again = again;
        card(ui, p, |ui| {
            ui.horizontal_wrapped(|ui| {
                labeled(ui, p, t("Độ dài"));
                ui.add(egui::Slider::new(&mut self.s.pw.len, 4..=128).show_value(false));
                number(ui, &mut self.s.pw.len, 4..=128, 56.0);
                ui.add_space(8.0);
                labeled(ui, p, t("Số lượng"));
                number(ui, &mut self.s.pw_n, 1..=50, 56.0);
            });
            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                ui.checkbox(&mut self.s.pw.lower, "a–z");
                ui.checkbox(&mut self.s.pw.upper, "A–Z");
                ui.checkbox(&mut self.s.pw.digits, "0–9");
                ui.checkbox(&mut self.s.pw.symbols, "!@#$…").on_hover_text(SYMBOLS);
                ui.checkbox(&mut self.s.pw.no_ambiguous, t("Bỏ ký tự dễ nhầm")).on_hover_text(AMBIGUOUS.chars().map(|c| c.to_string()).collect::<Vec<_>>().join(" "));
            });
            ui.add_space(6.0);
            let pool = self.s.pw.pool();
            if pool == 0 {
                status(ui, "alert", kit::RED, t("Chọn ít nhất một nhóm ký tự."));
            } else {
                strength_bar(ui, p, entropy_bits(pool, self.s.pw.len), pool, en);
            }
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                again |= ui.add(kit::primary(t("Tạo mới"), p).min_size(egui::vec2(0.0, 30.0))).clicked();
                if kit::btn(ui, p, "copy", t("Chép tất cả")).clicked() {
                    copy(ui.ctx(), &self.pws.join("\n"));
                }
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
            out_list(ui, p, "pw", &self.pws);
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
                ui.add_space(8.0);
                labeled(ui, p, t("Số lượng"));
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
                    status(ui, "alert", kit::RED, t("Bộ ký tự đang trống."));
                } else {
                    strength_bar(ui, p, entropy_bits(n, self.s.rand_len), n, en);
                }
                ui.add_space(6.0);
            }
            ui.horizontal(|ui| {
                again |= ui.add(kit::primary(t("Tạo mới"), p).min_size(egui::vec2(0.0, 30.0))).clicked();
                if kit::btn(ui, p, "copy", t("Chép tất cả")).clicked() {
                    copy(ui.ctx(), &self.rands.join("\n"));
                }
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
            out_list(ui, p, "rand", &self.rands);
        }
    }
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
        ui.label(RichText::new(strength_label(level, en)).family(crate::theme::semibold()).color(colors[level]));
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
            status(ui, "alert", kit::RED, parse_error_text(e, en));
            None
        }
    }
}

fn runs_in(c: &Cron, now: DateTime<Utc>, zone: Zone) -> Vec<DateTime<FixedOffset>> {
    match zone {
        Zone::Local => c.next_runs(&now.with_timezone(&Local), &Local, 10).into_iter().map(|d| d.fixed_offset()).collect(),
        Zone::Utc => c.next_runs(&now, &Utc, 10).into_iter().map(|d| d.fixed_offset()).collect(),
        Zone::Fixed(m) => match FixedOffset::east_opt(m * 60) {
            Some(tz) => c.next_runs(&now.with_timezone(&tz), &tz, 10),
            None => Vec::new(),
        },
    }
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
        (format!("ISO 8601 ({})", zone_label(zone)), z.to_rfc3339_opts(SecondsFormat::AutoSi, false)),
        ("RFC 2822".to_string(), z.to_rfc2822()),
        (tf(format!("Giờ theo {}", zone_label(zone))), human(&z, en)),
    ];
    if zone != Zone::Utc {
        rows.push((t("Giờ UTC").to_string(), human(&dt.fixed_offset(), en)));
    }
    rows.push((t("Tương đối").to_string(), relative((dt - now).num_seconds(), en)));
    rows.push((t("Ngày trong năm · tuần ISO").to_string(), format!("{} · W{:02}", z.ordinal(), z.iso_week().week())));
    rows
}

/// The rows for a moment that was worked out (an addition).
fn result_rows(dt: DateTime<Utc>, now: DateTime<Utc>, zone: Zone, en: bool) -> Vec<(String, String)> {
    let z = in_zone(dt, zone);
    vec![
        (tf(format!("Giờ theo {}", zone_label(zone))), human(&z, en)),
        (format!("ISO 8601 ({})", zone_label(zone)), z.to_rfc3339_opts(SecondsFormat::AutoSi, false)),
        ("ISO 8601 (UTC)".to_string(), dt.to_rfc3339_opts(SecondsFormat::AutoSi, true)),
        (t("Unix (giây)").to_string(), dt.timestamp().to_string()),
        (t("Unix (mili giây)").to_string(), dt.timestamp_millis().to_string()),
        (t("Tương đối").to_string(), relative((dt - now).num_seconds(), en)),
    ]
}

/// The rows for the difference between two moments.
fn diff_rows(a: DateTime<Utc>, b: DateTime<Utc>, zone: Zone, en: bool) -> Vec<(String, String)> {
    let (za, zb) = (in_zone(a, zone).naive_local(), in_zone(b, zone).naive_local());
    let d = b - a;
    let ms = d.num_milliseconds();
    let secs = ms as f64 / 1000.0;
    let sign = if ms < 0 { "−" } else { "" };
    let (y, m, rest) = calendar_diff(za, zb);
    vec![
        (t("Theo lịch").to_string(), format!("{sign}{}", calendar_words(za, zb, en))),
        (t("Thời lượng").to_string(), span_words(d.num_seconds(), en)),
        ("ISO 8601".to_string(), format!("{}{}", if ms < 0 { "-" } else { "" }, iso_duration(y, m, rest))),
        (t("Tổng số tuần").to_string(), trim_float(secs / 604_800.0, 4)),
        (t("Tổng số ngày").to_string(), trim_float(secs / 86_400.0, 4)),
        (t("Tổng số giờ").to_string(), trim_float(secs / 3600.0, 4)),
        (t("Tổng số phút").to_string(), trim_float(secs / 60.0, 3)),
        (t("Tổng số giây").to_string(), trim_float(secs, 3)),
        (t("Tổng số mili giây").to_string(), ms.to_string()),
        (t("Ngày làm việc (thứ Hai–Sáu)").to_string(), business_days(za.date(), zb.date()).to_string()),
    ]
}

// ======================================================================================
// Logic: no egui below this line (unit tested).
// ======================================================================================

// ---------- time zones ----------

/// The zone that naive inputs are read in and results are shown in: this computer's local time,
/// UTC, or a fixed offset (minutes east of UTC). No tz database: fixed offsets only.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum Zone {
    #[default]
    Local,
    Utc,
    Fixed(i32),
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
    }
}

/// The instant of a wall-clock time in a zone (the earlier one when the clock is set back; None
/// in a gap when it is set forward).
pub fn from_naive(n: NaiveDateTime, z: Zone) -> Option<DateTime<Utc>> {
    match z {
        Zone::Local => Local.from_local_datetime(&n).earliest().map(|d| d.with_timezone(&Utc)),
        Zone::Utc => Some(Utc.from_utc_datetime(&n)),
        Zone::Fixed(m) => FixedOffset::east_opt(m * 60)?.from_local_datetime(&n).single().map(|d| d.with_timezone(&Utc)),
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

/// A Unix number ("1700000000", "-86400", "1700000000123", "1700000000.25"), unit detected.
fn parse_unix(s: &str) -> Option<(i128, Unit)> {
    let s: String = s.chars().filter(|c| *c != '_').collect();
    let (neg, body) = match s.strip_prefix('-') {
        Some(b) => (true, b),
        None => (false, s.strip_prefix('+').unwrap_or(&s)),
    };
    let (int, frac) = match body.split_once('.') {
        Some((i, f)) => (i, f),
        None => (body, ""),
    };
    if int.is_empty() || !int.bytes().all(|b| b.is_ascii_digit()) || !frac.bytes().all(|b| b.is_ascii_digit()) || int.len() > 30 {
        return None;
    }
    let iv: u128 = int.parse().ok()?;
    let unit = detect_unit(iv);
    let un = unit.nanos();
    let mut ns = iv as i128 * un;
    // The fraction is a fraction of the unit; digits past a nanosecond are dropped.
    let mut scale = un;
    for d in frac.bytes() {
        scale /= 10;
        if scale == 0 {
            break;
        }
        ns += (d - b'0') as i128 * scale;
    }
    Some((if neg { -ns } else { ns }, unit))
}

const NAIVE_FORMATS: [&str; 8] = ["%Y-%m-%dT%H:%M:%S%.f", "%Y-%m-%d %H:%M:%S%.f", "%Y-%m-%dT%H:%M", "%Y-%m-%d %H:%M", "%Y/%m/%d %H:%M:%S%.f", "%Y/%m/%d %H:%M", "%d/%m/%Y %H:%M:%S%.f", "%d/%m/%Y %H:%M"];
const DATE_FORMATS: [&str; 4] = ["%Y-%m-%d", "%Y/%m/%d", "%d/%m/%Y", "%Y%m%d"];
const OFFSET_FORMATS: [&str; 6] = ["%Y-%m-%dT%H:%M:%S%.f%:z", "%Y-%m-%d %H:%M:%S%.f%:z", "%Y-%m-%d %H:%M:%S%.f %:z", "%Y-%m-%dT%H:%M%:z", "%Y-%m-%dT%H:%M:%S%.f%z", "%Y-%m-%d %H:%M:%S%.f %z"];

/// Reads a timestamp in any of the supported forms. Naive date / times are read in `zone`.
pub fn parse_instant(input: &str, now: DateTime<Utc>, zone: Zone) -> Result<(DateTime<Utc>, Source), &'static str> {
    let s = input.trim();
    if s.is_empty() {
        return Err("empty");
    }
    let low = s.to_lowercase();
    if matches!(low.as_str(), "now" | "bây giờ" | "bay gio") {
        return Ok((now, Source::Now));
    }
    if let Some((ns, unit)) = parse_unix(s) {
        return from_nanos(ns).map(|d| (d, Source::Unix(unit))).ok_or("range");
    }
    if let Ok(d) = DateTime::parse_from_rfc3339(s) {
        return Ok((d.with_timezone(&Utc), Source::Iso));
    }
    // "…Z" without seconds, "…+0700", "… +07:00".
    let zfix = if s.ends_with('Z') || s.ends_with('z') { format!("{}+00:00", &s[..s.len() - 1]) } else { s.to_string() };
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
    Err("format")
}

/// The message for a parse error.
pub fn parse_error_text(e: &str, en: bool) -> &'static str {
    match (e, en) {
        ("range", false) => "Số quá lớn: ngoài khoảng ngày giờ hợp lệ.",
        ("range", true) => "Number too large: out of the valid date range.",
        ("gap", false) => "Giờ này không tồn tại trong múi giờ đã chọn (đổi giờ mùa hè).",
        ("gap", true) => "This time does not exist in the chosen zone (daylight saving change).",
        (_, false) => "Không nhận dạng được. Dùng số Unix, ISO 8601 (2024-05-01T10:00:00Z), RFC 2822 hoặc 2024-05-01 10:00.",
        (_, true) => "Not recognised. Use a Unix number, ISO 8601 (2024-05-01T10:00:00Z), RFC 2822 or 2024-05-01 10:00.",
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
    out.push(format!("{:02}:{:02}:{:02}", s % 86_400 / 3600, s % 3600 / 60, s % 60));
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

/// Reads "1y 2mo 3w 4d 5h 6m 7s 8ms", "-90m", "2 ngày 3 giờ" or ISO 8601 "P1Y2M3DT4H5M6S" / "PT90M" / "P2W".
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
        let mut time = false;
        for c in up[1..].chars() {
            match c {
                'T' if num.is_empty() => time = true,
                '0'..='9' => num.push(c),
                _ => {
                    let n: i64 = num.parse().ok()?;
                    num.clear();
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
                    out.push((n * sign, u));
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
        let mut term_sign = sign;
        if chars[i] == '-' || chars[i] == '+' {
            if chars[i] == '-' {
                term_sign = -sign;
            }
            i += 1;
        }
        let st = i;
        while i < chars.len() && chars[i].is_ascii_digit() {
            i += 1;
        }
        if st == i {
            return None;
        }
        let n: i64 = chars[st..i].iter().collect::<String>().parse().ok()?;
        while i < chars.len() && chars[i].is_whitespace() {
            i += 1;
        }
        let us = i;
        while i < chars.len() && chars[i].is_alphabetic() {
            i += 1;
        }
        let u = dur_unit(&chars[us..i].iter().collect::<String>())?;
        out.push((n * term_sign, u));
    }
    (!out.is_empty()).then_some(out)
}

/// Adds a duration: years and months on the wall clock of `zone` (31 Jan + 1 month = 28/29 Feb),
/// the rest as exact time.
pub fn add_duration(t: DateTime<Utc>, terms: &[(i64, DurUnit)], zone: Zone, negate: bool) -> Option<DateTime<Utc>> {
    let sg = if negate { -1 } else { 1 };
    let mut months: i64 = 0;
    let mut ms: i64 = 0;
    for &(n, u) in terms {
        let n = n.checked_mul(sg)?;
        match u {
            DurUnit::Year => months = months.checked_add(n.checked_mul(12)?)?,
            DurUnit::Month => months = months.checked_add(n)?,
            DurUnit::Week => ms = ms.checked_add(n.checked_mul(604_800_000)?)?,
            DurUnit::Day => ms = ms.checked_add(n.checked_mul(86_400_000)?)?,
            DurUnit::Hour => ms = ms.checked_add(n.checked_mul(3_600_000)?)?,
            DurUnit::Minute => ms = ms.checked_add(n.checked_mul(60_000)?)?,
            DurUnit::Second => ms = ms.checked_add(n.checked_mul(1000)?)?,
            DurUnit::Milli => ms = ms.checked_add(n)?,
        }
    }
    let mut t = t;
    if months != 0 {
        let wall = in_zone(t, zone).naive_local();
        let m = Months::new(u32::try_from(months.unsigned_abs()).ok()?);
        let moved = if months > 0 { wall.checked_add_months(m)? } else { wall.checked_sub_months(m)? };
        // Keep the offset the time had (fixed zones), or ask the local zone again.
        t = from_naive(moved, zone).or_else(|| from_naive(moved + TimeDelta::hours(1), zone))?;
    }
    t.checked_add_signed(TimeDelta::try_milliseconds(ms)?)
}

// ---------- cron ----------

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

/// Reads a 5-field (minute hour day month weekday) or 6-field (second first) expression, or a
/// macro (@hourly, @daily, @weekly, @monthly, @yearly).
pub fn parse_cron(expr: &str) -> Result<Cron, CronError> {
    let e = expr.trim();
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

    /// The first run strictly after `after`, on the wall clock of `tz`.
    pub fn next_after<Tz: TimeZone>(&self, after: &DateTime<Tz>, tz: &Tz) -> Option<DateTime<Tz>> {
        let start = after.naive_local();
        let mut t = start.with_nanosecond(0)? + TimeDelta::seconds(1);
        if !self.has_seconds && t.second() != 0 {
            t = t.with_second(0)? + TimeDelta::minutes(1);
        }
        let limit = start.year() + 9;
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
            match tz.from_local_datetime(&t) {
                LocalResult::Single(x) if x > *after => return Some(x),
                LocalResult::Ambiguous(a, b) => {
                    if a > *after {
                        return Some(a);
                    }
                    if b > *after {
                        return Some(b);
                    }
                }
                _ => {}
            }
            // Skipped by a clock change (or not after `after`): try the next second.
            t += TimeDelta::seconds(1);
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
    // Runs of three or more as "a–b".
    let mut out: Vec<String> = Vec::new();
    let mut i = 0;
    while i < vals.len() {
        let mut j = i;
        while j + 1 < vals.len() && vals[j + 1] == vals[j] + 1 {
            j += 1;
        }
        if j >= i + 2 {
            out.push(format!("{}–{}", vals[i], vals[j]));
        } else {
            for v in &vals[i..=j] {
                out.push(v.to_string());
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
    let mut cs: Vec<char> = Vec::new();
    for c in charset.chars() {
        if !cs.contains(&c) {
            cs.push(c);
        }
    }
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
    if h != 0 || mi != 0 || sec != 0 || out.len() == 1 {
        out.push('T');
        for (n, u) in [(h, 'H'), (mi, 'M')] {
            if n != 0 {
                out.push_str(&format!("{n}{u}"));
            }
        }
        if sec != 0 || out.ends_with('T') {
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
}
