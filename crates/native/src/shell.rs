//! Pieces of the app shell that are not the sidebar: the keyboard shortcut sheet (F1), the
//! notification centre and reading Windows' accent colour.

use crate::i18n::t;
use crate::kit;
use crate::theme::{self, Palette};
use eframe::egui::{self, Color32, RichText, Stroke};

/// (group, [(keys, what)]), one group per tool. Texts are translated when drawn.
const SHORTCUTS: &[(&str, &[(&str, &str)])] = &[
    (
        "Chung",
        &[
            ("Ctrl+K", "Bảng lệnh: công cụ, kết nối, request, thư mục, lệnh"),
            ("Ctrl+1 … Ctrl+0", "Chuyển công cụ (theo thứ tự trên thanh bên)"),
            ("Ctrl+\\", "Bật/tắt xem hai công cụ cạnh nhau"),
            ("Ctrl+Alt+P", "Mở tool trong cửa sổ riêng / đưa về cửa sổ chính"),
            ("F1", "Bảng phím tắt này"),
            ("Ctrl+,", "Mở cài đặt"),
            ("Ctrl+Shift+N", "Trung tâm thông báo"),
            ("Ctrl+Alt+L", "Khoá DevSuite (Windows Hello)"),
        ],
    ),
    ("Bảng lệnh", crate::palette::KEYS),
    (
        "Code",
        &[
            ("Ctrl+P", "Mở nhanh file"),
            ("Ctrl+Shift+P", "Bảng lệnh của Code"),
            ("Ctrl+O / Ctrl+N", "Mở file / File mới"),
            ("Ctrl+S / Ctrl+Alt+S", "Lưu / Lưu tất cả"),
            ("Ctrl+W", "Đóng editor"),
            ("Ctrl+F / Ctrl+H", "Tìm / Thay thế"),
            ("Ctrl+G", "Đi tới dòng"),
            ("Ctrl+B", "Bật/tắt sidebar"),
            ("Ctrl+Shift+E / F / G", "Explorer / Tìm trong thư mục / Source Control"),
            ("Ctrl+Shift+H", "Thay thế trong thư mục"),
            ("Ctrl+`", "Bật/tắt Terminal"),
            ("Ctrl+Shift+V", "Xem trước Markdown"),
            ("Alt+Z", "Bật/tắt Word Wrap"),
            ("Ctrl+= / Ctrl+-", "Cỡ chữ"),
            ("Ctrl+Shift+T", "Mở lại tab vừa đóng"),
            ("Ctrl+Shift+O", "Đi tới symbol"),
            ("Alt+← / Alt+→", "Lùi / Tiến"),
            ("Ctrl+\\", "Tách editor sang phải"),
            ("Ctrl+Alt+Z", "Bật/tắt Zen mode"),
        ],
    ),
    (
        "Code: dòng",
        &[
            ("Alt+↑ / Alt+↓", "Chuyển dòng lên / xuống"),
            ("Shift+Alt+↑ / Shift+Alt+↓", "Nhân bản dòng lên / xuống"),
            ("Ctrl+Shift+K", "Xoá dòng"),
            ("Ctrl+Enter / Ctrl+Shift+Enter", "Chèn dòng bên dưới / bên trên"),
            ("Ctrl+] / Ctrl+[", "Thụt lề / giảm thụt lề dòng"),
            ("Ctrl+J", "Nối dòng"),
            ("Ctrl+/", "Bật/tắt comment dòng"),
            ("Ctrl+D / Ctrl+Shift+L", "Chọn thêm chỗ giống tiếp theo / mọi chỗ giống"),
        ],
    ),
    (
        "Database",
        &[
            ("Ctrl+Enter", "Chạy câu lệnh tại con trỏ (hoặc phần đang chọn)"),
            ("Ctrl+Shift+Enter", "Chạy cả script"),
            ("Ctrl+E", "Explain câu lệnh"),
            ("Ctrl+Shift+F", "Định dạng SQL"),
            ("Ctrl+F", "Bộ lọc (Filter Wizard)"),
            ("Ctrl+R", "Áp dụng bộ lọc"),
            ("Ctrl+S", "Lưu thay đổi trong lưới"),
            ("F5", "Tải lại dữ liệu"),
            ("Ctrl+T", "Tab truy vấn mới"),
            ("Ctrl+W", "Đóng tab"),
            ("Ctrl+Shift+T", "Mở lại tab vừa đóng"),
            ("Ctrl+Tab / Ctrl+Shift+Tab", "Tab sau / tab trước"),
            ("Ctrl+P", "Tìm trong cây"),
            ("Ctrl+B", "Bật/tắt sidebar"),
        ],
    ),
    ("Database: Elasticsearch", &[("Ctrl+Enter", "Gửi request (Console)"), ("Ctrl+B", "Bật/tắt bộ dựng truy vấn (Discover)"), ("F5", "Tải lại")]),
    (
        "API",
        &[
            ("Ctrl+Enter", "Gửi request"),
            ("Ctrl+S", "Lưu vào Relay"),
            ("Ctrl+T", "Request mới"),
            ("Ctrl+W", "Đóng tab"),
            ("Ctrl+L", "Tới ô URL"),
            ("Ctrl+Tab / Ctrl+Shift+Tab", "Tab sau / tab trước"),
            ("Ctrl+D", "Nhân bản tab"),
            ("Ctrl+Shift+T", "Mở lại tab vừa đóng"),
            ("Esc", "Huỷ request đang gửi"),
            ("F3 / Shift+F3", "Tìm trong response: kết quả kế / trước"),
        ],
    ),
    (
        // As git.rs `shortcut_help`.
        "Git",
        &[
            ("Ctrl+Enter", "Commit (trong ô message)"),
            ("Ctrl+Shift+Enter", "Commit & Push (khi đang gõ message)"),
            ("F5", "Làm mới"),
            ("Ctrl+Shift+F", "Fetch"),
            ("Ctrl+Shift+L", "Pull (chỉ fast-forward)"),
            ("Ctrl+Shift+P", "Push (hỏi trước)"),
            ("Ctrl+Shift+S", "Stash"),
            ("Ctrl+B", "Branch mới tại HEAD"),
            ("Ctrl+Shift+T", "Tag mới tại HEAD"),
            ("Ctrl+F", "Tìm commit (author:, path: để lọc theo tác giả, đường dẫn)"),
            ("↑ ↓ / PgUp PgDn / Home End", "Chọn commit trong đồ thị"),
            ("Ctrl+Click", "So sánh commit được nhấp với commit đang chọn"),
            ("Ctrl+Shift+U", "Thay đổi chưa commit"),
            ("Ctrl+Shift+H", "Đến commit HEAD"),
        ],
    ),
    (
        // As terminal.rs `KEYS`.
        "Terminal",
        &[
            ("Ctrl+Shift+T", "Tab mới"),
            ("Ctrl+Shift+W", "Đóng tab"),
            ("Ctrl+Tab / Ctrl+Shift+Tab", "Tab sau / tab trước"),
            ("Ctrl+Alt+1…8 / 9", "Tới tab đó · tab cuối"),
            ("Alt+Shift+D", "Chia màn hình"),
            ("Alt+← → ↑ ↓", "Sang khung kia khi chia"),
            ("Ctrl+Shift+F", "Tìm trong output"),
            ("Ctrl+Shift+P", "Đoạn lệnh đã lưu"),
            ("Ctrl+= / Ctrl+- / Ctrl+0", "Chữ to hơn · nhỏ hơn · mặc định"),
        ],
    ),
    (
        "OneDrive",
        &[
            ("↑ ↓ / PgUp PgDn / Home End", "Chọn (Shift: chọn thêm)"),
            ("Enter", "Mở"),
            ("Backspace / Alt+↑", "Thư mục cha"),
            ("Alt+← / Alt+→", "Lùi / Tiến"),
            ("F2", "Đổi tên"),
            ("Delete", "Xoá"),
            ("F5", "Làm mới"),
            ("Ctrl+A", "Chọn tất cả"),
            ("Ctrl+Shift+C", "Copy đường dẫn"),
            ("Ctrl+F", "Tìm"),
            ("Ctrl+L", "Đi tới đường dẫn"),
            ("Ctrl+Shift+N", "Thư mục mới"),
            ("Esc", "Bỏ chọn"),
        ],
    ),
    ("Linux", &[("Ctrl+1…6", "Chuyển thẻ"), ("F5", "Làm mới"), ("Ctrl+F", "Tìm / lọc"), ("F8", "Tạm dừng / tiếp tục log"), ("Ctrl+S", "Lưu log đang xem")]),
    (
        "Lịch",
        &[
            ("R / F5", "Tải lại"),
            ("D / W / M / A", "Xem ngày / tuần / tháng / lịch trình"),
            ("T", "Hôm nay"),
            ("N / C", "Sự kiện mới"),
            ("L", "Mở / đóng lịch âm"),
        ],
    ),
    (
        "Mermaid",
        &[
            ("Ctrl+Enter", "Vẽ lại"),
            ("Ctrl+S", "Lưu file"),
            ("Ctrl+/", "Bật/tắt comment %%"),
            ("Ctrl+F / Ctrl+H", "Tìm / Thay thế"),
            ("Ctrl+Shift+E", "Xuất PNG…"),
            ("Ctrl+lăn chuột", "Phóng to / thu nhỏ"),
            ("Nhấp đúp", "Vừa khung"),
            ("F11", "Toàn màn hình (Esc để thoát)"),
        ],
    ),
    ("Tiện ích", &[("Ctrl+Shift+F", "Tìm tiện ích"), ("Ctrl+PageUp / Ctrl+PageDown", "Tiện ích trước / sau")]),
    ("Gõ Việt", &[("Ctrl+Shift / Alt+Z", "Chuyển Việt/Anh trong mọi ứng dụng (theo cài đặt)")]),
];

