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

/// The toolbox's colour for icons and marks: a lighter teal on dark themes, where `ACCENT` on its
/// own tint is too dim to read.
fn accent(p: &Palette) -> Color32 {
    if p.dark { Color32::from_rgb(45, 212, 191) } else { ACCENT }
}

/// The list button of the header: the new (folded, peek) from whether the list shows as icons and
/// whether the window is too narrow for both the list and a page. In a narrow window the list
/// opens for now only (`peek`): the saved choice would change nothing on screen.
fn toggle_list(folded: bool, icons: bool, narrow: bool) -> (bool, bool) {
    match (icons, narrow) {
        (true, true) => (folded, true),
        (true, false) => (false, false),
        (false, true) => (folded, false),
        (false, false) => (true, false),
    }
}

/// The icon at the right end of a search box `rect`: a magnifier, or an × that clears the text.
/// Gives whether it was cleared.
fn search_icon(ui: &mut egui::Ui, p: &Palette, rect: egui::Rect, id: egui::Id, filter: &mut String) -> bool {
    let r = egui::Rect::from_center_size(egui::pos2(rect.right() - 15.0, rect.center().y), Vec2::splat(22.0));
    if filter.is_empty() {
        crate::icons::paint(ui, r, "search", 15.0, p.fg3);
        return false;
    }
    let x = ui.interact(r, id.with("clear"), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(t("Xoá tìm kiếm"));
    if x.hovered() {
        ui.painter().rect_filled(r, 5.0, p.bg3);
    }
    crate::icons::paint(ui, r, "x", 14.0, if x.hovered() { p.fg } else { p.fg2 });
    kit::focus_ring(ui, p, &x, r, 5.0);
    if x.clicked() {
        filter.clear();
    }
    x.clicked()
}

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
    /// The saved id of the group (never translated).
    fn id(self) -> &'static str {
        match self {
            Group::Dev => "dev",
            Group::Text => "text",
            Group::System => "system",
            Group::Design => "design",
            Group::Notes => "notes",
        }
    }
    fn from_id(s: &str) -> Option<Group> {
        Group::ALL.into_iter().find(|g| g.id() == s)
    }
    fn name(self) -> &'static str {
        match self {
            Group::Dev => t("LẬP TRÌNH"),
            Group::Text => t("VĂN BẢN"),
            Group::System => t("HỆ THỐNG"),
            Group::Design => t("THIẾT KẾ"),
            Group::Notes => t("HẰNG NGÀY"),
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
    Fake,     tb_fake,     "fake",     "new-file", "Dữ liệu mẫu",         "Sinh dữ liệu giả: JSON, CSV, SQL INSERT, Markdown", Dev;
    Encode,   tb_encode,   "encode",   "key",      "Mã hoá & Hash",       "Base64, URL, Hex, JWT, SHA, HMAC",          Dev;
    Units,    tb_units,    "units",    "swap",     "Đổi đơn vị",          "Dung lượng, tốc độ, thời gian, độ dài, nhiệt độ, CSS…", Notes;
    Time,     tb_time,     "time",     "clock",    "Thời gian & Tạo mã",  "Timestamp, khoảng thời gian, cron, UUID, mật khẩu", Dev;
    Text,     tb_text,     "text",     "text",     "Xử lý văn bản",       "Đổi chữ hoa/thường, bỏ dấu, sắp xếp dòng, tìm thay, lorem", Text;
    Unicode,  tb_unicode,  "unicode",  "hash",     "Ký tự Unicode",       "Soi từng ký tự, làm sạch ký tự lạ, NFC/NFD, tra mã", Text;
    Regex,    tb_regex,    "regex",    "regex",    "Kiểm tra Regex",      "Thử biểu thức chính quy, thay thế, tách, giải thích", Text;
    Diff,     tb_diff,     "diff",     "diff",     "So sánh văn bản",     "Diff hai đoạn văn bản hoặc hai tệp",        Text;
    Markdown, tb_markdown, "markdown", "markdown", "Markdown",            "Soạn Markdown, xem trước, mục lục, xuất HTML", Text;
    Table,    tb_table,    "table-csv", "table",   "Bảng CSV",            "Mở, sửa, lọc CSV/TSV; đổi sang JSON, SQL, Markdown, HTML", Text;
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
    /// More words that find the page, shown nowhere: what people type for it in English or
    /// Vietnamese when neither the name nor the description says it (the Vietnamese UI has no
    /// English texts to search).
    fn kw(self) -> &'static str {
        match self {
            Page::Json => "format beautify pretty minify validate jsonpath jq convert parse viewer diff comparer types typescript đọc xem làm đẹp chuyển đổi so sánh",
            Page::Calc => "programmer calculator hex binary decimal octal bitwise base converter 16 tính toán cộng trừ nhân chia nhị phân thập phân thập lục phân",
            Page::Format => "code formatter beautify pretty prettier minify yml querystring làm đẹp thụt lề",
            Page::Fake => "fake data mock sample test generate faker seed random lorem dữ liệu test thử ngẫu nhiên",
            Page::Encode => "encode decode encrypt decrypt giải mã băm sha256 sha1 md5 token urlencode checksum html entity mã hóa",
            Page::Units => "unit converter convert length weight temperature speed area px rem byte mb gb km kg inch celsius fahrenheit cân nặng khối lượng diện tích chuyển đổi quy đổi",
            Page::Time => "unix epoch date uuid guid ulid password generate generator random ngẫu nhiên crontab timezone calculator ngày giờ đổi giờ ngày tháng múi giờ khoảng cách",
            Page::Text => "text tools case converter uppercase lowercase slug camelcase sort lines remove duplicate dedupe accents trim count words characters viết hoa đếm từ đếm ký tự xoá dòng trùng",
            Page::Unicode => "characters special emoji symbols codepoint utf utf8 utf-8 zero width invisible normalize ký tự đặc biệt biểu tượng",
            Page::Regex => "regular expression regexp tester pattern match mẫu",
            Page::Diff => "compare difference text files json khác nhau khác biệt đối chiếu so sánh file",
            Page::Markdown => "md readme preview editor soạn thảo",
            Page::Table => "excel xlsx spreadsheet tsv table editor viewer bảng tính",
            Page::Sysmon => "system monitor performance process kill task manager memory ram disk port quản lý tác vụ diệt tắt tiến trình hiệu năng ổ đĩa",
            Page::Logview => "log viewer tail logs nhật ký đọc file theo dõi",
            Page::Env => "environment variables which version java_home đường dẫn",
            Page::Net => "network internet subnet ping lookup port check scan my ip address adapter địa chỉ ip",
            Page::Color => "colour picker palette contrast rgb hsl hex gradient bảng màu mã màu",
            Page::Image => "picture photo resize crop compress convert png jpg jpeg webp ico icon favicon base64 hình ảnh nén ảnh thu nhỏ",
            Page::Qr => "qr code qrcode scan barcode wifi vcard quét mã vạch",
            Page::Timer => "timer stopwatch countdown alarm clock báo thức đồng hồ nhắc nhở",
            Page::Cheat => "cheat sheet cheatsheet reference docs commands linux status lệnh hướng dẫn tài liệu mã lỗi http",
            Page::Notes => "todo task tasks memo sticky checklist journal công việc nhật ký sổ tay",
            Page::Snippets => "code snippets commands template mẫu code mã mẫu lưu lệnh",
        }
    }
    fn from_id(s: &str) -> Option<Page> {
        Page::ALL.iter().copied().find(|p| p.id() == s)
    }
    /// Whether every word of `q` is in the page's name or description, in either language,
    /// ignoring case and Vietnamese marks.
    #[cfg(test)]
    fn matches(self, q: &str) -> bool {
        self.score(q).is_some()
    }

    /// How well the page matches the search `q`, higher is better; `None` unless every word of
    /// `q` but filler (`is_filler`) is found in the texts (either language, case and marks ignored).
    /// A whole name word beats a name word's start, which beats a name substring, which beats
    /// the description, then the hidden search words (`kw`); typing the marks the name has ("hoá") adds a little.
    fn score(self, q: &str) -> Option<u32> {
        let (kn, kd) = self.keys();
        let names = [fold(kn), fold(self.name()), self.id().to_string()];
        let descs = [fold(kd), fold(self.desc())];
        let kws = fold(self.kw());
        let raw = format!("{kn} {} {kd} {} {}", self.name(), self.desc(), self.kw()).to_lowercase();
        let mut total = 0;
        let mut found = false;
        for w in q.split_whitespace() {
            let wf = fold(w);
            if wf.is_empty() {
                continue;
            }
            let mut best = 0;
            for n in &names {
                let s = if words(n).any(|x| x == wf) {
                    100
                } else if words(n).any(|x| x.starts_with(&wf)) {
                    80
                } else if n.contains(&wf) {
                    // One or two letters inside a word are chance: "ip" in "snippets".
                    if wf.chars().count() > 2 { 50 } else { 15 }
                } else if n.chars().filter(|c| c.is_alphanumeric()).collect::<String>().contains(&wf) {
                    // Typed without spaces: "mahoa".
                    40
                } else {
                    0
                };
                best = best.max(s);
            }
            for d in &descs {
                let s = if words(d).any(|x| x == wf) {
                    34
                } else if words(d).any(|x| x.starts_with(&wf)) {
                    30
                } else if d.contains(&wf) {
                    15
                } else {
                    0
                };
                best = best.max(s);
            }
            if best < 32 {
                // The whole word beats a word's start, also one in a description: "memo" is
                // the notes, not "memory".
                let s = words(&kws).chain(kws.split(' ')).filter(|x| x.starts_with(&wf)).map(|x| if x == wf { 32 } else { 25 }).max();
                best = best.max(s.unwrap_or(0));
            }
            if best == 0 {
                // "json to csv", "đọc file json online": the words around the subject may miss.
                if is_filler(&wf) {
                    continue;
                }
                return None;
            }
            found = true;
            let lw = w.to_lowercase();
            if lw != wf && raw.contains(&lw) {
                best += 10;
            }
            total += best;
        }
        let qf = fold(q);
        let qw: Vec<&str> = qf.split_whitespace().collect();
        // Nothing but filler, none of it here: no match (an empty search matches everything).
        if !found && !qw.is_empty() {
            return None;
        }
        let qf = qw.join(" ");
        if !qf.is_empty() && names.iter().any(|n| n.starts_with(&qf)) {
            total += 40;
        }
        if qw.len() > 1 {
            // The words together, as typed, in the texts: "dong ho" is a clock, not "dòng … hoa".
            if names.iter().chain(&descs).chain([&kws]).any(|d| d.contains(&qf)) {
                total += 15;
                // With their marks too: "mã mẫu" is not "Mã màu".
                let ql = q.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase();
                if ql != qf && raw.contains(&ql) {
                    total += 20;
                }
            }
            // The whole name among them: "định dạng json" is the JSON page.
            if names.iter().any(|n| words(n).all(|x| qw.contains(&x))) {
                total += 100;
            }
        }
        Some(total)
    }
}

