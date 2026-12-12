//! "Tiện ích" (Toolbox): small developer utilities, one page each (`tb_*.rs`), behind a
//! searchable, grouped list on the left. Each page's state is made the first time the page is
//! shown and kept while the app runs, so switching pages loses nothing.

use eframe::egui::{self, Color32, RichText, Sense, Stroke, Vec2};
use serde::{Deserialize, Serialize};

use crate::i18n::t;
use crate::kit;
use crate::theme::Palette;

/// The toolbox's own colour (logo square, selection bar).
pub const ACCENT: Color32 = Color32::from_rgb(13, 148, 136);
/// The list's width, and below which content width it folds to icons only.
const LIST_W: f32 = 236.0;
const LIST_ICONS_W: f32 = 52.0;
const FOLD_BELOW: f32 = 760.0;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Group {
    Dev,
    Text,
    System,
    Design,
    Notes,
}

impl Group {
    const ALL: [Group; 5] = [Group::Dev, Group::Text, Group::System, Group::Design, Group::Notes];
    fn name(self) -> &'static str {
        match self {
            Group::Dev => t("LẬP TRÌNH"),
            Group::Text => t("VĂN BẢN"),
            Group::System => t("HỆ THỐNG"),
            Group::Design => t("THIẾT KẾ"),
            Group::Notes => t("GHI CHÉP"),
        }
    }
}

/// One line per page: variant, module, saved id, icon, name, one-line description, group.
/// Adding a page is one line here (and its `mod` line in main.rs).
macro_rules! pages {
    ($( $v:ident, $m:ident, $id:literal, $icon:literal, $name:literal, $desc:literal, $group:ident; )*) => {
        #[derive(Clone, Copy, PartialEq, Eq, Debug)]
        pub enum Page { $($v),* }

        impl Page {
            pub const ALL: &'static [Page] = &[$(Page::$v),*];
            pub fn id(self) -> &'static str { match self { $(Page::$v => $id),* } }
            fn icon(self) -> &'static str { match self { $(Page::$v => $icon),* } }
            /// The untranslated name and description (the i18n keys), for search in both languages.
            fn keys(self) -> (&'static str, &'static str) { match self { $(Page::$v => ($name, $desc)),* } }
            fn group(self) -> Group { match self { $(Page::$v => Group::$group),* } }
        }

        /// Every page's state, made on first use.
        #[derive(Default)]
        struct Pages { $($m: Option<Box<crate::$m::State>>),* }

        impl Pages {
            fn ui(&mut self, page: Page, ui: &mut egui::Ui, p: &Palette) {
                match page { $(Page::$v => self.$m.get_or_insert_with(Default::default).ui(ui, p)),* }
            }
        }
    };
}