/// The groups of the sheet, those of the tool on screen (its label) right after the general one:
/// its keys are what F1 is most often pressed for.
fn sheet_groups(tool: &str) -> Vec<&'static (&'static str, &'static [(&'static str, &'static str)])> {
    let name = match tool {
        "Calendar" => "Lịch",
        "Vietkey" => "Gõ Việt",
        "Toolbox" => "Tiện ích",
        t => t,
    };
    // "Database: Elasticsearch" belongs to Database.
    let mine = |g: &str| !name.is_empty() && g.split(':').next() == Some(name);
    let mut out: Vec<_> = SHORTCUTS.iter().collect();
    // Stable: the rest keep their order.
    out.sort_by_key(|(g, _)| if *g == "Chung" { 0 } else if mine(g) { 1 } else { 2 });
    out
}

/// Whether group `b` belongs with the group before it: "Code" and "Code: dòng".
fn same_family(a: &str, b: &str) -> bool {
    let head = |g: &str| g.split(':').next().unwrap_or("").to_string();
    !a.is_empty() && head(a) == head(b)
}

/// Whether a shortcut row matches the filter (already folded by `fold_text`): by its keys,
/// its text or its group, in either language, with or without Vietnamese marks.
fn row_matches(q: &str, group: &'static str, keys: &str, what: &'static str) -> bool {
    q.is_empty() || [keys, what, t(what), group, t(group)].iter().any(|s| fold_text(s).contains(q))
}

/// Lower case without Vietnamese marks.
fn fold_text(s: &str) -> String {
    s.chars().map(crate::palette::fold).collect()
}