/// Words people put around what they look for, which must not hide the page when no text has them
/// (folded). Shared with the command palette.
pub(crate) fn is_filler(w: &str) -> bool {
    matches!(w, "to" | "from" | "a" | "an" | "the" | "for" | "of" | "in" | "and" | "my" | "tool" | "tools" | "online" | "app" | "file" | "sang" | "cho" | "va" | "cua" | "tu" | "2" | "tao" | "xem" | "mo" | "how")
}

/// The words of folded text: runs of letters and digits.
fn words(s: &str) -> impl Iterator<Item = &str> {
    s.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty())
}

/// Every page in list order: group by group.
fn list_order() -> impl Iterator<Item = Page> {
    Group::ALL.iter().flat_map(|g| Page::ALL.iter().copied().filter(move |pg| pg.group() == *g))
}

/// The pages a search shows, best match first. An empty search gives every page in list order;
/// pages in `favs` (pinned, recent) win ties.
fn search(filter: &str, favs: &[Page]) -> Vec<Page> {
    if filter.trim().is_empty() {
        return list_order().collect();
    }
    let mut hits: Vec<(u32, Page)> = list_order().filter_map(|pg| pg.score(filter).map(|s| (s * 2 + favs.contains(&pg) as u32, pg))).collect();
    // Stable: equal scores keep the list order.
    hits.sort_by(|a, b| b.0.cmp(&a.0));
    hits.into_iter().map(|h| h.1).collect()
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

/// How many recently opened pages are remembered.
const RECENT_MAX: usize = 5;
/// The star of a pinned page: amber, darker on light themes so it still reads on a pale row.
fn star_color(p: &Palette) -> Color32 {
    if p.dark { Color32::from_rgb(234, 179, 8) } else { Color32::from_rgb(202, 138, 4) }
}

/// How many card columns fit in `avail` (at least `min_w` each, `gap` between), one to four.
fn card_cols(avail: f32, min_w: f32, gap: f32) -> usize {
    (((avail + gap) / (min_w + gap)).floor().max(0.0) as usize).clamp(1, 4)
}

/// At most `n` characters of `s` (never cut inside a character), with "…" when cut.
fn clip_chars(s: &str, n: usize) -> String {
    match s.char_indices().nth(n) {
        Some((i, _)) => format!("{}…", &s[..i]),
        None => s.to_string(),
    }
}

/// "LẬP TRÌNH" → "Lập trình": a group heading as a chip label.
fn title_case(s: &str) -> String {
    let mut c = s.chars();
    match c.next() {
        Some(f) => f.to_uppercase().chain(c.flat_map(char::to_lowercase)).collect(),
        None => String::new(),
    }
}

/// A section heading of the list or the overview, as the command palette's.
fn head_text(p: &Palette, text: &str) -> RichText {
    RichText::new(text).font(egui::FontId::new(10.5, crate::theme::semibold())).color(p.fg3)
}

/// A section heading of the list (its rows are 2 px apart).
fn list_head(ui: &mut egui::Ui, p: &Palette, text: &str) {
    ui.add_space(8.0);
    ui.label(head_text(p, text));
    ui.add_space(2.0);
}

/// A filter chip of the overview: a label and a count, accent-filled when on.
fn chip(ui: &mut egui::Ui, p: &Palette, text: &str, count: usize, on: bool) -> egui::Response {
    let font = egui::FontId::proportional(12.0);
    let small = egui::FontId::proportional(10.5);
    let n = count.to_string();
    let tw = ui.fonts_mut(|f| f.layout_no_wrap(text.to_string(), font.clone(), p.fg).size().x);
    let nw = ui.fonts_mut(|f| f.layout_no_wrap(n.clone(), small.clone(), p.fg).size().x);
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(tw + nw + 26.0, 26.0), Sense::click());
    let (h, _) = kit::anim(ui, &resp);
    let fill = if on { kit::accent_bg(p) } else { kit::mix(p.bg, p.bg3, h) };
    let stroke = if on { p.accent.gamma_multiply(0.7) } else { kit::mix(p.border, p.accent, h * 0.6) };
    ui.painter().rect(rect, 13.0, fill, Stroke::new(1.0, stroke), egui::StrokeKind::Inside);
    let fg = if on { p.accent } else { kit::mix(p.fg2, p.fg, h) };
    ui.painter().text(egui::pos2(rect.left() + 10.0, rect.center().y), egui::Align2::LEFT_CENTER, text, font, fg);
    let nc = if on { p.accent } else if count == 0 { kit::mix(p.fg3, p.bg, 0.4) } else { p.fg3 };
    ui.painter().text(egui::pos2(rect.right() - 10.0, rect.center().y), egui::Align2::RIGHT_CENTER, n, small, nc);
    kit::focus_ring(ui, p, &resp, rect, 13.0);
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

#[derive(Serialize, Deserialize, Default)]
struct Saved {
    /// The open page; `None` shows the overview of every page.
    #[serde(default)]
    page: Option<String>,
    /// The list folded to icons by the user (it also folds on its own when narrow).
    #[serde(default)]
    folded: bool,
    /// Pinned page ids, in the order they were pinned.
    #[serde(default)]
    pinned: Vec<String>,
    /// Recently opened page ids, newest first.
    #[serde(default)]
    recent: Vec<String>,
    /// Pages open in their own windows, reopened on the next start.
    #[serde(default)]
    popped: Vec<String>,
    /// The group chip picked on the overview; `None` shows every group.
    #[serde(default)]
    group: Option<String>,
}

fn saved_path() -> std::path::PathBuf {
    devsuite_server::default_data_dir().join("native-toolbox.json")
}

/// Reads a small JSON settings file; the bool says whether saving over it later is safe.
///
/// A missing or blank file gives the defaults. A file that does not parse is first copied aside
/// to `<name>.bad-<ms>` (when `keep_aside`), so the next save cannot destroy the only copy; if
/// that copy fails, or the file cannot be read at all (held by OneDrive or an antivirus scan), the
/// defaults are used but saving stays off for this run, leaving the file as it is.
pub(crate) fn load_settings<T: serde::de::DeserializeOwned + Default>(path: &std::path::Path, keep_aside: bool) -> (T, bool) {
    let text = match std::fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return (T::default(), true),
        Err(_) => return (T::default(), false),
    };
    let body = text.trim_start_matches('\u{feff}');
    if body.trim().is_empty() {
        return (T::default(), true);
    }
    match serde_json::from_str(body) {
        Ok(v) => (v, true),
        Err(_) if keep_aside => (T::default(), keep_bad_copy(path).is_ok()),
        Err(_) => (T::default(), false),
    }
}

/// Copies a broken settings file to `<name>.bad-<ms>` next to it.
fn keep_bad_copy(path: &std::path::Path) -> std::io::Result<std::path::PathBuf> {
    let ms = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0);
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let bak = path.with_file_name(format!("{name}.bad-{ms}"));
    std::fs::copy(path, &bak)?;
    Ok(bak)
}

/// Known pages from saved ids, without unknown or repeated ones.
fn pages_from_ids(ids: &[String], max: usize) -> Vec<Page> {
    let mut out = Vec::new();
    for pg in ids.iter().filter_map(|s| Page::from_id(s)) {
        if !out.contains(&pg) && out.len() < max {
            out.push(pg);
        }
    }
    out
}

/// Pins `pg`, or unpins it when it is pinned; gives whether it is pinned now.
fn toggle_pin(pinned: &mut Vec<Page>, pg: Page) -> bool {
    if let Some(i) = pinned.iter().position(|x| *x == pg) {
        pinned.remove(i);
        false
    } else {
        pinned.push(pg);
        true
    }
}

/// Moves a pinned page one place up (`-1`) or down (`1`); gives whether it moved.
fn move_pin(pinned: &mut [Page], pg: Page, by: isize) -> bool {
    let Some(i) = pinned.iter().position(|x| *x == pg) else { return false };
    match i.checked_add_signed(by) {
        Some(j) if j < pinned.len() && j != i => {
            pinned.swap(i, j);
            true
        }
        _ => false,
    }
}

/// Puts `pg` first among the recent pages, keeping at most `RECENT_MAX`.
fn push_recent(recent: &mut Vec<Page>, pg: Page) {
    recent.retain(|x| *x != pg);
    recent.insert(0, pg);
    recent.truncate(RECENT_MAX);
}

/// The recent pages worth a section of their own: those not already pinned.
fn recent_extra(recent: &[Page], pinned: &[Page]) -> Vec<Page> {
    recent.iter().copied().filter(|x| !pinned.contains(x)).collect()
}

/// The pages the filter keeps, in the order the list shows them (group by group, or best match
/// first while searching).
#[cfg(test)]
fn nav_order(filter: &str) -> Vec<Page> {
    search(filter, &[])
}

/// Adds `pg` to the popped-out pages; gives whether it was not there yet.
fn pop_out(popped: &mut Vec<Page>, pg: Page) -> bool {
    if popped.contains(&pg) {
        return false;
    }
    popped.push(pg);
    true
}

/// Takes `pg` back from the popped-out pages; gives whether it was there.
fn pop_in(popped: &mut Vec<Page>, pg: Page) -> bool {
    let n = popped.len();
    popped.retain(|x| *x != pg);
    popped.len() != n
}

/// The stable key of a page's own window (see kit::popup_window).
fn popup_key(pg: Page) -> (&'static str, &'static str) {
    ("toolbox-page", pg.id())
}

/// The search cursor moved by `delta` among `n` matches, wrapping.
fn move_cursor(cur: usize, n: usize, delta: isize) -> usize {
    if n == 0 {
        return 0;
    }
    (cur.min(n - 1) as isize + delta).rem_euclid(n as isize) as usize
}