pages! {
    Json,     tb_json,     "json",     "braces",   "JSON",                "Định dạng, kiểm tra, truy vấn, đổi CSV, sinh kiểu", Dev;
    Calc,     tb_calc,     "calc",     "calculator", "Máy tính lập trình", "Biểu thức, hệ cơ số, bit, dung lượng, thời gian", Dev;
    Format,   tb_format,   "format",   "brackets", "Định dạng mã",        "SQL, XML/HTML, CSS, YAML ↔ JSON, query ↔ JSON", Dev;
    Fake,     tb_fake,     "fake",     "table",    "Dữ liệu mẫu",         "Sinh dữ liệu giả: JSON, CSV, SQL INSERT, Markdown", Dev;
    Encode,   tb_encode,   "encode",   "key",      "Mã hoá & Hash",       "Base64, URL, Hex, JWT, SHA, HMAC",          Dev;
    Units,    tb_units,    "units",    "swap",     "Đổi đơn vị",          "Dung lượng, tốc độ, thời gian, độ dài, nhiệt độ, CSS…", Dev;
    Time,     tb_time,     "time",     "clock",    "Thời gian & Tạo mã",  "Timestamp, khoảng thời gian, cron, UUID, mật khẩu", Dev;
    Text,     tb_text,     "text",     "text",     "Xử lý văn bản",       "Đổi chữ hoa/thường, bỏ dấu, sắp xếp dòng, tìm thay, lorem", Text;
    Unicode,  tb_unicode,  "unicode",  "hash",     "Ký tự Unicode",       "Soi từng ký tự, làm sạch ký tự lạ, NFC/NFD, tra mã", Text;
    Regex,    tb_regex,    "regex",    "regex",    "Kiểm tra Regex",      "Thử biểu thức chính quy, thay thế, tách, giải thích", Text;
    Diff,     tb_diff,     "diff",     "diff",     "So sánh văn bản",     "Diff hai đoạn văn bản hoặc hai tệp",        Text;
    Sysmon,   tb_sysmon,   "sysmon",   "activity", "Giám sát hệ thống",   "CPU, bộ nhớ, tiến trình, cổng đang mở",     System;
    Logview,  tb_logview,  "logs",     "list",     "Xem file log",        "Mở log nhiều GB, lọc theo mức, regex, theo dõi", System;
    Env,      tb_env,      "env",      "sliders",  "Biến môi trường",     "Biến môi trường, PATH, tìm lệnh, phiên bản công cụ", System;
    Net,      tb_net,      "net",      "globe",    "Mạng",                "IP/CIDR, tra DNS, kiểm tra cổng, card mạng", System;
    Color,    tb_color,    "color",    "color",    "Màu sắc",             "Chọn màu, đổi định dạng, độ tương phản",    Design;
    Image,    tb_image,    "image",    "image",    "Ảnh",                 "Xem, đổi cỡ, cắt, đổi định dạng, data URI, SVG", Design;
    Qr,       tb_qr,       "qr",       "qr",       "Mã QR",               "Tạo mã QR cho văn bản, Wi-Fi, danh bạ", Design;
    Timer,    tb_timer,    "timer",    "timer",    "Hẹn giờ",             "Bấm giờ, đếm ngược, Pomodoro", Notes;
    Cheat,    tb_cheat,    "cheat",    "help",     "Tra cứu nhanh",       "Git, Docker, SQL, Regex, HTTP, Vim, kubectl…", Notes;
    Notes,    tb_notes,    "notes",    "note",     "Ghi chú",             "Ghi chú Markdown và việc cần làm",          Notes;
    Snippets, tb_snippets, "snippets", "snippet",  "Đoạn mã",             "Kho đoạn mã, lệnh hay dùng",                Notes;
}

impl Page {
    fn name(self) -> &'static str {
        t(self.keys().0)
    }
    fn desc(self) -> &'static str {
        t(self.keys().1)
    }
    fn from_id(s: &str) -> Option<Page> {
        Page::ALL.iter().copied().find(|p| p.id() == s)
    }
    /// Whether every word of `q` is in the page's name or description, in either language,
    /// ignoring case and Vietnamese marks.
    fn matches(self, q: &str) -> bool {
        let (n, d) = self.keys();
        let hay = fold(&format!("{n} {d} {} {} {}", self.name(), self.desc(), self.id()));
        fold(q).split_whitespace().all(|w| hay.contains(w))
    }
}

/// Lower case without Vietnamese marks ("Mã hoá" → "ma hoa").
fn fold(s: &str) -> String {
    s.chars()
        .flat_map(char::to_lowercase)
        .map(|c| match c {
            'à' | 'á' | 'ả' | 'ã' | 'ạ' | 'ă' | 'ằ' | 'ắ' | 'ẳ' | 'ẵ' | 'ặ' | 'â' | 'ầ' | 'ấ' | 'ẩ' | 'ẫ' | 'ậ' => 'a',
            'è' | 'é' | 'ẻ' | 'ẽ' | 'ẹ' | 'ê' | 'ề' | 'ế' | 'ể' | 'ễ' | 'ệ' => 'e',
            'ì' | 'í' | 'ỉ' | 'ĩ' | 'ị' => 'i',
            'ò' | 'ó' | 'ỏ' | 'õ' | 'ọ' | 'ô' | 'ồ' | 'ố' | 'ổ' | 'ỗ' | 'ộ' | 'ơ' | 'ờ' | 'ớ' | 'ở' | 'ỡ' | 'ợ' => 'o',
            'ù' | 'ú' | 'ủ' | 'ũ' | 'ụ' | 'ư' | 'ừ' | 'ứ' | 'ử' | 'ữ' | 'ự' => 'u',
            'ỳ' | 'ý' | 'ỷ' | 'ỹ' | 'ỵ' => 'y',
            'đ' => 'd',
            c => c,
        })
        .filter(|c| !('\u{300}'..='\u{36f}').contains(c))
        .collect()
}