/// The shortcut sheet: a dimmed modal with every shortcut, filterable.
pub fn shortcuts_ui(ctx: &egui::Context, p: &Palette, open: &mut bool, q: &mut String) {
    if !*open {
        return;
    }
    // Esc clears the filter first, then closes (the modal sees it only then).
    if !q.is_empty() && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) {
        q.clear();
    }
    let m = egui::Modal::new(egui::Id::NULL.with("shortcuts")).frame(egui::Frame::new().fill(p.bg).stroke(Stroke::new(1.0, p.border)).corner_radius(12).inner_margin(20)).show(ctx, |ui| {
        ui.set_width(900.0f32.min(ctx.content_rect().width() - 80.0).max(280.0));
        // A row of a set height: in one that grows, the later (taller) widgets sit lower.
        ui.allocate_ui_with_layout(egui::vec2(ui.available_width(), 30.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
            ui.label(RichText::new(t("Phím tắt")).size(18.0).family(theme::semibold()));
            ui.add_space(12.0);
            let r = ui.add(egui::TextEdit::singleline(q).align(egui::Align2::LEFT_CENTER).id(egui::Id::NULL.with("shortcuts-q")).hint_text(t("Lọc…")).desired_width((ui.available_width() - 40.0).clamp(80.0, 260.0)).min_size(egui::vec2(0.0, 30.0)));
            // Typing filters straight away.
            if !r.has_focus() && !r.lost_focus() {
                r.request_focus();
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if kit::icon_btn(ui, p, "close", t("Đóng (Esc)")).clicked() {
                    *open = false;
                }
            });
        });
        ui.add_space(8.0);
        let ql = fold_text(q.trim());
        // The height is set, not asked for: a modal offers its last size (400 px the first time),
        // so the list stayed at 400 px however tall the window was. It also keeps the sheet still
        // while the filter shortens the list.
        let h = sheet_height(ctx.content_rect().height());
        egui::ScrollArea::vertical().auto_shrink(false).min_scrolled_height(h).max_height(h).show(ui, |ui| {
            // The filter keeps the keyboard focus: the keys it does not use scroll the list.
            let page = h - SHEET_ROW;
            let by = ui.input(|i| {
                let k = |k: egui::Key| i.num_presses(k) as f32;
                (k(egui::Key::ArrowUp) - k(egui::Key::ArrowDown)) * SHEET_ROW * 2.0 + (k(egui::Key::PageUp) - k(egui::Key::PageDown)) * page
            });
            if by != 0.0 {
                ui.scroll_with_delta(egui::vec2(0.0, by));
            }
            if !SHORTCUTS.iter().any(|(g, list)| list.iter().any(|(k, w)| row_matches(&ql, g, k, w))) {
                kit::empty_state(ui, p, "keyboard", RichText::new(crate::i18n::tf(format!("Không có kết quả cho “{}”", q.trim()))).size(14.0).color(p.fg), t("Thử từ khác hoặc ngắn hơn. Gõ không dấu cũng được."), |_| {});
                return;
            }
            // One column in a narrow window: two would leave the texts a few letters each.
            let n = if ui.available_width() >= 600.0 { 2 } else { 1 };
            // The gap between the columns: at the usual 6 px the keys of one touched the texts of
            // the next.
            // Room on the right for the scroll bar, which floats over the content.
            ui.set_max_width(ui.available_width() - 12.0);
            ui.spacing_mut().item_spacing = egui::vec2(36.0, 0.0);
            ui.columns(n, |cols| {
                let mut used = [0.0f32; 2];
                // The last group drawn and its column.
                let mut before = ("", 0);
                // The tool on screen, as the shell tags notes with it.
                let tool = ctx.data(|d| d.get_temp::<String>(egui::Id::NULL.with("kit-note-src"))).unwrap_or_default();
                for (g, list) in sheet_groups(&tool) {
                    let rows: Vec<&(&str, &str)> = list.iter().filter(|(k, w)| row_matches(&ql, g, k, w)).collect();
                    if rows.is_empty() {
                        continue;
                    }
                    // Fill the shorter column, but keep "Database: Elasticsearch" under "Database".
                    let c = if same_family(before.0, g) {
                        before.1
                    } else if n == 2 && used[1] < used[0] {
                        1
                    } else {
                        0
                    };
                    before = (*g, c);
                    used[c] += SHEET_HEAD + rows.len() as f32 * SHEET_ROW;
                    let ui = &mut cols[c];
                    let (head, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), SHEET_HEAD), egui::Sense::hover());
                    ui.painter().text(egui::pos2(head.left(), head.bottom() - 13.0), egui::Align2::LEFT_CENTER, t(g).to_uppercase(), egui::FontId::new(11.0, theme::semibold()), p.accent);
                    for (k, w) in rows {
                        shortcut_row(ui, p, k, w);
                    }
                }
            });
        });
    });
    if m.should_close() {
        *open = false;
    }
}

/// The height of a row of the shortcut sheet, and of a group's title with the space over it.
const SHEET_ROW: f32 = 28.0;
const SHEET_HEAD: f32 = 34.0;

/// The height of the sheet's list in a window `window` px tall: what is left under the sheet's
/// own title and margins (about 90 px) and some of the dimmed window around it.
fn sheet_height(window: f32) -> f32 {
    (window - 170.0).clamp(160.0, 760.0)
}

/// One shortcut: the text on the left (cut with … and shown whole on hover when it does not fit),
/// its keys on the right, all centred on the same line.
fn shortcut_row(ui: &mut egui::Ui, p: &Palette, keys: &'static str, what: &'static str) {
    let (row, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), SHEET_ROW), egui::Sense::hover());
    if !ui.is_rect_visible(row) {
        return;
    }
    let mut right = row.right();
    for part in keys.split(" / ").collect::<Vec<_>>().into_iter().rev() {
        let g = ui.painter().layout_no_wrap(t(part).to_string(), egui::FontId::monospace(11.5), p.fg2);
        let cap = egui::Rect::from_min_max(egui::pos2(right - g.size().x - 14.0, row.center().y - 11.0), egui::pos2(right, row.center().y + 11.0));
        ui.painter().rect(cap, 5.0, p.bg2, Stroke::new(1.0, p.border), egui::StrokeKind::Inside);
        ui.painter().galley(cap.center() - g.size() / 2.0, g, p.fg2);
        right = cap.left() - 6.0;
    }
    let shown = kit::elide(ui, t(what), right - 10.0 - row.left(), 13.0);
    let cut = shown != t(what);
    ui.painter().text(row.left_center(), egui::Align2::LEFT_CENTER, shown, egui::FontId::proportional(13.0), p.fg);
    if cut {
        resp.on_hover_text(t(what));
    }
}

/// When a note was logged, as shown: "just now", minutes ago, the time today, else the date too
/// (a session can run past midnight).
fn ago_at(at: i64, now: i64) -> String {
    use chrono::TimeZone;
    let d = (now - at).max(0);
    match d {
        0..=59 => t("vừa xong").to_string(),
        60..=3599 => crate::i18n::tf(format!("{} phút trước", d / 60)),
        _ => {
            let (Some(a), Some(n)) = (chrono::Local.timestamp_opt(at, 0).single(), chrono::Local.timestamp_opt(now, 0).single()) else {
                return String::new();
            };
            if a.date_naive() == n.date_naive() { a.format("%H:%M").to_string() } else { a.format("%d/%m %H:%M").to_string() }
        }
    }
}

/// The notification centre's filter: kind (0 all, 1 errors, 2 done, 3 info), text, and when
/// "clear all" was armed (it asks for a second click).
#[derive(Clone, Default)]
struct NotesView {
    kind: u8,
    q: String,
    armed: Option<f64>,
    /// What was just copied (a note's `note_key`, 0 for "copy all") and when: its button shows a
    /// tick. Not a toast, which would add itself to the very list being copied.
    copied: Option<(u64, f64)>,
    /// Long notes shown whole (`note_key`).
    expanded: Vec<u64>,
}

/// How long a copy button shows its tick.
const COPIED_SECS: f64 = 1.5;
/// A note longer than this many lines is cut, with a button to show the rest.
const NOTE_ROWS: usize = 6;
/// The most text of a note drawn, cut and whole: a server can answer with megabytes of error page.
const NOTE_CHARS: usize = 2_000;
const NOTE_CHARS_MAX: usize = 20_000;

/// Tells a note's card apart (never 0). Without its time, which moves while the same message keeps
/// coming.
fn note_key(n: &kit::Note) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    (n.tool.as_str(), n.text.as_str()).hash(&mut h);
    h.finish().max(1)
}