pub struct Toolbox {
    /// The open page; `None` shows the overview.
    page: Option<Page>,
    pages: Pages,
    filter: String,
    folded: bool,
    focus_filter: bool,
    pinned: Vec<Page>,
    recent: Vec<Page>,
    /// The highlighted match while the search box has focus (Enter opens it).
    cursor: usize,
    /// Scroll the highlighted match into view on the next frame.
    scroll_cursor: bool,
    /// The search box had focus last frame.
    search_focus: bool,
    /// The full list shown for a search although the list is folded to icons.
    peek: bool,
    /// The settings file could be read (or was kept aside): saving over it is safe.
    save_ok: bool,
    /// Pages shown in their own windows (by `popups`), in the order they were popped out. The
    /// page state stays in `pages`: the window draws the same instance, never a copy.
    popped: Vec<Page>,
    /// The overview shows only this group (the chips above the cards); `None` shows all.
    group: Option<Group>,
    /// The list is folded to icons this frame, so the overview shows its own search box.
    list_icons: bool,
    /// Scroll the open page's row into view: it was opened from elsewhere than the list.
    reveal: bool,
    /// The Toolbox was shown in this run. It can be made at the start only for a running timer
    /// (`timer_running`): the windows of its popped-out pages wait until it is really used.
    used: bool,
}

/// Whether the text of the Timer page's file (see tb_timer.rs) holds a countdown or a Pomodoro
/// phase that was running: only those ring (a stopwatch does not). A file that cannot be read says
/// no; the page itself reports it when it is opened.
fn timer_in(text: &str) -> bool {
    let Ok(v) = serde_json::from_str::<serde_json::Value>(text) else { return false };
    v["pomo"]["end_ms"].is_i64() || v["timers"].as_array().is_some_and(|a| a.iter().any(|x| x["end_ms"].is_i64()))
}

/// Whether a timer was running when DevSuite last closed: the shell then makes the Toolbox at the
/// start, so it rings (or says it ended meanwhile) without the Timer page being opened.
pub fn timer_running() -> bool {
    std::fs::read_to_string(devsuite_server::default_data_dir().join("native-tb-timer.json")).is_ok_and(|t| timer_in(&t))
}

impl Toolbox {

    /// Separate windows for pieces of this tool that the user popped out (see kit::popup_window).
    /// Called by main.rs every frame, also while this tool is hidden or itself popped out.
    pub fn popups(&mut self, ctx: &egui::Context, p: &crate::theme::Palette) {
        if self.popped.is_empty() || !self.used {
            return;
        }
        // Every window that closed this frame: two closing at once must both come back.
        let mut back = Vec::new();
        for pg in self.popped.clone() {
            let pages = &mut self.pages;
            let ev = kit::popup_window(ctx, p, popup_key(pg), pg.icon(), pg.name(), |ui| {
                egui::CentralPanel::default().frame(egui::Frame::new().fill(p.bg)).show(ui, |ui| {
                    ui.push_id(pg.id(), |ui| pages.ui(pg, ui, p));
                });
            });
            match ev {
                kit::PopupEvent::Open => {}
                kit::PopupEvent::Back => back.push((pg, true)),
                kit::PopupEvent::Closed => back.push((pg, false)),
            }
        }
        for (pg, show) in back {
            self.pop_in(pg);
            if show {
                self.reveal = true;
                self.select(pg);
            }
        }
    }

    /// Shows `pg` in its own window from the next frame.
    fn pop_out(&mut self, pg: Page) {
        if pop_out(&mut self.popped, pg) {
            self.save();
        }
    }

    /// Puts `pg` back into the main Toolbox area.
    fn pop_in(&mut self, pg: Page) {
        if pop_in(&mut self.popped, pg) {
            self.save();
        }
    }

    /// Brings the window of a popped-out page to the front.
    #[allow(deprecated)] // Id::new, to match the id kit::popup_window makes.
    fn focus_popup(ctx: &egui::Context, pg: Page) {
        // The same viewport id kit::popup_window makes from the key.
        let id = crate::kit::popup_viewport_id(&popup_key(pg));
        ctx.send_viewport_cmd_to(id, egui::ViewportCommand::Minimized(false));
        ctx.send_viewport_cmd_to(id, egui::ViewportCommand::Focus);
    }

    pub fn new() -> Self {
        let shot = std::env::var_os("DEVSUITE_NATIVE_SHOT").is_some();
        let (mut saved, save_ok): (Saved, bool) = load_settings(&saved_path(), !shot);
        if shot {
            // Screenshot runs open no extra windows.
            saved.popped.clear();
        }
        // Screenshot runs can pick the page.
        let env_page = std::env::var("DEVSUITE_TOOLBOX_PAGE").ok().and_then(|s| Page::from_id(&s));
        let mut tb = Self::from_saved(saved, env_page);
        tb.save_ok = save_ok;
        // `tick` runs only pages already made: a timer still running is made now.
        if !shot && timer_running() {
            tb.pages.tb_timer = Some(Box::default());
        }
        // Screenshot runs can open on a search: DEVSUITE_TOOLBOX_FIND=<query>.
        if let Some(q) = std::env::var("DEVSUITE_TOOLBOX_FIND").ok().filter(|_| shot) {
            tb.filter = q;
            tb.focus_filter = true;
        }
        tb
    }

    fn from_saved(saved: Saved, env_page: Option<Page>) -> Self {
        let page = env_page.or_else(|| saved.page.as_deref().and_then(Page::from_id));
        Toolbox {
            page,
            pages: Pages::default(),
            filter: String::new(),
            folded: saved.folded,
            focus_filter: false,
            pinned: pages_from_ids(&saved.pinned, Page::ALL.len()),
            recent: pages_from_ids(&saved.recent, RECENT_MAX),
            cursor: 0,
            scroll_cursor: false,
            search_focus: false,
            peek: false,
            save_ok: true,
            popped: pages_from_ids(&saved.popped, Page::ALL.len()),
            group: saved.group.as_deref().and_then(Group::from_id),
            list_icons: false,
            reveal: page.is_some(),
            used: false,
        }
    }

    fn to_saved(&self) -> Saved {
        let ids = |v: &[Page]| v.iter().map(|p| p.id().to_string()).collect();
        Saved { page: self.page.map(|p| p.id().to_string()), folded: self.folded, pinned: ids(&self.pinned), recent: ids(&self.recent), popped: ids(&self.popped), group: self.group.map(|g| g.id().to_string()) }
    }

    fn save(&self) {
        if std::env::var_os("DEVSUITE_NATIVE_SHOT").is_some() || cfg!(test) || !self.save_ok {
            return;
        }
        if let Ok(t) = serde_json::to_string(&self.to_saved()) {
            // A unique temp name, flushed to disk before the rename.
            let _ = crate::theme::write_atomic(&saved_path(), &t);
        }
    }