#[derive(Serialize, Deserialize, Default)]
struct Saved {
    #[serde(default)]
    page: Option<String>,
    /// The list folded to icons by the user (it also folds on its own when narrow).
    #[serde(default)]
    folded: bool,
}

fn saved_path() -> std::path::PathBuf {
    devsuite_server::default_data_dir().join("native-toolbox.json")
}

pub struct Toolbox {
    page: Page,
    pages: Pages,
    filter: String,
    folded: bool,
    focus_filter: bool,
}

impl Toolbox {
    pub fn new() -> Self {
        let saved: Saved = std::fs::read_to_string(saved_path()).ok().and_then(|t| serde_json::from_str(t.trim_start_matches('\u{feff}')).ok()).unwrap_or_default();
        // Screenshot runs can pick the page.
        let page = std::env::var("DEVSUITE_TOOLBOX_PAGE").ok().and_then(|s| Page::from_id(&s)).or_else(|| saved.page.as_deref().and_then(Page::from_id)).unwrap_or(Page::ALL[0]);
        Toolbox { page, pages: Pages::default(), filter: String::new(), folded: saved.folded, focus_filter: false }
    }

    fn save(&self) {
        if std::env::var_os("DEVSUITE_NATIVE_SHOT").is_some() || cfg!(test) {
            return;
        }
        if let Ok(t) = serde_json::to_string(&Saved { page: Some(self.page.id().to_string()), folded: self.folded }) {
            let path = saved_path();
            let tmp = path.with_extension("json.tmp");
            if std::fs::write(&tmp, t).is_ok() {
                let _ = std::fs::rename(&tmp, &path);
            }
        }
    }

    /// Runs every frame, shown or not: timers must ring while another tool is in front.
    pub fn tick(&mut self, ctx: &egui::Context) {
        if let Some(t) = self.pages.tb_timer.as_mut() {
            t.tick(ctx);
        }
    }

    fn select(&mut self, page: Page) {
        if self.page != page {
            self.page = page;
            self.save();
        }
    }

    /// The page `step` places after the current one among those the filter shows, wrapping.
    fn step(&self, step: isize) -> Page {
        let shown: Vec<Page> = Page::ALL.iter().copied().filter(|p| p.matches(&self.filter)).collect();
        let list = if shown.is_empty() { Page::ALL.to_vec() } else { shown };
        let i = list.iter().position(|p| *p == self.page).map(|i| i as isize).unwrap_or(-1);
        let n = list.len() as isize;
        list[((i + step).rem_euclid(n)) as usize]
    }

    pub fn ui(&mut self, ui: &mut egui::Ui, p: &Palette) {
        // Ctrl+PageUp / Ctrl+PageDown: previous / next page.
        let (prev, next) = ui.input_mut(|i| (i.consume_key(egui::Modifiers::CTRL, egui::Key::PageUp), i.consume_key(egui::Modifiers::CTRL, egui::Key::PageDown)));
        if prev {
            self.select(self.step(-1));
        } else if next {
            self.select(self.step(1));
        }

        let page = self.page;
        let mut fold_click = false;
        kit::app_header(ui, p, "zap", t("Tiện ích"), ACCENT, |ui| {
            ui.label(RichText::new("›").size(15.0).color(p.fg3));
            crate::icons::show(ui, page.icon(), 16.0, p.fg2);
            ui.label(RichText::new(page.name()).size(14.0).strong().color(p.fg));
            let rest = ui.available_width();
            if rest > 360.0 {
                ui.label(RichText::new(kit::elide(ui, page.desc(), rest - 120.0, 12.5)).size(12.5).color(p.fg3));
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let tip = if self.folded { t("Hiện danh sách tiện ích") } else { t("Thu gọn danh sách tiện ích") };
                if kit::btn(ui, p, "menu", "").on_hover_text(tip).clicked() {
                    fold_click = true;
                }
            });
        });
        if fold_click {
            self.folded = !self.folded;
            self.save();
        }