/// The first `max` characters of `s`, and whether there were more.
fn head_chars(s: &str, max: usize) -> (&str, bool) {
    match s.char_indices().nth(max) {
        Some((i, _)) => (&s[..i], true),
        None => (s, false),
    }
}

/// Whether a note passes the filter (`q` folded by `fold_text`).
fn note_matches(n: &kit::Note, kind: u8, q: &str) -> bool {
    let k = match n.kind {
        kit::Kind::Error => 1,
        kit::Kind::Ok => 2,
        kit::Kind::Info => 3,
    };
    (kind == 0 || kind == k) && (q.is_empty() || fold_text(&n.text).contains(q) || fold_text(&n.tool).contains(q))
}

/// How many notes there are of each filter kind: [all, errors, done, info].
fn kind_counts(list: &[kit::Note]) -> [usize; 4] {
    let mut c = [list.len(), 0, 0, 0];
    for n in list {
        c[match n.kind {
            kit::Kind::Error => 1,
            kit::Kind::Ok => 2,
            kit::Kind::Info => 3,
        }] += 1;
    }
    c
}

/// A filter segment's label with its count ("Lỗi 3"), or the bare label when there are none.
fn seg_label(label: &str, n: usize) -> String {
    if n == 0 { label.to_string() } else { format!("{label} {n}") }
}