    /// The id of the page on screen (None: the overview, or a page in its own window).
    pub fn page_id(&self) -> Option<&'static str> {
        self.page.filter(|p| !self.popped.contains(p)).map(Page::id)
    }

    /// What closing DevSuite would lose, one line per page. A page answers with its own
    /// `pub fn unsaved(&self) -> Option<String>` and gets one line here.
    pub fn unsaved(&self) -> Vec<String> {
        [
            (Page::Diff, self.pages.tb_diff.as_ref().and_then(|x| x.unsaved())),
            (Page::Table, self.pages.tb_table.as_ref().and_then(|x| x.unsaved())),
            (Page::Image, self.pages.tb_image.as_ref().and_then(|x| x.unsaved())),
            (Page::Json, self.pages.tb_json.as_ref().and_then(|x| x.unsaved())),
            (Page::Markdown, self.pages.tb_markdown.as_ref().and_then(|x| x.unsaved())),
        ]
        .into_iter()
        .filter_map(|(pg, what)| Some(format!("{}: {}", pg.name(), what?)))
        .collect()
    }

    /// Runs every frame, shown or not, also while DevSuite is minimised or locked: timers must
    /// ring while another tool is in front. It asks for a wake-up at the next due time only.
    pub fn tick(&mut self, ctx: &egui::Context) {
        if let Some(t) = self.pages.tb_timer.as_mut() {
            t.tick(ctx);
        }
    }

    /// The pages for the command palette: id, icon, name, description and search words (the
    /// Vietnamese name and description, the id and the page's hidden search words).
    pub fn palette_pages() -> Vec<(&'static str, &'static str, &'static str, &'static str, String)> {
        list_order()
            .map(|pg| {
                let (kn, kd) = pg.keys();
                (pg.id(), pg.icon(), pg.name(), pg.desc(), format!("{} {kn} {kd} {}", pg.id(), pg.kw()))
            })
            .collect()
    }

    /// Opens a page picked in the command palette.
    pub fn palette_open(&mut self, id: &str) {
        if let Some(pg) = Page::from_id(id) {
            self.filter.clear();
            self.cursor = 0;
            self.reveal = true;
            self.select(pg);
        }
    }

    fn select(&mut self, page: Page) {
        self.peek = false;
        let before = (self.page, self.recent.clone());
        self.page = Some(page);
        push_recent(&mut self.recent, page);
        if before != (self.page, self.recent.clone()) {
            self.save();
        }
    }

    fn go_home(&mut self) {
        if self.page.is_some() {
            self.page = None;
            self.save();
        }
    }

    /// The pages the search keeps, in the order the list shows them.
    fn shown(&self) -> Vec<Page> {
        let favs: Vec<Page> = self.pinned.iter().chain(&self.recent).copied().collect();
        search(&self.filter, &favs)
    }

    fn toggle_pin(&mut self, pg: Page) {
        toggle_pin(&mut self.pinned, pg);
        self.save();
    }

    /// The page `step` places after the current one among those the filter shows, wrapping.
    /// From the overview, forward is the first page and back the last.
    fn step(&self, step: isize) -> Page {
        let shown = self.shown();
        let list = if shown.is_empty() { search("", &[]) } else { shown };
        let n = list.len() as isize;
        let i = match self.page.and_then(|cur| list.iter().position(|p| *p == cur)) {
            Some(i) => i as isize,
            None => return if step >= 0 { list[0] } else { list[(n - 1) as usize] },
        };
        list[((i + step).rem_euclid(n)) as usize]
    }

    pub fn ui(&mut self, ui: &mut egui::Ui, p: &Palette) {
        self.used = true;
        // Ctrl+PageUp / Ctrl+PageDown: previous / next page. Ctrl+Shift+F: the search box
        // (Ctrl+K is the app's command palette, Ctrl+F belongs to the pages).
        let (prev, next, find) = ui.input_mut(|i| {
            (
                i.consume_key(egui::Modifiers::CTRL, egui::Key::PageUp),
                i.consume_key(egui::Modifiers::CTRL, egui::Key::PageDown),
                i.consume_key(egui::Modifiers::CTRL | egui::Modifiers::SHIFT, egui::Key::F),
            )
        });
        if prev || next {
            self.select(self.step(if next { 1 } else { -1 }));
            self.reveal = true;
        }
        if find {
            self.focus_filter = true;
            // The overview has its own box when the list is folded: no need to unfold it.
            if self.page.is_some() && self.list_icons {
                self.peek = true;
            }
        }

        let page = self.page;
        let (mut fold_click, mut home_click, mut pop_click) = (false, false, false);
        let popped_now = page.is_some_and(|pg| self.popped.contains(&pg));
        // No gap under the header: a strip of the window's colour showed between its line and the page.
        let gap_y = std::mem::take(&mut ui.spacing_mut().item_spacing.y);
        kit::app_header(ui, p, "zap", t("Tiện ích"), ACCENT, |ui| {
            ui.label(RichText::new("›").size(15.0).color(p.fg3));
            match page {
                Some(page) => {
                    crate::icons::show(ui, page.icon(), 16.0, p.fg2);
                    // Room is kept for the three buttons on the right.
                    let room = (ui.available_width() - 120.0).max(40.0);
                    ui.label(RichText::new(kit::elide(ui, page.name(), room, 14.0)).size(14.0).strong().color(p.fg)).on_hover_text(page.desc());
                    let rest = ui.available_width();
                    if rest > 400.0 {
                        ui.label(RichText::new(kit::elide(ui, page.desc(), rest - 160.0, 12.5)).size(12.5).color(p.fg3));
                    }
                }
                None => {
                    crate::icons::show(ui, "home", 16.0, p.fg2);
                    ui.label(RichText::new(t("Tất cả tiện ích")).size(14.0).strong().color(p.fg));
                }
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let tip = if self.list_icons { t("Hiện danh sách tiện ích") } else { t("Thu gọn danh sách tiện ích") };
                if kit::btn(ui, p, "menu", "").on_hover_text(tip).clicked() {
                    fold_click = true;
                }
                if page.is_some() && kit::btn(ui, p, "home", "").on_hover_text(t("Tất cả tiện ích")).clicked() {
                    home_click = true;
                }
                if page.is_some() && !popped_now && kit::btn(ui, p, "external", "").on_hover_text(t("Mở trong cửa sổ riêng")).clicked() {
                    pop_click = true;
                }
            });
        });
        ui.spacing_mut().item_spacing.y = gap_y;
        let narrow = ui.available_width() < FOLD_BELOW;
        if fold_click {
            let before = self.folded;
            (self.folded, self.peek) = toggle_list(self.folded, self.list_icons, narrow);
            self.reveal = true;
            if before != self.folded {
                self.save();
            }
        }
        if home_click {
            self.go_home();
        }
        if let (true, Some(pg)) = (pop_click, page) {
            self.pop_out(pg);
        }

        let icons_only = (self.folded || narrow) && !self.peek;
        self.list_icons = icons_only;
        let w = if icons_only { LIST_ICONS_W } else { LIST_W };
        egui::Panel::left("toolbox-list")
            .resizable(false)
            .exact_size(w)
            // Only the panel's own separator line: a frame stroke doubled it, and the header's line.
            .frame(egui::Frame::new().fill(p.panel).inner_margin(egui::Margin { left: 8, right: 8, top: 10, bottom: 8 }))
            .show(ui, |ui| self.list_ui(ui, p, icons_only));
        egui::CentralPanel::default().frame(egui::Frame::new().fill(p.bg)).show(ui, |ui| match self.page {
            Some(page) if self.popped.contains(&page) => self.popped_ui(ui, p, page),
            Some(page) => {
                ui.push_id(page.id(), |ui| self.pages.ui(page, ui, p));
            }
            None => self.overview_ui(ui, p),
        });
    }

    /// The placeholder for the open page while it is shown in its own window.
    fn popped_ui(&mut self, ui: &mut egui::Ui, p: &Palette, pg: Page) {
        let (mut show, mut back) = (false, false);
        ui.vertical_centered(|ui| {
            ui.add_space((ui.available_height() * 0.28).max(20.0));
            egui::Frame::new()
                .fill(p.bg2)
                .stroke(Stroke::new(1.0, p.border))
                .corner_radius(10.0)
                .inner_margin(egui::Margin::symmetric(24, 18))
                .show(ui, |ui| {
                    // A fixed width so the button row below can centre itself in it.
                    ui.set_width(ui.available_width().min(380.0));
                    ui.vertical_centered(|ui| {
                        let (r, _) = ui.allocate_exact_size(Vec2::splat(44.0), Sense::hover());
                        ui.painter().rect_filled(r, 10.0, kit::mix(p.bg2, ACCENT, if p.dark { 0.24 } else { 0.14 }));
                        crate::icons::paint(ui, r, pg.icon(), 22.0, accent(p));
                        ui.add_space(10.0);
                        let page = pg.name();
                        ui.add(egui::Label::new(RichText::new(crate::i18n::tf(format!("{page} đang mở trong cửa sổ riêng"))).size(13.5).strong().color(p.fg)).wrap());
                        ui.add_space(12.0);
                        ui.horizontal(|ui| {
                            // A row in a centred column still starts at the left: centre it by
                            // last frame's width.
                            let wid = ui.scope_id().with("btns-w");
                            let w = ui.data(|d| d.get_temp::<f32>(wid)).unwrap_or(0.0);
                            ui.add_space(((ui.available_width() - w) / 2.0).max(0.0));
                            let x0 = ui.cursor().left();
                            show = kit::primary_btn(ui, p, "external", t("Hiện cửa sổ")).clicked();
                            back = kit::btn(ui, p, "home", t("Đưa về đây")).clicked();
                            let used = (ui.cursor().left() - x0 - ui.spacing().item_spacing.x).max(0.0);
                            if (used - w).abs() > 0.5 {
                                ui.data_mut(|d| d.insert_temp(wid, used));
                                ui.ctx().request_repaint();
                            }
                        });
                    });
                });
        });
        if show {
            Self::focus_popup(ui.ctx(), pg);
        }
        if back {
            self.pop_in(pg);
        }
    }

    /// The right-click menu of a page in the list or the overview: pin or unpin it, open it in
    /// its own window, or show / bring back its window.
    fn pin_menu(&mut self, resp: &egui::Response, pg: Page) {
        let pinned = self.pinned.contains(&pg);
        let popped = self.popped.contains(&pg);
        let place = self.pinned.iter().position(|x| *x == pg);
        let last = self.pinned.len().saturating_sub(1);
        let (mut toggle, mut out, mut show, mut back) = (false, false, false, false);
        let mut by = 0;
        resp.context_menu(|ui| {
            if ui.button(if pinned { t("Bỏ ghim") } else { t("Ghim lên đầu") }).clicked() {
                toggle = true;
                ui.close();
            }
            // The order of the pins, when there is one to change.
            if let Some(i) = place.filter(|_| last > 0) {
                if ui.add_enabled(i > 0, egui::Button::new(t("Chuyển lên"))).clicked() {
                    by = -1;
                    ui.close();
                }
                if ui.add_enabled(i < last, egui::Button::new(t("Chuyển xuống"))).clicked() {
                    by = 1;
                    ui.close();
                }
                ui.separator();
            }
            if popped {
                if ui.button(t("Hiện cửa sổ")).clicked() {
                    show = true;
                    ui.close();
                }
                if ui.button(t("Đưa về đây")).clicked() {
                    back = true;
                    ui.close();
                }
            } else if ui.button(t("Mở trong cửa sổ riêng")).clicked() {
                out = true;
                ui.close();
            }
        });
        if toggle {
            self.toggle_pin(pg);
        }
        if by != 0 && move_pin(&mut self.pinned, pg, by) {
            self.save();
        }
        if out {
            self.pop_out(pg);
        }
        if show {
            Self::focus_popup(&resp.ctx, pg);
        }
        if back {
            self.pop_in(pg);
        }
    }

    fn list_ui(&mut self, ui: &mut egui::Ui, p: &Palette, icons_only: bool) {
        if icons_only {
            self.icons_ui(ui, p);
            return;
        }

        // Search: Ctrl+F on the list's own page would clash with pages that use it, so the box
        // is reached by click or Ctrl+Shift+F. Up/Down move the highlight among the matches,
        // Enter opens it (the first match by default), Esc clears.
        let search_id = egui::Id::NULL.with("toolbox-search");
        let had_focus = ui.memory(|m| m.has_focus(search_id));
        let (down, up) = if had_focus {
            ui.input_mut(|i| (i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowDown), i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowUp)))
        } else {
            (false, false)
        };
        let resp = ui.add_sized(
            [ui.available_width(), 30.0],
            egui::TextEdit::singleline(&mut self.filter).align(egui::Align2::LEFT_CENTER).id(search_id).hint_text(t("Tìm tiện ích…")).margin(egui::Margin { left: 8, right: 28, top: 7, bottom: 7 }),
        );
        if search_icon(ui, p, resp.rect, search_id, &mut self.filter) {
            self.cursor = 0;
            self.focus_filter = true;
        }
        if self.focus_filter {
            resp.request_focus();
            self.focus_filter = false;
        }
        if resp.changed() {
            self.cursor = 0;
            self.scroll_cursor = true;
        }
        let shown = self.shown();
        if down || up {
            self.cursor = move_cursor(self.cursor, shown.len(), if down { 1 } else { -1 });
            self.scroll_cursor = true;
        }
        if resp.lost_focus() {
            let (enter, esc) = ui.input(|i| (i.key_pressed(egui::Key::Enter), i.key_pressed(egui::Key::Escape)));
            if enter {
                if let Some(pg) = shown.get(self.cursor.min(shown.len().saturating_sub(1))).copied() {
                    self.select(pg);
                }
            }
            if esc {
                self.filter.clear();
                self.peek = false;
            }
            // A search left empty (clicked away) folds a peeked list back to icons.
            if self.filter.trim().is_empty() {
                self.peek = false;
            }
            self.cursor = 0;
        }
        self.search_focus = resp.has_focus();
        ui.add_space(6.0);

        let searching = !self.filter.trim().is_empty();
        egui::ScrollArea::vertical().id_salt("toolbox-list-rows").auto_shrink([false, false]).show(ui, |ui| {
            // Close rows: every page fits a window of the usual height, or nearly.
            ui.spacing_mut().item_spacing.y = 2.0;
            if shown.is_empty() {
                ui.add_space(24.0);
                ui.vertical_centered(|ui| {
                    ui.label(RichText::new(t("Không có tiện ích nào khớp")).color(p.fg2));
                    ui.add_space(6.0);
                    if kit::btn(ui, p, "x", t("Xoá tìm kiếm")).clicked() {
                        self.filter.clear();
                        self.cursor = 0;
                        self.focus_filter = true;
                    }
                });
                return;
            }
            if !searching {
                if !self.pinned.is_empty() {
                    list_head(ui, p, t("GHIM"));
                    for pg in self.pinned.clone() {
                        self.list_row(ui, p, pg, false, false);
                    }
                }
                let recent = recent_extra(&self.recent, &self.pinned);
                if !recent.is_empty() {
                    list_head(ui, p, t("GẦN ĐÂY"));
                    for pg in recent {
                        self.list_row(ui, p, pg, false, false);
                    }
                }
            }
            let hi = if self.search_focus { shown.get(self.cursor.min(shown.len() - 1)).copied() } else { None };
            if searching {
                // Best match first, one flat list: Enter opens the top row.
                let n = shown.len();
                list_head(ui, p, &crate::i18n::tf(format!("TÌM THẤY {n}")));
                for pg in shown.iter().copied() {
                    let resp = self.list_row(ui, p, pg, hi == Some(pg), true);
                    self.reveal_row(&resp, pg);
                }
            }
            for g in Group::ALL.into_iter().filter(|_| !searching) {
                let pages: Vec<Page> = shown.iter().copied().filter(|pg| pg.group() == g).collect();
                if pages.is_empty() {
                    continue;
                }
                list_head(ui, p, g.name());
                for pg in pages {
                    let resp = self.list_row(ui, p, pg, hi == Some(pg), false);
                    self.reveal_row(&resp, pg);
                }
            }
            ui.add_space(10.0);
            ui.label(RichText::new(t("Ctrl+PageUp / PageDown: chuyển tiện ích")).size(11.0).color(p.fg3));
            ui.label(RichText::new(t("Ctrl+Shift+F: tìm · ↑ ↓ Enter: mở")).size(11.0).color(p.fg3));
        });
    }

    /// A full row with its pin star; opens the page or toggles the pin.
    fn list_row(&mut self, ui: &mut egui::Ui, p: &Palette, pg: Page, hi: bool, with_desc: bool) -> egui::Response {
        let (resp, star) = self.row(ui, p, pg, hi, with_desc);
        if hi && self.scroll_cursor {
            resp.scroll_to_me(None);
            self.scroll_cursor = false;
        }
        if star {
            self.toggle_pin(pg);
        } else if resp.clicked() {
            self.select(pg);
        }
        self.pin_menu(&resp, pg);
        resp
    }

    /// Scrolls the open page's row into view when the page was opened from elsewhere (not for the
    /// copies in the pinned section: the row in its group tells where it is).
    fn reveal_row(&mut self, resp: &egui::Response, pg: Page) {
        if self.reveal && self.page == Some(pg) {
            resp.scroll_to_me(None);
            self.reveal = false;
        }
    }

    /// The folded list: a search button, pinned pages, then every page by group, as icons.
    fn icons_ui(&mut self, ui: &mut egui::Ui, p: &Palette) {
        egui::ScrollArea::vertical().id_salt("toolbox-list-icons").auto_shrink([false, false]).show(ui, |ui| {
            let (rect, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 34.0), Sense::click());
            let (h, _) = kit::anim(ui, &resp);
            ui.painter().rect_filled(rect, 7.0, kit::mix(p.panel, p.bg3, h));
            crate::icons::paint(ui, egui::Rect::from_center_size(rect.center(), Vec2::splat(17.0)), "search", 17.0, kit::mix(p.fg2, p.fg, h));
            kit::focus_ring(ui, p, &resp, rect, 7.0);
            if resp.on_hover_text(t("Tìm tiện ích (Ctrl+Shift+F)")).clicked() {
                // The overview has its own search box; a page needs the full list.
                self.peek = self.page.is_some();
                self.focus_filter = true;
            }
            if !self.pinned.is_empty() {
                self.icons_sep(ui, p);
                for pg in self.pinned.clone() {
                    self.icon_row(ui, p, pg);
                }
            }
            for g in Group::ALL {
                let pages: Vec<Page> = Page::ALL.iter().copied().filter(|pg| pg.group() == g).collect();
                if pages.is_empty() {
                    continue;
                }
                self.icons_sep(ui, p);
                for pg in pages {
                    let resp = self.icon_row(ui, p, pg);
                    self.reveal_row(&resp, pg);
                }
            }
        });
    }

    fn icons_sep(&self, ui: &mut egui::Ui, p: &Palette) {
        let y = ui.cursor().top();
        ui.painter().hline(ui.max_rect().x_range().shrink(6.0), y, Stroke::new(1.0, p.border));
        ui.add_space(5.0);
    }

    fn icon_row(&mut self, ui: &mut egui::Ui, p: &Palette, pg: Page) -> egui::Response {
        let (rect, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 34.0), Sense::click());
        let on = Some(pg) == self.page;
        let (h, _) = kit::anim(ui, &resp);
        let fill = if on { kit::mix(p.bg2, ACCENT, 0.16) } else { kit::mix(p.panel, p.bg3, h) };
        ui.painter().rect_filled(rect, 7.0, fill);
        crate::icons::paint(ui, egui::Rect::from_center_size(rect.center(), Vec2::splat(18.0)), pg.icon(), 18.0, if on { accent(p) } else { kit::mix(p.fg2, p.fg, h) });
        kit::focus_ring(ui, p, &resp, rect, 7.0);
        let pinned = self.pinned.contains(&pg);
        let mut tip = if pinned { format!("{}  ★\n{}", pg.name(), pg.desc()) } else { format!("{}\n{}", pg.name(), pg.desc()) };
        if self.popped.contains(&pg) {
            tip = format!("{tip}\n{}", t("Đang mở trong cửa sổ riêng"));
        }
        let resp = resp.on_hover_text(tip);
        if resp.clicked() {
            self.select(pg);
        }
        self.pin_menu(&resp, pg);
        resp
    }

    /// A page row: icon and name, and while searching (`with_desc`) the description on up to two
    /// lines, which often tells why the page was found (the plain list shows it as a tooltip: cut
    /// to one line it never fitted). The open page has an accent bar, the search highlight an
    /// outline. A star on the right (shown on hover, always when pinned) pins
    /// the page; the second value is whether it was clicked.
    fn row(&self, ui: &mut egui::Ui, p: &Palette, pg: Page, hi: bool, with_desc: bool) -> (egui::Response, bool) {
        let w = ui.available_width();
        let desc = with_desc.then(|| {
            // The icon's room on the left, 8 px on the right: the star sits above, by the name.
            let mut job = egui::text::LayoutJob::simple(pg.desc().to_string(), egui::FontId::proportional(11.5), p.fg3, (w - 46.0).max(10.0));
            job.wrap.max_rows = 2;
            job.wrap.overflow_character = Some('…');
            ui.painter().layout_job(job)
        });
        let height = desc.as_ref().map_or(30.0, |g| 24.0 + g.size().y + 6.0);
        let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, height), Sense::click());
        // The middle of the name's line.
        let name_y = if desc.is_some() { rect.top() + 14.0 } else { rect.center().y };
        let star_rect = egui::Rect::from_center_size(egui::pos2(rect.right() - 14.0, name_y), Vec2::splat(20.0));
        let star = ui.interact(star_rect, resp.id.with("pin"), Sense::click());
        let on = Some(pg) == self.page;
        let over = resp.contains_pointer() || star.hovered();
        let h = ui.ctx().animate_bool_with_time(resp.id.with("fx-h"), over, 0.12);
        if resp.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        let fill = if on { kit::mix(p.bg2, ACCENT, if p.dark { 0.22 } else { 0.12 }) } else { kit::mix(p.panel, p.bg3, h.max(if hi { 0.7 } else { 0.0 })) };
        ui.painter().rect_filled(rect, 7.0, fill);
        if hi {
            ui.painter().rect_stroke(rect, 7.0, Stroke::new(1.0, kit::mix(p.border, ACCENT, 0.7)), egui::StrokeKind::Inside);
        }
        if on {
            ui.painter().rect_filled(egui::Rect::from_min_size(rect.min + Vec2::new(0.0, 7.0), Vec2::new(3.0, rect.height() - 14.0)), 2.0, accent(p));
        }
        kit::focus_ring(ui, p, &resp, rect, 7.0);
        let icon_c = if on { accent(p) } else { kit::mix(p.fg2, p.fg, h) };
        crate::icons::paint(ui, egui::Rect::from_center_size(egui::pos2(rect.left() + 20.0, rect.center().y), Vec2::splat(18.0)), pg.icon(), 18.0, icon_c);
        let pinned = self.pinned.contains(&pg);
        let x = rect.left() + 38.0;
        let popped = self.popped.contains(&pg);
        // Room for the star is kept whether it shows or not, so names do not jump on hover.
        let tw = rect.right() - x - if popped { 48.0 } else { 28.0 };
        let name = kit::elide(ui, pg.name(), tw, 13.0);
        ui.painter().text(egui::pos2(x, name_y), egui::Align2::LEFT_CENTER, name, egui::FontId::proportional(13.0), p.fg);
        if let Some(g) = desc {
            ui.painter().galley(egui::pos2(x, rect.top() + 24.0), g, p.fg3);
        }
        if popped {
            crate::icons::paint(ui, egui::Rect::from_center_size(egui::pos2(rect.right() - 34.0, name_y), Vec2::splat(14.0)), "external", 12.0, p.fg3);
        }
        if pinned || over {
            let sh = ui.ctx().animate_bool_with_time(star.id.with("fx-h"), star.hovered(), 0.12);
            if sh > 0.0 {
                ui.painter().rect_filled(star_rect, 6.0, kit::mix(fill, p.bg3, sh));
            }
            let c = if pinned { star_color(p) } else { kit::mix(p.fg3, p.fg, sh) };
            crate::icons::paint(ui, star_rect, "star", 14.0, c);
            if star.hovered() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            }
        }
        let star_clicked = star.on_hover_text(if pinned { t("Bỏ ghim") } else { t("Ghim lên đầu") }).clicked();
        let tip = if popped { format!("{}\n{}", pg.desc(), t("Đang mở trong cửa sổ riêng")) } else { pg.desc().to_string() };
        (resp.on_hover_text(tip), star_clicked)
    }

    /// Picks the overview's group chip (`None`: every group), remembered across starts.
    fn set_group(&mut self, g: Option<Group>) {
        if self.group != g {
            self.group = g;
            self.save();
        }
    }

    /// The overview's own search box, shown while the list is folded to icons (so the search is
    /// never hidden). Up/Down move the highlight among the cards, Enter opens it, Esc clears.
    /// Gives the highlighted page.
    fn home_search_ui(&mut self, ui: &mut egui::Ui, p: &Palette, open: &mut Option<Page>) -> Option<Page> {
        let id = egui::Id::NULL.with("toolbox-home-search");
        let had_focus = ui.memory(|m| m.has_focus(id));
        let (down, up) = if had_focus {
            ui.input_mut(|i| (i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowDown), i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowUp)))
        } else {
            (false, false)
        };
        let w = ui.available_width().min(460.0);
        let resp = ui.add_sized([w, 30.0], egui::TextEdit::singleline(&mut self.filter).align(egui::Align2::LEFT_CENTER).id(id).hint_text(t("Tìm tiện ích…")).margin(egui::Margin { left: 8, right: 28, top: 7, bottom: 7 }));
        let resp = resp.on_hover_text(t("Tìm tiện ích (Ctrl+Shift+F)"));
        // The right margin keeps typed text clear of the icon.
        if search_icon(ui, p, resp.rect, id, &mut self.filter) {
            self.cursor = 0;
            self.focus_filter = true;
        }
        if self.focus_filter {
            resp.request_focus();
            self.focus_filter = false;
        }
        if resp.changed() {
            self.cursor = 0;
            self.scroll_cursor = true;
        }
        let hits: Vec<Page> = if self.filter.trim().is_empty() { Vec::new() } else { self.shown().into_iter().filter(|pg| self.group.is_none_or(|g| pg.group() == g)).collect() };
        if down || up {
            self.cursor = move_cursor(self.cursor, hits.len(), if down { 1 } else { -1 });
            self.scroll_cursor = true;
        }
        if resp.lost_focus() {
            let (enter, esc) = ui.input(|i| (i.key_pressed(egui::Key::Enter), i.key_pressed(egui::Key::Escape)));
            if enter {
                if let Some(pg) = hits.get(self.cursor.min(hits.len().saturating_sub(1))).copied() {
                    *open = Some(pg);
                }
            }
            if esc {
                self.filter.clear();
            }
            self.cursor = 0;
        }
        if resp.has_focus() { hits.get(self.cursor.min(hits.len().saturating_sub(1))).copied() } else { None }
    }

    /// The overview: every page as a card, by group (or only the group of the chip picked, or the
    /// search results, best first); pinned pages come first. A click opens a page.
    fn overview_ui(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let mut open = None;
        // Asked for outside the scroll area, where the height is endless.
        let view_h = ui.available_height();
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            let mut hi = None;
            // Narrow windows keep more room for the cards.
            let side = if ui.available_width() < 420.0 { 12 } else { 24 };
            egui::Frame::new().inner_margin(egui::Margin { left: side, right: side, top: 14, bottom: 24 }).show(ui, |ui| {
                // No title: the header above already says "All tools".
                ui.add(egui::Label::new(RichText::new(t("Chọn một tiện ích để bắt đầu. Chuột phải để ghim; Ctrl+Shift+F để tìm.")).size(12.5).color(p.fg2)).wrap());
                ui.add_space(10.0);
                if self.list_icons {
                    hi = self.home_search_ui(ui, p, &mut open);
                    ui.add_space(10.0);
                }
                let searching = !self.filter.trim().is_empty();
                let shown = self.shown();
                // Group chips: each with how many pages it shows under the current search.
                let mut pick = None;
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = Vec2::new(6.0, 6.0);
                    if chip(ui, p, t("Tất cả"), shown.len(), self.group.is_none()).clicked() {
                        pick = Some(None);
                    }
                    for g in Group::ALL {
                        let n = shown.iter().filter(|pg| pg.group() == g).count();
                        if chip(ui, p, &title_case(g.name()), n, self.group == Some(g)).clicked() {
                            pick = Some(if self.group == Some(g) { None } else { Some(g) });
                        }
                    }
                });
                if let Some(g) = pick {
                    self.set_group(g);
                }
                let in_group = |pg: &Page| self.group.is_none_or(|g| pg.group() == g);
                if searching {
                    let hits: Vec<Page> = shown.iter().copied().filter(in_group).collect();
                    if hits.is_empty() {
                        // Matches the group chip hides are offered; else only clearing helps.
                        let elsewhere = !shown.is_empty();
                        ui.allocate_ui(Vec2::new(ui.available_width(), (view_h - 180.0).clamp(160.0, 420.0)), |ui| {
                            kit::empty_state(ui, p, "search", t("Không có tiện ích nào khớp"), t("Thử từ khác hoặc ngắn hơn. Gõ không dấu cũng được."), |ui| {
                                if elsewhere {
                                    if kit::btn(ui, p, "list", t("Mọi nhóm")).clicked() {
                                        self.set_group(None);
                                    }
                                } else if kit::btn(ui, p, "x", t("Xoá tìm kiếm")).clicked() {
                                    self.filter.clear();
                                    self.cursor = 0;
                                    // Back to the overview's own box when it shows one.
                                    self.focus_filter = self.list_icons;
                                }
                            });
                        });
                        return;
                    }
                    ui.add_space(16.0);
                    // A pasted paragraph would otherwise fill the heading.
                    let q = clip_chars(self.filter.trim(), 40);
                    let n = hits.len();
                    ui.label(head_text(p, &crate::i18n::tf(format!("KẾT QUẢ CHO “{q}” · {n}"))));
                    ui.add_space(6.0);
                    self.cards(ui, p, &hits, "hit", hi, &mut open);
                    return;
                }
                let pinned: Vec<Page> = self.pinned.iter().copied().filter(in_group).collect();
                if !pinned.is_empty() {
                    ui.add_space(16.0);
                    ui.label(head_text(p, t("GHIM")));
                    ui.add_space(6.0);
                    self.cards(ui, p, &pinned, "pin", None, &mut open);
                }
                for g in Group::ALL {
                    if self.group.is_some_and(|x| x != g) {
                        continue;
                    }
                    let pages: Vec<Page> = Page::ALL.iter().copied().filter(|pg| pg.group() == g).collect();
                    if pages.is_empty() {
                        continue;
                    }
                    ui.add_space(16.0);
                    ui.label(head_text(p, g.name()));
                    ui.add_space(6.0);
                    self.cards(ui, p, &pages, "all", None, &mut open);
                }
            });
        });
        if let Some(pg) = open {
            self.reveal = true;
            self.select(pg);
        }
    }

    /// A grid of page cards, as many columns as fit; `salt` keeps the ids of a page shown twice
    /// (pinned and in its group) apart; `hi` is outlined (the search box's Enter opens it).
    fn cards(&mut self, ui: &mut egui::Ui, p: &Palette, pages: &[Page], salt: &str, hi: Option<Page>, open: &mut Option<Page>) {
        const GAP: f32 = 10.0;
        const MIN_W: f32 = 240.0;
        const CARD_H: f32 = 74.0;
        let avail = ui.available_width();
        let cols = card_cols(avail, MIN_W, GAP);
        let card_w = (avail - GAP * (cols as f32 - 1.0)) / cols as f32;
        // The layout adds its own spacing under each row: left out, so rows are as far apart as columns.
        let below = (GAP - ui.spacing().item_spacing.y).max(0.0);
        for chunk in pages.chunks(cols) {
            let (row, _) = ui.allocate_exact_size(Vec2::new(avail, CARD_H), Sense::hover());
            for (k, pg) in chunk.iter().copied().enumerate() {
                let r = egui::Rect::from_min_size(row.min + Vec2::new(k as f32 * (card_w + GAP), 0.0), Vec2::new(card_w, CARD_H));
                let resp = self.card(ui, p, pg, r, salt);
                if hi == Some(pg) {
                    ui.painter().rect_stroke(r, 10.0, Stroke::new(1.5, accent(p)), egui::StrokeKind::Inside);
                    if std::mem::take(&mut self.scroll_cursor) {
                        resp.scroll_to_me(None);
                    }
                }
                if resp.clicked() {
                    *open = Some(pg);
                }
                self.pin_menu(&resp, pg);
            }
            ui.add_space(below);
        }
    }

    fn card(&self, ui: &mut egui::Ui, p: &Palette, pg: Page, r: egui::Rect, salt: &str) -> egui::Response {
        const NAME_H: f32 = 20.0;
        let resp = ui.interact(r, ui.scope_id().with(("toolbox-card", salt, pg.id())), Sense::click());
        let (h, d) = kit::anim(ui, &resp);
        let r = r.translate(Vec2::new(0.0, d));
        ui.painter().rect(r, 10.0, kit::mix(p.bg2, p.bg3, h), Stroke::new(1.0, kit::mix(p.border, ACCENT, h * 0.7)), egui::StrokeKind::Inside);
        let ic = egui::Rect::from_center_size(egui::pos2(r.left() + 32.0, r.center().y), Vec2::splat(36.0));
        ui.painter().rect_filled(ic, 9.0, kit::mix(p.bg2, ACCENT, if p.dark { 0.24 } else { 0.14 }));
        crate::icons::paint(ui, ic, pg.icon(), 18.0, accent(p));
        let x = r.left() + 62.0;
        let pinned = self.pinned.contains(&pg);
        let popped = self.popped.contains(&pg);
        // The name ends before the marks in the corner (two when pinned and popped out).
        let tw = (r.right() - x - if pinned && popped { 44.0 } else { 26.0 }).max(10.0);
        let name = kit::elide(ui, pg.name(), tw, 13.5);
        let mut job = egui::text::LayoutJob::simple(pg.desc().to_string(), egui::FontId::proportional(11.5), p.fg3, (r.right() - x - 12.0).max(10.0));
        job.wrap.max_rows = 2;
        // A cut description ends in "…" instead of stopping mid-word.
        job.wrap.overflow_character = Some('…');
        let galley = ui.painter().layout_job(job);
        // The name and the one or two lines under it are centred together, level with the icon.
        let y = r.center().y - (NAME_H + galley.size().y) / 2.0;
        ui.painter().text(egui::pos2(x, y + NAME_H / 2.0 - 1.0), egui::Align2::LEFT_CENTER, name, egui::FontId::new(13.5, crate::theme::bold()), p.fg);
        ui.painter().galley(egui::pos2(x, y + NAME_H), galley, p.fg3);
        kit::focus_ring(ui, p, &resp, r, 10.0);
        if pinned {
            crate::icons::paint(ui, egui::Rect::from_center_size(egui::pos2(r.right() - 14.0, r.top() + 16.0), Vec2::splat(14.0)), "star", 13.0, star_color(p));
        }
        let mut tip = format!("{}\n{}", pg.name(), pg.desc());
        if popped {
            // Opening it shows where its window is; the mark says so before the click.
            let cx = r.right() - if pinned { 32.0 } else { 14.0 };
            crate::icons::paint(ui, egui::Rect::from_center_size(egui::pos2(cx, r.top() + 16.0), Vec2::splat(14.0)), "external", 12.0, p.fg3);
            tip = format!("{tip}\n{}", t("Đang mở trong cửa sổ riêng"));
        }
        resp.on_hover_text(tip)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tb() -> Toolbox {
        Toolbox::from_saved(Saved { page: Some(Page::ALL[0].id().into()), ..Default::default() }, None)
    }

    fn temp_dir(tag: &str) -> std::path::PathBuf {
        let ms = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let d = std::env::temp_dir().join(format!("devsuite-toolbox-test-{tag}-{}-{ms}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn bad_copies(dir: &std::path::Path) -> Vec<std::path::PathBuf> {
        std::fs::read_dir(dir).unwrap().filter_map(|e| e.ok()).map(|e| e.path()).filter(|p| p.file_name().unwrap().to_string_lossy().contains(".bad-")).collect()
    }

    #[test]
    fn load_settings_missing_blank_and_good() {
        let dir = temp_dir("load");
        let path = dir.join("s.json");
        let (s, ok): (Saved, bool) = load_settings(&path, true);
        assert!(ok && s.page.is_none());
        std::fs::write(&path, "\u{feff}  \n").unwrap();
        let (_, ok): (Saved, bool) = load_settings(&path, true);
        assert!(ok);
        std::fs::write(&path, "\u{feff}{\"page\":\"json\",\"folded\":true}").unwrap();
        let (s, ok): (Saved, bool) = load_settings(&path, true);
        assert!(ok && s.folded && s.page.as_deref() == Some("json"));
        assert!(bad_copies(&dir).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn load_settings_keeps_a_broken_file_aside() {
        let dir = temp_dir("broken");
        let path = dir.join("s.json");
        std::fs::write(&path, "{\"page\": \"js").unwrap();
        // Not allowed to copy (screenshot runs): defaults, and never save over it.
        let (s, ok): (Saved, bool) = load_settings(&path, false);
        assert!(!ok && s.page.is_none());
        assert!(bad_copies(&dir).is_empty());
        // Copied aside: the next save may replace the file.
        let (_, ok): (Saved, bool) = load_settings(&path, true);
        assert!(ok);
        let copies = bad_copies(&dir);
        assert_eq!(copies.len(), 1);
        assert_eq!(std::fs::read_to_string(&copies[0]).unwrap(), "{\"page\": \"js");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn load_settings_unreadable_blocks_saving() {
        // A directory where the file should be: reading fails with something other than NotFound.
        let dir = temp_dir("unreadable");
        let path = dir.join("s.json");
        std::fs::create_dir_all(&path).unwrap();
        let (_, ok): (Saved, bool) = load_settings(&path, true);
        assert!(!ok);
        let _ = std::fs::remove_dir_all(&dir);
    }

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
    fn search_folds_upper_case_decomposed_and_d() {
        assert!(Page::Encode.matches("MÃ HOÁ"));
        // NFD: "ã" typed as "a" + combining tilde.
        assert!(Page::Encode.matches("ma\u{303} hoa\u{301}"));
        assert!(Page::Units.matches("doi don vi"));
        assert!(Page::Units.matches("ĐỔI"));
        // Typed without the space.
        assert!(Page::Encode.matches("mahoa"));
        // A lone mark is no word: it filters nothing.
        assert!(Page::Qr.matches("\u{301}"));
    }

    #[test]
    fn search_ranks_name_over_description() {
        // "CSV" is the Table page's name, only in the description of JSON and Fake data.
        assert_eq!(search("csv", &[])[0], Page::Table);
        assert_eq!(search("json", &[])[0], Page::Json);
        // "thời gian" starts the Time page's name and is only in the calculator's description.
        let r = search("thoi gian", &[]);
        assert_eq!(r[0], Page::Time);
        assert!(r.contains(&Page::Calc));
        assert_eq!(search("ma hoa", &[])[0], Page::Encode);
        assert_eq!(search("regex", &[])[0], Page::Regex);
        // Every match is kept, none twice.
        let all = search("a", &[]);
        for (i, a) in all.iter().enumerate() {
            assert!(!all[i + 1..].contains(a));
        }
    }

    #[test]
    fn search_words_find_pages_the_texts_do_not_name() {
        for (q, pg) in [("password", Page::Time), ("compare", Page::Diff), ("network", Page::Net), ("stopwatch", Page::Timer), ("decode", Page::Encode), ("sha256", Page::Encode), ("giai ma", Page::Encode), ("todo", Page::Notes), ("process", Page::Sysmon), ("crop", Page::Image)] {
            assert_eq!(search(q, &[]).first(), Some(&pg), "{q}");
        }
        // Only from a word's start, and below a description that says it.
        assert!(!Page::Time.matches("assword"));
        assert!(Page::Encode.score("jwt") > Page::Encode.score("md5"));
    }

    #[test]
    fn everyday_words_find_the_right_page() {
        for (q, pg) in [
            ("định dạng json", Page::Json),
            ("json to csv", Page::Json),
            ("đọc file json", Page::Json),
            ("nhị phân", Page::Calc),
            ("băm", Page::Encode),
            ("cân nặng", Page::Units),
            ("múi giờ", Page::Time),
            ("dem tu", Page::Text),
            ("utf-8", Page::Unicode),
            ("md", Page::Markdown),
            ("nhat ky", Page::Logview),
            ("ip", Page::Net),
            ("hình ảnh", Page::Image),
            ("wifi", Page::Qr),
            ("đồng hồ", Page::Timer),
            ("dong ho", Page::Timer),
            ("memo", Page::Notes),
            // Two subjects in one search: the page that does both (JSON has a compare tab).
            ("so sánh json", Page::Json),
            ("json diff", Page::Json),
            ("so sánh", Page::Diff),
            ("diff", Page::Diff),
            ("ảnh base64", Page::Image),
            ("base64", Page::Encode),
            ("generate password", Page::Time),
        ] {
            assert_eq!(search(q, &[]).first(), Some(&pg), "{q}");
        }
        // Filler never matches on its own, nor hides that a real word is unknown.
        assert!(search("json zzzz", &[]).is_empty());
        assert!(!Page::Json.matches("my"));
    }

    #[test]
    fn the_palette_opens_a_page_with_its_row_in_view() {
        let mut tb = tb();
        tb.reveal = false;
        tb.filter = "csv".into();
        tb.palette_open("snippets");
        assert_eq!(tb.page, Some(Page::Snippets));
        assert!(tb.reveal && tb.filter.is_empty());
    }

    #[test]
    fn search_typed_marks_and_favourites_break_ties() {
        assert!(Page::Encode.score("mã hoá").unwrap() > Page::Encode.score("ma hoa").unwrap());
        // JSON and Fake data both have "CSV" in their description: a favourite comes first.
        let plain = search("csv", &[]);
        let pj = plain.iter().position(|x| *x == Page::Json).unwrap();
        let pf = plain.iter().position(|x| *x == Page::Fake).unwrap();
        assert!(pj < pf);
        let fav = search("csv", &[Page::Fake]);
        let pj = fav.iter().position(|x| *x == Page::Json).unwrap();
        let pf = fav.iter().position(|x| *x == Page::Fake).unwrap();
        assert!(pf < pj);
        assert_eq!(fav[0], Page::Table);
        // No search: the list order, favourites or not.
        assert_eq!(search("  ", &[Page::Snippets]), search("", &[]));
    }

    #[test]
    fn shown_uses_pins_for_ties() {
        let mut tb = tb();
        tb.pinned = vec![Page::Fake];
        tb.filter = "csv".into();
        let s = tb.shown();
        assert!(s.iter().position(|x| *x == Page::Fake) < s.iter().position(|x| *x == Page::Json));
        tb.filter = "khong co gi".into();
        assert!(tb.shown().is_empty());
        // Stepping with no match falls back to every page.
        tb.page = None;
        assert_eq!(tb.step(1), search("", &[])[0]);
    }

    #[test]
    fn list_button_always_changes_what_shows() {
        for folded in [false, true] {
            for narrow in [false, true] {
                for peek in [false, true] {
                    let icons = |f: bool, pk: bool| (f || narrow) && !pk;
                    let was = icons(folded, peek);
                    let (f, pk) = toggle_list(folded, was, narrow);
                    assert_eq!(icons(f, pk), !was, "folded={folded} narrow={narrow} peek={peek}");
                    // A narrow window never changes the saved choice.
                    assert!(!narrow || f == folded);
                }
            }
        }
    }

    #[test]
    fn card_columns_and_chip_labels() {
        assert_eq!(card_cols(100.0, 240.0, 10.0), 1);
        assert_eq!(card_cols(0.0, 240.0, 10.0), 1);
        assert_eq!(card_cols(490.0, 240.0, 10.0), 2);
        assert_eq!(card_cols(5000.0, 240.0, 10.0), 4);
        assert_eq!(title_case("LẬP TRÌNH"), "Lập trình");
        assert_eq!(title_case("ĐỔI"), "Đổi");
        assert_eq!(title_case(""), "");
    }

    #[test]
    fn step_wraps() {
        let mut tb = tb();
        assert_eq!(tb.step(-1), *nav_order("").last().unwrap());
        tb.page = nav_order("").last().copied();
        assert_eq!(tb.step(1), nav_order("")[0]);
    }

    #[test]
    fn step_from_overview_goes_to_an_end() {
        let mut tb = tb();
        tb.page = None;
        assert_eq!(tb.step(1), nav_order("")[0]);
        assert_eq!(tb.step(-1), *nav_order("").last().unwrap());
    }

    #[test]
    fn every_group_used_has_a_name() {
        for pg in Page::ALL {
            assert!(!pg.group().name().is_empty());
            assert!(!pg.icon().is_empty());
        }
    }

    #[test]
    fn pin_toggles_and_keeps_order() {
        let mut v = Vec::new();
        assert!(toggle_pin(&mut v, Page::Qr));
        assert!(toggle_pin(&mut v, Page::Json));
        assert_eq!(v, vec![Page::Qr, Page::Json]);
        assert!(!toggle_pin(&mut v, Page::Qr));
        assert_eq!(v, vec![Page::Json]);
    }

    #[test]
    fn pins_move_within_the_list() {
        let mut v = vec![Page::Qr, Page::Json, Page::Time];
        assert!(move_pin(&mut v, Page::Time, -1));
        assert_eq!(v, vec![Page::Qr, Page::Time, Page::Json]);
        assert!(move_pin(&mut v, Page::Qr, 1));
        assert_eq!(v, vec![Page::Time, Page::Qr, Page::Json]);
        // At the ends, or not pinned: nothing moves.
        assert!(!move_pin(&mut v, Page::Time, -1));
        assert!(!move_pin(&mut v, Page::Json, 1));
        assert!(!move_pin(&mut v, Page::Color, 1));
        assert_eq!(v, vec![Page::Time, Page::Qr, Page::Json]);
    }

    #[test]
    fn recent_is_newest_first_unique_and_capped() {
        let mut v = Vec::new();
        for pg in [Page::Json, Page::Calc, Page::Format, Page::Fake, Page::Encode, Page::Units] {
            push_recent(&mut v, pg);
        }
        assert_eq!(v, vec![Page::Units, Page::Encode, Page::Fake, Page::Format, Page::Calc]);
        push_recent(&mut v, Page::Format);
        assert_eq!(v, vec![Page::Format, Page::Units, Page::Encode, Page::Fake, Page::Calc]);
        assert_eq!(v.len(), RECENT_MAX);
    }

    #[test]
    fn recent_section_skips_pinned() {
        let recent = vec![Page::Json, Page::Qr];
        assert_eq!(recent_extra(&recent, &[Page::Qr]), vec![Page::Json]);
        assert!(recent_extra(&recent, &[Page::Qr, Page::Json]).is_empty());
    }

    #[test]
    fn select_records_recent() {
        let mut tb = tb();
        tb.select(Page::Qr);
        tb.select(Page::Diff);
        tb.select(Page::Qr);
        assert_eq!(tb.page, Some(Page::Qr));
        assert_eq!(tb.recent, vec![Page::Qr, Page::Diff]);
    }

    #[test]
    fn old_state_files_still_load() {
        let s: Saved = serde_json::from_str(r#"{"page":"qr","folded":true}"#).unwrap();
        let tb = Toolbox::from_saved(s, None);
        assert_eq!(tb.page, Some(Page::Qr));
        assert!(tb.folded);
        assert!(tb.pinned.is_empty() && tb.recent.is_empty());
        // First run: no page yet, so the overview shows.
        assert_eq!(Toolbox::from_saved(Saved::default(), None).page, None);
    }

    #[test]
    fn saved_state_round_trips_and_drops_unknown_ids() {
        let s: Saved = serde_json::from_str(r#"{"page":null,"pinned":["qr","gone","qr","json"],"recent":["a","b","diff","c","d","e","f","g","time"]}"#).unwrap();
        let tb = Toolbox::from_saved(s, None);
        assert_eq!(tb.page, None);
        assert_eq!(tb.pinned, vec![Page::Qr, Page::Json]);
        assert_eq!(tb.recent, vec![Page::Diff, Page::Time]);
        let back = tb.to_saved();
        assert_eq!(back.pinned, vec!["qr", "json"]);
        assert_eq!(back.recent, vec!["diff", "time"]);
        assert_eq!(back.page, None);
    }

    #[test]
    fn pop_out_and_in_keep_one_entry_per_page() {
        let mut v = Vec::new();
        assert!(pop_out(&mut v, Page::Json));
        assert!(!pop_out(&mut v, Page::Json));
        assert!(pop_out(&mut v, Page::Qr));
        assert_eq!(v, vec![Page::Json, Page::Qr]);
        assert!(pop_in(&mut v, Page::Json));
        assert!(!pop_in(&mut v, Page::Json));
        assert_eq!(v, vec![Page::Qr]);
    }

    #[test]
    fn palette_lists_every_page_once_and_each_id_opens() {
        let all = Toolbox::palette_pages();
        assert_eq!(all.len(), Page::ALL.len());
        for pg in Page::ALL {
            let hit: Vec<_> = all.iter().filter(|x| Page::from_id(x.0) == Some(*pg)).collect();
            assert_eq!(hit.len(), 1, "{}", pg.id());
            assert!(hit[0].4.contains(pg.keys().0));
        }
    }

    #[test]
    fn popped_pages_round_trip_and_drop_unknown_ids() {
        let s: Saved = serde_json::from_str(r#"{"page":"qr","popped":["json","gone","json","timer"]}"#).unwrap();
        let mut tb = Toolbox::from_saved(s, None);
        assert_eq!(tb.popped, vec![Page::Json, Page::Timer]);
        assert_eq!(tb.to_saved().popped, vec!["json", "timer"]);
        tb.pop_in(Page::Json);
        tb.pop_out(Page::Qr);
        assert_eq!(tb.to_saved().popped, vec!["timer", "qr"]);
        // Older files without the field: nothing popped out.
        let tb = Toolbox::from_saved(serde_json::from_str(r#"{"page":"qr"}"#).unwrap(), None);
        assert!(tb.popped.is_empty());
    }

    #[test]
    fn clip_chars_cuts_on_characters() {
        assert_eq!(clip_chars("csv", 40), "csv");
        assert_eq!(clip_chars("", 3), "");
        assert_eq!(clip_chars("abcd", 4), "abcd");
        assert_eq!(clip_chars("abcde", 4), "abcd…");
        // Multi-byte letters: never a byte offset inside one.
        assert_eq!(clip_chars("mã hoá", 4), "mã h…");
        assert_eq!(clip_chars("🙂🙂🙂", 2), "🙂🙂…");
    }

    #[test]
    fn group_chip_round_trips_and_ignores_unknown() {
        for g in Group::ALL {
            assert_eq!(Group::from_id(g.id()), Some(g));
        }
        let mut tb = Toolbox::from_saved(serde_json::from_str(r#"{"group":"system"}"#).unwrap(), None);
        assert_eq!(tb.group, Some(Group::System));
        assert_eq!(tb.to_saved().group.as_deref(), Some("system"));
        tb.set_group(None);
        assert_eq!(tb.to_saved().group, None);
        assert_eq!(Toolbox::from_saved(serde_json::from_str(r#"{"group":"gone"}"#).unwrap(), None).group, None);
        // Older files without the field: every group.
        assert_eq!(Toolbox::from_saved(serde_json::from_str(r#"{"page":"qr"}"#).unwrap(), None).group, None);
    }

    #[test]
    fn a_running_timer_is_seen_in_the_saved_file() {
        assert!(timer_in(r#"{"timers":[{"label":"a","end_ms":null},{"label":"b","end_ms":1700000000000}]}"#));
        assert!(timer_in(r#"{"timers":[],"pomo":{"phase":"Work","end_ms":1700000000000}}"#));
        // Paused, ended, only a stopwatch, nothing yet, or a broken file.
        assert!(!timer_in(r#"{"timers":[{"left_ms":5000,"end_ms":null,"done":true}],"pomo":{"elapsed_ms":9,"end_ms":null}}"#));
        assert!(!timer_in(r#"{"timers":[],"pomo":null,"sw":{"start_ms":1700000000000}}"#));
        assert!(!timer_in("{}"));
        assert!(!timer_in(r#"{"timers":[{"end_ms":17"#));
    }

    #[test]
    fn the_page_on_screen_is_named_unless_it_has_its_own_window() {
        let mut tb = tb();
        tb.page = Some(Page::Units);
        assert_eq!(tb.page_id(), Some("units"));
        tb.popped.push(Page::Units);
        assert_eq!(tb.page_id(), None);
        tb.page = None;
        assert_eq!(tb.page_id(), None);
        // Pages never opened have nothing to lose.
        assert!(tb.unsaved().is_empty());
    }

    #[test]
    fn popup_keys_are_unique() {
        for (i, a) in Page::ALL.iter().enumerate() {
            for b in &Page::ALL[i + 1..] {
                assert_ne!(popup_key(*a), popup_key(*b));
            }
        }
    }

    #[test]
    fn search_navigation_order_and_wrap() {
        let all = nav_order("");
        assert_eq!(all.len(), Page::ALL.len());
        // The list order: group by group.
        let groups: Vec<usize> = all.iter().map(|pg| Group::ALL.iter().position(|g| *g == pg.group()).unwrap()).collect();
        assert!(groups.windows(2).all(|w| w[0] <= w[1]));
        assert_eq!(nav_order("qr").first(), Some(&Page::Qr));
        assert!(nav_order("khong co gi nhu the nay").is_empty());
        assert_eq!(move_cursor(0, 3, 1), 1);
        assert_eq!(move_cursor(2, 3, 1), 0);
        assert_eq!(move_cursor(0, 3, -1), 2);
        assert_eq!(move_cursor(9, 3, 0), 2);
        assert_eq!(move_cursor(0, 0, 1), 0);
    }
}