        let icons_only = self.folded || ui.available_width() < FOLD_BELOW;
        let w = if icons_only { LIST_ICONS_W } else { LIST_W };
        egui::Panel::left("toolbox-list")
            .resizable(false)
            .exact_size(w)
            .frame(egui::Frame::new().fill(p.panel).stroke(Stroke::new(1.0, p.border)).inner_margin(egui::Margin { left: 8, right: 8, top: 10, bottom: 8 }))
            .show(ui, |ui| self.list_ui(ui, p, icons_only));
        egui::CentralPanel::default().frame(egui::Frame::new().fill(p.bg)).show(ui, |ui| {
            let page = self.page;
            ui.push_id(page.id(), |ui| self.pages.ui(page, ui, p));
        });
    }

    fn list_ui(&mut self, ui: &mut egui::Ui, p: &Palette, icons_only: bool) {
        if icons_only {
            egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                for g in Group::ALL {
                    let pages: Vec<Page> = Page::ALL.iter().copied().filter(|pg| pg.group() == g).collect();
                    if pages.is_empty() {
                        continue;
                    }
                    ui.add_space(4.0);
                    for pg in pages {
                        let (rect, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 34.0), Sense::click());
                        let on = pg == self.page;
                        let (h, _) = kit::anim(ui, &resp);
                        let fill = if on { kit::mix(p.bg2, ACCENT, 0.16) } else { kit::mix(p.panel, p.bg3, h) };
                        ui.painter().rect_filled(rect, 7.0, fill);
                        crate::icons::paint(ui, egui::Rect::from_center_size(rect.center(), Vec2::splat(18.0)), pg.icon(), 18.0, if on { ACCENT } else { kit::mix(p.fg2, p.fg, h) });
                        if resp.on_hover_text(format!("{}\n{}", pg.name(), pg.desc())).clicked() {
                            self.select(pg);
                        }
                    }
                    ui.add_space(2.0);
                    let y = ui.cursor().top();
                    ui.painter().hline(ui.max_rect().x_range().shrink(6.0), y, Stroke::new(1.0, p.border));
                    ui.add_space(3.0);
                }
            });
            return;
        }

        // Search: Ctrl+F on the list's own page would clash with pages that use it, so the
        // box is reached by click or Ctrl+Shift+P-free typing; Enter opens the first match.
        let resp = ui.add_sized(
            [ui.available_width(), 30.0],
            egui::TextEdit::singleline(&mut self.filter).hint_text(t("Tìm tiện ích…")).margin(egui::Margin::symmetric(8, 7)),
        );
        if self.focus_filter {
            resp.request_focus();
            self.focus_filter = false;
        }
        let shown: Vec<Page> = Page::ALL.iter().copied().filter(|pg| pg.matches(&self.filter)).collect();
        if resp.has_focus() || resp.lost_focus() {
            let (enter, esc, down, up) = ui.input(|i| (i.key_pressed(egui::Key::Enter), i.key_pressed(egui::Key::Escape), i.key_pressed(egui::Key::ArrowDown), i.key_pressed(egui::Key::ArrowUp)));
            if enter && resp.lost_focus() {
                if let Some(first) = shown.first() {
                    self.select(*first);
                }
            }
            if esc {
                self.filter.clear();
            }
            if down || up {
                if let Some(i) = shown.iter().position(|pg| *pg == self.page) {
                    let n = shown.len();
                    let j = if down { (i + 1) % n } else { (i + n - 1) % n };
                    self.select(shown[j]);
                } else if let Some(first) = shown.first() {
                    self.select(*first);
                }
            }
        }
        ui.add_space(6.0);

        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            if shown.is_empty() {
                ui.add_space(24.0);
                ui.vertical_centered(|ui| {
                    ui.label(RichText::new(t("Không có tiện ích nào khớp")).color(p.fg2));
                    ui.add_space(6.0);
                    if kit::btn(ui, p, "x", t("Xoá tìm kiếm")).clicked() {
                        self.filter.clear();
                    }
                });
                return;
            }
            for g in Group::ALL {
                let pages: Vec<Page> = shown.iter().copied().filter(|pg| pg.group() == g).collect();
                if pages.is_empty() {
                    continue;
                }
                ui.add_space(6.0);
                ui.label(RichText::new(g.name()).size(10.5).strong().color(p.fg3));
                ui.add_space(2.0);
                for pg in pages {
                    if self.row(ui, p, pg).clicked() {
                        self.select(pg);
                    }
                }
            }
            ui.add_space(10.0);
            ui.label(RichText::new(t("Ctrl+PageUp / PageDown: chuyển tiện ích")).size(11.0).color(p.fg3));
        });
    }

    /// A page row: icon, name and one line of description; the open page has an accent bar.
    fn row(&self, ui: &mut egui::Ui, p: &Palette, pg: Page) -> egui::Response {
        let (rect, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 44.0), Sense::click());
        let on = pg == self.page;
        let (h, _) = kit::anim(ui, &resp);
        let fill = if on { kit::mix(p.bg2, ACCENT, if p.dark { 0.22 } else { 0.12 }) } else { kit::mix(p.panel, p.bg3, h) };
        ui.painter().rect_filled(rect, 7.0, fill);
        if on {
            ui.painter().rect_filled(egui::Rect::from_min_size(rect.min + Vec2::new(0.0, 9.0), Vec2::new(3.0, rect.height() - 18.0)), 2.0, ACCENT);
        }
        let icon_c = if on { ACCENT } else { kit::mix(p.fg2, p.fg, h) };
        crate::icons::paint(ui, egui::Rect::from_center_size(egui::pos2(rect.left() + 20.0, rect.center().y), Vec2::splat(18.0)), pg.icon(), 18.0, icon_c);
        let x = rect.left() + 38.0;
        let tw = rect.right() - x - 6.0;
        let name = kit::elide(ui, pg.name(), tw, 13.0);
        let desc = kit::elide(ui, pg.desc(), tw, 11.5);
        ui.painter().text(egui::pos2(x, rect.top() + 14.0), egui::Align2::LEFT_CENTER, name, egui::FontId::proportional(13.0), if on { p.fg } else { kit::mix(p.fg, p.fg, 1.0) });
        ui.painter().text(egui::pos2(x, rect.top() + 31.0), egui::Align2::LEFT_CENTER, desc, egui::FontId::proportional(11.5), p.fg3);
        resp.on_hover_text(pg.desc())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_are_unique_and_round_trip() {
        for (i, a) in Page::ALL.iter().enumerate() {
            assert_eq!(Page::from_id(a.id()), Some(*a));
            for b in &Page::ALL[i + 1..] {
                assert_ne!(a.id(), b.id());
            }
        }
    }

    #[test]
    fn search_ignores_marks_and_case() {
        assert!(Page::Encode.matches("ma hoa"));
        assert!(Page::Encode.matches("BASE64"));
        assert!(Page::Color.matches("tuong phan"));
        assert!(!Page::Color.matches("cron"));
        assert!(Page::Time.matches(""));
    }

    #[test]
    fn step_wraps() {
        let mut tb = Toolbox { page: Page::ALL[0], pages: Pages::default(), filter: String::new(), folded: false, focus_filter: false };
        assert_eq!(tb.step(-1), *Page::ALL.last().unwrap());
        tb.page = *Page::ALL.last().unwrap();
        assert_eq!(tb.step(1), Page::ALL[0]);
    }

    #[test]
    fn every_group_used_has_a_name() {
        for pg in Page::ALL {
            assert!(!pg.group().name().is_empty());
            assert!(!pg.icon().is_empty());
        }
    }
}