/// The notes as plain text, one per line, oldest first (for the clipboard).
fn notes_text(list: &[&kit::Note]) -> String {
    list.iter()
        .map(|n| {
            let at = chrono::DateTime::from_timestamp(n.at, 0).map(|x| x.with_timezone(&chrono::Local).format("%H:%M:%S").to_string()).unwrap_or_default();
            format!("[{at}] {}: {}", if n.tool.is_empty() { "DevSuite" } else { &n.tool }, n.text)
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// The same message again (kind, text and tool) right after itself: shown once, counted.
fn same_note(a: &kit::Note, b: &kit::Note) -> bool {
    a.kind == b.kind && a.text == b.text && a.tool == b.tool
}

/// Runs of the same message in a row (oldest first), each as its newest note and how many times
/// it came: a retry failing every half minute is one card "×12", not a list full of it.
fn collapse_runs<'a>(list: &[&'a kit::Note]) -> Vec<(&'a kit::Note, usize)> {
    let mut out: Vec<(&kit::Note, usize)> = vec![];
    for &n in list {
        match out.last_mut() {
            Some((last, c)) if same_note(last, n) => {
                *last = n;
                *c += 1;
            }
            _ => out.push((n, 1)),
        }
    }
    out
}

/// Test switch: with DEVSUITE_NATIVE_NOTES set, a screenshot run fills the panel with long,
/// repeated and unbroken messages.
fn sample_notes(ctx: &egui::Context) {
    static DONE: std::sync::Once = std::sync::Once::new();
    if std::env::var_os("DEVSUITE_NATIVE_SHOT").is_none() || std::env::var_os("DEVSUITE_NATIVE_NOTES").is_none() {
        return;
    }
    DONE.call_once(|| {
        kit::log(ctx, kit::Kind::Info, "Opened D:/work/shop-api");
        kit::log(ctx, kit::Kind::Error, format!("ERROR: relation \"orders\" does not exist\n{}", "LINE 1: select * from orders where created_at > now()\n".repeat(9)));
        kit::log(ctx, kit::Kind::Ok, format!("Saved C:/Users/dev/{}/report.csv", "very-long-folder-name-".repeat(6)));
        kit::log(ctx, kit::Kind::Error, "x".repeat(300));
    });
}

/// The notification centre: a panel next to the sidebar listing every message of this session,
/// filterable by kind and text. Returns the tool to go to, when a note's was clicked.
pub fn notes_ui(ctx: &egui::Context, p: &Palette, open: &mut bool, left: f32) -> Option<crate::Tool> {
    let mut go = None;
    let vid = egui::Id::NULL.with("notes-view");
    // Before anything is drawn: Esc then closes the note's menu, not the panel under it.
    let popup_open = egui::Popup::is_any_open(ctx);
    if !*open {
        ctx.data_mut(|d| d.remove::<NotesView>(vid));
        return None;
    }
    let mut view = ctx.data(|d| d.get_temp::<NotesView>(vid)).unwrap_or_default();
    let now_t = ctx.input(|i| i.time);
    if view.armed.is_some_and(|a| now_t - a > 4.0) {
        view.armed = None;
    }
    let copied = view.copied.filter(|(_, at)| now_t - at < COPIED_SECS);
    view.copied = copied;
    if let Some((_, at)) = copied {
        ctx.request_repaint_after(std::time::Duration::from_secs_f64((COPIED_SECS - (now_t - at)).max(0.05)));
    }
    let is_copied = |key: u64| copied.is_some_and(|(k, _)| k == key);
    sample_notes(ctx);
    kit::notes_read(ctx);
    let (list, _) = kit::notes(ctx);
    let ql = fold_text(view.q.trim());
    let shown: Vec<&kit::Note> = list.iter().filter(|n| note_matches(n, view.kind, &ql)).collect();
    let filtered = view.kind != 0 || !ql.is_empty();
    let now = chrono::Local::now().timestamp();
    // "3 minutes ago" moves on while the panel stays open with nothing else going on.
    if shown.iter().any(|n| now - n.at < 3600) {
        ctx.request_repaint_after(std::time::Duration::from_secs(30));
    }
    let screen = ctx.content_rect();
    // Fits a short or narrow window: never above the top edge nor past the right one.
    let h = (screen.height() - 40.0).clamp(200.0, 560.0).min(screen.height() - 20.0).max(120.0);
    let w = (screen.right() - left - 24.0).clamp(240.0, 380.0);
    let top = (screen.bottom() - h - 12.0).max(screen.top() + 8.0);
    let counts = kind_counts(&list);
    let area = egui::Area::new(egui::Id::NULL.with("notes-panel")).order(egui::Order::Foreground).fixed_pos(egui::pos2(left + 8.0, top)).show(ctx, |ui| {
        egui::Frame::new()
            .fill(p.bg)
            .stroke(Stroke::new(1.0, p.border))
            .corner_radius(10)
            .shadow(egui::epaint::Shadow { offset: [0, 10], blur: 32, spread: 0, color: Color32::from_black_alpha(if p.dark { 120 } else { 40 }) })
            .inner_margin(12)
            .show(ui, |ui| {
                ui.set_width(w - 24.0);
                ui.set_height(h - 24.0);
                // A row of a set height: in one that grows to its 30 px button, the close button
                // (placed first) sat higher than the rest.
                ui.allocate_ui_with_layout(egui::vec2(ui.available_width(), 30.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    ui.label(RichText::new(t("Thông báo")).size(15.0).family(theme::semibold()));
                    let count = if filtered { format!("{} / {}", shown.len(), list.len()) } else { list.len().to_string() };
                    ui.label(RichText::new(count).color(p.fg3));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if kit::icon_btn(ui, p, "close", t("Đóng (Esc)")).clicked() {
                            *open = false;
                        }
                        if !list.is_empty() {
                            // Clearing asks for a second click (within four seconds).
                            if view.armed.is_some() {
                                if kit::danger_btn(ui, p, "trash", t("Xoá hết?")).on_hover_text(t("Bấm lần nữa để xoá hết")).clicked() {
                                    kit::notes_clear(ctx);
                                    view.armed = None;
                                }
                                ui.ctx().request_repaint_after(std::time::Duration::from_millis(500));
                            } else {
                                let mut r = kit::btn(ui, p, "trash", t("Xoá hết"));
                                if filtered {
                                    r = r.on_hover_text(crate::i18n::tf(format!("Xoá cả {} thông báo, kể cả những thông báo đang bị lọc bớt", list.len())));
                                }
                                if r.clicked() {
                                    view.armed = Some(now_t);
                                }
                            }
                        }
                        if !shown.is_empty() {
                            let (icon, tip) = if is_copied(0) { ("check", t("Đã copy")) } else { ("copy", t("Copy tất cả")) };
                            if kit::icon_btn(ui, p, icon, tip).clicked() {
                                ui.ctx().copy_text(notes_text(&shown));
                                view.copied = Some((0, now_t));
                            }
                        }
                    });
                });
                if !list.is_empty() {
                    ui.add_space(6.0);
                    // Each kind shows how many notes it has, so errors stand out before filtering.
                    // (Not "all": the header has the total. Not in a narrow panel: no room.)
                    let labels: Vec<String> = ["Tất cả", "Lỗi", "Thành công", "Thông tin"].into_iter().zip(counts).enumerate().map(|(i, (l, n))| if i == 0 || w < 340.0 { t(l).to_string() } else { seg_label(t(l), n) }).collect();
                    let filter = |ui: &mut egui::Ui, q: &mut String| {
                        ui.add(egui::TextEdit::singleline(q).align(egui::Align2::LEFT_CENTER).id(egui::Id::NULL.with("notes-q")).hint_text(t("Lọc…")).desired_width(f32::INFINITY).min_size(egui::vec2(0.0, 30.0)));
                    };
                    let placed = ui
                        .horizontal(|ui| {
                            kit::seg(ui, p, &mut view.kind, &[(0, labels[0].as_str()), (1, labels[1].as_str()), (2, labels[2].as_str()), (3, labels[3].as_str())]);
                            // The filter goes on its own line when the segments leave it too little room.
                            let fits = ui.available_width() >= 120.0;
                            if fits {
                                filter(ui, &mut view.q);
                            }
                            fits
                        })
                        .inner;
                    if !placed {
                        ui.add_space(4.0);
                        filter(ui, &mut view.q);
                    }
                }
                ui.separator();
                if list.is_empty() {
                    kit::empty_state(ui, p, "info", t("Chưa có thông báo"), t("Kết quả lưu, gửi, lỗi… của các công cụ sẽ nằm ở đây."), |_| {});
                    return;
                }
                if shown.is_empty() {
                    kit::empty_state(ui, p, "filter", t("Không có thông báo khớp"), t("Thử từ khác hoặc ngắn hơn. Gõ không dấu cũng được."), |_| {});
                    return;
                }
                egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
                    for (n, times) in collapse_runs(&shown).into_iter().rev() {
                        let base = match n.kind {
                            kit::Kind::Info => p.accent,
                            kit::Kind::Ok => kit::GREEN,
                            kit::Kind::Error => kit::RED,
                        };
                        // The side bar reads at 3:1 on the card in every theme.
                        let color = theme::readable(base, p.bg2, p.fg, 3.0);
                        let key = note_key(n);
                        // Room on the left for the kind's icon (a colour alone does not tell the
                        // kinds apart for everyone), on the right for the copy button.
                        let fr = egui::Frame::new().fill(p.bg2).corner_radius(8).inner_margin(egui::Margin { left: 34, right: 38, top: 8, bottom: 7 }).show(ui, |ui| {
                            let w = ui.available_width();
                            ui.set_width(w);
                            let whole = view.expanded.contains(&key);
                            let (text, more) = head_chars(&n.text, if whole { NOTE_CHARS_MAX } else { NOTE_CHARS });
                            let mut job = egui::text::LayoutJob::simple(text.to_string(), egui::FontId::proportional(13.0), p.fg, w);
                            if !whole {
                                job.wrap.max_rows = NOTE_ROWS;
                            }
                            let galley = ui.fonts_mut(|f| f.layout_job(job));
                            let long = whole || more || galley.elided;
                            ui.add(egui::Label::new(galley).show_tooltip_when_elided(false));
                            ui.scope(|ui| {
                                // As high as its text: a row is a button high otherwise.
                                ui.spacing_mut().interact_size.y = 0.0;
                                ui.horizontal(|ui| {
                                    ui.spacing_mut().item_spacing.x = 4.0;
                                    if let Some(tool) = note_tool(n) {
                                        let name = RichText::new(tool.display()).size(11.0).color(theme::readable(p.accent, p.bg2, p.fg, 4.5));
                                        let r = ui.add(egui::Label::new(name).selectable(false).sense(egui::Sense::click())).on_hover_cursor(egui::CursorIcon::PointingHand);
                                        if r.on_hover_text(crate::i18n::tf(format!("Đi tới {}", tool.display()))).clicked() {
                                            go = Some(tool);
                                        }
                                    } else {
                                        ui.label(RichText::new("DevSuite").size(11.0).color(p.fg3));
                                    }
                                    let when = format!("· {}", ago_at(n.at, now));
                                    if times > 1 {
                                        ui.label(RichText::new(format!("{when} · ×{times}")).size(11.0).color(p.fg3)).on_hover_text(crate::i18n::tf(format!("Lặp lại {times} lần liên tiếp")));
                                    } else {
                                        ui.label(RichText::new(when).size(11.0).color(p.fg3));
                                    }
                                });
                            });
                            if long {
                                let more = RichText::new(if whole { t("Thu gọn") } else { t("Hiện toàn bộ") }).size(12.0).color(theme::readable(p.accent, p.bg2, p.fg, 4.5));
                                if ui.add(egui::Label::new(more).selectable(false).sense(egui::Sense::click())).on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                                    if whole {
                                        view.expanded.retain(|k| *k != key);
                                    } else {
                                        view.expanded.push(key);
                                    }
                                }
                            }
                        });
                        let r = fr.response.rect;
                        ui.painter().rect_filled(egui::Rect::from_min_size(r.min, egui::vec2(3.0, r.height())), egui::CornerRadius { nw: 8, sw: 8, ne: 0, se: 0 }, color);
                        // Level with the first line of the text.
                        crate::icons::paint(ui, egui::Rect::from_center_size(r.min + egui::vec2(19.0, 17.0), egui::Vec2::splat(16.0)), kit::kind_icon(n.kind), 16.0, color);
                        if ui.rect_contains_pointer(r) || is_copied(key) {
                            // Clear of the scroll bar, which is 8 px wide under the pointer.
                            let br = egui::Rect::from_min_size(egui::pos2(r.right() - 36.0, r.top() + 5.0), egui::vec2(24.0, 24.0));
                            // A child Ui, not `ui.put`: that moves the list's cursor back up to the
                            // button, so the notes below a hovered one slid up over it.
                            let mut child = ui.new_child(egui::UiBuilder::new().max_rect(br).layout(egui::Layout::left_to_right(egui::Align::Center)));
                            let (icon, tip) = if is_copied(key) { ("check", t("Đã copy")) } else { ("copy", t("Copy nội dung")) };
                            if kit::icon_btn(&mut child, p, icon, tip).clicked() {
                                ui.ctx().copy_text(n.text.clone());
                                view.copied = Some((key, now_t));
                            }
                        }
                        // The frame only senses hover, so a plain `context_menu` never opened.
                        fr.response.container_context_menu(|ui| {
                            if ui.button(t("Copy nội dung")).clicked() {
                                ui.ctx().copy_text(n.text.clone());
                                ui.close();
                            }
                            if let Some(tool) = note_tool(n) {
                                if ui.button(crate::i18n::tf(format!("Đi tới {}", tool.display()))).clicked() {
                                    go = Some(tool);
                                    ui.close();
                                }
                            }
                        });
                        ui.add_space(4.0);
                    }
                });
            });
    });
    if go.is_some() {
        *open = false;
    }
    // Not while a dialog (the shortcut sheet) is over it.
    let free = ctx.memory(|m| m.top_modal_layer().is_none());
    // Click outside closes; not a click in a popup above it (a note's right-click menu), which
    // would close the panel before the menu's button could take the click.
    // (Menus share the panel's Foreground order, so any other layer there counts.)
    let panel = area.response.layer_id;
    let over_popup = |pos: egui::Pos2| ctx.layer_id_at(pos).is_some_and(|l| l.order >= egui::Order::Foreground && l != panel);
    if free && ctx.input(|i| i.pointer.any_pressed()) && !area.response.contains_pointer() && ctx.input(|i| i.pointer.interact_pos()).is_some_and(|p| p.x > left && !over_popup(p)) {
        *open = false;
    }
    // Esc clears the filter text first, then closes.
    if free && !popup_open && ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
        if view.q.is_empty() {
            *open = false;
        } else {
            view.q.clear();
        }
    }
    if *open {
        ctx.data_mut(|d| d.insert_temp(vid, view));
    } else {
        ctx.data_mut(|d| d.remove::<NotesView>(vid));
    }
    go
}

/// The tool a note came from (it holds the tool's label); None: DevSuite itself.
fn note_tool(n: &kit::Note) -> Option<crate::Tool> {
    crate::Tool::ALL.into_iter().find(|x| x.label() == n.tool)
}

#[cfg(windows)]
mod win_reg {
    // Declared here: the windows crate gates the registry behind Win32_System_Registry, which
    // this crate does not enable.
    #[link(name = "advapi32")]
    unsafe extern "system" {
        pub fn RegGetValueW(key: isize, sub_key: *const u16, value: *const u16, flags: u32, kind: *mut u32, data: *mut core::ffi::c_void, len: *mut u32) -> i32;
    }
    pub const HKEY_CURRENT_USER: isize = 0x8000_0001u32 as i32 as isize;
    pub const RRF_RT_REG_DWORD: u32 = 0x10;
}

/// Windows' accent colour (Settings → Personalisation → Colours), if it can be read.
///
/// Read straight from the registry: it is asked on the UI thread (start, the settings toggle),
/// where starting `reg.exe` cost a visible hitch. `reg query` stays as the fallback.
pub fn windows_accent() -> Option<[u8; 3]> {
    #[cfg(windows)]
    {
        let wide = |s: &str| s.encode_utf16().chain(Some(0)).collect::<Vec<u16>>();
        let (key, value) = (wide(r"Software\Microsoft\Windows\DWM"), wide("AccentColor"));
        let (mut v, mut len) = (0u32, 4u32);
        let rc = unsafe { win_reg::RegGetValueW(win_reg::HKEY_CURRENT_USER, key.as_ptr(), value.as_ptr(), win_reg::RRF_RT_REG_DWORD, std::ptr::null_mut(), &mut v as *mut u32 as *mut _, &mut len) };
        if rc == 0 {
            return Some(accent_rgb(v));
        }
        // ERROR_FILE_NOT_FOUND: no accent set, nothing more to try.
        if rc == 2 {
            return None;
        }
        use std::os::windows::process::CommandExt;
        let out = std::process::Command::new("reg").args(["query", r"HKCU\Software\Microsoft\Windows\DWM", "/v", "AccentColor"]).creation_flags(0x0800_0000).output().ok()?;
        parse_accent(&String::from_utf8_lossy(&out.stdout))
    }
    #[cfg(not(windows))]
    {
        None
    }
}

/// The colour in `reg query … /v AccentColor` output: the REG_DWORD on the AccentColor line,
/// stored as ABGR.
fn parse_accent(text: &str) -> Option<[u8; 3]> {
    let line = text.lines().find(|l| l.split_whitespace().next().is_some_and(|w| w.eq_ignore_ascii_case("AccentColor")))?;
    let mut words = line.split_whitespace();
    if !words.any(|w| w.eq_ignore_ascii_case("REG_DWORD")) {
        return None;
    }
    let hex = words.next()?;
    let v = u32::from_str_radix(hex.strip_prefix("0x").or_else(|| hex.strip_prefix("0X"))?, 16).ok()?;
    Some(accent_rgb(v))
}

/// RGB from the AccentColor DWORD (stored as ABGR).
fn accent_rgb(v: u32) -> [u8; 3] {
    [(v & 0xff) as u8, ((v >> 8) & 0xff) as u8, ((v >> 16) & 0xff) as u8]
}

// ---------- One DevSuite at a time ----------

/// The mutex every running DevSuite holds (per Windows session).
#[cfg(windows)]
const INSTANCE_MUTEX: &str = "Local\\DevSuiteNative-SingleInstance";

/// The mutex handle while this process holds it.
#[cfg(windows)]
static INSTANCE: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

#[cfg(windows)]
mod win_instance {
    // CreateMutexW is declared here: the windows crate gates it behind Win32_Security, which
    // this crate does not enable.
    #[link(name = "kernel32")]
    unsafe extern "system" {
        pub fn CreateMutexW(attrs: *const core::ffi::c_void, initial_owner: i32, name: *const u16) -> *mut core::ffi::c_void;
        pub fn GetLastError() -> u32;
        pub fn CloseHandle(h: *mut core::ffi::c_void) -> i32;
    }
    pub const ERROR_ALREADY_EXISTS: u32 = 183;
}

/// True when this is the only DevSuite: it now holds the mutex. Otherwise the window of the one
/// already running is brought to the front, and the caller should end.
pub fn single_instance() -> bool {
    #[cfg(windows)]
    {
        let name: Vec<u16> = INSTANCE_MUTEX.encode_utf16().chain(Some(0)).collect();
        let (h, err) = unsafe { (win_instance::CreateMutexW(std::ptr::null(), 0, name.as_ptr()), win_instance::GetLastError()) };
        if h.is_null() {
            // No mutex (no rights?): run rather than refuse to start.
            return true;
        }
        if err == win_instance::ERROR_ALREADY_EXISTS {
            unsafe { win_instance::CloseHandle(h) };
            focus_other();
            return false;
        }
        INSTANCE.store(h as usize, std::sync::atomic::Ordering::SeqCst);
    }
    true
}

/// Lets a new DevSuite start while this one is closing (restart after a restore).
pub fn release_single_instance() {
    #[cfg(windows)]
    {
        let h = INSTANCE.swap(0, std::sync::atomic::Ordering::SeqCst);
        if h != 0 {
            unsafe { win_instance::CloseHandle(h as *mut core::ffi::c_void) };
        }
    }
}

/// A window of another running DevSuite: titled "DevSuite", from another process with the same
/// exe name as this one.
fn is_other_devsuite(title: &str, exe: &str, pid: u32, my_exe: &str, my_pid: u32) -> bool {
    let name = |p: &str| p.rsplit(['\\', '/']).next().unwrap_or(p).to_ascii_lowercase();
    title == "DevSuite" && pid != my_pid && !exe.is_empty() && name(exe) == name(my_exe)
}

/// Restores and brings forward the main window of the DevSuite already running.
#[cfg(windows)]
fn focus_other() {
    use windows::core::PWSTR;
    use windows::Win32::Foundation::{CloseHandle, HWND, LPARAM};
    use windows::Win32::System::Threading::{GetCurrentProcessId, OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION};
    use windows::Win32::UI::WindowsAndMessaging::{EnumWindows, GetWindowTextW, GetWindowThreadProcessId, IsIconic, SetForegroundWindow, ShowWindow, SW_RESTORE, SW_SHOW};

    struct Search {
        my_exe: String,
        my_pid: u32,
        found: Option<HWND>,
    }
    unsafe extern "system" fn each(hwnd: HWND, lp: LPARAM) -> windows_core::BOOL {
        let s = unsafe { &mut *(lp.0 as *mut Search) };
        let mut buf = [0u16; 64];
        let n = unsafe { GetWindowTextW(hwnd, &mut buf) }.max(0) as usize;
        let title = String::from_utf16_lossy(&buf[..n]);
        if title != "DevSuite" {
            return true.into();
        }
        let mut pid = 0u32;
        unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
        let exe = unsafe {
            match OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) {
                Ok(h) => {
                    let mut path = [0u16; 520];
                    let mut len = path.len() as u32;
                    let ok = QueryFullProcessImageNameW(h, PROCESS_NAME_WIN32, PWSTR(path.as_mut_ptr()), &mut len).is_ok();
                    let _ = CloseHandle(h);
                    if ok { String::from_utf16_lossy(&path[..len as usize]) } else { String::new() }
                }
                Err(_) => String::new(),
            }
        };
        if is_other_devsuite(&title, &exe, pid, &s.my_exe, s.my_pid) {
            s.found = Some(hwnd);
            return false.into();
        }
        true.into()
    }
    let my_exe = std::env::current_exe().map(|p| p.display().to_string()).unwrap_or_default();
    let mut s = Search { my_exe, my_pid: unsafe { GetCurrentProcessId() }, found: None };
    unsafe {
        let _ = EnumWindows(Some(each), LPARAM(&mut s as *mut Search as isize));
        if let Some(h) = s.found {
            let _ = ShowWindow(h, if IsIconic(h).as_bool() { SW_RESTORE } else { SW_SHOW });
            let _ = SetForegroundWindow(h);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_only_another_devsuite_window() {
        let me = r"C:\Apps\DevSuite\devsuite-native.exe";
        assert!(is_other_devsuite("DevSuite", r"D:\build\DEVSUITE-NATIVE.EXE", 10, me, 20));
        // Our own window, another title, another program, an unknown exe.
        assert!(!is_other_devsuite("DevSuite", me, 20, me, 20));
        assert!(!is_other_devsuite("DevSuite - folder", me, 10, me, 20));
        assert!(!is_other_devsuite("DevSuite", r"C:\Windows\explorer.exe", 10, me, 20));
        assert!(!is_other_devsuite("DevSuite", "", 10, me, 20));
    }

    #[test]
    fn shortcut_filter_ignores_marks_and_case() {
        assert!(row_matches("", "Code", "Ctrl+J", "Nối dòng"));
        assert!(row_matches(&fold_text("noi dong"), "Code: dòng", "Ctrl+J", "Nối dòng"));
        assert!(row_matches(&fold_text("CTRL+J"), "Code: dòng", "Ctrl+J", "Nối dòng"));
        assert!(row_matches(&fold_text("lich"), "Lịch", "R / F5", "Tải lại"));
        assert!(!row_matches(&fold_text("zzz"), "Lịch", "R / F5", "Tải lại"));
    }

    #[test]
    fn reads_the_accent_from_reg_output() {
        let out = "\r\nHKEY_CURRENT_USER\\Software\\Microsoft\\Windows\\DWM\r\n    AccentColor    REG_DWORD    0xffd77800\r\n\r\n";
        assert_eq!(parse_accent(out), Some([0x00, 0x78, 0xd7]));
        // A key path holding "0x" or another value does not count.
        assert_eq!(parse_accent("HKEY_CURRENT_USER\\0x12\r\n    ColorizationColor    REG_DWORD    0xc40078d7"), None);
        assert_eq!(parse_accent("    AccentColor    REG_SZ    0xzz"), None);
        assert_eq!(parse_accent("    AccentColor    REG_DWORD    zz"), None);
        assert_eq!(parse_accent(""), None);
    }

    #[test]
    fn note_times_show_the_date_once_it_is_another_day() {
        use chrono::TimeZone;
        let now = chrono::Local.with_ymd_and_hms(2026, 12, 13, 15, 0, 0).single().unwrap().timestamp();
        assert_eq!(ago_at(now - 5, now), t("vừa xong"));
        assert_eq!(ago_at(now + 30, now), t("vừa xong"));
        assert_eq!(ago_at(now - 125, now), crate::i18n::tf(format!("{} phút trước", 2)));
        assert_eq!(ago_at(now - 2 * 3600, now), "13:00");
        assert_eq!(ago_at(now - 26 * 3600, now), "12/12 13:00");
    }

    #[test]
    fn accent_dword_is_abgr() {
        assert_eq!(accent_rgb(0xffd7_7800), [0x00, 0x78, 0xd7]);
        assert_eq!(accent_rgb(0x0012_3456), [0x56, 0x34, 0x12]);
    }

    #[test]
    fn kinds_are_counted_for_the_filter_labels() {
        let note = |kind| kit::Note { kind, text: String::new(), at: 0, tool: String::new() };
        let list = [note(kit::Kind::Error), note(kit::Kind::Error), note(kit::Kind::Info)];
        assert_eq!(kind_counts(&list), [3, 2, 0, 1]);
        assert_eq!(kind_counts(&[]), [0; 4]);
        assert_eq!(seg_label("Lỗi", 2), "Lỗi 2");
        assert_eq!(seg_label("Thành công", 0), "Thành công");
    }

    #[test]
    fn notes_filter_by_kind_and_text() {
        let note = |kind, text: &str, tool: &str| kit::Note { kind, text: text.into(), at: 0, tool: tool.into() };
        let err = note(kit::Kind::Error, "Không kết nối được máy chủ", "Database");
        let ok = note(kit::Kind::Ok, "Đã lưu", "");
        assert!(note_matches(&err, 0, ""));
        assert!(note_matches(&err, 1, &fold_text("ket noi")));
        assert!(note_matches(&err, 1, "database"));
        assert!(!note_matches(&err, 2, ""));
        assert!(!note_matches(&ok, 1, ""));
        assert!(note_matches(&ok, 2, "da luu"));
        assert!(!note_matches(&ok, 0, "zzz"));
        let text = notes_text(&[&err, &ok]);
        assert_eq!(text.lines().count(), 2);
        assert!(text.lines().next().unwrap().ends_with("Database: Không kết nối được máy chủ"));
        assert!(text.lines().nth(1).unwrap().ends_with("DevSuite: Đã lưu"));
    }

    #[test]
    fn repeated_notes_in_a_row_are_one_card() {
        let note = |kind, text: &str, at| kit::Note { kind, text: text.into(), at, tool: "Git".into() };
        let list = [note(kit::Kind::Error, "Hết thời gian", 1), note(kit::Kind::Error, "Hết thời gian", 40), note(kit::Kind::Ok, "Đã lưu", 50), note(kit::Kind::Error, "Hết thời gian", 90), note(kit::Kind::Error, "Hết thời gian", 120)];
        let refs: Vec<&kit::Note> = list.iter().collect();
        let runs = collapse_runs(&refs);
        // Only runs next to each other merge, each keeping its newest time.
        assert_eq!(runs.iter().map(|(n, c)| (n.at, *c)).collect::<Vec<_>>(), vec![(40, 2), (50, 1), (120, 2)]);
        // Another kind or tool is another message.
        let mut other = note(kit::Kind::Error, "Hết thời gian", 130);
        other.tool = "API".into();
        assert_eq!(collapse_runs(&[&list[0], &other]).len(), 2);
        assert!(collapse_runs(&[]).is_empty());
    }

    #[test]
    fn long_notes_are_cut_between_characters() {
        assert_eq!(head_chars("đường", 5), ("đường", false));
        assert_eq!(head_chars("đường", 2), ("đư", true));
        assert_eq!(head_chars("", 3), ("", false));
    }

    #[test]
    fn a_note_keeps_its_key_when_it_comes_again() {
        let n = |text: &str, at: i64| kit::Note { kind: kit::Kind::Info, text: text.into(), at, tool: "API".into() };
        assert_eq!(note_key(&n("a", 1)), note_key(&n("a", 99)));
        assert_ne!(note_key(&n("a", 1)), note_key(&n("b", 1)));
    }

    #[test]
    fn the_sheet_fits_the_window() {
        assert_eq!(sheet_height(600.0), 430.0);
        assert_eq!(sheet_height(2000.0), 760.0);
        assert_eq!(sheet_height(100.0), 160.0);
    }

    #[test]
    fn the_palette_keys_are_in_the_sheet() {
        assert!(SHORTCUTS.iter().any(|(g, l)| *g == "Bảng lệnh" && l.iter().any(|(k, _)| *k == "Ctrl+Shift+C")));
        assert!(row_matches(&fold_text("lenh"), "Bảng lệnh", ">", "Chỉ tìm lệnh và cài đặt"));
    }

    #[test]
    fn a_tools_groups_stay_together() {
        assert!(same_family("Code", "Code: dòng"));
        assert!(same_family("Database", "Database: Elasticsearch"));
        assert!(!same_family("Code: dòng", "Database"));
        assert!(!same_family("", "Chung"));
    }

    #[test]
    fn the_tool_on_screen_comes_second_in_the_sheet() {
        let names = |tool: &str| sheet_groups(tool).iter().map(|(g, _)| *g).collect::<Vec<_>>();
        assert_eq!(names("Database")[..3], ["Chung", "Database", "Database: Elasticsearch"]);
        assert_eq!(names("Toolbox")[..3], ["Chung", "Tiện ích", "Bảng lệnh"]);
        assert_eq!(names("Calendar")[1], "Lịch");
        // A tool without keys of its own, or none: the usual order, nothing lost.
        assert_eq!(names("Arke"), SHORTCUTS.iter().map(|(g, _)| *g).collect::<Vec<_>>());
        assert_eq!(names("Code").len(), SHORTCUTS.len());
    }

    #[test]
    fn every_group_has_shortcuts_and_the_asked_ones_are_listed() {
        assert!(SHORTCUTS.iter().all(|(_, l)| !l.is_empty()));
        let has = |g: &str, k: &str| SHORTCUTS.iter().any(|(x, l)| *x == g && l.iter().any(|(y, _)| *y == k));
        assert!(has("Lịch", "R / F5"));
        assert!(has("Code: dòng", "Ctrl+Shift+K"));
        assert!(has("Code: dòng", "Ctrl+J"));
        assert!(has("Database", "Ctrl+Shift+Enter"));
        assert!(has("Git", "Ctrl+Enter"));
        assert!(has("OneDrive", "F2"));
        assert!(has("Git", "Ctrl+Shift+P"));
        assert!(has("Terminal", "Ctrl+Shift+P"));
        assert!(has("Linux", "Ctrl+1…6"));
    }
}
